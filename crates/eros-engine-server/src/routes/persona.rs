// SPDX-License-Identifier: AGPL-3.0-only
//! POST /persona/{instance_id}/image/compose — persona-scoped standalone
//! image-prompt composition. Not a chat turn: nothing is persisted, no
//! affinity runs, no memory is written. Doubles as the composer test surface
//! (raw output, model, generation_id are all exposed).
//!
//! Spec: docs/superpowers/specs/2026-08-03-image-force-and-compose-endpoint-design.md

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_llm::model_config::StyleKey;
use eros_engine_store::image_events::ImageComposeEventInsert;

use crate::auth::middleware::AuthUser;
use crate::error::{AppError, StreamPreError};
use crate::pipeline::handlers::compose_image_prompt;
use crate::pipeline::stream::{
    compose_inputs_json, compose_user_payload, error_frame_fields_from_last,
    operation_failure_pointer, parse_compose_reply, record_compose_event, render_compose_payload,
    run_image_prompt_compose, split_failures, stream_error_code_for, StreamErrorCode,
};
use crate::routes::companion_stream::aspect_ratio_supported;
use crate::state::{AppState, StreamSlotGuard};

/// Same cap as the chat/voice `content`.
const MAX_CONTENT_CHARS: usize = 4096;
/// Roomy enough to paste a real transcript slice (the chat path feeds the
/// composer 8 rows) without becoming an unbounded prompt-injection surface.
const MAX_SCENE_CHARS: usize = 8192;
const CONCURRENT_STREAMS_PER_USER: u32 = 3;
const SSE_KEEPALIVE_SECS: u64 = 15;

fn default_true() -> bool {
    true
}

/// Wire frames for the compose SSE mode. Names deliberately reuse the chat
/// stream's `delta` / `done` / `error` vocabulary (spec 2026-08-03 §3.4);
/// there is no `meta` frame — `model` rides the terminal frame. `Done` minus
/// the `type` discriminator is byte-identical to the `stream: false` body.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ComposeFrame {
    /// The composer's raw output as it arrives, verbatim and unparsed — this
    /// is what makes the endpoint usable for diagnosing a `filter_prompt`
    /// whose model emits malformed JSON.
    Delta { content: String },
    Done {
        composed_prompt: String,
        subject: String,
        caption: Option<String>,
        model: String,
        generation_id: Option<String>,
    },
    Error {
        code: StreamErrorCode,
        retryable: bool,
        message: String,
        user_message: String,
    },
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct ComposeRequest {
    /// Lands in the `[对方最新消息]` slot. Required, non-empty after trim.
    pub content: String,
    /// Lands in the `[最近场景]` slot. Omitted or blank ⇒ `（无）`. A composer
    /// *input*, not the prompt: the engine never copies it into
    /// `composed_prompt` — only the composer's own output is assembled. That
    /// is a routing property, not sanitization: the composer is a language
    /// model reading caller-supplied text, so it can be steered by this slot
    /// and can echo it back through the deltas and `subject`. Treat the output
    /// as model-generated, not as trusted.
    #[serde(default)]
    pub scene: Option<String>,
    /// Same three presets as the chat path; default `realistic`.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub style: Option<StyleKey>,
    /// Same allow-list as the chat path.
    #[serde(default)]
    pub aspect_ratio: Option<String>,
    /// Same `filter_prompt` variant selection as the chat path, including the
    /// unknown-key-falls-back-to-built-in rule.
    #[serde(default)]
    pub prompt_variant: Option<String>,
    /// Default `true` (spec 2026-08-03 §1).
    #[serde(default = "default_true")]
    pub stream: bool,
    /// Sealed eros-character v1 card (docs/byoc.md). Required on a BYOC
    /// instance; refused on any other. Accepted on this route, with the
    /// deployment's `X-Byoc-Caller-Secret` header.
    #[serde(default)]
    pub character: Option<String>,
}

/// The five fields both modes return (`stream: true` carries them on the
/// terminal `done` frame, byte-identical minus the `type` discriminator).
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ComposeResponse {
    /// Style preset + persona appearance + subject — the string to hand an
    /// image vendor.
    pub composed_prompt: String,
    /// The composer's own prompt field, before assembly. A successful-but-
    /// non-JSON composer reply becomes this whole field (spec §3.5).
    pub subject: String,
    /// The composer's short caption; `null` when it produced none.
    pub caption: Option<String>,
    /// The model that actually answered.
    pub model: String,
    /// For reconciling against provider logs.
    pub generation_id: Option<String>,
}

pub(crate) fn pre(
    status: StatusCode,
    code: &'static str,
    message: &str,
    user_message: &str,
) -> AppError {
    AppError::StreamPre(StreamPreError {
        status,
        code,
        message: message.into(),
        user_message: user_message.into(),
        original_user_message_id: None,
    })
}

fn validate(req: &ComposeRequest) -> Result<(), AppError> {
    if req.content.trim().is_empty() {
        return Err(pre(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "content must not be blank",
            "请输入内容",
        ));
    }
    if req.content.chars().count() > MAX_CONTENT_CHARS {
        return Err(pre(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "content exceeds 4096 chars",
            "内容过长，请缩短后重试",
        ));
    }
    if let Some(scene) = req.scene.as_deref() {
        if scene.chars().count() > MAX_SCENE_CHARS {
            return Err(pre(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable",
                "scene exceeds 8192 chars",
                "场景过长，请缩短后重试",
            ));
        }
    }
    if let Some(ar) = req.aspect_ratio.as_deref() {
        if !aspect_ratio_supported(ar) {
            return Err(pre(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable",
                "unsupported aspect_ratio",
                "不支持的画幅比例",
            ));
        }
    }
    Ok(())
}

/// The error a composer chain that never produced a prompt returns. Both modes
/// reach it the same way — no candidate ever yielded a usable subject — and
/// both hand it the same evidence, so they share one construction.
///
/// The LAST typed failure wins: `AppError::Upstream` forwards its status
/// verbatim, so a chain killed by a `529` answers `529` instead of a synthesised
/// `502`. A chain that only ever hit CONTENT verdicts (`empty`, `empty_prompt`)
/// has no typed failure at all — those calls succeeded and were billed — so it
/// falls back to the chain-scoped `ChainExhausted`, with the coarse tag folded
/// into the message.
pub(crate) fn compose_chain_exhausted(
    failures: &[eros_engine_llm::failure::AttemptFailure],
    last_failure: Option<&str>,
    task: &'static str,
) -> AppError {
    let f = failures.last().cloned().unwrap_or_else(|| {
        eros_engine_llm::failure::AttemptFailure::Gateway(eros_engine_llm::failure::GatewayError {
            task: task.into(),
            model: None,
            kind: eros_engine_llm::failure::GatewayKind::ChainExhausted,
            message: format!(
                "image composer chain exhausted: {}",
                last_failure.unwrap_or("no attempts")
            ),
        })
    });
    AppError::Upstream(Box::new(f))
}

