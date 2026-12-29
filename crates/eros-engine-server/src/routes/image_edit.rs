// SPDX-License-Identifier: AGPL-3.0-only
//! `POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`
//!
//! Revise a picture the character already sent: the consumer names the image
//! turn and says what to change ("换套衣服"), and the engine composes a new
//! image prompt from that picture's subject and force-emits an image turn for
//! it. The engine composes; the consumer draws — the delegation contract from
//! v0.7.1 is unchanged, and the persisted row is an ordinary image turn, so
//! history discovery and the v1 recovery endpoint work on it unmodified.
//!
//! With `persist_instruction` the instruction additionally lands as an
//! ordinary `role='user'` row quoting the source turn, and the new image row
//! hangs off it — after which the whole turn is shape-identical to a chat-path
//! image turn.
//!
//! Nothing else about a turn runs here by default: no PDE verdict, no
//! affinity, no insight or memory extraction, no queue. A persisted
//! instruction row is visible to later turns' pipelines like any user
//! message; this call triggers none of them. Two opt-ins widen that:
//!
//! - `evaluate_affinity`: the turn (instruction vs. the new picture's
//!   caption) goes through the standard per-turn affinity judge, detached —
//!   and nothing else.
//! - `reply_with_text` (requires `persist_instruction`; overrides
//!   `evaluate_affinity`): the edit becomes a full chat turn. The value is
//!   the probability that the character also says something with the picture
//!   — the dice stand in for the PDE, which this endpoint never consults —
//!   and the whole post-turn pipeline (affinity, memory, insights) runs
//!   afterward, exactly as after a chat turn. The text half takes `tier` and
//!   `prompt_traits` with the chat path's meaning: the tier picks the
//!   companion model and gates the traits.

use axum::extract::{Extension, Path, State};
use axum::http::HeaderMap;
use axum::Json;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use ulid::Ulid;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::types::{
    ActionPlan, ActionType, DecisionInput, Event, ImageRef, PromptTrait, QuotedMessage, ReplyStyle,
};
use eros_engine_llm::model_config::StyleKey;
use eros_engine_store::activity::ActivityStatus;
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::chat::{AssistantInsert, ChatRepo};
use eros_engine_store::image_events::ImageComposeEventInsert;

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::pipeline::handlers::{
    build_reply_request_with, compose_image_prompt, model_facing_assistant_text, CHAT_TASK,
};
use crate::pipeline::post_process::ProducedMessage;
use crate::pipeline::stream::{
    build_delegated_image_marker, record_compose_event, run_image_prompt_compose, split_failures,
};
use crate::pipeline::{record_generation, GenerationRecord};
use crate::routes::companion::{require_session_for_user, validate_prompt_traits, PromptTraitDto};
use crate::routes::companion_stream::{
    aspect_ratio_supported, folded_style_text, validate_style_text,
};
use crate::routes::persona::compose_chain_exhausted;
use crate::state::AppState;

/// Wire task name; also the config block name.
const EDIT_TASK: &str = "chat_image_edit_compose";
/// Same ceiling as the standalone composer's `content`.
const MAX_INSTRUCTION_CHARS: usize = 4096;
/// Same per-user in-flight cap as every other LLM entry point.
const CONCURRENT_STREAMS_PER_USER: u32 = 3;

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct ImageEditRequest {
    /// What to change, in the user's words ("换套衣服"). Required, non-blank.
    pub instruction: String,
    /// Style preset for the new picture. Default `realistic`; pass the style
    /// the source was drawn with — the engine does not record it.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub style: Option<StyleKey>,
    /// The style in the user's own words, at most 300 characters: the composer
    /// reads it in place of `style`, and the finished prompt leaves out the
    /// preset's sentence. Blank counts as absent.
    #[serde(default)]
    pub style_text: Option<String>,
    /// Same allow-list as the chat path. Defaults to the source turn's
    /// `aspect_ratio`.
    #[serde(default)]
    pub aspect_ratio: Option<String>,
    /// `[tasks.chat_image_edit_compose].filter_prompt` variant, with the same
    /// selection rules as the chat path's `image.prompt_variant`.
    #[serde(default)]
    pub prompt_variant: Option<String>,
    /// Persist the instruction as a `role='user'` chat message quoting the
    /// source image turn (`metadata.reply_to_message_id`), and hang the new
    /// image row off it. The persisted row is an ordinary user message —
    /// visible to companion context, memory extraction and later affinity
    /// evaluation like anything else the user said. Default false: the
    /// audit-only contract, byte-for-byte.
    #[serde(default)]
    pub persist_instruction: bool,
    /// Run this edit through the per-turn affinity judge: the instruction is
    /// what the user said, the new picture's caption is what the character
    /// answered. Detached — the response never waits on the judge. Orthogonal
    /// to `persist_instruction`; when an instruction row was persisted it
    /// anchors the affinity event. Default false: an edit does not move
    /// affinity unless the consumer says so. Overridden by `reply_with_text`
    /// (present + `persist_instruction`): the full pipeline it starts already
    /// includes the affinity judge.
    #[serde(default)]
    pub evaluate_affinity: bool,
    /// Treat this edit as a full chat turn. Requires `persist_instruction`
    /// (ignored without it). When present, the whole post-turn pipeline runs —
    /// affinity, memory, insights, exactly as after a chat turn — and the
    /// value is the probability that the character also says something with
    /// the picture: `0` = `reply_image` every time, `1` = `reply_text_image`
    /// every time, in between the engine rolls (the dice stand in for the PDE,
    /// which this endpoint never consults). The text half is a real
    /// companion-model reply driven by the persisted instruction row. Absent =
    /// none of this: the endpoint's classic contract.
    #[serde(default)]
    pub reply_with_text: Option<f64>,
    /// Tier for the text half — selects the `[tasks.chat_companion.tiers.<tier>]`
    /// model and `allow_traits`, exactly as on the chat path. Inert unless
    /// `reply_with_text` rolls a text half.
    #[serde(default)]
    pub tier: Option<String>,
    /// Prompt traits for the text half — same shape, limits and tier gating
    /// as the chat path (see docs/prompt-traits.md). Validated on every call;
    /// injected only into a rolled text half.
    #[serde(default)]
    pub prompt_traits: Option<Vec<PromptTraitDto>>,
    /// The user's IANA timezone — same rules as the chat body. Only a rolled
    /// text half reads it (its `[now]`), and records it on that row.
    #[serde(default)]
    pub user_timezone: Option<String>,
    /// ISO 3166-1 alpha-2 country — same rules as the chat body.
    #[serde(default)]
    pub user_country: Option<String>,
    /// ISO 3166-2 subdivision without the country prefix — same rules as the
    /// chat body.
    #[serde(default)]
    pub user_region: Option<String>,
    /// Sealed eros-character v1 card (docs/byoc.md). Required on a BYOC
    /// instance; refused on any other. Accepted on this route, with the
    /// deployment's `X-Byoc-Caller-Secret` header.
    #[serde(default)]
    pub character: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ImageEditResponse {
    /// The new assistant message.
    #[schema(value_type = String)]
    pub message_id: Uuid,
    /// The image turn this revises.
    #[schema(value_type = String)]
    pub edit_of: Uuid,
    /// Base64 (STANDARD) of the UTF-8 composed prompt — the same encoding as
    /// the SSE `image_request` frame, so an existing draw path consumes it
    /// unchanged.
    pub composed_prompt: String,
    /// Always `"previous"`: on an edit turn that means the `edit_of` picture.
    pub image_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aspect_ratio: Option<String>,
    /// The composer's caption for the new picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// The persisted instruction message, when `persist_instruction` was set.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub instruction_message_id: Option<Uuid>,
    /// What this turn is: `reply_text_image` when the `reply_with_text` dice
    /// rolled a text half and it landed, `reply_image` otherwise (including
    /// every call without `reply_with_text`).
    pub action_type: String,
    /// The character's text half, when the turn is `reply_text_image`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_text: Option<String>,
}

/// The edit composer's payload. Mirrors `compose_user_payload`'s five slots,
/// with `[原图]` replacing `[最近场景]`/`[对方最新消息]`. Pure.
pub(crate) fn compose_edit_payload(
    appearance: &str,
    source_subject: &str,
    source_caption: Option<&str>,
    instruction: &str,
    style: &str,
    aspect_ratio: &str,
) -> String {
    let subject = source_subject.trim();
    let mut original = if subject.is_empty() {
        "（无）".to_string()
    } else {
        subject.to_string()
    };
    if let Some(c) = source_caption.map(str::trim).filter(|s| !s.is_empty()) {
        original.push('\n');
        original.push_str(c);
    }
    format!(
        "[人物外观]\n{appearance}\n\n[原图]\n{original}\n\n[修改要求]\n{instruction}\n\n[风格]\n{style}\n\n[画幅]\n{aspect_ratio}"
    )
}

/// `compose_edit_payload` with the persona's appearance and the placeholders
/// the prompt expects for empty slots — the edit-side twin of
/// `render_compose_payload`.
fn render_edit_payload(
    persona: &eros_engine_core::persona::CompanionPersona,
    source_subject: &str,
    source_caption: Option<&str>,
    instruction: &str,
    aspect_ratio: Option<&str>,
    style: &str,
) -> String {
    let appearance = crate::prompt::meta_str(persona, "appearance")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("（无）");
    compose_edit_payload(
        appearance,
        source_subject,
        source_caption,
        instruction,
        style,
        aspect_ratio.unwrap_or("（未指定）"),
    )
}

/// The audit row's `inputs`: seven keys, engine-supplied, never concatenated.
/// The `source` column says which shape to expect (the chat composer writes
/// five).
fn compose_edit_inputs_json(
    persona: &eros_engine_core::persona::CompanionPersona,
    source_message_id: Uuid,
    source_subject: &str,
    source_caption: Option<&str>,
    instruction: &str,
    style: &str,
    aspect_ratio: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "appearance": crate::prompt::meta_str(persona, "appearance")
            .map(str::trim)
            .unwrap_or(""),
        "source_message_id": source_message_id.to_string(),
        "source_subject": source_subject.trim(),
        "source_caption": source_caption.map(str::trim).unwrap_or(""),
        "instruction": instruction.trim(),
        "style": style,
        "aspect_ratio": aspect_ratio.unwrap_or(""),
    })
}

fn validate(req: &ImageEditRequest) -> Result<(), AppError> {
    if req.instruction.trim().is_empty() {
        return Err(AppError::Unprocessable(
            "instruction must not be blank".into(),
        ));
    }
    if req.instruction.chars().count() > MAX_INSTRUCTION_CHARS {
        return Err(AppError::Unprocessable(
            "instruction exceeds 4096 chars".into(),
        ));
    }
    validate_style_text(req.style_text.as_deref())?;
    if let Some(ar) = req.aspect_ratio.as_deref() {
        if !aspect_ratio_supported(ar) {
            return Err(AppError::Unprocessable("unsupported aspect_ratio".into()));
        }
    }
    if let Some(p) = req.reply_with_text {
        // NaN fails the range test too — refused, never rolled.
        if !(0.0..=1.0).contains(&p) {
            return Err(AppError::Unprocessable(
                "reply_with_text must be within [0, 1]".into(),
            ));
        }
    }
    Ok(())
}

