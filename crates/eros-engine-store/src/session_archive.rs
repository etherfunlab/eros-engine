// SPDX-License-Identifier: AGPL-3.0-only

//! Soft-deleting a relationship's sessions.
//!
//! A client asking to clear a conversation wants two things that the schema
//! used to fuse into one `DELETE`: the conversation should stop being visible
//! and resumable, and the relationship state should reset so a fresh start is
//! genuinely fresh. Only the second requires destroying rows.
//!
//! See docs/superpowers/specs/2026-08-18-session-soft-delete-design.md.

use sqlx::PgPool;
use uuid::Uuid;

/// A live session: known, not archived, and its owner not erased. A user in
/// `engine.user_erasures` is gone, so nothing more is derived from any of
/// their sessions (see `ErasureRepo::erase_user`).
const LIVE_SESSION: &str = "FROM engine.chat_sessions s \
     WHERE s.id = $1 AND NOT s.archived \
       AND NOT EXISTS (SELECT 1 FROM engine.user_erasures e WHERE e.user_id = s.user_id)";

/// Whether `session_id` is live, holding its row `FOR SHARE` for the rest of
/// `tx` when it is. The `_if_live` writers call this first and write in the
/// same transaction, which leaves no gap for an archive to land in:
/// `archive_relationship`'s first statement updates this row, so it waits for
/// `tx` to commit and its deletes then take the new row with the rest; and a
/// lock requested once the archive has updated the row waits for it and then
/// finds the session archived. An erasure commits its tombstone, then locks
/// the user's session rows before it deletes: a writer holding this lock
/// finishes first, and one that asks later sees the tombstone. (It does not
/// update the row, so a statement that began before the tombstone committed
/// and waited on that lock still reads the session as live; see
/// `ErasureRepo::erase_user`.) An unknown id reads back as not live too.
pub async fn lock_live_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let live: Option<i32> = sqlx::query_scalar(&format!("SELECT 1 {LIVE_SESSION} FOR SHARE OF s"))
        .bind(session_id)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(live.is_some())
}

/// [`lock_live_session`]'s answer without the lock: for an entry check that
/// decides whether work is worth starting, not for guarding a write.
pub async fn is_live(pool: &PgPool, session_id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(&format!("SELECT EXISTS (SELECT 1 {LIVE_SESSION})"))
        .bind(session_id)
        .fetch_one(pool)
        .await
}

pub struct SessionArchiveRepo<'a> {
    pub pool: &'a PgPool,
}

