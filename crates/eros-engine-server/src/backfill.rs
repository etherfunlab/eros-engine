// SPDX-License-Identifier: AGPL-3.0-only
//! The operator's two passes over history that live reading has not covered:
//! `backfill-dreaming` for the relationship scanner and `backfill-views` for
//! the views reader. Every call is paid, so `--dry-run` prints the count and
//! calls nothing. Neither is ever scheduled or started by `serve`.
//!
//! `eros-engine backfill-dreaming`: live scanning starts at the cursor a
//! relationship's scan state was created with; everything before it is read
//! here, oldest first, in segments of at most `MAX_ROWS_PER_SCAN` rows, each
//! through the normal scan with `kind = 'backfill'`. Progress is
//! `backfilled_through_at`, so a run that stops resumes where it stopped.
//!
//! `eros-engine backfill-views`: runs the reader on each chosen user until less
//! than a batch of unread lines is left, under the reader's claim and with
//! `kind = 'backfill'`. Progress is the reader's own cursor. `--skip-history`
//! sets that cursor to now and reads nothing.

use std::ops::Range;

use sqlx::PgPool;
use uuid::Uuid;

use eros_engine_llm::model_config::{ModelConfig, ViewSettings};
use eros_engine_store::scan_state::{BackfillRow, ScanState, ScanStateRepo};
use eros_engine_store::user_view::UserViewRepo;

use crate::pipeline::dreaming::scan::{
    scan_segment, ScanMode, ScanOutcome, SegmentPlan, ARC_FOLD_EVERY, MAX_ROWS_PER_SCAN,
};
use crate::pipeline::view_extraction::{run_batch, RunOutcome, CLAIM_STALE};
use crate::state::{AppState, ServerConfig};

pub(crate) const USAGE: &str =
    "usage: eros-engine backfill-dreaming [--dry-run] [--min-rows N] [--limit N] [--instance UUID]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackfillArgs {
    pub(crate) dry_run: bool,
    /// Relationships with fewer rows left are passed over; 20 by default, 1
    /// with `--instance`.
    pub(crate) min_rows: i64,
    /// At most this many relationships, most history first.
    pub(crate) limit: Option<i64>,
    /// This relationship only.
    pub(crate) instance: Option<Uuid>,
}

impl BackfillArgs {
    /// The flags after the subcommand; `Err` names the one refused.
    pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let (mut dry_run, mut min_rows, mut limit, mut instance) = (false, None, None, None);
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--dry-run" => dry_run = true,
                "--min-rows" => min_rows = Some(parse_count(&flag, &value()?)?),
                "--limit" => limit = Some(parse_count(&flag, &value()?)?),
                "--instance" => {
                    let v = value()?;
                    let id = v
                        .parse()
                        .map_err(|_| format!("--instance: not a UUID: {v}"))?;
                    instance = Some(id);
                }
                _ => return Err(format!("unknown flag: {flag}")),
            }
        }
        Ok(BackfillArgs {
            dry_run,
            // A relationship named on its own is backfilled however short.
            min_rows: min_rows.unwrap_or(if instance.is_some() { 1 } else { 20 }),
            limit,
            instance,
        })
    }
}

fn parse_count(flag: &str, v: &str) -> Result<i64, String> {
    v.parse::<u32>()
        .map(i64::from)
        .map_err(|_| format!("{flag}: not a count: {v}"))
}

/// What a run would do for one relationship.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstancePlan {
    pub(crate) instance_id: Uuid,
    /// Rows left before the live cursor.
    pub(crate) rows: usize,
    /// Scan calls those rows take.
    pub(crate) segments: usize,
    /// Arc rewrites they imply at one episode per segment, counting the
    /// episodes already waiting for one.
    pub(crate) arc_rewrites: usize,
}

/// The outcomes of a run's calls, and the relationships or users it left to the
/// next one.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) ok: u32,
    pub(crate) empty: u32,
    pub(crate) failed: u32,
    pub(crate) skipped: u32,
}

/// The subcommand: print the plan, then, unless `--dry-run`, scan. Exits 2
/// when `[tasks.dreaming_scan]` is not configured, before any client is built.
/// A dry run reads the database and the model config and needs no API key.
pub(crate) async fn run_backfill(args: BackfillArgs) -> anyhow::Result<()> {
    let cfg = ServerConfig::from_env().map_err(anyhow::Error::msg)?;
    let include_voice = !cfg.dreaming_voice_disabled;
    require_scan_task(&crate::load_model_config()?);
    if args.dry_run {
        let plans = plan(&crate::connect_pool().await?, &args, include_voice).await?;
        print!("{}", render_plan(&plans));
        return Ok(());
    }
    let state = crate::build_state(&cfg, false).await?;
    let plans = plan(&state.pool, &args, include_voice).await?;
    print!("{}", render_plan(&plans));
    let t = run(&state, &plans).await;
    println!(
        "segments: {} ok, {} empty, {} failed; relationships skipped: {}",
        t.ok, t.empty, t.failed, t.skipped
    );
    Ok(())
}

fn require_scan_task(model_config: &ModelConfig) {
    if model_config.resolve_dreaming_scan().is_none() {
        eprintln!(
            "backfill-dreaming: [tasks.dreaming_scan] is not configured; nothing to scan with"
        );
        std::process::exit(2);
    }
}

/// Each candidate relationship's rows, segments and implied arc rewrites.
/// Reads only: a relationship without scan state is planned on its whole
/// history, which is the window a run opens it with.
pub(crate) async fn plan(
    pool: &PgPool,
    args: &BackfillArgs,
    include_voice: bool,
) -> Result<Vec<InstancePlan>, sqlx::Error> {
    let repo = ScanStateRepo { pool };
    let candidates = repo
        .instances_with_history(args.min_rows, args.limit, args.instance, include_voice)
        .await?;
    let mut plans = Vec::with_capacity(candidates.len());
    for (instance_id, _) in candidates {
        let rows = repo.backfill_window(instance_id, include_voice).await?;
        let waiting = repo
            .load(instance_id)
            .await?
            .map_or(0, |st| st.episodes_since_arc.max(0) as usize);
        let segments = segments(&rows).len();
        plans.push(InstancePlan {
            instance_id,
            rows: rows.len(),
            segments,
            arc_rewrites: (waiting + segments) / ARC_FOLD_EVERY as usize,
        });
    }
    Ok(plans)
}

