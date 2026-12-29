// SPDX-License-Identifier: AGPL-3.0-only
//! The event scriptwriter (`[tasks.event_script]`, spec
//! 2026-12-29-event-scriptwriter-design.md): once one of her events has
//! started, it asks a model what the event is and what happens next in it,
//! and stores the answer as the event's one row. No response waits for it.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use eros_engine_core::affinity::Affinity;
use eros_engine_core::events::EventKind;
use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::scope::{pair_read, AffinityScope, MemoryScope};
use eros_engine_llm::failure::{AttemptFailure, GatewayError, GatewayKind, UpstreamAttempt};
use eros_engine_llm::model_config::{ResolvedEventScript, EVENT_SCRIPT_TASK};
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::chat::ChatRepo;
use eros_engine_store::event_script::{NewScript, ScriptRead, ScriptRepo};
use eros_engine_store::events::{CurrentEvents, EventRecord, EventRepo};

use super::handlers::{
    model_facing_history, read_limits, recall_for_reply, recall_query_text, reply_fetch_rows,
    Rendered,
};
use crate::history_window::{injected_since, select_window, user_rows};
use crate::prompt::{doing_label, ends_text, event_label, persona_traits, span_text, NowContext};
use crate::relationship_context::{
    load_recent_episodes, render_relationship_memories, RELATIONSHIP_MEMORIES_BUDGET_CHARS,
};
use crate::repetition::Injected;
use crate::state::AppState;

/// Beats past this many are dropped (spec §3).
pub(crate) const MAX_BEATS: usize = 8;

/// An event with no more than this left gets no script: one takes seconds to
/// write.
const TOO_LATE: chrono::Duration = chrono::Duration::minutes(1);

/// What an event is and what happens next in it, in order (spec §3).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Script {
    pub premise: String,
    pub beats: Vec<String>,
}

/// The first JSON object in `answer`, read as a script (spec §3): whitespace
/// and control characters folded, blank beats and those past [`MAX_BEATS`]
/// dropped. `None` for anything else, a blank premise included. Pure.
pub(crate) fn parse_script(answer: &str) -> Option<Script> {
    let raw: Script = serde_json::from_str(super::find_json_block(answer)?).ok()?;
    let premise = folded(&raw.premise);
    if premise.is_empty() {
        return None;
    }
    let beats = raw
        .beats
        .iter()
        .map(|beat| folded(beat))
        .filter(|beat| !beat.is_empty())
        .take(MAX_BEATS)
        .collect();
    Some(Script { premise, beats })
}

