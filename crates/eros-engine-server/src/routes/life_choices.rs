// SPDX-License-Identifier: AGPL-3.0-only
//! POST /v2/comp/session/{session_id}/life-choices/{choice_id} — the user
//! answers what the persona asked: accept or decline. What an answer does
//! depends on the choice's kind.
//!
//! - `confess`: an accept moves the status (`none` and `ex` to `dating`,
//!   `partner` to `fwb`, `peer` to `situationship`) and ends the incident
//!   under way; a decline keeps the status and drops chemistry one tier.
//! - `partner_up`: an accept makes them `partner` and ends the incident under
//!   way; a decline makes them `peer`. Neither drops anything.
//! - `propose`: an accept makes them `engaged` and ends the incident under
//!   way; a decline keeps the status and drops both lines one tier.
//! - `break_up`: an accept makes them `ex`, ends the cold war and lands
//!   chemistry in tier −1; a decline keeps the status and the cold war,
//!   starting one if none was on, and drops nothing.
//! - `sleep_together`: an accept starts 30 minutes of sex together and
//!   costs nothing; a decline drops chemistry one tier.
//! - `fall_asleep_together`: an accept starts one to four hours asleep
//!   together and costs nothing; a decline drops chemistry one tier.
//! - `travel_together`: an accept starts a trip; a decline changes nothing.
//! - `bathe_together`: an accept starts a 30-minute shower or bath together,
//!   one or the other at even odds; a decline changes nothing.
//! - `body_wash_together`, `hot_tub_together`: an accept starts 30 minutes of
//!   washing each other or of a hot tub together, in place of the shower or
//!   the bath under way; a decline changes nothing (spec
//!   2026-12-22-body-wash-and-hot-tub-together-design.md §4.2).
//! - `eat_together`: an accept starts 30 minutes of eating together; a
//!   decline changes nothing.
//! - `formal_dinner`: an accept starts 30 minutes of a formal dinner
//!   together; a decline changes nothing.
//! - `bail_out`: an accept ends what she was doing and changes nothing else;
//!   a decline starts twelve hours of `taken_away`, in which she is out of
//!   reach. Neither moves the relationship (spec
//!   2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-five-life-events-served-model-and-card-v1-7-3-design.md
//!   §10.2).
//! - `ask_for_space`: retired; a stored one is not answered (`409`).
//!
//! A status kind answered once the status is no longer one it is asked from
//! is closed (`409`) and writes nothing. The persona answers in one proactive
//! message, and the cost is applied with the answer, not with the message
//! (spec
//! docs/superpowers/specs/2026-10-19-life-events-shopping-gatherings-and-ask-for-space-design.md
//! §3.4; romantic kinds:
//! docs/superpowers/specs/2026-10-30-give-needs-romantic-choices-and-answer-receipts-design.md
//! §4.5; status kinds: docs/superpowers/specs/2026-11-23-affinity-50-design.md
//! §6.2, §7.2, §7.3).

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::affinity::{Affinity, AffinityLine};
use eros_engine_core::cycle;
use eros_engine_core::events::{self, EventKind, Setting};
use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::relationship::settle;
use eros_engine_core::scope::MemoryScope;
use eros_engine_store::affinity::{AffinityRepo, RelationshipCause};
use eros_engine_store::chat::ChatRepo;
use eros_engine_store::events::{EventRecord, EventRepo, NewEvent};
use eros_engine_store::life_choices::{
    LifeChoiceKind, LifeChoiceRecord, LifeChoiceRepo, SleepVariant,
};
use std::collections::HashMap;

use crate::auth::middleware::AuthUser;
use crate::error::{AppError, StreamPreError};
use crate::holiday::{self, UserLocale};
use crate::pipeline::handlers::recall_query_text;
use crate::pipeline::life_choice::step_up_of;
use crate::pipeline::proactive::{greet, greet_stream, Greeting, LifeChoiceCue, Occasion};
use crate::pipeline::stream::{ProtocolFrame, StreamErrorCode};
use crate::prompt::NowContext;
use crate::routes::companion::{
    image_request_payload, validate_llm_audit, validate_prompt_traits, ImageRequestPayloadResponse,
    LlmAuditDto, PromptTraitDto,
};
use crate::routes::companion_stream::{
    resolve_text_turn, validate_image_params, validate_tier, AffinityScopeDto, ImageReplyParams,
    StreamPreErrorBody,
};
use crate::routes::dto::{sse_response, wants_stream, AffinitySnapshot};
use crate::routes::session_events::{EventImageParams, EventView};
use crate::routes::session_open::GreetingDto;
use crate::state::AppState;

/// Same per-user in-flight cap as every other LLM entry point.
const CONCURRENT_STREAMS_PER_USER: u32 = 3;

/// The user's answer to the ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifeChoiceAnswer {
    /// Agree to what she asked.
    Accept,
    /// Refuse it.
    Decline,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct LifeChoiceRespondRequest {
    pub response: LifeChoiceAnswer,
    /// As on `/open`: the user's IANA timezone, for `[now]`.
    #[serde(default)]
    pub user_timezone: Option<String>,
    #[serde(default)]
    pub user_country: Option<String>,
    #[serde(default)]
    pub user_region: Option<String>,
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
    /// The caller handles images: an accepted `bathe_together`,
    /// `body_wash_together` or `hot_tub_together` then carries her picture,
    /// when the deployment configures `[tasks.chat_image_prompt_compose]`.
    /// Absent: words only.
    #[serde(default)]
    pub image: Option<EventImageParams>,
    /// Answer as a server-sent event stream instead of JSON; an
    /// `Accept: text/event-stream` header asks for the same.
    #[serde(default)]
    pub stream: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LifeChoiceRespondResponse {
    /// The choice's new status: `accepted` or `declined`.
    pub status: String,
    /// What she says back: her answer to the user's yes or no. `null` when
    /// the generation failed, came back blank or a newer message landed
    /// first; the answer and its costs stand either way.
    pub message: Option<GreetingDto>,
    /// The relationship after the answer: a decline of `confess`,
    /// `sleep_together` or `fall_asleep_together` drops chemistry one tier
    /// and a declined `propose` both lines;
    /// `relationship_status` and `cold_war` carry what a `confess`,
    /// `partner_up`, `propose` or `break_up` answer moved.
    pub affinity: AffinitySnapshot,
    /// The trip a `travel_together` accept started, the shower or bath a
    /// `bathe_together` accept started, the `body_washing_together` a
    /// `body_wash_together` accept started, the `hot_tub_together` a
    /// `hot_tub_together` accept started, the `having_sex_together` a
    /// `sleep_together` accept started, the `asleep_together` a
    /// `fall_asleep_together` accept started, the `eating_together` an
    /// `eat_together` accept started, or the `formal_dinner_together` a
    /// `formal_dinner` accept started, or the `taken_away` a `bail_out`
    /// decline started. `null` after any other decline, for a `bail_out`
    /// accept, and for every `confess`, `partner_up`, `propose` or `break_up`
    /// answer.
    pub event: Option<EventView>,
    /// Her picture on the message, the restore route's payload: on an
    /// accepted `bathe_together`, `body_wash_together` or `hot_tub_together`
    /// whose request carries `image`. Absent when the message carries none, or
    /// its composed prompt was never recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_request: Option<ImageRequestPayloadResponse>,
}

/// The choice a proactive row asked and how it stands (spec 2026-10-30 §3),
/// carried on her ask row in both history routes so any client can draw the
/// user's answer between her ask and her reply.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct LifeChoiceReceiptDto {
    pub id: Uuid,
    /// `confess`, `partner_up`, `propose`, `break_up`, `sleep_together`,
    /// `fall_asleep_together`, `travel_together`, `bathe_together`,
    /// `body_wash_together`, `hot_tub_together`, `eat_together`,
    /// `formal_dinner` or `bail_out`; on older rows, the retired
    /// `ask_for_space`.
    pub kind: String,
    /// `pending`, `accepted`, `declined`, `ignored`, or `expired` for a
    /// `pending` choice past its 24 hours.
    pub status: String,
    /// `null` while `pending` or `expired`. For `accepted` / `declined`,
    /// when the answer landed; for `ignored`, the `sent_at` of the user
    /// message that answered her in words.
    pub resolved_at: Option<DateTime<Utc>>,
}

impl LifeChoiceReceiptDto {
    fn at(c: &LifeChoiceRecord, now: DateTime<Utc>) -> Self {
        Self {
            id: c.id,
            kind: c.kind.clone(),
            status: c.status_at(now).to_owned(),
            resolved_at: c.resolved_at,
        }
    }
}

/// `message_id → receipt` for the rows of one history page: one lookup.
pub(crate) async fn receipts_for(
    pool: &sqlx::PgPool,
    message_ids: &[Uuid],
    now: DateTime<Utc>,
) -> Result<HashMap<Uuid, LifeChoiceReceiptDto>, sqlx::Error> {
    Ok((LifeChoiceRepo { pool })
        .by_message_ids(message_ids)
        .await?
        .iter()
        .filter_map(|c| Some((c.message_id?, LifeChoiceReceiptDto::at(c, now))))
        .collect())
}

fn not_found() -> AppError {
    AppError::StreamPre(StreamPreError {
        status: StatusCode::NOT_FOUND,
        code: "life_choice_not_found",
        message: "life choice not found in this session".into(),
        user_message: "找不到这个请求".into(),
        original_user_message_id: None,
    })
}

