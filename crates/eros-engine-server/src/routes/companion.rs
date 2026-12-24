// SPDX-License-Identifier: AGPL-3.0-only
// TODO(T12): handlers + DTOs become live once main.rs constructs an
// AppState and calls `routes::router(state)`. Until then they're dead
// from the binary's POV; the integration tests in this file exercise
// them directly.
#![allow(dead_code)]

//! Companion HTTP routes (`/comp/*`).
//!
//! Ported from `eros-gateway/src/routes/companion.rs` with these
//! OSS-specific changes:
//!
//! - `user_id` is exclusively sourced from the JWT via the `AuthUser`
//!   request extension. Request DTOs no longer carry `user_id`.
//! - Path-supplied `user_id` (on `/sessions` + `/profile`) MUST equal the
//!   JWT's user_id; mismatch returns 403 Forbidden.
//! - Routes that operate on a `session_id` verify that the session belongs
//!   to the JWT user; otherwise 403 Forbidden.
//! - All DB I/O routes through the `eros-engine-store` repos
//!   (`ChatRepo` / `AffinityRepo` / `PersonaRepo` / `HumanInsightRepo`).
//! - The credit ledger is gone in OSS — a tip is a `tip` user action on the
//!   send routes, not a separate credit-spending endpoint.
//! - `/comp/user/{user_id}/profile` returns the flat, typed `human_insights`
//!   row (occupation/interests/... — see `ProfileResponse`), not the
//!   legacy freeform `companion_insights` JSON blob.

