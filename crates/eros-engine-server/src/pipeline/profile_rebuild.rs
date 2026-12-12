// SPDX-License-Identifier: AGPL-3.0-only
//! Profile rebuild: the derived `human_insights` row is regenerated from the
//! user's whole fact ledger, never patched from its previous value.
//!
//! A rebuild runs for one user at a time and always ends by releasing that
//! user's `human_profile_state` claim, so the idle-flush sweeper below and any
//! other caller can hand it a user without tracking the claim themselves.
//! `Ok` and `Empty` settle the pending counter; `Failed` keeps it for the
//! bounded retry in `ProfileStateRepo`.

use uuid::Uuid;

use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::human_fact::{HumanFactRepo, HumanFactRow, Recurrence};
use eros_engine_store::human_insight::{project_profile, HumanInsightRepo, ProjectedColumns};
use eros_engine_store::insight::{InsightEventInsert, InsightEventRepo};
use eros_engine_store::parse_error_payload;
use eros_engine_store::profile_state::{ClaimToken, ProfileStateRepo};

use crate::state::AppState;

/// Cap on the rendered ledger, in characters. Past it the lowest-ranked facts
/// are left out so the prompt stays inside the model's context.
pub const LEDGER_BUDGET_CHARS: usize = 16_000;
pub const PROFILE_REBUILD_TASK: &str = "profile_rebuild";
/// Sentinel OpenRouter `user` for rebuild calls, so their spend is attributable
/// apart from the other background subsystems (dreaming `…111`, world `…112`,
/// stories `…113`). Not a real auth UUID; cannot collide with a real user.
pub(crate) const PROFILE_REBUILD_AUDIT_USER: &str = "11111111-1111-1111-1111-111111111114";

/// What a rebuild did to the profile row.
#[derive(Debug, PartialEq)]
pub enum RebuildOutcome {
    /// The profile row was replaced.
    Ok,
    /// Nothing to write: no ledger facts, or the model supported no field.
    Empty,
    /// No usable reply or the write failed; the profile is untouched.
    Failed,
}

/// A rendered line's characters plus the newline that joins it to the next.
fn line_cost(line: &str) -> usize {
    line.chars().count() + 1
}

fn ledger_line(r: &HumanFactRow) -> String {
    // `unknown` says nothing the model can use, so the segment is dropped.
    let persistence = if r.persistence == "unknown" {
        String::new()
    } else {
        format!("持续性: {}；", r.persistence)
    };
    let frequency = if r.occurrences > 1 {
        format!("，×{}，{} 个会话", r.occurrences, r.session_count)
    } else {
        String::new()
    };
    // The labels are printed as their literal codes: the prompt's rules name
    // `transient`, `repeated_across_sessions` and `roleplay_expression`.
    format!(
        "- {}（证据: {}；{persistence}复现: {}{frequency}；最近 {}）",
        r.content,
        r.evidence_type,
        r.recurrence().as_str(),
        r.last_seen_at.format("%Y-%m-%d"),
    )
}

