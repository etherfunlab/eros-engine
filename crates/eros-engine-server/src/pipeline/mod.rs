// SPDX-License-Identifier: AGPL-3.0-only
//! Pipeline module — shared helpers (`compute_signals_for_session`,
//! `record_generation`) plus the chat / post-process / dreaming
//! submodules. The streaming chat entry point is `stream::run_stream`.

pub mod activity;
pub(crate) mod affinity_window;
pub mod auto_bio;
pub mod chat_queue;
pub mod dreaming;
pub(crate) mod event_script;
pub mod group;
pub mod group_director;
pub mod handlers;
pub mod life_choice;
pub mod post_process;
pub(crate) mod press_habits;
pub mod proactive;
pub(crate) mod reaction;
pub mod reasoning_call;
pub(crate) mod scene;
pub(crate) mod signal;
pub mod speech;
pub mod story;
pub mod stream;
pub(crate) mod turn;
pub(crate) mod video;
pub mod view_extraction;
pub mod voice;
pub mod wardrobe;
pub mod world;
pub(crate) mod world_pairs;
pub(crate) mod world_post;
pub mod world_town;

use eros_engine_llm::model_config::{
    ModelConfig, ACTIVITY_JUDGE_TASK, ARC_REWRITE_TASK, DREAMING_SCAN_TASK, VIEW_EXTRACTION_TASK,
};
use uuid::Uuid;

use eros_engine_core::affinity::Affinity;
use eros_engine_core::types::ConversationSignals;

use crate::error::AppError;

/// How long **any** fail-open audit write gets before it is abandoned —
/// `llm_generations` here, `chat_images_events` and `chat_vision_events` in
/// `stream.rs`. One constant for all three because they are one operation: a
/// single-row INSERT into the same Postgres, and none of them can fail a turn.
/// Two bounds for the same operation is two facts where there is one.
///
/// What a dropped write costs is not uniform, though. `chat_images_events` and
/// `chat_vision_events` lose a telemetry row and nothing else. `llm_generations`
/// loses that row AND degrades the child's `generation_id` to `NULL`, because
/// the child stores this function's return value — so the reply persists with
/// no handle back to the provider's log.
///
/// It covers the pool acquisition as well as the statement, and it is
/// deliberately far below both the pool's 5s `acquire_timeout` and any
/// LLM-sized budget (the tasks' deadlines). This is one local
/// round trip, not a network call to a provider, so an LLM-sized bound would
/// hide exactly the stall it exists to catch. With no bound at all, `sqlx` has
/// no client-side statement timeout, so an insert that HANGS — as opposed to
/// one that is refused — stalls the turn indefinitely.
///
/// **The number is what production meets, not what the arithmetic wants.**
/// 1.6.2 set it to 500ms on the reasoning that a single-row insert's p99 is
/// milliseconds, so four serial writes on a turn's critical path
/// (`chat_input_filter`, `pde_decision`, `chat_companion`,
/// `chat_output_filter`) would cost 2s rather than the 8s that 2s per write
/// allows. The per-turn arithmetic was right and the p99 was wrong: 1.6.1 at
/// 2s dropped 0 of 588 generation writes, and 1.6.2 at 500ms dropped ~9% of
/// 12,744 across every task. So this is deliberately loose. What a tight bound
/// buys is turn latency in a degraded database, which is hypothetical here;
/// what it costs is the audit row, which is measured. Raise the LOWER of the
/// two only against a reading, never against a p99 someone expects.
///
/// The failures were turn-correlated, not time-clustered — a turn that lost
/// one generation usually lost the rest of its sequence, while the affected
/// turns were scattered a minute apart. Whatever the underlying stall is
/// (pool acquisition, or the task not being polled on a shared vCPU), it is
/// per-turn and it lives above 500ms, which is all this constant needs to know.
///
/// What this does NOT do: dropping the future at the timeout does not
/// guarantee Postgres receives a `CancelRequest`, so a genuinely stuck
/// statement can keep running server-side and its connection is churned rather
/// than reused. That residual wants a server-side `statement_timeout`, which no
/// query in this codebase sets and which is a pool-wide decision — a pgvector
/// recall is legitimately slower than an audit insert, so one bound cannot
/// serve both. Bounding the caller is still strictly better than the
/// alternative: without this, the turn stalls AND the connection is stuck.
const AUDIT_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// `call` under `limit` when there is one. `Err` carries the limit that
/// elapsed.
pub(crate) async fn within<F: std::future::Future>(
    limit: Option<std::time::Duration>,
    call: F,
) -> Result<F::Output, std::time::Duration> {
    match limit {
        Some(limit) => tokio::time::timeout(limit, call).await.map_err(|_| limit),
        None => Ok(call.await),
    }
}