use axum::{
    extract::{Extension, Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::affinity::AffinityDeltas;
use eros_engine_core::types::LlmAudit;
use eros_engine_core::types::PromptTrait;
use eros_engine_store::chat::{ChatRepo, ChatSession};
use eros_engine_store::human_insight::HumanInsightRepo;
use eros_engine_store::persona::PersonaRepo;

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

/// Per-request prompt-injection limits. Conservative defaults; deployers
/// can tighten by editing these consts. Kept in one block so future env
/// overrides land here.
const MAX_PROMPT_TRAITS: usize = 8;
const MAX_PROMPT_TRAIT_TEXT_CHARS: usize = 2000;
const MAX_PROMPT_TRAIT_TAG_LEN: usize = 32;

/// Audit-string caps. Conservative: holds any reasonable hash without
/// inviting raw PII in `user`. No OpenRouter doc requirement; engine-side
/// guard.
const MAX_LLM_AUDIT_STRING_CHARS: usize = 256;
/// OpenRouter documented cap.
const MAX_LLM_AUDIT_METADATA_KEYS: usize = 16;
/// OpenRouter documented cap.
const MAX_LLM_AUDIT_METADATA_KEY_CHARS: usize = 64;
/// OpenRouter documented cap.
const MAX_LLM_AUDIT_METADATA_VALUE_CHARS: usize = 512;

// ─── DTOs ───────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct StartChatRequest {
    /// Optional explicit instance id. If absent, the server picks (or
    /// auto-creates) the user's instance for the supplied genome.
    pub instance_id: Option<Uuid>,
    /// Optional genome id. Required when `instance_id` is absent.
    pub genome_id: Option<Uuid>,
    /// Mark the new session as a demo. Persisted to `metadata.is_demo` and
    /// read by the affinity pipeline to apply `AFFINITY_DEMO_BOOST` instead
    /// of the global value, so meters move visibly within the turn budget.
    /// Ignored when resuming an existing session.
    #[serde(default)]
    pub is_demo: Option<bool>,
    /// Conversation channel for the session: `"text"` (default) or `"voice"`.
    /// Start/resume is channel-scoped — a voice-channel start never resumes a
    /// text session and vice versa, so the two conversations stay isolated.
    #[serde(default)]
    pub channel: Option<String>,
    /// When `true`, skip resume entirely and always create a fresh session
    /// (returns `is_new: true`), even if a resumable one exists for this
    /// user × instance × channel. Default `false`/omitted keeps the normal
    /// resume-or-create behavior. Intended for callers (e.g. voice calls)
    /// that want one session per call rather than a continued conversation.
    #[serde(default)]
    pub force_new: Option<bool>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct StartChatResponse {
    pub session_id: Uuid,
    pub instance_id: Uuid,
    /// Null for a BYOC instance, whose name only its card holds.
    #[schema(required = true)]
    pub persona_name: Option<String>,
    pub is_new: bool,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct HistoryQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ChatHistoryEntry {
    /// Stable message id — the `engine.chat_messages` row primary key (UUID).
    /// Feeds `GET /comp/chat/{session_id}/messages/{message_id}/image-request`
    /// when rehydrating an image turn.
    pub id: Uuid,
    pub role: String,
    pub content: String,
    pub sent_at: DateTime<Utc>,
    #[schema(value_type = Object)]
    pub extracted_facts: Option<serde_json::Value>,
    /// Conversation-flavor marker: `"product_qa"` = out-of-character product
    /// answer (excluded from companion context). Omitted for normal turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// When this message reached the party it was addressed to. On an
    /// `assistant` row: when the client called `POST /comp/chat/{id}/read` —
    /// the human read it. On a `user` row: when the engine took the message
    /// up (it is not sitting behind an offline stretch); a message left
    /// unanswered on purpose can carry it. **Omitted while unread**, so a client tests
    /// for the key's presence; there is no `null` form. Omitted forever on
    /// voice `user` rows, which have no reader — treat absence as
    /// "no receipt", never as "not yet read".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_at: Option<DateTime<Utc>>,
    /// Present (always `true`) only on assistant rows whose turn delegated an
    /// image to the consumer (`metadata.image` marker recorded) — key-presence
    /// contract like `read_at`. Recover the payload via the `image-request`
    /// endpoint; a 404 there on a flagged row means the composed prompt was
    /// never recorded (fail-open audit) — genuinely unrecoverable.
    #[serde(skip_serializing_if = "is_false")]
    pub image: bool,
    /// The message this `user` row quoted — the `reply_to_message_id` it was
    /// sent with, validated at send time to belong to this session. Omitted on
    /// ordinary turns and on turns whose anchor failed to resolve (those record
    /// `metadata.reply_to_error`, which stays audit-only). Same key-presence
    /// contract as `read_at`; the BFF history entry carries the same field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<Uuid>,
    /// The `role='user'` row whose turn produced this row — set on assistant
    /// rows and on `system_error` notices. Same key-presence contract; the BFF
    /// history entry carries the same field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_message_id: Option<Uuid>,
    /// The action a `user` row carried and, once the turn took effect, the
    /// persona's response (spec 2026-10-05). Omitted on rows without an
    /// action; the BFF history entry carries the same field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<crate::routes::companion_stream::UserActionView>,
    /// The other side's reaction to the row: the user's on an assistant row,
    /// hers on a user row (the `chat_reaction` task). The emoji and when it
    /// was set. Omitted on rows without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reaction: Option<crate::routes::reaction::ReactionView>,
    /// The group members' reactions to the user's message — set on a `user`
    /// row of a group session that has any, oldest first; each names the
    /// member's session (omitted once that session is gone), the emoji and
    /// when it was set. Omitted on every other row and on every 1:1 session,
    /// where `reaction` is the field; a group row never carries `reaction`.
    /// The BFF history entry carries the same field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reactions: Option<Vec<crate::routes::reaction::GroupReactionView>>,
    /// Why the persona spoke on her own — set on the assistant rows she wrote
    /// unprompted (the row's `metadata.proactive`): a greeting, a life event,
    /// `life_choice` for her ask of a life choice (any kind) and what she
    /// says about the answer, or `cold_war` when she says a cold war just
    /// started. A client that has adapted to the choice re-fetches the
    /// affinity delta on reading `life_choice`. Omitted on every other row;
    /// same key-presence contract as `read_at`. The BFF history entry carries
    /// the same field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occasion: Option<crate::routes::session_open::GreetingOccasion>,
    /// The choice her ask row put to the user and how it stands — set on
    /// that one row, omitted on every other (same key-presence contract as
    /// `occasion`). The BFF history entry carries the same field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub life_choice: Option<crate::routes::life_choices::LifeChoiceReceiptDto>,
    /// The date a `user` row's invitation opened, when she accepted it: its
    /// `sub_session_id` (whose rows this route serves under that id) and its
    /// `status` as of the response. Omitted on every other row, a refused
    /// invitation included. The BFF history entry carries the same field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<crate::routes::dto::ActivityView>,
    /// The member session that spoke this line (group sessions only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_session_id: Option<Uuid>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct MarkReadResponse {
    pub session_id: Uuid,
    /// Rows this call actually stamped. `0` means everything was already read,
    /// so a client may call this on every mount without inventing an event.
    pub marked: i64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct HistoryResponse {
    pub session_id: Uuid,
    pub messages: Vec<ChatHistoryEntry>,
    pub total: usize,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SessionListEntry {
    pub session_id: Uuid,
    pub instance_id: Option<Uuid>,
    pub is_converted: bool,
    pub last_active_at: DateTime<Utc>,
    /// Conversation channel ('text' or 'voice'); start/resume is channel-scoped.
    pub channel: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ListSessionsResponse {
    pub user_id: Uuid,
    pub sessions: Vec<SessionListEntry>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ArchiveSessionsResponse {
    pub instance_id: Uuid,
    /// Sessions flipped by THIS call. A repeat call reports 0.
    pub archived_sessions: i64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ProfileResponse {
    pub user_id: Uuid,
    pub occupation: Option<String>,
    pub mbti_guess: Option<String>,
    pub love_values: Option<String>,
    pub emotional_needs: Option<String>,
    pub life_rhythm: Option<String>,
    pub interests: Vec<String>,
    pub personality_traits: Vec<String>,
    pub deal_breakers: Vec<String>,
    pub education: Option<String>,
    /// One of `secondary_or_below` / `associate` / `bachelor` / `master` /
    /// `doctorate`.
    pub education_level: Option<String>,
    /// `enrolled` or `graduated`.
    pub education_status: Option<String>,
    pub family: Option<String>,
    pub relationship_history: Option<String>,
    pub social_pattern: Option<String>,
    pub future_plans: Option<String>,
    pub finance_status: Option<String>,
    pub kinks: Vec<String>,
    pub ideology: Option<String>,
    pub mental_health: Option<String>,
    /// None when the user has no insights row yet.
    pub updated_at: Option<DateTime<Utc>>,
}

impl ProfileResponse {
    fn from_row(
        user_id: Uuid,
        row: Option<eros_engine_store::human_insight::HumanInsightsRow>,
    ) -> Self {
        match row {
            Some(r) => Self {
                user_id,
                occupation: r.occupation,
                mbti_guess: r.mbti_guess,
                love_values: r.love_values,
                emotional_needs: r.emotional_needs,
                life_rhythm: r.life_rhythm,
                interests: r.interests,
                personality_traits: r.personality_traits,
                deal_breakers: r.deal_breakers,
                education: r.education,
                education_level: r.education_level,
                education_status: r.education_status,
                family: r.family,
                relationship_history: r.relationship_history,
                social_pattern: r.social_pattern,
                future_plans: r.future_plans,
                finance_status: r.finance_status,
                kinks: r.kinks,
                ideology: r.ideology,
                mental_health: r.mental_health,
                updated_at: Some(r.updated_at),
            },
            None => Self {
                user_id,
                occupation: None,
                mbti_guess: None,
                love_values: None,
                emotional_needs: None,
                life_rhythm: None,
                interests: vec![],
                personality_traits: vec![],
                deal_breakers: vec![],
                education: None,
                education_level: None,
                education_status: None,
                family: None,
                relationship_history: None,
                social_pattern: None,
                future_plans: None,
                finance_status: None,
                kinks: vec![],
                ideology: None,
                mental_health: None,
                updated_at: None,
            },
        }
    }
}

/// Typed `character_insights` profile for one relationship. All fields are
/// null/empty until the character chain has produced its first extraction.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CharacterProfileResponse {
    pub instance_id: Uuid,
    pub location: Option<String>,
    pub occupation: Option<String>,
    pub current_situation: Option<String>,
    pub desires: Option<String>,
    pub vulnerabilities: Option<String>,
    pub habits: Option<String>,
    pub personal_values: Option<String>,
    pub likes: Vec<String>,
    pub dislikes: Vec<String>,
    pub relationships: Vec<String>,
    /// None when the character has no insights row yet.
    pub updated_at: Option<DateTime<Utc>>,
}

impl CharacterProfileResponse {
    fn from_row(
        instance_id: Uuid,
        row: Option<eros_engine_store::character_insight::CharacterInsightsRow>,
    ) -> Self {
        match row {
            Some(r) => Self {
                instance_id,
                location: r.location,
                occupation: r.occupation,
                current_situation: r.current_situation,
                desires: r.desires,
                vulnerabilities: r.vulnerabilities,
                habits: r.habits,
                personal_values: r.personal_values,
                likes: r.likes,
                dislikes: r.dislikes,
                relationships: r.relationships,
                updated_at: Some(r.updated_at),
            },
            None => Self {
                instance_id,
                location: None,
                occupation: None,
                current_situation: None,
                desires: None,
                vulnerabilities: None,
                habits: None,
                personal_values: None,
                likes: vec![],
                dislikes: vec![],
                relationships: vec![],
                updated_at: None,
            },
        }
    }
}

/// Mirror of `eros_engine_core::affinity::AffinityDeltas` with `ToSchema`
/// for OpenAPI emission. Field-for-field conversion both ways.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AffinityDeltasDto {
    #[serde(default)]
    pub warmth: f64,
    #[serde(default)]
    pub trust: f64,
    #[serde(default)]
    pub intrigue: f64,
    #[serde(default)]
    pub intimacy: f64,
    #[serde(default)]
    pub patience: f64,
    #[serde(default)]
    pub tension: f64,
}

impl From<&AffinityDeltas> for AffinityDeltasDto {
    fn from(d: &AffinityDeltas) -> Self {
        Self {
            warmth: d.warmth,
            trust: d.trust,
            intrigue: d.intrigue,
            intimacy: d.intimacy,
            patience: d.patience,
            tension: d.tension,
        }
    }
}

impl From<&AffinityDeltasDto> for AffinityDeltas {
    fn from(d: &AffinityDeltasDto) -> Self {
        Self {
            warmth: d.warmth,
            trust: d.trust,
            intrigue: d.intrigue,
            intimacy: d.intimacy,
            patience: d.patience,
            tension: d.tension,
        }
    }
}

/// Caller-supplied prompt-injection fragment. See `docs/prompt-traits.md`.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PromptTraitDto {
    /// ASCII identifier, regex `^[a-z0-9_]{1,32}$`. Used for logging.
    pub tag: String,
    /// Verbatim text inserted under `[additional_guidance]` in the system prompt.
    /// 1 ≤ chars ≤ 2000 after trim.
    pub text: String,
}

/// Caller-supplied OpenRouter audit passthrough. All three fields are
/// optional; engine never inspects content. See `docs/llm-audit.md`.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct LlmAuditDto {
    /// Free-form caller identifier (recommended: hash of internal user id).
    /// `chars ≤ 256`. Forwarded as OpenRouter wire `user`.
    #[serde(default)]
    pub user: Option<String>,
    /// Caller-defined session / conversation grouping. Distinct from the
    /// URL path's `session_id`. `chars ≤ 256`. Forwarded as wire
    /// `session_id`.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Up to 16 string-valued key/value pairs. Key regex
    /// `^[A-Za-z0-9_.-]{1,64}$`, value `chars ≤ 512`.
    #[serde(default)]
    pub metadata: Option<serde_json::Map<String, serde_json::Value>>,
}

// ─── Helpers ────────────────────────────────────────────────────────

/// Verify a session exists and is owned by `user_id`. Returns the session
/// row on success, `404` if missing, `403` if owned by someone else.
pub(crate) async fn require_session_for_user(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
) -> Result<ChatSession, AppError> {
    let repo = ChatRepo { pool: &state.pool };
    let session = repo
        .get_session(session_id)
        .await?
        .ok_or_else(|| AppError::NotFound("session not found".into()))?;
    if session.user_id != user_id {
        return Err(AppError::Forbidden("not your session".into()));
    }
    Ok(session)
}

/// Validate a caller-supplied list of `PromptTraitDto` and convert to the
/// core `PromptTrait` shape. Empty input is allowed and returns `vec![]`.
///
/// Rules (all violations → `400 BadRequest`):
/// - `traits.len()` ≤ `MAX_PROMPT_TRAITS`
/// - `tag` matches `^[a-z0-9_]+$` and `1..=MAX_PROMPT_TRAIT_TAG_LEN` chars
/// - `text.trim()` non-empty
/// - `text.chars().count()` ≤ `MAX_PROMPT_TRAIT_TEXT_CHARS`
/// - `text` contains no control characters (would break bullet rendering)
pub(crate) fn validate_prompt_traits(
    dtos: &[PromptTraitDto],
) -> Result<Vec<PromptTrait>, AppError> {
    if dtos.len() > MAX_PROMPT_TRAITS {
        return Err(AppError::BadRequest(format!(
            "too many prompt_traits (max {MAX_PROMPT_TRAITS})"
        )));
    }
    let mut out = Vec::with_capacity(dtos.len());
    for (i, dto) in dtos.iter().enumerate() {
        // tag: 1..=MAX bytes, all [a-z0-9_]
        if dto.tag.is_empty() || dto.tag.len() > MAX_PROMPT_TRAIT_TAG_LEN {
            return Err(AppError::BadRequest(format!(
                "prompt_traits[{i}].tag must be 1..={MAX_PROMPT_TRAIT_TAG_LEN} chars"
            )));
        }
        if !dto
            .tag
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
        {
            return Err(AppError::BadRequest(format!(
                "prompt_traits[{i}].tag must match [a-z0-9_]+"
            )));
        }
        // text: non-empty after trim, length-capped by char count (not bytes)
        // of the TRIMMED form so leading/trailing whitespace doesn't eat the
        // budget. Both checks use the same `trimmed` slice — matches the
        // `1 ≤ chars ≤ 2000 (after trim)` contract in docs/prompt-traits.md.
        let trimmed = dto.text.trim();
        if trimmed.is_empty() {
            return Err(AppError::BadRequest(format!(
                "prompt_traits[{i}].text must not be blank"
            )));
        }
        if trimmed.chars().count() > MAX_PROMPT_TRAIT_TEXT_CHARS {
            return Err(AppError::BadRequest(format!(
                "prompt_traits[{i}].text exceeds {MAX_PROMPT_TRAIT_TEXT_CHARS} chars after trim"
            )));
        }
        // text: no characters that would break the single-line bullet
        // rendering in `build_prompt`. `char::is_control` covers
        // \n / \r / \t / DEL / C1 controls; we additionally reject the
        // Unicode LINE SEPARATOR (U+2028) and PARAGRAPH SEPARATOR
        // (U+2029) which are NOT in Cc but DO start a new line.
        if dto
            .text
            .chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
        {
            return Err(AppError::BadRequest(format!(
                "prompt_traits[{i}].text must not contain line-break or control characters"
            )));
        }
        out.push(PromptTrait {
            tag: dto.tag.clone(),
            text: trimmed.to_string(),
        });
    }
    Ok(out)
}

/// Deployer-controlled suppression of wholesale cost fields from the
/// streaming `/message/stream` response usage block. Operator tracing is
/// unaffected — this only touches the value before it leaves the HTTP layer.
///
/// Remove the configured top-level keys from a `usage` JSON object in
/// place. No-op when `hidden` is empty, when `usage` is `None`, or
/// when the value is not a JSON object. Caller passes the
/// `Option<Value>` by mutable reference so the public response struct
/// is touched at most once per request.
///
/// Only top-level keys are affected; nested sub-keys inside a retained
/// object (e.g. `prompt_tokens.details`) are out of scope — list the
/// parent key to suppress the whole subtree.
pub(crate) fn filter_usage_keys(
    usage: &mut Option<serde_json::Value>,
    hidden: &std::collections::HashSet<String>,
) {
    if hidden.is_empty() {
        return;
    }
    let Some(value) = usage.as_mut() else { return };
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    for key in hidden {
        obj.remove(key);
    }
}

/// Validate a caller-supplied `audit` object against the documented caps.
/// Returns `Ok(None)` when the field is absent. `Err(BadRequest)` for any
/// cap violation — first failure wins so the message points at one cause.
pub(crate) fn validate_llm_audit(dto: Option<LlmAuditDto>) -> Result<Option<LlmAudit>, AppError> {
    let Some(dto) = dto else { return Ok(None) };

    if let Some(ref u) = dto.user {
        if u.chars().count() > MAX_LLM_AUDIT_STRING_CHARS {
            return Err(AppError::BadRequest(format!(
                "audit.user exceeds {MAX_LLM_AUDIT_STRING_CHARS} chars"
            )));
        }
    }
    if let Some(ref s) = dto.session_id {
        if s.chars().count() > MAX_LLM_AUDIT_STRING_CHARS {
            return Err(AppError::BadRequest(format!(
                "audit.session_id exceeds {MAX_LLM_AUDIT_STRING_CHARS} chars"
            )));
        }
    }
    if let Some(ref m) = dto.metadata {
        if m.len() > MAX_LLM_AUDIT_METADATA_KEYS {
            return Err(AppError::BadRequest(format!(
                "audit.metadata exceeds {MAX_LLM_AUDIT_METADATA_KEYS} keys"
            )));
        }
        for (k, v) in m.iter() {
            if k.is_empty() || k.chars().count() > MAX_LLM_AUDIT_METADATA_KEY_CHARS {
                return Err(AppError::BadRequest(format!(
                    "audit.metadata key length must be 1..={MAX_LLM_AUDIT_METADATA_KEY_CHARS}"
                )));
            }
            if !k
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
            {
                return Err(AppError::BadRequest(format!(
                    "audit.metadata key '{k}' must match [A-Za-z0-9_.-]"
                )));
            }
            let s = v.as_str().ok_or_else(|| {
                AppError::BadRequest(format!("audit.metadata['{k}'] must be a string value"))
            })?;
            if s.chars().count() > MAX_LLM_AUDIT_METADATA_VALUE_CHARS {
                return Err(AppError::BadRequest(format!(
                    "audit.metadata['{k}'] exceeds {MAX_LLM_AUDIT_METADATA_VALUE_CHARS} chars"
                )));
            }
        }
    }

    Ok(Some(LlmAudit {
        user: dto.user,
        session_id: dto.session_id,
        metadata: dto.metadata,
    }))
}

// ─── Handlers ───────────────────────────────────────────────────────

/// Output of `resolve_or_create_session`. Carries everything either the
/// canonical `start_chat` or the BFF `bff_start_chat` needs to build its
/// response. `is_new` is `true` when this call **created** the session row,
/// `false` when an existing session was resumed.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedSession {
    pub session_id: Uuid,
    pub instance_id: Uuid,
    pub persona_name: Option<String>,
    pub is_new: bool,
}

/// Shared session-resolution flow used by `POST /comp/chat/start` and
/// `POST /bff/v1/comp/chat/start`. Encapsulates instance lookup (with the
/// explicit-`instance_id` owner check) and resume-or-create on
/// `chat_sessions`. Caller is responsible for building its own response DTO
/// from the returned `ResolvedSession`.
pub(crate) async fn resolve_or_create_session(
    state: &AppState,
    user_id: Uuid,
    req: &StartChatRequest,
) -> Result<ResolvedSession, AppError> {
    let persona_repo = PersonaRepo { pool: &state.pool };
    let chat_repo = ChatRepo { pool: &state.pool };

    let channel = match req.channel.as_deref() {
        None | Some("text") => "text",
        Some("voice") => "voice",
        Some(other) => return Err(AppError::BadRequest(format!("invalid channel: {other}"))),
    };

    let (instance_id, persona_name) = match req.instance_id {
        Some(iid) => {
            // Explicit instance: one LEFT JOIN read gives owner + genome name
            // (replaces the former double load_companion + asset read). A BYOC
            // instance has no genome, hence no name.
            let gate = persona_repo
                .load_instance_gate(iid)
                .await?
                .ok_or_else(|| AppError::NotFound("instance not found".into()))?;
            if gate.owner_uid != user_id {
                return Err(AppError::Forbidden(
                    "instance not owned by this user".into(),
                ));
            }
            (iid, gate.genome_name)
        }
        None => {
            let genome_id = req
                .genome_id
                .ok_or_else(|| AppError::BadRequest("missing genome_id (or instance_id)".into()))?;

            // Two independent reads in one latency wave: `genome_id` comes from
            // the request, so the instance lookup does not depend on the gate read.
            let (gate, existing_instance) = tokio::try_join!(
                persona_repo.get_genome_gate(genome_id),
                persona_repo.find_active_instance(genome_id, user_id),
            )?;

            let gate = gate.ok_or_else(|| AppError::NotFound("genome not found".into()))?;

            let iid = match existing_instance {
                Some(iid) => iid,
                // Upsert: create new, or reactivate an archived row (#37).
                None => {
                    persona_repo
                        .ensure_active_instance(genome_id, user_id)
                        .await?
                }
            };
            (iid, Some(gate.name))
        }
    };

    // Resume the latest session (bumping last_active_at in one statement), or
    // create a fresh one. Only `id` is consumed downstream. `force_new` skips
    // the resume lookup entirely so the match below always falls to create.
    let resumed = if req.force_new.unwrap_or(false) {
        None
    } else {
        chat_repo
            .resume_latest_session(user_id, instance_id, channel)
            .await?
    };
    let (session_id, is_new) = match resumed {
        Some(s) => (s.id, false),
        None => {
            let metadata = if req.is_demo.unwrap_or(false) {
                serde_json::json!({ "is_demo": true })
            } else {
                serde_json::json!({})
            };
            let s = chat_repo
                .create_session_with_metadata(user_id, instance_id, metadata, channel)
                .await?;
            (s.id, true)
        }
    };

    Ok(ResolvedSession {
        session_id,
        instance_id,
        persona_name,
        is_new,
    })
}

/// Start (or resume) a chat session for the JWT user.
///
/// Resolution rules:
///   * `instance_id` provided → must belong to the JWT user.
///   * else `genome_id` provided → look up (or auto-create) the user's
///     active instance of that genome.
///   * else (neither provided) → 400 Bad Request.
#[utoipa::path(
    post,
    path = "/comp/chat/start",
    tag = "companion",
    request_body = StartChatRequest,
    responses(
        (status = 200, body = StartChatResponse),
        (status = 400, description = "missing genome_id and no existing instance"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "instance not owned by this user"),
        (status = 404, description = "instance/genome not found")
    ),
    security(("bearer" = []))
)]
async fn start_chat(
    State(state): State<AppState>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<StartChatRequest>,
) -> Result<Json<StartChatResponse>, AppError> {
    let resolved = resolve_or_create_session(&state, user_id, &req).await?;
    Ok(Json(StartChatResponse {
        session_id: resolved.session_id,
        instance_id: resolved.instance_id,
        persona_name: resolved.persona_name,
        is_new: resolved.is_new,
    }))
}

/// Paginated chat history (oldest-first) for the given session.
#[utoipa::path(
    get,
    path = "/comp/chat/{session_id}/history",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id"),
        ("limit" = Option<i64>, Query, description = "Max rows (default 20, capped at 50)"),
        ("offset" = Option<i64>, Query, description = "Page offset, default 0")
    ),
    responses(
        (status = 200, body = HistoryResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session"),
        (status = 404, description = "session not found")
    ),
    security(("bearer" = []))
)]
async fn get_history(
    State(state): State<AppState>,
    Path(session_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<HistoryResponse>, AppError> {
    let session = require_session_for_user(&state, session_id, user_id).await?;

    let limit = query.limit.unwrap_or(20).clamp(1, 50);
    let offset = query.offset.unwrap_or(0).max(0);

    let chat_repo = ChatRepo { pool: &state.pool };
    let rows = chat_repo.history(session_id, limit, offset).await?;
    let ids: Vec<Uuid> = rows.iter().map(|m| m.id).collect();
    let now = chrono::Utc::now();
    let mut receipts = crate::routes::life_choices::receipts_for(&state.pool, &ids, now).await?;
    let mut dates = crate::pipeline::activity::receipts_for(&state.pool, &ids, now).await?;
    let mut reactions = if session.channel == "group" {
        crate::routes::reaction::group_reactions_for(&state.pool, &ids).await?
    } else {
        Default::default()
    };

    let entries: Vec<ChatHistoryEntry> = rows
        .into_iter()
        .map(|m| ChatHistoryEntry {
            id: m.id,
            life_choice: receipts.remove(&m.id),
            activity: dates.remove(&m.id),
            reactions: reactions.remove(&m.id),
            user_message_id: m.user_message_id,
            image: m.metadata.as_ref().and_then(|md| md.get("image")).is_some(),
            reply_to_message_id: m
                .metadata
                .as_ref()
                .and_then(|md| md.get("reply_to_message_id"))
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok()),
            action: m
                .metadata
                .as_ref()
                .and_then(|md| md.get("action"))
                .and_then(crate::routes::companion_stream::UserActionView::from_metadata_action),
            reaction: crate::routes::reaction::reaction_view(m.reaction, m.reacted_at),
            occasion: m
                .metadata
                .as_ref()
                .and_then(|md| md.get("proactive"))
                .and_then(|v| v.as_str())
                .and_then(crate::routes::session_open::GreetingOccasion::from_name),
            speaker_session_id: m.speaker_session_id,
            role: m.role,
            content: m.content,
            sent_at: m.sent_at,
            // Vestigial: the engine.chat_messages.extracted_facts column was
            // dropped in migration 0017. The field stays on this canonical
            // DTO (always null) to preserve the documented OSS API contract.
            extracted_facts: None,
            channel: m.channel,
            read_at: m.read_at,
        })
        .collect();
    let total = entries.len();

    Ok(Json(HistoryResponse {
        session_id,
        messages: entries,
        total,
    }))
}

/// The recoverable `image_request` payload (same fields as the SSE frame,
/// minus the frame discriminator).
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ImageRequestPayloadResponse {
    #[schema(value_type = String)]
    pub message_id: Uuid,
    /// Base64 (STANDARD) of the UTF-8 composed prompt — identical encoding
    /// to the SSE frame's `composed_prompt`.
    pub composed_prompt: String,
    /// `"face"` | `"previous"`. Absent on rows persisted before the marker
    /// carried it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aspect_ratio: Option<String>,
    /// The second person in a group picture; absent on every other row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub companion: Option<crate::pipeline::stream::ImageCompanion>,
}

/// The delegated `image_request` payload for one persisted image turn.
///
/// The SSE frame is wire-only: an async turn, or a stream client that
/// disconnected before the frame fired, never receives it. This endpoint
/// recovers the same payload from what the turn persisted — `metadata.image`
/// on the assistant row plus the composed prompt on its `chat_images_events`
/// audit row. 404 when the message is not an image turn, or when the compose
/// event was never recorded (the audit write is fail-open) — in that case
/// the prompt is genuinely unrecoverable and the consumer should treat the
/// turn as text-only.
#[utoipa::path(
    get,
    path = "/comp/chat/{session_id}/messages/{message_id}/image-request",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id"),
        ("message_id" = Uuid, Path, description = "Assistant image-turn message id")
    ),
    responses(
        (status = 200, body = ImageRequestPayloadResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session"),
        (status = 404, description = "session/message not found, not an image turn, or prompt unavailable")
    ),
    security(("bearer" = []))
)]
async fn get_image_request_payload(
    State(state): State<AppState>,
    Path((session_id, message_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<Json<ImageRequestPayloadResponse>, AppError> {
    require_session_for_user(&state, session_id, user_id).await?;
    let chat_repo = ChatRepo { pool: &state.pool };
    let msg = chat_repo
        .message_by_id_in_session(session_id, message_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such message".into()))?;
    Ok(Json(image_request_payload(&state, session_id, &msg).await?))
}

/// The delegated `image_request` payload rebuilt from a stored row: its
/// `metadata.image` marker plus the composed prompt on the compose audit row.
/// `NotFound` when the row is not an image turn or the prompt was never
/// recorded.
pub(crate) async fn image_request_payload(
    state: &AppState,
    session_id: Uuid,
    msg: &eros_engine_store::chat::ChatMessage,
) -> Result<ImageRequestPayloadResponse, AppError> {
    let image = msg
        .metadata
        .as_ref()
        .and_then(|m| m.get("image"))
        .cloned()
        .ok_or_else(|| AppError::NotFound("not an image turn".into()))?;
    let compose_event_id = image
        .get("compose_event_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| {
            AppError::NotFound("prompt unavailable (compose event was never recorded)".into())
        })?;
    let prompt = eros_engine_store::image_events::ImageComposeEventRepo { pool: &state.pool }
        .composed_prompt_in_session(compose_event_id, session_id)
        .await?
        .ok_or_else(|| AppError::NotFound("prompt unavailable".into()))?;
    use base64::Engine as _;
    Ok(ImageRequestPayloadResponse {
        message_id: msg.id,
        composed_prompt: base64::engine::general_purpose::STANDARD.encode(prompt.as_bytes()),
        image_ref: image
            .get("image_ref")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        aspect_ratio: image
            .get("aspect_ratio")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        companion: image
            .get("companion")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok()),
    })
}

/// All sessions for the JWT user. The `{user_id}` path parameter MUST
/// match the JWT's user_id; mismatch returns 403.
#[utoipa::path(
    get,
    path = "/comp/chat/{user_id}/sessions",
    tag = "companion",
    params(("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)")),
    responses(
        (status = 200, body = ListSessionsResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT")
    ),
    security(("bearer" = []))
)]
async fn list_sessions(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<ListSessionsResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let repo = ChatRepo { pool: &state.pool };
    let sessions = repo.list_sessions(user_id).await?;
    let entries = sessions
        .into_iter()
        .map(|s| SessionListEntry {
            session_id: s.id,
            instance_id: s.instance_id,
            is_converted: s.is_converted,
            last_active_at: s.last_active_at,
            channel: s.channel,
        })
        .collect();
    Ok(Json(ListSessionsResponse {
        user_id,
        sessions: entries,
    }))
}

/// Typed human_insights profile for the JWT user. The path `user_id` MUST
/// match the JWT's user_id; mismatch returns 403.
#[utoipa::path(
    get,
    path = "/comp/user/{user_id}/profile",
    tag = "companion",
    params(("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)")),
    responses(
        (status = 200, body = ProfileResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT")
    ),
    security(("bearer" = []))
)]
async fn get_profile(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<ProfileResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let repo = HumanInsightRepo { pool: &state.pool };
    let row = repo.load(user_id).await?;
    Ok(Json(ProfileResponse::from_row(user_id, row)))
}

