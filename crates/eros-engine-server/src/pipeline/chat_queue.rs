// SPDX-License-Identifier: AGPL-3.0-only
//! Chat-queue worker: drives enqueued async turns through `run_stream`.
//!
//! Spec: docs/superpowers/specs/2026-08-20-async-chat-endpoint-design.md §6.
//! Fifth boot-time sweeper. Strict per-session LIFO via
//! `ChatQueueRepo::claim_next`; per-session serialization comes from the
//! claim query's in-flight guard, NOT from any in-process lock. Wakes on
//! `state.chat_queue_notify` (enqueue nudge, turn-completion nudge) with the
//! interval tick as the correctness backstop (missed notifies, stale claims,
//! restarts). A stop aborts the turns this worker is driving and puts their
//! claims back for another instance (spec 2026-12-28-group-user-reaction-and-
//! claims-released-on-stop-design.md §2).

use std::collections::HashMap;
use std::sync::Arc;

use futures_util::StreamExt;
use tokio::sync::Semaphore;
use uuid::Uuid;

use eros_engine_store::chat::ChatRepo;
use eros_engine_store::chat_queue::{ChatQueueRepo, ClaimedTurn};

use crate::pipeline::stream::{run_stream_with, PersistedUserMessage, ProtocolFrame};
use crate::routes::companion_async::QueuedTurnParams;
use crate::routes::companion_stream::{AffinityScopeDto, UserActionDto};
use crate::state::AppState;

#[derive(Debug)]
pub(crate) enum TurnOutcome {
    Success,
    Failure(String),
    /// The turn can never be served, so no retry is attempted: terminal in
    /// any settle mode (spec 2026-10-08 §9.2).
    Unservable(String),
}

/// Completion rule. `run_stream` persists each logical message BEFORE its
/// `Done` frame, so any Done ⇒ history already has a served reply ⇒ retrying
/// would double-reply ⇒ Success. Zero Dones + an Error ⇒ genuine failure.
/// Zero Dones + zero Errors ⇒ ghost turn ⇒ Success (a silent companion is a
/// completed turn).
pub(crate) fn classify_outcome(done_frames: usize, last_error: Option<String>) -> TurnOutcome {
    if done_frames > 0 {
        return TurnOutcome::Success;
    }
    match last_error {
        Some(msg) => TurnOutcome::Failure(msg),
        None => TurnOutcome::Success,
    }
}

/// What a claim released by a stopping process says in `last_error`.
pub(crate) const RELEASED_AT_SHUTDOWN: &str = "released at shutdown";

/// The turns this process's worker has claimed and is driving: the drive
/// tasks, and the claim each one holds — the queue row and the attempt it was
/// claimed on.
#[derive(Default)]
pub(crate) struct InFlight {
    tasks: tokio::task::JoinSet<()>,
    claims: HashMap<tokio::task::Id, (Uuid, i32)>,
}

impl InFlight {
    /// Forget the drives that have ended.
    fn reap(&mut self) {
        while let Some(ended) = self.tasks.try_join_next_with_id() {
            let task = match ended {
                Ok((task, ())) => task,
                Err(e) => e.id(),
            };
            self.claims.remove(&task);
        }
    }
}

/// Abort every drive, wait for the tasks to end, and put back the claims of
/// the ones the abort cut short. Abort comes first so this process cannot
/// persist a reply after another instance has claimed the turn; a reply
/// persisted before the abort is caught by the next claimer's replay guard.
/// A drive that ended on its own has settled its row, and one that panicked
/// is left to the stale window, as it is without a stop. A row that went back
/// and was claimed again while this ran is on a later attempt, so it is not
/// touched. Returns how many claims went back.
pub(crate) async fn release_in_flight(state: &AppState, mut in_flight: InFlight) -> u64 {
    in_flight.tasks.abort_all();
    let mut cut = Vec::new();
    while let Some(ended) = in_flight.tasks.join_next_with_id().await {
        if let Err(e) = ended {
            if e.is_cancelled() {
                cut.extend(in_flight.claims.get(&e.id()));
            }
        }
    }
    match (ChatQueueRepo { pool: &state.pool })
        .release_claimed(&cut, RELEASED_AT_SHUTDOWN)
        .await
    {
        Ok(released) => released,
        Err(e) => {
            tracing::warn!("chat-queue: releasing claims at shutdown failed: {e}");
            0
        }
    }
}

/// Run until `stop` changes or its sender is gone, then release what is in
/// flight. Spawn once at server startup; returns immediately when disabled,
/// mirroring the other sweepers.
pub async fn worker(state: AppState, mut stop: tokio::sync::watch::Receiver<bool>) {
    let cfg = state.config.chat_queue.clone();
    if cfg.disabled {
        tracing::info!("chat-queue worker disabled (CHAT_QUEUE_DISABLED)");
        return;
    }
    tracing::info!(?cfg, "chat-queue worker starting");
    let sem = Arc::new(Semaphore::new(cfg.concurrency));
    let mut tick = tokio::time::interval(cfg.tick);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut in_flight = InFlight::default();
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = state.chat_queue_notify.notified() => {}
            _ = stop.changed() => break,
        }
        if let Err(e) = drain_once(&state, &sem, &mut in_flight).await {
            tracing::warn!("chat-queue drain failed: {e}");
        }
    }
    let released = release_in_flight(&state, in_flight).await;
    if released > 0 {
        tracing::info!(released, "chat-queue: claims released at shutdown");
    }
}

/// One pass: reap stale claims, then claim-and-spawn until the queue or the
/// concurrency budget runs dry. The drives are spawned into `in_flight`, which
/// aborts them when dropped. Factored out of `worker` for tests. Returns the
/// number of turns spawned this pass.
pub(crate) async fn drain_once(
    state: &AppState,
    sem: &Arc<Semaphore>,
    in_flight: &mut InFlight,
) -> Result<usize, sqlx::Error> {
    in_flight.reap();
    let cfg = &state.config.chat_queue;
    let repo = ChatQueueRepo { pool: &state.pool };
    // Reap BEFORE claiming: a stale claim blocks its whole session in
    // claim_next's in-flight guard. The threshold is generation_timeout +
    // claim_stale, NOT claim_stale alone: a live drive legitimately holds its
    // claim for up to generation_timeout, and reaping inside that window
    // releases a turn whose original drive is still running — a second claim
    // then drives it concurrently and the two ladders overwrite each other.
    // claim_stale is the grace AFTER the generation deadline.
    let reaped = repo
        .reap_stale(
            cfg.generation_timeout + cfg.claim_stale,
            cfg.max_attempts,
            FAILURE_NOTICE,
        )
        .await?;
    for t in &reaped {
        tracing::warn!(
            queue_id = %t.queue_id,
            session_id = %t.session_id,
            "chat-queue: stale exhausted claim reaped to failed"
        );
    }
    let mut spawned = 0;
    loop {
        let Ok(permit) = Arc::clone(sem).try_acquire_owned() else {
            break; // concurrency budget exhausted; next wake resumes
        };
        match repo.claim_next().await? {
            Some(turn) => {
                let st = state.clone();
                let claim = (turn.queue_id, turn.attempts);
                let task = in_flight.tasks.spawn(async move {
                    let _permit = permit;
                    process_turn(st, turn).await;
                });
                in_flight.claims.insert(task.id(), claim);
                spawned += 1;
            }
            None => {
                drop(permit);
                break;
            }
        }
    }
    Ok(spawned)
}