/// Refuse a deadline under which a job can outlive the claim it runs under,
/// which hands work still running to a second worker. A job's worst case is
/// every call it makes on one claim window, each running to its deadline.
/// `scan_claim_stale` is the relationship scan's window as the server is
/// configured. A task's default deadline is never refused.
///
/// A queued chat turn needs no entry: `chat_queue.generation_timeout` bounds
/// the whole drive, and its claim is reaped only after that.
pub(crate) fn validate_claim_bound_deadlines(
    cfg: &ModelConfig,
    scan_claim_stale: std::time::Duration,
) -> Result<(), String> {
    // (task, calls on one claim window, window, claim)
    let jobs = [
        // The scan call and the arc rewrite each get a window of their own:
        // the claim's clock restarts between them. The rewrite runs under the
        // claim in a backfill; a live scan has released it by then. A refused
        // rewrite's second call restarts the clock again.
        (
            DREAMING_SCAN_TASK,
            1,
            scan_claim_stale.as_secs(),
            "relationship scan",
        ),
        (
            ARC_REWRITE_TASK,
            1,
            scan_claim_stale.as_secs(),
            "relationship scan",
        ),
        // The jobs of a claimed batch run side by side, so one job's tries
        // are what a claim has to outlast.
        (
            story::STORY_TASK,
            world::DIRECTOR_TRIES,
            story::STORY_CLAIM_STALE.as_secs(),
            "story round",
        ),
        (
            world::WORLD_TASK,
            world::DIRECTOR_TRIES,
            world::WORLD_CLAIM_STALE.as_secs(),
            "world round",
        ),
        (
            ACTIVITY_JUDGE_TASK,
            1,
            activity::SETTLE_CLAIM_STALE_SECS as u64,
            "activity settlement",
        ),
        // A minute of the claim is kept for the writes after the call.
        (
            VIEW_EXTRACTION_TASK,
            1,
            view_extraction::CLAIM_STALE.as_secs() - 60,
            "views reader",
        ),
    ];
    for (task, calls, window, claim) in jobs {
        let value = cfg.deadline(task).as_secs();
        if Some(value) == ModelConfig::default_timeout_secs(task) {
            continue;
        }
        if value * calls >= window {
            let largest = window.saturating_sub(1) / calls;
            return Err(format!(
                "[tasks.{task}] timeout_secs = {value} does not fit the {window} s {claim} \
                 claim; the largest accepted value is {largest}"
            ));
        }
    }
    Ok(())
}

/// Whole milliseconds since `started`: the clock of a generation record.
pub(crate) fn elapsed_ms(started: std::time::Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

/// One LLM generation, as the call site knows it. Loose fields rather
/// than a `&ChatResponse`: four streaming arms never own one, and two of them
/// used to synthesise a fake with an empty `reply` purely to satisfy this
/// function's parameter.
pub(crate) struct GenerationRecord<'a> {
    pub task: &'a str,
    pub session_id: Option<Uuid>,
    pub generation_id: Option<&'a str>,
    pub model: Option<&'a str>,
    /// The model of the response, as the engine's client reports it (spec
    /// 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-
    /// five-life-events-served-model-and-card-v1-7-3-design.md §11): a
    /// non-streamed call passes what it passes as `model`; a streamed call
    /// the last model a frame of this hop named, `None` when none did.
    pub served_model: Option<&'a str>,
    pub usage: Option<&'a serde_json::Value>,
    /// From sending the attempt's request to the first frame carrying body
    /// text; `None` on a non-streamed call.
    pub first_token_ms: Option<u64>,
    /// Non-streamed call: the time of the hop that answered
    /// (`ChatResponse::duration_ms`). Streamed call: from sending the attempt's
    /// request to the end of its stream, which includes time the stream spends
    /// suspended while frames are forwarded to the client.
    pub duration_ms: Option<u64>,
}

fn column_ms(ms: u64) -> i32 {
    i32::try_from(ms).unwrap_or(i32::MAX)
}