/// The text half of a rolled full turn — everything the assistant row and the
/// response need from the chat-model call. `reply: None` with populated
/// failure columns = the call was made and failed (or came back blank); the
/// turn degrades to `reply_image` and the columns keep the evidence.
#[derive(Default)]
struct TextOutcome {
    reply: Option<String>,
    generation_id: Option<String>,
    llm_attempts: Option<serde_json::Value>,
    gateway_errors: Option<serde_json::Value>,
    /// Trait tags that survived tier gating — the chat path's audit copy on
    /// the assistant row. Empty when no text call was made.
    injected_tags: Vec<String>,
}

/// The full-turn Event: the persisted instruction row is the driving user
/// message, the quote is the picture being revised (with the exchange that
/// produced it), and `tier` / `prompt_traits` are the caller's, as on a chat
/// request; everything else is what an ordinary chat request defaults to.
fn edit_turn_event(
    instruction: String,
    instruction_row_id: Uuid,
    quote: Option<QuotedMessage>,
    tier: Option<String>,
    prompt_traits: Vec<PromptTrait>,
) -> Event {
    Event::UserMessage {
        content: instruction,
        message_id: instruction_row_id,
        prompt_traits,
        audit: None,
        tier,
        memory_scope: Default::default(),
        affinity_scope: Default::default(),
        quote,
        action: None,
        outfit: None,
        fkk: false,
    }
}

/// A minimal ActionPlan for a turn no PDE decided: neutral delivery, zero
/// rule deltas.
fn edit_turn_plan(action: ActionType) -> ActionPlan {
    ActionPlan {
        action_type: action,
        reply_style: ReplyStyle::Neutral,
        affinity_deltas: Default::default(),
        energy_cost: 0.0,
        context_hints: vec![],
        reply_mode: None,
        nudges: eros_engine_core::types::TurnNudges::default(),
        clothing: None,
        image_caption: None,
        image_ref: ImageRef::Previous,
        aspect_ratio: None,
        action_response: None,
        refusal_free: false,
    }
}

/// Run the companion chain once, non-streaming, off the persisted instruction
/// row — the rolled text half of a full-turn edit. `quote` is the picture
/// being revised (the prompt's `[quote]` block) and `caption` the new
/// picture's, folded in as a context hint — the text half is generated before
/// the image row lands, so this is the only way it sees either side of the
/// revision. `tier` and `prompt_traits` reach the prompt builder the way a
/// chat request's do: the tier picks the companion model and gates the
/// traits. `relationship` is where the affinity lives: the parent of a
/// date's session, else `session_id` itself. Fail-open everywhere: any
/// failure (affinity load, request build, LLM error, blank reply) returns a
/// text-less outcome and the turn degrades to `reply_image` — the picture is
/// the turn's substance.
#[allow(clippy::too_many_arguments)]
async fn generate_reply_text(
    state: &AppState,
    persona: &CompanionPersona,
    session_id: Uuid,
    relationship: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    instruction_row_id: Uuid,
    instruction: &str,
    quote: Option<QuotedMessage>,
    caption: Option<&str>,
    tier: Option<String>,
    prompt_traits: Vec<PromptTrait>,
    now: &crate::prompt::NowContext,
) -> TextOutcome {
    // Decayed in memory as the chat turn does, so the prompt (recall gate
    // included) reads the same tiers a text turn would.
    let affinity = match (AffinityRepo { pool: &state.pool })
        .load_or_create(relationship, user_id, instance_id)
        .await
    {
        Ok(mut a) => {
            a.apply_time_decay();
            a.refresh_endpoints(&state.config.affinity_tuning);
            a
        }
        Err(e) => {
            tracing::warn!("image_edit text half: affinity load_or_create failed: {e}");
            return TextOutcome::default();
        }
    };
    let signals = match crate::pipeline::compute_signals_for_session(
        &state.pool,
        session_id,
        &affinity,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("image_edit text half: compute_signals failed: {e}");
            return TextOutcome::default();
        }
    };
    let input = DecisionInput {
        event: edit_turn_event(
            instruction.to_string(),
            instruction_row_id,
            quote,
            tier,
            prompt_traits,
        ),
        affinity,
        persona: persona.clone(),
        signals,
    };
    let mut plan = edit_turn_plan(ActionType::ReplyTextImage);
    if let Some(c) = caption.map(str::trim).filter(|s| !s.is_empty()) {
        // The new picture rides along as an inner-state hint so the words
        // match what the picture now shows. Prose-woven on purpose: a labeled
        // "新照片：…" shape reads as a marker format and the model echoes it
        // into the reply as a bracket block; weaving the caption into a
        // sentence leaves nothing to echo. Present tense "already sent" —
        // otherwise the reply narrates going off to make the edit.
        plan.context_hints = vec![format!(
            "你已经按对方的要求把照片改好，随这条回复一起发出——新照片里{c}。照片已经在对方眼前，直接说贴着它的话"
        )];
    }
    // No carried outfit: the reply sent with an edited picture carries none
    // from an earlier picture (spec 2026-11-28-wardrobe-steward-design.md §6).
    let (mut chat_req, injected_tags) = match build_reply_request_with(
        state,
        &input,
        &plan,
        session_id,
        user_id,
        instance_id,
        instruction_row_id,
        now,
        false,
        &crate::pipeline::turn::TurnFacts::default(),
        None,
        eros_engine_core::tone::Tone::Default,
        false,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("image_edit text half: build_reply_request_with failed: {e}");
            return TextOutcome::default();
        }
    };
    // A chat reply written in the default tone, for the body rules that name
    // tones.
    chat_req.tone = Some(eros_engine_core::tone::Tone::Default.as_str().into());
    let model_for_audit = chat_req.model.clone();
    let limit = state.model_config.task_timeout(CHAT_TASK);
    let called = crate::pipeline::within(limit, state.openrouter.execute(chat_req)).await;
    // A chain error already carries every hop; anything else, an elapsed
    // deadline included, becomes one recorded attempt — same salvage as the
    // affinity evaluator.
    let answered = match called {
        Ok(Ok(resp)) => Ok(resp),
        Ok(Err(e)) => {
            tracing::warn!("image_edit text half: companion call failed: {e}");
            Err(match &e {
                eros_engine_llm::LlmError::Chain { failures } if !failures.is_empty() => {
                    failures.clone()
                }
                other => vec![eros_engine_llm::failure::AttemptFailure::from_llm_error(
                    CHAT_TASK,
                    &model_for_audit,
                    other,
                )],
            })
        }
        Err(limit) => {
            tracing::warn!("image_edit text half: companion call timed out after {limit:?}");
            Err(vec![eros_engine_llm::failure::AttemptFailure::Gateway(
                eros_engine_llm::failure::GatewayError {
                    task: CHAT_TASK.into(),
                    model: Some(model_for_audit),
                    kind: eros_engine_llm::failure::GatewayKind::TotalTimeout,
                    message: format!("companion call timeout after {}s", limit.as_secs()),
                },
            )])
        }
    };
    match answered {
        Ok(resp) => {
            let generation_id = record_generation(
                &state.pool,
                GenerationRecord {
                    task: CHAT_TASK,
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
            let (llm_attempts, gateway_errors) = split_failures(&resp.failures);
            // Layer 0, as on every served chat reply: keyed by the served
            // hop's bare id, before the blank check.
            let stripped = eros_engine_llm::model_config::apply_output_regex(
                &state.output_regex,
                &eros_engine_llm::provider::bare_model_id(
                    resp.served_hop.as_deref().unwrap_or_default(),
                ),
                &resp.reply,
            );
            // An empty text half is an image-only reply, not silence — same
            // rule as the chat path's reply_text_image contract.
            let trimmed = stripped.cleaned.trim();
            let reply = (!trimmed.is_empty()).then(|| trimmed.to_string());
            TextOutcome {
                reply,
                generation_id,
                llm_attempts,
                gateway_errors,
                injected_tags,
            }
        }
        Err(failures) => {
            let (llm_attempts, gateway_errors) = split_failures(&failures);
            TextOutcome {
                reply: None,
                generation_id: None,
                llm_attempts,
                gateway_errors,
                injected_tags,
            }
        }
    }
}

#[cfg(test)]
mod payload_tests {
    use super::compose_edit_payload;

    #[test]
    fn edit_payload_renders_every_slot() {
        let out = compose_edit_payload(
            "银发红瞳",
            "在天台看夕阳的少女",
            Some("在天台看夕阳"),
            "换套衣服",
            "anime",
            "3:4",
        );
        assert!(out.contains("[人物外观]\n银发红瞳"), "got {out}");
        assert!(
            out.contains("[原图]\n在天台看夕阳的少女\n在天台看夕阳"),
            "got {out}"
        );
        assert!(out.contains("[修改要求]\n换套衣服"), "got {out}");
        assert!(out.contains("[风格]\nanime"), "got {out}");
        assert!(out.contains("[画幅]\n3:4"), "got {out}");
    }

    #[test]
    fn edit_payload_omits_the_caption_line_when_absent() {
        let out = compose_edit_payload("银发红瞳", "少女", None, "换套衣服", "anime", "3:4");
        assert!(out.contains("[原图]\n少女\n\n[修改要求]"), "got {out}");

        let blank =
            compose_edit_payload("银发红瞳", "少女", Some("  "), "换套衣服", "anime", "3:4");
        assert!(blank.contains("[原图]\n少女\n\n[修改要求]"), "got {blank}");
    }

    #[test]
    fn edit_payload_placeholders_an_empty_source_subject() {
        // A source drawn through the portrait fallback has no subject; the
        // composer still works from appearance plus instruction.
        let out = compose_edit_payload("银发红瞳", "   ", None, "换套衣服", "anime", "3:4");
        assert!(out.contains("[原图]\n（无）"), "got {out}");
    }

    #[test]
    fn edit_inputs_json_has_exactly_the_seven_documented_keys() {
        // A renamed or dropped key on this audit row is a silent contract
        // break for anyone reading `engine.chat_images_events`; lock the key
        // SET so it fails here instead of shipping.
        use eros_engine_core::persona::{CompanionPersona, PersonaGenome, PersonaInstance};
        let iid = uuid::Uuid::new_v4();
        let gid = uuid::Uuid::new_v4();
        let persona = CompanionPersona {
            instance_id: iid,
            genome: PersonaGenome {
                id: Some(gid),
                name: "Mia".into(),
                system_prompt: "You are Mia.".into(),
                tip_personality: Some("normal".into()),
                art_metadata: serde_json::json!({ "appearance": "银发红瞳" }),
                phases: Vec::new(),
            },
            instance: PersonaInstance {
                id: iid,
                genome_id: Some(gid),
                owner_uid: uuid::Uuid::new_v4(),
                status: "active".into(),
            },
            items: vec![],
        };
        let value = super::compose_edit_inputs_json(
            &persona,
            uuid::Uuid::new_v4(),
            "在天台看夕阳的少女",
            Some("在天台看夕阳"),
            "换套衣服",
            "anime",
            Some("3:4"),
        );
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "appearance",
                "aspect_ratio",
                "instruction",
                "source_caption",
                "source_message_id",
                "source_subject",
                "style",
            ],
            "got {value}"
        );
    }
}

