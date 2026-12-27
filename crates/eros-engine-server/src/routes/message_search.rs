// SPDX-License-Identifier: AGPL-3.0-only
//! Search one user's messages across every persona
//! (spec 2026-12-27-message-search-design.md).

use axum::extract::{Extension, Path, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_store::chat::{ChatRepo, MessageHit, MessageSearch};

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::routes::companion::require_session_for_user;
use crate::state::AppState;

const DEFAULT_LIMIT: i64 = 20;
const MAX_LIMIT: i64 = 50;
const MAX_QUERY_CHARS: usize = 100;

/// A kind of conversation; `activity` is a date.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchChannel {
    Text,
    Voice,
    Group,
    Activity,
}

impl SearchChannel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Voice => "voice",
            Self::Group => "group",
            Self::Activity => "activity",
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MessageSearchRequest {
    /// 1 to 100 characters. Split into words on whitespace; a message matches
    /// when it contains every word, in any order, ignoring case.
    #[schema(min_length = 1, max_length = 100)]
    pub q: String,
    /// Only this conversation.
    pub session_id: Option<Uuid>,
    /// Only conversations of these kinds, at least one. Absent: every kind.
    #[schema(min_items = 1)]
    pub channels: Option<Vec<SearchChannel>>,
    /// Default 20, clamped to 1..=50.
    pub limit: Option<i64>,
    /// RFC 3339; with `before_id`, the `next` of the previous page. Absent:
    /// start at the newest match.
    pub before: Option<DateTime<Utc>>,
    /// Comes with `before`.
    pub before_id: Option<Uuid>,
}

impl MessageSearchRequest {
    /// The words of `q`. A control character separates words too: Postgres
    /// takes no NUL in a text.
    fn words(&self) -> Result<Vec<String>, AppError> {
        if self.q.chars().count() > MAX_QUERY_CHARS {
            return Err(AppError::BadRequest(format!(
                "q exceeds {MAX_QUERY_CHARS} characters"
            )));
        }
        let words: Vec<String> = self
            .q
            .split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect();
        if words.is_empty() {
            return Err(AppError::BadRequest("q has no word to search for".into()));
        }
        Ok(words)
    }

    fn channel_names(&self) -> Result<Option<Vec<String>>, AppError> {
        match self.channels.as_deref() {
            Some([]) => Err(AppError::BadRequest("channels is empty".into())),
            Some(channels) => Ok(Some(
                channels.iter().map(|c| c.as_str().to_owned()).collect(),
            )),
            None => Ok(None),
        }
    }

    fn cursor(&self) -> Result<Option<(DateTime<Utc>, Uuid)>, AppError> {
        match (self.before, self.before_id) {
            (Some(at), Some(id)) => Ok(Some((at, id))),
            (None, None) => Ok(None),
            _ => Err(AppError::BadRequest(
                "before and before_id come together".into(),
            )),
        }
    }
}

/// One message that matched.
#[derive(Debug, Serialize, ToSchema)]
pub struct FoundMessage {
    pub id: Uuid,
    pub session_id: Uuid,
    /// The conversation's kind: `text`, `voice`, `group` or `activity`.
    pub channel: String,
    /// The persona of the conversation. In a group, the persona who spoke;
    /// `null` on the user's own message there.
    pub instance_id: Option<Uuid>,
    /// On a persona's message in a group, the member who spoke; otherwise
    /// `null`.
    pub speaker_session_id: Option<Uuid>,
    /// `user` or `assistant`.
    pub role: String,
    /// The whole message.
    pub content: String,
    pub sent_at: DateTime<Utc>,
}

impl From<MessageHit> for FoundMessage {
    fn from(h: MessageHit) -> Self {
        Self {
            id: h.id,
            session_id: h.session_id,
            channel: h.channel,
            instance_id: h.instance_id,
            speaker_session_id: h.speaker_session_id,
            role: h.role,
            content: h.content,
            sent_at: h.sent_at,
        }
    }
}

