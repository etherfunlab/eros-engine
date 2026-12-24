// SPDX-License-Identifier: AGPL-3.0-only
//! Post-processing — runs after a chat response. All tasks are
//! fire-and-forget and executed concurrently via `tokio::join!`.
//!
//! Ported from `eros-gateway/src/engine/post_process/{mod,affinity_persist,
//! memory,insight}.rs` with these OSS-specific changes:
//!
//! - All DB writes go through `eros-engine-store` repos (`AffinityRepo`,
//!   `MemoryRepo`, `InsightEventRepo`, `ChatRepo`) instead of inline
//!   `sqlx::query`.
//! - Insight extraction (`extract_insights`) distils the turn's facts into the
//!   user's fact ledger; the audit trail lands in `human_insights_events`.
//! - Ghost-streak reset on Reply/Proactive happens in the orchestrator
//!   (`pipeline::run`) before this function is spawned, since the store
//!   crate's `AffinityRepo::persist_with_event` deliberately does not
//!   touch `ghost_streak`.

use uuid::Uuid;

use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::types::{ActionPlan, ActionType, Event};
use eros_engine_llm::model_config::ModelConfig;
use eros_engine_llm::openrouter::{ChatMessage, ChatRequest, OpenRouterClient};
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::character_insight::{
    existing_as_extraction_json as character_existing_json, CharacterInsightEventInsert,
    CharacterInsightEventRepo, CharacterInsightRepo,
};
use eros_engine_store::chat::ChatRepo;
use eros_engine_store::events::EventRepo;
use eros_engine_store::human_fact::{FactInput, FactSource, HumanFactRepo};
use eros_engine_store::insight::{InsightEventInsert, InsightEventRepo};
use eros_engine_store::memory::{MemoryLayer, MemoryRepo};
use eros_engine_store::profile_state::{ProfileStateRepo, REBUILD_K};
use eros_engine_store::user_insight::{
    existing_as_extraction_json as user_existing_json, UserInsightEventInsert,
    UserInsightEventRepo, UserInsightRepo,
};
use eros_engine_store::{existing_keys, parse_error_payload};

use super::scene::{self, SecretaryTurn};
use crate::state::AppState;

// ─── ProducedMessage ───────────────────────────────────────────────

/// One assistant message persisted during a burst (sync or streaming path).
/// `action` mirrors the spec's `meta.action_type` discriminator. `message_id`
/// and `action` are unused by today's per-message side-effects but are kept
/// on the struct for the audit hooks that a future task will thread
/// per-message.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ProducedMessage {
    pub message_id: Uuid,
    pub full_text: String,
    pub action: ActionType,
}

// ─── Top-level dispatcher ──────────────────────────────────────────

/// The OpenRouter `user` (client id) to attribute this turn's post-process
/// LLM calls to. Forwards ONLY the caller's `audit.user` — never session_id
/// or metadata (audit decision: client id only). Reuses the extractor in
/// `handlers` so there's a single definition of "audit off an Event".
fn client_id_from_event(event: &Event) -> Option<String> {
    super::handlers::audit_from_event(event).and_then(|a| a.user.clone())
}

/// True when the session is still live: not archived, and its owner not
/// erased (`session_archive::is_live`). An archived session, an erased user's
/// session, a read that errors and an id that never existed all read back as
/// "not live" here; all four fail closed.
///
/// The entry check of `run` and `run_group`: it skips the model and embedding
/// calls for a session that is already archived, or whose owner is already
/// erased, when the task starts. It does not guard the writes. An archive or
/// an erasure can still commit while those calls run, so each write checks for
/// itself — the `_if_live` store methods lock the session row in the write's
/// own transaction, which leaves no window for either to land between the
/// check and the write.
async fn session_still_live(state: &AppState, session_id: Uuid) -> bool {
    eros_engine_store::session_archive::is_live(&state.pool, session_id)
        .await
        .unwrap_or(false)
}

/// Spawned by `pipeline::run`. Owned `state` so the future is `'static`.
/// `persona` is the persona the turn ran with. Nothing here reloads the
/// persona by instance id: a BYOC instance's character lives only in the
/// request's card. `user_locale` is the turn's: its timezone dates the
/// journal rows the turn writes and is kept for the relationship's scans.
/// A turn with no secretary to run (the image-edit endpoint's, a test's)
/// goes through here; [`run_with`] is the chat turn's.
#[allow(clippy::too_many_arguments)] // each arg is a distinct per-turn concern
pub async fn run(
    state: AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: CompanionPersona,
    event: Event,
    plan: ActionPlan,
    produced: Vec<ProducedMessage>,
    user_locale: crate::holiday::UserLocale,
) {
    run_with(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        event,
        plan,
        produced,
        user_locale,
        None,
        None,
        false,
    )
    .await;
}

/// What a chat turn hands the reaction task (spec 2026-12-05-chat-reaction-
/// design.md §5): its presence says the turn is a 1:1 chat turn, and it
/// carries the picture the user sent, which the task reads in front of the
/// user's line.
pub(crate) struct ReactionTurn {
    pub user_image: Option<crate::pipeline::turn::UserImage>,
    /// The picture's URL when the reply model was handed it and it is still
    /// to be described (spec 2026-12-20-no-earlier-scene-on-a-together-
    /// start-reply-model-vision-and-inline-softening-design.md §6.4).
    pub pending_image: Option<String>,
}

/// The reaction dice: a uniform `draw` in `[0, 1)` strictly below
/// `probability`, so `0.0` never hits and `1.0` always does.
pub(crate) fn reaction_due(probability: f64, draw: f64) -> bool {
    draw < probability
}

/// What a group turn hands the reaction task (spec 2026-12-07-group-seven-
/// members-and-group-chat-reaction-design.md §5, §6): the user's row, the
/// transcript before it as the director words it, every seat of the turn and
/// the client id the turn's calls are attributed to.
pub(crate) struct GroupReactionTurn {
    pub user_message_id: Uuid,
    pub transcript: String,
    pub members: Vec<GroupReactionMember>,
    pub client_id: Option<String>,
}

/// One seat of the turn that rolls for a reaction.
pub(crate) struct GroupReactionMember {
    pub member_session_id: Uuid,
    pub persona: CompanionPersona,
}

/// [`run`] for a 1:1 chat turn, which also asks the scene secretary where
/// she is once the turn's reply or picture exists (spec
/// 2026-12-03-scene-director-and-secretary-design.md §6). `secretary` carries
/// the turn's scene and is `None` for a turn with no secretary: a date, or a
/// caller outside the chat turn. `reaction` is the chat turn's, and `None`
/// for any other caller: with it she may tap an emoji onto the user's message
/// once the turn is answered (spec 2026-12-05-chat-reaction-design.md §5).
/// Last, a turn with a user message runs the views reader when a batch of the
/// user's lines waits (spec 2026-12-24-insight-3-0-views-design.md §6.3).
#[allow(clippy::too_many_arguments)] // each arg is a distinct per-turn concern
pub async fn run_with(
    state: AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: CompanionPersona,
    event: Event,
    plan: ActionPlan,
    produced: Vec<ProducedMessage>,
    user_locale: crate::holiday::UserLocale,
    secretary: Option<SecretaryTurn>,
    reaction: Option<ReactionTurn>,
    // The turn's message woke her (spec 2026-12-20-need-system-2-0-design.md
    // §11.4): she raises no ask on it.
    woken: bool,
) {
    // The archive endpoint can land between the turn and this detached task —
    // the entry check documented on `session_still_live`.
    if !session_still_live(&state, session_id).await {
        return;
    }
    // A date turn's affinity is its parent's; the date leaves nothing in
    // relationship memory while it runs, so it writes no verbatim row and the
    // scan neither counts nor runs on it (spec 2026-11-12-activity-sub-
    // session-design.md §5.1, §7).
    let turn = match super::activity::turn_session(&state.pool, session_id).await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(%session_id, "post-process: turn session read failed: {e}");
            return;
        }
    };
    let on_date = turn.activity.is_some();

    // A user turn counts toward the relationship's scan before anything else
    // runs, so a relationship's first turn places the scan cursor ahead of any
    // later turn of the same pair.
    let bumped = match &event {
        Event::UserMessage { message_id, .. } if !on_date => {
            super::dreaming::bump_relationship(
                &state,
                instance_id,
                *message_id,
                user_locale.timezone,
            )
            .await
        }
        _ => None,
    };

    // The marker rides the user text into every consumer below — the insight
    // extractors, the memory write, the affinity eval and the scene secretary's
    // user line — so an action-only turn is never empty to them (spec
    // 2026-10-05 §5.3). It names the plain action, with no `fkk` suffix: they
    // keep what she did with the user, not how undressed the two were.
    let (user_msg, user_message_id, action_turn, button_turn) = match &event {
        Event::UserMessage {
            content,
            message_id,
            action,
            ..
        } => (
            crate::prompt::user_text_with_action(action.as_ref(), None, content),
            Some(*message_id),
            action.is_some(),
            button_only(action.as_ref(), content),
        ),
        _ => (String::new(), None, false, false),
    };
    let tier_drop = tier_drop_for(
        &event,
        &plan,
        crate::prompt::persona_traits(&persona).setting,
    );
    // A date turn, and the accepted invitation that opens a date, belong to
    // the date: settlement reads them, the per-turn judge does not (spec
    // 2026-11-12-activity-sub-session-design.md §4.6, §5.1).
    let activity_turn = on_date
        || (matches!(
            &event,
            Event::UserMessage {
                action: Some(eros_engine_core::types::UserAction::Date { .. }),
                ..
            }
        ) && plan.action_response == Some(eros_engine_core::types::ActionResponse::Accept));
    // As of 4.0 the request's affinity scope is read-side (prompt injection
    // gating) AND consumed here by the feeling-clause summarizer, which only
    // narrates axes the request actually asked for.
    let affinity_scope = match &event {
        Event::UserMessage { affinity_scope, .. } => *affinity_scope,
        _ => eros_engine_core::scope::AffinityScope::default(),
    };
    let client_id = client_id_from_event(&event);

    let fut_insight = async {
        // A button-only turn's user line is the engine's own marker: it says
        // nothing of the user that a ledger should keep (spec 2026-12-21-
        // rebuild-selection-two-calls-and-button-only-turns-design.md §3).
        if button_turn {
            return;
        }
        for m in &produced {
            if !user_msg.is_empty() && !m.full_text.is_empty() {
                extract_insights(
                    &state,
                    session_id,
                    user_id,
                    m.message_id,
                    &user_msg,
                    &m.full_text,
                    client_id.as_deref(),
                )
                .await;
            }
        }
    };

    let fut_memory = async {
        if !on_date && should_write_user_turn(&user_msg, &produced) {
            write_turn(&state, session_id, user_id, instance_id, &user_msg).await;
        }
    };

    let fut_affinity = async {
        // Join the (possibly multi-message) assistant burst into one text;
        // run ONE eval per turn → ONE combined event.
        let assistant_msg = produced
            .iter()
            .map(|m| m.full_text.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        // For reply_image the assistant text is empty; use the picture's
        // caption as the assistant-content proxy so the photo-send still
        // moves affinity. Captionless image turns fall back to a generic
        // photo marker so they are still evaluated rather than tripping the
        // `empty_assistant` gate.
        let eval_text = affinity_eval_text(
            plan.action_type,
            &assistant_msg,
            plan.image_caption.as_deref(),
        );

        run_affinity_turn(
            &state,
            turn.relationship,
            user_id,
            instance_id,
            &persona,
            plan.action_type,
            &user_msg,
            &eval_text,
            plan.affinity_deltas.clone(),
            affinity_scope,
            user_message_id,
            client_id.as_deref(),
            action_turn,
            tier_drop,
            user_locale.timezone,
            activity_turn,
            woken,
        )
        .await;
    };

    let fut_character_insight = async {
        for m in &produced {
            if !user_msg.is_empty() && !m.full_text.is_empty() {
                extract_character_insights(
                    &state,
                    session_id,
                    session_id,
                    instance_id,
                    m.message_id,
                    &user_msg,
                    &m.full_text,
                    client_id.as_deref(),
                )
                .await;
            }
        }
    };

    let fut_user_insight = async {
        for m in &produced {
            if !user_msg.is_empty() && !m.full_text.is_empty() {
                extract_user_insights(
                    &state,
                    session_id,
                    session_id,
                    instance_id,
                    m.message_id,
                    &user_msg,
                    &m.full_text,
                    client_id.as_deref(),
                )
                .await;
            }
        }
    };

    // A picture the reply model was handed is described here, once, now that
    // the reply is out (spec 2026-12-20-no-earlier-scene-on-a-together-start-
    // reply-model-vision-and-inline-softening-design.md §6.4). The secretary
    // and the reaction wait for it and read its result in place of the
    // turn's; nothing else reads a picture, and nothing else waits.
    let described = {
        use futures_util::FutureExt as _;
        let pending = reaction.as_ref().and_then(|r| r.pending_image.clone());
        let caption = match &event {
            Event::UserMessage { content, .. } => content.clone(),
            _ => String::new(),
        };
        let state = &state;
        async move {
            let (image_url, user_message_id) = pending.zip(user_message_id)?;
            Some(
                match crate::pipeline::stream::describe_user_image(
                    state,
                    user_id,
                    session_id,
                    user_message_id,
                    &image_url,
                    &caption,
                )
                .await
                {
                    Some(vision) => crate::pipeline::turn::UserImage::Described(vision),
                    None => crate::pipeline::turn::UserImage::Seen,
                },
            )
        }
        .shared()
    };
    let fut_describe = async {
        described.clone().await;
    };

    // The secretary's place, when it answers one, replaces the turn's own on
    // the scene state and is the next turn's `[上次所在]` (spec 2026-12-04-
    // turn-facts-and-scene-state-design.md §6.2). It joins the other futures
    // and waits on none: `note` never fails the turn.
    let fut_scene = async {
        let (Some(s), Some(user_message_id)) = (&secretary, user_message_id) else {
            return;
        };
        if on_date || produced.is_empty() {
            return;
        }
        let Some(c) = state.model_config.resolve_scene_secretary() else {
            return;
        };
        let reply = secretary_reply(&produced, plan.image_caption.as_deref());
        let now = crate::prompt::NowContext::for_user(&user_locale, chrono::Utc::now());
        // The user's message as the reply reads it: the sent picture's
        // preamble in front (spec 2026-12-04-turn-facts-and-scene-state-
        // design.md §4.4).
        let user_image = described.clone().await.or_else(|| s.user_image.clone());
        let user = crate::pipeline::turn::with_image(user_image.as_ref(), &user_msg);
        scene::note(
            &state,
            &c,
            &persona,
            session_id,
            user_message_id,
            s.stored_place.as_ref(),
            s.scene.as_deref(),
            &user,
            &reply,
            &now,
            s.romance_compatible,
        )
        .await;
    };

    // Her reaction to the user's message (spec 2026-12-05-chat-reaction-
    // design.md §5): only on a chat turn she answered, and only when the
    // engine's dice hits. The cheap skips come first, so a turn that cannot
    // react neither resolves the task nor rolls.
    let fut_reaction = async {
        let (Some(r), Some(user_message_id)) = (&reaction, user_message_id) else {
            return;
        };
        let reply = secretary_reply(&produced, plan.image_caption.as_deref());
        let user_image = described.clone().await.or_else(|| r.user_image.clone());
        let user_line = crate::pipeline::turn::with_image(user_image.as_ref(), &user_msg);
        if reply.trim().is_empty() || user_line.trim().is_empty() {
            return;
        }
        let Some(c) = state.model_config.resolve_reaction() else {
            return;
        };
        if !reaction_due(c.probability, rand::random::<f64>()) {
            return;
        }
        super::reaction::react(
            &state,
            &c,
            &persona,
            session_id,
            user_message_id,
            &user_line,
            &reply,
            eros_engine_core::scope::romance_compatible(affinity_scope),
            client_id.as_deref(),
        )
        .await;
    };

    // The label on the user's message, made once the turn is answered and
    // applied to the state on that row. Only a chat turn with words of the
    // user's, on a row that holds a state (the judge is configured);
    // `resolve_turn_signal` is `None` under `legacy` and with no section.
    let fut_signal = async {
        let (Some(_), Some(user_message_id)) = (&reaction, user_message_id) else {
            return;
        };
        if button_turn || user_msg.trim().is_empty() || !state.model_config.pde_enabled() {
            return;
        }
        let Some(c) = state.model_config.resolve_turn_signal() else {
            return;
        };
        super::signal::label(
            &state,
            &c,
            session_id,
            user_message_id,
            &user_msg,
            eros_engine_core::scope::romance_compatible(affinity_scope),
            client_id.as_deref(),
        )
        .await;
    };

    tokio::join!(
        fut_insight,
        fut_memory,
        fut_affinity,
        fut_character_insight,
        fut_user_insight,
        fut_scene,
        fut_reaction,
        fut_signal,
        fut_describe
    );

    // The relationship's scan may run here once enough turns wait; this task
    // is already off the reply path.
    if let (Some(bumped), Some(user_message_id)) = (bumped, user_message_id) {
        let produced_ids: Vec<Uuid> = produced.iter().map(|m| m.message_id).collect();
        super::dreaming::scan_if_due(&state, instance_id, bumped, user_message_id, &produced_ids)
            .await;
    }

    if user_message_id.is_some() {
        super::view_extraction::run_if_due(&state, user_id).await;
    }
}

/// Her reply as the secretary reads it: the turn's non-blank messages joined
/// by a newline, else the picture's caption on a turn that sent only a
/// picture, else nothing (spec 2026-12-03-scene-director-and-secretary-
/// design.md §6.3).
fn secretary_reply(produced: &[ProducedMessage], image_caption: Option<&str>) -> String {
    let text = produced
        .iter()
        .map(|m| m.full_text.as_str())
        .filter(|t| !t.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        image_caption.unwrap_or_default().to_string()
    } else {
        text
    }
}

// ─── Affinity persistence ──────────────────────────────────────────

/// One turn's whole affinity pass: eval gate, judge call, persist, and — on
/// movement turns whose scope actually injects affinity — the feeling-clause
/// rewrite. Shared by the chat pipeline's `run` above and the image-edit
/// endpoint's opt-in `evaluate_affinity`; the caller owns building
/// `eval_text` (see `affinity_eval_text`), choosing the scope, and passing the
/// persona (a blank name skips the eval) and the user's timezone, which dates
/// the tier rows the persist journals. After the persist, a judged turn may
/// make her put a life choice to the user (`life_choice::maybe_ask`).
///
/// An `activity_turn` belongs to a date, which settlement scores (spec
/// 2026-11-12-activity-sub-session-design.md §4.6): it persists as a skipped
/// evaluation (`activity`) with no rule nudges.
#[allow(clippy::too_many_arguments)] // each arg is a distinct per-turn concern
pub(crate) async fn run_affinity_turn(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    action: ActionType,
    user_msg: &str,
    eval_text: &str,
    rule_deltas: eros_engine_core::affinity::AffinityDeltas,
    affinity_scope: eros_engine_core::scope::AffinityScope,
    user_message_id: Option<Uuid>,
    client_id: Option<&str>,
    action_turn: bool,
    tier_drop: &'static [eros_engine_core::affinity::AffinityLine],
    journal_tz: Option<chrono_tz::Tz>,
    activity_turn: bool,
    woken: bool,
) {
    // Semantic eval gate: Reply turns only, with a non-trivial user message
    // and a non-empty produced assistant message (or image_caption proxy for
    // reply_image). Other actions (Proactive / Ghost) keep rule-only deltas
    // in v1. `pre_skip == None` ⇒ the gate passes and an eval call is
    // attempted; otherwise it carries the reason the trio will be NULL
    // (stamped into `context`).
    let pre_skip = if activity_turn {
        Some("activity")
    } else {
        eval_skip_reason(
            action,
            user_msg.chars().count(),
            eval_text.trim().is_empty(),
            action_turn,
        )
    };
    let rule_deltas = if activity_turn {
        eros_engine_core::affinity::AffinityDeltas::default()
    } else {
        rule_deltas
    };

    // The feeling clause gets the name only on a turn whose eval was
    // attempted; a skipped turn hands it an empty name, which it declines.
    let persona_name = persona.genome.name.as_str();
    let (persona_name, (grades, levels, reason, affinity_gen_id, skip_reason, eval_failures)) =
        if pre_skip.is_none() {
            let affinity_repo = AffinityRepo { pool: &state.pool };
            // Snapshot the current vector for prompt context only; the
            // authoritative value is re-read under lock in persist_with_event.
            let outcome = match affinity_repo.load(session_id).await {
                Ok(Some(current)) if !persona_name.is_empty() => {
                    evaluate_affinity(
                        state,
                        session_id,
                        persona_name,
                        &current,
                        user_msg,
                        eval_text,
                        client_id,
                    )
                    .await
                }
                _ => (
                    eros_engine_core::affinity::AxisGrades::default(),
                    eros_engine_core::affinity::EndpointLevelReads::default(),
                    String::new(),
                    None,
                    Some("no_persona_or_affinity"),
                    Vec::new(),
                ),
            };
            (persona_name, outcome)
        } else {
            (
                "",
                (
                    eros_engine_core::affinity::AxisGrades::default(),
                    eros_engine_core::affinity::EndpointLevelReads::default(),
                    String::new(),
                    None,
                    pre_skip,
                    Vec::new(),
                ),
            )
        };

    // Grades, rule deltas and endpoint levels travel separately into the
    // store, which runs the 4.0 pipeline (convert → decay → penalty →
    // gate, then the endpoint derivation) under the row lock so the tier
    // lookups always read committed state. On a skipped/failed eval the
    // levels are `None` and the stored levels hold.
    let context = build_affinity_context(&reason, skip_reason);

    // A judged turn: the eval ran and its generation came back (a failed call
    // leaves none, a skipped one carries `skip_reason`).
    let judged = skip_reason.is_none() && affinity_gen_id.is_some();
    let committed = persist_affinity(
        state,
        session_id,
        user_id,
        instance_id,
        action,
        grades,
        rule_deltas,
        context,
        affinity_gen_id,
        levels,
        &eval_failures,
        user_message_id,
        tier_drop,
        journal_tz,
    )
    .await;

    // A turn that carried chemistry down a tier ends an intimate event of hers
    // under way since before its message (spec 2026-11-26-more-together-
    // actions-bath-outfit-chemistry-drop-and-custom-together-design.md §6). A
    // write of its own, after the affinity commit: it takes the instance's
    // lock, which is never taken while the affinity row's is held. A date
    // turn ends none: the date's settlement scores it, and opening the date
    // already ended whatever she was doing.
    if let (Some(true), Some(message_id), false) = (committed, user_message_id, activity_turn) {
        if let Err(e) = (EventRepo { pool: &state.pool })
            .end_intimate_after_message(instance_id, message_id, chrono::Utc::now())
            .await
        {
            tracing::warn!(%session_id, "ending an intimate event failed: {e}");
        }
    }

    // Feeling-clause summarizer (spec 2026-09-03): movement turns and a
    // refused action's tier drop only,
    // gated on the [tasks.affinity_summary] section being present at
    // all (absent = feature off, clause stays NULL) and on the request
    // actually injecting affinity (zero-axis scope ⇒ nothing would
    // render the clause).
    if (movement_turn(&grades, &levels) || !tier_drop.is_empty())
        && affinity_scope.active_count() > 0
        && state.model_config.tasks.contains_key(SUMMARY_TASK)
    {
        summarize_feeling(state, session_id, persona_name, affinity_scope, client_id).await;
    }

    // Last, so the ask's own generation never delays the feeling clause.
    if committed.is_some() && judged {
        super::life_choice::maybe_ask(
            state,
            session_id,
            user_id,
            instance_id,
            persona,
            user_message_id,
            woken,
        )
        .await;
    }
}

/// Run the graded turn through the 4.0 pipeline (or ghost counters) and write
/// to DB.
///
/// NOTE: `ghost_streak = 0` reset for non-Ghost actions happens in
/// `pipeline::run` before this is spawned. The store crate intentionally
/// does not touch ghost_streak in `persist_with_event` — that's a caller
/// responsibility because the streak reset is a pipeline-policy concern,
/// not a row-update concern.
///
/// `Some` when the turn's graded event committed, holding whether the write
/// carried the chemistry tier down (`AffinityRepo::persist_with_event`);
/// `None` otherwise, a ghost included. `journal_tz` dates the tier rows the
/// write journals (UTC when `None`).
#[allow(clippy::too_many_arguments)] // each arg is a distinct affinity-persist concern
async fn persist_affinity(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    action: ActionType,
    grades: eros_engine_core::affinity::AxisGrades,
    rule_deltas: eros_engine_core::affinity::AffinityDeltas,
    context: serde_json::Value,
    generation_id: Option<String>,
    levels: eros_engine_core::affinity::EndpointLevelReads,
    eval_failures: &[eros_engine_llm::failure::AttemptFailure],
    user_message_id: Option<Uuid>,
    tier_drop: &'static [eros_engine_core::affinity::AffinityLine],
    journal_tz: Option<chrono_tz::Tz>,
) -> Option<bool> {
    let repo = AffinityRepo { pool: &state.pool };

    // Demo sessions get boosted positive raw scores so meters move within the
    // turn budget. Stored on the session as `metadata.is_demo` at start-chat.
    let chat_repo = ChatRepo { pool: &state.pool };
    let is_demo = match chat_repo.get_session(session_id).await {
        Ok(Some(s)) => s
            .metadata
            .get("is_demo")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        _ => false,
    };
    let boost = if is_demo {
        state.config.affinity_tuning.demo_boost
    } else {
        1.0
    };

    // No pre-read decay here: persist_with_event re-reads the row under a
    // lock and applies time decay from that locked row (design spec §6.2).
    // The evaluator's call above may have outlasted an archive of this
    // session; `_if_live` creates no row for an archived one.
    let mut affinity = match repo
        .load_or_create_if_live(session_id, user_id, instance_id)
        .await
    {
        Ok(Some(a)) => a,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!("affinity load_or_create failed: {e}");
            return None;
        }
    };

    match action {
        ActionType::Ghost => {
            if let Err(e) = repo
                .record_ghost(&mut affinity, user_message_id, None)
                .await
            {
                tracing::warn!("affinity record_ghost failed: {e}");
            }
            None
        }
        ActionType::ProductQa => {
            // product_qa turns never run post_process (the stream arm skips
            // it); keep the match exhaustive without side effects.
            tracing::warn!("persist_affinity called with ProductQa — ignoring");
            None
        }
        ActionType::ReplyText
        | ActionType::ReplyImage
        | ActionType::ReplyTextImage
        | ActionType::Proactive => {
            let event_type = match action {
                ActionType::Proactive => "proactive",
                ActionType::ReplyText | ActionType::ReplyImage | ActionType::ReplyTextImage => {
                    "message"
                }
                ActionType::Ghost => unreachable!(),
                ActionType::ProductQa => unreachable!(),
            };
            let (llm_attempts, gateway_errors) =
                crate::pipeline::stream::split_failures(eval_failures);
            // While the session's cold war is on, positive growth is halved
            // (spec 2026-11-23-affinity-50 §6.3).
            let growth_scale = super::life_choice::growth_scale_for(state, session_id).await;
            match repo
                .persist_with_event(
                    &mut affinity,
                    &grades,
                    &rule_deltas,
                    boost,
                    &state.config.affinity_tuning,
                    event_type,
                    context,
                    generation_id.as_deref(),
                    levels,
                    llm_attempts,
                    gateway_errors,
                    user_message_id,
                    tier_drop,
                    growth_scale,
                    journal_tz,
                )
                .await
            {
                Ok(chem_fell) => Some(chem_fell),
                Err(e) => {
                    tracing::warn!("affinity persist_with_event failed: {e}");
                    None
                }
            }
        }
    }
}

/// One group speaker's output for post-process.
pub struct GroupSpoken {
    /// The speaker's member session: its archive ends this speaker's insight
    /// writes.
    pub speaker_session_id: Uuid,
    pub instance_id: Uuid,
    pub name: String,
    pub produced: Vec<ProducedMessage>,
}

/// A produced message as the reaction call reads it: its text; the picture
/// wording when it has no text but its turn sends a picture (`ReplyImage`, or
/// a `ReplyTextImage` whose text half came back empty); `None` for any other
/// message with no text (an empty completion's ghost row), which the call
/// leaves out.
fn spoken_line(m: &ProducedMessage) -> Option<&str> {
    if !m.full_text.trim().is_empty() {
        Some(&m.full_text)
    } else if m.action.promises_image() {
        Some(super::group::PICTURE_ONLY)
    } else {
        None
    }
}

/// The turn as one member's reaction call reads it (spec 2026-12-07-group-
/// seven-members-and-group-chat-reaction-design.md §6): `(hers, others)`.
/// `hers` is her messages joined by a newline, `（无）` when none is left
/// (she did not speak, or all she produced was blank); `others` is the other
/// members' messages in the order spoken, one `{name}：{text}` line each,
/// empty when none is left.
pub(crate) fn group_reply_lines(
    spoken: &[GroupSpoken],
    member_session_id: Uuid,
) -> (String, String) {
    let hers: Vec<&str> = spoken
        .iter()
        .filter(|s| s.speaker_session_id == member_session_id)
        .flat_map(|s| s.produced.iter().filter_map(spoken_line))
        .collect();
    let hers = if hers.is_empty() {
        super::reaction::NONE.to_string()
    } else {
        hers.join("\n")
    };
    let others = spoken
        .iter()
        .filter(|s| s.speaker_session_id != member_session_id)
        .flat_map(|s| {
            s.produced
                .iter()
                .filter_map(spoken_line)
                .map(move |line| format!("{}：{line}", s.name))
        })
        .collect::<Vec<_>>()
        .join("\n");
    (hers, others)
}