/// Typed `character_insights` profile for one relationship. The instance's
/// `owner_uid` MUST match the JWT's user_id; mismatch returns 403, and an
/// unknown or archived instance returns 404.
#[utoipa::path(
    get,
    path = "/comp/instance/{instance_id}/profile",
    tag = "companion",
    params(("instance_id" = Uuid, Path, description = "Persona instance id owned by the JWT user")),
    responses(
        (status = 200, body = CharacterProfileResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "instance is not owned by the JWT user"),
        (status = 404, description = "no such active instance")
    ),
    security(("bearer" = []))
)]
async fn get_character_profile(
    State(state): State<AppState>,
    Path(instance_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<CharacterProfileResponse>, AppError> {
    // The path key is an instance, not a user, so ownership is read through
    // the instance rather than compared against the path.
    let gate = PersonaRepo { pool: &state.pool }
        .load_instance_gate(instance_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such instance".into()))?;
    if gate.owner_uid != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }

    let row = eros_engine_store::character_insight::CharacterInsightRepo { pool: &state.pool }
        .load(instance_id)
        .await?;
    Ok(Json(CharacterProfileResponse::from_row(instance_id, row)))
}

/// Soft-delete every session this user holds with one persona instance.
///
/// The conversation stops being visible and stops being resumable, and the
/// relationship state — affinity, relationship-layer memories, character
/// insights, user insights, and the relationship scanner's scan state,
/// episodes, arc and journal — is deleted so the next conversation starts
/// genuinely cold. The transcript in `chat_messages` is NOT deleted: it is
/// evidence, and the audit tables that reference a session by id finally
/// point at something readable.
///
/// Keyed by instance because the instance is the unit of a relationship;
/// archiving one session and leaving its siblings resumable would not give the
/// caller the fresh start it asked for. Every channel goes, voice included.
///
/// Idempotent: a second call returns 200 with `archived_sessions: 0`.
///
/// There is no restore endpoint by design. Reviving a session is an operator
/// action and `UPDATE engine.chat_sessions SET archived = false WHERE id = …`
/// is the whole of it; the relationship state stays gone.
#[utoipa::path(
    delete,
    path = "/comp/instance/{instance_id}/sessions",
    tag = "companion",
    params(("instance_id" = Uuid, Path, description = "Persona instance id owned by the JWT user")),
    responses(
        (status = 200, body = ArchiveSessionsResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "instance is not owned by the JWT user"),
        (status = 404, description = "no such instance")
    ),
    security(("bearer" = []))
)]
async fn archive_instance_sessions(
    State(state): State<AppState>,
    Path(instance_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<ArchiveSessionsResponse>, AppError> {
    // Ownership is read through the instance, not compared against the path —
    // same shape as `get_character_profile`. Unlike that route this ignores
    // `status`: see `PersonaRepo::instance_owner`.
    let owner = PersonaRepo { pool: &state.pool }
        .instance_owner(instance_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such instance".into()))?;
    if owner != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }

    let archived = eros_engine_store::session_archive::SessionArchiveRepo { pool: &state.pool }
        .archive_relationship(jwt_user, instance_id)
        .await?;

    Ok(Json(ArchiveSessionsResponse {
        instance_id,
        archived_sessions: archived as i64,
    }))
}

/// Mark every message in the session the user did not author as read.
///
/// Write-only. The engine records the timestamp and stops there: it does not
/// notify and does not decide what "read" looks like. A group's DTO carries
/// `unread_count`, the rows this call would stamp that a client shows; for a
/// 1:1 session a consumer reads `read_at` off the history entries and renders
/// whatever it wants.
///
/// Whole-session, no body, no `up_to` watermark. A chat screen that rendered a
/// backscroll has shown the window; a partial-read vocabulary would make the
/// engine store how far someone scrolled, which it has no way to be right
/// about.
///
/// Out of reach here: `user` rows, which carry the engine's own stamp (the
/// moment the turn handed the message to its first model).
///
/// Voice sessions are accepted, and so are their assistant rows — those are
/// messages addressed to the human like any other, and only the ENGINE's writer
/// is text-only. The `409 wrong_channel` gate on the send routes exists because
/// those write channel-specific rows; this one does not.
///
/// Idempotent: an existing stamp is never pushed forward, so `marked` counts
/// real transitions and a second call returns 200 with `marked: 0`.
#[utoipa::path(
    post,
    path = "/comp/chat/{session_id}/read",
    tag = "companion",
    params(("session_id" = Uuid, Path, description = "Chat session id")),
    responses(
        (status = 200, body = MarkReadResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session"),
        (status = 404, description = "session not found")
    ),
    security(("bearer" = []))
)]
async fn mark_session_read(
    State(state): State<AppState>,
    Path(session_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<Json<MarkReadResponse>, AppError> {
    require_session_for_user(&state, session_id, user_id).await?;

    let marked = ChatRepo { pool: &state.pool }
        .mark_session_read(session_id)
        .await?;

    Ok(Json(MarkReadResponse {
        session_id,
        marked: marked as i64,
    }))
}

// ─── Router ─────────────────────────────────────────────────────────

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(start_chat))
        .routes(routes!(get_history))
        .routes(routes!(get_image_request_payload))
        .routes(routes!(list_sessions))
        .routes(routes!(get_profile))
        .routes(routes!(get_character_profile))
        .routes(routes!(archive_instance_sessions))
        .routes(routes!(mark_session_read))
}

// ────────────────────────────────────────────────────────────────────
// Test helpers — visible to other modules' #[cfg(test)] blocks so sibling
// test modules can reuse `test_state`. Lives outside the inner `tests`
// module on purpose; Rust's visibility rules don't let a sibling module
// reach into a private `mod tests`.
// ────────────────────────────────────────────────────────────────────
#[cfg(test)]
pub(crate) const TEST_SECRET: &str = "test-secret-companion-routes";

/// The config `test_state` runs with: every secret unset, sweepers off.
#[cfg(test)]
pub(crate) fn test_config() -> crate::state::ServerConfig {
    crate::state::ServerConfig {
        // Default tuning: at a fresh seed (tier 1, no counterpart penalty)
        // rule deltas land 1:1.
        affinity_tuning: eros_engine_core::affinity::AffinityTuning::default(),
        bind_addr: "127.0.0.1:0".into(),
        // Sweeper disabled in tests — unit tests don't spawn it
        // and the fields are just for AppState completeness.
        dreaming_tick: std::time::Duration::ZERO,
        dreaming_idle_threshold: std::time::Duration::from_secs(3600),
        dreaming_claim_stale_threshold: std::time::Duration::from_secs(600),
        // Voice ingestion ON in tests — matches the production default.
        dreaming_voice_disabled: false,
        openrouter_usage_hidden_keys: std::collections::HashSet::new(),
        // Snapshot sweeper disabled in tests — same rationale as dreaming.
        snapshot: crate::state::SnapshotConfig {
            disabled: true,
            cron: "0 0 23 * * *".into(),
            tz: chrono_tz::Asia::Singapore,
        },
        prompt_log_dir: None,
        // Echo cancellation ON in tests — matches the production default.
        chat_echo_cancellation_disabled: false,
        // Noise cancellation ON in tests — matches the production default.
        chat_noise_cancellation_disabled: false,
        world: crate::state::parse_world_config(None, None, None, None, None, None),
        chat_queue: crate::state::parse_chat_queue_config(None, None, None, None, None, None, None),
        reaction_emoji: None,
        byok: crate::state::ByokConfig::default(),
        byoc: crate::state::ByocConfig::default(),
        caller_secret: crate::state::CallerSecretConfig::default(),
        insights_export: crate::state::InsightsExportConfig::default(),
        facts_export: crate::state::FactsExportConfig::default(),
        views_export: crate::state::ViewsExportConfig::default(),
        user_erase: crate::state::UserEraseConfig::default(),
        genome_write: crate::state::GenomeWriteConfig::default(),
        masters: crate::state::MasterSecrets::default(),
        profile_rebuild: crate::state::parse_profile_rebuild_config(None, None, None, None),
        view_extraction: crate::state::parse_view_extraction_config(None, None, None),
        fact_grouping: crate::state::parse_fact_grouping_config(None, None, None, None),
    }
}

#[cfg(test)]
pub(crate) fn test_state(pool: sqlx::PgPool) -> AppState {
    use crate::auth::supabase::SupabaseJwtValidator;
    use crate::auth::AuthValidator;
    use std::sync::Arc;

    let auth: Arc<dyn AuthValidator> =
        Arc::new(SupabaseJwtValidator::new().with_legacy_secret(TEST_SECRET.into()));
    AppState {
        pool,
        auth,
        config: test_config(),
        openrouter: Arc::new(eros_engine_llm::openrouter::OpenRouterClient::new(
            "stub".into(),
        )),
        embed: Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(
                &eros_engine_llm::model_config::ModelConfig::default(),
                |k| (k == "VOYAGE_API_KEY").then(|| "test-key".to_string()),
            )
            .expect("test embedding router: default config resolves to Voyage with a test key"),
        ),
        model_config: Arc::new(eros_engine_llm::model_config::ModelConfig::default()),
        output_regex: std::sync::Arc::new(Vec::new()),
        stream_slots: std::sync::Arc::new(crate::state::StreamSlots::default()),
        world_configured: false,
        stories_configured: false,
        chat_queue_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
        byok: crate::byok::ByokRuntime::new(false),
    }
}

