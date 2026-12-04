// SPDX-License-Identifier: AGPL-3.0-only
//! The rows of the scene director and the scene secretary
//! (`engine.chat_scene_events`, spec 2026-12-03-scene-director-and-secretary-
//! design.md §7). Both are best-effort telemetry, written fail-open by the
//! server; the secretary's rows double as the notes of where she is.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// `role` of a row written by the scene director (`pde_scene`).
pub const ROLE_DIRECTOR: &str = "director";
/// `role` of a row written by the scene secretary (`scene_extraction`).
pub const ROLE_SECRETARY: &str = "secretary";

/// One `engine.chat_scene_events` row: a single call of the scene director or
/// the scene secretary that ran to an end (spec 2026-12-03-scene-director-and-
/// secretary-design.md §7.1).
///
/// `status` is `ok`, or `exhausted` when the chain or the deadline gave no
/// answer. `scene` is a director row's scene for the turn, or a secretary row's
/// place after the turn, and is `None` without an answer. `payload` is the
/// request's sections as sent, with the empty string where the prompt shows
/// `（无）`; a director row also carries `now`, `after` and `used`.
pub struct SceneEventInsert<'a> {
    /// Attributes the row to a persona instance; no foreign key.
    pub instance_id: Uuid,
    pub session_id: Option<Uuid>,
    /// The user message the turn answers, for either role.
    pub message_id: Option<Uuid>,
    pub role: &'a str,
    pub status: &'a str,
    pub scene: Option<&'a str>,
    pub payload: serde_json::Value,
    /// The answering attempt's generation, or the last attempt that answered.
    pub generation_id: Option<&'a str>,
    /// Provider-layer failures for the chain behind this call, as a JSON
    /// array. `None` when nothing failed; an empty array is never written.
    pub llm_attempts: Option<serde_json::Value>,
    /// Gateway-layer failures for the same chain.
    pub gateway_errors: Option<serde_json::Value>,
}

/// Where a persona instance last said she was: the secretary's scene and the
/// whole seconds between that note and the turn's moment.
#[derive(Debug, Clone, PartialEq)]
pub struct LastNote {
    pub scene: String,
    pub seconds_ago: i64,
}

pub struct SceneEventRepo<'a> {
    pub pool: &'a PgPool,
}

impl SceneEventRepo<'_> {
    /// Append one row and return its id.
    pub async fn record(&self, row: SceneEventInsert<'_>) -> Result<Uuid, sqlx::Error> {
        insert(self.pool, row).await
    }

    /// [`record`](Self::record), but only while `live_session_id` is live,
    /// checked and written in one transaction that holds the session row (see
    /// `session_archive::lock_live_session`). `Ok(None)` = the session is
    /// archived, its owner erased, or it is unknown, and nothing was written;
    /// `Ok(Some(id))` = the row was appended. The secretary is the one writer:
    /// it derives where she is from the conversation, so an erasure must not
    /// be followed by a fresh note (spec 2026-12-03-scene-director-and-
    /// secretary-design.md §7.1).
    ///
    /// With `place` set, the place upsert runs in the same transaction,
    /// stamped by `row.message_id` (spec 2026-12-04-turn-facts-and-scene-
    /// state-design.md §6.2). A later turn that already holds the place is not
    /// an error: the row is appended and committed all the same.
    pub async fn record_if_live(
        &self,
        live_session_id: Uuid,
        row: SceneEventInsert<'_>,
        place: Option<&str>,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, live_session_id).await? {
            return Ok(None);
        }
        let (instance_id, message_id) = (row.instance_id, row.message_id);
        let id = insert(&mut *tx, row).await?;
        if let Some(place) = place {
            crate::scene_state::upsert_place(&mut *tx, instance_id, place, message_id).await?;
        }
        tx.commit().await?;
        Ok(Some(id))
    }

    /// The newest secretary note of `instance_id` that answered with a scene,
    /// in any session, created strictly before the turn's moment, with no lower
    /// bound (spec 2026-12-03-scene-director-and-secretary-design.md §7.2).
    /// Director rows, `exhausted` rows and rows whose scene was blanked by an
    /// erasure are not notes. The `WHERE` repeats the predicate of the partial
    /// index `idx_chat_scene_events_notes`, which the read runs over.
    ///
    /// The turn's moment is the `sent_at` of `driving_message`, the user
    /// message the turn answers; `now` stands in when the turn answers none or
    /// the id matches no row. The strict upper bound keeps the read to earlier
    /// turns: a later message the queue ran first does not leak into an earlier
    /// turn.
    pub async fn last_note(
        &self,
        instance_id: Uuid,
        driving_message: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<Option<LastNote>, sqlx::Error> {
        let row = sqlx::query_as::<_, (String, i64)>(
            "WITH m AS ( \
               SELECT COALESCE((SELECT sent_at FROM engine.chat_messages WHERE id = $2), $3) AS t \
             ) \
             SELECT e.scene, floor(extract(epoch FROM (m.t - e.created_at)))::bigint \
             FROM engine.chat_scene_events e, m \
             WHERE e.instance_id = $1 AND e.role = 'secretary' AND e.status = 'ok' \
               AND e.scene IS NOT NULL AND e.scene <> '' AND e.created_at < m.t \
             ORDER BY e.created_at DESC \
             LIMIT 1",
        )
        .bind(instance_id)
        .bind(driving_message)
        .bind(now)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(|(scene, seconds_ago)| LastNote { scene, seconds_ago }))
    }
}

