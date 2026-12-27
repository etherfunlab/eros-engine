// SPDX-License-Identifier: AGPL-3.0-only
//! Where a persona instance is and what she last wore
//! (`engine.chat_scene_state`, spec 2026-12-04-turn-facts-and-scene-state-
//! design.md §6).

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Where she last was, and the whole seconds between that write and the
/// reader's moment.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredPlace {
    pub place: String,
    pub seconds_ago: i64,
}

/// The clothing slot of her last picture as the composer was sent it (the
/// empty string for a `wear` picture whose slot was left to the composer), who
/// dressed her (`engine`, `plan`, `steward`), the style of an accepted
/// `ask_wear` or of an outfit kept into the water, and the whole seconds
/// between that write and the reader's moment.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredOutfit {
    pub clothing: String,
    pub source: Option<String>,
    pub wear: Option<String>,
    pub seconds_ago: i64,
}

/// What a turn reads of the row before it runs: each fact, or `None` where it
/// is unwritten or stamped by this turn or a later one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneBefore {
    pub place: Option<StoredPlace>,
    pub outfit: Option<StoredOutfit>,
}

/// The outfit columns of one write.
pub struct OutfitWrite<'a> {
    pub clothing: &'a str,
    pub source: Option<&'a str>,
    pub wear: Option<&'a str>,
}

pub struct SceneStateRepo<'a> {
    pub pool: &'a PgPool,
}

impl SceneStateRepo<'_> {
    /// The place and the outfit of `instance_id` as a turn at its moment reads
    /// them, with their ages (spec 2026-12-04-turn-facts-and-scene-state-
    /// design.md §6.3).
    ///
    /// The turn's moment is the `sent_at` of `driving_message`, the user
    /// message the turn answers; `now` stands in when the turn answers none or
    /// the id matches no row. A fact whose turn stamp is not earlier than the
    /// moment reads as absent: that covers a later turn the queue ran first
    /// and the turn's own write. A fact written after the moment is zero
    /// seconds old.
    pub async fn before(
        &self,
        instance_id: Uuid,
        driving_message: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<SceneBefore, sqlx::Error> {
        let row = sqlx::query_as::<
            _,
            (
                Option<String>,
                i64,
                Option<String>,
                Option<String>,
                Option<String>,
                i64,
            ),
        >(
            "WITH m AS ( \
               SELECT COALESCE((SELECT sent_at FROM engine.chat_messages WHERE id = $2), $3) AS t \
             ) \
             SELECT CASE WHEN s.place_turn_at < m.t THEN s.place END, \
                    GREATEST(floor(extract(epoch FROM (m.t - s.place_at)))::bigint, 0), \
                    CASE WHEN s.outfit_turn_at < m.t THEN s.outfit END, \
                    s.outfit_source, s.outfit_wear, \
                    GREATEST(floor(extract(epoch FROM (m.t - s.outfit_at)))::bigint, 0) \
             FROM engine.chat_scene_state s, m WHERE s.instance_id = $1",
        )
        .bind(instance_id)
        .bind(driving_message)
        .bind(now)
        .fetch_optional(self.pool)
        .await?;
        let Some((place, place_age, outfit, source, wear, outfit_age)) = row else {
            return Ok(SceneBefore::default());
        };
        Ok(SceneBefore {
            place: place.map(|place| StoredPlace {
                place,
                seconds_ago: place_age,
            }),
            outfit: outfit.map(|clothing| StoredOutfit {
                clothing,
                source,
                wear,
                seconds_ago: outfit_age,
            }),
        })
    }

    /// Whether she accepted an `ask_strip` or a `strip` on a user's message of
    /// any session of `instance_id` sent after the turn that wrote her stored
    /// outfit and up to the reader's moment, [`before`](Self::before)'s: what
    /// takes a stored coat off (spec 2026-12-28-together-events-as-a-cooldown-
    /// design.md §7). `false` without a stored outfit. One statement.
    pub async fn stripped_since_outfit(
        &self,
        instance_id: Uuid,
        driving_message: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "WITH m AS ( \
               SELECT COALESCE((SELECT sent_at FROM engine.chat_messages WHERE id = $2), $3) AS t \
             ) \
             SELECT EXISTS ( \
               SELECT 1 FROM engine.chat_scene_state st, m, engine.chat_messages msg \
                WHERE st.instance_id = $1 \
                  AND msg.session_id IN (SELECT s.id FROM engine.chat_sessions s \
                                          WHERE s.instance_id = $1) \
                  AND msg.role = 'user' \
                  AND msg.sent_at > st.outfit_turn_at AND msg.sent_at <= m.t \
                  AND msg.metadata -> 'action' ->> 'type' IN ('ask_strip', 'strip') \
                  AND msg.metadata -> 'action' ->> 'response' = 'accept')",
        )
        .bind(instance_id)
        .bind(driving_message)
        .bind(now)
        .fetch_one(self.pool)
        .await
    }

    /// Write the place, but only while `live_session_id` is live, checked and
    /// written in one transaction that holds the session row (see
    /// `session_archive::lock_live_session`). `Ok(false)`: the session is
    /// archived, its owner erased or it is unknown, or a later turn already
    /// holds the place (spec 2026-12-04-turn-facts-and-scene-state-design.md
    /// §6.2).
    pub async fn set_place_if_live(
        &self,
        live_session_id: Uuid,
        instance_id: Uuid,
        place: &str,
        driving_message: Option<Uuid>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, live_session_id).await? {
            return Ok(false);
        }
        let written = upsert_place(&mut *tx, instance_id, place, driving_message).await?;
        tx.commit().await?;
        Ok(written)
    }

    /// [`set_place_if_live`](Self::set_place_if_live) for the outfit, under
    /// the outfit's own turn stamp.
    pub async fn set_outfit_if_live(
        &self,
        live_session_id: Uuid,
        instance_id: Uuid,
        outfit: &OutfitWrite<'_>,
        driving_message: Option<Uuid>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, live_session_id).await? {
            return Ok(false);
        }
        let written = sqlx::query(
            "INSERT INTO engine.chat_scene_state \
               (instance_id, outfit, outfit_source, outfit_wear, outfit_at, outfit_turn_at) \
             VALUES ($1, $2, $3, $4, now(), \
                     COALESCE((SELECT sent_at FROM engine.chat_messages WHERE id = $5), now())) \
             ON CONFLICT (instance_id) DO UPDATE \
             SET outfit = EXCLUDED.outfit, outfit_source = EXCLUDED.outfit_source, \
                 outfit_wear = EXCLUDED.outfit_wear, outfit_at = EXCLUDED.outfit_at, \
                 outfit_turn_at = EXCLUDED.outfit_turn_at \
             WHERE engine.chat_scene_state.outfit_turn_at IS NULL \
                OR engine.chat_scene_state.outfit_turn_at <= EXCLUDED.outfit_turn_at",
        )
        .bind(instance_id)
        .bind(outfit.clothing)
        .bind(outfit.source)
        .bind(outfit.wear)
        .bind(driving_message)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        tx.commit().await?;
        Ok(written)
    }
}