impl<'a> SessionArchiveRepo<'a> {
    /// Archive every session this user holds with this persona instance, and
    /// delete the relationship state that would otherwise carry into the next
    /// conversation. Returns the number of sessions flipped by THIS call, so a
    /// repeat call reports 0 rather than re-reporting the first call's work.
    ///
    /// Every channel is archived, voice included: the unit is the
    /// relationship, not one client's view of it.
    ///
    /// Memories are deleted by `(user_id, instance_id)` rather than by session
    /// id because `MemoryRepo::search` retrieves on exactly that key — deleting
    /// by session would leave a row retrievable that the caller believed gone.
    /// The same predicate is what spares the profile layer: those rows carry
    /// `instance_id IS NULL`, and `instance_id = $2` never matches NULL. They
    /// are cross-persona facts about the user and ending one relationship must
    /// not erase them.
    ///
    /// `companion_affinity_events` goes with its parent through the existing
    /// ON DELETE CASCADE — accepted, not worked around. The audit tables an
    /// operator needs (`companion_decision_events`, `character_insights_events`,
    /// `user_insights_events`, `chat_vision_events`, `chat_images_events`) hold
    /// `session_id` without a foreign key and are untouched; with the
    /// transcript now surviving too, those records still point at something
    /// readable.
    ///
    /// `persona_story_insights.digest` is cleared, not the row: the row's
    /// other columns (`occupation`, `city`, `life_rhythm`, ...) are the
    /// persona's own typed life base, live only in this one row, and deleting
    /// it would take them with it. `digest` is the one column that is instead
    /// conversation-derived and re-injected into every later reply, so it
    /// gets the same treatment as `character_insights` above without taking
    /// the rest of the row's life facts with it.
    ///
    /// The `character_insights` delete, the `user_insights` delete, and the
    /// `persona_story_insights` update are all keyed on `instance_id` alone,
    /// unlike the two `user_id + instance_id` deletes above them. That's safe:
    /// `persona_instances.owner_uid` is never updated anywhere in this
    /// workspace (only ever set once, at INSERT), so the instance identifies
    /// its owner for the entire life of the row and there is no window in
    /// which `instance_id` alone could resolve to the wrong relationship.
    ///
    /// The relationship scanner's products go too: the scan state (cursor,
    /// pending count, claim), the episodes, the arc and the journal, all keyed
    /// on `instance_id` alone, which is safe for the reason above. The state
    /// row is deleted
    /// first: the scanner's claim-guarded writes read it `FOR KEY SHARE`, so a
    /// write in flight finishes before the deletes after it, and one that comes
    /// later finds no row and writes nothing. `relationship_scan_events` stays,
    /// counts and ids only.
    ///
    /// The instance's scene state (`chat_scene_state`: her place and her last
    /// outfit) goes too, keyed on `instance_id` alone for the same reason; a
    /// place or outfit write in flight is deleted with the rest, and a later
    /// one finds the session archived and writes nothing.
    ///
    /// The evidence its sessions gave the user's views is deleted
    /// (`user_view_evidence`: the lines in those sessions) and the views are
    /// left untouched: one left with no evidence reads as `past`. A view's
    /// level changes at once for every reader that computes it (the prompt,
    /// the owner's list), while `updated_at` does not move, so the export
    /// stream reports the new level only when the view is next touched.
    /// The archive takes no lock on a view row or on the user's
    /// `user_metadata` row, so it does not join the lock order of the writers
    /// of views. It can still wait for a writer that is deleting a view, whose
    /// cascade holds that view's evidence; a writer deleting several views can
    /// cross with it, in which case the database aborts one side and the
    /// caller sees an error it can retry. A group session has no instance, so
    /// the evidence on its lines stays.
    ///
    /// A date under way ends now: its `on_a_date` event is cut at the
    /// archive's clock, or at its own start when that is stamped later.
    ///
    /// `persona_instances.status` is deliberately not written: the user still
    /// owns the persona, and ownership is the client's business.
    pub async fn archive_relationship(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
    ) -> Result<u64, sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        let mut archived = sqlx::query(
            "UPDATE engine.chat_sessions SET archived = true \
             WHERE user_id = $1 AND instance_id = $2 AND NOT archived",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        // A date's sub-session can be committed while the statement above
        // waits on its parent's row: `accept` holds that row `FOR SHARE` and
        // inserts the sub-session, and the update, on its older snapshot, never
        // sees the new row. This statement takes a new snapshot and archives
        // the sub-sessions of archived parents the first one missed.
        archived += sqlx::query(
            "UPDATE engine.chat_sessions s SET archived = true \
               FROM engine.activities a \
               JOIN engine.chat_sessions p ON p.id = a.session_id \
              WHERE s.id = a.sub_session_id AND NOT s.archived \
                AND p.user_id = $1 AND p.instance_id = $2 AND p.archived",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        // After the sessions are archived: a views run holds the sessions it
        // cites `FOR SHARE`, so the updates above wait for it, and this later
        // statement's new snapshot takes the evidence it wrote. A run that
        // locks them afterwards reads them archived and cites nothing there.
        sqlx::query(
            "DELETE FROM engine.user_view_evidence e \
              USING engine.chat_messages m, engine.chat_sessions s \
              WHERE m.id = e.message_id AND s.id = m.session_id \
                AND s.user_id = $1 AND s.instance_id = $2",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&mut *tx)
        .await?;

        // A date under way ends with the relationship it was a part of, so a
        // new session of the instance finds her out on none (spec 2026-11-12-
        // activity-sub-session-design.md). One stamped to start after this
        // clock (her reply's `sent_at`) is cut to its start, the least the
        // CHECK allows, so it holds no new session either.
        sqlx::query(
            "UPDATE engine.persona_events \
                SET ends_at = GREATEST(now(), started_at + interval '1 microsecond') \
              WHERE instance_id = $1 AND kind = $2 AND ends_at > now()",
        )
        .bind(instance_id)
        .bind(eros_engine_core::events::EventKind::OnADate.as_str())
        .execute(&mut *tx)
        .await?;

        // The persona leaves every group with the relationship (spec §7.3).
        sqlx::query(
            "DELETE FROM engine.chat_session_members \
             WHERE member_session_id IN ( \
                 SELECT id FROM engine.chat_sessions WHERE user_id = $1 AND instance_id = $2)",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "DELETE FROM engine.companion_memories \
             WHERE user_id = $1 AND instance_id = $2",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "DELETE FROM engine.companion_affinity \
             WHERE user_id = $1 AND instance_id = $2",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM engine.character_insights WHERE instance_id = $1")
            .bind(instance_id)
            .execute(&mut *tx)
            .await?;

        // Where she is and what she last wore are this relationship's record
        // too: a new conversation on the instance starts without them (spec
        // 2026-12-04-turn-facts-and-scene-state-design.md §6.5).
        sqlx::query("DELETE FROM engine.chat_scene_state WHERE instance_id = $1")
            .bind(instance_id)
            .execute(&mut *tx)
            .await?;

        // user_insights is character_insights' counterpart: the same
        // per-relationship, record-only profile but of the real user rather
        // than the persona. Same key, same treatment, deleted alongside it so
        // both sides of the relationship go cold together.
        sqlx::query("DELETE FROM engine.user_insights WHERE instance_id = $1")
            .bind(instance_id)
            .execute(&mut *tx)
            .await?;

        // The relationship scanner's products: cursor, episodes, arc and
        // journal are this relationship's record, so the next conversation
        // starts without them. `relationship_scan_events` stays: counts and ids
        // only, the operator's audit trail.
        for table in [
            "relationship_scan_state",
            "relationship_episodes",
            "relationship_arcs",
            "relationship_journal",
        ] {
            sqlx::query(&format!(
                "DELETE FROM engine.{table} WHERE instance_id = $1"
            ))
            .bind(instance_id)
            .execute(&mut *tx)
            .await?;
        }

        // UPDATE, not DELETE: this row also carries the persona's own typed
        // life base (occupation, city, ...), which lives only here — deleting
        // the row would take those with it. Only `digest` is this
        // relationship's record: it is conversation-derived and injected into
        // every subsequent reply, the same property that justifies deleting
        // character_insights above. Clearing it is enough on its own:
        // fetch_stories_context returns early on a blank digest before it
        // ever reads persona_story_memories, so the episode recall built up
        // during this relationship stops being injected too.
        sqlx::query("UPDATE engine.persona_story_insights SET digest = '' WHERE instance_id = $1")
            .bind(instance_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(archived)
    }
}

#[cfg(test)]
mod tests {
    use super::{is_live, lock_live_session, SessionArchiveRepo};
    use crate::chat::ChatRepo;
    use crate::scene_state::SceneStateRepo;
    use crate::testutil::{seed_chat_message, seed_erasure, seed_persona_instance, seed_session};
    use crate::user_insight::{UserInsightEventInsert, UserInsightEventRepo, UserInsightRepo};
    use crate::user_view::UserViewRepo;
    use chrono::{DateTime, TimeZone, Utc};
    use eros_engine_core::views::{Level, Rule};
    use sqlx::PgPool;
    use uuid::Uuid;

    /// An erased owner's sessions read as not live, whatever their channel: a
    /// group session carries no instance, so the owner is reached through the
    /// session's own `user_id`. Another user's session is untouched.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_erased_owners_sessions_are_not_live(pool: PgPool) {
        let (erased, other) = (Uuid::new_v4(), Uuid::new_v4());
        let instance = seed_persona_instance(&pool, erased).await;
        let text = seed_session(&pool, erased, instance, false).await;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(erased)
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_instance = seed_persona_instance(&pool, other).await;
        let others = seed_session(&pool, other, other_instance, false).await;

        async fn locked(pool: &PgPool, session: Uuid) -> bool {
            let mut tx = pool.begin().await.unwrap();
            lock_live_session(&mut tx, session).await.unwrap()
        }
        for session in [text, group, others] {
            assert!(locked(&pool, session).await, "live before the erasure");
            assert!(is_live(&pool, session).await.unwrap());
        }

        seed_erasure(&pool, erased).await;
        for (session, live, what) in [
            (text, false, "the erased owner's text session"),
            (group, false, "the erased owner's group session"),
            (others, true, "another user's session"),
        ] {
            assert_eq!(locked(&pool, session).await, live, "{what}");
            assert_eq!(is_live(&pool, session).await.unwrap(), live, "{what}");
        }
        assert!(!is_live(&pool, Uuid::new_v4()).await.unwrap(), "unknown id");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn archive_relationship_drops_memberships(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = crate::testutil::seed_persona_instance(&pool, user_id).await;
        let chat = crate::chat::ChatRepo { pool: &pool };
        let member = chat.create_session(user_id, instance_id).await.unwrap().id;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_session_members (group_session_id, member_session_id) VALUES ($1, $2)",
        )
        .bind(group)
        .bind(member)
        .execute(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let left: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_session_members WHERE group_session_id = $1",
        )
        .bind(group)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(left, 0);
    }

    /// Persist one session with one message, an affinity row, one
    /// relationship-layer memory and one profile-layer memory.
    async fn seed_relationship(pool: &PgPool, user_id: Uuid, instance_id: Uuid) -> Uuid {
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', 'hello')",
        )
        .bind(session_id)
        .execute(pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO engine.companion_affinity (session_id, user_id, instance_id) \
             VALUES ($1, $2, $3)",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(instance_id)
        .execute(pool)
        .await
        .unwrap();

        // Relationship layer (instance-scoped) and profile layer (instance_id
        // NULL, cross-persona). Both hang off this session by FK.
        let zeros = format!("[{}]", vec!["0"; 512].join(","));
        sqlx::query(
            "INSERT INTO engine.companion_memories \
                 (session_id, user_id, instance_id, content, embedding) \
             VALUES ($1, $2, $3, 'she likes jazz', $4::vector), \
                    ($1, $2, NULL,  'user is a vet', $4::vector)",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(instance_id)
        .bind(&zeros)
        .execute(pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO engine.character_insights (instance_id, location) \
             VALUES ($1, 'the office')",
        )
        .bind(instance_id)
        .execute(pool)
        .await
        .unwrap();

        session_id
    }

    async fn count(pool: &PgPool, sql: &str, id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// The transcript is evidence: archiving flips a flag and leaves every
    /// chat_messages row where it is.
    #[sqlx::test(migrations = "./migrations")]
    async fn archives_sessions_and_keeps_the_transcript(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = seed_relationship(&pool, user_id, instance_id).await;

        let n = SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();
        assert_eq!(n, 1, "one session flipped");

        let archived: bool =
            sqlx::query_scalar("SELECT archived FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(archived);

        let messages = count(
            &pool,
            "SELECT count(*) FROM engine.chat_messages WHERE session_id = $1",
            session_id,
        )
        .await;
        assert_eq!(messages, 1, "transcript must survive the archive");
    }

    /// Relationship state is deleted so the next conversation starts cold —
    /// but the profile layer is a fact about the user, shared with every other
    /// companion, and must not be collateral.
    #[sqlx::test(migrations = "./migrations")]
    async fn deletes_relationship_state_but_spares_the_profile_layer(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_id).await;

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let affinity = count(
            &pool,
            "SELECT count(*) FROM engine.companion_affinity WHERE instance_id = $1",
            instance_id,
        )
        .await;
        assert_eq!(affinity, 0, "affinity is deleted");

        let relationship_memories = count(
            &pool,
            "SELECT count(*) FROM engine.companion_memories WHERE instance_id = $1",
            instance_id,
        )
        .await;
        assert_eq!(
            relationship_memories, 0,
            "relationship-layer memories are deleted"
        );

        let profile_memories = count(
            &pool,
            "SELECT count(*) FROM engine.companion_memories \
             WHERE user_id = $1 AND instance_id IS NULL",
            user_id,
        )
        .await;
        assert_eq!(profile_memories, 1, "profile-layer memories must survive");

        let insights = count(
            &pool,
            "SELECT count(*) FROM engine.character_insights WHERE instance_id = $1",
            instance_id,
        )
        .await;
        assert_eq!(insights, 0, "character insights are deleted");
    }

    /// Where she is and what she wore belong to the relationship: archiving
    /// deletes the instance's scene state and leaves another instance's.
    #[sqlx::test(migrations = "./migrations")]
    async fn archiving_a_relationship_deletes_its_scene_state(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = seed_relationship(&pool, user_id, instance_id).await;
        let other_instance = seed_persona_instance(&pool, user_id).await;
        let other_session = seed_session(&pool, user_id, other_instance, false).await;
        let state = SceneStateRepo { pool: &pool };
        state
            .set_place_if_live(session_id, instance_id, "在家", None)
            .await
            .unwrap();
        state
            .set_place_if_live(other_session, other_instance, "在公司", None)
            .await
            .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let sql = "SELECT count(*) FROM engine.chat_scene_state WHERE instance_id = $1";
        assert_eq!(count(&pool, sql, instance_id).await, 0);
        assert_eq!(
            count(&pool, sql, other_instance).await,
            1,
            "another instance's state is not collateral"
        );
    }

    /// What the user told her about their situation is the relationship's and
    /// goes with it, untombstoned; a limit is the user's and stays.
    #[sqlx::test(migrations = "./migrations")]
    async fn archiving_a_relationship_deletes_its_situation_rows(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, false).await;
        let zeros = format!("[{}]", vec!["0"; 512].join(","));
        sqlx::query(
            "INSERT INTO engine.companion_memories \
                 (session_id, user_id, instance_id, content, category, metadata, embedding) \
             VALUES ($1, $2, $3, 'on night shifts', 'fact', \
                     '{\"domain\": \"circumstance\"}', $4::vector), \
                    ($1, $2, NULL, 'no pet names', 'preference', \
                     '{\"domain\": \"limit\"}', $4::vector)",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(instance_id)
        .bind(&zeros)
        .execute(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let left: Vec<String> =
            sqlx::query_scalar("SELECT content FROM engine.companion_memories WHERE user_id = $1")
                .bind(user_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(left, vec!["no pet names".to_string()]);
        let tombs: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.row_deletions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(tombs, 0);
    }

    /// `user_insights` is `character_insights`' counterpart — same key, same
    /// per-relationship record-only shape, same treatment: archiving deletes
    /// it too. But `user_insights_events` and `user_insights_snapshot` are
    /// append-only audit trails, exactly like `character_insights_events` /
    /// `character_insights_snapshot`, and must survive; this is the assertion
    /// that catches a future change turning the counterpart delete into
    /// something broader than it should be.
    #[sqlx::test(migrations = "./migrations")]
    async fn deletes_user_insights_but_keeps_its_audit_trail(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_id).await;

        UserInsightRepo { pool: &pool }
            .apply_extraction(
                instance_id,
                &serde_json::json!({ "occupation": "vet tech" }),
            )
            .await
            .unwrap();

        UserInsightEventRepo { pool: &pool }
            .record(UserInsightEventInsert {
                run_id: Uuid::new_v4(),
                instance_id,
                session_id: None,
                message_id: None,
                stage: "extraction",
                status: "ok",
                payload: Some(serde_json::json!({ "facts": [] })),
                generation_id: None,
            })
            .await
            .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let insights = count(
            &pool,
            "SELECT count(*) FROM engine.user_insights WHERE instance_id = $1",
            instance_id,
        )
        .await;
        assert_eq!(insights, 0, "user insights are deleted");

        let events = count(
            &pool,
            "SELECT count(*) FROM engine.user_insights_events WHERE instance_id = $1",
            instance_id,
        )
        .await;
        assert_eq!(events, 1, "the user insights audit trail must survive");

        let snapshots = count(
            &pool,
            "SELECT count(*) FROM engine.user_insights_snapshot WHERE instance_id = $1",
            instance_id,
        )
        .await;
        assert_eq!(
            snapshots, 1,
            "the user insights snapshot history must survive"
        );
    }

    /// One row in each Memory 2.0 table for `instance_id`.
    async fn seed_relationship_memory(pool: &PgPool, instance_id: Uuid) {
        for sql in [
            "INSERT INTO engine.relationship_scan_state \
                 (instance_id, scanned_through_at, live_from_at) \
             VALUES ($1, '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z')",
            "INSERT INTO engine.relationship_episodes (instance_id, summary, started_at, ended_at) \
             VALUES ($1, 'a stretch', '2026-10-01T00:00:00Z', '2026-10-02T00:00:00Z')",
            "INSERT INTO engine.relationship_arcs (instance_id, opening, arc, folded_through) \
             VALUES ($1, 'they met', 'they grew close', '2026-10-02T00:00:00Z')",
            "INSERT INTO engine.relationship_journal \
                 (instance_id, occurred_on, kind, realm, summary, source, recurrence) \
             VALUES ($1, '2026-10-01', 'first_date', 'real', 'a dinner', 'llm', 'none')",
            "INSERT INTO engine.relationship_scan_events (instance_id, kind, status) \
             VALUES ($1, 'scan', 'ok')",
        ] {
            sqlx::query(sql)
                .bind(instance_id)
                .execute(pool)
                .await
                .unwrap();
        }
    }

    /// The scanner's products are this relationship's record and go with it;
    /// its scan events are counts and ids only, an operator's audit trail, and
    /// stay. Another instance's products are not collateral.
    #[sqlx::test(migrations = "./migrations")]
    async fn archive_removes_relationship_memory_products_and_keeps_scan_events(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let other_instance = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_id).await;
        seed_relationship_memory(&pool, instance_id).await;
        seed_relationship_memory(&pool, other_instance).await;

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        for table in [
            "relationship_scan_state",
            "relationship_episodes",
            "relationship_arcs",
            "relationship_journal",
        ] {
            assert_eq!(
                count(
                    &pool,
                    &format!("SELECT count(*) FROM engine.{table} WHERE instance_id = $1"),
                    instance_id,
                )
                .await,
                0,
                "{table} is deleted"
            );
            assert_eq!(
                count(
                    &pool,
                    &format!("SELECT count(*) FROM engine.{table} WHERE instance_id = $1"),
                    other_instance,
                )
                .await,
                1,
                "{table} of the other instance survives"
            );
        }
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.relationship_scan_events WHERE instance_id = $1",
                instance_id,
            )
            .await,
            1,
            "the scan events audit trail must survive"
        );
    }

    /// A date under way ends with the relationship: a new session of the
    /// instance finds her out on no date, and a new invitation is not held
    /// back by it. Any other event runs on.
    #[sqlx::test(migrations = "./migrations")]
    async fn archive_ends_a_date_under_way(pool: PgPool) {
        use crate::activity::ActivityRepo;
        use crate::events::EventRepo;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session = ChatRepo { pool: &pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;
        for (key, kind) in [("date", "on_a_date"), ("trip", "traveling_together")] {
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, now() - interval '10 minutes', \
                         now() + interval '50 minutes')",
            )
            .bind(instance_id)
            .bind(session)
            .bind(key)
            .bind(kind)
            .execute(&pool)
            .await
            .unwrap();
        }
        let now = chrono::Utc::now();
        let activities = ActivityRepo { pool: &pool };
        assert!(activities.date_on(instance_id, None, now).await.unwrap());

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let later = chrono::Utc::now();
        let current = EventRepo { pool: &pool }
            .current(instance_id, None, later, None)
            .await
            .unwrap();
        assert!(current.foreground.is_none(), "{:?}", current.foreground);
        assert!(current.background.is_some(), "the trip runs on");
        assert!(!activities.date_on(instance_id, None, later).await.unwrap());
    }

    /// A date whose start is stamped after the archive's clock (it is her
    /// reply's `sent_at`, which can be later than the caller's `now`) still
    /// ends with the relationship: cut to its start, the least the CHECK allows.
    #[sqlx::test(migrations = "./migrations")]
    async fn archive_ends_a_date_that_starts_after_its_clock(pool: PgPool) {
        use crate::activity::ActivityRepo;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session = ChatRepo { pool: &pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;
        let started_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'date', 'on_a_date', \
                     date_trunc('milliseconds', now()) + interval '30 seconds', \
                     now() + interval '1 hour') \
             RETURNING started_at",
        )
        .bind(instance_id)
        .bind(session)
        .fetch_one(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let ends_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
            "SELECT ends_at FROM engine.persona_events \
              WHERE instance_id = $1 AND event_key = 'date'",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            ends_at <= started_at + chrono::Duration::microseconds(1),
            "cut to its start, not left to run: {ends_at} vs {started_at}"
        );
        assert!(
            !ActivityRepo { pool: &pool }
                .date_on(instance_id, None, started_at + chrono::Duration::seconds(2))
                .await
                .unwrap(),
            "no date holds the instance once it would have begun"
        );
    }