/// The terminal-failure signal a Realtime consumer can see (spec §6):
/// role='system_error', the role the old async path once produced.
const FAILURE_NOTICE: &str = "AI 回复失败，请稍后再试";

/// Who is settling decides what a failure means (spec §6): the worker ladder
/// retries up to max_attempts; a handler-driven stream turn gets exactly one
/// attempt — its user saw the Error frame and will resend, so a background
/// retry would race that resend into a double reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettleMode {
    Ladder,
    TerminalOnFailure,
}

async fn process_turn(state: AppState, turn: ClaimedTurn) {
    let cfg = state.config.chat_queue.clone();
    let outcome =
        match tokio::time::timeout(cfg.generation_timeout, drive_turn(&state, &turn, None)).await {
            Ok(o) => o,
            Err(_) => TurnOutcome::Failure("generation timeout".into()),
        };
    settle_turn(&state, &turn, outcome, SettleMode::Ladder).await;
    // This session may have a next stacked turn — wake the loop now rather
    // than waiting out a tick.
    state.chat_queue_notify.notify_one();
}

/// Apply the completion ladder to a driven turn. Before going terminal,
/// re-check the served guard: a generation timeout can win the race against a
/// reply that persisted moments earlier (its Done frame never tallied), and
/// marking that turn `failed` would pair a served reply with a spurious
/// `system_error` row. A guard error falls through to the failure path — the
/// pre-fix behavior. The `mode` decides what a Failure means: `Ladder`
/// retries until `max_attempts`, `TerminalOnFailure` goes terminal on the
/// first failure (spec §6).
pub(crate) async fn settle_turn(
    state: &AppState,
    turn: &ClaimedTurn,
    outcome: TurnOutcome,
    mode: SettleMode,
) {
    let cfg = &state.config.chat_queue;
    let repo = ChatQueueRepo { pool: &state.pool };
    let res = match outcome {
        TurnOutcome::Success => repo.mark_done(turn.queue_id).await,
        TurnOutcome::Unservable(msg) => {
            repo.mark_failed_with_notice(turn.queue_id, &msg, FAILURE_NOTICE)
                .await
        }
        TurnOutcome::Failure(msg) => {
            let terminal =
                mode == SettleMode::TerminalOnFailure || turn.attempts >= cfg.max_attempts;
            if terminal {
                if matches!(
                    turn_already_served(state, turn.user_message_id).await,
                    Ok(true)
                ) {
                    repo.mark_done(turn.queue_id).await
                } else {
                    repo.mark_failed_with_notice(turn.queue_id, &msg, FAILURE_NOTICE)
                        .await
                }
            } else {
                repo.release(turn.queue_id, &msg).await
            }
        }
    };
    if let Err(e) = res {
        tracing::warn!(queue_id = %turn.queue_id, "chat-queue: ladder update failed: {e}");
    }
}

/// True when the driving user row already has a persisted assistant reply, or
/// was deliberately ghosted — either way the turn is complete and must not be
/// driven (or failed) again.
async fn turn_already_served(state: &AppState, user_message_id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM engine.chat_messages \
                        WHERE user_message_id = $1 AND role = 'assistant') \
             OR COALESCE((SELECT ghost_decision FROM engine.chat_messages \
                          WHERE id = $1), false)",
    )
    .bind(user_message_id)
    .fetch_one(&state.pool)
    .await
}

/// Drive `run_stream` to exhaustion for an already-built turn: tally the
/// Done/Error frames, forward every frame to the optional tap, classify.
/// The worker's `drive_turn` rebuilds its turn from the queue row and
/// delegates here; the stream handler calls this directly with what the
/// request already resolved — no extra DB round trips (spec §9 PR B).
pub(crate) async fn drive_to_exhaustion(
    state: Arc<AppState>,
    user_msg: PersistedUserMessage,
    persona: Option<eros_engine_core::persona::CompanionPersona>,
    tap: Option<tokio::sync::mpsc::UnboundedSender<ProtocolFrame>>,
    byok: Option<Arc<crate::byok::ByokTurn>>,
) -> TurnOutcome {
    let stream = run_stream_with(state, user_msg, persona, byok);
    futures_util::pin_mut!(stream);
    let mut done_frames = 0usize;
    let mut last_error: Option<String> = None;
    while let Some(frame) = stream.next().await {
        match &frame {
            ProtocolFrame::Done { .. } => done_frames += 1,
            ProtocolFrame::Error { message, .. } => last_error = Some(message.clone()),
            _ => {}
        }
        // The tap is an observer: a dropped receiver (client gone) must
        // never stop or slow the drive (spec §3).
        if let Some(tx) = &tap {
            let _ = tx.send(frame);
        }
    }
    classify_outcome(done_frames, last_error)
}

