// SPDX-License-Identifier: AGPL-3.0-only
//! The owner's extracted memories and views: list them, and delete one at a
//! time (specs 2026-11-10-row-deletion-and-deletion-stream-design.md §3 and
//! 2026-12-24-insight-3-0-views-design.md §9.2).

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::memory_domain;
use eros_engine_store::memory::{ExtractedMemory, MemoryRepo};
use eros_engine_store::user_view::{LeveledView, UserViewRepo};

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

const DEFAULT_LIMIT: i64 = 100;
const MAX_LIMIT: i64 = 500;

/// A page position: the timestamp the list is ordered by, and the row id.
type Cursor = (DateTime<Utc>, Uuid);

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OwnedRowsQuery {
    /// Default 100, clamped to 1..=500.
    pub limit: Option<i64>,
    /// RFC 3339; with `before_id`, the `next` of the previous page. Absent:
    /// start at the newest row.
    pub before: Option<DateTime<Utc>>,
    /// Comes with `before`.
    pub before_id: Option<Uuid>,
}

impl OwnedRowsQuery {
    /// The page size and the cursor; half a cursor is a 400.
    fn page(&self) -> Result<(i64, Option<Cursor>), AppError> {
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        match (self.before, self.before_id) {
            (Some(at), Some(id)) => Ok((limit, Some((at, id)))),
            (None, None) => Ok((limit, None)),
            _ => Err(AppError::BadRequest(
                "before and before_id come together".into(),
            )),
        }
    }
}

fn owner_only(user_id: Uuid, jwt_user: Uuid) -> Result<(), AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    Ok(())
}

/// One extracted memory of the user.
#[derive(Serialize, ToSchema)]
pub struct OwnedMemory {
    pub id: Uuid,
    /// The persona this memory is private to; `null` for a memory every
    /// persona of the user reads.
    pub instance_id: Option<Uuid>,
    pub content: String,
    pub category: String,
    /// `romance`, `everyday`, `limit`, `circumstance`, `health` or `other`,
    /// as the engine reads the stored label. A memory written before v3.3
    /// under a label the engine no longer writes (`kink`, `politics` and the
    /// like) carries that label.
    pub domain: String,
    /// The extraction metadata, verbatim; `null` when the extraction wrote none.
    #[schema(value_type = Option<Object>)]
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

impl From<ExtractedMemory> for OwnedMemory {
    fn from(r: ExtractedMemory) -> Self {
        let label = r.metadata.as_ref().and_then(|m| m.get("domain"));
        let domain = memory_domain::listed(label.and_then(|l| l.as_str()));
        Self {
            id: r.id,
            instance_id: r.instance_id,
            content: r.content,
            category: r.category,
            domain,
            metadata: r.metadata,
            created_at: r.created_at,
        }
    }
}

/// Pass both fields back as `before` + `before_id`.
#[derive(Serialize, ToSchema)]
pub struct OwnedMemoriesCursor {
    pub created_at: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Serialize, ToSchema)]
pub struct OwnedMemoriesResponse {
    pub memories: Vec<OwnedMemory>,
    /// Present iff the page is full; `null` means the walk is complete.
    pub next: Option<OwnedMemoriesCursor>,
}

/// One persona on one UTC day, on one side of the view.
#[derive(Serialize, ToSchema)]
pub struct OwnedViewScene {
    /// The persona the scene was with; `null` for a scene in a group session.
    pub instance_id: Option<Uuid>,
    /// The group session, for a scene in one; otherwise `null`.
    pub session_id: Option<Uuid>,
    /// The UTC date of the lines.
    pub day: NaiveDate,
    /// `weak`, `strong` or `stated`: the strongest line of the scene.
    pub strength: String,
    /// `support` or `oppose`.
    pub stance: String,
}

/// One view: how the user regards something, as far as their play shows it.
#[derive(Serialize, ToSchema)]
pub struct OwnedView {
    pub id: Uuid,
    /// `values`, `love`, `life`, `friendship`, `world`, `kink` or `taste`.
    pub category: String,
    pub statement: String,
    /// `high`, `mid`, `low` or `past`, computed from the scenes when the list
    /// is read. `null` when the deployment runs no view extraction.
    pub level: Option<String>,
    /// Supporting scenes minus opposing scenes, after the cap per persona.
    /// `null` with `level`.
    pub net: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Every scene behind the view, newest first.
    pub scenes: Vec<OwnedViewScene>,
}