/// Render the ledger as `## domain` groups of one line per fact.
///
/// Facts are ranked by occurrences, then recency, and admitted in that order
/// while the output (headers included) stays within `budget` characters. The
/// first fact that does not fit ends the walk, so what is kept is always the
/// top-ranked prefix of the ledger. Groups appear in the order their first fact
/// was admitted. An empty ledger renders as the empty string.
pub(crate) fn render_ledger(rows: &[HumanFactRow], budget: usize) -> String {
    let mut ranked: Vec<&HumanFactRow> = rows.iter().collect();
    ranked.sort_by(|a, b| {
        b.occurrences
            .cmp(&a.occurrences)
            .then(b.last_seen_at.cmp(&a.last_seen_at))
    });

    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    let mut used = 0;
    for row in ranked {
        let line = ledger_line(row);
        let slot = groups.iter().position(|(d, _)| *d == row.domain);
        let header_cost = if slot.is_none() {
            line_cost(&format!("## {}", row.domain))
        } else {
            0
        };
        let cost = header_cost + line_cost(&line);
        // The joined output has no newline after its last line.
        if (used + cost).saturating_sub(1) > budget {
            break;
        }
        used += cost;
        match slot {
            Some(i) => groups[i].1.push(line),
            None => groups.push((&row.domain, vec![line])),
        }
    }

    groups
        .into_iter()
        .flat_map(|(domain, lines)| std::iter::once(format!("## {domain}")).chain(lines))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Rebuild one user's profile from their ledger and release their claim.
///
/// The caller already holds the claim (`ProfileStateRepo::claim` /
/// `claim_due`) and passes its token: claiming is what keeps two workers off
/// the same user, and this function only settles the state row once it is
/// done. A rebuild whose token is no longer the claim (the user was erased, a
/// fact was deleted, or a stale claim was taken over) writes and settles
/// nothing, and the outcome is `Empty`.
pub(crate) async fn rebuild_user(
    state: &AppState,
    user_id: Uuid,
    token: ClaimToken,
) -> RebuildOutcome {
    let Some(outcome) = rebuild(state, user_id, token).await else {
        return RebuildOutcome::Empty;
    };
    let repo = ProfileStateRepo { pool: &state.pool };
    if outcome == RebuildOutcome::Failed {
        strike_out_clear(state, user_id, token).await;
    }
    let released = match outcome {
        RebuildOutcome::Failed => repo.finish_failed(user_id, token).await,
        RebuildOutcome::Ok | RebuildOutcome::Empty => repo.finish_ok(user_id, token).await,
    };
    // An unreleased claim is not lost work: it goes stale and is re-claimed.
    if let Err(e) = released {
        tracing::warn!(%user_id, "profile rebuild: releasing the claim failed: {e}");
    }
    outcome
}

/// A rebuild owed to a deleted fact that is about to strike out (its last
/// allowed failure) clears the profile, so the deleted fact does not stay in it
/// until the next new fact (spec 2026-11-10-row-deletion §5.1). Any other
/// failure keeps the profile. Fail-open: a read or clear error leaves the
/// profile as it was.
async fn strike_out_clear(state: &AppState, user_id: Uuid, token: ClaimToken) {
    let striking = match (ProfileStateRepo { pool: &state.pool }).load(user_id).await {
        Ok(Some(s)) => {
            s.rebuild_due
                && s.rebuild_failures + 1 >= eros_engine_store::profile_state::MAX_REBUILD_FAILURES
        }
        Ok(None) => false,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: reading the state row failed: {e}");
            false
        }
    };
    if !striking {
        return;
    }
    if let Err(e) = (HumanInsightRepo { pool: &state.pool })
        .clear_profile_if_claimed(user_id, token)
        .await
    {
        tracing::warn!(%user_id, "profile rebuild: clearing a struck-out profile failed: {e}");
    }
}

/// `None` when the claim was gone before the profile write (see
/// `HumanInsightRepo::replace_profile_if_claimed`): the state row is then no
/// longer this rebuild's to settle.
async fn rebuild(state: &AppState, user_id: Uuid, token: ClaimToken) -> Option<RebuildOutcome> {
    let rows = match (HumanFactRepo { pool: &state.pool })
        .list_for_user(user_id)
        .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: ledger read failed: {e}");
            return Some(RebuildOutcome::Failed);
        }
    };
    // Without facts there is nothing to ask the model, and the counter that
    // brought the user here would otherwise trigger the same empty rebuild again.
    // A profile the ledger no longer supports is cleared.
    if rows.is_empty() {
        return clear(state, user_id, token).await;
    }
    // A ledger of nothing but transient facts that never recurred across
    // sessions supports no field (the prompt's transient rule), so the correct
    // reply is always `{}`: skip the model call rather than spend it.
    let usable = rows.iter().any(|r| {
        r.persistence != "transient" || r.recurrence() == Recurrence::RepeatedAcrossSessions
    });
    if !usable {
        return clear(state, user_id, token).await;
    }

    let resolved = state.model_config.resolve_profile_rebuild();
    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![ChatMessage {
            role: "user".into(),
            content: crate::prompt::profile_rebuild_prompt(&render_ledger(
                &rows,
                LEDGER_BUDGET_CHARS,
            )),
        }],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: Some(PROFILE_REBUILD_AUDIT_USER.into()),
        task: Some(PROFILE_REBUILD_TASK.into()),
        ..Default::default()
    };
    // No reply, no audit row: the table records what a model said, and a
    // transport error says nothing.
    let resp = match state.openrouter.execute(req).await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: LLM call failed: {e}");
            return Some(RebuildOutcome::Failed);
        }
    };
    let generation_id = super::record_generation(
        &state.pool,
        super::GenerationRecord {
            task: PROFILE_REBUILD_TASK,
            session_id: None,
            generation_id: resp.generation_id.as_deref(),
            model: resp.model.as_deref(),
            served_model: resp.model.as_deref(),
            usage: resp.usage.as_ref(),
        },
    )
    .await;

    let raw = resp.reply.trim();
    // A bare scalar or array parses as JSON but is no profile: that is a reply
    // the model got wrong, to be retried, not a profile with nothing in it.
    let Some(profile) =
        super::parse_llm_json::<serde_json::Value>(raw).filter(serde_json::Value::is_object)
    else {
        // `finish_reason = "length"` makes truncation readable apart from a
        // malformed reply without inspecting the (capped) raw text.
        let mut payload = parse_error_payload(raw);
        if let Some(reason) = resp.finish_reason.as_deref() {
            payload["finish_reason"] = reason.into();
        }
        write_profile_event(
            &state.pool,
            user_id,
            "parse_error",
            Some(payload),
            generation_id,
        )
        .await;
        return Some(RebuildOutcome::Failed);
    };

    let mut columns = project_profile(&profile);
    // Write-time guards for replies that ignored the prompt's rules. The
    // projection is pure and cannot see the ledger, so they live here.
    // Roleplay-only ledger: kinks is the only field such evidence may enter.
    if rows
        .iter()
        .all(|r| r.evidence_type == "roleplay_expression")
    {
        columns = ProjectedColumns {
            kinks: columns.kinks,
            ..Default::default()
        };
    }
    // mental_health records only what the user said about their health; with
    // no health-domain fact in the ledger there is nothing it could restate.
    if !rows
        .iter()
        .any(|r| r.domain == "health" || r.domain == "mental_health")
    {
        columns.mental_health = None;
    }
    // An empty projection settles the counter too. The same ledger would yield
    // the same answer, so retrying cannot help; the next new fact starts a
    // fresh count.
    if columns.is_empty() {
        write_profile_event(&state.pool, user_id, "empty", Some(profile), generation_id).await;
        return clear(state, user_id, token).await;
    }
    match (HumanInsightRepo { pool: &state.pool })
        .replace_profile_if_claimed(user_id, token, &columns)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            tracing::info!(
                %user_id,
                "profile rebuild: claim gone before the write, profile not written"
            );
            return None;
        }
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: profile write failed: {e}");
            return Some(RebuildOutcome::Failed);
        }
    }
    write_profile_event(&state.pool, user_id, "ok", Some(profile), generation_id).await;
    Some(RebuildOutcome::Ok)
}

