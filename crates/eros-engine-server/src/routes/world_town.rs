// SPDX-License-Identifier: AGPL-3.0-only
//! World Town feed routes (town spec §4). Same JWT contract as
//! `companion.rs`: the path `user_id` MUST equal the JWT `sub`.
//! Rendering is downstream's job — these endpoints only move data.

use axum::{
    extract::{Extension, Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_store::world_town::{FeedComment, WorldTownRepo};

use super::paging;
use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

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
}

fn comment_dto(c: FeedComment) -> FeedCommentDto {
    FeedCommentDto {
        comment_id: c.comment_id,
        author_instance_id: c.author_instance_id,
        author_name: c.author_name,
        content: c.content,
        created_at: c.created_at,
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
        (status = 404, description = "post not visible to this user")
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
    let created = repo
        .insert_user_comment(user_id, post_id, content)
        .await?
        .ok_or_else(|| AppError::NotFound("post not found".into()))?;
    Ok(Json(comment_dto(created)))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_feed))
        .routes(routes!(get_thread, create_comment))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_genome, seed_instance, send_request,
    };
    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
    };
    use sqlx::PgPool;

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
}
