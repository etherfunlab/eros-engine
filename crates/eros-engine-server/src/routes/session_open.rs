// SPDX-License-Identifier: AGPL-3.0-only
//! POST /v2/comp/session/{session_id}/open — the client reports that the user
//! just entered a session. On the persona's birthday or a user-local holiday
//! nobody has spoken on yet, or on an occasion the client names, the persona
//! speaks first.
//!
//! Specs: docs/superpowers/specs/2026-09-26-user-locale-and-holiday-greeting-design.md §4.2,
//! docs/superpowers/specs/2026-10-03-open-occasions-design.md §3–§4,
//! docs/superpowers/specs/2026-10-10-persona-origin-and-birthday-design.md §5,
//! docs/superpowers/specs/2026-12-29-event-scriptwriter-design.md §9

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum::Json;
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::scope::MemoryScope;
use eros_engine_store::activity::{ActivityRepo, ActivityStatus};
use eros_engine_store::chat::{ChatMessage, ChatRepo};

use crate::auth::middleware::AuthUser;
use crate::birthday::Birthday;
use crate::error::{AppError, StreamPreError};
use crate::holiday::{self, UserLocale};
use crate::pipeline::activity::settle;
use crate::pipeline::event_script;
use crate::pipeline::handlers::recall_query_text;
use crate::pipeline::proactive::{
    bare_final, greet, greet_stream, replay_frames, Greeting, Occasion,
};
use crate::prompt::{meta_str, persona_clock_tz, NowContext};
use crate::routes::companion::{
    validate_llm_audit, validate_prompt_traits, LlmAuditDto, PromptTraitDto,
};
use crate::routes::companion_stream::{
    resolve_text_turn, validate_tier, AffinityScopeDto, StreamPreErrorBody,
};
use crate::routes::dto::{sse_response, wants_stream};
use crate::state::AppState;

/// Same per-user in-flight cap as every other LLM entry point.
const CONCURRENT_STREAMS_PER_USER: u32 = 3;
const MAX_OPEN_KEY_CHARS: usize = 128;

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub struct OpenSessionRequest {
    /// The user's IANA timezone. Without a valid one there is no user-local
    /// date and no holiday greeting. It is also the persona clock's fallback
    /// when the persona has no timezone of its own.
    #[serde(default)]
    pub user_timezone: Option<String>,
    /// ISO 3166-1 alpha-2 country — same rules as the chat body.
    #[serde(default)]
    pub user_country: Option<String>,
    /// ISO 3166-2 subdivision without the country prefix — same rules as the
    /// chat body.
    #[serde(default)]
    pub user_region: Option<String>,
    /// Same as the chat body: model routing and trait gating for the greeting.
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub prompt_traits: Option<Vec<PromptTraitDto>>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub memory_scope: Option<MemoryScope>,
    #[serde(default)]
    pub affinity_scope: Option<AffinityScopeDto>,
    #[serde(default)]
    pub audit: Option<LlmAuditDto>,
    /// Ask the persona to speak first for this reason. Absent: the engine
    /// decides, and speaks first only on the persona's birthday or a
    /// user-local holiday.
    #[serde(default)]
    pub occasion: Option<OpenOccasion>,
    /// The caller's idempotency key for `occasion`, scoped to the session:
    /// the same key returns the same message. Required with `occasion`;
    /// 1–128 chars of `[A-Za-z0-9_.:-]`.
    #[serde(default)]
    pub open_key: Option<String>,
    /// Answer as a server-sent event stream instead of JSON; an
    /// `Accept: text/event-stream` header asks for the same.
    #[serde(default)]
    pub stream: bool,
}

/// A caller-named reason for the persona to speak first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OpenOccasion {
    /// The session has no messages yet.
    FirstMeet,
    /// The user has spoken in this session before; the engine tells the
    /// persona how many days ago.
    Returning,
    /// No particular reason.
    JustOpened,
    /// The user has spoken in this session before; the persona asks after
    /// what they last talked about.
    CheckIn,
    /// The persona goes on with the event she is in: she speaks the next
    /// unspoken beat of its script. The interlude's script comes before the
    /// background's; with no beat left in either, she does not speak.
    EventBeat,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct OpenSessionResponse {
    /// The persona's first message, or `null` when it does not speak first.
    pub greeting: Option<GreetingDto>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct GreetingDto {
    pub message_id: Uuid,
    pub content: String,
    pub sent_at: DateTime<Utc>,
    pub occasion: GreetingOccasion,
}

/// Why the persona spoke first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GreetingOccasion {
    Holiday,
    Birthday,
    FirstMeet,
    Returning,
    JustOpened,
    CheckIn,
    EventBeat,
    /// A life event the persona tells about (`POST …/events`).
    Event,
    /// What she says about a life choice, of any kind (`confess`,
    /// `partner_up`, `propose`, `break_up`, `sleep_together`,
    /// `fall_asleep_together`, `travel_together`, `bathe_together`,
    /// `body_wash_together`, `hot_tub_together`, `eat_together`,
    /// `formal_dinner`, `bail_out`, and the retired `ask_for_space` on older
    /// rows): her ask, and her reply after the answer
    /// (`POST …/life-choices/{id}`).
    LifeChoice,
    /// A cold war just started: she says she does not want to talk nicely
    /// now. No choice goes with it.
    ColdWar,
}

impl GreetingOccasion {
    /// The occasion a row's `metadata.proactive` names; `None` for a name
    /// this build does not know.
    pub fn from_name(name: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
    }
}

impl From<ChatMessage> for GreetingDto {
    fn from(m: ChatMessage) -> Self {
        // Every proactive row records `metadata.proactive`; holiday greetings
        // were the only kind before caller-named occasions.
        let occasion = m
            .metadata
            .as_ref()
            .and_then(|v| v.get("proactive"))
            .and_then(|v| GreetingOccasion::deserialize(v).ok())
            .unwrap_or(GreetingOccasion::Holiday);
        Self {
            message_id: m.id,
            content: m.content,
            sent_at: m.sent_at,
            occasion,
        }
    }
}

/// Tell the engine the user just entered this session.
///
/// Without `occasion` the engine decides: on the persona's birthday (persona
/// clock), or else a holiday in the user's timezone, when nobody has spoken
/// in the session since that local midnight, the persona speaks first. With
/// `occasion` the caller decides, and the persona speaks first when the
/// occasion is true of the session. Either way one assistant message is
/// generated, persisted (unread, like any reply) and returned; otherwise
/// `greeting` is `null`. Idempotent per session and local date for a
/// birthday or holiday, per session and `open_key` for an occasion. While a
/// date of the persona is under way she speaks first in none of its
/// sessions; a date whose clock ran out is settled first, and while another
/// request settles it `greeting` is `null`. A date's own session is `409
/// wrong_channel`.
#[utoipa::path(
    post,
    path = "/v2/comp/session/{session_id}/open",
    tag = "companion",
    params(("session_id" = Uuid, Path, description = "Chat session id")),
    request_body = OpenSessionRequest,
    responses(
        (status = 200, description = "The greeting. With `stream: true` in the body or \
            `Accept: text/event-stream`, a server-sent event stream of the chat stream's frames \
            instead: `meta` → `delta`… → `done` → `final`, or `final` alone when she does not \
            speak first; `done` also carries `sent_at` and `occasion`.",
            content(
                (OpenSessionResponse = "application/json"),
                (String = "text/event-stream")
            )),
        (status = 400, body = StreamPreErrorBody),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, body = StreamPreErrorBody),
        (status = 404, body = StreamPreErrorBody),
        (status = 409, body = StreamPreErrorBody),
        (status = 422, description = "unknown `occasion` or another malformed body field"),
        (status = 429, description = "per-user in-flight cap reached"),
        (status = "5XX", description = "companion chain exhausted; the provider's own status \
            passes through, same body as the image endpoints. Nothing is persisted.")
    ),
    security(("bearer" = []))
)]
async fn open_session(
    State(state): State<AppState>,
    Path(session_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    headers: HeaderMap,
    Json(req): Json<OpenSessionRequest>,
) -> Result<Response, AppError> {
    let now = Utc::now();
    if !wants_stream(&headers, req.stream) {
        return Ok(Json(open_at(&state, session_id, user_id, req, now).await?).into_response());
    }
    let tier = req.tier.clone();
    Ok(
        match plan_open(&state, session_id, user_id, req, now).await? {
            OpenPlan::Answer(Some(row)) => {
                sse_response(futures_util::stream::iter(replay_frames(&row, None)))
            }
            OpenPlan::Answer(None) => sse_response(futures_util::stream::iter([bare_final(tier)])),
            OpenPlan::Speak { guard, greeting } => sse_response(async_stream::stream! {
                // Held while she speaks; a dropped connection drops it with the stream.
                let _guard = guard;
                for await frame in greet_stream(state, greeting, None) {
                    yield frame;
                }
            }),
        },
    )
}

fn invalid_payload(message: String) -> AppError {
    AppError::StreamPre(StreamPreError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_payload",
        message,
        user_message: "请求无效".into(),
        original_user_message_id: None,
    })
}

/// `occasion` and `open_key` come together or not at all.
fn validate_opener(
    occasion: Option<OpenOccasion>,
    open_key: Option<String>,
) -> Result<Option<(OpenOccasion, String)>, AppError> {
    match (occasion, open_key) {
        (None, None) => Ok(None),
        (Some(_), None) => Err(invalid_payload("occasion requires open_key".into())),
        (None, Some(_)) => Err(invalid_payload("open_key requires occasion".into())),
        (Some(occasion), Some(key)) => {
            let well_formed = (1..=MAX_OPEN_KEY_CHARS).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'));
            if !well_formed {
                return Err(invalid_payload(format!(
                    "open_key must be 1..={MAX_OPEN_KEY_CHARS} chars of [A-Za-z0-9_.:-]"
                )));
            }
            Ok(Some((occasion, key)))
        }
    }
}

/// The request, decided: everything the route does before generating.
// Built once per request and consumed at once: not worth a box.
#[allow(clippy::large_enum_variant)]
enum OpenPlan {
    /// Answer without generating: an existing message, or none.
    Answer(Option<ChatMessage>),
    /// Generate. The guard is the user's in-flight slot.
    Speak {
        guard: crate::state::StreamSlotGuard,
        greeting: Greeting,
    },
}