/// The `Empty` outcome of a ledger that supports no profile: an existing
/// profile is emptied (spec 2026-11-10-row-deletion-and-deletion-stream-
/// design.md §5.4), so a deleted fact never outlives its rebuild. `None` when
/// the claim was gone, as for the profile write.
async fn clear(state: &AppState, user_id: Uuid, token: ClaimToken) -> Option<RebuildOutcome> {
    match (HumanInsightRepo { pool: &state.pool })
        .clear_profile_if_claimed(user_id, token)
        .await
    {
        Ok(true) => Some(RebuildOutcome::Empty),
        Ok(false) => None,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: clearing the profile failed: {e}");
            Some(RebuildOutcome::Failed)
        }
    }
}

/// Append one `profile`-stage audit row. The rebuild belongs to the user, not
/// to a session or message, so both pointers stay empty. The payload is the
/// model's object as returned, not the projected columns, so a value the
/// projection dropped stays visible to an operator. Fail-open: a lost audit
/// row must not undo a rebuild.
async fn write_profile_event(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    status: &str,
    payload: Option<serde_json::Value>,
    generation_id: Option<String>,
) {
    let ev = InsightEventInsert {
        run_id: Uuid::new_v4(),
        user_id,
        session_id: None,
        message_id: None,
        stage: "profile",
        status,
        payload,
        generation_id,
    };
    if let Err(e) = (InsightEventRepo { pool }).record(ev).await {
        tracing::warn!("insight event (profile) persist failed: {e}");
    }
}

/// Run forever, rebuilding users whose new facts have sat idle. Spawn once at
/// server startup; returns at once when the configured tick is zero.
pub async fn sweeper(state: AppState) {
    let cfg = state.config.profile_rebuild.clone();
    if cfg.tick.is_zero() {
        tracing::info!("profile rebuild sweeper disabled (PROFILE_REBUILD_DISABLED=1 or tick=0)");
        return;
    }
    tracing::info!(
        tick = ?cfg.tick,
        idle = ?cfg.idle,
        claim_stale = ?cfg.claim_stale,
        batch = cfg.batch,
        "profile rebuild sweeper starting"
    );

    let mut tick = tokio::time::interval(cfg.tick);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let claimed = match (ProfileStateRepo { pool: &state.pool })
            .claim_due(cfg.idle, cfg.claim_stale, cfg.batch)
            .await
        {
            Ok(ids) => ids,
            Err(e) => {
                tracing::warn!("profile rebuild claim failed: {e}");
                continue;
            }
        };
        if claimed.is_empty() {
            continue;
        }
        let (ok, empty, failed, skipped) = rebuild_claimed(&state, &claimed).await;
        tracing::info!(ok, empty, failed, skipped, "profile rebuild: users swept");
    }
}