impl From<LeveledView> for OwnedView {
    fn from(v: LeveledView) -> Self {
        Self {
            id: v.id,
            category: v.category,
            statement: v.statement,
            level: v.confidence.map(|c| c.level.as_str().to_string()),
            net: v.confidence.map(|c| c.net),
            created_at: v.created_at,
            updated_at: v.updated_at,
            scenes: v
                .scenes
                .into_iter()
                .map(|s| OwnedViewScene {
                    instance_id: s.instance_id,
                    session_id: s.session_id,
                    day: s.day,
                    strength: s.strength.as_str().to_string(),
                    stance: s.stance.as_str().to_string(),
                })
                .collect(),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct OwnedViewsResponse {
    pub views: Vec<OwnedView>,
}

/// The user's extracted memories of both layers, newest first.
#[utoipa::path(
    get,
    path = "/v2/comp/user/{user_id}/memories",
    tag = "companion",
    params(("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"), OwnedRowsQuery),
    responses(
        (status = 200, body = OwnedMemoriesResponse),
        (status = 400, description = "`before` without `before_id`, or the reverse"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT")
    ),
    security(("bearer" = []))
)]
async fn list_memories(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
    Query(q): Query<OwnedRowsQuery>,
) -> Result<Json<OwnedMemoriesResponse>, AppError> {
    owner_only(user_id, jwt_user)?;
    let (limit, before) = q.page()?;
    let rows = MemoryRepo { pool: &state.pool }
        .list_extracted_owned(user_id, before, limit)
        .await?;
    let next = if rows.len() as i64 == limit {
        rows.last().map(|r| OwnedMemoriesCursor {
            created_at: r.created_at,
            id: r.id,
        })
    } else {
        None
    };
    Ok(Json(OwnedMemoriesResponse {
        memories: rows.into_iter().map(OwnedMemory::from).collect(),
        next,
    }))
}

/// Delete one extracted memory, shared or private. Its tombstone goes to
/// `GET /svc/v1/rows/deletions`.
#[utoipa::path(
    delete,
    path = "/v2/comp/user/{user_id}/memories/{memory_id}",
    tag = "companion",
    params(
        ("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"),
        ("memory_id" = Uuid, Path, description = "The memory's id")
    ),
    responses(
        (status = 204, description = "deleted"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT"),
        (status = 404, description = "no such extracted memory of this user \
            (including one already deleted)")
    ),
    security(("bearer" = []))
)]
async fn delete_memory(
    State(state): State<AppState>,
    Path((user_id, memory_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<StatusCode, AppError> {
    owner_only(user_id, jwt_user)?;
    if (MemoryRepo { pool: &state.pool })
        .delete_extracted_owned(user_id, memory_id)
        .await?
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::NotFound("memory not found".into()))
    }
}

/// The user's views, newest first: what the engine has read of how they regard
/// people and things, each with the scenes it rests on. A level is computed as
/// the list is read.
#[utoipa::path(
    get,
    path = "/v2/comp/user/{user_id}/views",
    tag = "companion",
    params(("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)")),
    responses(
        (status = 200, body = OwnedViewsResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT")
    ),
    security(("bearer" = []))
)]
async fn list_views(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<OwnedViewsResponse>, AppError> {
    owner_only(user_id, jwt_user)?;
    let rule = state.model_config.view_settings().map(|s| s.rule);
    let views = UserViewRepo { pool: &state.pool }
        .read(user_id, rule.as_ref())
        .await?;
    Ok(Json(OwnedViewsResponse {
        views: views.into_iter().map(OwnedView::from).collect(),
    }))
}

/// Delete one view. Its tombstone goes to `GET /svc/v1/rows/deletions`. Lines
/// already read are not read again and button presses made before the delete are
/// not counted again, so the view returns only from what the user does
/// afterwards, or from lines typed before the delete that had not been read yet.
#[utoipa::path(
    delete,
    path = "/v2/comp/user/{user_id}/views/{view_id}",
    tag = "companion",
    params(
        ("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"),
        ("view_id" = Uuid, Path, description = "The view's id")
    ),
    responses(
        (status = 204, description = "deleted"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT"),
        (status = 404, description = "no such view of this user (including one already deleted)")
    ),
    security(("bearer" = []))
)]
async fn delete_view(
    State(state): State<AppState>,
    Path((user_id, view_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<StatusCode, AppError> {
    owner_only(user_id, jwt_user)?;
    if (UserViewRepo { pool: &state.pool })
        .delete_owned(user_id, view_id)
        .await?
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::NotFound("view not found".into()))
    }
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_memories))
        .routes(routes!(delete_memory))
        .routes(routes!(list_views))
        .routes(routes!(delete_view))
}