/// What the route does once it has decided whether the persona speaks.
enum Next {
    /// Answer without generating: an existing message, or `null`.
    Answer(Option<ChatMessage>),
    /// Generate for this occasion; `since` is the cutoff the insert re-checks.
    Speak {
        occasion: Occasion,
        recall_query: String,
        since: DateTime<Utc>,
    },
    /// Speak the next beat of the event she is in, if one is left; `since` as
    /// in `Speak`.
    Beat {
        open_key: String,
        since: DateTime<Utc>,
    },
}

fn answer(row: Option<ChatMessage>) -> Next {
    Next::Answer(row)
}

/// The JSON handler with its clock injected, so tests can pin a holiday.
pub(crate) async fn open_at(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    req: OpenSessionRequest,
    now: DateTime<Utc>,
) -> Result<OpenSessionResponse, AppError> {
    let greeting = match plan_open(state, session_id, user_id, req, now).await? {
        OpenPlan::Answer(row) => row,
        OpenPlan::Speak { guard, greeting } => {
            let _guard = guard;
            greet(state, greeting).await?
        }
    };
    Ok(OpenSessionResponse {
        greeting: greeting.map(Into::into),
    })
}

/// Validate the request and decide whether she speaks.
async fn plan_open(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    req: OpenSessionRequest,
    now: DateTime<Utc>,
) -> Result<OpenPlan, AppError> {
    validate_tier(req.tier.as_deref())?;
    let prompt_traits = validate_prompt_traits(req.prompt_traits.as_deref().unwrap_or(&[]))
        .map_err(|e| invalid_payload(e.to_string()))?;
    let audit =
        validate_llm_audit(req.audit.clone()).map_err(|e| invalid_payload(e.to_string()))?;
    let opener = validate_opener(req.occasion, req.open_key.clone())?;
    let (_session, persona, instance_id) =
        resolve_text_turn(state, session_id, user_id, "session open").await?;

    // A date of hers not yet settled (spec 2026-11-12-activity-sub-session-
    // design.md §5.3, §8). One whose clock ran out is settled before anything
    // else, so its memory is written before she speaks; while another request
    // settles it she speaks first in none of the instance's sessions, nor
    // while it runs (checked once the occasion is decided).
    let on_a_date = match (ActivityRepo { pool: &state.pool })
        .unsettled_for_instance(instance_id)
        .await?
    {
        Some(a) => match a.status_at(now) {
            ActivityStatus::Ongoing => true,
            ActivityStatus::Ended => match settle(state, a.id, now).await {
                Ok(_) => false,
                Err(AppError::StreamPre(e)) if e.code == "activity_settling" => {
                    return Ok(OpenPlan::Answer(None));
                }
                Err(e) => return Err(e),
            },
            ActivityStatus::Settled => false,
        },
        None => false,
    };

    let locale = UserLocale::resolve(
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );
    let chat_repo = ChatRepo { pool: &state.pool };
    let next = match opener {
        None => engine_occasion(&chat_repo, session_id, &persona, locale, now).await?,
        Some((occasion, open_key)) => {
            caller_occasion(&chat_repo, session_id, occasion, open_key, now).await?
        }
    };
    if let Next::Answer(row) = next {
        return Ok(OpenPlan::Answer(row));
    }

    // She is offline (spec 2026-10-16-life-events-offline-and-scares-design.md
    // §4.2): no greeting.
    let current = eros_engine_store::events::EventRepo { pool: &state.pool }
        .current(instance_id, None, now, None)
        .await?;
    let away = current
        .foreground
        .as_ref()
        .is_some_and(|e| e.kind.is_offline(&crate::prompt::persona_traits(&persona)));
    if away {
        return Ok(OpenPlan::Answer(None));
    }
    // She is with the user on a date: no greeting in any session of the
    // instance.
    if on_a_date {
        return Ok(OpenPlan::Answer(None));
    }

    let (occasion, recall_query, since) = match next {
        Next::Answer(_) => unreachable!("answered above"),
        Next::Speak {
            occasion,
            recall_query,
            since,
        } => (occasion, recall_query, since),
        // Spec 2026-12-29-event-scriptwriter-design.md §9.
        Next::Beat { open_key, since } => {
            let scripts = event_script::under_way(state, &current, now).await?;
            let Some((event_id, beat, text)) = event_script::next_beat(&current, &scripts) else {
                // The key is re-read as in `caller_occasion`: a same-key call
                // can have spoken the last beat since the lookup there.
                return Ok(OpenPlan::Answer(
                    chat_repo.open_message(session_id, &open_key).await?,
                ));
            };
            let last_user = chat_repo.latest_user_message(session_id).await?;
            (
                Occasion::EventBeat {
                    open_key,
                    event_id,
                    beat,
                    text,
                },
                last_user
                    .as_ref()
                    .map(recall_query_text)
                    .unwrap_or_default(),
                since,
            )
        }
    };

    let guard = state
        .stream_slots
        .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
        .ok_or_else(|| AppError::TooManyRequests("per-user in-flight cap reached".into()))?;
    let mut metadata = serde_json::Map::new();
    holiday::record_raw(
        &mut metadata,
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );
    let now_ctx = NowContext::for_user(&locale, now);
    Ok(OpenPlan::Speak {
        guard,
        greeting: Greeting {
            session_id,
            user_id,
            instance_id,
            persona,
            now: now_ctx,
            occasion,
            recall_query,
            since,
            tier: req.tier,
            prompt_traits,
            memory_scope: req.memory_scope.unwrap_or_default(),
            affinity_scope: req
                .affinity_scope
                .as_ref()
                .map(AffinityScopeDto::resolve)
                .unwrap_or_default(),
            audit,
            metadata,
            message_id: None,
            image: None,
            placed: None,
        },
    })
}

/// The engine's own call: speak first on the persona's birthday (persona
/// clock), else on a user-local holiday, when nobody has spoken since that
/// local midnight. A caller-named opener since then counts as having spoken.
async fn engine_occasion(
    chat_repo: &ChatRepo<'_>,
    session_id: Uuid,
    persona: &CompanionPersona,
    locale: UserLocale,
    now: DateTime<Utc>,
) -> Result<Next, AppError> {
    let persona_tz = persona_clock_tz(meta_str(persona, "timezone"), locale.timezone);
    let persona_date = now.with_timezone(&persona_tz).date_naive();
    if meta_str(persona, "birthday")
        .and_then(Birthday::parse)
        .is_some_and(|b| b.falls_on(persona_date))
    {
        return dated_occasion(
            chat_repo,
            session_id,
            persona_tz,
            persona_date,
            Occasion::Birthday {
                local_date: persona_date,
            },
            "生日".into(),
        )
        .await;
    }

    let (Some(tz), Some(local_date)) = (locale.timezone, locale.local_date(now)) else {
        return Ok(answer(None));
    };
    let holidays = holiday::holidays_on(local_date, locale.country, locale.region);
    if holidays.is_empty() {
        return Ok(answer(None));
    }
    let recall_query = holidays.join("、");
    dated_occasion(
        chat_repo,
        session_id,
        tz,
        local_date,
        Occasion::Holiday {
            local_date,
            holidays,
        },
        recall_query,
    )
    .await
}

/// A dated engine greeting: the row already written for `local_date`, `null`
/// when anyone spoke since that local midnight, else speak.
async fn dated_occasion(
    chat_repo: &ChatRepo<'_>,
    session_id: Uuid,
    tz: Tz,
    local_date: NaiveDate,
    occasion: Occasion,
    recall_query: String,
) -> Result<Next, AppError> {
    let since = holiday::local_midnight_utc(tz, local_date);
    let date = local_date.to_string();
    if let Some(row) = chat_repo.proactive_greeting_on(session_id, &date).await? {
        return Ok(answer(Some(row)));
    }
    if chat_repo.has_message_since(session_id, since).await? {
        // A concurrent caller's greeting can land between the lookup above
        // and this check (its own insert counts as "a message since" too):
        // re-check for that winner's row rather than reporting a bare null.
        return Ok(answer(
            chat_repo.proactive_greeting_on(session_id, &date).await?,
        ));
    }
    Ok(Next::Speak {
        occasion,
        recall_query,
        since,
    })
}