/// `text` on one line: every run of whitespace and control characters one
/// space, the ends trimmed. Postgres stores no NUL.
fn folded(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the request that started the event holds and the engine does not keep.
#[derive(Clone)]
pub(crate) struct ScriptContext {
    pub user_id: Uuid,
    pub instance_id: Uuid,
    pub session_id: Uuid,
    pub persona: CompanionPersona,
    pub now: NowContext,
    pub memory_scope: MemoryScope,
    pub affinity_scope: AffinityScope,
}

/// Write the event's script and its row, awaited (spec §6). Does nothing when
/// the event has ended or is about to ([`TOO_LATE`]), no group lists the kind,
/// the event is offline for her, or the session is not live. Never fails: a
/// chain without a script leaves an `exhausted` row.
pub(crate) async fn write(state: &AppState, ctx: &ScriptContext, event: &EventRecord) {
    if event.ends_at <= chrono::Utc::now() + TOO_LATE
        || event.kind.is_offline(&persona_traits(&ctx.persona))
        || state.model_config.event_script_group(event.kind).is_none()
        || !super::post_process::session_still_live(state, ctx.session_id).await
    {
        return;
    }
    let Some(c) = state.model_config.resolve_event_script(event.kind) else {
        return;
    };
    let chain = ask(state, &c, ctx.session_id, &payload(state, ctx, event).await).await;
    let (llm_attempts, gateway_errors) = super::stream::split_failures(&chain.failures);
    let row = NewScript {
        event_id: event.id,
        group_name: &c.group,
        script: chain
            .script
            .as_ref()
            .map(|s| (s.premise.as_str(), s.beats.as_slice())),
        generation_id: chain.generation_id.as_deref(),
        llm_attempts,
        gateway_errors,
    };
    match (ScriptRepo { pool: &state.pool })
        .insert_if_live(ctx.session_id, &row)
        .await
    {
        Ok(true) => {}
        Ok(false) => tracing::debug!(event = %event.id, "event script: row not written"),
        Err(e) => tracing::warn!(event = %event.id, error = %e, "event script: row write failed"),
    }
}

/// [`write`], detached. `None`, and no task, when no group lists the kind.
pub(crate) fn start(
    state: &AppState,
    ctx: ScriptContext,
    event: EventRecord,
) -> Option<tokio::task::JoinHandle<()>> {
    state.model_config.event_script_group(event.kind)?;
    let state = state.clone();
    Some(tokio::spawn(
        async move { write(&state, &ctx, &event).await },
    ))
}

/// The scripts of `c`'s background and foreground, as of `as_of` (spec §8).
/// No query when the task has no groups or neither slot holds an event.
pub(crate) async fn under_way(
    state: &AppState,
    c: &CurrentEvents,
    as_of: DateTime<Utc>,
) -> Result<Vec<ScriptRead>, sqlx::Error> {
    let events: Vec<Uuid> = [&c.background, &c.foreground]
        .into_iter()
        .flatten()
        .map(|e| e.id)
        .collect();
    if events.is_empty() || !state.model_config.event_script_enabled() {
        return Ok(Vec::new());
    }
    ScriptRepo { pool: &state.pool }.read(&events, as_of).await
}

/// The beat to speak: the foreground's next, else the background's. `None`
/// when neither has a script with a beat left (spec §9). Pure.
pub(crate) fn next_beat(c: &CurrentEvents, scripts: &[ScriptRead]) -> Option<(Uuid, i16, String)> {
    [&c.foreground, &c.background]
        .into_iter()
        .flatten()
        .find_map(|event| {
            let script = scripts.iter().find(|s| s.event_id == event.id)?;
            let (beat, text) = script.next()?;
            Some((event.id, beat, text.to_string()))
        })
}

// ── The call ─────────────────────────────────────────────────────────────

/// What the chain concluded: the script (`None` when no model wrote one), the
/// generation id of the answering attempt or else of the last attempt that
/// answered, and the failed attempts.
struct Chain {
    script: Option<Script>,
    generation_id: Option<String>,
    failures: Vec<AttemptFailure>,
}

/// Ask the `payload` of the group's model, then of each fallback. The whole
/// chain has one deadline, and its expiry ends the chain. An answer that is
/// no script is a failed attempt: the provider answered, so it is recorded
/// beside the provider's own errors.
async fn ask(state: &AppState, c: &ResolvedEventScript, session_id: Uuid, payload: &str) -> Chain {
    use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
    let limit = state.model_config.deadline(EVENT_SCRIPT_TASK);
    let deadline = tokio::time::Instant::now() + limit;
    let mut chain = Chain {
        script: None,
        generation_id: None,
        failures: Vec::new(),
    };
    for model_id in std::iter::once(&c.model).chain(&c.fallback_model) {
        let req = ChatRequest {
            model: model_id.clone(),
            fallback_model: vec![],
            messages: vec![
                ChatMessage {
                    role: "system".into(),
                    content: c.prompt.clone(),
                },
                ChatMessage {
                    role: "user".into(),
                    content: payload.to_string(),
                },
            ],
            temperature: c.temperature as f32,
            max_tokens: c.max_tokens,
            sampling: c.sampling,
            task: Some(EVENT_SCRIPT_TASK.into()),
            ..Default::default()
        };
        let resp = match tokio::time::timeout_at(deadline, state.openrouter.execute(req)).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                tracing::warn!(model = %model_id, error = %e, "event script: model error; next");
                chain.failures.push(AttemptFailure::from_llm_error(
                    EVENT_SCRIPT_TASK,
                    model_id,
                    &e,
                ));
                continue;
            }
            Err(_) => {
                tracing::warn!(model = %model_id, "event script: timeout");
                chain.failures.push(AttemptFailure::Gateway(GatewayError {
                    task: EVENT_SCRIPT_TASK.into(),
                    model: Some(model_id.clone()),
                    kind: GatewayKind::TotalTimeout,
                    message: format!("{EVENT_SCRIPT_TASK} timeout after {}s", limit.as_secs()),
                }));
                break;
            }
        };
        chain.generation_id = super::record_generation(
            &state.pool,
            super::GenerationRecord {
                task: EVENT_SCRIPT_TASK,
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
        chain.script = parse_script(&resp.reply);
        if chain.script.is_some() {
            break;
        }
        tracing::warn!(model = %model_id, "event script: the answer is no script; next");
        chain
            .failures
            .push(AttemptFailure::Upstream(UpstreamAttempt {
                task: EVENT_SCRIPT_TASK.into(),
                model: model_id.clone(),
                http_status: 200,
                provider_code: None,
                error_type: None,
                upstream_provider_code: None,
                retry_after_s: None,
                message: "the answer is no script".into(),
            }));
    }
    chain
}

// ── The payload ──────────────────────────────────────────────────────────

/// What the writer reads (spec §6), a blank line between sections; one with
/// nothing to say is left out. Best-effort: a failed read is warned and reads
/// as nothing.
async fn payload(state: &AppState, ctx: &ScriptContext, event: &EventRecord) -> String {
    let affinity = AffinityRepo { pool: &state.pool }
        .load(ctx.session_id)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(session_id = %ctx.session_id, error = %e, "event script: affinity read failed");
            None
        })
        .map(|mut a| {
            a.apply_time_decay();
            a.refresh_endpoints(&state.config.affinity_tuning);
            a
        });
    let chemistry = affinity.as_ref().map_or(0.0, Affinity::chemistry_score);
    let compatible = pair_read(ctx.affinity_scope, chemistry).compatible;
    let (window, since) = history(state, ctx.session_id, compatible).await;
    let memories = match &affinity {
        Some(a) => memories(state, ctx, event.kind, a, since).await,
        None => None,
    };
    let limits = read_limits(&state.pool, ctx.user_id).await;
    let background = EventRepo { pool: &state.pool }
        .current(ctx.instance_id, None, event.started_at, None)
        .await
        .map(|current| current.background)
        .unwrap_or_else(|e| {
            tracing::warn!(instance = %ctx.instance_id, error = %e, "event script: event read failed");
            None
        });
    let section = |label: &str, body: String| format!("[{label}]\n{body}");
    [
        Some(super::stream::build_persona_brief(&ctx.persona)),
        super::scene::world_line(&ctx.persona.genome.art_metadata).map(|w| section("世界", w)),
        affinity.as_ref().map(crate::prompt::rung_line),
        affinity.as_ref().and_then(crate::prompt::relationship_line),
        memories.map(|m| section("记忆", m)),
        (!limits.is_empty()).then(|| section("界限", limits.join("\n"))),
        (!window.is_empty()).then(|| section("最近对话", transcript(&window))),
        Some(section("事件", event_text(event, background.as_ref()))),
        Some(section(
            "此刻",
            crate::prompt::persona_local_time(&ctx.persona, &ctx.now),
        )),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// The rows a reply's history window holds, the session's newest row standing
/// where the reply has the message it answers: her words that started the
/// event. Her lines are whole, without the reply's leading-sentence strip,
/// which would empty a one-sentence message. With them, when the oldest user
/// message among them was sent (`history_window::injected_since`).
async fn history(
    state: &AppState,
    session_id: Uuid,
    romance_compatible: bool,
) -> (
    Vec<Injected>,
    std::collections::HashMap<Uuid, DateTime<Utc>>,
) {
    let windowed = !state.config.chat_noise_cancellation_disabled;
    let history_rows = state.model_config.history_rows();
    let rows = ChatRepo { pool: &state.pool }
        .history(session_id, reply_fetch_rows(history_rows, windowed), 0)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(%session_id, error = %e, "event script: history read failed");
            Vec::new()
        });
    let sent = user_rows(&rows);
    let mut lines = model_facing_history(rows, false, romance_compatible);
    lines.retain(|m| !m.text.trim().is_empty());
    if let Some(newest) = lines.last().map(|m| m.id).filter(|_| windowed) {
        lines = select_window(lines, newest, history_rows);
    }
    let since = injected_since(&lines, &sent);
    (lines, since)
}