/// Rebuild a claimed batch one user at a time and tally the outcomes as
/// `(ok, empty, failed, skipped)`.
///
/// The whole batch was claimed at once, so a user late in the line would
/// otherwise reach its turn with a claim older than the stale window and be
/// rebuilt a second time by another instance. Each claim is therefore
/// refreshed just before its rebuild. A user whose claim cannot be refreshed
/// is skipped: the state row is gone (erased) or the claim was released, and
/// either way no model call should be spent on it.
async fn rebuild_claimed(state: &AppState, claimed: &[(Uuid, ClaimToken)]) -> (u32, u32, u32, u32) {
    let repo = ProfileStateRepo { pool: &state.pool };
    let (mut ok, mut empty, mut failed, mut skipped) = (0, 0, 0, 0);
    for (user_id, token) in claimed {
        let token = match repo.refresh_claim(*user_id, *token).await {
            Ok(Some(token)) => token,
            Ok(None) => {
                skipped += 1;
                continue;
            }
            Err(e) => {
                // The claim stays as it was and goes stale into a later sweep.
                tracing::warn!(%user_id, "profile rebuild: refreshing the claim failed: {e}");
                skipped += 1;
                continue;
            }
        };
        match rebuild_user(state, *user_id, token).await {
            RebuildOutcome::Ok => ok += 1,
            RebuildOutcome::Empty => empty += 1,
            RebuildOutcome::Failed => failed += 1,
        }
    }
    (ok, empty, failed, skipped)
}

#[cfg(test)]
mod tests {
    use super::super::dreaming::SYSTEM_AUDIT_USER;
    use super::super::story::STORY_AUDIT_USER;
    use super::super::world::WORLD_AUDIT_USER;
    use super::*;
    use chrono::{TimeZone, Utc};
    use eros_engine_store::erasure::ErasureRepo;
    use eros_engine_store::human_fact::{FactInput, FactSource, HumanFactRepo};
    use eros_engine_store::profile_state::ProfileStateRepo;
    use sqlx::PgPool;
    use std::time::Duration;
    use wiremock::matchers::{method, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn row(
        content: &str,
        domain: &str,
        occurrences: i32,
        last_seen_day: u32,
        persistence: &str,
    ) -> HumanFactRow {
        let seen = Utc
            .with_ymd_and_hms(2026, 10, last_seen_day, 8, 30, 0)
            .unwrap();
        HumanFactRow {
            id: Uuid::new_v4(),
            user_id: Uuid::nil(),
            content: content.into(),
            category: "other".into(),
            domain: domain.into(),
            evidence_type: "explicit_statement".into(),
            temporality: "current".into(),
            persistence: persistence.into(),
            confidence: "high".into(),
            occurrences,
            session_count: if occurrences > 1 { 2 } else { 1 },
            first_seen_at: seen,
            last_seen_at: seen,
            group_id: Uuid::new_v4(),
        }
    }

    #[test]
    fn render_groups_by_domain_and_ranks_by_occurrences_then_recency() {
        // Deliberately shuffled: the renderer, not the caller, owns the order.
        let rows = vec![
            row("A", "career", 1, 20, "unknown"),
            row("B", "hobby", 3, 5, "unknown"),
            row("C", "career", 3, 10, "unknown"),
        ];
        let out = render_ledger(&rows, usize::MAX);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 5, "two headers + three rows: {out}");
        // C and B tie on occurrences; C is more recent, so `career` appears first.
        assert_eq!(lines[0], "## career");
        assert!(lines[1].starts_with("- C（"), "{out}");
        assert!(lines[2].starts_with("- A（"), "{out}");
        assert_eq!(lines[3], "## hobby");
        assert!(lines[4].starts_with("- B（"), "{out}");
    }

    #[test]
    fn render_line_carries_evidence_persistence_recurrence_and_date() {
        let once = row("在做后端", "career", 1, 20, "unknown");
        assert_eq!(
            render_ledger(&[once], usize::MAX),
            "## career\n- 在做后端（证据: explicit_statement；复现: once；最近 2026-10-20）",
            "persistence is omitted when unknown; no frequency tail for a single occurrence"
        );

        let repeated = row("爱爬山", "hobby", 3, 21, "stable");
        assert_eq!(
            render_ledger(&[repeated], usize::MAX),
            "## hobby\n- 爱爬山（证据: explicit_statement；持续性: stable；\
             复现: repeated_across_sessions，×3，2 个会话；最近 2026-10-21）"
        );

        let mut in_session = row("在煮面", "lifestyle", 2, 22, "transient");
        in_session.session_count = 1;
        assert!(render_ledger(&[in_session], usize::MAX)
            .contains("持续性: transient；复现: repeated_in_session，×2，1 个会话；"),);
    }

    #[test]
    fn render_respects_budget_counting_headers() {
        let rows = vec![
            row("one", "career", 3, 20, "unknown"),
            row("two", "hobby", 2, 20, "unknown"),
            row("three", "career", 1, 20, "unknown"),
        ];
        let chars = |s: &str| s.chars().count();

        // Exactly enough for rows 1-2 and both headers: row 3 is cut.
        let two = render_ledger(&rows[..2], usize::MAX);
        let out = render_ledger(&rows, chars(&two));
        assert_eq!(out, two);
        assert!(!out.contains("three"));

        // One char short: row 2's header is part of its cost, so it is cut with
        // its header rather than leaving an empty `## hobby` behind.
        let tight = chars(&two) - 1;
        let out = render_ledger(&rows, tight);
        assert!(chars(&out) <= tight);
        assert!(out.contains("one") && !out.contains("two"));
        assert!(!out.contains("## hobby"));
    }