    /// The race `accept` leaves open: it holds the parent row `FOR SHARE` and
    /// has inserted the sub-session when the archive starts, so the archive's
    /// first statement queues on the parent and, on its older snapshot, never
    /// sees the sub-session that commits meanwhile. The second statement does.
    #[sqlx::test(migrations = "./migrations")]
    async fn archive_takes_a_sub_session_committed_while_it_waited(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let parent = ChatRepo { pool: &pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;

        let mut tx = pool.begin().await.unwrap();
        assert!(lock_live_session(&mut tx, parent).await.unwrap());
        let sub: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'activity') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.activities \
               (session_id, sub_session_id, duration, place, content) \
             VALUES ($1, $2, 'short', '海边', '散步')",
        )
        .bind(parent)
        .bind(sub)
        .execute(&mut *tx)
        .await
        .unwrap();

        let archive_pool = pool.clone();
        let archive = tokio::spawn(async move {
            SessionArchiveRepo {
                pool: &archive_pool,
            }
            .archive_relationship(user_id, instance_id)
            .await
        });
        let mut waiting = false;
        for _ in 0..100 {
            waiting = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock' \
                   AND query LIKE 'UPDATE engine.chat_sessions SET archived%')",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if waiting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(waiting, "the archive must queue on the locked parent row");
        tx.commit().await.unwrap();

        assert_eq!(
            archive.await.unwrap().unwrap(),
            2,
            "the parent and the sub-session are both counted"
        );
        let archived: Vec<bool> = sqlx::query_scalar(
            "SELECT archived FROM engine.chat_sessions WHERE id = ANY($1) ORDER BY id",
        )
        .bind(vec![parent, sub])
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(archived, vec![true, true], "the sub-session goes with it");
    }