/// Record one billable generation to `engine.llm_generations` and emit the
/// structured `openrouter: call completed` log line. Called from EVERY
/// codepath that owns an LLM response — including the world, story and
/// dreaming sweepers, for which this table is the only database record there
/// is.
///
/// **The return value is the contract.** Callers must store what comes back in
/// their own `generation_id` column, never `resp.generation_id`:
///
/// - `Some(id)` — the parent row is committed and may be referenced.
/// - `None` — upstream gave no id, or the write failed. Store `NULL`.
///
/// Fail-open by design: an audit row is recoverable from the tracing line and
/// from the provider's log, a user's reply is not. Nothing here can fail a
/// turn, and — see `AUDIT_WRITE_TIMEOUT` — nothing here can stall one either.
///
/// Token / cost fields in the log line are best-effort parses off the opaque
/// `usage` JSON — missing fields silently drop out. The row stores `usage`
/// whole and unfiltered; `OPENROUTER_USAGE_HIDDEN_KEYS` applies only on the
/// way out to clients.
pub(crate) async fn record_generation(
    pool: &sqlx::PgPool,
    rec: GenerationRecord<'_>,
) -> Option<String> {
    let usage_ref = rec.usage;
    let prompt_tokens = usage_ref
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(|v| v.as_u64());
    let completion_tokens = usage_ref
        .and_then(|u| u.get("completion_tokens"))
        .and_then(|v| v.as_u64());
    let total_tokens = usage_ref
        .and_then(|u| u.get("total_tokens"))
        .and_then(|v| v.as_u64());
    let cost = usage_ref
        .and_then(|u| u.get("cost"))
        .and_then(|v| v.as_f64());
    tracing::info!(
        task = rec.task,
        session = ?rec.session_id,
        generation_id = ?rec.generation_id,
        model = ?rec.model,
        served_model = ?rec.served_model,
        prompt_tokens = ?prompt_tokens,
        completion_tokens = ?completion_tokens,
        total_tokens = ?total_tokens,
        cost = ?cost,
        "openrouter: call completed"
    );

    let generation_id = rec.generation_id?;
    let repo = eros_engine_store::generation::LlmGenerationRepo { pool };
    let write = repo.record(eros_engine_store::generation::LlmGenerationInsert {
        generation_id,
        session_id: rec.session_id,
        task: rec.task,
        model: rec.model,
        served_model: rec.served_model,
        usage: rec.usage,
        first_token_ms: rec.first_token_ms.map(column_ms),
        duration_ms: rec.duration_ms.map(column_ms),
    });
    match tokio::time::timeout(AUDIT_WRITE_TIMEOUT, write).await {
        Ok(Ok(())) => Some(generation_id.to_string()),
        Ok(Err(e)) => {
            tracing::warn!(
                task = rec.task,
                generation_id = generation_id,
                error = %e,
                "llm_generations: audit write failed; child row will store NULL"
            );
            None
        }
        // Distinct message from the error arm: this one means the database (or
        // the pool) is slow rather than refusing, which is an operational
        // signal, not a schema one.
        Err(_) => {
            tracing::warn!(
                task = rec.task,
                generation_id = generation_id,
                timeout_ms = AUDIT_WRITE_TIMEOUT.as_millis(),
                "llm_generations: audit write timed out; child row will store NULL"
            );
            None
        }
    }
}