fn group_relationship_memory_content(user_msg: &str) -> String {
    format!("（群聊）{}", relationship_memory_content(user_msg))
}

/// Post-process for a group turn: no affinity, no feeling clause, no ghost
/// streak. The user's line is embedded once and written to every seated
/// member's relationship layer and to no shared row; human_insights runs once;
/// character/user insights run per speaker, and each writes only while the
/// speaker's member session is live. With a `reaction` turn, every seated
/// member rolls for an emoji on the user's message (spec 2026-12-07-group-
/// seven-members-and-group-chat-reaction-design.md §5). Last, the views reader
/// runs when a batch of the user's lines waits (spec 2026-12-24-insight-3-0-
/// views-design.md §6.3).
pub async fn run_group(
    state: AppState,
    group_session_id: Uuid,
    user_id: Uuid,
    user_msg: String,
    members: Vec<(Uuid, Uuid)>,
    spoken: Vec<GroupSpoken>,
    reaction: Option<GroupReactionTurn>,
) {
    if !session_still_live(&state, group_session_id).await || user_msg.trim().is_empty() {
        return;
    }

    let fut_memory = async {
        let embedding = match state.embed.embed_document(&user_msg).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("group memory: embed failed: {e}");
                return;
            }
        };
        let repo = MemoryRepo { pool: &state.pool };
        let rel = group_relationship_memory_content(&user_msg);
        for (member_session_id, instance_id) in &members {
            // Filed under the group, but it dies with the member's
            // relationship, which may have been archived mid-turn.
            if let Err(e) = repo
                .upsert_if_live(
                    *member_session_id,
                    MemoryLayer::Relationship,
                    group_session_id,
                    user_id,
                    Some(*instance_id),
                    &rel,
                    &embedding,
                    None,
                    None,
                )
                .await
            {
                tracing::warn!("group relationship memory upsert failed: {e}");
            }
        }
    };

    let fut_human = async {
        let replies: Vec<String> = spoken
            .iter()
            .flat_map(|s| {
                s.produced
                    .iter()
                    .filter(|m| !m.full_text.is_empty())
                    .map(move |m| format!("{}：{}", s.name, m.full_text))
            })
            .collect();
        let last_id = spoken
            .iter()
            .flat_map(|s| s.produced.iter())
            .last()
            .map(|m| m.message_id);
        if let (false, Some(message_id)) = (replies.is_empty(), last_id) {
            extract_insights(
                &state,
                group_session_id,
                user_id,
                message_id,
                &user_msg,
                &replies.join("\n"),
                None,
            )
            .await;
        }
    };

    let fut_speakers = async {
        for s in &spoken {
            for m in &s.produced {
                if m.full_text.is_empty() {
                    continue;
                }
                extract_character_insights(
                    &state,
                    group_session_id,
                    s.speaker_session_id,
                    s.instance_id,
                    m.message_id,
                    &user_msg,
                    &m.full_text,
                    None,
                )
                .await;
                extract_user_insights(
                    &state,
                    group_session_id,
                    s.speaker_session_id,
                    s.instance_id,
                    m.message_id,
                    &user_msg,
                    &m.full_text,
                    None,
                )
                .await;
            }
        }
    };

    // The cheap skips come first, as in the 1:1 turn: no reaction turn, or no
    // `chat_reaction` task, rolls nothing. Each hit is its own call; the calls
    // run together and one that fails takes nothing from the others.
    let fut_reaction = async {
        let Some(r) = &reaction else {
            return;
        };
        let Some(c) = state.model_config.resolve_reaction() else {
            return;
        };
        let hits = r
            .members
            .iter()
            .filter(|_| reaction_due(c.probability, rand::random::<f64>()));
        futures_util::future::join_all(hits.map(|m| {
            let (reply, others) = group_reply_lines(&spoken, m.member_session_id);
            let c = &c;
            let (state, user_msg) = (&state, &user_msg);
            async move {
                super::reaction::react_in_group(
                    state,
                    c,
                    &m.persona,
                    group_session_id,
                    m.member_session_id,
                    r.user_message_id,
                    &r.transcript,
                    user_msg,
                    &reply,
                    &others,
                    r.client_id.as_deref(),
                )
                .await;
            }
        }))
        .await;
    };

    tokio::join!(fut_memory, fut_human, fut_speakers, fut_reaction);

    super::view_extraction::run_if_due(&state, user_id).await;
}

// ─── Memory layer ──────────────────────────────────────────────────

/// Relationship-layer memory content for a turn. Stores only the user's
/// utterance — never the assistant's prose, which would feed back into the
/// model's own prompt via recall and collapse replies to a repeated line
/// (see issue #113). The `用户：` label keeps a recalled line readable as
/// "what the user said."
fn relationship_memory_content(user_msg: &str) -> String {
    format!("用户：{user_msg}")
}

/// Whether to record this turn's user utterance as a companion memory.
/// One decision per turn (not per produced message): the memory rows store the
/// user's utterance only (#113), so a multi-message assistant burst must not
/// insert duplicate rows. Mirrors the one-eval-per-turn shape of the affinity
/// path.
fn should_write_user_turn(user_msg: &str, produced: &[ProducedMessage]) -> bool {
    !user_msg.is_empty() && produced.iter().any(|m| !m.full_text.is_empty())
}

/// Write the relationship's copy of the user's line.
async fn write_turn(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    user_msg: &str,
) {
    let repo = MemoryRepo { pool: &state.pool };

    // User turn only (see #113).
    let rel_content = relationship_memory_content(user_msg);
    if let Err(e) = embed_and_upsert(
        &repo,
        state,
        MemoryLayer::Relationship,
        session_id,
        user_id,
        Some(instance_id),
        &rel_content,
    )
    .await
    {
        tracing::warn!("relationship memory upsert failed: {e}");
    }
}

async fn embed_and_upsert(
    repo: &MemoryRepo<'_>,
    state: &AppState,
    layer: MemoryLayer,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Option<Uuid>,
    content: &str,
) -> Result<(), String> {
    if content.trim().is_empty() {
        return Ok(());
    }
    let embedding = state
        .embed
        .embed_document(content)
        .await
        .map_err(|e| format!("embed failed: {e}"))?;
    // The embedding call above may have outlasted an archive of this session;
    // `_if_live` then writes nothing — a silent no-op, not a failure, same as
    // the entry guard.
    // category=None: this writer dumps raw turns. The classifier extraction
    // step (future) will write its own rows with category populated.
    repo.upsert_if_live(
        session_id,
        layer,
        session_id,
        user_id,
        instance_id,
        content,
        &embedding,
        None,
        None, // metadata: raw-turn writer supplies none
    )
    .await
    .map_err(|e| format!("memory insert failed: {e}"))?;
    Ok(())
}

// ─── Insight extraction ────────────────────────────────────────────

/// One axis's graded verdict as the judge emits it: `{"grade": 0..4,
/// "direction": "up"|"down"}`. The judge picks buckets, never numbers — the
/// engine owns the conversion to raw scores (affinity 3.0). `grade` is kept as
/// a raw JSON value so a quoted integer (`"grade":"2"`) can be salvaged in
/// `fold_grade` without failing the whole eval on a formatting slip.
#[derive(Debug, Default, serde::Deserialize)]
struct LlmAxisGrade {
    #[serde(default)]
    grade: serde_json::Value,
    #[serde(default)]
    direction: Option<String>,
}

/// Fold one axis's `{grade, direction}` into a signed grade −4..=4.
/// Accepts a JSON integer or an integer-valued numeric string; an omitted
/// axis / null grade means "nothing happened" (0). Returns `None` on anything
/// else — a non-integer, out-of-range bucket, or unknown direction — which
/// rejects the whole verdict (the engine refuses to guess what a malformed
/// bucket meant).
fn fold_grade(axis: &LlmAxisGrade) -> Option<i8> {
    let n = match &axis.grade {
        serde_json::Value::Number(n) => n.as_f64()?,
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok()?,
        serde_json::Value::Null => 0.0,
        _ => return None,
    };
    if !n.is_finite() || n.fract() != 0.0 || !(0.0..=4.0).contains(&n) {
        return None;
    }
    let sign = match axis.direction.as_deref().map(str::trim) {
        None | Some("up") => 1,
        Some("down") => -1,
        _ => return None,
    };
    Some(sign * n as i8)
}

/// Raw shape of the affinity evaluator's JSON output. Missing line axes
/// default to grade 0. `warmth`/`patience` are absolute LEVELS (1..=3, 4.0),
/// kept as raw JSON values so a quoted integer can be salvaged in
/// `fold_level` without failing the whole eval on a formatting slip.
#[derive(Debug, Default, serde::Deserialize)]
struct LlmAffinityEval {
    #[serde(default)]
    warmth: serde_json::Value,
    #[serde(default)]
    trust: LlmAxisGrade,
    #[serde(default)]
    intrigue: LlmAxisGrade,
    #[serde(default)]
    intimacy: LlmAxisGrade,
    #[serde(default)]
    tension: LlmAxisGrade,
    #[serde(default)]
    patience: serde_json::Value,
    #[serde(default)]
    reason: String,
}

/// Fold one endpoint's absolute level. Integer (or integer-valued string)
/// 1..=3 → `Ok(Some)`; null / omitted → `Ok(None)` (hold the stored level);
/// anything else → `Err` — which rejects the whole verdict, same policy as
/// `fold_grade` (the engine refuses to guess what a malformed level meant).
fn fold_level(v: &serde_json::Value) -> Result<Option<i16>, ()> {
    let n = match v {
        serde_json::Value::Number(n) => n.as_f64().ok_or(())?,
        serde_json::Value::String(s) => s.trim().parse::<f64>().map_err(|_| ())?,
        serde_json::Value::Null => return Ok(None),
        _ => return Err(()),
    };
    if !n.is_finite() || n.fract() != 0.0 || !(1.0..=3.0).contains(&n) {
        return Err(());
    }
    Ok(Some(n as i16))
}

/// Parse the evaluator output into signed judge grades plus the two absolute
/// endpoint levels. Any failure — non-JSON, no object, ANY malformed axis
/// (non-integer / out-of-range grade, unknown direction) or malformed level —
/// rejects the whole verdict: all-zero grades, no level reads, empty reason,
/// so the rule deltas still persist and the affinity write never fails
/// because the evaluator failed. Returns (grades, levels, reason).
pub(crate) fn parse_affinity_eval(
    raw: &str,
) -> (
    eros_engine_core::affinity::AxisGrades,
    eros_engine_core::affinity::EndpointLevelReads,
    String,
) {
    use eros_engine_core::affinity::{AxisGrades, EndpointLevelReads};
    let rejected = (
        AxisGrades::default(),
        EndpointLevelReads::default(),
        String::new(),
    );
    let parsed: Option<LlmAffinityEval> = super::parse_llm_json(raw);
    let Some(e) = parsed else {
        return rejected;
    };
    let folded = [
        fold_grade(&e.trust),
        fold_grade(&e.intrigue),
        fold_grade(&e.intimacy),
        fold_grade(&e.tension),
    ];
    let [Some(trust), Some(intrigue), Some(intimacy), Some(tension)] = folded else {
        return rejected;
    };
    let (Ok(warmth), Ok(patience)) = (fold_level(&e.warmth), fold_level(&e.patience)) else {
        return rejected;
    };
    (
        AxisGrades {
            trust,
            intrigue,
            intimacy,
            tension,
        },
        EndpointLevelReads { warmth, patience },
        e.reason,
    )
}

const AFFINITY_TASK: &str = "affinity_evaluation";

/// Skip the haiku eval on trivially short user turns (e.g. "k" / "ok") —
/// there is nothing semantic to score and the rule deltas still apply.
/// Tunable; small enough that any real sentence runs the eval.
const AFFINITY_EVAL_MIN_CHARS: usize = 4;

/// The text the affinity evaluator scores as "what the assistant said".
///
/// Image turns carry no assistant text, so the picture's caption stands in —
/// otherwise a photo-send would trip the `empty_assistant` gate and never move
/// affinity. A caption is a short natural-language line in the conversation's
/// language, which is exactly the register the first-person evaluator reads.
/// Captionless image turns (legacy rows, `raw` variant, failed compose) fall
/// back to a generic photo marker so they are still evaluated.
pub(crate) fn affinity_eval_text(
    action: ActionType,
    assistant_msg: &str,
    image_caption: Option<&str>,
) -> String {
    if !assistant_msg.trim().is_empty() {
        return assistant_msg.to_string();
    }
    if matches!(action, ActionType::ReplyImage | ActionType::ReplyTextImage) {
        let caption = image_caption.map(str::trim).unwrap_or("");
        if caption.is_empty() {
            return "[发送了一张照片]".to_string(); // consistent with the engine's Chinese image markers
        }
        return caption.to_string();
    }
    String::new()
}

/// Stable marker explaining why a `message`/`proactive` affinity event carries
/// no OpenRouter audit trio (`model`/`usage`/`generation_id` all NULL). The trio
/// is populated only from a *successful* `affinity_evaluation` call; whenever
/// that call is never made (gating below) the trio is legitimately NULL, and
/// this reason is stamped into the event `context` so the NULL is always
/// explainable ("no eval call was made", not "data lost"). `None` ⇒ the gate
/// passes and a call is attempted.
///
/// The reasons here are the *pre-attempt* ones, mirroring the old `run_eval`
/// gate exactly. `no_persona_or_affinity` — the one other genuine skip, decided
/// only after loading — is stamped at the call site. A call that was made and
/// FAILED is not a skip: it leaves no reason here and explains its NULL trio
/// through `llm_attempts` / `gateway_errors` instead.
fn eval_skip_reason(
    action: ActionType,
    user_msg_chars: usize,
    assistant_empty: bool,
    action_turn: bool,
) -> Option<&'static str> {
    match action {
        // Proactive turns keep rule-only deltas in v1 (no semantic eval).
        ActionType::Proactive => Some("proactive"),
        // Ghost takes the `record_ghost` path, which ignores `context` entirely —
        // this arm exists only for match exhaustiveness and is never persisted.
        ActionType::Ghost => Some("ghost"),
        // product_qa turns never reach the affinity-eval gate — post_process's
        // top-level match (persist_affinity) skips them before this helper is
        // called. Exhaustiveness only.
        ActionType::ProductQa => Some("product_qa"),
        // Image variants route through the same gate as ReplyText. For reply_image
        // the caller passes `image_caption` as the assistant-content proxy so an
        // image-send still moves affinity (assistant_empty=false when the caption
        // is set — and the generic photo marker keeps it false even when it isn't).
        ActionType::ReplyText | ActionType::ReplyImage | ActionType::ReplyTextImage => {
            // An action turn always has something to grade, however short its
            // text (spec 2026-10-05 §5.3).
            if user_msg_chars < AFFINITY_EVAL_MIN_CHARS && !action_turn {
                Some("short_user_msg")
            } else if assistant_empty {
                Some("empty_assistant")
            } else {
                None
            }
        }
    }
}

/// The lines a refused action drops this turn (spec 2026-10-05 §6.3; spec
/// 2026-11-27-together-action-groups-design.md §5.3); empty on every other
/// turn, on a refused tip, which drops nothing (spec
/// 2026-10-11 §6), and on an action the persona's `setting` rules out (spec
/// 2026-11-23-hot-spring-fight-challenge-bet-design.md §4; spec
/// 2026-11-24-focused-tone-four-together-actions-and-user-gender-design.md §6),
/// and on a refusal the plan marks free, one her period's roll ruled (spec
/// 2026-11-24-period-cycle-design.md §8).
fn tier_drop_for(
    event: &Event,
    plan: &ActionPlan,
    setting: impl Into<eros_engine_core::events::Worlds>,
) -> &'static [eros_engine_core::affinity::AffinityLine] {
    if plan.refusal_free || eros_engine_core::pde::world_ruled_out(event, setting) {
        return &[];
    }
    match (event, plan.action_response) {
        (
            Event::UserMessage {
                action: Some(a), ..
            },
            Some(eros_engine_core::types::ActionResponse::Refuse),
        ) => a.refusal_lines(),
        _ => &[],
    }
}

/// Marker for a *successful* eval whose `generation_id` came back `None`
/// — the join key to both the OpenRouter log and this call's
/// `engine.llm_generations` row. Two distinct causes land here and this
/// marker does not distinguish them: the salvaged-garble fallback in
/// `OpenRouterClient::execute` can return `Ok` with `generation_id: None`
/// (and `usage: None`) even though the call succeeded, and separately
/// `record_generation` itself returns `None` when the provider DID give an
/// id but the parent-table write failed (llm-generations-audit spec §6).
/// Either way "the call returned `Ok`" does not by itself guarantee an audit
/// trail. `None` ⇒ a usable id is present.
fn missing_generation_skip_reason(generation_id: Option<&str>) -> Option<&'static str> {
    generation_id.is_none().then_some("eval_no_generation_id")
}

/// Build the affinity event `context` JSON: the model's `affinity_reason` when a
/// successful eval produced one, and/or an `eval_skip_reason` marker when no
/// call was made (or a successful one came back without a join key).
///
/// The invariant: a row with a NULL `generation_id` is always explained —
/// either by an `eval_skip_reason` (no call was attempted) or by a non-empty
/// `llm_attempts` / `gateway_errors` (a call was attempted and failed). A
/// failed call is not a skip, so it writes no marker here.
fn build_affinity_context(reason: &str, skip_reason: Option<&str>) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    if !reason.is_empty() {
        map.insert(
            "affinity_reason".into(),
            serde_json::Value::String(reason.to_string()),
        );
    }
    if let Some(s) = skip_reason {
        map.insert(
            "eval_skip_reason".into(),
            serde_json::Value::String(s.to_string()),
        );
    }
    serde_json::Value::Object(map)
}

/// Build the affinity evaluator's two-message request: the static in-character
/// instruction as `system`, this turn's data as `user`. Split out as a pure
/// function so the call shape is unit-testable without an `AppState`.
fn affinity_eval_messages(
    persona_name: &str,
    affinity: &eros_engine_core::affinity::Affinity,
    user_msg: &str,
    assistant_msg: &str,
) -> Vec<ChatMessage> {
    vec![
        ChatMessage {
            role: "system".into(),
            content: crate::prompt::affinity_eval_system_prompt().to_string(),
        },
        ChatMessage {
            role: "user".into(),
            content: crate::prompt::affinity_eval_user_payload(
                persona_name,
                affinity,
                user_msg,
                assistant_msg,
            ),
        },
    ]
}

const SUMMARY_TASK: &str = "affinity_summary";
/// Judge reasons fed to the summarizer, newest-first (spec §5).
const SUMMARY_REASONS_LIMIT: i64 = 5;

/// Movement predicate (spec §4): rewrite the feeling clause only on turns
/// with real affinity movement. Purely ordinal — reads the judge's grades
/// and levels, never compares floats against band edges. In-turn band
/// crossings come with a grade ≥ 1, so nothing is missed; the exception is a
/// refused action's tier drop, which `post_process` ORs in separately. Silent
/// decay drift between sessions does not re-trigger (accepted lag — the
/// clause is narrative state, [mood]'s gates keep reading live floats).
/// Ghost turns never reach `post_process`, and the summarizer's inputs
/// carry no ghost signal — a ghost's fallout enters the clause via the
/// next evaluated turn.
fn movement_turn(
    grades: &eros_engine_core::affinity::AxisGrades,
    levels: &eros_engine_core::affinity::EndpointLevelReads,
) -> bool {
    grades.trust != 0
        || grades.intrigue != 0
        || grades.intimacy != 0
        || grades.tension != 0
        || levels.warmth.is_some_and(|l| l != 2)
        || levels.patience.is_some_and(|l| l != 2)
}

/// Raw shape of the summarizer's JSON output.
#[derive(Debug, serde::Deserialize)]
struct LlmAffinitySummary {
    clause: String,
}

/// Parse the summarizer output. Any failure — non-JSON, missing/blank
/// clause — is `None`: the caller keeps the old clause (spec §5 failure
/// handling), same fail-open posture as `parse_affinity_eval`.
fn parse_affinity_summary(raw: &str) -> Option<String> {
    let parsed: LlmAffinitySummary = super::parse_llm_json(raw)?;
    let clause = parsed.clause.trim();
    if clause.is_empty() {
        None
    } else {
        Some(clause.to_string())
    }
}

/// Build the summarizer's two-message request; pure, unit-testable without
/// an `AppState` — same split as `affinity_eval_messages`.
fn affinity_summary_messages(
    persona_name: &str,
    affinity: &eros_engine_core::affinity::Affinity,
    scope: eros_engine_core::scope::AffinityScope,
    reasons: &[String],
) -> Vec<ChatMessage> {
    vec![
        ChatMessage {
            role: "system".into(),
            content: crate::prompt::affinity_summary_system_prompt().to_string(),
        },
        ChatMessage {
            role: "user".into(),
            content: crate::prompt::affinity_summary_user_payload(
                persona_name,
                affinity,
                scope,
                reasons,
            ),
        },
    ]
}

/// Grades, endpoint level reads, the model's reason, the audit trio, the skip
/// marker, and every failed attempt — what one eval hands back to the caller.
type AffinityEvalOutcome = (
    eros_engine_core::affinity::AxisGrades,
    eros_engine_core::affinity::EndpointLevelReads,
    String,
    Option<String>,
    Option<&'static str>,
    Vec<eros_engine_llm::failure::AttemptFailure>,
);

/// Run the haiku affinity evaluator for one Reply turn. Returns the signed
/// judge grades, the snapped absolute patience read (`None` when the model
/// omitted it), the model's reason, and — last — every failed attempt, for the
/// event row's two audit columns. That list is populated on SUCCESS too: this
/// is the one call site that hands `execute` the whole `[primary] + fallback`
/// chain, so a primary that returned `529` before the fallback answered is
/// recorded here or nowhere. Any failure (LLM error, non-JSON, malformed
/// grades) yields all-zero grades + no patience read + empty reason so the rule
/// deltas still persist and the affinity write never fails because the
/// evaluator failed.
///
/// Those failures go to `companion_affinity_events` and nowhere else: the eval
/// runs after the response is already out, is fail-open, and "no affinity
/// judgment this turn" is a normal state a consumer cannot act on, so it is
/// deliberately absent from the SSE `final` frame (spec §6.1).
async fn evaluate_affinity(
    state: &AppState,
    session_id: Uuid,
    persona_name: &str,
    affinity: &eros_engine_core::affinity::Affinity,
    user_msg: &str,
    assistant_msg: &str,
    audit_user: Option<&str>,
) -> AffinityEvalOutcome {
    use eros_engine_core::affinity::{AxisGrades, EndpointLevelReads};

    let resolved = state.model_config.resolve(AFFINITY_TASK, None);
    // Kept out of the request so a failure that never reached a model (a local
    // timeout) still has a slug to name.
    let model_for_audit = resolved.model.clone();
    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: affinity_eval_messages(persona_name, affinity, user_msg, assistant_msg),
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: audit_user.map(String::from),
        task: Some(AFFINITY_TASK.into()),
        ..Default::default()
    };

    // The OpenRouter client has no request timeout of its own, and the
    // affinity write (incl. the already-computed rule deltas) waits on this
    // call — so an unbounded stall would delay or lose the turn's affinity
    // event. On elapse we fall back to rule-only deltas (the spec §4.5
    // "timeout → default" path).
    let limit = state.model_config.deadline(AFFINITY_TASK);
    let (raw, generation_id, recovered) =
        match tokio::time::timeout(limit, state.openrouter.execute(req)).await {
            Ok(Ok(resp)) => {
                let generation_id = super::record_generation(
                    &state.pool,
                    super::GenerationRecord {
                        task: AFFINITY_TASK,
                        session_id: Some(session_id),
                        generation_id: resp.generation_id.as_deref(),
                        model: resp.model.as_deref(),
                        served_model: resp.model.as_deref(),
                        usage: resp.usage.as_ref(),
                        first_token_ms: None,
                        duration_ms: Some(resp.duration_ms),
                    },
                )
                .await;
                // Spec §5.4: `failures` is populated on success too. This is
                // the ONLY call site that hands `execute` a real
                // `[primary] + fallback` chain, so it is the only place a hop
                // a fallback recovered from can be recorded at all — drop it
                // here and a 529-then-success turn persists nothing.
                (resp.reply, generation_id, resp.failures)
            }
            Ok(Err(e)) => {
                tracing::warn!("affinity eval LLM call failed: {e}");
                // A call WAS made and failed, so there is no skip reason: the
                // failure record is what explains the NULL trio.
                //
                // Unlike every other call site, this one hands `execute` the
                // whole `[model] + fallback` chain instead of walking it
                // itself, so a chain-exhausted error already carries EVERY
                // hop — keep them all rather than just the last.
                let failures = match &e {
                    eros_engine_llm::LlmError::Chain { failures } if !failures.is_empty() => {
                        failures.clone()
                    }
                    other => vec![eros_engine_llm::failure::AttemptFailure::from_llm_error(
                        AFFINITY_TASK,
                        &model_for_audit,
                        other,
                    )],
                };
                return (
                    AxisGrades::default(),
                    EndpointLevelReads::default(),
                    String::new(),
                    None,
                    None,
                    failures,
                );
            }
            Err(_elapsed) => {
                tracing::warn!("affinity eval timed out after {limit:?}; using rule-only deltas");
                return (
                    AxisGrades::default(),
                    EndpointLevelReads::default(),
                    String::new(),
                    None,
                    None,
                    vec![eros_engine_llm::failure::AttemptFailure::Gateway(
                        eros_engine_llm::failure::GatewayError {
                            task: AFFINITY_TASK.into(),
                            model: Some(model_for_audit),
                            kind: eros_engine_llm::failure::GatewayKind::TotalTimeout,
                            message: format!("affinity eval timeout after {}s", limit.as_secs()),
                        },
                    )],
                );
            }
        };

    let (grades, levels, reason) = parse_affinity_eval(&raw);
    tracing::debug!(affinity_reason = %reason, "affinity eval parsed");
    // Eval ran, but a salvaged response can still lack a generation_id — mark it
    // so a NULL audit join key is never left unexplained.
    let skip = missing_generation_skip_reason(generation_id.as_deref());
    (grades, levels, reason, generation_id, skip, recovered)
}

/// Rewrite the session's feeling clause (spec 2026-09-03 §5). Runs on
/// movement turns only, after the affinity write, request-scoped (billed
/// to the turn's user — not a sweeper, so no SYSTEM_AUDIT_USER). Reads the
/// POST-persist affinity row so the bands reflect this turn's movement.
/// Fail-open everywhere: any error warns and keeps the old clause; the
/// next movement turn rewrites anyway. `persona_name` is the one the eval
/// branch used this turn — every reachable movement turn had a successful
/// eval, so it is non-empty exactly when it matters.
async fn summarize_feeling(
    state: &AppState,
    session_id: Uuid,
    persona_name: &str,
    scope: eros_engine_core::scope::AffinityScope,
    audit_user: Option<&str>,
) {
    if persona_name.is_empty() {
        return; // no persona to voice the clause as
    }
    let repo = AffinityRepo { pool: &state.pool };
    let affinity = match repo.load(session_id).await {
        Ok(Some(a)) => a,
        _ => return, // archived mid-flight, or read error — keep old clause
    };
    let reasons = repo
        .recent_reasons(session_id, SUMMARY_REASONS_LIMIT)
        .await
        .unwrap_or_default();

    let resolved = state.model_config.resolve(SUMMARY_TASK, None);
    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: affinity_summary_messages(persona_name, &affinity, scope, &reasons),
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: audit_user.map(String::from),
        task: Some(SUMMARY_TASK.into()),
        ..Default::default()
    };
    let limit = state.model_config.deadline(SUMMARY_TASK);
    let resp = match tokio::time::timeout(limit, state.openrouter.execute(req)).await {
        Ok(Ok(resp)) => resp,
        Ok(Err(e)) => {
            tracing::warn!("affinity summary LLM call failed: {e}");
            return;
        }
        Err(_elapsed) => {
            tracing::warn!("affinity summary timed out after {limit:?}; keeping old clause");
            return;
        }
    };
    super::record_generation(
        &state.pool,
        super::GenerationRecord {
            task: SUMMARY_TASK,
            session_id: Some(session_id),
            generation_id: resp.generation_id.as_deref(),
            model: resp.model.as_deref(),
            served_model: resp.model.as_deref(),
            usage: resp.usage.as_ref(),
            first_token_ms: None,
            duration_ms: Some(resp.duration_ms),
        },
    )
    .await;
    let Some(clause) = parse_affinity_summary(&resp.reply) else {
        tracing::warn!("affinity summary output unparseable; keeping old clause");
        return;
    };
    // `affinity.updated_at` is the persisted state this clause summarizes;
    // the store's as-of guard drops the write if a summary derived from a
    // newer state already landed (overlapping movement turns).
    if let Err(e) = repo
        .set_feeling_clause(session_id, &clause, affinity.updated_at)
        .await
    {
        tracing::warn!("feeling_clause write failed: {e}");
    }
}