    /// Every channel goes, and a second call is a no-op that still succeeds.
    #[sqlx::test(migrations = "./migrations")]
    async fn archives_every_channel_and_is_idempotent(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'voice')",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();

        let repo = SessionArchiveRepo { pool: &pool };
        assert_eq!(
            repo.archive_relationship(user_id, instance_id)
                .await
                .unwrap(),
            2,
            "text and voice sessions both archived"
        );
        assert_eq!(
            repo.archive_relationship(user_id, instance_id)
                .await
                .unwrap(),
            0,
            "second call finds nothing left to flip"
        );
    }

    /// Another user's relationship with the same instance is untouched — the
    /// predicate is (user_id, instance_id), not instance_id alone.
    #[sqlx::test(migrations = "./migrations")]
    async fn leaves_another_users_sessions_alone(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let other = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_id).await;
        let other_session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(other)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let archived: bool =
            sqlx::query_scalar("SELECT archived FROM engine.chat_sessions WHERE id = $1")
                .bind(other_session)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!archived, "another user's session must stay visible");
    }

    /// The other half of the predicate: `(user_id, instance_id)`, not
    /// `user_id` alone. Without `AND instance_id = $2` on the
    /// `companion_memories` delete, archiving one relationship would erase
    /// every relationship-layer memory the user holds with every companion —
    /// and `leaves_another_users_sessions_alone` above would not catch it,
    /// since that test only varies `user_id`.
    #[sqlx::test(migrations = "./migrations")]
    async fn leaves_the_same_users_other_instance_alone(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_a = seed_persona_instance(&pool, user_id).await;
        let instance_b = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_a).await;
        let session_b = seed_relationship(&pool, user_id, instance_b).await;

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_a)
            .await
            .unwrap();

        let archived: bool =
            sqlx::query_scalar("SELECT archived FROM engine.chat_sessions WHERE id = $1")
                .bind(session_b)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            !archived,
            "the other instance's session must stay unarchived"
        );

        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.companion_memories WHERE instance_id = $1",
                instance_b,
            )
            .await,
            1,
            "the other instance's relationship-layer memory must survive"
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.companion_affinity WHERE instance_id = $1",
                instance_b,
            )
            .await,
            1,
            "the other instance's affinity row must survive"
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.character_insights WHERE instance_id = $1",
                instance_b,
            )
            .await,
            1,
            "the other instance's character insight row must survive"
        );
    }

    /// The API-facing choke point. Every entry-point guard resolves a session
    /// through get_session, so this one predicate is what turns history,
    /// affinity, chat stream and voice turn into 404 for an archived session.
    #[sqlx::test(migrations = "./migrations")]
    async fn get_session_hides_archived_sessions(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = seed_relationship(&pool, user_id, instance_id).await;
        let chat = ChatRepo { pool: &pool };

        assert!(chat.get_session(session_id).await.unwrap().is_some());

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        assert!(
            chat.get_session(session_id).await.unwrap().is_none(),
            "archived session must not resolve"
        );

        // Revival is an operator UPDATE, and it is the whole restore story.
        sqlx::query("UPDATE engine.chat_sessions SET archived = false WHERE id = $1")
            .bind(session_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            chat.get_session(session_id).await.unwrap().is_some(),
            "un-archiving must bring the session back"
        );
    }

    /// The critical one: without this predicate the next chat/start reanimates
    /// the archived session and the user gets their deleted conversation back
    /// with a blank relationship.
    #[sqlx::test(migrations = "./migrations")]
    async fn resume_never_returns_an_archived_session(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_id).await;
        let chat = ChatRepo { pool: &pool };

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        assert!(
            chat.resume_latest_session(user_id, instance_id, "text")
                .await
                .unwrap()
                .is_none(),
            "resume must fall through to creating a new session"
        );
        // `ChatSession` carries no `archived` field and none should be added —
        // nothing in Rust reads it — so assert against the column directly.
        let resumed = chat.create_or_resume(user_id, instance_id).await.unwrap();
        let is_archived: bool =
            sqlx::query_scalar("SELECT archived FROM engine.chat_sessions WHERE id = $1")
                .bind(resumed.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            !is_archived,
            "create_or_resume must produce a fresh, unarchived session"
        );
    }

    /// The story digest is instance-keyed and injected into every subsequent
    /// reply, so it survives the archive the same way `character_insights`
    /// used to — clearing it is the fifth statement. `persona_story_events`
    /// and `persona_story_memories` are the persona's own life, not this
    /// relationship's record, so they must survive; that pair is the
    /// assertion that catches someone later "tidying" the UPDATE into a
    /// DELETE.
    #[sqlx::test(migrations = "./migrations")]
    async fn clears_the_story_digest_but_keeps_the_persona_life(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_id).await;

        sqlx::query(
            "INSERT INTO engine.persona_story_insights \
                 (instance_id, owner_uid, occupation, digest) \
             VALUES ($1, $2, 'barista', 'opened a coffee shop this week')",
        )
        .bind(instance_id)
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();

        let event_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_story_events \
                 (owner_uid, instance_id, category, content, story_date) \
             VALUES ($1, $2, 'life', 'the espresso machine broke on opening day', CURRENT_DATE) \
             RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let zeros = format!("[{}]", vec!["0"; 512].join(","));
        sqlx::query(
            "INSERT INTO engine.persona_story_memories \
                 (owner_uid, instance_id, event_id, content, embedding, story_date) \
             VALUES ($1, $2, $3, 'the espresso machine broke on opening day', $4::vector, CURRENT_DATE)",
        )
        .bind(user_id)
        .bind(instance_id)
        .bind(event_id)
        .bind(&zeros)
        .execute(&pool)
        .await
        .unwrap();

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        let (digest, occupation): (String, Option<String>) = sqlx::query_as(
            "SELECT digest, occupation FROM engine.persona_story_insights \
             WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(digest, "", "story digest must be cleared");
        assert_eq!(
            occupation.as_deref(),
            Some("barista"),
            "retained scalar insight columns must survive"
        );

        let events = count(
            &pool,
            "SELECT count(*) FROM engine.persona_story_events WHERE instance_id = $1",
            instance_id,
        )
        .await;
        assert_eq!(events, 1, "the persona's life-progression log must survive");

        let memories = count(
            &pool,
            "SELECT count(*) FROM engine.persona_story_memories WHERE instance_id = $1",
            instance_id,
        )
        .await;
        assert_eq!(memories, 1, "the story recall mirror must survive");
    }

    /// The race the `_if_live` writers close. A write holding the session row
    /// `FOR SHARE` makes the archive wait at its first statement; once the
    /// write commits, the archive's deletes run on a snapshot that sees the
    /// new row and take it with the rest. The opposite order is the other
    /// half: a lock taken after the archive commits finds the session
    /// archived, so the write never happens.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_live_session_lock_holds_the_archive_until_the_write_commits(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = ChatRepo { pool: &pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;

        let mut tx = pool.begin().await.unwrap();
        assert!(lock_live_session(&mut tx, session_id).await.unwrap());

        let archive_pool = pool.clone();
        let archive = tokio::spawn(async move {
            SessionArchiveRepo {
                pool: &archive_pool,
            }
            .archive_relationship(user_id, instance_id)
            .await
        });
        // Wait until Postgres shows a backend queued for a lock on this session
        // row, so the assertion below is about the lock and not about timing.
        let mut waiting = false;
        for _ in 0..100 {
            waiting = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock' \
                   AND query LIKE 'UPDATE engine.chat_sessions SET archived%')",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if waiting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(waiting, "the archive must queue on the locked session row");
        assert!(
            !archive.is_finished(),
            "the archive must wait on the locked session row"
        );

        let zeros = format!("[{}]", vec!["0"; 512].join(","));
        sqlx::query(
            "INSERT INTO engine.companion_memories \
                 (session_id, user_id, instance_id, content, embedding) \
             VALUES ($1, $2, $3, 'she likes jazz', $4::vector)",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(instance_id)
        .bind(&zeros)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();

        assert_eq!(archive.await.unwrap().unwrap(), 1, "one session flipped");
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.companion_memories WHERE instance_id = $1",
                instance_id,
            )
            .await,
            0,
            "the archive must delete the row written under the lock"
        );

        let mut tx = pool.begin().await.unwrap();
        assert!(
            !lock_live_session(&mut tx, session_id).await.unwrap(),
            "an archived session must read back as not live"
        );
    }

    /// The session list is a read surface like any other.
    #[sqlx::test(migrations = "./migrations")]
    async fn list_sessions_hides_archived_sessions(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        seed_relationship(&pool, user_id, instance_id).await;
        let chat = ChatRepo { pool: &pool };

        assert_eq!(chat.list_sessions(user_id).await.unwrap().len(), 1);

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user_id, instance_id)
            .await
            .unwrap();

        assert!(
            chat.list_sessions(user_id).await.unwrap().is_empty(),
            "archived sessions must not appear in the list"
        );
    }

    /// A line of `session` and a new view of `user` resting on it.
    async fn view_on(pool: &PgPool, user: Uuid, statement: &str, sessions: &[Uuid]) -> Uuid {
        let view: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.user_views (user_id, category, statement) \
             VALUES ($1, 'love', $2) RETURNING id",
        )
        .bind(user)
        .bind(statement)
        .fetch_one(pool)
        .await
        .unwrap();
        for session in sessions {
            sqlx::query(
                "INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
                 VALUES ($1, $2, 'support', 'weak')",
            )
            .bind(view)
            .bind(seed_chat_message(pool, *session).await)
            .execute(pool)
            .await
            .unwrap();
        }
        view
    }

    /// The sessions the lines under one view belong to, sorted.
    async fn evidence_sessions(pool: &PgPool, view: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT m.session_id FROM engine.user_view_evidence e \
               JOIN engine.chat_messages m ON m.id = e.message_id \
              WHERE e.view_id = $1 ORDER BY m.session_id",
        )
        .bind(view)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    fn fixed_time() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
    }

    async fn reset_updated_at(pool: &PgPool) {
        sqlx::query("UPDATE engine.user_views SET updated_at = $1")
            .bind(fixed_time())
            .execute(pool)
            .await
            .unwrap();
    }

    async fn updated_at(pool: &PgPool, view: Uuid) -> DateTime<Utc> {
        sqlx::query_scalar("SELECT updated_at FROM engine.user_views WHERE id = $1")
            .bind(view)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    const RULE: Rule = Rule {
        scenes_per_persona: 2,
        mid_from: 2,
        high_from: 4,
        high_strong_share: 0.5,
        stated_floor: Level::Mid,
    };

    #[sqlx::test(migrations = "./migrations")]
    async fn archiving_a_relationship_deletes_the_evidence_from_its_sessions(pool: PgPool) {
        let (user, other) = (Uuid::new_v4(), Uuid::new_v4());
        let a = seed_persona_instance(&pool, user).await;
        let b = seed_persona_instance(&pool, user).await;
        let a_text = seed_session(&pool, user, a, false).await;
        let a_voice: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'voice') RETURNING id",
        )
        .bind(user)
        .bind(a)
        .fetch_one(&pool)
        .await
        .unwrap();
        let b_text = seed_session(&pool, user, b, false).await;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        let others_instance = seed_persona_instance(&pool, other).await;
        let others_session = seed_session(&pool, other, others_instance, false).await;

        let v1 = view_on(&pool, user, "v1", &[a_text, a_voice, b_text, group]).await;
        let v2 = view_on(&pool, user, "v2", &[a_text]).await;
        let v3 = view_on(&pool, user, "v3", &[b_text]).await;
        let theirs = view_on(&pool, other, "theirs", &[others_session]).await;
        reset_updated_at(&pool).await;

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user, a)
            .await
            .unwrap();

        let mut left = vec![b_text, group];
        left.sort();
        assert_eq!(evidence_sessions(&pool, v1).await, left);
        assert_eq!(evidence_sessions(&pool, v2).await, Vec::<Uuid>::new());
        assert_eq!(evidence_sessions(&pool, v3).await, vec![b_text]);
        assert_eq!(evidence_sessions(&pool, theirs).await, vec![others_session]);

        for view in [v1, v2, v3, theirs] {
            assert_eq!(updated_at(&pool, view).await, fixed_time());
        }

        let tombstones: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.row_deletions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(tombstones, 0, "no view is deleted");
        for session in [a_text, a_voice] {
            let lines = count(
                &pool,
                "SELECT count(*) FROM engine.chat_messages WHERE session_id = $1",
                session,
            )
            .await;
            assert!(lines > 0, "the cited lines stay");
        }

        let read = UserViewRepo { pool: &pool }
            .read(user, Some(&RULE))
            .await
            .unwrap();
        let confidence = read
            .iter()
            .find(|v| v.id == v2)
            .expect("v2 is still there")
            .confidence
            .expect("read under a rule");
        assert_eq!((confidence.level, confidence.net), (Level::Past, 0));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn archiving_twice_touches_no_view_the_second_time(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = seed_session(&pool, user, instance, false).await;
        let view = view_on(&pool, user, "v", &[session]).await;
        let repo = SessionArchiveRepo { pool: &pool };
        repo.archive_relationship(user, instance).await.unwrap();
        reset_updated_at(&pool).await;

        repo.archive_relationship(user, instance).await.unwrap();

        assert_eq!(updated_at(&pool, view).await, fixed_time());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_archive_leaves_updated_at_alone_and_the_level_drops(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = seed_persona_instance(&pool, user).await;
        let b = seed_persona_instance(&pool, user).await;
        let a_text = seed_session(&pool, user, a, false).await;
        let b_text = seed_session(&pool, user, b, false).await;
        let view = view_on(&pool, user, "v", &[a_text, b_text]).await;
        reset_updated_at(&pool).await;
        let level = || async {
            let read = UserViewRepo { pool: &pool }
                .read(user, Some(&RULE))
                .await
                .unwrap();
            read[0].confidence.expect("read under a rule").level
        };
        assert_eq!(level().await, Level::Mid);

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user, a)
            .await
            .unwrap();

        assert_eq!(level().await, Level::Low);
        assert_eq!(updated_at(&pool, view).await, fixed_time());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_date_sub_sessions_evidence_goes_with_its_relationship(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let parent = seed_session(&pool, user, instance, false).await;
        let sub: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'activity') RETURNING id",
        )
        .bind(user)
        .bind(instance)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.activities \
               (session_id, sub_session_id, duration, place, content) \
             VALUES ($1, $2, 'short', '海边', '散步')",
        )
        .bind(parent)
        .bind(sub)
        .execute(&pool)
        .await
        .unwrap();
        let view = view_on(&pool, user, "v", &[sub]).await;

        SessionArchiveRepo { pool: &pool }
            .archive_relationship(user, instance)
            .await
            .unwrap();

        assert_eq!(evidence_sessions(&pool, view).await, Vec::<Uuid>::new());
    }

    /// Return once `task` has ended or `waiters` backends of this test's
    /// database wait on a lock. Panics after ten seconds.
    async fn ended_or_waiting<T>(pool: &PgPool, task: &tokio::task::JoinHandle<T>, waiters: i64) {
        for _ in 0..1000 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(pool)
            .await
            .unwrap();
            if task.is_finished() || waiting >= waiters {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the task neither ended nor waited");
    }

    async fn story_row(pool: &PgPool, user: Uuid, instance: Uuid) {
        sqlx::query(
            "INSERT INTO engine.persona_story_insights \
                 (instance_id, owner_uid, occupation, digest) \
             VALUES ($1, $2, 'barista', 'd')",
        )
        .bind(instance)
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    }

    fn spawn_archive(
        pool: &PgPool,
        user: Uuid,
        instance: Uuid,
    ) -> tokio::task::JoinHandle<Result<u64, sqlx::Error>> {
        let pool = pool.clone();
        tokio::spawn(async move {
            SessionArchiveRepo { pool: &pool }
                .archive_relationship(user, instance)
                .await
        })
    }

    /// The archive is stopped at its last statement, after its evidence delete,
    /// while the owner deletes a view it took evidence from. Another view it
    /// took evidence from is held by a third transaction.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_archive_and_the_owner_deleting_a_view_both_finish(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = seed_session(&pool, user, instance, false).await;
        let held = view_on(&pool, user, "held", &[session]).await;
        let deleted = view_on(&pool, user, "deleted", &[session]).await;
        story_row(&pool, user, instance).await;

        let mut view_holder = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM engine.user_views WHERE id = $1 FOR UPDATE")
            .bind(held)
            .execute(&mut *view_holder)
            .await
            .unwrap();
        let mut story_holder = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM engine.persona_story_insights FOR UPDATE")
            .execute(&mut *story_holder)
            .await
            .unwrap();
        let archive = spawn_archive(&pool, user, instance);
        ended_or_waiting(&pool, &archive, 1).await;
        let delete_pool = pool.clone();
        let delete = tokio::spawn(async move {
            UserViewRepo { pool: &delete_pool }
                .delete_owned(user, deleted)
                .await
        });
        ended_or_waiting(&pool, &delete, 2).await;
        view_holder.rollback().await.unwrap();
        story_holder.rollback().await.unwrap();

        assert_eq!(archive.await.unwrap().unwrap(), 1);
        assert!(delete.await.unwrap().unwrap());
    }

    /// The archive of an already archived relationship, run while an erasure is
    /// between its `user_metadata` delete and its delete of the story row.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_repeat_archive_and_an_erase_both_finish(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        seed_session(&pool, user, instance, true).await;
        story_row(&pool, user, instance).await;
        sqlx::query("INSERT INTO engine.user_metadata (user_id) VALUES ($1)")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();

        let mut blocker = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE engine.human_facts IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *blocker)
            .await
            .unwrap();
        let erase_pool = pool.clone();
        let erase = tokio::spawn(async move {
            crate::erasure::ErasureRepo { pool: &erase_pool }
                .erase_user(user)
                .await
        });
        crate::testutil::wait_for_lock_wait(&pool).await;
        let archive = spawn_archive(&pool, user, instance);
        ended_or_waiting(&pool, &archive, 2).await;
        blocker.rollback().await.unwrap();

        erase.await.unwrap().unwrap();
        assert_eq!(archive.await.unwrap().unwrap(), 0);
    }

    /// A views run cites a line of another relationship on two views the
    /// archived one also speaks for, the larger id first, and is stopped
    /// between the two.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_archive_and_a_run_citing_other_relationships_both_finish(pool: PgPool) {
        use eros_engine_core::views::{Stance, Strength, ViewRef, Write};

        let user = Uuid::new_v4();
        let gone = seed_persona_instance(&pool, user).await;
        let gone_session = seed_session(&pool, user, gone, false).await;
        let kept = seed_persona_instance(&pool, user).await;
        let kept_session = seed_session(&pool, user, kept, false).await;
        let mut views = [
            view_on(&pool, user, "a", &[gone_session]).await,
            view_on(&pool, user, "b", &[gone_session]).await,
        ];
        views.sort();
        let [small, large] = views;
        let other = view_on(&pool, user, "other", &[]).await;
        let line = seed_chat_message(&pool, kept_session).await;
        let token = UserViewRepo { pool: &pool }
            .claim(user, std::time::Duration::from_secs(600))
            .await
            .unwrap()
            .unwrap();

        let mut blocker = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM engine.user_views WHERE id = $1 FOR UPDATE")
            .bind(other)
            .execute(&mut *blocker)
            .await
            .unwrap();
        let run_pool = pool.clone();
        let run = tokio::spawn(async move {
            let cite = |view| Write::Cite {
                view: ViewRef::Stored(view),
                message: line,
                stance: Stance::Support,
                strength: Strength::Weak,
            };
            UserViewRepo { pool: &run_pool }
                .apply(
                    user,
                    token,
                    &[cite(large), Write::Evict { view: other }, cite(small)],
                    fixed_time(),
                )
                .await
        });
        crate::testutil::wait_for_lock_wait(&pool).await;
        let archive = spawn_archive(&pool, user, gone);
        ended_or_waiting(&pool, &archive, 2).await;
        blocker.rollback().await.unwrap();

        assert!(run.await.unwrap().unwrap());
        assert_eq!(archive.await.unwrap().unwrap(), 1);
        for view in views {
            assert_eq!(evidence_sessions(&pool, view).await, vec![kept_session]);
        }
    }
}