/// `lines` labelled as the judge's transcript labels them.
fn transcript(lines: &[Injected]) -> String {
    lines
        .iter()
        .map(|m| {
            let who = if m.role == "user" { "用户" } else { "AI" };
            format!("{who}: {}", m.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a reply would recall for the event's label and the user's newest
/// message, and the relationship's latest episodes. `None` when there is
/// neither.
async fn memories(
    state: &AppState,
    ctx: &ScriptContext,
    kind: EventKind,
    affinity: &Affinity,
    since: std::collections::HashMap<Uuid, DateTime<Utc>>,
) -> Option<String> {
    let latest = ChatRepo { pool: &state.pool }
        .latest_user_message(ctx.session_id)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(session_id = %ctx.session_id, error = %e, "event script: user message read failed");
            None
        })
        .as_ref()
        .map(recall_query_text)
        .unwrap_or_default();
    let query = format!("{}\n{latest}", event_label(kind));
    let (_, _, y_on) = ctx.memory_scope.resolve();
    let ((recalled, _), episodes) = tokio::join!(
        recall_for_reply(
            state,
            ctx.user_id,
            ctx.instance_id,
            &query,
            ctx.memory_scope,
            affinity,
            since,
        ),
        load_recent_episodes(state, ctx.instance_id, y_on),
    );
    let Rendered {
        profile_groups,
        relationship,
        ..
    } = recalled;
    let (profile_groups, relationship) =
        crate::memory_hygiene::prune_recalled(profile_groups, relationship);
    let (profile, raw) = crate::prompt::render_recall_sections(&profile_groups, &relationship);
    let relationship = render_relationship_memories(
        &[],
        episodes.as_ref(),
        &relationship,
        ctx.now.user_timezone.unwrap_or(chrono_tz::UTC),
        RELATIONSHIP_MEMORIES_BUDGET_CHARS,
    )
    .or(raw);
    let parts: Vec<String> = [profile, relationship].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// `[事件]`: the event and how long it was drawn to last, `background` under
/// way beside it, and whether the user is with her.
fn event_text(event: &EventRecord, background: Option<&EventRecord>) -> String {
    use EventKind::{AsleepTogether, HavingSexTogether, TravelingTogether};
    let lasts = event.ends_at - event.started_at;
    let about = if lasts.num_minutes() < 60 { "" } else { "约 " };
    let mut lines = vec![format!(
        "{}（时长{about}{}）",
        doing_label(event.kind, event.text.as_deref(), None),
        span_text(lasts)
    )];
    // A background event is the background under way at its own start.
    let background = background.filter(|b| b.id != event.id);
    if let Some(b) = background {
        lines.push(format!(
            "背景：{}（{}）",
            event_label(b.kind),
            ends_text(b.ends_at - event.started_at)
        ));
    }
    if matches!(
        event.kind,
        HavingSexTogether | AsleepTogether | TravelingTogether
    ) || background.is_some_and(|b| b.kind == TravelingTogether)
    {
        lines.push("对方和你在一起".into());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use eros_engine_core::events::EventKind;
    use eros_engine_core::persona::{PersonaGenome, PersonaInstance};
    use eros_engine_llm::model_config::ModelConfig;
    use eros_engine_llm::openrouter::OpenRouterClient;
    use eros_engine_store::memory::{MemoryLayer, MemoryRepo};
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use wiremock::matchers::{body_string_contains, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn script(premise: &str, beats: &[&str]) -> Option<Script> {
        Some(Script {
            premise: premise.into(),
            beats: beats.iter().map(|b| b.to_string()).collect(),
        })
    }

    // ── The answer ───────────────────────────────────────────────────────

    const PLAIN: &str = r#"{"premise":"甲","beats":["一","二"]}"#;

    #[test]
    fn a_script_is_read() {
        assert_eq!(parse_script(PLAIN), script("甲", &["一", "二"]));
    }

    #[test]
    fn a_fenced_or_wrapped_answer_is_read() {
        for answer in [
            format!("```json\n{PLAIN}\n```"),
            format!("好的，剧本如下：{PLAIN}"),
        ] {
            assert_eq!(
                parse_script(&answer),
                script("甲", &["一", "二"]),
                "{answer}"
            );
        }
    }

    #[test]
    fn whitespace_is_folded() {
        assert_eq!(
            parse_script(r#"{"premise":" 甲\n\n[now]  乙 ","beats":["一\n二"]}"#),
            script("甲 [now] 乙", &["一 二"])
        );
    }

    #[test]
    fn control_characters_are_folded() {
        assert_eq!(
            parse_script(r#"{"premise":"甲\u0000乙","beats":["一\u0007\u0000二","\u0000"]}"#),
            script("甲 乙", &["一 二"])
        );
        assert_eq!(parse_script(r#"{"premise":"\u0000","beats":["一"]}"#), None);
    }

    #[test]
    fn blank_beats_go_and_only_eight_stay() {
        assert_eq!(
            parse_script(
                r#"{"premise":"甲","beats":["1","2"," \n","4","5","6","7","8","9","10"]}"#
            ),
            script("甲", &["1", "2", "4", "5", "6", "7", "8", "9"])
        );
    }

    #[test]
    fn a_script_without_beats_is_a_script() {
        assert_eq!(
            parse_script(r#"{"premise":"甲","beats":[]}"#),
            script("甲", &[])
        );
    }

    #[test]
    fn anything_else_is_no_script() {
        for answer in [
            "",
            "不行",
            r#"{"beats":["一"]}"#,
            r#"{"premise":"甲"}"#,
            r#"{"premise":"  ","beats":[]}"#,
            r#"{"premise":"甲","beats":"一"}"#,
            r#"{"premise":"甲","beats":[1]}"#,
            r#"["甲",["一"]]"#,
        ] {
            assert_eq!(parse_script(answer), None, "{answer}");
        }
    }

    // ── The writer ───────────────────────────────────────────────────────

    const CONFIG: &str = "[tasks.event_script]\nmodel = \"w\"\nfallback = [\"w2\"]\n\
         [tasks.event_script.groups.daily]\nkinds = [\"temp_work\", \"out_shopping\"]\n\
         filter_prompt = \"WRITE\"\n";

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    /// The moment the payload tests' event starts.
    fn noon() -> DateTime<Utc> {
        at("2026-12-29T12:00:00Z")
    }

    /// A state whose models answer from `mock`, configured by `config`.
    fn state_for(pool: &PgPool, mock: &MockServer, config: &str) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(ModelConfig::from_toml_str(config).unwrap());
        state.openrouter = Arc::new(OpenRouterClient::with_base_url(
            "k".into(),
            format!("{}/api/v1/chat/completions", mock.uri()),
        ));
        state
    }

    /// Answer every request for `model` with `content`.
    async fn mount(mock: &MockServer, model: &str, content: &str) {
        Mock::given(path("/api/v1/chat/completions"))
            .and(body_string_contains(format!("\"model\":\"{model}\"")))
            .respond_with(answers(model, content))
            .mount(mock)
            .await;
    }

    fn answers(model: &str, content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "id": format!("gen-{model}"),
            "model": model,
            "choices": [{"message": {"content": content}}],
            "usage": {"total_tokens": 10}
        }))
    }

    /// The bodies of the requests the models received, in order.
    async fn requests(mock: &MockServer) -> Vec<Value> {
        mock.received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    /// A female persona, her instance and its session, whose chat is one user
    /// line and her answer.
    async fn seed(pool: &PgPool) -> ScriptContext {
        let user_id = Uuid::new_v4();
        let art = json!({"gender": "female", "setting": "fantasy", "timezone": "UTC"});
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Mia', 'sp', $1) RETURNING id",
        )
        .bind(&art)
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
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        for (role, content, sent_at) in [
            ("user", "在忙吗", at("2026-12-29T11:58:00Z")),
            ("assistant", "刚被叫回公司", at("2026-12-29T11:59:00Z")),
        ] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(session_id)
            .bind(role)
            .bind(content)
            .bind(sent_at)
            .execute(pool)
            .await
            .unwrap();
        }
        ScriptContext {
            user_id,
            instance_id,
            session_id,
            persona: CompanionPersona {
                instance_id,
                genome: PersonaGenome {
                    id: Some(genome_id),
                    name: "Mia".into(),
                    system_prompt: "sp".into(),
                    tip_personality: None,
                    art_metadata: art,
                    phases: Vec::new(),
                },
                instance: PersonaInstance {
                    id: instance_id,
                    genome_id: Some(genome_id),
                    owner_uid: user_id,
                    status: "active".into(),
                },
                items: vec![],
            },
            now: NowContext {
                now: noon(),
                ..Default::default()
            },
            memory_scope: MemoryScope::default(),
            affinity_scope: AffinityScope::default(),
        }
    }

    /// When an event the writer runs on starts: an hour before the wall clock
    /// the writer reads.
    fn an_hour_ago() -> DateTime<Utc> {
        Utc::now() - chrono::Duration::hours(1)
    }

    /// An extracted shared `limit` row of the user's.
    async fn seed_limit(pool: &PgPool, ctx: &ScriptContext, content: &str) {
        MemoryRepo { pool }
            .upsert(
                MemoryLayer::Profile,
                ctx.session_id,
                ctx.user_id,
                None,
                content,
                &[0.1_f32; 512],
                Some("preference"),
                Some(&json!({"domain": "limit"})),
            )
            .await
            .unwrap();
    }

    /// An event of `ctx`'s persona, two hours long from `started_at`.
    async fn event(
        pool: &PgPool,
        ctx: &ScriptContext,
        kind: EventKind,
        started_at: DateTime<Utc>,
    ) -> EventRecord {
        let ends_at = started_at + chrono::Duration::hours(2);
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, $3, $3, $4, $5) RETURNING id",
        )
        .bind(ctx.instance_id)
        .bind(ctx.session_id)
        .bind(kind.as_str())
        .bind(started_at)
        .bind(ends_at)
        .fetch_one(pool)
        .await
        .unwrap();
        EventRecord {
            id,
            kind,
            session_id: Some(ctx.session_id),
            started_at,
            ends_at,
            message_id: None,
            text: None,
            fkk: false,
        }
    }

    #[derive(Debug, sqlx::FromRow)]
    struct Row {
        event_id: Uuid,
        status: String,
        group_name: String,
        premise: Option<String>,
        beats: Option<Value>,
        generation_id: Option<String>,
        llm_attempts: Option<Value>,
        gateway_errors: Option<Value>,
    }

    async fn rows(pool: &PgPool) -> Vec<Row> {
        sqlx::query_as("SELECT * FROM engine.persona_event_scripts")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_script_is_stored(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "w", PLAIN).await;
        let state = state_for(&pool, &mock, CONFIG);
        let ctx = seed(&pool).await;
        let e = event(&pool, &ctx, EventKind::TempWork, an_hour_ago()).await;

        write(&state, &ctx, &e).await;

        let rows = rows(&pool).await;
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.event_id, e.id);
        assert_eq!(
            (row.status.as_str(), row.group_name.as_str()),
            ("ok", "daily")
        );
        assert_eq!(row.premise.as_deref(), Some("甲"));
        assert_eq!(row.beats, Some(json!(["一", "二"])));
        assert_eq!(row.generation_id.as_deref(), Some("gen-w"));
        assert_eq!((&row.llm_attempts, &row.gateway_errors), (&None, &None));

        let sent = requests(&mock).await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["messages"][0]["role"], "system");
        assert_eq!(sent[0]["messages"][0]["content"], "WRITE");
        let user = sent[0]["messages"][1]["content"].as_str().unwrap();
        assert!(user.contains("[事件]"), "{user}");
        assert!(user.contains("临时接到工作"), "{user}");

        let task: String = sqlx::query_scalar(
            "SELECT task FROM engine.llm_generations WHERE generation_id = 'gen-w'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(task, "event_script");
    }

    /// The whole user payload: every section in its order, and the ones with
    /// nothing to say left out.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_payload_has_its_sections_in_order(pool: PgPool) {
        let mock = MockServer::start().await;
        let state = state_for(&pool, &mock, CONFIG);
        let ctx = seed(&pool).await;
        let e = event(&pool, &ctx, EventKind::TempWork, noon()).await;
        // No affinity row, no memory, no limit, nothing under way beside the
        // event.
        assert_eq!(
            payload(&state, &ctx, &e).await,
            "[角色人格] Mia，female\n\n\
             [世界]\n奇幻\n\n\
             [最近对话]\n用户: 在忙吗\nAI: 刚被叫回公司\n\n\
             [事件]\n临时接到工作（时长约 2 小时）\n\n\
             [此刻]\n2026-12-29（周二）12:00，白天"
        );

        seed_limit(&pool, &ctx, "不要叫他宝宝").await;
        assert_eq!(
            payload(&state, &ctx, &e).await,
            "[角色人格] Mia，female\n\n\
             [世界]\n奇幻\n\n\
             [界限]\n- 不要叫他宝宝\n\n\
             [最近对话]\n用户: 在忙吗\nAI: 刚被叫回公司\n\n\
             [事件]\n临时接到工作（时长约 2 小时）\n\n\
             [此刻]\n2026-12-29（周二）12:00，白天"
        );

        sqlx::query(
            "INSERT INTO engine.companion_affinity \
               (session_id, user_id, instance_id, relationship_status) \
             VALUES ($1, $2, $3, 'partner')",
        )
        .bind(ctx.session_id)
        .bind(ctx.user_id)
        .bind(ctx.instance_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.relationship_episodes (instance_id, started_at, ended_at, summary) \
             VALUES ($1, $2, $2, '一起看了海')",
        )
        .bind(ctx.instance_id)
        .bind(at("2026-12-20T12:00:00Z"))
        .execute(&pool)
        .await
        .unwrap();
        // She travels with the user since yesterday, for two more days.
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'trip', 'traveling_together', $3, $4)",
        )
        .bind(ctx.instance_id)
        .bind(ctx.session_id)
        .bind(at("2026-12-28T12:00:00Z"))
        .bind(at("2026-12-31T12:00:00Z"))
        .execute(&pool)
        .await
        .unwrap();
        let full = payload(&state, &ctx, &e).await;
        let heads: Vec<&str> = full
            .lines()
            .filter(|l| l.starts_with('['))
            .map(|l| &l[..=l.find(']').unwrap()])
            .collect();
        assert_eq!(
            heads,
            [
                "[角色人格]",
                "[世界]",
                "[亲密度]",
                "[关系]",
                "[记忆]",
                "[界限]",
                "[最近对话]",
                "[事件]",
                "[此刻]"
            ],
            "{full}"
        );
        assert!(
            full.contains("\n\n[关系] 状态=伙伴；冷战中=否\n\n"),
            "{full}"
        );
        assert!(
            full.contains("\n\n[记忆]\n- 2026-12-20：一起看了海\n\n"),
            "{full}"
        );
        assert!(
            full.contains(&format!(
                "[事件]\n临时接到工作（时长约 2 小时）\n背景：{}（约 2 天后结束）\n\
                 对方和你在一起\n\n",
                crate::prompt::event_label(EventKind::TravelingTogether)
            )),
            "{full}"
        );
    }

    /// `[记忆]` is a reply's recall for the event's label and the user's
    /// newest message; a scope that opens no layer searches nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_memories_are_recalled_under_the_requests_scope(pool: PgPool) {
        let vector = vec![0.1_f32; 512];
        let mock = MockServer::start().await;
        Mock::given(path("/v1/embeddings"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data": [{"embedding": vector.clone()}]})),
            )
            .mount(&mock)
            .await;
        let mut state = state_for(&pool, &mock, CONFIG);
        let embedding = ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            mock.uri()
        ))
        .unwrap();
        state.embed = Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&embedding, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
            })
            .unwrap(),
        );
        let mut ctx = seed(&pool).await;
        AffinityRepo { pool: &pool }
            .load_or_create(ctx.session_id, ctx.user_id, ctx.instance_id)
            .await
            .unwrap();
        // Said before the history window's oldest user message.
        sqlx::query(
            "INSERT INTO engine.companion_memories \
               (session_id, user_id, instance_id, content, embedding, created_at) \
             VALUES ($1, $2, $3, '用户：我讨厌你总是加班到半夜', $4::real[]::vector, $5)",
        )
        .bind(ctx.session_id)
        .bind(ctx.user_id)
        .bind(ctx.instance_id)
        .bind(&vector)
        .bind(at("2026-12-01T12:00:00Z"))
        .execute(&pool)
        .await
        .unwrap();
        let e = event(&pool, &ctx, EventKind::TempWork, noon()).await;

        let text = payload(&state, &ctx, &e).await;
        assert!(
            text.contains("\n\n[记忆]\n- 用户：我讨厌你总是加班到半夜\n\n"),
            "{text}"
        );
        let sent = requests(&mock).await;
        assert_eq!(sent.len(), 1);
        let asked = sent[0].to_string();
        assert!(asked.contains("临时接到工作\\n在忙吗"), "{asked}");

        ctx.memory_scope = MemoryScope::None;
        let text = payload(&state, &ctx, &e).await;
        assert!(!text.contains("[记忆]"), "{text}");
        assert_eq!(requests(&mock).await.len(), 1);
    }

    /// `[界限]` is one line per limit, whatever the request's scope is.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_limits_are_read_in_every_memory_scope(pool: PgPool) {
        let mock = MockServer::start().await;
        let state = state_for(&pool, &mock, CONFIG);
        let mut ctx = seed(&pool).await;
        let e = event(&pool, &ctx, EventKind::TempWork, noon()).await;
        seed_limit(&pool, &ctx, "不要提他的前任").await;
        seed_limit(&pool, &ctx, "不要叫他宝宝").await;
        for scope in [MemoryScope::default(), MemoryScope::None] {
            ctx.memory_scope = scope;
            let text = payload(&state, &ctx, &e).await;
            assert!(
                text.contains("\n\n[界限]\n- 不要叫他宝宝\n- 不要提他的前任\n\n[最近对话]\n"),
                "{scope:?}: {text}"
            );
        }
    }

    /// The three kinds she is in with the user say so themselves; the event is
    /// never its own background.
    #[test]
    fn the_event_says_whether_the_user_is_with_her() {
        let of = |kind| EventRecord {
            id: Uuid::new_v4(),
            kind,
            session_id: None,
            started_at: noon(),
            ends_at: noon() + chrono::Duration::minutes(40),
            message_id: None,
            text: None,
            fkk: false,
        };
        for kind in [
            EventKind::HavingSexTogether,
            EventKind::AsleepTogether,
            EventKind::TravelingTogether,
        ] {
            let e = of(kind);
            assert_eq!(
                event_text(&e, Some(&e)),
                format!(
                    "{}（时长不到 1 小时）\n对方和你在一起",
                    crate::prompt::event_label(kind)
                )
            );
        }
        let text = event_text(&of(EventKind::TempWork), Some(&of(EventKind::BusinessTrip)));
        assert!(!text.contains("对方和你在一起"), "{text}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bad_answer_falls_to_the_next_model(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "w", "不行").await;
        mount(&mock, "w2", PLAIN).await;
        let state = state_for(&pool, &mock, CONFIG);
        let ctx = seed(&pool).await;
        let e = event(&pool, &ctx, EventKind::TempWork, an_hour_ago()).await;

        write(&state, &ctx, &e).await;

        let rows = rows(&pool).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, "ok");
        assert_eq!(rows[0].generation_id.as_deref(), Some("gen-w2"));
        let attempts = rows[0].llm_attempts.as_ref().unwrap().as_array().unwrap();
        assert_eq!(attempts.len(), 1, "{attempts:?}");
        assert_eq!(attempts[0]["model"], "w");
        assert_eq!(attempts[0]["task"], "event_script");
        assert_eq!(rows[0].gateway_errors, None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_exhausted_chain_leaves_an_exhausted_row(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "w", "不行").await;
        mount(&mock, "w2", "不行").await;
        let state = state_for(&pool, &mock, CONFIG);
        let ctx = seed(&pool).await;
        let e = event(&pool, &ctx, EventKind::TempWork, an_hour_ago()).await;

        write(&state, &ctx, &e).await;

        let rows = rows(&pool).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, "exhausted");
        assert_eq!((&rows[0].premise, &rows[0].beats), (&None, &None));
        assert_eq!(requests(&mock).await.len(), 2);
    }

    /// `timeout_secs` is one budget over the chain: a model that eats it
    /// leaves nothing for its fallback.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_budget_covers_the_fallbacks(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(path("/api/v1/chat/completions"))
            .and(body_string_contains("\"model\":\"w\""))
            .respond_with(answers("w", PLAIN).set_delay(std::time::Duration::from_secs(5)))
            .mount(&mock)
            .await;
        mount(&mock, "w2", PLAIN).await;
        let state = state_for(
            &pool,
            &mock,
            &CONFIG.replacen(
                "[tasks.event_script]\n",
                "[tasks.event_script]\ntimeout_secs = 1\n",
                1,
            ),
        );
        let ctx = seed(&pool).await;
        let e = event(&pool, &ctx, EventKind::TempWork, an_hour_ago()).await;

        write(&state, &ctx, &e).await;

        let rows = rows(&pool).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, "exhausted");
        let errors = rows[0].gateway_errors.as_ref().unwrap();
        assert_eq!(errors.as_array().unwrap().len(), 1, "{errors}");
        assert_eq!(errors[0]["kind"], "total_timeout");
        assert!(requests(&mock).await.iter().all(|r| r["model"] == "w"));
    }

    /// Run the writer on `kind` and expect no request and no row.
    async fn expect_nothing(pool: &PgPool, kind: EventKind, erased: bool) {
        let mock = MockServer::start().await;
        mount(&mock, "w", PLAIN).await;
        let state = state_for(pool, &mock, CONFIG);
        let ctx = seed(pool).await;
        let e = event(pool, &ctx, kind, an_hour_ago()).await;
        if erased {
            sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, $2)")
                .bind(ctx.user_id)
                .bind(noon())
                .execute(pool)
                .await
                .unwrap();
        }
        write(&state, &ctx, &e).await;
        assert!(requests(&mock).await.is_empty());
        assert!(rows(pool).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_call_for_a_kind_in_no_group(pool: PgPool) {
        expect_nothing(&pool, EventKind::Reading, false).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_call_for_an_event_that_is_offline_for_her(pool: PgPool) {
        expect_nothing(&pool, EventKind::OutShopping, false).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_call_for_an_event_that_has_ended(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "w", PLAIN).await;
        let state = state_for(&pool, &mock, CONFIG);
        let ctx = seed(&pool).await;
        let three_hours_ago = Utc::now() - chrono::Duration::hours(3);
        let e = event(&pool, &ctx, EventKind::TempWork, three_hours_ago).await;

        write(&state, &ctx, &e).await;

        assert!(requests(&mock).await.is_empty());
        assert!(rows(&pool).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_call_for_an_event_about_to_end(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "w", PLAIN).await;
        let state = state_for(&pool, &mock, CONFIG);
        let ctx = seed(&pool).await;
        let ends_in_30_seconds =
            Utc::now() - chrono::Duration::hours(2) + chrono::Duration::seconds(30);
        let e = event(&pool, &ctx, EventKind::TempWork, ends_in_30_seconds).await;

        write(&state, &ctx, &e).await;

        assert!(requests(&mock).await.is_empty());
        assert!(rows(&pool).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_call_for_an_erased_user(pool: PgPool) {
        expect_nothing(&pool, EventKind::TempWork, true).await;
    }

    /// The archive commits after the model was asked and before it answers.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_writer_whose_session_was_archived_mid_call_writes_no_row(pool: PgPool) {
        let mock = MockServer::start().await;
        let asked = Arc::new(tokio::sync::Notify::new());
        let (archived, wait_for_archive) = std::sync::mpsc::channel::<()>();
        let wait_for_archive = std::sync::Mutex::new(wait_for_archive);
        // The mock server answers on a thread of its own, so its wait holds
        // back nothing else.
        let model = {
            let asked = asked.clone();
            move |_: &wiremock::Request| {
                asked.notify_one();
                let _ = wait_for_archive.lock().unwrap().recv();
                answers("w", PLAIN)
            }
        };
        Mock::given(path("/api/v1/chat/completions"))
            .respond_with(model)
            .mount(&mock)
            .await;
        let state = state_for(&pool, &mock, CONFIG);
        let ctx = seed(&pool).await;
        let e = event(&pool, &ctx, EventKind::TempWork, an_hour_ago()).await;

        let archive = async {
            tokio::time::timeout(std::time::Duration::from_secs(10), asked.notified())
                .await
                .expect("the model is asked");
            eros_engine_store::session_archive::SessionArchiveRepo { pool: &pool }
                .archive_relationship(ctx.user_id, ctx.instance_id)
                .await
                .unwrap();
            archived.send(()).unwrap();
        };
        tokio::join!(write(&state, &ctx, &e), archive);

        assert_eq!(requests(&mock).await.len(), 1);
        assert!(rows(&pool).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_spawns_only_for_a_listed_kind(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "w", PLAIN).await;
        let state = state_for(&pool, &mock, CONFIG);
        let ctx = seed(&pool).await;
        let reading = event(&pool, &ctx, EventKind::Reading, an_hour_ago()).await;
        assert!(start(&state, ctx.clone(), reading).is_none());
        let work = event(&pool, &ctx, EventKind::TempWork, an_hour_ago()).await;
        start(&state, ctx, work.clone()).unwrap().await.unwrap();
        let rows = rows(&pool).await;
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].event_id, rows[0].status.as_str()), (work.id, "ok"));
    }

    // ── The next beat ────────────────────────────────────────────────────

    #[test]
    fn the_foregrounds_next_beat_comes_before_the_backgrounds() {
        let record = |kind| EventRecord {
            id: Uuid::new_v4(),
            kind,
            session_id: None,
            started_at: noon(),
            ends_at: noon() + chrono::Duration::hours(2),
            message_id: None,
            text: None,
            fkk: false,
        };
        let read = |event: &EventRecord, beats: &[&str], spoken| ScriptRead {
            event_id: event.id,
            premise: "甲".into(),
            beats: beats.iter().map(|b| b.to_string()).collect(),
            spoken,
        };
        let work = record(EventKind::TempWork);
        let trip = record(EventKind::ShortTrip);
        let dinner = record(EventKind::EatingTogether);
        let c = CurrentEvents {
            foreground: Some(work.clone()),
            background: Some(trip.clone()),
            together: Some(dinner.clone()),
            ..CurrentEvents::none(noon())
        };
        let of_trip = read(&trip, &["甲一", "甲二"], 0);
        let of_dinner = read(&dinner, &["丙一"], 0);

        let half_told = read(&work, &["乙一", "乙二", "乙三"], 1);
        assert_eq!(
            next_beat(&c, &[of_dinner.clone(), of_trip.clone(), half_told]),
            Some((work.id, 1, "乙二".into()))
        );
        let told = read(&work, &["乙一", "乙二", "乙三"], 3);
        assert_eq!(
            next_beat(&c, &[of_trip, told]),
            Some((trip.id, 0, "甲一".into()))
        );
        assert_eq!(next_beat(&c, &[]), None);
        assert_eq!(next_beat(&c, &[of_dinner]), None);
    }
}