/// The one INSERT behind [`SceneEventRepo::record`] and
/// [`SceneEventRepo::record_if_live`].
async fn insert<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    row: SceneEventInsert<'_>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO engine.chat_scene_events \
           (instance_id, session_id, message_id, role, status, scene, payload, \
            generation_id, llm_attempts, gateway_errors) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) \
         RETURNING id",
    )
    .bind(row.instance_id)
    .bind(row.session_id)
    .bind(row.message_id)
    .bind(row.role)
    .bind(row.status)
    .bind(row.scene)
    .bind(row.payload)
    .bind(row.generation_id)
    .bind(row.llm_attempts)
    .bind(row.gateway_errors)
    .fetch_one(executor)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_state::SceneStateRepo;
    use crate::testutil::{
        seed_chat_message, seed_chat_session, seed_generation, seed_persona_instance, seed_session,
    };
    use chrono::TimeZone;
    use sqlx::PgPool;

    /// The user message's `sent_at`, and the moment the reads count back from.
    fn noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 3, 12, 0, 0).unwrap()
    }

    fn minutes_before(mins: i64) -> DateTime<Utc> {
        noon() - chrono::Duration::minutes(mins)
    }

    /// A persona instance and the user message the turn answers, stamped
    /// `noon()`.
    async fn seed_turn(pool: &PgPool, user: Uuid) -> (Uuid, Uuid, Uuid) {
        let session = seed_chat_session(pool, user).await;
        let instance: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(session)
                .fetch_one(pool)
                .await
                .unwrap();
        let message = seed_chat_message(pool, session).await;
        sqlx::query("UPDATE engine.chat_messages SET sent_at = $2 WHERE id = $1")
            .bind(message)
            .bind(noon())
            .execute(pool)
            .await
            .unwrap();
        (instance, session, message)
    }

    /// Append one row at `at` and return its id. `record` stamps `now()`, so
    /// the row is moved to `at` afterwards.
    async fn seed_row(
        pool: &PgPool,
        instance: Uuid,
        session: Option<Uuid>,
        role: &str,
        status: &str,
        scene: Option<&str>,
        at: DateTime<Utc>,
    ) -> Uuid {
        let id = SceneEventRepo { pool }
            .record(SceneEventInsert {
                instance_id: instance,
                session_id: session,
                message_id: None,
                role,
                status,
                scene,
                payload: serde_json::json!({}),
                generation_id: None,
                llm_attempts: None,
                gateway_errors: None,
            })
            .await
            .unwrap();
        sqlx::query("UPDATE engine.chat_scene_events SET created_at = $2 WHERE id = $1")
            .bind(id)
            .bind(at)
            .execute(pool)
            .await
            .unwrap();
        id
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn last_note_reads_the_newest_secretary_note_in_any_session(pool: PgPool) {
        let user = Uuid::new_v4();
        let (instance, _turn_session, message) = seed_turn(&pool, user).await;
        let session_a = seed_session(&pool, user, instance, false).await;
        let session_b = seed_session(&pool, user, instance, false).await;
        seed_row(
            &pool,
            instance,
            Some(session_a),
            ROLE_SECRETARY,
            "ok",
            Some("在公司"),
            minutes_before(30),
        )
        .await;
        seed_row(
            &pool,
            instance,
            Some(session_b),
            ROLE_SECRETARY,
            "ok",
            Some("在地铁上"),
            minutes_before(12),
        )
        .await;

        let got = SceneEventRepo { pool: &pool }
            .last_note(instance, Some(message), noon())
            .await
            .unwrap();
        assert_eq!(
            got,
            Some(LastNote {
                scene: "在地铁上".to_string(),
                seconds_ago: 720,
            })
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn director_exhausted_and_blanked_rows_are_not_notes(pool: PgPool) {
        let user = Uuid::new_v4();
        let (instance, session, message) = seed_turn(&pool, user).await;
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_DIRECTOR,
            "ok",
            Some("在咖啡馆"),
            minutes_before(1),
        )
        .await;
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "exhausted",
            None,
            minutes_before(2),
        )
        .await;
        // An erased note: the row stays, its scene is gone.
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "ok",
            None,
            minutes_before(3),
        )
        .await;
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "ok",
            Some("在家"),
            minutes_before(50),
        )
        .await;

        let got = SceneEventRepo { pool: &pool }
            .last_note(instance, Some(message), noon())
            .await
            .unwrap();
        assert_eq!(
            got,
            Some(LastNote {
                scene: "在家".to_string(),
                seconds_ago: 3000,
            })
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_note_after_the_moment_is_not_read(pool: PgPool) {
        let user = Uuid::new_v4();
        let (instance, session, message) = seed_turn(&pool, user).await;
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "ok",
            Some("在家"),
            noon() + chrono::Duration::minutes(1),
        )
        .await;

        let got = SceneEventRepo { pool: &pool }
            .last_note(instance, Some(message), noon())
            .await
            .unwrap();
        assert_eq!(got, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_note_exactly_at_the_moment_is_not_read(pool: PgPool) {
        let user = Uuid::new_v4();
        let (instance, session, message) = seed_turn(&pool, user).await;
        // Created at the message's `sent_at`: the bound is strict.
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "ok",
            Some("在家"),
            noon(),
        )
        .await;

        let got = SceneEventRepo { pool: &pool }
            .last_note(instance, Some(message), noon())
            .await
            .unwrap();
        assert_eq!(got, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn last_note_is_per_instance(pool: PgPool) {
        let user = Uuid::new_v4();
        let (instance, session, message) = seed_turn(&pool, user).await;
        let other_instance = seed_persona_instance(&pool, user).await;
        let other_session = seed_session(&pool, user, other_instance, false).await;
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "ok",
            Some("在公司"),
            minutes_before(30),
        )
        .await;
        // Another instance's note is newer and is not read.
        seed_row(
            &pool,
            other_instance,
            Some(other_session),
            ROLE_SECRETARY,
            "ok",
            Some("在地铁上"),
            minutes_before(5),
        )
        .await;

        let got = SceneEventRepo { pool: &pool }
            .last_note(instance, Some(message), noon())
            .await
            .unwrap();
        assert_eq!(
            got,
            Some(LastNote {
                scene: "在公司".to_string(),
                seconds_ago: 1800,
            })
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_newer_exhausted_row_or_empty_scene_is_not_a_note(pool: PgPool) {
        let user = Uuid::new_v4();
        let (instance, session, message) = seed_turn(&pool, user).await;
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "ok",
            Some("在公司"),
            minutes_before(20),
        )
        .await;
        // `status` alone excludes this row: it carries a scene.
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "exhausted",
            Some("在咖啡馆"),
            minutes_before(5),
        )
        .await;
        // `scene <> ''` alone excludes this one: its status is `ok`.
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "ok",
            Some(""),
            minutes_before(3),
        )
        .await;

        let got = SceneEventRepo { pool: &pool }
            .last_note(instance, Some(message), noon())
            .await
            .unwrap();
        assert_eq!(
            got,
            Some(LastNote {
                scene: "在公司".to_string(),
                seconds_ago: 1200,
            })
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_moment_falls_back_to_now(pool: PgPool) {
        let user = Uuid::new_v4();
        let (instance, session, _message) = seed_turn(&pool, user).await;
        seed_row(
            &pool,
            instance,
            Some(session),
            ROLE_SECRETARY,
            "ok",
            Some("在家"),
            minutes_before(5),
        )
        .await;

        let repo = SceneEventRepo { pool: &pool };
        let want = Some(LastNote {
            scene: "在家".to_string(),
            seconds_ago: 300,
        });
        assert_eq!(repo.last_note(instance, None, noon()).await.unwrap(), want);
        // A message id that matches no row reads as no message.
        assert_eq!(
            repo.last_note(instance, Some(Uuid::nil()), noon())
                .await
                .unwrap(),
            want
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn chat_scene_events_has_rls_enabled(pool: PgPool) {
        let enabled: bool = sqlx::query_scalar(
            "SELECT relrowsecurity FROM pg_class \
             WHERE oid = 'engine.chat_scene_events'::regclass",
        )
        .fetch_one(&pool)
        .await
        .expect("query relrowsecurity for chat_scene_events");
        assert!(enabled, "RLS must be enabled on engine.chat_scene_events");
    }

    #[derive(sqlx::FromRow)]
    struct StoredRow {
        instance_id: Uuid,
        session_id: Option<Uuid>,
        message_id: Option<Uuid>,
        role: String,
        status: String,
        scene: Option<String>,
        payload: Option<serde_json::Value>,
        generation_id: Option<String>,
        llm_attempts: Option<serde_json::Value>,
        gateway_errors: Option<serde_json::Value>,
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn record_writes_every_column(pool: PgPool) {
        let user = Uuid::new_v4();
        let (instance, session, message) = seed_turn(&pool, user).await;
        seed_generation(&pool, "gen_scene_1").await;

        let id = SceneEventRepo { pool: &pool }
            .record(SceneEventInsert {
                instance_id: instance,
                session_id: Some(session),
                message_id: Some(message),
                role: ROLE_DIRECTOR,
                status: "ok",
                scene: Some("在地铁上"),
                payload: serde_json::json!({ "now": "在地铁上", "after": "在家", "used": "now" }),
                generation_id: Some("gen_scene_1"),
                llm_attempts: Some(serde_json::json!([{ "model": "a", "error": "timeout" }])),
                gateway_errors: Some(serde_json::json!([{ "code": 502 }])),
            })
            .await
            .unwrap();

        let row: StoredRow = sqlx::query_as(
            "SELECT instance_id, session_id, message_id, role, status, scene, payload, \
                    generation_id, llm_attempts, gateway_errors \
             FROM engine.chat_scene_events WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.instance_id, instance);
        assert_eq!(row.session_id, Some(session));
        assert_eq!(row.message_id, Some(message));
        assert_eq!(row.role, "director");
        assert_eq!(row.status, "ok");
        assert_eq!(row.scene.as_deref(), Some("在地铁上"));
        assert_eq!(
            row.payload,
            Some(serde_json::json!({ "now": "在地铁上", "after": "在家", "used": "now" }))
        );
        assert_eq!(row.generation_id.as_deref(), Some("gen_scene_1"));
        assert_eq!(
            row.llm_attempts,
            Some(serde_json::json!([{ "model": "a", "error": "timeout" }]))
        );
        assert_eq!(
            row.gateway_errors,
            Some(serde_json::json!([{ "code": 502 }]))
        );
    }

    /// A secretary row for `instance` answering `message`, for the `_if_live`
    /// tests.
    fn secretary_row(
        instance: Uuid,
        session: Uuid,
        message: Option<Uuid>,
        scene: &'static str,
    ) -> SceneEventInsert<'static> {
        SceneEventInsert {
            instance_id: instance,
            session_id: Some(session),
            message_id: message,
            role: ROLE_SECRETARY,
            status: "ok",
            scene: Some(scene),
            payload: serde_json::json!({}),
            generation_id: None,
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    async fn row_count(pool: &PgPool, instance: Uuid) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM engine.chat_scene_events WHERE instance_id = $1")
            .bind(instance)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn state_rows(pool: &PgPool, instance: Uuid) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM engine.chat_scene_state WHERE instance_id = $1")
            .bind(instance)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// A fixed instant, `s` seconds after `2026-12-01T12:00:00Z`.
    fn t(s: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap() + chrono::Duration::seconds(s)
    }

    /// A user message of `session` sent at `at`; returns its id.
    async fn message_at(pool: &PgPool, session: Uuid, at: DateTime<Utc>) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', 'seed', $2) RETURNING id",
        )
        .bind(session)
        .bind(at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn record_if_live_writes_nothing_for_an_archived_session(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = seed_session(&pool, user, instance, true).await;

        let id = SceneEventRepo { pool: &pool }
            .record_if_live(
                session,
                secretary_row(instance, session, None, "在山顶看风景"),
                Some("在山顶看风景"),
            )
            .await
            .unwrap();

        assert_eq!(
            (
                id,
                row_count(&pool, instance).await,
                state_rows(&pool, instance).await
            ),
            (None, 0, 0),
            "an archived session is skipped: neither the row nor the place is written"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn record_if_live_writes_on_a_live_session(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = seed_session(&pool, user, instance, false).await;

        let id = SceneEventRepo { pool: &pool }
            .record_if_live(
                session,
                secretary_row(instance, session, None, "在山顶看风景"),
                None,
            )
            .await
            .unwrap()
            .expect("a live session takes the row");

        let scene: Option<String> =
            sqlx::query_scalar("SELECT scene FROM engine.chat_scene_events WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            (scene.as_deref(), row_count(&pool, instance).await),
            (Some("在山顶看风景"), 1)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_secretary_row_writes_the_place_in_its_transaction(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = seed_session(&pool, user, instance, false).await;
        let m1 = message_at(&pool, session, t(0)).await;

        let id = SceneEventRepo { pool: &pool }
            .record_if_live(
                session,
                secretary_row(instance, session, Some(m1), "在阳台"),
                Some("在阳台"),
            )
            .await
            .unwrap();

        assert!(id.is_some());
        let m2 = message_at(&pool, session, t(60)).await;
        let before = SceneStateRepo { pool: &pool }
            .before(instance, Some(m2), t(999))
            .await
            .unwrap();
        assert_eq!(before.place.unwrap().place, "在阳台");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_late_secretary_keeps_its_row_and_not_the_place(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = seed_session(&pool, user, instance, false).await;
        let m1 = message_at(&pool, session, t(0)).await;
        let m2 = message_at(&pool, session, t(60)).await;
        let state = SceneStateRepo { pool: &pool };
        state
            .set_place_if_live(session, instance, "在家", Some(m2))
            .await
            .unwrap();

        let id = SceneEventRepo { pool: &pool }
            .record_if_live(
                session,
                secretary_row(instance, session, Some(m1), "在公司"),
                Some("在公司"),
            )
            .await
            .unwrap();

        assert!(id.is_some());
        assert_eq!(row_count(&pool, instance).await, 1);
        let m3 = message_at(&pool, session, t(120)).await;
        let before = state.before(instance, Some(m3), t(999)).await.unwrap();
        assert_eq!(before.place.unwrap().place, "在家");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_secretary_row_without_a_place_leaves_the_state_alone(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = seed_session(&pool, user, instance, false).await;
        let m1 = message_at(&pool, session, t(0)).await;

        let id = SceneEventRepo { pool: &pool }
            .record_if_live(
                session,
                secretary_row(instance, session, Some(m1), ""),
                None,
            )
            .await
            .unwrap();

        assert_eq!(
            (
                id.is_some(),
                row_count(&pool, instance).await,
                state_rows(&pool, instance).await
            ),
            (true, 1, 0)
        );
    }
}