const INSIGHT_TASK: &str = "insight_extraction";

/// Per-call audit captured from one insight_extraction OpenRouter call that
/// returned a response. `None` (at the call site) means the call got no response
/// (transport error / timeout) → no row is written.
struct CallAudit {
    status: &'static str,
    payload: Option<serde_json::Value>,
    /// `record_generation`'s return value, never `resp.generation_id` — a
    /// caller passing the raw field would compile and silently reopen the
    /// unlaundered path `engine.llm_generations` exists to close. The model
    /// and usage for this call live in that table, not in the event row.
    generation_id: Option<String>,
}

/// A user turn that is a button press and nothing more: it carries an action,
/// no text of the user's own, and the action holds no words the user typed.
/// The marker of such a turn is worded whole by the engine.
fn button_only(action: Option<&eros_engine_core::types::UserAction>, content: &str) -> bool {
    action.is_some_and(|a| content.trim().is_empty() && !a.carries_user_words())
}

/// Top-level entry: extract the turn's facts, record them in the user's fact
/// ledger, and rebuild the derived profile once enough have piled up.
/// Writes one human_insights_events row per OpenRouter call that returned a
/// response. Fail-open: an audit-row or ledger write failure only warns and
/// never breaks the turn.
async fn extract_insights(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    message_id: Uuid,
    user_msg: &str,
    assistant_msg: &str,
    audit_user: Option<&str>,
) {
    let run_id = Uuid::new_v4();

    let (facts, facts_audit) = extract_facts(
        &state.openrouter,
        &state.model_config,
        &state.pool,
        session_id,
        user_msg,
        assistant_msg,
        audit_user,
    )
    .await;
    if let Some(a) = facts_audit {
        write_insight_event(
            &state.pool,
            run_id,
            user_id,
            session_id,
            message_id,
            "facts",
            a,
        )
        .await;
    }
    if facts.is_empty() {
        return;
    }

    let pending = record_facts(state, user_id, session_id, message_id, run_id, &facts).await;
    // The claim is taken before the rebuild so that overlapping turns and the
    // idle sweeper never rebuild the same user twice.
    if pending.is_some_and(|p| p >= REBUILD_K) {
        let claimed = (ProfileStateRepo { pool: &state.pool })
            .claim(user_id, state.config.profile_rebuild.claim_stale)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(%user_id, "profile rebuild claim failed: {e}");
                None
            });
        if let Some(token) = claimed {
            crate::pipeline::profile_rebuild::rebuild_user(state, user_id, token).await;
        }
    }
}

/// Record one run's facts in the ledger and add them to the user's rebuild
/// counter. Returns the counter after the bump, or `None` when either write
/// fails: a ledger failure must not move the counter, and a counter failure
/// leaves the idle sweeper without a count to act on until the next fact.
/// `None` too for an erased user, for whom neither write happens.
async fn record_facts(
    state: &AppState,
    user_id: Uuid,
    session_id: Uuid,
    message_id: Uuid,
    run_id: Uuid,
    facts: &[FactInput],
) -> Option<i32> {
    let src = FactSource {
        session_id: Some(session_id),
        message_id: Some(message_id),
        run_id: Some(run_id),
    };
    let written = match (HumanFactRepo { pool: &state.pool })
        .upsert_run(user_id, facts, &src)
        .await
    {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!(%user_id, "fact ledger write failed: {e}");
            return None;
        }
    };
    match (ProfileStateRepo { pool: &state.pool })
        .bump(user_id, written as i32)
        .await
    {
        Ok(pending) => pending,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild counter bump failed: {e}");
            None
        }
    }
}

/// Fail-open insert of one human_insights_events row. Never returns an
/// error to the caller — an audit-row failure must not break the chat turn.
async fn write_insight_event(
    pool: &sqlx::PgPool,
    run_id: Uuid,
    user_id: Uuid,
    session_id: Uuid,
    message_id: Uuid,
    stage: &'static str,
    audit: CallAudit,
) {
    let repo = InsightEventRepo { pool };
    let ev = InsightEventInsert {
        run_id,
        user_id,
        session_id: Some(session_id),
        message_id: Some(message_id),
        stage,
        status: audit.status,
        payload: audit.payload,
        generation_id: audit.generation_id,
    };
    if let Err(e) = repo.record(ev).await {
        tracing::warn!("insight event ({stage}) persist failed: {e}");
    }
}

async fn extract_facts(
    llm: &OpenRouterClient,
    model_config: &ModelConfig,
    pool: &sqlx::PgPool,
    session_id: Uuid,
    user_msg: &str,
    assistant_msg: &str,
    audit_user: Option<&str>,
) -> (Vec<FactInput>, Option<CallAudit>) {
    if user_msg.trim().is_empty() {
        return (vec![], None);
    }
    let Some(resolved) = model_config.resolve_insight_extract() else {
        // An absent `[tasks.insight_extraction]` section is the supported off
        // state: no instruction to extract with, so no call and no audit row.
        return (vec![], None);
    };

    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.extract_prompt,
            },
            ChatMessage {
                role: "user".into(),
                content: crate::prompt::facts_user_message(user_msg, assistant_msg),
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: audit_user.map(String::from),
        task: Some(INSIGHT_TASK.into()),
        ..Default::default()
    };

    let (raw, generation_id) = match llm.execute(req).await {
        Ok(resp) => {
            let generation_id = super::record_generation(
                pool,
                super::GenerationRecord {
                    task: INSIGHT_TASK,
                    session_id: Some(session_id),
                    generation_id: resp.generation_id.as_deref(),
                    model: resp.model.as_deref(),
                    served_model: resp.model.as_deref(),
                    usage: resp.usage.as_ref(),
                    first_token_ms: None,
                    duration_ms: Some(resp.duration_ms),
                },
            )
            .await;
            (resp.reply.trim().to_string(), generation_id)
        }
        Err(e) => {
            tracing::warn!("fact extraction LLM call failed: {e}");
            return (vec![], None);
        }
    };

    // Parse once; distinguish parse_error (no JSON at all) from empty/ok.
    let parsed = super::parse_llm_json::<serde_json::Value>(&raw);
    match parsed {
        Some(v) => {
            let (facts, ignored) = parse_fact_objects(&v);
            // Items outside the object contract are dropped, never repaired.
            // A prompt still on the string-array contract makes every item
            // land here, so the warning is the only sign that no fact reaches
            // the ledger.
            if ignored > 0 {
                tracing::warn!(
                    ignored,
                    "fact extraction: ignored fact items that are not objects with content \
                     (a prompt still on the string-array contract yields only these)"
                );
            }
            let status = if facts.is_empty() { "empty" } else { "ok" };
            // The audit row keeps the array exactly as the model emitted it.
            let emitted = v
                .get("facts")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([]));
            let audit = CallAudit {
                status,
                payload: Some(serde_json::json!({ "facts": emitted })),
                generation_id,
            };
            (facts, Some(audit))
        }
        None => (
            vec![],
            Some(CallAudit {
                status: "parse_error",
                payload: None,
                generation_id,
            }),
        ),
    }
}

/// The usable facts in `v["facts"]`, and how many array items were not usable
/// (not an object, or blank `content`). A missing or non-array `facts` is
/// `(vec![], 0)`.
fn parse_fact_objects(v: &serde_json::Value) -> (Vec<FactInput>, usize) {
    let Some(items) = v.get("facts").and_then(|a| a.as_array()) else {
        return (vec![], 0);
    };
    let facts: Vec<FactInput> = items.iter().filter_map(FactInput::from_json).collect();
    let ignored = items.len() - facts.len();
    (facts, ignored)
}

fn extract_facts_array(v: &serde_json::Value) -> Vec<String> {
    v.get("facts")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Extracts the `details` array; missing or non-array `details` ⇒ `[]`.
fn extract_details_array(v: &serde_json::Value) -> Vec<serde_json::Value> {
    v.get("details")
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default()
}

// ─── Character insights ────────────────────────────────────────────

const CHARACTER_EXTRACTION_TASK: &str = "character_insight_extraction";
const CHARACTER_STRUCTURING_TASK: &str = "character_insight_structuring";

/// Top-level entry for the character chain: extraction → structuring →
/// incremental `character_insights` apply. Writes one
/// `character_insights_events` row per OpenRouter call that returned a
/// response, tied by a shared `run_id`.
///
/// Fail-open throughout: an audit insert, a load, or an apply that fails only
/// warns. Nothing here may break the turn.
///
/// Four of the ten fields this writes — `current_situation`, `occupation`,
/// `location`, `relationships` — are read back into the chat prompt as
/// `[character_state]` (spec 2026-09-02-echo-cancellation-plus §4.5). The
/// rest (`habits`, `personal_values`, `desires`, `vulnerabilities`, `likes`,
/// `dislikes`) stay DB-only, and voice, PDE, and the world system still read
/// none of it.
#[allow(clippy::too_many_arguments)] // each arg is a distinct audit/context key
async fn extract_character_insights(
    state: &AppState,
    session_id: Uuid,
    live_session_id: Uuid,
    instance_id: Uuid,
    message_id: Uuid,
    user_msg: &str,
    assistant_msg: &str,
    audit_user: Option<&str>,
) {
    let run_id = Uuid::new_v4();

    let (facts, facts_audit) =
        extract_character_facts(state, session_id, user_msg, assistant_msg, audit_user).await;
    if let Some(a) = facts_audit {
        write_character_event(
            &state.pool,
            run_id,
            instance_id,
            session_id,
            message_id,
            "extraction",
            a,
        )
        .await;
    }
    if facts.is_empty() {
        return;
    }

    let repo = CharacterInsightRepo { pool: &state.pool };
    // A failed load must ABORT the run, not degrade to "no existing profile".
    // The structuring prompt asks for complete replacement values, so running it
    // without the stored row yields fields derived from this turn alone — and
    // `apply_extraction` would then overwrite however many turns of accumulated
    // profile with that narrower answer. A transient DB blip must not cost data.
    // `Ok(None)` is different: it genuinely means no row yet, and proceeds.
    let existing = match repo.load(instance_id).await {
        Ok(row) => row.map(|r| character_existing_json(&r)),
        Err(e) => {
            tracing::warn!("character_insights load failed, skipping structuring: {e}");
            return;
        }
    };

    let (structured, struct_audit) =
        structure_character_insights(state, session_id, &facts, existing.as_ref(), audit_user)
            .await;
    if let Some(a) = struct_audit {
        write_character_event(
            &state.pool,
            run_id,
            instance_id,
            session_id,
            message_id,
            "structuring",
            a,
        )
        .await;
    }
    if structured.as_object().is_none_or(|o| o.is_empty()) {
        return;
    }

    // The two calls above (extraction, then structuring) may together have
    // outlasted an archive; `_if_live` then writes nothing. `live_session_id`
    // is the session whose archive deletes this row: the turn's own on 1:1,
    // the speaker's member session on a group turn.
    if let Err(e) = repo
        .apply_extraction_if_live(live_session_id, instance_id, &structured)
        .await
    {
        tracing::warn!("character_insights apply failed: {e}");
    }
}

/// Fail-open insert of one `character_insights_events` row.
async fn write_character_event(
    pool: &sqlx::PgPool,
    run_id: Uuid,
    instance_id: Uuid,
    session_id: Uuid,
    message_id: Uuid,
    stage: &'static str,
    audit: CallAudit,
) {
    let repo = CharacterInsightEventRepo { pool };
    let ev = CharacterInsightEventInsert {
        run_id,
        instance_id,
        session_id: Some(session_id),
        message_id: Some(message_id),
        stage,
        status: audit.status,
        payload: audit.payload,
        generation_id: audit.generation_id,
    };
    if let Err(e) = repo.record(ev).await {
        tracing::warn!("character insight event ({stage}) persist failed: {e}");
    }
}

/// Stage 1. `None` for the resolved task is the feature's off switch — no
/// block, no calls, no rows.
async fn extract_character_facts(
    state: &AppState,
    session_id: Uuid,
    user_msg: &str,
    assistant_msg: &str,
    audit_user: Option<&str>,
) -> (Vec<String>, Option<CallAudit>) {
    if assistant_msg.trim().is_empty() {
        return (vec![], None);
    }
    let Some(resolved) = state.model_config.resolve_character_insight_extract() else {
        return (vec![], None);
    };

    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.extract_prompt,
            },
            ChatMessage {
                role: "user".into(),
                content: crate::prompt::facts_user_message(user_msg, assistant_msg),
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: audit_user.map(String::from),
        task: Some(CHARACTER_EXTRACTION_TASK.into()),
        ..Default::default()
    };

    let (raw, generation_id) = match state.openrouter.execute(req).await {
        Ok(resp) => {
            let generation_id = super::record_generation(
                &state.pool,
                super::GenerationRecord {
                    task: CHARACTER_EXTRACTION_TASK,
                    session_id: Some(session_id),
                    generation_id: resp.generation_id.as_deref(),
                    model: resp.model.as_deref(),
                    served_model: resp.model.as_deref(),
                    usage: resp.usage.as_ref(),
                    first_token_ms: None,
                    duration_ms: Some(resp.duration_ms),
                },
            )
            .await;
            (resp.reply.trim().to_string(), generation_id)
        }
        Err(e) => {
            tracing::warn!("character fact extraction LLM call failed: {e}");
            return (vec![], None);
        }
    };

    match super::parse_llm_json::<serde_json::Value>(&raw) {
        Some(v) => {
            let facts = extract_facts_array(&v);
            // `details` is opaque: the engine never validates its items nor
            // zips them against `facts`. That contract is prompt-level.
            let details = extract_details_array(&v);
            let status = if facts.is_empty() { "empty" } else { "ok" };
            // Build the payload BEFORE moving `facts` into the return tuple.
            let payload = serde_json::json!({ "facts": facts, "details": details });
            (
                facts,
                Some(CallAudit {
                    status,
                    payload: Some(payload),
                    generation_id,
                }),
            )
        }
        // The unparseable reply is KEPT: a whole-turn refusal and malformed
        // JSON are otherwise the same row. The character and user chains'
        // structuring stages keep it too; `extract_facts`, the human chain's
        // only stage, is the one place that still discards it.
        None => (
            vec![],
            Some(CallAudit {
                status: "parse_error",
                payload: Some(parse_error_payload(&raw)),
                generation_id,
            }),
        ),
    }
}

/// Stage 2. Parameters come from the dedicated block when present, else stage
/// 1's — never from global defaults (see `resolve_structuring`).
async fn structure_character_insights(
    state: &AppState,
    session_id: Uuid,
    facts: &[String],
    existing: Option<&serde_json::Value>,
    audit_user: Option<&str>,
) -> (serde_json::Value, Option<CallAudit>) {
    let empty = || serde_json::Value::Object(serde_json::Map::new());
    if facts.is_empty() {
        return (empty(), None);
    }

    let prompt = crate::prompt::extract_character_insights_prompt(facts, existing);
    let resolved = state
        .model_config
        .resolve_structuring(CHARACTER_STRUCTURING_TASK, CHARACTER_EXTRACTION_TASK);

    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![ChatMessage {
            role: "user".into(),
            content: prompt,
        }],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: audit_user.map(String::from),
        task: Some(CHARACTER_STRUCTURING_TASK.into()),
        ..Default::default()
    };

    let (raw, generation_id) = match state.openrouter.execute(req).await {
        Ok(r) => {
            let generation_id = super::record_generation(
                &state.pool,
                super::GenerationRecord {
                    task: CHARACTER_STRUCTURING_TASK,
                    session_id: Some(session_id),
                    generation_id: r.generation_id.as_deref(),
                    model: r.model.as_deref(),
                    served_model: r.model.as_deref(),
                    usage: r.usage.as_ref(),
                    first_token_ms: None,
                    duration_ms: Some(r.duration_ms),
                },
            )
            .await;
            (r.reply.trim().to_string(), generation_id)
        }
        Err(e) => {
            tracing::warn!("character structuring LLM call failed: {e}");
            return (empty(), None);
        }
    };

    let parsed = serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .filter(|v| v.is_object())
        .or_else(|| {
            super::find_json_block(&raw)
                .and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok())
                .filter(|v| v.is_object())
        });

    match parsed {
        Some(v) => {
            let status = if v.as_object().is_some_and(|o| o.is_empty()) {
                "empty"
            } else {
                "ok"
            };
            // Record which columns arrived pre-filled. Without it, a fact that
            // does not appear in the output is ambiguous between "dropped" and
            // "judged already covered".
            let mut audited = v.clone();
            if let Some(o) = audited.as_object_mut() {
                o.insert(
                    "_existing_keys".into(),
                    serde_json::json!(existing_keys(existing)),
                );
            }
            (
                v,
                Some(CallAudit {
                    status,
                    payload: Some(audited),
                    generation_id,
                }),
            )
        }
        None => (
            empty(),
            Some(CallAudit {
                status: "parse_error",
                payload: Some(parse_error_payload(&raw)),
                generation_id,
            }),
        ),
    }
}

// ─── User insights ─────────────────────────────────────────────────

const USER_EXTRACTION_TASK: &str = "user_insight_extraction";
const USER_STRUCTURING_TASK: &str = "user_insight_structuring";

/// Top-level entry for the user chain: extraction → structuring → incremental
/// `user_insights` apply. Writes one `user_insights_events` row per OpenRouter
/// call that returned a response, tied by a shared `run_id`. Every failure is
/// fail-open and warn-only; nothing here may break the turn.
///
/// The result is DB-only by design — nothing reads `user_insights` back into a
/// prompt (spec §6). This is NOT the `human_insights` chain: that one is keyed
/// on `user_id`, is global, and is what feeds injection and matching.
#[allow(clippy::too_many_arguments)] // each arg is a distinct audit/context key
async fn extract_user_insights(
    state: &AppState,
    session_id: Uuid,
    live_session_id: Uuid,
    instance_id: Uuid,
    message_id: Uuid,
    user_msg: &str,
    assistant_msg: &str,
    audit_user: Option<&str>,
) {
    let run_id = Uuid::new_v4();

    let (facts, facts_audit) =
        extract_user_facts(state, session_id, user_msg, assistant_msg, audit_user).await;
    if let Some(a) = facts_audit {
        write_user_event(
            &state.pool,
            run_id,
            instance_id,
            session_id,
            message_id,
            "extraction",
            a,
        )
        .await;
    }
    if facts.is_empty() {
        return;
    }

    let repo = UserInsightRepo { pool: &state.pool };
    // A failed load must ABORT the run, not degrade to "no existing profile".
    // The structuring prompt asks for complete replacement values, so running it
    // without the stored row yields fields derived from this turn alone — and
    // `apply_extraction` would then overwrite however many turns of accumulated
    // profile with that narrower answer. `Ok(None)` is different: it genuinely
    // means no row yet, and proceeds.
    let existing = match repo.load(instance_id).await {
        Ok(row) => row.map(|r| user_existing_json(&r)),
        Err(e) => {
            tracing::warn!("user_insights load failed, skipping structuring: {e}");
            return;
        }
    };

    let (structured, struct_audit) =
        structure_user_insights(state, session_id, &facts, existing.as_ref(), audit_user).await;
    if let Some(a) = struct_audit {
        write_user_event(
            &state.pool,
            run_id,
            instance_id,
            session_id,
            message_id,
            "structuring",
            a,
        )
        .await;
    }
    if structured.as_object().is_none_or(|o| o.is_empty()) {
        return;
    }

    // The two calls above may together have outlasted an archive; `_if_live`
    // then writes nothing. `live_session_id` is the session whose archive
    // deletes this row, as on the character chain.
    if let Err(e) = repo
        .apply_extraction_if_live(live_session_id, instance_id, &structured)
        .await
    {
        tracing::warn!("user_insights apply failed: {e}");
    }
}

/// Fail-open insert of one `user_insights_events` row.
async fn write_user_event(
    pool: &sqlx::PgPool,
    run_id: Uuid,
    instance_id: Uuid,
    session_id: Uuid,
    message_id: Uuid,
    stage: &'static str,
    audit: CallAudit,
) {
    let repo = UserInsightEventRepo { pool };
    let ev = UserInsightEventInsert {
        run_id,
        instance_id,
        session_id: Some(session_id),
        message_id: Some(message_id),
        stage,
        status: audit.status,
        payload: audit.payload,
        generation_id: audit.generation_id,
    };
    if let Err(e) = repo.record(ev).await {
        tracing::warn!("user insight event ({stage}) persist failed: {e}");
    }
}

/// Stage 1. `None` for the resolved task is the feature's off switch — no
/// block, no calls, no rows.
async fn extract_user_facts(
    state: &AppState,
    session_id: Uuid,
    user_msg: &str,
    assistant_msg: &str,
    audit_user: Option<&str>,
) -> (Vec<String>, Option<CallAudit>) {
    // Unlike extract_character_facts (which mines only the AI's line and so
    // only needs assistant_msg non-blank), this chain mines the USER's line
    // from a two-party turn. run()'s outer guard checks `!user_msg.is_empty()`
    // without trimming, so a whitespace-only user turn still reaches here; if
    // this only checked assistant_msg, that turn would spend a call asking
    // the model to mine *user* facts from "用户:    \nAI: <reply>" — exactly
    // the input most likely to produce the cross-attribution the prompt's own
    // rules exist to prevent. Require both sides non-blank.
    if user_msg.trim().is_empty() || assistant_msg.trim().is_empty() {
        return (vec![], None);
    }
    let Some(resolved) = state.model_config.resolve_user_insight_extract() else {
        return (vec![], None);
    };

    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.extract_prompt,
            },
            ChatMessage {
                role: "user".into(),
                content: crate::prompt::facts_user_message(user_msg, assistant_msg),
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: audit_user.map(String::from),
        task: Some(USER_EXTRACTION_TASK.into()),
        ..Default::default()
    };

    let (raw, generation_id) = match state.openrouter.execute(req).await {
        Ok(resp) => {
            let generation_id = super::record_generation(
                &state.pool,
                super::GenerationRecord {
                    task: USER_EXTRACTION_TASK,
                    session_id: Some(session_id),
                    generation_id: resp.generation_id.as_deref(),
                    model: resp.model.as_deref(),
                    served_model: resp.model.as_deref(),
                    usage: resp.usage.as_ref(),
                    first_token_ms: None,
                    duration_ms: Some(resp.duration_ms),
                },
            )
            .await;
            (resp.reply.trim().to_string(), generation_id)
        }
        Err(e) => {
            tracing::warn!("user fact extraction LLM call failed: {e}");
            return (vec![], None);
        }
    };

    match super::parse_llm_json::<serde_json::Value>(&raw) {
        Some(v) => {
            let facts = extract_facts_array(&v);
            // `details` is opaque: the engine never validates its items nor
            // zips them against `facts`. That contract is prompt-level.
            let details = extract_details_array(&v);
            let status = if facts.is_empty() { "empty" } else { "ok" };
            let payload = serde_json::json!({ "facts": facts, "details": details });
            (
                facts,
                Some(CallAudit {
                    status,
                    payload: Some(payload),
                    generation_id,
                }),
            )
        }
        None => (
            vec![],
            Some(CallAudit {
                status: "parse_error",
                payload: Some(parse_error_payload(&raw)),
                generation_id,
            }),
        ),
    }
}