pub(crate) fn render_plan(plans: &[InstancePlan]) -> String {
    let mut out = format!("{:<36}  {:>8}  {:>8}\n", "instance_id", "rows", "segments");
    for p in plans {
        out += &format!("{:<36}  {:>8}  {:>8}\n", p.instance_id, p.rows, p.segments);
    }
    let rows: usize = plans.iter().map(|p| p.rows).sum();
    let calls: usize = plans.iter().map(|p| p.segments).sum();
    let arcs: usize = plans.iter().map(|p| p.arc_rewrites).sum();
    out += &format!(
        "{} relationships, {rows} rows: {calls} scan calls, about {arcs} arc rewrites\n",
        plans.len()
    );
    out
}

/// Cut a window into scan segments, oldest first. Each takes at most
/// `MAX_ROWS_PER_SCAN` rows; when more follow, it ends after its last reply
/// that a later row follows, so a segment closes on the companion's answer and
/// never splits rows that share a `sent_at`. Without such a reply it ends
/// after its last row that a later row follows, the live tie rule. One
/// timestamp longer than the cap is taken whole, as a live scan takes it, and
/// the rest of that timestamp is passed over.
pub(crate) fn segments(rows: &[BackfillRow]) -> Vec<Range<usize>> {
    let cap = MAX_ROWS_PER_SCAN as usize;
    let mut out = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        if rows.len() - start <= cap {
            out.push(start..rows.len());
            break;
        }
        // A cut after row `i` splits nothing when row `i + 1` is later.
        let clean = |i: &usize| rows[i + 1].sent_at != rows[*i].sent_at;
        let span = start..start + cap;
        let end = span
            .clone()
            .rev()
            .filter(clean)
            .find(|&i| rows[i].assistant)
            .or_else(|| span.rev().find(clean))
            .map_or(start + cap, |i| i + 1);
        out.push(start..end);
        let through = rows[end - 1].sent_at;
        start = end
            + rows[end..]
                .iter()
                .take_while(|r| r.sent_at == through)
                .count();
    }
    out
}

/// Run the planned relationships.
pub(crate) async fn run(state: &AppState, plans: &[InstancePlan]) -> Tally {
    let mut tally = Tally::default();
    for p in plans {
        backfill_instance(state, p.instance_id, &mut tally).await;
    }
    tally
}

/// Walk one relationship's window segment by segment, each under a claim of
/// its own, so a live scan waits one segment at most. A claim the backfill
/// cannot take leaves the relationship to the next run; a failed segment
/// stops it there, and the next run starts with that segment.
async fn backfill_instance(state: &AppState, instance_id: Uuid, tally: &mut Tally) {
    let repo = ScanStateRepo { pool: &state.pool };
    let opened = async {
        let Some(st) = open_state(state, instance_id).await? else {
            return Ok(None);
        };
        let rows = repo
            .backfill_window(instance_id, !state.config.dreaming_voice_disabled)
            .await?;
        Ok::<_, sqlx::Error>(Some((st, rows)))
    }
    .await;
    let (st, rows) = match opened {
        Ok(Some(opened)) => opened,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(%instance_id, "backfill: reading the relationship failed: {e}");
            tally.skipped += 1;
            return;
        }
    };
    let Some(first) = rows.first() else {
        return;
    };
    let mut after = st
        .backfilled_through_at
        .unwrap_or(first.sent_at - chrono::Duration::microseconds(1));
    for seg in segments(&rows) {
        let bound = rows[seg.end - 1].sent_at;
        let write_memories = rows[seg].iter().any(|r| r.unextracted);
        match repo
            .claim_for_backfill(instance_id, state.config.dreaming_claim_stale_threshold)
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                tracing::info!(%instance_id, "backfill: claimed by a scan or gone; left to the next run");
                tally.skipped += 1;
                return;
            }
            Err(e) => {
                tracing::warn!(%instance_id, "backfill: claim failed: {e}");
                tally.skipped += 1;
                return;
            }
        }
        let seg_plan = SegmentPlan {
            after,
            bound,
            mode: ScanMode::Backfill { write_memories },
        };
        let outcome = scan_segment(state, &st, seg_plan).await;
        if let Err(e) = repo.release_claim(instance_id).await {
            tracing::warn!(%instance_id, "backfill: releasing the claim failed: {e}");
        }
        match outcome {
            ScanOutcome::Ok => tally.ok += 1,
            ScanOutcome::Empty => tally.empty += 1,
            ScanOutcome::Failed => {
                tally.failed += 1;
                return;
            }
        }
        after = bound;
    }
}

/// The relationship's scan state. One that has none yet gets it here, the
/// cursor at its newest row. The first meeting is not journaled here: the
/// backfill knows no timezone, so the relationship's next live turn journals
/// it in the user's. `None` when it has no rows to open on.
async fn open_state(state: &AppState, instance_id: Uuid) -> Result<Option<ScanState>, sqlx::Error> {
    let repo = ScanStateRepo { pool: &state.pool };
    repo.ensure_for_backfill(instance_id).await?;
    repo.load(instance_id).await
}

pub(crate) const VIEWS_USAGE: &str =
    "usage: eros-engine backfill-views [--user UUID]... [--dry-run] [--skip-history]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ViewsBackfillArgs {
    /// These users only; every user the settings read when empty.
    pub(crate) users: Vec<Uuid>,
    pub(crate) dry_run: bool,
    /// Set the cursor to now instead of reading.
    pub(crate) skip_history: bool,
}

impl ViewsBackfillArgs {
    /// The flags after the subcommand; `Err` names the one refused.
    pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut parsed = ViewsBackfillArgs {
            users: Vec::new(),
            dry_run: false,
            skip_history: false,
        };
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--dry-run" => parsed.dry_run = true,
                "--skip-history" => parsed.skip_history = true,
                "--user" => {
                    let v = args.next().ok_or("--user needs a value")?;
                    let id = v.parse().map_err(|_| format!("--user: not a UUID: {v}"))?;
                    parsed.users.push(id);
                }
                _ => return Err(format!("unknown flag: {flag}")),
            }
        }
        Ok(parsed)
    }
}

