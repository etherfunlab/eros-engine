// SPDX-License-Identifier: AGPL-3.0-only
//! `/v2/comp/instance/{instance_id}/relations`: what the user's personas are
//! to each other (spec docs/superpowers/specs/2026-12-22-persona-relations-
//! frith-and-philia-design.md §9). The path is symmetric: either persona can
//! be the first. The caller writes Frith; nothing here writes Philia.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_store::persona::{InstanceGate, PersonaRepo};
use eros_engine_store::relations::{FrithRow, RelationRepo};

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::routes::companion_stream::plain_text;
use crate::state::AppState;

const MAX_FRITH_CHARS: usize = 200;

/// The fixed relation of two personas.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct FrithView {
    pub content: String,
    /// Family: no romance grows between the two.
    pub kin: bool,
    pub updated_at: DateTime<Utc>,
}

impl From<FrithRow> for FrithView {
    fn from(r: FrithRow) -> Self {
        Self {
            content: r.content,
            kin: r.kin,
            updated_at: r.updated_at,
        }
    }
}

/// One persona this one has a relation with.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RelationView {
    /// The other persona.
    pub instance_id: Uuid,
    pub name: String,
    pub frith: Option<FrithView>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RelationsResponse {
    /// The newest update first. Archived personas are left out.
    pub relations: Vec<RelationView>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutFrithRequest {
    /// Describes both, by name where the direction matters. 1–200 chars after
    /// trim, no line-break or control characters.
    #[schema(max_length = 200)]
    pub content: String,
    /// Family: no romance grows between the two.
    #[serde(default)]
    pub kin: bool,
}

/// The same gate as the items routes: 404 for an unknown or archived
/// instance, 403 for another user's.
async fn owned_instance(
    state: &AppState,
    instance_id: Uuid,
    jwt_user: Uuid,
) -> Result<InstanceGate, AppError> {
    let gate = PersonaRepo { pool: &state.pool }
        .load_instance_gate(instance_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such instance".into()))?;
    if gate.owner_uid != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    Ok(gate)
}

/// Both sides owned, two different personas, neither a BYOC instance.
async fn owned_pair(state: &AppState, x: Uuid, y: Uuid, jwt_user: Uuid) -> Result<(), AppError> {
    let gates = [
        owned_instance(state, x, jwt_user).await?,
        owned_instance(state, y, jwt_user).await?,
    ];
    if x == y {
        return Err(AppError::Unprocessable(
            "a persona has no relation with herself".into(),
        ));
    }
    if gates.iter().any(|g| g.genome_id.is_none()) {
        return Err(AppError::Unprocessable(
            "a BYOC instance has no relations".into(),
        ));
    }
    Ok(())
}

#[utoipa::path(
    get,
    path = "/v2/comp/instance/{instance_id}/relations",
    tag = "persona",
    params(("instance_id" = Uuid, Path, description = "Persona instance id owned by the JWT user")),
    responses(
        (status = 200, body = RelationsResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "instance is not owned by the JWT user"),
        (status = 404, description = "no such active instance")
    ),
    security(("bearer" = []))
)]
async fn list_relations(
    State(state): State<AppState>,
    Path(instance_id): Path<Uuid>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<RelationsResponse>, AppError> {
    owned_instance(&state, instance_id, jwt_user).await?;
    let relations = RelationRepo { pool: &state.pool }
        .of(instance_id, false, i64::MAX)
        .await?
        .into_iter()
        .map(|r| {
            let (other, name) = r.other(instance_id);
            RelationView {
                instance_id: other,
                name: name.to_owned(),
                frith: r.frith.map(Into::into),
            }
        })
        .collect();
    Ok(Json(RelationsResponse { relations }))
}

#[utoipa::path(
    put,
    path = "/v2/comp/instance/{instance_id}/relations/{other_instance_id}/frith",
    tag = "persona",
    params(
        ("instance_id" = Uuid, Path, description = "Persona instance id owned by the JWT user"),
        ("other_instance_id" = Uuid, Path, description = "Another one, in either order")
    ),
    request_body = PutFrithRequest,
    responses(
        (status = 200, description = "created or replaced", body = FrithView),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "an instance is not owned by the JWT user"),
        (status = 404, description = "no such active instance, on either side"),
        (status = 422, description = "the same instance twice, a BYOC instance, or a \
            content out of bounds or with control characters")
    ),
    security(("bearer" = []))
)]
async fn put_frith(
    State(state): State<AppState>,
    Path((instance_id, other)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
    Json(req): Json<PutFrithRequest>,
) -> Result<Json<FrithView>, AppError> {
    owned_pair(&state, instance_id, other, jwt_user).await?;
    let content =
        plain_text(&req.content, "content", MAX_FRITH_CHARS).map_err(AppError::Unprocessable)?;
    let row = RelationRepo { pool: &state.pool }
        .put_frith(instance_id, other, &content, req.kin)
        .await?;
    Ok(Json(row.into()))
}

#[utoipa::path(
    delete,
    path = "/v2/comp/instance/{instance_id}/relations/{other_instance_id}/frith",
    tag = "persona",
    params(
        ("instance_id" = Uuid, Path, description = "Persona instance id owned by the JWT user"),
        ("other_instance_id" = Uuid, Path, description = "Another one, in either order")
    ),
    responses(
        (status = 204, description = "deleted"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "an instance is not owned by the JWT user"),
        (status = 404, description = "no such active instance on either side, or no Frith"),
        (status = 422, description = "the same instance twice, or a BYOC instance")
    ),
    security(("bearer" = []))
)]
async fn delete_frith(
    State(state): State<AppState>,
    Path((instance_id, other)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<StatusCode, AppError> {
    owned_pair(&state, instance_id, other, jwt_user).await?;
    let deleted = RelationRepo { pool: &state.pool }
        .delete_frith(instance_id, other)
        .await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::NotFound("no such relation".into()))
    }
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_relations))
        .routes(routes!(put_frith, delete_frith))
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use serde_json::json;
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_byoc_instance_with_key, seed_genome, seed_instance,
        seed_persona_instance, send_request,
    };

    async fn call(
        pool: &PgPool,
        method: &str,
        path: String,
        user: Uuid,
        body: Option<serde_json::Value>,
    ) -> (StatusCode, serde_json::Value) {
        let req = Request::builder()
            .method(method)
            .uri(format!("/v2/comp/instance/{path}"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(user)),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        send_request(&mut build_router(test_state(pool.clone())), req).await
    }

    async fn named(pool: &PgPool, owner: Uuid, name: &str) -> Uuid {
        let genome = seed_genome(pool, name).await;
        seed_instance(pool, genome, owner).await
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_frith_is_written_read_and_deleted_from_either_side(pool: PgPool) {
        let owner = Uuid::new_v4();
        let yun = named(&pool, owner, "云").await;
        let lan = named(&pool, owner, "若岚").await;

        let (s, put) = call(
            &pool,
            "PUT",
            format!("{lan}/relations/{yun}/frith"),
            owner,
            Some(json!({"content": " 若岚是云的姐姐 ", "kin": true})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(put["content"], "若岚是云的姐姐");
        for (me, other, name) in [(yun, lan, "若岚"), (lan, yun, "云")] {
            let (s, body) = call(&pool, "GET", format!("{me}/relations"), owner, None).await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(body["relations"].as_array().unwrap().len(), 1);
            let r = &body["relations"][0];
            assert_eq!(r["instance_id"], json!(other));
            assert_eq!(r["name"], name);
            assert_eq!(r["frith"], put);
        }

        // Replaced from the other side, `kin` back to its default.
        let (_, put) = call(
            &pool,
            "PUT",
            format!("{yun}/relations/{lan}/frith"),
            owner,
            Some(json!({"content": "同事"})),
        )
        .await;
        assert_eq!(
            (&put["content"], &put["kin"]),
            (&json!("同事"), &json!(false))
        );

        let frith = format!("{yun}/relations/{lan}/frith");
        let (s, _) = call(&pool, "DELETE", frith.clone(), owner, None).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (s, _) = call(&pool, "DELETE", frith, owner, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (_, body) = call(&pool, "GET", format!("{yun}/relations"), owner, None).await;
        assert_eq!(body, json!({ "relations": [] }));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn what_a_frith_cannot_be(pool: PgPool) {
        let owner = Uuid::new_v4();
        let me = seed_persona_instance(&pool, owner).await;
        let other = seed_persona_instance(&pool, owner).await;
        let (byoc, _) = seed_byoc_instance_with_key(&pool, owner).await;
        let gone = seed_persona_instance(&pool, owner).await;
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(gone)
            .execute(&pool)
            .await
            .unwrap();
        let stranger = Uuid::new_v4();
        let theirs = seed_persona_instance(&pool, stranger).await;

        let long = "字".repeat(201);
        let max = "字".repeat(200);
        for (x, y, content, want) in [
            (me, me, "同事", StatusCode::UNPROCESSABLE_ENTITY),
            (me, byoc, "同事", StatusCode::UNPROCESSABLE_ENTITY),
            (byoc, me, "同事", StatusCode::UNPROCESSABLE_ENTITY),
            (me, other, "  ", StatusCode::UNPROCESSABLE_ENTITY),
            (me, other, long.as_str(), StatusCode::UNPROCESSABLE_ENTITY),
            (me, other, "a\nb", StatusCode::UNPROCESSABLE_ENTITY),
            (me, other, max.as_str(), StatusCode::OK),
            (me, theirs, "同事", StatusCode::FORBIDDEN),
            (theirs, me, "同事", StatusCode::FORBIDDEN),
            (me, gone, "同事", StatusCode::NOT_FOUND),
            (gone, me, "同事", StatusCode::NOT_FOUND),
            (me, Uuid::new_v4(), "同事", StatusCode::NOT_FOUND),
        ] {
            let path = format!("{x}/relations/{y}/frith");
            let (s, _) = call(&pool, "PUT", path, owner, Some(json!({"content": content}))).await;
            assert_eq!(s, want, "{x} {y} {content}");
        }
        let (s, _) = call(&pool, "GET", format!("{theirs}/relations"), owner, None).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        let (s, _) = call(&pool, "GET", format!("{gone}/relations"), owner, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
}