/// Walk forward from the first `{` and return the substring up to its
/// balanced `}`, ignoring braces inside string literals. Shared by the
/// background LLM-output parsers (dreaming memory extraction, post-process
/// affinity eval, world director) — they wrap model JSON that is sometimes
/// fenced or prose-prefixed.
pub(super) fn find_json_block(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    let start = bytes.iter().position(|&b| b == b'{')?;
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut escape = false;
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&raw[start..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether a value a model wrote holds nothing: the shell of a schema with
/// every field empty.
pub(super) fn says_nothing(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.iter().all(says_nothing),
        Value::Object(o) => o.values().all(says_nothing),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Parse an LLM reply expected to contain a JSON object of type `T`: try the
/// whole text first, then fall back to the balanced `{…}` block (via
/// `find_json_block`) for replies that fence or prose-wrap their JSON.
pub(super) fn parse_llm_json<T: serde::de::DeserializeOwned>(raw: &str) -> Option<T> {
    serde_json::from_str::<T>(raw)
        .ok()
        .or_else(|| find_json_block(raw).and_then(|b| serde_json::from_str::<T>(b).ok()))
}

/// `before` is the user row driving the turn, when one is already written: the
/// signals then cover only the user rows strictly before it, so the turn is
/// neither counted nor read as a gap of zero. Callers that compute before
/// writing anything pass `None`. Rows merged into that turn are part of it and
/// are left out too.
pub async fn compute_signals_for_session(
    pool: &sqlx::PgPool,
    session_id: Uuid,
    affinity: &Affinity,
    before: Option<Uuid>,
) -> Result<ConversationSignals, AppError> {
    // One aggregate roundtrip instead of two separate scans of the same rows.
    // Fail-open matches the previous per-query behavior: any error collapses to
    // count 0 / last_time None (→ 0.0 hours). `COUNT(*)` is never NULL;
    // `MAX(sent_at)` is NULL for an empty session.
    let (message_count, last_time): (i64, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
        "SELECT COUNT(*), MAX(c.sent_at) FROM engine.chat_messages c \
             WHERE c.session_id = $1 AND c.role = 'user' \
               AND c.channel IS NULL \
               AND ($2::uuid IS NULL OR (c.sent_at, c.id) < \
                    (SELECT a.sent_at, a.id FROM engine.chat_messages a WHERE a.id = $2)) \
               AND NOT EXISTS ( \
                    SELECT 1 FROM engine.chat_turn_queue q \
                      JOIN engine.chat_turn_queue d ON d.id = q.merged_into \
                     WHERE q.user_message_id = c.id AND d.user_message_id = $2)",
    )
    .bind(session_id)
    .bind(before)
    .fetch_one(pool)
    .await
    .unwrap_or((0, None));

    let hours_since_last_message = last_time
        .map(|t| (chrono::Utc::now() - t).num_minutes() as f64 / 60.0)
        .unwrap_or(0.0);

    let hours_since_last_ghost = affinity
        .last_ghost_at
        .map(|t| (chrono::Utc::now() - t).num_minutes() as f64 / 60.0);

    Ok(ConversationSignals {
        message_count,
        hours_since_last_message,
        ghost_streak: affinity.ghost_streak,
        hours_since_last_ghost,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;
    use uuid::Uuid;

    fn fixture_affinity(session_id: Uuid, user_id: Uuid, instance_id: Uuid) -> Affinity {
        let now = chrono::Utc::now();
        Affinity {
            id: Uuid::new_v4(),
            session_id,
            user_id,
            instance_id,
            warmth: 0.3,
            trust: 0.2,
            intrigue: 0.5,
            intimacy: 0.0,
            patience: 0.5,
            tension: 0.1,
            warmth_grade: 2,
            patience_grade: 2,
            ghost_streak: 0,
            last_ghost_at: None,
            total_ghosts: 0,
            feeling_clause: None,
            feeling_clause_at: None,
            created_at: now,
            updated_at: now,
            relationship: Default::default(),
            goodwill: 0.0,
        }
    }

    /// Seed a minimal persona_genome → persona_instance → chat_session chain so
    /// the chat_messages FK is satisfied. Returns (genome_id, instance_id, session_id).
    async fn seed_session(pool: &PgPool, user_id: Uuid) -> (Uuid, Uuid, Uuid) {
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('SignalsTest', 'sp', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id)
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (genome_id, instance_id, session_id)
    }

    /// A tip is a `user` row carrying a `tip` action, and counts like any turn.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn signals_count_includes_tip_rows(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_genome_id, instance_id, session_id) = seed_session(&pool, user_id).await;

        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) VALUES \
                 ($1, 'user', 'hi', NULL), \
                 ($1, 'user', '', '{\"action\": {\"type\": \"tip\", \"amount_usd\": 20.0}}'::jsonb)",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let aff = fixture_affinity(session_id, user_id, instance_id);
        let signals = compute_signals_for_session(&pool, session_id, &aff, None)
            .await
            .unwrap();

        assert_eq!(signals.message_count, 2, "a tip counts as a turn");
    }

    /// Pure `user` rows still count normally (baseline regression).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn signals_count_user_only_rows(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_genome_id, _instance_id, session_id) = seed_session(&pool, user_id).await;

        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', 'hello'), ($1, 'user', 'world')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let aff = fixture_affinity(session_id, user_id, _instance_id);
        let signals = compute_signals_for_session(&pool, session_id, &aff, None)
            .await
            .unwrap();

        assert_eq!(signals.message_count, 2, "two user rows must yield count 2");
    }

    /// Characterization: `hours_since_last_message` derives from the MAX(sent_at)
    /// of the user rows. Pins the MAX half of the signal before COUNT
    /// and MAX are merged into a single aggregate query (the COUNT half is
    /// already covered by `signals_count_*`).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn signals_hours_since_reflects_latest_user_row(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_genome_id, instance_id, session_id) = seed_session(&pool, user_id).await;

        // Two user rows; MAX(sent_at) = the newer one (~1h ago).
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) VALUES \
                 ($1, 'user', 'older', now() - interval '3 hours'), \
                 ($1, 'user', 'newer', now() - interval '1 hour')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let aff = fixture_affinity(session_id, user_id, instance_id);
        let signals = compute_signals_for_session(&pool, session_id, &aff, None)
            .await
            .unwrap();

        assert_eq!(signals.message_count, 2);
        assert!(
            (signals.hours_since_last_message - 1.0).abs() < 0.1,
            "hours_since_last_message must track MAX(sent_at) (~1.0), got {}",
            signals.hours_since_last_message
        );
    }

    /// With the driving row as the anchor, the signals cover only the user
    /// rows before it: the driving row itself, and a newer row a queued turn
    /// can already see, are neither counted nor the gap's end.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn signals_before_the_driving_row_skip_it_and_newer_rows(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_genome_id, instance_id, session_id) = seed_session(&pool, user_id).await;

        let mut ids = Vec::new();
        for (content, ago) in [
            ("older", "3 hours"),
            ("driving", "5 minutes"),
            ("newer", "1 minute"),
        ] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() - $3::interval) RETURNING id",
            )
            .bind(session_id)
            .bind(content)
            .bind(ago)
            .fetch_one(&pool)
            .await
            .unwrap();
            ids.push(id);
        }

        let aff = fixture_affinity(session_id, user_id, instance_id);
        let signals = compute_signals_for_session(&pool, session_id, &aff, Some(ids[1]))
            .await
            .unwrap();

        assert_eq!(signals.message_count, 1);
        assert!(
            (signals.hours_since_last_message - 3.0).abs() < 0.1,
            "the gap runs from the newest row before the driving one (~3.0), got {}",
            signals.hours_since_last_message
        );
    }

    /// A line merged into the turn is part of it: the gap still runs from the
    /// message before the burst.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn signals_skip_the_lines_of_this_turn(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_genome_id, instance_id, session_id) = seed_session(&pool, user_id).await;
        let mut queue: Vec<(Uuid, Uuid)> = Vec::new();
        for (content, ago) in [
            ("before", "2 days"),
            ("merged", "2 minutes"),
            ("driving", "1 minute"),
        ] {
            queue.push(
                sqlx::query_as(
                    "WITH m AS ( \
                       INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                       VALUES ($1, 'user', $2, now() - $3::interval) RETURNING id) \
                     INSERT INTO engine.chat_turn_queue \
                         (session_id, user_message_id, user_id, status) \
                     SELECT $1, m.id, $4, 'done' FROM m RETURNING user_message_id, id",
                )
                .bind(session_id)
                .bind(content)
                .bind(ago)
                .bind(user_id)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        sqlx::query(
            "UPDATE engine.chat_turn_queue SET status = 'merged', merged_into = $2 WHERE id = $1",
        )
        .bind(queue[1].1)
        .bind(queue[2].1)
        .execute(&pool)
        .await
        .unwrap();

        let aff = fixture_affinity(session_id, user_id, instance_id);
        let signals = compute_signals_for_session(&pool, session_id, &aff, Some(queue[2].0))
            .await
            .unwrap();
        assert_eq!(signals.message_count, 1);
        assert!(signals.hours_since_last_message > 47.0);
    }

    /// Characterization: an empty session yields count 0 and 0.0 hours (the
    /// `MAX(sent_at) IS NULL` / no-rows fail-open path). Pins the empty-session
    /// behavior before the COUNT+MAX merge.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn signals_empty_session_zero_count_zero_hours(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_genome_id, instance_id, session_id) = seed_session(&pool, user_id).await;

        let aff = fixture_affinity(session_id, user_id, instance_id);
        let signals = compute_signals_for_session(&pool, session_id, &aff, None)
            .await
            .unwrap();

        assert_eq!(signals.message_count, 0);
        assert_eq!(signals.hours_since_last_message, 0.0);
    }

    /// `channel`-marked rows (e.g. `product_qa`) are out-of-character asides,
    /// not companion conversation — they must not count toward the signal.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn signals_exclude_channel_marked_rows(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_genome_id, instance_id, session_id) = seed_session(&pool, user_id).await;

        for (role, channel) in [("user", None::<&str>), ("user", Some("product_qa"))] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, channel) \
                 VALUES ($1, $2, 'x', $3)",
            )
            .bind(session_id)
            .bind(role)
            .bind(channel)
            .execute(&pool)
            .await
            .unwrap();
        }

        let aff = fixture_affinity(session_id, user_id, instance_id);
        let signals = compute_signals_for_session(&pool, session_id, &aff, None)
            .await
            .unwrap();

        assert_eq!(signals.message_count, 1); // the product_qa question doesn't count
    }

    #[test]
    fn find_json_block_balanced_with_string_braces() {
        let raw = r#"prefix {"a": "b}c", "d": 1} trailing"#;
        let block = super::find_json_block(raw).unwrap();
        let v: serde_json::Value = serde_json::from_str(block).unwrap();
        assert_eq!(v["a"], "b}c");
        assert_eq!(v["d"], 1);
    }

    #[test]
    fn find_json_block_returns_none_when_no_object() {
        assert!(super::find_json_block("no json here").is_none());
    }

    #[test]
    fn find_json_block_balanced_with_nested_object() {
        let raw = r#"prefix {"a":"b}c","d":{"e":1}} trailing"#;
        let block = super::find_json_block(raw).unwrap();
        let v: serde_json::Value = serde_json::from_str(block).unwrap();
        assert_eq!(v["a"], "b}c");
        assert_eq!(v["d"]["e"], 1);
    }

    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct ParseProbe {
        verdict: String,
        score: i32,
    }

    #[test]
    fn parse_llm_json_accepts_pure_json() {
        let raw = r#"{"verdict":"pass","score":3}"#;
        let parsed: ParseProbe = super::parse_llm_json(raw).unwrap();
        assert_eq!(
            parsed,
            ParseProbe {
                verdict: "pass".into(),
                score: 3
            }
        );
    }

    #[test]
    fn parse_llm_json_falls_back_to_embedded_block() {
        let raw = "Sure! Here is the result:\n```json\n{\"verdict\":\"fail\",\"score\":-2}\n```\nHope that helps.";
        let parsed: ParseProbe = super::parse_llm_json(raw).unwrap();
        assert_eq!(
            parsed,
            ParseProbe {
                verdict: "fail".into(),
                score: -2
            }
        );
    }

    #[test]
    fn parse_llm_json_none_when_no_json() {
        assert!(super::parse_llm_json::<ParseProbe>("no json here").is_none());
    }

    #[test]
    fn parse_llm_json_none_when_shape_mismatch() {
        // Valid JSON block, wrong shape: the fallback must also fail typed.
        assert!(super::parse_llm_json::<ParseProbe>(r#"prose {"other": 1} prose"#).is_none());
    }
}

#[cfg(test)]
mod generation_record_tests {
    use super::*;
    use sqlx::PgPool;
    use uuid::Uuid;

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn records_the_row_and_returns_the_id(pool: PgPool) {
        let usage = serde_json::json!({ "cost": 0.002 });
        let out = record_generation(
            &pool,
            GenerationRecord {
                task: "pde_decision",
                session_id: None,
                generation_id: Some("gen-1"),
                model: Some("m"),
                served_model: Some("s"),
                usage: Some(&usage),
                first_token_ms: None,
                duration_ms: None,
            },
        )
        .await;
        assert_eq!(out.as_deref(), Some("gen-1"));

        let task: String = sqlx::query_scalar(
            "SELECT task FROM engine.llm_generations WHERE generation_id = 'gen-1'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(task, "pde_decision");
    }

    /// No id from upstream ⇒ no row, no query, and the caller stores NULL.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn returns_none_and_writes_nothing_when_upstream_gave_no_id(pool: PgPool) {
        let out = record_generation(
            &pool,
            GenerationRecord {
                task: "chat_vision",
                session_id: None,
                generation_id: None,
                model: Some("m"),
                served_model: Some("s"),
                usage: None,
                first_token_ms: None,
                duration_ms: None,
            },
        )
        .await;
        assert!(out.is_none());

        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.llm_generations")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }

    /// Fail-open: a parent write that cannot land degrades to `None` so the
    /// child row stores NULL and the turn survives. Forced here by pointing at
    /// a session id that does not exist, which the table's own FK rejects.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn degrades_to_none_when_the_write_fails(pool: PgPool) {
        let out = record_generation(
            &pool,
            GenerationRecord {
                task: "chat_companion",
                session_id: Some(Uuid::new_v4()), // no such session
                generation_id: Some("gen-doomed"),
                model: None,
                served_model: None,
                usage: None,
                first_token_ms: None,
                duration_ms: None,
            },
        )
        .await;
        assert!(
            out.is_none(),
            "a failed parent write must degrade, not panic"
        );

        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.llm_generations")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }
}

#[cfg(test)]
mod claim_deadline_tests {
    use super::*;
    use std::time::Duration;

    fn with_deadline(task: &str, secs: u64) -> ModelConfig {
        ModelConfig::from_toml_str(&format!(
            "[tasks.{task}]\nmodel = \"p/m\"\ntimeout_secs = {secs}\n"
        ))
        .unwrap()
    }

    const SCAN_STALE: Duration = Duration::from_secs(600);

    fn refusal(task: &str, secs: u64) -> String {
        validate_claim_bound_deadlines(&with_deadline(task, secs), SCAN_STALE).unwrap_err()
    }

    #[track_caller]
    fn accepts(task: &str, secs: u64) {
        assert_eq!(
            validate_claim_bound_deadlines(&with_deadline(task, secs), SCAN_STALE),
            Ok(()),
            "{task} = {secs}"
        );
    }

    #[test]
    fn default_deadlines_fit_every_claim() {
        let cfg = ModelConfig::from_toml_str("").unwrap();
        assert_eq!(validate_claim_bound_deadlines(&cfg, SCAN_STALE), Ok(()));
        // A window shorter than a default does not refuse an unset deadline.
        let short = Duration::from_secs(60);
        assert_eq!(validate_claim_bound_deadlines(&cfg, short), Ok(()));
    }

    /// The scan call and the arc rewrite each fit the 600 s window alone.
    #[test]
    fn a_scan_deadline_past_its_claim_refuses_boot() {
        for task in ["dreaming_scan", "arc_rewrite"] {
            let err = refusal(task, 600);
            for part in [format!("[tasks.{task}]"), "600 s".into(), "599".into()] {
                assert!(err.contains(&part), "{part}: {err}");
            }
            accepts(task, 480);
            accepts(task, 599);
        }
    }

    #[test]
    fn the_scan_window_is_the_configured_one() {
        let window = Duration::from_secs(300);
        for task in ["dreaming_scan", "arc_rewrite"] {
            let err =
                validate_claim_bound_deadlines(&with_deadline(task, 300), window).unwrap_err();
            for part in [format!("[tasks.{task}]"), "300 s".into(), "299".into()] {
                assert!(err.contains(&part), "{part}: {err}");
            }
            assert_eq!(
                validate_claim_bound_deadlines(&with_deadline(task, 299), window),
                Ok(())
            );
        }
    }

    /// One round, two tries, inside 1800 s.
    #[test]
    fn a_director_deadline_that_overruns_a_rounds_claim_refuses_boot() {
        for task in ["world_stories_director", "world_director"] {
            let err = refusal(task, 900);
            for part in [&format!("[tasks.{task}]"), "900", "1800", "899"] {
                assert!(err.contains(part), "{part}: {err}");
            }
            accepts(task, 899);
        }
    }

    #[test]
    fn a_view_extraction_deadline_past_its_claim_refuses_boot() {
        let err = refusal("view_extraction", 540);
        for part in ["[tasks.view_extraction]", "540 s", "539"] {
            assert!(err.contains(part), "{part}: {err}");
        }
        accepts("view_extraction", 539);
    }

    #[test]
    fn an_activity_judge_deadline_past_the_settlement_takeover_refuses_boot() {
        let err = refusal("activity_judge", 120);
        for part in ["[tasks.activity_judge]", "120", "119"] {
            assert!(err.contains(part), "{part}: {err}");
        }
        accepts("activity_judge", 119);
    }
}
