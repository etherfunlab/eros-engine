// SPDX-License-Identifier: AGPL-3.0-only
//! World Town feed routes (town spec §4). Same JWT contract as
//! `companion.rs`: the path `user_id` MUST equal the JWT `sub`.
//! Rendering is downstream's job — these endpoints only move data.

use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    Json,
};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::types::ImageRef;
use eros_engine_llm::model_config::WORLD_POST_IMAGE_TASK;
use eros_engine_store::image_events::ImageComposeEventInsert;
use eros_engine_store::persona::PersonaRepo;
use eros_engine_store::world_town::{CommentInsert, FeedComment, WorldTownRepo};

use super::companion_stream::{
    preset_and_style_slot, validate_image_params, ImageReplyParams, StreamPreErrorBody,
    CONCURRENT_STREAMS_PER_USER,
};
use super::paging;
use super::persona::{compose_chain_exhausted, pre};
use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::pipeline::handlers::compose_image_prompt;
use crate::pipeline::stream::{
    compose_inputs_json, record_compose_event, run_image_prompt_compose, split_failures,
};
use crate::pipeline::world_post::picture_payload;
use crate::prompt::{persona_day_part, world_clothing, NowContext};
use crate::state::AppState;
use crate::user_voice::UserVoice;

/// Comments of a post the feed embeds; the thread route reads the rest.
const FEED_THREAD_COMMENTS: i64 = 20;
const COMMENT_MAX_CHARS: usize = 1000;

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct FeedCommentDto {
    pub comment_id: Uuid,
    /// NULL = the user themselves.
    pub author_instance_id: Option<Uuid>,
    pub author_name: Option<String>,
    pub content: String,
    pub created_at: DateTime<Utc>,
    /// The character a user's comment mentions.
    pub mention_instance_id: Option<Uuid>,
    pub mention_name: Option<String>,
    /// `round` or `reply` on a character's comment, null on the user's.
    pub source: Option<String>,
    /// The comment a character's comment answers, null when it answers none.
    pub reply_to: Option<ReplyToDto>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ReplyToDto {
    /// A comment under the same post; it can be older than the page read.
    pub comment_id: Uuid,
    /// Who wrote it. NULL = the user themselves.
    pub instance_id: Option<Uuid>,
    pub name: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct FeedPostDto {
    pub post_id: Uuid,
    pub instance_id: Uuid,
    pub author_name: String,
    pub content: String,
    pub published_at: DateTime<Utc>,
    /// The post wants a picture; says nothing about whether one was drawn.
    pub image: bool,
    /// The 20 newest comments, oldest first.
    pub comments: Vec<FeedCommentDto>,
    /// How many comments the post has.
    pub comment_count: i64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct FeedResponse {
    pub user_id: Uuid,
    pub posts: Vec<FeedPostDto>,
    /// Present when another page may exist; feed it back as `cursor`.
    pub next_cursor: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ThreadResponse {
    /// Newest first.
    pub comments: Vec<FeedCommentDto>,
    /// Present when another page may exist; feed it back as `cursor`.
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct CreateCommentRequest {
    pub content: String,
    /// A character to mention: the post's author or somebody who has commented
    /// under the post, and still active.
    #[serde(default)]
    pub mention: Option<Uuid>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PostImageRequest {
    /// The chat send's `image` block. `force` is ignored.
    #[serde(default)]
    pub image: Option<ImageReplyParams>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PostImageResponse {
    pub post_id: Uuid,
    /// base64 (standard alphabet) of the UTF-8 prompt, to be used verbatim.
    pub composed_prompt: String,
    /// The reference image to draw from: always `face`, the author's portrait.
    #[schema(value_type = String)]
    pub image_ref: ImageRef,
    /// The ratio the prompt was composed for; absent when none was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aspect_ratio: Option<String>,
}

/// The answer read from a post's `image_request`.
fn picture_response(post_id: Uuid, stored: &serde_json::Value) -> PostImageResponse {
    let text = |key: &str| stored[key].as_str();
    PostImageResponse {
        post_id,
        composed_prompt: base64::engine::general_purpose::STANDARD
            .encode(text("composed_prompt").unwrap_or_default()),
        image_ref: ImageRef::Face,
        aspect_ratio: text("aspect_ratio").map(str::to_owned),
    }
}

fn comment_dto(c: FeedComment) -> FeedCommentDto {
    FeedCommentDto {
        comment_id: c.comment_id,
        author_instance_id: c.author_instance_id,
        author_name: c.author_name,
        content: c.content,
        created_at: c.created_at,
        mention_instance_id: c.mention_instance_id,
        mention_name: c.mention_name,
        source: c.source,
        reply_to: c.reply_to_comment_id.map(|comment_id| ReplyToDto {
            comment_id,
            instance_id: c.reply_to_instance_id,
            name: c.reply_to_name,
        }),
    }
}

/// Published town feed for the user's world, newest first. Unenrolled or
/// town-disabled users get an empty feed, not an error (spec §4).
#[utoipa::path(
    get,
    path = "/world/town/{user_id}/feed",
    tag = "world_town",
    params(
        ("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"),
        ("limit" = Option<i64>, Query, description = "Page size, default 20, max 50"),
        ("cursor" = Option<String>, Query,
            description = "Opaque keyset cursor from the previous page's next_cursor")
    ),
    responses(
        (status = 200, body = FeedResponse),
        (status = 400, description = "malformed cursor"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT")
    ),
    security(("bearer" = []))
)]
async fn get_feed(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Query(q): Query<PageQuery>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<FeedResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let (limit, cursor) = paging::read(q.limit, q.cursor.as_deref())?;
    let repo = WorldTownRepo { pool: &state.pool };
    let posts = repo.feed_page(user_id, limit, cursor).await?;
    let next_cursor = paging::next(&posts, limit, |p| (p.published_at, p.post_id));
    let ids: Vec<Uuid> = posts.iter().map(|p| p.post_id).collect();
    let mut threads = repo.threads(&ids, FEED_THREAD_COMMENTS).await?;
    let posts = posts
        .into_iter()
        .map(|p| {
            let thread = threads.remove(&p.post_id).unwrap_or_default();
            FeedPostDto {
                post_id: p.post_id,
                instance_id: p.instance_id,
                author_name: p.author_name,
                content: p.content,
                published_at: p.published_at,
                image: p.image,
                comments: thread.comments.into_iter().map(comment_dto).collect(),
                comment_count: thread.total,
            }
        })
        .collect();
    Ok(Json(FeedResponse {
        user_id,
        posts,
        next_cursor,
    }))
}

/// The whole thread of a post in the user's town, newest first.
#[utoipa::path(
    get,
    path = "/world/town/{user_id}/posts/{post_id}/comments",
    tag = "world_town",
    params(
        ("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"),
        ("post_id" = Uuid, Path, description = "Target post id"),
        ("limit" = Option<i64>, Query, description = "Page size, default 20, max 50"),
        ("cursor" = Option<String>, Query,
            description = "Opaque keyset cursor from the previous page's next_cursor")
    ),
    responses(
        (status = 200, body = ThreadResponse),
        (status = 400, description = "malformed cursor"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT"),
        (status = 404, description = "post not visible to this user")
    ),
    security(("bearer" = []))
)]
async fn get_thread(
    State(state): State<AppState>,
    Path((user_id, post_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<PageQuery>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<ThreadResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let (limit, cursor) = paging::read(q.limit, q.cursor.as_deref())?;
    let comments = WorldTownRepo { pool: &state.pool }
        .thread_page(user_id, post_id, limit, cursor)
        .await?
        .ok_or_else(|| AppError::NotFound("post not found".into()))?;
    Ok(Json(ThreadResponse {
        next_cursor: paging::next(&comments, limit, |c| (c.created_at, c.comment_id)),
        comments: comments.into_iter().map(comment_dto).collect(),
    }))
}

/// Add a user comment to a published post in the user's own town.
#[utoipa::path(
    post,
    path = "/world/town/{user_id}/posts/{post_id}/comments",
    tag = "world_town",
    params(
        ("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"),
        ("post_id" = Uuid, Path, description = "Target post id")
    ),
    request_body = CreateCommentRequest,
    responses(
        (status = 200, body = FeedCommentDto),
        (status = 400, description = "empty content or over 1000 chars"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT"),
        (status = 404, description = "post not visible to this user"),
        (status = 422, body = StreamPreErrorBody,
            description = "mention_not_in_thread: the mentioned character has not appeared \
                           under this post")
    ),
    security(("bearer" = []))
)]
async fn create_comment(
    State(state): State<AppState>,
    Path((user_id, post_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
    Json(body): Json<CreateCommentRequest>,
) -> Result<Json<FeedCommentDto>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let content = body.content.trim();
    if content.is_empty() {
        return Err(AppError::BadRequest("content is empty".into()));
    }
    if content.chars().count() > COMMENT_MAX_CHARS {
        return Err(AppError::BadRequest(format!(
            "content exceeds {COMMENT_MAX_CHARS} chars"
        )));
    }
    let repo = WorldTownRepo { pool: &state.pool };
    match repo
        .insert_user_comment(user_id, post_id, content, body.mention)
        .await?
    {
        CommentInsert::Created(created) => Ok(Json(comment_dto(*created))),
        CommentInsert::PostNotFound => Err(AppError::NotFound("post not found".into())),
        CommentInsert::MentionNotInThread => Err(pre(
            StatusCode::UNPROCESSABLE_ENTITY,
            "mention_not_in_thread",
            "the mentioned character has not appeared under this post",
            "只能 @ 这条贴文下出现过的角色",
        )),
    }
}

/// The prompt of a post's picture, composed once and kept.
///
/// The first successful call composes it; every later one returns what was
/// kept and ignores its body. The engine never draws.
#[utoipa::path(
    post,
    path = "/world/town/{user_id}/posts/{post_id}/image-request",
    tag = "world_town",
    params(
        ("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"),
        ("post_id" = Uuid, Path, description = "A post whose `image` is true")
    ),
    request_body = PostImageRequest,
    responses(
        (status = 200, body = PostImageResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT"),
        (status = 404, description = "post not visible to this user, or it wants no picture"),
        (status = 409, body = StreamPreErrorBody,
            description = "`image_unavailable`: nothing is kept for the post, and either \
                [tasks.world_post_image] is not configured or the author's card cannot be loaded"),
        (status = 422, body = StreamPreErrorBody),
        (status = 429, body = StreamPreErrorBody,
            description = "`rate_limited`: the per-user in-flight cap"),
        (status = "4XX", description = "Composer chain exhausted, where the provider itself \
            answered with a 4xx: see the 5XX entry."),
        (status = "5XX", description = "Composer chain exhausted. Status and body are those of \
            `POST /persona/{instance_id}/image/compose` on an exhausted chain: the provider's own \
            status, `\"error\": \"upstream\"`. Nothing is kept, so a later call tries again.")
    ),
    security(("bearer" = []))
)]
async fn compose_post_image(
    State(state): State<AppState>,
    Path((user_id, post_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
    Json(body): Json<PostImageRequest>,
) -> Result<Json<PostImageResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let not_found = || AppError::NotFound("post not found".into());
    // Spec 2027-01-01-group-join-turn-group-admins-town-pictures-and-town-
    // mentions-design.md §6.5: a post that is not there comes before every
    // other answer, and a kept prompt before any check of the body.
    let repo = WorldTownRepo { pool: &state.pool };
    let post = repo
        .post_picture(user_id, post_id)
        .await?
        .filter(|p| p.with_image)
        .ok_or_else(not_found)?;
    if let Some(stored) = &post.image_request {
        return Ok(Json(picture_response(post_id, stored)));
    }
    validate_image_params(body.image.as_ref())?;

    let unavailable = |message: &str| {
        pre(
            StatusCode::CONFLICT,
            "image_unavailable",
            message,
            "这条贴文暂时没有配图",
        )
    };
    // `has_task`, not the resolver: resolving moves the round-robin model
    // cursor, which a refused request must not.
    if !state.model_config.has_task(WORLD_POST_IMAGE_TASK) {
        return Err(unavailable(
            "[tasks.world_post_image] is not configured on this deployment",
        ));
    }
    // Of any status: the feed shows the post of an author who is no longer
    // active. A BYOC author has no card here.
    let persona = PersonaRepo { pool: &state.pool }
        .load_companion_any_status(post.instance_id)
        .await?
        .ok_or_else(|| unavailable("the author's card cannot be loaded"))?;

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

    let image = body.image.unwrap_or_default();
    let resolved = state
        .model_config
        .resolve_world_post_image(image.prompt_variant.as_deref())
        .expect("has_task checked above")
        .compose;
    let (preset, style) = preset_and_style_slot(image.style, image.style_text.as_deref());
    let aspect_ratio = image.aspect_ratio.as_deref();
    let published = NowContext {
        now: post.published_at,
        user_timezone: UserVoice::load(&state.pool, user_id).await?.timezone,
        holidays: Vec::new(),
    };

    let run = run_image_prompt_compose(
        &state,
        None,
        &resolved,
        &picture_payload(
            &persona,
            &post.content,
            &style,
            aspect_ratio,
            persona_day_part(&persona, &published),
        ),
        WORLD_POST_IMAGE_TASK,
    )
    .await;

    let mut inputs = compose_inputs_json(
        &persona,
        world_clothing(&persona).as_deref(),
        "",
        "",
        &style,
        aspect_ratio,
        None,
    );
    inputs["post"] = post.content.as_str().into();
    let (llm_attempts, gateway_errors) = split_failures(&run.failures);

    let Some(outcome) = run.outcome else {
        record_compose_event(
            &state.pool,
            ImageComposeEventInsert {
                llm_attempts,
                gateway_errors,
                source: "world_post",
                user_id,
                instance_id: Some(post.instance_id),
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
            WORLD_POST_IMAGE_TASK,
        ));
    };

    let composed_prompt = compose_image_prompt(preset, &persona, &outcome.prompt);
    record_compose_event(
        &state.pool,
        ImageComposeEventInsert {
            llm_attempts,
            gateway_errors,
            source: "world_post",
            user_id,
            instance_id: Some(post.instance_id),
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

    let mut request = serde_json::json!({ "composed_prompt": composed_prompt, "style": style });
    if let Some(ar) = aspect_ratio {
        request["aspect_ratio"] = ar.into();
    }
    if let Some(id) = outcome.generation_id {
        request["generation_id"] = id.into();
    }
    // Deleted while the composer ran: the same 404.
    let stored = repo
        .keep_image_request(post_id, &request)
        .await?
        .ok_or_else(not_found)?;
    Ok(Json(picture_response(post_id, &stored)))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_feed))
        .routes(routes!(get_thread, create_comment))
        .routes(routes!(compose_post_image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_genome, seed_instance, send_request,
    };
    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
    };
    use eros_engine_llm::model_config::{ModelConfig, StyleKey};
    use eros_engine_llm::openrouter::OpenRouterClient;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use wiremock::{matchers::path as wm_path, Mock, MockServer, ResponseTemplate};

    async fn seed_town(pool: &PgPool, owner: Uuid) -> Uuid {
        let genome = seed_genome(pool, "Aria").await;
        let inst = seed_instance(pool, genome, owner).await;
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, town_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        inst
    }

    async fn seed_published_post(pool: &PgPool, owner: Uuid, inst: Uuid, n: i32) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1, $2, 'post ' || $3::text, now(), \
                     now() - ($3::text || ' minutes')::interval) \
             RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .bind(n)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn feed_requires_matching_jwt(pool: PgPool) {
        let owner = Uuid::new_v4();
        let mut app = build_router(test_state(pool));
        let req = Request::builder()
            .uri(format!("/world/town/{owner}/feed"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(Uuid::new_v4())),
            )
            .body(Body::empty())
            .unwrap();
        let (status, _) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn feed_pages_with_cursor_and_embeds_comments(pool: PgPool) {
        let owner = Uuid::new_v4();
        let inst = seed_town(&pool, owner).await;
        for n in 0..3 {
            seed_published_post(&pool, owner, inst, n).await;
        }
        let first = seed_published_post(&pool, owner, inst, 99).await; // oldest
        sqlx::query(
            "INSERT INTO engine.world_post_comments (post_id, author_instance_id, source, content) \
             VALUES ($1, NULL, NULL, 'hi')",
        )
        .bind(first)
        .execute(&pool)
        .await
        .unwrap();

        let mut app = build_router(test_state(pool));
        let jwt = mint_test_jwt(owner);
        let req = Request::builder()
            .uri(format!("/world/town/{owner}/feed?limit=2"))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .body(Body::empty())
            .unwrap();
        let (status, body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["posts"].as_array().unwrap().len(), 2);
        assert_eq!(body["posts"][0]["content"], "post 0", "newest first");
        assert_eq!(body["posts"][0]["author_name"], "Aria");
        let cursor = body["next_cursor"].as_str().expect("full page has cursor");

        // No `urlencoding` dependency in this crate — percent-encode the
        // three cursor separators (`+`, `:`, `|`) inline (RFC3339 offset
        // uses `+`, the timestamp uses `:`, and the wire format uses `|`).
        let encoded_cursor = cursor
            .replace('+', "%2B")
            .replace(':', "%3A")
            .replace('|', "%7C");
        let req = Request::builder()
            .uri(format!(
                "/world/town/{owner}/feed?limit=2&cursor={encoded_cursor}"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .body(Body::empty())
            .unwrap();
        let (status, body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        let page2 = body["posts"].as_array().unwrap();
        assert_eq!(page2.len(), 2);
        assert_eq!(page2[1]["content"], "post 99");
        assert_eq!(page2[1]["comments"][0]["content"], "hi");
        assert!(page2[1]["comments"][0]["author_instance_id"].is_null());
        assert_eq!(page2[1]["comment_count"], 1);
        assert_eq!(page2[0]["comment_count"], 0);

        // Malformed cursor ⇒ 400.
        let req = Request::builder()
            .uri(format!("/world/town/{owner}/feed?cursor=garbage"))
            .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
            .body(Body::empty())
            .unwrap();
        let (status, _) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_feed_marks_the_posts_that_want_a_picture(pool: PgPool) {
        let owner = Uuid::new_v4();
        let inst = seed_town(&pool, owner).await;
        let flagged = seed_published_post(&pool, owner, inst, 0).await;
        seed_published_post(&pool, owner, inst, 1).await;
        sqlx::query("UPDATE engine.world_posts SET with_image = true WHERE id = $1")
            .bind(flagged)
            .execute(&pool)
            .await
            .unwrap();

        let mut app = build_router(test_state(pool));
        let req = Request::builder()
            .uri(format!("/world/town/{owner}/feed"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(owner)),
            )
            .body(Body::empty())
            .unwrap();
        let (status, body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["posts"][0]["image"], true);
        assert_eq!(body["posts"][1]["image"], false);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_long_thread_is_cut_in_the_feed_and_whole_on_its_route(pool: PgPool) {
        let owner = Uuid::new_v4();
        let inst = seed_town(&pool, owner).await;
        let post = seed_published_post(&pool, owner, inst, 0).await;
        sqlx::query(
            "INSERT INTO engine.world_post_comments (post_id, content, created_at) \
             SELECT $1, 'c' || i, now() - make_interval(mins => 30 - i) \
             FROM generate_series(1, 25) i",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        let mut app = build_router(test_state(pool));
        let mut get = async |path: String, jwt: Uuid| {
            let req = Request::builder()
                .uri(format!("/world/town/{path}"))
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", mint_test_jwt(jwt)),
                )
                .body(Body::empty())
                .unwrap();
            send_request(&mut app, req).await
        };
        let texts = |comments: &serde_json::Value| -> Vec<String> {
            let list = comments.as_array().unwrap().iter();
            list.map(|c| c["content"].as_str().unwrap().to_owned())
                .collect()
        };
        let run = |range: Vec<i32>| -> Vec<String> {
            range.into_iter().map(|i| format!("c{i}")).collect()
        };

        let (_, body) = get(format!("{owner}/feed"), owner).await;
        assert_eq!(body["posts"][0]["comment_count"], 25);
        assert_eq!(
            texts(&body["posts"][0]["comments"]),
            run((6..=25).collect())
        );

        let thread = format!("{owner}/posts/{post}/comments");
        let (status, body) = get(thread.clone(), owner).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(texts(&body["comments"]), run((6..=25).rev().collect()));
        let cursor = body["next_cursor"]
            .as_str()
            .unwrap()
            .replace('+', "%2B")
            .replace('|', "%7C");
        let (_, body) = get(format!("{thread}?cursor={cursor}"), owner).await;
        assert_eq!(texts(&body["comments"]), run((1..=5).rev().collect()));
        assert!(body["next_cursor"].is_null());

        for (path, jwt, want) in [
            (
                format!("{thread}?cursor=garbage"),
                owner,
                StatusCode::BAD_REQUEST,
            ),
            (thread.clone(), Uuid::new_v4(), StatusCode::FORBIDDEN),
            (
                format!("{owner}/posts/{}/comments", Uuid::new_v4()),
                owner,
                StatusCode::NOT_FOUND,
            ),
        ] {
            assert_eq!(get(path, jwt).await.0, want);
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn feed_empty_for_unenrolled_user(pool: PgPool) {
        let owner = Uuid::new_v4();
        let mut app = build_router(test_state(pool));
        let req = Request::builder()
            .uri(format!("/world/town/{owner}/feed"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(owner)),
            )
            .body(Body::empty())
            .unwrap();
        let (status, body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["posts"].as_array().unwrap().is_empty());
        assert!(body["next_cursor"].is_null());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn comment_validates_length_and_visibility(pool: PgPool) {
        let owner = Uuid::new_v4();
        let inst = seed_town(&pool, owner).await;
        let post = seed_published_post(&pool, owner, inst, 0).await;
        let mut app = build_router(test_state(pool.clone()));
        let jwt = mint_test_jwt(owner);

        let post_req = |uri: String, body: serde_json::Value, jwt: &str| {
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };

        // Happy path returns the created comment.
        let req = post_req(
            format!("/world/town/{owner}/posts/{post}/comments"),
            serde_json::json!({"content": "好看！"}),
            &jwt,
        );
        let (status, body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["content"], "好看！");
        assert!(body["author_instance_id"].is_null());

        // Over 1000 chars ⇒ 400.
        let req = post_req(
            format!("/world/town/{owner}/posts/{post}/comments"),
            serde_json::json!({"content": "字".repeat(1001)}),
            &jwt,
        );
        let (status, _) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Foreign post ⇒ 404.
        let stranger = Uuid::new_v4();
        let s_inst = seed_town(&pool, stranger).await;
        let s_post = seed_published_post(&pool, stranger, s_inst, 0).await;
        let req = post_req(
            format!("/world/town/{owner}/posts/{s_post}/comments"),
            serde_json::json!({"content": "x"}),
            &jwt,
        );
        let (status, _) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// Aria's published post with a round comment by Rin, and Mo who never
    /// appeared under it: (post, Aria, Rin, Mo).
    async fn seed_thread(pool: &PgPool, owner: Uuid) -> (Uuid, Uuid, Uuid, Uuid) {
        let aria = seed_town(pool, owner).await;
        let rin = seed_instance(pool, seed_genome(pool, "Rin").await, owner).await;
        let mo = seed_instance(pool, seed_genome(pool, "Mo").await, owner).await;
        let post = seed_published_post(pool, owner, aria, 0).await;
        sqlx::query(
            "INSERT INTO engine.world_post_comments \
                 (post_id, author_instance_id, source, content, created_at) \
             VALUES ($1, $2, 'round', '路过', now() - interval '1 minute')",
        )
        .bind(post)
        .bind(rin)
        .execute(pool)
        .await
        .unwrap();
        (post, aria, rin, mo)
    }

    fn comment_request(owner: Uuid, post: Uuid, body: Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!("/world/town/{owner}/posts/{post}/comments"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(owner)),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_comment_can_mention_one_character(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (post, _, rin, _) = seed_thread(&pool, owner).await;
        let mut app = build_router(test_state(pool));

        let req = comment_request(owner, post, json!({"content": "你看呢", "mention": rin}));
        let (status, created) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(created["mention_instance_id"], rin.to_string());
        assert_eq!(created["mention_name"], "Rin");
        assert_eq!(created.get("source"), Some(&Value::Null));
        assert_eq!(created.get("reply_to"), Some(&Value::Null));

        let get = |path: String| {
            Request::builder()
                .uri(format!("/world/town/{owner}/{path}"))
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", mint_test_jwt(owner)),
                )
                .body(Body::empty())
                .unwrap()
        };
        let (_, feed) = send_request(&mut app, get("feed".into())).await;
        let (_, thread) = send_request(&mut app, get(format!("posts/{post}/comments"))).await;
        // Oldest first in the feed, newest first on the thread route.
        let (feed, thread) = (&feed["posts"][0]["comments"], &thread["comments"]);
        for (persona, user) in [(&feed[0], &feed[1]), (&thread[1], &thread[0])] {
            assert_eq!(user, &created);
            assert_eq!(persona["source"], "round");
            assert_eq!(persona.get("mention_instance_id"), Some(&Value::Null));
            assert_eq!(persona.get("mention_name"), Some(&Value::Null));
            assert_eq!(persona.get("reply_to"), Some(&Value::Null));
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_comment_names_what_it_answers(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (post, aria, rin, _) = seed_thread(&pool, owner).await;
        let rins: Uuid = sqlx::query_scalar("SELECT id FROM engine.world_post_comments")
            .fetch_one(&pool)
            .await
            .unwrap();
        let mut app = build_router(test_state(pool.clone()));
        let req = comment_request(owner, post, json!({"content": "好看"}));
        let (_, mine) = send_request(&mut app, req).await;
        let mine = &mine["comment_id"];
        sqlx::query(
            "INSERT INTO engine.world_post_comments \
                 (post_id, author_instance_id, source, content, reply_to_comment_id, created_at) \
             VALUES ($1, $2, 'round', '谢谢Rin', $3, now() + interval '1 second'), \
                    ($1, $2, 'reply', '谢谢你', $4, now() + interval '2 seconds')",
        )
        .bind(post)
        .bind(aria)
        .bind(rins)
        .bind(mine.as_str().unwrap().parse::<Uuid>().unwrap())
        .execute(&pool)
        .await
        .unwrap();
        let req = Request::builder()
            .uri(format!("/world/town/{owner}/feed"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(owner)),
            )
            .body(Body::empty())
            .unwrap();
        let (_, feed) = send_request(&mut app, req).await;
        let comments = &feed["posts"][0]["comments"];
        assert_eq!(
            comments[2]["reply_to"],
            json!({"comment_id": rins, "instance_id": rin, "name": "Rin"})
        );
        assert_eq!(
            comments[3]["reply_to"],
            json!({"comment_id": mine, "instance_id": null, "name": null})
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_stranger_mention_is_422_mention_not_in_thread(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (post, _, _, mo) = seed_thread(&pool, owner).await;
        let mut app = build_router(test_state(pool.clone()));
        let req = comment_request(owner, post, json!({"content": "在吗", "mention": mo}));
        let (status, body) = send_request(&mut app, req).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            body,
            json!({
                "code": "mention_not_in_thread",
                "message": "the mentioned character has not appeared under this post",
                "user_message": "只能 @ 这条贴文下出现过的角色",
            })
        );
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.world_post_comments")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 1, "nothing written");
    }

    const PICTURE_TASK: &str = "[tasks.world_post_image]\nmodel = \"composer\"\n";

    fn with_config(pool: &PgPool, mock: &MockServer, config: &str) -> AppState {
        let mut state = test_state(pool.clone());
        state.model_config = Arc::new(ModelConfig::from_toml_str(config).unwrap());
        state.openrouter = Arc::new(OpenRouterClient::with_base_url(
            "test-key".into(),
            format!("{}/api/v1/chat/completions", mock.uri()),
        ));
        state
    }

    /// The composer on `mock`. Each answer names its own number, and takes a
    /// while, so that two calls made together are both under way.
    async fn mount_composer(mock: &MockServer) {
        let calls = AtomicUsize::new(0);
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(move |_: &wiremock::Request| {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                ResponseTemplate::new(200)
                    .set_delay(std::time::Duration::from_millis(200))
                    .set_body_json(json!({
                        "id": format!("gen-{n}"),
                        "model": "served/composer",
                        "choices": [{"message": {"content":
                            json!({"prompt": format!("SUBJECT {n}"), "caption": "海边"})
                                .to_string()}}],
                    }))
            })
            .mount(mock)
            .await;
    }

    async fn requests(mock: &MockServer) -> Vec<Value> {
        let received = mock.received_requests().await.unwrap();
        received
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    /// A town whose one character has a look, and her post that wants a
    /// picture.
    async fn seed_flagged_post(pool: &PgPool, owner: Uuid) -> (Uuid, Uuid) {
        let inst = seed_town(pool, owner).await;
        sqlx::query(
            "UPDATE engine.persona_genomes SET art_metadata = '{\"appearance\": \"银发红瞳\"}' \
             WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
        )
        .bind(inst)
        .execute(pool)
        .await
        .unwrap();
        let post = seed_published_post(pool, owner, inst, 0).await;
        sqlx::query("UPDATE engine.world_posts SET with_image = true WHERE id = $1")
            .bind(post)
            .execute(pool)
            .await
            .unwrap();
        (inst, post)
    }

    async fn ask_picture(
        app: &mut axum::Router,
        owner: Uuid,
        post: Uuid,
        jwt: Uuid,
        body: Value,
    ) -> (StatusCode, Value) {
        let req = Request::builder()
            .method("POST")
            .uri(format!("/world/town/{owner}/posts/{post}/image-request"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(jwt)),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        send_request(app, req).await
    }

    fn decoded(body: &Value) -> String {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(body["composed_prompt"].as_str().unwrap())
            .unwrap();
        String::from_utf8(raw).unwrap()
    }

    async fn stored(pool: &PgPool, post: Uuid) -> Option<Value> {
        sqlx::query_scalar("SELECT image_request FROM engine.world_posts WHERE id = $1")
            .bind(post)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_flagged_post_gets_its_prompt_once(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (inst, post) = seed_flagged_post(&pool, owner).await;
        // 20:30 UTC is 05:30 on the clock the user's messages recorded.
        sqlx::query("UPDATE engine.world_posts SET published_at = '2026-12-31T20:30:00Z'")
            .execute(&pool)
            .await
            .unwrap();
        let session = crate::routes::companion::testutil::seed_session(&pool, owner, inst).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', '早', '{\"user_timezone\": \"Asia/Tokyo\"}')",
        )
        .bind(session)
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        mount_composer(&mock).await;
        let mut app = build_router(with_config(&pool, &mock, PICTURE_TASK));

        let image = json!({"image": {"style": "anime", "aspect_ratio": "3:4"}});
        let (status, body) = ask_picture(&mut app, owner, post, owner, image).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["post_id"], json!(post));
        assert_eq!(body["image_ref"], "face");
        assert_eq!(body["aspect_ratio"], "3:4");
        let prompt = decoded(&body);
        let anime = eros_engine_llm::model_config::style_preset(StyleKey::Anime);
        assert_eq!(prompt, format!("{anime}\n银发红瞳\nSUBJECT 1"));

        // A later call returns what is stored, whatever its body asks for.
        for later in [
            json!({"image": {"style": "realistic", "aspect_ratio": "1:1"}}),
            json!({"image": {"aspect_ratio": "7:1"}}),
            json!({}),
        ] {
            let again = ask_picture(&mut app, owner, post, owner, later).await;
            assert_eq!(again, (StatusCode::OK, body.clone()));
        }

        let sent = requests(&mock).await;
        assert_eq!(sent.len(), 1);
        let payload = sent[0]["messages"][1]["content"].as_str().unwrap();
        assert!(payload.ends_with("\n\n[贴文]\npost 0"), "{payload}");
        assert!(payload.contains("[风格]\nanime\n"), "{payload}");
        assert!(payload.contains("[此刻时段]\n清晨\n"), "{payload}");

        assert_eq!(
            stored(&pool, post).await,
            Some(json!({
                "composed_prompt": prompt,
                "aspect_ratio": "3:4",
                "style": "anime",
                "generation_id": "gen-1",
            }))
        );
        #[allow(clippy::type_complexity)]
        let events: Vec<(
            String,
            String,
            Uuid,
            Option<Uuid>,
            Option<Uuid>,
            Value,
            Option<String>,
        )> = sqlx::query_as(
            "SELECT source, status, user_id, instance_id, session_id, inputs, \
                        composed_prompt \
                 FROM engine.chat_images_events",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events.len(), 1);
        let (source, status, user, author, session, inputs, composed) = &events[0];
        assert_eq!((source.as_str(), status.as_str()), ("world_post", "ok"));
        assert_eq!((*user, *author, *session), (owner, Some(inst), None));
        assert_eq!(inputs["post"], "post 0");
        assert_eq!(composed.as_deref(), Some(prompt.as_str()));
        let task: String = sqlx::query_scalar("SELECT task FROM engine.llm_generations")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(task, "world_post_image");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_style_in_the_users_words_replaces_the_preset(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (_, post) = seed_flagged_post(&pool, owner).await;
        let mock = MockServer::start().await;
        mount_composer(&mock).await;
        let mut app = build_router(with_config(&pool, &mock, PICTURE_TASK));

        // A body out of shape is refused before anything is composed.
        for image in [
            json!({"aspect_ratio": "7:1"}),
            json!({"style_text": "彩".repeat(301)}),
        ] {
            let (status, _) =
                ask_picture(&mut app, owner, post, owner, json!({"image": image})).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert!(requests(&mock).await.is_empty());

        let image = json!({"image": {"style": "anime", "style_text": "水彩\n淡墨"}});
        let (status, body) = ask_picture(&mut app, owner, post, owner, image).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(decoded(&body), "银发红瞳\nSUBJECT 1");
        assert!(body.get("aspect_ratio").is_none(), "{body}");
        let sent = requests(&mock).await;
        let payload = sent[0]["messages"][1]["content"].as_str().unwrap();
        assert!(payload.contains("[风格]\n水彩 淡墨\n"), "{payload}");
        assert_eq!(stored(&pool, post).await.unwrap()["style"], "水彩 淡墨");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn two_first_calls_end_with_one_stored_prompt(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (_, post) = seed_flagged_post(&pool, owner).await;
        let mock = MockServer::start().await;
        mount_composer(&mock).await;
        let mut one = build_router(with_config(&pool, &mock, PICTURE_TASK));
        let mut two = one.clone();
        let (a, b) = tokio::join!(
            ask_picture(&mut one, owner, post, owner, json!({})),
            ask_picture(&mut two, owner, post, owner, json!({})),
        );
        assert_eq!(a.0, StatusCode::OK, "{}", a.1);
        assert_eq!(b.0, StatusCode::OK, "{}", b.1);
        assert_eq!(requests(&mock).await.len(), 2, "both composed");
        assert_eq!(a.1["composed_prompt"], b.1["composed_prompt"]);
        assert_eq!(
            stored(&pool, post).await.unwrap()["composed_prompt"],
            decoded(&a.1)
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_unflagged_or_foreign_post_is_404_and_another_users_path_is_403(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (inst, post) = seed_flagged_post(&pool, owner).await;
        let plain = seed_published_post(&pool, owner, inst, 1).await;
        let (_, foreign) = seed_flagged_post(&pool, Uuid::new_v4()).await;
        let mock = MockServer::start().await;
        mount_composer(&mock).await;
        let mut app = build_router(with_config(&pool, &mock, PICTURE_TASK));
        for (post, jwt, want) in [
            (plain, owner, StatusCode::NOT_FOUND),
            (foreign, owner, StatusCode::NOT_FOUND),
            (post, Uuid::new_v4(), StatusCode::FORBIDDEN),
        ] {
            let (status, body) = ask_picture(&mut app, owner, post, jwt, json!({})).await;
            assert_eq!(status, want, "{body}");
        }
        assert!(requests(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_task_is_409_until_a_prompt_is_stored(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (_, post) = seed_flagged_post(&pool, owner).await;
        let mock = MockServer::start().await;
        let mut app = build_router(with_config(&pool, &mock, ""));
        let (status, body) = ask_picture(&mut app, owner, post, owner, json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], "image_unavailable");
        assert_eq!(body["user_message"], "这条贴文暂时没有配图");

        sqlx::query("UPDATE engine.world_posts SET image_request = $2 WHERE id = $1")
            .bind(post)
            .bind(json!({"composed_prompt": "旧的", "style": "anime"}))
            .execute(&pool)
            .await
            .unwrap();
        let (status, body) = ask_picture(&mut app, owner, post, owner, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(decoded(&body), "旧的");
    }

    /// The feed shows the post of a character who is no longer active, so her
    /// picture is composed all the same; one whose card is not here has none.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_archived_author_is_composed_for_and_a_byoc_one_is_409(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (inst, post) = seed_flagged_post(&pool, owner).await;
        let byoc: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (owner_uid, byoc_key) VALUES ($1, $2) \
             RETURNING id",
        )
        .bind(owner)
        .bind(vec![7u8; 32])
        .fetch_one(&pool)
        .await
        .unwrap();
        let byoc_post = seed_published_post(&pool, owner, byoc, 1).await;
        sqlx::query("UPDATE engine.world_posts SET with_image = true")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(inst)
            .execute(&pool)
            .await
            .unwrap();
        let mock = MockServer::start().await;
        mount_composer(&mock).await;
        let mut app = build_router(with_config(&pool, &mock, PICTURE_TASK));
        let (status, body) = ask_picture(&mut app, owner, post, owner, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = ask_picture(&mut app, owner, byoc_post, owner, json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], "image_unavailable");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_full_slot_pool_is_429(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (_, post) = seed_flagged_post(&pool, owner).await;
        let mock = MockServer::start().await;
        let state = with_config(&pool, &mock, PICTURE_TASK);
        let _held: Vec<_> = (0..CONCURRENT_STREAMS_PER_USER)
            .map(|_| {
                state
                    .stream_slots
                    .try_acquire(owner, CONCURRENT_STREAMS_PER_USER)
                    .unwrap()
            })
            .collect();
        let mut app = build_router(state);
        let (status, body) = ask_picture(&mut app, owner, post, owner, json!({})).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(body["code"], "rate_limited");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_composer_stores_nothing_and_passes_the_status_through(pool: PgPool) {
        let owner = Uuid::new_v4();
        let (_, post) = seed_flagged_post(&pool, owner).await;
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&mock)
            .await;
        let mut app = build_router(with_config(&pool, &mock, PICTURE_TASK));
        let (status, body) = ask_picture(&mut app, owner, post, owner, json!({})).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "upstream");
        assert_eq!(stored(&pool, post).await, None);
        let events: Vec<(String, String, Option<String>)> =
            sqlx::query_as("SELECT source, status, composed_prompt FROM engine.chat_images_events")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(events, [("world_post".into(), "exhausted".into(), None)]);

        mock.reset().await;
        mount_composer(&mock).await;
        let (status, body) = ask_picture(&mut app, owner, post, owner, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(stored(&pool, post).await.is_some());
    }
}