/// The reader's settings, or why there is nothing to read with.
pub(crate) fn require_view_settings(model_config: &ModelConfig) -> Result<ViewSettings, String> {
    model_config.validate_view_extraction()?;
    model_config.view_settings().ok_or_else(|| {
        "backfill-views: [tasks.view_extraction] is not configured; nothing to read with"
            .to_string()
    })
}

/// The users a run is kept to: those named that the settings read, or without
/// a name the settings' `only_users`. `None` is everyone.
pub(crate) fn chosen(args: &ViewsBackfillArgs, settings: &ViewSettings) -> Option<Vec<Uuid>> {
    if args.users.is_empty() {
        return settings.only_users.clone();
    }
    Some(
        args.users
            .iter()
            .copied()
            .filter(|&user| settings.reads(user))
            .collect(),
    )
}

/// What a run would do for one user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserPlan {
    pub(crate) user_id: Uuid,
    /// Lines after the reader's cursor.
    pub(crate) unread: i64,
    /// Whole batches among them.
    pub(crate) calls: i64,
}

/// Each user's unread lines and the calls they take. Reads only.
pub(crate) async fn plan_views(
    pool: &PgPool,
    settings: &ViewSettings,
    only: Option<&[Uuid]>,
) -> Result<Vec<UserPlan>, sqlx::Error> {
    let unread = UserViewRepo { pool }.unread_by_user(only).await?;
    Ok(unread
        .into_iter()
        .map(|(user_id, unread)| UserPlan {
            user_id,
            unread,
            calls: unread / i64::from(settings.batch_lines),
        })
        .collect())
}

pub(crate) fn render_views_plan(plans: &[UserPlan]) -> String {
    let mut out = format!("{:<36}  {:>8}  {:>8}\n", "user_id", "unread", "calls");
    for p in plans {
        out += &format!("{:<36}  {:>8}  {:>8}\n", p.user_id, p.unread, p.calls);
    }
    let unread: i64 = plans.iter().map(|p| p.unread).sum();
    let calls: i64 = plans.iter().map(|p| p.calls).sum();
    out += &format!(
        "{} users, {unread} unread lines: {calls} calls\n",
        plans.len()
    );
    out
}

/// Run the reader on each planned user, at most the calls planned for them.
pub(crate) async fn run_views(
    state: &AppState,
    settings: &ViewSettings,
    plans: &[UserPlan],
) -> Tally {
    let mut tally = Tally::default();
    for p in plans {
        let batch_lines = settings.batch_lines as usize;
        backfill_user(state, p, batch_lines, &mut tally).await;
    }
    tally
}

/// Read one user batch by batch, each under a claim of its own, until the
/// planned calls are made or less than a batch is left; lines typed since the
/// plan are the live triggers'. A claim the backfill cannot take leaves the user to the next
/// run; a failed batch stops the user there, and the next run starts with it.
async fn backfill_user(state: &AppState, plan: &UserPlan, batch_lines: usize, tally: &mut Tally) {
    let repo = UserViewRepo { pool: &state.pool };
    let user_id = plan.user_id;
    for _ in 0..plan.calls {
        let token = match repo.claim(user_id, CLAIM_STALE).await {
            Ok(Some(token)) => token,
            Ok(None) => {
                tracing::info!(%user_id, "backfill: claimed by a run or erased; left to the next run");
                tally.skipped += 1;
                return;
            }
            Err(e) => {
                tracing::warn!(%user_id, "backfill: claim failed: {e}");
                tally.skipped += 1;
                return;
            }
        };
        match run_batch(state, user_id, token, "backfill", batch_lines).await {
            RunOutcome::Ok => tally.ok += 1,
            RunOutcome::Empty => tally.empty += 1,
            RunOutcome::Failed => {
                tally.failed += 1;
                return;
            }
            RunOutcome::Skipped => return,
        }
    }
}

/// What `--dry-run` prints: the calls a run would make, or with
/// `--skip-history` the users whose cursor it would move. Reads only.
pub(crate) async fn dry_run_views(
    pool: &PgPool,
    settings: &ViewSettings,
    only: Option<&[Uuid]>,
    skip_history: bool,
) -> Result<String, sqlx::Error> {
    if skip_history {
        let users = UserViewRepo { pool }.users_with_sessions(only).await?.len();
        return Ok(format!("would set the cursor of {users} users to now\n"));
    }
    Ok(render_views_plan(&plan_views(pool, settings, only).await?))
}

/// `backfill-views` with the flags after it. Exits 2 on a flag it refuses.
pub(crate) async fn run_views_command(
    args: impl IntoIterator<Item = String>,
) -> anyhow::Result<()> {
    match ViewsBackfillArgs::parse(args) {
        Ok(args) => run_views_backfill(args).await,
        Err(msg) => {
            eprintln!("{msg}");
            eprintln!("{VIEWS_USAGE}");
            std::process::exit(2);
        }
    }
}

