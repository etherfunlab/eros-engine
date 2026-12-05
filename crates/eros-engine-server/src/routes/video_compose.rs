// SPDX-License-Identifier: AGPL-3.0-only
//! The video prompt composer routes (spec 2026-12-05-video-prompt-compose-
//! design.md §5): one request starts a job for a picture she sent, another
//! reads its result. The job writes an image-to-video prompt; the engine
//! draws no video and nothing enters the chat.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_llm::model_config::VIDEO_PROMPT_COMPOSE_TASK;
use eros_engine_store::chat::{ChatMessage, ChatRepo};
use eros_engine_store::video_events::{VideoEvent, VideoEventRepo};

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::routes::companion::require_session_for_user;
use crate::state::AppState;

/// In-flight streams and jobs one user may hold; a job holds its slot until
/// it ends.
const CONCURRENT_STREAMS_PER_USER: u32 = 3;

/// The cap on `content`, in chars.
const MAX_CONTENT_CHARS: usize = 4096;

/// How long past the chain's longest run a `pending` job is still read as
/// running.
const ABANDONED_GRACE: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub struct VideoComposeRequest {
    /// The picture as drawn: an absolute http(s) URL, under the rule of the
    /// chat `image_url`. Passed to the model as an image. Without it the
    /// model works from the text alone.
    #[serde(default)]
    pub image_url: Option<String>,
    /// What the user wants to see happen, in their words. At most 4096 chars.
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct VideoComposeAccepted {
    pub job_id: Uuid,
    /// Always `pending`.
    pub status: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct VideoComposeJob {
    pub job_id: Uuid,
    /// `pending`, `ok` or `failed`.
    pub status: String,
    /// On `ok`: Base64 (STANDARD) of the UTF-8 prompt, the model's own text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// On `failed`: one short tag. `abandoned` when the engine stopped while
    /// the job ran; otherwise why the last model gave nothing
    /// (`upstream_error`, `gateway_error`, `empty`, `empty_prompt`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Absent while the job runs, and on an abandoned one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
}

/// The shared checks: the session is the caller's and is not a group, the
/// message is in it, and it is an image turn. Returns the row and its
/// `metadata.image`.
async fn image_turn(
    state: &AppState,
    session_id: Uuid,
    message_id: Uuid,
    user_id: Uuid,
) -> Result<(ChatMessage, serde_json::Value), AppError> {
    let session = require_session_for_user(state, session_id, user_id).await?;
    if session.channel == "group" {
        return Err(AppError::Conflict("wrong_channel".into()));
    }
    let message = ChatRepo { pool: &state.pool }
        .message_by_id_in_session(session_id, message_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such message".into()))?;
    let marker = message
        .metadata
        .as_ref()
        .and_then(|m| m.get("image"))
        .cloned()
        .ok_or_else(|| AppError::Conflict("not an image turn".into()))?;
    Ok((message, marker))
}

/// The body's two fields as the job takes them: the URL as given, and
/// `content` trimmed, a blank one absent.
fn validate(req: &VideoComposeRequest) -> Result<(Option<String>, Option<String>), AppError> {
    if let Some(url) = req.image_url.as_deref() {
        if !crate::routes::companion_stream::image_url_is_valid(url) {
            return Err(AppError::Unprocessable(
                "image_url must be an absolute http(s) URL with a host".into(),
            ));
        }
    }
    let content = req
        .content
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());
    if content.is_some_and(|c| c.chars().count() > MAX_CONTENT_CHARS) {
        return Err(AppError::Unprocessable(format!(
            "content must be at most {MAX_CONTENT_CHARS} chars"
        )));
    }
    Ok((req.image_url.clone(), content.map(str::to_string)))
}

fn not_configured() -> AppError {
    AppError::NotImplemented(format!(
        "[tasks.{VIDEO_PROMPT_COMPOSE_TASK}] is not configured on this deployment"
    ))
}

/// A job as its reader sees it. A row stored `exhausted` reads `failed` with
/// its tag. A `pending` row older than `budget` (the longest the chain could
/// run) plus a minute reads `failed` / `abandoned`: the engine stopped while
/// it ran. That reading is derived; the row is not rewritten.
fn job_view(job: VideoEvent, budget: std::time::Duration, now: DateTime<Utc>) -> VideoComposeJob {
    let abandoned = job.status == "pending"
        && now
            .signed_duration_since(job.created_at)
            .to_std()
            .is_ok_and(|age| age > budget + ABANDONED_GRACE);
    let (status, prompt, error) = match job.status.as_str() {
        "ok" => (
            "ok",
            job.prompt
                .map(|p| base64::engine::general_purpose::STANDARD.encode(p.as_bytes())),
            None,
        ),
        "pending" if !abandoned => ("pending", None, None),
        "pending" => ("failed", None, Some("abandoned".to_string())),
        _ => (
            "failed",
            None,
            Some(job.last_failure.unwrap_or_else(|| "exhausted".to_string())),
        ),
    };
    VideoComposeJob {
        job_id: job.id,
        status: status.to_string(),
        prompt,
        error,
        created_at: job.created_at,
        finished_at: job.finished_at,
    }
}

#[utoipa::path(
    post,
    path = "/v2/comp/session/{session_id}/message/{message_id}/video/compose",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id"),
        ("message_id" = Uuid, Path, description = "An image turn in that session")
    ),
    request_body = VideoComposeRequest,
    responses(
        (status = 202, body = VideoComposeAccepted, description = "the job started; read it with the GET"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session"),
        (status = 404, description = "session or message not found"),
        (status = 409, description = "`wrong_channel` on a group session; `not an image turn`"),
        (status = 422, description = "`image_url` is not an absolute http(s) URL, or `content` is over 4096 chars"),
        (status = 429, description = "per-user in-flight cap reached"),
        (status = 501, description = "`[tasks.chat_video_prompt_compose]` is not configured")
    ),
    security(("bearer" = []))
)]
/// Start a job that writes an image-to-video prompt for a picture she sent.
///
/// The prompt is one short motion instruction built from what the picture
/// cannot show: the event she was in the middle of and who led, as the
/// picture's composer read them; what she said with the picture and its
/// caption; and `content`. Nothing visible in the picture is restated. The
/// job changes nothing about the session and no message is written. Each
/// request is a new job.
async fn start_video_compose(
    State(state): State<AppState>,
    Path((session_id, message_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<VideoComposeRequest>,
) -> Result<(StatusCode, Json<VideoComposeAccepted>), AppError> {
    let (message, marker) = image_turn(&state, session_id, message_id, user_id).await?;
    let (image_url, content) = validate(&req)?;
    // `has_task`, not the resolver: resolving advances the round-robin cursor.
    if !state.model_config.has_task(VIDEO_PROMPT_COMPOSE_TASK) {
        return Err(not_configured());
    }
    let guard = state
        .stream_slots
        .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
        .ok_or_else(|| AppError::TooManyRequests("per-user in-flight cap reached".into()))?;
    let c = state
        .model_config
        .resolve_video_prompt_compose()
        .ok_or_else(not_configured)?;

    let inputs = crate::pipeline::video::gather(
        &state.pool,
        session_id,
        &message,
        &marker,
        content.as_deref(),
    )
    .await;
    let attached = image_url.is_some();
    // Under the session-live guard: the session may have been archived, or
    // its user erased, since the ownership check.
    let job_id = VideoEventRepo { pool: &state.pool }
        .insert_pending_if_live(session_id, message_id, &inputs.to_json(attached))
        .await?
        .ok_or_else(|| AppError::NotFound("session not found".into()))?;
    let payload = inputs.payload(attached);
    let job_state = state.clone();
    // The detached task owns the job and the slot: the caller has its answer
    // and reads the result later.
    tokio::spawn(async move {
        let _guard = guard;
        crate::pipeline::video::run(job_state, c, session_id, job_id, payload, image_url).await;
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(VideoComposeAccepted {
            job_id,
            status: "pending".into(),
        }),
    ))
}

#[utoipa::path(
    get,
    path = "/v2/comp/session/{session_id}/message/{message_id}/video/compose/{job_id}",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id"),
        ("message_id" = Uuid, Path, description = "The image turn the job was started on"),
        ("job_id" = Uuid, Path, description = "The job id the POST returned")
    ),
    responses(
        (status = 200, body = VideoComposeJob),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session"),
        (status = 404, description = "session, message or job not found"),
        (status = 409, description = "`wrong_channel` on a group session; `not an image turn`"),
        (status = 501, description = "`[tasks.chat_video_prompt_compose]` is not configured")
    ),
    security(("bearer" = []))
)]
/// Read a video prompt job.
async fn get_video_compose(
    State(state): State<AppState>,
    Path((session_id, message_id, job_id)): Path<(Uuid, Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<Json<VideoComposeJob>, AppError> {
    image_turn(&state, session_id, message_id, user_id).await?;
    let budget = state
        .model_config
        .video_prompt_compose_budget()
        .ok_or_else(not_configured)?;
    let job = VideoEventRepo { pool: &state.pool }
        .get(job_id, message_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such job".into()))?;
    Ok(Json(job_view(job, budget, Utc::now())))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(start_video_compose))
        .routes(routes!(get_video_compose))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Request};
    use serde_json::json;
    use sqlx::PgPool;
    use std::sync::Arc;
    use wiremock::matchers::path as wm_path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_genome, seed_instance, seed_session, send_request,
    };

    const TASK_TOML: &str = "[tasks.chat_video_prompt_compose]\nmodel = \"video\"\n";

    /// State with the video task on and the model chain pointed at the mock.
    fn with_task(mut state: AppState, mock_uri: &str) -> AppState {
        state.model_config =
            Arc::new(eros_engine_llm::model_config::ModelConfig::from_toml_str(TASK_TOML).unwrap());
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{mock_uri}/api/v1/chat/completions"),
            ),
        );
        state
    }

    async fn mount_model(mock: &MockServer, response: ResponseTemplate) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(response)
            .mount(mock)
            .await;
    }

    fn answers(content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "id": "gen-video",
            "model": "served/video",
            "choices": [{"message": {"content": content}}],
        }))
    }

    /// A user's session with one image turn and one text turn: (user,
    /// session, image message, text message).
    async fn seed(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(pool, "Aria").await;
        let instance_id = seed_instance(pool, genome_id, user_id).await;
        let session_id = seed_session(pool, user_id, instance_id).await;
        let image: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
               (session_id, role, content, assistant_action_type, metadata) \
             VALUES ($1, 'assistant', '看我', 'reply', $2) RETURNING id",
        )
        .bind(session_id)
        .bind(json!({"image": {"prompt": "在天台看夕阳的少女", "caption": "在天台看夕阳"}}))
        .fetch_one(pool)
        .await
        .unwrap();
        let text: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, assistant_action_type) \
             VALUES ($1, 'assistant', '在的', 'reply') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (user_id, session_id, image, text)
    }

    fn start_req(
        session: Uuid,
        message: Uuid,
        user: Uuid,
        body: serde_json::Value,
    ) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!(
                "/v2/comp/session/{session}/message/{message}/video/compose"
            ))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(user)),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    fn get_req(session: Uuid, message: Uuid, job: Uuid, user: Uuid) -> Request<Body> {
        Request::builder()
            .uri(format!(
                "/v2/comp/session/{session}/message/{message}/video/compose/{job}"
            ))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(user)),
            )
            .body(Body::empty())
            .unwrap()
    }

    /// Polls the job until it leaves `pending`, for up to 3 s.
    async fn settled(
        app: &mut axum::Router,
        session: Uuid,
        message: Uuid,
        job: Uuid,
        user: Uuid,
    ) -> serde_json::Value {
        for _ in 0..150 {
            let (status, body) = send_request(app, get_req(session, message, job, user)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            if body["status"] != "pending" {
                return body;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the job never settled");
    }

    async fn job_rows(pool: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.chat_video_events")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_404_for_a_missing_session(pool: PgPool) {
        let (user, _, image, _) = seed(&pool).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_task(test_state(pool.clone()), &mock.uri()));
        let (status, _) =
            send_request(&mut app, start_req(Uuid::new_v4(), image, user, json!({}))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_403_for_another_users_session(pool: PgPool) {
        let (_, session, image, _) = seed(&pool).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_task(test_state(pool.clone()), &mock.uri()));
        let (status, _) = send_request(
            &mut app,
            start_req(session, image, Uuid::new_v4(), json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(job_rows(&pool).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_409_on_a_group_session(pool: PgPool) {
        let (user, session, image, _) = seed(&pool).await;
        sqlx::query(
            "UPDATE engine.chat_sessions SET channel = 'group', instance_id = NULL WHERE id = $1",
        )
        .bind(session)
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        let mut app = build_router(with_task(test_state(pool.clone()), &mock.uri()));
        let (status, body) =
            send_request(&mut app, start_req(session, image, user, json!({}))).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["message"], "conflict: wrong_channel", "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_404_for_a_missing_message(pool: PgPool) {
        let (user, session, _, _) = seed(&pool).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_task(test_state(pool.clone()), &mock.uri()));
        let (status, _) = send_request(
            &mut app,
            start_req(session, Uuid::new_v4(), user, json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_409_when_the_message_has_no_picture(pool: PgPool) {
        let (user, session, _, text) = seed(&pool).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_task(test_state(pool.clone()), &mock.uri()));
        let (status, body) =
            send_request(&mut app, start_req(session, text, user, json!({}))).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["message"], "conflict: not an image turn", "{body}");
    }

    /// The body is checked before the task: a caller on a deployment without
    /// the task still learns its request was malformed.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_422_on_a_bad_image_url_or_long_content(pool: PgPool) {
        let (user, session, image, _) = seed(&pool).await;
        let mut app = build_router(test_state(pool.clone()));
        for body in [
            json!({"image_url": "ftp://img.test/a.png"}),
            json!({"image_url": "https://img.test/a b.png"}),
            json!({"image_url": ""}),
            json!({"content": "长".repeat(4097)}),
        ] {
            let (status, _) =
                send_request(&mut app, start_req(session, image, user, body.clone())).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        }
        assert_eq!(job_rows(&pool).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_501_without_the_task(pool: PgPool) {
        let (user, session, image, _) = seed(&pool).await;
        let mut app = build_router(test_state(pool.clone()));
        let (status, _) = send_request(&mut app, start_req(session, image, user, json!({}))).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        // The read answers the same.
        let (status, _) =
            send_request(&mut app, get_req(session, image, Uuid::new_v4(), user)).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(job_rows(&pool).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_429_over_the_cap(pool: PgPool) {
        let (user, session, image, _) = seed(&pool).await;
        let mock = MockServer::start().await;
        let state = with_task(test_state(pool.clone()), &mock.uri());
        let _held: Vec<_> = (0..CONCURRENT_STREAMS_PER_USER)
            .map(|_| {
                state
                    .stream_slots
                    .try_acquire(user, CONCURRENT_STREAMS_PER_USER)
                    .expect("slot")
            })
            .collect();
        let mut app = build_router(state);
        let (status, _) = send_request(&mut app, start_req(session, image, user, json!({}))).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(job_rows(&pool).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn start_answers_202_and_the_job_finishes(pool: PgPool) {
        let (user, session, image, _) = seed(&pool).await;
        let mock = MockServer::start().await;
        mount_model(&mock, answers(r#"{"prompt":"she turns and laughs"}"#)).await;
        let state = with_task(test_state(pool.clone()), &mock.uri());
        let slots = state.stream_slots.clone();
        let mut app = build_router(state);

        let (status, body) = send_request(
            &mut app,
            start_req(
                session,
                image,
                user,
                json!({"image_url": "https://img.test/a.png", "content": " 让她回头笑 "}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        assert_eq!(body["status"], "pending");
        let job: Uuid = body["job_id"].as_str().unwrap().parse().unwrap();

        let done = settled(&mut app, session, image, job, user).await;
        assert_eq!(done["status"], "ok", "{done}");
        assert_eq!(done["job_id"], job.to_string());
        let prompt = base64::engine::general_purpose::STANDARD
            .decode(done["prompt"].as_str().unwrap())
            .unwrap();
        assert_eq!(String::from_utf8(prompt).unwrap(), "she turns and laughs");
        assert!(done["created_at"].is_string() && done["finished_at"].is_string());
        assert!(done.get("error").is_none(), "{done}");

        // The model got the sections and the picture; the row keeps the
        // sections and not the URL.
        let sent: serde_json::Value =
            serde_json::from_slice(&mock.received_requests().await.unwrap()[0].body).unwrap();
        let blocks = sent["messages"][1]["content"].as_array().unwrap();
        assert_eq!(
            blocks[0]["text"],
            "[她随图说的话]\n看我\n\n[配文]\n在天台看夕阳\n\n[对方想看到的]\n让她回头笑"
        );
        assert_eq!(blocks[1]["image_url"]["url"], "https://img.test/a.png");
        let inputs: serde_json::Value =
            sqlx::query_scalar("SELECT inputs FROM engine.chat_video_events WHERE id = $1")
                .bind(job)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(inputs["image_attached"], true);
        assert_eq!(inputs["wanted"], "让她回头笑");
        assert!(!inputs.to_string().contains("img.test"), "{inputs}");

        // The job gave its slot back.
        let mut free = None;
        for _ in 0..150 {
            let held: Vec<_> = (0..CONCURRENT_STREAMS_PER_USER)
                .filter_map(|_| slots.try_acquire(user, CONCURRENT_STREAMS_PER_USER))
                .collect();
            if held.len() as u32 == CONCURRENT_STREAMS_PER_USER {
                free = Some(());
                break;
            }
            drop(held);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(free.is_some(), "the job still holds a slot");
        // Nothing of the session changed.
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE session_id = $1")
                .bind(session)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 2);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn get_404_for_a_job_of_another_message(pool: PgPool) {
        let (user, session, image, _) = seed(&pool).await;
        let other: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
               (session_id, role, content, assistant_action_type, metadata) \
             VALUES ($1, 'assistant', '', 'reply', $2) RETURNING id",
        )
        .bind(session)
        .bind(json!({"image": {"prompt": "another picture"}}))
        .fetch_one(&pool)
        .await
        .unwrap();
        let job = VideoEventRepo { pool: &pool }
            .insert_pending_if_live(session, image, &json!({}))
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        let mut app = build_router(with_task(test_state(pool.clone()), &mock.uri()));
        let (status, _) = send_request(&mut app, get_req(session, other, job, user)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) =
            send_request(&mut app, get_req(session, image, job, Uuid::new_v4())).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = send_request(&mut app, get_req(session, image, job, user)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "pending");
        assert!(body.get("prompt").is_none() && body.get("finished_at").is_none());
    }

    /// A job the engine dropped (a restart) stays `pending` in its row; past
    /// the longest the chain could run plus a minute it reads `failed`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_stale_pending_job_reads_abandoned(pool: PgPool) {
        let (user, session, image, _) = seed(&pool).await;
        let repo = VideoEventRepo { pool: &pool };
        let mut jobs = Vec::new();
        for _ in 0..2 {
            jobs.push(
                repo.insert_pending_if_live(session, image, &json!({}))
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        let (stale, fresh) = (jobs[0], jobs[1]);
        // One model and one fallback at 120 s each, plus a minute: 300 s.
        for (id, age) in [(stale, 301), (fresh, 240)] {
            sqlx::query(
                "UPDATE engine.chat_video_events \
                 SET created_at = now() - make_interval(secs => $2) WHERE id = $1",
            )
            .bind(id)
            .bind(age as f64)
            .execute(&pool)
            .await
            .unwrap();
        }
        let mock = MockServer::start().await;
        let mut app = build_router(with_task(test_state(pool.clone()), &mock.uri()));
        let (_, body) = send_request(&mut app, get_req(session, image, stale, user)).await;
        assert_eq!(
            (body["status"].as_str(), body["error"].as_str()),
            (Some("failed"), Some("abandoned"))
        );
        let (_, body) = send_request(&mut app, get_req(session, image, fresh, user)).await;
        assert_eq!(body["status"], "pending", "{body}");
        // The reading is derived: the row is as it was.
        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.chat_video_events WHERE id = $1")
                .bind(stale)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "pending");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_exhausted_job_reads_failed_with_its_tag(pool: PgPool) {
        let (user, session, image, _) = seed(&pool).await;
        let mock = MockServer::start().await;
        mount_model(&mock, ResponseTemplate::new(503).set_body_string("down")).await;
        let mut app = build_router(with_task(test_state(pool.clone()), &mock.uri()));
        let (status, body) =
            send_request(&mut app, start_req(session, image, user, json!({}))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        let job: Uuid = body["job_id"].as_str().unwrap().parse().unwrap();
        let done = settled(&mut app, session, image, job, user).await;
        assert_eq!(done["status"], "failed", "{done}");
        assert_eq!(done["error"], "upstream_error", "{done}");
        assert!(done.get("prompt").is_none(), "{done}");
        assert!(done["finished_at"].is_string(), "{done}");
    }
}