#[utoipa::path(
    post,
    path = "/persona/{instance_id}/image/compose",
    tag = "persona",
    params(
        ("instance_id" = Uuid, Path, description = "Persona instance id (must belong to the JWT user)"),
        ("X-Byoc-Caller-Secret" = Option<String>, Header,
            description = "The deployment's BYOC_CALLER_SECRET; required when the body carries `character`"),
    ),
    request_body = ComposeRequest,
    responses(
        (status = 200, description = "With `stream: false`, one JSON body (ComposeResponse). \
            With `stream: true` (the default), `text/event-stream`: `delta` frames carrying the \
            composer's raw output verbatim, then one terminal `done` frame whose payload minus \
            the `type` discriminator is byte-identical to the `stream: false` body — or a single \
            in-band `error` frame after streaming has begun.", body = ComposeResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 400, body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 403, body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 404, description = "instance not found"),
        (status = 422, body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 429, body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 501, body = crate::routes::companion_stream::StreamPreErrorBody),
        // The composer chain's own failures answer with the PROVIDER's status, verbatim,
        // so they are not confined to one class: a 429 is as reachable as a 529. Two
        // range entries rather than a single `502`, because neither range alone is
        // true. The explicit 4xx entries above stay authoritative for the statuses they
        // name (403/422/429 pre-stream errors) — a specific key outranks a range.
        (status = "4XX", description = "Composer chain exhausted before any output, where the \
            provider itself answered with a 4xx — the status is returned **verbatim**. \
            `429 Too Many Requests` (provider rate limit) is the one a caller will actually \
            see; note that this endpoint also returns 429 for its own per-user in-flight cap, \
            and the two are told apart by the body (`\"error\": \"upstream\"` vs the \
            `code`/`message`/`user_message` pre-stream shape). Body and semantics: see the 5XX \
            entry."),
        (status = "5XX", description = "Composer chain exhausted before any output. **Not \
            always 502**: the provider's own status passes through verbatim — 502, 503 and 529 \
            are the ones seen in practice, and an unrecognised code is forwarded unmodified \
            rather than remapped. A failure with no upstream status of its own maps by kind: a \
            gateway timeout to 504, everything else to 502. Body: \
            `{\"error\": \"upstream\", \"message\": \"upstream failure: code=529: Overloaded\", \
            \"upstream_status\": 529, \"provider_code\": \"529\", \"error_type\": \"overloaded\", \
            \"retryable\": true}`; the gateway arm carries `gateway_kind` (`open_timeout` | \
            `total_timeout` | `idle_timeout` | `transport` | `decode` | `config` | \
            `chain_exhausted`) in place of the three upstream keys. `retryable` is always \
            present. `Retry-After` is forwarded verbatim when the provider sent one. Branch on \
            the `error` key, not on the status. No portrait fallback: this endpoint has no chat \
            turn to protect."),
    ),
    security(("bearer" = []))
)]
pub async fn compose_image(
    State(state): State<AppState>,
    Path(instance_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    headers: HeaderMap,
    Json(req): Json<ComposeRequest>,
) -> Result<axum::response::Response, AppError> {
    // A card is accepted only from the deployment's own server, checked
    // before anything else (spec 2026-10-16-byoc §4).
    if req.character.is_some() {
        crate::byoc::admit(&state.config.keys(crate::state::Gate::Byoc), &headers)?;
    }
    validate(&req)?;

    let loaded = crate::byoc::load_instance(&state, instance_id)
        .await?
        .ok_or_else(|| AppError::NotFound("instance not found".into()))?;
    if loaded.owner_uid() != user_id {
        return Err(pre(
            StatusCode::FORBIDDEN,
            "instance_forbidden",
            "instance not owned by JWT user",
            "无权访问该角色",
        ));
    }
    // Ownership first: the card of an instance the caller does not own is
    // never opened (spec 2026-10-16-byoc §6.2).
    let persona = loaded.into_persona(req.character.as_deref())?;

    // Opt-in: no [tasks.chat_image_prompt_compose] ⇒ 501 (mirrors the voice
    // endpoint's absent [tasks.chat_voice]). `has_task`, NOT the resolver —
    // resolving advances the round-robin model cursor as a side effect, and a
    // refused request must not skew it.
    if !state.model_config.has_task("chat_image_prompt_compose") {
        return Err(pre(
            StatusCode::NOT_IMPLEMENTED,
            "compose_disabled",
            "[tasks.chat_image_prompt_compose] is not configured on this deployment",
            "该服务未启用图片提示词合成",
        ));
    }

    // Shared with chat/voice: the composer is an LLM entry point any
    // authenticated user can trigger, bounded by the same per-user pool.
    let _guard = state
        .stream_slots
        .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
        .ok_or_else(|| {
            pre(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "per-user stream cap reached",
                "请求过多，请稍后再试",
            )
        })?;

    let resolved = state
        .model_config
        .resolve_image_prompt_compose(req.prompt_variant.as_deref())
        .expect("has_task checked above");
    let content = req.content.trim().to_string();
    // Blank ⇒ "" here; run_image_prompt_compose renders the empty slot as （无）.
    let scene = req
        .scene
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let style_key = req.style.unwrap_or_default();
    // Same serde-derived slot string as build_delegated_image_prompt.
    let style_str = serde_json::to_value(style_key)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "realistic".to_string());

    if req.stream {
        return compose_stream(
            state,
            persona,
            resolved,
            style_key,
            &style_str,
            &scene,
            &content,
            req.aspect_ratio.as_deref(),
            _guard,
            user_id,
            instance_id,
        )
        .await;
    }

    // Walks [model] + fallback; usage is logged inside (§3.7). `None` after
    // the whole chain ⇒ 502 — no portrait fallback on this endpoint (§3.6).
    let run = run_image_prompt_compose(
        &state,
        None,
        &resolved,
        &render_compose_payload(
            &persona,
            None,
            &scene,
            &content,
            req.aspect_ratio.as_deref(),
            &style_str,
            None,
        ),
        "chat_image_prompt_compose",
    )
    .await;

    // Audit snapshot of the composer slots — same shape whichever arm
    // below fires.
    let inputs = compose_inputs_json(
        &persona,
        None,
        &scene,
        &content,
        &style_str,
        req.aspect_ratio.as_deref(),
        None,
    );

    let (compose_attempts, compose_gateways) = split_failures(&run.failures);

    let Some(outcome) = run.outcome else {
        // An HTTP error here, unlike the chat path's portrait fallback (spec
        // 2026-08-03 §3.6) — nothing was assembled, so composed_prompt stays
        // NULL. The only place in the design where that's true. The status is
        // the provider's own, verbatim (`compose_chain_exhausted` below), not a
        // synthesised 502. `model` / `generation_id` / `usage` still record the
        // last attempted model's response on a CONTENT-level failure (`empty` /
        // `empty_prompt`) — that call answered and was billed even though its
        // result was unusable. They stay NULL on a provider status, transport
        // break or timeout (`upstream_error` / `gateway_error`), where nothing
        // ever answered.
        record_compose_event(
            &state.pool,
            ImageComposeEventInsert {
                llm_attempts: compose_attempts,
                gateway_errors: compose_gateways,
                source: "compose_endpoint",
                user_id,
                instance_id: Some(instance_id),
                session_id: None,
                status: "exhausted",
                inputs,
                subject: None,
                caption: None,
                composed_prompt: None,
                variant: resolved.variant_key.as_deref(),
                generation_id: run.last_generation_id.as_deref(),
                attempts: run.attempts,
                last_failure: run.last_failure,
            },
        )
        .await;
        return Err(compose_chain_exhausted(
            &run.failures,
            run.last_failure,
            "chat_image_prompt_compose",
        ));
    };

    let composed_prompt = compose_image_prompt(Some(style_key), &persona, &outcome.prompt);
    record_compose_event(
        &state.pool,
        ImageComposeEventInsert {
            llm_attempts: compose_attempts,
            gateway_errors: compose_gateways,
            source: "compose_endpoint",
            user_id,
            instance_id: Some(instance_id),
            session_id: None,
            status: "ok",
            inputs,
            subject: Some(outcome.prompt.as_str()),
            caption: outcome.caption.as_deref(),
            composed_prompt: Some(composed_prompt.as_str()),
            variant: outcome.variant.as_deref(),
            generation_id: outcome.generation_id.as_deref(),
            attempts: run.attempts,
            last_failure: None,
        },
    )
    .await;

    Ok(Json(ComposeResponse {
        composed_prompt,
        subject: outcome.prompt,
        caption: outcome.caption,
        model: outcome.model,
        generation_id: outcome.generation_id,
    })
    .into_response())
}

/// A composer candidate that has proven itself by emitting its first content
/// chunk. Carries that chunk (already consumed from `stream`, so it must be
/// re-emitted) plus whatever audit fields the leading chunks latched.
struct Opened {
    /// The model id this attempt was sent as — the `done` frame's fallback
    /// when the provider never echoes a served model.
    attempted_model: String,
    first: String,
    served_model: Option<String>,
    generation_id: Option<String>,
    usage: Option<eros_engine_llm::openrouter::UsageBlock>,
    /// When this candidate's request was sent, and how long its first content
    /// chunk took.
    started: std::time::Instant,
    first_token_ms: Option<u64>,
    stream: eros_engine_llm::openrouter::DeltaStream,
    /// This candidate's remaining budget, shared by the open, the peek, and
    /// the rest of the consumption.
    deadline: tokio::time::Instant,
}