#[cfg(test)]
mod tests {
    use axum::body::{to_bytes, Body};
    use axum::http::{header, Method, Request, StatusCode};
    use axum::Router;
    use chrono::{DateTime, TimeZone, Utc};
    use serde_json::Value;
    use sqlx::PgPool;
    use tower::ServiceExt;
    use uuid::Uuid;

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{build_router, mint_test_jwt, seed_persona_instance};
    use crate::view_context::tests::{seed_view, views_state};
    use eros_engine_core::views::Level;

    async fn call(app: &Router, method: Method, uri: &str, as_user: Uuid) -> (StatusCode, Value) {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(
                        header::AUTHORIZATION,
                        format!("Bearer {}", mint_test_jwt(as_user)),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    }

    /// An extracted profile memory created at `at`.
    async fn seed_memory(pool: &PgPool, user: Uuid, content: &str, at: DateTime<Utc>) -> Uuid {
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id) VALUES ($1) RETURNING id",
        )
        .bind(user)
        .fetch_one(pool)
        .await
        .unwrap();
        let mut embedding = vec![0.0_f32; 512];
        embedding[0] = 1.0;
        let id = eros_engine_store::memory::MemoryRepo { pool }
            .upsert(
                eros_engine_store::memory::MemoryLayer::Profile,
                session,
                user,
                None,
                content,
                &embedding,
                Some("fact"),
                None,
            )
            .await
            .unwrap();
        set_created_at(pool, id, at).await;
        id
    }

    /// An extracted memory private to the user's relationship with `instance`,
    /// labelled `domain`, created at `at`.
    async fn seed_private_memory(
        pool: &PgPool,
        user: Uuid,
        instance: Uuid,
        content: &str,
        domain: &str,
        at: DateTime<Utc>,
    ) -> Uuid {
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user)
        .bind(instance)
        .fetch_one(pool)
        .await
        .unwrap();
        let mut embedding = vec![0.0_f32; 512];
        embedding[0] = 1.0;
        let id = eros_engine_store::memory::MemoryRepo { pool }
            .upsert(
                eros_engine_store::memory::MemoryLayer::Relationship,
                session,
                user,
                Some(instance),
                content,
                &embedding,
                Some("fact"),
                Some(&serde_json::json!({ "domain": domain })),
            )
            .await
            .unwrap();
        set_created_at(pool, id, at).await;
        id
    }

    async fn set_created_at(pool: &PgPool, memory: Uuid, at: DateTime<Utc>) {
        sqlx::query("UPDATE engine.companion_memories SET created_at = $2 WHERE id = $1")
            .bind(memory)
            .bind(at)
            .execute(pool)
            .await
            .unwrap();
    }

    fn t(h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 10, h, 0, 0).unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn memories_list_pages_newest_first_for_the_owner(pool: PgPool) {
        let user = Uuid::new_v4();
        let old = seed_memory(&pool, user, "养了一只猫", t(1)).await;
        let new = seed_memory(&pool, user, "喜欢爬山", t(2)).await;
        let app = build_router(test_state(pool.clone()));

        let (status, body) = call(
            &app,
            Method::GET,
            &format!("/v2/comp/user/{user}/memories"),
            user,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let ids: Vec<&str> = body["memories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec![new.to_string(), old.to_string()]);
        assert_eq!(body["memories"][0]["category"], "fact");
        assert!(body["next"].is_null());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn memories_list_carries_both_layers_with_instance_and_domain(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let unlabelled = seed_memory(&pool, user, "养了一只猫", t(1)).await;
        let dropped = seed_memory(&pool, user, "喜欢爬山", t(2)).await;
        sqlx::query("UPDATE engine.companion_memories SET metadata = $2 WHERE id = $1")
            .bind(dropped)
            .bind(serde_json::json!({ "domain": "kink" }))
            .execute(&pool)
            .await
            .unwrap();
        let private = seed_private_memory(&pool, user, instance, "在上夜班", "career", t(3)).await;
        let app = build_router(test_state(pool.clone()));

        let (status, body) = call(
            &app,
            Method::GET,
            &format!("/v2/comp/user/{user}/memories"),
            user,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let got: Vec<Value> = body["memories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| serde_json::json!([m["id"], m["instance_id"], m["domain"], m["metadata"]]))
            .collect();
        assert_eq!(
            got,
            vec![
                serde_json::json!([private, instance, "circumstance", { "domain": "career" }]),
                serde_json::json!([dropped, null, "kink", { "domain": "kink" }]),
                serde_json::json!([unlabelled, null, "other", null]),
            ]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_private_memory_is_deleted_with_a_tombstone(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let memory = seed_private_memory(&pool, user, instance, "在上夜班", "career", t(1)).await;
        let app = build_router(test_state(pool.clone()));
        let uri = format!("/v2/comp/user/{user}/memories/{memory}");

        let (status, _) = call(&app, Method::DELETE, &uri, Uuid::new_v4()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = call(&app, Method::DELETE, &uri, user).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = call(&app, Method::DELETE, &uri, user).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "already gone");

        let tombs: Vec<(String, Uuid)> =
            sqlx::query_as("SELECT kind, id FROM engine.row_deletions")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(tombs, vec![("memory".to_string(), memory)]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn lists_refuse_another_user_and_half_a_cursor(pool: PgPool) {
        let user = Uuid::new_v4();
        let app = build_router(test_state(pool.clone()));
        let (status, _) = call(
            &app,
            Method::GET,
            &format!("/v2/comp/user/{user}/memories"),
            Uuid::new_v4(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = call(
            &app,
            Method::GET,
            &format!("/v2/comp/user/{user}/memories?before=2026-11-10T08%3A00%3A00Z"),
            user,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "before without before_id");
        let (status, _) = call(
            &app,
            Method::GET,
            &format!("/v2/comp/user/{user}/memories?before_id={}", Uuid::new_v4()),
            user,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "before_id without before");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn deletes_are_204_once_then_404_and_owner_only(pool: PgPool) {
        let (user, other) = (Uuid::new_v4(), Uuid::new_v4());
        let memory = seed_memory(&pool, user, "养了一只猫", t(1)).await;
        let app = build_router(test_state(pool.clone()));

        let uri = format!("/v2/comp/user/{user}/memories/{memory}");
        let (status, _) = call(&app, Method::DELETE, &uri, other).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "another user's token");
        let (status, _) = call(&app, Method::DELETE, &uri, user).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = call(&app, Method::DELETE, &uri, user).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "already gone");

        let tombs: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.row_deletions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(tombs, 1);
    }

    fn dec(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap()
    }

    /// A Mid love view resting on one line with a persona on December 6th, and
    /// a Past taste view created a day later: `(love, instance, taste)`.
    async fn seed_two_views(pool: &PgPool, user: Uuid) -> (Uuid, Uuid, Uuid) {
        let love = seed_view(
            pool,
            user,
            "love",
            "用户在感情里先说出口",
            Level::Mid,
            dec(6),
        )
        .await;
        let instance: Uuid = sqlx::query_scalar(
            "SELECT s.instance_id FROM engine.user_view_evidence e \
               JOIN engine.chat_messages m ON m.id = e.message_id \
               JOIN engine.chat_sessions s ON s.id = m.session_id \
              WHERE e.view_id = $1",
        )
        .bind(love)
        .fetch_one(pool)
        .await
        .unwrap();
        let taste = seed_view(pool, user, "taste", "用户喜欢冷色调", Level::Past, dec(7)).await;
        (love, instance, taste)
    }

    fn love_scenes(instance: Uuid) -> Value {
        serde_json::json!([{
            "instance_id": instance,
            "session_id": null,
            "day": "2026-12-06",
            "strength": "stated",
            "stance": "support",
        }])
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn views_list_carries_level_net_and_scenes(pool: PgPool) {
        let user = Uuid::new_v4();
        let (love, instance, taste) = seed_two_views(&pool, user).await;
        let app = build_router(views_state(pool.clone()));

        let (status, body) = call(
            &app,
            Method::GET,
            &format!("/v2/comp/user/{user}/views"),
            user,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let views = body["views"].as_array().unwrap();
        assert_eq!(views.len(), 2);
        assert_eq!(views[0]["id"], taste.to_string());
        assert_eq!(views[0]["level"], "past");
        assert_eq!(views[0]["net"], 0);
        assert_eq!(views[0]["scenes"], serde_json::json!([]));
        let at = serde_json::to_value(dec(6)).unwrap();
        assert_eq!(
            views[1],
            serde_json::json!({
                "id": love,
                "category": "love",
                "statement": "用户在感情里先说出口",
                "level": "mid",
                "net": 1,
                "created_at": at,
                "updated_at": at,
                "scenes": love_scenes(instance),
            })
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn views_list_has_null_levels_without_the_section(pool: PgPool) {
        let user = Uuid::new_v4();
        let (_, instance, _) = seed_two_views(&pool, user).await;
        let app = build_router(test_state(pool.clone()));

        let (status, body) = call(
            &app,
            Method::GET,
            &format!("/v2/comp/user/{user}/views"),
            user,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let views = body["views"].as_array().unwrap();
        assert_eq!(views.len(), 2);
        for view in views {
            assert_eq!(view.get("level"), Some(&Value::Null), "{view}");
            assert_eq!(view.get("net"), Some(&Value::Null), "{view}");
        }
        assert_eq!(views[1]["scenes"], love_scenes(instance));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_scene_names_its_session(pool: PgPool) {
        let user = Uuid::new_v4();
        let view = seed_view(&pool, user, "love", "甲", Level::Past, dec(6)).await;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') \
             RETURNING id",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        let line: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '话', $2) RETURNING id",
        )
        .bind(group)
        .bind(dec(6))
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
             VALUES ($1, $2, 'oppose', 'weak')",
        )
        .bind(view)
        .bind(line)
        .execute(&pool)
        .await
        .unwrap();
        let app = build_router(views_state(pool.clone()));

        let (status, body) = call(
            &app,
            Method::GET,
            &format!("/v2/comp/user/{user}/views"),
            user,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["views"][0]["scenes"],
            serde_json::json!([{
                "instance_id": null,
                "session_id": group,
                "day": "2026-12-06",
                "strength": "weak",
                "stance": "oppose",
            }])
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn views_belong_to_their_owner(pool: PgPool) {
        let (user, other) = (Uuid::new_v4(), Uuid::new_v4());
        let mine = seed_view(&pool, user, "love", "甲", Level::Past, dec(6)).await;
        let theirs = seed_view(&pool, other, "love", "乙", Level::Past, dec(6)).await;
        let app = build_router(views_state(pool.clone()));

        let list = format!("/v2/comp/user/{user}/views");
        let (status, _) = call(&app, Method::GET, &list, other).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = call(&app, Method::DELETE, &format!("{list}/{mine}"), other).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = call(&app, Method::DELETE, &format!("{list}/{theirs}"), user).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "not the caller's view");
        let (status, body) = call(&app, Method::GET, &list, user).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let ids: Vec<&Value> = body["views"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| &v["id"])
            .collect();
        assert_eq!(ids, [&serde_json::json!(mine)]);

        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.user_views")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 2);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn deleting_a_view_leaves_a_view_tombstone(pool: PgPool) {
        let user = Uuid::new_v4();
        let view = seed_view(&pool, user, "love", "甲", Level::Mid, dec(6)).await;
        let app = build_router(views_state(pool.clone()));
        let list = format!("/v2/comp/user/{user}/views");
        let uri = format!("{list}/{view}");

        let (status, _) = call(&app, Method::DELETE, &uri, user).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = call(&app, Method::DELETE, &uri, user).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "already gone");

        let (_, body) = call(&app, Method::GET, &list, user).await;
        assert_eq!(body["views"], serde_json::json!([]));
        let tombs: Vec<(String, Uuid)> =
            sqlx::query_as("SELECT kind, id FROM engine.row_deletions")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(tombs, vec![("view".to_string(), view)]);
    }
}
