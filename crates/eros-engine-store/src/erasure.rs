// SPDX-License-Identifier: AGPL-3.0-only
//! User-level erasure: `erase_user` removes what the engine derived about one
//! user and records a tombstone (`engine.user_erasures`, one row per erased
//! user), which is the deletion stream downstream mirrors read.
//!
//! Derived tables are emptied; audit and relationship-state rows are kept with
//! their content blanked, and a chat session loses the voice bootstrap frozen
//! on it, which holds copies of derived text.
//!
//! The tombstone also means the user is gone: every write that derives
//! something about a user checks it and writes nothing for an erased one
//! (`session_archive::lock_live_session`, `ScanStateRepo::bump`,
//! `user_metadata::move_fame_in_tx`, the views reader's claim and history skip
//! (`user_view`), `event_script::ScriptRepo::insert`, the voice bootstrap write (`ChatRepo::set_voice_bootstrap`)
//! and the backfill's row selection). Chat history the caller keeps is
//! therefore never derived from again.
//! Readmitting a user is an operator deleting the tombstone row.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ErasureRow {
    pub user_id: Uuid,
    pub erased_at: DateTime<Utc>,
}

pub struct ErasureRepo<'a> {
    pub pool: &'a PgPool,
}

/// What one `erase_user` call did, by bare table name. Every table the erasure
/// covers is present, with 0 when it had nothing to do.
#[derive(Debug, Clone)]
pub struct EraseReport {
    pub erased_at: DateTime<Utc>,
    /// Rows removed.
    pub deleted: BTreeMap<&'static str, i64>,
    /// Rows kept but emptied of content.
    pub blanked: BTreeMap<&'static str, i64>,
}

const BY_USER: &str = "user_id = $1";
const BY_OWNER: &str = "owner_uid = $1";
/// These rows are keyed on the instance alone, so they are reachable only
/// while the instance row exists; the engine archives instances rather than
/// deleting them, and a caller that deletes one first orphans its rows.
const BY_INSTANCE: &str = "instance_id IN (SELECT id FROM engine.persona_instances \
                           WHERE owner_uid = $1)";

/// Both sides of a pair belong to one owner, so one side finds it.
const BY_PAIR: &str = "a_instance_id IN (SELECT id FROM engine.persona_instances \
                       WHERE owner_uid = $1)";

/// A video-prompt job hangs off the picture's message and carries no id of
/// its own that leads to the user.
const BY_MESSAGE: &str = "message_id IN (SELECT m.id FROM engine.chat_messages m \
                          JOIN engine.chat_sessions s ON s.id = m.session_id \
                          WHERE s.user_id = $1)";

/// A script and its beats name only their event.
const BY_EVENT: &str = "event_id IN (SELECT e.id FROM engine.persona_events e \
                        JOIN engine.persona_instances i ON i.id = e.instance_id \
                        WHERE i.owner_uid = $1)";

/// Derived rows: conversation-derived content that has no life apart from the
/// user. Children precede their parents so a cascade never removes rows the
/// report should have counted.
const DERIVED: &[(&str, &str)] = &[
    // Fame and every other per-user fact (spec 2026-12-19-fame-design.md §3).
    ("user_metadata", BY_USER),
    // After `user_metadata`: that delete waits for a views run in flight, and
    // this then removes what it wrote. Evidence goes with its view.
    ("user_views", BY_USER),
    ("companion_memories", BY_USER),
    ("world_memories", BY_OWNER),
    ("world_states", BY_OWNER),
    ("world_enrollments", BY_OWNER),
    // Comments go with their post.
    ("world_posts", BY_OWNER),
    ("persona_story_insights", BY_OWNER),
    // Memories cascade from their event.
    ("persona_story_memories", BY_OWNER),
    ("persona_story_events", BY_OWNER),
    // Text written from the conversation; the event rows are kept (spec
    // 2026-12-29-event-scriptwriter-design.md §7). Beats cascade from their
    // script.
    ("persona_event_beats", BY_EVENT),
    ("persona_event_scripts", BY_EVENT),
    // After `world_states`: that delete waits for a director round in flight,
    // and these then remove what it wrote.
    ("persona_philia_events", BY_PAIR),
    ("persona_philias", BY_PAIR),
    ("persona_friths", BY_PAIR),
    // Where she is and what she last wore.
    ("chat_scene_state", BY_INSTANCE),
    // The relationship scanner's products. The state row goes first among
    // them: every claim-guarded scanner write (episode, journal, arc) reads it
    // `FOR KEY SHARE`, so this delete waits for a write in flight and the
    // deletes below remove what it wrote, while a write that reaches the row
    // after the delete waits for this transaction and then writes nothing.
    // `relationship_scan_events` holds counts and ids only and is left alone.
    ("relationship_scan_state", BY_INSTANCE),
    ("relationship_episodes", BY_INSTANCE),
    ("relationship_arcs", BY_INSTANCE),
    ("relationship_journal", BY_INSTANCE),
];