// ────────────────────────────────────────────────────────────────────
// Integration tests
//
// These exercise the route module's HTTP+DB side-effects against a
// live Postgres instance (via `#[sqlx::test]`). They do NOT exercise
// the LLM-driven path (full end-to-end LLM testing is the job of the
// deploy smoke); the message/streaming routes are covered by the
// pipeline tests instead.
// ────────────────────────────────────────────────────────────────────

// Test helpers shared with sibling test modules (e.g. routes::bff::companion).
// Lives outside `mod tests` so other modules' `#[cfg(test)]` blocks can reach
// them via `crate::routes::companion::testutil` — `mod tests` is private by convention.
#[cfg(test)]
pub(crate) mod testutil {
    /// A fixed-offset zone in which it is `hour` o'clock at this moment, for
    /// a route that reads its own clock.
    pub fn zone_where_it_is(hour: u32) -> String {
        use chrono::Timelike;
        let east = (hour as i32 - chrono::Utc::now().hour() as i32).rem_euclid(24);
        // UTC-11 to UTC+12; the `Etc` names count the other way.
        match if east > 12 { east - 24 } else { east } {
            0 => "Etc/GMT".into(),
            east => format!("Etc/GMT{:+}", -east),
        }
    }

    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
        Router,
    };
    use jsonwebtoken::{encode, EncodingKey, Header};
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use tower::Service;
    use uuid::Uuid;

    use crate::state::AppState;

    pub(crate) fn mint_test_jwt(uid: Uuid) -> String {
        let exp = (chrono::Utc::now() + chrono::Duration::hours(1)).timestamp();
        encode(
            &Header::default(),
            &json!({ "sub": uid.to_string(), "exp": exp }),
            &EncodingKey::from_secret(super::TEST_SECRET.as_ref()),
        )
        .expect("test jwt encodes")
    }

    pub(crate) fn build_router(state: AppState) -> Router {
        let (axum_router, _api) = crate::routes::router(state.clone()).split_for_parts();
        axum_router.with_state(state)
    }

    /// A response that may be an SSE stream: its status, its content type,
    /// and the JSON of every `data:` line (empty for a non-stream body).
    pub(crate) async fn send_sse(
        router: &mut Router,
        req: Request<Body>,
    ) -> (StatusCode, String, Vec<Value>) {
        let resp = router.call(req).await.expect("router call infallible");
        let status = resp.status();
        let content_type = resp
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read body");
        let frames = String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|d| serde_json::from_str(d).ok())
            .collect();
        (status, content_type, frames)
    }

    /// The frames of an SSE response a handler returned.
    pub(crate) async fn read_sse(resp: axum::response::Response) -> Vec<Value> {
        let bytes = to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read body");
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|d| serde_json::from_str(d).ok())
            .collect()
    }

    /// A streamed upstream completion: one content chunk per entry.
    pub(crate) fn upstream_sse(chunks: &[&str]) -> wiremock::ResponseTemplate {
        let mut body = String::new();
        for c in chunks {
            body.push_str(&format!(
                "data: {}\n\n",
                serde_json::json!({"id": "gen-s", "model": "served",
                    "choices": [{"delta": {"content": c}}]})
            ));
        }
        body.push_str("data: [DONE]\n\n");
        wiremock::ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
    }

    /// The image composer on `mock`, answering `prompt` and `caption` to a
    /// request whose prompt is "COMPOSE".
    pub(crate) async fn mount_composer(mock: &wiremock::MockServer, prompt: &str, caption: &str) {
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains("COMPOSE"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-compose",
                "model": "served/composer",
                "choices": [{"message": {"content":
                    json!({"prompt": prompt, "caption": caption}).to_string()}}],
            })))
            .mount(mock)
            .await;
    }

    /// The `type` of each frame.
    pub(crate) fn frame_types(frames: &[Value]) -> Vec<&str> {
        frames
            .iter()
            .map(|f| f["type"].as_str().unwrap_or_default())
            .collect()
    }

    pub(crate) async fn send_request(
        router: &mut Router,
        req: Request<Body>,
    ) -> (StatusCode, Value) {
        let resp = router.call(req).await.expect("router call infallible");
        let status = resp.status();
        let body_bytes = to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read body");
        let json = if body_bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice::<Value>(&body_bytes).unwrap_or(Value::Null)
        };
        (status, json)
    }

    pub(crate) async fn seed_genome(pool: &PgPool, name: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ($1, 'you are a companion', '{}'::jsonb) RETURNING id",
        )
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    pub(crate) async fn seed_session(pool: &PgPool, user_id: Uuid, instance_id: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    pub(crate) async fn seed_group_session(pool: &PgPool, user_id: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    pub(crate) async fn seed_instance(pool: &PgPool, genome_id: Uuid, owner: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Genome + active instance in one step, returning the instance id.
    /// Since 0040 `chat_sessions.instance_id` carries a real FK, so tests that
    /// only need "some valid instance" must persist one instead of fabricating
    /// a bare `Uuid::new_v4()`. The genome name is randomised so repeat calls
    /// never collide on `persona_instances UNIQUE(genome_id, owner_uid)`.
    pub(crate) async fn seed_persona_instance(pool: &PgPool, owner: Uuid) -> Uuid {
        let genome_id = seed_genome(pool, &format!("seed-{}", Uuid::new_v4())).await;
        seed_instance(pool, genome_id, owner).await
    }

    /// The caller secret of a state built by [`enable_byoc`].
    pub(crate) const BYOC_SECRET: &str = "byoc-caller-secret-for-tests-0123456789";

    /// Turn BYOC on, as a deployment that set `BYOC_CALLER_SECRET` would.
    pub(crate) fn enable_byoc(state: &mut AppState) {
        state.config.byoc.caller_secret = Some(BYOC_SECRET.into());
    }

    /// A BYOC instance and the key it was created under.
    pub(crate) async fn seed_byoc_instance_with_key(
        pool: &PgPool,
        owner: Uuid,
    ) -> (Uuid, [u8; 32]) {
        let key = crate::byoc::mint_key();
        let id = eros_engine_store::persona::PersonaRepo { pool }
            .create_byoc_instance(owner, &key)
            .await
            .unwrap();
        (id, key)
    }

    /// A BYOC instance with one text session; returns (instance, session).
    pub(crate) async fn seed_byoc_session(pool: &PgPool, owner: Uuid) -> (Uuid, Uuid) {
        let (instance_id, _) = seed_byoc_instance_with_key(pool, owner).await;
        let session_id = seed_session(pool, owner, instance_id).await;
        (instance_id, session_id)
    }

    /// Row counts a turn would grow: messages, queued turns and life events of
    /// `session_id`. A refused request leaves all three unchanged.
    pub(crate) async fn session_footprint(pool: &PgPool, session_id: Uuid) -> (i64, i64, i64) {
        let count = |table: &'static str| async move {
            sqlx::query_scalar::<_, i64>(&format!(
                "SELECT count(*) FROM engine.{table} WHERE session_id = $1"
            ))
            .bind(session_id)
            .fetch_one(pool)
            .await
            .unwrap()
        };
        (
            count("chat_messages").await,
            count("chat_turn_queue").await,
            count("persona_events").await,
        )
    }

    /// The one-hour date the instance's invitation in `session_id` opened, its
    /// event starting at `at`: the date runs until `at` plus an hour.
    pub(crate) async fn seed_date(
        pool: &PgPool,
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Uuid,
        at: chrono::DateTime<chrono::Utc>,
    ) -> eros_engine_store::activity::ActivityRecord {
        let invitation: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', '去海边走走吧', $2) RETURNING id",
        )
        .bind(session_id)
        .bind(json!({"action": {
            "type": "date", "duration": "short", "place": "海边", "content": "散步"
        }}))
        .fetch_one(pool)
        .await
        .unwrap();
        eros_engine_store::activity::ActivityRepo { pool }
            .accept(
                &eros_engine_store::activity::NewActivity {
                    session_id,
                    user_id,
                    instance_id,
                    message_id: invitation,
                    duration: eros_engine_core::types::DateDuration::Short,
                    place: "海边",
                    content: "散步",
                    fame_accept: None,
                    decided_by: eros_engine_core::types::DecidedBy::Judge,
                },
                at,
            )
            .await
            .unwrap()
            .expect("the date opened")
    }

    /// A user turn sent under `client_msg_id` in `session_id`, with her reply
    /// stored: what a retry of that send is answered from. Returns the user row.
    pub(crate) async fn seed_answered_turn(
        pool: &PgPool,
        session_id: Uuid,
        client_msg_id: &str,
        metadata: Option<&Value>,
    ) -> Uuid {
        use eros_engine_store::chat::{AssistantInsert, ChatRepo, UpsertUserOutcome};
        let chat = ChatRepo { pool };
        let user_row = match chat
            .upsert_user_message_idempotent(session_id, "", client_msg_id, "user", metadata)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("expected Inserted, got {other:?}"),
        };
        chat.insert_assistant_batch(
            session_id,
            user_row,
            &[AssistantInsert {
                llm_attempts: None,
                gateway_errors: None,
                id: Uuid::new_v4(),
                content: "好呀".into(),
                assistant_action_type: "reply".into(),
                continues_from_message_id: None,
                truncated: false,
                generation_id: None,
                filter_audit: None,
                metadata: None,
                speaker_session_id: None,
            }],
        )
        .await
        .unwrap();
        user_row
    }

    /// A one-hour date opened by an invitation sent under `client_msg_id` in
    /// `session_id` and answered, as the stream route leaves a turn her accept
    /// opened: the date is running, and the client may retry the send.
    pub(crate) async fn seed_accepted_invitation(
        pool: &PgPool,
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Uuid,
        client_msg_id: &str,
    ) -> eros_engine_store::activity::ActivityRecord {
        let invitation = seed_answered_turn(
            pool,
            session_id,
            client_msg_id,
            Some(&json!({"action": {
                "type": "date", "duration": "short", "place": "海边", "content": "散步"
            }})),
        )
        .await;
        eros_engine_store::activity::ActivityRepo { pool }
            .accept(
                &eros_engine_store::activity::NewActivity {
                    session_id,
                    user_id,
                    instance_id,
                    message_id: invitation,
                    duration: eros_engine_core::types::DateDuration::Short,
                    place: "海边",
                    content: "散步",
                    fame_accept: None,
                    decided_by: eros_engine_core::types::DecidedBy::Judge,
                },
                chrono::Utc::now(),
            )
            .await
            .unwrap()
            .expect("the date opened")
    }

    /// A v1 card sealed under `key`, as a downstream sends it.
    pub(crate) fn sealed_card(
        key: &[u8; 32],
        name: &str,
        system_prompt: &str,
        art: Value,
    ) -> String {
        crate::byoc::seal(key, &crate::byoc::card_json(name, system_prompt, art))
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::{
        build_router, mint_test_jwt, seed_genome, seed_instance, seed_session, send_request,
    };
    use super::*;

    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
    };
    use serde_json::json;
    use sqlx::PgPool;

    // ─── Test 1: public /healthz still works without bearer ─────────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn healthz_unauthenticated_returns_200(pool: PgPool) {
        let state = test_state(pool);
        let mut app = build_router(state);

        let req = Request::builder()
            .uri("/healthz")
            .body(Body::empty())
            .unwrap();
        let (status, body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "ok");
    }

    // ─── Test 2: protected route rejects requests without bearer ────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn protected_route_401_without_bearer(pool: PgPool) {
        let state = test_state(pool);
        let mut app = build_router(state);

        let req = Request::builder()
            .uri(format!("/comp/chat/{}/sessions", Uuid::new_v4()))
            .body(Body::empty())
            .unwrap();
        let (status, _body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    // ─── Test 3: start_chat creates a session for the JWT user ──────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_chat_creates_session_for_jwt_user_id(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Echo").await;
        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let body = serde_json::to_vec(&json!({ "genome_id": genome_id })).unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let (status, resp) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK, "got body: {resp}");

        let session_id_str = resp["session_id"].as_str().expect("session_id present");
        let session_id = Uuid::parse_str(session_id_str).unwrap();
        assert_eq!(resp["persona_name"], "Echo");
        assert_eq!(resp["is_new"], true);

        // Verify the session row's user_id matches the JWT, NOT something
        // an attacker could put in the body.
        let row_user_id: Uuid =
            sqlx::query_scalar("SELECT user_id FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(row_user_id, user_id);
    }

    // ─── Test 3b: force_new bypasses resume; default still resumes ──

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_force_new_creates_fresh_session_when_one_exists(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Echo").await;
        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        // 1. Plain start creates the first session.
        let body = serde_json::to_vec(&json!({ "genome_id": genome_id })).unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let (status, first) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK, "body={first}");
        assert_eq!(first["is_new"], true);
        let first_id = first["session_id"].as_str().unwrap().to_string();

        // 2. force_new: true must NOT resume — it always creates a fresh session.
        let body =
            serde_json::to_vec(&json!({ "genome_id": genome_id, "force_new": true })).unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let (status, second) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK, "body={second}");
        assert_eq!(second["is_new"], true);
        let second_id = second["session_id"].as_str().unwrap().to_string();
        assert_ne!(
            second_id, first_id,
            "force_new must create a session distinct from the resumable one"
        );

        // 3. A plain (non-force) start afterward resumes the LATEST session —
        //    the one force_new just created, bumped ahead by last_active_at —
        //    not a third fresh one.
        let body = serde_json::to_vec(&json!({ "genome_id": genome_id })).unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let (status, third) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK, "body={third}");
        assert_eq!(third["is_new"], false);
        assert_eq!(third["session_id"].as_str().unwrap(), second_id);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_force_new_on_voice_channel(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nyx").await;
        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        // 1. Plain voice start creates the first voice session.
        let body =
            serde_json::to_vec(&json!({ "genome_id": genome_id, "channel": "voice" })).unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let (status, first) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK, "body={first}");
        assert_eq!(first["is_new"], true);
        let first_id = first["session_id"].as_str().unwrap().to_string();

        // 2. force_new on voice must create a fresh voice session, not resume.
        let body = serde_json::to_vec(
            &json!({ "genome_id": genome_id, "channel": "voice", "force_new": true }),
        )
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let (status, second) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK, "body={second}");
        assert_eq!(second["is_new"], true);
        let second_id_str = second["session_id"].as_str().unwrap();
        assert_ne!(second_id_str, first_id);
        let second_id = Uuid::parse_str(second_id_str).unwrap();

        // The fresh session must land on the voice channel, not silently
        // reset to text.
        let channel: String =
            sqlx::query_scalar("SELECT channel FROM engine.chat_sessions WHERE id = $1")
                .bind(second_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(channel, "voice");
    }

    // ─── Test 4: cross-user GET /chat/{user_id}/sessions → 403 ──────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn get_sessions_403_when_path_user_id_differs_from_jwt(pool: PgPool) {
        let attacker = Uuid::new_v4();
        let victim = Uuid::new_v4();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(attacker);

        let req = Request::builder()
            .uri(format!("/comp/chat/{victim}/sessions"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let (status, _body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    // ─── Test 4b: GET /sessions exposes channel for text vs voice ───

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn get_sessions_exposes_channel_text_and_voice(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nyx").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;

        // seed_session creates a plain (text-channel-default) session.
        let text_session = seed_session(&pool, user_id, instance_id).await;
        let voice_session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'voice') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let req = Request::builder()
            .uri(format!("/comp/chat/{user_id}/sessions"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let (status, body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");

        let sessions = body["sessions"].as_array().expect("sessions array");
        assert_eq!(sessions.len(), 2);

        let channel_of = |id: Uuid| -> Option<String> {
            sessions
                .iter()
                .find(|s| s["session_id"].as_str() == Some(id.to_string().as_str()))
                .and_then(|s| s["channel"].as_str())
                .map(str::to_string)
        };
        assert_eq!(channel_of(text_session), Some("text".to_string()));
        assert_eq!(channel_of(voice_session), Some("voice".to_string()));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_chat_passes_for_legacy_genome(pool: PgPool) {
        // Unchanged path: legacy seed-persona must still work.
        let genome_id = seed_genome(&pool, "Echo").await;
        let user = Uuid::new_v4();
        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user);

        let body = serde_json::to_vec(&serde_json::json!({ "genome_id": genome_id })).unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let (status, _) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
    }

    // ─── Prompt-traits validator unit tests ─────────────────────────

    #[test]
    fn validate_traits_accepts_empty_input() {
        let out = validate_prompt_traits(&[]).expect("empty ok");
        assert!(out.is_empty());
    }

    #[test]
    fn validate_traits_accepts_two_well_formed_entries() {
        let dtos = vec![
            PromptTraitDto {
                tag: "nsfw_boost".into(),
                text: "x".into(),
            },
            PromptTraitDto {
                tag: "politics_open".into(),
                text: "y".into(),
            },
        ];
        let out = validate_prompt_traits(&dtos).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].tag, "nsfw_boost");
    }

    #[test]
    fn validate_traits_rejects_more_than_max() {
        let dtos: Vec<PromptTraitDto> = (0..9)
            .map(|i| PromptTraitDto {
                tag: format!("t{i}"),
                text: "x".into(),
            })
            .collect();
        let err = validate_prompt_traits(&dtos).unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));
    }

    #[test]
    fn validate_traits_rejects_oversized_text() {
        let big = "a".repeat(2001);
        let dtos = vec![PromptTraitDto {
            tag: "ok".into(),
            text: big,
        }];
        assert!(matches!(
            validate_prompt_traits(&dtos),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn validate_traits_rejects_empty_text_after_trim() {
        let dtos = vec![PromptTraitDto {
            tag: "ok".into(),
            text: "   ".into(),
        }];
        assert!(matches!(
            validate_prompt_traits(&dtos),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn validate_traits_rejects_invalid_tag_regex() {
        for bad in [
            "",
            "NSFW",
            "with space",
            "too_long_tag_xxxxxxxxxxxxxxxxxxxxxxx",
        ] {
            let dtos = vec![PromptTraitDto {
                tag: bad.into(),
                text: "x".into(),
            }];
            assert!(
                matches!(validate_prompt_traits(&dtos), Err(AppError::BadRequest(_))),
                "tag {bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn validate_traits_rejects_text_with_newlines() {
        let dtos = vec![PromptTraitDto {
            tag: "ok".into(),
            text: "first line\nsecond line".into(),
        }];
        assert!(
            matches!(validate_prompt_traits(&dtos), Err(AppError::BadRequest(_))),
            "embedded newline must be rejected so bullet rendering stays safe"
        );
    }

    #[test]
    fn validate_traits_rejects_text_with_unicode_line_separators() {
        for sep in ["a\u{2028}b", "a\u{2029}b"] {
            let dtos = vec![PromptTraitDto {
                tag: "ok".into(),
                text: sep.into(),
            }];
            assert!(
                matches!(validate_prompt_traits(&dtos), Err(AppError::BadRequest(_))),
                "Unicode line separator in text must be rejected: {sep:?}"
            );
        }
    }

    // ─── LlmAudit validator unit tests ──────────────────────────────

    #[test]
    fn validate_llm_audit_none_returns_none() {
        let out = validate_llm_audit(None).expect("None input ok");
        assert!(out.is_none());
    }

    #[test]
    fn validate_llm_audit_full_passes() {
        let mut metadata = serde_json::Map::new();
        metadata.insert("feature".into(), serde_json::Value::String("chat".into()));
        let dto = LlmAuditDto {
            user: Some("u_abc".into()),
            session_id: Some("conv_xyz".into()),
            metadata: Some(metadata),
        };
        let out = validate_llm_audit(Some(dto)).expect("ok").expect("Some");
        assert_eq!(out.user.as_deref(), Some("u_abc"));
        assert_eq!(out.session_id.as_deref(), Some("conv_xyz"));
        assert_eq!(
            out.metadata
                .as_ref()
                .and_then(|m| m.get("feature"))
                .and_then(|v| v.as_str()),
            Some("chat")
        );
    }

    #[test]
    fn validate_llm_audit_rejects_oversized_user() {
        let dto = LlmAuditDto {
            user: Some("x".repeat(MAX_LLM_AUDIT_STRING_CHARS + 1)),
            session_id: None,
            metadata: None,
        };
        assert!(matches!(
            validate_llm_audit(Some(dto)),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn validate_llm_audit_rejects_oversized_session_id() {
        let dto = LlmAuditDto {
            user: None,
            session_id: Some("x".repeat(MAX_LLM_AUDIT_STRING_CHARS + 1)),
            metadata: None,
        };
        assert!(matches!(
            validate_llm_audit(Some(dto)),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn validate_llm_audit_rejects_too_many_metadata_keys() {
        let mut metadata = serde_json::Map::new();
        for i in 0..(MAX_LLM_AUDIT_METADATA_KEYS + 1) {
            metadata.insert(format!("k{i}"), serde_json::Value::String("v".into()));
        }
        let dto = LlmAuditDto {
            user: None,
            session_id: None,
            metadata: Some(metadata),
        };
        assert!(matches!(
            validate_llm_audit(Some(dto)),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn validate_llm_audit_rejects_invalid_metadata_key_regex() {
        let mut metadata = serde_json::Map::new();
        metadata.insert("Bad Key!".into(), serde_json::Value::String("v".into()));
        let dto = LlmAuditDto {
            user: None,
            session_id: None,
            metadata: Some(metadata),
        };
        assert!(matches!(
            validate_llm_audit(Some(dto)),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn validate_llm_audit_rejects_oversized_metadata_key() {
        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "x".repeat(MAX_LLM_AUDIT_METADATA_KEY_CHARS + 1),
            serde_json::Value::String("v".into()),
        );
        let dto = LlmAuditDto {
            user: None,
            session_id: None,
            metadata: Some(metadata),
        };
        assert!(matches!(
            validate_llm_audit(Some(dto)),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn validate_llm_audit_rejects_non_string_metadata_value() {
        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "feature".into(),
            serde_json::Value::Number(serde_json::Number::from(123)),
        );
        let dto = LlmAuditDto {
            user: None,
            session_id: None,
            metadata: Some(metadata),
        };
        assert!(matches!(
            validate_llm_audit(Some(dto)),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn validate_llm_audit_rejects_oversized_metadata_value() {
        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "feature".into(),
            serde_json::Value::String("v".repeat(MAX_LLM_AUDIT_METADATA_VALUE_CHARS + 1)),
        );
        let dto = LlmAuditDto {
            user: None,
            session_id: None,
            metadata: Some(metadata),
        };
        assert!(matches!(
            validate_llm_audit(Some(dto)),
            Err(AppError::BadRequest(_))
        ));
    }

    // ─── filter_usage_keys unit tests ───────────────────────────────

    #[test]
    fn usage_filter_strips_configured_keys() {
        let mut hidden = std::collections::HashSet::new();
        hidden.insert("cost".to_string());
        hidden.insert("cost_details".to_string());
        let mut usage = Some(serde_json::json!({
            "prompt_tokens": 10,
            "completion_tokens": 8,
            "total_tokens": 18,
            "cost": 0.0004,
            "cost_details": { "upstream": 0.0003 }
        }));
        filter_usage_keys(&mut usage, &hidden);
        let out = usage.expect("usage still Some");
        assert_eq!(out.get("prompt_tokens").and_then(|v| v.as_u64()), Some(10));
        assert_eq!(out.get("total_tokens").and_then(|v| v.as_u64()), Some(18));
        assert!(out.get("cost").is_none(), "cost must be stripped");
        assert!(
            out.get("cost_details").is_none(),
            "cost_details must be stripped"
        );
    }

    #[test]
    fn usage_filter_no_op_when_set_empty() {
        let hidden = std::collections::HashSet::new();
        let original = serde_json::json!({"prompt_tokens": 10, "cost": 0.0004});
        let mut usage = Some(original.clone());
        filter_usage_keys(&mut usage, &hidden);
        assert_eq!(usage, Some(original));
    }

    #[test]
    fn usage_filter_no_op_when_usage_is_none() {
        let mut hidden = std::collections::HashSet::new();
        hidden.insert("cost".to_string());
        let mut usage: Option<serde_json::Value> = None;
        filter_usage_keys(&mut usage, &hidden);
        assert!(usage.is_none());
    }

    #[test]
    fn usage_filter_no_op_when_value_not_object() {
        let mut hidden = std::collections::HashSet::new();
        hidden.insert("cost".to_string());
        let mut usage = Some(serde_json::Value::String("opaque".into()));
        filter_usage_keys(&mut usage, &hidden);
        assert_eq!(usage, Some(serde_json::Value::String("opaque".into())));
    }

    // ─── Message-payload validation (formerly exercised via the sync
    //     /message endpoint; now direct validator calls) ───────────────
    //
    // These cover the prompt-trait limits the sync endpoint used to gate.
    // The sync handler is gone (replaced by /message/stream, which calls
    // the same `validate_prompt_traits`), so they assert on the validator
    // directly — no DB / HTTP plumbing required. The exact over/under-cap
    // inputs match the original endpoint tests.

    #[test]
    fn send_message_rejects_too_many_prompt_traits() {
        // 9 traits > MAX_PROMPT_TRAITS (8) → BadRequest.
        let dtos: Vec<PromptTraitDto> = (0..9)
            .map(|i| PromptTraitDto {
                tag: format!("t{i}"),
                text: "x".into(),
            })
            .collect();
        assert!(matches!(
            validate_prompt_traits(&dtos),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn send_message_rejects_oversized_trait_text() {
        // 2001 chars > MAX_PROMPT_TRAIT_TEXT_CHARS (2000) → BadRequest.
        let dtos = vec![PromptTraitDto {
            tag: "ok".into(),
            text: "a".repeat(2001),
        }];
        assert!(matches!(
            validate_prompt_traits(&dtos),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn send_message_rejects_invalid_tag_regex() {
        // Whitespace + uppercase in tag violates [a-z0-9_]+ → BadRequest.
        let dtos = vec![PromptTraitDto {
            tag: "NSFW Boost".into(),
            text: "x".into(),
        }];
        assert!(matches!(
            validate_prompt_traits(&dtos),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn send_message_accepts_missing_prompt_traits_field() {
        // A missing `prompt_traits` field deserialises to None, which the
        // handler converts to an empty slice — the validator must accept it.
        let out = validate_prompt_traits(&[]).expect("empty/missing must be accepted");
        assert!(out.is_empty());
    }

    // ─── resolve_or_create_session parity tests ──────────────────────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn resolve_or_create_session_returns_resolved_for_legacy_genome(pool: PgPool) {
        // resolve_or_create_session is the extracted core of start_chat. Brand-new
        // user × legacy (asset-less) genome → creates a new instance + new session.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Vita").await;
        let state = test_state(pool.clone());

        let req = StartChatRequest {
            instance_id: None,
            genome_id: Some(genome_id),
            is_demo: None,
            channel: None,
            force_new: None,
        };
        let resolved = resolve_or_create_session(&state, user_id, &req)
            .await
            .expect("resolve_or_create_session");

        assert!(resolved.is_new);
        assert_eq!(resolved.persona_name.as_deref(), Some("Vita"));
        // A second call with the same input should resume — not create a new session.
        let resumed = resolve_or_create_session(&state, user_id, &req)
            .await
            .expect("resume");
        assert!(!resumed.is_new);
        assert_eq!(resumed.session_id, resolved.session_id);
        assert_eq!(resumed.instance_id, resolved.instance_id);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn resolve_reactivates_archived_instance_genome_path(pool: PgPool) {
        // #37: a user with an ARCHIVED instance for the genome must be able
        // to start a chat again. The create-fallback reactivates instead of
        // 500-ing on UNIQUE(genome_id, owner_uid).
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Vita").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(instance_id)
            .execute(&pool)
            .await
            .unwrap();
        let state = test_state(pool.clone());

        let req = StartChatRequest {
            instance_id: None,
            genome_id: Some(genome_id),
            is_demo: None,
            channel: None,
            force_new: None,
        };
        let resolved = resolve_or_create_session(&state, user_id, &req)
            .await
            .expect("must reactivate, not 500");

        // UNIQUE(genome_id, owner_uid) ⇒ the same row is reactivated.
        assert_eq!(resolved.instance_id, instance_id);
        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.persona_instances WHERE id = $1")
                .bind(instance_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "active");
        assert!(resolved.is_new, "no prior session existed");
        assert_eq!(resolved.persona_name.as_deref(), Some("Vita"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn resolve_instance_path_403_for_non_owner(pool: PgPool) {
        let owner = Uuid::new_v4();
        let intruder = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;
        let state = test_state(pool.clone());

        let req = StartChatRequest {
            instance_id: Some(instance_id),
            genome_id: None,
            is_demo: None,
            channel: None,
            force_new: None,
        };
        let err = resolve_or_create_session(&state, intruder, &req)
            .await
            .expect_err("non-owner must be forbidden");
        match err {
            AppError::Forbidden(msg) => assert!(msg.contains("not owned"), "msg={msg}"),
            other => panic!("expected Forbidden, got {other:?}"),
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn resolve_instance_path_404_for_archived_instance(pool: PgPool) {
        // load_instance_gate filters status='active', so an explicit
        // instance_id pointing at an archived instance resolves to 404.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Mira").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(instance_id)
            .execute(&pool)
            .await
            .unwrap();
        let state = test_state(pool.clone());

        let req = StartChatRequest {
            instance_id: Some(instance_id),
            genome_id: None,
            is_demo: None,
            channel: None,
            force_new: None,
        };
        let err = resolve_or_create_session(&state, user_id, &req)
            .await
            .expect_err("archived instance must 404");
        assert!(matches!(err, AppError::NotFound(_)), "got {err:?}");
    }

    // ─── Test 5: ProfileResponse::from_row pins the column mapping ──
    //
    // Pure unit test (no DB): every Option<String> field gets a distinct
    // value (its own field name), so any accidental transposition between
    // `HumanInsightsRow` and `ProfileResponse` fails an assertion here.

    #[test]
    fn profile_response_from_row_maps_fields_by_name() {
        use eros_engine_store::human_insight::HumanInsightsRow;

        let user_id = Uuid::new_v4();
        let updated_at = Utc::now();
        let row = HumanInsightsRow {
            user_id,
            occupation: Some("occupation".into()),
            mbti_guess: Some("mbti_guess".into()),
            love_values: Some("love_values".into()),
            emotional_needs: Some("emotional_needs".into()),
            life_rhythm: Some("life_rhythm".into()),
            interests: vec!["interests_0".into(), "interests_1".into()],
            personality_traits: vec!["personality_traits_0".into()],
            deal_breakers: vec!["deal_breakers_0".into(), "deal_breakers_1".into()],
            education: Some("education".into()),
            education_level: Some("education_level".into()),
            education_status: Some("education_status".into()),
            family: Some("family".into()),
            relationship_history: Some("relationship_history".into()),
            social_pattern: Some("social_pattern".into()),
            future_plans: Some("future_plans".into()),
            finance_status: Some("finance_status".into()),
            kinks: vec!["kinks_0".into(), "kinks_1".into()],
            ideology: Some("ideology".into()),
            mental_health: Some("mental_health".into()),
            updated_at,
        };

        let resp = ProfileResponse::from_row(user_id, Some(row.clone()));
        assert_eq!(resp.user_id, user_id);
        assert_eq!(resp.occupation.as_deref(), Some("occupation"));
        assert_eq!(resp.mbti_guess.as_deref(), Some("mbti_guess"));
        assert_eq!(resp.love_values.as_deref(), Some("love_values"));
        assert_eq!(resp.emotional_needs.as_deref(), Some("emotional_needs"));
        assert_eq!(resp.life_rhythm.as_deref(), Some("life_rhythm"));
        assert_eq!(resp.interests, vec!["interests_0", "interests_1"]);
        assert_eq!(resp.personality_traits, vec!["personality_traits_0"]);
        assert_eq!(
            resp.deal_breakers,
            vec!["deal_breakers_0", "deal_breakers_1"]
        );
        assert_eq!(resp.education.as_deref(), Some("education"));
        assert_eq!(resp.education_level.as_deref(), Some("education_level"));
        assert_eq!(resp.education_status.as_deref(), Some("education_status"));
        assert_eq!(resp.family.as_deref(), Some("family"));
        assert_eq!(
            resp.relationship_history.as_deref(),
            Some("relationship_history")
        );
        assert_eq!(resp.social_pattern.as_deref(), Some("social_pattern"));
        assert_eq!(resp.future_plans.as_deref(), Some("future_plans"));
        assert_eq!(resp.finance_status.as_deref(), Some("finance_status"));
        assert_eq!(resp.kinks, vec!["kinks_0", "kinks_1"]);
        assert_eq!(resp.ideology.as_deref(), Some("ideology"));
        assert_eq!(resp.mental_health.as_deref(), Some("mental_health"));
        assert_eq!(resp.updated_at, Some(row.updated_at));

        // The user reading their own profile sees the sensitive three; the
        // retired geo / matching columns are gone from the wire shape.
        let wire = serde_json::to_value(&resp).unwrap();
        for key in [
            "kinks",
            "ideology",
            "mental_health",
            "education_level",
            "education_status",
        ] {
            assert!(wire.get(key).is_some(), "{key} serialised");
        }
        for key in [
            "city",
            "location",
            "hometown",
            "nationality",
            "preferred_gender",
            "age_min",
            "age_max",
        ] {
            assert!(wire.get(key).is_none(), "{key} must not serialise");
        }

        // None row: every field falls back to its empty/None default.
        let empty = ProfileResponse::from_row(user_id, None);
        assert_eq!(empty.user_id, user_id);
        assert_eq!(empty.occupation, None);
        assert_eq!(empty.mbti_guess, None);
        assert_eq!(empty.love_values, None);
        assert_eq!(empty.emotional_needs, None);
        assert_eq!(empty.life_rhythm, None);
        assert_eq!(empty.interests, Vec::<String>::new());
        assert_eq!(empty.personality_traits, Vec::<String>::new());
        assert_eq!(empty.deal_breakers, Vec::<String>::new());
        assert_eq!(empty.education, None);
        assert_eq!(empty.education_level, None);
        assert_eq!(empty.education_status, None);
        assert_eq!(empty.family, None);
        assert_eq!(empty.relationship_history, None);
        assert_eq!(empty.social_pattern, None);
        assert_eq!(empty.future_plans, None);
        assert_eq!(empty.finance_status, None);
        assert_eq!(empty.kinks, Vec::<String>::new());
        assert_eq!(empty.ideology, None);
        assert_eq!(empty.mental_health, None);
        assert_eq!(empty.updated_at, None);
    }

    // ─── Test 6: GET /comp/instance/{instance_id}/profile ───────────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_profile_returns_the_row_for_its_owner(pool: PgPool) {
        let owner = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Vita").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;
        eros_engine_store::character_insight::CharacterInsightRepo { pool: &pool }
            .apply_extraction(
                instance_id,
                &serde_json::json!({ "location": "公司", "likes": ["雨天"] }),
            )
            .await
            .unwrap();

        let state = test_state(pool.clone());
        let mut router = testutil::build_router(state);
        let req = Request::builder()
            .uri(format!("/comp/instance/{instance_id}/profile"))
            .header(
                "authorization",
                format!("Bearer {}", testutil::mint_test_jwt(owner)),
            )
            .body(Body::empty())
            .unwrap();
        let (status, body) = testutil::send_request(&mut router, req).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["location"], "公司");
        assert_eq!(body["likes"][0], "雨天");
        assert!(body["updated_at"].is_string());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_profile_403s_for_a_non_owner(pool: PgPool) {
        let owner = Uuid::new_v4();
        let intruder = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Vita").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;

        let state = test_state(pool.clone());
        let mut router = testutil::build_router(state);
        let req = Request::builder()
            .uri(format!("/comp/instance/{instance_id}/profile"))
            .header(
                "authorization",
                format!("Bearer {}", testutil::mint_test_jwt(intruder)),
            )
            .body(Body::empty())
            .unwrap();
        let (status, _) = testutil::send_request(&mut router, req).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_profile_404s_for_an_unknown_instance(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let state = test_state(pool.clone());
        let mut router = testutil::build_router(state);
        let req = Request::builder()
            .uri(format!("/comp/instance/{}/profile", Uuid::new_v4()))
            .header(
                "authorization",
                format!("Bearer {}", testutil::mint_test_jwt(user_id)),
            )
            .body(Body::empty())
            .unwrap();
        let (status, body) = testutil::send_request(&mut router, req).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(
            body["error"], "not_found",
            "must be the handler's gate 404, not axum's unmatched-route 404"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_profile_is_all_null_before_the_first_extraction(pool: PgPool) {
        let owner = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Vita").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;

        let state = test_state(pool.clone());
        let mut router = testutil::build_router(state);
        let req = Request::builder()
            .uri(format!("/comp/instance/{instance_id}/profile"))
            .header(
                "authorization",
                format!("Bearer {}", testutil::mint_test_jwt(owner)),
            )
            .body(Body::empty())
            .unwrap();
        let (status, body) = testutil::send_request(&mut router, req).await;

        assert_eq!(status, StatusCode::OK);
        assert!(body["location"].is_null());
        assert_eq!(body["likes"], serde_json::json!([]));
        assert!(body["updated_at"].is_null(), "no row yet ⇒ null stamp");
    }

    fn archive_request(instance_id: Uuid, jwt: &str) -> Request<Body> {
        Request::builder()
            .method("DELETE")
            .uri(format!("/comp/instance/{instance_id}/sessions"))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .body(Body::empty())
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn archive_sessions_hides_history_and_is_idempotent(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        let (status, body) = send_request(&mut router, archive_request(instance_id, &jwt)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["archived_sessions"], 1);
        assert_eq!(body["instance_id"], instance_id.to_string());

        // Every read surface now behaves as if the session never existed.
        let (status, _) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "archived history is 404");

        let (status, _) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/bff/v1/comp/affinity/{session_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "archived affinity is 404");

        let (_, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{user_id}/sessions"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(body["sessions"].as_array().unwrap().len(), 0);

        // Repeat call: nothing left to flip, still 200.
        let (status, body) = send_request(&mut router, archive_request(instance_id, &jwt)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["archived_sessions"], 0);
    }

    /// The point of deleting the relationship state: the user comes back to a
    /// new session, not a resurrected one.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn chat_start_after_archive_returns_a_new_session(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let old_session = seed_session(&pool, user_id, instance_id).await;
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        send_request(&mut router, archive_request(instance_id, &jwt)).await;

        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .method("POST")
                .uri("/comp/chat/start")
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "instance_id": instance_id.to_string() }).to_string(),
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_ne!(
            body["session_id"].as_str().unwrap(),
            old_session.to_string(),
            "must not resume the archived session"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn archive_sessions_rejects_a_foreign_or_unknown_instance(pool: PgPool) {
        let owner = Uuid::new_v4();
        let intruder = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;
        let mut router = build_router(test_state(pool.clone()));

        let (status, _) = send_request(
            &mut router,
            archive_request(instance_id, &mint_test_jwt(intruder)),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _) = send_request(
            &mut router,
            archive_request(Uuid::new_v4(), &mint_test_jwt(owner)),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// A client may archive the conversations of a relationship it has already
    /// marked dormant, so ownership is read WITHOUT the status filter that
    /// load_instance_gate applies.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn archive_sessions_works_on_a_dormant_instance(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        seed_session(&pool, user_id, instance_id).await;
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(instance_id)
            .execute(&pool)
            .await
            .unwrap();

        let mut router = build_router(test_state(pool.clone()));
        let (status, body) = send_request(
            &mut router,
            archive_request(instance_id, &mint_test_jwt(user_id)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["archived_sessions"], 1);
    }

    fn mark_read_request(session_id: Uuid, jwt: &str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/read"))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .body(Body::empty())
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn mark_read_stamps_the_session_and_history_echoes_it(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        for role in ["user", "user", "assistant"] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content) VALUES ($1, $2, 'x')",
            )
            .bind(session_id)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
        }
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        let (status, body) = send_request(&mut router, mark_read_request(session_id, &jwt)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["session_id"], session_id.to_string());
        assert_eq!(
            body["marked"], 1,
            "the assistant row — the other two the user wrote"
        );

        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        for m in messages {
            let carries = m.as_object().unwrap().contains_key("read_at");
            if m["role"] == "assistant" {
                assert!(
                    carries && m["read_at"].is_string(),
                    "stamped row carries it: {m}"
                );
            } else {
                assert!(
                    !carries,
                    "an unread row omits the key rather than sending null: {m}"
                );
            }
        }

        let (status, body) = send_request(&mut router, mark_read_request(session_id, &jwt)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["marked"], 0, "a repeat call reports no transitions");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_carries_id_and_image_flag(pool: PgPool) {
        // Discovery half of the image-request endpoint (spec
        // 2026-08-21-image-turn-discovery-design.md): every entry is
        // addressable by its row id, and image turns are flagged so a
        // rehydrating client knows which ids to feed the recovery endpoint.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let user_row: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'draw yourself', now() - interval '2 seconds') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let plain_row: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'assistant', 'sure', now() - interval '1 second') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let (image_row, _) =
            seed_image_turn(&pool, session_id, user_id, Some("dusk rooftop")).await;
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        for (m, id) in messages.iter().zip([user_row, plain_row, image_row]) {
            assert_eq!(m["id"], id.to_string(), "entries echo their row id: {m}");
        }
        assert!(
            messages[0].get("image").is_none(),
            "user row omits the key rather than sending false: {}",
            messages[0]
        );
        assert!(
            messages[1].get("image").is_none(),
            "plain assistant row omits the key: {}",
            messages[1]
        );
        assert_eq!(messages[2]["image"], true, "image turn is flagged");
    }

    /// Her reaction to the user's message reads back on the user's row,
    /// under the key the user's own reaction uses on hers (spec
    /// 2026-12-05-chat-reaction-design.md §8).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_carries_her_reaction_on_the_user_row(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let user_row: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'I got the job', now() - interval '2 seconds') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'assistant', 'no way', now() - interval '1 second')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let landed = eros_engine_store::chat::ChatRepo { pool: &pool }
            .set_character_reaction_if_live(session_id, user_row, "🎉")
            .await
            .unwrap();
        assert!(landed);
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[0]["reaction"]["emoji"], "🎉", "{}", messages[0]);
        assert!(messages[0]["reaction"]["reacted_at"].is_string());
        assert!(
            messages[1].get("reaction").is_none(),
            "her own row omits the key: {}",
            messages[1]
        );
    }

    /// A 1:1 history carries `reaction` and never `reactions`, on either
    /// history route (spec 2026-12-07-group-seven-members-and-group-chat-
    /// reaction-design.md §8).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn one_to_one_history_has_no_reactions_key(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let user_row: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'I got the job', now() - interval '2 seconds') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'assistant', 'no way', now() - interval '1 second')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(eros_engine_store::chat::ChatRepo { pool: &pool }
            .set_character_reaction_if_live(session_id, user_row, "🎉")
            .await
            .unwrap());
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        for uri in [
            format!("/comp/chat/{session_id}/history"),
            format!("/bff/v1/comp/chat/{session_id}/history"),
        ] {
            let (status, body) = send_request(
                &mut router,
                Request::builder()
                    .uri(&uri)
                    .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(body["messages"].as_array().unwrap().len(), 2, "{uri}");
            assert_eq!(body["messages"][0]["reaction"]["emoji"], "🎉", "{uri}");
            assert!(
                !body.to_string().contains("\"reactions\""),
                "{uri}: a 1:1 history has no `reactions` key: {body}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_names_the_occasion_of_a_proactive_row(pool: PgPool) {
        // The delivery contract of the life choice: a client that reads her ask
        // in history re-fetches the affinity delta, so the row has to say what
        // it is. Only the rows she wrote on her own carry it.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'hey', now() - interval '3 seconds'), \
                    ($1, 'assistant', 'hi', now() - interval '2 seconds')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        eros_engine_store::life_choices::LifeChoiceRepo { pool: &pool }
            .insert_ask(
                session_id,
                eros_engine_store::life_choices::LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &eros_engine_store::chat::ProactiveInsert {
                    id: Uuid::new_v4(),
                    content: "我想先分开一阵子".into(),
                    generation_id: None,
                    metadata: json!({"proactive": "life_choice"}),
                    llm_attempts: None,
                    gateway_errors: None,
                },
            )
            .await
            .unwrap()
            .expect("written");
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, assistant_action_type, \
                                               metadata) \
             VALUES ($1, 'assistant', '在逛街', 'proactive', '{\"proactive\":\"event\"}'), \
                    ($1, 'assistant', 'an unknown name', 'proactive', '{\"proactive\":\"later\"}')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let occasion = |content: &str| {
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["content"] == content)
                .unwrap_or_else(|| panic!("no row {content}: {body}"))
                .get("occasion")
                .cloned()
        };
        assert_eq!(occasion("我想先分开一阵子"), Some(json!("life_choice")));
        assert_eq!(occasion("在逛街"), Some(json!("event")));
        assert_eq!(occasion("hi"), None, "an ordinary reply omits the key");
        assert_eq!(occasion("hey"), None, "and so does a user row");
        assert_eq!(
            occasion("an unknown name"),
            None,
            "a name this build does not know is left out, never sent as null"
        );
    }

    /// A proactive `life_choice` row and its choice in `status`, asked
    /// `asked_ago` ago; returns (message id, choice id).
    async fn seed_ask(
        pool: &PgPool,
        session_id: Uuid,
        content: &str,
        status: Option<&str>,
        asked_ago: &str,
    ) -> (Uuid, Option<Uuid>) {
        let message_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, assistant_action_type, \
                                               metadata, sent_at) \
             VALUES ($1, 'assistant', $2, 'proactive', '{\"proactive\":\"life_choice\"}', \
                     now() - $3::interval) RETURNING id",
        )
        .bind(session_id)
        .bind(content)
        .bind(asked_ago)
        .fetch_one(pool)
        .await
        .unwrap();
        let choice_id = match status {
            Some(status) => Some(
                sqlx::query_scalar(
                    "INSERT INTO engine.life_choices \
                       (session_id, kind, status, tier_gap, asked_at, resolved_at, message_id) \
                     VALUES ($1, 'ask_for_space', $2, 3, now() - $3::interval, \
                             CASE WHEN $2 = 'pending' THEN NULL \
                                  ELSE now() - $3::interval + interval '1 minute' END, $4) \
                     RETURNING id",
                )
                .bind(session_id)
                .bind(status)
                .bind(asked_ago)
                .bind(message_id)
                .fetch_one(pool)
                .await
                .unwrap(),
            ),
            None => None,
        };
        (message_id, choice_id)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_carries_the_receipt_on_her_ask_row(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'hey', now() - interval '3 hours')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let (_, a) = seed_ask(&pool, session_id, "A", Some("accepted"), "2 hours").await;
        let (_, _) = seed_ask(&pool, session_id, "B", Some("pending"), "25 hours").await;
        let (_, _) = seed_ask(&pool, session_id, "C", None, "1 hour").await;
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let row = |content: &str| {
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["content"] == content)
                .unwrap_or_else(|| panic!("no row {content}: {body}"))
                .clone()
        };
        let a_receipt = &row("A")["life_choice"];
        assert_eq!(a_receipt["id"], json!(a.unwrap().to_string()));
        assert_eq!(a_receipt["kind"], json!("ask_for_space"));
        assert_eq!(a_receipt["status"], json!("accepted"));
        assert!(a_receipt["resolved_at"].is_string(), "{a_receipt}");
        let b_receipt = &row("B")["life_choice"];
        assert_eq!(b_receipt["status"], json!("expired"));
        assert!(b_receipt["resolved_at"].is_null(), "{b_receipt}");
        assert!(row("C").get("life_choice").is_none(), "no choice, no key");
        assert!(
            row("hey").get("life_choice").is_none(),
            "a user row has none"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_choice_whose_message_is_gone_annotates_nothing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        seed_ask(&pool, session_id, "ask", None, "1 hour").await;
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, status, tier_gap, asked_at) \
             VALUES ($1, 'ask_for_space', 'declined', 3, now())",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));
        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m.get("life_choice").is_none()));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_carries_the_reply_anchor_of_quoted_turns(pool: PgPool) {
        // The send path records the resolved anchor on the user row's
        // `metadata.reply_to_message_id`; history hands it back so a client can
        // re-render the quote. An anchor that failed to resolve leaves only
        // `reply_to_error`, which is audit-only and never surfaced.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let anchor: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'the earlier plan', now() - interval '3 seconds') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', 'wait, about that', \
                     jsonb_build_object('reply_to_message_id', $2::text), \
                     now() - interval '2 seconds'),
                    ($1, 'user', 'stale quote', \
                     '{\"reply_to_error\": \"not_found\"}'::jsonb, \
                     now() - interval '1 second')",
        )
        .bind(session_id)
        .bind(anchor)
        .execute(&pool)
        .await
        .unwrap();
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert!(
            messages[0].get("reply_to_message_id").is_none(),
            "an ordinary row omits the key: {}",
            messages[0]
        );
        assert_eq!(
            messages[1]["reply_to_message_id"],
            anchor.to_string(),
            "the quoting row echoes its anchor: {}",
            messages[1]
        );
        assert!(
            messages[2].get("reply_to_message_id").is_none(),
            "an unresolved anchor has no bubble to point at: {}",
            messages[2]
        );
        assert!(
            messages[2].get("reply_to_error").is_none(),
            "reply_to_error stays audit-only: {}",
            messages[2]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn mark_read_rejects_a_foreign_unknown_or_archived_session(pool: PgPool) {
        let owner = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let mut router = build_router(test_state(pool.clone()));

        let (status, _) = send_request(
            &mut router,
            mark_read_request(session_id, &mint_test_jwt(Uuid::new_v4())),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "not your session");

        let jwt = mint_test_jwt(owner);
        let (status, _) = send_request(&mut router, mark_read_request(Uuid::new_v4(), &jwt)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "unknown session");

        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(session_id)
            .execute(&pool)
            .await
            .unwrap();
        let (status, _) = send_request(&mut router, mark_read_request(session_id, &jwt)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "an archived session is gone");
    }

    /// Seed one assistant image-turn row plus (optionally) its compose event,
    /// returning (message_id, compose_event_id).
    async fn seed_image_turn(
        pool: &PgPool,
        session_id: Uuid,
        user_id: Uuid,
        composed_prompt: Option<&str>,
    ) -> (Uuid, Option<Uuid>) {
        let event_id = match composed_prompt {
            Some(p) => Some(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_images_events \
                         (source, user_id, session_id, status, inputs, \
                          composed_prompt, attempts) \
                     VALUES ('chat_reply_image', $1, $2, 'ok', '{}', $3, 1) \
                     RETURNING id",
                )
                .bind(user_id)
                .bind(session_id)
                .bind(p)
                .fetch_one(pool)
                .await
                .unwrap(),
            ),
            None => None,
        };
        let mut marker = serde_json::json!({
            "prompt": "on a rooftop at dusk",
            "aspect_ratio": "3:4",
            "image_ref": "previous",
        });
        if let Some(id) = event_id {
            marker["compose_event_id"] = serde_json::Value::String(id.to_string());
        }
        // Persisted action type is 'reply' even for image turns (the wire
        // FrameActionType is separate; the CHECK, last rebuilt in migration
        // 0067, allows only reply/proactive) — mirrors run_stream's own
        // AssistantInsert.
        let message_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, assistant_action_type, metadata) \
             VALUES ($1, 'assistant', '', 'reply', jsonb_build_object('image', $2::jsonb)) \
             RETURNING id",
        )
        .bind(session_id)
        .bind(serde_json::to_string(&marker).unwrap())
        .fetch_one(pool)
        .await
        .unwrap();
        (message_id, event_id)
    }

    fn image_request_request(session_id: Uuid, message_id: Uuid, jwt: &str) -> Request<Body> {
        Request::builder()
            .uri(format!(
                "/comp/chat/{session_id}/messages/{message_id}/image-request"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .body(Body::empty())
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_request_returns_the_frame_payload(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let prompt = "写实照片，面部参照，黄昏天台";
        let (message_id, _) = seed_image_turn(&pool, session_id, user_id, Some(prompt)).await;
        let mut router = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut router,
            image_request_request(session_id, message_id, &mint_test_jwt(user_id)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["message_id"], message_id.to_string());
        // Same encoding as the SSE frame: STANDARD base64 of the UTF-8 prompt.
        use base64::Engine as _;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(body["composed_prompt"].as_str().unwrap())
            .unwrap();
        assert_eq!(std::str::from_utf8(&decoded).unwrap(), prompt);
        assert_eq!(body["image_ref"], "previous");
        assert_eq!(body["aspect_ratio"], "3:4");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_request_404s_on_non_image_turns_and_missing_events(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));

        // A plain text assistant row is not an image turn.
        let text_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'assistant', 'hello') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let (status, _) = send_request(
            &mut router,
            image_request_request(session_id, text_id, &jwt),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "not an image turn");

        // An image turn whose compose event was never recorded (fail-open
        // audit write) has no retrievable prompt.
        let (orphan_id, _) = seed_image_turn(&pool, session_id, user_id, None).await;
        let (status, _) = send_request(
            &mut router,
            image_request_request(session_id, orphan_id, &jwt),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "prompt unavailable");

        // Unknown message id.
        let (status, _) = send_request(
            &mut router,
            image_request_request(session_id, Uuid::new_v4(), &jwt),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "no such message");

        // Malformed compose_event_id in the marker (corrupt metadata).
        let seed_with_marker = |marker: serde_json::Value| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_messages \
                         (session_id, role, content, assistant_action_type, metadata) \
                     VALUES ($1, 'assistant', '', 'reply', \
                             jsonb_build_object('image', $2::jsonb)) \
                     RETURNING id",
                )
                .bind(session_id)
                .bind(serde_json::to_string(&marker).unwrap())
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let malformed =
            seed_with_marker(serde_json::json!({"prompt": "p", "compose_event_id": "not-a-uuid"}))
                .await;
        let (status, _) = send_request(
            &mut router,
            image_request_request(session_id, malformed, &jwt),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "malformed event id");

        // Dangling compose_event_id (event row never landed / was purged).
        let dangling = seed_with_marker(
            serde_json::json!({"prompt": "p", "compose_event_id": Uuid::new_v4().to_string()}),
        )
        .await;
        let (status, _) = send_request(
            &mut router,
            image_request_request(session_id, dangling, &jwt),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "dangling event id");

        // Event row exists but composed_prompt is NULL (standalone-endpoint
        // exhausted shape).
        let null_event: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_images_events \
                 (source, user_id, session_id, status, inputs, attempts) \
             VALUES ('chat_reply_image', $1, $2, 'exhausted', '{}', 1) RETURNING id",
        )
        .bind(user_id)
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let null_prompt = seed_with_marker(
            serde_json::json!({"prompt": "p", "compose_event_id": null_event.to_string()}),
        )
        .await;
        let (status, _) = send_request(
            &mut router,
            image_request_request(session_id, null_prompt, &jwt),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "NULL composed_prompt");

        // A marker pointing at ANOTHER session's compose event must not leak
        // that session's prompt — the event lookup is session-scoped.
        let other_genome = seed_genome(&pool, "Vega").await;
        let other_instance = seed_instance(&pool, other_genome, user_id).await;
        let other_session = seed_session(&pool, user_id, other_instance).await;
        let foreign_event: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_images_events \
                 (source, user_id, session_id, status, inputs, composed_prompt, attempts) \
             VALUES ('chat_reply_image', $1, $2, 'ok', '{}', 'secret prompt', 1) RETURNING id",
        )
        .bind(user_id)
        .bind(other_session)
        .fetch_one(&pool)
        .await
        .unwrap();
        let cross = seed_with_marker(
            serde_json::json!({"prompt": "p", "compose_event_id": foreign_event.to_string()}),
        )
        .await;
        let (status, _) =
            send_request(&mut router, image_request_request(session_id, cross, &jwt)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "cross-session event pointer");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_request_enforces_session_ownership(pool: PgPool) {
        let owner = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let (message_id, _) = seed_image_turn(&pool, session_id, owner, Some("p")).await;
        let mut router = build_router(test_state(pool.clone()));

        let (status, _) = send_request(
            &mut router,
            image_request_request(session_id, message_id, &mint_test_jwt(Uuid::new_v4())),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "not your session");
    }

    // ─── BYOC instances on engine-owned routes ───────────────────────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn chat_start_opens_a_byoc_instance_with_a_null_name(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (byoc, _) = testutil::seed_byoc_instance_with_key(&pool, owner).await;
        let genome_id = seed_genome(&pool, "Echo").await;
        let jwt = mint_test_jwt(owner);
        let mut router = build_router(test_state(pool.clone()));
        let start = |body: serde_json::Value| {
            Request::builder()
                .method("POST")
                .uri("/comp/chat/start")
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap()
        };

        let (status, body) = send_request(&mut router, start(json!({ "instance_id": byoc }))).await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert!(body["persona_name"].is_null(), "body={body}");
        assert_eq!(body["instance_id"], byoc.to_string());
        assert!(body["is_new"].as_bool().unwrap());
        let session_id = body["session_id"].as_str().unwrap().to_string();

        let (status, resumed) =
            send_request(&mut router, start(json!({ "instance_id": byoc }))).await;
        assert_eq!(status, StatusCode::OK, "body={resumed}");
        assert_eq!(resumed["session_id"], session_id);
        assert!(!resumed["is_new"].as_bool().unwrap());

        let (status, genome) =
            send_request(&mut router, start(json!({ "genome_id": genome_id }))).await;
        assert_eq!(status, StatusCode::OK, "body={genome}");
        assert_eq!(genome["persona_name"], "Echo");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn chat_start_refuses_a_foreign_byoc_instance(pool: PgPool) {
        let (byoc, _) = testutil::seed_byoc_instance_with_key(&pool, Uuid::new_v4()).await;
        let mut router = build_router(test_state(pool.clone()));
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(Uuid::new_v4())),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({ "instance_id": byoc })).unwrap(),
            ))
            .unwrap();
        let (status, _) = send_request(&mut router, req).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn engine_owned_reads_serve_a_byoc_instance(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (instance_id, session_id) = testutil::seed_byoc_session(&pool, owner).await;
        let (message_id, _) = seed_image_turn(&pool, session_id, owner, Some("黄昏天台")).await;
        let jwt = mint_test_jwt(owner);
        let mut router = build_router(test_state(pool.clone()));
        let get = |uri: String| {
            Request::builder()
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap()
        };

        for uri in [
            format!("/comp/chat/{session_id}/history"),
            format!("/comp/instance/{instance_id}/profile"),
            format!("/v2/comp/instance/{instance_id}/insight/character"),
            format!("/comp/chat/{session_id}/messages/{message_id}/image-request"),
        ] {
            let (status, body) = send_request(&mut router, get(uri.clone())).await;
            assert_eq!(status, StatusCode::OK, "{uri}: body={body}");
        }
    }
}