    #[test]
    fn render_empty_ledger_is_empty_string() {
        assert_eq!(render_ledger(&[], LEDGER_BUDGET_CHARS), "");
    }

    async fn seed_fact_as(
        pool: &PgPool,
        user_id: Uuid,
        content: &str,
        domain: &str,
        evidence_type: &str,
        persistence: &str,
    ) {
        let fact = FactInput {
            content: content.into(),
            category: "other".into(),
            domain: domain.into(),
            evidence_type: evidence_type.into(),
            temporality: "current".into(),
            persistence: persistence.into(),
            confidence: "high".into(),
        };
        let src = FactSource {
            session_id: None,
            message_id: None,
            run_id: None,
        };
        HumanFactRepo { pool }
            .upsert_run(user_id, &[fact], &src)
            .await
            .unwrap();
    }

    async fn seed_fact(pool: &PgPool, user_id: Uuid, content: &str, domain: &str) {
        seed_fact_as(
            pool,
            user_id,
            content,
            domain,
            "explicit_statement",
            "stable",
        )
        .await;
    }

    /// A state whose LLM calls go to `mock`. The caller mounts expectations.
    fn state_pointing_at(pool: PgPool, mock: &MockServer) -> AppState {
        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.insight_extraction]\nmodel=\"i/m\"\nfilter_prompt=\"p\"\n\
                 [tasks.profile_rebuild]\nmodel=\"p/m\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        state
    }

    /// A state whose single LLM call is answered with `reply` verbatim.
    async fn state_replying(pool: PgPool, reply: &str) -> (AppState, MockServer) {
        state_replying_after(pool, reply, Duration::ZERO).await
    }

    /// Like `state_replying`, with the reply held back for `delay`.
    async fn state_replying_after(
        pool: PgPool,
        reply: &str,
        delay: Duration,
    ) -> (AppState, MockServer) {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({
                        "id": "gen-profile", "model": "p/m",
                        "choices": [{"message": {"content": reply}}],
                    }))
                    .set_delay(delay),
            )
            .expect(1)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool, &mock);
        (state, mock)
    }

    /// The state a rebuild starts from: one pending fact, claimed. Returns the
    /// claim's token.
    async fn seed_claim(pool: &PgPool, user_id: Uuid) -> ClaimToken {
        let state_repo = ProfileStateRepo { pool };
        state_repo.bump(user_id, 1).await.unwrap();
        state_repo
            .claim(user_id, Duration::from_secs(600))
            .await
            .unwrap()
            .expect("claimed")
    }

    /// The user's current claim token.
    async fn token_of(pool: &PgPool, user_id: Uuid) -> ClaimToken {
        ProfileStateRepo { pool }
            .load(user_id)
            .await
            .unwrap()
            .and_then(|s| s.claimed_at)
            .expect("a claim")
    }

    async fn count(pool: &PgPool, sql: &str, user_id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(user_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[test]
    fn audit_users_are_pairwise_distinct() {
        let all = [
            SYSTEM_AUDIT_USER,
            WORLD_AUDIT_USER,
            STORY_AUDIT_USER,
            PROFILE_REBUILD_AUDIT_USER,
        ];
        let distinct: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(distinct.len(), all.len(), "{all:?}");
        assert_eq!(
            PROFILE_REBUILD_AUDIT_USER,
            "11111111-1111-1111-1111-111111111114"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_with_empty_ledger_is_empty_and_zeroes_counter(pool: PgPool) {
        let user = Uuid::new_v4();
        let state_repo = ProfileStateRepo { pool: &pool };
        state_repo.bump(user, 20).await.unwrap();
        state_repo
            .claim(user, Duration::from_secs(600))
            .await
            .unwrap()
            .expect("claimed");

        let state = crate::routes::companion::test_state(pool.clone());
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Empty
        );

        let s = state_repo.load(user).await.unwrap().unwrap();
        assert_eq!((s.pending_facts, s.claimed_at), (0, None));
        assert!(s.last_rebuilt_at.is_some());
        let profiles: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.human_insights WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.human_insights_events WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (profiles, events),
            (0, 0),
            "no ledger, no profile, no audit"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn profile_audit_row_uses_stage_profile_without_session(pool: PgPool) {
        let user = Uuid::new_v4();
        let payload = serde_json::json!({"occupation": "工程师"});
        write_profile_event(&pool, user, "ok", Some(payload.clone()), None).await;

        let (stage, status, session, message, stored): (
            String,
            String,
            Option<Uuid>,
            Option<Uuid>,
            Option<serde_json::Value>,
        ) = sqlx::query_as(
            "SELECT stage, status, session_id, message_id, payload \
             FROM engine.human_insights_events WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((stage.as_str(), status.as_str()), ("profile", "ok"));
        assert_eq!((session, message), (None, None));
        assert_eq!(stored, Some(payload));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_writes_profile_and_audits_ok(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_claim(&pool, user).await;

        let reply = serde_json::json!({"occupation": "后端工程师"});
        let (state, mock) = state_replying(pool.clone(), &reply.to_string()).await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Ok
        );

        let sent = mock.received_requests().await.unwrap();
        let body: serde_json::Value = sent[0].body_json().unwrap();
        assert_eq!(body["user"], PROFILE_REBUILD_AUDIT_USER);

        let occupation: Option<String> =
            sqlx::query_scalar("SELECT occupation FROM engine.human_insights WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(occupation.as_deref(), Some("后端工程师"));
        let (status, payload): (String, Option<serde_json::Value>) = sqlx::query_as(
            "SELECT status, payload FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "ok");
        assert_eq!(payload, Some(reply), "audit payload is the model's JSON");
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.rebuild_failures), (0, 0));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_unparseable_reply_fails_and_audits_parse_error(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_claim(&pool, user).await;

        let (state, _mock) = state_replying(pool.clone(), "抱歉，我无法完成这个请求。").await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Failed
        );

        let status: String = sqlx::query_scalar(
            "SELECT status FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "parse_error");
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (s.pending_facts, s.rebuild_failures, s.claimed_at),
            (1, 1, None),
            "a failed rebuild keeps the pending count and releases the claim"
        );
        let profiles: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.human_insights WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(profiles, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_reply_with_no_supported_field_is_empty_and_zeroes_counter(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "今天心情一般", "lifestyle").await;
        seed_claim(&pool, user).await;

        let (state, _mock) = state_replying(pool.clone(), "{}").await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Empty
        );

        let status: String = sqlx::query_scalar(
            "SELECT status FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "empty");
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.rebuild_failures), (0, 0));
        let profiles: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.human_insights WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(profiles, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_transient_only_ledger_is_empty_without_model_call(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact_as(
            &pool,
            user,
            "在煮面",
            "lifestyle",
            "observed_behavior",
            "transient",
        )
        .await;
        seed_claim(&pool, user).await;

        // expect(0): the correct reply to such a ledger is always `{}`, so no
        // model call is spent on it.
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Empty
        );

        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.claimed_at), (0, None));
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights_events WHERE user_id = $1",
                user
            )
            .await,
            0,
            "skipped like an empty ledger: no call, no audit row"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_cross_session_transient_fact_still_calls_model(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact_as(
            &pool,
            user,
            "最近在赶版本",
            "career",
            "explicit_statement",
            "transient",
        )
        .await;
        // The prompt's transient rule admits a fact repeated across sessions.
        sqlx::query(
            "UPDATE engine.human_facts SET occurrences = 3, session_count = 2 \
             WHERE user_id = $1",
        )
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
        seed_claim(&pool, user).await;

        let (state, mock) = state_replying(pool.clone(), "{}").await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Empty
        );
        assert_eq!(mock.received_requests().await.unwrap().len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_roleplay_only_ledger_writes_only_kinks(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact_as(
            &pool,
            user,
            "喜欢扮演医生",
            "kink",
            "roleplay_expression",
            "one_off",
        )
        .await;
        seed_claim(&pool, user).await;

        // A reply that ignored the prompt's roleplay rule: kinks is the only
        // field such evidence may enter, the rest is dropped at write time.
        let reply = serde_json::json!({
            "occupation": "医生",
            "kinks": ["角色扮演中扮演医生"],
            "mental_health": "焦虑",
        });
        let (state, _mock) = state_replying(pool.clone(), &reply.to_string()).await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Ok
        );

        let (occupation, kinks, mental_health): (Option<String>, Vec<String>, Option<String>) =
            sqlx::query_as(
                "SELECT occupation, interests || personality_traits || deal_breakers || kinks, \
                        mental_health \
                 FROM engine.human_insights WHERE user_id = $1",
            )
            .bind(user)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(occupation, None);
        assert_eq!(kinks, vec!["角色扮演中扮演医生".to_string()]);
        assert_eq!(mental_health, None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_mental_health_needs_a_health_fact(pool: PgPool) {
        let (without, with) = (Uuid::new_v4(), Uuid::new_v4());
        seed_fact(&pool, without, "是后端工程师", "career").await;
        seed_fact(&pool, with, "长期失眠", "mental_health").await;

        let mock = MockServer::start().await;
        let reply = serde_json::json!({
            "occupation": "后端工程师",
            "mental_health": "长期失眠，压力大",
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-profile", "model": "p/m",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(2)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);

        for user in [without, with] {
            seed_claim(&pool, user).await;
            assert_eq!(
                rebuild_user(&state, user, token_of(&state.pool, user).await).await,
                RebuildOutcome::Ok
            );
        }
        const MH: &str = "SELECT mental_health FROM engine.human_insights WHERE user_id = $1";
        let dropped: Option<String> = sqlx::query_scalar(MH)
            .bind(without)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            dropped, None,
            "no health/mental_health fact in the ledger, nothing it could be"
        );
        let kept: Option<String> = sqlx::query_scalar(MH)
            .bind(with)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(kept.as_deref(), Some("长期失眠，压力大"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_truncated_reply_audits_finish_reason(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_claim(&pool, user).await;

        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-profile", "model": "p/m",
                "choices": [{
                    "message": {"content": "{\"interests\": [\"爬山\", \"手冲"},
                    "finish_reason": "length",
                }],
            })))
            .expect(1)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Failed
        );

        let (status, payload): (String, serde_json::Value) = sqlx::query_as(
            "SELECT status, payload FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "parse_error");
        assert_eq!(
            payload["finish_reason"].as_str(),
            Some("length"),
            "truncation is readable without the raw text: {payload}"
        );
        assert!(payload["raw"]
            .as_str()
            .unwrap()
            .starts_with("{\"interests\""));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_of_a_user_erased_mid_flight_writes_nothing(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_claim(&pool, user).await;

        let reply = serde_json::json!({"occupation": "后端工程师"});
        let (state, mock) =
            state_replying_after(pool.clone(), &reply.to_string(), Duration::from_millis(600))
                .await;
        let rebuild = tokio::spawn({
            let state = state.clone();
            async move { rebuild_user(&state, user, token_of(&state.pool, user).await).await }
        });
        // The erase lands after the model call left and before its reply does.
        while mock.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        ErasureRepo { pool: &pool }.erase_user(user).await.unwrap();

        assert_eq!(rebuild.await.unwrap(), RebuildOutcome::Empty);
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0,
            "the erased profile stays erased"
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights_events \
                 WHERE user_id = $1 AND stage = 'profile'",
                user
            )
            .await,
            0,
            "no audit row for a profile that was never written"
        );
        assert!(ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_claimed_skips_users_whose_claim_is_gone(pool: PgPool) {
        let (kept, erased) = (Uuid::new_v4(), Uuid::new_v4());
        let mut claimed = Vec::new();
        for user in [erased, kept] {
            seed_fact(&pool, user, "是后端工程师", "career").await;
            claimed.push((user, seed_claim(&pool, user).await));
        }
        ErasureRepo { pool: &pool }
            .erase_user(erased)
            .await
            .unwrap();

        // The mock allows exactly one model call: the erased user costs none.
        let reply = serde_json::json!({"occupation": "后端工程师"});
        let (state, _mock) = state_replying(pool.clone(), &reply.to_string()).await;
        assert_eq!(
            rebuild_claimed(&state, &claimed).await,
            (1, 0, 0, 1),
            "(ok, empty, failed, skipped)"
        );
        let profiles = "SELECT count(*) FROM engine.human_insights WHERE user_id = $1";
        assert_eq!(count(&pool, profiles, kept).await, 1);
        assert_eq!(count(&pool, profiles, erased).await, 0);
    }

    /// A rebuild whose claim was released and taken again while its model
    /// call was out writes nothing and settles nothing: the newer claim owns
    /// the user (spec 2026-11-10-row-deletion §5.2).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_rebuild_outliving_its_claim_writes_and_settles_nothing(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        let first = seed_claim(&pool, user).await;

        let reply = serde_json::json!({"occupation": "后端工程师"});
        let (state, mock) =
            state_replying_after(pool.clone(), &reply.to_string(), Duration::from_millis(600))
                .await;
        let rebuild = tokio::spawn({
            let state = state.clone();
            async move { rebuild_user(&state, user, first).await }
        });
        while mock.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // While the reply is out: the claim is released (as a deleted fact
        // does) and another worker takes it.
        sqlx::query(
            "UPDATE engine.human_profile_state \
                SET claimed_at = NULL, pending_facts = pending_facts + 1 \
              WHERE user_id = $1",
        )
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
        let second = ProfileStateRepo { pool: &pool }
            .claim(user, Duration::from_secs(600))
            .await
            .unwrap()
            .expect("re-claimed");

        assert_eq!(rebuild.await.unwrap(), RebuildOutcome::Empty);
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0,
            "the stale rebuild wrote no profile"
        );
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s.claimed_at, Some(second), "the newer claim stands");
        assert_eq!(s.pending_facts, 2, "and its count was not zeroed");
        assert!(s.last_rebuilt_at.is_none());
    }

    // ── A ledger that supports no profile clears it (spec 2026-11-10-row-
    //    deletion §5.4) ──

    /// A profile written a day ago, with one field set.
    async fn seed_profile(pool: &PgPool, user_id: Uuid) {
        eros_engine_store::human_insight::HumanInsightRepo { pool }
            .replace_profile(
                user_id,
                &crate::pipeline::profile_rebuild::project_profile(
                    &serde_json::json!({"occupation": "后端工程师", "interests": ["爬山"]}),
                ),
            )
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.human_insights SET updated_at = now() - interval '1 day' \
             WHERE user_id = $1",
        )
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// (occupation, interests, updated within the last minute).
    async fn profile_now(pool: &PgPool, user_id: Uuid) -> (Option<String>, Vec<String>, bool) {
        sqlx::query_as(
            "SELECT occupation, interests, updated_at > now() - interval '1 minute' \
             FROM engine.human_insights WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emptied_ledger_clears_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_profile(&pool, user).await;
        let token = seed_claim(&pool, user).await;
        let state = crate::routes::companion::test_state(pool.clone());

        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Empty
        );
        assert_eq!(profile_now(&pool, user).await, (None, vec![], true));
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.claimed_at), (0, None));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_transient_only_ledger_clears_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_profile(&pool, user).await;
        seed_fact_as(
            &pool,
            user,
            "今天有点累",
            "lifestyle",
            "explicit_self_report",
            "transient",
        )
        .await;
        let token = seed_claim(&pool, user).await;
        let state = crate::routes::companion::test_state(pool.clone());

        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Empty
        );
        assert_eq!(profile_now(&pool, user).await, (None, vec![], true));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_projection_clears_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_profile(&pool, user).await;
        seed_fact(&pool, user, "今天心情一般", "lifestyle").await;
        let token = seed_claim(&pool, user).await;
        let (state, _mock) = state_replying(pool.clone(), "{}").await;

        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Empty
        );
        assert_eq!(profile_now(&pool, user).await, (None, vec![], true));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn clearing_never_creates_a_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        let token = seed_claim(&pool, user).await;
        let state = crate::routes::companion::test_state(pool.clone());

        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Empty
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0
        );
    }

    /// A failed call or an unreadable reply says nothing about the ledger:
    /// the profile stays.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_or_unreadable_reply_keeps_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_profile(&pool, user).await;
        seed_fact(&pool, user, "是后端工程师", "career").await;

        let token = seed_claim(&pool, user).await;
        let (state, _mock) = state_replying(pool.clone(), "抱歉，我无法完成这个请求。").await;
        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Failed
        );
        assert_eq!(
            profile_now(&pool, user).await,
            (Some("后端工程师".into()), vec!["爬山".into()], false)
        );

        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);
        let token = ProfileStateRepo { pool: &pool }
            .claim(user, Duration::ZERO)
            .await
            .unwrap()
            .expect("claimed");
        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Failed
        );
        assert_eq!(
            profile_now(&pool, user).await,
            (Some("后端工程师".into()), vec!["爬山".into()], false)
        );
    }

    /// The model refused for good: a rebuild owed to a deleted fact that
    /// strikes out clears the profile rather than leave the fact in it; any
    /// other strike-out keeps the profile, as before.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_due_rebuild_that_strikes_out_clears_the_profile(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);
        let strike = eros_engine_store::profile_state::MAX_REBUILD_FAILURES - 1;
        let (due, plain) = (Uuid::new_v4(), Uuid::new_v4());
        for user in [due, plain] {
            seed_profile(&pool, user).await;
            seed_fact(&pool, user, "是后端工程师", "career").await;
            sqlx::query(
                "INSERT INTO engine.human_profile_state \
                    (user_id, pending_facts, last_fact_at, rebuild_failures, rebuild_due) \
                 VALUES ($1, 1, now(), $2, $3)",
            )
            .bind(user)
            .bind(strike)
            .bind(user == due)
            .execute(&pool)
            .await
            .unwrap();
            let token = ProfileStateRepo { pool: &pool }
                .claim(user, Duration::from_secs(600))
                .await
                .unwrap()
                .expect("claimed");
            assert_eq!(
                rebuild_user(&state, user, token).await,
                RebuildOutcome::Failed
            );
            let s = ProfileStateRepo { pool: &pool }
                .load(user)
                .await
                .unwrap()
                .unwrap();
            assert_eq!((s.pending_facts, s.rebuild_due), (0, false), "struck out");
        }
        assert_eq!(profile_now(&pool, due).await, (None, vec![], true));
        assert_eq!(
            profile_now(&pool, plain).await,
            (Some("后端工程师".into()), vec!["爬山".into()], false)
        );
    }
}