/// An audit, state or session row that survives an erasure with its content
/// cleared.
struct Blank {
    table: &'static str,
    /// The `SET` list that clears the content columns.
    clear: &'static str,
    scope: &'static str,
    /// True while the row still carries content. Restricting the update to such
    /// rows is what makes a repeat call report 0.
    carries_content: &'static str,
}

/// Audit rows keep their ids and timestamps, which cost reconciliation and
/// tracing refer to, and lose every column that can hold text the user
/// wrote or the model derived from it. `companion_affinity` is a state table:
/// its numbers are the relationship, not the person, and only the generated
/// summary is text. `chat_sessions` is the caller's: it loses only the voice
/// bootstrap, the engine's text copy of views, memories and the arc.
const BLANKS: &[Blank] = &[
    Blank {
        table: "companion_decision_events",
        clear: "payload = NULL",
        scope: BY_USER,
        carries_content: "payload IS NOT NULL",
    },
    Blank {
        table: "chat_images_events",
        clear: "inputs = '{}'::jsonb, subject = NULL, caption = NULL, composed_prompt = NULL, \
                last_failure = NULL",
        scope: BY_USER,
        carries_content: "inputs <> '{}'::jsonb OR subject IS NOT NULL OR caption IS NOT NULL \
                          OR composed_prompt IS NOT NULL OR last_failure IS NOT NULL",
    },
    Blank {
        table: "chat_video_events",
        clear: "inputs = '{}'::jsonb, prompt = NULL, last_failure = NULL",
        scope: BY_MESSAGE,
        carries_content: "inputs <> '{}'::jsonb OR prompt IS NOT NULL OR last_failure IS NOT NULL",
    },
    Blank {
        table: "chat_vision_events",
        clear: "vision = NULL, image_url = '', last_failure = NULL",
        scope: BY_USER,
        carries_content: "vision IS NOT NULL OR image_url <> '' OR last_failure IS NOT NULL",
    },
    Blank {
        table: "chat_scene_events",
        clear: "scene = NULL, payload = NULL",
        scope: BY_INSTANCE,
        carries_content: "scene IS NOT NULL OR payload IS NOT NULL",
    },
    Blank {
        table: "companion_affinity",
        clear: "feeling_clause = NULL, feeling_clause_at = NULL",
        scope: BY_USER,
        carries_content: "feeling_clause IS NOT NULL OR feeling_clause_at IS NOT NULL",
    },
    Blank {
        table: "companion_affinity_events",
        clear: "context = '{}'::jsonb",
        scope: "affinity_id IN (SELECT id FROM engine.companion_affinity WHERE user_id = $1)",
        carries_content: "context <> '{}'::jsonb",
    },
    Blank {
        table: "chat_sessions",
        clear: "metadata = metadata - 'voice_bootstrap'",
        scope: BY_USER,
        carries_content: "metadata ? 'voice_bootstrap'",
    },
];