/// Pass both fields back as `before` + `before_id`.
#[derive(Debug, Serialize, ToSchema)]
pub struct MessageSearchCursor {
    pub sent_at: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MessageSearchResponse {
    /// Newest first.
    pub messages: Vec<FoundMessage>,
    /// Present iff the page is full; `null` means the walk is complete.
    pub next: Option<MessageSearchCursor>,
}

/// Search the user's messages with every persona, newest first.
///
/// Covers both sides of every conversation the user has not deleted. Open a
/// result with `GET /bff/v1/comp/chat/{session_id}/history?around={id}`.
#[utoipa::path(
    post,
    path = "/v2/comp/user/{user_id}/messages/search",
    tag = "companion",
    params(("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)")),
    request_body = MessageSearchRequest,
    responses(
        (status = 200, body = MessageSearchResponse),
        (status = 400, description = "`q` has no word or is over 100 characters, \
            `channels` is empty, or `before` without `before_id` or the reverse"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT, or not your session"),
        (status = 404, description = "session not found"),
        (status = 422, description = "malformed body, or an unknown value in `channels`")
    ),
    security(("bearer" = []))
)]
async fn search_messages(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
    Json(req): Json<MessageSearchRequest>,
) -> Result<Json<MessageSearchResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let words = req.words()?;
    let channels = req.channel_names()?;
    let before = req.cursor()?;
    if let Some(session_id) = req.session_id {
        require_session_for_user(&state, session_id, user_id).await?;
    }
    let limit = req.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let search = MessageSearch {
        words: &words,
        session_id: req.session_id,
        channels: channels.as_deref(),
        before,
    };
    let hits = ChatRepo { pool: &state.pool }
        .search_messages(user_id, search, limit)
        .await?;
    let next = if hits.len() as i64 == limit {
        hits.last().map(|h| MessageSearchCursor {
            sent_at: h.sent_at,
            id: h.id,
        })
    } else {
        None
    };
    Ok(Json(MessageSearchResponse {
        messages: hits.into_iter().map(FoundMessage::from).collect(),
        next,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(search_messages))
}

#[cfg(test)]
mod tests {
    use axum::body::{to_bytes, Body};
    use axum::http::{header, Method, Request, StatusCode};
    use axum::Router;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use tower::ServiceExt;
    use uuid::Uuid;

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_persona_instance, seed_session,
    };

    async fn search(
        app: &Router,
        user: Uuid,
        as_user: Option<Uuid>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri(format!("/v2/comp/user/{user}/messages/search"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(as_user) = as_user {
            let token = mint_test_jwt(as_user);
            req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let resp = app
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// A user message sent `secs` after 2026-12-27T00:00:00.123456Z.
    async fn seed_message(pool: &PgPool, session: Uuid, content: &str, secs: f64) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', $2, '2026-12-27T00:00:00.123456Z'::timestamptz + make_interval(secs => $3)) \
             RETURNING id",
        )
        .bind(session)
        .bind(content)
        .bind(secs)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// A user with one text session: the user, the persona instance, the session.
    async fn seed_user(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(pool, user).await;
        let session = seed_session(pool, user, instance).await;
        (user, instance, session)
    }

    fn ids(body: &Value) -> Vec<&str> {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn finds_pages_and_ends(pool: PgPool) {
        let (user, instance, session) = seed_user(&pool).await;
        let mut seeded = Vec::new();
        for secs in 0..3 {
            seeded.push(seed_message(&pool, session, "去看电影", secs as f64).await);
        }
        let app = build_router(test_state(pool.clone()));

        let (status, body) = search(&app, user, Some(user), json!({"q": "电影", "limit": 2})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body,
            json!({
                "messages": [
                    {
                        "id": seeded[2], "session_id": session, "channel": "text",
                        "instance_id": instance, "speaker_session_id": null, "role": "user",
                        "content": "去看电影", "sent_at": "2026-12-27T00:00:02.123456Z"
                    },
                    {
                        "id": seeded[1], "session_id": session, "channel": "text",
                        "instance_id": instance, "speaker_session_id": null, "role": "user",
                        "content": "去看电影", "sent_at": "2026-12-27T00:00:01.123456Z"
                    }
                ],
                "next": {"sent_at": "2026-12-27T00:00:01.123456Z", "id": seeded[1]}
            })
        );

        let next = json!({
            "q": "电影", "limit": 2,
            "before": body["next"]["sent_at"], "before_id": body["next"]["id"]
        });
        let (status, body) = search(&app, user, Some(user), next).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(ids(&body), [seeded[0].to_string()]);
        assert_eq!(body["next"], Value::Null);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn filters_by_channels(pool: PgPool) {
        let (user, instance, text) = seed_user(&pool).await;
        let voice = seed_session(&pool, user, instance).await;
        sqlx::query("UPDATE engine.chat_sessions SET channel = 'voice' WHERE id = $1")
            .bind(voice)
            .execute(&pool)
            .await
            .unwrap();
        let typed = seed_message(&pool, text, "电影", 0.0).await.to_string();
        let said = seed_message(&pool, voice, "电影", 1.0).await.to_string();
        let app = build_router(test_state(pool.clone()));
        for (channels, expected) in [
            (json!(["voice"]), vec![&said]),
            (json!(["text", "voice"]), vec![&said, &typed]),
        ] {
            let body = json!({"q": "电影", "channels": channels});
            let (status, body) = search(&app, user, Some(user), body).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(ids(&body), expected);
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn splits_the_query_on_spaces_and_control_characters(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let id = seed_message(&pool, session, "周末看电影", 0.0).await;
        seed_message(&pool, session, "电影", 1.0).await;
        seed_message(&pool, session, "周末", 2.0).await;
        let app = build_router(test_state(pool.clone()));
        for q in ["电影\u{3000}周末", "电影\0周末"] {
            let (status, body) = search(&app, user, Some(user), json!({"q": q})).await;
            assert_eq!(status, StatusCode::OK, "{q:?}: {body}");
            assert_eq!(ids(&body), [id.to_string()], "{q:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn refuses_bad_requests(pool: PgPool) {
        let (user, _, _) = seed_user(&pool).await;
        let (other, _, others) = seed_user(&pool).await;
        let instance = seed_persona_instance(&pool, user).await;
        let deleted = seed_session(&pool, user, instance).await;
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(deleted)
            .execute(&pool)
            .await
            .unwrap();
        let app = build_router(test_state(pool.clone()));

        for (body, expected) in [
            (json!({"q": "字".repeat(100)}), StatusCode::OK),
            (json!({"q": "字".repeat(101)}), StatusCode::BAD_REQUEST),
            (json!({"q": ""}), StatusCode::BAD_REQUEST),
            (json!({"q": " \u{3000}"}), StatusCode::BAD_REQUEST),
            (json!({"q": "a", "channels": []}), StatusCode::BAD_REQUEST),
            (
                json!({"q": "a", "channels": ["sms"]}),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                json!({"q": "a", "before": "2026-12-27T00:00:00Z"}),
                StatusCode::BAD_REQUEST,
            ),
            (
                json!({"q": "a", "before_id": Uuid::new_v4()}),
                StatusCode::BAD_REQUEST,
            ),
            (
                json!({"q": "a", "session_id": others}),
                StatusCode::FORBIDDEN,
            ),
            (
                json!({"q": "a", "session_id": deleted}),
                StatusCode::NOT_FOUND,
            ),
            (
                json!({"q": "a", "session_id": Uuid::new_v4()}),
                StatusCode::NOT_FOUND,
            ),
        ] {
            let (status, _) = search(&app, user, Some(user), body.clone()).await;
            assert_eq!(status, expected, "{body}");
        }
        let (status, _) = search(&app, user, Some(other), json!({"q": "a"})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "another user's token");
        let (status, _) = search(&app, user, None, json!({"q": "a"})).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
