// SPDX-License-Identifier: AGPL-3.0-only
//! What the World system wrote about the user's personas, for a client that
//! shows it (spec docs/superpowers/specs/2026-12-29-world-system-reads-
//! replies-and-round-limits-design.md §2). Same JWT contract as
//! `companion.rs`: the path `user_id` MUST equal the JWT `sub`. The prompt
//! switches do not matter here.

use axum::{
    extract::{Extension, Path, Query, State},
    Json,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::philia::Side;
use eros_engine_store::relations::RelationRepo;
use eros_engine_store::story::StoryRepo;
use eros_engine_store::world::WorldRepo;

use super::paging;
use super::relations::PhiliaSideView;
use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct StoriesQuery {
    pub instance_id: Option<Uuid>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct MeetingsQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PersonaDigestsDto {
    pub instance_id: Uuid,
    /// How her own life is going, in a sentence or two. `null` when there is
    /// none, or while stories are off.
    pub story_digest: Option<String>,
    /// How the world between the personas looks from where she stands. `null`
    /// when there is none.
    pub world_digest: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct StoryEventDto {
    pub id: Uuid,
    pub instance_id: Uuid,
    pub category: String,
    pub content: String,
    pub story_date: NaiveDate,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Default, Serialize, utoipa::ToSchema)]
pub struct WorldStoriesResponse {
    /// Every persona in the user's world, in the roster's order, on every page.
    pub personas: Vec<PersonaDigestsDto>,
    /// Newest first.
    pub events: Vec<StoryEventDto>,
    /// Present when another page may exist; feed it back as `cursor`.
    pub next_cursor: Option<String>,
}

/// Two personas who have met. `a` and `b` are in a fixed order that says
/// nothing about them.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct MetPairDto {
    pub a: Uuid,
    pub b: Uuid,
    /// The relationship status: `none`, `dating`, `partner`, `peer`, `fwb`,
    /// `situationship`, `engaged` or `ex`.
    pub status: &'static str,
    pub cold_war: bool,
    /// What `a` feels for `b`.
    pub a_to_b: PhiliaSideView,
    /// What `b` feels for `a`.
    pub b_to_a: PhiliaSideView,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct MeetingDto {
    pub id: Uuid,
    pub a: Uuid,
    pub b: Uuid,
    pub content: String,
    pub at: DateTime<Utc>,
    /// Their relationship status changed in this meeting.
    pub status_changed: bool,
}

#[derive(Debug, Default, Serialize, utoipa::ToSchema)]
pub struct WorldMeetingsResponse {
    /// Every pair that has met, the newest update first, on every page.
    pub pairs: Vec<MetPairDto>,
    /// Newest first.
    pub meetings: Vec<MeetingDto>,
    /// Present when another page may exist; feed it back as `cursor`.
    pub next_cursor: Option<String>,
}

/// What each persona has been up to: her digests, and the events of her story.
/// Unenrolled users get an empty answer, not an error. Archived personas are
/// left out.
#[utoipa::path(
    get,
    path = "/world/{user_id}/stories",
    tag = "world_reads",
    params(
        ("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"),
        ("instance_id" = Option<Uuid>, Query, description = "Only this persona's events"),
        ("limit" = Option<i64>, Query, description = "Events per page, default 20, max 50"),
        ("cursor" = Option<String>, Query,
            description = "Opaque keyset cursor from the previous page's next_cursor")
    ),
    responses(
        (status = 200, body = WorldStoriesResponse),
        (status = 400, description = "malformed cursor"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT")
    ),
    security(("bearer" = []))
)]
async fn get_stories(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Query(q): Query<StoriesQuery>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<WorldStoriesResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let (limit, cursor) = paging::read(q.limit, q.cursor.as_deref())?;
    let config = &state.config.world;
    let world = WorldRepo { pool: &state.pool };
    if config.disabled || !world.enrolled(user_id).await? {
        return Ok(Json(WorldStoriesResponse::default()));
    }
    let mut world_digests = world.digests(user_id).await?;
    let stories_on = !config.stories_disabled && world.stories_enabled(user_id).await?;
    let (mut story_digests, events) = if stories_on {
        let repo = StoryRepo { pool: &state.pool };
        (
            repo.digests(user_id).await?,
            repo.events_page(user_id, q.instance_id, limit, cursor)
                .await?,
        )
    } else {
        Default::default()
    };
    let personas = world
        .roster_activity(user_id, None)
        .await?
        .into_iter()
        .map(|(instance_id, _)| PersonaDigestsDto {
            instance_id,
            story_digest: story_digests.remove(&instance_id),
            world_digest: world_digests.remove(&instance_id),
        })
        .collect();
    Ok(Json(WorldStoriesResponse {
        personas,
        next_cursor: paging::next(&events, limit, |e| (e.created_at, e.id)),
        events: events
            .into_iter()
            .map(|e| StoryEventDto {
                id: e.id,
                instance_id: e.instance_id,
                category: e.category,
                content: e.content,
                story_date: e.story_date,
                created_at: e.created_at,
            })
            .collect(),
    }))
}

/// What happened between the user's personas: where each pair that has met
/// stands, and their meetings. Unenrolled users get an empty answer, not an
/// error. Archived personas are left out.
#[utoipa::path(
    get,
    path = "/world/{user_id}/meetings",
    tag = "world_reads",
    params(
        ("user_id" = Uuid, Path, description = "Owner user id (must equal JWT sub)"),
        ("limit" = Option<i64>, Query, description = "Meetings per page, default 20, max 50"),
        ("cursor" = Option<String>, Query,
            description = "Opaque keyset cursor from the previous page's next_cursor")
    ),
    responses(
        (status = 200, body = WorldMeetingsResponse),
        (status = 400, description = "malformed cursor"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "user_id does not match JWT")
    ),
    security(("bearer" = []))
)]
async fn get_meetings(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Query(q): Query<MeetingsQuery>,
    Extension(AuthUser(jwt_user)): Extension<AuthUser>,
) -> Result<Json<WorldMeetingsResponse>, AppError> {
    if user_id != jwt_user {
        return Err(AppError::Forbidden("not your data".into()));
    }
    let (limit, cursor) = paging::read(q.limit, q.cursor.as_deref())?;
    let world = WorldRepo { pool: &state.pool };
    if state.config.world.disabled || !world.enrolled(user_id).await? {
        return Ok(Json(WorldMeetingsResponse::default()));
    }
    let ids: Vec<Uuid> = world
        .roster_activity(user_id, None)
        .await?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let repo = RelationRepo { pool: &state.pool };
    let pairs = repo
        .among(&ids, true)
        .await?
        .iter()
        .filter_map(|row| {
            let relationship = row.standing()?;
            Some(MetPairDto {
                a: row.a,
                b: row.b,
                status: relationship.status.as_str(),
                cold_war: relationship.cold_war(),
                a_to_b: PhiliaSideView::of(row, Side::A)?,
                b_to_a: PhiliaSideView::of(row, Side::B)?,
            })
        })
        .collect();
    let meetings = repo.meetings_page(&ids, limit, cursor).await?;
    Ok(Json(WorldMeetingsResponse {
        pairs,
        next_cursor: paging::next(&meetings, limit, |m| (m.created_at, m.id)),
        meetings: meetings
            .into_iter()
            .map(|m| MeetingDto {
                id: m.id,
                a: m.a,
                b: m.b,
                content: m.content,
                at: m.created_at,
                status_changed: m.status_changed,
            })
            .collect(),
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_stories))
        .routes(routes!(get_meetings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_persona_instance, send_request,
    };
    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
    };
    use serde_json::{json, Value};
    use sqlx::PgPool;

    async fn get(state: AppState, path: String, jwt: Uuid) -> (StatusCode, Value) {
        let req = Request::builder()
            .uri(format!("/world/{path}"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(jwt)),
            )
            .body(Body::empty())
            .unwrap();
        send_request(&mut build_router(state), req).await
    }

    fn encoded(cursor: &Value) -> String {
        cursor
            .as_str()
            .expect("a full page has a cursor")
            .replace('+', "%2B")
            .replace('|', "%7C")
    }

    async fn run(pool: &PgPool, sql: &str) {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    /// An enrolled owner with `n` personas, chatted with one after another, the
    /// first one last: the roster's order is theirs.
    async fn world_of(pool: &PgPool, n: i32) -> (Uuid, Vec<Uuid>) {
        let owner = Uuid::new_v4();
        let mut ids = Vec::new();
        for i in 0..n {
            let id = seed_persona_instance(pool, owner).await;
            sqlx::query(
                "INSERT INTO engine.chat_sessions (user_id, instance_id, last_active_at) \
                 VALUES ($1, $2, now() - make_interval(hours => $3))",
            )
            .bind(owner)
            .bind(id)
            .bind(i)
            .execute(pool)
            .await
            .unwrap();
            ids.push(id);
        }
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        (owner, ids)
    }

    async fn story_event(pool: &PgPool, owner: Uuid, instance: Uuid, content: &str, hours: i32) {
        sqlx::query(
            "INSERT INTO engine.persona_story_events \
                 (owner_uid, instance_id, category, content, story_date, created_at) \
             VALUES ($1, $2, 'work', $3, '2026-12-28', \
                     date_trunc('hour', now()) - make_interval(hours => $4))",
        )
        .bind(owner)
        .bind(instance)
        .bind(content)
        .bind(hours)
        .execute(pool)
        .await
        .unwrap();
    }

    fn contents(rows: &Value) -> Vec<&str> {
        let rows = rows.as_array().unwrap().iter();
        rows.map(|r| r["content"].as_str().unwrap()).collect()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stories_carry_digests_and_page_the_events(pool: PgPool) {
        let (owner, ids) = world_of(&pool, 3).await;
        let (stranger, theirs) = world_of(&pool, 1).await;
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) \
             VALUES ($1, '{}', jsonb_build_object($2::text, '街上新开了店', $3::text, ' '))",
        )
        .bind(owner)
        .bind(ids[0])
        .bind(ids[1])
        .execute(&pool)
        .await
        .unwrap();
        for (id, digest) in [(ids[1], "正在筹备开店"), (ids[2], "")] {
            sqlx::query(
                "INSERT INTO engine.persona_story_insights (instance_id, owner_uid, digest) \
                 VALUES ($1, $2, $3)",
            )
            .bind(id)
            .bind(owner)
            .bind(digest)
            .execute(&pool)
            .await
            .unwrap();
        }
        story_event(&pool, owner, ids[0], "a1", 1).await;
        story_event(&pool, owner, ids[1], "b2", 2).await;
        // One round writes its events at one time.
        story_event(&pool, owner, ids[0], "a3", 3).await;
        story_event(&pool, owner, ids[0], "a3", 3).await;
        story_event(&pool, stranger, theirs[0], "theirs", 0).await;

        let state = || test_state(pool.clone());
        let personas = json!([
            { "instance_id": ids[0], "story_digest": null, "world_digest": "街上新开了店" },
            { "instance_id": ids[1], "story_digest": "正在筹备开店", "world_digest": null },
            { "instance_id": ids[2], "story_digest": null, "world_digest": null },
        ]);
        let (status, body) = get(state(), format!("{owner}/stories?limit=3"), owner).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["personas"], personas);
        assert_eq!(contents(&body["events"]), ["a1", "b2", "a3"]);
        let first = &body["events"][0];
        assert_eq!(first["instance_id"], json!(ids[0]));
        assert_eq!(first["category"], "work");
        assert_eq!(first["story_date"], "2026-12-28");
        let cursor = encoded(&body["next_cursor"]);
        let path = format!("{owner}/stories?limit=3&cursor={cursor}");
        let (_, rest) = get(state(), path, owner).await;
        assert_eq!(rest["personas"], personas, "whole on every page");
        assert_eq!(contents(&rest["events"]), ["a3"]);
        assert_ne!(rest["events"][0]["id"], body["events"][2]["id"]);
        assert!(rest["next_cursor"].is_null());

        // One persona's events; another user's persona has none to give.
        for (id, want) in [(ids[1], vec!["b2"]), (theirs[0], vec![])] {
            let path = format!("{owner}/stories?instance_id={id}");
            let (_, body) = get(state(), path, owner).await;
            assert_eq!(contents(&body["events"]), want);
            assert_eq!(body["personas"], personas);
        }

        // The prompt switches do not matter; the layer's do.
        let mut prompts_off = state();
        prompts_off.config.world.prompt_disabled = true;
        prompts_off.config.world.stories_prompt_disabled = true;
        let (_, body) = get(prompts_off, format!("{owner}/stories"), owner).await;
        assert_eq!(contents(&body["events"]).len(), 4);
        let mut stories_off = state();
        stories_off.config.world.stories_disabled = true;
        let (_, off) = get(stories_off, format!("{owner}/stories"), owner).await;
        run(
            &pool,
            "UPDATE engine.world_enrollments SET stories_enabled = false",
        )
        .await;
        let (_, own_switch) = get(state(), format!("{owner}/stories"), owner).await;
        for body in [off, own_switch] {
            assert_eq!(body["events"], json!([]));
            assert_eq!(body["personas"][1]["story_digest"], Value::Null);
            assert_eq!(body["personas"][0]["world_digest"], "街上新开了店");
        }

        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(ids[0])
            .execute(&pool)
            .await
            .unwrap();
        run(
            &pool,
            "UPDATE engine.world_enrollments SET stories_enabled = true",
        )
        .await;
        let (_, body) = get(state(), format!("{owner}/stories"), owner).await;
        assert_eq!(body["personas"].as_array().unwrap().len(), 2);
        assert_eq!(contents(&body["events"]), ["b2"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn meetings_carry_pairs_by_label_and_page(pool: PgPool) {
        let (owner, mut ids) = world_of(&pool, 3).await;
        ids.sort();
        let [a, b, c] = ids[..] else { unreachable!() };
        let repo = RelationRepo { pool: &pool };
        // Family, who met; and two who are only written about.
        repo.put_frith(a, b, "姐妹", true).await.unwrap();
        repo.put_frith(b, c, "同事", false).await.unwrap();
        for (x, y, status) in [(a, b, "none"), (a, c, "dating")] {
            sqlx::query(
                "INSERT INTO engine.persona_philias \
                     (a_instance_id, b_instance_id, ab_trust, ab_intrigue, status, \
                      cold_war_since) \
                 VALUES ($1, $2, 0.9, 0.9, $3, CASE WHEN $3 = 'dating' THEN now() END)",
            )
            .bind(x)
            .bind(y)
            .bind(status)
            .execute(&pool)
            .await
            .unwrap();
        }
        for (x, y, content, before, after, hours) in [
            (a, c, Some("初次见面"), None, "none", 4),
            (a, c, Some("在一起了"), Some("none"), "dating", 3),
            (a, c, None, Some("dating"), "dating", 2),
            (a, b, Some("一起吃饭"), Some("none"), "none", 1),
        ] {
            sqlx::query(
                "INSERT INTO engine.persona_philia_events \
                     (a_instance_id, b_instance_id, content, verdict, state_before, \
                      state_after, created_at) \
                 VALUES ($1, $2, $3, '{}', $4, $5, now() - make_interval(hours => $6))",
            )
            .bind(x)
            .bind(y)
            .bind(content)
            .bind(before.map(|s: &str| json!({ "status": s })))
            .bind(json!({ "status": after }))
            .bind(hours)
            .execute(&pool)
            .await
            .unwrap();
        }

        let state = || test_state(pool.clone());
        let (status, body) = get(state(), format!("{owner}/meetings?limit=2"), owner).await;
        assert_eq!(status, StatusCode::OK);
        let pairs = body["pairs"].as_array().unwrap();
        assert_eq!(
            pairs.len(),
            2,
            "a pair with a text and no meeting is no pair"
        );
        let pair = |y: Uuid| pairs.iter().find(|p| p["b"] == json!(y)).unwrap();
        let kin = pair(b);
        assert_eq!(kin["a"], json!(a));
        assert_eq!(
            (&kin["status"], &kin["cold_war"]),
            (&json!("none"), &json!(false))
        );
        assert_eq!(kin["a_to_b"]["chemistry_label"], Value::Null, "family");
        let couple = pair(c);
        assert_eq!(
            (&couple["status"], &couple["cold_war"]),
            (&json!("dating"), &json!(true))
        );
        assert_eq!(couple["a_to_b"]["bond_label"], "soulmate");
        assert_eq!(couple["b_to_a"]["bond_label"], "acquaintance");
        assert!(couple["b_to_a"]["chemistry_label"].is_string());

        assert_eq!(contents(&body["meetings"]), ["一起吃饭", "在一起了"]);
        let changed = |m: &Value| m["status_changed"].as_bool().unwrap();
        assert!(!changed(&body["meetings"][0]) && changed(&body["meetings"][1]));
        assert_eq!(body["meetings"][1]["a"], json!(a));
        assert_eq!(body["meetings"][1]["b"], json!(c));
        let cursor = encoded(&body["next_cursor"]);
        let path = format!("{owner}/meetings?limit=2&cursor={cursor}");
        let (_, rest) = get(state(), path, owner).await;
        assert_eq!(rest["pairs"], body["pairs"], "whole on every page");
        assert_eq!(contents(&rest["meetings"]), ["初次见面"]);
        assert!(
            !changed(&rest["meetings"][0]),
            "a first meeting changes none"
        );
        assert!(rest["next_cursor"].is_null());

        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(c)
            .execute(&pool)
            .await
            .unwrap();
        let (_, body) = get(state(), format!("{owner}/meetings"), owner).await;
        assert_eq!(body["pairs"].as_array().unwrap().len(), 1);
        assert_eq!(contents(&body["meetings"]), ["一起吃饭"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn both_reads_are_empty_outside_the_world_and_guarded(pool: PgPool) {
        let (owner, ids) = world_of(&pool, 1).await;
        story_event(&pool, owner, ids[0], "a1", 1).await;
        let outsider = Uuid::new_v4();
        seed_persona_instance(&pool, outsider).await;
        let empty = |read: &str| match read {
            "stories" => json!({ "personas": [], "events": [], "next_cursor": null }),
            _ => json!({ "pairs": [], "meetings": [], "next_cursor": null }),
        };
        for read in ["stories", "meetings"] {
            let state = test_state(pool.clone());
            let (status, body) = get(state, format!("{outsider}/{read}"), outsider).await;
            assert_eq!((status, body), (StatusCode::OK, empty(read)));
            let mut off = test_state(pool.clone());
            off.config.world.disabled = true;
            let (status, body) = get(off, format!("{owner}/{read}"), owner).await;
            assert_eq!((status, body), (StatusCode::OK, empty(read)));

            let state = test_state(pool.clone());
            let (status, _) = get(state, format!("{owner}/{read}"), outsider).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            let state = test_state(pool.clone());
            let (status, _) = get(state, format!("{owner}/{read}?cursor=garbage"), owner).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
    }
}