impl ErasureRepo<'_> {
    /// Remove everything the engine derived about `user_id` and record the
    /// tombstone, in two transactions.
    ///
    /// The first commits the tombstone alone, so every deriving write that
    /// starts from here on sees it and writes nothing. The second locks the
    /// user's session rows, then deletes, blanks and moves `erased_at`
    /// forward. The lock conflicts with the `FOR SHARE` a guarded write holds
    /// (`lock_live_session`), so a write holding that lock finishes first and
    /// the deletes take what it left; it does not conflict with a message
    /// insert's key-share lock.
    ///
    /// What is left open is one statement wide: a write whose checking
    /// statement took its snapshot before the tombstone committed and reaches
    /// its row after the matching delete (under READ COMMITTED that statement
    /// does not see the tombstone). A repeat call removes such a row, and
    /// nothing can write another.
    ///
    /// If the second transaction fails, the tombstone stays and a repeat call
    /// completes the erasure. Until then no new state is opened for the user,
    /// while the sweepers may still work on the state rows the failed call
    /// left.
    ///
    /// Idempotent. The second transaction's upsert moves `erased_at` forward
    /// on every call, so a repeat re-announces the erasure on the deletion
    /// streams for a mirror that missed the first; nothing else is left to
    /// touch, so the repeat's counts are all 0.
    pub async fn erase_user(&self, user_id: Uuid) -> Result<EraseReport, sqlx::Error> {
        sqlx::query(
            "INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, now()) \
             ON CONFLICT (user_id) DO NOTHING",
        )
        .bind(user_id)
        .execute(self.pool)
        .await?;

        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT 1 FROM engine.chat_sessions WHERE user_id = $1 FOR NO KEY UPDATE")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

        let mut deleted = BTreeMap::new();
        for (table, scope) in DERIVED {
            let res = sqlx::query(&format!("DELETE FROM engine.{table} WHERE {scope}"))
                .bind(user_id)
                .execute(&mut *tx)
                .await?;
            deleted.insert(*table, res.rows_affected() as i64);
        }

        let mut blanked = BTreeMap::new();
        for b in BLANKS {
            let res = sqlx::query(&format!(
                "UPDATE engine.{} SET {} WHERE ({}) AND ({})",
                b.table, b.clear, b.scope, b.carries_content
            ))
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
            blanked.insert(b.table, res.rows_affected() as i64);
        }

        let erased_at: DateTime<Utc> = sqlx::query_scalar(
            "INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, now()) \
             ON CONFLICT (user_id) DO UPDATE SET erased_at = EXCLUDED.erased_at \
             RETURNING erased_at",
        )
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(EraseReport {
            erased_at,
            deleted,
            blanked,
        })
    }

    /// Tombstones strictly after the `(since, after_user)` keyset tuple, in
    /// `(erased_at, user_id)` order, at most `limit`. The tuple comparison keeps
    /// rows sharing one timestamp from being skipped or repeated across a page
    /// boundary. Uses `idx_user_erasures_erased_at`.
    pub async fn list_changes(
        &self,
        since: DateTime<Utc>,
        after_user: Uuid,
        limit: i64,
    ) -> Result<Vec<ErasureRow>, sqlx::Error> {
        sqlx::query_as::<_, ErasureRow>(
            "SELECT user_id, erased_at FROM engine.user_erasures \
             WHERE (erased_at, user_id) > ($1, $2) \
             ORDER BY erased_at, user_id \
             LIMIT $3",
        )
        .bind(since)
        .bind(after_user)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_script::{NewScript, ScriptRepo};
    use crate::memory::{MemoryLayer, MemoryRepo};
    use crate::testutil::{seed_chat_message, seed_chat_session};
    use chrono::TimeZone;

    /// Derived tables an erasure empties, each with the predicate that scopes a
    /// row to user `$1`. Written out here independently of the implementation.
    const ERASED_TABLES: &[(&str, &str)] = &[
        ("user_metadata", "user_id = $1"),
        ("user_views", "user_id = $1"),
        ("companion_memories", "user_id = $1"),
        ("world_enrollments", "owner_uid = $1"),
        ("world_states", "owner_uid = $1"),
        ("world_memories", "owner_uid = $1"),
        ("world_posts", "owner_uid = $1"),
        ("persona_story_insights", "owner_uid = $1"),
        ("persona_story_events", "owner_uid = $1"),
        ("persona_story_memories", "owner_uid = $1"),
        (
            "persona_event_beats",
            "event_id IN (SELECT e.id FROM engine.persona_events e \
             JOIN engine.persona_instances i ON i.id = e.instance_id WHERE i.owner_uid = $1)",
        ),
        (
            "persona_event_scripts",
            "event_id IN (SELECT e.id FROM engine.persona_events e \
             JOIN engine.persona_instances i ON i.id = e.instance_id WHERE i.owner_uid = $1)",
        ),
        (
            "persona_philia_events",
            "a_instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
        ),
        (
            "persona_philias",
            "a_instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
        ),
        (
            "persona_friths",
            "a_instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
        ),
        (
            "chat_scene_state",
            "instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
        ),
        (
            "relationship_scan_state",
            "instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
        ),
        (
            "relationship_episodes",
            "instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
        ),
        (
            "relationship_arcs",
            "instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
        ),
        (
            "relationship_journal",
            "instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
        ),
    ];

    /// Tables an erasure keeps and blanks: (table, scope to user `$1`,
    /// predicate that is true while the row still carries content).
    const KEPT_TABLES: &[(&str, &str, &str)] = &[
        (
            "companion_decision_events",
            "user_id = $1",
            "payload IS NOT NULL",
        ),
        (
            "chat_images_events",
            "user_id = $1",
            "inputs <> '{}'::jsonb OR subject IS NOT NULL OR caption IS NOT NULL \
             OR composed_prompt IS NOT NULL OR last_failure IS NOT NULL",
        ),
        (
            "chat_vision_events",
            "user_id = $1",
            "vision IS NOT NULL OR image_url <> '' OR last_failure IS NOT NULL",
        ),
        (
            "chat_scene_events",
            "instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
            "scene IS NOT NULL OR payload IS NOT NULL",
        ),
        (
            "chat_video_events",
            "message_id IN (SELECT m.id FROM engine.chat_messages m \
             JOIN engine.chat_sessions s ON s.id = m.session_id WHERE s.user_id = $1)",
            "inputs <> '{}'::jsonb OR prompt IS NOT NULL OR last_failure IS NOT NULL",
        ),
        (
            "companion_affinity",
            "user_id = $1",
            "feeling_clause IS NOT NULL OR feeling_clause_at IS NOT NULL",
        ),
        (
            "companion_affinity_events",
            "affinity_id IN (SELECT id FROM engine.companion_affinity WHERE user_id = $1)",
            "context <> '{}'::jsonb",
        ),
        (
            "chat_sessions",
            "user_id = $1",
            "metadata ? 'voice_bootstrap'",
        ),
    ];

    #[test]
    fn the_erase_lists_name_no_retired_table() {
        let retired = [
            "human_facts",
            "human_insights",
            "human_profile_state",
            "user_insights",
            "character_insights",
            "companion_insights",
        ];
        let listed = DERIVED
            .iter()
            .map(|(table, _)| *table)
            .chain(BLANKS.iter().map(|b| b.table));
        for table in listed {
            assert!(
                !retired.iter().any(|prefix| table.starts_with(prefix)),
                "{table} is retired"
            );
        }
        assert_eq!(DERIVED[0].0, "user_metadata");
        assert_eq!(DERIVED[1].0, "user_views");
    }

    /// Binds a seed statement's four ids; every statement ends in `FROM p`.
    const IDS: &str = "(SELECT $1::uuid AS u, $2::uuid AS i, $3::uuid AS s, $4::uuid AS m) p";

    /// Rows that need no repo: one per table, each carrying content.
    const SEEDS: &[&str] = &[
        "INSERT INTO engine.user_metadata (user_id, fame) SELECT p.u, 0.5",
        "INSERT INTO engine.user_views (user_id, category, statement) \
         SELECT p.u, 'love', 'x'",
        "INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
         SELECT (SELECT id FROM engine.user_views WHERE user_id = p.u), p.m, 'support', 'weak'",
        // Counts and pointers only: an erasure leaves these rows alone.
        "INSERT INTO engine.view_extraction_events \
             (run_id, kind, status, first_message_id, last_message_id, lines, applied, rejected) \
         SELECT gen_random_uuid(), 'run', 'ok', p.m, p.m, 1, '{\"add\": 1}', '{}'",
        "INSERT INTO engine.world_enrollments (owner_uid) SELECT p.u",
        "INSERT INTO engine.world_states (owner_uid, seed, digests) \
         SELECT p.u, '{\"a\":1}', '{\"b\":2}'",
        "INSERT INTO engine.world_memories (owner_uid, instance_id, content, embedding, script_date) \
         SELECT p.u, p.i, 'script', array_fill(0::real, ARRAY[512])::vector(512), current_date",
        "INSERT INTO engine.world_posts (owner_uid, instance_id, content, scheduled_at) \
         SELECT p.u, p.i, 'post', now()",
        "INSERT INTO engine.world_post_comments (post_id, content) \
         SELECT (SELECT id FROM engine.world_posts WHERE instance_id = p.i), 'comment'",
        "INSERT INTO engine.persona_story_insights (instance_id, owner_uid, city) \
         SELECT p.i, p.u, 'Lisbon'",
        "INSERT INTO engine.persona_story_events (owner_uid, instance_id, category, content, story_date) \
         SELECT p.u, p.i, 'work', 'story', current_date",
        "INSERT INTO engine.persona_story_memories \
             (owner_uid, instance_id, event_id, content, embedding, story_date) \
         SELECT p.u, p.i, (SELECT id FROM engine.persona_story_events WHERE instance_id = p.i), \
                'story', array_fill(0::real, ARRAY[512])::vector(512), current_date",
        "WITH g AS (INSERT INTO engine.persona_genomes (name, system_prompt) \
                    VALUES ('other', 'p') RETURNING id), \
              o AS (INSERT INTO engine.persona_instances (genome_id, owner_uid) \
                    SELECT id, $1 FROM g RETURNING id) \
         INSERT INTO engine.persona_friths (a_instance_id, b_instance_id, content) \
         SELECT least(p.i, (SELECT id FROM o)), greatest(p.i, (SELECT id FROM o)), 'sisters'",
        "WITH f AS (SELECT * FROM engine.persona_friths WHERE $2 IN (a_instance_id, b_instance_id)) \
         INSERT INTO engine.persona_philias (a_instance_id, b_instance_id) \
         SELECT (SELECT a_instance_id FROM f), (SELECT b_instance_id FROM f)",
        "WITH f AS (SELECT * FROM engine.persona_friths WHERE $2 IN (a_instance_id, b_instance_id)) \
         INSERT INTO engine.persona_philia_events \
             (a_instance_id, b_instance_id, content, verdict, state_after) \
         SELECT (SELECT a_instance_id FROM f), (SELECT b_instance_id FROM f), 'tea', '{}', '{}'",
        "INSERT INTO engine.chat_scene_events (instance_id, role, status, scene, payload) \
         SELECT p.i, 'secretary', 'ok', 'at home', '{\"user\":\"x\"}'",
        "INSERT INTO engine.chat_scene_state (instance_id, place, place_at, place_turn_at) \
         SELECT p.i, 'at home', now(), now()",
        "INSERT INTO engine.companion_decision_events (run_id, user_id, status, payload) \
         SELECT gen_random_uuid(), p.u, 'ok', '{\"action\":\"reply\"}'",
        "INSERT INTO engine.chat_images_events \
             (source, user_id, session_id, status, inputs, subject, caption, composed_prompt, \
              last_failure, attempts) \
         SELECT 'compose_endpoint', p.u, p.s, 'ok', '{\"slot\":\"x\"}', 'subject', 'caption', \
                'prompt', 'upstream_error', 1",
        "INSERT INTO engine.chat_video_events \
             (message_id, status, inputs, prompt, last_failure, finished_at) \
         SELECT p.m, 'ok', '{\"said\":\"x\"}', 'she turns', 'empty', now()",
        "INSERT INTO engine.chat_vision_events \
             (user_id, session_id, message_id, status, image_url, vision, last_failure, attempts) \
         SELECT p.u, p.s, p.m, 'ok', 'https://example.test/a.png', '{\"seen\":\"x\"}', \
                'upstream_error', 1",
        // Rows whose only content is the failure text.
        "INSERT INTO engine.chat_images_events \
             (source, user_id, session_id, status, inputs, last_failure, attempts) \
         SELECT 'compose_endpoint', p.u, p.s, 'exhausted', '{}', 'gateway_error', 1",
        "INSERT INTO engine.chat_vision_events \
             (user_id, session_id, message_id, status, image_url, last_failure, attempts) \
         SELECT p.u, p.s, p.m, 'exhausted', '', 'gateway_error', 1",
        "INSERT INTO engine.companion_affinity \
             (session_id, user_id, instance_id, feeling_clause, feeling_clause_at) \
         SELECT p.s, p.u, p.i, 'warm', now()",
        "INSERT INTO engine.companion_affinity_events (affinity_id, event_type, context) \
         SELECT (SELECT id FROM engine.companion_affinity WHERE session_id = p.s), 'message', \
                '{\"said\":\"x\"}'",
        "INSERT INTO engine.relationship_scan_state \
             (instance_id, scanned_through_at, live_from_at) \
         SELECT p.i, '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z'",
        "INSERT INTO engine.relationship_episodes (instance_id, summary, started_at, ended_at) \
         SELECT p.i, 'a stretch', '2026-10-01T00:00:00Z', '2026-10-02T00:00:00Z'",
        "INSERT INTO engine.relationship_arcs (instance_id, opening, arc, folded_through) \
         SELECT p.i, 'they met', 'they grew close', '2026-10-02T00:00:00Z'",
        "INSERT INTO engine.relationship_journal \
             (instance_id, occurred_on, kind, realm, summary, source, recurrence, embedding) \
         SELECT p.i, '2026-10-01', 'first_date', 'real', 'a dinner', 'llm', 'none', NULL",
        // The event is kept; its script and beats are not.
        "INSERT INTO engine.persona_events \
             (instance_id, session_id, event_key, kind, started_at, ends_at) \
         SELECT p.i, p.s, 'e', 'busy', '2026-10-01T00:00:00Z', '2026-10-01T09:00:00Z'",
        "INSERT INTO engine.persona_event_scripts (event_id, status, group_name, premise, beats) \
         SELECT (SELECT id FROM engine.persona_events WHERE instance_id = p.i), 'ok', 'work', \
                'premise', '[\"beat\"]'",
        "INSERT INTO engine.persona_event_beats (event_id, beat, message_id) \
         SELECT (SELECT id FROM engine.persona_events WHERE instance_id = p.i), 0, p.m",
        // Counts and ids only: an erasure leaves these rows alone.
        "INSERT INTO engine.relationship_scan_events (instance_id, kind, status) \
         SELECT p.i, 'scan', 'ok'",
    ];

    /// A views run that holds the user's `user_metadata` row when the erase
    /// starts is not lost to it: the erase waits, then deletes what the run
    /// committed.
    #[sqlx::test(migrations = "./migrations")]
    async fn erase_waits_for_a_view_run_in_flight_and_removes_what_it_wrote(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = seed_chat_message(&pool, session).await;
        sqlx::query("INSERT INTO engine.user_metadata (user_id) VALUES ($1)")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();

        // The run's side: the row locked, the view not yet committed.
        let mut run = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM engine.user_metadata WHERE user_id = $1 FOR UPDATE")
            .bind(user)
            .fetch_one(&mut *run)
            .await
            .unwrap();
        sqlx::query(
            "WITH v AS (INSERT INTO engine.user_views (user_id, category, statement) \
                        VALUES ($1, 'love', 'x') RETURNING id) \
             INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
             SELECT id, $2, 'support', 'weak' FROM v",
        )
        .bind(user)
        .bind(message)
        .execute(&mut *run)
        .await
        .unwrap();

        let erase = tokio::spawn({
            let pool = pool.clone();
            async move { ErasureRepo { pool: &pool }.erase_user(user).await }
        });
        crate::testutil::wait_for_lock_wait(&pool).await;
        assert!(!erase.is_finished(), "the erase waits for the run");
        run.commit().await.unwrap();

        let report = erase.await.unwrap().unwrap();
        assert_eq!(report.deleted["user_views"], 1);
        assert_eq!(count(&pool, "user_views", "user_id = $1", user).await, 0);
        let evidence: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.user_view_evidence")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(evidence, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn erasing_a_user_deletes_their_views_and_evidence(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = seed_chat_message(&pool, session).await;
        sqlx::query(
            "WITH v AS (INSERT INTO engine.user_views (user_id, category, statement) \
                        VALUES ($1, 'love', 'x') RETURNING id) \
             INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
             SELECT id, $2, 'support', 'stated' FROM v",
        )
        .bind(user)
        .bind(message)
        .execute(&pool)
        .await
        .unwrap();

        let report = ErasureRepo { pool: &pool }.erase_user(user).await.unwrap();

        assert_eq!(report.deleted["user_views"], 1);
        assert_eq!(count(&pool, "user_views", "user_id = $1", user).await, 0);
        let evidence: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.user_view_evidence")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(evidence, 0);
    }

    /// A tombstone whose deletes never ran (the erase's second transaction
    /// failed) is completed by a repeat: the rows go, and the tombstone moves
    /// forward.
    #[sqlx::test(migrations = "./migrations")]
    async fn erase_completes_a_tombstone_left_without_its_deletes(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_footprint(&pool, user).await;
        let stale = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
        sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, $2)")
            .bind(user)
            .bind(stale)
            .execute(&pool)
            .await
            .unwrap();
        let before = footprint(&pool, user).await;

        let report = ErasureRepo { pool: &pool }.erase_user(user).await.unwrap();

        for (table, _) in ERASED_TABLES {
            assert_eq!(report.deleted[table], before[*table].0, "deleted {table}");
        }
        let after = footprint(&pool, user).await;
        for (table, _) in ERASED_TABLES {
            assert_eq!(after[*table].0, 0, "{table} emptied");
        }
        for (table, _, _) in KEPT_TABLES {
            assert_eq!(after[*table], (before[*table].0, 0), "{table} blanked");
        }
        assert!(report.erased_at > stale);
        assert_eq!(tombstones(&pool, user).await, vec![report.erased_at]);
    }

    /// A guarded write that passed its live-session check before the erase
    /// began is not lost to it: the tombstone is already committed while the
    /// erase waits on the session row, and the deletes then take the row the
    /// write committed.
    #[sqlx::test(migrations = "./migrations")]
    async fn erase_waits_for_a_guarded_write_and_removes_what_it_wrote(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;

        let mut write = pool.begin().await.unwrap();
        assert!(
            crate::session_archive::lock_live_session(&mut write, session)
                .await
                .unwrap(),
            "live before the erase"
        );

        let erase = tokio::spawn({
            let pool = pool.clone();
            async move { ErasureRepo { pool: &pool }.erase_user(user).await }
        });
        crate::testutil::wait_for_lock_wait(&pool).await;
        assert!(!erase.is_finished(), "the erase waits for the write");
        assert_eq!(
            tombstones(&pool, user).await.len(),
            1,
            "the tombstone is committed before the deletes"
        );

        sqlx::query(
            "INSERT INTO engine.companion_memories (user_id, session_id, content, embedding) \
             SELECT $1, $2, 'user lives in shanghai', \
                    ('[' || array_to_string(array_fill(0::real, ARRAY[512]), ',') || ']')::vector",
        )
        .bind(user)
        .bind(session)
        .execute(&mut *write)
        .await
        .unwrap();
        write.commit().await.unwrap();

        let report = erase.await.unwrap().unwrap();
        assert_eq!(report.deleted["companion_memories"], 1);
        assert_eq!(
            count(&pool, "companion_memories", "user_id = $1", user).await,
            0
        );

        // From here the same check reads the session as not live.
        let mut later = pool.begin().await.unwrap();
        assert!(
            !crate::session_archive::lock_live_session(&mut later, session)
                .await
                .unwrap()
        );
    }

    /// One row of everything for `user`: the repo-written tables through their
    /// repos, the rest through `SEEDS`.
    async fn seed_footprint(pool: &PgPool, user: Uuid) {
        let session = seed_chat_session(pool, user).await;
        let message = seed_chat_message(pool, session).await;
        let instance: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(session)
                .fetch_one(pool)
                .await
                .unwrap();

        let memories = MemoryRepo { pool };
        let embedding = vec![0.0f32; 512];
        for (layer, owner_instance) in [
            (MemoryLayer::Profile, None),
            (MemoryLayer::Relationship, Some(instance)),
        ] {
            memories
                .upsert_if_live(
                    session,
                    layer,
                    session,
                    user,
                    owner_instance,
                    "remembered",
                    &embedding,
                    None,
                    None,
                )
                .await
                .unwrap()
                .expect("session is live");
        }

        for seed in SEEDS {
            sqlx::query(&format!("{seed} FROM {IDS}"))
                .bind(user)
                .bind(instance)
                .bind(session)
                .bind(message)
                .execute(pool)
                .await
                .unwrap_or_else(|e| panic!("seed failed: {e}\n{seed}"));
        }
        sqlx::query(
            "UPDATE engine.chat_sessions \
                SET metadata = metadata || '{\"voice_bootstrap\":{\"prev_call\":\"x\"}}' \
              WHERE user_id = $1",
        )
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn count(pool: &PgPool, table: &str, predicate: &str, user: Uuid) -> i64 {
        sqlx::query_scalar(&format!(
            "SELECT count(*) FROM engine.{table} WHERE {predicate}"
        ))
        .bind(user)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Per table: rows in scope, and for audit tables the rows still carrying
    /// content.
    async fn footprint(pool: &PgPool, user: Uuid) -> BTreeMap<String, (i64, i64)> {
        let mut out = BTreeMap::new();
        for (table, scope) in ERASED_TABLES {
            out.insert(
                table.to_string(),
                (count(pool, table, scope, user).await, 0),
            );
        }
        for (table, scope, content) in KEPT_TABLES {
            out.insert(
                table.to_string(),
                (
                    count(pool, table, scope, user).await,
                    count(pool, table, &format!("({scope}) AND ({content})"), user).await,
                ),
            );
        }
        out
    }

    /// Scan-event rows of the user's instances; the table is in neither list.
    async fn scan_events(pool: &PgPool, user: Uuid) -> i64 {
        count(
            pool,
            "relationship_scan_events",
            "instance_id IN (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
            user,
        )
        .await
    }

    async fn tombstones(pool: &PgPool, user: Uuid) -> Vec<DateTime<Utc>> {
        sqlx::query_scalar("SELECT erased_at FROM engine.user_erasures WHERE user_id = $1")
            .bind(user)
            .fetch_all(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn erase_user_empties_every_table_blanks_payloads_and_tombstones(pool: PgPool) {
        let (gone, kept) = (Uuid::new_v4(), Uuid::new_v4());
        seed_footprint(&pool, gone).await;
        seed_footprint(&pool, kept).await;
        let before = footprint(&pool, gone).await;
        let kept_before = footprint(&pool, kept).await;
        for (table, (rows, with_content)) in &before {
            assert!(*rows >= 1, "{table} was seeded");
            if KEPT_TABLES.iter().any(|(t, _, _)| t == table) {
                assert_eq!(rows, with_content, "{table} was seeded with content");
            }
        }

        let repo = ErasureRepo { pool: &pool };
        let report = repo.erase_user(gone).await.unwrap();

        // The report names every table, with the row count it touched.
        assert_eq!(report.deleted.len(), ERASED_TABLES.len());
        assert_eq!(report.blanked.len(), KEPT_TABLES.len());
        for (table, _) in ERASED_TABLES {
            assert_eq!(report.deleted[table], before[*table].0, "deleted {table}");
        }
        assert_eq!(report.deleted["chat_scene_state"], 1);
        for (table, _, _) in KEPT_TABLES {
            assert_eq!(report.blanked[table], before[*table].0, "blanked {table}");
        }

        // Derived rows are gone; audit rows keep their ids and lose their content.
        let after = footprint(&pool, gone).await;
        for (table, _) in ERASED_TABLES {
            assert_eq!(after[*table].0, 0, "{table} emptied");
        }
        for (table, _, _) in KEPT_TABLES {
            assert_eq!(after[*table], (before[*table].0, 0), "{table} blanked");
        }
        // A post's comments go with it; only the other user's remain.
        let comments: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.world_post_comments")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(comments, 1);
        // A view's evidence goes with it; only the other user's piece remains.
        let evidence: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.user_view_evidence")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(evidence, 1);
        // Extraction events hold counts and pointers only: left alone.
        let events: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.view_extraction_events")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(events, 2);

        // The other user is untouched.
        assert_eq!(footprint(&pool, kept).await, kept_before);

        // Scan events hold counts and ids only: neither deleted nor blanked.
        assert_eq!(scan_events(&pool, gone).await, 1);
        assert_eq!(scan_events(&pool, kept).await, 1);

        // One tombstone, stamped with the report's time.
        assert_eq!(tombstones(&pool, gone).await, vec![report.erased_at]);
        assert!(tombstones(&pool, kept).await.is_empty());

        // A second call finds nothing, keeps one tombstone, and moves it forward.
        let again = repo.erase_user(gone).await.unwrap();
        assert!(
            again.deleted.values().all(|n| *n == 0),
            "{:?}",
            again.deleted
        );
        assert!(
            again.blanked.values().all(|n| *n == 0),
            "{:?}",
            again.blanked
        );
        assert_eq!(again.deleted.len(), ERASED_TABLES.len());
        assert_eq!(again.blanked.len(), KEPT_TABLES.len());
        assert!(again.erased_at > report.erased_at);
        assert_eq!(tombstones(&pool, gone).await, vec![again.erased_at]);
        assert_eq!(footprint(&pool, kept).await, kept_before);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_erase_removes_scripts_and_beats_and_keeps_the_event(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = seed_chat_message(&pool, session).await;
        let event: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             SELECT instance_id, id, 'e', 'busy', '2026-10-01T00:00:00Z', \
                    '2026-10-01T09:00:00Z' \
               FROM engine.chat_sessions WHERE id = $1 RETURNING id",
        )
        .bind(session)
        .fetch_one(&pool)
        .await
        .unwrap();
        let beats = ["beat".to_string()];
        assert!(ScriptRepo { pool: &pool }
            .insert(
                user,
                &NewScript {
                    event_id: event,
                    group_name: "work",
                    script: Some(("premise", &beats)),
                    generation_id: None,
                    llm_attempts: None,
                    gateway_errors: None,
                },
            )
            .await
            .unwrap());
        sqlx::query(
            "INSERT INTO engine.persona_event_beats (event_id, beat, message_id) \
             VALUES ($1, 0, $2)",
        )
        .bind(event)
        .bind(message)
        .execute(&pool)
        .await
        .unwrap();

        let report = ErasureRepo { pool: &pool }.erase_user(user).await.unwrap();

        assert_eq!(report.deleted["persona_event_beats"], 1);
        assert_eq!(report.deleted["persona_event_scripts"], 1);
        let kept: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.persona_events WHERE id = $1")
                .bind(event)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(kept, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_erase_removes_the_frozen_voice_bootstraps(pool: PgPool) {
        let (user, other) = (Uuid::new_v4(), Uuid::new_v4());
        let frozen = serde_json::json!({
            "voice_bootstrap": {
                "views": [{"category": "values", "line": "用户甲"}],
                "prev_call": "x"
            },
            "client": "ios"
        });
        let session = |owner: Uuid, metadata: serde_json::Value| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_sessions (user_id, metadata) \
                     VALUES ($1, $2) RETURNING id",
                )
                .bind(owner)
                .bind(metadata)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let held = session(user, frozen.clone()).await;
        let plain = session(user, serde_json::json!({"client": "web"})).await;
        let empty = session(user, serde_json::json!({})).await;
        let theirs = session(other, frozen.clone()).await;
        let metadata = |id: Uuid| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, serde_json::Value>(
                    "SELECT metadata FROM engine.chat_sessions WHERE id = $1",
                )
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };

        let repo = ErasureRepo { pool: &pool };
        let report = repo.erase_user(user).await.unwrap();

        assert_eq!(report.blanked["chat_sessions"], 1);
        assert_eq!(metadata(held).await, serde_json::json!({"client": "ios"}));
        assert_eq!(metadata(plain).await, serde_json::json!({"client": "web"}));
        assert_eq!(metadata(empty).await, serde_json::json!({}));
        assert_eq!(metadata(theirs).await, frozen);

        let again = repo.erase_user(user).await.unwrap();
        assert_eq!(again.blanked["chat_sessions"], 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_bootstrap_written_after_the_erase_does_not_stay(pool: PgPool) {
        let user = Uuid::new_v4();
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'voice') \
             RETURNING id",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repo = ErasureRepo { pool: &pool };

        let first = repo.erase_user(user).await.unwrap();
        crate::chat::ChatRepo { pool: &pool }
            .set_voice_bootstrap(session, &serde_json::json!({"prev_call": "x"}))
            .await
            .unwrap();
        let again = repo.erase_user(user).await.unwrap();

        assert_eq!(first.blanked["chat_sessions"], 0);
        assert_eq!(again.blanked["chat_sessions"], 0);
        let held: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_sessions \
              WHERE user_id = $1 AND metadata ? 'voice_bootstrap'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(held, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn erase_user_with_nothing_to_erase_still_tombstones(pool: PgPool) {
        let stranger = Uuid::new_v4();
        let report = ErasureRepo { pool: &pool }
            .erase_user(stranger)
            .await
            .unwrap();
        assert!(report.deleted.values().all(|n| *n == 0));
        assert!(report.blanked.values().all(|n| *n == 0));
        assert_eq!(tombstones(&pool, stranger).await, vec![report.erased_at]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn list_changes_keyset_pages_without_skip_or_repeat(pool: PgPool) {
        let repo = ErasureRepo { pool: &pool };
        let t0 = Utc.with_ymd_and_hms(2026, 10, 13, 12, 0, 0).unwrap();
        let t1 = Utc.with_ymd_and_hms(2026, 10, 14, 12, 0, 0).unwrap();
        // Three tombstones tie on t0, one is later.
        let mut expected: Vec<(DateTime<Utc>, Uuid)> = Vec::new();
        for at in [t0, t0, t0, t1] {
            let id = Uuid::new_v4();
            sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, $2)")
                .bind(id)
                .bind(at)
                .execute(&pool)
                .await
                .unwrap();
            expected.push((at, id));
        }
        expected.sort();

        let mut walked = Vec::new();
        let mut cursor = (DateTime::<Utc>::UNIX_EPOCH, Uuid::nil());
        loop {
            let page = repo.list_changes(cursor.0, cursor.1, 2).await.unwrap();
            walked.extend(page.iter().map(|r| (r.erased_at, r.user_id)));
            if page.len() < 2 {
                break;
            }
            let last = page.last().unwrap();
            cursor = (last.erased_at, last.user_id);
        }
        assert_eq!(
            walked, expected,
            "every row once, in (erased_at, user_id) order"
        );
    }
}