/// Stream mode. The composer chain (`[model] + fallback`) is walked BEFORE the
/// SSE response is constructed, and a candidate only counts as opened once it
/// has produced its first content chunk — so a fully-failed chain is a real
/// HTTP 502 and only a death after that first chunk becomes the in-band
/// `error` frame (spec §3.6). Mirrors `run_image_prompt_compose`'s request
/// shape so both modes hit the composer identically.
#[allow(clippy::too_many_arguments)]
async fn compose_stream(
    state: AppState,
    persona: eros_engine_core::persona::CompanionPersona,
    resolved: eros_engine_llm::model_config::ResolvedImagePromptCompose,
    style_key: StyleKey,
    style_str: &str,
    scene: &str,
    content: &str,
    aspect_ratio: Option<&str>,
    guard: StreamSlotGuard,
    user_id: Uuid,
    instance_id: Uuid,
) -> Result<axum::response::Response, AppError> {
    use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
    let appearance = crate::prompt::meta_str(&persona, "appearance")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("（无）");
    let scene_slot = if scene.is_empty() { "（无）" } else { scene };
    let ar = aspect_ratio.unwrap_or("（未指定）");
    let user_payload = compose_user_payload(
        appearance,
        "（无）",
        scene_slot,
        content,
        style_str,
        ar,
        "（无）",
    );
    // Audit snapshot of the composer slots, captured before `persona` is
    // moved into the stream generator below; `variant_key` is likewise cloned
    // out now so the generator doesn't need to borrow `resolved`.
    let inputs = compose_inputs_json(
        &persona,
        None,
        scene,
        content,
        style_str,
        aspect_ratio,
        None,
    );
    let variant_key = resolved.variant_key.clone();
    // The model on the wire comes from the per-candidate `execute_stream_as`
    // argument, not this field.
    let req = ChatRequest {
        model: resolved.model.clone(),
        fallback_model: vec![],
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.compose_prompt.clone(),
            },
            ChatMessage {
                role: "user".into(),
                content: user_payload,
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        task: Some("chat_image_prompt_compose".into()),
        ..Default::default()
    };

    let chain: Vec<String> = std::iter::once(resolved.model.clone())
        .chain(resolved.fallback_model.iter().cloned())
        .collect();
    // A candidate counts as opened only once it has produced its FIRST content
    // chunk. Merely getting a 200 back is not enough: a provider that accepts
    // the call and then errors or EOFs without a token has produced nothing
    // usable, and the non-stream mode would advance the chain on exactly that
    // (its "empty reply; next" arm). Peeking here keeps the two modes'
    // fallback behaviour identical and keeps a fully-failed chain a real
    // pre-stream 502 rather than a 200 carrying an error frame.
    let mut opened: Option<Opened> = None;
    // Models actually called before either a candidate opens or the chain is
    // exhausted — the audit row's `attempts`, mirroring the counter
    // `run_image_prompt_compose` keeps for the non-stream chain walk.
    let mut attempts: i16 = 0;
    // Last-attempt identity, overwritten on every iteration so only the FINAL
    // candidate's evidence can reach the audit row if the whole chain never
    // opens. Mirrors `run_image_prompt_compose`'s `last_model` /
    // `last_generation_id` / `last_usage` (Fix 1's rule applies here too):
    // cleared whenever nothing came back from THIS attempt (open failed, open
    // timed out, died with no captured evidence, or timed out before a first
    // token) so a stale earlier attempt's billing identity can never be
    // attributed to a later transport failure; retained only when the evidence
    // shows the provider actually answered — the stream completed with no
    // content (`empty`), or it broke after already emitting
    // model/generation_id/usage. That "did the provider answer?" distinction
    // now lives ENTIRELY in these three columns; `last_failure` no longer
    // doubles as a second, coarser copy of it.
    let mut last_model: Option<String> = None;
    let mut last_generation_id: Option<String> = None;
    let mut last_usage: Option<eros_engine_llm::openrouter::UsageBlock> = None;
    // `stream_open_failed` / `stream_died_midway` are retired: one label each
    // covering a provider status AND a local timeout, exactly the class spec §7
    // retires. Both become the pointer value derived from the classified
    // failure, so `chat_images_events.last_failure` reads the same whichever
    // endpoint wrote the row. `empty` / `empty_prompt` stay — those are
    // completions, not breaks.
    let mut last_failure: &'static str = "gateway_error";
    // The pre-open walk's typed failures, mirroring `run_image_prompt_compose`'s
    // own accumulator: they fill the audit row's two columns, decide the status
    // a fully-failed chain returns, and now decide `last_failure` too. `empty`
    // pushes nothing — the stream completed, so the call succeeded and was
    // billed; every other arm carries a real failure, classified from what
    // actually broke rather than from which arm it landed in.
    let mut chain_failures: Vec<eros_engine_llm::failure::AttemptFailure> = Vec::new();
    let mut attempt_started = std::time::Instant::now();
    for model_id in chain {
        // The PREVIOUS candidate answered, was billed, and its evidence is
        // about to be overwritten by this iteration — every failure arm below
        // assigns `last_generation_id`, so nothing else preserves it. Record it
        // first: no child row will ever point at it, but this table is the only
        // trace of that spend (design spec §4.5). One drain here dominates all
        // four assignment sites because the per-candidate evidence is a `let`
        // inside the loop; only the chain-level carry survives an iteration.
        // No-op on the first pass.
        if let Some(id) = last_generation_id.take() {
            let abandoned_usage = last_usage
                .as_ref()
                .and_then(|u| serde_json::to_value(u).ok());
            let _ = crate::pipeline::record_generation(
                &state.pool,
                crate::pipeline::GenerationRecord {
                    task: "chat_image_prompt_compose",
                    session_id: None,
                    generation_id: Some(&id),
                    model: last_model.as_deref(),
                    served_model: last_model.as_deref(),
                    usage: abandoned_usage.as_ref(),
                    first_token_ms: None,
                    duration_ms: Some(crate::pipeline::elapsed_ms(attempt_started)),
                },
            )
            .await;
        }
        attempts += 1;
        // One budget per candidate, covering both the open and the whole
        // consumption — the composer writes a short JSON reply, so the
        // non-stream mode's per-call deadline is the right total here.
        let limit = state.model_config.deadline("chat_image_prompt_compose");
        let deadline = tokio::time::Instant::now() + limit;
        attempt_started = std::time::Instant::now();
        let mut stream = match tokio::time::timeout_at(
            deadline,
            state.openrouter.execute_stream_as(&req, &model_id),
        )
        .await
        {
            Ok(Ok(ds)) => ds,
            Ok(Err(e)) => {
                tracing::warn!(model = %model_id, error = %e, "compose endpoint: stream open failed; next");
                chain_failures.push(eros_engine_llm::failure::AttemptFailure::from_llm_error(
                    "chat_image_prompt_compose",
                    &model_id,
                    &e,
                ));
                last_failure = operation_failure_pointer(&chain_failures);
                // Nothing came back at all: clear (Fix 1's rule).
                last_model = None;
                last_generation_id = None;
                last_usage = None;
                continue;
            }
            Err(_) => {
                tracing::warn!(model = %model_id, "compose endpoint: stream open timeout; next");
                chain_failures.push(eros_engine_llm::failure::AttemptFailure::Gateway(
                    eros_engine_llm::failure::GatewayError {
                        task: "chat_image_prompt_compose".into(),
                        model: Some(model_id.clone()),
                        kind: eros_engine_llm::failure::GatewayKind::OpenTimeout,
                        message: format!("compose stream open timeout after {}s", limit.as_secs()),
                    },
                ));
                last_failure = operation_failure_pointer(&chain_failures);
                last_model = None;
                last_generation_id = None;
                last_usage = None;
                continue;
            }
        };
        let mut first: Option<String> = None;
        let mut first_token_ms: Option<u64> = None;
        let mut served_model: Option<String> = None;
        let mut generation_id: Option<String> = None;
        let mut usage: Option<eros_engine_llm::openrouter::UsageBlock> = None;
        while first.is_none() {
            match tokio::time::timeout_at(deadline, futures_util::StreamExt::next(&mut stream))
                .await
            {
                Ok(Some(Ok(chunk))) => {
                    if let Some(m) = chunk.model {
                        served_model = Some(m);
                    }
                    if let Some(g) = chunk.generation_id {
                        generation_id = Some(g);
                    }
                    if let Some(u) = chunk.usage {
                        usage = Some(u);
                    }
                    if let Some(c) = chunk.content {
                        if !c.is_empty() {
                            first_token_ms = Some(crate::pipeline::elapsed_ms(attempt_started));
                            first = Some(c);
                        }
                    }
                }
                Ok(Some(Err(e))) => {
                    tracing::warn!(model = %model_id, error = %e, "compose endpoint: stream died before first token; next");
                    chain_failures.push(eros_engine_llm::failure::AttemptFailure::from_llm_error(
                        "chat_image_prompt_compose",
                        &model_id,
                        &e,
                    ));
                    // A break is a break whether or not a metadata chunk landed
                    // first, so the marker is the same pointer value either way.
                    // What DID land is recorded where it belongs: if this attempt
                    // already captured model/generation_id/usage, the provider
                    // answered and may have been billed, so that evidence is
                    // retained; with no evidence there is nothing to attribute
                    // and the three columns stay NULL (Fix 1's rule).
                    last_failure = operation_failure_pointer(&chain_failures);
                    if served_model.is_some() || generation_id.is_some() || usage.is_some() {
                        last_model = served_model.clone().or_else(|| Some(model_id.clone()));
                        last_generation_id = generation_id.clone();
                        last_usage = usage.clone();
                    } else {
                        last_model = None;
                        last_generation_id = None;
                        last_usage = None;
                    }
                    break;
                }
                Ok(None) => {
                    tracing::warn!(model = %model_id, "compose endpoint: stream ended with no content; next");
                    // The stream completed normally with no content token —
                    // the provider answered (and may have been billed); this
                    // is the SSE equivalent of the non-stream mode's `empty`
                    // arm, not a transport failure. Retain whatever metadata
                    // this attempt captured.
                    last_failure = "empty";
                    last_model = served_model.clone().or_else(|| Some(model_id.clone()));
                    last_generation_id = generation_id.clone();
                    last_usage = usage.clone();
                    break;
                }
                Err(_) => {
                    tracing::warn!(model = %model_id, "compose endpoint: timeout before first token; next");
                    // The candidate's whole budget covers the open AND the
                    // wait for a first token, so an expiry here is TotalTimeout.
                    chain_failures.push(eros_engine_llm::failure::AttemptFailure::Gateway(
                        eros_engine_llm::failure::GatewayError {
                            task: "chat_image_prompt_compose".into(),
                            model: Some(model_id.clone()),
                            kind: eros_engine_llm::failure::GatewayKind::TotalTimeout,
                            message: format!("compose stream timeout after {}s", limit.as_secs()),
                        },
                    ));
                    // No completed response ⇒ transport failure, clear.
                    last_failure = operation_failure_pointer(&chain_failures);
                    last_model = None;
                    last_generation_id = None;
                    last_usage = None;
                    break;
                }
            }
        }
        if let Some(first) = first {
            opened = Some(Opened {
                attempted_model: model_id,
                first,
                started: attempt_started,
                first_token_ms,
                served_model,
                generation_id,
                usage,
                stream,
                deadline,
            });
            break;
        }
    }
    let Some(Opened {
        attempted_model,
        first,
        started,
        first_token_ms,
        mut served_model,
        mut generation_id,
        mut usage,
        stream: mut delta_stream,
        deadline,
    }) = opened
    else {
        // No candidate ever produced a first token — nothing was assembled,
        // so composed_prompt stays NULL, same as the non-stream exhausted
        // arm. `model` / `generation_id` / `usage` come from the LAST
        // attempt's hoisted evidence, not a hardcoded NULL: a candidate that
        // streamed metadata and then ended with no content (`empty`), or broke
        // after already emitting some of that metadata, did get a response from
        // the provider even though it never opened — see the per-arm decisions
        // above.
        let (exhausted_attempts, exhausted_gateways) = split_failures(&chain_failures);
        // A candidate that streamed metadata and then ended with no content did
        // get a response from the provider even though it never opened — that
        // response was billed, so it gets an audit row. No session: standalone
        // compose endpoint, same rationale as the streamed-through-open site.
        let usage_json = last_usage
            .as_ref()
            .and_then(|u| serde_json::to_value(u).ok());
        let last_generation_id = crate::pipeline::record_generation(
            &state.pool,
            crate::pipeline::GenerationRecord {
                task: "chat_image_prompt_compose",
                session_id: None,
                generation_id: last_generation_id.as_deref(),
                model: last_model.as_deref(),
                served_model: last_model.as_deref(),
                usage: usage_json.as_ref(),
                first_token_ms: None,
                duration_ms: Some(crate::pipeline::elapsed_ms(attempt_started)),
            },
        )
        .await;
        record_compose_event(
            &state.pool,
            ImageComposeEventInsert {
                llm_attempts: exhausted_attempts,
                gateway_errors: exhausted_gateways,
                source: "compose_endpoint_stream",
                user_id,
                instance_id: Some(instance_id),
                session_id: None,
                status: "exhausted",
                inputs,
                subject: None,
                caption: None,
                composed_prompt: None,
                variant: variant_key.as_deref(),
                generation_id: last_generation_id.as_deref(),
                attempts,
                last_failure: Some(last_failure),
            },
        )
        .await;
        return Err(compose_chain_exhausted(
            &chain_failures,
            Some(last_failure),
            "chat_image_prompt_compose",
        ));
    };

    let frames = async_stream::stream! {
        let _guard = guard;
        let mut acc = first.clone();
        // The peeked chunk is real output — emit it before resuming the stream.
        yield ComposeFrame::Delta { content: first };
        // `failure` is Some once this attempt can no longer produce a `done`.
        // There is no chain left to walk mid-stream, so it becomes an in-band
        // error frame instead of a status code. `failure_kind` carries the
        // same fact as a typed `AttemptFailure` alongside it, purely so the
        // wire error's `code` / `retryable` can be derived rather than
        // hardcoded — `message` keeps its own hand-written text.
        let mut failure: Option<String> = None;
        let mut failure_kind: Option<eros_engine_llm::failure::AttemptFailure> = None;
        loop {
            match tokio::time::timeout_at(deadline, futures_util::StreamExt::next(&mut delta_stream)).await {
                Ok(Some(Ok(chunk))) => {
                    if let Some(m) = chunk.model {
                        served_model = Some(m);
                    }
                    if let Some(g) = chunk.generation_id {
                        generation_id = Some(g);
                    }
                    if let Some(u) = chunk.usage {
                        usage = Some(u);
                    }
                    if let Some(c) = chunk.content {
                        if !c.is_empty() {
                            acc.push_str(&c);
                            yield ComposeFrame::Delta { content: c };
                        }
                    }
                }
                Ok(Some(Err(e))) => {
                    tracing::warn!(error = %e, "compose endpoint: stream died mid-flight");
                    failure_kind = Some(eros_engine_llm::failure::AttemptFailure::from_llm_error(
                        "chat_image_prompt_compose",
                        served_model.as_deref().unwrap_or(attempted_model.as_str()),
                        &e,
                    ));
                    failure = Some(format!("composer stream failed: {e}"));
                    break;
                }
                Ok(None) => break,
                Err(_) => {
                    // Bounds a provider that opens the response and then goes
                    // quiet: without this the request — and the per-user slot
                    // guard held by this stream — would live until the client
                    // gave up. Mirrors the chat path's total stream cap.
                    tracing::warn!("compose endpoint: total timeout while streaming");
                    failure_kind = Some(eros_engine_llm::failure::AttemptFailure::Gateway(
                        eros_engine_llm::failure::GatewayError {
                            task: "chat_image_prompt_compose".into(),
                            model: Some(attempted_model.clone()),
                            kind: eros_engine_llm::failure::GatewayKind::TotalTimeout,
                            message: "composer stream timed out".into(),
                        },
                    ));
                    failure = Some("composer stream timed out".into());
                    break;
                }
            }
        }
        // Usage is recorded on EVERY terminal path, failures included: a stream that
        // died mid-flight may still have been billed, and reconciling that is this
        // endpoint's job.
        let usage_json = usage.as_ref().and_then(|u| serde_json::to_value(u).ok());
        // No session: this is the standalone compose endpoint, which has no
        // conversation to attach a session id to.
        let generation_id = crate::pipeline::record_generation(
            &state.pool,
            crate::pipeline::GenerationRecord {
                task: "chat_image_prompt_compose",
                session_id: None,
                generation_id: generation_id.as_deref(),
                model: served_model.as_deref(),
                served_model: served_model.as_deref(),
                usage: usage_json.as_ref(),
                first_token_ms,
                duration_ms: Some(crate::pipeline::elapsed_ms(started)),
            },
        )
        .await;
        let (subject, caption) = parse_compose_reply(acc.trim());
        // Whatever this request's chain lost: the candidates that failed before
        // one opened, plus this one's own death if it died. Whichever arm below
        // fires owns the split — they are mutually exclusive.
        let mut all_failures = chain_failures;
        all_failures.extend(failure_kind.iter().cloned());
        let (stream_attempts, stream_gateways) = split_failures(&all_failures);
        match failure {
            Some(message) => {
                // Died after opening — a chunk carrying `usage` (and, same
                // reasoning, `model` / `generation_id`) may already have
                // landed before the failure, and that's exactly what makes
                // an accumulated-but-billed call reconcilable against the
                // OpenRouter log instead of just a token count with nothing
                // to point it at.
                //
                // `stream_died_midway` is retired with `stream_open_failed`:
                // both arms that set `failure` also classify a real failure
                // into `failure_kind`, so the marker points at the column that
                // holds it. The marker is OPERATION-scoped (one row per compose
                // request), so it reads the whole walk per spec §2.2 — a
                // pre-open `529` outranks this attempt's mid-flight timeout.
                let died_marker = operation_failure_pointer(&all_failures);
                record_compose_event(
                    &state.pool,
                    ImageComposeEventInsert {
                        llm_attempts: stream_attempts,
                        gateway_errors: stream_gateways,
                        source: "compose_endpoint_stream",
                        user_id,
                        instance_id: Some(instance_id),
                        session_id: None,
                        status: "exhausted",
                        inputs,
                        subject: None,
                        caption: None,
                        composed_prompt: None,
                        variant: variant_key.as_deref(),
                        generation_id: generation_id.as_deref(),
                        attempts,
                        last_failure: Some(died_marker),
                    },
                )
                .await;
                // `ComposeFrame::Error` carries no upstream_status /
                // provider_code (they ride the pre-stream HTTP error instead),
                // so the last two derived fields are dropped here.
                let (code, retryable, _, _) =
                    error_frame_fields_from_last(failure_kind.as_slice());
                yield ComposeFrame::Error {
                    code,
                    retryable,
                    message,
                    user_message: "服务出现问题，请稍后再试".into(),
                };
            }
            // A parse that yields no subject cannot be served as a `done` —
            // the composer's own contract produced nothing usable, with no
            // transport failure to blame. Same two reasons
            // `run_image_prompt_compose` distinguishes for the non-stream
            // chain walk: the accumulated reply was blank before parsing
            // even started, or it was valid JSON with a blank `prompt` field.
            None if subject.is_empty() => {
                let last_failure = if acc.trim().is_empty() {
                    "empty"
                } else {
                    "empty_prompt"
                };
                record_compose_event(
                    &state.pool,
                    ImageComposeEventInsert {
                        llm_attempts: stream_attempts,
                        gateway_errors: stream_gateways,
                        source: "compose_endpoint_stream",
                        user_id,
                        instance_id: Some(instance_id),
                        session_id: None,
                        status: "exhausted",
                        inputs,
                        subject: None,
                        caption: None,
                        composed_prompt: None,
                        variant: variant_key.as_deref(),
                        generation_id: generation_id.as_deref(),
                        attempts,
                        last_failure: Some(last_failure),
                    },
                )
                .await;
                // The provider answered (200 OK) but produced nothing the
                // composer's own contract can use — a decode-shaped gateway
                // fact (same classification `AttemptFailure::from_llm_error`
                // gives a byte-BPE garble), not a transport/status failure.
                let no_usable_prompt = eros_engine_llm::failure::AttemptFailure::Gateway(
                    eros_engine_llm::failure::GatewayError {
                        task: "chat_image_prompt_compose".into(),
                        model: Some(
                            served_model
                                .as_deref()
                                .unwrap_or(attempted_model.as_str())
                                .to_string(),
                        ),
                        kind: eros_engine_llm::failure::GatewayKind::Decode,
                        message: "composer returned no usable prompt".into(),
                    },
                );
                yield ComposeFrame::Error {
                    code: stream_error_code_for(&no_usable_prompt),
                    retryable: eros_engine_llm::failure::is_retryable_status(
                        eros_engine_llm::failure::response_status_for(&no_usable_prompt),
                    ),
                    message: "composer returned no usable prompt".into(),
                    user_message: "服务出现问题，请稍后再试".into(),
                };
            }
            None => {
                let composed_prompt = compose_image_prompt(Some(style_key), &persona, &subject);
                let model = served_model.unwrap_or(attempted_model);
                record_compose_event(
                    &state.pool,
                    ImageComposeEventInsert {
                        llm_attempts: stream_attempts,
                        gateway_errors: stream_gateways,
                        source: "compose_endpoint_stream",
                        user_id,
                        instance_id: Some(instance_id),
                        session_id: None,
                        status: "ok",
                        inputs,
                        subject: Some(subject.as_str()),
                        caption: caption.as_deref(),
                        composed_prompt: Some(composed_prompt.as_str()),
                        variant: variant_key.as_deref(),
                        generation_id: generation_id.as_deref(),
                        attempts,
                        last_failure: None,
                    },
                )
                .await;
                yield ComposeFrame::Done {
                    composed_prompt,
                    subject,
                    caption,
                    model,
                    generation_id,
                };
            }
        }
    };
    let sse = futures_util::StreamExt::map(frames, |f: ComposeFrame| {
        let json = serde_json::to_string(&f).expect("ComposeFrame serialization is infallible");
        Ok::<_, std::convert::Infallible>(Event::default().data(json))
    });
    Ok(Sse::new(sse)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(SSE_KEEPALIVE_SECS))
                .text("ping"),
        )
        .into_response())
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(compose_image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Request};
    use axum::Router;
    use eros_engine_llm::model_config::ModelConfig;
    use jsonwebtoken::{encode, EncodingKey, Header};
    use serde_json::json;
    use sqlx::PgPool;
    use std::sync::Arc;
    use tower::Service;
    use wiremock::matchers::{body_string_contains, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn mint_jwt(uid: Uuid) -> String {
        let exp = (chrono::Utc::now() + chrono::Duration::hours(1)).timestamp();
        encode(
            &Header::default(),
            &json!({ "sub": uid.to_string(), "exp": exp }),
            &EncodingKey::from_secret(crate::routes::companion::TEST_SECRET.as_ref()),
        )
        .unwrap()
    }

    fn build_router(state: AppState) -> Router {
        let (axum, _api) = crate::routes::router(state.clone()).split_for_parts();
        axum.with_state(state)
    }

    /// Seed a genome (with an appearance, so `composed_prompt` assembly is
    /// observable) + an instance owned by `owner`.
    async fn seed_instance(pool: &PgPool, owner: Uuid) -> Uuid {
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('P', 'p', '{\"appearance\": \"银发红瞳\"}'::jsonb) RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    fn with_composer(mut state: AppState, mock_uri: &str) -> AppState {
        state.model_config = Arc::new(
            ModelConfig::from_toml_str("[tasks.chat_image_prompt_compose]\nmodel = \"composer\"\n")
                .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{mock_uri}/api/v1/chat/completions"),
            ),
        );
        state
    }

    async fn post_compose(
        app: &mut Router,
        instance_id: Uuid,
        jwt: &str,
        body: serde_json::Value,
    ) -> axum::http::Response<Body> {
        let req = Request::builder()
            .method("POST")
            .uri(format!("/persona/{instance_id}/image/compose"))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        app.call(req).await.unwrap()
    }

    async fn body_json(resp: axum::http::Response<Body>) -> serde_json::Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// A successful composer mock returning a well-formed JSON reply.
    async fn mount_json_composer(mock: &MockServer) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-standalone",
                "model": "served/composer-model",
                "choices": [{"message": {"content":
                    r#"{"prompt":"STANDALONE SUBJECT","caption":"一张图"}"#}}],
            })))
            .mount(mock)
            .await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_501_when_task_absent(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        // Default test_state has no chat_image_prompt_compose task.
        let mut app = build_router(crate::routes::companion::test_state(pool));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_IMPLEMENTED);
    }

    /// Design spec §4.5, Loss 1, streaming compose. The primary candidate opens
    /// a 200 stream, emits a metadata chunk (id + model + usage) and ends with
    /// no content — `last_failure = "empty"`, evidence deliberately retained
    /// because the provider answered and billed — and the chain moves on.
    ///
    /// This arm's shape differs from the two chat arms: the per-candidate
    /// evidence is a `let` inside the loop, so what the next iteration destroys
    /// is the chain-level carry. One drain at the top of the loop covers all
    /// four of the branches that assign it.
    ///
    /// `session_id` is NULL here and that is correct, not a degraded write: the
    /// standalone compose endpoint has no conversation behind it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_abandoned_candidate_records_its_own_generation(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;

        // Primary: metadata only, then a clean end. No content ⇒ this candidate
        // never opens, and the chain walks to the fallback.
        let abandoned = "data: {\"choices\":[{\"delta\":{}}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":0,\"total_tokens\":5},\"id\":\"gen-compose-abandoned\",\"model\":\"comp-a\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("comp-a"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(abandoned, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Fallback: streams the composer's JSON reply and carries its own id.
        let served = "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"prompt\\\":\\\"SERVED SUBJECT\\\",\\\"caption\\\":\\\"一张图\\\"}\"}}],\"id\":\"gen-compose-served\",\"model\":\"comp-b\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("comp-b"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(served, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_image_prompt_compose]\nmodel = \"comp-a\"\nfallback = [\"comp-b\"]\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let mut app = build_router(state);
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边", "stream": true}),
        )
        .await;
        // Drain the SSE body so the handler runs to completion before asserting.
        let _ = axum::body::to_bytes(resp.into_body(), 256 * 1024)
            .await
            .unwrap();

        let (task, sid, usage): (String, Option<Uuid>, Option<serde_json::Value>) = sqlx::query_as(
            "SELECT task, session_id, usage FROM engine.llm_generations \
             WHERE generation_id = 'gen-compose-abandoned'",
        )
        .fetch_one(&pool)
        .await
        .expect("the superseded compose candidate answered and was billed; it must record a row");
        assert_eq!(task, "chat_image_prompt_compose");
        assert_eq!(
            sid, None,
            "the standalone compose endpoint has no session; NULL here is the design, not a degrade"
        );
        assert_eq!(
            usage
                .as_ref()
                .and_then(|u| u.get("prompt_tokens"))
                .and_then(|v| v.as_u64()),
            Some(5)
        );

        // The served candidate has its own row — two responses, two bills.
        let served_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.llm_generations \
             WHERE generation_id = 'gen-compose-served'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(served_rows, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_404_when_instance_missing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let mock = MockServer::start().await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            Uuid::new_v4(),
            &jwt,
            json!({"content": "在海边", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_403_when_not_owner(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_instance(&pool, owner).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let other = mint_jwt(Uuid::new_v4());
        let resp = post_compose(
            &mut app,
            instance_id,
            &other,
            json!({"content": "在海边", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_422_when_content_blank(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "  ", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_422_when_scene_over_cap(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边", "scene": "x".repeat(8193), "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_422_when_aspect_unsupported(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边", "aspect_ratio": "2:5", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_429_over_cap(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        let state = with_composer(crate::routes::companion::test_state(pool), &mock.uri());
        // Fill the shared per-user pool before the request arrives.
        let _g1 = state.stream_slots.try_acquire(user_id, 3).unwrap();
        let _g2 = state.stream_slots.try_acquire(user_id, 3).unwrap();
        let _g3 = state.stream_slots.try_acquire(user_id, 3).unwrap();
        let mut app = build_router(state);
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_returns_five_fields_and_assembled_prompt(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_json_composer(&mock).await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边，黄昏", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let v = body_json(resp).await;
        assert_eq!(v["subject"], "STANDALONE SUBJECT");
        assert_eq!(v["caption"], "一张图");
        assert_eq!(v["model"], "served/composer-model");
        assert_eq!(v["generation_id"], "gen-standalone");
        let composed = v["composed_prompt"].as_str().unwrap();
        assert!(
            composed.contains("STANDALONE SUBJECT"),
            "composed_prompt carries the subject: {composed}"
        );
        assert!(
            composed.contains("银发红瞳"),
            "composed_prompt carries the persona appearance: {composed}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_non_json_reply_becomes_subject_with_null_caption(pool: PgPool) {
        // spec §3.5: same behaviour as the chat path so the two cannot disagree.
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{"message": {"content": "PLAIN TEXT PROMPT, no json"}}],
            })))
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let v = body_json(resp).await;
        assert_eq!(v["subject"], "PLAIN TEXT PROMPT, no json");
        assert_eq!(v["caption"], serde_json::Value::Null);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_scene_slot_renders_none_marker_when_omitted(pool: PgPool) {
        // The mirror of the chat path's forced_image_without_pde_still_feeds_the_scene:
        // scene omitted ⇒ （无） in the payload; scene supplied ⇒ verbatim slot.
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_json_composer(&mock).await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);

        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边，黄昏", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边，黄昏", "scene": "两人在天台看日落", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);

        let reqs = mock.received_requests().await.expect("recorded requests");
        assert_eq!(reqs.len(), 2);
        let payload_of = |i: usize| -> String {
            let body: serde_json::Value = serde_json::from_slice(&reqs[i].body).unwrap();
            body["messages"][1]["content"].as_str().unwrap().to_string()
        };
        let first = payload_of(0);
        assert!(
            first.contains("[最近场景]\n（无）"),
            "omitted scene renders （无）: {first}"
        );
        assert!(
            first.contains("[对方最新消息]\n在海边，黄昏"),
            "content lands in its slot: {first}"
        );
        assert!(
            !first.contains("[此刻状态]"),
            "the standalone endpoint has no state to send: {first}"
        );
        let second = payload_of(1);
        assert!(
            second.contains("[最近场景]\n两人在天台看日落"),
            "supplied scene lands in its slot: {second}"
        );
        assert!(
            !second.contains("[最近场景]\n（无）"),
            "no empty-slot marker when scene is supplied: {second}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_passes_the_upstream_status_when_the_chain_exhausts(pool: PgPool) {
        // spec §3.6: no portrait fallback here — the fallback exists to keep a
        // chat turn moving, and this endpoint has no turn to protect.
        // The status is the provider's own, forwarded verbatim (spec §6.2), so
        // a chain killed by a 500 answers 500 — not a synthesised 502.
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边", "stream": false}),
        )
        .await;
        assert_eq!(
            resp.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "the mock's own 500 passes through; only a failure with no status becomes 502"
        );
        let v = body_json(resp).await;
        // `error: "upstream"` and an `upstream_status` key are BOTH emitted only
        // by `AppError::Upstream`'s own branch — the generic `_ =>` arm renders
        // `error: "internal"` and no such key. Together they prove the 500 is
        // the provider's status passing through, not the engine falling back to
        // a generic 500 and losing the "the provider failed my call" signal.
        assert_eq!(v["error"], "upstream");
        assert_eq!(v["upstream_status"], 500);

        // The error row is written before the status is returned: the
        // exhausted row exists even though the caller never got a subject.
        #[allow(clippy::type_complexity)]
        let (source, status, subject, composed, model, attempts, last_failure): (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            i16,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.source, e.status, e.subject, e.composed_prompt, g.model, e.attempts, e.last_failure \
             FROM engine.chat_images_events e \
             LEFT JOIN engine.llm_generations g \
               ON g.generation_id = e.generation_id",
        )
        .fetch_one(&pool)
        .await
        .expect("a compose event row");
        assert_eq!(source, "compose_endpoint");
        assert_eq!(status, "exhausted");
        assert_eq!(subject, None);
        assert_eq!(
            composed, None,
            "nothing was assembled — the only NULL composed_prompt case in the design"
        );
        assert_eq!(model, None);
        assert_eq!(attempts, 1, "the sole configured model, no fallback");
        assert_eq!(
            last_failure.as_deref(),
            Some("upstream_error"),
            "model_error is retired; the coarse marker now points at the column"
        );
    }

    /// The standalone endpoint is a first-class composer caller: its calls are
    /// audited exactly like a chat turn's, minus the session/message linkage
    /// it does not have.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn non_stream_compose_writes_a_compose_endpoint_event(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-audit-ok",
                "model": "served/composer-model",
                "choices": [{"message": {"content":
                    r#"{"prompt":"she reads by the window","caption":"窗边"}"#}}],
                "usage": {"prompt_tokens": 4, "completion_tokens": 10, "total_tokens": 14},
            })))
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "拍一张", "stream": false}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);

        #[allow(clippy::type_complexity)]
        let (
            source,
            status,
            subject,
            composed,
            session_id,
            inputs,
            model,
            generation_id,
            usage,
            attempts,
            last_failure,
        ): (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<Uuid>,
            serde_json::Value,
            Option<String>,
            Option<String>,
            Option<serde_json::Value>,
            i16,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.source, e.status, e.subject, e.composed_prompt, e.session_id, e.inputs, g.model, \
             e.generation_id, g.usage, e.attempts, e.last_failure FROM engine.chat_images_events e \
             LEFT JOIN engine.llm_generations g \
               ON g.generation_id = e.generation_id",
        )
        .fetch_one(&pool)
        .await
        .expect("exactly one compose event row");

        assert_eq!(source, "compose_endpoint");
        assert_eq!(status, "ok");
        assert_eq!(subject.as_deref(), Some("she reads by the window"));
        assert!(composed.is_some(), "the assembled wire prompt is recorded");
        assert_eq!(session_id, None, "the endpoint has no session");
        assert_eq!(inputs["latest_user_msg"].as_str(), Some("拍一张"));
        assert_eq!(model.as_deref(), Some("served/composer-model"));
        assert_eq!(generation_id.as_deref(), Some("gen-audit-ok"));
        assert_eq!(
            usage.expect("full usage block recorded")["total_tokens"].as_u64(),
            Some(14),
            "the FULL unfiltered usage block is stored, not the wire-filtered copy"
        );
        assert_eq!(attempts, 1);
        assert_eq!(last_failure, None);

        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.chat_images_events")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            n, 1,
            "no duplicate row from a retried or double-counted write"
        );
    }

    /// Collect the `data:` frames out of an SSE body (keep-alive comment lines
    /// are skipped by the `data: ` prefix filter).
    async fn sse_frames(resp: axum::http::Response<Body>) -> Vec<serde_json::Value> {
        let bytes = axum::body::to_bytes(resp.into_body(), 256 * 1024)
            .await
            .unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        text.lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .map(|d| serde_json::from_str(d).unwrap())
            .collect()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_deltas_then_done_matches_nonstream_body(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;

        // The composer's raw reply, split across two SSE chunks (ASCII cut).
        let reply = r#"{"prompt":"STREAMED SUBJECT","caption":"一张流式图"}"#;
        let (a, b) = reply.split_at(14);
        let chunk1 = json!({"choices": [{"delta": {"content": a}}]});
        let chunk2 = json!({
            "choices": [{"delta": {"content": b}}],
            "usage": {"prompt_tokens": 2, "completion_tokens": 9, "total_tokens": 11},
            "id": "gen-stream",
            "model": "served/composer-model",
        });
        let sse_body = format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n");
        let stream_mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(sse_body, "text/event-stream"),
            )
            .mount(&stream_mock)
            .await;

        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &stream_mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        // `stream` omitted — pins the default-true decision (spec §1).
        let resp = post_compose(
            &mut app,
            instance_id,
            &jwt,
            json!({"content": "在海边，黄昏"}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/event-stream"),
            "default mode is SSE"
        );
        let frames = sse_frames(resp).await;
        let deltas: String = frames
            .iter()
            .filter(|f| f["type"] == "delta")
            .map(|f| f["content"].as_str().unwrap())
            .collect();
        assert_eq!(deltas, reply, "raw composer output passes through verbatim");
        let done: Vec<_> = frames.iter().filter(|f| f["type"] == "done").collect();
        assert_eq!(done.len(), 1, "exactly one terminal done: {frames:?}");
        assert_eq!(
            frames.last().unwrap()["type"],
            "done",
            "done is terminal: {frames:?}"
        );
        let mut done_obj = done[0].clone();
        done_obj.as_object_mut().unwrap().remove("type");

        // Non-stream twin against a JSON mock carrying the same reply/model/id:
        // the done frame minus the discriminator must equal the stream:false body.
        let json_mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-stream",
                "model": "served/composer-model",
                "choices": [{"message": {"content": reply}}],
            })))
            .mount(&json_mock)
            .await;
        let mut app2 = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &json_mock.uri(),
        ));
        let resp2 = post_compose(
            &mut app2,
            instance_id,
            &jwt,
            json!({"content": "在海边，黄昏", "stream": false}),
        )
        .await;
        assert_eq!(resp2.status(), StatusCode::OK);
        let v2 = body_json(resp2).await;
        assert_eq!(
            done_obj, v2,
            "done minus the type discriminator equals the stream:false body"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_non_json_reply_passes_through_raw(pool: PgPool) {
        // spec §3.5's stream twin: a successful-but-non-JSON reply streams out
        // verbatim and becomes the whole subject with a null caption.
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let chunk = json!({
            "choices": [{"delta": {"content": "PLAIN STREAM PROMPT"}}],
            "id": "gen-raw",
            "model": "served/composer-model",
        });
        let sse_body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(sse_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "在海边"})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let frames = sse_frames(resp).await;
        let done = frames
            .iter()
            .find(|f| f["type"] == "done")
            .expect("done frame");
        assert_eq!(done["subject"], "PLAIN STREAM PROMPT");
        assert_eq!(done["caption"], serde_json::Value::Null);
        let deltas: String = frames
            .iter()
            .filter(|f| f["type"] == "delta")
            .map(|f| f["content"].as_str().unwrap())
            .collect();
        assert_eq!(deltas, "PLAIN STREAM PROMPT");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_advances_chain_when_candidate_yields_no_content(pool: PgPool) {
        // Codex review (PR #220, P1): a 200 that carries no token is not a
        // usable candidate. The non-stream mode advances its chain on exactly
        // that ("empty reply; next"), so the stream mode must too — otherwise
        // a configured fallback is silently skipped and the caller gets a 200
        // error frame instead of the fallback's real output.
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        // Primary: 200, well-formed SSE, but zero content chunks.
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("\"model\":\"composer\""))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw("data: [DONE]\n\n", "text/event-stream"),
            )
            .mount(&mock)
            .await;
        // Fallback: the real answer.
        let chunk = json!({
            "choices": [{"delta": {"content": r#"{"prompt":"FALLBACK SUBJECT"}"#}}],
            "id": "gen-fallback",
            "model": "served/fallback-model",
        });
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("\"model\":\"backup\""))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(
                        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                        "text/event-stream",
                    ),
            )
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_image_prompt_compose]\nmodel = \"composer\"\nfallback = [\"backup\"]\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let mut app = build_router(state);
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "在海边"})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let frames = sse_frames(resp).await;
        let done = frames
            .iter()
            .find(|f| f["type"] == "done")
            .expect("fallback served a done frame");
        assert_eq!(done["subject"], "FALLBACK SUBJECT");
        assert_eq!(done["model"], "served/fallback-model");
        assert!(
            !frames.iter().any(|f| f["type"] == "error"),
            "no error frame once the fallback served: {frames:?}"
        );
        let reqs = mock.received_requests().await.expect("recorded requests");
        assert_eq!(reqs.len(), 2, "both chain candidates were tried");
    }

    /// A RECOVERED chain still reports the hop it lost — the same rule the chat
    /// chain follows on `chat_messages`. The primary dies at open with a
    /// provider status, the fallback serves, and the row is `status = "ok"` with
    /// a non-empty `llm_attempts` naming the candidate that failed. Without
    /// this, a chain that silently burned its primary on every request would be
    /// indistinguishable from one that never fell back at all.
    ///
    /// The sibling above (`..._advances_chain_when_candidate_yields_no_content`)
    /// pins the other half: a primary lost to a CONTENT verdict adds no entry,
    /// because that call succeeded and was billed.
    ///
    /// `511` is used by no other test in this suite.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_ok_row_still_records_the_failed_candidate(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        // Primary: dies at open with a provider status — a real transport-layer
        // hop loss, not a content verdict.
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("\"model\":\"composer\""))
            .respond_with(
                ResponseTemplate::new(511)
                    .set_body_string(r#"{"error":{"code":511,"message":"composer gone"}}"#),
            )
            .mount(&mock)
            .await;
        // Fallback: serves a usable compose reply.
        let chunk = json!({
            "choices": [{"delta": {"content": r#"{"prompt":"FALLBACK SUBJECT"}"#}}],
            "id": "gen-fallback",
            "model": "served/fallback-model",
        });
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("\"model\":\"backup\""))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(
                        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                        "text/event-stream",
                    ),
            )
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_image_prompt_compose]\nmodel = \"composer\"\nfallback = [\"backup\"]\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let mut app = build_router(state);
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "在海边"})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let frames = sse_frames(resp).await;
        let done = frames
            .iter()
            .find(|f| f["type"] == "done")
            .expect("the fallback served a done frame");
        assert_eq!(done["subject"], "FALLBACK SUBJECT");

        let (status, last_failure, attempts, llm_attempts, gateways): (
            String,
            Option<String>,
            i16,
            Option<serde_json::Value>,
            Option<serde_json::Value>,
        ) = sqlx::query_as(
            "SELECT status, last_failure, attempts, llm_attempts, gateway_errors \
             FROM engine.chat_images_events",
        )
        .fetch_one(&pool)
        .await
        .expect("a compose event row");

        assert_eq!(status, "ok", "the fallback served — the turn succeeded");
        assert_eq!(
            last_failure, None,
            "last_failure is the FINAL attempt's verdict, and the final attempt \
             succeeded; the lost hop lives in llm_attempts"
        );
        assert_eq!(attempts, 2, "both candidates were called");
        let llm_attempts = llm_attempts.expect("the burned primary must be recorded on an ok row");
        assert_eq!(llm_attempts[0]["http_status"], 511);
        assert_eq!(llm_attempts[0]["model"], "composer");
        assert_eq!(llm_attempts[0]["task"], "chat_image_prompt_compose");
        assert!(
            gateways.is_none(),
            "the provider answered — nothing on the gateway side: {gateways:?}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_passes_the_upstream_status_when_the_chain_exhausts(pool: PgPool) {
        // The chain is walked while OPENING the stream, before the SSE response
        // exists — total failure must be a real HTTP error even in stream mode,
        // carrying the provider's own status (spec §6.2) rather than a 502.
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "在海边"})).await;
        assert_eq!(
            resp.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "the mock's own 500 passes through, same as the non-stream twin"
        );
        let v = body_json(resp).await;
        // Same discriminator as the non-stream twin: `upstream_status` is
        // written only by `AppError::Upstream`'s own branch, so its presence
        // rules out a fall-through to the generic `_ => 500` arm.
        assert_eq!(v["error"], "upstream");
        assert_eq!(v["upstream_status"], 500);

        // Written before the status returns, same as the non-stream twin — but
        // labelled for the arm that never even opened a candidate.
        let (source, status, composed, attempts, last_failure): (
            String,
            String,
            Option<String>,
            i16,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT source, status, composed_prompt, attempts, last_failure \
             FROM engine.chat_images_events",
        )
        .fetch_one(&pool)
        .await
        .expect("a compose event row");
        assert_eq!(source, "compose_endpoint_stream");
        assert_eq!(status, "exhausted");
        assert_eq!(composed, None);
        assert_eq!(attempts, 1, "the sole configured model, no fallback");
        assert_eq!(
            last_failure.as_deref(),
            Some("upstream_error"),
            "stream_open_failed is retired: it covered a provider status and a \
             local timeout with one label"
        );
    }

    /// codex Fix 2: a candidate that streams metadata (model/id/usage) and
    /// then ends the SSE stream with NO content chunk at all is not a
    /// transport failure — the stream completed normally, so the provider
    /// answered and may have been billed. This is the peek loop's `Ok(None)`
    /// arm firing on the LAST (only) candidate, so the chain still exhausts
    /// and the endpoint still returns a pre-stream 502 — but the audit row
    /// must record `last_failure = "empty"` (the SSE analogue of the
    /// non-stream mode's content-level `empty` arm) with the metadata this
    /// attempt captured, NOT the pointer value + NULL trio a genuine transport
    /// failure gets (pinned by
    /// `compose_stream_passes_the_upstream_status_when_the_chain_exhausts` just
    /// above).
    ///
    /// It is also the one exhausted arm that stays a 502, and the one that
    /// still writes a non-pointer `last_failure`: the stream completed, so no
    /// attempt failed at the transport or provider layer, there is no upstream
    /// status to forward, and nothing lands in either failure column.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_502_with_metadata_but_no_content_records_empty(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        // No `choices`/content at all — only the top-level metadata fields a
        // real provider can emit ahead of the first content token.
        let chunk = json!({
            "id": "gen-metadata-only",
            "model": "served/metadata-only-model",
            "usage": {"prompt_tokens": 4, "completion_tokens": 0, "total_tokens": 4},
        });
        let sse_body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(sse_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "在海边"})).await;
        assert_eq!(
            resp.status(),
            StatusCode::BAD_GATEWAY,
            "no candidate ever opened — this must stay a real pre-stream 502, unchanged by Fix 2"
        );
        let v = body_json(resp).await;
        assert_eq!(v["error"], "upstream");

        #[allow(clippy::type_complexity)]
        let (source, status, composed, model, generation_id, usage, attempts, last_failure): (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<serde_json::Value>,
            i16,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.source, e.status, e.composed_prompt, g.model, e.generation_id, g.usage, e.attempts, \
             e.last_failure FROM engine.chat_images_events e \
             LEFT JOIN engine.llm_generations g \
               ON g.generation_id = e.generation_id",
        )
        .fetch_one(&pool)
        .await
        .expect("a compose event row");
        assert_eq!(source, "compose_endpoint_stream");
        assert_eq!(status, "exhausted");
        assert_eq!(composed, None);
        assert_eq!(attempts, 1, "the sole configured model, no fallback");
        assert_eq!(
            last_failure.as_deref(),
            Some("empty"),
            "the stream completed cleanly with no content — not a transport failure"
        );
        assert_eq!(
            model.as_deref(),
            Some("served/metadata-only-model"),
            "the provider answered and may have been billed; the row must say who"
        );
        assert_eq!(generation_id.as_deref(), Some("gen-metadata-only"));
        assert_eq!(
            usage.as_ref().and_then(|u| u.get("total_tokens")),
            Some(&json!(4)),
            "billed usage must not be dropped just because the chain never opened"
        );
    }

    /// The stream mode's audit twin of `non_stream_compose_writes_a_compose_endpoint_event`:
    /// the row must carry exactly what the terminal `done` frame carried.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_compose_writes_a_compose_endpoint_stream_event(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let reply = r#"{"prompt":"STREAMED AUDIT SUBJECT","caption":"审计"}"#;
        let chunk = json!({
            "choices": [{"delta": {"content": reply}}],
            "usage": {"prompt_tokens": 3, "completion_tokens": 12, "total_tokens": 15},
            "id": "gen-audit-stream",
            "model": "served/composer-model",
        });
        let sse_body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(sse_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "拍一张"})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let frames = sse_frames(resp).await;
        let done = frames
            .iter()
            .find(|f| f["type"] == "done")
            .expect("done frame");

        #[allow(clippy::type_complexity)]
        let (
            source,
            status,
            subject,
            composed,
            model,
            generation_id,
            session_id,
            usage,
            attempts,
            last_failure,
        ): (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<Uuid>,
            Option<serde_json::Value>,
            i16,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.source, e.status, e.subject, e.composed_prompt, g.model, e.generation_id, \
             e.session_id, g.usage, e.attempts, e.last_failure FROM engine.chat_images_events e \
             LEFT JOIN engine.llm_generations g \
               ON g.generation_id = e.generation_id",
        )
        .fetch_one(&pool)
        .await
        .expect("exactly one compose event row");

        assert_eq!(source, "compose_endpoint_stream");
        assert_eq!(status, "ok");
        assert_eq!(subject.as_deref(), done["subject"].as_str());
        assert_eq!(composed.as_deref(), done["composed_prompt"].as_str());
        assert_eq!(model.as_deref(), done["model"].as_str());
        assert_eq!(generation_id.as_deref(), done["generation_id"].as_str());
        assert_eq!(session_id, None, "the endpoint has no session");
        assert_eq!(
            usage.expect("full usage block recorded")["total_tokens"].as_u64(),
            Some(15),
            "the FULL unfiltered usage block is stored, not the wire-filtered copy"
        );
        assert_eq!(attempts, 1);
        assert_eq!(last_failure, None);

        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.chat_images_events")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            n, 1,
            "no duplicate row from a retried or double-counted write"
        );
    }

    /// A candidate that opens (yields a first token) and then dies via an
    /// in-band OpenRouter mid-stream error frame — there is no chain left to
    /// walk once opened, so it becomes both the SSE `error` frame and an
    /// audited `exhausted` row, distinct from the open-failure arm above.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_records_exhausted_event_when_stream_dies_midway(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        // model/id ride the content chunk that opens the candidate — the
        // audit row must keep both even though the call ultimately failed.
        let chunk1 = json!({
            "choices": [{"delta": {"content": "STREAMED PART"}}],
            "model": "served/composer-model",
            "id": "gen-midway",
        });
        let chunk_err = json!({"error": {"code": 500, "message": "boom mid-stream"}});
        let sse_body = format!("data: {chunk1}\n\ndata: {chunk_err}\n\ndata: [DONE]\n\n");
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(sse_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "在海边"})).await;
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "in-band error, not an HTTP failure — the candidate did open"
        );
        let frames = sse_frames(resp).await;
        assert!(
            frames.iter().any(|f| f["type"] == "error"),
            "mid-stream death becomes an in-band error frame: {frames:?}"
        );

        #[allow(clippy::type_complexity)]
        let (source, status, subject, composed, model, generation_id, attempts, last_failure): (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i16,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.source, e.status, e.subject, e.composed_prompt, g.model, e.generation_id, e.attempts, \
             e.last_failure FROM engine.chat_images_events e \
             LEFT JOIN engine.llm_generations g \
               ON g.generation_id = e.generation_id",
        )
        .fetch_one(&pool)
        .await
        .expect("a compose event row");
        assert_eq!(source, "compose_endpoint_stream");
        assert_eq!(status, "exhausted");
        assert_eq!(subject, None);
        assert_eq!(composed, None);
        assert_eq!(
            model.as_deref(),
            Some("served/composer-model"),
            "the call was billed against this model — the row must say which"
        );
        assert_eq!(generation_id.as_deref(), Some("gen-midway"));
        assert_eq!(
            attempts, 1,
            "the candidate that opened counts as one attempt"
        );
        assert_eq!(
            last_failure.as_deref(),
            Some("upstream_error"),
            "stream_died_midway is retired: a break is a break, and this one \
             carried a provider error envelope on a 200"
        );
    }

    /// The candidate opens on a whitespace-only first chunk (it passes the
    /// `!c.is_empty()` open gate) and the stream then ends with nothing more
    /// — no transport failure, but the accumulated reply trims to empty
    /// before parsing even runs. Distinct from a mid-stream break: the chain
    /// walk itself succeeded, the composer's own output just carried nothing,
    /// so this keeps a content verdict where a break gets a pointer value.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_records_exhausted_event_when_reply_is_blank(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let chunk = json!({"choices": [{"delta": {"content": " "}}]});
        let sse_body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(sse_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "在海边"})).await;
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "in-band error, not an HTTP failure — the candidate did open"
        );
        let frames = sse_frames(resp).await;
        assert!(
            frames.iter().any(|f| f["type"] == "error"),
            "blank reply becomes an in-band error frame: {frames:?}"
        );

        #[allow(clippy::type_complexity)]
        let (source, status, subject, composed, model, generation_id, attempts, last_failure): (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i16,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.source, e.status, e.subject, e.composed_prompt, g.model, e.generation_id, e.attempts, \
             e.last_failure FROM engine.chat_images_events e \
             LEFT JOIN engine.llm_generations g \
               ON g.generation_id = e.generation_id",
        )
        .fetch_one(&pool)
        .await
        .expect("a compose event row");
        assert_eq!(source, "compose_endpoint_stream");
        assert_eq!(status, "exhausted");
        assert_eq!(subject, None);
        assert_eq!(composed, None);
        // Neither mocked chunk ever carries a `model` or an `id`. With no id
        // there is no join key, so since B1 there is no parent row either and
        // the model is unrecoverable from the database — `record_generation`
        // short-circuits on a missing id, having already emitted the
        // `openrouter: call completed` line that names the model. That line is
        // the only surviving record of this call. Deliberate, not a
        // regression: the alternative is a second copy of `model` on every
        // child table to serve a case only a non-conforming provider produces.
        assert_eq!(model, None, "no generation id ⇒ no parent row to join to");
        assert_eq!(generation_id, None);
        // What the child row still owns is what it alone knows.
        assert_eq!(attempts, 1);
        assert_eq!(attempts, 1);
        assert_eq!(last_failure.as_deref(), Some("empty"));
    }

    /// The accumulated reply is non-blank AND valid JSON, but its `prompt`
    /// field is itself blank — distinct from the blank-reply arm above, and
    /// from the "unparseable reply becomes the whole prompt" migration
    /// fallback (spec §3.5, `parse_compose_reply`'s `None` branch), which by
    /// construction can never produce an empty subject here.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn compose_stream_records_exhausted_event_when_parsed_prompt_is_blank(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let reply = r#"{"prompt":"","caption":"审计"}"#;
        let chunk = json!({
            "choices": [{"delta": {"content": reply}}],
            "model": "served/composer-model",
            "id": "gen-blank-prompt",
        });
        let sse_body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(sse_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let mut app = build_router(with_composer(
            crate::routes::companion::test_state(pool.clone()),
            &mock.uri(),
        ));
        let jwt = mint_jwt(user_id);
        let resp = post_compose(&mut app, instance_id, &jwt, json!({"content": "在海边"})).await;
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "in-band error, not an HTTP failure — the candidate did open"
        );
        let frames = sse_frames(resp).await;
        assert!(
            frames.iter().any(|f| f["type"] == "error"),
            "blank parsed prompt becomes an in-band error frame: {frames:?}"
        );

        #[allow(clippy::type_complexity)]
        let (source, status, subject, composed, model, generation_id, attempts, last_failure): (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i16,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT e.source, e.status, e.subject, e.composed_prompt, g.model, e.generation_id, e.attempts, \
             e.last_failure FROM engine.chat_images_events e \
             LEFT JOIN engine.llm_generations g \
               ON g.generation_id = e.generation_id",
        )
        .fetch_one(&pool)
        .await
        .expect("a compose event row");
        assert_eq!(source, "compose_endpoint_stream");
        assert_eq!(status, "exhausted");
        assert_eq!(subject, None);
        assert_eq!(composed, None);
        assert_eq!(model.as_deref(), Some("served/composer-model"));
        assert_eq!(generation_id.as_deref(), Some("gen-blank-prompt"));
        assert_eq!(attempts, 1);
        assert_eq!(last_failure.as_deref(), Some("empty_prompt"));
    }

    mod byoc {
        use super::*;
        use crate::routes::companion::testutil::{
            enable_byoc, seed_byoc_instance_with_key, BYOC_SECRET,
        };

        const LOOKS_MARKER: &str = "BYOC-LOOKS-MARKER";

        fn byoc_state(pool: PgPool, mock_uri: &str) -> AppState {
            let mut state = with_composer(crate::routes::companion::test_state(pool), mock_uri);
            enable_byoc(&mut state);
            state
        }

        fn card_with_looks(key: &[u8; 32]) -> String {
            crate::routes::companion::testutil::sealed_card(
                key,
                "Aria",
                "You are Aria.",
                json!({"appearance": LOOKS_MARKER}),
            )
        }

        async fn post_compose_with_secret(
            app: &mut Router,
            instance_id: Uuid,
            jwt: &str,
            body: serde_json::Value,
            secret: Option<&str>,
        ) -> axum::http::Response<Body> {
            let mut req = Request::builder()
                .method("POST")
                .uri(format!("/persona/{instance_id}/image/compose"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(secret) = secret {
                req = req.header("x-byoc-caller-secret", secret);
            }
            app.call(req.body(Body::from(body.to_string())).unwrap())
                .await
                .unwrap()
        }

        async fn status_and_code(resp: axum::http::Response<Body>) -> (u16, String) {
            let status = resp.status().as_u16();
            let code = body_json(resp).await["code"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            (status, code)
        }

        async fn compose_events(pool: &PgPool) -> i64 {
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_images_events")
                .fetch_one(pool)
                .await
                .unwrap()
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn compose_uses_the_cards_appearance(pool: PgPool) {
            let user_id = Uuid::new_v4();
            let (instance_id, key) = seed_byoc_instance_with_key(&pool, user_id).await;
            let mock = MockServer::start().await;
            mount_json_composer(&mock).await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));

            let resp = post_compose_with_secret(
                &mut app,
                instance_id,
                &mint_jwt(user_id),
                json!({"content": "在海边", "stream": false, "character": card_with_looks(&key)}),
                Some(BYOC_SECRET),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            let v = body_json(resp).await;
            let composed = v["composed_prompt"].as_str().unwrap();
            assert!(composed.contains(LOOKS_MARKER), "{composed}");

            let reqs = mock.received_requests().await.expect("recorded requests");
            assert_eq!(reqs.len(), 1);
            let sent: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
            let payload = sent["messages"][1]["content"].as_str().unwrap();
            assert!(
                payload.contains(&format!("[人物外观]\n{LOOKS_MARKER}")),
                "{payload}"
            );
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn compose_streams_the_cards_appearance(pool: PgPool) {
            let user_id = Uuid::new_v4();
            let (instance_id, key) = seed_byoc_instance_with_key(&pool, user_id).await;
            let mock = MockServer::start().await;
            let chunk = json!({
                "choices": [{"delta": {"content": r#"{"prompt":"STREAMED SUBJECT","caption":"一张图"}"#}}],
                "model": "served/composer-model",
                "id": "gen-byoc-stream",
            });
            Mock::given(wm_path("/api/v1/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_raw(
                    format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                    "text/event-stream",
                ))
                .mount(&mock)
                .await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));

            let resp = post_compose_with_secret(
                &mut app,
                instance_id,
                &mint_jwt(user_id),
                json!({"content": "在海边", "character": card_with_looks(&key)}),
                Some(BYOC_SECRET),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            let frames = sse_frames(resp).await;
            let done = frames
                .iter()
                .find(|f| f["type"] == "done")
                .expect("a done frame");
            assert!(
                done["composed_prompt"]
                    .as_str()
                    .unwrap()
                    .contains(LOOKS_MARKER),
                "{done}"
            );
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn compose_needs_a_card_on_a_byoc_instance(pool: PgPool) {
            let user_id = Uuid::new_v4();
            let (instance_id, _) = seed_byoc_instance_with_key(&pool, user_id).await;
            let mock = MockServer::start().await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));

            let resp = post_compose_with_secret(
                &mut app,
                instance_id,
                &mint_jwt(user_id),
                json!({"content": "在海边", "stream": false}),
                Some(BYOC_SECRET),
            )
            .await;
            assert_eq!(
                status_and_code(resp).await,
                (400, "invalid_payload".to_string())
            );
            assert_eq!(compose_events(&pool).await, 0);
            assert!(mock.received_requests().await.unwrap().is_empty());
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn compose_refuses_a_card_on_a_genome_instance(pool: PgPool) {
            let user_id = Uuid::new_v4();
            let instance_id = seed_instance(&pool, user_id).await;
            let (_, key) = seed_byoc_instance_with_key(&pool, user_id).await;
            let mock = MockServer::start().await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));

            let resp = post_compose_with_secret(
                &mut app,
                instance_id,
                &mint_jwt(user_id),
                json!({"content": "在海边", "stream": false, "character": card_with_looks(&key)}),
                Some(BYOC_SECRET),
            )
            .await;
            assert_eq!(
                status_and_code(resp).await,
                (400, "invalid_payload".to_string())
            );
            assert_eq!(compose_events(&pool).await, 0);
            assert!(mock.received_requests().await.unwrap().is_empty());
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn compose_checks_ownership_before_the_card(pool: PgPool) {
            let owner = Uuid::new_v4();
            let (instance_id, _) = seed_byoc_instance_with_key(&pool, owner).await;
            let mock = MockServer::start().await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));

            let resp = post_compose_with_secret(
                &mut app,
                instance_id,
                &mint_jwt(Uuid::new_v4()),
                json!({"content": "在海边", "stream": false, "character": "garbage"}),
                Some(BYOC_SECRET),
            )
            .await;
            assert_eq!(
                status_and_code(resp).await,
                (403, "instance_forbidden".to_string())
            );
            assert_eq!(compose_events(&pool).await, 0);
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn compose_with_a_card_needs_the_secret(pool: PgPool) {
            let user_id = Uuid::new_v4();
            let (instance_id, key) = seed_byoc_instance_with_key(&pool, user_id).await;
            let mock = MockServer::start().await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));
            let jwt = mint_jwt(user_id);

            for secret in [None, Some("not-the-deployment-secret-0123456789abc")] {
                let resp = post_compose_with_secret(
                    &mut app,
                    instance_id,
                    &jwt,
                    json!({"content": "在海边", "stream": false, "character": card_with_looks(&key)}),
                    secret,
                )
                .await;
                assert_eq!(
                    status_and_code(resp).await,
                    (403, "byoc_forbidden".to_string())
                );
            }
            // Admission is checked before the body is.
            let resp = post_compose_with_secret(
                &mut app,
                instance_id,
                &jwt,
                json!({"content": "  ", "stream": false, "character": card_with_looks(&key)}),
                None,
            )
            .await;
            assert_eq!(
                status_and_code(resp).await,
                (403, "byoc_forbidden".to_string())
            );
            assert_eq!(compose_events(&pool).await, 0);
            assert!(mock.received_requests().await.unwrap().is_empty());
        }
    }
}