/// The guarded place upsert on any executor, for a caller's own transaction
/// that has already checked the session is live. The write lands when the row
/// holds no place stamp or one not later than this turn's: the stamp is the
/// `sent_at` of `driving_message`, the clock for a writer that answers none.
/// `Ok(false)` = a later turn holds the place.
pub async fn upsert_place<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    instance_id: Uuid,
    place: &str,
    driving_message: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "INSERT INTO engine.chat_scene_state (instance_id, place, place_at, place_turn_at) \
         VALUES ($1, $2, now(), \
                 COALESCE((SELECT sent_at FROM engine.chat_messages WHERE id = $3), now())) \
         ON CONFLICT (instance_id) DO UPDATE \
         SET place = EXCLUDED.place, place_at = EXCLUDED.place_at, \
             place_turn_at = EXCLUDED.place_turn_at \
         WHERE engine.chat_scene_state.place_turn_at IS NULL \
            OR engine.chat_scene_state.place_turn_at <= EXCLUDED.place_turn_at",
    )
    .bind(instance_id)
    .bind(place)
    .bind(driving_message)
    .execute(executor)
    .await?;
    Ok(done.rows_affected() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{seed_persona_instance, seed_session};
    use chrono::TimeZone;

    /// A fixed instant, `s` seconds after `2026-12-01T12:00:00Z`.
    fn t(s: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap() + chrono::Duration::seconds(s)
    }

    /// A persona instance and its live 1:1 session.
    async fn seed(pool: &PgPool) -> (Uuid, Uuid) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(pool, user).await;
        let session = seed_session(pool, user, instance, false).await;
        (instance, session)
    }

    /// A user message of `session` sent at `at`; returns its id.
    async fn message(pool: &PgPool, session: Uuid, at: DateTime<Utc>) -> Uuid {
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
    async fn a_later_turn_reads_what_an_earlier_one_wrote(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        let m1 = message(&pool, session, t(0)).await;
        let m2 = message(&pool, session, t(60)).await;
        assert!(repo
            .set_place_if_live(session, instance, "在公司", Some(m1))
            .await
            .unwrap());
        let b = repo.before(instance, Some(m2), t(999)).await.unwrap();
        assert_eq!(b.place.as_ref().map(|p| p.place.as_str()), Some("在公司"));
        assert_eq!(b.outfit, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_turn_reads_neither_its_own_write_nor_a_later_turns(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        let m1 = message(&pool, session, t(0)).await;
        let m2 = message(&pool, session, t(60)).await;
        // m2's turn writes both facts.
        assert!(repo
            .set_place_if_live(session, instance, "在家", Some(m2))
            .await
            .unwrap());
        assert!(repo
            .set_outfit_if_live(
                session,
                instance,
                &OutfitWrite {
                    clothing: "毛衣",
                    source: Some("steward"),
                    wear: None,
                },
                Some(m2),
            )
            .await
            .unwrap());
        assert_eq!(
            repo.before(instance, Some(m2), t(999)).await.unwrap(),
            SceneBefore::default()
        );
        assert_eq!(
            repo.before(instance, Some(m1), t(999)).await.unwrap(),
            SceneBefore::default()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_earlier_turn_does_not_overwrite_a_later_one(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        let m1 = message(&pool, session, t(0)).await;
        let m2 = message(&pool, session, t(60)).await;
        repo.set_place_if_live(session, instance, "在家", Some(m2))
            .await
            .unwrap();
        assert!(!repo
            .set_place_if_live(session, instance, "在公司", Some(m1))
            .await
            .unwrap());
        // The same turn writes again (the secretary after the director): it lands.
        assert!(repo
            .set_place_if_live(session, instance, "在阳台", Some(m2))
            .await
            .unwrap());
        let m3 = message(&pool, session, t(120)).await;
        assert_eq!(
            repo.before(instance, Some(m3), t(999))
                .await
                .unwrap()
                .place
                .unwrap()
                .place,
            "在阳台"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_earlier_turn_does_not_overwrite_a_later_outfit(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        let m1 = message(&pool, session, t(0)).await;
        let m2 = message(&pool, session, t(60)).await;
        let outfit = |clothing| OutfitWrite {
            clothing,
            source: Some("steward"),
            wear: None,
        };
        assert!(repo
            .set_outfit_if_live(session, instance, &outfit("毛衣"), Some(m2))
            .await
            .unwrap());
        assert!(!repo
            .set_outfit_if_live(session, instance, &outfit("衬衫"), Some(m1))
            .await
            .unwrap());
        // The same turn writes again: it lands.
        assert!(repo
            .set_outfit_if_live(session, instance, &outfit("睡衣"), Some(m2))
            .await
            .unwrap());
        let m3 = message(&pool, session, t(120)).await;
        assert_eq!(
            repo.before(instance, Some(m3), t(999))
                .await
                .unwrap()
                .outfit
                .unwrap()
                .clothing,
            "睡衣"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn each_fact_has_its_own_stamp(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        let m1 = message(&pool, session, t(0)).await;
        let m2 = message(&pool, session, t(60)).await;
        // The outfit is stamped by m2, the place by m1: m2's turn reads the place only.
        repo.set_place_if_live(session, instance, "在公司", Some(m1))
            .await
            .unwrap();
        repo.set_outfit_if_live(
            session,
            instance,
            &OutfitWrite {
                clothing: "毛衣",
                source: Some("steward"),
                wear: None,
            },
            Some(m2),
        )
        .await
        .unwrap();
        let b = repo.before(instance, Some(m2), t(999)).await.unwrap();
        assert!(b.place.is_some() && b.outfit.is_none());
        // And an earlier place still lands under a later outfit.
        assert!(repo
            .set_place_if_live(session, instance, "在地铁上", Some(m1))
            .await
            .unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_fact_written_after_the_readers_moment_is_zero_seconds_old(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        let m1 = message(&pool, session, t(0)).await;
        let m2 = message(&pool, session, t(60)).await;
        // m1's turn writes now(); m2 was sent at t(60), long before the wall clock.
        repo.set_place_if_live(session, instance, "在公司", Some(m1))
            .await
            .unwrap();
        assert_eq!(
            repo.before(instance, Some(m2), t(999))
                .await
                .unwrap()
                .place
                .unwrap()
                .seconds_ago,
            0
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_age_counts_whole_seconds_back_from_the_readers_moment(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        let m1 = message(&pool, session, t(0)).await;
        let m2 = message(&pool, session, t(600)).await;
        repo.set_place_if_live(session, instance, "在公司", Some(m1))
            .await
            .unwrap();
        repo.set_outfit_if_live(
            session,
            instance,
            &OutfitWrite {
                clothing: "毛衣",
                source: Some("plan"),
                wear: Some("favorite"),
            },
            Some(m1),
        )
        .await
        .unwrap();
        // Move the write times to fixed instants, a fraction of a second apart.
        sqlx::query(
            "UPDATE engine.chat_scene_state \
             SET place_at = $2, outfit_at = $3 WHERE instance_id = $1",
        )
        .bind(instance)
        .bind(t(100) + chrono::Duration::milliseconds(500))
        .bind(t(300))
        .execute(&pool)
        .await
        .unwrap();
        let b = repo.before(instance, Some(m2), t(999)).await.unwrap();
        assert_eq!(
            b.place,
            Some(StoredPlace {
                place: "在公司".to_string(),
                seconds_ago: 499,
            })
        );
        assert_eq!(
            b.outfit,
            Some(StoredOutfit {
                clothing: "毛衣".to_string(),
                source: Some("plan".to_string()),
                wear: Some("favorite".to_string()),
                seconds_ago: 300,
            })
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_writer_with_no_message_is_stamped_by_the_clock(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        repo.set_outfit_if_live(
            session,
            instance,
            &OutfitWrite {
                clothing: "",
                source: None,
                wear: Some("favorite"),
            },
            None,
        )
        .await
        .unwrap();
        let later = chrono::Utc::now() + chrono::Duration::seconds(5);
        let b = repo.before(instance, None, later).await.unwrap();
        assert_eq!(
            b.outfit
                .as_ref()
                .map(|o| (o.clothing.as_str(), o.wear.as_deref())),
            Some(("", Some("favorite")))
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn nothing_is_written_once_the_session_is_archived(pool: PgPool) {
        let (instance, session) = seed(&pool).await;
        let repo = SceneStateRepo { pool: &pool };
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(session)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!repo
            .set_place_if_live(session, instance, "在家", None)
            .await
            .unwrap());
        assert_eq!(
            repo.before(instance, None, chrono::Utc::now())
                .await
                .unwrap(),
            SceneBefore::default()
        );
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §7: an accepted
    /// strip counts from after the turn that wrote the outfit to the reader's
    /// moment, both by the message's `sent_at`.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_strip_counts_since_the_turn_that_wrote_the_outfit(pool: PgPool) {
        let repo = SceneStateRepo { pool: &pool };
        for (action, at, want) in [
            (
                serde_json::json!({"type": "strip", "response": "accept"}),
                60,
                true,
            ),
            (
                serde_json::json!({"type": "ask_strip", "response": "accept"}),
                60,
                true,
            ),
            (
                serde_json::json!({"type": "strip", "response": "refuse"}),
                60,
                false,
            ),
            (
                serde_json::json!({"type": "kiss", "response": "accept"}),
                60,
                false,
            ),
            (
                serde_json::json!({"type": "strip", "response": "accept"}),
                -60,
                false,
            ),
            (
                serde_json::json!({"type": "strip", "response": "accept"}),
                180,
                false,
            ),
        ] {
            let (instance, session) = seed(&pool).await;
            let wrote = message(&pool, session, t(0)).await;
            let strip = message(&pool, session, t(at)).await;
            sqlx::query("UPDATE engine.chat_messages SET metadata = $2 WHERE id = $1")
                .bind(strip)
                .bind(serde_json::json!({ "action": action }))
                .execute(&pool)
                .await
                .unwrap();
            let reader = message(&pool, session, t(120)).await;
            assert!(!repo
                .stripped_since_outfit(instance, Some(reader), t(999))
                .await
                .unwrap());
            assert!(repo
                .set_outfit_if_live(
                    session,
                    instance,
                    &OutfitWrite {
                        clothing: "外套",
                        source: Some("engine"),
                        wear: None,
                    },
                    Some(wrote),
                )
                .await
                .unwrap());
            assert_eq!(
                repo.stripped_since_outfit(instance, Some(reader), t(999))
                    .await
                    .unwrap(),
                want,
                "{action} {at}"
            );
            // Without a message `now` is the moment.
            assert_eq!(
                repo.stripped_since_outfit(instance, None, t(120))
                    .await
                    .unwrap(),
                want,
                "{action} {at}"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn chat_scene_state_has_rls_enabled(pool: PgPool) {
        let enabled: bool = sqlx::query_scalar(
            "SELECT relrowsecurity FROM pg_class \
             WHERE oid = 'engine.chat_scene_state'::regclass",
        )
        .fetch_one(&pool)
        .await
        .expect("query relrowsecurity for chat_scene_state");
        assert!(enabled, "RLS must be enabled on engine.chat_scene_state");
    }
}