fn closed() -> AppError {
    AppError::StreamPre(StreamPreError {
        status: StatusCode::CONFLICT,
        code: "life_choice_closed",
        message: "already resolved or expired".into(),
        user_message: "这个请求已经处理过或已过期".into(),
        original_user_message_id: None,
    })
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

/// Answer what she asked.
///
/// One transaction answers the choice and pays for it; what an answer does
/// depends on the choice's `kind`. An accept makes the choice `accepted`, a
/// decline `declined`.
///
/// `confess`: an accept moves the relationship status by where it stands:
/// `none` or `ex` to `dating`, `partner` to `fwb`, `peer` to `situationship`;
/// an incident under way ends, and it costs nothing. A decline keeps the
/// status and drops chemistry one tier.
///
/// `partner_up`: an accept makes the status `partner` and a decline `peer`;
/// an accept ends an incident under way. Neither costs anything.
///
/// `propose`: an accept makes the status `engaged` and costs nothing; an
/// incident under way ends. A decline keeps the status and drops bond and
/// chemistry one tier each.
///
/// `break_up`: an accept makes the status `ex`, ends the cold war, and lands
/// a chemistry line at `0` or above in tier −1 (both its axes at −0.075; a
/// line already below `0` stays, and bond is not touched); the `relationship`
/// affinity event carries that move, and an intimate incident under way ends
/// when the chemistry tier fell. A decline keeps the status and the cold war,
/// starting one now if none was on, and costs nothing.
///
/// `sleep_together`: an accept starts a `having_sex_together` incident of 30
/// minutes now, costing nothing; an incident under way ends. A decline drops
/// chemistry one tier.
///
/// `fall_asleep_together`: an accept starts an `asleep_together` incident of
/// one to four hours now, costing nothing; she keeps replying, and an incident
/// under way ends. A decline drops chemistry one tier.
///
/// `travel_together`: an accept starts a `traveling_together` background of
/// two to three days now; she keeps replying, and an incident under way ends.
/// Neither answer costs anything.
///
/// `bathe_together`: an accept starts a `showering_together` or
/// `bathing_together` incident of 30 minutes now, one or the other at even
/// odds, costing nothing; an incident under way ends. A decline costs
/// nothing.
///
/// `body_wash_together` and `hot_tub_together`, which she asks during the
/// shower or the bath a `bathe_together` accept started: an accept starts a
/// `body_washing_together` or a `hot_tub_together` incident of 30 minutes now,
/// costing nothing; an incident under way, the shower or the bath included,
/// ends. A decline costs nothing and leaves what is under way as it is.
///
/// `eat_together`: an accept starts an `eating_together` incident of 30 minutes
/// now, costing nothing; an incident under way ends. A decline costs nothing.
///
/// `formal_dinner`: an accept starts a `formal_dinner_together` incident of
/// 30 minutes now, costing nothing; an incident under way ends. A
/// decline costs nothing.
///
/// `bail_out`: an accept ends an incident under way and starts none. A
/// decline starts a `taken_away` incident of twelve hours now, ending an
/// incident under way; she is out of reach while it lasts. Neither answer
/// costs anything.
///
/// Either way she then answers in one proactive message, persisted like any
/// reply and returned; if that generation fails the call still succeeds with
/// `message: null`. `event` is `null` for every answer but a
/// `travel_together`, `bathe_together`, `body_wash_together`,
/// `hot_tub_together`, `sleep_together`, `fall_asleep_together`,
/// `eat_together` or `formal_dinner` accept and a `bail_out` decline.
///
/// With `image` in the request and `[tasks.chat_image_prompt_compose]`
/// configured, her reply to an accepted `bathe_together`,
/// `body_wash_together` or `hot_tub_together` carries her picture, composed
/// from what she says and the incident the answer started: `image_request` on
/// the response. A composition that fails leaves her words without a picture.
/// `image` on any other answer is accepted and unused.
///
/// `409` when the choice is no longer pending: answered already (an ordinary
/// message from the user counts, and the first writer wins), or lapsed 24
/// hours after she asked; when the status has moved to one the kind is not
/// asked from (`confess`, `partner_up`, `propose`, `break_up`), with nothing
/// written; and for the retired `ask_for_space`. `404` when the choice is not
/// in this session.
#[utoipa::path(
    post,
    path = "/v2/comp/session/{session_id}/life-choices/{choice_id}",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id"),
        ("choice_id" = Uuid, Path, description = "The choice's id")
    ),
    request_body = LifeChoiceRespondRequest,
    responses(
        (status = 200, description = "The answer and her reply. With `stream: true` in the body \
            or `Accept: text/event-stream`, a server-sent event stream instead: a `resolved` \
            frame first (`{type, status, affinity, event?}`, sent once the answer is \
            committed), then the chat stream's frames for her reply: `meta` → `delta`… → \
            `done` → `image_request`? → `final`, or `final` alone when she says nothing. An `error` frame after \
            `resolved` leaves the answer in place and is never retryable.",
            content(
                (LifeChoiceRespondResponse = "application/json"),
                (String = "text/event-stream")
            )),
        (status = 400, body = StreamPreErrorBody),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, body = StreamPreErrorBody),
        (status = 404, body = StreamPreErrorBody),
        (status = 409, body = StreamPreErrorBody),
        (status = 422, description = "`response` is not `accept` or `decline`, an unsupported \
            `image.aspect_ratio`, or another malformed body field"),
        (status = 429, description = "per-user in-flight cap reached")
    ),
    security(("bearer" = []))
)]
async fn respond_to_life_choice(
    State(state): State<AppState>,
    Path((session_id, choice_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    headers: HeaderMap,
    Json(req): Json<LifeChoiceRespondRequest>,
) -> Result<Response, AppError> {
    let now = Utc::now();
    if wants_stream(&headers, req.stream) {
        return respond_stream_at(&state, session_id, choice_id, user_id, req, now).await;
    }
    Ok(Json(respond_at(&state, session_id, choice_id, user_id, req, now).await?).into_response())
}

/// The answer, committed, and what she is about to say about it.
struct Resolved {
    /// The user's in-flight slot.
    guard: crate::state::StreamSlotGuard,
    choice_id: Uuid,
    status: &'static str,
    affinity: AffinitySnapshot,
    event: Option<EventView>,
    /// `None` when her reply could not even be set up; the answer stands.
    greeting: Option<Greeting>,
}

/// The JSON handler with its clock injected, for tests.
pub(crate) async fn respond_at(
    state: &AppState,
    session_id: Uuid,
    choice_id: Uuid,
    user_id: Uuid,
    req: LifeChoiceRespondRequest,
    now: DateTime<Utc>,
) -> Result<LifeChoiceRespondResponse, AppError> {
    let r = resolve_choice(state, session_id, choice_id, user_id, req, now).await?;
    let _guard = r.guard;
    // Her reply is the last step and cannot undo the answer: whatever goes
    // wrong here (the provider, a blank reply, a newer message) leaves the
    // resolution, the event, the status and the drop in place, and she says
    // nothing.
    let message = match r.greeting {
        Some(g) => match greet(state, g).await {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(%session_id, choice_id = %r.choice_id, "life-choice reply failed: {e}");
                None
            }
        },
        None => None,
    };
    // Her picture, rebuilt from the stored row; a row without one has none.
    // The answer is already committed, so a failed read of the picture
    // request is logged and not turned into an error response; the events
    // route has committed nothing it could lose, and returns the error.
    let image_request = match &message {
        Some(m) => match image_request_payload(state, session_id, m).await {
            Ok(p) => Some(p),
            Err(AppError::NotFound(_)) => None,
            Err(e) => {
                tracing::warn!(%session_id, choice_id = %r.choice_id, "life-choice picture read failed: {e}");
                None
            }
        },
        None => None,
    };
    Ok(LifeChoiceRespondResponse {
        status: r.status.into(),
        message: message.map(GreetingDto::from),
        affinity: r.affinity,
        event: r.event,
        image_request,
    })
}

/// The SSE handler (spec 2026-11-10-proactive-reply-streaming-design.md
/// §4): `resolved` first, then her reply as it is generated. A failure after
/// `resolved` is an `error` frame that is never retryable: the answer is in.
pub(crate) async fn respond_stream_at(
    state: &AppState,
    session_id: Uuid,
    choice_id: Uuid,
    user_id: Uuid,
    req: LifeChoiceRespondRequest,
    now: DateTime<Utc>,
) -> Result<Response, AppError> {
    let r = resolve_choice(state, session_id, choice_id, user_id, req, now).await?;
    let state = state.clone();
    Ok(sse_response(async_stream::stream! {
        // Held while she speaks; a dropped connection drops it with the stream.
        let _guard = r.guard;
        yield ProtocolFrame::Resolved {
            status: r.status.into(),
            affinity: Box::new(r.affinity),
            event: r.event,
        };
        match r.greeting {
            Some(g) => {
                for await frame in greet_stream(state, g, Some(false)) {
                    yield frame;
                }
            }
            None => {
                yield ProtocolFrame::Error {
                    code: StreamErrorCode::Internal,
                    retryable: false,
                    message: "internal error".into(),
                    user_message: "服务出现问题，请稍后再试".into(),
                    upstream_status: None,
                    provider_code: None,
                };
            }
        }
    }))
}

/// Validate the request and commit the answer with its costs.
async fn resolve_choice(
    state: &AppState,
    session_id: Uuid,
    choice_id: Uuid,
    user_id: Uuid,
    req: LifeChoiceRespondRequest,
    now: DateTime<Utc>,
) -> Result<Resolved, AppError> {
    validate_tier(req.tier.as_deref())?;
    let prompt_traits = validate_prompt_traits(req.prompt_traits.as_deref().unwrap_or(&[]))
        .map_err(|e| invalid_payload(e.to_string()))?;
    let audit =
        validate_llm_audit(req.audit.clone()).map_err(|e| invalid_payload(e.to_string()))?;
    // Whatever the kind or the answer, as the events route does.
    validate_image_params(req.image.clone().map(ImageReplyParams::from).as_ref())?;
    let (_session, persona, instance_id) =
        resolve_text_turn(state, session_id, user_id, "life choices").await?;

    let asked = (LifeChoiceRepo { pool: &state.pool })
        .get(choice_id)
        .await?
        .filter(|c| c.session_id == session_id)
        .ok_or_else(not_found)?;
    // The kind is fixed at ask time; one this build cannot read is a fault in
    // the stored data, refused before anything is written.
    let kind = LifeChoiceKind::parse(&asked.kind)
        .ok_or_else(|| AppError::Internal("stored life choice kind unreadable".into()))?;

    // A retired ask is not answered: a row still pending lapses on its own.
    if kind == LifeChoiceKind::AskForSpace {
        return Err(closed());
    }

    // Taken before anything is written: a call over the cap is refused with
    // the choice still open, not answered and then left without her reply.
    let guard = state
        .stream_slots
        .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
        .ok_or_else(|| AppError::TooManyRequests("per-user in-flight cap reached".into()))?;

    // The answer and its costs are one transaction. The resolve goes first:
    // it is the race guard, and a loser (answered, converted by a message or
    // lapsed) writes nothing. Then the event, which takes the instance's lock,
    // then the status and the drop, under the affinity row's lock, in the
    // order every writer of the two takes them.
    let accepted = req.response == LifeChoiceAnswer::Accept;
    let (status, resolution) = match req.response {
        LifeChoiceAnswer::Accept => ("accepted", "accept"),
        LifeChoiceAnswer::Decline => ("declined", "decline"),
    };
    let mut tx = state.pool.begin().await?;
    let Some(choice) = LifeChoiceRepo::resolve_in_tx(&mut tx, choice_id, status, now).await? else {
        return Err(closed());
    };
    // The event an accept starts: a trip, a shower or a bath, a step up from
    // it, sex, falling asleep together, a meal or a formal dinner; and the one
    // a decline starts: twelve hours taken away, when she is not bailed out. A
    // running incident ends; a background keeps going.
    let placed = match (kind, req.response) {
        (LifeChoiceKind::TravelTogether, LifeChoiceAnswer::Accept) => Some((
            EventKind::TravelingTogether,
            events::lasts(EventKind::TravelingTogether, rand::random()),
        )),
        (LifeChoiceKind::BatheTogether, LifeChoiceAnswer::Accept) => {
            // A shower or a bath, at even odds.
            let washing = if rand::random::<bool>() {
                EventKind::ShoweringTogether
            } else {
                EventKind::BathingTogether
            };
            Some((washing, events::lasts(washing, rand::random())))
        }
        (LifeChoiceKind::SleepTogether, LifeChoiceAnswer::Accept) => Some((
            EventKind::HavingSexTogether,
            events::lasts(EventKind::HavingSexTogether, rand::random()),
        )),
        (LifeChoiceKind::FallAsleepTogether, LifeChoiceAnswer::Accept) => Some((
            EventKind::AsleepTogether,
            events::lasts(EventKind::AsleepTogether, rand::random()),
        )),
        (LifeChoiceKind::EatTogether, LifeChoiceAnswer::Accept) => Some((
            EventKind::EatingTogether,
            events::lasts(EventKind::EatingTogether, rand::random()),
        )),
        (LifeChoiceKind::FormalDinner, LifeChoiceAnswer::Accept) => Some((
            EventKind::FormalDinnerTogether,
            events::lasts(EventKind::FormalDinnerTogether, rand::random()),
        )),
        (LifeChoiceKind::BailOut, LifeChoiceAnswer::Decline) => Some((
            EventKind::TakenAway,
            events::lasts(EventKind::TakenAway, rand::random()),
        )),
        (kind, LifeChoiceAnswer::Accept) => kind
            .step_up_event()
            .map(|e| (e, events::lasts(e, rand::random()))),
        (_, LifeChoiceAnswer::Decline) => None,
    };
    let started = match placed {
        Some((event_kind, lasts)) => {
            let event = EventRepo::insert_preempting_in_tx(
                &mut tx,
                &NewEvent {
                    instance_id,
                    session_id,
                    event_key: &format!("life_choice:{}:{}", choice.id, event_kind.as_str()),
                    kind: event_kind,
                    started_at: now,
                    ends_at: now + lasts,
                },
            )
            .await?;
            LifeChoiceRepo::set_event_in_tx(&mut tx, choice.id, event.id).await?;
            Some((event, lasts))
        }
        None => None,
    };
    // An accept that places nothing still ends what she was doing; an
    // accepted break-up leaves it, but for an intimate event its chemistry
    // fall ends below.
    if accepted
        && matches!(
            kind,
            LifeChoiceKind::Confess
                | LifeChoiceKind::PartnerUp
                | LifeChoiceKind::Propose
                | LifeChoiceKind::BailOut
        )
    {
        EventRepo::end_foreground_in_tx(&mut tx, instance_id, now).await?;
    }
    // The status the answer moves, settled from where it stands under the
    // row's lock. A status the kind is no longer asked from (it moved while
    // the ask waited) closes the answer: the dropped transaction writes
    // nothing. Before the drop, so the drop's read already holds the move.
    // An accepted break-up lands chemistry in tier −1 in that same write
    // (spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    // §2).
    let variant = choice.sleep_variant();
    let mut break_up_chem_fell = false;
    if let Some(ask) = kind.status_ask() {
        let from = AffinityRepo::relationship_for_update_in_tx(&mut tx, session_id)
            .await?
            .ok_or_else(|| AppError::Internal("life choice without an affinity row".into()))?;
        let Some(to) = settle(ask, from, accepted, now) else {
            return Err(closed());
        };
        break_up_chem_fell = AffinityRepo::write_relationship_in_tx(
            &mut tx,
            session_id,
            from,
            to,
            RelationshipCause::Choice(choice.id),
            &state.config.affinity_tuning,
        )
        .await?
        .chem_fell;
    }
    // The lines a decline costs; an accept costs none, nor does turning down
    // an ask she made out of temper (spec 2026-12-29-angry-sex-unprotected-
    // ask-and-two-together-actions-design.md §5.5).
    let lines: Option<&[AffinityLine]> = match (kind, req.response) {
        (_, LifeChoiceAnswer::Accept) => None,
        _ if variant == Some(SleepVariant::Angry) => None,
        (
            LifeChoiceKind::SleepTogether
            | LifeChoiceKind::FallAsleepTogether
            | LifeChoiceKind::Confess,
            LifeChoiceAnswer::Decline,
        ) => Some(&[AffinityLine::Chemistry]),
        (LifeChoiceKind::Propose, LifeChoiceAnswer::Decline) => {
            Some(&[AffinityLine::Bond, AffinityLine::Chemistry])
        }
        (
            LifeChoiceKind::TravelTogether
            | LifeChoiceKind::PartnerUp
            | LifeChoiceKind::BreakUp
            | LifeChoiceKind::EatTogether
            | LifeChoiceKind::FormalDinner
            | LifeChoiceKind::BatheTogether
            | LifeChoiceKind::BodyWashTogether
            | LifeChoiceKind::HotTubTogether
            | LifeChoiceKind::BailOut,
            LifeChoiceAnswer::Decline,
        ) => None,
        (LifeChoiceKind::AskForSpace, LifeChoiceAnswer::Decline) => {
            unreachable!("a retired ask_for_space is refused before the answer")
        }
    };
    let dropped = match lines {
        Some(lines) => Some(
            AffinityRepo::persist_life_choice_drop_in_tx(
                &mut tx,
                session_id,
                choice.id,
                resolution,
                lines,
                &state.config.affinity_tuning,
            )
            .await?,
        ),
        None => None,
    };
    tx.commit().await?;
    // A decline whose drop carried chemistry down a tier ends an intimate
    // event of hers under way since before the answer (spec 2026-11-26-more-
    // together-actions-bath-outfit-chemistry-drop-and-custom-together-
    // design.md §6), in a write of its own: the answer is in either way. An
    // accepted break-up whose cost did the same ends it by the same rule.
    if break_up_chem_fell
        || matches!(
            (req.response, &dropped),
            (LifeChoiceAnswer::Decline, Some((_, true)))
        )
    {
        if let Err(e) = (EventRepo { pool: &state.pool })
            .end_intimate_after(instance_id, now, Utc::now())
            .await
        {
            tracing::warn!(%session_id, choice_id = %choice.id, "ending an intimate event failed: {e}");
        }
    }
    let affinity = match dropped {
        Some((a, _)) => a,
        // Nothing changed: the relationship as it stands, read the way every
        // snapshot is. A choice is asked only once the row exists.
        None => match (AffinityRepo { pool: &state.pool })
            .load(session_id)
            .await?
        {
            Some(mut a) => {
                a.apply_time_decay();
                a.refresh_endpoints(&state.config.affinity_tuning);
                a
            }
            None => Affinity::unrecorded(),
        },
    };

    let no_contraception = crate::prompt::persona_traits(&persona)
        .setting
        .contains(Setting::NoContraception);
    // Read at the moment of the answer, on the one ask it changes (spec
    // 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md Part C).
    let rough = accepted
        && kind == LifeChoiceKind::SleepTogether
        && ovulating_at(state, instance_id, &persona, now).await;
    let cue = match (kind, &started) {
        (LifeChoiceKind::TravelTogether, Some((_, lasts))) => LifeChoiceCue::TravelAgreed {
            hours: lasts.num_hours(),
        },
        (LifeChoiceKind::BatheTogether, Some((e, _))) if e.kind == EventKind::ShoweringTogether => {
            LifeChoiceCue::ShowerAgreed
        }
        (kind, _)
            if !accepted
                && kind.step_up_event().is_some()
                && !steps_up_from_what_she_does(state, instance_id, kind, now).await =>
        {
            LifeChoiceCue::StepUpDeclinedLate
        }
        _ if variant == Some(SleepVariant::Angry) => LifeChoiceCue::AngryAnswered {
            accepted,
            no_contraception,
            rough,
        },
        _ if variant == Some(SleepVariant::Unprotected) && accepted => {
            LifeChoiceCue::UnprotectedAgreed {
                no_contraception,
                rough,
            }
        }
        (kind, _) => LifeChoiceCue::Answered {
            kind,
            accepted,
            rough,
        },
    };
    // Her picture on an accepted bath or step up from it, for a caller that
    // handles images, when the deployment configures the composer (spec
    // 2026-12-22-life-choices-2-0-design.md §10).
    let image = req
        .image
        .clone()
        .filter(|_| {
            kind.is_bath()
                && accepted
                && crate::pipeline::stream::pictures_possible(&state.model_config)
        })
        .map(ImageReplyParams::from);
    let greeting = match say(
        state,
        session_id,
        user_id,
        instance_id,
        &persona,
        &req,
        cue,
        now,
        prompt_traits,
        audit,
        image,
        started.as_ref().map(|(e, _)| e.clone()),
    )
    .await
    {
        Ok(g) => Some(g),
        Err(e) => {
            tracing::warn!(%session_id, choice_id = %choice.id, "life-choice reply failed: {e}");
            None
        }
    };

    let traits = crate::prompt::persona_traits(&persona);
    Ok(Resolved {
        guard,
        choice_id: choice.id,
        status,
        affinity: AffinitySnapshot::from(affinity),
        event: started.map(|(e, _)| EventView::new(&e, &traits)),
        greeting,
    })
}

/// Whether the persona is ovulating at `now`; `false` without a cycle. A
/// failed read is `false`: the answer is already committed.
async fn ovulating_at(
    state: &AppState,
    instance_id: Uuid,
    persona: &CompanionPersona,
    now: DateTime<Utc>,
) -> bool {
    let Some(health) = crate::prompt::persona_traits(persona).cycle_health() else {
        return false;
    };
    match (EventRepo { pool: &state.pool })
        .current(instance_id, None, now, Some(health))
        .await
    {
        Ok(current) => cycle::ovulating(&current.cycle_rows, now),
        Err(e) => {
            tracing::warn!(%instance_id, "reading her cycle for the reply failed: {e}");
            false
        }
    }
}

/// Whether the persona is at `now` in the shower or the bath `kind` steps up
/// from. A failed read is `false`: the answer is already committed.
async fn steps_up_from_what_she_does(
    state: &AppState,
    instance_id: Uuid,
    kind: LifeChoiceKind,
    now: DateTime<Utc>,
) -> bool {
    match (EventRepo { pool: &state.pool })
        .current(instance_id, None, now, None)
        .await
    {
        Ok(current) => current
            .together
            .is_some_and(|e| step_up_of(e.kind) == Some(kind)),
        Err(e) => {
            tracing::warn!(%instance_id, "reading what she is doing failed: {e}");
            false
        }
    }
}

/// What she says about the answer, ready to generate. Its insert yields to a
/// message the user sent since the request began.
#[allow(clippy::too_many_arguments)]
async fn say(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    req: &LifeChoiceRespondRequest,
    cue: LifeChoiceCue,
    now: DateTime<Utc>,
    prompt_traits: Vec<eros_engine_core::types::PromptTrait>,
    audit: Option<eros_engine_core::types::LlmAudit>,
    image: Option<ImageReplyParams>,
    placed: Option<EventRecord>,
) -> Result<Greeting, AppError> {
    let locale = UserLocale::resolve(
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );
    let mut metadata = serde_json::Map::new();
    holiday::record_raw(
        &mut metadata,
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );
    let recall_query = (ChatRepo { pool: &state.pool })
        .latest_user_message(session_id)
        .await?
        .as_ref()
        .map(recall_query_text)
        .unwrap_or_default();
    Ok(Greeting {
        session_id,
        user_id,
        instance_id,
        persona: persona.clone(),
        now: NowContext::for_user(&locale, now),
        occasion: Occasion::LifeChoice(cue),
        recall_query,
        since: now,
        tier: req.tier.clone(),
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
        image,
        placed,
    })
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(respond_to_life_choice))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, SubsecRound};
    use eros_engine_core::relationship::RelationshipStatus;
    use serde_json::json;
    use sqlx::PgPool;
    use std::sync::Arc;
    use wiremock::matchers::{body_string_contains, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        assert_scriptwriter_calls, frame_types, mount_composer, mount_scriptwriter, read_sse,
        scripted_event, scriptwriter_on, scriptwriter_payloads, seed_byoc_session, seed_genome,
        seed_group_session, seed_instance, seed_session, session_footprint, upstream_sse,
    };
    use crate::routes::session_open::GreetingOccasion;

    const REPLY: &str = "好，那我们先各自安静一下。";
    const HURT: &str = "你不愿意啊……我有点难过。";
    const SLEEP_ACCEPT_CUE: &str = "（对方答应了你的邀请。）";
    const SLEEP_DECLINE_CUE: &str = "（对方拒绝了你的邀请，你有点失落。）";
    const PROPOSE_ACCEPT_CUE: &str = "（对方答应了你的求婚。）";
    const PROPOSE_DECLINE_CUE: &str = "（对方拒绝了你的求婚，你心里很难受。）";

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

    /// A mock for the persona's own call ("you are a companion"): `Some(text)`
    /// as her reply, `None` as a provider failure.
    async fn companion_mock(reply: Option<&str>) -> MockServer {
        let mock = MockServer::start().await;
        let template = match reply {
            Some(text) => ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-choice",
                "model": "served/companion",
                "choices": [{"message": {"content": text}}],
            })),
            None => ResponseTemplate::new(500).set_body_string("provider down"),
        };
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(template)
            .mount(&mock)
            .await;
        mock
    }

    async fn calls(mock: &MockServer) -> Vec<serde_json::Value> {
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    /// A time in the recent past, whole microseconds, so what Postgres stores
    /// is what the test compares.
    fn recent(minutes_ago: i64) -> DateTime<Utc> {
        (Utc::now() - Duration::minutes(minutes_ago)).trunc_subsecs(6)
    }

    fn answer(response: LifeChoiceAnswer) -> LifeChoiceRespondRequest {
        LifeChoiceRespondRequest {
            response,
            user_timezone: Some("Asia/Taipei".into()),
            user_country: None,
            user_region: None,
            tier: None,
            prompt_traits: None,
            memory_scope: None,
            affinity_scope: None,
            audit: None,
            image: None,
            stream: false,
        }
    }

    struct Scene {
        pool: PgPool,
        user_id: Uuid,
        instance_id: Uuid,
        session_id: Uuid,
    }

    /// A text session whose bond line sits at tier 3 (0.45) and chemistry line
    /// at tier 4 (0.70).
    async fn scene(pool: &PgPool) -> Scene {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(pool, "Aria").await;
        let instance_id = seed_instance(pool, genome_id, user_id).await;
        let session_id = seed_session(pool, user_id, instance_id).await;
        AffinityRepo { pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity \
                SET trust = 0.45, intrigue = 0.45, intimacy = 0.70, tension = 0.70, \
                    bond_tier = 3, chem_tier = 4, updated_at = now() \
              WHERE session_id = $1",
        )
        .bind(session_id)
        .execute(pool)
        .await
        .unwrap();
        Scene {
            pool: pool.clone(),
            user_id,
            instance_id,
            session_id,
        }
    }

    impl Scene {
        /// A pending `ask_for_space` asked at `asked_at` with `tier_gap`;
        /// returns its id.
        async fn ask(&self, tier_gap: i16, asked_at: DateTime<Utc>) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.life_choices (session_id, kind, tier_gap, asked_at) \
                 VALUES ($1, 'ask_for_space', $2, $3) RETURNING id",
            )
            .bind(self.session_id)
            .bind(tier_gap)
            .bind(asked_at)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// How many user rows the session holds.
        async fn user_rows(&self) -> i64 {
            sqlx::query_scalar(
                "SELECT count(*) FROM engine.chat_messages \
                  WHERE session_id = $1 AND role = 'user'",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// A pending choice of a kind that carries no gap (the 0083 CHECK
        /// wants it NULL); returns its id.
        async fn ask_kind(&self, kind: &str, asked_at: DateTime<Utc>) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.life_choices (session_id, kind, tier_gap, asked_at) \
                 VALUES ($1, $2, NULL, $3) RETURNING id",
            )
            .bind(self.session_id)
            .bind(kind)
            .bind(asked_at)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// (trust, intrigue, intimacy, tension) as stored.
        async fn axes(&self) -> (f64, f64, f64, f64) {
            sqlx::query_as(
                "SELECT trust, intrigue, intimacy, tension \
                   FROM engine.companion_affinity WHERE session_id = $1",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// How many affinity events of any type the session has.
        async fn affinity_event_count(&self) -> i64 {
            sqlx::query_scalar(
                "SELECT count(*) FROM engine.companion_affinity_events e \
                   JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                  WHERE a.session_id = $1",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        async fn respond(
            &self,
            state: &AppState,
            choice: Uuid,
            response: LifeChoiceAnswer,
            now: DateTime<Utc>,
        ) -> Result<LifeChoiceRespondResponse, AppError> {
            respond_at(
                state,
                self.session_id,
                choice,
                self.user_id,
                answer(response),
                now,
            )
            .await
        }

        /// (status, resolved_at, event_id) of the choice.
        async fn row(&self, choice: Uuid) -> (String, Option<DateTime<Utc>>, Option<Uuid>) {
            sqlx::query_as(
                "SELECT status, resolved_at, event_id FROM engine.life_choices WHERE id = $1",
            )
            .bind(choice)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// (bond_tier, chem_tier) as stored.
        async fn tiers(&self) -> (i16, i16) {
            sqlx::query_as(
                "SELECT bond_tier, chem_tier FROM engine.companion_affinity WHERE session_id = $1",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// Set the session's relationship status and cold war directly.
        async fn set_status(&self, status: &str, cold_war_since: Option<DateTime<Utc>>) {
            sqlx::query(
                "UPDATE engine.companion_affinity \
                    SET relationship_status = $2, cold_war_since = $3 \
                  WHERE session_id = $1",
            )
            .bind(self.session_id)
            .bind(status)
            .bind(cold_war_since)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// (relationship_status, cold_war_since) as stored.
        async fn relationship(&self) -> (String, Option<DateTime<Utc>>) {
            sqlx::query_as(
                "SELECT relationship_status, cold_war_since \
                   FROM engine.companion_affinity WHERE session_id = $1",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// The `context` of every `relationship` affinity event of the session.
        async fn relationship_events(&self) -> Vec<serde_json::Value> {
            sqlx::query_scalar(
                "SELECT e.context FROM engine.companion_affinity_events e \
                   JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                  WHERE a.session_id = $1 AND e.event_type = 'relationship' \
                  ORDER BY e.created_at",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// The `context` of every `life_choice` affinity event of the session.
        async fn drops(&self) -> Vec<serde_json::Value> {
            sqlx::query_scalar(
                "SELECT e.context FROM engine.companion_affinity_events e \
                   JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                  WHERE a.session_id = $1 AND e.event_type = 'life_choice'",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// (id, kind, event_key, session_id, started_at, ends_at, message_id)
        /// of the instance's events, oldest first.
        #[allow(clippy::type_complexity)]
        /// One event of `kind` under way from `started_at` to `ends_at`.
        async fn put(&self, kind: &str, started_at: DateTime<Utc>, ends_at: DateTime<Utc>) {
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $3, $4, $5)",
            )
            .bind(self.instance_id)
            .bind(self.session_id)
            .bind(kind)
            .bind(started_at)
            .bind(ends_at)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// When the event of `kind` ends.
        async fn ends_at(&self, kind: &str) -> DateTime<Utc> {
            self.events()
                .await
                .into_iter()
                .find(|e| e.1 == kind)
                .unwrap_or_else(|| panic!("no {kind}"))
                .5
        }

        async fn events(
            &self,
        ) -> Vec<(
            Uuid,
            String,
            String,
            Option<Uuid>,
            DateTime<Utc>,
            DateTime<Utc>,
            Option<Uuid>,
        )> {
            sqlx::query_as(
                "SELECT id, kind, event_key, session_id, started_at, ends_at, message_id \
                   FROM engine.persona_events WHERE instance_id = $1 \
                  ORDER BY started_at, id",
            )
            .bind(self.instance_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// Every assistant row of the session written as a life choice.
        async fn life_choice_rows(&self) -> Vec<(Uuid, String, serde_json::Value)> {
            sqlx::query_as(
                "SELECT id, content, metadata FROM engine.chat_messages \
                  WHERE session_id = $1 AND role = 'assistant' \
                    AND metadata->>'proactive' = 'life_choice'",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }
    }

    /// The last `user` turn of the companion request: the stage cue.
    fn last_user_turn(call: &serde_json::Value) -> serde_json::Value {
        let last = call["messages"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["role"], json!("user"));
        last["content"].clone()
    }

    /// A romantic accept costs nothing: no tier change, nothing written to the
    /// lines or the drop log; an accepted `propose` moves the status alone,
    /// with its one `relationship` event. She says yes-cue back and the
    /// response carries the relationship as it stands. Only `propose` places
    /// no event; `sleep_together`'s has its own test.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_romantic_accept_costs_nothing(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let repo = AffinityRepo { pool: &pool };

        for kind in ["sleep_together", "propose"] {
            let s = scene(&pool).await;
            s.set_status("dating", None).await;
            let choice = s.ask_kind(kind, recent(30)).await;
            let stored = repo.load(s.session_id).await.unwrap().expect("row");
            let events_before = s.affinity_event_count().await;
            let now = recent(0);

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Accept, now)
                .await
                .unwrap();

            assert_eq!(out.status, "accepted", "{kind}");
            if kind == "propose" {
                assert!(out.event.is_none(), "{kind}: no event");
                assert!(s.events().await.is_empty(), "{kind}: no persona event");
                assert_eq!(s.row(choice).await, ("accepted".into(), Some(now), None));
            } else {
                let (status, resolved_at, _) = s.row(choice).await;
                assert_eq!((status.as_str(), resolved_at), ("accepted", Some(now)));
            }
            // An accepted proposal's `relationship` event is the one row it adds.
            let moved = i64::from(kind == "propose");
            assert_eq!(
                s.affinity_event_count().await,
                events_before + moved,
                "{kind}"
            );
            assert!(s.drops().await.is_empty(), "{kind}");

            // The lines are untouched, `updated_at` included.
            let after = repo.load(s.session_id).await.unwrap().expect("row");
            assert_eq!(s.tiers().await, (3, 4), "{kind}");
            assert_eq!(s.axes().await, (0.45, 0.45, 0.70, 0.70), "{kind}");
            assert_eq!(after.updated_at, stored.updated_at, "{kind}");

            // The response is the relationship as it was, read the way every
            // snapshot is: decayed, endpoints refreshed; engaged after a
            // proposal.
            let mut expected = stored.clone();
            if kind == "propose" {
                expected.relationship.status = RelationshipStatus::Engaged;
            }
            expected.apply_time_decay();
            expected.refresh_endpoints(&state.config.affinity_tuning);
            assert_eq!(
                serde_json::to_value(&out.affinity).unwrap(),
                serde_json::to_value(AffinitySnapshot::from(expected)).unwrap(),
                "{kind}"
            );

            let said = out.message.expect("a reply");
            assert_eq!(said.content, "好呀。");
            assert_eq!(said.occasion, GreetingOccasion::LifeChoice);
            assert_eq!(s.life_choice_rows().await.len(), 1, "{kind}");
        }

        let c = calls(&mock).await;
        assert_eq!(c.len(), 2);
        assert_eq!(last_user_turn(&c[0]), json!(SLEEP_ACCEPT_CUE));
        assert_eq!(last_user_turn(&c[1]), json!(PROPOSE_ACCEPT_CUE));
    }

    /// A romantic accept ends the incident under way, whether it places an
    /// event (`sleep_together`) or nothing (`propose`); a background keeps
    /// running.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_romantic_accept_ends_the_incident_but_not_the_trip(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for kind in ["sleep_together", "propose"] {
            let s = scene(&pool).await;
            s.set_status("dating", None).await;
            let choice = s.ask_kind(kind, recent(30)).await;
            let now = recent(0);
            let trip_ends = now + Duration::days(1);
            s.put(
                "reading",
                now - Duration::minutes(20),
                now + Duration::minutes(100),
            )
            .await;
            s.put("short_trip", now - Duration::days(1), trip_ends)
                .await;

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Accept, now)
                .await
                .unwrap();

            match kind {
                "propose" => assert!(out.event.is_none(), "{kind}: nothing placed"),
                _ => assert_eq!(
                    serde_json::to_value(out.event.expect("the event")).unwrap()["kind"],
                    json!("having_sex_together"),
                    "{kind}"
                ),
            }
            assert_eq!(s.ends_at("reading").await, now, "{kind}: the incident ends");
            assert_eq!(
                s.ends_at("short_trip").await,
                trip_ends,
                "{kind}: the trip goes on"
            );
        }
    }

    /// A decline leaves the incident under way alone.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_sleep_together_leaves_the_incident(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        let now = recent(0);
        let reading_ends = now + Duration::minutes(100);
        s.put("reading", now - Duration::minutes(20), reading_ends)
            .await;

        s.respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(s.ends_at("reading").await, reading_ends);
    }

    /// A decline whose drop carries chemistry down a tier ends the intimate
    /// event under way since before the answer, after the answer commits.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_her_ask_during_a_free_dive_ends_it(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        let now = recent(0);
        s.put(
            "free_diving_together",
            now - Duration::minutes(10),
            now + Duration::minutes(20),
        )
        .await;

        s.respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(s.tiers().await, (3, 3), "chemistry fell a tier");
        let ends = s.ends_at("free_diving_together").await;
        assert!(ends >= now && ends <= Utc::now(), "{ends}");
    }

    /// A bath together is an incident too: going to bed ends it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_sleep_together_ends_a_bath_together(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        let now = recent(0);
        s.put(
            "bathing_together",
            now - Duration::minutes(10),
            now + Duration::minutes(20),
        )
        .await;

        s.respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(s.ends_at("bathing_together").await, now);
        let sex: Vec<_> = s
            .events()
            .await
            .into_iter()
            .filter(|e| e.1 == "having_sex_together")
            .collect();
        assert_eq!(sex.len(), 1, "{sex:?}");
        assert_eq!(sex[0].4, now, "it starts where the bath ends");
    }

    /// An accepted trip starts now, lasts two to three days and costs nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_trip_starts_it_and_costs_nothing(pool: PgPool) {
        let mock = companion_mock(Some("太好了！")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;
        let axes = s.axes().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(out.status, "accepted");
        let event = serde_json::to_value(out.event.expect("the trip")).unwrap();
        assert_eq!(event["kind"], json!("traveling_together"));
        assert_eq!(event["offline"], json!(false));
        let events = s.events().await;
        assert_eq!(events.len(), 1);
        let (id, kind, key, _, started_at, ends_at, message_id) = events[0].clone();
        assert_eq!(kind, "traveling_together");
        assert_eq!(key, format!("life_choice:{choice}:traveling_together"));
        assert_eq!(started_at, now);
        assert_eq!(message_id, None);
        let hours = (ends_at - started_at).num_hours();
        assert!((48..=72).contains(&hours), "{hours} hours");
        assert_eq!(
            s.row(choice).await,
            ("accepted".into(), Some(now), Some(id))
        );

        assert_eq!(s.axes().await, axes);
        assert_eq!(s.tiers().await, (3, 4));
        assert!(s.drops().await.is_empty());

        assert_eq!(out.message.expect("a reply").content, "太好了！");
        let span = crate::prompt::span_text(Duration::hours(hours));
        let cue = last_user_turn(&calls(&mock).await[0]);
        assert!(cue.as_str().unwrap().contains(&span), "{cue}");
    }

    /// The companion plus a scriptwriter for `traveling_together`.
    fn with_companion_and_scriptwriter(state: AppState, mock_uri: &str) -> AppState {
        let mut state = with_companion(state, mock_uri);
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_companion]\nmodel = \"companion\"\n{}",
                scriptwriter_on("traveling_together")
            ))
            .unwrap(),
        );
        state
    }

    /// Spec 2026-12-29-event-scriptwriter-design.md §6: the trip an accept
    /// starts gets its script after her answer, which the writer reads.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_ask_gets_its_script_once_she_answers(pool: PgPool) {
        let mock = companion_mock(Some("太好了！")).await;
        mount_scriptwriter(&mock).await;
        let state = with_companion_and_scriptwriter(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;

        s.respond(&state, choice, LifeChoiceAnswer::Accept, recent(0))
            .await
            .unwrap();

        assert_eq!(
            scripted_event(&pool).await,
            format!("life_choice:{choice}:traveling_together")
        );
        let sent = scriptwriter_payloads(&mock).await;
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("AI: 太好了！"), "{}", sent[0]);
    }

    /// The same on the streamed answer.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_streamed_accept_gets_its_script_once_she_answers(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(upstream_sse(&["太", "好了！"]))
            .mount(&mock)
            .await;
        mount_scriptwriter(&mock).await;
        let state = with_companion_and_scriptwriter(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;

        let resp = respond_stream_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            answer(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .unwrap();
        read_sse(resp).await;

        assert_eq!(
            scripted_event(&pool).await,
            format!("life_choice:{choice}:traveling_together")
        );
        let sent = scriptwriter_payloads(&mock).await;
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("AI: 太好了！"), "{}", sent[0]);
    }

    /// Her answer never stored, on either path: the trip stands without a
    /// script, and no writer is asked.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_ask_she_never_answers_gets_no_script(pool: PgPool) {
        let mock = companion_mock(None).await;
        mount_scriptwriter(&mock).await;
        let state = with_companion_and_scriptwriter(test_state(pool.clone()), &mock.uri());
        for streamed in [false, true] {
            let s = scene(&pool).await;
            let choice = s.ask_kind("travel_together", recent(30)).await;
            if streamed {
                let resp = respond_stream_at(
                    &state,
                    s.session_id,
                    choice,
                    s.user_id,
                    answer(LifeChoiceAnswer::Accept),
                    recent(0),
                )
                .await
                .unwrap();
                read_sse(resp).await;
            } else {
                let out = s
                    .respond(&state, choice, LifeChoiceAnswer::Accept, recent(0))
                    .await
                    .unwrap();
                assert!(out.message.is_none());
            }
            assert_eq!(s.events().await.len(), 1, "streamed={streamed}");
            assert_scriptwriter_calls(&mock, 0).await;
        }
        let scripts: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.persona_event_scripts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(scripts, 0);
    }

    /// The accept ends the incident under way, so her answer hears the meal
    /// and nothing of the incident's script.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_ask_that_places_a_together_kind_reads_no_displaced_script(pool: PgPool) {
        use crate::routes::companion::testutil::seed_scripted_event;
        let mock = companion_mock(Some("走吧！")).await;
        // The task needs a group for any script to be read.
        let state = with_companion_and_scriptwriter(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let now = recent(0);
        seed_scripted_event(
            &pool,
            s.session_id,
            "temp_work",
            (now - Duration::hours(1), now + Duration::hours(2)),
            "临时被叫回公司改标书",
            &["数据源是错的", "上司打电话来了"],
            &[now - Duration::minutes(40)],
        )
        .await;
        let choice = s.ask_kind("eat_together", recent(30)).await;

        s.respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        let asked = calls(&mock).await;
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0]["messages"][0]["role"], json!("system"));
        let system = asked[0]["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("- 正在经历：和对方一起吃饭"), "{system}");
        assert!(!system.contains("的经过"), "{system}");
        assert!(!system.contains("临时接到工作"), "{system}");
    }

    /// A user message that landed after the request began: her answer yields
    /// to it, so the trip stands without a script and no writer is asked.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_ask_gets_no_script_when_a_user_message_lands_first(pool: PgPool) {
        let mock = companion_mock(Some("太好了！")).await;
        mount_scriptwriter(&mock).await;
        let state = with_companion_and_scriptwriter(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '我先说', $2)",
        )
        .bind(s.session_id)
        .bind(recent(2))
        .execute(&pool)
        .await
        .unwrap();

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, recent(5))
            .await
            .unwrap();

        assert!(out.message.is_none());
        assert_eq!(s.events().await.len(), 1);
        assert_scriptwriter_calls(&mock, 0).await;
        // Her answer was generated; what stopped it is the insert.
        assert_eq!(calls(&mock).await.len(), 1);
        let scripts: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.persona_event_scripts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(scripts, 0);
    }

    /// Turning a trip down costs nothing: she is only disappointed.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_a_trip_costs_nothing(pool: PgPool) {
        let mock = companion_mock(Some("好吧。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;
        let axes = s.axes().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert!(out.event.is_none());
        assert!(s.events().await.is_empty());
        assert_eq!(s.row(choice).await, ("declined".into(), Some(now), None));
        assert_eq!(s.axes().await, axes);
        assert_eq!(s.tiers().await, (3, 4));
        assert!(s.drops().await.is_empty());
        assert_eq!(out.message.expect("a reply").content, "好吧。");
    }

    /// Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §10.2:
    /// bailed out, she is free: what she was doing ends, nothing starts and
    /// nothing in the relationship moves.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_bail_ends_the_incident_and_places_nothing(pool: PgPool) {
        let mock = companion_mock(Some("谢谢你来接我。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bail_out", recent(30)).await;
        let axes = s.axes().await;
        let now = recent(0);
        s.put(
            "police_encounter",
            now - Duration::minutes(20),
            now + Duration::minutes(10),
        )
        .await;

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(out.status, "accepted");
        assert!(out.event.is_none());
        let events = s.events().await;
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].1, "police_encounter");
        assert_eq!(events[0].5, now, "the incident ends at the answer");
        assert_eq!(s.row(choice).await, ("accepted".into(), Some(now), None));
        assert_eq!(s.axes().await, axes);
        assert_eq!(s.tiers().await, (3, 4));
        assert!(s.drops().await.is_empty());
        assert_eq!(out.message.expect("a reply").content, "谢谢你来接我。");
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方答应保释你，你被放出来了。）")
        );
    }

    /// §10.2, §10.3: not bailed out, she is taken away for twelve hours from
    /// the answer, out of reach; the incident under way ends, the choice
    /// links to the new event, and nothing in the relationship moves.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_bail_takes_her_away_for_twelve_hours(pool: PgPool) {
        let mock = companion_mock(Some("……那我走了。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bail_out", recent(30)).await;
        let axes = s.axes().await;
        let now = recent(0);
        s.put(
            "police_encounter",
            now - Duration::minutes(20),
            now + Duration::minutes(10),
        )
        .await;

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        let event = serde_json::to_value(out.event.expect("taken away")).unwrap();
        assert_eq!(event["kind"], json!("taken_away"));
        assert_eq!(event["offline"], json!(true));
        let events = s.events().await;
        assert_eq!(events.len(), 2, "{events:?}");
        let police = events
            .iter()
            .find(|e| e.1 == "police_encounter")
            .expect("the police event");
        assert_eq!(police.5, now, "it ends at the answer");
        let (id, _, key, _, started_at, ends_at, message_id) = events
            .iter()
            .find(|e| e.1 == "taken_away")
            .expect("taken away")
            .clone();
        assert_eq!(key, format!("life_choice:{choice}:taken_away"));
        assert_eq!(started_at, now);
        assert_eq!(ends_at - started_at, Duration::hours(12));
        assert_eq!(message_id, None);
        assert_eq!(
            s.row(choice).await,
            ("declined".into(), Some(now), Some(id))
        );
        assert_eq!(s.axes().await, axes);
        assert_eq!(s.tiers().await, (3, 4));
        assert!(s.drops().await.is_empty());
        assert_eq!(out.message.expect("a reply").content, "……那我走了。");
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方没有保释你。你被带走了，要关上十二个小时，这段时间你联系不上对方。）")
        );
    }

    /// Spec 2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-
    /// design.md §4: an accepted meal places 30 minutes of eating together now,
    /// costs nothing and feeds her nothing: no user row, so no need moves and
    /// nothing lingers.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_meal_places_eating_together_for_thirty_minutes(pool: PgPool) {
        let mock = companion_mock(Some("走吧！")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("eat_together", recent(30)).await;
        let axes = s.axes().await;
        let user_rows = s.user_rows().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(out.status, "accepted");
        let event = serde_json::to_value(out.event.expect("the meal")).unwrap();
        assert_eq!(event["kind"], json!("eating_together"));
        let events = s.events().await;
        assert_eq!(events.len(), 1);
        let (id, kind, key, _, started_at, ends_at, _) = events[0].clone();
        assert_eq!(kind, "eating_together");
        assert_eq!(key, format!("life_choice:{choice}:eating_together"));
        assert_eq!(started_at, now);
        assert_eq!(ends_at - started_at, Duration::minutes(30));
        assert_eq!(
            s.row(choice).await,
            ("accepted".into(), Some(now), Some(id))
        );
        assert_eq!(s.axes().await, axes);
        assert!(s.drops().await.is_empty());
        assert_eq!(s.user_rows().await, user_rows, "nothing taken");
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方答应了和你一起吃饭，你们现在坐下来一起吃。）")
        );
    }

    /// Spec 2026-12-08-card-v1-6 §4.1: an accepted formal dinner places it now
    /// and costs nothing; its cooldown is 30 minutes (spec 2026-12-28-
    /// together-events-as-a-cooldown-design.md §5).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_formal_dinner_places_it_for_thirty_minutes(pool: PgPool) {
        let mock = companion_mock(Some("我去换衣服。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("formal_dinner", recent(30)).await;
        let axes = s.axes().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        let event = serde_json::to_value(out.event.expect("the dinner")).unwrap();
        assert_eq!(event["kind"], json!("formal_dinner_together"));
        let events = s.events().await;
        assert_eq!(events.len(), 1);
        let (id, kind, _, _, started_at, ends_at, _) = events[0].clone();
        assert_eq!(kind, "formal_dinner_together");
        assert_eq!(started_at, now);
        assert_eq!(ends_at - started_at, Duration::minutes(30));
        assert_eq!(
            s.row(choice).await,
            ("accepted".into(), Some(now), Some(id))
        );
        assert_eq!(s.axes().await, axes);
        assert!(s.drops().await.is_empty());
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方答应了和你一起吃正式大餐，你们现在已经入座。）")
        );
    }

    /// Spec 2026-12-08-card-v1-6 §4: a decline of either costs nothing,
    /// the formal dinner included, though a declined bed, falling asleep
    /// together, confession or proposal costs chemistry.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_a_meal_or_a_formal_dinner_costs_nothing(pool: PgPool) {
        let mock = companion_mock(Some("好吧。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (kind, cue) in [
            ("eat_together", "（对方没有答应和你一起吃饭，你有点失落。）"),
            (
                "formal_dinner",
                "（对方没有答应和你一起吃正式大餐，你有点失落。）",
            ),
        ] {
            let s = scene(&pool).await;
            let choice = s.ask_kind(kind, recent(30)).await;
            let axes = s.axes().await;
            let now = recent(0);
            let before = calls(&mock).await.len();

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Decline, now)
                .await
                .unwrap();

            assert_eq!(out.status, "declined", "{kind}");
            assert!(out.event.is_none(), "{kind}");
            assert!(s.events().await.is_empty(), "{kind}");
            assert_eq!(s.axes().await, axes, "{kind}");
            assert!(s.drops().await.is_empty(), "{kind}");
            assert_eq!(
                last_user_turn(&calls(&mock).await[before]),
                json!(cue),
                "{kind}"
            );
        }
    }

    /// An accepted meal ends a together event under way, as every accept
    /// that places one does; the trip she is on goes on under either.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_meal_ends_a_together_event_but_not_the_trip(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (kind, placed) in [
            ("eat_together", "eating_together"),
            ("formal_dinner", "formal_dinner_together"),
        ] {
            let s = scene(&pool).await;
            let choice = s.ask_kind(kind, recent(30)).await;
            let now = recent(0);
            let trip_ends = now + Duration::days(1);
            s.put(
                "eating_hotpot_together",
                now - Duration::minutes(20),
                now + Duration::minutes(40),
            )
            .await;
            s.put("traveling_together", now - Duration::days(1), trip_ends)
                .await;

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Accept, now)
                .await
                .unwrap();

            assert_eq!(
                serde_json::to_value(out.event.expect("the meal")).unwrap()["kind"],
                json!(placed),
                "{kind}"
            );
            assert_eq!(
                s.ends_at("eating_hotpot_together").await,
                now,
                "{kind}: the hot pot ends"
            );
            assert_eq!(
                s.ends_at("traveling_together").await,
                trip_ends,
                "{kind}: the trip goes on"
            );
        }
    }

    /// An accepted bath places a 30-minute shower or bath together, one or
    /// the other at even odds, and costs nothing; her reply's cue names the
    /// one placed.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_bath_places_a_shower_or_a_bath(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let mut seen = std::collections::BTreeSet::new();
        // Both kinds turn up within 64 accepts but for a 2^-63 chance.
        for _ in 0..64 {
            let s = scene(&pool).await;
            let choice = s.ask_kind("bathe_together", recent(30)).await;
            let axes = s.axes().await;
            let now = recent(0);

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Accept, now)
                .await
                .unwrap();

            assert_eq!(out.status, "accepted");
            let event = serde_json::to_value(out.event.expect("the event")).unwrap();
            assert_eq!(event["offline"], json!(false));
            let events = s.events().await;
            assert_eq!(events.len(), 1);
            let (id, kind, key, _, started_at, ends_at, _) = events[0].clone();
            assert_eq!(event["kind"], json!(kind));
            assert_eq!(key, format!("life_choice:{choice}:{kind}"));
            assert_eq!(started_at, now);
            assert_eq!(ends_at - started_at, Duration::minutes(30));
            assert_eq!(
                s.row(choice).await,
                ("accepted".into(), Some(now), Some(id))
            );
            assert_eq!(s.axes().await, axes);
            assert!(s.drops().await.is_empty());
            let cue = match kind.as_str() {
                "bathing_together" => "（对方答应了和你一起洗澡，你们现在一起泡在浴缸里。）",
                "showering_together" => "（对方答应了和你一起洗澡，你们现在一起站在花洒下。）",
                other => panic!("a bath accept placed {other}"),
            };
            let c = calls(&mock).await;
            assert_eq!(last_user_turn(c.last().unwrap()), json!(cue), "{kind}");
            seen.insert(kind);
            if seen.len() == 2 {
                break;
            }
        }
        assert_eq!(seen.len(), 2, "both a shower and a bath: {seen:?}");
    }

    /// An accepted invitation to bed places `having_sex_together`, as the
    /// user's accepted `sex_together` does: 30 minutes from now, linked to the
    /// choice and returned as `event`. Her reply reads it as under way, and the
    /// draw no longer reads her as a virgin.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_sleep_together_places_having_sex_together(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(out.status, "accepted");
        let event = serde_json::to_value(out.event.expect("the event")).unwrap();
        assert_eq!(event["kind"], json!("having_sex_together"));
        assert_eq!(event["offline"], json!(false));
        let events = s.events().await;
        assert_eq!(events.len(), 1, "{events:?}");
        let (id, kind, key, _, started_at, ends_at, message_id) = events[0].clone();
        assert_eq!(kind, "having_sex_together");
        assert_eq!(key, format!("life_choice:{choice}:having_sex_together"));
        assert_eq!(started_at, now);
        assert_eq!(ends_at - started_at, Duration::minutes(30));
        assert_eq!(message_id, None);
        assert_eq!(
            s.row(choice).await,
            ("accepted".into(), Some(now), Some(id))
        );
        assert!(EventRepo { pool: &pool }
            .ever(s.instance_id, &EventKind::SEX)
            .await
            .unwrap());

        let c = calls(&mock).await;
        assert_eq!(last_user_turn(&c[0]), json!(SLEEP_ACCEPT_CUE));
        assert!(
            c[0].to_string().contains("和对方上床"),
            "her reply reads the event as under way"
        );
    }

    /// Turning the bath down costs nothing: no line moves, no tier falls,
    /// nothing is placed; her reply reads the same decline cue.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_a_bath_costs_nothing(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bathe_together", recent(30)).await;
        let axes = s.axes().await;
        let tiers = s.tiers().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert!(out.event.is_none());
        assert!(s.events().await.is_empty());
        assert_eq!(s.axes().await, axes, "no line moved");
        assert_eq!(s.tiers().await, tiers, "no tier fell");
        assert_eq!(tiers, (3, 4));
        assert_eq!(
            (out.affinity.bond_tier, out.affinity.chem_tier),
            (3, 4),
            "the response shows no fall"
        );
        assert!(s.drops().await.is_empty());
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方没有答应和你一起洗澡，你有点失落。）")
        );
    }

    /// A declined bath ends no sex together under way: no tier fell.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_declined_bath_leaves_the_sex_under_way(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let now = recent(0);
        let sex_ends = now + Duration::minutes(35);
        s.put("having_sex_together", now - Duration::minutes(25), sex_ends)
            .await;
        let choice = s.ask_kind("bathe_together", recent(5)).await;

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert_eq!(s.tiers().await, (3, 4), "chemistry kept its tier");
        let stored = s.ends_at("having_sex_together").await;
        assert_eq!(stored, sex_ends, "the sex goes on");
        assert!(stored > Utc::now());
    }

    /// Her offer to step the bath under way up (spec
    /// 2026-12-22-body-wash-and-hot-tub-together-design.md §4).
    struct StepUp {
        offer: &'static str,
        /// The kind under way when she asks, and the one an accept places.
        under_way: &'static str,
        placed: &'static str,
        /// What she is doing once it is placed.
        doing: &'static str,
        yes: &'static str,
        no: &'static str,
    }

    const BODY_WASH: StepUp = StepUp {
        offer: "body_wash_together",
        under_way: "showering_together",
        placed: "body_washing_together",
        doing: "和对方一起洗泡泡浴，用身体帮彼此搓洗",
        yes: "（对方答应了，你现在用自己的身体帮对方打泡沫、搓洗。）",
        no: "（对方没有答应，你们继续一起淋浴。）",
    };
    const HOT_TUB: StepUp = StepUp {
        offer: "hot_tub_together",
        under_way: "bathing_together",
        placed: "hot_tub_together",
        doing: "和对方一起泡按摩浴缸",
        yes: "（对方答应了，你们现在一起泡在按摩浴缸的水流里。）",
        no: "（对方没有答应，你们继续一起泡澡。）",
    };

    impl Scene {
        /// The shower or bath 12 minutes in, with her offer 5 minutes old;
        /// returns the choice.
        async fn offer(&self, step: &StepUp) -> Uuid {
            let started = recent(12);
            self.put(step.under_way, started, started + Duration::minutes(30))
                .await;
            self.ask_kind(step.offer, recent(5)).await
        }
    }

    /// An accepted offer starts the step-up now for 30 minutes and ends what
    /// was under way, at no cost; her reply reads the yes.
    async fn accept_steps_up(pool: &PgPool, step: StepUp) {
        let mock = companion_mock(Some("来吧。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(pool).await;
        let choice = s.offer(&step).await;
        let axes = s.axes().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(out.status, "accepted");
        let event = serde_json::to_value(out.event.expect("the step-up")).unwrap();
        assert_eq!(event["kind"], json!(step.placed));
        assert_eq!(event["offline"], json!(false));
        let events = s.events().await;
        assert_eq!(events.len(), 2, "{events:?}");
        let (id, kind, key, _, started_at, ends_at, _) = events[1].clone();
        assert_eq!(kind, step.placed);
        assert_eq!(key, format!("life_choice:{choice}:{kind}"));
        assert_eq!(started_at, now);
        assert_eq!(ends_at - started_at, Duration::minutes(30));
        assert_eq!(s.ends_at(step.under_way).await, now, "it ends");
        assert_eq!(
            s.row(choice).await,
            ("accepted".into(), Some(now), Some(id))
        );
        assert_eq!(s.axes().await, axes);
        assert_eq!(s.tiers().await, (3, 4));
        assert!(s.drops().await.is_empty());
        let c = calls(&mock).await;
        assert_eq!(c.len(), 1);
        assert_eq!(last_user_turn(&c[0]), json!(step.yes));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_her_body_wash_offer_replaces_the_shower(pool: PgPool) {
        accept_steps_up(&pool, BODY_WASH).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_her_hot_tub_offer_replaces_the_bath(pool: PgPool) {
        accept_steps_up(&pool, HOT_TUB).await;
    }

    /// A no moves no line and places nothing, and the shower or bath keeps its
    /// stored end.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_her_offer_costs_nothing_and_the_bath_goes_on(pool: PgPool) {
        let mock = companion_mock(Some("好吧。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for step in [BODY_WASH, HOT_TUB] {
            let s = scene(&pool).await;
            let choice = s.offer(&step).await;
            let axes = s.axes().await;
            let events = s.events().await;
            let now = recent(0);

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Decline, now)
                .await
                .unwrap();

            assert_eq!(out.status, "declined", "{}", step.offer);
            assert!(out.event.is_none(), "{}", step.offer);
            assert_eq!(s.events().await, events, "{}", step.offer);
            assert_eq!(
                s.row(choice).await,
                ("declined".into(), Some(now), None),
                "{}",
                step.offer
            );
            assert_eq!(s.axes().await, axes, "{}", step.offer);
            assert_eq!(s.tiers().await, (3, 4), "{}", step.offer);
            assert!(s.drops().await.is_empty(), "{}", step.offer);
            assert_eq!(
                last_user_turn(calls(&mock).await.last().unwrap()),
                json!(step.no)
            );
        }
    }

    /// A no once the shower or bath her offer steps up from is not what she
    /// is doing: it ended, something else is under way, or the other of the
    /// two is. Her cue does not say it goes on, and nothing else changes.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_no_after_the_bath_is_over_does_not_say_it_goes_on(pool: PgPool) {
        let mock = companion_mock(Some("好吧。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (step, other_bath) in [
            (BODY_WASH, HOT_TUB.under_way),
            (HOT_TUB, BODY_WASH.under_way),
        ] {
            for since in [None, Some("eating_hotpot_together"), Some(other_bath)] {
                let s = scene(&pool).await;
                let ended = recent(10);
                s.put(step.under_way, ended - Duration::minutes(30), ended)
                    .await;
                if let Some(kind) = since {
                    s.put(kind, recent(5), recent(-25)).await;
                }
                let choice = s.ask_kind(step.offer, recent(20)).await;
                let axes = s.axes().await;
                let events = s.events().await;

                let out = s
                    .respond(&state, choice, LifeChoiceAnswer::Decline, recent(0))
                    .await
                    .unwrap();

                let case = format!("{} during {since:?}", step.offer);
                assert_eq!(out.status, "declined", "{case}");
                assert!(out.event.is_none(), "{case}");
                assert_eq!(
                    last_user_turn(calls(&mock).await.last().unwrap()),
                    json!("（对方没有答应。）"),
                    "{case}"
                );
                assert_eq!(s.events().await, events, "{case}");
                assert_eq!(s.axes().await, axes, "{case}");
                assert_eq!(s.tiers().await, (3, 4), "{case}");
                assert!(s.drops().await.is_empty(), "{case}");
            }
        }
    }

    /// The answer is committed before what she is doing is read for the cue:
    /// a failed read leaves it standing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_no_stands_when_what_she_is_doing_cannot_be_read(pool: PgPool) {
        let mock = companion_mock(Some("好吧。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.offer(&BODY_WASH).await;
        sqlx::query("ALTER TABLE engine.persona_events RENAME TO persona_events_gone")
            .execute(&pool)
            .await
            .unwrap();

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, recent(0))
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert_eq!(s.row(choice).await.0, "declined");
    }

    /// The offer outlives the shower or bath it was made in: a yes still
    /// starts the step-up, and a no changes nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_offer_answered_after_the_bath_ended_still_starts_the_step_up(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for step in [BODY_WASH, HOT_TUB] {
            for response in [LifeChoiceAnswer::Accept, LifeChoiceAnswer::Decline] {
                let s = scene(&pool).await;
                let ended = recent(10);
                s.put(step.under_way, ended - Duration::minutes(30), ended)
                    .await;
                let choice = s.ask_kind(step.offer, recent(20)).await;
                let now = recent(0);

                let out = s.respond(&state, choice, response, now).await.unwrap();

                let events = s.events().await;
                if response == LifeChoiceAnswer::Accept {
                    assert!(out.event.is_some(), "{}", step.offer);
                    assert_eq!(events.len(), 2, "{events:?}");
                    assert_eq!(events[1].1, step.placed);
                    assert_eq!(events[1].4, now);
                    assert_eq!(events[1].5, now + Duration::minutes(30));
                } else {
                    assert!(out.event.is_none(), "{}", step.offer);
                    assert_eq!(events.len(), 1, "{events:?}");
                }
                assert_eq!(s.ends_at(step.under_way).await, ended, "{}", step.offer);
            }
        }
    }

    /// Declining the invitation costs chemistry one tier and nothing else:
    /// the bond line keeps its axes, to the bit.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_sleep_together_drops_chemistry_only(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        let (trust, intrigue, intimacy, tension) = s.axes().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert!(out.event.is_none());
        assert!(s.events().await.is_empty());
        assert_eq!(s.row(choice).await, ("declined".into(), Some(now), None));
        let (t, i, m, n) = s.axes().await;
        assert_eq!((t, i), (trust, intrigue), "the bond axes did not move");
        assert!(m < intimacy && n < tension, "chemistry fell");
        assert_eq!(
            s.tiers().await,
            (3, 3),
            "chemistry one tier lower, bond kept"
        );
        assert_eq!((out.affinity.bond_tier, out.affinity.chem_tier), (3, 3));
        assert_eq!(
            s.drops().await,
            vec![json!({"life_choice": "decline", "choice_id": choice})]
        );

        assert_eq!(out.message.expect("a reply").content, HURT);
        let c = calls(&mock).await;
        assert_eq!(c.len(), 1);
        assert_eq!(last_user_turn(&c[0]), json!(SLEEP_DECLINE_CUE));
    }

    /// Declining a proposal costs what v1's decline costs: both lines, one
    /// tier each.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_a_proposal_drops_both_lines(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        s.set_status("dating", None).await;
        let choice = s.ask_kind("propose", recent(30)).await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert!(out.event.is_none());
        assert!(s.events().await.is_empty());
        assert_eq!(s.row(choice).await, ("declined".into(), Some(now), None));
        assert_eq!(s.tiers().await, (2, 3));
        assert_eq!((out.affinity.bond_tier, out.affinity.chem_tier), (2, 3));
        assert_eq!(
            s.drops().await,
            vec![json!({"life_choice": "decline", "choice_id": choice})]
        );
        assert_eq!(out.message.expect("a reply").content, HURT);
        let c = calls(&mock).await;
        assert_eq!(c.len(), 1);
        assert_eq!(last_user_turn(&c[0]), json!(PROPOSE_DECLINE_CUE));
    }

    /// Spec 2026-11-23-affinity-50 §6.2: an accepted confession moves the
    /// status by where it stood, ends the incident under way and costs
    /// nothing; the move is one `relationship` event naming the choice.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_confession_moves_the_status(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (from, to) in [
            ("none", "dating"),
            ("ex", "dating"),
            ("partner", "fwb"),
            ("peer", "situationship"),
        ] {
            let s = scene(&pool).await;
            s.set_status(from, None).await;
            let choice = s.ask_kind("confess", recent(30)).await;
            let now = recent(0);
            s.put(
                "reading",
                now - Duration::minutes(20),
                now + Duration::minutes(100),
            )
            .await;

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Accept, now)
                .await
                .unwrap();

            assert_eq!(out.status, "accepted", "{from}");
            assert!(out.event.is_none(), "{from}: nothing placed");
            assert_eq!(
                s.row(choice).await,
                ("accepted".into(), Some(now), None),
                "{from}"
            );
            assert_eq!(s.relationship().await, (to.to_string(), None), "{from}");
            assert_eq!(
                s.relationship_events().await,
                vec![json!({"from": from, "to": to, "choice_id": choice})],
                "{from}"
            );
            assert!(s.drops().await.is_empty(), "{from}: nothing drops");
            assert_eq!(s.tiers().await, (3, 4), "{from}");
            assert_eq!(s.ends_at("reading").await, now, "{from}: the incident ends");
            assert_eq!(out.affinity.relationship_status, to, "{from}");
            assert!(!out.affinity.cold_war, "{from}");
        }
        let c = calls(&mock).await;
        assert_eq!(c.len(), 4);
        for call in &c {
            assert_eq!(last_user_turn(call), json!("（对方答应了你的告白。）"));
        }
    }

    /// A confession accepted from `none` through the JSON handler while her
    /// reply comes back as `reply` (`None`: the provider fails). Her reply is
    /// the last step and cannot undo the answer: still a 200 with
    /// `message: null`, and the status move stands with its one event.
    async fn confession_kept_without_her_reply(pool: &PgPool, reply: Option<&str>) {
        let mock = companion_mock(reply).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(pool).await;
        let choice = s.ask_kind("confess", recent(30)).await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .expect("still a success");

        assert_eq!(out.status, "accepted");
        assert!(out.message.is_none(), "she could not speak");
        assert_eq!(calls(&mock).await.len(), 1, "she was asked");
        assert_eq!(s.row(choice).await, ("accepted".into(), Some(now), None));
        assert_eq!(s.relationship().await, ("dating".into(), None));
        assert_eq!(
            s.relationship_events().await,
            vec![json!({"from": "none", "to": "dating", "choice_id": choice})]
        );
        assert_eq!(out.affinity.relationship_status, "dating");
        assert!(s.life_choice_rows().await.is_empty(), "no message row");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_reply_keeps_the_confession(pool: PgPool) {
        confession_kept_without_her_reply(&pool, None).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_reply_keeps_the_confession(pool: PgPool) {
        confession_kept_without_her_reply(&pool, Some("  ")).await;
    }

    /// A declined confession keeps the status and costs chemistry one tier,
    /// as a declined night together does.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_a_confession_keeps_the_status_and_drops_chemistry(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        s.set_status("peer", None).await;
        let choice = s.ask_kind("confess", recent(30)).await;
        let (trust, intrigue, _, _) = s.axes().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert!(out.event.is_none());
        assert_eq!(s.row(choice).await, ("declined".into(), Some(now), None));
        let (t, i, _, _) = s.axes().await;
        assert_eq!((t, i), (trust, intrigue), "the bond axes did not move");
        assert_eq!(s.tiers().await, (3, 3), "chemistry one tier lower");
        assert_eq!(
            s.drops().await,
            vec![json!({"life_choice": "decline", "choice_id": choice})]
        );
        assert_eq!(s.relationship().await, ("peer".into(), None));
        assert!(s.relationship_events().await.is_empty());
        assert_eq!(out.affinity.relationship_status, "peer");
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方拒绝了你的告白，你心里很难受。）")
        );
    }

    /// An accepted partnership makes them partners, ends the incident under
    /// way and costs nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_partnership_makes_them_partners(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("partner_up", recent(30)).await;
        let axes = s.axes().await;
        let now = recent(0);
        s.put(
            "reading",
            now - Duration::minutes(20),
            now + Duration::minutes(100),
        )
        .await;

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(out.status, "accepted");
        assert!(out.event.is_none());
        assert_eq!(s.relationship().await, ("partner".into(), None));
        assert_eq!(
            s.relationship_events().await,
            vec![json!({"from": "none", "to": "partner", "choice_id": choice})]
        );
        assert_eq!(s.axes().await, axes);
        assert!(s.drops().await.is_empty());
        assert_eq!(s.ends_at("reading").await, now, "the incident ends");
        assert_eq!(out.affinity.relationship_status, "partner");
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方答应了和你结成伙伴。）")
        );
    }

    /// A declined partnership makes them peers and drops nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_a_partnership_makes_them_peers_without_a_drop(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("partner_up", recent(30)).await;
        let axes = s.axes().await;
        let now = recent(0);

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert!(out.event.is_none());
        assert_eq!(s.row(choice).await, ("declined".into(), Some(now), None));
        assert_eq!(s.axes().await, axes);
        assert_eq!(s.tiers().await, (3, 4), "both lines kept");
        assert!(s.drops().await.is_empty());
        assert_eq!(s.relationship().await, ("peer".into(), None));
        assert_eq!(
            s.relationship_events().await,
            vec![json!({"from": "none", "to": "peer", "choice_id": choice})]
        );
        assert_eq!(out.affinity.relationship_status, "peer");
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方没有答应和你结成伙伴，你有点失落。）")
        );
    }

    /// An accepted break-up makes an ex and ends the cold war; it lands
    /// chemistry in tier −1 on the status write (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §2), with no drop event of its own, and leaves what she was doing
    /// alone.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_break_up_makes_an_ex_and_ends_the_cold_war(pool: PgPool) {
        let mock = companion_mock(Some("好。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        s.set_status("dating", Some(recent(60))).await;
        let choice = s.ask_kind("break_up", recent(30)).await;
        let now = recent(0);
        let reading_ends = now + Duration::minutes(100);
        s.put("reading", now - Duration::minutes(20), reading_ends)
            .await;

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(out.status, "accepted");
        assert!(out.event.is_none());
        assert_eq!(s.row(choice).await, ("accepted".into(), Some(now), None));
        assert_eq!(s.relationship().await, ("ex".into(), None));
        assert_eq!(
            s.relationship_events().await,
            vec![json!({"from": "dating", "to": "ex", "cold_war": "ended", "choice_id": choice})]
        );
        assert_eq!(s.tiers().await, (3, -1));
        assert_eq!(s.axes().await, (0.45, 0.45, -0.075, -0.075));
        assert!(s.drops().await.is_empty());
        assert_eq!(s.ends_at("reading").await, reading_ends);
        assert_eq!(out.affinity.relationship_status, "ex");
        assert!(!out.affinity.cold_war);
        assert_eq!(out.affinity.chem_tier, -1);
        assert_eq!(
            out.affinity.composed_relation.as_deref(),
            Some("amicable_ex")
        );
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方同意了分手。）")
        );
    }

    /// The state the break-up's `relationship` event carries: the chemistry
    /// tier before and after, and the chemistry line's delta.
    async fn break_up_event(s: &Scene) -> (serde_json::Value, serde_json::Value, f64) {
        sqlx::query_as(
            "SELECT e.state_before->'chem_tier', e.state_after->'chem_tier', \
                    (e.effective_line_deltas->>'chemistry')::float8 \
               FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity a ON a.id = e.affinity_id \
              WHERE a.session_id = $1 AND e.event_type = 'relationship' \
                AND e.context->>'to' = 'ex'",
        )
        .bind(s.session_id)
        .fetch_one(&s.pool)
        .await
        .unwrap()
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §2: from every breakable status, chemistry at tiers 5, 3 and 1 lands
    /// at −0.075 on both axes, bond stays, and the one event carries it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_break_up_lands_chemistry_in_tier_minus_one(pool: PgPool) {
        let mock = companion_mock(Some("好。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for status in ["dating", "partner", "fwb", "situationship", "engaged"] {
            for (chemistry, tier) in [(0.95, 5), (0.5, 3), (0.1, 1)] {
                let s = scene(&pool).await;
                s.set_status(status, None).await;
                s.set_chemistry(chemistry).await;
                let choice = s.ask_kind("break_up", recent(30)).await;

                let out = s
                    .respond(&state, choice, LifeChoiceAnswer::Accept, recent(0))
                    .await
                    .unwrap();

                let what = format!("{status} from tier {tier}");
                assert_eq!(s.relationship().await, ("ex".into(), None), "{what}");
                assert_eq!(s.axes().await, (0.45, 0.45, -0.075, -0.075), "{what}");
                assert_eq!(s.tiers().await, (3, -1), "{what}");
                assert_eq!(s.affinity_event_count().await, 1, "{what}");
                let (before, after, delta) = break_up_event(&s).await;
                assert_eq!((before, after), (json!(tier), json!(-1)), "{what}");
                assert!((delta - (-0.075 - chemistry)).abs() < 1e-9, "{what}");
                assert_eq!(out.affinity.chem_tier, -1, "{what}");
                assert_eq!(out.affinity.bond_tier, 3, "{what}");
                assert_eq!(out.affinity.intimacy, -0.075, "{what}");
            }
        }
    }

    /// A chemistry score already below zero stays where it is: a break-up
    /// never raises it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_break_up_leaves_chemistry_below_zero_alone(pool: PgPool) {
        let mock = companion_mock(Some("好。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (chemistry, tier) in [(-0.02, -1), (-0.25, -2)] {
            let s = scene(&pool).await;
            s.set_status("dating", None).await;
            s.set_chemistry(chemistry).await;
            let choice = s.ask_kind("break_up", recent(30)).await;

            s.respond(&state, choice, LifeChoiceAnswer::Accept, recent(0))
                .await
                .unwrap();

            assert_eq!(s.relationship().await, ("ex".into(), None));
            assert_eq!(s.axes().await, (0.45, 0.45, chemistry, chemistry));
            let (before, after, delta) = break_up_event(&s).await;
            assert_eq!((before, after, delta), (json!(tier), json!(tier), 0.0));
        }
    }

    /// An accepted break-up that carries the felt chemistry tier down ends
    /// an intimate event of hers under way since before the answer; one that
    /// starts at tier 1 or below zero is no felt fall and ends none.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_break_up_ends_an_intimate_event_when_chemistry_fell(pool: PgPool) {
        let mock = companion_mock(Some("好。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (chemistry, ended) in [(0.70, true), (0.1, false), (-0.2, false)] {
            let s = scene(&pool).await;
            s.set_status("dating", None).await;
            s.set_chemistry(chemistry).await;
            let choice = s.ask_kind("break_up", recent(30)).await;
            let now = recent(0);
            let (dip_ends, reading_ends) =
                (now + Duration::minutes(20), now + Duration::minutes(100));
            s.put(
                "free_diving_together",
                now - Duration::minutes(10),
                dip_ends,
            )
            .await;
            s.put("reading", now - Duration::minutes(20), reading_ends)
                .await;

            s.respond(&state, choice, LifeChoiceAnswer::Accept, now)
                .await
                .unwrap();

            let ends = s.ends_at("free_diving_together").await;
            if ended {
                assert!(ends >= now && ends <= Utc::now(), "{chemistry}: {ends}");
            } else {
                assert_eq!(ends, dip_ends, "{chemistry}");
            }
            assert_eq!(s.ends_at("reading").await, reading_ends, "{chemistry}");
        }
    }

    /// A refused break-up keeps the status and the cold war: one starts now
    /// when none was on, one under way keeps its start. Nothing drops.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn declining_a_break_up_starts_a_cold_war(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let earlier = recent(60);
        for under_way in [None, Some(earlier)] {
            let s = scene(&pool).await;
            s.set_status("dating", under_way).await;
            let choice = s.ask_kind("break_up", recent(30)).await;
            let now = recent(0);

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Decline, now)
                .await
                .unwrap();

            assert_eq!(out.status, "declined", "{under_way:?}");
            assert!(out.event.is_none());
            assert_eq!(s.row(choice).await, ("declined".into(), Some(now), None));
            let since = under_way.unwrap_or(now);
            assert_eq!(s.relationship().await, ("dating".into(), Some(since)));
            let events = match under_way {
                None => vec![json!({
                    "from": "dating", "to": "dating", "cold_war": "entered", "choice_id": choice
                })],
                Some(_) => vec![],
            };
            assert_eq!(s.relationship_events().await, events, "{under_way:?}");
            assert_eq!(s.tiers().await, (3, 4), "{under_way:?}");
            assert!(s.drops().await.is_empty(), "{under_way:?}");
            assert_eq!(out.affinity.relationship_status, "dating");
            assert!(out.affinity.cold_war, "{under_way:?}");
        }
        assert_eq!(calls(&mock).await.len(), 2, "she spoke after each answer");
        for call in &calls(&mock).await {
            assert_eq!(
                last_user_turn(call),
                json!("（对方不同意分手，你们还在冷战。）")
            );
        }
    }

    /// An accepted proposal makes a couple engaged and costs nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_proposal_makes_them_engaged(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for from in ["dating", "fwb", "situationship"] {
            let s = scene(&pool).await;
            s.set_status(from, None).await;
            let choice = s.ask_kind("propose", recent(30)).await;
            let now = recent(0);

            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Accept, now)
                .await
                .unwrap();

            assert_eq!(out.status, "accepted", "{from}");
            assert_eq!(s.relationship().await, ("engaged".into(), None), "{from}");
            assert_eq!(
                s.relationship_events().await,
                vec![json!({"from": from, "to": "engaged", "choice_id": choice})],
                "{from}"
            );
            assert_eq!(s.tiers().await, (3, 4), "{from}");
            assert!(s.drops().await.is_empty(), "{from}");
            assert_eq!(out.affinity.relationship_status, "engaged", "{from}");
        }
    }

    /// Spec 2026-11-23-affinity-50 §7.2: an answer that arrives once the
    /// status is no longer one the kind is asked from is closed, and the
    /// whole answer is undone, the cap on the incident under way included.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_answer_after_the_status_moved_is_409(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        s.set_status("dating", None).await;
        let choice = s.ask_kind("propose", recent(30)).await;
        s.set_status("ex", None).await;
        let now = recent(0);
        let reading_ends = now + Duration::minutes(100);
        s.put("reading", now - Duration::minutes(20), reading_ends)
            .await;

        for response in [LifeChoiceAnswer::Accept, LifeChoiceAnswer::Decline] {
            let AppError::StreamPre(e) = s
                .respond(&state, choice, response, now)
                .await
                .expect_err("the status moved")
            else {
                panic!("expected a coded error")
            };
            assert_eq!(
                (e.status, e.code),
                (StatusCode::CONFLICT, "life_choice_closed")
            );
        }
        assert_eq!(s.row(choice).await, ("pending".into(), None, None));
        assert_eq!(s.relationship().await, ("ex".into(), None));
        assert_eq!(s.affinity_event_count().await, 0, "no affinity event");
        assert_eq!(s.tiers().await, (3, 4));
        let events = s.events().await;
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].5, reading_ends, "the cap went down with it");
        assert!(s.life_choice_rows().await.is_empty());
        assert!(calls(&mock).await.is_empty());
    }

    /// Spec 2026-11-23-affinity-50 §7.3: an accepted ask to fall asleep
    /// together places `asleep_together`, as the user's own ask does; a
    /// decline costs chemistry one tier. Neither moves the status.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_fall_asleep_together_places_asleep_together(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let s = scene(&pool).await;
        let choice = s.ask_kind("fall_asleep_together", recent(30)).await;
        let axes = s.axes().await;
        let now = recent(0);
        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await
            .unwrap();

        assert_eq!(out.status, "accepted");
        let event = serde_json::to_value(out.event.expect("the event")).unwrap();
        assert_eq!(event["kind"], json!("asleep_together"));
        let events = s.events().await;
        assert_eq!(events.len(), 1, "{events:?}");
        let (id, kind, key, _, started_at, ends_at, _) = events[0].clone();
        assert_eq!(kind, "asleep_together");
        assert_eq!(key, format!("life_choice:{choice}:asleep_together"));
        assert_eq!(started_at, now);
        let hours = (ends_at - started_at).num_hours();
        assert!((1..=4).contains(&hours), "{hours} hours");
        assert_eq!(
            s.row(choice).await,
            ("accepted".into(), Some(now), Some(id))
        );
        assert_eq!(s.axes().await, axes);
        assert!(s.drops().await.is_empty());
        assert_eq!(s.relationship().await, ("none".into(), None));
        assert!(s.relationship_events().await.is_empty());
        assert_eq!(
            last_user_turn(&calls(&mock).await[0]),
            json!("（对方答应了，你们现在一起躺下睡觉。）")
        );

        let s = scene(&pool).await;
        let choice = s.ask_kind("fall_asleep_together", recent(30)).await;
        let (trust, intrigue, _, _) = s.axes().await;
        let now = recent(0);
        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Decline, now)
            .await
            .unwrap();

        assert_eq!(out.status, "declined");
        assert!(out.event.is_none());
        assert!(s.events().await.is_empty());
        let (t, i, _, _) = s.axes().await;
        assert_eq!((t, i), (trust, intrigue), "the bond axes did not move");
        assert_eq!(s.tiers().await, (3, 3), "chemistry one tier lower");
        assert_eq!(
            s.drops().await,
            vec![json!({"life_choice": "decline", "choice_id": choice})]
        );
        assert_eq!(
            last_user_turn(calls(&mock).await.last().unwrap()),
            json!("（对方拒绝了你的邀请，你有点失落。）")
        );
    }

    /// Spec 2026-11-23-affinity-50 §7.5: `ask_for_space` is retired, and a
    /// stored one still pending is not answered: 409, nothing written.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_ask_for_space_answer_is_409(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask(3, recent(30)).await;

        for response in [LifeChoiceAnswer::Accept, LifeChoiceAnswer::Decline] {
            let AppError::StreamPre(e) = s
                .respond(&state, choice, response, recent(0))
                .await
                .expect_err("retired")
            else {
                panic!("expected a coded error")
            };
            assert_eq!(
                (e.status, e.code),
                (StatusCode::CONFLICT, "life_choice_closed")
            );
        }
        assert_eq!(s.row(choice).await, ("pending".into(), None, None));
        assert_eq!(s.tiers().await, (3, 4));
        assert_eq!(s.affinity_event_count().await, 0);
        assert!(s.events().await.is_empty());
        assert!(s.life_choice_rows().await.is_empty());
        assert!(calls(&mock).await.is_empty());
    }

    /// A stored kind this build does not know is refused as a server fault
    /// before anything is written: the choice stays pending, no cost lands.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_unknown_kind_is_a_500_and_writes_nothing(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("mystery", recent(30)).await;

        for response in [LifeChoiceAnswer::Accept, LifeChoiceAnswer::Decline] {
            let err = s
                .respond(&state, choice, response, recent(0))
                .await
                .expect_err("an unreadable kind");
            assert!(matches!(err, AppError::Internal(_)), "{err:?}");
        }
        assert_eq!(s.row(choice).await, ("pending".into(), None, None));
        assert_eq!(s.tiers().await, (3, 4));
        assert!(s.events().await.is_empty());
        assert!(s.drops().await.is_empty());
        assert!(calls(&mock).await.is_empty());
    }

    /// The first writer wins: a choice an ordinary message already converted
    /// answers 409, and nothing of the second answer lands.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn resolve_loses_to_a_faster_message(pool: PgPool) {
        let mock = companion_mock(Some(REPLY)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;
        let flipped = recent(1);
        sqlx::query(
            "UPDATE engine.life_choices SET status = 'ignored', resolved_at = $2 WHERE id = $1",
        )
        .bind(choice)
        .bind(flipped)
        .execute(&pool)
        .await
        .unwrap();

        for response in [LifeChoiceAnswer::Accept, LifeChoiceAnswer::Decline] {
            let err = s
                .respond(&state, choice, response, recent(0))
                .await
                .expect_err("the answer lost");
            let AppError::StreamPre(e) = err else {
                panic!("expected a coded error")
            };
            assert_eq!(
                (e.status, e.code),
                (StatusCode::CONFLICT, "life_choice_closed")
            );
            assert_eq!(e.message, "already resolved or expired");
        }
        assert_eq!(
            s.row(choice).await,
            ("ignored".into(), Some(flipped), None),
            "untouched"
        );
        assert!(s.events().await.is_empty());
        assert_eq!(s.tiers().await, (3, 4), "no drop");
        assert!(s.drops().await.is_empty());
        assert!(s.life_choice_rows().await.is_empty());
        assert!(calls(&mock).await.is_empty(), "and nothing generated");
    }

    /// The race itself, on the production path: a message's conversion holds
    /// the choice's row lock while the answer arrives. The answer waits, then
    /// finds the choice converted and writes nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_answer_that_waits_on_a_converting_message_loses(pool: PgPool) {
        let mock = companion_mock(Some(REPLY)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = Arc::new(scene(&pool).await);
        let choice = s.ask_kind("travel_together", recent(30)).await;
        let now = recent(0);

        let mut converting = pool.begin().await.unwrap();
        LifeChoiceRepo::resolve_in_tx(&mut converting, choice, "ignored", now)
            .await
            .unwrap()
            .expect("the message won the lock");
        let answering = tokio::spawn({
            let (s, state) = (s.clone(), state.clone());
            async move {
                s.respond(&state, choice, LifeChoiceAnswer::Accept, now)
                    .await
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!answering.is_finished(), "the answer waits for the lock");
        converting.commit().await.unwrap();

        let err = answering.await.unwrap().expect_err("the answer lost");
        let AppError::StreamPre(e) = err else {
            panic!("expected a coded error")
        };
        assert_eq!(e.status, StatusCode::CONFLICT);
        assert_eq!(s.row(choice).await, ("ignored".into(), Some(now), None));
        assert!(s.events().await.is_empty());
        assert_eq!(s.tiers().await, (3, 4));
        assert!(s.drops().await.is_empty());
        assert!(calls(&mock).await.is_empty());
    }

    /// A choice that lapsed (24 hours past its ask, the instant included) is
    /// closed; one microsecond earlier it still answers.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_expired_choice_is_409(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let micro = Duration::microseconds(1);
        let asked = recent(60 * 24 + 30);
        let expiry = asked + Duration::hours(24);

        for (at, answers) in [
            (expiry + micro, false),
            (expiry, false),
            (expiry - micro, true),
        ] {
            let s = scene(&pool).await;
            let choice = s.ask_kind("travel_together", asked).await;
            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Decline, at)
                .await;
            if answers {
                assert_eq!(out.expect("still open").status, "declined");
            } else {
                let AppError::StreamPre(e) = out.expect_err("lapsed") else {
                    panic!("expected a coded error")
                };
                assert_eq!(e.status, StatusCode::CONFLICT, "at {at}");
                assert_eq!(s.row(choice).await, ("pending".into(), None, None));
                assert_eq!(s.tiers().await, (3, 4), "at {at}");
                assert!(s.drops().await.is_empty());
            }
        }
        assert_eq!(calls(&mock).await.len(), 1, "only the open one spoke");
    }

    /// The stream leads with `resolved`, the answer and what it placed as
    /// committed before she speaks, then her reply.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn life_choice_stream_leads_with_resolved(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(upstream_sse(&["好，那我们", "先各自安静一下。"]))
            .mount(&mock)
            .await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;
        let now = recent(0);

        let resp = respond_stream_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            answer(LifeChoiceAnswer::Accept),
            now,
        )
        .await
        .unwrap();
        let frames = read_sse(resp).await;
        assert_eq!(
            frame_types(&frames),
            ["resolved", "meta", "delta", "delta", "done", "final"]
        );
        let resolved = &frames[0];
        assert_eq!(resolved["status"], "accepted");
        assert_eq!(resolved["event"]["kind"], "traveling_together");
        assert_eq!(frames[4]["occasion"], "life_choice");
        assert_eq!(s.row(choice).await.0, "accepted");
        let rows = s.life_choice_rows().await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, REPLY);

        // `resolved` carries the relationship as committed: a confession
        // accepted from `none` already reads `dating`.
        let s = scene(&pool).await;
        let choice = s.ask_kind("confess", recent(30)).await;
        let resp = respond_stream_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            answer(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .unwrap();
        let frames = read_sse(resp).await;
        assert_eq!(frame_types(&frames)[0], "resolved");
        assert_eq!(frames[0]["affinity"]["relationship_status"], "dating");
    }

    /// A decline starts no event: `resolved` has no `event` key.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn life_choice_stream_decline_has_no_event(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(upstream_sse(&[HURT]))
            .mount(&mock)
            .await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;

        let resp = respond_stream_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            answer(LifeChoiceAnswer::Decline),
            recent(0),
        )
        .await
        .unwrap();
        let frames = read_sse(resp).await;
        assert_eq!(
            frame_types(&frames),
            ["resolved", "meta", "delta", "done", "final"]
        );
        assert_eq!(frames[0]["status"], "declined");
        assert!(frames[0].get("event").is_none());
    }

    /// Her reply failing cannot undo the answer, and the request cannot be
    /// made again: the error is never retryable.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn life_choice_stream_reply_failure_keeps_answer(pool: PgPool) {
        let failing = companion_mock(None).await;
        let state = with_companion(test_state(pool.clone()), &failing.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;

        let resp = respond_stream_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            answer(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .unwrap();
        let frames = read_sse(resp).await;
        assert_eq!(frame_types(&frames), ["resolved", "error"]);
        assert_eq!(frames[1]["retryable"], false);
        assert_eq!(s.row(choice).await.0, "accepted");
        assert!(s.life_choice_rows().await.is_empty(), "no message row");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn life_choice_stream_closed_is_409(pool: PgPool) {
        let mock = companion_mock(Some(REPLY)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;
        s.respond(&state, choice, LifeChoiceAnswer::Accept, recent(0))
            .await
            .unwrap();

        let err = respond_stream_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            answer(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .expect_err("a plain status, not a stream");
        assert!(
            matches!(&err, AppError::StreamPre(e) if e.status == StatusCode::CONFLICT),
            "{err:?}"
        );
    }

    /// The answer and what it places are one transaction: a trip that cannot
    /// be written (its key is taken, here by an incident under way) undoes the
    /// resolution and the incident's cap, and the user is told so rather than
    /// answered for nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_trip_undoes_the_whole_answer(pool: PgPool) {
        let mock = companion_mock(Some(REPLY)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;
        let now = recent(0);
        let (started, ends) = (now - Duration::minutes(20), now + Duration::minutes(40));
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, $3, 'reading', $4, $5)",
        )
        .bind(s.instance_id)
        .bind(s.session_id)
        .bind(format!("life_choice:{choice}:traveling_together"))
        .bind(started)
        .bind(ends)
        .execute(&pool)
        .await
        .unwrap();

        let out = s
            .respond(&state, choice, LifeChoiceAnswer::Accept, now)
            .await;

        assert!(out.is_err(), "the key is taken");
        assert_eq!(s.row(choice).await, ("pending".into(), None, None));
        assert_eq!(s.tiers().await, (3, 4), "no drop");
        assert!(s.drops().await.is_empty());
        let events = s.events().await;
        assert_eq!(events.len(), 1, "no second row");
        assert_eq!(events[0].5, ends, "and the cap went down with it");
        assert!(calls(&mock).await.is_empty());
    }

    /// A choice that is not in the session is a 404, whoever asked and
    /// wherever it lives; the other session's choice stays pending.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_choice_of_another_session_is_404(pool: PgPool) {
        let mock = companion_mock(Some(REPLY)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let other = scene(&pool).await;
        let theirs = other.ask_kind("travel_together", recent(30)).await;
        let status = |e: AppError| match e {
            AppError::StreamPre(p) => (p.status, p.code),
            other => panic!("{other:?}"),
        };

        let wrong_session = s
            .respond(&state, theirs, LifeChoiceAnswer::Accept, recent(0))
            .await
            .err()
            .unwrap();
        assert_eq!(
            status(wrong_session),
            (StatusCode::NOT_FOUND, "life_choice_not_found")
        );
        let unknown = s
            .respond(&state, Uuid::new_v4(), LifeChoiceAnswer::Accept, recent(0))
            .await
            .err()
            .unwrap();
        assert_eq!(status(unknown).0, StatusCode::NOT_FOUND);
        assert_eq!(other.row(theirs).await.0, "pending");
        assert_eq!(other.tiers().await, (3, 4));
        assert!(calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_session_gate_applies(pool: PgPool) {
        let s = scene(&pool).await;
        let choice = s.ask_kind("travel_together", recent(30)).await;
        let state = test_state(pool.clone());
        let status = |e: AppError| match e {
            AppError::StreamPre(p) => p.status,
            other => panic!("{other:?}"),
        };
        let stranger = respond_at(
            &state,
            s.session_id,
            choice,
            Uuid::new_v4(),
            answer(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(status(stranger), StatusCode::FORBIDDEN);
        let missing = respond_at(
            &state,
            Uuid::new_v4(),
            choice,
            s.user_id,
            answer(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(status(missing), StatusCode::NOT_FOUND);
        assert_eq!(s.row(choice).await.0, "pending");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_byoc_session_is_refused(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = seed_byoc_session(&pool, user_id).await;
        let before = session_footprint(&pool, session_id).await;
        let err = respond_at(
            &test_state(pool.clone()),
            session_id,
            Uuid::new_v4(),
            user_id,
            answer(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .err()
        .unwrap();
        let AppError::StreamPre(e) = err else {
            panic!("expected a coded error")
        };
        assert_eq!(
            (e.status, e.code),
            (StatusCode::BAD_REQUEST, "byoc_unsupported")
        );
        assert_eq!(session_footprint(&pool, session_id).await, before);
    }

    mod http {
        use super::*;
        use axum::body::Body;
        use axum::http::{header, Request};

        use crate::routes::companion::testutil::{build_router, mint_test_jwt, send_request};

        fn respond_req(
            session_id: Uuid,
            choice_id: Uuid,
            jwt: &str,
            body: serde_json::Value,
        ) -> Request<Body> {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/v2/comp/session/{session_id}/life-choices/{choice_id}"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        }

        /// The route is wired behind auth; anything but `accept` or `decline`
        /// is refused at deserialization before any state is touched.
        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn the_route_is_wired_authed_and_reads_only_two_answers(pool: PgPool) {
            let mock = companion_mock(Some(HURT)).await;
            let s = scene(&pool).await;
            s.set_status("dating", None).await;
            let choice = s.ask_kind("propose", recent(30)).await;
            let mut app = build_router(with_companion(test_state(pool.clone()), &mock.uri()));
            let jwt = mint_test_jwt(s.user_id);

            let (status, _) = send_request(
                &mut app,
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/v2/comp/session/{}/life-choices/{choice}",
                        s.session_id
                    ))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({"response": "accept"}).to_string()))
                    .unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);

            for bad in [
                json!({}),
                json!({"response": "ignore"}),
                json!({"response": "Accept"}),
            ] {
                let (status, resp) = send_request(
                    &mut app,
                    respond_req(s.session_id, choice, &jwt, bad.clone()),
                )
                .await;
                assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {resp}");
            }
            // A `response` that is no string at all is refused too (serde_json
            // reads it as a syntax error, so it is a 400).
            for bad in [json!({"response": null}), json!({"response": 1})] {
                let (status, _) =
                    send_request(&mut app, respond_req(s.session_id, choice, &jwt, bad)).await;
                assert!(status.is_client_error(), "{status}");
            }
            assert_eq!(s.row(choice).await.0, "pending", "nothing was touched");

            let (status, body) = send_request(
                &mut app,
                respond_req(s.session_id, choice, &jwt, json!({"response": "decline"})),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["status"], json!("declined"));
            assert_eq!(body["event"], json!(null));
            assert_eq!(body["message"]["content"], json!(HURT));
            assert_eq!(body["message"]["occasion"], json!("life_choice"));
            assert_eq!(body["affinity"]["bond_tier"], json!(2));
            assert_eq!(body["affinity"]["chem_tier"], json!(3));

            let (status, body) = send_request(
                &mut app,
                respond_req(s.session_id, choice, &jwt, json!({"response": "decline"})),
            )
            .await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert_eq!(body["code"], json!("life_choice_closed"));
        }

        /// A voice or group session is not where she asks: 409 wrong_channel,
        /// like the events route, with nothing written.
        #[sqlx::test(migrations = "../eros-engine-store/migrations")]
        async fn voice_and_group_sessions_are_wrong_channel(pool: PgPool) {
            let s = scene(&pool).await;
            let choice = s.ask_kind("travel_together", recent(30)).await;
            let mut app = build_router(test_state(pool.clone()));
            let jwt = mint_test_jwt(s.user_id);

            sqlx::query("UPDATE engine.chat_sessions SET channel = 'voice' WHERE id = $1")
                .bind(s.session_id)
                .execute(&pool)
                .await
                .unwrap();
            let group = seed_group_session(&pool, s.user_id).await;
            for session in [s.session_id, group] {
                let (status, body) = send_request(
                    &mut app,
                    respond_req(session, choice, &jwt, json!({"response": "accept"})),
                )
                .await;
                assert_eq!(status, StatusCode::CONFLICT, "{body}");
                assert_eq!(body["code"], json!("wrong_channel"));
            }
            assert_eq!(s.row(choice).await.0, "pending");
            assert_eq!(s.tiers().await, (3, 4));
            assert!(s.events().await.is_empty());
        }
    }

    // ── Her erotic reply to an accepted ask (spec 2026-11-27-erotic-tone-design.md §4) ──

    const EROTIC_LINES: [&str; 3] = [
        "- 你此刻对对方有欲望：话里带着撩拨和暗示，慢一点，贴近一点",
        "- 你现在很想要对方：语气放软、放慢，带着勾人的意味",
        "- 你的心思和身体都在对方身上：说话带着诱惑，不必遮掩",
    ];

    fn with_tones(mut state: AppState, tones: &str) -> AppState {
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_companion]\nmodel = \"companion\"\ntones = {tones}\n"
            ))
            .unwrap(),
        );
        state
    }

    /// An answer under the full affinity scope: a romantically compatible
    /// message.
    fn scoped_answer(response: LifeChoiceAnswer) -> LifeChoiceRespondRequest {
        LifeChoiceRespondRequest {
            affinity_scope: Some(serde_json::from_value(json!("full")).unwrap()),
            ..answer(response)
        }
    }

    impl Scene {
        async fn respond_scoped(&self, state: &AppState, choice: Uuid, response: LifeChoiceAnswer) {
            respond_at(
                state,
                self.session_id,
                choice,
                self.user_id,
                scoped_answer(response),
                recent(0),
            )
            .await
            .unwrap();
        }

        /// The pair's chemistry line at `score`, both axes.
        async fn set_chemistry(&self, score: f64) {
            sqlx::query(
                "UPDATE engine.companion_affinity \
                    SET intimacy = $2, tension = $2, updated_at = now() WHERE session_id = $1",
            )
            .bind(self.session_id)
            .bind(score)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        async fn set_art(&self, art: serde_json::Value) {
            sqlx::query(
                "UPDATE engine.persona_genomes SET art_metadata = $2 \
                  WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
            )
            .bind(self.instance_id)
            .bind(art)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// `metadata.tone` of her newest row.
        async fn reply_tone(&self) -> Option<String> {
            sqlx::query_scalar(
                "SELECT metadata->>'tone' FROM engine.chat_messages \
                  WHERE session_id = $1 AND role = 'assistant' \
                  ORDER BY sent_at DESC, id DESC LIMIT 1",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }
    }

    /// The system prompt of the mock's newest companion call.
    async fn last_system(mock: &MockServer) -> String {
        let c = calls(mock).await;
        let call = c.last().expect("a companion call");
        assert_eq!(call["messages"][0]["role"], json!("system"));
        call["messages"][0]["content"].as_str().unwrap().to_string()
    }

    fn assert_erotic(system: &str, line: &str) {
        for kept in ["[relationship]\n", line] {
            assert!(system.contains(kept), "{kept}: {system}");
        }
        for gone in ["[user_profile]", "[mood]", "[feelings]"] {
            assert!(!system.contains(gone), "{gone} must not render: {system}");
        }
    }

    /// Today's reply: the default prompt, with no `erotic` line.
    fn assert_as_today(system: &str) {
        assert!(system.contains("[user_profile]"), "{system}");
        for line in EROTIC_LINES {
            assert!(!system.contains(line), "{line}: {system}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_sleep_together_is_answered_erotically(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_tones(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1.0 }",
        );
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        s.respond_scoped(&state, choice, LifeChoiceAnswer::Accept)
            .await;

        let c = calls(&mock).await;
        assert_eq!(c[0]["messages"].as_array().unwrap().len(), 2, "{c:?}");
        assert_eq!(last_user_turn(&c[0]), json!(SLEEP_ACCEPT_CUE));
        let system = last_system(&mock).await;
        assert_erotic(&system, EROTIC_LINES[1]);
        assert!(
            system.contains("和对方上床"),
            "the event just placed tells her what was agreed: {system}"
        );
        assert_eq!(s.reply_tone().await.as_deref(), Some("erotic"));
    }

    /// Both outcomes of an accepted bath, the shower and the tub.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn accepting_a_bath_is_answered_erotically(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        let state = with_tones(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1.0 }",
        );
        let mut seen = std::collections::BTreeSet::new();
        // Both kinds turn up within 64 accepts but for a 2^-63 chance.
        for _ in 0..64 {
            let s = scene(&pool).await;
            let choice = s.ask_kind("bathe_together", recent(30)).await;
            s.respond_scoped(&state, choice, LifeChoiceAnswer::Accept)
                .await;
            assert_erotic(&last_system(&mock).await, EROTIC_LINES[1]);
            assert_eq!(s.reply_tone().await.as_deref(), Some("erotic"));
            seen.insert(s.events().await[0].1.clone());
            if seen.len() == 2 {
                break;
            }
        }
        assert_eq!(seen.len(), 2, "both a shower and a bath: {seen:?}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_offer_is_an_erotic_moment(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        let state = with_tones(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1.0 }",
        );
        for step in [BODY_WASH, HOT_TUB] {
            let s = scene(&pool).await;
            let choice = s.offer(&step).await;
            s.respond_scoped(&state, choice, LifeChoiceAnswer::Accept)
                .await;
            let system = last_system(&mock).await;
            assert_erotic(&system, EROTIC_LINES[1]);
            assert!(
                system.contains(&format!("{}（刚开始）", step.doing)),
                "{}: {system}",
                step.offer
            );
            assert_eq!(s.reply_tone().await.as_deref(), Some("erotic"));
        }
    }

    /// A fixed moment has no chemistry floor for a persona who is not a
    /// virgin: a bath accepted at tier 2 reads the tier-3 line.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bath_accepted_at_chemistry_2_reads_the_first_line(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        let state = with_tones(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1.0 }",
        );
        let s = scene(&pool).await;
        s.set_chemistry(0.2).await;
        let choice = s.ask_kind("bathe_together", recent(30)).await;
        s.respond_scoped(&state, choice, LifeChoiceAnswer::Accept)
            .await;
        assert_erotic(&last_system(&mock).await, EROTIC_LINES[0]);
        assert_eq!(s.reply_tone().await.as_deref(), Some("erotic"));
    }

    /// The virgin's floor reads the card alone: at chemistry tier 3 she is
    /// answered as today even with sex already in her past; at tier 4 she
    /// starts from the tier-4 line.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_virgin_below_chemistry_4_is_answered_as_today(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_tones(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1.0 }",
        );
        let s = scene(&pool).await;
        s.set_art(json!({"is_virgin": true})).await;
        s.set_chemistry(0.5).await;
        s.put("having_sex_together", recent(3000), recent(2940))
            .await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        s.respond_scoped(&state, choice, LifeChoiceAnswer::Accept)
            .await;
        assert_as_today(&last_system(&mock).await);
        assert_eq!(s.reply_tone().await, None, "no roll was made");

        let s = scene(&pool).await;
        s.set_art(json!({"is_virgin": true})).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        s.respond_scoped(&state, choice, LifeChoiceAnswer::Accept)
            .await;
        assert_erotic(&last_system(&mock).await, EROTIC_LINES[1]);
        assert_eq!(s.reply_tone().await.as_deref(), Some("erotic"));
    }

    /// Not fixed moments: a decline, `fall_asleep_together`, and an accept
    /// whose request names no romantically compatible scope.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_other_answers_are_not_erotic(pool: PgPool) {
        let mock = companion_mock(Some("嗯。")).await;
        let state = with_tones(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1.0 }",
        );
        for (kind, response) in [
            ("sleep_together", LifeChoiceAnswer::Decline),
            ("bathe_together", LifeChoiceAnswer::Decline),
            ("body_wash_together", LifeChoiceAnswer::Decline),
            ("hot_tub_together", LifeChoiceAnswer::Decline),
            ("fall_asleep_together", LifeChoiceAnswer::Accept),
        ] {
            let s = scene(&pool).await;
            let choice = s.ask_kind(kind, recent(30)).await;
            s.respond_scoped(&state, choice, response).await;
            assert_as_today(&last_system(&mock).await);
            assert_eq!(s.reply_tone().await, None, "{kind}");
        }
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        s.respond(&state, choice, LifeChoiceAnswer::Accept, recent(0))
            .await
            .unwrap();
        assert_as_today(&last_system(&mock).await);
        assert_eq!(s.reply_tone().await, None, "no scope named");
    }

    // ── Her asks with a variant (spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-design.md §4, §5) ──

    impl Scene {
        /// A pending `sleep_together` ask of `variant`; returns its id.
        async fn ask_variant(&self, variant: &str) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.life_choices (session_id, kind, variant, asked_at) \
                 VALUES ($1, 'sleep_together', $2, $3) RETURNING id",
            )
            .bind(self.session_id)
            .bind(variant)
            .bind(recent(30))
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }
    }

    /// A yes places the same event for either; the reply alone says what it
    /// is, by her worlds, and the response does not. A yes to an angry one
    /// ends no cold war.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_yes_to_a_variant_is_told_in_her_reply_alone(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (variant, setting, cue) in [
            (
                "unprotected",
                None,
                "（对方答应了你的邀请，你们这次不戴套。）",
            ),
            (
                "unprotected",
                Some("no_contraception"),
                "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）",
            ),
            (
                "angry",
                None,
                "（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）",
            ),
            (
                "angry",
                Some("no_contraception"),
                "（对方答应了。你火气还没消，你们现在就上床。）",
            ),
        ] {
            let s = scene(&pool).await;
            if let Some(world) = setting {
                s.set_art(json!({"setting": world})).await;
            }
            let cold_war = (variant == "angry").then(|| recent(60));
            s.set_status("dating", cold_war).await;
            let choice = s.ask_variant(variant).await;
            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Accept, recent(0))
                .await
                .unwrap();

            let events = s.events().await;
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].1, "having_sex_together");
            assert_eq!(s.row(choice).await.2, Some(events[0].0));
            assert_eq!(s.relationship().await, ("dating".to_string(), cold_war));
            assert!(s.drops().await.is_empty());
            let c = calls(&mock).await;
            assert_eq!(last_user_turn(c.last().unwrap()), json!(cue));
            let wire = serde_json::to_string(&out).unwrap();
            assert!(!wire.contains("variant"), "{wire}");
            assert!(!wire.contains(variant), "{wire}");
        }
    }

    // ── Her asks on her ovulation day (spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md Part C) ──

    impl Scene {
        /// A female card in `setting`'s world whose first period started
        /// `days` days and an hour ago, over after three days.
        async fn give_cycle(&self, setting: Option<&str>, days: i64) {
            let mut art = json!({"gender": "female"});
            if let Some(world) = setting {
                art["setting"] = json!(world);
            }
            self.set_art(art).await;
            let started_at = recent(days * 24 * 60 + 60);
            self.put("period", started_at, started_at + Duration::days(3))
                .await;
        }
    }

    /// Answer her `sleep_together` ask of `variant`, `days` days into her
    /// cycle; the cue her reply is written from.
    async fn cue_in_cycle(
        pool: &PgPool,
        variant: Option<&str>,
        setting: Option<&str>,
        days: i64,
        response: LifeChoiceAnswer,
    ) -> serde_json::Value {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(pool).await;
        s.give_cycle(setting, days).await;
        let choice = match variant {
            Some(v) => s.ask_variant(v).await,
            None => s.ask_kind("sleep_together", recent(30)).await,
        };
        s.respond(&state, choice, response, recent(0))
            .await
            .unwrap();
        last_user_turn(calls(&mock).await.last().expect("a companion call"))
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_ask_on_her_ovulation_day_is_rough(pool: PgPool) {
        for (variant, setting, cue) in [
            (
                None,
                None,
                "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）",
            ),
            (
                None,
                Some("no_contraception"),
                "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）",
            ),
            (
                Some("unprotected"),
                None,
                "（对方答应了你的邀请，你们这次不戴套，想来得粗暴、激烈一点。）",
            ),
            (
                Some("unprotected"),
                Some("no_contraception"),
                "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）",
            ),
            (
                Some("angry"),
                None,
                "（对方答应了。你火气还没消，你们现在就上床，这次不戴套，想来得粗暴、激烈一点。）",
            ),
            (
                Some("angry"),
                Some("no_contraception"),
                "（对方答应了。你火气还没消，你们现在就上床，想来得粗暴、激烈一点。）",
            ),
        ] {
            let got = cue_in_cycle(&pool, variant, setting, 14, LifeChoiceAnswer::Accept).await;
            assert_eq!(got, json!(cue), "{variant:?} in {setting:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_declined_one_is_not(pool: PgPool) {
        for (variant, cue) in [
            (None, SLEEP_DECLINE_CUE),
            (Some("unprotected"), SLEEP_DECLINE_CUE),
            (Some("angry"), "（对方没有答应，你的火气还没消。）"),
        ] {
            let got = cue_in_cycle(&pool, variant, None, 14, LifeChoiceAnswer::Decline).await;
            assert_eq!(got, json!(cue), "{variant:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn off_the_day_the_cues_are_todays(pool: PgPool) {
        for (variant, setting, cue) in [
            (None, None, SLEEP_ACCEPT_CUE),
            (
                Some("unprotected"),
                None,
                "（对方答应了你的邀请，你们这次不戴套。）",
            ),
            (
                Some("angry"),
                None,
                "（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）",
            ),
            (
                Some("angry"),
                Some("no_contraception"),
                "（对方答应了。你火气还没消，你们现在就上床。）",
            ),
        ] {
            let got = cue_in_cycle(&pool, variant, setting, 13, LifeChoiceAnswer::Accept).await;
            assert_eq!(got, json!(cue), "{variant:?} in {setting:?}");
        }
    }

    /// Turning the `unprotected` ask down is turning her ask down, cue and
    /// cost; turning an `angry` one down costs nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_no_to_a_variant(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (variant, cue, tiers, drops) in [
            ("unprotected", SLEEP_DECLINE_CUE, (3, 3), 1),
            ("angry", "（对方没有答应，你的火气还没消。）", (3, 4), 0),
        ] {
            let s = scene(&pool).await;
            let choice = s.ask_variant(variant).await;
            let before = (s.axes().await, s.affinity_event_count().await);
            let out = s
                .respond(&state, choice, LifeChoiceAnswer::Decline, recent(0))
                .await
                .unwrap();
            assert_eq!(out.status, "declined");
            assert!(s.events().await.is_empty(), "{variant}");
            assert_eq!(s.tiers().await, tiers, "{variant}");
            assert_eq!(s.drops().await.len(), drops, "{variant}");
            if drops == 0 {
                assert_eq!((s.axes().await, s.affinity_event_count().await), before);
            }
            let c = calls(&mock).await;
            assert_eq!(last_user_turn(c.last().unwrap()), json!(cue));
        }
    }

    /// The yes to an `unprotected` ask is an erotic moment; both answers to an
    /// `angry` one are `emotional`, never `erotic`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_tone_of_the_reply_to_a_variant(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        use LifeChoiceAnswer::{Accept, Decline};
        for (tones, variant, response, want) in [
            (
                "{ emotional = 1.0, erotic = 1.0 }",
                "unprotected",
                Accept,
                Some("erotic"),
            ),
            (
                "{ emotional = 1.0, erotic = 1.0 }",
                "unprotected",
                Decline,
                None,
            ),
            (
                "{ emotional = 1.0, erotic = 1.0 }",
                "angry",
                Accept,
                Some("emotional"),
            ),
            (
                "{ emotional = 1.0, erotic = 1.0 }",
                "angry",
                Decline,
                Some("emotional"),
            ),
            ("{ erotic = 1.0 }", "angry", Accept, None),
            ("{ erotic = 1.0 }", "angry", Decline, None),
        ] {
            let state = with_tones(with_companion(test_state(pool.clone()), &mock.uri()), tones);
            let s = scene(&pool).await;
            let choice = s.ask_variant(variant).await;
            s.respond_scoped(&state, choice, response).await;
            assert_eq!(
                s.reply_tone().await.as_deref(),
                want,
                "{variant} under {tones}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_lost_roll_on_an_accepted_ask_records_default(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        let state = with_tones(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1e-12 }",
        );
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        s.respond_scoped(&state, choice, LifeChoiceAnswer::Accept)
            .await;
        assert_as_today(&last_system(&mock).await);
        assert_eq!(s.reply_tone().await.as_deref(), Some("default"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_streamed_accept_is_answered_erotically(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(upstream_sse(&["好", "呀。"]))
            .mount(&mock)
            .await;
        let state = with_tones(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1.0 }",
        );
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;
        let resp = respond_stream_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            scoped_answer(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .unwrap();
        let frames = read_sse(resp).await;
        assert_eq!(
            frame_types(&frames).last().copied(),
            Some("final"),
            "{frames:?}"
        );
        assert_erotic(&last_system(&mock).await, EROTIC_LINES[1]);
        assert_eq!(s.reply_tone().await.as_deref(), Some("erotic"));
    }

    // ── Her picture on an accepted bath (spec 2026-12-22-life-choices-2-0-design.md §10) ──

    /// The companion plus the image composer (its prompt is "COMPOSE").
    fn with_composer(state: AppState, mock_uri: &str) -> AppState {
        let mut state = with_companion(state, mock_uri);
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\n\
                 [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\nfilter_prompt = \"COMPOSE\"\n",
            )
            .unwrap(),
        );
        state
    }

    /// An answer from a caller that handles images.
    fn answer_with_image(response: LifeChoiceAnswer) -> LifeChoiceRespondRequest {
        LifeChoiceRespondRequest {
            image: Some(EventImageParams {
                aspect_ratio: Some("3:4".into()),
                ..Default::default()
            }),
            ..answer(response)
        }
    }

    /// The composer requests the mock received.
    async fn composer_calls(mock: &MockServer) -> Vec<serde_json::Value> {
        calls(mock)
            .await
            .into_iter()
            .filter(|c| c["model"] == json!("composer"))
            .collect()
    }

    impl Scene {
        async fn respond_with(
            &self,
            state: &AppState,
            choice: Uuid,
            req: LifeChoiceRespondRequest,
        ) -> LifeChoiceRespondResponse {
            respond_at(state, self.session_id, choice, self.user_id, req, recent(0))
                .await
                .unwrap()
        }
    }

    /// The composer reads the shower or bath the answer placed as what she is
    /// doing; her message row carries the marker, the response the payload,
    /// and the compose audit row is an event picture's. What it shows her
    /// wearing is stored (spec 2026-12-28-together-events-as-a-cooldown-
    /// design.md §7).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_bath_carries_her_picture(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        mount_composer(&mock, "she smiles in the steam", "一起洗").await;
        let state = with_composer(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bathe_together", recent(30)).await;

        let out = s
            .respond_with(&state, choice, answer_with_image(LifeChoiceAnswer::Accept))
            .await;

        assert_eq!(out.status, "accepted");
        let kind = s.events().await[0].1.clone();
        assert_eq!(
            serde_json::to_value(out.event.as_ref().unwrap()).unwrap()["kind"],
            json!(kind)
        );
        let doing = match kind.as_str() {
            "bathing_together" => "和对方一起洗澡",
            "showering_together" => "和对方一起淋浴",
            other => panic!("a bath accept placed {other}"),
        };
        let message = out.message.expect("her words");
        let request = out.image_request.expect("her picture");
        assert_eq!(request.message_id, message.message_id);
        assert_eq!(request.aspect_ratio.as_deref(), Some("3:4"));
        let rows = s.life_choice_rows().await;
        assert_eq!(rows.len(), 1);
        let marker = rows[0].2["image"].clone();
        assert_eq!(marker["image_ref"], json!("face"), "{marker}");
        let composer = composer_calls(&mock).await;
        assert_eq!(composer.len(), 1);
        let payload = composer[0]["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(payload.contains("[此刻状态]\n"), "{payload}");
        assert!(payload.contains(doing), "{kind}: {payload}");
        assert!(
            payload.contains("[此刻穿着]\n什么都没穿\n"),
            "{kind}: {payload}"
        );
        assert!(
            payload.contains("AI: 来吧。"),
            "her words end the scene: {payload}"
        );
        let compose_id: Uuid = marker["compose_event_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let (source, status): (String, String) =
            sqlx::query_as("SELECT source, status FROM engine.chat_images_events WHERE id = $1")
                .bind(compose_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((source.as_str(), status.as_str()), ("event", "ok"));
        assert_eq!(
            crate::pipeline::scene::test_support::outfit_row(&pool, s.instance_id).await,
            Some(("什么都没穿".into(), Some("engine".into()), None))
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_bath_streams_its_picture_after_done(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(upstream_sse(&["来", "吧。"]))
            .mount(&mock)
            .await;
        mount_composer(&mock, "she smiles in the steam", "一起洗").await;
        let state = with_composer(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bathe_together", recent(30)).await;

        let resp = respond_stream_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            answer_with_image(LifeChoiceAnswer::Accept),
            recent(0),
        )
        .await
        .unwrap();
        let frames = read_sse(resp).await;
        let types = frame_types(&frames);
        assert_eq!(types.first(), Some(&"resolved"), "{frames:?}");
        assert_eq!(
            &types[types.len() - 3..],
            ["done", "image_request", "final"],
            "{frames:?}"
        );
        let rows = s.life_choice_rows().await;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].2.get("image").is_some(), "{:?}", rows[0].2);
        assert_eq!(composer_calls(&mock).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_picture_without_image_on_the_request(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        mount_composer(&mock, "she smiles in the steam", "一起洗").await;
        let state = with_composer(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bathe_together", recent(30)).await;

        let out = s
            .respond_with(&state, choice, answer(LifeChoiceAnswer::Accept))
            .await;

        assert_eq!(out.status, "accepted");
        assert!(out.message.is_some());
        assert!(out.image_request.is_none());
        assert!(
            serde_json::to_value(&out)
                .unwrap()
                .get("image_request")
                .is_none(),
            "absent, not null"
        );
        assert!(s.life_choice_rows().await[0].2.get("image").is_none());
        assert!(composer_calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_picture_on_a_declined_bath(pool: PgPool) {
        let mock = companion_mock(Some(HURT)).await;
        mount_composer(&mock, "she smiles in the steam", "一起洗").await;
        let state = with_composer(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bathe_together", recent(30)).await;

        let out = s
            .respond_with(&state, choice, answer_with_image(LifeChoiceAnswer::Decline))
            .await;

        assert_eq!(out.status, "declined");
        assert!(out.message.is_some());
        assert!(out.image_request.is_none());
        assert!(s.life_choice_rows().await[0].2.get("image").is_none());
        assert!(composer_calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_picture_on_another_kinds_accept(pool: PgPool) {
        let mock = companion_mock(Some("好呀。")).await;
        mount_composer(&mock, "she smiles", "好呀").await;
        let state = with_composer(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("sleep_together", recent(30)).await;

        let out = s
            .respond_with(&state, choice, answer_with_image(LifeChoiceAnswer::Accept))
            .await;

        assert_eq!(out.status, "accepted");
        assert!(out.message.is_some());
        assert!(out.image_request.is_none());
        assert!(s.life_choice_rows().await[0].2.get("image").is_none());
        assert!(composer_calls(&mock).await.is_empty());
    }

    /// The one picture composed was given `doing` as what she is doing.
    async fn assert_composed_with(mock: &MockServer, doing: &str) {
        let composer = composer_calls(mock).await;
        assert_eq!(composer.len(), 1, "{doing}");
        let payload = composer[0]["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap();
        let state_block = payload
            .split_once("[此刻状态]\n")
            .unwrap_or_else(|| panic!("no state: {payload}"))
            .1
            .split("\n[")
            .next()
            .unwrap();
        assert!(state_block.contains(doing), "{doing}: {payload}");
    }

    /// An accepted offer's picture reads the step-up as what she is doing, in
    /// the JSON answer and on the stream; without `image`, or on a decline,
    /// there is none.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_offer_carries_her_picture(pool: PgPool) {
        for step in [BODY_WASH, HOT_TUB] {
            let mock = companion_mock(Some("来吧。")).await;
            mount_composer(&mock, "she smiles in the steam", "一起洗").await;
            let state = with_composer(test_state(pool.clone()), &mock.uri());

            for req in [
                answer(LifeChoiceAnswer::Accept),
                answer_with_image(LifeChoiceAnswer::Decline),
            ] {
                let s = scene(&pool).await;
                let choice = s.offer(&step).await;
                let out = s.respond_with(&state, choice, req).await;
                assert!(out.message.is_some(), "{}", step.offer);
                assert!(out.image_request.is_none(), "{}", step.offer);
                assert!(s.life_choice_rows().await[0].2.get("image").is_none());
                assert!(composer_calls(&mock).await.is_empty(), "{}", step.offer);
            }

            let s = scene(&pool).await;
            let choice = s.offer(&step).await;
            let out = s
                .respond_with(&state, choice, answer_with_image(LifeChoiceAnswer::Accept))
                .await;
            let message = out.message.expect("her words");
            let request = out.image_request.expect("her picture");
            assert_eq!(request.message_id, message.message_id);
            assert!(s.life_choice_rows().await[0].2.get("image").is_some());
            assert_composed_with(&mock, step.doing).await;

            let mock = MockServer::start().await;
            Mock::given(wm_path("/api/v1/chat/completions"))
                .and(body_string_contains("you are a companion"))
                .respond_with(upstream_sse(&["来", "吧。"]))
                .mount(&mock)
                .await;
            mount_composer(&mock, "she smiles in the steam", "一起洗").await;
            let state = with_composer(test_state(pool.clone()), &mock.uri());
            let s = scene(&pool).await;
            let choice = s.offer(&step).await;
            let resp = respond_stream_at(
                &state,
                s.session_id,
                choice,
                s.user_id,
                answer_with_image(LifeChoiceAnswer::Accept),
                recent(0),
            )
            .await
            .unwrap();
            let frames = read_sse(resp).await;
            let types = frame_types(&frames);
            assert_eq!(
                &types[types.len() - 3..],
                ["done", "image_request", "final"],
                "{frames:?}"
            );
            assert_composed_with(&mock, step.doing).await;
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn image_without_a_composer_leaves_the_answer_standing(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        mount_composer(&mock, "she smiles in the steam", "一起洗").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bathe_together", recent(30)).await;

        let out = s
            .respond_with(&state, choice, answer_with_image(LifeChoiceAnswer::Accept))
            .await;

        assert_eq!(out.status, "accepted");
        assert_eq!(s.row(choice).await.0, "accepted");
        assert!(out.event.is_some());
        assert_eq!(out.message.expect("her words").content, "来吧。");
        assert!(out.image_request.is_none());
        assert!(s.life_choice_rows().await[0].2.get("image").is_none());
        assert!(composer_calls(&mock).await.is_empty());
    }

    /// The composer was asked and failed: her words go without a picture,
    /// not with a stand-in portrait.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_composition_leaves_her_words(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("COMPOSE"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = with_composer(test_state(pool.clone()), &mock.uri());
        let s = scene(&pool).await;
        let choice = s.ask_kind("bathe_together", recent(30)).await;

        let out = s
            .respond_with(&state, choice, answer_with_image(LifeChoiceAnswer::Accept))
            .await;

        assert_eq!(out.status, "accepted");
        assert_eq!(s.row(choice).await.0, "accepted");
        assert!(out.event.is_some());
        assert_eq!(out.message.expect("her words").content, "来吧。");
        assert!(out.image_request.is_none());
        assert!(s.life_choice_rows().await[0].2.get("image").is_none());
        assert!(
            !composer_calls(&mock).await.is_empty(),
            "the composer was asked"
        );
    }

    /// An unsupported `image.aspect_ratio` is refused as on the events route,
    /// on an accept and on a decline, before anything is written.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_unsupported_aspect_ratio_is_refused_with_nothing_written(pool: PgPool) {
        let mock = companion_mock(Some("来吧。")).await;
        mount_composer(&mock, "she smiles in the steam", "一起洗").await;
        let state = with_composer(test_state(pool.clone()), &mock.uri());
        for response in [LifeChoiceAnswer::Accept, LifeChoiceAnswer::Decline] {
            let s = scene(&pool).await;
            let choice = s.ask_kind("bathe_together", recent(30)).await;
            let axes = s.axes().await;
            let tiers = s.tiers().await;

            let err = respond_at(
                &state,
                s.session_id,
                choice,
                s.user_id,
                LifeChoiceRespondRequest {
                    image: Some(EventImageParams {
                        aspect_ratio: Some("2:1".into()),
                        ..Default::default()
                    }),
                    ..answer(response)
                },
                recent(0),
            )
            .await
            .expect_err("refused");

            assert!(
                matches!(
                    err,
                    AppError::StreamPre(StreamPreError {
                        status: StatusCode::UNPROCESSABLE_ENTITY,
                        code: "unprocessable",
                        ..
                    })
                ),
                "{response:?}: {err:?}"
            );
            assert_eq!(s.row(choice).await, ("pending".into(), None, None));
            assert!(s.events().await.is_empty(), "{response:?}");
            assert_eq!(s.axes().await, axes, "{response:?}");
            assert_eq!(s.tiers().await, tiers, "{response:?}");
            assert!(s.drops().await.is_empty(), "{response:?}");
            assert!(s.life_choice_rows().await.is_empty(), "{response:?}");
        }
        assert!(calls(&mock).await.is_empty(), "no reply, no composer");
    }
}