/// The caller's call: the key's existing message, `null` when the occasion
/// is not true of this session, or the occasion to speak for. Which beat an
/// `event_beat` speaks is the planner's to find, once she is known to be
/// there. The insert's cutoff is the request's start, so a user who speaks
/// meanwhile wins.
async fn caller_occasion(
    chat_repo: &ChatRepo<'_>,
    session_id: Uuid,
    occasion: OpenOccasion,
    open_key: String,
    now: DateTime<Utc>,
) -> Result<Next, AppError> {
    if let Some(row) = chat_repo.open_message(session_id, &open_key).await? {
        return Ok(answer(Some(row)));
    }
    if occasion == OpenOccasion::EventBeat {
        return Ok(Next::Beat {
            open_key,
            since: now,
        });
    }
    // When a precondition fails, re-read the key: a same-key call can commit
    // between the lookup above and the precondition read (its own row makes
    // the session non-empty), and its row is this call's answer too.
    let last_user = chat_repo.latest_user_message(session_id).await?;
    let occasion = match occasion {
        OpenOccasion::FirstMeet => {
            if !chat_repo.history(session_id, 1, 0).await?.is_empty() {
                return Ok(answer(chat_repo.open_message(session_id, &open_key).await?));
            }
            Occasion::FirstMeet { open_key }
        }
        OpenOccasion::Returning => {
            let Some(last) = &last_user else {
                return Ok(answer(chat_repo.open_message(session_id, &open_key).await?));
            };
            Occasion::Returning {
                open_key,
                gap_days: (now - last.sent_at).num_days().max(0),
            }
        }
        OpenOccasion::JustOpened => Occasion::JustOpened { open_key },
        OpenOccasion::CheckIn => {
            if last_user.is_none() {
                return Ok(answer(chat_repo.open_message(session_id, &open_key).await?));
            }
            Occasion::CheckIn { open_key }
        }
        OpenOccasion::EventBeat => unreachable!("returned above"),
    };
    Ok(Next::Speak {
        occasion,
        recall_query: last_user
            .as_ref()
            .map(recall_query_text)
            .unwrap_or_default(),
        since: now,
    })
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(open_session))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use chrono::TimeZone;
    use serde_json::json;
    use sqlx::PgPool;
    use std::sync::Arc;
    use wiremock::matchers::{body_partial_json, body_string_contains, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, frame_types, mint_test_jwt, seed_byoc_session, seed_genome, seed_instance,
        seed_session, send_request, send_sse, session_footprint, upstream_sse,
    };

    /// 2026-09-25 04:00 in Taipei: 中秋节, and TW's Mid-Autumn Festival.
    fn mid_autumn_morning() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, 24, 20, 0, 0).unwrap()
    }

    /// Taipei's local midnight on that day.
    fn taipei_midnight() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, 24, 16, 0, 0).unwrap()
    }

    fn taipei() -> OpenSessionRequest {
        OpenSessionRequest {
            user_timezone: Some("Asia/Taipei".into()),
            user_country: Some("TW".into()),
            ..Default::default()
        }
    }

    fn with_companion(mut state: AppState, mock_uri: &str) -> AppState {
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\n",
            )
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

    /// Companion mock keyed on the seeded genome's system prompt.
    async fn mount_companion(mock: &MockServer, reply: &str) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-greet",
                "model": "served/companion",
                "choices": [{"message": {"content": reply}}],
            })))
            .mount(mock)
            .await;
    }

    async fn companion_calls(mock: &MockServer) -> Vec<serde_json::Value> {
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    /// A session whose two history rows were both sent at `at`.
    async fn session_with_history(pool: &PgPool, user_id: Uuid, at: DateTime<Utc>) -> Uuid {
        let genome_id = seed_genome(pool, "Aria").await;
        let instance_id = seed_instance(pool, genome_id, user_id).await;
        let session_id = seed_session(pool, user_id, instance_id).await;
        for (role, content) in [("user", "晚安"), ("assistant", "晚安，明天见")] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(session_id)
            .bind(role)
            .bind(content)
            .bind(at)
            .execute(pool)
            .await
            .unwrap();
        }
        session_id
    }

    async fn proactive_rows(pool: &PgPool, session_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND assistant_action_type = 'proactive'",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn greets_on_a_holiday_nobody_has_spoken_on(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "中秋快乐呀，今天有吃月饼吗").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let out = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap();
        let g = out.greeting.expect("a greeting");
        assert_eq!(g.content, "中秋快乐呀，今天有吃月饼吗");
        assert_eq!(g.occasion, GreetingOccasion::Holiday);

        let (action, umid, read_at, meta): (
            Option<String>,
            Option<Uuid>,
            Option<DateTime<Utc>>,
            serde_json::Value,
        ) = sqlx::query_as(
            "SELECT assistant_action_type, user_message_id, read_at, metadata \
             FROM engine.chat_messages WHERE id = $1",
        )
        .bind(g.message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(action.as_deref(), Some("proactive"));
        assert_eq!(umid, None);
        assert_eq!(read_at, None, "unread like any reply");
        assert_eq!(meta["proactive"], json!("holiday"));
        assert_eq!(meta["local_date"], json!("2026-09-25"));
        assert_eq!(meta["holidays"], json!(["中秋节", "Mid-Autumn Festival"]));
        assert_eq!(meta["user_timezone"], json!("Asia/Taipei"));
        assert_eq!(meta["user_country"], json!("TW"));
        assert_eq!(meta["prompt_traits"], json!([]));

        // The holiday is a fact in [now]; the engine's cue closes the request
        // as a user turn.
        let calls = companion_calls(&mock).await;
        assert_eq!(calls.len(), 1);
        let messages = calls[0]["messages"].as_array().unwrap();
        let system = messages[0]["content"].as_str().unwrap();
        assert!(
            system.contains("对方那边今天是中秋节、Mid-Autumn Festival"),
            "{system}"
        );
        let last = messages.last().unwrap();
        assert_eq!(last["role"], json!("user"));
        assert_eq!(last["content"], json!(crate::pipeline::proactive::OPEN_CUE));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_timezone_or_no_holiday_means_no_greeting_and_no_call(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "不该被调用").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let no_tz = OpenSessionRequest {
            user_country: Some("TW".into()),
            ..Default::default()
        };
        let out = open_at(&state, session_id, user_id, no_tz, mid_autumn_morning())
            .await
            .unwrap();
        assert!(out.greeting.is_none());

        // 2026-09-22 in Taipei: no lunar festival, no TW holiday, no fixed date.
        // Fresh session with history well before this day's Taipei midnight, so
        // only the holiday gate (not `has_message_since`) can produce the null.
        let plain_day = Utc.with_ymd_and_hms(2026, 9, 21, 20, 0, 0).unwrap();
        let plain_day_session =
            session_with_history(&pool, user_id, plain_day - chrono::Duration::days(2)).await;
        let out = open_at(&state, plain_day_session, user_id, taipei(), plain_day)
            .await
            .unwrap();
        assert!(out.greeting.is_none());
        assert!(companion_calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_message_since_local_midnight_means_no_greeting(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            taipei_midnight() + chrono::Duration::hours(1),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "不该被调用").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let out = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap();
        assert!(out.greeting.is_none());
        assert!(companion_calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_message_just_before_local_midnight_does_not_block(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            taipei_midnight() - chrono::Duration::minutes(1),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "中秋快乐").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let out = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap();
        assert!(out.greeting.is_some());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_second_open_returns_the_same_greeting_without_calling_again(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "中秋快乐").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let first = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap()
            .greeting
            .unwrap();
        let later = mid_autumn_morning() + chrono::Duration::hours(3);
        let second = open_at(&state, session_id, user_id, taipei(), later)
            .await
            .unwrap()
            .greeting
            .unwrap();
        assert_eq!(first.message_id, second.message_id);
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    /// A greeting written for a different user-local date must not block
    /// today's — e.g. the user's timezone
    /// changed between opens. 2027-02-05 12:30 UTC is 2027-02-06 (春节) in
    /// Kiritimati (UTC+14) and 2027-02-05 (除夕) in Shanghai (UTC+8).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_greeting_for_a_different_local_date_does_not_block_todays(pool: PgPool) {
        let user_id = Uuid::new_v4();
        // History well before either timezone's relevant local midnight
        // (Shanghai's, the earlier of the two: 2027-02-04 16:00 UTC).
        let session_id = session_with_history(
            &pool,
            user_id,
            Utc.with_ymd_and_hms(2027, 2, 2, 0, 0, 0).unwrap(),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "过年好").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let at = Utc.with_ymd_and_hms(2027, 2, 5, 12, 30, 0).unwrap();
        let kiritimati = OpenSessionRequest {
            user_timezone: Some("Pacific/Kiritimati".into()),
            user_country: Some("CN".into()),
            ..Default::default()
        };
        let first = open_at(&state, session_id, user_id, kiritimati, at)
            .await
            .unwrap()
            .greeting
            .expect("Kiritimati's holiday greeting");

        let shanghai = OpenSessionRequest {
            user_timezone: Some("Asia/Shanghai".into()),
            user_country: Some("CN".into()),
            ..Default::default()
        };
        let second = open_at(&state, session_id, user_id, shanghai, at)
            .await
            .unwrap()
            .greeting
            .expect("Shanghai's own greeting must not be blocked by Kiritimati's");

        assert_ne!(first.message_id, second.message_id);
        assert_eq!(companion_calls(&mock).await.len(), 2);
        let mut local_dates: Vec<String> = sqlx::query_scalar(
            "SELECT metadata->>'local_date' FROM engine.chat_messages \
             WHERE session_id = $1 AND assistant_action_type = 'proactive'",
        )
        .bind(session_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        local_dates.sort();
        assert_eq!(local_dates, vec!["2027-02-05", "2027-02-06"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn concurrent_opens_write_one_greeting(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "中秋快乐").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let (a, b) = tokio::join!(
            open_at(&state, session_id, user_id, taipei(), mid_autumn_morning()),
            open_at(&state, session_id, user_id, taipei(), mid_autumn_morning()),
        );
        let (a, b) = (a.unwrap().greeting.unwrap(), b.unwrap().greeting.unwrap());
        assert_eq!(a.message_id, b.message_id);
        assert_eq!(proactive_rows(&pool, session_id).await, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_reply_writes_nothing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "   ").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let out = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap();
        assert!(out.greeting.is_none());
        assert_eq!(proactive_rows(&pool, session_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_call_surfaces_upstream_and_writes_nothing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let err = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Upstream(_)), "{err:?}");
        assert_eq!(proactive_rows(&pool, session_id).await, 0);
    }

    /// `with_companion` chained `companion` → `backup`, plus one neutral
    /// `output_regex` rule on `rule_model` that deletes `[note: …]`.
    fn with_note_rule(state: AppState, mock_uri: &str, rule_model: &str) -> AppState {
        let mut state = with_companion(state, mock_uri);
        let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            r#"
            [tasks.chat_companion]
            model = "companion"
            fallback = ["backup"]

            [[tasks.chat_companion.output_regex]]
            models = ["{rule_model}"]
            pattern = '\s*\[note:[^\]]*\]'
            "#
        ))
        .unwrap();
        state.output_regex = Arc::new(cfg.compile_output_regex().expect("rule compiles"));
        state.model_config = Arc::new(cfg);
        state
    }

    async fn greeting_row_content(pool: &PgPool, session_id: Uuid) -> String {
        sqlx::query_scalar(
            "SELECT content FROM engine.chat_messages \
             WHERE session_id = $1 AND assistant_action_type = 'proactive'",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_greeting_goes_through_output_regex(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        // The mock reports "served/companion"; the rule is keyed on the chain
        // hop's config id, as on the stream path.
        mount_companion(&mock, "中秋快乐呀 [note: a marker]").await;
        let state = with_note_rule(test_state(pool.clone()), &mock.uri(), "companion");

        let out = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap();
        assert_eq!(out.greeting.expect("a greeting").content, "中秋快乐呀");
        assert_eq!(greeting_row_content(&pool, session_id).await, "中秋快乐呀");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_greeting_that_strips_to_empty_writes_nothing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "[note: nothing else]").await;
        let state = with_note_rule(test_state(pool.clone()), &mock.uri(), "companion");

        let out = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap();
        assert!(out.greeting.is_none());
        assert_eq!(proactive_rows(&pool, session_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_fallback_greeting_takes_the_fallbacks_rules(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": "companion"})))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": "backup"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-backup",
                "model": "served/backup",
                "choices": [{"message": {"content": "中秋快乐 [note: a marker]"}}],
            })))
            .mount(&mock)
            .await;
        let state = with_note_rule(test_state(pool.clone()), &mock.uri(), "backup");

        let out = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap();
        assert_eq!(out.greeting.expect("a greeting").content, "中秋快乐");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_greeting_after_a_garbled_hop_takes_the_serving_hops_rules(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        // A garbled completion advances the chain without recording a failure,
        // and the backup reports the primary's id: only the hop `execute`
        // served says whose rules apply.
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": "companion"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{"message": {"content": "Hi\u{0120}there\u{010A}bye"}}],
            })))
            .mount(&mock)
            .await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": "backup"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-backup",
                "model": "companion",
                "choices": [{"message": {"content": "中秋快乐 [note: a marker]"}}],
            })))
            .mount(&mock)
            .await;
        let state = with_note_rule(test_state(pool.clone()), &mock.uri(), "backup");

        let out = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap();
        assert_eq!(out.greeting.expect("a greeting").content, "中秋快乐");
    }

    fn opener(occasion: OpenOccasion, key: &str) -> OpenSessionRequest {
        OpenSessionRequest {
            occasion: Some(occasion),
            open_key: Some(key.into()),
            ..Default::default()
        }
    }

    async fn empty_session(pool: &PgPool, user_id: Uuid) -> Uuid {
        let genome_id = seed_genome(pool, "Aria").await;
        let instance_id = seed_instance(pool, genome_id, user_id).await;
        seed_session(pool, user_id, instance_id).await
    }

    fn last_message(call: &serde_json::Value) -> &serde_json::Value {
        call["messages"].as_array().unwrap().last().unwrap()
    }

    async fn row_metadata(pool: &PgPool, id: Uuid) -> serde_json::Value {
        sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn first_meet_opens_an_empty_session(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = empty_session(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "你好呀，第一次见").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let g = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::FirstMeet, "visit-1"),
            Utc::now(),
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        assert_eq!(g.content, "你好呀，第一次见");
        assert_eq!(g.occasion, GreetingOccasion::FirstMeet);

        let (action, umid, read_at, meta): (
            Option<String>,
            Option<Uuid>,
            Option<DateTime<Utc>>,
            serde_json::Value,
        ) = sqlx::query_as(
            "SELECT assistant_action_type, user_message_id, read_at, metadata \
             FROM engine.chat_messages WHERE id = $1",
        )
        .bind(g.message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(action.as_deref(), Some("proactive"));
        assert_eq!(umid, None);
        assert_eq!(read_at, None, "unread like any reply");
        assert_eq!(meta["proactive"], json!("first_meet"));
        assert_eq!(meta["open_key"], json!("visit-1"));
        assert_eq!(meta["prompt_traits"], json!([]));
        assert!(meta.get("memory_scope").is_some());
        assert!(meta.get("affinity_scope").is_some());
        assert!(
            meta.get("local_date").is_none(),
            "never meets the holiday index"
        );
        assert!(meta.get("gap_days").is_none());

        let calls = companion_calls(&mock).await;
        assert_eq!(calls.len(), 1);
        assert_eq!(
            last_message(&calls[0])["content"],
            json!("（你们还没聊过。对方刚打开和你的聊天，还没说话。）")
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn returning_states_the_gap_in_days(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::hours(80)).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "好久不见").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let g = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::Returning, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        assert_eq!(g.occasion, GreetingOccasion::Returning);
        let meta = row_metadata(&pool, g.message_id).await;
        assert_eq!(meta["proactive"], json!("returning"));
        assert_eq!(meta["gap_days"], json!(3));
        let calls = companion_calls(&mock).await;
        assert_eq!(
            last_message(&calls[0])["content"],
            json!("（对方隔了 3 天又打开和你的聊天，还没说话。）")
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_opener_during_a_trip_knows_of_it(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        let instance_id: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        eros_engine_store::events::EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "trip",
                    kind: eros_engine_core::events::EventKind::ShortTrip,
                    started_at: now - chrono::Duration::hours(1),
                    ends_at: now + chrono::Duration::hours(47),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "我在外面玩呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        let calls = companion_calls(&mock).await;
        assert!(
            calls[0]
                .to_string()
                .contains("- 正在经历：短途旅游（约 47 小时后结束）"),
            "{}",
            calls[0]
        );
    }

    /// Spec 2026-12-29-event-scriptwriter-design.md §8.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_opener_during_a_scripted_trip_reads_its_script(pool: PgPool) {
        use crate::routes::companion::testutil::{scriptwriter_on, seed_scripted_event};
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let hours = chrono::Duration::hours;
        let session_id = session_with_history(&pool, user_id, now - hours(48)).await;
        seed_scripted_event(
            &pool,
            session_id,
            "short_trip",
            (now - hours(5), now + hours(43)),
            "一个人去海边小镇",
            &["民宿临时换了房间", "赶上渔港开市"],
            &[now - hours(4)],
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "我在外面玩呢").await;
        let mut state = with_companion(test_state(pool.clone()), &mock.uri());
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_companion]\nmodel = \"companion\"\n{}",
                scriptwriter_on("short_trip")
            ))
            .unwrap(),
        );
        open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        let calls = companion_calls(&mock).await;
        let system = calls[0]["messages"][0]["content"].as_str().unwrap();
        assert!(
            system.contains(
                "- 正在经历：短途旅游（约 43 小时后结束）\n\
                 - 「短途旅游」的经过：一个人去海边小镇。已经发生的：民宿临时换了房间。\n"
            ),
            "{system}"
        );
        assert!(!system.contains("赶上渔港开市"), "{system}");
    }

    // ── The next beat of a script (spec
    // 2026-12-29-event-scriptwriter-design.md §9) ──

    /// `with_companion` with scripts read, one group listing `temp_work`.
    fn with_scripts(state: AppState, mock_uri: &str) -> AppState {
        let mut state = with_companion(state, mock_uri);
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_companion]\nmodel = \"companion\"\n{}",
                crate::routes::companion::testutil::scriptwriter_on("temp_work")
            ))
            .unwrap(),
        );
        state
    }

    /// `session_id`'s persona called in to work from `from` to `to`, under a
    /// script of three beats, none spoken.
    async fn seed_scripted_work(
        pool: &PgPool,
        session_id: Uuid,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) {
        crate::routes::companion::testutil::seed_scripted_event(
            pool,
            session_id,
            "temp_work",
            (from, to),
            "被叫回公司改标书",
            &["发现数据源是错的", "上司加了新要求", "终于交了"],
            &[],
        )
        .await;
    }

    /// A session last spoken in two days ago, whose persona was called in to
    /// work an hour ago for three hours, under that script.
    async fn session_at_scripted_work(pool: &PgPool, user_id: Uuid) -> Uuid {
        let now = Utc::now();
        let hours = chrono::Duration::hours;
        let session_id = session_with_history(pool, user_id, now - hours(48)).await;
        seed_scripted_work(pool, session_id, now - hours(1), now + hours(2)).await;
        session_id
    }

    /// Every spoken beat, in order: its event's kind, its index, its message.
    async fn beat_rows(pool: &PgPool) -> Vec<(String, i16, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT e.kind, b.beat, b.message_id FROM engine.persona_event_beats b \
               JOIN engine.persona_events e ON e.id = b.event_id ORDER BY b.beat",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_beat_speaks_the_next_beat(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_at_scripted_work(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "数据源居然是错的").await;
        let mut app = build_router(with_scripts(test_state(pool.clone()), &mock.uri()));

        let (status, body) = send_request(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "event_beat", "open_key": "b1"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["greeting"]["occasion"], json!("event_beat"));
        assert_eq!(body["greeting"]["content"], json!("数据源居然是错的"));
        let id: Uuid = serde_json::from_value(body["greeting"]["message_id"].clone()).unwrap();

        let calls = companion_calls(&mock).await;
        assert_eq!(calls.len(), 1);
        let last = last_message(&calls[0]);
        assert_eq!(last["role"], json!("user"));
        assert_eq!(last["content"], json!("（发现数据源是错的）"));
        let system = calls[0]["messages"][0]["content"].as_str().unwrap();
        assert!(
            system.contains("- 「临时接到工作」的经过：被叫回公司改标书。\n"),
            "{system}"
        );
        for beat in ["发现数据源是错的", "上司加了新要求", "终于交了"] {
            assert!(!system.contains(beat), "{beat}: {system}");
        }

        let meta = row_metadata(&pool, id).await;
        assert_eq!(meta["proactive"], json!("event_beat"));
        assert_eq!(meta["open_key"], json!("b1"));
        assert!(meta.get("image").is_none());
        assert_eq!(beat_rows(&pool).await, [("temp_work".into(), 0, Some(id))]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn beats_are_spoken_in_order_and_run_out(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_at_scripted_work(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "嗯").await;
        let state = with_scripts(test_state(pool.clone()), &mock.uri());

        let mut spoken = Vec::new();
        for key in ["b1", "b2", "b3", "b4"] {
            let out = open_at(
                &state,
                session_id,
                user_id,
                opener(OpenOccasion::EventBeat, key),
                Utc::now(),
            )
            .await
            .unwrap();
            spoken.push(out.greeting.map(|g| g.message_id));
        }
        assert!(spoken[..3].iter().all(Option::is_some), "{spoken:?}");
        assert_eq!(spoken[3], None);
        assert_eq!(
            beat_rows(&pool).await,
            [
                ("temp_work".into(), 0, spoken[0]),
                ("temp_work".into(), 1, spoken[1]),
                ("temp_work".into(), 2, spoken[2]),
            ]
        );
        let calls = companion_calls(&mock).await;
        let cues: Vec<_> = calls.iter().map(|c| &last_message(c)["content"]).collect();
        assert_eq!(
            cues,
            ["（发现数据源是错的）", "（上司加了新要求）", "（终于交了）"]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_same_key_returns_the_same_message(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_at_scripted_work(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "嗯").await;
        let state = with_scripts(test_state(pool.clone()), &mock.uri());

        let mut ids = Vec::new();
        for _ in 0..2 {
            let g = open_at(
                &state,
                session_id,
                user_id,
                opener(OpenOccasion::EventBeat, "b1"),
                Utc::now(),
            )
            .await
            .unwrap()
            .greeting
            .expect("the beat");
            ids.push(g.message_id);
        }
        assert_eq!(ids[0], ids[1]);
        assert_eq!(companion_calls(&mock).await.len(), 1);
        assert_eq!(beat_rows(&pool).await.len(), 1);
    }

    /// Ask for a beat now; nothing is said and no model is called.
    async fn expect_no_beat(pool: &PgPool, session_id: Uuid, user_id: Uuid) {
        let mock = MockServer::start().await;
        mount_companion(&mock, "不该被调用").await;
        let state = with_scripts(test_state(pool.clone()), &mock.uri());
        let out = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::EventBeat, "b1"),
            Utc::now(),
        )
        .await
        .unwrap();
        assert!(out.greeting.is_none());
        assert!(companion_calls(&mock).await.is_empty());
        assert_eq!(proactive_rows(pool, session_id).await, 0);
        assert!(beat_rows(pool).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_beat_without_a_script(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let hours = chrono::Duration::hours;
        let session_id = session_with_history(&pool, user_id, now - hours(48)).await;
        seed_event(
            &pool,
            session_id,
            eros_engine_core::events::EventKind::TempWork,
            now - hours(1),
            now + hours(2),
        )
        .await;
        expect_no_beat(&pool, session_id, user_id).await;

        sqlx::query(
            "INSERT INTO engine.persona_event_scripts (event_id, status, group_name) \
             SELECT id, 'exhausted', 'g' FROM engine.persona_events",
        )
        .execute(&pool)
        .await
        .unwrap();
        expect_no_beat(&pool, session_id, user_id).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_beat_once_the_event_has_ended(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let hours = chrono::Duration::hours;
        let session_id = session_with_history(&pool, user_id, now - hours(48)).await;
        seed_scripted_work(&pool, session_id, now - hours(3), now - hours(1)).await;
        expect_no_beat(&pool, session_id, user_id).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_beat_while_she_is_offline(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let hours = chrono::Duration::hours;
        let session_id = session_with_history(&pool, user_id, now - hours(48)).await;
        crate::routes::companion::testutil::seed_scripted_event(
            &pool,
            session_id,
            "short_trip",
            (now - hours(5), now + hours(43)),
            "一个人去海边小镇",
            &["民宿临时换了房间"],
            &[],
        )
        .await;
        seed_event(
            &pool,
            session_id,
            eros_engine_core::events::EventKind::AwayFromPhone,
            now - chrono::Duration::minutes(10),
            now + chrono::Duration::minutes(50),
        )
        .await;
        expect_no_beat(&pool, session_id, user_id).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_null_beat_takes_no_slot(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = fresh_session(&pool, user_id).await;
        let mock = MockServer::start().await;
        let state = with_scripts(test_state(pool.clone()), &mock.uri());
        let _held: Vec<_> = (0..CONCURRENT_STREAMS_PER_USER)
            .map(|_| {
                state
                    .stream_slots
                    .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
                    .unwrap()
            })
            .collect();
        let mut app = build_router(state);

        let (status, body) = send_request(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "event_beat", "open_key": "b1"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({"greeting": null}));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_generation_leaves_the_beat(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_at_scripted_work(&pool, user_id).await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = with_scripts(test_state(pool.clone()), &mock.uri());

        let err = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::EventBeat, "b1"),
            Utc::now(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Upstream(_)), "{err:?}");
        assert!(beat_rows(&pool).await.is_empty());

        mock.reset().await;
        mount_companion(&mock, "数据源居然是错的").await;
        let g = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::EventBeat, "b1"),
            Utc::now(),
        )
        .await
        .unwrap()
        .greeting
        .expect("the beat");
        assert_eq!(
            beat_rows(&pool).await,
            [("temp_work".into(), 0, Some(g.message_id))]
        );
        let calls = companion_calls(&mock).await;
        assert_eq!(
            last_message(&calls[0])["content"],
            json!("（发现数据源是错的）")
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_beat_counts_as_someone_having_spoken_today(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let hours = chrono::Duration::hours;
        let session_id =
            session_with_history(&pool, user_id, mid_autumn_morning() - hours(48)).await;
        seed_scripted_work(
            &pool,
            session_id,
            mid_autumn_morning() - hours(1),
            mid_autumn_morning() + hours(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "嗯").await;
        let state = with_scripts(test_state(pool.clone()), &mock.uri());

        open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::EventBeat, "b1"),
            mid_autumn_morning(),
        )
        .await
        .unwrap()
        .greeting
        .expect("the beat");
        let later = mid_autumn_morning() + hours(1);
        let out = open_at(&state, session_id, user_id, taipei(), later)
            .await
            .unwrap();
        assert!(out.greeting.is_none(), "the persona already spoke today");
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    async fn seed_event(
        pool: &PgPool,
        session_id: Uuid,
        kind: eros_engine_core::events::EventKind,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) {
        let instance_id: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(pool)
                .await
                .unwrap();
        eros_engine_store::events::EventRepo { pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: kind.as_str(),
                    kind,
                    started_at: from,
                    ends_at: to,
                },
                None,
            )
            .await
            .unwrap()
            .expect("seeded");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_opener_while_she_is_away(pool: PgPool) {
        use eros_engine_core::events::EventKind;
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        seed_event(
            &pool,
            session_id,
            EventKind::AwayFromPhone,
            now - chrono::Duration::minutes(10),
            now + chrono::Duration::minutes(50),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "在干嘛呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap();
        assert!(out.greeting.is_none());
        assert!(companion_calls(&mock).await.is_empty());
        assert_eq!(proactive_rows(&pool, session_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_opener_while_she_is_asleep(pool: PgPool) {
        use eros_engine_core::events::EventKind;
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        seed_event(
            &pool,
            session_id,
            EventKind::Napping,
            now - chrono::Duration::minutes(10),
            now + chrono::Duration::minutes(50),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "在干嘛呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap();
        assert!(out.greeting.is_none());
        assert!(companion_calls(&mock).await.is_empty());
        assert_eq!(proactive_rows(&pool, session_id).await, 0);
    }

    /// While a date of the instance runs she is with the user and opens
    /// nothing in the main chat; once it is settled she speaks as before.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_is_null_during_a_date(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let seeded = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, seeded - chrono::Duration::days(2)).await;
        let instance_id: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let date = crate::routes::companion::testutil::seed_date(
            &pool,
            session_id,
            user_id,
            instance_id,
            seeded - chrono::Duration::minutes(10),
        )
        .await;
        // After the invitation row, which the database stamps: an opener
        // yields to any row since its request began.
        let now = Utc::now();
        let mock = MockServer::start().await;
        mount_companion(&mock, "在干嘛呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let out = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap();
        assert!(out.greeting.is_none());
        assert!(companion_calls(&mock).await.is_empty());

        let ended = now - chrono::Duration::minutes(5);
        sqlx::query("UPDATE engine.persona_events SET ends_at = $2 WHERE id = $1")
            .bind(date.event_id)
            .bind(ended)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE engine.activities SET settled_at = $2 WHERE id = $1")
            .bind(date.id)
            .bind(ended)
            .execute(&pool)
            .await
            .unwrap();
        let out = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-2"),
            now,
        )
        .await
        .unwrap();
        assert_eq!(out.greeting.expect("an opener").content, "在干嘛呢");
        let calls = companion_calls(&mock).await;
        assert!(
            calls[0]
                .to_string()
                .contains("- 刚才：你们刚约会回来（海边，散步）"),
            "{}",
            calls[0]
        );
    }

    /// A date that ended an hour after it started, 90 minutes ago, with one
    /// answered turn, in a session last spoken in two days ago; the companion
    /// answers 「在干嘛呢」 and the activity judge (`judge`) its verdict on
    /// the same mock. Returns the state, the session and the date.
    async fn ended_date(
        pool: &PgPool,
        user_id: Uuid,
        mock: &MockServer,
    ) -> (AppState, Uuid, eros_engine_store::activity::ActivityRecord) {
        let seeded = Utc::now();
        let session_id =
            session_with_history(pool, user_id, seeded - chrono::Duration::days(2)).await;
        let instance_id: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(pool)
                .await
                .unwrap();
        let date = crate::routes::companion::testutil::seed_date(
            pool,
            session_id,
            user_id,
            instance_id,
            seeded - chrono::Duration::minutes(90),
        )
        .await;
        let asked: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '到了', $2) RETURNING id",
        )
        .bind(date.sub_session_id)
        .bind(seeded - chrono::Duration::minutes(80))
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at, user_message_id) \
             VALUES ($1, 'assistant', '海风好舒服', $2, $3)",
        )
        .bind(date.sub_session_id)
        .bind(seeded - chrono::Duration::minutes(79))
        .bind(asked)
        .execute(pool)
        .await
        .unwrap();

        mount_companion(mock, "在干嘛呢").await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("\"model\":\"judge\""))
            .respond_with(crate::pipeline::activity::tests::judged(
                crate::pipeline::activity::tests::JUDGE_REPLY,
            ))
            .mount(mock)
            .await;
        let mut state = with_companion(test_state(pool.clone()), &mock.uri());
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\n\
                 [tasks.affinity_evaluation]\nmodel = \"judge\"\n",
            )
            .unwrap(),
        );
        (state, session_id, date)
    }

    async fn settled_at(pool: &PgPool, activity_id: Uuid) -> Option<DateTime<Utc>> {
        sqlx::query_scalar("SELECT settled_at FROM engine.activities WHERE id = $1")
            .bind(activity_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// Back from a date nobody has settled yet: the opener settles it first,
    /// so its memory is written before she speaks, and she still speaks as
    /// just back from it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_opener_after_a_date_settles_it_first(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let mock = MockServer::start().await;
        let (state, session_id, date) = ended_date(&pool, user_id, &mock).await;

        let out = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            Utc::now(),
        )
        .await
        .unwrap();
        assert_eq!(out.greeting.expect("an opener").content, "在干嘛呢");

        assert!(settled_at(&pool, date.id).await.is_some());
        let episodes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.relationship_episodes e \
               JOIN engine.chat_sessions s ON s.instance_id = e.instance_id WHERE s.id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(episodes, 1);
        let calls = companion_calls(&mock).await;
        assert_eq!(calls.len(), 2, "the judge, then the opener");
        assert_eq!(calls[0]["model"], "judge");
        assert_eq!(calls[1]["model"], "companion");
        assert!(
            calls[1]
                .to_string()
                .contains("- 刚才：你们刚约会回来（海边，散步）"),
            "{}",
            calls[1]
        );
    }

    /// While another request settles the date, the opener says nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_opener_while_the_date_is_being_settled(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let mock = MockServer::start().await;
        let (state, session_id, date) = ended_date(&pool, user_id, &mock).await;
        let now = Utc::now();
        sqlx::query("UPDATE engine.activities SET settle_claimed_at = $2 WHERE id = $1")
            .bind(date.id)
            .bind(now - chrono::Duration::seconds(5))
            .execute(&pool)
            .await
            .unwrap();

        let out = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap();
        assert!(out.greeting.is_none());
        assert!(companion_calls(&mock).await.is_empty());
        assert_eq!(settled_at(&pool, date.id).await, None);
        assert_eq!(proactive_rows(&pool, session_id).await, 0);
    }

    /// The user honoured a separation agreed in this session: the opener is
    /// the persona message that marks the return, and once it has landed
    /// nothing more is said of it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_opener_after_a_separation_marks_the_return_once(pool: PgPool) {
        use eros_engine_core::events::EventKind;
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        seed_event(
            &pool,
            session_id,
            EventKind::TakingSpace,
            now - chrono::Duration::hours(7),
            now - chrono::Duration::hours(1),
        )
        .await;
        sqlx::query(
            "INSERT INTO engine.life_choices \
               (session_id, kind, status, tier_gap, asked_at, resolved_at, event_id) \
             SELECT $1, 'ask_for_space', 'accepted', 3, $2, $2, id \
               FROM engine.persona_events WHERE session_id = $1",
        )
        .bind(session_id)
        .bind(now - chrono::Duration::hours(7))
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "好久不见").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        let calls = companion_calls(&mock).await;
        assert!(
            calls[0]
                .to_string()
                .contains("- 刚才：你们之前说好分开一阵，现在时间到了，你们重新开始联系"),
            "{}",
            calls[0]
        );
        // The opener is the first message with text since it ended.
        open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-2"),
            now + chrono::Duration::minutes(1),
        )
        .await
        .unwrap();
        let calls = companion_calls(&mock).await;
        assert_eq!(calls.len(), 2);
        assert!(
            !calls[1].to_string().contains("说好分开一阵"),
            "{}",
            calls[1]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_opener_after_an_away_stretch_explains_it(pool: PgPool) {
        use eros_engine_core::events::EventKind;
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        seed_event(
            &pool,
            session_id,
            EventKind::AwayFromPhone,
            now - chrono::Duration::minutes(70),
            now - chrono::Duration::minutes(10),
        )
        .await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, ghost_decision, sent_at) \
             VALUES ($1, 'user', '在吗', true, $2)",
        )
        .bind(session_id)
        .bind(now - chrono::Duration::minutes(30))
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚刚没看手机，抱歉").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        let calls = companion_calls(&mock).await;
        assert!(
            calls[0]
                .to_string()
                .contains("- 刚才：有段时间没看手机，对方那时发来的消息你现在才看到"),
            "{}",
            calls[0]
        );
    }

    /// `out_shopping` takes only a female persona offline, so only she has a
    /// stretch to explain when the user opens the chat after it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_opener_after_out_shopping_explains_it_only_for_a_female_persona(pool: PgPool) {
        use eros_engine_core::events::EventKind;
        for (art, line) in [
            (json!({"gender": "female"}), true),
            (json!({"gender": "male"}), false),
            (json!({}), false),
        ] {
            let user_id = Uuid::new_v4();
            let now = Utc::now();
            let session_id =
                session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
            sqlx::query(
                "UPDATE engine.persona_genomes SET art_metadata = $2 WHERE id = \
                 (SELECT i.genome_id FROM engine.persona_instances i \
                    JOIN engine.chat_sessions s ON s.instance_id = i.id WHERE s.id = $1)",
            )
            .bind(session_id)
            .bind(&art)
            .execute(&pool)
            .await
            .unwrap();
            seed_event(
                &pool,
                session_id,
                EventKind::OutShopping,
                now - chrono::Duration::minutes(70),
                now - chrono::Duration::minutes(10),
            )
            .await;
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, ghost_decision, sent_at) \
                 VALUES ($1, 'user', '在吗', true, $2)",
            )
            .bind(session_id)
            .bind(now - chrono::Duration::minutes(30))
            .execute(&pool)
            .await
            .unwrap();
            let mock = MockServer::start().await;
            mount_companion(&mock, "刚刚在逛街，抱歉").await;
            let state = with_companion(test_state(pool.clone()), &mock.uri());
            open_at(
                &state,
                session_id,
                user_id,
                opener(OpenOccasion::JustOpened, "visit-1"),
                now,
            )
            .await
            .unwrap()
            .greeting
            .expect("an opener");
            let calls = companion_calls(&mock).await;
            assert_eq!(
                calls[0]
                    .to_string()
                    .contains("- 刚才：在逛街，对方那时发来的消息你现在才看到"),
                line,
                "{art}: {}",
                calls[0]
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_opener_after_a_false_alarm_resolves_it(pool: PgPool) {
        use eros_engine_core::events::EventKind;
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        seed_event(
            &pool,
            session_id,
            EventKind::PeriodScare,
            now - chrono::Duration::minutes(70),
            now - chrono::Duration::minutes(10),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "虚惊一场，来了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        let calls = companion_calls(&mock).await;
        assert!(
            calls[0]
                .to_string()
                .contains("- 刚才：以为月经没来，后来来了，是虚惊一场"),
            "{}",
            calls[0]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn returning_within_a_day_says_less_than_a_day(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::hours(5)).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "又来啦").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let g = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::Returning, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        assert_eq!(
            row_metadata(&pool, g.message_id).await["gap_days"],
            json!(0)
        );
        let calls = companion_calls(&mock).await;
        assert_eq!(
            last_message(&calls[0])["content"],
            json!("（对方隔了不到一天又打开和你的聊天，还没说话。）")
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn just_opened_takes_the_plain_cue(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "在干嘛呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let g = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        assert_eq!(g.occasion, GreetingOccasion::JustOpened);
        let meta = row_metadata(&pool, g.message_id).await;
        assert_eq!(meta["proactive"], json!("just_opened"));
        assert!(meta.get("gap_days").is_none());
        let calls = companion_calls(&mock).await;
        assert_eq!(
            last_message(&calls[0])["content"],
            json!(crate::pipeline::proactive::OPEN_CUE)
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn check_in_takes_its_own_cue(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "昨晚睡得好吗").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let g = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::CheckIn, "visit-1"),
            now,
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        assert_eq!(g.occasion, GreetingOccasion::CheckIn);
        let meta = row_metadata(&pool, g.message_id).await;
        assert_eq!(meta["proactive"], json!("check_in"));
        assert_eq!(meta["open_key"], json!("visit-1"));
        assert!(meta.get("gap_days").is_none());
        let calls = companion_calls(&mock).await;
        assert_eq!(
            last_message(&calls[0])["content"],
            json!(crate::pipeline::proactive::CHECK_IN_CUE)
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_occasion_that_is_not_true_means_no_opener_and_no_call(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let talked = session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        let empty = empty_session(&pool, user_id).await;
        // A session whose only row is a holiday greeting: the persona already
        // spoke (not a first meeting) and the user never did (not a return).
        let greeted_only = empty_session(&pool, user_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages \
               (session_id, role, content, assistant_action_type, metadata) \
             VALUES ($1, 'assistant', '中秋快乐', 'proactive', \
                     '{\"proactive\": \"holiday\", \"local_date\": \"2026-09-25\"}'::jsonb)",
        )
        .bind(greeted_only)
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "不该被调用").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        for (session_id, occasion) in [
            (talked, OpenOccasion::FirstMeet),
            (empty, OpenOccasion::Returning),
            (greeted_only, OpenOccasion::FirstMeet),
            (greeted_only, OpenOccasion::Returning),
            (empty, OpenOccasion::CheckIn),
            (greeted_only, OpenOccasion::CheckIn),
        ] {
            let out = open_at(
                &state,
                session_id,
                user_id,
                opener(occasion, "visit-1"),
                now,
            )
            .await
            .unwrap();
            assert!(out.greeting.is_none(), "{occasion:?} on {session_id}");
        }
        assert!(companion_calls(&mock).await.is_empty());
        assert_eq!(proactive_rows(&pool, talked).await, 0);
        assert_eq!(proactive_rows(&pool, empty).await, 0);
        assert_eq!(proactive_rows(&pool, greeted_only).await, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_same_key_returns_the_same_opener_and_a_new_key_speaks_again(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id =
            session_with_history(&pool, user_id, Utc::now() - chrono::Duration::days(2)).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "在干嘛呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let first = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            Utc::now(),
        )
        .await
        .unwrap()
        .greeting
        .unwrap();
        // The key wins over the occasion this call names.
        let again = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::Returning, "visit-1"),
            Utc::now(),
        )
        .await
        .unwrap()
        .greeting
        .unwrap();
        assert_eq!(again.message_id, first.message_id);
        assert_eq!(again.occasion, GreetingOccasion::JustOpened);
        assert_eq!(companion_calls(&mock).await.len(), 1);

        // `now` is taken after the first opener landed, so its row is before
        // this request's cutoff.
        let next = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-2"),
            Utc::now(),
        )
        .await
        .unwrap()
        .greeting
        .expect("a new key speaks again");
        assert_ne!(next.message_id, first.message_id);
        assert_eq!(companion_calls(&mock).await.len(), 2);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn concurrent_opens_with_one_key_write_one_opener(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "在干嘛呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let (a, b) = tokio::join!(
            open_at(
                &state,
                session_id,
                user_id,
                opener(OpenOccasion::JustOpened, "visit-1"),
                now
            ),
            open_at(
                &state,
                session_id,
                user_id,
                opener(OpenOccasion::JustOpened, "visit-1"),
                now
            ),
        );
        let (a, b) = (a.unwrap().greeting.unwrap(), b.unwrap().greeting.unwrap());
        assert_eq!(a.message_id, b.message_id);
        assert_eq!(proactive_rows(&pool, session_id).await, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_opener_writes_nothing_and_leaves_the_key_free(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let err = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            now,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Upstream(_)), "{err:?}");
        assert_eq!(proactive_rows(&pool, session_id).await, 0);
        let repo = ChatRepo { pool: &pool };
        assert!(
            repo.open_message(session_id, "visit-1")
                .await
                .unwrap()
                .is_none(),
            "the next open under this key retries"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_opener_today_blocks_the_holiday_greeting(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "在干嘛呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            mid_autumn_morning(),
        )
        .await
        .unwrap()
        .greeting
        .expect("the opener");
        let later = mid_autumn_morning() + chrono::Duration::hours(1);
        let out = open_at(&state, session_id, user_id, taipei(), later)
            .await
            .unwrap();
        assert!(out.greeting.is_none(), "the persona already spoke today");
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_holiday_greeting_does_not_block_an_opener(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "中秋快乐").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap()
            .greeting
            .expect("the holiday greeting");
        // A `now` before the greeting's own sent_at: the greeting sits inside
        // this request's cutoff, so only the holiday exclusion lets it pass.
        let g = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            mid_autumn_morning() + chrono::Duration::hours(1),
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener under a new key");
        assert_eq!(g.occasion, GreetingOccasion::JustOpened);
        assert_eq!(proactive_rows(&pool, session_id).await, 2);
    }

    /// Replace the session's genome `art_metadata`.
    async fn set_art(pool: &PgPool, session_id: Uuid, art: serde_json::Value) {
        sqlx::query(
            "UPDATE engine.persona_genomes SET art_metadata = $2 WHERE id = ( \
               SELECT pi.genome_id FROM engine.chat_sessions s \
               JOIN engine.persona_instances pi ON pi.id = s.instance_id \
               WHERE s.id = $1)",
        )
        .bind(session_id)
        .bind(art)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Born 09-25 on Taipei's clock — the day `mid_autumn_morning` falls on there.
    fn taipei_birthday() -> serde_json::Value {
        json!({ "timezone": "Asia/Taipei", "birthday": "09-25" })
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn greets_on_the_personas_birthday_without_a_user_timezone(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        set_art(&pool, session_id, taipei_birthday()).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "今天是我生日哦").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let g = open_at(
            &state,
            session_id,
            user_id,
            OpenSessionRequest::default(),
            mid_autumn_morning(),
        )
        .await
        .unwrap()
        .greeting
        .expect("a birthday greeting");
        assert_eq!(g.occasion, GreetingOccasion::Birthday);
        let meta = row_metadata(&pool, g.message_id).await;
        assert_eq!(meta["proactive"], json!("birthday"));
        assert_eq!(meta["local_date"], json!("2026-09-25"));

        let calls = companion_calls(&mock).await;
        assert_eq!(calls.len(), 1);
        let messages = calls[0]["messages"].as_array().unwrap();
        let system = messages[0]["content"].as_str().unwrap();
        assert!(system.contains("今天是你的生日。"), "{system}");
        assert_eq!(
            messages.last().unwrap()["content"],
            json!(crate::pipeline::proactive::OPEN_CUE)
        );

        let again = open_at(
            &state,
            session_id,
            user_id,
            OpenSessionRequest::default(),
            mid_autumn_morning() + chrono::Duration::hours(1),
        )
        .await
        .unwrap()
        .greeting
        .expect("the same greeting");
        assert_eq!(again.message_id, g.message_id);
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_birthday_outranks_a_holiday_on_the_same_day(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        set_art(&pool, session_id, taipei_birthday()).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "今天也是我生日").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let g = open_at(&state, session_id, user_id, taipei(), mid_autumn_morning())
            .await
            .unwrap()
            .greeting
            .expect("a greeting");
        assert_eq!(g.occasion, GreetingOccasion::Birthday);
        assert_eq!(proactive_rows(&pool, session_id).await, 1);
    }

    /// A Los Angeles user. `OpenSessionRequest` is not `Clone`, so build anew.
    fn la() -> OpenSessionRequest {
        OpenSessionRequest {
            user_timezone: Some("America/Los_Angeles".into()),
            user_country: Some("US".into()),
            ..Default::default()
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_birthday_is_dated_on_the_persona_clock(pool: PgPool) {
        // Taipei is on 09-25; Los Angeles is still on 09-24, which has no
        // holiday for a US user.
        let user_id = Uuid::new_v4();
        let mock = MockServer::start().await;
        mount_companion(&mock, "生日快乐给自己").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let past = mid_autumn_morning() - chrono::Duration::days(2);

        let taipei_persona = session_with_history(&pool, user_id, past).await;
        set_art(&pool, taipei_persona, taipei_birthday()).await;
        let g = open_at(&state, taipei_persona, user_id, la(), mid_autumn_morning())
            .await
            .unwrap()
            .greeting
            .expect("the persona's own clock says today");
        assert_eq!(g.occasion, GreetingOccasion::Birthday);

        for art in [
            json!({ "birthday": "09-25" }),
            json!({ "timezone": "Not/AZone", "birthday": "09-25" }),
        ] {
            let s = session_with_history(&pool, user_id, past).await;
            set_art(&pool, s, art.clone()).await;
            let out = open_at(&state, s, user_id, la(), mid_autumn_morning())
                .await
                .unwrap();
            assert!(out.greeting.is_none(), "user clock says 09-24: {art}");
        }
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn only_a_message_since_the_personas_midnight_blocks_the_birthday(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let mock = MockServer::start().await;
        mount_companion(&mock, "今天是我生日").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let spoke_today = session_with_history(
            &pool,
            user_id,
            taipei_midnight() + chrono::Duration::hours(1),
        )
        .await;
        set_art(&pool, spoke_today, taipei_birthday()).await;
        let out = open_at(
            &state,
            spoke_today,
            user_id,
            OpenSessionRequest::default(),
            mid_autumn_morning(),
        )
        .await
        .unwrap();
        assert!(out.greeting.is_none());
        assert!(companion_calls(&mock).await.is_empty());

        let spoke_last_night = session_with_history(
            &pool,
            user_id,
            taipei_midnight() - chrono::Duration::minutes(1),
        )
        .await;
        set_art(&pool, spoke_last_night, taipei_birthday()).await;
        let g = open_at(
            &state,
            spoke_last_night,
            user_id,
            OpenSessionRequest::default(),
            mid_autumn_morning(),
        )
        .await
        .unwrap()
        .greeting
        .expect("yesterday's message does not block");
        assert_eq!(g.occasion, GreetingOccasion::Birthday);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_caller_occasion_on_the_birthday_keeps_its_own_occasion(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_with_history(
            &pool,
            user_id,
            mid_autumn_morning() - chrono::Duration::days(2),
        )
        .await;
        set_art(&pool, session_id, taipei_birthday()).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "在干嘛呢").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        open_at(
            &state,
            session_id,
            user_id,
            OpenSessionRequest::default(),
            mid_autumn_morning(),
        )
        .await
        .unwrap()
        .greeting
        .expect("the birthday greeting");
        // A `now` before the greeting's own sent_at: the greeting sits inside
        // this request's cutoff, so only the birthday exemption lets it pass.
        let g = open_at(
            &state,
            session_id,
            user_id,
            opener(OpenOccasion::JustOpened, "visit-1"),
            mid_autumn_morning() + chrono::Duration::hours(1),
        )
        .await
        .unwrap()
        .greeting
        .expect("an opener");
        assert_eq!(g.occasion, GreetingOccasion::JustOpened);
        assert_eq!(proactive_rows(&pool, session_id).await, 2);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_recall_query_is_the_latest_user_message(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let talked = session_with_history(&pool, user_id, now - chrono::Duration::days(2)).await;
        let empty = empty_session(&pool, user_id).await;
        let repo = ChatRepo { pool: &pool };

        let Next::Speak { recall_query, .. } = caller_occasion(
            &repo,
            talked,
            OpenOccasion::JustOpened,
            "visit-1".into(),
            now,
        )
        .await
        .unwrap() else {
            panic!("just_opened always speaks");
        };
        assert_eq!(recall_query, "晚安");

        let Next::Speak { recall_query, .. } =
            caller_occasion(&repo, empty, OpenOccasion::FirstMeet, "visit-1".into(), now)
                .await
                .unwrap()
        else {
            panic!("an empty session is a first meeting");
        };
        assert!(recall_query.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_user_row_stamped_after_now_is_a_zero_day_gap(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let session_id =
            session_with_history(&pool, user_id, now + chrono::Duration::minutes(5)).await;
        let repo = ChatRepo { pool: &pool };

        let Next::Speak { occasion, .. } = caller_occasion(
            &repo,
            session_id,
            OpenOccasion::Returning,
            "visit-1".into(),
            now,
        )
        .await
        .unwrap() else {
            panic!("the user has spoken here");
        };
        assert!(
            matches!(occasion, Occasion::Returning { gap_days: 0, .. }),
            "never a negative gap"
        );
    }

    /// A same-key opener that commits between a call's key lookup and its
    /// precondition read is that call's answer, never a bare `null`. The
    /// checker loops across the writer's commit, so the commit lands inside
    /// one of its lookup → precondition windows.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_same_key_opener_landing_mid_check_is_returned_not_null(pool: PgPool) {
        use std::sync::atomic::{AtomicBool, Ordering};

        let user_id = Uuid::new_v4();
        let session_id = empty_session(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "你好呀").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let repo = ChatRepo { pool: &pool };
        let now = Utc::now();
        let done = AtomicBool::new(false);

        let writer = async {
            let out = open_at(
                &state,
                session_id,
                user_id,
                opener(OpenOccasion::FirstMeet, "visit-1"),
                now,
            )
            .await;
            done.store(true, Ordering::SeqCst);
            out
        };
        let checker = async {
            let mut nulls = 0;
            loop {
                let writer_done = done.load(Ordering::SeqCst);
                let next = caller_occasion(
                    &repo,
                    session_id,
                    OpenOccasion::FirstMeet,
                    "visit-1".into(),
                    now,
                )
                .await
                .unwrap();
                match next {
                    Next::Answer(Some(_)) => break,
                    Next::Answer(None) => nulls += 1,
                    Next::Speak { .. } if writer_done => break,
                    Next::Speak { .. } | Next::Beat { .. } => tokio::task::yield_now().await,
                }
            }
            nulls
        };
        let (written, nulls) = tokio::join!(writer, checker);
        assert!(written.unwrap().greeting.is_some(), "the writer's opener");
        assert_eq!(nulls, 0, "the same key's opener was reported as null");
    }

    #[test]
    fn open_key_is_one_to_128_safe_chars() {
        let ok = |key: &str| validate_opener(Some(OpenOccasion::JustOpened), Some(key.into()));
        assert!(ok(&"k".repeat(128)).is_ok());
        assert!(ok("visit-01J9:a.b_c").is_ok());
        assert!(ok(&"k".repeat(129)).is_err());
        assert!(ok("").is_err());
        assert!(ok("visit 1").is_err());
        assert!(ok("访问").is_err());
        assert!(validate_opener(None, None).unwrap().is_none());
        assert!(validate_opener(Some(OpenOccasion::JustOpened), None).is_err());
        assert!(validate_opener(None, Some("visit-1".into())).is_err());
    }

    fn open_req(session_id: Uuid, jwt: &str, body: serde_json::Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!("/v2/comp/session/{session_id}/open"))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_route_is_wired_owned_and_text_only(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let mut app = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut app,
            open_req(session_id, &mint_test_jwt(user_id), json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({"greeting": null}));

        let (status, _) = send_request(
            &mut app,
            open_req(session_id, &mint_test_jwt(Uuid::new_v4()), json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        sqlx::query("UPDATE engine.chat_sessions SET channel = 'voice' WHERE id = $1")
            .bind(session_id)
            .execute(&pool)
            .await
            .unwrap();
        let (status, body) = send_request(
            &mut app,
            open_req(session_id, &mint_test_jwt(user_id), json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], json!("wrong_channel"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_refuses_a_byoc_session(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = seed_byoc_session(&pool, user_id).await;
        let before = session_footprint(&pool, session_id).await;
        let mut app = build_router(test_state(pool.clone()));

        for body in [
            json!({}),
            json!({"occasion": "first_meet", "open_key": "k1"}),
        ] {
            let (status, resp) = send_request(
                &mut app,
                open_req(session_id, &mint_test_jwt(user_id), body),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");
            assert_eq!(resp["code"], json!("byoc_unsupported"));
        }
        assert_eq!(session_footprint(&pool, session_id).await, before);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_409_when_session_is_a_group(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let group = crate::routes::companion::testutil::seed_group_session(&pool, user_id).await;
        let mut app = build_router(test_state(pool.clone()));
        let (status, body) = send_request(
            &mut app,
            open_req(group, &mint_test_jwt(user_id), json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
    }

    /// `prompt_traits`/`audit` validation failures render in the same shape
    /// as the chat stream's 400s (`StreamPreErrorBody`), not the bare
    /// `bad_request` body `validate_prompt_traits` raises on its own.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_400s_on_invalid_prompt_traits_in_the_chat_shape(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let mut app = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"prompt_traits": [{"tag": "Bad", "text": "hi"}]}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], json!("invalid_payload"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_beat_needs_a_key(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = empty_session(&pool, user_id).await;
        let mut app = build_router(test_state(pool.clone()));
        let (status, body) = send_request(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "event_beat"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], json!("invalid_payload"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn occasion_and_open_key_come_together(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = empty_session(&pool, user_id).await;
        let mut app = build_router(test_state(pool.clone()));
        let jwt = mint_test_jwt(user_id);

        for body in [
            json!({"occasion": "just_opened"}),
            json!({"open_key": "visit-1"}),
            json!({"occasion": "just_opened", "open_key": "visit 1"}),
        ] {
            let (status, resp) =
                send_request(&mut app, open_req(session_id, &jwt, body.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(resp["code"], json!("invalid_payload"), "{body}");
        }
        let (status, _) = send_request(
            &mut app,
            open_req(
                session_id,
                &jwt,
                json!({"occasion": "holiday", "open_key": "visit-1"}),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "the holiday is the engine's call"
        );
    }

    // ── The SSE response (spec 2026-11-10-proactive-reply-streaming-design.md) ──

    /// The companion answering a streamed call, keyed on `stream: true`.
    async fn mount_streamed(mock: &MockServer, chunks: &[&str]) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"stream": true})))
            .respond_with(upstream_sse(chunks))
            .mount(mock)
            .await;
    }

    async fn fresh_session(pool: &PgPool, user_id: Uuid) -> Uuid {
        let genome_id = seed_genome(pool, "Aria").await;
        let instance_id = seed_instance(pool, genome_id, user_id).await;
        seed_session(pool, user_id, instance_id).await
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_streams_with_body_flag(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = fresh_session(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["你来", "啦"]).await;
        let mut app = build_router(with_companion(test_state(pool.clone()), &mock.uri()));

        let (status, content_type, frames) = send_sse(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "just_opened", "open_key": "k1", "stream": true}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            content_type.starts_with("text/event-stream"),
            "{content_type}"
        );
        assert_eq!(
            frame_types(&frames),
            ["meta", "delta", "delta", "done", "final"]
        );
        assert_eq!(frames[3]["occasion"], "just_opened");
        assert_eq!(proactive_rows(&pool, session_id).await, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_beat_streams(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = session_at_scripted_work(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["数据源", "是错的"]).await;
        let mut app = build_router(with_scripts(test_state(pool.clone()), &mock.uri()));

        let (status, content_type, frames) = send_sse(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "event_beat", "open_key": "b1", "stream": true}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            content_type.starts_with("text/event-stream"),
            "{content_type}"
        );
        assert_eq!(
            frame_types(&frames),
            ["meta", "delta", "delta", "done", "final"]
        );
        assert_eq!(frames[3]["occasion"], "event_beat");
        assert_eq!(beat_rows(&pool).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_streams_with_accept_header(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = fresh_session(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["你来啦"]).await;
        let mut app = build_router(with_companion(test_state(pool.clone()), &mock.uri()));

        let mut req = open_req(
            session_id,
            &mint_test_jwt(user_id),
            json!({"occasion": "just_opened", "open_key": "k1"}),
        );
        req.headers_mut().insert(
            header::ACCEPT,
            header::HeaderValue::from_static("text/event-stream"),
        );
        let (status, content_type, frames) = send_sse(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            content_type.starts_with("text/event-stream"),
            "{content_type}"
        );
        assert_eq!(frame_types(&frames), ["meta", "delta", "done", "final"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_without_either_is_json(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = fresh_session(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "你来啦").await;
        let mut app = build_router(with_companion(test_state(pool.clone()), &mock.uri()));

        let resp = tower::ServiceExt::oneshot(
            app.clone(),
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "just_opened", "open_key": "k1"}),
            ),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "application/json",
            "no stream asked for: today's JSON"
        );
        let (_, body) = send_request(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "just_opened", "open_key": "k1"}),
            ),
        )
        .await;
        assert_eq!(body["greeting"]["content"], "你来啦");
        let calls = companion_calls(&mock).await;
        assert_eq!(calls.len(), 1);
        assert_ne!(calls[0]["stream"], json!(true), "the non-streaming call");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_stream_replays_the_key(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = fresh_session(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["你来", "啦"]).await;
        let mut app = build_router(with_companion(test_state(pool.clone()), &mock.uri()));
        let body = json!({"occasion": "just_opened", "open_key": "k1", "stream": true});

        let (_, _, first) = send_sse(
            &mut app,
            open_req(session_id, &mint_test_jwt(user_id), body.clone()),
        )
        .await;
        let (status, _, second) = send_sse(
            &mut app,
            open_req(session_id, &mint_test_jwt(user_id), body),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(frame_types(&second), ["meta", "delta", "done", "final"]);
        assert_eq!(second[0]["message_id"], first[0]["message_id"]);
        assert_eq!(second[1]["content"], "你来啦");
        assert_eq!(second[2]["sent_at"], first[3]["sent_at"]);
        assert_eq!(companion_calls(&mock).await.len(), 1, "nothing regenerated");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_stream_no_occasion_is_final_alone(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id =
            session_with_history(&pool, user_id, Utc::now() - chrono::Duration::days(1)).await;
        let mut app = build_router(test_state(pool.clone()));

        let (status, content_type, frames) = send_sse(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "first_meet", "open_key": "k1", "stream": true, "tier": "plus"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            content_type.starts_with("text/event-stream"),
            "{content_type}"
        );
        assert_eq!(frame_types(&frames), ["final"]);
        assert_eq!(frames[0]["tier"], "plus");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_stream_over_cap_is_429(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = fresh_session(&pool, user_id).await;
        let state = test_state(pool.clone());
        let _held: Vec<_> = (0..CONCURRENT_STREAMS_PER_USER)
            .map(|_| {
                state
                    .stream_slots
                    .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
                    .unwrap()
            })
            .collect();
        let mut app = build_router(state);

        let (status, content_type, frames) = send_sse(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "just_opened", "open_key": "k1", "stream": true}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(!content_type.starts_with("text/event-stream"));
        assert!(frames.is_empty());
    }

    /// The slot is held while she is speaking and released when the stream
    /// ends.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn open_stream_releases_its_slot(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = fresh_session(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["你来啦"]).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let mut app = build_router(state.clone());

        send_sse(
            &mut app,
            open_req(
                session_id,
                &mint_test_jwt(user_id),
                json!({"occasion": "just_opened", "open_key": "k1", "stream": true}),
            ),
        )
        .await;
        let all: Vec<_> = (0..CONCURRENT_STREAMS_PER_USER)
            .filter_map(|_| {
                state
                    .stream_slots
                    .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
            })
            .collect();
        assert_eq!(all.len() as u32, CONCURRENT_STREAMS_PER_USER);
    }

    #[test]
    fn a_cold_war_row_names_its_occasion() {
        assert_eq!(
            GreetingOccasion::from_name("cold_war"),
            Some(GreetingOccasion::ColdWar)
        );
    }

    #[test]
    fn openapi_lists_the_open_route() {
        let api = crate::routes::openapi_for_tests();
        assert!(api["paths"]["/v2/comp/session/{session_id}/open"]["post"].is_object());
    }
}