/// Rebuild the turn from the queue row + message row and drive `run_stream`
/// to exhaustion, forwarding every frame to the optional tap (frames are
/// discarded when no tap is attached). Persistence, PDE, filters, ghosting
/// and post-process all live inside the generator already (spec §6
/// Execution).
async fn drive_turn(
    state: &AppState,
    turn: &ClaimedTurn,
    tap: Option<tokio::sync::mpsc::UnboundedSender<ProtocolFrame>>,
) -> TurnOutcome {
    let chat_repo = ChatRepo { pool: &state.pool };

    // Replay guard. `run_stream` has none of its own — the stream path's guard
    // lives in the handler, which the worker bypasses — so every re-drive of an
    // already-answered turn double-replies. Re-drives are reachable: process
    // death between `insert_assistant_batch` and `mark_done`, a `mark_done`
    // error (logged and swallowed) leaving the row claimed until the reaper
    // releases it, a generation timeout that dropped the Done tally. A served
    // or deliberately ghosted driving row IS a completed turn.
    match turn_already_served(state, turn.user_message_id).await {
        Ok(true) => {
            tracing::info!(
                queue_id = %turn.queue_id,
                user_message_id = %turn.user_message_id,
                "chat-queue: turn already answered — skipping re-drive"
            );
            return TurnOutcome::Success;
        }
        Ok(false) => {}
        Err(e) => return TurnOutcome::Failure(format!("replay guard failed: {e}")),
    }

    let row: Option<(String, Option<Uuid>, String, bool)> = match sqlx::query_as(
        "SELECT m.content, s.instance_id, s.channel, COALESCE(pi.byoc_key IS NOT NULL, false) \
         FROM engine.chat_messages m JOIN engine.chat_sessions s ON s.id = m.session_id \
         LEFT JOIN engine.persona_instances pi ON pi.id = s.instance_id \
         WHERE m.id = $1",
    )
    .bind(turn.user_message_id)
    .fetch_optional(&state.pool)
    .await
    {
        Ok(r) => r,
        Err(e) => return TurnOutcome::Failure(format!("turn load failed: {e}")),
    };
    // A group turn has one attempt, run by its stream handler; a released claim
    // is settled, never re-driven as a 1:1 turn (spec 2026-10-12 group chat §5.7).
    if matches!(&row, Some((_, _, channel, _)) if channel == "group") {
        return TurnOutcome::Unservable("group_turn_not_redriven".into());
    }
    // A BYOC turn's card lived only in the memory of the drive that died, and
    // there is no character to fall back to (spec 2026-10-16-byoc §9).
    if matches!(&row, Some((_, _, _, true))) {
        return TurnOutcome::Unservable("byoc_unavailable".into());
    }
    let Some((content, Some(instance_id), _, _)) = row else {
        return TurnOutcome::Failure("user message or instance_id missing".into());
    };
    // A burst is one user message to everything the turn runs (spec
    // 2026-12-27-async-burst-merge-design.md §5.1).
    let content = if turn.lines.is_empty() {
        content
    } else {
        turn.lines.join("\n")
    };

    // A malformed blob silently re-drives a gift / image turn as plain text,
    // so say so in the log rather than swallowing the error.
    let params: QueuedTurnParams = match turn.params.clone() {
        Some(v) => serde_json::from_value(v).unwrap_or_else(|e| {
            tracing::warn!(
                queue_id = %turn.queue_id,
                "chat-queue: unreadable params blob, driving as a plain turn: {e}"
            );
            QueuedTurnParams::default()
        }),
        None => QueuedTurnParams::default(),
    };
    // A BYOK turn's configuration lived only in the memory of the drive
    // that died (spec 2026-10-08 §9.2).
    if params.byok.is_some_and(|b| !b.fallback_to_platform) {
        return TurnOutcome::Unservable("byok_unavailable".into());
    }
    // Re-run the pure validators the endpoint already ran; they cannot fail
    // here on rows the endpoint accepted, and a defensive failure just means
    // empty traits / no audit.
    let prompt_traits = crate::routes::companion::validate_prompt_traits(
        params.prompt_traits.as_deref().unwrap_or(&[]),
    )
    .unwrap_or_default();
    let audit =
        crate::routes::companion::validate_llm_audit(params.audit.clone()).unwrap_or_default();

    // Spec §9: an older-than-latest driving message must see everything that
    // landed after it, so history is always the most recent window. A quote
    // only adds the [quote] block on top of it.
    let quote = match crate::routes::companion_stream::resolve_quote(
        &chat_repo,
        turn.session_id,
        params.reply_to_message_id,
    )
    .await
    {
        Ok(q) => q,
        Err(e) => return TurnOutcome::Failure(format!("quote resolve failed: {e}")),
    };

    let user_msg = PersistedUserMessage {
        user_message_id: turn.user_message_id,
        session_id: turn.session_id,
        user_id: turn.user_id,
        instance_id,
        content,
        prompt_traits,
        audit,
        tier: params.tier.clone(),
        memory_scope: params.memory_scope.unwrap_or_default(),
        affinity_scope: params
            .affinity_scope
            .as_ref()
            .map(AffinityScopeDto::resolve)
            .unwrap_or_default(),
        image_url: params.image_url.clone(),
        image: params.image.clone(),
        quote,
        user_locale: params.user_locale(),
        user_gender: params.user_gender,
        // Validated at enqueue; a params row that no longer converts runs as
        // a plain turn rather than failing it.
        action: params.action.as_ref().and_then(|a| a.to_core().ok()),
        outfit: params.outfit.clone(),
        fkk: params.action.as_ref().is_some_and(UserActionDto::fkk),
        web_search: params.web_search,
    };

    drive_to_exhaustion(Arc::new(state.clone()), user_msg, None, tap, None).await
}

#[cfg(test)]
mod outcome_tests {
    use super::*;

    #[test]
    fn done_frames_mean_success_even_with_a_trailing_error() {
        assert!(matches!(classify_outcome(1, None), TurnOutcome::Success));
        assert!(matches!(
            classify_outcome(1, Some("upstream died".into())),
            TurnOutcome::Success
        ));
    }

    #[test]
    fn error_without_done_is_failure() {
        let TurnOutcome::Failure(msg) = classify_outcome(0, Some("upstream 500".into())) else {
            panic!("expected Failure");
        };
        assert_eq!(msg, "upstream 500");
    }

    #[test]
    fn no_done_no_error_is_a_ghost_and_a_success() {
        assert!(matches!(classify_outcome(0, None), TurnOutcome::Success));
    }
}