/// Revise an existing image turn.
///
/// By default the instruction is an input to a picture: it is recorded on the
/// audit row, never as a chat message, and the new assistant row inherits the
/// source's `user_message_id` — the edit belongs to the turn the original
/// picture answered. With `persist_instruction` the instruction is persisted
/// as a `role='user'` message quoting the source turn, and the new row hangs
/// off it — the user asked the character for a revision, and history replays
/// the exchange.
#[utoipa::path(
    post,
    path = "/v2/comp/session/{session_id}/message/{message_id}/image/edit",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id"),
        ("message_id" = Uuid, Path, description = "The image turn to revise"),
        ("X-Byoc-Caller-Secret" = Option<String>, Header,
            description = "The deployment's BYOC_CALLER_SECRET; required when the body carries `character`")
    ),
    request_body = ImageEditRequest,
    responses(
        (status = 200, body = ImageEditResponse),
        (status = 400, description = "`character` missing on a BYOC instance, present on any other, or not a valid sealed card"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session; or `byoc_forbidden` (the caller secret is missing or wrong) / `byoc_card_rejected` (the card does not open under the instance's key)"),
        (status = 404, description = "session or message not found"),
        (status = 409, description = "the message is not an image turn; or `activity_ended` (the session is a date that has ended)"),
        (status = 422, description = "blank instruction or unsupported aspect_ratio"),
        (status = 429, description = "per-user in-flight cap reached"),
        (status = 501, description = "no image composer configured on this deployment"),
        (status = "5XX", description = "composer chain exhausted; the provider's own status \
            passes through, same body as the compose endpoint")
    ),
    security(("bearer" = []))
)]
async fn edit_image(
    State(state): State<AppState>,
    Path((session_id, message_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    headers: HeaderMap,
    Json(req): Json<ImageEditRequest>,
) -> Result<Json<ImageEditResponse>, AppError> {
    // A card is accepted only from the deployment's own server, checked
    // before anything else (spec 2026-10-16-byoc §4).
    if req.character.is_some() {
        crate::byoc::admit(&state.config.keys(crate::state::Gate::Byoc), &headers)?;
    }
    // Ownership and state first, body second: a caller must not learn that
    // their aspect_ratio was invalid on a session they do not own.
    let session = require_session_for_user(&state, session_id, user_id).await?;
    if session.channel == "group" {
        return Err(AppError::Conflict("wrong_channel".into()));
    }
    let chat_repo = ChatRepo { pool: &state.pool };
    let source = chat_repo
        .message_by_id_in_session(session_id, message_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such message".into()))?;
    let marker = source
        .metadata
        .as_ref()
        .and_then(|m| m.get("image"))
        .cloned()
        .ok_or_else(|| AppError::Conflict("not an image turn".into()))?;
    // Without `persist_instruction` the edit belongs to the turn the source
    // answered, and a source with no turn (a life event's picture) has nothing
    // to attach to. With it, the new user row is the anchor and the source's
    // is never read — `None` here means exactly that branch.
    let source_user_message_id = if req.persist_instruction {
        None
    } else {
        Some(source.user_message_id.ok_or_else(|| {
            AppError::Conflict("source image turn has no originating user message".into())
        })?)
    };
    let instance_id = session
        .instance_id
        .ok_or_else(|| AppError::Conflict("session has no persona instance".into()))?;

    validate(&req)?;
    let prompt_traits = validate_prompt_traits(req.prompt_traits.as_deref().unwrap_or(&[]))?;

    let user_locale = crate::holiday::UserLocale::resolve(
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );

    if !state.model_config.has_task(EDIT_TASK)
        && !state.model_config.has_task("chat_image_prompt_compose")
    {
        return Err(AppError::NotImplemented(
            "no image composer is configured on this deployment".into(),
        ));
    }

    // The persona: the genome's, or a BYOC instance's opened from the
    // request's card. It stays in memory for the rest of the request. A
    // refused card answers before a slot is taken, as on the stream route.
    let persona = crate::byoc::load_instance(&state, instance_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such instance".into()))?
        .into_persona(req.character.as_deref())?;
    // A picture from a date: the relationship's state is the parent's (spec
    // 2026-11-12-activity-sub-session-design.md §5.1), and its turns are not
    // judged one by one. Messages stay in `session_id`.
    let turn = crate::pipeline::activity::turn_session(&state.pool, session_id).await?;
    // A date's own session takes no more turns once its clock is out, an edit
    // included: it answers as a send does, before anything is written.
    if session.channel == "activity"
        && !turn
            .activity
            .as_ref()
            .is_some_and(|a| a.status_at(chrono::Utc::now()) == ActivityStatus::Ongoing)
    {
        return Err(crate::pipeline::activity::ended());
    }
    let (relationship, on_date) = (turn.relationship, turn.activity.is_some());

    // Same per-user in-flight pool as chat, voice and the compose endpoint:
    // this is one more user-triggered LLM call.
    let _guard = state
        .stream_slots
        .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
        .ok_or_else(|| AppError::TooManyRequests("per-user in-flight cap reached".into()))?;

    let source_subject = marker
        .get("prompt")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let source_caption = marker.get("caption").and_then(|v| v.as_str());
    let aspect_ratio = req.aspect_ratio.clone().or_else(|| {
        marker
            .get("aspect_ratio")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    });
    let style_key = req.style.unwrap_or_default();
    let style_text = folded_style_text(req.style_text.as_deref());
    // The user's own words leave the preset out of the finished prompt.
    let preset = style_text.is_none().then_some(style_key);
    let style_str = style_text.unwrap_or_else(|| {
        serde_json::to_value(style_key)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_else(|| "realistic".to_string())
    });
    let instruction = req.instruction.trim().to_string();

    let resolved = state
        .model_config
        .resolve_image_edit_compose(req.prompt_variant.as_deref())
        .expect("has_task checked above");
    let run = run_image_prompt_compose(
        &state,
        Some(session_id),
        &resolved,
        &render_edit_payload(
            &persona,
            source_subject,
            source_caption,
            &instruction,
            aspect_ratio.as_deref(),
            &style_str,
        ),
        EDIT_TASK,
    )
    .await;

    let inputs = compose_edit_inputs_json(
        &persona,
        message_id,
        source_subject,
        source_caption,
        &instruction,
        &style_str,
        aspect_ratio.as_deref(),
    );
    let (llm_attempts, gateway_errors) = split_failures(&run.failures);

    let Some(outcome) = run.outcome else {
        // No portrait fallback here: an edit that ignored its instruction is
        // worse than an error, and the caller can retry.
        record_compose_event(
            &state.pool,
            ImageComposeEventInsert {
                llm_attempts,
                gateway_errors,
                source: "image_edit",
                user_id,
                instance_id: Some(instance_id),
                session_id: Some(session_id),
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
            EDIT_TASK,
        ));
    };

    let composed_prompt = compose_image_prompt(preset, &persona, &outcome.prompt);
    let compose_event_id = record_compose_event(
        &state.pool,
        ImageComposeEventInsert {
            llm_attempts,
            gateway_errors,
            source: "image_edit",
            user_id,
            instance_id: Some(instance_id),
            session_id: Some(session_id),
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

    // ULID-shaped id, like every other assistant row.
    let new_id: Uuid = Ulid::new().into();
    let image_marker = build_delegated_image_marker(
        &outcome.prompt,
        outcome.caption.as_deref(),
        aspect_ratio.as_deref(),
        outcome.variant.as_deref(),
        Some(outcome.model.as_str()),
        outcome.generation_id.as_deref(),
        compose_event_id,
        eros_engine_core::types::ImageRef::Previous,
        Some(message_id),
    );
    let marker_metadata = serde_json::json!({ "image": image_marker });

    // `reply_with_text` present + `persist_instruction` ⇒ the edit is a full
    // chat turn: the dice decide the text half, and the whole post-turn
    // pipeline runs afterward. `text_half` is `Some` exactly in this mode.
    // Only a ROLLED text half takes the two-step persistence path — the
    // instruction row must land first to drive the chat prompt, and the text
    // call between the two inserts keeps their `sent_at` apart. A turn with
    // no text call stays on the atomic insert, whose explicit +1µs nudge
    // already owns that ordering.
    let full_turn = req.persist_instruction && req.reply_with_text.is_some();
    // The dice stand in for the PDE: p=0 never rolls, p=1 always does.
    let rolled_text = full_turn && rand::random::<f64>() < req.reply_with_text.unwrap_or(0.0);
    let (instruction_message_id, text_half) = if rolled_text {
        let umid = chat_repo
            .insert_instruction_row(session_id, &instruction, message_id)
            .await?;
        // The [quote] block: the picture being revised, carrying the user
        // message that asked for it so the exchange arrives whole. Trigger
        // fetch failure degrades to quoting the picture alone — the quote is
        // context, never worth failing the turn over.
        let trigger = match source.user_message_id {
            Some(trigger_id) => match chat_repo
                .message_by_id_in_session(session_id, trigger_id)
                .await
            {
                Ok(row) => row.map(|m| m.content),
                Err(e) => {
                    tracing::warn!("image_edit text half: quote trigger fetch failed: {e}");
                    None
                }
            },
            None => None,
        };
        let quote = QuotedMessage {
            message_id: source.id,
            role: source.role.clone(),
            content: model_facing_assistant_text(&source, false),
            sent_at: source.sent_at,
            trigger,
        };
        let text = generate_reply_text(
            &state,
            &persona,
            session_id,
            relationship,
            user_id,
            instance_id,
            umid,
            &instruction,
            Some(quote),
            outcome.caption.as_deref(),
            req.tier.clone(),
            prompt_traits.clone(),
            &crate::prompt::NowContext::for_user(&user_locale, chrono::Utc::now()),
        )
        .await;
        // The chat path's audit copy next to the image marker: the tags that
        // actually injected, and the tier only when the request carried one.
        let mut metadata = marker_metadata;
        metadata["prompt_traits"] = serde_json::json!(text.injected_tags);
        if let Some(t) = req.tier.as_deref() {
            metadata["tier"] = serde_json::json!(t);
        }
        if let Some(m) = metadata.as_object_mut() {
            crate::holiday::record_raw(
                m,
                req.user_timezone.as_deref(),
                req.user_country.as_deref(),
                req.user_region.as_deref(),
            );
        }
        let insert = AssistantInsert {
            id: new_id,
            content: text.reply.clone().unwrap_or_default(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: text.generation_id.clone(),
            filter_audit: None,
            metadata: Some(metadata),
            llm_attempts: text.llm_attempts.clone(),
            gateway_errors: text.gateway_errors.clone(),
            speaker_session_id: None,
        };
        chat_repo
            .insert_assistant_batch(session_id, umid, &[insert])
            .await?;
        // Separate transactions have separate `now()`s; make the ordering a
        // guarantee rather than a timing fact.
        chat_repo.nudge_sent_at_after(new_id, umid).await?;
        (Some(umid), Some(text))
    } else {
        let insert = AssistantInsert {
            id: new_id,
            content: String::new(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: None,
            filter_audit: None,
            metadata: Some(marker_metadata),
            llm_attempts: None,
            gateway_errors: None,
            speaker_session_id: None,
        };
        match source_user_message_id {
            Some(umid) => {
                chat_repo
                    .insert_assistant_batch(session_id, umid, &[insert])
                    .await?;
                (None, None)
            }
            None => (
                Some(
                    chat_repo
                        .insert_instruction_turn(session_id, &instruction, message_id, &insert)
                        .await?,
                ),
                // A full turn whose dice missed still runs the pipeline —
                // a text-less outcome, exactly like a failed text half.
                full_turn.then(TextOutcome::default),
            ),
        }
    };

    if let Some(text) = &text_half {
        // Full turn: spawn the same post-turn pipeline a chat turn gets —
        // affinity (this overrides `evaluate_affinity`; the pipeline judges on
        // its own), memory and insights, each behind its own existing gate.
        let action = if text.reply.is_some() {
            ActionType::ReplyTextImage
        } else {
            ActionType::ReplyImage
        };
        let produced = vec![ProducedMessage {
            message_id: new_id,
            full_text: text.reply.clone().unwrap_or_default(),
            action,
        }];
        let state_bg = state.clone();
        let instruction_bg = instruction.clone();
        let caption_bg = outcome.caption.clone();
        let tier_bg = req.tier.clone();
        let umid_bg = instruction_message_id.expect("full turn persisted the instruction");
        let persona_bg = persona.clone();
        tokio::spawn(async move {
            // A full turn counts as contact: reset the ghost streak the way
            // the chat stream does before spawning post_process.
            if let Err(e) = sqlx::query(
                "UPDATE engine.companion_affinity SET ghost_streak = 0, updated_at = now() \
                 WHERE session_id = $1 AND ghost_streak <> 0",
            )
            .bind(relationship)
            .execute(&state_bg.pool)
            .await
            {
                tracing::warn!("image_edit: ghost streak reset failed: {e}");
            }
            let mut plan = edit_turn_plan(action);
            plan.image_caption = caption_bg;
            crate::pipeline::post_process::run(
                state_bg,
                session_id,
                user_id,
                instance_id,
                persona_bg,
                // post_process never reads the quote; skip rebuilding it.
                edit_turn_event(instruction_bg, umid_bg, None, tier_bg, prompt_traits),
                plan,
                produced,
                user_locale,
            )
            .await;
        });
    } else if req.evaluate_affinity {
        // Opt-in affinity slice: judge (instruction, new caption) as one turn,
        // detached like post_process — the response never waits on the judge.
        // Zero rule deltas (no PDE ran) and a zero-axis scope (this request
        // injects no affinity, so no feeling-clause rewrite). Unreachable in
        // full-turn mode, whose pipeline already includes the judge. On a
        // date the turn is recorded unjudged, as every date turn is.
        let eval_text = crate::pipeline::post_process::affinity_eval_text(
            ActionType::ReplyImage,
            "",
            outcome.caption.as_deref(),
        );
        let task_state = state.clone();
        let instruction = instruction.clone();
        let persona = persona.clone();
        tokio::spawn(async move {
            crate::pipeline::post_process::run_affinity_turn(
                &task_state,
                relationship,
                user_id,
                instance_id,
                &persona,
                ActionType::ReplyImage,
                &instruction,
                &eval_text,
                eros_engine_core::affinity::AffinityDeltas::default(),
                eros_engine_core::scope::AffinityScope::none(),
                instruction_message_id,
                None,
                false,
                &[],
                user_locale.timezone,
                on_date,
                Default::default(),
                eros_engine_core::affinity_window::TurnKind::Typed,
            )
            .await;
        });
    }

    let reply_text = text_half.and_then(|t| t.reply);
    Ok(Json(ImageEditResponse {
        message_id: new_id,
        edit_of: message_id,
        composed_prompt: base64::engine::general_purpose::STANDARD
            .encode(composed_prompt.as_bytes()),
        image_ref: "previous".into(),
        aspect_ratio,
        caption: outcome.caption,
        instruction_message_id,
        action_type: if reply_text.is_some() {
            "reply_text_image".into()
        } else {
            "reply_image".into()
        },
        reply_text,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(edit_image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use serde_json::json;
    use sqlx::PgPool;
    use std::sync::Arc;
    use uuid::Uuid;
    use wiremock::matchers::path as wm_path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_genome, seed_instance, seed_session, send_request,
    };

    /// State with an edit-capable composer pointed at the mock.
    fn with_composer(mut state: AppState, mock_uri: &str, toml: &str) -> AppState {
        state.model_config =
            Arc::new(eros_engine_llm::model_config::ModelConfig::from_toml_str(toml).unwrap());
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{mock_uri}/api/v1/chat/completions"),
            ),
        );
        state
    }

    const EDIT_TASK_TOML: &str = "[tasks.chat_image_edit_compose]\nmodel = \"editor\"\n";
    /// No `[tasks.chat_image_edit_compose]` — the config every existing
    /// deployment is already in. Exercises the fallback branch of
    /// `resolve_image_edit_compose` and the handler's
    /// `.expect("has_task checked above")`.
    ///
    /// The compose block carries its own `filter_prompt` so the fallback test
    /// below has something to prove was NOT used — without it, a handler that
    /// wrongly reused the chat composer's prompt would still pass.
    const COMPOSE_ONLY_TOML: &str = "[tasks.chat_image_prompt_compose]\nmodel = \"composer\"\nfilter_prompt = \"CHAT COMPOSER PROMPT MUST NOT BE USED FOR EDITS\"\n";

    /// A user row plus an assistant image turn pointing back at it. Returns
    /// (user_message_id, image_message_id).
    async fn seed_image_turn(pool: &PgPool, session_id: Uuid) -> (Uuid, Uuid) {
        let umid: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', '拍张照') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let mid: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
               (session_id, role, content, assistant_action_type, user_message_id, metadata) \
             VALUES ($1, 'assistant', '', 'reply', $2, $3) RETURNING id",
        )
        .bind(session_id)
        .bind(umid)
        .bind(json!({ "image": {
            "prompt": "在天台看夕阳的少女",
            "caption": "在天台看夕阳",
            "image_ref": "face",
            "aspect_ratio": "3:4"
        }}))
        .fetch_one(pool)
        .await
        .unwrap();
        (umid, mid)
    }

    async fn seed_text_turn(pool: &PgPool, session_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, assistant_action_type) \
             VALUES ($1, 'assistant', '在的', 'reply') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn mount_editor(mock: &MockServer) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-edit",
                "model": "served/editor",
                "choices": [{"message": {"content":
                    r#"{"prompt":"EDITED SUBJECT","caption":"换了条裙子"}"#}}],
            })))
            .mount(mock)
            .await;
    }

    fn edit_req(
        session_id: Uuid,
        message_id: Uuid,
        jwt: &str,
        body: serde_json::Value,
    ) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!(
                "/v2/comp/session/{session_id}/message/{message_id}/image/edit"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn edit_on_a_group_is_wrong_channel(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let group = crate::routes::companion::testutil::seed_group_session(&pool, user_id).await;
        let msg: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'assistant', '', $2) RETURNING id",
        )
        .bind(group)
        .bind(json!({"image": {"prompt": "x"}}))
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut app = build_router(test_state(pool));
        let (status, body) = send_request(
            &mut app,
            edit_req(
                group,
                msg,
                &mint_test_jwt(user_id),
                json!({"instruction": "换套衣服"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(
            body["message"].to_string().contains("wrong_channel"),
            "{body}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_404_when_session_unknown(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, _) = send_request(
            &mut app,
            edit_req(
                Uuid::new_v4(),
                Uuid::new_v4(),
                &token,
                json!({"instruction": "换套衣服"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_403_when_session_not_owned(pool: PgPool) {
        let owner = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(Uuid::new_v4()); // someone else
        let (status, _) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "换套衣服"})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_404_when_message_not_in_session(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, _) = send_request(
            &mut app,
            edit_req(
                session_id,
                Uuid::new_v4(),
                &token,
                json!({"instruction": "换套衣服"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_409_when_not_an_image_turn(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let mid = seed_text_turn(&pool, session_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, body) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "换套衣服"})),
        )
        .await;
        // 409, NOT 404: the message was found; its state forbids the action.
        assert_eq!(status, StatusCode::CONFLICT, "body={body}");
    }

    /// A life event's picture has no originating user message: without
    /// `persist_instruction` there is no turn to attach the edit to.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_409_for_an_event_picture_without_persist_instruction(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let mid: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'assistant', '刚拍的', $2) RETURNING id",
        )
        .bind(session_id)
        .bind(json!({
            "proactive": "event",
            "image": {"prompt": "海边自拍", "caption": "海边自拍", "image_ref": "face"}
        }))
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut app = build_router(test_state(pool));
        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &mint_test_jwt(user_id),
                json!({"instruction": "换套衣服"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "body={body}");
        assert!(
            body.to_string()
                .contains("source image turn has no originating user message"),
            "body={body}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_422_on_blank_instruction_and_bad_aspect_ratio(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, _) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "   "})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        let (status, _) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "aspect_ratio": "7:3"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    /// Spec 2026-12-29-image-style-text-design.md: the user's own words are
    /// the composer's style and leave the preset out of the finished prompt.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_takes_a_style_in_the_users_own_words(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;
        let mock = MockServer::start().await;
        mount_editor(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), EDIT_TASK_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let anime = eros_engine_llm::model_config::style_preset(StyleKey::Anime);

        for (text, slot, preset) in [("水彩\n淡色", "水彩 淡色", false), (" ", "anime", true)]
        {
            let (status, body) = send_request(
                &mut app,
                edit_req(
                    session_id,
                    mid,
                    &token,
                    json!({"instruction": "换套衣服", "style": "anime", "style_text": text}),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "body={body}");
            let decoded = String::from_utf8(
                base64::engine::general_purpose::STANDARD
                    .decode(body["composed_prompt"].as_str().unwrap())
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(decoded.contains(anime), preset, "{decoded}");
            assert!(decoded.contains("EDITED SUBJECT"), "{decoded}");
            let reqs = mock.received_requests().await.unwrap();
            let sent: serde_json::Value =
                serde_json::from_slice(&reqs.last().unwrap().body).unwrap();
            let payload = sent["messages"][1]["content"].as_str().unwrap();
            assert!(
                payload.contains(&format!("[风格]\n{slot}\n\n[画幅]")),
                "{payload}"
            );
        }

        let (status, _) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "style_text": "彩".repeat(301)}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_422_when_instruction_exceeds_max_chars(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let too_long = "换".repeat(MAX_INSTRUCTION_CHARS + 1);
        let (status, _) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": too_long})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_501_when_no_composer_configured(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        // test_state's default model config has neither composer task.
        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, _) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "换套衣服"})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_502_writes_an_audit_row_and_no_message(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;

        let state = with_composer(test_state(pool.clone()), &mock.uri(), EDIT_TASK_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        // `persist_instruction` on the failing call: an exhausted composer
        // must persist neither the instruction row nor a message.
        let (status, _) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "persist_instruction": true}),
            ),
        )
        .await;
        assert!(status.is_server_error(), "got {status}");

        let (n_events, exhausted): (i64, i64) = sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE status = 'exhausted') \
             FROM engine.chat_images_events WHERE source = 'image_edit' AND session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((n_events, exhausted), (1, 1));

        // No portrait fallback: nothing was persisted as a message.
        let n_msgs: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE session_id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n_msgs, 2, "only the seeded user + image rows may exist");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_success_persists_the_turn_and_returns_the_payload(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (umid, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), EDIT_TASK_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "persist_instruction": false}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["edit_of"], json!(mid.to_string()));
        assert_eq!(body["image_ref"], json!("previous"));
        assert_eq!(body["caption"], json!("换了条裙子"));
        // Inherited from the source marker when the request omits it.
        assert_eq!(body["aspect_ratio"], json!("3:4"));
        // An explicit false is the v1 contract: no instruction row, no key.
        assert!(body.get("instruction_message_id").is_none(), "got {body}");

        use base64::Engine as _;
        let decoded = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(body["composed_prompt"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        assert!(decoded.contains("EDITED SUBJECT"), "got {decoded}");

        let new_id = Uuid::parse_str(body["message_id"].as_str().unwrap()).unwrap();
        let (content, action, row_umid, metadata): (
            String,
            Option<String>,
            Option<Uuid>,
            serde_json::Value,
        ) = sqlx::query_as(
            "SELECT content, assistant_action_type, user_message_id, metadata \
                 FROM engine.chat_messages WHERE id = $1",
        )
        .bind(new_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(content, "");
        assert_eq!(action.as_deref(), Some("reply"));
        assert_eq!(
            row_umid,
            Some(umid),
            "the edit belongs to the source's turn"
        );
        assert_eq!(metadata["image"]["edit_of"], json!(mid.to_string()));
        assert_eq!(metadata["image"]["image_ref"], json!("previous"));
        assert_eq!(metadata["image"]["prompt"], json!("EDITED SUBJECT"));

        // The audit row is linked and records the instruction.
        let compose_event_id =
            Uuid::parse_str(metadata["image"]["compose_event_id"].as_str().unwrap()).unwrap();
        let (source, status_col, instruction): (String, String, String) = sqlx::query_as(
            "SELECT source, status, inputs->>'instruction' FROM engine.chat_images_events WHERE id = $1",
        )
        .bind(compose_event_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(source, "image_edit");
        assert_eq!(status_col, "ok");
        assert_eq!(instruction, "换套衣服");

        // `task` is config routing only and never reaches the wire, so prove
        // the edit task drove this call by what DID: its model chain and its
        // built-in edit prompt.
        let reqs = mock.received_requests().await.unwrap();
        let sent = String::from_utf8_lossy(&reqs[0].body);
        assert!(
            sent.contains("editor"),
            "the edit block's model must be used: {sent}"
        );
        assert!(
            sent.contains("You revise a picture"),
            "the built-in EDIT prompt must be the system message: {sent}"
        );
        assert!(
            sent.contains("[修改要求]"),
            "the edit payload must be sent: {sent}"
        );
        assert!(
            !sent.contains("[此刻状态]"),
            "the edit payload carries no state section: {sent}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_falls_back_to_the_compose_chain_and_the_built_in_edit_prompt(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor(&mock).await;
        // Only [tasks.chat_image_prompt_compose] is configured — no
        // [tasks.chat_image_edit_compose] block at all.
        let state = with_composer(test_state(pool.clone()), &mock.uri(), COMPOSE_ONLY_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "换套衣服"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");

        // The chat composer's chain drove the call (its model is "composer"),
        // but the built-in EDIT prompt was used — never the chat composer's
        // own filter_prompt, which is written to compose from conversation
        // context, not to revise a picture.
        let reqs = mock.received_requests().await.unwrap();
        let sent = String::from_utf8_lossy(&reqs[0].body);
        assert!(
            sent.contains("composer"),
            "the compose block's model must drive the fallback chain: {sent}"
        );
        assert!(
            sent.contains("You revise a picture"),
            "the built-in EDIT prompt must be used, not the chat composer's own prompt: {sent}"
        );
        assert!(
            !sent.contains("CHAT COMPOSER PROMPT MUST NOT BE USED FOR EDITS"),
            "the chat composer's filter_prompt must never reach the edit call: {sent}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_row_is_discoverable_and_recoverable(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), EDIT_TASK_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (_, body) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "换套衣服"})),
        )
        .await;
        let new_id = body["message_id"].as_str().unwrap().to_string();
        let composed = body["composed_prompt"].as_str().unwrap().to_string();

        // History flags it like any other image turn.
        let (status, hist) = send_request(
            &mut app,
            Request::builder()
                .method("GET")
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let entry = hist
            .as_array()
            .or_else(|| hist["messages"].as_array())
            .expect("history array")
            .iter()
            .find(|e| e["id"] == json!(new_id))
            .expect("the edit row must appear in history");
        assert_eq!(entry["image"], json!(true));

        // And the v1 recovery endpoint returns the same prompt for it.
        let (status, rec) = send_request(
            &mut app,
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/comp/chat/{session_id}/messages/{new_id}/image-request"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={rec}");
        assert_eq!(rec["composed_prompt"], json!(composed));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn persist_instruction_lands_a_user_row_and_anchors_the_image_to_it(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), EDIT_TASK_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "  换套衣服  ", "persist_instruction": true}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");

        let instruction_id =
            Uuid::parse_str(body["instruction_message_id"].as_str().unwrap()).unwrap();
        let new_id = Uuid::parse_str(body["message_id"].as_str().unwrap()).unwrap();

        // The instruction row is an ordinary user message quoting the source
        // turn — the same metadata key the chat stream path writes.
        let (role, content, quote): (String, String, Option<String>) = sqlx::query_as(
            "SELECT role, content, metadata->>'reply_to_message_id' \
             FROM engine.chat_messages WHERE id = $1",
        )
        .bind(instruction_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(role, "user");
        assert_eq!(content, "换套衣服", "stored trimmed");
        assert_eq!(quote, Some(mid.to_string()));
        let marker: serde_json::Value = sqlx::query_scalar(
            "SELECT metadata -> 'image_edit' FROM engine.chat_messages WHERE id = $1",
        )
        .bind(instruction_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(marker, json!(true));

        // The image row hangs off the instruction, not the source's turn.
        let row_umid: Option<Uuid> =
            sqlx::query_scalar("SELECT user_message_id FROM engine.chat_messages WHERE id = $1")
                .bind(new_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(row_umid, Some(instruction_id));

        // History replays the whole exchange: instruction (quote handed back)
        // directly followed by the new picture.
        let (status, hist) = send_request(
            &mut app,
            Request::builder()
                .method("GET")
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let entries = hist
            .as_array()
            .or_else(|| hist["messages"].as_array())
            .expect("history array");
        let i_user = entries
            .iter()
            .position(|e| e["id"] == json!(instruction_id.to_string()))
            .expect("instruction row in history");
        let i_image = entries
            .iter()
            .position(|e| e["id"] == json!(new_id.to_string()))
            .expect("image row in history");
        assert_eq!(
            i_image,
            i_user + 1,
            "instruction directly precedes the picture"
        );
        assert_eq!(
            entries[i_user]["reply_to_message_id"],
            json!(mid.to_string())
        );
        assert_eq!(entries[i_image]["image"], json!(true));
        assert_eq!(
            entries[i_image]["user_message_id"],
            json!(instruction_id.to_string())
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_edit_can_itself_be_edited(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), EDIT_TASK_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (_, first) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "换套衣服"})),
        )
        .await;
        let first_id = Uuid::parse_str(first["message_id"].as_str().unwrap()).unwrap();

        let (status, second) = send_request(
            &mut app,
            edit_req(
                session_id,
                first_id,
                &token,
                json!({"instruction": "换个角度"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={second}");
        assert_eq!(second["edit_of"], json!(first_id.to_string()));

        // With the switch on, an edit of an edit anchors to its own new
        // instruction row — not to the chain it descends from.
        let (status, third) = send_request(
            &mut app,
            edit_req(
                session_id,
                first_id,
                &token,
                json!({"instruction": "背景换成海边", "persist_instruction": true}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={third}");
        let instruction_id =
            Uuid::parse_str(third["instruction_message_id"].as_str().unwrap()).unwrap();
        let third_id = Uuid::parse_str(third["message_id"].as_str().unwrap()).unwrap();
        let row_umid: Option<Uuid> =
            sqlx::query_scalar("SELECT user_message_id FROM engine.chat_messages WHERE id = $1")
                .bind(third_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(row_umid, Some(instruction_id));
    }

    /// Edit-composer config plus an affinity judge, for the
    /// `evaluate_affinity` tests.
    const EDIT_PLUS_AFFINITY_TOML: &str = "[tasks.chat_image_edit_compose]\nmodel = \"editor\"\n\
         [tasks.affinity_evaluation]\nmodel = \"affinity-judge\"\n";

    /// In every affinity judge request, whatever it asks, and in no other.
    const JUDGE_MARK: &str = "刚跟对方聊完一轮";

    /// Editor + affinity-judge mocks with disjoint body matchers, so the two
    /// LLM calls this endpoint can now make never swallow each other's
    /// canned response.
    async fn mount_editor_and_judge(mock: &MockServer) {
        use wiremock::matchers::body_string_contains;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("[修改要求]"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-edit",
                "model": "served/editor",
                "choices": [{"message": {"content":
                    r#"{"prompt":"EDITED SUBJECT","caption":"换了条裙子"}"#}}],
            })))
            .mount(mock)
            .await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains(JUDGE_MARK))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-affinity",
                "model": "served/affinity-judge",
                "choices": [{"message": {"content":
                    r#"{"warmth": 2, "trust": {"grade": 1, "direction": "up"}, "intrigue": {"grade": 0, "direction": "up"}, "intimacy": {"grade": 0, "direction": "up"}, "tension": {"grade": 0, "direction": "up"}, "patience": 2, "reason": "他想再看一张，我有点得意"}"#}}],
            })))
            .mount(mock)
            .await;
    }

    /// The judge needs an existing `companion_affinity` row — in real usage it
    /// exists after the first chat turn.
    async fn seed_affinity(pool: &PgPool, session_id: Uuid, user_id: Uuid, instance_id: Uuid) {
        sqlx::query(
            "INSERT INTO engine.companion_affinity (session_id, user_id, instance_id) \
             VALUES ($1, $2, $3)",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(instance_id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Poll for the detached affinity task's event row (the handler returns
    /// before it finishes). Panics after ~5s.
    async fn wait_for_affinity_event(
        pool: &PgPool,
        session_id: Uuid,
    ) -> (String, Option<Uuid>, serde_json::Value) {
        for _ in 0..100 {
            if let Some(row) = sqlx::query_as::<_, (String, Option<Uuid>, serde_json::Value)>(
                "SELECT e.event_type, e.user_message_id, e.context \
                 FROM engine.companion_affinity_events e \
                 JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                 WHERE a.session_id = $1",
            )
            .bind(session_id)
            .fetch_optional(pool)
            .await
            .unwrap()
            {
                return row;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("no affinity event appeared within 5s");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn evaluate_affinity_judges_the_instruction_against_the_new_caption(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;
        seed_affinity(&pool, session_id, user_id, instance_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        let state = with_composer(
            test_state(pool.clone()),
            &mock.uri(),
            EDIT_PLUS_AFFINITY_TOML,
        );
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, _) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "evaluate_affinity": true}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (event_type, event_umid, context) = wait_for_affinity_event(&pool, session_id).await;
        assert_eq!(event_type, "message");
        assert_eq!(
            event_umid, None,
            "no instruction row was persisted, so the event has no user message"
        );
        assert_eq!(
            context["affinity_reason"],
            json!("他想再看一张，我有点得意"),
            "got {context}"
        );

        // The judge scored (instruction, new caption) — user side is the
        // instruction whether or not it was persisted.
        let reqs = mock.received_requests().await.unwrap();
        let eval = reqs
            .iter()
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .find(|b| b.contains(JUDGE_MARK))
            .expect("an affinity eval call was made");
        assert!(eval.contains("对方：换套衣服"), "got {eval}");
        assert!(eval.contains("换了条裙子"), "got {eval}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_default_still_leaves_affinity_untouched(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        let state = with_composer(
            test_state(pool.clone()),
            &mock.uri(),
            EDIT_PLUS_AFFINITY_TOML,
        );
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, _) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "换套衣服"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // Best-effort negative: give a wrongly spawned task time to land.
        // A wrongly spawned judge must hit the mock BEFORE it can write, so
        // checking both narrows the false-pass window to "spawned but never
        // even issued its HTTP call within the sleep".
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let judged = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| String::from_utf8_lossy(&r.body).contains(JUDGE_MARK));
        assert!(!judged, "no affinity judge call may be made by default");
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "the default contract stays affinity-free");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn evaluate_affinity_links_the_event_to_the_persisted_instruction(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;
        seed_affinity(&pool, session_id, user_id, instance_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        let state = with_composer(
            test_state(pool.clone()),
            &mock.uri(),
            EDIT_PLUS_AFFINITY_TOML,
        );
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                       "persist_instruction": true,
                       "evaluate_affinity": true}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        let instruction_id =
            Uuid::parse_str(body["instruction_message_id"].as_str().unwrap()).unwrap();

        let (_, event_umid, _) = wait_for_affinity_event(&pool, session_id).await;
        assert_eq!(
            event_umid,
            Some(instruction_id),
            "the event anchors to the instruction row when one exists"
        );
    }

    /// A picture from a date, edited: the relationship's state is the
    /// parent's (spec 2026-11-12-activity-sub-session-design.md §5.1). Both
    /// the judged slice and a full turn land their event on the parent's row
    /// as unjudged date turns, the full turn resets the parent's ghost
    /// streak, and the sub-session never gets an affinity row.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_edit_on_a_date_keeps_the_relationship_on_the_parent(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let parent = seed_session(&pool, user_id, instance_id).await;
        seed_affinity(&pool, parent, user_id, instance_id).await;
        sqlx::query("UPDATE engine.companion_affinity SET ghost_streak = 2 WHERE session_id = $1")
            .bind(parent)
            .execute(&pool)
            .await
            .unwrap();
        let date = crate::routes::companion::testutil::seed_date(
            &pool,
            parent,
            user_id,
            instance_id,
            chrono::Utc::now() - chrono::Duration::minutes(10),
        )
        .await;
        let sub = date.sub_session_id;
        let (_, mid) = seed_image_turn(&pool, sub).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        Mock::given(wm_path("/v1/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{"embedding": vec![0.1_f32; 512]}]
            })))
            .mount(&mock)
            .await;
        let mut state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        state.embed = Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(
                &eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                    "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
                     [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
                    mock.uri()
                ))
                .unwrap(),
                |k| (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string()),
            )
            .unwrap(),
        );
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        for body in [
            json!({"instruction": "换套衣服", "evaluate_affinity": true}),
            json!({"instruction": "再换一套", "persist_instruction": true,
                   "reply_with_text": 1.0}),
        ] {
            let (status, resp) =
                send_request(&mut app, edit_req(sub, mid, &token, body.clone())).await;
            assert_eq!(status, StatusCode::OK, "{body}: {resp}");
        }

        let mut contexts: Vec<serde_json::Value> = Vec::new();
        for _ in 0..100 {
            contexts = sqlx::query_scalar(
                "SELECT e.context FROM engine.companion_affinity_events e \
                   JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                  WHERE a.session_id = $1 AND e.event_type = 'message'",
            )
            .bind(parent)
            .fetch_all(&pool)
            .await
            .unwrap();
            if contexts.len() == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(contexts.len(), 2, "{contexts:?}");
        for c in &contexts {
            assert_eq!(c["eval_skip_reason"], json!("activity"), "{c}");
        }
        let sub_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(sub_rows, 0);
        let ghost_streak: i32 = sqlx::query_scalar(
            "SELECT ghost_streak FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(parent)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(ghost_streak, 0);
    }

    /// A picture from a date that has ended is not edited: the answer is the
    /// one a send to that sub-session gets, and nothing is written, so no
    /// unjudged date turn lands on the parent.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_edit_on_a_date_that_has_ended_is_refused(pool: PgPool) {
        use crate::routes::companion::testutil::{seed_date, session_footprint};
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let parent = seed_session(&pool, user_id, instance_id).await;
        let date = seed_date(
            &pool,
            parent,
            user_id,
            instance_id,
            chrono::Utc::now() - chrono::Duration::hours(2),
        )
        .await;
        let sub = date.sub_session_id;
        let (_, mid) = seed_image_turn(&pool, sub).await;

        let mock = MockServer::start().await;
        mount_editor(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), EDIT_TASK_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let images = |session_id: Uuid| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM engine.chat_images_events WHERE session_id = $1",
                )
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let before = (
            session_footprint(&pool, sub).await,
            session_footprint(&pool, parent).await,
            images(sub).await,
        );

        for body in [
            json!({"instruction": "换套衣服"}),
            json!({"instruction": "再换一套", "persist_instruction": true}),
        ] {
            let (status, resp) =
                send_request(&mut app, edit_req(sub, mid, &token, body.clone())).await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}: {resp}");
            assert_eq!(resp["code"], "activity_ended", "{resp}");
            assert_eq!(resp["user_message"], "这次约会已经结束", "{resp}");
        }

        assert_eq!(
            before,
            (
                session_footprint(&pool, sub).await,
                session_footprint(&pool, parent).await,
                images(sub).await,
            ),
            "a refused edit writes nothing"
        );
        assert!(
            mock.received_requests().await.unwrap().is_empty(),
            "and calls no model"
        );
    }

    /// Everything the full-turn (`reply_with_text`) tests need: the edit
    /// composer, the chat companion, and the affinity judge.
    const FULL_TURN_TOML: &str = "[tasks.chat_image_edit_compose]\nmodel = \"editor\"\n\
         [tasks.chat_companion]\nmodel = \"companion\"\n\
         [tasks.affinity_evaluation]\nmodel = \"affinity-judge\"\n";

    /// Companion mock keyed on the seeded genome's system prompt — disjoint
    /// from the editor's `[修改要求]` and the judge's `JUDGE_MARK`.
    async fn mount_companion(mock: &MockServer) {
        mount_companion_saying(mock, "新造型来啦，你看看喜欢吗").await;
    }

    async fn mount_companion_saying(mock: &MockServer, content: &str) {
        use wiremock::matchers::body_string_contains;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-chat",
                "model": "served/companion",
                "choices": [{"message": {"content": content}}],
            })))
            .mount(mock)
            .await;
    }

    /// `FULL_TURN_TOML` plus one `output_regex` rule on the companion hop that
    /// deletes `[note: …]`.
    fn with_note_rule(state: AppState, mock_uri: &str) -> AppState {
        let toml = format!(
            r#"{FULL_TURN_TOML}
[[tasks.chat_companion.output_regex]]
models = ["companion"]
pattern = '\s*\[note:[^\]]*\]'
"#
        );
        let mut state = with_composer(state, mock_uri, &toml);
        state.output_regex = Arc::new(
            state
                .model_config
                .compile_output_regex()
                .expect("rule compiles"),
        );
        state
    }

    /// Companion mock that always fails, for the degrade path.
    async fn mount_companion_failure(mock: &MockServer) {
        use wiremock::matchers::body_string_contains;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(ResponseTemplate::new(500))
            .mount(mock)
            .await;
    }

    /// True when any request the mock received carries the companion system
    /// prompt — i.e. a chat-model call was made.
    async fn companion_was_called(mock: &MockServer) -> bool {
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| String::from_utf8_lossy(&r.body).contains("you are a companion"))
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_text_half_reads_as_the_default_tone(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let mut state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        state.openrouter = Arc::new((*state.openrouter).clone().with_openrouter_body_rules(vec![
            eros_engine_llm::model_config::BodyRule {
                tasks: None,
                tones: Some(vec!["default".into()]),
                models: None,
                params: json!({"marker": "d"}).as_object().unwrap().clone(),
            },
        ]));
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "persist_instruction": true, "reply_with_text": 1.0}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        let reqs = mock.received_requests().await.unwrap();
        let companion: serde_json::Value = reqs
            .iter()
            .find(|r| String::from_utf8_lossy(&r.body).contains("you are a companion"))
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .expect("the text half ran");
        assert_eq!(companion["marker"], "d", "{companion}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn reply_with_text_1_generates_the_text_half(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                       "persist_instruction": true,
                       "reply_with_text": 1.0}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["action_type"], json!("reply_text_image"));
        assert_eq!(body["reply_text"], json!("新造型来啦，你看看喜欢吗"));
        let instruction_id =
            Uuid::parse_str(body["instruction_message_id"].as_str().unwrap()).unwrap();
        let new_id = Uuid::parse_str(body["message_id"].as_str().unwrap()).unwrap();

        // The persisted turn is a chat-shaped text+image row hanging off the
        // instruction.
        let (content, row_umid, metadata): (String, Option<Uuid>, serde_json::Value) =
            sqlx::query_as(
                "SELECT content, user_message_id, metadata \
                 FROM engine.chat_messages WHERE id = $1",
            )
            .bind(new_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(content, "新造型来啦，你看看喜欢吗");
        assert_eq!(row_umid, Some(instruction_id));
        assert_eq!(metadata["image"]["prompt"], json!("EDITED SUBJECT"));

        // History orders by sent_at alone, and the split path commits the two
        // rows in separate transactions — the picture must still be pinned
        // strictly after the instruction.
        let ordered: bool = sqlx::query_scalar(
            "SELECT (SELECT sent_at FROM engine.chat_messages WHERE id = $1) \
                  > (SELECT sent_at FROM engine.chat_messages WHERE id = $2)",
        )
        .bind(new_id)
        .bind(instruction_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(ordered, "the picture must sort after the instruction");

        // The chat model saw the instruction (it drives the reply).
        let reqs = mock.received_requests().await.unwrap();
        let chat = reqs
            .iter()
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .find(|b| b.contains("you are a companion"))
            .expect("a chat companion call was made");
        assert!(chat.contains("换套衣服"), "got {chat}");
        // …and the revision context (#349): the [quote] block carries the
        // source picture plus the message that asked for it, and the new
        // picture's caption rides in as a hint.
        assert!(chat.contains("[quote]"), "quote block present: {chat}");
        assert!(
            chat.contains("用户：拍张照"),
            "the quoted exchange opens with its trigger: {chat}"
        );
        assert!(
            chat.contains("[你的照片：在天台看夕阳]"),
            "the source picture is the quoted line: {chat}"
        );
        assert!(
            chat.contains("新照片里换了条裙子"),
            "the new caption is hinted, prose-woven: {chat}"
        );
    }

    /// The text half reads the pair's decayed affinity, as a chat turn does —
    /// the recall gate and every affinity-driven prompt line see the same
    /// tiers. Stored tension 0.7, idle sixty days (0.005/day) ⇒ 0.4: the
    /// `tension > 0.5` mood line must be gone.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_text_half_reads_decayed_affinity(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;
        seed_affinity(&pool, session_id, user_id, instance_id).await;
        sqlx::query(
            "UPDATE engine.companion_affinity \
             SET tension = 0.7, updated_at = now() - interval '60 days' \
             WHERE session_id = $1",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                       "persist_instruction": true,
                       "reply_with_text": 1.0}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        let chat = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .find(|b| b.contains("you are a companion"))
            .expect("a chat companion call was made");
        assert!(
            !chat.contains("带点小傲娇"),
            "stored, undecayed tension leaked: {chat}"
        );
    }

    /// The text reply sent with an edited picture carries no outfit from an
    /// earlier picture (spec 2026-11-28-wardrobe-steward-design.md §2, §6):
    /// the steward is on and dressed her ten minutes before the edit, which a
    /// text turn answering the instruction would carry, and the edit's reply
    /// prompt has no outfit line.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_edit_reply_carries_no_outfit(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;
        // The endpoint stamps the instruction with the present, so the earlier
        // picture's outfit is placed against the database clock.
        sqlx::query(
            "INSERT INTO engine.chat_scene_state \
               (instance_id, outfit, outfit_source, outfit_at, outfit_turn_at) \
             VALUES ($1, '毛衣', 'steward', now() - interval '10 minutes', \
                     now() - interval '10 minutes')",
        )
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let toml = format!(
            "{FULL_TURN_TOML}\
             [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\nfilter_prompt = \"COMPOSE\"\n\
             [tasks.pde_wardrobe]\nmodel = \"steward\"\nfilter_prompt = \"DRESS\"\n"
        );
        let state = with_composer(test_state(pool.clone()), &mock.uri(), &toml);
        let mut app = build_router(state.clone());
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                       "persist_instruction": true,
                       "reply_with_text": 1.0}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["action_type"], json!("reply_text_image"));
        let instruction_id =
            Uuid::parse_str(body["instruction_message_id"].as_str().unwrap()).unwrap();
        let facts = crate::pipeline::turn::TurnFacts {
            before: crate::pipeline::scene::before(
                &state,
                instance_id,
                Some(instruction_id),
                chrono::Utc::now(),
            )
            .await,
            ..Default::default()
        };
        assert_eq!(
            facts.carried_outfit(true),
            Some("毛衣"),
            "the picture is one a text turn at the instruction would carry"
        );

        let system = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).unwrap())
            .find(|b| b.to_string().contains("you are a companion"))
            .expect("a chat companion call was made")["messages"][0]["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!system.contains("此刻的穿着"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_text_half_goes_through_output_regex(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion_saying(&mock, "新造型来啦 [note: a marker]").await;
        let mut app = build_router(with_note_rule(test_state(pool.clone()), &mock.uri()));
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "persist_instruction": true,
                       "reply_with_text": 1.0}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["action_type"], json!("reply_text_image"));
        assert_eq!(body["reply_text"], json!("新造型来啦"));
        let new_id = Uuid::parse_str(body["message_id"].as_str().unwrap()).unwrap();
        let content: String =
            sqlx::query_scalar("SELECT content FROM engine.chat_messages WHERE id = $1")
                .bind(new_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(content, "新造型来啦");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_text_half_the_rules_empty_degrades_to_reply_image(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion_saying(&mock, "[note: nothing else]").await;
        let mut app = build_router(with_note_rule(test_state(pool.clone()), &mock.uri()));
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "persist_instruction": true,
                       "reply_with_text": 1.0}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["action_type"], json!("reply_image"));
        assert!(body.get("reply_text").is_none(), "got {body}");
    }

    /// The locale shapes the rolled text half's prompt and is recorded on its
    /// row next to `tier` (spec 2026-09-26 §4.1).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_text_half_takes_the_users_locale(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        // The clock line's date and hour in Los Angeles. The clock's last
        // fallback, Asia/Singapore, never shares that hour, so a locale that
        // never reached the prompt cannot pass.
        let la_stamp = || {
            chrono::Utc::now()
                .with_timezone(&chrono_tz::America::Los_Angeles)
                .format("%Y-%m-%d %H")
                .to_string()
        };
        let before = la_stamp();
        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "persist_instruction": true,
                       "reply_with_text": 1.0, "user_timezone": "America/Los_Angeles",
                       "user_country": "US"}),
            ),
        )
        .await;
        let after = la_stamp();
        assert_eq!(status, StatusCode::OK, "body={body}");

        let new_id = Uuid::parse_str(body["message_id"].as_str().unwrap()).unwrap();
        let metadata: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(new_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(metadata["user_timezone"], json!("America/Los_Angeles"));
        assert_eq!(metadata["user_country"], json!("US"));
        assert!(metadata.get("user_region").is_none());

        // The seeded genome has no timezone ⇒ the persona clock is the user's.
        let companion_body: serde_json::Value = mock
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).unwrap())
            .find(|b| b.to_string().contains("you are a companion"))
            .expect("a companion call");
        let system = companion_body["messages"][0]["content"].as_str().unwrap();
        // "现在你当地时间是 2026-09-29（周二）07:15，…" → "2026-09-29 07".
        let clock = system
            .split("现在你当地时间是 ")
            .nth(1)
            .expect("the persona clock line");
        let (date, rest) = clock.split_once('（').unwrap();
        let hour = &rest.split_once('）').unwrap().1[..2];
        let seen = format!("{date} {hour}");
        assert!(
            seen == before || seen == after,
            "{seen} vs {before}/{after}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn reply_with_text_0_runs_the_full_pipeline_without_text(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;
        seed_affinity(&pool, session_id, user_id, instance_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        // `evaluate_affinity: false` is explicitly overridden by the
        // full-pipeline mode: the pipeline includes affinity on its own.
        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                       "persist_instruction": true,
                       "reply_with_text": 0.0,
                       "evaluate_affinity": false}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["action_type"], json!("reply_image"));
        assert!(body.get("reply_text").is_none(), "got {body}");
        let instruction_id =
            Uuid::parse_str(body["instruction_message_id"].as_str().unwrap()).unwrap();

        // p=0 never rolls text: no chat call, empty content.
        assert!(!companion_was_called(&mock).await);
        let new_id = Uuid::parse_str(body["message_id"].as_str().unwrap()).unwrap();
        let content: String =
            sqlx::query_scalar("SELECT content FROM engine.chat_messages WHERE id = $1")
                .bind(new_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(content, "");

        // But the pipeline still ran: the affinity event lands, anchored to
        // the instruction row.
        let (event_type, event_umid, _) = wait_for_affinity_event(&pool, session_id).await;
        assert_eq!(event_type, "message");
        assert_eq!(event_umid, Some(instruction_id));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn reply_with_text_is_inert_without_persist_instruction(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服", "reply_with_text": 1.0}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["action_type"], json!("reply_image"));
        assert!(body.get("reply_text").is_none(), "got {body}");
        assert!(body.get("instruction_message_id").is_none(), "got {body}");
        assert!(!companion_was_called(&mock).await);

        // A wrongly spawned pipeline must hit the judge mock before it can
        // write — checking both narrows the false-pass window.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let judged = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| String::from_utf8_lossy(&r.body).contains(JUDGE_MARK));
        assert!(!judged, "inert flag must not reach the affinity judge");
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "inert flag must not start any pipeline");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn reply_with_text_degrades_to_reply_image_when_the_text_model_fails(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion_failure(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                       "persist_instruction": true,
                       "reply_with_text": 1.0}),
            ),
        )
        .await;
        // The picture is the turn's substance; a dead text model must not
        // fail the edit.
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["action_type"], json!("reply_image"));
        assert!(body.get("reply_text").is_none(), "got {body}");
        let instruction_id =
            Uuid::parse_str(body["instruction_message_id"].as_str().unwrap()).unwrap();
        let new_id = Uuid::parse_str(body["message_id"].as_str().unwrap()).unwrap();

        let (content, row_umid, metadata): (String, Option<Uuid>, serde_json::Value) =
            sqlx::query_as(
                "SELECT content, user_message_id, metadata \
                 FROM engine.chat_messages WHERE id = $1",
            )
            .bind(new_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(content, "", "degraded turn is an ordinary image-only row");
        assert_eq!(row_umid, Some(instruction_id));
        assert_eq!(metadata["image"]["prompt"], json!("EDITED SUBJECT"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn reply_with_text_out_of_range_is_422(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        for bad in [json!(1.5), json!(-0.1)] {
            let (status, _) = send_request(
                &mut app,
                edit_req(
                    session_id,
                    mid,
                    &token,
                    json!({"instruction": "换套衣服",
                           "persist_instruction": true,
                           "reply_with_text": bad}),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "value={bad}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn reply_with_text_feeds_the_judge_the_text(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;
        seed_affinity(&pool, session_id, user_id, instance_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), FULL_TURN_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        // No `evaluate_affinity` at all: the full pipeline judges on its own.
        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                       "persist_instruction": true,
                       "reply_with_text": 1.0}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");

        let _ = wait_for_affinity_event(&pool, session_id).await;
        let reqs = mock.received_requests().await.unwrap();
        let eval = reqs
            .iter()
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .find(|b| b.contains(JUDGE_MARK))
            .expect("an affinity eval call was made");
        // The judge scores the generated text (not the caption proxy).
        assert!(eval.contains("对方：换套衣服"), "got {eval}");
        assert!(eval.contains("新造型来啦"), "got {eval}");
    }

    /// The full-turn config plus a `gold` tier on the companion: its own
    /// model and an allow-list that keeps `allow_nsfw` only.
    const TIERED_FULL_TURN_TOML: &str = "[tasks.chat_image_edit_compose]\nmodel = \"editor\"\n\
         [tasks.chat_companion]\nmodel = \"companion\"\n\
         [tasks.chat_companion.tiers.gold]\nmodel = \"gold-companion\"\n\
         allow_traits = [\"allow_nsfw\"]\n\
         [tasks.affinity_evaluation]\nmodel = \"affinity-judge\"\n";

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn reply_with_text_resolves_tier_and_injects_gated_prompt_traits(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor_and_judge(&mock).await;
        mount_companion(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), TIERED_FULL_TURN_TOML);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                "persist_instruction": true,
                "reply_with_text": 1.0,
                "tier": "gold",
                "prompt_traits": [
                    {"tag": "allow_nsfw", "text": "TRAIT KEPT"},
                    {"tag": "allow_politics", "text": "TRAIT DROPPED"}
                ]}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert_eq!(body["action_type"], json!("reply_text_image"));

        // The text half is a chat turn: the tier picks the companion model and
        // gates which traits reach the prompt, exactly as on the chat path.
        let reqs = mock.received_requests().await.unwrap();
        let chat: serde_json::Value = reqs
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .find(|b: &serde_json::Value| b.to_string().contains("you are a companion"))
            .expect("a chat companion call was made");
        assert_eq!(chat["model"], json!("gold-companion"));
        let system = chat["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("[additional_guidance]"), "got {system}");
        assert!(system.contains("TRAIT KEPT"), "got {system}");
        assert!(!system.contains("TRAIT DROPPED"), "got {system}");

        // The assistant row carries the same audit copy the chat path writes:
        // the kept tags and the tier, next to the image marker.
        let new_id = Uuid::parse_str(body["message_id"].as_str().unwrap()).unwrap();
        let metadata: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(new_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(metadata["prompt_traits"], json!(["allow_nsfw"]));
        assert_eq!(metadata["tier"], json!("gold"));
        assert_eq!(metadata["image"]["prompt"], json!("EDITED SUBJECT"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_400_on_malformed_prompt_traits(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, _) = send_request(
            &mut app,
            edit_req(
                session_id,
                mid,
                &token,
                json!({"instruction": "换套衣服",
                       "prompt_traits": [{"tag": "BAD TAG", "text": "x"}]}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_edit_429_when_the_per_user_cap_is_reached(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let (_, mid) = seed_image_turn(&pool, session_id).await;

        let mock = MockServer::start().await;
        mount_editor(&mock).await;
        let state = with_composer(test_state(pool.clone()), &mock.uri(), EDIT_TASK_TOML);
        // Hold every slot, exactly as the compose endpoint's 429 test does.
        let _g: Vec<_> = (0..CONCURRENT_STREAMS_PER_USER)
            .map(|_| {
                state
                    .stream_slots
                    .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
                    .expect("slot")
            })
            .collect();
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, _) = send_request(
            &mut app,
            edit_req(session_id, mid, &token, json!({"instruction": "换套衣服"})),
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    }

    mod byoc {
        use super::*;
        use crate::routes::companion::testutil::{
            enable_byoc, seed_byoc_instance_with_key, BYOC_SECRET,
        };

        const LOOKS_MARKER: &str = "BYOC-LOOKS-MARKER";

        fn byoc_state(pool: PgPool, mock_uri: &str) -> AppState {
            let mut state = with_composer(test_state(pool), mock_uri, EDIT_TASK_TOML);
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

        /// A BYOC instance with a session and a source image turn; returns
        /// (user, session, image message, key).
        async fn byoc_image_session(pool: &PgPool) -> (Uuid, Uuid, Uuid, [u8; 32]) {
            let user_id = Uuid::new_v4();
            let (instance_id, key) = seed_byoc_instance_with_key(pool, user_id).await;
            let session_id = seed_session(pool, user_id, instance_id).await;
            let (_, mid) = seed_image_turn(pool, session_id).await;
            (user_id, session_id, mid, key)
        }

        fn edit_req_with_secret(
            session_id: Uuid,
            message_id: Uuid,
            jwt: &str,
            body: serde_json::Value,
            secret: Option<&str>,
        ) -> Request<Body> {
            let mut req = Request::builder()
                .method("POST")
                .uri(format!(
                    "/v2/comp/session/{session_id}/message/{message_id}/image/edit"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(secret) = secret {
                req = req.header("x-byoc-caller-secret", secret);
            }
            req.body(Body::from(body.to_string())).unwrap()
        }

        /// Messages and image events of `session_id`.
        async fn footprint(pool: &PgPool, session_id: Uuid) -> (i64, i64) {
            sqlx::query_as(
                "SELECT (SELECT count(*) FROM engine.chat_messages WHERE session_id = $1), \
                        (SELECT count(*) FROM engine.chat_images_events WHERE session_id = $1)",
            )
            .bind(session_id)
            .fetch_one(pool)
            .await
            .unwrap()
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn image_edit_uses_the_cards_appearance(pool: PgPool) {
            let (user_id, session_id, mid, key) = byoc_image_session(&pool).await;
            let mock = MockServer::start().await;
            mount_editor(&mock).await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));

            let (status, body) = send_request(
                &mut app,
                edit_req_with_secret(
                    session_id,
                    mid,
                    &mint_test_jwt(user_id),
                    json!({"instruction": "换套衣服", "character": card_with_looks(&key)}),
                    Some(BYOC_SECRET),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "body={body}");

            let reqs = mock.received_requests().await.expect("recorded requests");
            assert_eq!(reqs.len(), 1);
            let sent: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
            let payload = sent["messages"][1]["content"].as_str().unwrap();
            assert!(
                payload.contains(&format!("[人物外观]\n{LOOKS_MARKER}")),
                "{payload}"
            );

            let composed: String = sqlx::query_scalar(
                "SELECT composed_prompt FROM engine.chat_images_events \
                 WHERE session_id = $1 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(composed.contains(LOOKS_MARKER), "{composed}");

            // The audit row keeps the card's appearance in its inputs snapshot.
            let appearance: Option<String> = sqlx::query_scalar(
                "SELECT inputs->>'appearance' FROM engine.chat_images_events \
                 WHERE session_id = $1 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(
                appearance
                    .as_deref()
                    .is_some_and(|a| a.contains(LOOKS_MARKER)),
                "{appearance:?}"
            );

            // The new picture's prompt is recoverable without the card or the
            // caller secret, and it still carries the appearance.
            let new_id = body["message_id"].as_str().unwrap();
            let (status, rec) = send_request(
                &mut app,
                Request::builder()
                    .method("GET")
                    .uri(format!(
                        "/comp/chat/{session_id}/messages/{new_id}/image-request"
                    ))
                    .header(
                        header::AUTHORIZATION,
                        format!("Bearer {}", mint_test_jwt(user_id)),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "body={rec}");
            use base64::Engine as _;
            let recovered = base64::engine::general_purpose::STANDARD
                .decode(rec["composed_prompt"].as_str().unwrap())
                .unwrap();
            let recovered = String::from_utf8(recovered).unwrap();
            assert!(recovered.contains(LOOKS_MARKER), "{recovered}");
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn image_edit_needs_a_card_on_a_byoc_session(pool: PgPool) {
            let (user_id, session_id, mid, _) = byoc_image_session(&pool).await;
            let before = footprint(&pool, session_id).await;
            let mock = MockServer::start().await;
            mount_editor(&mock).await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));

            let (status, body) = send_request(
                &mut app,
                edit_req_with_secret(
                    session_id,
                    mid,
                    &mint_test_jwt(user_id),
                    json!({"instruction": "换套衣服", "persist_instruction": true}),
                    Some(BYOC_SECRET),
                ),
            )
            .await;
            assert_eq!(
                (status.as_u16(), body["code"].as_str()),
                (400, Some("invalid_payload")),
                "{body}"
            );
            assert_eq!(footprint(&pool, session_id).await, before);
            assert!(mock.received_requests().await.unwrap().is_empty());
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn image_edit_refuses_a_card_on_a_genome_session(pool: PgPool) {
            let user_id = Uuid::new_v4();
            let genome_id = seed_genome(&pool, "Aria").await;
            let instance_id = seed_instance(&pool, genome_id, user_id).await;
            let session_id = seed_session(&pool, user_id, instance_id).await;
            let (_, mid) = seed_image_turn(&pool, session_id).await;
            let (_, key) = seed_byoc_instance_with_key(&pool, user_id).await;
            let before = footprint(&pool, session_id).await;
            let mock = MockServer::start().await;
            mount_editor(&mock).await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));

            let (status, body) = send_request(
                &mut app,
                edit_req_with_secret(
                    session_id,
                    mid,
                    &mint_test_jwt(user_id),
                    json!({"instruction": "换套衣服", "character": card_with_looks(&key)}),
                    Some(BYOC_SECRET),
                ),
            )
            .await;
            assert_eq!(
                (status.as_u16(), body["code"].as_str()),
                (400, Some("invalid_payload")),
                "{body}"
            );
            assert_eq!(footprint(&pool, session_id).await, before);
            assert!(mock.received_requests().await.unwrap().is_empty());
        }

        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn image_edit_with_a_card_needs_the_secret(pool: PgPool) {
            let (user_id, session_id, mid, key) = byoc_image_session(&pool).await;
            let before = footprint(&pool, session_id).await;
            let mock = MockServer::start().await;
            mount_editor(&mock).await;
            let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));
            let jwt = mint_test_jwt(user_id);

            for secret in [None, Some("not-the-deployment-secret-0123456789abc")] {
                let (status, body) = send_request(
                    &mut app,
                    edit_req_with_secret(
                        session_id,
                        mid,
                        &jwt,
                        json!({"instruction": "换套衣服", "character": card_with_looks(&key)}),
                        secret,
                    ),
                )
                .await;
                assert_eq!(
                    (status.as_u16(), body["code"].as_str()),
                    (403, Some("byoc_forbidden")),
                    "{body}"
                );
            }
            assert_eq!(footprint(&pool, session_id).await, before);
            assert!(mock.received_requests().await.unwrap().is_empty());
        }
    }
}
