// SPDX-License-Identifier: AGPL-3.0-only
//! BFF mirror of `/comp/*` (`/bff/v1/comp/*`).
//!
//! See `docs/superpowers/specs/2026-05-20-history-latency-cuts-design.md`
//! §0.1 (convention), §2 (history endpoint), §3 (start endpoint).

use axum::{
    extract::{Extension, Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_store::chat::ChatRepo;

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::routes::companion::resolve_or_create_session;
use crate::routes::companion::{is_false, require_session_for_user, StartChatRequest};
use crate::state::AppState;

// ─── DTOs ───────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct BffHistoryQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    /// Keyset cursors, at most one per request: page older than, newer than,
    /// or centred on this row of the session instead of by offset.
    pub before: Option<Uuid>,
    pub after: Option<Uuid>,
    pub around: Option<Uuid>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct BffHistoryEntry {
    /// Stable message id — the `engine.chat_messages` row primary key (UUID).
    pub id: Uuid,
    /// Client-supplied message id forwarded during streaming (the
    /// `client_msg_id` the FE sent on send). NULL for rows that never carried
    /// one, e.g. assistant turns. Lets the FE reconcile an optimistic local
    /// message with its persisted row.
    pub client_msg_id: Option<String>,
    /// "user" | "assistant" | "system_error"
    pub role: String,
    pub content: String,
    pub sent_at: DateTime<Utc>,
    /// When this message reached the party it was addressed to — set by
    /// `POST /comp/chat/{session_id}/read` on an `assistant` row, and by the
    /// engine itself on a `user` row (when it took the message up: the message
    /// is not sitting behind an offline stretch, and one left unanswered on
    /// purpose can carry it). Omitted while unread; permanently omitted on
    /// voice `user` rows, which have no reader. Absence means "no receipt", not
    /// "not yet read".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_at: Option<DateTime<Utc>>,
    /// Conversation-flavor marker: `"product_qa"` = out-of-character product
    /// answer from before v3.4 (excluded from companion context). Omitted for
    /// normal turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// Present (always `true`) only on assistant rows whose turn delegated an
    /// image to the consumer (`metadata.image` marker recorded) — key-presence
    /// contract like `read_at`. Recover the payload via
    /// `GET /comp/chat/{session_id}/messages/{message_id}/image-request`; a 404
    /// there on a flagged row means the composed prompt was never recorded
    /// (fail-open audit) — genuinely unrecoverable. Spec:
    /// docs/superpowers/specs/2026-08-21-image-turn-discovery-design.md.
    #[serde(skip_serializing_if = "is_false")]
    pub image: bool,
    /// Present (always `true`) only on assistant rows whose turn was ruled a
    /// picture while its request carried no `image` block: she answered with
    /// text alone, and no prompt was written. Never beside `image`.
    #[serde(skip_serializing_if = "is_false")]
    pub image_withheld: bool,
    /// The message this `user` row quoted — the `reply_to_message_id` the
    /// caller sent, already validated to belong to this session, so it always
    /// names another row in the same history page or an older one. Omitted on
    /// ordinary turns and on turns whose anchor failed to resolve (there is no
    /// bubble to point at). Lets a cold mount re-render the quote instead of
    /// losing it on refresh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<Uuid>,
    /// The `role='user'` row whose turn produced this row — set on assistant
    /// rows and on `system_error` notices. Lets a client attach a reply, or a
    /// failure notice, to the message that caused it instead of assuming the
    /// newest user row is the one. Omitted on user rows themselves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_message_id: Option<Uuid>,
    /// The action a user row carried and, once the turn took effect, the persona's response. Omitted on rows without an action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<crate::routes::companion_stream::UserActionView>,
    /// The other side's reaction to the row: the user's on an assistant row,
    /// of a 1:1 session or of a group; hers on a user row of a 1:1 session
    /// (the `chat_reaction` task). The emoji and when it was set. Omitted on
    /// rows without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reaction: Option<crate::routes::reaction::ReactionView>,
    /// The group members' reactions to the user's message — set on a `user`
    /// row of a group session that has any, oldest first; each names the
    /// member's session (omitted once that session is gone), the emoji and
    /// when it was set. Omitted on every other row and on every 1:1 session,
    /// where `reaction` is the field; a `user` row of a group never carries
    /// `reaction`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reactions: Option<Vec<crate::routes::reaction::GroupReactionView>>,
    /// Why the persona spoke on her own — set on the assistant rows she wrote
    /// unprompted (the row's `metadata.proactive`): a greeting, a life event,
    /// `life_choice` for her ask of a life choice (any kind) and what she
    /// says about the answer, or `cold_war` when she says a cold war just
    /// started. A client that has adapted to the choice re-fetches the
    /// affinity delta on reading `life_choice`. Omitted on every other row;
    /// same key-presence contract as `read_at`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occasion: Option<crate::routes::session_open::GreetingOccasion>,
    /// The choice her ask row put to the user and how it stands — set on
    /// that one row, omitted on every other (same key-presence contract as
    /// `occasion`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub life_choice: Option<crate::routes::life_choices::LifeChoiceReceiptDto>,
    /// The pages this reply's web search returned: title and URL, not a claim
    /// that the reply used each. Set on an `assistant` row whose turn was sent
    /// with `web_search` and searched; omitted on every other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<crate::routes::companion::WebSourceView>>,
    /// The date a `user` row's invitation opened, when she accepted it: its
    /// `sub_session_id` (whose rows this route serves under that id) and its
    /// `status` as of the response. Omitted on every other row, a refused
    /// invitation included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<crate::routes::dto::ActivityView>,
    /// The member session that spoke this line (group sessions only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_session_id: Option<Uuid>,
    /// How the turn of a `user` row stands. Omitted on every other row and on
    /// a user message that never went through the turn queue (voice, picture
    /// edits, old rows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<crate::routes::companion_async::TurnView>,
    /// The member sessions the user added to the group with this `user` row's
    /// send; its `content` may be blank. Omitted on every other row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joined: Option<Vec<Uuid>>,
}

/// Parse the raw `metadata->>'reply_to_message_id'` text the slim projection
/// carries. Anything that is not a UUID is dropped rather than surfaced — the
/// column is unconstrained JSONB, and one bad row must not fail the page.
fn parse_anchor(raw: Option<String>) -> Option<Uuid> {
    raw.and_then(|s| Uuid::parse_str(&s).ok())
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct BffHistoryResponse {
    pub session_id: Uuid,
    pub messages: Vec<BffHistoryEntry>,
    /// Count of `messages` in this response (== `messages.len()`). NOT the
    /// total row count for the session — pagination doesn't know how many
    /// rows remain. Mirrors `HistoryResponse::total`.
    pub total: usize,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct BffStartRequest {
    pub instance_id: Option<Uuid>,
    pub genome_id: Option<Uuid>,
    #[serde(default)]
    pub is_demo: Option<bool>,
    /// History page size for the bundled history. Default 50, capped at 50.
    /// BFF-only field; not present in the canonical /comp/chat/start body.
    #[serde(default)]
    pub history_limit: Option<i64>,
    /// Conversation channel ('text' default, or 'voice'). Passed through to
    /// the canonical start; see `StartChatRequest::channel`.
    #[serde(default)]
    pub channel: Option<String>,
    /// Skip resume and always create a fresh session. Passed through to the
    /// canonical start; see `StartChatRequest::force_new`.
    #[serde(default)]
    pub force_new: Option<bool>,
}

impl From<&BffStartRequest> for StartChatRequest {
    fn from(b: &BffStartRequest) -> Self {
        StartChatRequest {
            instance_id: b.instance_id,
            genome_id: b.genome_id,
            is_demo: b.is_demo,
            channel: b.channel.clone(),
            force_new: b.force_new,
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct BffStartResponse {
    pub session_id: Uuid,
    pub instance_id: Uuid,
    /// Null for a BYOC instance, whose name only its card holds.
    #[schema(required = true)]
    pub persona_name: Option<String>,
    pub is_new: bool,
    /// Most-recent N messages, oldest-first. Empty for brand-new sessions.
    pub history: Vec<BffHistoryEntry>,
}

// ─── Handler ────────────────────────────────────────────────────────

/// Slim chat history for the chat-screen mount. Same auth, same ownership
/// check, same `limit ∈ [1, 50]` clamp as `/comp/.../history`. **Intentional
/// divergence:** default `limit=50` (canonical defaults to 20). Reason:
/// BFF exists for cold-mount where the FE wants a full backscroll in one
/// round-trip.
///
/// `before` / `after` / `around` page by keyset instead, on `(sent_at, id)`:
/// a client scrolling never has to know how many rows sit above its oldest
/// one, and `around` jumps straight to a message however deep it is. An
/// anchor outside the session is a 404 rather than an empty page, which a
/// client would read as the end of history.
#[utoipa::path(
    get,
    path = "/bff/v1/comp/chat/{session_id}/history",
    tag = "bff-companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id"),
        ("limit" = Option<i64>, Query, description = "Max rows (default 50, capped at 50)"),
        ("offset" = Option<i64>, Query, description = "Page offset, default 0; unused with a cursor"),
        ("before" = Option<Uuid>, Query, description = "Return rows strictly older than this message of the session"),
        ("after" = Option<Uuid>, Query, description = "Return rows strictly newer than this message of the session"),
        ("around" = Option<Uuid>, Query, description = "Return this message of the session with up to (limit - 1) / 2 older rows and the rest newer")
    ),
    responses(
        (status = 200, body = BffHistoryResponse),
        (status = 400, description = "more than one of `before` / `after` / `around`"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session"),
        (status = 404, description = "session not found, or the cursor is not a message of this session")
    ),
    security(("bearer" = []))
)]
async fn bff_get_history(
    State(state): State<AppState>,
    Path(session_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Query(query): Query<BffHistoryQuery>,
) -> Result<Json<BffHistoryResponse>, AppError> {
    let session = require_session_for_user(&state, session_id, user_id).await?;
    let limit = query.limit.unwrap_or(50).clamp(1, 50);
    let offset = query.offset.unwrap_or(0).max(0);

    let repo = ChatRepo { pool: &state.pool };
    let page = match (query.before, query.after, query.around) {
        (None, None, None) => Some(repo.history_slim(session_id, limit, offset).await?),
        (Some(id), None, None) => repo.history_slim_before(session_id, id, limit).await?,
        (None, Some(id), None) => repo.history_slim_after(session_id, id, limit).await?,
        (None, None, Some(id)) => repo.history_slim_around(session_id, id, limit).await?,
        _ => {
            return Err(AppError::BadRequest(
                "at most one of before / after / around".into(),
            ))
        }
    };
    let rows = page.ok_or_else(|| AppError::NotFound("no such message".into()))?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let now = chrono::Utc::now();
    let mut receipts = crate::routes::life_choices::receipts_for(&state.pool, &ids, now).await?;
    let mut dates = crate::pipeline::activity::receipts_for(&state.pool, &ids, now).await?;
    let mut turns = crate::routes::companion_async::turns_for(&state.pool, &ids).await?;
    let mut reactions = if session.channel == "group" {
        crate::routes::reaction::group_reactions_for(&state.pool, &ids).await?
    } else {
        Default::default()
    };

    let messages: Vec<BffHistoryEntry> =
        rows.into_iter()
            .map(|r| BffHistoryEntry {
                id: r.id,
                life_choice: receipts.remove(&r.id),
                activity: dates.remove(&r.id),
                turn: turns.remove(&r.id),
                reactions: reactions.remove(&r.id),
                client_msg_id: r.client_msg_id,
                role: r.role,
                content: r.content,
                sent_at: r.sent_at,
                channel: r.channel,
                read_at: r.read_at,
                image: r.image,
                image_withheld: r.image_withheld,
                reply_to_message_id: parse_anchor(r.reply_to_message_id),
                user_message_id: r.user_message_id,
                action: r.action.as_ref().and_then(
                    crate::routes::companion_stream::UserActionView::from_metadata_action,
                ),
                reaction: crate::routes::reaction::reaction_view(r.reaction, r.reacted_at),
                sources: crate::routes::companion::WebSourceView::list(r.sources.as_ref()),
                occasion: r
                    .proactive
                    .as_deref()
                    .and_then(crate::routes::session_open::GreetingOccasion::from_name),
                speaker_session_id: r.speaker_session_id,
                joined: crate::routes::companion::joined_view(r.joined.as_ref()),
            })
            .collect();
    let total = messages.len();

    Ok(Json(BffHistoryResponse {
        session_id,
        messages,
        total,
    }))
}

/// Cold-mount bundle: resolves (or creates) the session and returns its slim
/// history in one round-trip (collapses the FE's start + history calls).
///
/// Affinity is intentionally NOT bundled here: a client reads it from the two
/// dedicated routes (`/bff/v1/comp/affinity/{sid}` for the absolute value,
/// `.../event` for the per-turn delta), so a cold mount that does not need a
/// relationship pays nothing for one.
#[utoipa::path(
    post,
    path = "/bff/v1/comp/chat/start",
    tag = "bff-companion",
    request_body = BffStartRequest,
    responses(
        (status = 200, body = BffStartResponse),
        (status = 400, description = "missing genome_id and no existing instance"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your instance"),
        (status = 404, description = "instance/genome not found")
    ),
    security(("bearer" = []))
)]
async fn bff_start_chat(
    State(state): State<AppState>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<BffStartRequest>,
) -> Result<Json<BffStartResponse>, AppError> {
    let canonical_req = StartChatRequest::from(&req);
    let resolved = resolve_or_create_session(&state, user_id, &canonical_req).await?;

    // Brand-new sessions have no messages — skip the history round-trip.
    let history = if resolved.is_new {
        Vec::new()
    } else {
        let history_limit = req.history_limit.unwrap_or(50).clamp(1, 50);
        let rows = ChatRepo { pool: &state.pool }
            .history_slim(resolved.session_id, history_limit, 0)
            .await?;
        let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
        let now = chrono::Utc::now();
        let mut receipts =
            crate::routes::life_choices::receipts_for(&state.pool, &ids, now).await?;
        let mut dates = crate::pipeline::activity::receipts_for(&state.pool, &ids, now).await?;
        let mut turns = crate::routes::companion_async::turns_for(&state.pool, &ids).await?;
        rows.into_iter()
            .map(|r| BffHistoryEntry {
                id: r.id,
                life_choice: receipts.remove(&r.id),
                activity: dates.remove(&r.id),
                turn: turns.remove(&r.id),
                // The start route resolves 1:1 sessions only.
                reactions: None,
                client_msg_id: r.client_msg_id,
                role: r.role,
                content: r.content,
                sent_at: r.sent_at,
                channel: r.channel,
                read_at: r.read_at,
                image: r.image,
                image_withheld: r.image_withheld,
                reply_to_message_id: parse_anchor(r.reply_to_message_id),
                user_message_id: r.user_message_id,
                action: r.action.as_ref().and_then(
                    crate::routes::companion_stream::UserActionView::from_metadata_action,
                ),
                reaction: crate::routes::reaction::reaction_view(r.reaction, r.reacted_at),
                sources: crate::routes::companion::WebSourceView::list(r.sources.as_ref()),
                occasion: r
                    .proactive
                    .as_deref()
                    .and_then(crate::routes::session_open::GreetingOccasion::from_name),
                speaker_session_id: r.speaker_session_id,
                joined: crate::routes::companion::joined_view(r.joined.as_ref()),
            })
            .collect()
    };

    Ok(Json(BffStartResponse {
        session_id: resolved.session_id,
        instance_id: resolved.instance_id,
        persona_name: resolved.persona_name,
        is_new: resolved.is_new,
        history,
    }))
}

// ─── Router ─────────────────────────────────────────────────────────

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(bff_get_history))
        .routes(routes!(bff_start_chat))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
    };
    use serde_json::json;
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_byoc_instance_with_key, seed_genome, seed_instance,
        seed_session, send_request,
    };

    fn bff_history_request(token: &str, session_id: Uuid, query: &str) -> Request<Body> {
        Request::builder()
            .method("GET")
            .uri(format!("/bff/v1/comp/chat/{session_id}/history{query}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_carries_the_speaker(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let member = seed_session(&pool, user_id, instance_id).await;
        let g = eros_engine_store::group::GroupRepo { pool: &pool }
            .create(user_id, None, &[member])
            .await
            .unwrap()
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, speaker_session_id) \
             VALUES ($1, 'assistant', 'hi', $2)",
        )
        .bind(g.id)
        .bind(member)
        .execute(&pool)
        .await
        .unwrap();

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        let (status, body) = send_request(&mut app, bff_history_request(&token, g.id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");
        assert_eq!(
            body["messages"][0]["speaker_session_id"],
            member.to_string()
        );
    }

    /// The pages a reply's search returned read back on its row; a row
    /// without any has no key (spec 2026-12-27-web-search-design.md §4).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_carries_the_sources_of_a_reply(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Nova").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let pages = serde_json::json!([{"title": "T", "url": "https://a.example/1"}]);
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', 'who won', NULL, now() - interval '1 second'), \
                    ($1, 'assistant', 'they did', jsonb_build_object('sources', $2::jsonb), now())",
        )
        .bind(session_id)
        .bind(&pages)
        .execute(&pool)
        .await
        .unwrap();
        let jwt = mint_test_jwt(user_id);
        let mut router = build_router(test_state(pool.clone()));
        let (status, body) = send_request(
            &mut router,
            Request::builder()
                .uri(format!("/bff/v1/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["messages"][0].get("sources").is_none(), "{body}");
        assert_eq!(body["messages"][1]["sources"], pages, "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_returns_slim_messages_in_order(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        // Seed three rows directly so we don't depend on pipeline::run.
        // Explicit, strictly-increasing sent_at: a single multi-row INSERT
        // shares one now() across all rows, so ORDER BY sent_at would tie and
        // the result order would be undefined.
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'alpha', now() - interval '2 seconds'),
                    ($1, 'assistant', 'beta', now() - interval '1 second'),
                    ($1, 'user', 'gamma', now())",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");

        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[0]["content"], "alpha");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[2]["content"], "gamma");

        // No extracted_facts on any row — pure projection.
        for m in messages {
            assert!(
                m.get("extracted_facts").is_none(),
                "BFF slim DTO must not expose extracted_facts; got {m}"
            );
        }

        // `total` reflects page count, not grand total.
        assert_eq!(body["total"], 3);
        assert_eq!(body["session_id"], json!(session_id.to_string()));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_entries_carry_row_id_and_client_msg_id(pool: PgPool) {
        // The slim history must expose the engine's chat_messages primary key
        // (`id`, a UUID) plus the stream-time `client_msg_id` (nullable), so the
        // FE can reconcile persisted rows against both the DB key and its own
        // optimistic message ids.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        let id_with = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_messages (session_id, role, content, client_msg_id, sent_at) \
             VALUES ($1, 'user', 'alpha', 'c_alpha', now() - interval '1 second') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let id_without = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'assistant', 'beta', now()) RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");

        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 2);
        // Oldest-first: the user row carrying a client_msg_id.
        assert_eq!(
            messages[0]["id"].as_str(),
            Some(id_with.to_string().as_str()),
            "id must be the raw chat_messages UUID; got {body}"
        );
        assert_eq!(messages[0]["client_msg_id"].as_str(), Some("c_alpha"));
        // Assistant row had no client_msg_id → serialized as null.
        assert_eq!(
            messages[1]["id"].as_str(),
            Some(id_without.to_string().as_str())
        );
        assert!(
            messages[1]["client_msg_id"].is_null(),
            "absent client_msg_id must be null; got {body}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_default_limit_is_50(pool: PgPool) {
        // Intentional divergence from canonical /comp/.../history which
        // defaults to 20. Spec §2.2.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        // Insert 60 rows; BFF default should return 50.
        for n in 0..60 {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content) \
                 VALUES ($1, 'user', $2)",
            )
            .bind(session_id)
            .bind(format!("m{n}"))
            .execute(&pool)
            .await
            .unwrap();
        }

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["messages"].as_array().unwrap().len(), 50);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_clamps_limit_to_50(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        for n in 0..60 {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content) \
                         VALUES ($1, 'user', $2)",
            )
            .bind(session_id)
            .bind(format!("m{n}"))
            .execute(&pool)
            .await
            .unwrap();
        }

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            bff_history_request(&token, session_id, "?limit=999"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["messages"].as_array().unwrap().len(), 50);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_pages_before_an_anchor(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'm0', now() - interval '3 seconds'), \
                    ($1, 'assistant', 'm1', now() - interval '2 seconds'), \
                    ($1, 'user', 'm2', now() - interval '1 second'), \
                    ($1, 'assistant', 'm3', now()) \
             RETURNING id",
        )
        .bind(session_id)
        .fetch_all(&pool)
        .await
        .unwrap();

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        let contents = |body: &serde_json::Value| {
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["content"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };

        let (status, body) = send_request(
            &mut app,
            bff_history_request(&token, session_id, &format!("?before={}&limit=2", ids[3])),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");
        assert_eq!(contents(&body), vec!["m1", "m2"]);
        assert_eq!(body["total"], 2);

        // `offset` does not shift a cursor page.
        let (status, body) = send_request(
            &mut app,
            bff_history_request(
                &token,
                session_id,
                &format!("?before={}&limit=2&offset=1", ids[3]),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");
        assert_eq!(contents(&body), vec!["m1", "m2"]);

        // Before the oldest row: an empty page is the start of history.
        let (status, body) = send_request(
            &mut app,
            bff_history_request(&token, session_id, &format!("?before={}", ids[0])),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");
        assert!(contents(&body).is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_404_on_an_anchor_outside_the_session(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        // The same user's other session: ownership of the route's session does
        // not make another session's row a valid anchor.
        let other_session = seed_session(&pool, user_id, instance_id).await;
        let foreign: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', 'elsewhere') RETURNING id",
        )
        .bind(other_session)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        for cursor in ["before", "after", "around"] {
            for anchor in [foreign, Uuid::new_v4()] {
                let (status, body) = send_request(
                    &mut app,
                    bff_history_request(&token, session_id, &format!("?{cursor}={anchor}")),
                )
                .await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{cursor}: got body: {body}");
            }
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_pages_after_and_around_an_anchor(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'm0', now() - interval '3 seconds'), \
                    ($1, 'assistant', 'm1', now() - interval '2 seconds'), \
                    ($1, 'user', 'm2', now() - interval '1 second'), \
                    ($1, 'assistant', 'm3', now()) \
             RETURNING id",
        )
        .bind(session_id)
        .fetch_all(&pool)
        .await
        .unwrap();

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        for (query, expected) in [
            (format!("?after={}&limit=2", ids[0]), vec!["m1", "m2"]),
            // After the newest row: an empty page means caught up.
            (format!("?after={}", ids[3]), vec![]),
            (
                format!("?around={}&limit=3", ids[2]),
                vec!["m1", "m2", "m3"],
            ),
        ] {
            let (status, body) =
                send_request(&mut app, bff_history_request(&token, session_id, &query)).await;
            assert_eq!(status, StatusCode::OK, "{query}: got body: {body}");
            let contents: Vec<&str> = body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["content"].as_str().unwrap())
                .collect();
            assert_eq!(contents, expected, "{query}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_rejects_more_than_one_cursor(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', 'm0') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        let (status, body) = send_request(
            &mut app,
            bff_history_request(&token, session_id, &format!("?before={id}&around={id}")),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "got body: {body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_401_without_bearer(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);

        let req = Request::builder()
            .uri(format!("/bff/v1/comp/chat/{session_id}/history"))
            .body(Body::empty())
            .unwrap();
        let (status, _body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_403_on_other_users_session(pool: PgPool) {
        let owner = Uuid::new_v4();
        let intruder = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(intruder);

        let (status, _body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_404_on_missing_session(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let missing = Uuid::new_v4();
        let (status, _body) =
            send_request(&mut app, bff_history_request(&token, missing, "")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    // ─── Plan C: POST /bff/v1/comp/chat/start tests ─────────────────

    fn bff_start_request(token: &str, body: serde_json::Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/bff/v1/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_brand_new_session_returns_empty_history(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;

        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");

        assert!(body["is_new"].as_bool().unwrap());
        assert_eq!(body["persona_name"], "Aria");
        assert!(body["session_id"].is_string());
        assert!(body["instance_id"].is_string());
        assert!(body["history"].as_array().unwrap().is_empty());
        // Bootstrap no longer bundles affinity — the field must be absent.
        assert!(body.get("affinity").is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_opens_a_byoc_instance_with_a_null_name(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (byoc, _) = seed_byoc_instance_with_key(&pool, owner).await;
        let token = mint_test_jwt(owner);
        let mut app = build_router(test_state(pool.clone()));

        let (status, body) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "instance_id": byoc })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={body}");
        assert!(body["persona_name"].is_null(), "body={body}");
        assert_eq!(body["instance_id"], byoc.to_string());
        assert!(body["is_new"].as_bool().unwrap());
        assert!(body["history"].as_array().unwrap().is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_resumed_session_returns_history(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        // Explicit, strictly-increasing sent_at so the two rows order
        // deterministically — a single multi-row INSERT shares one now().
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'hello', now() - interval '1 second'), \
                    ($1, 'assistant', 'hi back', now())",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        assert!(!body["is_new"].as_bool().unwrap());
        assert_eq!(body["session_id"], json!(session_id.to_string()));
        let history = body["history"].as_array().expect("history array");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["role"], "user");
        assert_eq!(history[0]["content"], "hello");
        assert_eq!(history[1]["role"], "assistant");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_flags_image_turns(pool: PgPool) {
        // `image: true` is present only on rows carrying the `metadata.image`
        // marker — the discovery half of the image-request recovery endpoint
        // (spec 2026-08-21-image-turn-discovery-design.md). Every other row
        // omits the key rather than sending false; a NULL metadata column
        // must decode as omitted, not error.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, assistant_action_type, metadata, sent_at) \
             VALUES ($1, 'user', 'draw yourself', NULL, NULL, now() - interval '2 seconds'), \
                    ($1, 'assistant', 'sure', 'reply', NULL, now() - interval '1 second'), \
                    ($1, 'assistant', '', 'reply', \
                     '{\"image\": {\"prompt\": \"dusk\", \"image_ref\": \"previous\"}}', now())",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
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
        assert_eq!(messages[2]["image"], json!(true), "image turn is flagged");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_bundle_flags_image_turns(pool: PgPool) {
        // The cold-mount start bundle serializes history through the same DTO
        // and must inherit the flag — it is the path a cold mount actually
        // uses (spec 2026-08-21-image-turn-discovery-design.md §3).
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, assistant_action_type, metadata, sent_at) \
             VALUES ($1, 'assistant', 'sure', 'reply', NULL, now() - interval '1 second'), \
                    ($1, 'assistant', '', 'reply', \
                     '{\"image\": {\"prompt\": \"dusk\", \"image_ref\": \"previous\"}}', now())",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");
        assert_eq!(body["session_id"], json!(session_id.to_string()));
        let history = body["history"].as_array().expect("history array");
        assert_eq!(history.len(), 2);
        assert!(
            history[0].get("image").is_none(),
            "plain assistant row omits the key: {}",
            history[0]
        );
        assert_eq!(history[1]["image"], json!(true), "image turn is flagged");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_history_limit_clamped_to_50(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        for n in 0..60 {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content) \
                         VALUES ($1, 'user', $2)",
            )
            .bind(session_id)
            .bind(format!("m{n}"))
            .execute(&pool)
            .await
            .unwrap();
        }

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            bff_start_request(
                &token,
                json!({ "genome_id": genome_id, "history_limit": 999 }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["history"].as_array().unwrap().len(), 50);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_does_not_bundle_affinity(pool: PgPool) {
        // Bootstrap is decoupled from affinity: even with a pre-seeded affinity
        // row present, the start response
        // carries no `affinity` field. The FE reads affinity separately.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.companion_affinity (session_id, user_id, instance_id, warmth) \
             VALUES ($1, $2, $3, 0.42)",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            body.get("affinity").is_none(),
            "start must not bundle affinity; got {body}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_exposes_reply_to_message_id_on_quoted_rows(pool: PgPool) {
        // The anchor is written by the send path onto the user row's
        // `metadata.reply_to_message_id`; history must hand it back so a cold
        // mount can re-render the quote. A turn whose anchor failed to resolve
        // carries `reply_to_error` instead — audit-only, never surfaced.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        let anchor: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'the earlier plan', now() - interval '3 seconds') \
             RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, metadata, sent_at) \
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

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");

        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 3);

        let quoting = messages
            .iter()
            .find(|m| m["content"] == "wait, about that")
            .expect("quoting row");
        assert_eq!(
            quoting["reply_to_message_id"],
            json!(anchor.to_string()),
            "the quoting row must carry its anchor; got {quoting}"
        );

        let anchored = messages
            .iter()
            .find(|m| m["content"] == "the earlier plan")
            .expect("anchor row");
        assert!(
            anchored.get("reply_to_message_id").is_none(),
            "an ordinary row must omit reply_to_message_id; got {anchored}"
        );

        let failed = messages
            .iter()
            .find(|m| m["content"] == "stale quote")
            .expect("failed-anchor row");
        assert!(
            failed.get("reply_to_message_id").is_none(),
            "an unresolved anchor has no bubble to point at; got {failed}"
        );
        assert!(
            failed.get("reply_to_error").is_none(),
            "reply_to_error stays audit-only; got {failed}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_carries_user_message_id_on_replies_and_error_notices(pool: PgPool) {
        // #295: a `system_error` notice is written after the client has already
        // disconnected, so history is the only place it can be read — and it is
        // useless without the turn it belongs to. Assistant rows carry the same
        // field; user rows omit it.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        let driving: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'hi', now() - interval '3 seconds') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, user_message_id, sent_at) \
             VALUES ($1, 'assistant', 'hey', $2, now() - interval '2 seconds'),
                    ($1, 'system_error', '出错了', $2, now() - interval '1 second')",
        )
        .bind(session_id)
        .bind(driving)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");

        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 3);
        for role in ["assistant", "system_error"] {
            let m = messages
                .iter()
                .find(|m| m["role"] == role)
                .unwrap_or_else(|| panic!("{role} row"));
            assert_eq!(
                m["user_message_id"],
                json!(driving.to_string()),
                "a {role} row names the turn it belongs to; got {m}"
            );
        }
        let u = messages
            .iter()
            .find(|m| m["role"] == "user")
            .expect("user row");
        assert!(
            u.get("user_message_id").is_none(),
            "the driving row itself omits the key; got {u}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_survives_a_malformed_reply_anchor(pool: PgPool) {
        // `metadata` is unconstrained JSONB. A `::uuid` cast in the projection
        // would fail the WHOLE page on one bad value; the anchor is carried as
        // text and parsed per row instead, so a junk value costs its own key
        // and nothing else.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', 'junk string', \
                     '{\"reply_to_message_id\": \"not-a-uuid\"}'::jsonb, \
                     now() - interval '3 seconds'),
                    ($1, 'user', 'junk number', \
                     '{\"reply_to_message_id\": 42}'::jsonb, \
                     now() - interval '2 seconds'),
                    ($1, 'user', 'json null', \
                     '{\"reply_to_message_id\": null}'::jsonb, \
                     now() - interval '1 second')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "the page still renders: {body}");

        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 3, "every row survives: {body}");
        for m in messages {
            assert!(
                m.get("reply_to_message_id").is_none(),
                "an unparseable anchor is dropped, not surfaced; got {m}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_returns_a_tip_as_an_action(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', \
                     '{\"action\": {\"type\": \"tip\", \"amount_usd\": 20.0, \"response\": \"refuse\"}, \
                       \"tier\": \"gold\", \"prompt_traits\": [\"nsfw\"]}'::jsonb, \
                     now() - interval '2 seconds'),
                    ($1, 'user', 'hello', '{\"tier\": \"silver\"}'::jsonb, now() - interval '1 second')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");

        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[0]["action"],
            json!({"type": "tip", "amount_usd": 20.0, "response": "refuse"})
        );
        assert!(messages[1].get("action").is_none(), "{}", messages[1]);
        for m in messages {
            assert!(m.get("tips_amount_usd").is_none(), "{m}");
            assert!(m.get("metadata").is_none(), "{m}");
            assert!(m.get("tier").is_none(), "{m}");
            assert!(m.get("prompt_traits").is_none(), "{m}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_drops_a_malformed_tip_action(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', 'a', \
                     '{\"action\": {\"type\": \"tip\", \"amount_usd\": \"twenty\"}}'::jsonb, \
                     now() - interval '3 seconds'),
                    ($1, 'user', 'b', \
                     '{\"action\": {\"type\": \"tip\", \"amount_usd\": {\"usd\": 20}}}'::jsonb, \
                     now() - interval '2 seconds'),
                    ($1, 'user', 'c', \
                     '{\"action\": {\"type\": \"tip\", \"amount_usd\": 20.0}}'::jsonb, \
                     now() - interval '1 second')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = test_state(pool);
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);
        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "the page still renders: {body}");
        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 3, "every row survives: {body}");
        assert!(messages[0].get("action").is_none(), "{}", messages[0]);
        assert!(messages[1].get("action").is_none(), "{}", messages[1]);
        assert_eq!(
            messages[2]["action"],
            json!({"type": "tip", "amount_usd": 20.0})
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_matches_canonical_start_session_id(pool: PgPool) {
        // Same input on both endpoints should resolve to the same session for the
        // same JWT user. Confirms resolve_or_create_session is the only mover.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        // First: canonical
        let req = Request::builder()
            .method("POST")
            .uri("/comp/chat/start")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({ "genome_id": genome_id })).unwrap(),
            ))
            .unwrap();
        let (status, canon) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        let canonical_session_id = canon["session_id"].as_str().unwrap().to_string();

        // Then: BFF on the same input — must resume the same session.
        let (status, bff) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(bff["session_id"].as_str().unwrap(), canonical_session_id);
        assert!(!bff["is_new"].as_bool().unwrap()); // canonical already created it
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_voice_channel_is_isolated_from_text(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        // 1. Text start creates the text session.
        let (status, text1) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={text1}");
        assert!(text1["is_new"].as_bool().unwrap());

        // 2. Voice start must NOT resume it — it creates a separate session.
        let (status, voice1) = send_request(
            &mut app,
            bff_start_request(
                &token,
                json!({ "genome_id": genome_id, "channel": "voice" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={voice1}");
        assert!(voice1["is_new"].as_bool().unwrap());
        assert_ne!(voice1["session_id"], text1["session_id"]);

        // 3. A second voice start resumes the SAME voice session.
        let (_status, voice2) = send_request(
            &mut app,
            bff_start_request(
                &token,
                json!({ "genome_id": genome_id, "channel": "voice" }),
            ),
        )
        .await;
        assert!(!voice2["is_new"].as_bool().unwrap());
        assert_eq!(voice2["session_id"], voice1["session_id"]);

        // 4. Text start still resumes the TEXT session, even though the voice
        //    session is more recent.
        let (_status, text2) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert!(!text2["is_new"].as_bool().unwrap());
        assert_eq!(text2["session_id"], text1["session_id"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_force_new_creates_fresh_session(pool: PgPool) {
        // Proves `force_new` survives the wire + the literal
        // `From<&BffStartRequest> for StartChatRequest` impl — with
        // `#[serde(default)]` on the field, a forgotten copy in that impl
        // would silently drop it instead of failing loudly.
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, first) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={first}");
        assert!(first["is_new"].as_bool().unwrap());
        let first_id = first["session_id"].as_str().unwrap().to_string();

        let (status, second) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id, "force_new": true })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body={second}");
        assert!(
            second["is_new"].as_bool().unwrap(),
            "force_new must produce is_new: true; got {second}"
        );
        assert_ne!(second["session_id"].as_str().unwrap(), first_id);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_rejects_invalid_channel(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let state = test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_test_jwt(user_id);

        let (status, _body) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id, "channel": "sms" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_carries_read_at_only_on_stamped_rows(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;

        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at, read_at) \
             VALUES ($1, 'user', 'hello', now() - interval '2 seconds', NULL), \
                    ($1, 'assistant', 'hey', now() - interval '1 second', now())",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");

        let messages = body["messages"].as_array().expect("messages array");
        let stamped = messages.iter().find(|m| m["role"] == "assistant").unwrap();
        assert!(
            stamped["read_at"].is_string(),
            "a stamped row carries read_at; got {stamped}"
        );
        let unread = messages.iter().find(|m| m["role"] == "user").unwrap();
        assert!(
            unread.get("read_at").is_none(),
            "an unread row omits the key rather than sending null; got {unread}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_names_the_occasion_of_a_proactive_row(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'hello', now() - interval '3 seconds'), \
                    ($1, 'assistant', 'hey', now() - interval '2 seconds')",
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

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        let (status, body) =
            send_request(&mut app, bff_history_request(&token, session_id, "")).await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");

        let messages = body["messages"].as_array().expect("messages array");
        let by = |content: &str| {
            messages
                .iter()
                .find(|m| m["content"] == content)
                .unwrap_or_else(|| panic!("no row {content}: {body}"))
        };
        assert_eq!(by("我想先分开一阵子")["occasion"], json!("life_choice"));
        assert!(
            by("hey").get("occasion").is_none(),
            "an ordinary reply omits the key rather than sending null"
        );
        assert!(by("hello").get("occasion").is_none());
    }

    /// Her ask (a declined choice) and her reply, 2 and 1 seconds ago;
    /// returns the ask row's id.
    async fn seed_declined_ask(pool: &PgPool, session_id: Uuid) -> Uuid {
        let ask_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, assistant_action_type, \
                                               metadata, sent_at) \
             VALUES ($1, 'assistant', '我想先分开一阵子', 'proactive', \
                     '{\"proactive\":\"life_choice\"}', now() - interval '2 seconds') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.life_choices \
               (session_id, kind, status, tier_gap, asked_at, resolved_at, message_id) \
             VALUES ($1, 'ask_for_space', 'declined', 3, now() - interval '2 seconds', \
                     now() - interval '1 second', $2)",
        )
        .bind(session_id)
        .bind(ask_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, assistant_action_type, \
                                               metadata, sent_at) \
             VALUES ($1, 'assistant', '你不同意，我很难过', 'proactive', \
                     '{\"proactive\":\"life_choice\"}', now() - interval '1 second')",
        )
        .bind(session_id)
        .execute(pool)
        .await
        .unwrap();
        ask_id
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_history_carries_the_receipt_even_on_a_one_row_page(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        let ask_id = seed_declined_ask(&pool, session_id).await;

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        let (status, body) = send_request(
            &mut app,
            bff_history_request(&token, session_id, &format!("?limit=1&around={ask_id}")),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "got body: {body}");
        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 1, "{body}");
        assert_eq!(messages[0]["id"], json!(ask_id.to_string()));
        assert_eq!(messages[0]["life_choice"]["status"], json!("declined"));
        assert_eq!(messages[0]["life_choice"]["kind"], json!("ask_for_space"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bff_start_carries_the_receipt(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        seed_declined_ask(&pool, session_id).await;

        let mut app = build_router(test_state(pool));
        let token = mint_test_jwt(user_id);
        let (status, body) = send_request(
            &mut app,
            bff_start_request(&token, json!({ "genome_id": genome_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["session_id"], json!(session_id.to_string()));
        let history = body["history"].as_array().expect("history array");
        let ask = history
            .iter()
            .find(|m| m["content"] == "我想先分开一阵子")
            .unwrap_or_else(|| panic!("{body}"));
        assert_eq!(ask["life_choice"]["status"], json!("declined"));
        let reply = history
            .iter()
            .find(|m| m["content"] == "你不同意，我很难过")
            .unwrap();
        assert!(reply.get("life_choice").is_none(), "her reply carries none");
    }

    #[test]
    fn user_action_view_parses_stored_actions_and_drops_garbage() {
        use crate::routes::companion_stream::UserActionView;
        let v = UserActionView::from_metadata_action(&serde_json::json!(
            {"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 2, "response": "refuse"}
        ))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&v).unwrap(),
            serde_json::json!({"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 2, "response": "refuse"})
        );
        let undecided =
            UserActionView::from_metadata_action(&serde_json::json!({"type": "kiss"})).unwrap();
        assert_eq!(
            serde_json::to_value(&undecided).unwrap(),
            serde_json::json!({"type": "kiss"})
        );
        assert!(
            UserActionView::from_metadata_action(&serde_json::json!({"type": "bogus"})).is_none()
        );
        assert!(UserActionView::from_metadata_action(&serde_json::json!("kiss")).is_none());
    }

    /// Every response that lists history rows says how a user row's turn
    /// stands (spec 2026-12-27-async-burst-merge-design.md §6).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_rows_say_how_their_turn_stands(pool: PgPool) {
        use eros_engine_store::chat_queue::{ChatQueueRepo, EnqueueOutcome};
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&pool, "Aria").await;
        let instance_id = seed_instance(&pool, genome_id, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'spoken', now() - interval '2 minutes'), \
                    ($1, 'assistant', 'hi', now() - interval '1 minute')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let repo = ChatQueueRepo { pool: &pool };
        let mut sent = Vec::new();
        for key in ["01JX0000000000000000000T1A", "01JX0000000000000000000T2A"] {
            let EnqueueOutcome::Queued {
                user_message_id, ..
            } = repo
                .enqueue_user_message(
                    session_id,
                    "line",
                    key,
                    "user",
                    None,
                    user_id,
                    &json!({}),
                    20,
                )
                .await
                .unwrap()
            else {
                panic!("expected Queued");
            };
            sent.push(user_message_id);
        }
        let turn = repo.claim_next().await.unwrap().unwrap();
        assert_eq!(turn.user_message_id, sent[1]);

        let mut app = build_router(test_state(pool.clone()));
        let token = mint_test_jwt(user_id);
        for (queue_status, status) in [("claimed", "pending"), ("done", "answered")] {
            sqlx::query("UPDATE engine.chat_turn_queue SET status = $2 WHERE id = $1")
                .bind(turn.queue_id)
                .bind(queue_status)
                .execute(&pool)
                .await
                .unwrap();
            let canonical = Request::builder()
                .uri(format!("/comp/chat/{session_id}/history"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap();
            for (request, list) in [
                (canonical, "messages"),
                (bff_history_request(&token, session_id, ""), "messages"),
                (
                    bff_start_request(&token, json!({ "genome_id": genome_id })),
                    "history",
                ),
            ] {
                let (code, body) = send_request(&mut app, request).await;
                assert_eq!(code, StatusCode::OK, "{body}");
                let rows = body[list].as_array().unwrap();
                assert_eq!(rows.len(), 4);
                assert!(rows[0].get("turn").is_none(), "no queue row: {body}");
                assert!(rows[1].get("turn").is_none(), "an assistant row: {body}");
                assert_eq!(
                    rows[2]["turn"],
                    json!({ "status": status, "merged_into": sent[1] })
                );
                assert_eq!(rows[3]["turn"], json!({ "status": status }));
            }
        }
    }
}