#[cfg(test)]
mod worker_tests {
    use super::*;
    use crate::routes::companion::testutil::seed_persona_instance;
    use eros_engine_store::chat_queue::{ChatQueueRepo, EnqueueOutcome};
    use sqlx::PgPool;
    use uuid::Uuid;
    use wiremock::matchers::path as wm_path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn wait_for_status(pool: &PgPool, queue_id: Uuid, wanted: &[&str]) -> String {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let s: String =
                    sqlx::query_scalar("SELECT status FROM engine.chat_turn_queue WHERE id = $1")
                        .bind(queue_id)
                        .fetch_one(pool)
                        .await
                        .unwrap();
                if wanted.contains(&s.as_str()) {
                    return s;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("turn should reach a terminal status")
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn worker_settles_a_group_turn_without_driving_it(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let group = crate::routes::companion::testutil::seed_group_session(&pool, user_id).await;
        let queue = eros_engine_store::chat_queue::ChatQueueRepo { pool: &pool };
        let outcome = queue
            .enqueue_user_message_claimed(
                group,
                "hi",
                "01J6666666666666666666666G",
                "user",
                None,
                user_id,
                &serde_json::json!({}),
            )
            .await
            .unwrap();
        let eros_engine_store::chat_queue::ClaimedEnqueueOutcome::Claimed {
            user_message_id,
            queue_id,
        } = outcome
        else {
            panic!("claimed");
        };
        let turn = eros_engine_store::chat_queue::ClaimedTurn {
            queue_id,
            session_id: group,
            user_message_id,
            user_id,
            attempts: 1,
            params: Some(serde_json::json!({})),
            lines: Vec::new(),
        };
        let state = crate::routes::companion::test_state(pool.clone());
        let outcome = drive_turn(&state, &turn, None).await;
        assert!(
            matches!(outcome, TurnOutcome::Unservable(ref m) if m == "group_turn_not_redriven"),
            "{outcome:?}"
        );
        settle_turn(&state, &turn, outcome, SettleMode::Ladder).await;
        let (status, notices): (String, i64) = sqlx::query_as(
            "SELECT q.status, (SELECT count(*) FROM engine.chat_messages \
                               WHERE session_id = $2 AND role = 'system_error') \
             FROM engine.chat_turn_queue q WHERE q.id = $1",
        )
        .bind(queue_id)
        .bind(group)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((status.as_str(), notices), ("failed", 1));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn drain_once_serves_an_enqueued_turn(pool: PgPool) {
        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" back\"}}],\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":2,\"total_tokens\":4},\"id\":\"gen-q\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let repo = ChatQueueRepo { pool: &pool };
        let EnqueueOutcome::Queued {
            queue_id,
            user_message_id,
        } = repo
            .enqueue_user_message(
                session_id,
                "hi",
                "01JW000000000000000000001A",
                "user",
                None,
                user_id,
                &serde_json::json!({}),
                20,
            )
            .await
            .unwrap()
        else {
            panic!("expected Queued");
        };

        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        let spawned = drain_once(&state, &sem, &mut in_flight).await.unwrap();
        assert_eq!(spawned, 1);

        let status = wait_for_status(&pool, queue_id, &["done", "failed"]).await;
        assert_eq!(status, "done");
        // Tolerant on PDE (it may ghost): if the
        // action was a reply, the assistant row must exist; a ghosted turn is
        // still done with ghost_decision on the user row.
        let assistant: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE user_message_id = $1 AND role = 'assistant'",
        )
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let ghosted: bool =
            sqlx::query_scalar("SELECT ghost_decision FROM engine.chat_messages WHERE id = $1")
                .bind(user_message_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            assistant > 0 || ghosted,
            "a done turn is either served or deliberately ghosted"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn failing_turn_releases_then_goes_terminal_with_system_error(pool: PgPool) {
        // A turn fails when it ends in `error` with no reply of any kind. With
        // no fallback phrase an exhausted chain ends in `error`, and a turn
        // whose reply is filtered persists no broken-off attempt on the way
        // there (a live one stores and sends each as a truncated reply).
        sqlx::query(
            "UPDATE engine.error_handling_config \
             SET payload = '[]'::jsonb \
             WHERE kind = 'chat_stream_failure_fallback_phrases'",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel=\"deepseek/x\"\noutput_filter=true\n\
                 [tasks.chat_output_filter]\nmodel=\"fast/m\"\nfilter_prompt=\"REWRITE\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let repo = ChatQueueRepo { pool: &pool };
        let EnqueueOutcome::Queued { queue_id, .. } = repo
            .enqueue_user_message(
                session_id,
                "在吗",
                "01JW000000000000000000002A",
                "user",
                None,
                user_id,
                &serde_json::json!({}),
                20,
            )
            .await
            .unwrap()
        else {
            panic!("expected Queued");
        };

        // Attempt 1: released back to pending with last_error recorded.
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        drain_once(&state, &sem, &mut in_flight).await.unwrap();
        let status = wait_for_status(&pool, queue_id, &["pending", "failed"]).await;
        assert_eq!(status, "pending", "attempt 1 of 3 must release, not fail");

        // Fast-forward to the final attempt and drain again → terminal.
        sqlx::query("UPDATE engine.chat_turn_queue SET attempts = 3 WHERE id = $1")
            .bind(queue_id)
            .execute(&pool)
            .await
            .unwrap();
        drain_once(&state, &sem, &mut in_flight).await.unwrap();
        let status = wait_for_status(&pool, queue_id, &["failed", "done"]).await;
        assert_eq!(status, "failed");
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'system_error'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "terminal failure must leave a system_error row");
    }

    /// Replay guard. The stream path's already-answered guard lives in the
    /// handler, which the worker bypasses entirely — so a re-drive of a turn
    /// whose reply is already persisted (worker death after
    /// `insert_assistant_batch` but before `mark_done`, a swallowed
    /// `mark_done` error, a generation
    /// timeout that dropped the Done tally) would double-reply into the
    /// session. The guard must short-circuit before any upstream call.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_whose_reply_is_already_persisted_is_not_re_driven(pool: PgPool) {
        use eros_engine_store::chat::{AssistantInsert, ChatRepo};

        // Any upstream call at all is a failure of this test; a 500 keeps a
        // regression from silently persisting a second reply.
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let repo = ChatQueueRepo { pool: &pool };
        let EnqueueOutcome::Queued {
            queue_id,
            user_message_id,
        } = repo
            .enqueue_user_message(
                session_id,
                "在吗",
                "01JW000000000000000000003A",
                "user",
                None,
                user_id,
                &serde_json::json!({}),
                20,
            )
            .await
            .unwrap()
        else {
            panic!("expected Queued");
        };

        // The reply landed; the queue row never reached `done` (crash / DB
        // blip) and the reaper handed it back as claimable.
        ChatRepo { pool: &pool }
            .insert_assistant_batch(
                session_id,
                user_message_id,
                &[AssistantInsert {
                    id: ulid::Ulid::new().into(),
                    content: "已经回过了".into(),
                    assistant_action_type: "reply".into(),
                    continues_from_message_id: None,
                    truncated: false,
                    generation_id: None,
                    filter_audit: None,
                    metadata: None,
                    llm_attempts: None,
                    gateway_errors: None,
                    speaker_session_id: None,
                }],
            )
            .await
            .unwrap();

        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        assert_eq!(drain_once(&state, &sem, &mut in_flight).await.unwrap(), 1);

        let status = wait_for_status(&pool, queue_id, &["done", "failed", "pending"]).await;
        assert_eq!(status, "done", "an already-served turn settles as done");
        assert!(
            mock.received_requests().await.unwrap().is_empty(),
            "the guard must fire before any upstream call",
        );
        let assistant: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE user_message_id = $1 AND role = 'assistant'",
        )
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(assistant, 1, "a re-drive must not append a second reply");
    }

    /// Spec §9. On the worker path the driving message is NOT the newest row
    /// in its session: a LIFO burst (and any exchange that landed while the
    /// turn waited) can bury it past `HISTORY_WINDOW` = 20. The prompt's
    /// model-facing messages come only from that window, so without a pin the
    /// model answers a message it never sees.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_old_driving_message_is_pinned_into_the_prompt(pool: PgPool) {
        use wiremock::matchers::body_string_contains;

        const DRIVING: &str = "我的暗号是 ZQ-8817";

        let mock = MockServer::start().await;
        // Judge → reply_text, so the turn is never ghosted and the chat call
        // definitely fires.
        let verdict = serde_json::json!({"action_response": null, "picture": null}).to_string();
        let judge_body = serde_json::json!({
            "id": "gj", "model": "pde/judge",
            "choices": [{"message": {"content": verdict}}],
        });
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("pde/judge"))
            .respond_with(crate::pipeline::reasoning_call::test_support::sse_completion(judge_body))
            .mount(&mock)
            .await;
        let chat_body = "data: {\"choices\":[{\"delta\":{\"content\":\"收到\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2},\"id\":\"g\",\"model\":\"deepseek/x\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("deepseek/x"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(chat_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel=\"deepseek/x\"\n\
                 [tasks.pde_decision]\nmodel=\"pde/judge\"\nfilter_prompt=\"Decide.\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let repo = ChatQueueRepo { pool: &pool };
        let EnqueueOutcome::Queued {
            queue_id,
            user_message_id,
        } = repo
            .enqueue_user_message(
                session_id,
                DRIVING,
                "01JW000000000000000000004A",
                "user",
                None,
                user_id,
                &serde_json::json!({}),
                20,
            )
            .await
            .unwrap()
        else {
            panic!("expected Queued");
        };

        // 24 rows land after it — twelve exchanges, more than the 20-row
        // window — so the driving row is no longer in `history()`'s result.
        // Explicit `sent_at` offsets keep the DESC ordering tie-free.
        for i in 0..12i64 {
            for (offset, role, content) in [
                (2 * i + 1, "user", format!("后来的提问 {i}")),
                (2 * i + 2, "assistant", format!("后来的回答 {i}")),
            ] {
                sqlx::query(
                    "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                     VALUES ($1, $2, $3, now() + make_interval(secs => $4::float8))",
                )
                .bind(session_id)
                .bind(role)
                .bind(content)
                .bind(offset as f64)
                .execute(&pool)
                .await
                .unwrap();
            }
        }
        let in_window: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (SELECT id FROM engine.chat_messages \
             WHERE session_id = $1 ORDER BY sent_at DESC LIMIT 20) w WHERE w.id = $2",
        )
        .bind(session_id)
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            in_window, 0,
            "test setup must actually evict the driving row from the window",
        );

        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        assert_eq!(drain_once(&state, &sem, &mut in_flight).await.unwrap(), 1);
        let status = wait_for_status(&pool, queue_id, &["done", "failed"]).await;
        assert_eq!(status, "done");

        let reqs = mock.received_requests().await.unwrap();
        let chat_req = reqs
            .iter()
            .find(|r| String::from_utf8_lossy(&r.body).contains("deepseek/x"))
            .expect("the chat generation call must have fired");
        let sent = String::from_utf8_lossy(&chat_req.body);
        assert!(
            sent.contains(DRIVING),
            "the driving message must reach the model even when evicted from \
             the newest-20 window; got {sent}",
        );
    }

    /// The `outfit` in a queued turn's params survives the worker and reaches
    /// the chat prompt.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_queued_turns_outfit_reaches_the_prompt(pool: PgPool) {
        use wiremock::matchers::body_string_contains;

        let mock = MockServer::start().await;
        let verdict = serde_json::json!({"action_response": null, "picture": null}).to_string();
        let judge_body = serde_json::json!({
            "id": "gj", "model": "pde/judge",
            "choices": [{"message": {"content": verdict}}],
        });
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("pde/judge"))
            .respond_with(crate::pipeline::reasoning_call::test_support::sse_completion(judge_body))
            .mount(&mock)
            .await;
        let chat_body = "data: {\"choices\":[{\"delta\":{\"content\":\"收到\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2},\"id\":\"g\",\"model\":\"deepseek/x\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("deepseek/x"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(chat_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel=\"deepseek/x\"\n\
                 [tasks.pde_decision]\nmodel=\"pde/judge\"\nfilter_prompt=\"Decide.\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let repo = ChatQueueRepo { pool: &pool };
        let EnqueueOutcome::Queued { queue_id, .. } = repo
            .enqueue_user_message(
                session_id,
                "今天穿什么",
                "01JW000000000000000000005A",
                "user",
                None,
                user_id,
                &serde_json::json!({ "outfit": "红色旗袍" }),
                20,
            )
            .await
            .unwrap()
        else {
            panic!("expected Queued");
        };

        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        assert_eq!(drain_once(&state, &sem, &mut in_flight).await.unwrap(), 1);
        let status = wait_for_status(&pool, queue_id, &["done", "failed"]).await;
        assert_eq!(status, "done");

        let reqs = mock.received_requests().await.unwrap();
        let chat_req = reqs
            .iter()
            .find(|r| String::from_utf8_lossy(&r.body).contains("deepseek/x"))
            .expect("the chat generation call must have fired");
        let body: serde_json::Value =
            serde_json::from_slice(&chat_req.body).expect("chat request body is json");
        assert!(
            body.to_string().contains("- 此刻的穿着：红色旗袍"),
            "the queued outfit must reach the chat prompt; got {body}",
        );
    }

    /// Seed a session + enqueued turn and claim it, returning the state and a
    /// ClaimedTurn pinned to its final attempt (so a Failure settles terminal).
    async fn seed_final_attempt_turn(pool: &PgPool) -> (crate::state::AppState, ClaimedTurn) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let state = crate::routes::companion::test_state(pool.clone());
        let repo = ChatQueueRepo { pool };
        let EnqueueOutcome::Queued { .. } = repo
            .enqueue_user_message(
                session_id,
                "hi",
                "01JW0000000000000000000S3T",
                "user",
                None,
                user_id,
                &serde_json::json!({}),
                20,
            )
            .await
            .unwrap()
        else {
            panic!("expected Queued");
        };
        let mut turn = repo.claim_next().await.unwrap().unwrap();
        turn.attempts = state.config.chat_queue.max_attempts;
        (state, turn)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn terminal_failure_with_persisted_reply_settles_done(pool: PgPool) {
        // The generation-timeout race: run_stream persisted the reply, the
        // timeout won before its Done frame tallied. The settle must notice
        // the served reply and go done — not pair it with a system_error.
        let (state, turn) = seed_final_attempt_turn(&pool).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, user_message_id) \
             VALUES ($1, 'assistant', 'served moments before the timeout', $2)",
        )
        .bind(turn.session_id)
        .bind(turn.user_message_id)
        .execute(&pool)
        .await
        .unwrap();

        settle_turn(
            &state,
            &turn,
            TurnOutcome::Failure("generation timeout".into()),
            SettleMode::Ladder,
        )
        .await;

        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.chat_turn_queue WHERE id = $1")
                .bind(turn.queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "done", "a served turn must never settle failed");
        let notices: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'system_error'",
        )
        .bind(turn.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(notices, 0, "no spurious failure signal next to a reply");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn terminal_failure_without_reply_goes_failed_with_one_notice(pool: PgPool) {
        let (state, turn) = seed_final_attempt_turn(&pool).await;

        settle_turn(
            &state,
            &turn,
            TurnOutcome::Failure("upstream 500".into()),
            SettleMode::Ladder,
        )
        .await;

        let (status, last_error): (String, Option<String>) =
            sqlx::query_as("SELECT status, last_error FROM engine.chat_turn_queue WHERE id = $1")
                .bind(turn.queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "failed");
        assert_eq!(last_error.as_deref(), Some("upstream 500"));
        let notices: Vec<String> = sqlx::query_scalar(
            "SELECT content FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'system_error'",
        )
        .bind(turn.session_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(notices, vec![FAILURE_NOTICE.to_string()]);
    }

    /// Happy-path mock + session + enqueued turn, ready to drive. Returns the
    /// MockServer too — dropping it would kill the mock endpoint mid-drive.
    async fn seed_driveable_turn(
        pool: &PgPool,
        client_msg_id: &str,
    ) -> (crate::state::AppState, MockServer, Uuid) {
        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" back\"}}],\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":2,\"total_tokens\":4},\"id\":\"gen-q\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let repo = ChatQueueRepo { pool };
        let EnqueueOutcome::Queued {
            user_message_id, ..
        } = repo
            .enqueue_user_message(
                session_id,
                "hi",
                client_msg_id,
                "user",
                None,
                user_id,
                &serde_json::json!({}),
                20,
            )
            .await
            .unwrap()
        else {
            panic!("expected Queued");
        };
        (state, mock, user_message_id)
    }

    async fn queue_row(
        pool: &PgPool,
        user_message_id: Uuid,
    ) -> (Uuid, String, i32, Option<String>) {
        sqlx::query_as(
            "SELECT id, status, attempts, last_error FROM engine.chat_turn_queue \
             WHERE user_message_id = $1",
        )
        .bind(user_message_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// A model that does not answer in time, so a drive is still generating
    /// when the stop arrives.
    async fn slow_model(mock: &MockServer) {
        mock.reset().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(std::time::Duration::from_secs(30))
                    .set_body_raw("data: [DONE]\n\n", "text/event-stream"),
            )
            .mount(mock)
            .await;
    }

    /// Wait until the drive has sent its request to the model.
    async fn generating(mock: &MockServer) {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while mock
                .received_requests()
                .await
                .unwrap_or_default()
                .is_empty()
            {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the drive should reach the model");
    }

    async fn stop_and_wait(
        stop: tokio::sync::watch::Sender<bool>,
        running: tokio::task::JoinHandle<()>,
    ) {
        stop.send(true).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), running)
            .await
            .expect("the worker ends without waiting for the model")
            .unwrap();
    }

    /// Spec 2026-12-28-group-user-reaction-and-claims-released-on-stop-design.md
    /// §2: a stop aborts a drive that is generating and puts the claim back,
    /// the attempt kept, with nothing written to the session.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_stop_releases_the_turn_the_worker_is_driving(pool: PgPool) {
        let (state, mock, user_message_id) =
            seed_driveable_turn(&pool, "01JW00000000000000000000S1").await;
        slow_model(&mock).await;

        let (stop, stopped) = tokio::sync::watch::channel(false);
        let running = tokio::spawn(worker(state.clone(), stopped));
        generating(&mock).await;
        stop_and_wait(stop, running).await;

        let (_, status, attempts, last_error) = queue_row(&pool, user_message_id).await;
        assert_eq!(
            (status.as_str(), attempts, last_error.as_deref()),
            ("pending", 1, Some("released at shutdown"))
        );
        let written: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE user_message_id = $1 AND role IN ('assistant', 'system_error')",
        )
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(written, 0, "no reply and no failure notice");
    }

    /// A claim this worker did not make — a turn its own request claimed,
    /// another instance's — is not the worker's to release, also when the
    /// worker has a claim of its own to put back.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_stop_leaves_claims_the_worker_does_not_hold(pool: PgPool) {
        let (_, _their_mock, their_message) =
            seed_driveable_turn(&pool, "01JW00000000000000000000S2").await;
        let theirs = ChatQueueRepo { pool: &pool }
            .claim_next()
            .await
            .unwrap()
            .unwrap();
        let (state, mock, own_message) =
            seed_driveable_turn(&pool, "01JW00000000000000000000S3").await;
        slow_model(&mock).await;

        let (stop, stopped) = tokio::sync::watch::channel(false);
        let running = tokio::spawn(worker(state.clone(), stopped));
        generating(&mock).await;
        stop_and_wait(stop, running).await;

        let (_, status, _, last_error) = queue_row(&pool, own_message).await;
        assert_eq!(
            (status.as_str(), last_error.as_deref()),
            ("pending", Some("released at shutdown")),
            "the worker's own claim went back"
        );
        let (queue_id, status, attempts, last_error) = queue_row(&pool, their_message).await;
        assert_eq!(queue_id, theirs.queue_id);
        assert_eq!(
            (status.as_str(), attempts, last_error),
            ("claimed", 1, None)
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_stop_with_nothing_in_flight_ends_the_worker(pool: PgPool) {
        let state = crate::routes::companion::test_state(pool.clone());
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let running = tokio::spawn(worker(state, stopped));
        stop.send(true).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), running)
            .await
            .expect("the worker ends")
            .unwrap();
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn drive_tap_receives_the_frame_stream(pool: PgPool) {
        let (state, _mock, _user_message_id) =
            seed_driveable_turn(&pool, "01JW00000000000000000000T1").await;
        let repo = ChatQueueRepo { pool: &pool };
        let turn = repo.claim_next().await.unwrap().unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = drive_turn(&state, &turn, Some(tx)).await;
        assert!(matches!(outcome, TurnOutcome::Success));

        let mut frames = Vec::new();
        while let Ok(f) = rx.try_recv() {
            frames.push(f);
        }
        // The PDE ghost arm (stream.rs ActionType::Ghost) yields Meta → Done →
        // final, same as a reply — so BOTH branches produce a Meta and a Done
        // and the assertions below must not be conditional on which one PDE
        // picked. Asserting both frame kinds pins "every frame is forwarded",
        // not just the tally-relevant ones.
        assert!(
            frames
                .iter()
                .any(|f| matches!(f, ProtocolFrame::Meta { .. })),
            "the turn's Meta frame must reach the tap; got {frames:?}"
        );
        assert!(
            frames.iter().any(|f| matches!(f, ProtocolFrame::Done { .. })),
            "every completed turn (reply or ghost) surfaces its Done through the tap; got {frames:?}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn drive_survives_a_dropped_tap(pool: PgPool) {
        let (state, _mock, user_message_id) =
            seed_driveable_turn(&pool, "01JW00000000000000000000T2").await;
        let repo = ChatQueueRepo { pool: &pool };
        let turn = repo.claim_next().await.unwrap().unwrap();

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<ProtocolFrame>();
        drop(rx); // client disconnected before the first frame
        let outcome = drive_turn(&state, &turn, Some(tx)).await;
        assert!(
            matches!(outcome, TurnOutcome::Success),
            "a dead tap must not stop the drive"
        );
        let assistant: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE user_message_id = $1 AND role = 'assistant'",
        )
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let ghosted: bool =
            sqlx::query_scalar("SELECT ghost_decision FROM engine.chat_messages WHERE id = $1")
                .bind(user_message_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            assistant > 0 || ghosted,
            "the turn must complete (reply or ghost) with nobody listening"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn terminal_mode_fails_a_first_attempt_failure(pool: PgPool) {
        let (state, mut turn) = seed_final_attempt_turn(&pool).await;
        turn.attempts = 1; // far below max — the mode, not the ladder, decides

        settle_turn(
            &state,
            &turn,
            TurnOutcome::Failure("upstream 500".into()),
            SettleMode::TerminalOnFailure,
        )
        .await;

        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.chat_turn_queue WHERE id = $1")
                .bind(turn.queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "failed", "stream turns get exactly one attempt");
        let notices: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'system_error'",
        )
        .bind(turn.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(notices, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn ladder_mode_still_releases_a_first_attempt_failure(pool: PgPool) {
        let (state, mut turn) = seed_final_attempt_turn(&pool).await;
        turn.attempts = 1;

        settle_turn(
            &state,
            &turn,
            TurnOutcome::Failure("upstream 500".into()),
            SettleMode::Ladder,
        )
        .await;

        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.chat_turn_queue WHERE id = $1")
                .bind(turn.queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "pending", "the worker ladder still retries");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn terminal_mode_respects_the_served_guard(pool: PgPool) {
        let (state, mut turn) = seed_final_attempt_turn(&pool).await;
        turn.attempts = 1;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, user_message_id) \
             VALUES ($1, 'assistant', 'already served', $2)",
        )
        .bind(turn.session_id)
        .bind(turn.user_message_id)
        .execute(&pool)
        .await
        .unwrap();

        settle_turn(
            &state,
            &turn,
            TurnOutcome::Failure("generation timeout".into()),
            SettleMode::TerminalOnFailure,
        )
        .await;

        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.chat_turn_queue WHERE id = $1")
                .bind(turn.queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "done");
        let notices: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'system_error'",
        )
        .bind(turn.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(notices, 0);
    }

    async fn enqueue_with_params(
        pool: &PgPool,
        params: serde_json::Value,
        client_msg_id: &str,
    ) -> (Uuid, Uuid) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        enqueue_in_session(pool, session_id, user_id, params, client_msg_id).await
    }

    /// Queue one turn in an existing session; returns (queue_id, user_message_id).
    async fn enqueue_in_session(
        pool: &PgPool,
        session_id: Uuid,
        user_id: Uuid,
        params: serde_json::Value,
        client_msg_id: &str,
    ) -> (Uuid, Uuid) {
        let EnqueueOutcome::Queued {
            queue_id,
            user_message_id,
        } = (ChatQueueRepo { pool })
            .enqueue_user_message(
                session_id,
                "hi",
                client_msg_id,
                "user",
                None,
                user_id,
                &params,
                20,
            )
            .await
            .unwrap()
        else {
            panic!("expected Queued");
        };
        (queue_id, user_message_id)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_recovered_byok_turn_without_platform_fallback_is_unservable(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&mock)
            .await;
        let (queue_id, user_message_id) = enqueue_with_params(
            &pool,
            serde_json::json!({"byok": {"fallback_to_platform": false}}),
            "01JW000000000000000000009A",
        )
        .await;
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        assert_eq!(drain_once(&state, &sem, &mut in_flight).await.unwrap(), 1);

        assert_eq!(
            wait_for_status(&pool, queue_id, &["done", "failed"]).await,
            "failed"
        );
        let last_error: Option<String> =
            sqlx::query_scalar("SELECT last_error FROM engine.chat_turn_queue WHERE id = $1")
                .bind(queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(last_error.as_deref(), Some("byok_unavailable"));
        let notices: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages m \
             JOIN engine.chat_messages u ON u.session_id = m.session_id \
             WHERE u.id = $1 AND m.role = 'system_error'",
        )
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(notices, 1, "terminal at once, with the usual notice");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_recovered_byoc_turn_is_unservable(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&mock)
            .await;
        let user_id = Uuid::new_v4();
        let (_, session_id) =
            crate::routes::companion::testutil::seed_byoc_session(&pool, user_id).await;
        let (queue_id, user_message_id) = enqueue_in_session(
            &pool,
            session_id,
            user_id,
            serde_json::json!({}),
            "01JW000000000000000000009C",
        )
        .await;
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        assert_eq!(drain_once(&state, &sem, &mut in_flight).await.unwrap(), 1);

        assert_eq!(
            wait_for_status(&pool, queue_id, &["done", "failed"]).await,
            "failed"
        );
        let last_error: Option<String> =
            sqlx::query_scalar("SELECT last_error FROM engine.chat_turn_queue WHERE id = $1")
                .bind(queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(last_error.as_deref(), Some("byoc_unavailable"));
        let notices: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages m \
             JOIN engine.chat_messages u ON u.session_id = m.session_id \
             WHERE u.id = $1 AND m.role = 'system_error'",
        )
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(notices, 1, "terminal at once, with the usual notice");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_recovered_byok_turn_with_platform_fallback_is_served_by_the_platform(pool: PgPool) {
        let mock = MockServer::start().await;
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"platform reply\"}}],\"id\":\"gen-rec\",\"model\":\"primary\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let (queue_id, user_message_id) = enqueue_with_params(
            &pool,
            serde_json::json!({"byok": {"fallback_to_platform": true}}),
            "01JW000000000000000000009B",
        )
        .await;
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        assert_eq!(drain_once(&state, &sem, &mut in_flight).await.unwrap(), 1);

        assert_eq!(
            wait_for_status(&pool, queue_id, &["done", "failed"]).await,
            "done"
        );
        let served: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages WHERE user_message_id = $1 AND role = 'assistant'",
        )
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(served > 0, "the platform chain served the turn");
    }

    /// Three lines waiting on one session are answered as one message (spec
    /// 2026-12-27-async-burst-merge-design.md §5): by the judge, the reply on
    /// both of its request shapes, and what the turn leaves behind.
    async fn run_burst(pool: &PgPool, tones: &str) -> Vec<serde_json::Value> {
        const LINES: [&str; 3] = ["第一句", "第二句", "第三句"];
        let mock = MockServer::start().await;
        let judge = serde_json::json!({
            "id": "gj", "model": "pde/judge",
            "choices": [{"message": {"content":
                r#"{"action_response": null, "picture": null}"#}}],
        });
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains("pde/judge"))
            .respond_with(crate::pipeline::reasoning_call::test_support::sse_completion(judge))
            .mount(&mock)
            .await;
        let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"都看到啦\"}}],\"id\":\"g\",\"model\":\"chat/x\"}\n\n\
                     data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains("chat/x"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(reply, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        Mock::given(wm_path("/v1/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [ { "embedding": vec![0.1_f32; 512] } ]
            })))
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'assistant', '开场。她上一句', now() - interval '1 hour')",
        )
        .bind(session_id)
        .execute(pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"m@mockembed\"\n\
             [tasks.chat_companion]\nmodel = \"chat/x\"\nhistory_rows = 1\n{tones}\n\
             [tasks.pde_decision]\nmodel = \"pde/judge\"\nfilter_prompt = \"Decide.\"\n\
             [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\n",
            mock.uri()
        ))
        .unwrap();
        state.embed = std::sync::Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&cfg, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "k".to_string())
            })
            .unwrap(),
        );
        state.model_config = std::sync::Arc::new(cfg);
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let repo = ChatQueueRepo { pool };
        let mut sent = Vec::new();
        for (n, line) in LINES.iter().enumerate() {
            let key = format!("01JW0000000000000000000B{n}A");
            let EnqueueOutcome::Queued {
                user_message_id,
                queue_id,
            } = repo
                .enqueue_user_message(
                    session_id,
                    line,
                    &key,
                    "user",
                    None,
                    user_id,
                    &serde_json::json!({}),
                    20,
                )
                .await
                .unwrap()
            else {
                panic!("expected Queued");
            };
            sent.push((user_message_id, queue_id));
        }
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
        let mut in_flight = InFlight::default();
        assert_eq!(drain_once(&state, &sem, &mut in_flight).await.unwrap(), 1);
        let (driving, driving_queue) = sent[2];
        assert_eq!(
            wait_for_status(pool, driving_queue, &["done", "failed"]).await,
            "done"
        );
        assert_eq!(
            drain_once(&state, &sem, &mut in_flight).await.unwrap(),
            0,
            "nothing is left"
        );

        let answered: Vec<Option<Uuid>> = sqlx::query_scalar(
            "SELECT user_message_id FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant' AND content <> '开场。她上一句'",
        )
        .bind(session_id)
        .fetch_all(pool)
        .await
        .unwrap();
        assert_eq!(answered, [Some(driving)], "one reply, to the newest line");
        let read: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'user' AND read_at IS NOT NULL",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(read, 3);

        // Written by the detached post-process.
        let mut memories: Vec<String> = Vec::new();
        for _ in 0..200 {
            memories = sqlx::query_scalar(
                "SELECT content FROM engine.companion_memories \
                 WHERE instance_id = $1 ORDER BY content",
            )
            .bind(instance_id)
            .fetch_all(pool)
            .await
            .unwrap();
            if memories.len() >= 3 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(memories, ["用户：第一句", "用户：第三句", "用户：第二句"]);
        let (turns, from_the_first): (i32, bool) = sqlx::query_as(
            "SELECT s.pending_turns, s.scanned_through_at < m.sent_at \
             FROM engine.relationship_scan_state s, engine.chat_messages m \
             WHERE s.instance_id = $1 AND m.id = $2",
        )
        .bind(instance_id)
        .bind(sent[0].0)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!((turns, from_the_first), (1, true));

        let requests: Vec<serde_json::Value> = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == "/api/v1/chat/completions")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        let recalled = mock.received_requests().await.unwrap().iter().any(|r| {
            r.url.path() == "/v1/embeddings"
                && serde_json::from_slice::<serde_json::Value>(&r.body).unwrap()["input"]
                    == serde_json::json!(["第一句\n第二句\n第三句"])
        });
        // An emotional reply recalls nothing.
        assert_eq!(
            recalled,
            tones.is_empty(),
            "recall searches with every line"
        );
        let of = |model: &str| {
            let sent: Vec<_> = requests.iter().filter(|r| r["model"] == model).collect();
            assert_eq!(sent.len(), 1, "one {model} call");
            sent[0]["messages"].as_array().unwrap().clone()
        };
        let judged = of("pde/judge");
        let asked = judged.last().unwrap()["content"].as_str().unwrap();
        assert!(asked.contains("第一句\n第二句\n第三句"), "{asked}");
        assert_eq!(asked.matches("第一句").count(), 1, "{asked}");
        of("chat/x")
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_burst_gets_one_reply_to_all_its_lines(pool: PgPool) {
        let messages = run_burst(&pool, "").await;
        assert_eq!(messages.len(), 3, "{messages:?}");
        let hers = messages[1]["content"].as_str().unwrap();
        assert!(hers.contains("她上一句"), "her last reply stays: {hers}");
        assert_eq!(messages[2]["content"], "第一句\n第二句\n第三句");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emotional_reply_reads_the_whole_burst(pool: PgPool) {
        let messages = run_burst(&pool, "tones = { emotional = 1.0 }").await;
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[1]["content"], "第一句\n第二句\n第三句");
    }
}
