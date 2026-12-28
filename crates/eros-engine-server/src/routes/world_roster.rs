// SPDX-License-Identifier: AGPL-3.0-only
//! Who is in the user's world. Same JWT contract as `companion.rs`: the path
//! `user_id` MUST equal the JWT `sub`.

use axum::{
    extract::{Extension, Path, State},
    Json,
};
use serde::Serialize;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_store::world::WorldRepo;

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct WorldPersonaDto {
    pub instance_id: Uuid,
    /// Her life moves on now: the stories layer is on and the user chatted
    /// with her inside its activity window. `false` is a pause, which the
    /// next chat ends.
    pub advancing: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct WorldRosterResponse {
    /// The world between the personas moves on now: the user is enrolled, the
    /// world director runs, and the user was active inside its activity
    /// window, when it has one. `false` is a pause, which the next chat or
    /// town comment ends.
    pub world_advancing: bool,
    /// The most recently chatted-with first.
    pub personas: Vec<WorldPersonaDto>,
}

/// The personas in the user's world, whether each one's life is advancing, and
/// whether the world between them is. Unenrolled users get an empty list, not
/// an error.
#[utoipa::path(
    get,
    path = "/world/{user_id}/roster",
    tag = "world_roster",
    params(("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)")),
    responses(
        (status = 200, body = WorldRosterResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT")
    ),
    security(("bearer" = []))
)]
async fn get_roster(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<WorldRosterResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let window = crate::pipeline::story::running_window(&state);
    let personas = WorldRepo { pool: &state.pool }
        .roster_activity(user_id, window)
        .await?
        .into_iter()
        .map(|(instance_id, advancing)| WorldPersonaDto {
            instance_id,
            advancing,
        })
        .collect();
    let world_advancing = crate::pipeline::world::advancing(&state, user_id).await?;
    Ok(Json(WorldRosterResponse {
        world_advancing,
        personas,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_roster))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_byoc_session, seed_persona_instance, send_request,
    };
    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
    };
    use sqlx::PgPool;

    const DIRECTORS: &str = "[tasks.world_director]\nmodel=\"m\"\nfilter_prompt=\"p\"\n\
         [tasks.world_stories_director]\nmodel=\"m\"\nfilter_prompt=\"p\"\n\
         active_window_hours=48\n";

    fn state(pool: &PgPool, toml: &str) -> AppState {
        let mut state = test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(toml).unwrap(),
        );
        state
    }

    async fn get(state: AppState, user: Uuid, jwt: Uuid) -> (StatusCode, serde_json::Value) {
        let req = Request::builder()
            .uri(format!("/world/{user}/roster"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(jwt)),
            )
            .body(Body::empty())
            .unwrap();
        send_request(&mut build_router(state), req).await
    }

    /// An owner with three personas: never chatted with, 72 hours quiet, and
    /// chatted with an hour ago. Returned in that order.
    async fn seed_owner(pool: &PgPool) -> (Uuid, [Uuid; 3]) {
        let owner = Uuid::new_v4();
        let mut ids = [Uuid::nil(); 3];
        for (id, hours) in ids.iter_mut().zip([None, Some(72), Some(1)]) {
            *id = seed_persona_instance(pool, owner).await;
            if let Some(hours) = hours {
                sqlx::query(
                    "INSERT INTO engine.chat_sessions (user_id, instance_id, last_active_at) \
                     VALUES ($1, $2, now() - make_interval(hours => $3))",
                )
                .bind(owner)
                .bind(*id)
                .bind(hours)
                .execute(pool)
                .await
                .unwrap();
            }
        }
        (owner, ids)
    }

    async fn enroll(pool: &PgPool, owner: Uuid, stories: bool) {
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, $2)",
        )
        .bind(owner)
        .bind(stories)
        .execute(pool)
        .await
        .unwrap();
    }

    fn roster(ids: [Uuid; 3], newest_advances: bool, world: bool) -> serde_json::Value {
        serde_json::json!({ "world_advancing": world, "personas": [
            { "instance_id": ids[2], "advancing": newest_advances },
            { "instance_id": ids[1], "advancing": false },
            { "instance_id": ids[0], "advancing": false },
        ]})
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_roster_says_who_is_advancing(pool: PgPool) {
        let (owner, ids) = seed_owner(&pool).await;
        // Another user's persona, and one of a caller-carried card.
        seed_owner(&pool).await;
        seed_byoc_session(&pool, owner).await;
        enroll(&pool, owner, true).await;
        let (status, body) = get(state(&pool, DIRECTORS), owner, owner).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, roster(ids, true, true));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn nobody_advances_while_stories_are_off(pool: PgPool) {
        let (owner, ids) = seed_owner(&pool).await;
        enroll(&pool, owner, true).await;
        let mut off = state(&pool, DIRECTORS);
        off.config.world.stories_disabled = true;
        let mut no_world = state(&pool, DIRECTORS);
        no_world.config.world.disabled = true;
        let mut no_tick = state(&pool, DIRECTORS);
        no_tick.config.world.tick = std::time::Duration::ZERO;
        let no_director = state(
            &pool,
            "[tasks.world_director]\nmodel=\"m\"\nfilter_prompt=\"p\"\n",
        );
        for (s, world) in [
            (off, true),
            (no_world, false),
            (no_tick, false),
            (no_director, true),
        ] {
            assert_eq!(get(s, owner, owner).await.1, roster(ids, false, world));
        }
        sqlx::query("UPDATE engine.world_enrollments SET stories_enabled = false")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            get(state(&pool, DIRECTORS), owner, owner).await.1,
            roster(ids, false, true),
            "the owner's own switch"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_user_who_is_not_enrolled_has_an_empty_roster(pool: PgPool) {
        let (owner, _) = seed_owner(&pool).await;
        let (status, body) = get(state(&pool, DIRECTORS), owner, owner).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!({ "world_advancing": false, "personas": [] })
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_world_pauses_outside_the_directors_window(pool: PgPool) {
        let (owner, _) = seed_owner(&pool).await;
        enroll(&pool, owner, false).await;
        let gated = || {
            state(
                &pool,
                "[tasks.world_director]\nmodel=\"m\"\nfilter_prompt=\"p\"\n\
                 active_window_hours=24\n",
            )
        };
        let advancing = async || get(gated(), owner, owner).await.1["world_advancing"].clone();
        assert_eq!(advancing().await, true);
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() - interval '25 hours'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(advancing().await, false);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_roster_requires_a_matching_jwt(pool: PgPool) {
        let (status, _) = get(state(&pool, DIRECTORS), Uuid::new_v4(), Uuid::new_v4()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}