/// The subcommand. Exits 2 when `[tasks.view_extraction]` is absent or refused,
/// before any client is built. `--dry-run` and `--skip-history` call no model
/// and need no API key.
pub(crate) async fn run_views_backfill(args: ViewsBackfillArgs) -> anyhow::Result<()> {
    let settings = match require_view_settings(&crate::load_model_config()?) {
        Ok(settings) => settings,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };
    for user in args.users.iter().filter(|&&user| !settings.reads(user)) {
        eprintln!("--user {user}: left out, not in [tasks.view_extraction].only_users");
    }
    let only = chosen(&args, &settings);
    if args.dry_run {
        let pool = crate::connect_pool().await?;
        let report = dry_run_views(&pool, &settings, only.as_deref(), args.skip_history).await?;
        print!("{report}");
        return Ok(());
    }
    if args.skip_history {
        let pool = crate::connect_pool().await?;
        let users = UserViewRepo { pool: &pool }
            .skip_history(only.as_deref())
            .await?;
        println!("cursor set to now for {users} users");
        return Ok(());
    }
    let cfg = ServerConfig::from_env().map_err(anyhow::Error::msg)?;
    let state = crate::build_state(&cfg, false).await?;
    let plans = plan_views(&state.pool, &settings, only.as_deref()).await?;
    print!("{}", render_views_plan(&plans));
    let t = run_views(&state, &settings, &plans).await;
    println!(
        "calls: {} ok, {} empty, {} failed; users skipped: {}",
        t.ok, t.empty, t.failed, t.skipped
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::dreaming::scan::scan_instance;
    use crate::pipeline::dreaming::scan::tests::{
        answer, completion, count, events, request_bodies, state_with, wait_for_call, SCAN_MODEL,
    };
    use crate::routes::companion::testutil::seed_persona_instance;
    use chrono::{DateTime, Utc};
    use eros_engine_store::scan_state::{BackfillRow, ScanStateRepo};
    use serde_json::json;
    use sqlx::PgPool;
    use std::time::Duration;
    use uuid::Uuid;
    use wiremock::matchers::{any, body_partial_json, method, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const BASE: &str = "2026-09-01T00:00:00Z";

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    /// Row `i` of a seeded history: one minute apart from `BASE`.
    fn minute(i: i64) -> DateTime<Utc> {
        at(BASE) + chrono::Duration::minutes(i)
    }

    fn keys(n: usize, assistant: impl Fn(usize) -> bool) -> Vec<BackfillRow> {
        (0..n)
            .map(|i| BackfillRow {
                sent_at: minute(i as i64),
                assistant: assistant(i),
                unextracted: true,
            })
            .collect()
    }

    #[test]
    fn segments_cut_after_assistant_rows_and_respect_cap() {
        let odd = |i: usize| i % 2 == 1;
        assert!(segments(&[]).is_empty());
        assert_eq!(
            segments(&keys(60, odd)),
            vec![0..60_usize],
            "60 rows fit one scan"
        );
        assert_eq!(
            segments(&keys(61, odd)),
            [0..60, 60..61],
            "the 60th row ends the scan when the row after it is later"
        );
        assert_eq!(
            segments(&keys(70, |i| i % 2 == 0)),
            [0..59, 59..70],
            "a capped scan ends on its last reply"
        );

        // The reply at the cap shares its timestamp with the next row: the
        // cut moves back to the reply before it.
        let mut tied = keys(70, odd);
        tied[60].sent_at = tied[59].sent_at;
        assert_eq!(segments(&tied), [0..58, 58..70]);

        assert_eq!(
            segments(&keys(70, |_| false)),
            [0..60, 60..70],
            "no reply: the tie rule alone decides"
        );
        let mut tie_tail = keys(70, |_| false);
        tie_tail[60].sent_at = tie_tail[59].sent_at;
        assert_eq!(segments(&tie_tail), [0..59, 59..70]);

        // One timestamp longer than the cap is read whole, as a live scan
        // does; the rest of it lies behind the cursor.
        let mut burst = keys(66, |_| false);
        for row in &mut burst[..65] {
            row.sent_at = minute(0);
        }
        assert_eq!(segments(&burst), [0..60, 65..66]);

        let long = keys(500, |i| i % 4 == 3);
        let cut = segments(&long);
        assert_eq!(cut.first().map(|r| r.start), Some(0));
        assert_eq!(cut.last().map(|r| r.end), Some(500));
        for pair in cut.windows(2) {
            assert_eq!(pair[0].end, pair[1].start, "segments are contiguous");
        }
        for seg in &cut {
            assert!(seg.len() as i64 <= MAX_ROWS_PER_SCAN, "{seg:?}");
        }
        for seg in &cut[..cut.len() - 1] {
            assert!(long[seg.end - 1].assistant, "{seg:?} ends on a reply");
        }
    }

    /// A relationship with one live text session; returns `(owner, instance,
    /// session)`.
    async fn seed_rel(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(pool, owner).await;
        let session = new_session(pool, owner, instance).await;
        (owner, instance, session)
    }

    async fn new_session(pool: &PgPool, owner: Uuid, instance: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(instance)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Rows `from..to` of a history, a minute apart, user first and then
    /// alternating, each saying `<i>`.
    async fn seed_rows(pool: &PgPool, session: Uuid, from: i64, to: i64) {
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             SELECT $1, CASE WHEN g % 2 = 0 THEN 'user' ELSE 'assistant' END, \
                    '<' || g || '>', $2::timestamptz + g * interval '1 minute' \
             FROM generate_series($3::bigint, $4::bigint - 1) g",
        )
        .bind(session)
        .bind(at(BASE))
        .bind(from)
        .bind(to)
        .execute(pool)
        .await
        .unwrap();
    }

    fn args(dry_run: bool) -> BackfillArgs {
        BackfillArgs {
            dry_run,
            min_rows: 20,
            limit: None,
            instance: None,
        }
    }

    fn scan_reply() -> String {
        json!({
            "memories": [{"content": "用户喜欢猫", "category": "preference"}],
            "episode": "两人聊了很久。",
        })
        .to_string()
    }

    async fn backfilled_through(pool: &PgPool, instance: Uuid) -> Option<DateTime<Utc>> {
        ScanStateRepo { pool }
            .load(instance)
            .await
            .unwrap()
            .unwrap()
            .backfilled_through_at
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn dry_run_counts_without_calls(pool: PgPool) {
        let (_, instance, session) = seed_rel(&pool).await;
        seed_rows(&pool, session, 0, 130).await;
        let (_, short, short_session) = seed_rel(&pool).await;
        seed_rows(&pool, short_session, 0, 5).await;
        let llm = MockServer::start().await;
        let (state, _embed) = state_with(pool.clone(), &llm, "").await;

        let no_calls = Mock::given(any())
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount_as_scoped(&llm)
            .await;
        let plans = plan(&state.pool, &args(true), true).await.unwrap();
        assert_eq!(
            plans,
            vec![InstancePlan {
                instance_id: instance,
                rows: 130,
                segments: 3,
                arc_rewrites: 0,
            }],
            "the five-row relationship is under the floor"
        );
        let table = render_plan(&plans);
        assert!(table.contains(&instance.to_string()), "{table}");
        assert!(table.contains("3 scan calls"), "{table}");
        drop(no_calls);
        for table in ["relationship_scan_state", "relationship_journal"] {
            assert_eq!(count(&pool, table, instance).await, 0, "{table} untouched");
        }
        assert!(events(&pool, instance).await.is_empty());
        assert_eq!(count(&pool, "relationship_scan_state", short).await, 0);

        answer(&llm, SCAN_MODEL, "gen-scan", &scan_reply()).await;
        let tally = run(&state, &plans).await;
        assert_eq!(
            tally,
            Tally {
                ok: 3,
                ..Default::default()
            }
        );
        assert_eq!(
            request_bodies(&llm).await.len(),
            3,
            "a real run makes the calls the dry run counted"
        );
        assert_eq!(backfilled_through(&pool, instance).await, Some(minute(129)));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn memories_skipped_for_segments_before_classified_at(pool: PgPool) {
        let (owner, instance, swept) = seed_rel(&pool).await;
        let later = new_session(&pool, owner, instance).await;
        seed_rows(&pool, swept, 0, 60).await;
        seed_rows(&pool, later, 60, 64).await;
        // The retired sweeper extracted the first session after its last row,
        // and stamped the second before any of its rows.
        for (session, stamp) in [(swept, minute(100)), (later, minute(-1))] {
            sqlx::query("UPDATE engine.chat_sessions SET classified_at = $2 WHERE id = $1")
                .bind(session)
                .bind(stamp)
                .execute(&pool)
                .await
                .unwrap();
        }
        let llm = MockServer::start().await;
        answer(&llm, SCAN_MODEL, "gen-scan", &scan_reply()).await;
        let (state, _embed) = state_with(pool.clone(), &llm, "").await;

        let plans = plan(&state.pool, &args(false), true).await.unwrap();
        assert_eq!(plans[0].segments, 2);
        run(&state, &plans).await;

        let memories: Vec<Uuid> = sqlx::query_scalar(
            "SELECT session_id FROM engine.companion_memories WHERE user_id = $1",
        )
        .bind(owner)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(memories, vec![later], "only the unextracted segment");
        assert_eq!(
            count(&pool, "relationship_episodes", instance).await,
            2,
            "episodes come from every segment"
        );
        let evs = events(&pool, instance).await;
        assert_eq!(
            evs.iter()
                .map(|e| (e.0.as_str(), e.1.as_str(), e.5, e.6))
                .collect::<Vec<_>>(),
            [("backfill", "ok", 0, true), ("backfill", "ok", 1, true)]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn resumes_from_backfilled_through(pool: PgPool) {
        let (_, instance, session) = seed_rel(&pool).await;
        seed_rows(&pool, session, 0, 70).await;
        let llm = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({ "model": SCAN_MODEL })))
            .respond_with(completion(SCAN_MODEL, "gen-1", &scan_reply()))
            .up_to_n_times(1)
            .mount(&llm)
            .await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&llm)
            .await;
        let (state, _embed) = state_with(pool.clone(), &llm, "").await;

        let plans = plan(&state.pool, &args(false), true).await.unwrap();
        assert_eq!(plans[0].segments, 2);
        let tally = run(&state, &plans).await;
        assert_eq!(
            tally,
            Tally {
                ok: 1,
                failed: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            backfilled_through(&pool, instance).await,
            Some(minute(59)),
            "a failed segment leaves the mark where the last good one put it"
        );
        let s = ScanStateRepo { pool: &pool }
            .load(instance)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.scan_failures, s.claimed_at), (0, None));
        let evs = events(&pool, instance).await;
        assert_eq!(
            evs.iter()
                .map(|e| (e.0.as_str(), e.1.as_str()))
                .collect::<Vec<_>>(),
            [("backfill", "ok"), ("backfill", "failed")]
        );

        llm.reset().await;
        answer(&llm, SCAN_MODEL, "gen-2", &scan_reply()).await;
        let plans = plan(&state.pool, &args(false), true).await;
        assert!(
            plans.unwrap().is_empty(),
            "ten rows left are under the floor"
        );
        let resume = BackfillArgs {
            min_rows: 1,
            ..args(false)
        };
        let plans = plan(&state.pool, &resume, true).await.unwrap();
        assert_eq!((plans[0].rows, plans[0].segments), (10, 1));
        run(&state, &plans).await;
        let bodies = request_bodies(&llm).await;
        assert_eq!(bodies.len(), 1);
        assert!(
            bodies[0].contains("<60>") && bodies[0].contains("<69>"),
            "{}",
            bodies[0]
        );
        assert!(
            !bodies[0].contains("<59>"),
            "covered rows are not read again"
        );
        assert_eq!(backfilled_through(&pool, instance).await, Some(minute(69)));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn backfill_leaves_live_cursor_and_pending_alone(pool: PgPool) {
        let (_, instance, session) = seed_rel(&pool).await;
        // Thirty rows of history, then the first turn after the upgrade.
        seed_rows(&pool, session, 0, 31).await;
        let repo = ScanStateRepo { pool: &pool };
        for _ in 0..3 {
            repo.bump(instance, minute(30), Some("Asia/Taipei"))
                .await
                .unwrap();
        }
        sqlx::query(
            "UPDATE engine.relationship_scan_state SET scan_failures = 1 WHERE instance_id = $1",
        )
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
        let before = repo.load(instance).await.unwrap().unwrap();
        assert_eq!(before.scanned_through_at, minute(29));

        let llm = MockServer::start().await;
        answer(&llm, SCAN_MODEL, "gen-scan", &scan_reply()).await;
        let (state, _embed) = state_with(pool.clone(), &llm, "").await;
        let plans = plan(&state.pool, &args(false), true).await.unwrap();
        assert_eq!((plans[0].rows, plans[0].segments), (30, 1));

        assert!(repo
            .claim(instance, std::time::Duration::from_secs(600), 1)
            .await
            .unwrap());
        assert_eq!(
            run(&state, &plans).await,
            Tally {
                skipped: 1,
                ..Default::default()
            },
            "a live scan holds the relationship: left to the next run"
        );
        assert!(request_bodies(&llm).await.is_empty());
        repo.release_claim(instance).await.unwrap();

        assert_eq!(
            run(&state, &plans).await,
            Tally {
                ok: 1,
                ..Default::default()
            }
        );

        let bodies = request_bodies(&llm).await;
        assert!(!bodies[0].contains("<30>"), "the live turn is not read");
        let after = repo.load(instance).await.unwrap().unwrap();
        assert_eq!(
            (
                after.scanned_through_at,
                after.pending_turns,
                after.last_turn_at,
                after.last_scanned_at,
                after.scan_failures,
                after.claimed_at,
            ),
            (
                before.scanned_through_at,
                before.pending_turns,
                before.last_turn_at,
                before.last_scanned_at,
                before.scan_failures,
                None,
            )
        );
        assert_eq!(after.backfilled_through_at, Some(minute(29)));
        assert_eq!(after.episodes_since_arc, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn backfill_window_ignores_live_progress(pool: PgPool) {
        let (_, instance, session) = seed_rel(&pool).await;
        // Thirty rows of history, then two turns after the upgrade that a
        // live scan reads before the backfill runs.
        seed_rows(&pool, session, 0, 34).await;
        let repo = ScanStateRepo { pool: &pool };
        repo.bump(instance, minute(30), None).await.unwrap();
        repo.bump(instance, minute(32), None).await.unwrap();
        let llm = MockServer::start().await;
        answer(&llm, SCAN_MODEL, "gen-scan", &scan_reply()).await;
        let (state, _embed) = state_with(pool.clone(), &llm, "").await;
        assert!(repo
            .claim(instance, Duration::from_secs(600), 1)
            .await
            .unwrap());
        assert_eq!(
            scan_instance(&state, instance, minute(33)).await,
            ScanOutcome::Ok
        );
        let s = repo.load(instance).await.unwrap().unwrap();
        assert_eq!(
            (s.scanned_through_at, s.live_from_at),
            (minute(33), minute(29))
        );

        let plans = plan(&state.pool, &args(false), true).await.unwrap();
        assert_eq!(
            (plans[0].rows, plans[0].segments),
            (30, 1),
            "the live-scanned turns are not counted"
        );
        assert_eq!(
            run(&state, &plans).await,
            Tally {
                ok: 1,
                ..Default::default()
            }
        );
        let bodies = request_bodies(&llm).await;
        assert_eq!(bodies.len(), 2, "one live scan, one backfill segment");
        assert!(
            bodies[1].contains("<29>") && !bodies[1].contains("<30>"),
            "{}",
            bodies[1]
        );
        let ended: Vec<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT ended_at FROM engine.relationship_episodes \
             WHERE instance_id = $1 ORDER BY ended_at",
        )
        .bind(instance)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            ended,
            [minute(29), minute(33)],
            "no live turn gets a second episode"
        );
        assert_eq!(backfilled_through(&pool, instance).await, Some(minute(29)));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn backfill_segment_fails_when_its_claim_goes(pool: PgPool) {
        let (_, instance, session) = seed_rel(&pool).await;
        seed_rows(&pool, session, 0, 70).await;
        let llm = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(
                completion(SCAN_MODEL, "gen-scan", &scan_reply())
                    .set_delay(Duration::from_millis(600)),
            )
            .mount(&llm)
            .await;
        let (state, _embed) = state_with(pool.clone(), &llm, "").await;
        let plans = plan(&state.pool, &args(false), true).await.unwrap();
        assert_eq!(plans[0].segments, 2);

        let job = tokio::spawn({
            let state = state.clone();
            async move { run(&state, &plans).await }
        });
        // The claim goes while the first segment's call is out.
        wait_for_call(&llm, &job).await;
        ScanStateRepo { pool: &pool }
            .release_claim(instance)
            .await
            .unwrap();

        assert_eq!(
            job.await.unwrap(),
            Tally {
                failed: 1,
                ..Default::default()
            },
            "the run stops at the segment it lost"
        );
        assert_eq!(
            request_bodies(&llm).await.len(),
            1,
            "the rest waits for the next run"
        );
        assert_eq!(backfilled_through(&pool, instance).await, None);
        assert_eq!(count(&pool, "relationship_episodes", instance).await, 0);
        let evs = events(&pool, instance).await;
        assert_eq!(
            evs.iter()
                .map(|e| (e.0.as_str(), e.1.as_str()))
                .collect::<Vec<_>>(),
            [("backfill", "empty")],
            "the paid call still leaves a row"
        );
    }

    async fn first_meets(pool: &PgPool, instance: Uuid) -> Vec<chrono::NaiveDate> {
        sqlx::query_scalar(
            "SELECT occurred_on FROM engine.relationship_journal \
             WHERE instance_id = $1 AND kind = 'first_meet'",
        )
        .bind(instance)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn ensure_for_backfill_writes_no_first_meet(pool: PgPool) {
        let (_, instance, session) = seed_rel(&pool).await;
        seed_rows(&pool, session, 0, 30).await;
        let llm = MockServer::start().await;
        let (state, _embed) = state_with(pool.clone(), &llm, "").await;

        for _ in 0..2 {
            let st = open_state(&state, instance).await.unwrap().unwrap();
            assert_eq!((st.scanned_through_at, st.pending_turns), (minute(29), 0));
        }
        assert!(
            first_meets(&pool, instance).await.is_empty(),
            "the backfill knows no timezone: the first live turn dates it"
        );
    }

    /// The first live turn after a backfill opened the relationship journals
    /// the first meeting, dated by the pair's first row in that turn's
    /// timezone.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn first_live_turn_after_backfill_dates_first_meet_in_user_tz(pool: PgPool) {
        let (_, instance, session) = seed_rel(&pool).await;
        // `BASE` (00:00Z on 09-01) is still 08-31 in Los Angeles.
        seed_rows(&pool, session, 0, 30).await;
        let llm = MockServer::start().await;
        answer(&llm, SCAN_MODEL, "gen-scan", &scan_reply()).await;
        let (state, _embed) = state_with(pool.clone(), &llm, "").await;
        let plans = plan(&state.pool, &args(false), true).await.unwrap();
        assert_eq!(
            run(&state, &plans).await,
            Tally {
                ok: 1,
                ..Default::default()
            }
        );
        assert!(first_meets(&pool, instance).await.is_empty());

        let user: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '<30>', $2) RETURNING id",
        )
        .bind(session)
        .bind(minute(30))
        .fetch_one(&pool)
        .await
        .unwrap();
        let bumped = crate::pipeline::dreaming::bump_relationship(
            &state,
            instance,
            user,
            Some(chrono_tz::America::Los_Angeles),
        )
        .await
        .expect("the turn is counted");
        assert_eq!((bumped.pending_turns, bumped.created), (1, false));
        assert_eq!(
            first_meets(&pool, instance).await,
            vec![chrono::NaiveDate::from_ymd_opt(2026, 8, 31).unwrap()]
        );
    }

    #[test]
    fn backfill_args_parse_flags_and_refuse_unknown_ones() {
        let parse = |a: &[&str]| BackfillArgs::parse(a.iter().map(|s| s.to_string()));
        assert_eq!(parse(&[]), Ok(args(false)));
        let id = Uuid::new_v4();
        assert_eq!(
            parse(&["--instance", &id.to_string()]),
            Ok(BackfillArgs {
                min_rows: 1,
                instance: Some(id),
                ..args(false)
            }),
            "one named relationship needs no floor"
        );
        assert_eq!(
            parse(&[
                "--dry-run",
                "--min-rows",
                "5",
                "--limit",
                "10",
                "--instance",
                &id.to_string()
            ]),
            Ok(BackfillArgs {
                dry_run: true,
                min_rows: 5,
                limit: Some(10),
                instance: Some(id),
            })
        );
        assert!(parse(&["--force"]).is_err());
        assert!(parse(&["--limit"]).is_err());
        assert!(parse(&["--limit", "-1"]).is_err());
        assert!(parse(&["--instance", "nope"]).is_err());
    }

    const CHILD_FLAG: &str = "EROS_TEST_BACKFILL_CHILD";

    /// The child half of `real_run_without_a_scan_task_exits_2_before_building_clients`:
    /// a real run that, if it got past the task check, would fail on the
    /// missing API key instead of exiting. Does nothing in a normal test run.
    #[tokio::test]
    async fn real_run_child() {
        if std::env::var_os(CHILD_FLAG).is_some() {
            let _ = run_backfill(args(false)).await;
            panic!("run_backfill returned instead of exiting 2");
        }
    }

    /// `run_backfill` exits the process, so the real-run path is driven in a
    /// child of this test binary: a config without `[tasks.dreaming_scan]`,
    /// no `OPENROUTER_API_KEY` and a database nobody listens on. Exit 2 with the
    /// task message means the check ran before any client or pool was built.
    #[test]
    fn real_run_without_a_scan_task_exits_2_before_building_clients() {
        let cfg_path = std::env::temp_dir().join(format!("eros-backfill-{}.toml", Uuid::new_v4()));
        std::fs::write(&cfg_path, "[tasks.arc_rewrite]\nmodel = \"arc/m\"\n").unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "backfill::tests::real_run_child",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_FLAG, "1")
            .env("MODEL_CONFIG_PATH", &cfg_path)
            .env("DATABASE_URL", "postgres://nobody@127.0.0.1:1/none")
            .env_remove("MODEL_CONFIG_DIR")
            .env_remove("OPENROUTER_API_KEY")
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&cfg_path);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("[tasks.dreaming_scan] is not configured"),
            "{stderr}"
        );
    }
}