/// Stage 2. Parameters come from the dedicated block when present, else stage
/// 1's — never from global defaults (see `resolve_structuring`).
async fn structure_user_insights(
    state: &AppState,
    session_id: Uuid,
    facts: &[String],
    existing: Option<&serde_json::Value>,
    audit_user: Option<&str>,
) -> (serde_json::Value, Option<CallAudit>) {
    let empty = || serde_json::Value::Object(serde_json::Map::new());
    if facts.is_empty() {
        return (empty(), None);
    }

    let prompt = crate::prompt::extract_user_insights_prompt(facts, existing);
    let resolved = state
        .model_config
        .resolve_structuring(USER_STRUCTURING_TASK, USER_EXTRACTION_TASK);

    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![ChatMessage {
            role: "user".into(),
            content: prompt,
        }],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: audit_user.map(String::from),
        task: Some(USER_STRUCTURING_TASK.into()),
        ..Default::default()
    };

    let (raw, generation_id) = match state.openrouter.execute(req).await {
        Ok(r) => {
            let generation_id = super::record_generation(
                &state.pool,
                super::GenerationRecord {
                    task: USER_STRUCTURING_TASK,
                    session_id: Some(session_id),
                    generation_id: r.generation_id.as_deref(),
                    model: r.model.as_deref(),
                    served_model: r.model.as_deref(),
                    usage: r.usage.as_ref(),
                    first_token_ms: None,
                    duration_ms: Some(r.duration_ms),
                },
            )
            .await;
            (r.reply.trim().to_string(), generation_id)
        }
        Err(e) => {
            tracing::warn!("user structuring LLM call failed: {e}");
            return (empty(), None);
        }
    };

    match super::parse_llm_json::<serde_json::Value>(&raw) {
        Some(v) if v.is_object() => {
            let status = if v.as_object().is_some_and(|o| o.is_empty()) {
                "empty"
            } else {
                "ok"
            };
            // Record which columns arrived pre-filled. Without it, a fact that
            // does not appear in the output is ambiguous between "dropped" and
            // "judged already covered".
            let mut audited = v.clone();
            if let Some(o) = audited.as_object_mut() {
                o.insert(
                    "_existing_keys".into(),
                    serde_json::json!(existing_keys(existing)),
                );
            }
            (
                v,
                Some(CallAudit {
                    status,
                    payload: Some(audited),
                    generation_id,
                }),
            )
        }
        _ => (
            empty(),
            Some(CallAudit {
                status: "parse_error",
                payload: Some(parse_error_payload(&raw)),
                generation_id,
            }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::companion::testutil::seed_persona_instance;
    use eros_engine_core::events::Setting;
    use uuid::Uuid;

    // ─── Shared test seeding + mock-OpenRouter helpers ────────────────
    //
    // The human-chain insight tests and the user-insight tests share the same
    // seeding and mock-server shape.

    /// Seed a throwaway persona_instances row (genome + instance, random
    /// owner) and return its id. The user-insight chain is keyed on this,
    /// not on a user_id.
    async fn seed_instance(pool: &sqlx::PgPool) -> Uuid {
        seed_persona_instance(pool, Uuid::new_v4()).await
    }

    /// Seed a live (unarchived) chat_sessions row for `instance_id`, with a
    /// random user_id — the liveness check's only requirement is that the
    /// row exists and isn't archived.
    async fn seed_session(pool: &sqlx::PgPool, instance_id: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(Uuid::new_v4())
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Seed one assistant chat_messages row in `session_id` and return its id.
    async fn seed_assistant_message(pool: &sqlx::PgPool, session_id: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'assistant', 'seed') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// A persona named `name`, for the turns under test.
    fn persona_named(name: &str) -> CompanionPersona {
        use eros_engine_core::persona::{PersonaGenome, PersonaInstance};
        let instance_id = Uuid::new_v4();
        CompanionPersona {
            instance_id,
            genome: PersonaGenome {
                id: Some(Uuid::new_v4()),
                name: name.into(),
                system_prompt: format!("You are {name}."),
                tip_personality: None,
                art_metadata: serde_json::json!({}),
            },
            instance: PersonaInstance {
                id: instance_id,
                genome_id: None,
                owner_uid: Uuid::new_v4(),
                status: "active".into(),
            },
            items: vec![],
        }
    }

    /// A `role='user'` row for the turn under test. Since migration 0056 the
    /// affinity event FK-references it, so a `run()` test that asserts on
    /// affinity rows must seed it and pass its id in the `Event`.
    async fn seed_user_message(pool: &sqlx::PgPool, session_id: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', 'seed') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Mock OpenRouter that replies with the first entry whose
    /// `prompt_substring` appears anywhere in the outbound request, and
    /// records each request's wire `task` name, in order.
    ///
    /// `ChatRequest.task` is config-routing-only and is never put on the
    /// wire by `OpenRouterClient::execute` (see its field doc) — there is no
    /// default HTTP-layer signal to read it back from. This harness makes it
    /// observable the same way production already puts arbitrary data on the
    /// wire (spec 2026-08-02-provider-body-params): a caller that wants a
    /// request's task recorded as `Some(..)` rather than `None` must add a
    /// `[[providers.openrouter.body]]` rule to `model_config_toml` for that
    /// task, echoing the task name back into the body under a `task` key —
    /// e.g. `tasks = ["foo"]` / `params = { task = "foo" }`. A request whose
    /// task has no matching rule records `None`.
    ///
    /// The backing `MockServer` is deliberately leaked (`Box::leak`): it must
    /// outlive this function so the returned `AppState` keeps serving
    /// requests, and each call binds a fresh, isolated port, so the leak is
    /// bounded by one test process.
    async fn state_with_mock_openrouter_recording(
        pool: sqlx::PgPool,
        model_config_toml: &str,
        replies: Vec<(&'static str, &'static str)>,
    ) -> (
        AppState,
        std::sync::Arc<std::sync::Mutex<Vec<Option<String>>>>,
    ) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

        struct Recording {
            replies: Vec<(&'static str, &'static str)>,
            recorder: std::sync::Arc<std::sync::Mutex<Vec<Option<String>>>>,
        }
        impl Respond for Recording {
            fn respond(&self, request: &Request) -> ResponseTemplate {
                let task = serde_json::from_slice::<serde_json::Value>(&request.body)
                    .ok()
                    .and_then(|v| v.get("task").and_then(|t| t.as_str()).map(String::from));
                self.recorder.lock().unwrap().push(task);

                let body_str = String::from_utf8_lossy(&request.body);
                match self.replies.iter().find(|(sub, _)| body_str.contains(sub)) {
                    Some((_, content)) => {
                        let body = serde_json::json!({
                            "id": "gen-mock",
                            "model": "mock/model",
                            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
                            "choices": [{"message": {"content": content}}],
                        });
                        ResponseTemplate::new(200).set_body_json(body)
                    }
                    None => ResponseTemplate::new(500).set_body_string(format!(
                        "state_with_mock_openrouter: no reply configured for request body: {body_str}"
                    )),
                }
            }
        }

        let recorder = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(Recording {
                replies,
                recorder: recorder.clone(),
            })
            .mount(&mock)
            .await;
        let mock: &'static MockServer = Box::leak(Box::new(mock));

        let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(model_config_toml)
            .expect("valid model_config_toml");
        let body_rules = cfg.openrouter_body_rules();

        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(cfg);
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            )
            .with_openrouter_body_rules(body_rules),
        );
        (state, recorder)
    }

    /// The common case: same mock, recorder discarded.
    async fn state_with_mock_openrouter(
        pool: sqlx::PgPool,
        model_config_toml: &str,
        replies: Vec<(&'static str, &'static str)>,
    ) -> AppState {
        state_with_mock_openrouter_recording(pool, model_config_toml, replies)
            .await
            .0
    }

    #[test]
    fn client_id_from_event_forwards_user_only() {
        use eros_engine_core::types::LlmAudit;
        let mut metadata = serde_json::Map::new();
        metadata.insert("feature".into(), serde_json::Value::String("chat".into()));
        let event = Event::UserMessage {
            content: "hi".into(),
            message_id: Uuid::new_v4(),
            prompt_traits: Vec::new(),
            audit: Some(LlmAudit {
                user: Some("u_abc".into()),
                session_id: Some("s_xyz".into()),
                metadata: Some(metadata),
            }),
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        };
        // Only `user` is taken; session_id/metadata are ignored by design.
        assert_eq!(client_id_from_event(&event).as_deref(), Some("u_abc"));
    }

    #[test]
    fn client_id_from_event_none_when_no_audit() {
        let event = Event::UserMessage {
            content: "hi".into(),
            message_id: Uuid::new_v4(),
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        };
        assert_eq!(client_id_from_event(&event), None);
    }

    #[test]
    fn client_id_from_event_none_for_non_user_message() {
        let event = Event::ProactiveTrigger;
        assert_eq!(client_id_from_event(&event), None);
    }

    #[test]
    fn parse_fact_objects_reads_object_items() {
        let v = serde_json::json!({"facts": [
            {"content": "在深圳工作", "category": "fact", "domain": "career"},
            {"content": "喜欢爬山", "category": "preference"},
        ]});
        let (facts, ignored) = parse_fact_objects(&v);
        assert_eq!(ignored, 0);
        assert_eq!(facts.len(), 2);
        assert_eq!(facts[0].content, "在深圳工作");
        assert_eq!(facts[0].domain, "career");
        assert_eq!(facts[1].category, "preference");
        assert_eq!(
            facts[1].domain, "other",
            "a missing label folds, not rejects"
        );
    }

    #[test]
    fn parse_fact_objects_ignores_string_items() {
        let v = serde_json::json!({
            "facts": ["a", "b"],
            "details": [{"content": "a"}, {"content": "b"}],
        });
        let (facts, ignored) = parse_fact_objects(&v);
        assert!(facts.is_empty());
        assert_eq!(ignored, 2);
    }

    #[test]
    fn parse_fact_objects_skips_blank_content_items() {
        let v = serde_json::json!({"facts": [
            {"content": "   "},
            {"content": "ok"},
            {"domain": "career"},
            {"content": 7},
            42,
        ]});
        let (facts, ignored) = parse_fact_objects(&v);
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].content, "ok");
        assert_eq!(ignored, 4);
    }

    #[test]
    fn parse_fact_objects_missing_or_non_array_facts_is_empty() {
        for v in [
            serde_json::json!({}),
            serde_json::json!({"facts": null}),
            serde_json::json!({"facts": "oops"}),
            serde_json::json!({"facts": {"content": "x"}}),
            serde_json::json!(["x"]),
        ] {
            let (facts, ignored) = parse_fact_objects(&v);
            assert!(facts.is_empty(), "{v}");
            assert_eq!(ignored, 0, "{v}");
        }
    }

    #[test]
    fn extract_details_array_valid_array_returned_as_is() {
        let v = serde_json::json!({"facts": ["f1"], "details": [{"content": "f1"}]});
        assert_eq!(
            extract_details_array(&v),
            vec![serde_json::json!({"content": "f1"})]
        );
    }

    #[test]
    fn extract_details_array_missing_key_is_empty() {
        let v = serde_json::json!({"facts": ["f1"]});
        assert!(extract_details_array(&v).is_empty());
    }

    #[test]
    fn extract_details_array_string_value_is_empty() {
        let v = serde_json::json!({"facts": ["f1"], "details": "oops"});
        assert!(extract_details_array(&v).is_empty());
    }

    #[test]
    fn extract_details_array_number_value_is_empty() {
        let v = serde_json::json!({"facts": ["f1"], "details": 42});
        assert!(extract_details_array(&v).is_empty());
    }

    #[test]
    fn parse_affinity_eval_valid_grades_levels_and_reason() {
        let raw = r#"{"warmth":3,"trust":{"grade":1,"direction":"up"},"intimacy":{"grade":3,"direction":"up"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":1,"direction":"down"},"patience":2,"reason":"暖"}"#;
        let (g, lv, reason) = parse_affinity_eval(raw);
        assert_eq!(g.trust, 1);
        assert_eq!(g.intimacy, 3);
        assert_eq!(g.intrigue, 0);
        assert_eq!(g.tension, -1, "direction down folds to a negative grade");
        assert_eq!(lv.warmth, Some(3));
        assert_eq!(lv.patience, Some(2));
        assert_eq!(reason, "暖");
    }

    /// A malformed bucket rejects the WHOLE verdict — the engine refuses to
    /// guess what an out-of-range / fractional grade or an unknown direction
    /// meant. Rule deltas persist regardless, so nothing is lost but the eval.
    #[test]
    fn parse_affinity_eval_rejects_malformed_grades_wholesale() {
        use eros_engine_core::affinity::{AxisGrades, EndpointLevelReads};
        for raw in [
            // out-of-range bucket
            r#"{"trust":{"grade":5,"direction":"up"},"intimacy":{"grade":1,"direction":"up"},"reason":"x"}"#,
            // negative bucket (sign belongs to direction, not the grade)
            r#"{"trust":{"grade":-1,"direction":"up"},"reason":"x"}"#,
            // fractional bucket — 3.0 explicitly stopped asking for numbers
            r#"{"trust":{"grade":1.5,"direction":"up"},"reason":"x"}"#,
            // unknown direction
            r#"{"trust":{"grade":1,"direction":"sideways"},"reason":"x"}"#,
            // wrong-typed grade
            r#"{"trust":{"grade":true,"direction":"up"},"reason":"x"}"#,
        ] {
            let (g, lv, reason) = parse_affinity_eval(raw);
            assert_eq!(g, AxisGrades::default(), "whole verdict zeroed: {raw}");
            assert_eq!(
                lv,
                EndpointLevelReads::default(),
                "levels distrusted with the verdict: {raw}"
            );
            assert!(reason.is_empty(), "reason distrusted too: {raw}");
        }
    }

    /// A malformed LEVEL rejects the whole verdict too — same policy as the
    /// grades: 4.0's judge contract has exactly two shapes, and anything else
    /// is not worth guessing about.
    #[test]
    fn parse_affinity_eval_rejects_malformed_levels_wholesale() {
        use eros_engine_core::affinity::{AxisGrades, EndpointLevelReads};
        for raw in [
            r#"{"warmth":5,"trust":{"grade":2,"direction":"up"},"reason":"x"}"#, // out of 1..=3
            r#"{"warmth":0,"reason":"x"}"#,                                      // below range
            r#"{"warmth":1.5,"reason":"x"}"#,                                    // fractional
            r#"{"warmth":true,"reason":"x"}"#,                                   // wrong type
            r#"{"patience":{"grade":2},"reason":"x"}"#, // 3.x object shape on an endpoint
            r#"{"patience":"abc","reason":"x"}"#,       // non-numeric string
            r#"{"patience":"NaN","reason":"x"}"#,       // non-finite
        ] {
            let (g, lv, reason) = parse_affinity_eval(raw);
            assert_eq!(g, AxisGrades::default(), "whole verdict zeroed: {raw}");
            assert_eq!(lv, EndpointLevelReads::default(), "levels zeroed: {raw}");
            assert!(reason.is_empty(), "reason distrusted too: {raw}");
        }
    }

    /// Formatting slips that are unambiguous ARE salvaged: a quoted integer
    /// grade or level, an omitted direction (defaults up), an omitted grade (0).
    #[test]
    fn parse_affinity_eval_salvages_unambiguous_slips() {
        let raw = r#"{"warmth":"3","trust":{"grade":"2"},"intimacy":{"direction":"down"},"patience":"2","reason":"x"}"#;
        let (g, lv, _) = parse_affinity_eval(raw);
        assert_eq!(
            g.trust, 2,
            "quoted integer grade + missing direction salvaged"
        );
        assert_eq!(g.intimacy, 0, "missing grade means nothing happened");
        assert_eq!(lv.warmth, Some(3), "quoted integer level is salvaged");
        assert_eq!(lv.patience, Some(2));
    }

    /// Omitted / null levels are a HOLD, not an error: the judge saying
    /// nothing about an endpoint keeps the stored level.
    #[test]
    fn parse_affinity_eval_absent_levels_hold() {
        use eros_engine_core::affinity::EndpointLevelReads;
        for raw in [
            r#"{"trust":{"grade":1,"direction":"up"},"reason":"x"}"#,
            r#"{"warmth":null,"patience":null,"trust":{"grade":1,"direction":"up"},"reason":"x"}"#,
        ] {
            let (g, lv, _) = parse_affinity_eval(raw);
            assert_eq!(g.trust, 1, "grades unaffected: {raw}");
            assert_eq!(
                lv,
                EndpointLevelReads::default(),
                "omitted level → hold: {raw}"
            );
        }
    }

    #[test]
    fn parse_affinity_eval_garbage_returns_default() {
        use eros_engine_core::affinity::{AxisGrades, EndpointLevelReads};
        let (g, lv, reason) = parse_affinity_eval("not json at all");
        assert_eq!(g, AxisGrades::default());
        assert_eq!(lv, EndpointLevelReads::default());
        assert!(reason.is_empty());
    }

    #[test]
    fn parse_affinity_eval_missing_fields_default_zero() {
        let raw = r#"{"warmth":2,"reason":"only a level"}"#;
        let (g, lv, _) = parse_affinity_eval(raw);
        assert_eq!(lv.warmth, Some(2));
        assert_eq!(g.trust, 0);
        assert_eq!(g.intimacy, 0);
    }

    #[test]
    fn parse_affinity_eval_extracts_from_fenced_block() {
        let raw = "```json\n{\"warmth\":2,\"trust\":{\"grade\":1,\"direction\":\"up\"},\"reason\":\"fenced\"}\n```";
        let (g, lv, reason) = parse_affinity_eval(raw);
        assert_eq!(g.trust, 1);
        assert_eq!(lv.warmth, Some(2));
        assert_eq!(reason, "fenced");
    }

    #[test]
    fn eval_skip_reason_never_short_gates_an_action_turn() {
        assert_eq!(
            eval_skip_reason(ActionType::ReplyText, 3, false, false),
            Some("short_user_msg"),
            "control: a 3-char plain turn is skipped"
        );
        assert_eq!(
            eval_skip_reason(ActionType::ReplyText, 3, false, true),
            None
        );
        assert_eq!(
            eval_skip_reason(ActionType::ReplyText, 3, true, true),
            Some("empty_assistant"),
            "the empty-assistant gate still applies"
        );
    }

    /// Spec 2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-
    /// design.md §2.3: the clothing actions a world without clothes refuses
    /// cost nothing; in `modern` they cost what they cost.
    #[test]
    fn a_world_without_clothes_refuses_its_clothing_actions_for_free() {
        use eros_engine_core::events::Setting;
        use eros_engine_core::types::{ActionResponse, ItemKind, UserAction, WearStyle};
        let event = |action: UserAction| Event::UserMessage {
            content: String::new(),
            message_id: Uuid::nil(),
            prompt_traits: vec![],
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: None,
            action: Some(action),
            outfit: None,
            fkk: false,
        };
        let refused = ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: Some(ActionResponse::Refuse),
            refusal_free: false,
        };
        for action in [
            UserAction::AskWear {
                style: Some(WearStyle::Maid),
                name: None,
            },
            UserAction::Strip,
            UserAction::AskStrip,
            UserAction::Gift {
                kind: ItemKind::Clothing,
                name: "红色旗袍".into(),
            },
        ] {
            assert!(
                tier_drop_for(&event(action.clone()), &refused, Setting::Unclothed).is_empty(),
                "{action:?}"
            );
            assert_eq!(
                tier_drop_for(&event(action.clone()), &refused, Setting::Modern),
                action.refusal_lines(),
                "{action:?}"
            );
            assert!(!action.refusal_lines().is_empty(), "{action:?}");
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-
    /// card-v1-6-2-worlds-design.md §6.2: the `toilet_together` a world
    /// without toilets refuses costs nothing; in any other world it costs
    /// what it costs.
    #[test]
    fn a_world_without_toilets_refuses_a_toilet_together_for_free() {
        use eros_engine_core::events::Setting;
        use eros_engine_core::types::{ActionResponse, UserAction};
        let mut toilet = user_turn("", Uuid::nil());
        if let Event::UserMessage { action, .. } = &mut toilet {
            *action = Some(UserAction::ToiletTogether);
        }
        let refused = ActionPlan {
            action_response: Some(ActionResponse::Refuse),
            ..reply_plan()
        };
        assert!(tier_drop_for(&toilet, &refused, Setting::NoToilets).is_empty());
        for setting in [Setting::Fantasy, Setting::Paleolithic, Setting::Rainforest] {
            assert_eq!(
                tier_drop_for(&toilet, &refused, setting),
                UserAction::ToiletTogether.refusal_lines(),
                "{setting:?}"
            );
        }
        assert!(!UserAction::ToiletTogether.refusal_lines().is_empty());
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §5.1: what a world
    /// refuses because the thing does not exist there costs nothing, alone
    /// or over a place; in any other world the refusal costs what it costs.
    #[test]
    fn a_world_refuses_what_does_not_exist_there_for_free() {
        use eros_engine_core::events::{Setting, Worlds};
        use eros_engine_core::types::{ActionResponse, GivenItem, UserAction};
        let give = |item| UserAction::Give {
            item,
            name: None,
            quantity: 1,
        };
        let refused = ActionPlan {
            action_response: Some(ActionResponse::Refuse),
            ..reply_plan()
        };
        for (world, action, elsewhere) in [
            (Setting::NoFirearms, give(GivenItem::Gun), Setting::Modern),
            (
                Setting::Atlantis,
                give(GivenItem::Gun),
                Setting::Mesopotamia,
            ),
            (
                Setting::Atlantis,
                give(GivenItem::Knife),
                Setting::Mesopotamia,
            ),
            (
                Setting::Atlantis,
                UserAction::FightTogether,
                Setting::Mesopotamia,
            ),
        ] {
            let mut turn = user_turn("", Uuid::nil());
            if let Event::UserMessage { action: a, .. } = &mut turn {
                *a = Some(action.clone());
            }
            for worlds in [
                Worlds::from(world),
                Worlds::of(&[elsewhere, world]),
                Worlds::of(&[world, elsewhere]),
            ] {
                assert!(
                    tier_drop_for(&turn, &refused, worlds).is_empty(),
                    "{action:?} in {worlds:?}"
                );
            }
            assert_eq!(
                tier_drop_for(&turn, &refused, elsewhere),
                action.refusal_lines(),
                "{action:?} in {elsewhere:?}"
            );
            assert!(!action.refusal_lines().is_empty(), "{action:?}");
        }
        // A gun is the one thing `no_firearms` refuses for free.
        let mut knife = user_turn("", Uuid::nil());
        if let Event::UserMessage { action, .. } = &mut knife {
            *action = Some(give(GivenItem::Knife));
        }
        assert_eq!(
            tier_drop_for(&knife, &refused, Setting::NoFirearms),
            give(GivenItem::Knife).refusal_lines()
        );
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §5.3: an `ask_wear` of a
    /// style a clothing rule does not leave is refused for free, alone or
    /// over a place; a style the rule leaves, and any style where no rule
    /// holds, costs what it costs when refused.
    #[test]
    fn a_clothing_rule_refuses_an_excluded_style_for_free() {
        use eros_engine_core::events::{Setting, Worlds};
        use eros_engine_core::types::{ActionResponse, UserAction, WearStyle};
        let ask = |style| UserAction::AskWear {
            style: Some(style),
            name: (style == WearStyle::Custom).then(|| "白衬衫".to_string()),
        };
        let refused = ActionPlan {
            action_response: Some(ActionResponse::Refuse),
            ..reply_plan()
        };
        // The rule, a style it does not leave, a style it leaves.
        for (rule, excluded, left) in [
            (Setting::NoUnderwear, WearStyle::Underwear, WearStyle::Towel),
            (Setting::NoUnderwear, WearStyle::Lingerie, WearStyle::Custom),
            (Setting::NoOuterwear, WearStyle::Maid, WearStyle::Underwear),
            (Setting::NoOuterwear, WearStyle::Custom, WearStyle::Lingerie),
            (Setting::LeafClothes, WearStyle::Underwear, WearStyle::Leaf),
            (Setting::LeafClothes, WearStyle::Custom, WearStyle::Leaves),
        ] {
            let turn = |style| {
                let mut turn = user_turn("", Uuid::nil());
                if let Event::UserMessage { action, .. } = &mut turn {
                    *action = Some(ask(style));
                }
                turn
            };
            for worlds in [
                Worlds::from(rule),
                Worlds::of(&[Setting::Modern, rule]),
                Worlds::of(&[rule, Setting::Seaside]),
            ] {
                assert!(
                    tier_drop_for(&turn(excluded), &refused, worlds).is_empty(),
                    "{excluded:?} in {worlds:?}"
                );
                assert_eq!(
                    tier_drop_for(&turn(left), &refused, worlds),
                    ask(left).refusal_lines(),
                    "{left:?} in {worlds:?}"
                );
            }
            // A nature place alone refuses nothing (§4.3).
            for elsewhere in [Setting::Modern, Setting::Seaside] {
                assert_eq!(
                    tier_drop_for(&turn(excluded), &refused, elsewhere),
                    ask(excluded).refusal_lines(),
                    "{excluded:?} in {elsewhere:?}"
                );
            }
            assert!(!ask(excluded).refusal_lines().is_empty(), "{excluded:?}");
            assert!(!ask(left).refusal_lines().is_empty(), "{left:?}");
        }
    }

    #[test]
    fn tier_drop_for_only_on_a_refused_action() {
        use eros_engine_core::affinity::AffinityLine;
        use eros_engine_core::types::{ActionResponse, GivenItem, UserAction};
        let event = |action: Option<UserAction>| Event::UserMessage {
            content: String::new(),
            message_id: Uuid::nil(),
            prompt_traits: vec![],
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: None,
            action,
            outfit: None,
            fkk: false,
        };
        let plan = |r: Option<ActionResponse>| ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: r,
            refusal_free: false,
        };
        let give = UserAction::Give {
            item: GivenItem::Alcohol,
            name: None,
            quantity: 1,
        };
        assert_eq!(
            tier_drop_for(
                &event(Some(give.clone())),
                &plan(Some(ActionResponse::Refuse)),
                Setting::Modern
            ),
            [AffinityLine::Bond]
        );
        assert_eq!(
            tier_drop_for(
                &event(Some(UserAction::Kiss)),
                &plan(Some(ActionResponse::Refuse)),
                Setting::Modern
            ),
            [AffinityLine::Chemistry]
        );
        assert_eq!(
            tier_drop_for(
                &event(Some(give)),
                &plan(Some(ActionResponse::Accept)),
                Setting::Modern
            ),
            [] as [AffinityLine; 0]
        );
        assert_eq!(
            tier_drop_for(&event(None), &plan(None), Setting::Modern),
            [] as [AffinityLine; 0]
        );
    }

    /// Spec 2026-11-23-hot-spring-fight-challenge-bet-design.md §4: a fight a
    /// modern persona's world rules out costs nothing; the judge's refusal of
    /// one a fantasy persona could have still drops bond.
    #[test]
    fn a_fight_the_world_rules_out_drops_nothing() {
        use eros_engine_core::affinity::AffinityLine;
        use eros_engine_core::types::{ActionResponse, UserAction};
        let event = |a: UserAction| Event::UserMessage {
            content: String::new(),
            message_id: Uuid::nil(),
            prompt_traits: vec![],
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: None,
            action: Some(a),
            outfit: None,
            fkk: false,
        };
        let refused = ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: Some(ActionResponse::Refuse),
            refusal_free: false,
        };
        let fight = event(UserAction::FightTogether);
        assert_eq!(
            tier_drop_for(&fight, &refused, Setting::Modern),
            [] as [AffinityLine; 0]
        );
        assert_eq!(
            tier_drop_for(&fight, &refused, Setting::Fantasy),
            // A fight is a thrill action (spec 2026-11-27-together-action-
            // groups-design.md §5.3).
            [AffinityLine::Bond]
        );
        assert_eq!(
            tier_drop_for(
                &event(UserAction::HotSpringTogether),
                &refused,
                Setting::Modern
            ),
            [AffinityLine::Bond]
        );
        // The three social actions of spec
        // 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
        // §5 cost nothing either.
        for a in [
            UserAction::Challenge,
            UserAction::Bet,
            UserAction::PlayMahjong,
            UserAction::PlayPoker,
            UserAction::ChallengeCooking,
        ] {
            for setting in [Setting::Modern, Setting::Fantasy] {
                assert_eq!(
                    tier_drop_for(&event(a.clone()), &refused, setting),
                    [] as [AffinityLine; 0],
                    "{a:?}"
                );
            }
        }
    }

    /// Spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-
    /// design.md §6: a cycle a fantasy persona's world rules out costs
    /// nothing; the judge's refusal of a cycle or a hike drops bond (spec
    /// 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §7).
    #[test]
    fn a_cycle_the_world_rules_out_drops_nothing() {
        use eros_engine_core::affinity::AffinityLine;
        use eros_engine_core::types::{ActionResponse, UserAction};
        let event = |a: UserAction| Event::UserMessage {
            content: String::new(),
            message_id: Uuid::nil(),
            prompt_traits: vec![],
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: None,
            action: Some(a),
            outfit: None,
            fkk: false,
        };
        let refused = ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: Some(ActionResponse::Refuse),
            refusal_free: false,
        };
        let cycle = event(UserAction::CycleTogether);
        assert_eq!(
            tier_drop_for(&cycle, &refused, Setting::Fantasy),
            [] as [AffinityLine; 0]
        );
        // Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §7.
        assert_eq!(
            tier_drop_for(&cycle, &refused, Setting::Modern),
            [AffinityLine::Bond]
        );
        let hike = event(UserAction::HikeTogether);
        assert_eq!(
            tier_drop_for(&hike, &refused, Setting::Fantasy),
            [AffinityLine::Bond]
        );
    }

    /// Spec 2026-11-24-period-cycle-design.md §8: a refusal her period's
    /// roll ruled before the judge costs nothing; the judge's own refusal of
    /// the same action still drops chemistry.
    #[test]
    fn a_refusal_her_period_ruled_drops_nothing() {
        use eros_engine_core::affinity::AffinityLine;
        use eros_engine_core::types::{ActionResponse, UserAction};
        let sex = Event::UserMessage {
            content: String::new(),
            message_id: Uuid::nil(),
            prompt_traits: vec![],
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: None,
            action: Some(UserAction::sex_together()),
            outfit: None,
            fkk: false,
        };
        let refused = |refusal_free: bool| ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: Some(ActionResponse::Refuse),
            refusal_free,
        };
        assert_eq!(
            tier_drop_for(&sex, &refused(false), Setting::Modern),
            [AffinityLine::Chemistry]
        );
        assert_eq!(
            tier_drop_for(&sex, &refused(true), Setting::Modern),
            [] as [AffinityLine; 0]
        );
        // A naked hot spring her period ruled out is free too (spec
        // 2026-11-27-together-action-groups-design.md §5.3).
        let with_action = |a: UserAction| {
            let mut e = sex.clone();
            if let Event::UserMessage { action, .. } = &mut e {
                *action = Some(a);
            }
            e
        };
        let naked_spring = with_action(UserAction::HotSpringNakedTogether);
        assert_eq!(
            tier_drop_for(&naked_spring, &refused(true), Setting::Modern),
            [] as [AffinityLine; 0]
        );
        let streak = with_action(UserAction::StreakTogether);
        assert_eq!(
            tier_drop_for(&streak, &refused(false), Setting::Modern),
            [AffinityLine::Bond, AffinityLine::Chemistry]
        );
    }

    #[test]
    fn a_refused_tip_drops_no_tier() {
        use eros_engine_core::types::{ActionResponse, UserAction};
        let event = Event::UserMessage {
            content: String::new(),
            message_id: Uuid::nil(),
            prompt_traits: vec![],
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: None,
            action: Some(UserAction::Tip { amount_usd: 20.0 }),
            outfit: None,
            fkk: false,
        };
        let plan = ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: Some(ActionResponse::Refuse),
            refusal_free: false,
        };
        assert!(tier_drop_for(&event, &plan, Setting::Modern).is_empty());
    }

    #[test]
    fn eval_skip_reason_none_only_for_substantive_text_reply() {
        // The one path that DOES run the eval (→ trio populated).
        assert_eq!(
            eval_skip_reason(ActionType::ReplyText, 10, false, false),
            None
        );
    }

    #[test]
    fn eval_skip_reason_text_reply_gates() {
        // Short user message (< AFFINITY_EVAL_MIN_CHARS) skips the eval.
        assert_eq!(
            eval_skip_reason(
                ActionType::ReplyText,
                AFFINITY_EVAL_MIN_CHARS - 1,
                false,
                false
            ),
            Some("short_user_msg")
        );
        // Boundary: exactly the threshold runs.
        assert_eq!(
            eval_skip_reason(ActionType::ReplyText, AFFINITY_EVAL_MIN_CHARS, false, false),
            None
        );
        // Empty assistant text skips even with a long user message.
        assert_eq!(
            eval_skip_reason(ActionType::ReplyText, 50, true, false),
            Some("empty_assistant")
        );
    }

    #[test]
    fn eval_runs_on_image_reply_with_text_or_prompt() {
        // reply_text_image with real text + adequate user msg → not skipped
        assert_eq!(
            eval_skip_reason(ActionType::ReplyTextImage, 10, false, false),
            None
        );
        // reply_image with empty assistant text but the caller supplies a non-empty
        // proxy (assistant_empty=false because image_caption is used) → not skipped
        assert_eq!(
            eval_skip_reason(ActionType::ReplyImage, 10, false, false),
            None
        );
        // image reply with empty proxy → empty_assistant
        assert_eq!(
            eval_skip_reason(ActionType::ReplyImage, 10, true, false),
            Some("empty_assistant")
        );
        // still gated by short user msg
        assert_eq!(
            eval_skip_reason(ActionType::ReplyTextImage, 2, false, false),
            Some("short_user_msg")
        );
        // Proactive and Ghost keep their dedicated skip reasons.
        assert_eq!(
            eval_skip_reason(ActionType::Proactive, 50, false, false),
            Some("proactive")
        );
        assert_eq!(
            eval_skip_reason(ActionType::Ghost, 50, false, false),
            Some("ghost")
        );
    }

    #[test]
    fn affinity_eval_text_prefers_text_then_caption_then_marker() {
        // assistant text wins whenever present
        assert_eq!(
            affinity_eval_text(ActionType::ReplyTextImage, "我在这儿", Some("在天台")),
            "我在这儿"
        );
        // image turn with no text: the caption is the proxy
        assert_eq!(
            affinity_eval_text(ActionType::ReplyImage, "", Some("在天台看夕阳")),
            "在天台看夕阳"
        );
        // image turn with no text and no caption: generic marker, so the turn
        // is still evaluated rather than tripping the empty_assistant gate
        assert_eq!(
            affinity_eval_text(ActionType::ReplyImage, "", None),
            "[发送了一张照片]"
        );
        assert_eq!(
            affinity_eval_text(ActionType::ReplyImage, "", Some("   ")),
            "[发送了一张照片]"
        );
        // non-image action with no text stays empty
        assert_eq!(affinity_eval_text(ActionType::ReplyText, "", None), "");
    }

    #[test]
    fn missing_generation_skip_reason_flags_a_missing_join_key() {
        // Two causes land on None and this marker does not distinguish them:
        // the salvaged-garble fallback returns Ok with no generation_id, and
        // record_generation returns None when the provider DID give an id but
        // the parent-table write failed. Either way the audit row's join key
        // is NULL and must be explained.
        assert_eq!(
            missing_generation_skip_reason(None),
            Some("eval_no_generation_id")
        );
        assert_eq!(missing_generation_skip_reason(Some("gen-1")), None);
    }

    #[test]
    fn build_affinity_context_shapes() {
        // Successful eval: reason only, no skip marker.
        assert_eq!(
            build_affinity_context("他主动分享", None),
            serde_json::json!({ "affinity_reason": "他主动分享" })
        );
        // Skipped eval (NULL trio): marker only, always explainable.
        assert_eq!(
            build_affinity_context("", Some("short_user_msg")),
            serde_json::json!({ "eval_skip_reason": "short_user_msg" })
        );
        // Empty reason + no skip → {}. Two ways to get here now: an eval that
        // ran and returned no reason, and an eval that FAILED — a failed call
        // is not a skip, so its explanation lives in the failure columns.
        assert_eq!(build_affinity_context("", None), serde_json::json!({}));
        // Defensive: both present coexist.
        assert_eq!(
            build_affinity_context("r", Some("eval_no_generation_id")),
            serde_json::json!({
                "affinity_reason": "r",
                "eval_skip_reason": "eval_no_generation_id"
            })
        );
    }

    /// Stage-1 config for the ledger tests; `profile_rebuild` falls back to this
    /// block, so a rebuild in these tests resolves a model too.
    const LEDGER_TEST_CONFIG: &str =
        "[tasks.insight_extraction]\nmodel=\"ins/m\"\nfilter_prompt=\"facts-sys-prompt-sentinel\"\n";

    /// Three distinct object facts, as the stage-1 prompt contract emits them.
    const THREE_FACTS_REPLY: &str = r#"{"facts":[
        {"content":"用户在深圳工作","category":"fact","domain":"career","evidence_type":"explicit_statement","temporality":"current","persistence":"stable","confidence":"high"},
        {"content":"用户养了一只猫","category":"fact","domain":"lifestyle"},
        {"content":"用户喜欢爬山","category":"preference","domain":"hobby"}
    ]}"#;

    /// `(live user id, session id, message id)` with the FK targets seeded.
    async fn seed_turn(pool: &sqlx::PgPool) -> (Uuid, Uuid, Uuid) {
        let session_id = seed_session(pool, seed_instance(pool).await).await;
        let message_id = seed_user_message(pool, session_id).await;
        (Uuid::new_v4(), session_id, message_id)
    }

    async fn ledger_count(pool: &sqlx::PgPool, user_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.human_facts WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn insight_extraction_writes_the_facts_event(pool: sqlx::PgPool) {
        use wiremock::matchers::{body_string_contains, method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;

        // Stage-1 facts call → non-empty facts. Matched by a substring unique to
        // the system message (filter_prompt sentinel).
        let facts_body = serde_json::json!({
            "id": "gen-facts", "model": "ins/m",
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
            "choices": [{"message": {"content":
                "{\"facts\":[{\"content\":\"用户在深圳工作\",\"category\":\"fact\",\"domain\":\"career\",\"evidence_type\":\"explicit_statement\",\"temporality\":\"current\",\"persistence\":\"stable\",\"confidence\":\"high\"}]}"
            }}],
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("facts-sys-prompt-sentinel"))
            .respond_with(ResponseTemplate::new(200).set_body_json(facts_body))
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(LEDGER_TEST_CONFIG).unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        // Both ids are FK-referenced by the insight event since migration 0058.
        let (user_id, session_id, message_id) = seed_turn(&pool).await;

        extract_insights(
            &state,
            session_id,
            user_id,
            message_id,
            "我在深圳工作",
            "嗯嗯",
            None,
        )
        .await;

        let rows: Vec<(Uuid, String, Option<String>, Option<serde_json::Value>)> = sqlx::query_as(
            "SELECT run_id, status, generation_id, payload \
                 FROM engine.human_insights_events \
                 WHERE user_id = $1 AND stage = 'facts'",
        )
        .bind(user_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 1, "one facts row; got {rows:?}");
        assert_eq!(rows[0].1, "ok");
        assert_eq!(rows[0].2.as_deref(), Some("gen-facts"));
        // facts-stage payload is the array exactly as the model emitted it.
        let payload = rows[0].3.as_ref().expect("facts payload present");
        assert_eq!(payload["facts"][0]["content"], "用户在深圳工作");
        assert_eq!(payload["facts"][0]["category"], "fact");
        assert_eq!(payload["facts"][0]["confidence"], "high");
        let all_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.human_insights_events WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(all_events, 1, "stage 1 is the only audit row");

        // The ledger row points back at the same run, session and message.
        let (occurrences, last_run, last_session, last_message): (
            i32,
            Option<Uuid>,
            Option<Uuid>,
            Option<Uuid>,
        ) = sqlx::query_as(
            "SELECT occurrences, last_run_id, last_session_id, last_message_id \
             FROM engine.human_facts WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(occurrences, 1);
        assert_eq!(
            last_run,
            Some(rows[0].0),
            "ledger row and event share a run"
        );
        assert_eq!(last_session, Some(session_id));
        assert_eq!(last_message, Some(message_id));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn insight_extraction_empty_facts_writes_one_event(pool: sqlx::PgPool) {
        // The facts call returns an empty list ⇒ status='empty', no ledger write.
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            LEDGER_TEST_CONFIG,
            vec![("facts-sys-prompt-sentinel", r#"{"facts":[]}"#)],
        )
        .await;

        let (user_id, session_id, message_id) = seed_turn(&pool).await;
        extract_insights(
            &state, session_id, user_id, message_id, "hi there", "嗯嗯", None,
        )
        .await;

        assert_eq!(
            recorder.lock().unwrap().len(),
            1,
            "stage 1 is the only call"
        );
        let rows: Vec<(String, String, Option<serde_json::Value>)> = sqlx::query_as(
            "SELECT stage, status, payload FROM engine.human_insights_events WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 1, "only the facts row; got {rows:?}");
        assert_eq!(rows[0].0, "facts");
        assert_eq!(rows[0].1, "empty");
        assert_eq!(
            rows[0].2,
            Some(serde_json::json!({"facts": []})),
            "empty run still writes the uniform object payload"
        );
        assert_eq!(ledger_count(&pool, user_id).await, 0);
        assert!(ProfileStateRepo { pool: &pool }
            .load(user_id)
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn insight_extraction_facts_parse_error_writes_one_event(pool: sqlx::PgPool) {
        // Non-JSON garbage ⇒ status='parse_error', payload NULL, nothing ledgered.
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            LEDGER_TEST_CONFIG,
            vec![("facts-sys-prompt-sentinel", "这不是 JSON")],
        )
        .await;

        let (user_id, session_id, message_id) = seed_turn(&pool).await;
        extract_insights(
            &state, session_id, user_id, message_id, "hi there", "嗯嗯", None,
        )
        .await;

        assert_eq!(
            recorder.lock().unwrap().len(),
            1,
            "stage 1 is the only call"
        );
        let rows: Vec<(String, String, Option<serde_json::Value>)> = sqlx::query_as(
            "SELECT stage, status, payload FROM engine.human_insights_events WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 1, "only the facts row; got {rows:?}");
        assert_eq!(rows[0].0, "facts");
        assert_eq!(rows[0].1, "parse_error");
        assert_eq!(rows[0].2, None, "parse_error ⇒ NULL payload");
        assert_eq!(ledger_count(&pool, user_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn insight_extraction_audit_payload_is_the_facts_array_only(pool: sqlx::PgPool) {
        // A stray sibling key from an older prompt must not reach the audit row.
        let (state, _) = state_with_mock_openrouter_recording(
            pool.clone(),
            LEDGER_TEST_CONFIG,
            vec![(
                "facts-sys-prompt-sentinel",
                r#"{"facts":[{"content":"用户在深圳工作","domain":"career"}],"details":[{"content":"x"}]}"#,
            )],
        )
        .await;

        let (user_id, session_id, message_id) = seed_turn(&pool).await;
        extract_insights(
            &state,
            session_id,
            user_id,
            message_id,
            "我在深圳工作",
            "嗯嗯",
            None,
        )
        .await;

        let rows: Vec<(String, Option<serde_json::Value>)> = sqlx::query_as(
            "SELECT status, payload FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'facts'",
        )
        .bind(user_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "ok");
        assert_eq!(
            rows[0].1,
            Some(serde_json::json!({"facts": [{"content": "用户在深圳工作", "domain": "career"}]})),
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn insight_extraction_legacy_string_facts_write_no_ledger(pool: sqlx::PgPool) {
        // A prompt still on the string-array contract yields no usable fact:
        // the audit row keeps what the model said, the ledger stays untouched.
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            LEDGER_TEST_CONFIG,
            vec![(
                "facts-sys-prompt-sentinel",
                r#"{"facts":["a","b"],"details":[]}"#,
            )],
        )
        .await;

        let (user_id, session_id, message_id) = seed_turn(&pool).await;
        extract_insights(
            &state, session_id, user_id, message_id, "hi there", "嗯嗯", None,
        )
        .await;

        assert_eq!(recorder.lock().unwrap().len(), 1, "no rebuild");
        let (status, payload): (String, Option<serde_json::Value>) = sqlx::query_as(
            "SELECT status, payload FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'facts'",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "empty");
        assert_eq!(payload, Some(serde_json::json!({"facts": ["a", "b"]})));
        assert_eq!(ledger_count(&pool, user_id).await, 0);
        assert!(ProfileStateRepo { pool: &pool }
            .load(user_id)
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn record_facts_writes_the_ledger_and_bumps_pending(pool: sqlx::PgPool) {
        let state = crate::routes::companion::test_state(pool.clone());
        let (user_id, session_id, message_id) = seed_turn(&pool).await;
        let facts: Vec<FactInput> = serde_json::from_str::<serde_json::Value>(THREE_FACTS_REPLY)
            .unwrap()["facts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(FactInput::from_json)
            .collect();
        assert_eq!(facts.len(), 3);

        let pending = record_facts(
            &state,
            user_id,
            session_id,
            message_id,
            Uuid::new_v4(),
            &facts,
        )
        .await;
        assert_eq!(pending, Some(3));
        assert_eq!(ledger_count(&pool, user_id).await, 3);
        let s = ProfileStateRepo { pool: &pool }
            .load(user_id)
            .await
            .unwrap()
            .expect("state row exists");
        assert_eq!((s.pending_facts, s.rebuild_failures), (3, 0));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn below_k_ledgers_facts_without_a_rebuild(pool: sqlx::PgPool) {
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            LEDGER_TEST_CONFIG,
            vec![("facts-sys-prompt-sentinel", THREE_FACTS_REPLY)],
        )
        .await;
        let (user_id, session_id, message_id) = seed_turn(&pool).await;
        ProfileStateRepo { pool: &pool }
            .bump(user_id, 16)
            .await
            .unwrap();

        extract_insights(
            &state,
            session_id,
            user_id,
            message_id,
            "我在深圳工作",
            "嗯嗯",
            None,
        )
        .await;

        assert_eq!(recorder.lock().unwrap().len(), 1, "19 < K: stage 1 only");
        let s = ProfileStateRepo { pool: &pool }
            .load(user_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.claimed_at), (19, None));
        assert_eq!(ledger_count(&pool, user_id).await, 3);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn crossing_k_claims_and_rebuilds_once(pool: sqlx::PgPool) {
        // Only stage 1 has a configured reply; the rebuild request gets a 500,
        // so the rebuild ends Failed and keeps its pending count.
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            LEDGER_TEST_CONFIG,
            vec![("facts-sys-prompt-sentinel", THREE_FACTS_REPLY)],
        )
        .await;
        let (user_id, session_id, message_id) = seed_turn(&pool).await;
        ProfileStateRepo { pool: &pool }
            .bump(user_id, 18)
            .await
            .unwrap();

        extract_insights(
            &state,
            session_id,
            user_id,
            message_id,
            "我在深圳工作",
            "嗯嗯",
            None,
        )
        .await;

        assert_eq!(
            recorder.lock().unwrap().len(),
            2,
            "stage 1, then exactly one rebuild call"
        );
        let s = ProfileStateRepo { pool: &pool }
            .load(user_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (s.pending_facts, s.rebuild_failures, s.claimed_at),
            (21, 1, None),
            "the failed rebuild released its claim and kept the count"
        );
        assert_eq!(ledger_count(&pool, user_id).await, 3);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn crossing_k_under_a_live_claim_does_not_rebuild(pool: sqlx::PgPool) {
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            LEDGER_TEST_CONFIG,
            vec![("facts-sys-prompt-sentinel", THREE_FACTS_REPLY)],
        )
        .await;
        let (user_id, session_id, message_id) = seed_turn(&pool).await;
        let repo = ProfileStateRepo { pool: &pool };
        repo.bump(user_id, 18).await.unwrap();
        assert!(repo
            .claim(user_id, state.config.profile_rebuild.claim_stale)
            .await
            .unwrap()
            .is_some());

        extract_insights(
            &state,
            session_id,
            user_id,
            message_id,
            "我在深圳工作",
            "嗯嗯",
            None,
        )
        .await;

        assert_eq!(
            recorder.lock().unwrap().len(),
            1,
            "another worker holds the claim: stage 1 only"
        );
        let s = repo.load(user_id).await.unwrap().unwrap();
        assert_eq!((s.pending_facts, s.rebuild_failures), (21, 0));
        assert!(
            s.claimed_at.is_some(),
            "the other worker's claim is untouched"
        );
    }

    /// Proves the `task`-capture contract documented on
    /// `state_with_mock_openrouter_recording` actually round-trips: with a
    /// `[[providers.openrouter.body]]` rule echoing the task name onto the
    /// wire, the recorder observes it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn state_with_mock_openrouter_recording_captures_task_via_body_rules(pool: sqlx::PgPool) {
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool,
            "[providers.openrouter]\n\
             [[providers.openrouter.body]]\ntasks = [\"probe_task\"]\n\
             params = { task = \"probe_task\" }\n",
            vec![("probe", r#"{"ok":true}"#)],
        )
        .await;

        let _ = state
            .openrouter
            .execute(eros_engine_llm::openrouter::ChatRequest {
                model: "u/m".into(),
                messages: vec![eros_engine_llm::openrouter::ChatMessage {
                    role: "user".into(),
                    content: "probe".into(),
                }],
                temperature: 0.5,
                max_tokens: 16,
                task: Some("probe_task".into()),
                ..Default::default()
            })
            .await;

        assert_eq!(
            recorder.lock().unwrap().as_slice(),
            [Some("probe_task".to_string())],
        );
    }

    // ─── User insight chain ────────────────────────────────────────────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn user_insight_extraction_writes_two_events_and_the_row(pool: sqlx::PgPool) {
        let instance_id = seed_instance(&pool).await;
        let session_id = seed_session(&pool, instance_id).await;
        let message_id = seed_assistant_message(&pool, session_id).await;

        let state = state_with_mock_openrouter(
            pool.clone(),
            "[tasks.user_insight_extraction]\nmodel=\"u/m\"\nfilter_prompt=\"user-facts-sentinel\"\n",
            vec![
                (
                    "user-facts-sentinel",
                    r#"{"facts":["用户说他在深圳南山上班"],"details":[]}"#,
                ),
                ("user_insights schema", r#"{"location":"深圳南山"}"#),
            ],
        )
        .await;

        extract_user_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            message_id,
            "我在南山上班",
            "那你通勤久吗",
            None,
        )
        .await;

        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT stage, status FROM engine.user_insights_events \
             WHERE instance_id = $1 ORDER BY stage",
        )
        .bind(instance_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2, "extraction + structuring; got {rows:?}");
        assert_eq!(rows[0], ("extraction".to_string(), "ok".to_string()));
        assert_eq!(rows[1], ("structuring".to_string(), "ok".to_string()));

        let run_ids: Vec<uuid::Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT run_id FROM engine.user_insights_events WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(run_ids.len(), 1, "both stages share one run_id");

        let location: Option<String> =
            sqlx::query_scalar("SELECT location FROM engine.user_insights WHERE instance_id = $1")
                .bind(instance_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(location.as_deref(), Some("深圳南山"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn user_insight_extraction_empty_facts_writes_one_event_and_no_row(pool: sqlx::PgPool) {
        let instance_id = seed_instance(&pool).await;
        let session_id = seed_session(&pool, instance_id).await;
        let message_id = seed_assistant_message(&pool, session_id).await;

        // Recording variant so we can prove the stage-2 call never went out,
        // not just that the DB ended up with no second row (a stray call
        // that hits the mock's catch-all and 500s is swallowed by
        // `structure_user_insights`'s `Err(e) =>` arm the same way a call
        // that never happened would be — the row count alone can't tell
        // them apart).
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            "[tasks.user_insight_extraction]\nmodel=\"u/m\"\nfilter_prompt=\"user-facts-sentinel\"\n",
            vec![("user-facts-sentinel", r#"{"facts":[],"details":[]}"#)],
        )
        .await;

        extract_user_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            message_id,
            "嗯",
            "嗯嗯",
            None,
        )
        .await;

        assert_eq!(
            recorder.lock().unwrap().len(),
            1,
            "exactly one outbound call (stage 1); no stage-2 call when stage 1 is empty"
        );

        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT stage, status FROM engine.user_insights_events WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 1, "no stage-2 call when stage 1 is empty");
        assert_eq!(rows[0], ("extraction".to_string(), "empty".to_string()));

        let n: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM engine.user_insights WHERE instance_id = $1")
                .bind(instance_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn user_insight_chain_is_off_when_the_stage_one_block_is_absent(pool: sqlx::PgPool) {
        let instance_id = seed_instance(&pool).await;
        let session_id = seed_session(&pool, instance_id).await;
        let message_id = seed_assistant_message(&pool, session_id).await;

        // Recording variant so "no calls" is proven directly (the recorder
        // pushes one entry per outbound request that reaches the mock,
        // matched or not) rather than inferred from an empty events table,
        // which a stray call that 500s and gets swallowed would also produce.
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            "[tasks.chat_companion]\nmodel=\"c/m\"\n",
            vec![],
        )
        .await;

        extract_user_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            message_id,
            "我在南山上班",
            "那你通勤久吗",
            None,
        )
        .await;

        assert!(
            recorder.lock().unwrap().is_empty(),
            "no task block ⇒ no outbound calls at all"
        );

        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.user_insights_events WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "no block, no calls, no rows");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn user_insight_extraction_skips_whitespace_only_user_msg(pool: sqlx::PgPool) {
        let instance_id = seed_instance(&pool).await;
        let session_id = seed_session(&pool, instance_id).await;
        let message_id = seed_assistant_message(&pool, session_id).await;

        // The task block IS configured (unlike the "off" test above), so if
        // extract_user_facts guarded only assistant_msg — the bug this test
        // catches — this whitespace-only user turn would still fire a real
        // call. The recorder proves it never reaches the mock at all.
        let (state, recorder) = state_with_mock_openrouter_recording(
            pool.clone(),
            "[tasks.user_insight_extraction]\nmodel=\"u/m\"\nfilter_prompt=\"user-facts-sentinel\"\n",
            vec![],
        )
        .await;

        extract_user_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            message_id,
            "   ",
            "那你通勤久吗",
            None,
        )
        .await;

        assert!(
            recorder.lock().unwrap().is_empty(),
            "whitespace-only user_msg ⇒ no LLM call, even with a real AI reply"
        );

        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.user_insights_events WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "no call, no event row");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn user_insight_structuring_parse_error_keeps_the_raw_reply(pool: sqlx::PgPool) {
        let instance_id = seed_instance(&pool).await;
        let session_id = seed_session(&pool, instance_id).await;
        let message_id = seed_assistant_message(&pool, session_id).await;

        let state = state_with_mock_openrouter(
            pool.clone(),
            "[tasks.user_insight_extraction]\nmodel=\"u/m\"\nfilter_prompt=\"user-facts-sentinel\"\n",
            vec![
                (
                    "user-facts-sentinel",
                    r#"{"facts":["用户说他在深圳南山上班"],"details":[]}"#,
                ),
                ("user_insights schema", "抱歉，我无法处理这个请求。"),
            ],
        )
        .await;

        extract_user_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            message_id,
            "我在南山上班",
            "那你通勤久吗",
            None,
        )
        .await;

        let payload: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT payload FROM engine.user_insights_events \
             WHERE instance_id = $1 AND stage = 'structuring'",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(payload.unwrap()["raw"], "抱歉，我无法处理这个请求。");
    }

    #[test]
    fn relationship_memory_content_stores_user_turn_only() {
        let c = relationship_memory_content("今天好累");
        assert_eq!(c, "用户：今天好累");
        assert!(
            !c.contains("AI："),
            "relationship memory must not carry assistant prose (#113): {c}"
        );
    }

    fn make_produced(full_text: &str) -> ProducedMessage {
        ProducedMessage {
            message_id: Uuid::new_v4(),
            full_text: full_text.to_string(),
            action: ActionType::ReplyText,
        }
    }

    #[test]
    fn should_write_user_turn_empty_user_msg_is_false() {
        // even if produced has text, an empty user utterance must not write
        let produced = vec![make_produced("assistant reply")];
        assert!(!should_write_user_turn("", &produced));
    }

    #[test]
    fn should_write_user_turn_empty_produced_is_false() {
        assert!(!should_write_user_turn("hello", &[]));
    }

    #[test]
    fn should_write_user_turn_all_produced_empty_text_is_false() {
        // produced present but every full_text is empty → no write
        let produced = vec![make_produced(""), make_produced("")];
        assert!(!should_write_user_turn("hello", &produced));
    }

    #[test]
    fn should_write_user_turn_single_produced_with_text_is_true() {
        let produced = vec![make_produced("assistant reply")];
        assert!(should_write_user_turn("hello", &produced));
    }

    #[test]
    fn should_write_user_turn_multi_produced_with_text_is_true() {
        // regression case: multi-message burst must yield ONE decision (true),
        // not loop N times as the old code did
        let produced = vec![
            make_produced("first assistant message"),
            make_produced("second assistant message"),
            make_produced("third assistant message"),
        ];
        assert!(should_write_user_turn("hello", &produced));
    }

    /// Locks the *accepted* partial affinity-neutrality contract for a
    /// fallback-ghost turn (design spec
    /// `docs/superpowers/specs/2026-07-06-empty-reply-ghost-fallback-design.md`
    /// §6). `post_process::run` has no visibility into
    /// `BurstOutcome.ghost_fallback` — from here a fallback-ghost turn (regex-
    /// strip-to-empty or empty-completion) is indistinguishable from any other
    /// `ReplyText` turn that happens to carry empty `produced` text. The
    /// maintainer explicitly accepted that this path is NOT fully affinity-
    /// neutral: `persist_affinity` still writes an `event_type = "message"`
    /// event and applies the user-derived rule delta (`predict_reply_deltas`),
    /// even though the LLM eval / memory / insight writes are all skipped. If
    /// a future change makes this fully neutral (or silently regresses further,
    /// e.g. by resurrecting a `ghost` event here), this test must fail and
    /// force an explicit decision rather than drifting quietly.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn fallback_ghost_turn_writes_message_event_with_eval_skipped(pool: sqlx::PgPool) {
        let state = crate::routes::companion::test_state(pool.clone());

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let umid = seed_user_message(&pool, session_id).await;

        // "hi" is short enough to trip both the PDE's short-message rule delta
        // (a patience penalty) AND `eval_skip_reason`'s `short_user_msg` gate,
        // so the LLM affinity eval never fires while the rule delta still does.
        let event = Event::UserMessage {
            content: "hi".into(),
            message_id: umid,
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        };

        // Mirrors what `pde::decide` would compute for a short user message
        // (`predict_reply_deltas`'s short-message patience penalty) — built
        // directly here since `run` takes an already-decided `ActionPlan`.
        let plan = ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: eros_engine_core::affinity::AffinityDeltas {
                patience: -0.02,
                ..Default::default()
            },
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };

        // EMPTY text — this is exactly what a fallback-ghost turn produces when
        // it is served through the `ReplyText` arm.
        let produced = vec![ProducedMessage {
            message_id: Uuid::new_v4(),
            full_text: String::new(),
            action: ActionType::ReplyText,
        }];

        run(
            state,
            session_id,
            user_id,
            instance_id,
            persona_named("Aria"),
            event,
            plan,
            produced,
            Default::default(),
        )
        .await;

        let rows: Vec<(String, serde_json::Value, Option<Uuid>)> = sqlx::query_as(
            "SELECT e.event_type, e.context, e.user_message_id \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1",
        )
        .bind(session_id)
        .fetch_all(&pool)
        .await
        .unwrap();

        assert_eq!(
            rows.len(),
            1,
            "a fallback-ghost turn still writes exactly one affinity event \
             (accepted, NOT neutral); got {rows:?}"
        );
        assert_eq!(
            rows[0].0, "message",
            "NOT 'ghost' — post_process::run can't see BurstOutcome.ghost_fallback, \
             so a fallback-ghost turn is indistinguishable from a real empty reply \
             and takes the same event_type=\"message\" path"
        );
        assert_eq!(
            rows[0].1.get("eval_skip_reason").and_then(|v| v.as_str()),
            Some("short_user_msg"),
            "the LLM affinity eval must still be skipped (the guaranteed-neutral \
             half of the contract); context: {:?}",
            rows[0].1
        );
        assert_eq!(
            rows[0].2,
            Some(umid),
            "the event must point at the user message that drove the turn"
        );

        // 4.0: patience is a derived endpoint. A skipped eval holds the
        // stored level (default 2) and no rule delta touches it, so the row
        // reads exactly the level-2 derivation over bond 0.
        let patience: f64 = sqlx::query_scalar(
            "SELECT patience FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let expect = (1.0 / 3.0) * eros_engine_core::affinity::endpoint_boost(0.0);
        assert!(
            (patience - expect).abs() < 1e-6,
            "patience stays the held-level derivation on a skipped eval; got {patience}"
        );
    }

    /// `eval_skip_reason` means "no call was attempted". A failed call is not a
    /// skip, so `eval_error` / `eval_timeout` are retired outright with nothing
    /// replacing them — the failure columns carry the explanation instead. The
    /// restated invariant: a NULL `generation_id` is explained by a skip reason
    /// OR by a non-empty `llm_attempts` / `gateway_errors`.
    ///
    /// A `reply_image` turn is the shape that reaches the eval gate without
    /// dragging the memory and insight futures along: `produced` carries no
    /// text (both of those skip on that alone) while `plan.image_caption`
    /// stands in as the assistant-content proxy, so the eval still fires.
    /// `526` is used by no other test in the suite.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn failed_affinity_eval_records_the_status_without_a_skip_reason(pool: sqlx::PgPool) {
        use eros_engine_store::affinity::AffinityRepo;
        use wiremock::matchers::any;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(
                ResponseTemplate::new(526)
                    .set_body_string(r#"{"error":{"code":526,"message":"no provider"}}"#),
            )
            .mount(&server)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        // The eval gate needs a loadable affinity row; `persist_with_event`
        // would create one anyway, but the eval runs first.
        AffinityRepo { pool: &pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let umid = seed_user_message(&pool, session_id).await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel=\"deepseek/x\"\n\
                 [tasks.affinity_evaluation]\nmodel=\"aff/m\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", server.uri()),
            ),
        );

        let event = Event::UserMessage {
            content: "我今天过得还不错，你呢".into(),
            message_id: umid,
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        };
        let plan = ActionPlan {
            action_type: ActionType::ReplyImage,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: Some("在天台看夕阳".into()),
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let produced = vec![ProducedMessage {
            message_id: Uuid::new_v4(),
            full_text: String::new(),
            action: ActionType::ReplyImage,
        }];

        run(
            state,
            session_id,
            user_id,
            instance_id,
            persona_named("Aria"),
            event,
            plan,
            produced,
            Default::default(),
        )
        .await;

        let (context, attempts, generation_id): (
            serde_json::Value,
            Option<serde_json::Value>,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.context, e.llm_attempts, e.generation_id \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1 ORDER BY e.created_at DESC LIMIT 1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        assert!(generation_id.is_none());
        assert!(
            context.get("eval_skip_reason").is_none(),
            "a failed call is not a skip: {context}"
        );
        let attempts = attempts.expect("the 526 explains the NULL generation_id");
        assert_eq!(attempts[0]["http_status"], 526);
        assert_eq!(attempts[0]["task"], AFFINITY_TASK);
    }

    /// Spec §1 goal 1 and §5.4: hops a fallback RECOVERED from are persisted
    /// too. Affinity eval is the only call site that hands `execute` a real
    /// `[primary] + fallback` chain, so it is the only place that promise can
    /// be kept — drop `ChatResponse.failures` on the success path and a
    /// 529-then-served eval leaves no trace anywhere in the tree.
    ///
    /// The eval SUCCEEDS here, so the row's audit trio is populated and there
    /// is no skip reason: the two columns are pure recovered-hop evidence,
    /// which is exactly the case a failure-only implementation misses.
    ///
    /// `521` is used by no other test in the suite.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recovered_affinity_eval_records_the_hop_the_fallback_survived(pool: sqlx::PgPool) {
        use eros_engine_store::affinity::AffinityRepo;
        use wiremock::matchers::body_string_contains;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(body_string_contains("aff/primary"))
            .respond_with(
                ResponseTemplate::new(521)
                    .set_body_string(r#"{"error":{"code":521,"message":"web server is down"}}"#),
            )
            .mount(&server)
            .await;
        let eval = r#"{"warmth":3,"trust":{"grade":1,"direction":"up"},"intimacy":{"grade":1,"direction":"up"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":0,"direction":"up"},"patience":2,"reason":"稳"}"#;
        Mock::given(body_string_contains("aff/fallback"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-aff-ok",
                "model": "aff/fallback",
                "choices": [{"message": {"content": eval}}],
            })))
            .mount(&server)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        AffinityRepo { pool: &pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let umid = seed_user_message(&pool, session_id).await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel=\"deepseek/x\"\n\
                 [tasks.affinity_evaluation]\nmodel=\"aff/primary\"\nfallback=[\"aff/fallback\"]\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", server.uri()),
            ),
        );

        let event = Event::UserMessage {
            content: "我今天过得还不错，你呢".into(),
            message_id: umid,
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        };
        let plan = ActionPlan {
            action_type: ActionType::ReplyImage,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: Some("在天台看夕阳".into()),
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let produced = vec![ProducedMessage {
            message_id: Uuid::new_v4(),
            full_text: String::new(),
            action: ActionType::ReplyImage,
        }];

        run(
            state,
            session_id,
            user_id,
            instance_id,
            persona_named("Aria"),
            event,
            plan,
            produced,
            Default::default(),
        )
        .await;

        let (context, attempts, gateways, generation_id): (
            serde_json::Value,
            Option<serde_json::Value>,
            Option<serde_json::Value>,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.context, e.llm_attempts, e.gateway_errors, e.generation_id \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1 ORDER BY e.created_at DESC LIMIT 1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        assert_eq!(
            generation_id.as_deref(),
            Some("gen-aff-ok"),
            "the fallback served — this is a SUCCESSFUL eval"
        );
        assert!(
            context.get("eval_skip_reason").is_none(),
            "nothing was skipped: {context}"
        );
        let attempts = attempts.expect("the recovered 521 hop must be persisted");
        assert_eq!(attempts[0]["http_status"], 521);
        assert_eq!(attempts[0]["task"], AFFINITY_TASK);
        assert_eq!(attempts[0]["model"], "aff/primary");
        assert!(
            gateways.is_none(),
            "the provider spoke and the chain did its job: {gateways:?}"
        );
    }

    /// The judge names the persona its caller passes, so a BYOC instance,
    /// whose name lives only in the request's card, is still evaluated. The
    /// mock answers only a request that carries the name and 500s any other,
    /// so the event's generation id proves the name reached the request.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn affinity_eval_uses_the_passed_persona_name(pool: sqlx::PgPool) {
        use crate::routes::companion::testutil::seed_byoc_instance_with_key;
        use eros_engine_store::affinity::AffinityRepo;

        let user_id = Uuid::new_v4();
        let (instance_id, _) = seed_byoc_instance_with_key(&pool, user_id).await;
        let session_id =
            crate::routes::companion::testutil::seed_session(&pool, user_id, instance_id).await;
        AffinityRepo { pool: &pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let umid = seed_user_message(&pool, session_id).await;

        let (state, recorded) = state_with_mock_openrouter_recording(
            pool.clone(),
            "[tasks.affinity_evaluation]\nmodel=\"aff/m\"\n\
             [[providers.openrouter.body]]\ntasks = [\"affinity_evaluation\"]\n\
             params = { task = \"affinity_evaluation\" }\n",
            vec![(
                "BYOC-NAME-MARKER",
                r#"{"warmth":3,"trust":{"grade":1,"direction":"up"},"intimacy":{"grade":1,"direction":"up"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":0,"direction":"up"},"patience":2,"reason":"稳"}"#,
            )],
        )
        .await;

        run_affinity_turn(
            &state,
            session_id,
            user_id,
            instance_id,
            &persona_named("BYOC-NAME-MARKER"),
            ActionType::ReplyText,
            "我今天过得还不错，你呢",
            "挺好的，刚下班",
            Default::default(),
            Default::default(),
            Some(umid),
            None,
            false,
            &[],
            None,
            false,
            false,
        )
        .await;

        assert_eq!(
            recorded.lock().unwrap().as_slice(),
            [Some(AFFINITY_TASK.to_string())]
        );
        let generation_id: Option<String> = sqlx::query_scalar(
            "SELECT e.generation_id FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            generation_id.as_deref(),
            Some("gen-mock"),
            "the judge's request carried the passed name"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn persist_affinity_sets_levels_and_discards_rule_patience(pool: sqlx::PgPool) {
        use eros_engine_store::affinity::AffinityRepo;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        // persist_affinity calls load_or_create, but seeding the row first is
        // explicit and lets us assert against a known level-2 seed.
        AffinityRepo { pool: &pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        // A (hypothetical) rule patience nudge must be discarded; the judge's
        // level 3 must land as the derivation 2/3·B(bond=0).
        let state = crate::routes::companion::test_state(pool.clone());
        let rule_deltas = eros_engine_core::affinity::AffinityDeltas {
            patience: 0.03,
            ..Default::default()
        };
        persist_affinity(
            &state,
            session_id,
            user_id,
            instance_id,
            ActionType::ReplyText,
            eros_engine_core::affinity::AxisGrades::default(),
            rule_deltas,
            serde_json::json!({}),
            None,
            eros_engine_core::affinity::EndpointLevelReads {
                warmth: None,
                patience: Some(3),
            },
            &[],
            None,
            &[],
            None,
        )
        .await;

        let (patience, patience_grade): (f64, i16) = sqlx::query_as(
            "SELECT patience, patience_grade FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(patience_grade, 3);
        let expect = (2.0 / 3.0) * eros_engine_core::affinity::endpoint_boost(0.0);
        assert!(
            (patience - expect).abs() < 1e-6,
            "level 3 derives through the server layer (rule nudge discarded); got {patience}"
        );
    }

    fn fixture_eval_affinity() -> eros_engine_core::affinity::Affinity {
        let now = chrono::Utc::now();
        eros_engine_core::affinity::Affinity {
            id: Uuid::nil(),
            session_id: Uuid::nil(),
            user_id: Uuid::nil(),
            instance_id: Uuid::nil(),
            warmth: 0.42,
            trust: 0.31,
            intrigue: 0.55,
            intimacy: 0.22,
            patience: 0.66,
            tension: 0.13,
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

    #[test]
    fn affinity_eval_messages_is_system_then_user() {
        let a = fixture_eval_affinity();
        let msgs = affinity_eval_messages("Mia", &a, "我今天好累", "抱抱你");
        assert_eq!(msgs.len(), 2, "instructions and data are separate messages");
        assert_eq!(msgs[0].role, "system");
        assert_eq!(msgs[1].role, "user");
        // The static instruction goes in the system slot verbatim.
        assert_eq!(
            msgs[0].content,
            crate::prompt::affinity_eval_system_prompt()
        );
        // The per-turn data goes in the user slot.
        assert!(msgs[1].content.contains("角色名：Mia"));
        assert!(msgs[1].content.contains("对方：我今天好累"));
        assert!(msgs[1].content.contains("Mia：抱抱你"));
        // The turn's data must NOT be smuggled into the system message.
        assert!(
            !msgs[0].content.contains("我今天好累"),
            "system message must stay static across turns"
        );
    }

    #[test]
    fn movement_turn_quiet_and_moving() {
        use eros_engine_core::affinity::{AxisGrades, EndpointLevelReads};
        let quiet = (AxisGrades::default(), EndpointLevelReads::default());
        // White-water turn: all-zero grades, no endpoint reads, plain reply.
        assert!(!movement_turn(&quiet.0, &quiet.1));
        // Endpoint level 2 is the baseline — still quiet.
        let baseline = EndpointLevelReads {
            warmth: Some(2),
            patience: Some(2),
        };
        assert!(!movement_turn(&quiet.0, &baseline));
        // Any non-zero grade moves, either direction.
        let down = AxisGrades {
            trust: -1,
            ..Default::default()
        };
        assert!(movement_turn(&down, &quiet.1));
        // Endpoint level off baseline moves.
        let cold = EndpointLevelReads {
            warmth: Some(1),
            patience: None,
        };
        assert!(movement_turn(&quiet.0, &cold));
    }

    #[test]
    fn parse_affinity_summary_good_fenced_garbage_empty() {
        assert_eq!(
            parse_affinity_summary(r#"{"clause": "我现在挺想他的。"}"#).as_deref(),
            Some("我现在挺想他的。")
        );
        // parse_llm_json already salvages fenced blocks — same behavior here.
        assert_eq!(
            parse_affinity_summary("```json\n{\"clause\": \"还行。\"}\n```").as_deref(),
            Some("还行。")
        );
        assert_eq!(parse_affinity_summary("not json at all"), None);
        assert_eq!(parse_affinity_summary(r#"{"clause": "   "}"#), None);
        assert_eq!(parse_affinity_summary(r#"{"other": "x"}"#), None);
    }

    #[test]
    fn affinity_summary_messages_is_system_then_user() {
        use eros_engine_core::scope::AffinityScope;
        let a = fixture_eval_affinity();
        let msgs = affinity_summary_messages("小雨", &a, AffinityScope::full(), &[]);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "system");
        assert_eq!(msgs[1].role, "user");
        assert!(msgs[1].content.contains("角色名：小雨"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_chain_is_off_when_the_stage_one_task_is_absent(pool: sqlx::PgPool) {
        // The stage-1 block is the whole on/off switch: with no
        // [tasks.character_insight_extraction] there must be no LLM call and
        // no rows at all. test_state()'s config carries no such block.
        use crate::routes::companion::testutil::seed_persona_instance;
        // Already imported at the top of this tests module by the human-chain
        // tests; the inner `use` is harmless if it is.
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let state = crate::routes::companion::test_state(pool.clone());
        let session_id = seed_session(&pool, instance_id).await;
        let message_id = seed_user_message(&pool, session_id).await;

        extract_character_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            message_id,
            "你今天在忙什么",
            "还在公司，加班到十点",
            None,
        )
        .await;

        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.character_insights_events WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 0, "no task block ⇒ no calls, no audit rows");

        let profiles: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.character_insights WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(profiles, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_chain_writes_both_events_and_the_profile(pool: sqlx::PgPool) {
        use crate::routes::companion::testutil::seed_persona_instance;
        use wiremock::matchers::{body_string_contains, method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;

        // Stage 1 — matched by the sentinel planted in filter_prompt AND by its
        // own resolved model, so a `resolve_structuring` regression that sends
        // stage 1's model on the stage-2 call cannot accidentally match here
        // too (this mock still requires the sentinel, which the structuring
        // prompt never contains).
        let facts_body = serde_json::json!({
            "id": "gen-ch-facts", "model": "ch/stage-one",
            "usage": {"total_tokens": 2},
            "choices": [{"message": {"content":
                "{\"facts\":[\"角色说她今天在公司加班到十点\"],\"details\":[]}"}}],
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("char-facts-sentinel"))
            .and(body_string_contains("\"model\":\"ch/stage-one\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(facts_body))
            .mount(&mock)
            .await;

        // Stage 2 — matched by a substring unique to CHARACTER_INSIGHTS_SCHEMA
        // AND by its own resolved model. Without the model matcher, a broken
        // `resolve_structuring` that falls back to stage 1's block would still
        // send the structuring prompt (so the schema substring still matches)
        // and this mock would return "ok" regardless of which block resolved —
        // the model matcher is what makes that regression fail the request
        // instead of passing silently.
        let struct_body = serde_json::json!({
            "id": "gen-ch-struct", "model": "ch/stage-two",
            "usage": {"total_tokens": 3},
            "choices": [{"message": {"content": "{\"location\":\"公司\"}"}}],
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("character_insights schema"))
            .and(body_string_contains("\"model\":\"ch/stage-two\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(struct_body))
            .mount(&mock)
            .await;

        let user_id = uuid::Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        // A real, unarchived session — extract_character_insights writes only
        // while it is live, and the production caller always passes one from
        // the live pipeline.
        let session_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut state = crate::routes::companion::test_state(pool.clone());
        // Two DISTINCT blocks with two DISTINCT, non-prefix model ids (neither
        // is a substring of the other), so the audit rows AND the mock match
        // itself prove each stage resolved to its own block rather than
        // sharing one.
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.character_insight_extraction]\nmodel=\"ch/stage-one\"\n\
                 filter_prompt=\"char-facts-sentinel\"\n\n\
                 [tasks.character_insight_structuring]\nmodel=\"ch/stage-two\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        extract_character_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            seed_user_message(&pool, session_id).await,
            "你今天在忙什么",
            "还在公司，加班到十点",
            None,
        )
        .await;

        #[allow(clippy::type_complexity)]
        let rows: Vec<(uuid::Uuid, String, String, Option<String>)> = sqlx::query_as(
            "SELECT e.run_id, e.stage, e.status, g.model FROM engine.character_insights_events e \
             LEFT JOIN engine.llm_generations g \
               ON g.generation_id = e.generation_id \
             WHERE e.instance_id = $1 ORDER BY e.stage",
        )
        .bind(instance_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2, "extraction + structuring; got {rows:?}");
        assert_eq!(rows[0].1, "extraction");
        assert_eq!(rows[1].1, "structuring");
        assert_eq!(rows[0].2, "ok");
        assert_eq!(rows[1].2, "ok");
        assert_eq!(rows[0].0, rows[1].0, "both stages must share one run_id");
        // The stage-2 request could only have matched its mock (via the
        // "\"model\":\"ch/stage-two\"" body matcher above) if
        // resolve_structuring actually resolved to the dedicated stage-2
        // block — a fallback to stage 1's block would have sent
        // "ch/stage-one" instead, matched neither mock, and made the whole
        // call error out (so `rows.len() == 2` above would already have
        // failed). These assertions confirm what landed in the audit row.
        assert_eq!(rows[0].3.as_deref(), Some("ch/stage-one"));
        assert_eq!(rows[1].3.as_deref(), Some("ch/stage-two"));

        // The structuring payload carries the audit addition.
        let payload: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT payload FROM engine.character_insights_events \
             WHERE instance_id = $1 AND stage = 'structuring'",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            payload
                .expect("structuring payload")
                .get("_existing_keys")
                .is_some(),
            "structuring payload must record which columns arrived pre-filled"
        );

        // And the profile actually landed.
        let row = eros_engine_store::character_insight::CharacterInsightRepo { pool: &pool }
            .load(instance_id)
            .await
            .unwrap()
            .expect("profile written");
        assert_eq!(row.location.as_deref(), Some("公司"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_chain_aborts_when_the_existing_profile_cannot_be_loaded(pool: sqlx::PgPool) {
        // A failed load must abort the run rather than degrade to "no existing
        // profile". The structuring prompt asks for complete replacement values,
        // so running stage 2 blind would produce fields derived from this turn
        // alone, and apply_extraction would overwrite however many turns of
        // accumulated profile with that narrower answer. A transient DB failure
        // must not cost data.
        //
        // Fault injection: drop the profile table so `load` genuinely errors
        // while everything else — the mocks, the audit table — still works.
        use crate::routes::companion::testutil::seed_persona_instance;
        use wiremock::matchers::{body_string_contains, method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;

        let facts_body = serde_json::json!({
            "id": "gen-ch-facts", "model": "ch/stage-one",
            "usage": {"total_tokens": 2},
            "choices": [{"message": {"content":
                "{\"facts\":[\"角色说她今天在公司加班到十点\"],\"details\":[]}"}}],
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("char-facts-sentinel"))
            .respond_with(ResponseTemplate::new(200).set_body_json(facts_body))
            .mount(&mock)
            .await;

        // Mounted so that a regression which DOES reach stage 2 succeeds and
        // writes a second audit row — making the assertion below fail loudly
        // rather than passing because the call happened to error out.
        let struct_body = serde_json::json!({
            "id": "gen-ch-struct", "model": "ch/stage-two",
            "usage": {"total_tokens": 3},
            "choices": [{"message": {"content": "{\"location\":\"公司\"}"}}],
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("character_insights schema"))
            .respond_with(ResponseTemplate::new(200).set_body_json(struct_body))
            .mount(&mock)
            .await;

        let instance_id = seed_persona_instance(&pool, uuid::Uuid::new_v4()).await;
        sqlx::query("DROP TABLE engine.character_insights")
            .execute(&pool)
            .await
            .expect("drop the profile table to make load() fail");

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.character_insight_extraction]\nmodel=\"ch/stage-one\"\n\
                 filter_prompt=\"char-facts-sentinel\"\n\n\
                 [tasks.character_insight_structuring]\nmodel=\"ch/stage-two\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        // Both are FK-referenced by the event row since migration 0058.
        let session_id = seed_session(&pool, seed_instance(&pool).await).await;
        let message_id = seed_user_message(&pool, session_id).await;
        extract_character_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            message_id,
            "你今天在忙什么",
            "还在公司，加班到十点",
            None,
        )
        .await;

        // Stage 1 still audited (it ran before the load); stage 2 never did.
        let stages: Vec<(String,)> = sqlx::query_as(
            "SELECT stage FROM engine.character_insights_events \
             WHERE instance_id = $1 ORDER BY stage",
        )
        .bind(instance_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            stages.len(),
            1,
            "a failed load must abort before structuring; got {stages:?}"
        );
        assert_eq!(stages[0].0, "extraction");
    }

    /// Pins the entry guard: the archive endpoint can land between a turn and
    /// this detached task, and `run` must notice before doing any work.
    ///
    /// Proves it by wiring `state.openrouter` and `state.embed` to a single
    /// wiremock server carrying one `expect(0)` mock — verified when `mock`
    /// drops at the end of this test, which panics the test if even one model
    /// or embedding call went out. That is a stronger claim than the table
    /// assertions below can make on their own: if the guard were missing, or
    /// moved below the model/embedding calls, `run`'s fail-open error
    /// handling would absorb the resulting request errors and still leave the
    /// three tables empty, so the old version of this test — table counts
    /// only — would keep passing even though the guard had stopped guarding
    /// anything. A non-empty user message and produced text are used
    /// deliberately, so every future inside `run` has something to act on if
    /// the guard does not stop it first.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_is_a_noop_on_an_archived_session(pool: sqlx::PgPool) {
        use eros_engine_store::session_archive::SessionArchiveRepo;
        use wiremock::matchers::any;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        // One server, one catch-all mock, zero allowed hits — backs BOTH
        // clients so a call from any of `run`'s four futures (the affinity
        // evaluator, the two insight chains, or the memory embed) is caught
        // the same way.
        let mock = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let embed_cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            mock.uri()
        ))
        .expect("embedding provider config parses");
        state.embed = std::sync::Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&embed_cfg, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
            })
            .expect("mock embedding router builds"),
        );

        let event = Event::UserMessage {
            content: "还记得我们上次聊到的事吗".into(),
            message_id: Uuid::new_v4(),
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        };
        let plan = ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let produced = vec![ProducedMessage {
            message_id: Uuid::new_v4(),
            full_text: "记得呀".into(),
            action: ActionType::ReplyText,
        }];

        run(
            state,
            session_id,
            user_id,
            instance_id,
            persona_named("Aria"),
            event,
            plan,
            produced,
            Default::default(),
        )
        .await;

        let affinity: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.companion_affinity WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            affinity, 0,
            "the guard must stop persist_affinity from recreating the row"
        );

        let memories: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.companion_memories WHERE user_id = $1 AND instance_id = $2",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            memories, 0,
            "the guard must stop write_turn from regrowing relationship memory"
        );

        let insights: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.character_insights WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            insights, 0,
            "the guard must stop character insight extraction from writing a row"
        );
    }

    /// The same entry check, for an erased user: the session is live, only
    /// the owner's tombstone exists. `run` must spend no model or embedding
    /// call (the `expect(0)` mock, as in the test above) and derive nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_is_a_noop_for_an_erased_user(pool: sqlx::PgPool) {
        use wiremock::matchers::any;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // The tombstone alone, as the erase's first transaction leaves it:
        // the session row is untouched and nothing has been deleted.
        sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, now())")
            .bind(user_id)
            .execute(&pool)
            .await
            .unwrap();

        // One server, one catch-all mock, zero allowed hits — backs BOTH
        // clients so a call from any of `run`'s four futures (the affinity
        // evaluator, the two insight chains, or the memory embed) is caught
        // the same way.
        let mock = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let embed_cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            mock.uri()
        ))
        .expect("embedding provider config parses");
        state.embed = std::sync::Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&embed_cfg, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
            })
            .expect("mock embedding router builds"),
        );

        let event = Event::UserMessage {
            content: "还记得我们上次聊到的事吗".into(),
            message_id: Uuid::new_v4(),
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        };
        let plan = ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let produced = vec![ProducedMessage {
            message_id: Uuid::new_v4(),
            full_text: "记得呀".into(),
            action: ActionType::ReplyText,
        }];

        run(
            state,
            session_id,
            user_id,
            instance_id,
            persona_named("Aria"),
            event,
            plan,
            produced,
            Default::default(),
        )
        .await;

        let affinity: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.companion_affinity WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(affinity, 0, "an erased user gets no affinity row");

        for table in ["companion_memories", "human_facts", "human_profile_state"] {
            let rows: i64 = sqlx::query_scalar(&format!(
                "SELECT COUNT(*) FROM engine.{table} WHERE user_id = $1"
            ))
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(rows, 0, "{table}: nothing is derived for an erased user");
        }
        for table in ["relationship_scan_state", "user_insights"] {
            let rows: i64 = sqlx::query_scalar(&format!(
                "SELECT COUNT(*) FROM engine.{table} WHERE instance_id = $1"
            ))
            .bind(instance_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(rows, 0, "{table}: nothing is derived for an erased user");
        }

        let insights: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.character_insights WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            insights, 0,
            "an erased user's relationship gets no character insights"
        );
    }

    // ─── The write-time recheck ─────────────────────────────────────
    //
    // The three tests below call `persist_affinity` / `write_turn` /
    // `extract_character_insights` DIRECTLY rather than through `run`, so
    // `run`'s entry guard never executes at all — it is the recheck each of
    // these functions makes at its write (the `_if_live` store call), and only
    // that recheck, that can make the assertions below pass. This is the
    // distinction the entry-guard test above cannot make on its own: there,
    // the session is already archived before `run` is even called, so the
    // entry guard alone accounts for every empty table and the recheck code
    // paths are never reached.

    /// Pins `persist_affinity`'s recheck. No `run`, no entry guard in the call
    /// path — this proves the function's own gate, not the one at the top of
    /// `run`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn persist_affinity_recheck_stops_the_write_on_an_archived_session(pool: sqlx::PgPool) {
        use eros_engine_store::session_archive::SessionArchiveRepo;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let state = crate::routes::companion::test_state(pool.clone());
        persist_affinity(
            &state,
            session_id,
            user_id,
            instance_id,
            ActionType::ReplyText,
            eros_engine_core::affinity::AxisGrades::default(),
            eros_engine_core::affinity::AffinityDeltas::default(),
            serde_json::json!({}),
            None,
            eros_engine_core::affinity::EndpointLevelReads::default(),
            &[],
            None,
            &[],
            None,
        )
        .await;

        let affinity: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.companion_affinity WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            affinity, 0,
            "persist_affinity's own recheck must stop load_or_create from recreating the row"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_group_writes_memory_for_every_member_and_no_affinity(pool: sqlx::PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let user_id = Uuid::new_v4();
        let (ia, ib) = (
            seed_persona_instance(&pool, user_id).await,
            seed_persona_instance(&pool, user_id).await,
        );
        let chat = ChatRepo { pool: &pool };
        let (sa, sb) = (
            chat.create_session(user_id, ia).await.unwrap().id,
            chat.create_session(user_id, ib).await.unwrap().id,
        );
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let embed_server = MockServer::start().await;
        Mock::given(wm_path("/v1/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [ { "embedding": vec![0.1_f32; 512] } ]
            })))
            .expect(1) // embedded once, written twice
            .mount(&embed_server)
            .await;
        let embed_cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            embed_server.uri()
        ))
        .unwrap();
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.embed = std::sync::Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&embed_cfg, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
            })
            .unwrap(),
        );

        run_group(
            state,
            group,
            user_id,
            "我下周去爬山".into(),
            vec![(sa, ia), (sb, ib)],
            vec![], // nobody's insight chain runs without configured tasks anyway
            None,
        )
        .await;

        let rel: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT instance_id, content FROM engine.companion_memories \
             WHERE user_id = $1 AND instance_id IS NOT NULL ORDER BY instance_id",
        )
        .bind(user_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            rel.len(),
            2,
            "one relationship row per seated member, speaker or not"
        );
        assert!(rel.iter().all(|(_, c)| c == "（群聊）用户：我下周去爬山"));
        let profile: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_memories WHERE user_id = $1 AND instance_id IS NULL",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(profile, 0, "no shared row");
        let mem_session: Uuid = sqlx::query_scalar(
            "SELECT DISTINCT session_id FROM engine.companion_memories WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(mem_session, group, "provenance is the group");
        let affinity_rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.companion_affinity WHERE user_id = $1")
                .bind(user_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(affinity_rows, 0, "a group never creates or writes affinity");
    }

    /// A speaker whose relationship is archived by the time its insight chains
    /// finish gets no insight row back; the live speaker of the same turn
    /// still gets its own. Both chains are served real responses, so the archived speaker's
    /// rows are missing because of the recheck on its member session, not
    /// because a call failed. The group session itself stays live throughout.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_group_writes_no_insights_for_an_archived_speaker(pool: sqlx::PgPool) {
        use eros_engine_store::session_archive::SessionArchiveRepo;

        let user_id = Uuid::new_v4();
        let (ia, ib) = (
            seed_persona_instance(&pool, user_id).await,
            seed_persona_instance(&pool, user_id).await,
        );
        let chat = ChatRepo { pool: &pool };
        let (sa, sb) = (
            chat.create_session(user_id, ia).await.unwrap().id,
            chat.create_session(user_id, ib).await.unwrap().id,
        );
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let (ma, mb) = (
            seed_assistant_message(&pool, group).await,
            seed_assistant_message(&pool, group).await,
        );
        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, ia)
            .await
            .unwrap();

        let state = state_with_mock_openrouter(
            pool.clone(),
            "[tasks.character_insight_extraction]\nmodel=\"ch/m\"\n\
             filter_prompt=\"char-facts-sentinel\"\n\n\
             [tasks.user_insight_extraction]\nmodel=\"u/m\"\n\
             filter_prompt=\"user-facts-sentinel\"\n",
            vec![
                (
                    "char-facts-sentinel",
                    r#"{"facts":["角色说她下周也想去爬山"],"details":[]}"#,
                ),
                ("character_insights schema", r#"{"location":"山脚"}"#),
                (
                    "user-facts-sentinel",
                    r#"{"facts":["用户下周去爬山"],"details":[]}"#,
                ),
                ("user_insights schema", r#"{"location":"山脚"}"#),
            ],
        )
        .await;
        let spoke = |speaker_session_id, instance_id, name: &str, message_id| GroupSpoken {
            speaker_session_id,
            instance_id,
            name: name.into(),
            produced: vec![ProducedMessage {
                message_id,
                full_text: "我也想去".into(),
                action: ActionType::ReplyText,
            }],
        };

        run_group(
            state,
            group,
            user_id,
            "我下周去爬山".into(),
            vec![(sb, ib)],
            vec![spoke(sa, ia, "小美", ma), spoke(sb, ib, "阿哲", mb)],
            None,
        )
        .await;

        for table in ["character_insights", "user_insights"] {
            let count = |instance_id: Uuid| {
                let pool = pool.clone();
                async move {
                    sqlx::query_scalar::<_, i64>(&format!(
                        "SELECT count(*) FROM engine.{table} WHERE instance_id = $1"
                    ))
                    .bind(instance_id)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
                }
            };
            assert_eq!(count(ia).await, 0, "{table}: the archived speaker");
            assert_eq!(count(ib).await, 1, "{table}: the live speaker");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn write_turn_writes_the_relationships_copy_and_nothing_shared(pool: sqlx::PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let embed_server = MockServer::start().await;
        Mock::given(wm_path("/v1/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [ { "embedding": vec![0.1_f32; 512] } ]
            })))
            .expect(1)
            .mount(&embed_server)
            .await;
        let embed_cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            embed_server.uri()
        ))
        .expect("embedding provider config parses");
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.embed = std::sync::Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&embed_cfg, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
            })
            .expect("mock embedding router builds"),
        );

        write_turn(
            &state,
            session_id,
            user_id,
            instance_id,
            "还记得我们上次聊到的事吗",
        )
        .await;

        let rows: Vec<(Option<Uuid>, String)> = sqlx::query_as(
            "SELECT instance_id, content FROM engine.companion_memories WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            rows,
            vec![(
                Some(instance_id),
                "用户：还记得我们上次聊到的事吗".to_string()
            )]
        );
    }

    /// Pins `embed_and_upsert`'s recheck (called from `write_turn`). The
    /// embed call is served a real response — if it errored instead, the
    /// write would be skipped for the wrong reason (a transport error, not
    /// the recheck), which is exactly the "passes anyway" failure mode Fix 2
    /// called out. No `run`, no entry guard in the call path.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn write_turn_recheck_stops_the_write_on_an_archived_session(pool: sqlx::PgPool) {
        use eros_engine_store::session_archive::SessionArchiveRepo;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let embed_server = MockServer::start().await;
        Mock::given(wm_path("/v1/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [ { "embedding": vec![0.1_f32; 512] } ]
            })))
            .mount(&embed_server)
            .await;
        let embed_cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            embed_server.uri()
        ))
        .expect("embedding provider config parses");
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.embed = std::sync::Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&embed_cfg, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
            })
            .expect("mock embedding router builds"),
        );

        write_turn(
            &state,
            session_id,
            user_id,
            instance_id,
            "还记得我们上次聊到的事吗",
        )
        .await;

        let memories: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.companion_memories WHERE user_id = $1 AND instance_id = $2",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            memories, 0,
            "write_turn's own recheck must stop the embed response from being upserted"
        );
    }

    /// Pins `extract_character_insights`'s recheck. Both chain stages are
    /// served real responses, same reasoning as the memory test above: the
    /// write must be skipped because of the recheck, not because a call
    /// failed first. No `run`, no entry guard in the call path.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_insights_recheck_stops_the_write_on_an_archived_session(pool: sqlx::PgPool) {
        use eros_engine_store::session_archive::SessionArchiveRepo;
        use wiremock::matchers::{body_string_contains, method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let facts_body = serde_json::json!({
            "id": "gen-ch-facts", "model": "ch/stage-one",
            "usage": {"total_tokens": 2},
            "choices": [{"message": {"content":
                "{\"facts\":[\"角色说她今天在公司加班到十点\"],\"details\":[]}"}}],
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("char-facts-sentinel"))
            .respond_with(ResponseTemplate::new(200).set_body_json(facts_body))
            .mount(&mock)
            .await;
        let struct_body = serde_json::json!({
            "id": "gen-ch-struct", "model": "ch/stage-two",
            "usage": {"total_tokens": 3},
            "choices": [{"message": {"content": "{\"location\":\"公司\"}"}}],
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("character_insights schema"))
            .respond_with(ResponseTemplate::new(200).set_body_json(struct_body))
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.character_insight_extraction]\nmodel=\"ch/stage-one\"\n\
                 filter_prompt=\"char-facts-sentinel\"\n\n\
                 [tasks.character_insight_structuring]\nmodel=\"ch/stage-two\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        extract_character_insights(
            &state,
            session_id,
            session_id,
            instance_id,
            Uuid::new_v4(),
            "你今天在忙什么",
            "还在公司，加班到十点",
            None,
        )
        .await;

        let profiles: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.character_insights WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            profiles, 0,
            "extract_character_insights' own recheck must stop apply_extraction from writing the profile"
        );
    }

    // ─── The relationship scan's trigger ────────────────────────────

    fn at(s: &str) -> chrono::DateTime<chrono::Utc> {
        s.parse().unwrap()
    }

    async fn row_at(
        pool: &sqlx::PgPool,
        session_id: Uuid,
        role: &str,
        content: &str,
        sent_at: &str,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(session_id)
        .bind(role)
        .bind(content)
        .bind(at(sent_at))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    fn user_turn(content: &str, message_id: Uuid) -> Event {
        Event::UserMessage {
            content: content.into(),
            message_id,
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        }
    }

    fn reply_plan() -> ActionPlan {
        ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        }
    }

    fn produced(message_id: Uuid, text: &str) -> Vec<ProducedMessage> {
        vec![ProducedMessage {
            message_id,
            full_text: text.into(),
            action: ActionType::ReplyText,
        }]
    }

    /// A relationship's live text session: `(owner, instance, session)`.
    async fn text_relationship(pool: &sqlx::PgPool) -> (Uuid, Uuid, Uuid) {
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(pool, owner).await;
        let session = ChatRepo { pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        (owner, instance, session)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn text_turn_bumps_state_and_writes_first_meet_on_creation(pool: sqlx::PgPool) {
        use eros_engine_store::scan_state::ScanStateRepo;
        let (owner, instance, session) = text_relationship(&pool).await;
        // The pair's first row: 16:30Z on 10-01 is already 10-02 in Taipei.
        let greeting = "2026-10-01T16:30:00Z";
        row_at(&pool, session, "assistant", "你好呀", greeting).await;
        let user = row_at(&pool, session, "user", "嗨", "2026-10-01T16:40:00Z").await;
        let reply = row_at(&pool, session, "assistant", "在呢", "2026-10-01T16:41:00Z").await;
        let taipei = crate::holiday::UserLocale {
            timezone: Some(chrono_tz::Asia::Taipei),
            ..Default::default()
        };
        let state = crate::routes::companion::test_state(pool.clone());

        run(
            state.clone(),
            session,
            owner,
            instance,
            persona_named("Aria"),
            user_turn("嗨", user),
            reply_plan(),
            produced(reply, "在呢"),
            taipei,
        )
        .await;

        let scan = ScanStateRepo { pool: &pool };
        let s = scan
            .load(instance)
            .await
            .unwrap()
            .expect("the turn is counted");
        assert_eq!(s.pending_turns, 1);
        assert_eq!(
            s.scanned_through_at,
            at(greeting),
            "the cursor sits on the newest row before the turn"
        );
        assert_eq!(s.user_timezone.as_deref(), Some("Asia/Taipei"));
        let journal: Vec<(String, chrono::NaiveDate, String, String, String, bool)> =
            sqlx::query_as(
                "SELECT kind, occurred_on, realm, source, recurrence, embedding IS NULL \
                 FROM engine.relationship_journal WHERE instance_id = $1",
            )
            .bind(instance)
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(
            journal,
            vec![(
                "first_meet".to_string(),
                chrono::NaiveDate::from_ymd_opt(2026, 10, 2).unwrap(),
                "real".to_string(),
                "engine".to_string(),
                "monthly_then_yearly".to_string(),
                true,
            )],
            "dated by the pair's first row in the turn's timezone, embedded later"
        );

        let user2 = row_at(&pool, session, "user", "还在吗", "2026-10-02T01:00:00Z").await;
        run(
            state,
            session,
            owner,
            instance,
            persona_named("Aria"),
            user_turn("还在吗", user2),
            reply_plan(),
            Vec::new(),
            Default::default(),
        )
        .await;
        let s = scan.load(instance).await.unwrap().unwrap();
        assert_eq!(s.pending_turns, 2);
        assert_eq!(
            s.user_timezone.as_deref(),
            Some("Asia/Taipei"),
            "a turn without a timezone keeps the last one"
        );
        let meetings: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.relationship_journal WHERE instance_id = $1",
        )
        .bind(instance)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(meetings, 1, "only the creating turn journals the meeting");
    }

    /// A relationship whose state already counts `SCAN_K - 1` answered turns,
    /// plus the next turn's user row and reply, and a later user row already
    /// in flight. Returns `(owner, instance, session, user, reply)`.
    async fn one_turn_before_k(pool: &sqlx::PgPool) -> (Uuid, Uuid, Uuid, Uuid, Uuid) {
        use eros_engine_store::scan_state::{ScanStateRepo, SCAN_K};
        let (owner, instance, session) = text_relationship(pool).await;
        let scan = ScanStateRepo { pool };
        for minute in 0..SCAN_K - 1 {
            let user_at = format!("2026-10-01T10:{minute:02}:00Z");
            row_at(pool, session, "user", "嗯", &user_at).await;
            row_at(
                pool,
                session,
                "assistant",
                "嗯嗯",
                &format!("2026-10-01T10:{minute:02}:30Z"),
            )
            .await;
            scan.bump(instance, at(&user_at), None).await.unwrap();
        }
        let user = row_at(pool, session, "user", "今天好累", "2026-10-01T11:00:00Z").await;
        let reply = row_at(pool, session, "assistant", "抱抱你", "2026-10-01T11:00:30Z").await;
        row_at(pool, session, "user", "LATERLINE", "2026-10-01T11:05:00Z").await;
        (owner, instance, session, user, reply)
    }

    /// A state whose `[tasks.dreaming_scan]` calls go to a mock that answers
    /// one episode, once, with dreaming enabled.
    async fn k_path_state(pool: &sqlx::PgPool) -> (AppState, wiremock::MockServer) {
        use wiremock::matchers::{body_partial_json, method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let llm = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .and(body_partial_json(serde_json::json!({ "model": "scan/m" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-scan", "model": "scan/m",
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
                "choices": [{"message": {"content":
                    "{\"episode\":\"用户说今天很累，AI 安慰了他。\"}"}}],
            })))
            .expect(1)
            .mount(&llm)
            .await;
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.config.dreaming_tick = std::time::Duration::from_secs(300);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.dreaming_scan]\nmodel = \"scan/m\"\nfilter_prompt = \"extract\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", llm.uri()),
            ),
        );
        (state, llm)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn twentieth_turn_scans_inline(pool: sqlx::PgPool) {
        use eros_engine_store::episode::EpisodeRepo;
        use eros_engine_store::scan_state::ScanStateRepo;

        let (state, llm) = k_path_state(&pool).await;
        let (owner, instance, session, user, reply) = one_turn_before_k(&pool).await;

        run(
            state,
            session,
            owner,
            instance,
            persona_named("Aria"),
            user_turn("今天好累", user),
            reply_plan(),
            produced(reply, "抱抱你"),
            Default::default(),
        )
        .await;

        let episodes = EpisodeRepo { pool: &pool }
            .unfolded(instance)
            .await
            .unwrap();
        assert_eq!(episodes.len(), 1, "the twentieth turn scanned inline");
        assert_eq!(episodes[0].summary, "用户说今天很累，AI 安慰了他。");
        assert_eq!(
            (episodes[0].started_at, episodes[0].ended_at),
            (at("2026-10-01T10:00:00Z"), at("2026-10-01T11:00:30Z")),
            "read up to the turn's own reply"
        );
        let body =
            String::from_utf8_lossy(&llm.received_requests().await.unwrap()[0].body).to_string();
        assert!(body.contains("抱抱你"));
        assert!(!body.contains("LATERLINE"), "a later turn is not half-read");
        let s = ScanStateRepo { pool: &pool }
            .load(instance)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s.scanned_through_at, at("2026-10-01T11:00:30Z"));
        assert_eq!((s.pending_turns, s.claimed_at), (0, None));
        let events: Vec<(String, String)> = sqlx::query_as(
            "SELECT kind, status FROM engine.relationship_scan_events WHERE instance_id = $1",
        )
        .bind(instance)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events, vec![("scan".to_string(), "ok".to_string())]);
    }

    /// A twentieth turn that produced no assistant row scans up to its own
    /// user row.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn k_scan_bound_falls_back_to_the_user_row(pool: sqlx::PgPool) {
        use eros_engine_store::episode::EpisodeRepo;
        use eros_engine_store::scan_state::ScanStateRepo;

        let (state, llm) = k_path_state(&pool).await;
        let (owner, instance, session, user, _reply) = one_turn_before_k(&pool).await;

        run(
            state,
            session,
            owner,
            instance,
            persona_named("Aria"),
            user_turn("今天好累", user),
            reply_plan(),
            Vec::new(),
            Default::default(),
        )
        .await;

        let episodes = EpisodeRepo { pool: &pool }
            .unfolded(instance)
            .await
            .unwrap();
        assert_eq!(episodes.len(), 1);
        assert_eq!(episodes[0].ended_at, at("2026-10-01T11:00:00Z"));
        let body =
            String::from_utf8_lossy(&llm.received_requests().await.unwrap()[0].body).to_string();
        assert!(body.contains("今天好累"));
        assert!(
            !body.contains("抱抱你"),
            "the reply after the user row is not read: {body}"
        );
        let s = ScanStateRepo { pool: &pool }
            .load(instance)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s.scanned_through_at, at("2026-10-01T11:00:00Z"));
        assert_eq!((s.pending_turns, s.claimed_at), (0, None));
    }

    /// Without `[tasks.dreaming_scan]` the turn is still counted, but the
    /// twentieth claims nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn twentieth_turn_without_scan_task_claims_nothing(pool: sqlx::PgPool) {
        use eros_engine_store::scan_state::{ScanStateRepo, SCAN_K};
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.config.dreaming_tick = std::time::Duration::from_secs(300);
        let (owner, instance, session, user, reply) = one_turn_before_k(&pool).await;

        run(
            state,
            session,
            owner,
            instance,
            persona_named("Aria"),
            user_turn("今天好累", user),
            reply_plan(),
            produced(reply, "抱抱你"),
            Default::default(),
        )
        .await;

        let s = ScanStateRepo { pool: &pool }
            .load(instance)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_turns, s.claimed_at), (SCAN_K, None));
        let episodes: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.relationship_episodes")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(episodes, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn group_turn_does_not_bump(pool: sqlx::PgPool) {
        let user_id = Uuid::new_v4();
        let (ia, ib) = (
            seed_persona_instance(&pool, user_id).await,
            seed_persona_instance(&pool, user_id).await,
        );
        let chat = ChatRepo { pool: &pool };
        let (sa, sb) = (
            chat.create_session(user_id, ia).await.unwrap().id,
            chat.create_session(user_id, ib).await.unwrap().id,
        );
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        row_at(&pool, group, "user", "大家好", "2026-10-01T10:00:00Z").await;
        let state = crate::routes::companion::test_state(pool.clone());

        run_group(
            state,
            group,
            user_id,
            "大家好".into(),
            vec![(sa, ia), (sb, ib)],
            vec![],
            None,
        )
        .await;

        for table in ["relationship_scan_state", "relationship_journal"] {
            let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM engine.{table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(n, 0, "a group turn leaves no {table} row");
        }
    }

    // ─── A chemistry drop ends an intimate event ────────────────────

    /// The judge's verdicts for the turns below: nothing moves, or both
    /// chemistry axes fall four steps (about 0.16 each).
    const NEUTRAL_EVAL: &str = r#"{"warmth":2,"trust":{"grade":0,"direction":"up"},"intimacy":{"grade":0,"direction":"up"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":0,"direction":"up"},"patience":2,"reason":"稳"}"#;
    const CHEMISTRY_DOWN_EVAL: &str = r#"{"warmth":2,"trust":{"grade":0,"direction":"up"},"intimacy":{"grade":4,"direction":"down"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":4,"direction":"down"},"patience":2,"reason":"冷"}"#;

    /// The user's line on the judged turns below; only the judge's request
    /// carries it.
    const JUDGED_LINE: &str = "我今天过得还不错，你呢";

    /// A moment `m` minutes ago, whole microseconds, so what Postgres stores
    /// is what the test compares.
    fn minutes_ago(m: i64) -> chrono::DateTime<chrono::Utc> {
        use chrono::SubsecRound;
        (chrono::Utc::now() - chrono::Duration::minutes(m)).trunc_subsecs(6)
    }

    /// `session_id`'s affinity row with both lines at 0.45, tier 3.
    async fn both_lines_at_tier_three(
        pool: &sqlx::PgPool,
        owner: Uuid,
        instance_id: Uuid,
        session_id: Uuid,
    ) {
        AffinityRepo { pool }
            .load_or_create(session_id, owner, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity \
                SET trust = 0.45, intrigue = 0.45, intimacy = 0.45, tension = 0.45, \
                    bond_tier = 3, chem_tier = 3, updated_at = now() \
              WHERE session_id = $1",
        )
        .bind(session_id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// (bond_tier, chem_tier) as stored.
    async fn stored_tiers(pool: &sqlx::PgPool, session_id: Uuid) -> (i16, i16) {
        sqlx::query_as(
            "SELECT bond_tier, chem_tier FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// An event of `kind` placed in `session_id` at `started_at`, under way
    /// for half an hour; returns its id.
    async fn place_event(
        pool: &sqlx::PgPool,
        instance_id: Uuid,
        session_id: Uuid,
        kind: &str,
        started_at: chrono::DateTime<chrono::Utc>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, $3, $3, $4, $5) RETURNING id",
        )
        .bind(instance_id)
        .bind(session_id)
        .bind(kind)
        .bind(started_at)
        .bind(started_at + chrono::Duration::minutes(30))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn event_ends(pool: &sqlx::PgPool, id: Uuid) -> chrono::DateTime<chrono::Utc> {
        sqlx::query_scalar("SELECT ends_at FROM engine.persona_events WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// A user message of `session_id` sent at `sent_at`.
    async fn user_message_at(
        pool: &sqlx::PgPool,
        session_id: Uuid,
        sent_at: chrono::DateTime<chrono::Utc>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'seed', $2) RETURNING id",
        )
        .bind(session_id)
        .bind(sent_at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// One judged turn of `session_id`, driven by the user message `umid`,
    /// the judge answering `eval`; `tier_drop` makes it a refused action.
    async fn judged_turn(
        pool: &sqlx::PgPool,
        eval: &'static str,
        (owner, instance_id, session_id): (Uuid, Uuid, Uuid),
        umid: Uuid,
        tier_drop: &'static [eros_engine_core::affinity::AffinityLine],
    ) {
        let state = state_with_mock_openrouter(
            pool.clone(),
            "[tasks.affinity_evaluation]\nmodel=\"aff/m\"\n",
            vec![(JUDGED_LINE, eval)],
        )
        .await;
        run_affinity_turn(
            &state,
            session_id,
            owner,
            instance_id,
            &persona_named("Aria"),
            ActionType::ReplyText,
            JUDGED_LINE,
            "嗯，我在听。",
            Default::default(),
            Default::default(),
            Some(umid),
            None,
            !tier_drop.is_empty(),
            tier_drop,
            None,
            false,
            false,
        )
        .await;
    }

    /// A refused action drops chemistry a tier: the sex together under way
    /// since before the message ends at the write.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_refused_action_during_sex_together_ends_it(pool: sqlx::PgPool) {
        use eros_engine_core::affinity::AffinityLine;
        let (owner, instance, session) = text_relationship(&pool).await;
        both_lines_at_tier_three(&pool, owner, instance, session).await;
        let started = minutes_ago(5);
        let sex = place_event(&pool, instance, session, "having_sex_together", started).await;
        let umid = user_message_at(&pool, session, minutes_ago(1)).await;

        judged_turn(
            &pool,
            NEUTRAL_EVAL,
            (owner, instance, session),
            umid,
            &[AffinityLine::Chemistry],
        )
        .await;

        assert_eq!(stored_tiers(&pool, session).await, (3, 2));
        let ends = event_ends(&pool, sex).await;
        assert!(ends > started && ends <= chrono::Utc::now(), "{ends}");
    }

    /// The event is hers, not the session's: a refusal in another 1:1 session
    /// of the same instance ends it too.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_refused_action_in_another_session_of_hers_ends_it(pool: sqlx::PgPool) {
        use eros_engine_core::affinity::AffinityLine;
        let (owner, instance, there) = text_relationship(&pool).await;
        let here = ChatRepo { pool: &pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        both_lines_at_tier_three(&pool, owner, instance, here).await;
        let started = minutes_ago(5);
        let sex = place_event(&pool, instance, there, "having_sex_together", started).await;
        let umid = user_message_at(&pool, here, minutes_ago(1)).await;

        judged_turn(
            &pool,
            NEUTRAL_EVAL,
            (owner, instance, here),
            umid,
            &[AffinityLine::Chemistry],
        )
        .await;

        assert_eq!(stored_tiers(&pool, here).await, (3, 2));
        let ends = event_ends(&pool, sex).await;
        assert!(ends > started && ends <= chrono::Utc::now(), "{ends}");
    }

    /// The turn that placed the event was sent before it started: its write
    /// carrying chemistry down a tier ends nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_placing_turn_never_ends_its_own_event(pool: sqlx::PgPool) {
        let (owner, instance, session) = text_relationship(&pool).await;
        both_lines_at_tier_three(&pool, owner, instance, session).await;
        let sent = minutes_ago(2);
        let umid = user_message_at(&pool, session, sent).await;
        let dip = place_event(
            &pool,
            instance,
            session,
            "skinny_dipping_together",
            sent + chrono::Duration::seconds(1),
        )
        .await;
        let ends = event_ends(&pool, dip).await;

        judged_turn(
            &pool,
            CHEMISTRY_DOWN_EVAL,
            (owner, instance, session),
            umid,
            &[],
        )
        .await;

        assert_eq!(
            stored_tiers(&pool, session).await.1,
            2,
            "the judge carried chemistry down a tier"
        );
        assert_eq!(event_ends(&pool, dip).await, ends);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bond_drop_ends_nothing(pool: sqlx::PgPool) {
        use eros_engine_core::affinity::AffinityLine;
        let (owner, instance, session) = text_relationship(&pool).await;
        both_lines_at_tier_three(&pool, owner, instance, session).await;
        let dip = place_event(
            &pool,
            instance,
            session,
            "skinny_dipping_together",
            minutes_ago(5),
        )
        .await;
        let ends = event_ends(&pool, dip).await;
        let umid = user_message_at(&pool, session, minutes_ago(1)).await;

        judged_turn(
            &pool,
            NEUTRAL_EVAL,
            (owner, instance, session),
            umid,
            &[AffinityLine::Bond],
        )
        .await;

        assert_eq!(stored_tiers(&pool, session).await, (2, 3));
        assert_eq!(event_ends(&pool, dip).await, ends);
    }

    // ─── The scene secretary (spec 2026-12-03-scene-director-and-secretary-
    // design.md §6) ───

    /// The `[tasks.scene_extraction]` block of the secretary tests.
    const SECRETARY_ON: &str =
        "[tasks.scene_extraction]\nmodel = \"secretary\"\nfilter_prompt = \"NOTE\"\n";

    /// The `sent_at` of a secretary test's user message.
    const SECRETARY_NOON: &str = "2026-12-03T12:00:00Z";

    /// One 1:1 turn of the secretary tests: a relationship's session, its
    /// user message at [`SECRETARY_NOON`], and a persona standing for the
    /// instance.
    struct SecretaryScene {
        owner: Uuid,
        instance: Uuid,
        session: Uuid,
        umid: Uuid,
        persona: CompanionPersona,
    }

    async fn secretary_scene(pool: &sqlx::PgPool) -> SecretaryScene {
        let (owner, instance, session) = text_relationship(pool).await;
        let umid = row_at(pool, session, "user", "我们去爬山吧", SECRETARY_NOON).await;
        let mut persona = persona_named("Aria");
        persona.instance_id = instance;
        persona.instance.id = instance;
        SecretaryScene {
            owner,
            instance,
            session,
            umid,
            persona,
        }
    }

    /// A state whose models answer from `mock` under [`SECRETARY_ON`].
    /// Embeddings go to the mock too, which mounts none: the turn's memory
    /// write fails at once instead of reaching a real endpoint.
    fn secretary_state(pool: &sqlx::PgPool, mock: &wiremock::MockServer) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(ModelConfig::from_toml_str(SECRETARY_ON).unwrap());
        state.openrouter = std::sync::Arc::new(OpenRouterClient::with_base_url(
            "k".into(),
            format!("{}/api/v1/chat/completions", mock.uri()),
        ));
        let embed_cfg = ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            mock.uri()
        ))
        .unwrap();
        state.embed = std::sync::Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&embed_cfg, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
            })
            .unwrap(),
        );
        state
    }

    /// Answer every request for the model `secretary` with `response`.
    async fn mount_secretary(mock: &wiremock::MockServer, response: wiremock::ResponseTemplate) {
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains(
                "\"model\":\"secretary\"",
            ))
            .respond_with(response)
            .mount(mock)
            .await;
    }

    /// A completion answering `content`.
    fn secretary_answers(content: &str) -> wiremock::ResponseTemplate {
        wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "gen_s",
            "model": "served/model",
            "choices": [{"message": {"content": content}}],
            "usage": {"total_tokens": 10}
        }))
    }

    /// The user messages of the requests sent to the model `secretary`.
    async fn secretary_payloads(mock: &wiremock::MockServer) -> Vec<String> {
        mock.received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains("\"model\":\"secretary\""))
            .map(|r| {
                let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                body["messages"][1]["content"]
                    .as_str()
                    .expect("the user message")
                    .to_string()
            })
            .collect()
    }

    /// Assistant rows of the session, one per text, as the turn produced them.
    async fn her_replies(
        pool: &sqlx::PgPool,
        s: &SecretaryScene,
        texts: &[&str],
    ) -> Vec<ProducedMessage> {
        let mut out = Vec::new();
        for text in texts {
            out.push(ProducedMessage {
                message_id: seed_assistant_message(pool, s.session).await,
                full_text: (*text).into(),
                action: ActionType::ReplyText,
            });
        }
        out
    }

    fn on_the_mountain() -> Option<SecretaryTurn> {
        Some(SecretaryTurn {
            scene: Some("和对方在爬山".into()),
            user_image: None,
            stored_place: None,
            romance_compatible: false,
        })
    }

    /// The turn through `run_with`: the user message `s.umid` answered by
    /// `produced`.
    async fn secretary_turn(
        state: AppState,
        s: &SecretaryScene,
        plan: ActionPlan,
        produced: Vec<ProducedMessage>,
        secretary: Option<SecretaryTurn>,
    ) {
        run_with(
            state,
            s.session,
            s.owner,
            s.instance,
            s.persona.clone(),
            user_turn("我们去爬山吧", s.umid),
            plan,
            produced,
            Default::default(),
            secretary,
            None,
            false,
        )
        .await;
    }

    /// The secretary rows written for the user message `s.umid`: status,
    /// scene, message id and whether `llm_attempts` is set.
    async fn secretary_rows(
        pool: &sqlx::PgPool,
        s: &SecretaryScene,
    ) -> Vec<(String, Option<String>, Option<Uuid>, bool)> {
        sqlx::query_as(
            "SELECT status, scene, message_id, llm_attempts IS NOT NULL \
               FROM engine.chat_scene_events \
              WHERE instance_id = $1 AND role = 'secretary' AND message_id = $2",
        )
        .bind(s.instance)
        .bind(s.umid)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_secretary_notes_where_she_is_after_a_turn(pool: sqlx::PgPool) {
        use eros_engine_store::scene_state::{SceneStateRepo, StoredPlace};
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, secretary_answers("在山顶看风景")).await;
        let produced = her_replies(&pool, &s, &["我刚到山顶，风好大"]).await;

        secretary_turn(
            secretary_state(&pool, &mock),
            &s,
            reply_plan(),
            produced,
            Some(SecretaryTurn {
                stored_place: Some(StoredPlace {
                    place: "在公司".into(),
                    seconds_ago: 1800,
                }),
                ..on_the_mountain().unwrap()
            }),
        )
        .await;

        let sent = secretary_payloads(&mock).await;
        assert_eq!(sent.len(), 1);
        for section in [
            "[上次所在]\n在公司（30 分钟前）\n\n",
            "[本轮场景]\n和对方在爬山\n\n",
            "[她的回复]\n我刚到山顶，风好大",
        ] {
            assert!(sent[0].contains(section), "{section}: {}", sent[0]);
        }
        assert_eq!(
            secretary_rows(&pool, &s).await,
            [(
                "ok".to_string(),
                Some("在山顶看风景".to_string()),
                Some(s.umid),
                false
            )]
        );
        let place = SceneStateRepo { pool: &pool }
            .before(s.instance, None, at("2030-01-01T00:00:00Z"))
            .await
            .unwrap()
            .place
            .expect("her place");
        assert_eq!(place.place, "在山顶看风景");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_secretary_sees_the_event_the_turn_placed(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        place_event(
            &pool,
            s.instance,
            s.session,
            "hiking_together",
            minutes_ago(5),
        )
        .await;
        let label = crate::prompt::current_state(
            None,
            None,
            Some((
                eros_engine_core::events::EventKind::HikingTogether,
                None,
                None,
            )),
        )
        .expect("a label for the hike");
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, secretary_answers("在山顶看风景")).await;
        let produced = her_replies(&pool, &s, &["我刚到山顶，风好大"]).await;

        secretary_turn(
            secretary_state(&pool, &mock),
            &s,
            reply_plan(),
            produced,
            on_the_mountain(),
        )
        .await;

        let sent = secretary_payloads(&mock).await;
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0].contains(&format!("[此刻状态]\n{label}\n\n")),
            "{}",
            sent[0]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_picture_only_turn_reports_its_caption(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, secretary_answers("在山顶看风景")).await;
        let mut produced = her_replies(&pool, &s, &[""]).await;
        produced[0].action = ActionType::ReplyImage;
        let plan = ActionPlan {
            action_type: ActionType::ReplyImage,
            image_caption: Some("山顶自拍".into()),
            ..reply_plan()
        };

        secretary_turn(
            secretary_state(&pool, &mock),
            &s,
            plan,
            produced,
            on_the_mountain(),
        )
        .await;

        let sent = secretary_payloads(&mock).await;
        assert_eq!(sent.len(), 1);
        assert!(sent[0].ends_with("[她的回复]\n山顶自拍"), "{}", sent[0]);
    }

    /// A blank message adds nothing to her reply; the rest join with a
    /// newline.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_reply_leaves_out_blank_messages(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, secretary_answers("在山顶看风景")).await;
        let produced = her_replies(&pool, &s, &["", "我刚到山顶", "  ", "风好大"]).await;
        let plan = ActionPlan {
            image_caption: Some("山顶自拍".into()),
            ..reply_plan()
        };

        secretary_turn(
            secretary_state(&pool, &mock),
            &s,
            plan,
            produced,
            on_the_mountain(),
        )
        .await;

        let sent = secretary_payloads(&mock).await;
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0].ends_with("[她的回复]\n我刚到山顶\n风好大"),
            "{}",
            sent[0]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_exhausted_secretary_keeps_the_last_place(pool: sqlx::PgPool) {
        use eros_engine_store::scene_state::SceneStateRepo;
        let s = secretary_scene(&pool).await;
        crate::pipeline::scene::test_support::seed_place(
            &pool,
            s.instance,
            "在公司",
            at(SECRETARY_NOON) - chrono::Duration::minutes(30),
        )
        .await;
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, wiremock::ResponseTemplate::new(500)).await;
        let produced = her_replies(&pool, &s, &["我刚到山顶，风好大"]).await;

        secretary_turn(
            secretary_state(&pool, &mock),
            &s,
            reply_plan(),
            produced,
            on_the_mountain(),
        )
        .await;

        assert_eq!(
            secretary_rows(&pool, &s).await,
            [("exhausted".to_string(), None, Some(s.umid), true)]
        );
        // Read from a moment after the exhausted row, whatever the clock.
        let place = SceneStateRepo { pool: &pool }
            .before(s.instance, None, at("2030-01-01T00:00:00Z"))
            .await
            .unwrap()
            .place
            .expect("the earlier place");
        assert_eq!(place.place, "在公司");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_without_a_secretary_turn_sends_nothing(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, secretary_answers("在山顶看风景")).await;
        let produced = her_replies(&pool, &s, &["我刚到山顶，风好大"]).await;

        run(
            secretary_state(&pool, &mock),
            s.session,
            s.owner,
            s.instance,
            s.persona.clone(),
            user_turn("我们去爬山吧", s.umid),
            reply_plan(),
            produced,
            Default::default(),
        )
        .await;

        assert!(secretary_payloads(&mock).await.is_empty());
        assert!(secretary_rows(&pool, &s).await.is_empty());
    }

    /// No reply and no picture leaves her nothing to report.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_that_produced_nothing_sends_nothing(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, secretary_answers("在山顶看风景")).await;

        secretary_turn(
            secretary_state(&pool, &mock),
            &s,
            reply_plan(),
            Vec::new(),
            on_the_mountain(),
        )
        .await;

        assert!(secretary_payloads(&mock).await.is_empty());
        assert!(secretary_rows(&pool, &s).await.is_empty());
    }

    /// The entry check: an erased user's turn runs nothing, the secretary
    /// included.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_secretary_for_an_erased_user(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, now())")
            .bind(s.owner)
            .execute(&pool)
            .await
            .unwrap();
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, secretary_answers("在山顶看风景")).await;
        let produced = her_replies(&pool, &s, &["我刚到山顶，风好大"]).await;

        secretary_turn(
            secretary_state(&pool, &mock),
            &s,
            reply_plan(),
            produced,
            on_the_mountain(),
        )
        .await;

        assert!(mock.received_requests().await.unwrap().is_empty());
        assert!(secretary_rows(&pool, &s).await.is_empty());
    }

    /// A date's turn has no secretary, whatever its caller passes.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_secretary_on_a_date_turn(pool: sqlx::PgPool) {
        use eros_engine_store::activity::{ActivityRepo, NewActivity};
        let s = secretary_scene(&pool).await;
        let date = ActivityRepo { pool: &pool }
            .accept(
                &NewActivity {
                    session_id: s.session,
                    user_id: s.owner,
                    instance_id: s.instance,
                    message_id: s.umid,
                    duration: eros_engine_core::types::DateDuration::Short,
                    place: "海边",
                    content: "看海",
                    fame_accept: None,
                    decided_by: eros_engine_core::types::DecidedBy::Judge,
                },
                chrono::Utc::now(),
            )
            .await
            .unwrap()
            .expect("the date opened");
        let umid = row_at(
            &pool,
            date.sub_session_id,
            "user",
            "到了！",
            "2026-12-03T12:10:00Z",
        )
        .await;
        let mock = wiremock::MockServer::start().await;
        mount_secretary(&mock, secretary_answers("在海边")).await;
        let reply = SecretaryScene {
            session: date.sub_session_id,
            umid,
            ..s
        };
        let produced = her_replies(&pool, &reply, &["我也到了"]).await;

        secretary_turn(
            secretary_state(&pool, &mock),
            &reply,
            reply_plan(),
            produced,
            on_the_mountain(),
        )
        .await;

        assert!(secretary_payloads(&mock).await.is_empty());
        assert!(secretary_rows(&pool, &reply).await.is_empty());
    }

    // ── chat_reaction (spec 2026-12-05-chat-reaction-design.md §5) ─────────

    #[test]
    fn reaction_due_is_a_strict_draw() {
        assert!(!reaction_due(0.0, 0.0));
        assert!(reaction_due(1.0, 0.999));
        assert!(!reaction_due(0.25, 0.25));
        assert!(reaction_due(0.25, 0.249));
    }

    /// `secretary_state` with only `[tasks.chat_reaction]` on, model `reactor`.
    fn reaction_state(
        pool: &sqlx::PgPool,
        mock: &wiremock::MockServer,
        probability: &str,
    ) -> AppState {
        let mut state = secretary_state(pool, mock);
        state.model_config = std::sync::Arc::new(
            ModelConfig::from_toml_str(&format!(
                "[tasks.chat_reaction]\nmodel = \"reactor\"\nprobability = {probability}\n\
                 filter_prompt = \"pick one\"\n"
            ))
            .unwrap(),
        );
        state
    }

    /// Answer every request for the model `reactor` with 🎉.
    async fn mount_reactor(mock: &wiremock::MockServer) {
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains(
                "\"model\":\"reactor\"",
            ))
            .respond_with(secretary_answers("{\"emoji\":\"🎉\"}"))
            .mount(mock)
            .await;
    }

    async fn reactor_calls(mock: &wiremock::MockServer) -> usize {
        reactor_bodies(mock).await.len()
    }

    /// The bodies of the requests sent to the model `reactor`.
    async fn reactor_bodies(mock: &wiremock::MockServer) -> Vec<serde_json::Value> {
        mock.received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains("\"model\":\"reactor\""))
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    async fn her_reaction(pool: &sqlx::PgPool, s: &SecretaryScene) -> Option<String> {
        sqlx::query_scalar("SELECT reaction FROM engine.chat_messages WHERE id = $1")
            .bind(s.umid)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// A chat turn through `run_with`, with the reaction's turn.
    async fn chat_turn(state: AppState, s: &SecretaryScene, produced: Vec<ProducedMessage>) {
        run_with(
            state,
            s.session,
            s.owner,
            s.instance,
            s.persona.clone(),
            user_turn("我们去爬山吧", s.umid),
            reply_plan(),
            produced,
            Default::default(),
            None,
            Some(ReactionTurn {
                user_image: None,
                pending_image: None,
            }),
            false,
        )
        .await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_chat_turn_with_probability_one_reacts(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_reactor(&mock).await;
        let produced = her_replies(&pool, &s, &["好呀，周六去"]).await;
        chat_turn(reaction_state(&pool, &mock, "1.0"), &s, produced).await;
        assert_eq!(reactor_calls(&mock).await, 1);
        assert_eq!(her_reaction(&pool, &s).await.as_deref(), Some("🎉"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_zero_probability_never_reacts(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_reactor(&mock).await;
        let produced = her_replies(&pool, &s, &["好呀，周六去"]).await;
        chat_turn(reaction_state(&pool, &mock, "0.0"), &s, produced).await;
        assert_eq!(reactor_calls(&mock).await, 0);
        assert_eq!(her_reaction(&pool, &s).await, None);
    }

    // ── turn_signal ────────────────────────────────────────────────────

    const SIGNAL_JUDGE: &str = "[tasks.pde_decision]\nmodel = \"judge\"\nfilter_prompt = \"j\"\n";
    const SIGNAL_SECTION: &str =
        "[tasks.turn_signal]\nmodel = \"signaller\"\nfilter_prompt = \"label it\"\n";

    /// One chat turn through `run_with` under `config`, the user's row holding
    /// a state at rest; every request for the model `signaller` answers
    /// `cold`. Returns how many chat completions were requested and the state on the
    /// row afterwards.
    async fn signal_turn(
        pool: &sqlx::PgPool,
        config: &str,
        event: impl FnOnce(Uuid) -> Event,
        reaction: Option<ReactionTurn>,
    ) -> (usize, serde_json::Value) {
        let s = secretary_scene(pool).await;
        ChatRepo { pool }
            .set_needs(s.umid, &at_rest_snapshot())
            .await
            .unwrap();
        let mock = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains(
                "\"model\":\"signaller\"",
            ))
            .respond_with(secretary_answers("{\"signal\":\"cold\"}"))
            .mount(&mock)
            .await;
        let mut state = secretary_state(pool, &mock);
        state.model_config = std::sync::Arc::new(ModelConfig::from_toml_str(config).unwrap());
        let produced = her_replies(pool, &s, &["好呀，周六去"]).await;
        run_with(
            state,
            s.session,
            s.owner,
            s.instance,
            s.persona.clone(),
            event(s.umid),
            reply_plan(),
            produced,
            Default::default(),
            None,
            reaction,
            false,
        )
        .await;
        // Every chat completion, whatever model it names: these configs give
        // the turn no other one to make (the other request is the memory
        // write's embedding).
        let calls = mock
            .received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .filter(|r| r.url.path() == "/api/v1/chat/completions")
            .count();
        let needs = sqlx::query_scalar(
            "SELECT metadata -> 'needs' FROM engine.chat_messages WHERE id = $1",
        )
        .bind(s.umid)
        .fetch_one(pool)
        .await
        .unwrap();
        (calls, needs)
    }

    fn at_rest_snapshot() -> serde_json::Value {
        eros_engine_core::needs::snapshot_json(
            &eros_engine_core::drives::State::at_rest(0),
            &Default::default(),
        )
    }

    fn words(message_id: Uuid) -> Event {
        user_turn("我们去爬山吧", message_id)
    }

    fn chat() -> Option<ReactionTurn> {
        Some(ReactionTurn {
            user_image: None,
            pending_image: None,
        })
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_chat_turn_labels_the_users_message_after_the_reply(pool: sqlx::PgPool) {
        use eros_engine_core::drives::{apply_label, Label, State};
        let config = format!("{SIGNAL_JUDGE}{SIGNAL_SECTION}");
        let (calls, needs) = signal_turn(&pool, &config, words, chat()).await;
        assert_eq!(calls, 1);
        let labelled = apply_label(&State::at_rest(0), Label::Cold, at(SECRETARY_NOON));
        assert_eq!(
            needs,
            eros_engine_core::needs::snapshot_json(&labelled, &Default::default())
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn without_the_section_nothing_is_asked_and_the_state_stays_as_computed(
        pool: sqlx::PgPool,
    ) {
        let (calls, needs) = signal_turn(&pool, SIGNAL_JUDGE, words, chat()).await;
        assert_eq!(calls, 0);
        assert_eq!(needs, at_rest_snapshot());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn legacy_ignores_the_section(pool: sqlx::PgPool) {
        let config = format!("{SIGNAL_JUDGE}mode = \"legacy\"\n{SIGNAL_SECTION}");
        let (calls, needs) = signal_turn(&pool, &config, words, chat()).await;
        assert_eq!(calls, 0);
        assert_eq!(needs, at_rest_snapshot());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_with_no_words_and_a_turn_outside_chat_are_not_labelled(pool: sqlx::PgPool) {
        let config = format!("{SIGNAL_JUDGE}{SIGNAL_SECTION}");
        let button = |message_id| {
            let mut turn = user_turn("", message_id);
            if let Event::UserMessage { action, .. } = &mut turn {
                *action = Some(eros_engine_core::types::UserAction::Hug);
            }
            turn
        };
        let (calls, needs) = signal_turn(&pool, &config, button, chat()).await;
        assert_eq!((calls, needs), (0, at_rest_snapshot()), "button only");
        // A picture sent alone: no words and no action.
        let picture = |message_id| user_turn("", message_id);
        let sent = Some(ReactionTurn {
            user_image: Some(crate::pipeline::turn::UserImage::Seen),
            pending_image: None,
        });
        let (calls, needs) = signal_turn(&pool, &config, picture, sent).await;
        assert_eq!((calls, needs), (0, at_rest_snapshot()), "picture only");
        let (calls, needs) = signal_turn(&pool, &config, words, None).await;
        assert_eq!((calls, needs), (0, at_rest_snapshot()), "outside chat");
        let (calls, needs) = signal_turn(&pool, SIGNAL_SECTION, words, chat()).await;
        assert_eq!((calls, needs), (0, at_rest_snapshot()), "no judge prompt");
    }

    // ── Button-only turns (spec 2026-12-21-rebuild-selection-two-calls-and-
    //    button-only-turns-design.md §3) ───────────────────────────────────

    #[test]
    fn button_only_reads_the_turn() {
        use eros_engine_core::types::UserAction;
        let custom = UserAction::Custom {
            text: "摸摸头".into(),
        };
        let named: UserAction =
            serde_json::from_value(serde_json::json!({"type": "sex_together", "name": "慢慢来"}))
                .unwrap();
        assert!(!button_only(None, ""));
        assert!(button_only(Some(&UserAction::Hug), ""));
        assert!(button_only(Some(&UserAction::Hug), " \n"));
        assert!(!button_only(Some(&UserAction::Hug), "抱"));
        assert!(!button_only(Some(&custom), ""));
        assert!(!button_only(Some(&named), ""));
    }

    /// A state whose only task is fact extraction, on the model `extractor`.
    fn extraction_state(pool: &sqlx::PgPool, mock: &wiremock::MockServer) -> AppState {
        let mut state = secretary_state(pool, mock);
        state.model_config = std::sync::Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.insight_extraction]\nmodel = \"extractor\"\nfilter_prompt = \"p\"\n",
            )
            .unwrap(),
        );
        state
    }

    /// A hug turn with `content` through `run_with`; returns how many times
    /// the extraction model was called and how many `facts` rows were written.
    async fn extraction_on_a_hug(pool: &sqlx::PgPool, content: &str) -> (usize, i64) {
        let s = secretary_scene(pool).await;
        let mock = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains(
                "\"model\":\"extractor\"",
            ))
            .respond_with(secretary_answers("{\"facts\":[]}"))
            .mount(&mock)
            .await;
        let produced = her_replies(pool, &s, &["抱紧你"]).await;
        let mut turn = user_turn(content, s.umid);
        if let Event::UserMessage { action, .. } = &mut turn {
            *action = Some(eros_engine_core::types::UserAction::Hug);
        }
        run_with(
            extraction_state(pool, &mock),
            s.session,
            s.owner,
            s.instance,
            s.persona.clone(),
            turn,
            reply_plan(),
            produced,
            Default::default(),
            None,
            None,
            false,
        )
        .await;
        let calls = mock
            .received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains("\"model\":\"extractor\""))
            .count();
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'facts'",
        )
        .bind(s.owner)
        .fetch_one(pool)
        .await
        .unwrap();
        (calls, rows)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_button_only_turn_reaches_no_fact_extraction(pool: sqlx::PgPool) {
        assert_eq!(extraction_on_a_hug(&pool, "").await, (0, 0));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_action_with_typed_text_is_extracted(pool: sqlx::PgPool) {
        assert_eq!(extraction_on_a_hug(&pool, "今天好累").await, (1, 1));
    }

    /// `run` is the image-edit endpoint's entrance: it carries no reaction turn.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_without_a_reaction_turn_never_reacts(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_reactor(&mock).await;
        let produced = her_replies(&pool, &s, &["好呀，周六去"]).await;
        run(
            reaction_state(&pool, &mock, "1.0"),
            s.session,
            s.owner,
            s.instance,
            s.persona.clone(),
            user_turn("我们去爬山吧", s.umid),
            reply_plan(),
            produced,
            Default::default(),
        )
        .await;
        assert_eq!(reactor_calls(&mock).await, 0);
        assert_eq!(her_reaction(&pool, &s).await, None);
    }

    /// A reply that resolved empty, with no picture, is a turn she did not
    /// answer.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_reply_never_reacts(pool: sqlx::PgPool) {
        let s = secretary_scene(&pool).await;
        let mock = wiremock::MockServer::start().await;
        mount_reactor(&mock).await;
        let produced = her_replies(&pool, &s, &["  "]).await;
        chat_turn(reaction_state(&pool, &mock, "1.0"), &s, produced).await;
        assert_eq!(reactor_calls(&mock).await, 0);
        assert_eq!(her_reaction(&pool, &s).await, None);
    }

    // ── chat_reaction in a group (spec 2026-12-07-group-seven-members-and-
    //    group-chat-reaction-design.md §5, §6) ─────────────────────────────

    /// A member's turn made of `messages`: each a text, with the action it
    /// was produced under.
    fn spoken_as(
        speaker_session_id: Uuid,
        name: &str,
        messages: &[(&str, ActionType)],
    ) -> GroupSpoken {
        GroupSpoken {
            speaker_session_id,
            instance_id: Uuid::new_v4(),
            name: name.into(),
            produced: messages
                .iter()
                .map(|(text, action)| ProducedMessage {
                    message_id: Uuid::new_v4(),
                    full_text: (*text).into(),
                    action: *action,
                })
                .collect(),
        }
    }

    fn spoken_by(speaker_session_id: Uuid, name: &str, texts: &[&str]) -> GroupSpoken {
        let messages: Vec<_> = texts.iter().map(|t| (*t, ActionType::ReplyText)).collect();
        spoken_as(speaker_session_id, name, &messages)
    }

    /// A member whose turn was one picture with no text.
    fn pictured(speaker_session_id: Uuid, name: &str) -> GroupSpoken {
        spoken_as(speaker_session_id, name, &[("", ActionType::ReplyImage)])
    }

    #[test]
    fn group_reply_lines_reads_hers_and_the_others() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let spoken = vec![spoken_by(a, "A", &["早"]), pictured(b, "B")];
        assert_eq!(
            group_reply_lines(&spoken, a),
            ("早".to_string(), "B：（发了一张照片）".to_string())
        );
        assert_eq!(
            group_reply_lines(&spoken, b),
            ("（发了一张照片）".to_string(), "A：早".to_string())
        );
        assert_eq!(
            group_reply_lines(&spoken, c),
            (
                "（无）".to_string(),
                "A：早\nB：（发了一张照片）".to_string()
            )
        );
    }

    #[test]
    fn group_reply_lines_joins_her_messages_and_leaves_no_others_when_alone() {
        let a = Uuid::new_v4();
        let spoken = vec![spoken_by(a, "A", &["早", "你好"])];
        assert_eq!(
            group_reply_lines(&spoken, a),
            ("早\n你好".to_string(), String::new())
        );
    }

    /// A text-and-picture turn whose text half came back empty still sends
    /// its picture, so its blank row reads as one.
    #[test]
    fn group_reply_lines_read_a_blank_text_and_picture_message_as_a_picture() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let spoken = vec![spoken_as(a, "A", &[("", ActionType::ReplyTextImage)])];
        assert_eq!(
            group_reply_lines(&spoken, a),
            ("（发了一张照片）".to_string(), String::new())
        );
        assert_eq!(
            group_reply_lines(&spoken, b),
            ("（无）".to_string(), "A：（发了一张照片）".to_string())
        );
    }

    /// A blank message that is not a picture (an empty completion's ghost
    /// row) is left out: of her lines, and of the others'.
    #[test]
    fn group_reply_lines_leave_out_a_blank_message_that_is_not_a_picture() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let spoken = vec![
            spoken_as(
                a,
                "A",
                &[("早", ActionType::ReplyText), (" ", ActionType::ReplyText)],
            ),
            spoken_as(b, "B", &[("", ActionType::ReplyText)]),
        ];
        assert_eq!(
            group_reply_lines(&spoken, a),
            ("早".to_string(), String::new()),
            "she has no line from B, whose only message was blank"
        );
        assert_eq!(
            group_reply_lines(&spoken, b),
            ("（无）".to_string(), "A：早".to_string()),
            "all she produced was blank: she reads as silent"
        );
        assert_eq!(
            group_reply_lines(&spoken, c),
            ("（无）".to_string(), "A：早".to_string())
        );
    }

    /// A group of seated members, each with her own 1:1 session, and the
    /// user's row in the group.
    struct ReactionGroup {
        group: Uuid,
        umid: Uuid,
        user_id: Uuid,
        /// Member session, instance, persona.
        seats: Vec<(Uuid, Uuid, CompanionPersona)>,
    }

    async fn reaction_group(pool: &sqlx::PgPool, names: &[&str]) -> ReactionGroup {
        let user_id = Uuid::new_v4();
        let mut seats = Vec::new();
        for name in names {
            let instance = seed_persona_instance(pool, user_id).await;
            let session = ChatRepo { pool }
                .create_session(user_id, instance)
                .await
                .unwrap()
                .id;
            let mut persona = persona_named(name);
            persona.instance_id = instance;
            persona.instance.id = instance;
            seats.push((session, instance, persona));
        }
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let umid = row_at(pool, group, "user", "我升职了", "2026-12-07T10:00:00Z").await;
        ReactionGroup {
            group,
            umid,
            user_id,
            seats,
        }
    }

    impl ReactionGroup {
        fn reaction_turn(&self) -> GroupReactionTurn {
            GroupReactionTurn {
                user_message_id: self.umid,
                transcript: "用户：在吗\nAlice：在".into(),
                members: self
                    .seats
                    .iter()
                    .map(|(session, _, persona)| GroupReactionMember {
                        member_session_id: *session,
                        persona: persona.clone(),
                    })
                    .collect(),
                client_id: Some("client-1".into()),
            }
        }

        /// Seat `i` says `text` in the group.
        async fn speaks(&self, pool: &sqlx::PgPool, i: usize, text: &str) -> GroupSpoken {
            let (session, instance, persona) = &self.seats[i];
            GroupSpoken {
                speaker_session_id: *session,
                instance_id: *instance,
                name: persona.genome.name.clone(),
                produced: vec![ProducedMessage {
                    message_id: seed_assistant_message(pool, self.group).await,
                    full_text: text.into(),
                    action: ActionType::ReplyText,
                }],
            }
        }

        async fn run(
            &self,
            state: AppState,
            spoken: Vec<GroupSpoken>,
            reaction: Option<GroupReactionTurn>,
        ) {
            run_group(
                state,
                self.group,
                self.user_id,
                "我升职了".into(),
                self.seats.iter().map(|(s, i, _)| (*s, *i)).collect(),
                spoken,
                reaction,
            )
            .await;
        }

        async fn reactors(&self, pool: &sqlx::PgPool) -> Vec<Uuid> {
            sqlx::query_scalar(
                "SELECT member_session_id FROM engine.chat_message_reactions \
                 WHERE message_id = $1 ORDER BY member_session_id",
            )
            .bind(self.umid)
            .fetch_all(pool)
            .await
            .unwrap()
        }
    }

    /// Every seated member rolls, the one who spoke and the ones who did not;
    /// each hit is its own call, which reads the turn as that member sees it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_group_lets_every_seated_member_react(pool: sqlx::PgPool) {
        let g = reaction_group(&pool, &["Alice", "Bob", "Cara"]).await;
        let mock = wiremock::MockServer::start().await;
        mount_reactor(&mock).await;
        let spoken = vec![g.speaks(&pool, 0, "早").await];

        g.run(
            reaction_state(&pool, &mock, "1.0"),
            spoken,
            Some(g.reaction_turn()),
        )
        .await;

        assert_eq!(reactor_calls(&mock).await, 3);
        let mut seated: Vec<Uuid> = g.seats.iter().map(|(s, _, _)| *s).collect();
        seated.sort();
        assert_eq!(g.reactors(&pool).await, seated, "one row per member");

        let bodies = reactor_bodies(&mock).await;
        let payload_of = |name: &str| -> String {
            let marker = format!("[角色人格] {name}");
            bodies
                .iter()
                .map(|b| b["messages"][1]["content"].as_str().unwrap().to_string())
                .find(|p| p.starts_with(&marker))
                .unwrap_or_else(|| panic!("no call for {name}"))
        };
        for name in ["Alice", "Bob", "Cara"] {
            let p = payload_of(name);
            assert!(p.contains("[最近对话]\n用户：在吗\nAlice：在"), "{p}");
            assert!(p.contains("[对方这条消息]\n我升职了"), "{p}");
        }
        let alice = payload_of("Alice");
        assert!(alice.contains("[她的回复]\n早"), "{alice}");
        assert!(!alice.contains("[群友的回复]"), "{alice}");
        for name in ["Bob", "Cara"] {
            let p = payload_of(name);
            assert!(
                p.contains("[她的回复]\n（无）\n\n[群友的回复]\nAlice：早"),
                "{p}"
            );
        }
        assert!(
            bodies.iter().all(|b| b["user"] == "client-1"),
            "the turn's client id rides every call"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_group_with_probability_zero_calls_nothing(pool: sqlx::PgPool) {
        let g = reaction_group(&pool, &["Alice", "Bob", "Cara"]).await;
        let mock = wiremock::MockServer::start().await;
        mount_reactor(&mock).await;
        let spoken = vec![g.speaks(&pool, 0, "早").await];

        g.run(
            reaction_state(&pool, &mock, "0.0"),
            spoken,
            Some(g.reaction_turn()),
        )
        .await;

        assert_eq!(reactor_calls(&mock).await, 0);
        assert!(g.reactors(&pool).await.is_empty());
    }

    /// A caller with no reaction turn never reacts, whatever the dice.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_group_without_a_reaction_turn_never_reacts(pool: sqlx::PgPool) {
        let g = reaction_group(&pool, &["Alice", "Bob", "Cara"]).await;
        let mock = wiremock::MockServer::start().await;
        mount_reactor(&mock).await;
        let spoken = vec![g.speaks(&pool, 0, "早").await];

        g.run(reaction_state(&pool, &mock, "1.0"), spoken, None)
            .await;

        assert_eq!(reactor_calls(&mock).await, 0);
        assert!(g.reactors(&pool).await.is_empty());
    }

    /// Without `[tasks.chat_reaction]` nothing rolls and nothing is called.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_group_without_the_task_never_reacts(pool: sqlx::PgPool) {
        let g = reaction_group(&pool, &["Alice", "Bob"]).await;
        let mock = wiremock::MockServer::start().await;
        mount_reactor(&mock).await;
        let spoken = vec![g.speaks(&pool, 0, "早").await];

        g.run(
            secretary_state(&pool, &mock),
            spoken,
            Some(g.reaction_turn()),
        )
        .await;

        assert_eq!(reactor_calls(&mock).await, 0);
        assert!(g.reactors(&pool).await.is_empty());
    }

    // ─── The views reader's inline trigger ─────────────────────────────

    /// `state_with_mock_openrouter_recording` with the views task on and its
    /// calls recorded as `view_extraction`.
    async fn views_state(
        pool: sqlx::PgPool,
    ) -> (
        AppState,
        std::sync::Arc<std::sync::Mutex<Vec<Option<String>>>>,
    ) {
        let config = format!(
            "{}[providers.openrouter]\n\
             [[providers.openrouter.body]]\ntasks = [\"view_extraction\"]\n\
             params = {{ task = \"view_extraction\" }}\n",
            crate::pipeline::view_extraction::tests::views_toml("")
        );
        state_with_mock_openrouter_recording(
            pool,
            &config,
            vec![("views-system-prompt", r#"{"ops":[]}"#)],
        )
        .await
    }

    fn reader_calls(recorder: &std::sync::Mutex<Vec<Option<String>>>) -> usize {
        recorder
            .lock()
            .unwrap()
            .iter()
            .filter(|task| task.as_deref() == Some("view_extraction"))
            .count()
    }

    async fn read_through(pool: &sqlx::PgPool, user: Uuid) -> chrono::DateTime<chrono::Utc> {
        sqlx::query_scalar("SELECT views_read_through FROM engine.user_metadata WHERE user_id = $1")
            .bind(user)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn sent_at(pool: &sqlx::PgPool, message: Uuid) -> chrono::DateTime<chrono::Utc> {
        sqlx::query_scalar("SELECT sent_at FROM engine.chat_messages WHERE id = $1")
            .bind(message)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_chat_turn_runs_the_reader_when_a_batch_waits(pool: sqlx::PgPool) {
        for (typed, calls) in [(2, 0), (3, 1)] {
            let (state, recorder) = views_state(pool.clone()).await;
            let (user, session, ids) =
                crate::pipeline::view_extraction::tests::seed_lines(&pool, typed).await;
            let instance: Uuid =
                sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                    .bind(session)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            let turn = ids[typed - 1];
            let reply = seed_assistant_message(&pool, session).await;

            run(
                state,
                session,
                user,
                instance,
                persona_named("P"),
                user_turn("话", turn),
                reply_plan(),
                produced(reply, "好"),
                Default::default(),
            )
            .await;

            assert_eq!(reader_calls(&recorder), calls, "{typed} lines");
            if calls == 1 {
                assert_eq!(read_through(&pool, user).await, sent_at(&pool, turn).await);
            }
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_turn_runs_the_reader_when_a_batch_waits(pool: sqlx::PgPool) {
        let user = Uuid::new_v4();
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut last = Uuid::nil();
        for content in ["话一", "话二", "话三"] {
            last = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, clock_timestamp()) RETURNING id",
            )
            .bind(group)
            .bind(content)
            .fetch_one(&pool)
            .await
            .unwrap();
        }
        let (state, recorder) = views_state(pool.clone()).await;

        run_group(state, group, user, "话三".into(), vec![], vec![], None).await;

        assert_eq!(reader_calls(&recorder), 1);
        assert_eq!(read_through(&pool, user).await, sent_at(&pool, last).await);
    }
}