#[cfg(test)]
mod views_tests {
    use super::*;
    use crate::pipeline::dreaming::scan::tests::{answer, request_bodies};
    use crate::pipeline::view_extraction::tests::{seed_lines, state_with, views_toml};
    use eros_engine_store::user_view::UserViewRepo;
    use sqlx::PgPool;
    use wiremock::MockServer;

    /// The model `views_toml` names.
    const MODEL: &str = "views/m";

    fn parse(args: &[&str]) -> Result<ViewsBackfillArgs, String> {
        ViewsBackfillArgs::parse(args.iter().map(|a| a.to_string()))
    }

    fn settings(extra: &str) -> ViewSettings {
        require_view_settings(&ModelConfig::from_toml_str(&views_toml(extra)).unwrap()).unwrap()
    }

    #[test]
    fn views_args_parse() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let none = ViewsBackfillArgs {
            users: vec![],
            dry_run: false,
            skip_history: false,
        };
        assert_eq!(parse(&[]).unwrap(), none);
        assert_eq!(
            parse(&[
                "--user",
                &a.to_string(),
                "--user",
                &b.to_string(),
                "--dry-run"
            ])
            .unwrap(),
            ViewsBackfillArgs {
                users: vec![a, b],
                dry_run: true,
                ..none.clone()
            }
        );
        assert_eq!(
            parse(&["--skip-history"]).unwrap(),
            ViewsBackfillArgs {
                skip_history: true,
                ..none
            }
        );
        for (args, flag) in [
            (&["--user"][..], "--user"),
            (&["--user", "x"], "--user"),
            (&["--limit"], "--limit"),
        ] {
            let refused = parse(args).unwrap_err();
            assert!(refused.contains(flag), "{refused}");
        }
    }

    #[test]
    fn the_backfill_needs_the_section() {
        let absent = require_view_settings(&ModelConfig::from_toml_str("").unwrap()).unwrap_err();
        assert!(absent.contains("is not configured"), "{absent}");
        let partial = views_toml("").replace("max_views = 3\n", "");
        let refused =
            require_view_settings(&ModelConfig::from_toml_str(&partial).unwrap()).unwrap_err();
        assert!(refused.contains("max_views is required"), "{refused}");
    }

    #[test]
    fn the_chosen_users_stay_inside_only_users() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let args = |users: Vec<Uuid>| ViewsBackfillArgs {
            users,
            dry_run: false,
            skip_history: false,
        };
        let unset = settings("");
        let only_a = settings(&format!("only_users = [\"{a}\"]"));
        assert_eq!(chosen(&args(vec![]), &unset), None);
        assert_eq!(chosen(&args(vec![]), &only_a), Some(vec![a]));
        assert_eq!(chosen(&args(vec![a, b]), &only_a), Some(vec![a]));
        assert_eq!(chosen(&args(vec![a]), &unset), Some(vec![a]));
        // Nobody, not everybody.
        assert_eq!(chosen(&args(vec![b]), &only_a), Some(vec![]));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_plan_counts_unread_lines_and_calls(pool: PgPool) {
        let (a, ..) = seed_lines(&pool, 7).await;
        let (b, ..) = seed_lines(&pool, 2).await;
        let plans = plan_views(&pool, &settings(""), None).await.unwrap();
        assert_eq!(
            plans,
            [
                UserPlan {
                    user_id: a,
                    unread: 7,
                    calls: 2
                },
                UserPlan {
                    user_id: b,
                    unread: 2,
                    calls: 0
                },
            ]
        );
        let table = render_views_plan(&plans);
        assert!(table.contains(&a.to_string()), "{table}");
        assert!(
            table.ends_with("2 users, 9 unread lines: 2 calls\n"),
            "{table}"
        );
    }

    /// The plan and the run of one user with `lines` unread lines whose every
    /// call answers `reply`.
    async fn seeded(
        pool: &PgPool,
        lines: usize,
        reply: &str,
    ) -> (AppState, MockServer, Uuid, Vec<Uuid>, Vec<UserPlan>) {
        let (user, _, ids) = seed_lines(pool, lines).await;
        let llm = MockServer::start().await;
        answer(&llm, MODEL, "gen-views", reply).await;
        let state = state_with(pool.clone(), &llm, "");
        let plans = plan_views(pool, &settings(""), None).await.unwrap();
        (state, llm, user, ids, plans)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_backfill_reads_whole_batches_and_leaves_the_rest(pool: PgPool) {
        let (state, llm, user, ids, plans) = seeded(&pool, 7, r#"{"ops":[]}"#).await;
        let tally = run_views(&state, &settings(""), &plans).await;
        assert_eq!(
            tally,
            Tally {
                empty: 2,
                ..Default::default()
            }
        );
        assert_eq!(request_bodies(&llm).await.len(), 2);
        let kinds: Vec<String> =
            sqlx::query_scalar("SELECT kind FROM engine.view_extraction_events")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(kinds, ["backfill", "backfill"]);
        let at_sixth: bool = sqlx::query_scalar(
            "SELECT u.views_read_through = m.sent_at \
               FROM engine.user_metadata u, engine.chat_messages m \
              WHERE u.user_id = $1 AND m.id = $2",
        )
        .bind(user)
        .bind(ids[5])
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(at_sixth);
        let repo = UserViewRepo { pool: &pool };
        assert_eq!(repo.unread_count(user, 100).await.unwrap(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn lines_typed_after_the_plan_take_no_extra_call(pool: PgPool) {
        let (state, llm, user, _, plans) = seeded(&pool, 7, r#"{"ops":[]}"#).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             SELECT s.id, 'user', 'x', '2026-12-02T00:00:00Z'::timestamptz + i * interval '1 minute' \
               FROM engine.chat_sessions s, generate_series(1, 6) i WHERE s.user_id = $1",
        )
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();

        let tally = run_views(&state, &settings(""), &plans).await;

        assert_eq!(
            tally,
            Tally {
                empty: 2,
                ..Default::default()
            }
        );
        assert_eq!(request_bodies(&llm).await.len(), 2);
        let repo = UserViewRepo { pool: &pool };
        assert_eq!(repo.unread_count(user, 100).await.unwrap(), 7);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_dry_run_writes_nothing_and_counts_what_a_run_would_touch(pool: PgPool) {
        let (a, ..) = seed_lines(&pool, 7).await;
        // Read to the end: no call to make, and a cursor the skip still moves.
        let (read, ..) = seed_lines(&pool, 0).await;
        let settings = settings("");

        let calls = dry_run_views(&pool, &settings, None, false).await.unwrap();
        assert!(calls.contains(&a.to_string()), "{calls}");
        assert!(!calls.contains(&read.to_string()), "{calls}");
        assert_eq!(
            dry_run_views(&pool, &settings, None, true).await.unwrap(),
            "would set the cursor of 2 users to now\n"
        );

        let rows: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM engine.user_metadata) \
                  + (SELECT count(*) FROM engine.view_extraction_events)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 0);
    }

    const VIEWS_CHILD_FLAG: &str = "EROS_TEST_BACKFILL_VIEWS_CHILD";

    /// The child half of `an_unknown_flag_exits_2`. Does nothing in a normal
    /// test run.
    #[tokio::test]
    async fn unknown_flag_child() {
        if std::env::var_os(VIEWS_CHILD_FLAG).is_some() {
            let _ = run_views_command(["--force".to_string()]).await;
            panic!("run_views_command returned instead of exiting 2");
        }
    }

    #[test]
    fn an_unknown_flag_exits_2() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "backfill::views_tests::unknown_flag_child",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(VIEWS_CHILD_FLAG, "1")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains("unknown flag: --force"), "{stderr}");
        assert!(stderr.contains(VIEWS_USAGE), "{stderr}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_batch_stops_that_user(pool: PgPool) {
        let (state, llm, user, _, plans) = seeded(&pool, 7, "not json").await;
        let tally = run_views(&state, &settings(""), &plans).await;
        assert_eq!(
            tally,
            Tally {
                failed: 1,
                ..Default::default()
            }
        );
        assert_eq!(request_bodies(&llm).await.len(), 1);
        let repo = UserViewRepo { pool: &pool };
        assert_eq!(repo.unread_count(user, 100).await.unwrap(), 7);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_user_under_a_live_claim_is_left_to_the_next_run(pool: PgPool) {
        let (state, llm, user, _, plans) = seeded(&pool, 7, r#"{"ops":[]}"#).await;
        sqlx::query(
            "INSERT INTO engine.user_metadata (user_id, views_claimed_at) \
             VALUES ($1, now() - interval '1 minute')",
        )
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
        let tally = run_views(&state, &settings(""), &plans).await;
        assert_eq!(
            tally,
            Tally {
                skipped: 1,
                ..Default::default()
            }
        );
        assert!(request_bodies(&llm).await.is_empty());
    }
}
