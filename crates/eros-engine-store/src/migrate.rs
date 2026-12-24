// SPDX-License-Identifier: AGPL-3.0-only
//! The migrate entry: collapse legacy `_sqlx_migrations` history onto the
//! baseline, then run the embedded sqlx migrator.
//!
//! `0000_baseline.sql` holds the v3.1.5 schema (the folded 0000–0100). A
//! database that lived through those files carries rows at or under 100 in
//! `_sqlx_migrations` (the earlier baseline's row 0 and rows 78–100) and
//! must never run the baseline; [`migrate`] rewrites that history instead —
//! those rows become one version-0 row with the baseline's checksum — and
//! sqlx then treats the baseline as applied. A fresh database skips the
//! collapse and applies the baseline like any migration. sqlx's own validation (checksums, applied-but-missing) stays
//! on; `set_ignore_missing` is deliberately not used.

use sqlx::PgPool;

/// The embedded migrator: the baseline plus every incremental migration.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Highest folded version: history rows `0..=FLOOR` collapse onto the
/// baseline. 0100 is the last migration of v3.1.4 and v3.1.5; a database
/// that never reached it predates v3.1.4, and its pending migrations below
/// the floor no longer exist as files. Each minor release moves the floor to
/// the last migration of the release before it (spec
/// 2026-12-21-v3-2-0-migration-baseline-design.md §2).
const FLOOR: i64 = 100;

/// [`migrate`]'s failures: the collapse's own refusal, or anything sqlx
/// raises.
#[derive(Debug, thiserror::Error)]
pub enum MigrateFailure {
    #[error(
        "this database predates v3.1.4 (its migration history stops before \
         0100); upgrade to v3.1.5 and run its migrations first (a database \
         older than v2.3.1 goes through v2.3.1 on the way)"
    )]
    PredatesBaseline,
    /// A folded history row is marked failed (`success = false`): the schema
    /// may be half-applied, and folding would erase the marker sqlx's own
    /// dirty check refuses on. Repair the history first.
    #[error(
        "migration version {0} is recorded as failed; repair the database's \
         migration history before upgrading across the baseline"
    )]
    DirtyHistory(i64),
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error(transparent)]
    Sql(#[from] sqlx::Error),
}

/// Apply migrations: collapse, then `Migrator::run`. The supported entry for
/// the engine binary's `migrate` subcommand and for embedders alike.
pub async fn migrate(pool: &PgPool) -> Result<(), MigrateFailure> {
    collapse(pool).await?;
    MIGRATOR.run(pool).await?;
    Ok(())
}

/// Rewrite pre-squash history onto the baseline row. No-op on a fresh
/// database and on an already-collapsed one; refuses a history that stops
/// before the floor.
/// One transaction under an advisory lock, so concurrent runs serialize and
/// a crash leaves the old rows for the next attempt.
async fn collapse(pool: &PgPool) -> Result<(), MigrateFailure> {
    let baseline = MIGRATOR
        .iter()
        .find(|m| m.version == 0)
        .expect("the embedded migrations carry the version-0 baseline");

    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(72310000)")
        .execute(&mut *tx)
        .await?;

    let table_exists: bool =
        sqlx::query_scalar("SELECT to_regclass('public._sqlx_migrations') IS NOT NULL")
            .fetch_one(&mut *tx)
            .await?;
    if !table_exists {
        return Ok(()); // fresh database: the migrator applies the baseline
    }

    let (floor_applied, legacy_rows): (bool, i64) = sqlx::query_as::<_, (Option<bool>, i64)>(
        "SELECT bool_or(version = $1), count(*) FROM _sqlx_migrations WHERE version <= $1",
    )
    .bind(FLOOR)
    .fetch_one(&mut *tx)
    .await
    .map(|(f, c)| (f.unwrap_or(false), c))?;

    if legacy_rows == 0 {
        // Born on the baseline era (or an empty bookkeeping table): nothing
        // to fold; the migrator takes it from here.
        return Ok(());
    }
    if legacy_rows == 1 {
        let row0: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version = 0")
                .fetch_optional(&mut *tx)
                .await?;
        if row0.as_deref() == Some(baseline.checksum.as_ref()) {
            return Ok(()); // already collapsed
        }
    }
    if !floor_applied {
        return Err(MigrateFailure::PredatesBaseline);
    }
    let dirty: Option<i64> = sqlx::query_scalar(
        "SELECT version FROM _sqlx_migrations \
          WHERE version <= $1 AND NOT success ORDER BY version LIMIT 1",
    )
    .bind(FLOOR)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(v) = dirty {
        return Err(MigrateFailure::DirtyHistory(v));
    }

    let folded = sqlx::query("DELETE FROM _sqlx_migrations WHERE version <= $1")
        .bind(FLOOR)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    sqlx::query(
        "INSERT INTO _sqlx_migrations \
             (version, description, installed_on, success, checksum, execution_time) \
         VALUES (0, 'baseline', now(), true, $1, 0)",
    )
    .bind(baseline.checksum.as_ref())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(folded, "migration history folded onto the baseline");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{migrate, MigrateFailure, MIGRATOR};
    use sqlx::PgPool;

    const BASELINE_SQL: &str = include_str!("../migrations/0000_baseline.sql");

    /// `_sqlx_migrations` as sqlx 0.8 creates it; the stub stands in for the
    /// table sqlx would have made before running an earlier release's
    /// migrations.
    async fn stub_bookkeeping(pool: &PgPool) {
        sqlx::raw_sql(
            "CREATE TABLE public._sqlx_migrations (\
                 version BIGINT PRIMARY KEY, description TEXT NOT NULL, \
                 installed_on TIMESTAMPTZ NOT NULL DEFAULT now(), \
                 success BOOLEAN NOT NULL, checksum BYTEA NOT NULL, \
                 execution_time BIGINT NOT NULL)",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    /// Insert dummy history rows for `versions`, each under a checksum that
    /// is no embedded file's.
    async fn fake_history(pool: &PgPool, versions: impl IntoIterator<Item = i64>) {
        sqlx::query(
            "INSERT INTO _sqlx_migrations \
                 (version, description, success, checksum, execution_time) \
             SELECT v, 'legacy', true, '\\xdead'::bytea, 0 FROM unnest($1::bigint[]) v",
        )
        .bind(versions.into_iter().collect::<Vec<i64>>())
        .execute(pool)
        .await
        .unwrap();
    }

    /// The history of a database on the release whose last migration is
    /// `last`, once the v2.5.0 collapse has run on it: the old baseline's
    /// row and one row per migration since.
    fn collapsed_through(last: i64) -> impl Iterator<Item = i64> {
        std::iter::once(0).chain(78..=last)
    }

    /// A database that lived through v3.1.5: its schema (the baseline body
    /// is exactly that) plus the bookkeeping rows of the old baseline and
    /// 0078..=0100.
    async fn fabricate_v3_1_5(pool: &PgPool) {
        stub_bookkeeping(pool).await;
        sqlx::raw_sql(BASELINE_SQL).execute(pool).await.unwrap();
        fake_history(pool, collapsed_through(100)).await;
    }

    async fn bookkeeping(pool: &PgPool) -> Vec<(i64, Vec<u8>)> {
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    /// The original chain never pinned pgvector's schema; the baseline must
    /// not either, or a fresh install where the extension already lives
    /// outside `public` (a managed-Postgres toggle) fails on the first
    /// vector column.
    #[test]
    fn baseline_carries_no_schema_pinned_vector() {
        assert!(
            !BASELINE_SQL.contains("WITH SCHEMA public"),
            "extension schema pinned"
        );
        assert!(
            !BASELINE_SQL.contains("public.vector"),
            "vector type/opclass schema-pinned"
        );
    }

    #[sqlx::test(migrations = false)]
    async fn upgrade_from_v3_1_5_collapses_and_applies_the_increment(pool: PgPool) {
        fabricate_v3_1_5(&pool).await;
        let instance = crate::testutil::seed_persona_instance(&pool, uuid::Uuid::new_v4()).await;
        sqlx::query(
            "INSERT INTO engine.persona_events (instance_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, 'a', 'asleep', now(), now() + interval '1 hour')",
        )
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
        migrate(&pool).await.unwrap();

        let rows = bookkeeping(&pool).await;
        let versions: Vec<i64> = rows.iter().map(|r| r.0).collect();
        assert_eq!(
            versions,
            [0, 101, 102, 103, 104, 105, 106, 107, 108],
            "collapsed + the increments"
        );
        let baseline = MIGRATOR.iter().find(|m| m.version == 0).unwrap();
        assert_eq!(
            rows[0].1,
            baseline.checksum.as_ref(),
            "row 0 carries the baseline checksum"
        );

        // 0101 reached the fabricated database.
        let kind: String =
            sqlx::query_scalar("SELECT kind FROM engine.persona_events WHERE instance_id = $1")
                .bind(instance)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            kind, "napping",
            "the increment applied on the v3.1.5 schema"
        );
        let phrases: i32 = sqlx::query_scalar(
            "SELECT jsonb_array_length(payload) FROM engine.error_handling_config \
              WHERE kind = 'chat_stream_failure_fallback_phrases'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(phrases, 10, "the carried seed survives the collapse");
    }

    #[sqlx::test(migrations = false)]
    async fn fresh_database_applies_baseline_and_increments(pool: PgPool) {
        migrate(&pool).await.unwrap();
        let versions: Vec<i64> = bookkeeping(&pool).await.iter().map(|r| r.0).collect();
        assert_eq!(versions, [0, 101, 102, 103, 104, 105, 106, 107, 108]);
        let phrases: i32 = sqlx::query_scalar(
            "SELECT jsonb_array_length(payload) FROM engine.error_handling_config \
              WHERE kind = 'chat_stream_failure_fallback_phrases'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(phrases, 10, "fresh installs get the seed from the baseline");
    }

    /// `0101`: an event stored as `asleep` is a nap from now on; every other
    /// kind, `asleep_together` among them, is left alone.
    #[sqlx::test(migrations = false)]
    async fn the_asleep_kind_is_renamed_napping(pool: PgPool) {
        let before = sqlx::migrate::Migrator {
            migrations: MIGRATOR
                .iter()
                .filter(|m| m.version < 101)
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        before.run(&pool).await.unwrap();
        let instance = crate::testutil::seed_persona_instance(&pool, uuid::Uuid::new_v4()).await;
        for (key, kind) in [("a", "asleep"), ("b", "asleep_together"), ("c", "reading")] {
            sqlx::query(
                "INSERT INTO engine.persona_events (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, NULL, $2, $3, now(), now() + interval '1 hour')",
            )
            .bind(instance)
            .bind(key)
            .bind(kind)
            .execute(&pool)
            .await
            .unwrap();
        }
        migrate(&pool).await.unwrap();
        let kinds: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM engine.persona_events WHERE instance_id = $1 ORDER BY event_key",
        )
        .bind(instance)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(kinds, ["napping", "asleep_together", "reading"]);
    }

    /// `0105`: shared raw lines go; a shared situation or health row moves to
    /// the persona of its session, or goes with an archived session, leaving a
    /// tombstone either way; every other row is left alone.
    #[sqlx::test(migrations = false)]
    async fn the_memory_layers_migration_moves_and_deletes_what_it_should(pool: PgPool) {
        let before = sqlx::migrate::Migrator {
            migrations: MIGRATOR
                .iter()
                .filter(|m| m.version < 105)
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        before.run(&pool).await.unwrap();

        let user = uuid::Uuid::new_v4();
        let live = crate::testutil::seed_persona_instance(&pool, user).await;
        let gone = crate::testutil::seed_persona_instance(&pool, user).await;
        let mut sessions = Vec::new();
        for (instance, channel, archived) in [
            (Some(live), "text", false),
            (Some(gone), "text", true),
            (None, "group", false),
        ] {
            let session: uuid::Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_sessions (user_id, instance_id, channel, archived) \
                 VALUES ($1, $2, $3, $4) RETURNING id",
            )
            .bind(user)
            .bind(instance)
            .bind(channel)
            .bind(archived)
            .fetch_one(&pool)
            .await
            .unwrap();
            sessions.push(session);
        }
        let [on_live, on_archived, on_group] = sessions[..] else {
            unreachable!("three sessions were seeded");
        };

        let vector = crate::memory::format_vector(&[0.1; 512]);
        // (name, session, instance, category, domain label)
        let seeds = [
            ("a", on_live, None, None, None),
            ("b", on_live, Some(live), None, None),
            ("c", on_live, None, Some("fact"), Some("career")),
            ("d", on_live, None, Some("fact"), Some(" Health ")),
            ("e", on_group, None, Some("fact"), Some("family")),
            ("f", on_archived, None, Some("fact"), Some("finance")),
            ("g", on_live, None, Some("fact"), Some("hobby")),
            ("h", on_live, None, Some("fact"), Some("romance")),
            ("i", on_live, None, Some("fact"), Some("kink")),
            ("j", on_live, None, Some("fact"), None),
            ("k", on_live, None, Some("fact"), Some("basic_profile")),
            ("l", on_live, None, Some("fact"), Some("location_culture")),
            ("m", on_live, None, Some("fact"), Some("education")),
            ("n", on_live, None, Some("fact"), Some("health")),
            ("o", on_live, None, Some("fact"), Some("mental_health")),
            ("p", on_live, None, Some("fact"), Some("\tCareer \n")),
            ("q", on_live, None, Some("fact"), Some("\u{00a0}career")),
            ("r", on_live, None, Some("fact"), Some("family")),
            ("s", on_live, None, Some("fact"), Some("finance")),
        ];
        let mut ids = std::collections::HashMap::new();
        for (name, session, instance, category, domain) in seeds {
            let id: uuid::Uuid = sqlx::query_scalar(
                "INSERT INTO engine.companion_memories \
                     (session_id, user_id, instance_id, content, embedding, category, metadata) \
                 VALUES ($1, $2, $3, $4, $5::vector, $6, $7) RETURNING id",
            )
            .bind(session)
            .bind(user)
            .bind(instance)
            .bind(name)
            .bind(&vector)
            .bind(category)
            .bind(domain.map(|d| serde_json::json!({ "domain": d })))
            .fetch_one(&pool)
            .await
            .unwrap();
            ids.insert(name, id);
        }

        migrate(&pool).await.unwrap();

        let rows: Vec<(String, Option<uuid::Uuid>, Option<String>)> = sqlx::query_as(
            "SELECT content, instance_id, metadata ->> 'domain' \
               FROM engine.companion_memories ORDER BY content",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let expected: Vec<(String, Option<uuid::Uuid>, Option<String>)> = [
            ("b", Some(live), None),
            ("c", Some(live), Some("career")),
            ("d", Some(live), Some(" Health ")),
            ("e", None, Some("family")),
            ("g", None, Some("hobby")),
            ("h", None, Some("romance")),
            ("i", None, Some("kink")),
            ("j", None, None),
            ("k", Some(live), Some("basic_profile")),
            ("l", Some(live), Some("location_culture")),
            ("m", Some(live), Some("education")),
            ("n", Some(live), Some("health")),
            ("o", Some(live), Some("mental_health")),
            ("p", Some(live), Some("\tCareer \n")),
            ("q", None, Some("\u{00a0}career")),
            ("r", Some(live), Some("family")),
            ("s", Some(live), Some("finance")),
        ]
        .into_iter()
        .map(|(c, i, d)| (c.to_string(), i, d.map(str::to_string)))
        .collect();
        assert_eq!(rows, expected);

        let tombstones: Vec<(String, uuid::Uuid)> =
            sqlx::query_as("SELECT kind, id FROM engine.row_deletions ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        let mut moved_or_deleted = ["c", "d", "f", "k", "l", "m", "n", "o", "p", "r", "s"]
            .map(|n| ("memory".to_string(), ids[n]));
        moved_or_deleted.sort_by_key(|t| t.1);
        assert_eq!(tombstones, moved_or_deleted);

        let indexed: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_indexes \
              WHERE schemaname = 'engine' AND indexname = 'companion_memories_extracted_owner_idx')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(indexed, "the owner list has its index");
    }

    /// `0106`: stored image-edit instructions are marked, so the reader of views
    /// passes them over; the new columns start empty and a tombstone may name a
    /// view.
    #[sqlx::test(migrations = false)]
    async fn the_views_migration_marks_stored_image_edit_instructions(pool: PgPool) {
        let before = sqlx::migrate::Migrator {
            migrations: MIGRATOR
                .iter()
                .filter(|m| m.version < 106)
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        before.run(&pool).await.unwrap();

        let user = uuid::Uuid::new_v4();
        let instance = crate::testutil::seed_persona_instance(&pool, user).await;
        let session = crate::testutil::seed_session(&pool, user, instance, false).await;
        let insert = |role: &'static str,
                      metadata: Option<serde_json::Value>,
                      client_msg_id: Option<&'static str>,
                      user_message_id: Option<uuid::Uuid>| {
            sqlx::query_scalar::<_, uuid::Uuid>(
                "INSERT INTO engine.chat_messages \
                     (session_id, role, content, metadata, client_msg_id, user_message_id) \
                 VALUES ($1, $2, 'x', $3, $4, $5) RETURNING id",
            )
            .bind(session)
            .bind(role)
            .bind(metadata)
            .bind(client_msg_id)
            .bind(user_message_id)
            .fetch_one(&pool)
        };
        let picture = insert(
            "assistant",
            Some(serde_json::json!({ "image": {} })),
            None,
            None,
        )
        .await
        .unwrap();
        let quoting = Some(serde_json::json!({ "reply_to_message_id": picture }));
        let edited = Some(serde_json::json!({ "image": { "edit_of": picture } }));
        let drawn = Some(serde_json::json!({ "image": { "subject": "x" } }));

        let a = insert("user", quoting.clone(), None, None).await.unwrap();
        insert("assistant", edited.clone(), None, Some(a))
            .await
            .unwrap();
        let b = insert("user", quoting.clone(), None, None).await.unwrap();
        insert("assistant", drawn, None, Some(b)).await.unwrap();
        let c = insert("user", quoting.clone(), Some("c"), None)
            .await
            .unwrap();
        insert("assistant", edited, None, Some(c)).await.unwrap();
        let d = insert("user", None, None, None).await.unwrap();
        // An instruction whose turn stopped before the picture was stored.
        let e = insert("user", quoting.clone(), None, None).await.unwrap();
        // A quoting line a client sent, not yet answered.
        let f = insert("user", quoting, Some("f"), None).await.unwrap();

        sqlx::query("INSERT INTO engine.user_metadata (user_id) VALUES ($1)")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();

        migrate(&pool).await.unwrap();

        let marked: Vec<uuid::Uuid> = sqlx::query_scalar(
            "SELECT id FROM engine.chat_messages WHERE metadata -> 'image_edit' = 'true'::jsonb",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            std::collections::BTreeSet::from_iter(marked),
            // `b` is answered without `image.edit_of`: a turn that ended in an
            // error row or a text-only fallback.
            std::collections::BTreeSet::from([a, b, e])
        );
        // `f` is a typed quoted reply: it has a client message id.
        for unmarked in [c, f] {
            let keys: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM engine.chat_messages, jsonb_object_keys(metadata) \
                  WHERE id = $1",
            )
            .bind(unmarked)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(keys, 1, "only the quote");
        }
        let kept: String = sqlx::query_scalar(
            "SELECT metadata ->> 'reply_to_message_id' FROM engine.chat_messages WHERE id = $1",
        )
        .bind(a)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(kept, picture.to_string());
        let untouched: bool =
            sqlx::query_scalar("SELECT metadata IS NULL FROM engine.chat_messages WHERE id = $1")
                .bind(d)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(untouched);

        let (read_through, claimed_at, failures): (
            Option<chrono::DateTime<chrono::Utc>>,
            Option<chrono::DateTime<chrono::Utc>>,
            i16,
        ) = sqlx::query_as(
            "SELECT views_read_through, views_claimed_at, views_failures \
               FROM engine.user_metadata WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((read_through, claimed_at, failures), (None, None, 0));

        let tombstone = |kind: &'static str| {
            sqlx::query(
                "INSERT INTO engine.row_deletions (kind, id) VALUES ($1, gen_random_uuid())",
            )
            .bind(kind)
            .execute(&pool)
        };
        for kind in ["view", "memory"] {
            tombstone(kind).await.unwrap();
        }
        for kind in ["episode", "fact"] {
            let refused = tombstone(kind).await;
            assert!(
                matches!(&refused, Err(sqlx::Error::Database(e)) if e.is_check_violation()),
                "{refused:?}"
            );
        }
    }

    /// `0107`: the retired tables and `fact_norm` go, rows and all, and so do
    /// the fact tombstones; a tombstone may no longer name a fact.
    #[sqlx::test(migrations = false)]
    async fn the_retirement_migration_drops_the_tables_and_the_fact_tombstones(pool: PgPool) {
        let before = sqlx::migrate::Migrator {
            migrations: MIGRATOR
                .iter()
                .filter(|m| m.version < 107)
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        before.run(&pool).await.unwrap();

        let user = uuid::Uuid::new_v4();
        let instance = crate::testutil::seed_persona_instance(&pool, user).await;
        sqlx::query(
            "INSERT INTO engine.human_facts \
                 (user_id, content, category, domain, evidence_type, temporality, \
                  persistence, confidence, first_seen_at, last_seen_at) \
             VALUES ($1, 'x', 'other', 'other', 'explicit_self_report', 'unknown', \
                     'unknown', 'unknown', now(), now())",
        )
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO engine.character_insights (instance_id) VALUES ($1)")
            .bind(instance)
            .execute(&pool)
            .await
            .unwrap();

        let tombstone = |kind: &'static str, id: uuid::Uuid| {
            sqlx::query("INSERT INTO engine.row_deletions (kind, id) VALUES ($1, $2)")
                .bind(kind)
                .bind(id)
                .execute(&pool)
        };
        let [a, b, c] = [1, 2, 3].map(uuid::Uuid::from_u128);
        for (kind, id) in [("memory", a), ("fact", b), ("view", c)] {
            tombstone(kind, id).await.unwrap();
        }

        migrate(&pool).await.unwrap();

        for table in [
            "human_insights_events",
            "human_insights_snapshot",
            "human_insights",
            "human_profile_state",
            "human_facts",
            "user_insights_events",
            "user_insights_snapshot",
            "user_insights",
            "character_insights_events",
            "character_insights_snapshot",
            "character_insights",
        ] {
            let gone: bool = sqlx::query_scalar("SELECT to_regclass('engine.' || $1) IS NULL")
                .bind(table)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert!(gone, "engine.{table} must be dropped");
        }
        let gone: bool =
            sqlx::query_scalar("SELECT to_regprocedure('engine.fact_norm(text)') IS NULL")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(gone, "engine.fact_norm must be dropped");

        let leftovers: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM ( \
                 SELECT c.relname::text AS name FROM pg_class c \
                   JOIN pg_namespace n ON n.oid = c.relnamespace \
                  WHERE n.nspname = 'engine' \
                 UNION ALL \
                 SELECT con.conname::text FROM pg_constraint con \
                   JOIN pg_namespace n ON n.oid = con.connamespace \
                  WHERE n.nspname = 'engine') o \
              WHERE name ~ 'human_facts|human_insights|human_profile_state|user_insights|character_insights'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(leftovers.is_empty(), "left behind: {leftovers:?}");

        let tombstones: Vec<(String, uuid::Uuid)> =
            sqlx::query_as("SELECT kind, id FROM engine.row_deletions ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            tombstones,
            [("memory".to_string(), a), ("view".to_string(), c)]
        );

        let refused = tombstone("fact", b).await;
        assert!(
            matches!(&refused, Err(sqlx::Error::Database(e)) if e.is_check_violation()),
            "{refused:?}"
        );
        for kind in ["memory", "view"] {
            tombstone(kind, b).await.unwrap();
        }

        for table in [
            "companion_insights_snapshot",
            "user_erasures",
            "user_views",
            "companion_memories",
        ] {
            let kept: bool = sqlx::query_scalar("SELECT to_regclass('engine.' || $1) IS NOT NULL")
                .bind(table)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert!(kept, "engine.{table} stays");
        }
    }

    /// A history that never reached the floor cannot be folded: its pending
    /// migrations below it no longer exist as files. One on v3.1.3, one that
    /// stopped at v2.5.0, and one from before the first baseline.
    #[sqlx::test(migrations = false)]
    async fn the_presses_floor_column_exists_and_is_null(pool: PgPool) {
        migrate(&pool).await.unwrap();
        let column: (String, String) = sqlx::query_as(
            "SELECT data_type::text, is_nullable::text FROM information_schema.columns \
              WHERE table_schema = 'engine' AND table_name = 'user_metadata' \
                AND column_name = 'views_presses_after'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            column,
            ("timestamp with time zone".to_string(), "YES".to_string())
        );
        let null: bool = sqlx::query_scalar(
            "INSERT INTO engine.user_metadata (user_id) VALUES ($1) \
             RETURNING views_presses_after IS NULL",
        )
        .bind(uuid::Uuid::new_v4())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(null);
    }

    #[sqlx::test(migrations = false)]
    async fn a_history_that_stops_before_the_floor_is_refused_untouched(pool: PgPool) {
        stub_bookkeeping(&pool).await;
        let histories: [Vec<i64>; 3] = [
            collapsed_through(99).collect(),
            collapsed_through(81).collect(),
            (0..=60).collect(),
        ];
        for history in histories {
            sqlx::query("DELETE FROM _sqlx_migrations")
                .execute(&pool)
                .await
                .unwrap();
            fake_history(&pool, history).await;
            let before = bookkeeping(&pool).await;
            let err = migrate(&pool).await.unwrap_err();
            assert!(
                matches!(err, MigrateFailure::PredatesBaseline),
                "got: {err}"
            );
            assert!(err.to_string().contains("v3.1.5"), "{err}");
            assert_eq!(bookkeeping(&pool).await, before, "history untouched");
        }
    }

    /// A failed (dirty) row anywhere in the folded range marks a half-applied
    /// schema; folding it away would erase the marker sqlx itself refuses on.
    #[sqlx::test(migrations = false)]
    async fn a_dirty_folded_row_is_refused_untouched(pool: PgPool) {
        fabricate_v3_1_5(&pool).await;
        sqlx::query("UPDATE _sqlx_migrations SET success = false WHERE version = 90")
            .execute(&pool)
            .await
            .unwrap();
        let before = bookkeeping(&pool).await;
        let err = migrate(&pool).await.unwrap_err();
        assert!(
            matches!(err, MigrateFailure::DirtyHistory(90)),
            "got: {err}"
        );
        assert!(err.to_string().contains("version 90"), "{err}");
        assert_eq!(bookkeeping(&pool).await, before, "history untouched");
        let still_failed: bool =
            sqlx::query_scalar("SELECT NOT success FROM _sqlx_migrations WHERE version = 90")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(still_failed, "the failed row keeps its mark");
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_is_idempotent_after_the_collapse(pool: PgPool) {
        fabricate_v3_1_5(&pool).await;
        migrate(&pool).await.unwrap();
        let first = bookkeeping(&pool).await;
        migrate(&pool).await.unwrap();
        assert_eq!(
            first,
            bookkeeping(&pool).await,
            "second run changes nothing"
        );
    }

    /// Raw sqlx against an existing database is unsupported; the baseline's
    /// own guard aborts before touching anything.
    #[sqlx::test(migrations = "./migrations")]
    async fn baseline_guard_aborts_on_an_existing_database(pool: PgPool) {
        let err = sqlx::raw_sql(BASELINE_SQL)
            .execute(&pool)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("eros-engine migrate"),
            "the guard names the supported entry: {err}"
        );
    }

    /// Every foreign key in `engine` has a valid index whose leading columns
    /// are the key's columns, in order, so deleting the referenced row finds
    /// its dependents by index instead of scanning. A partial index counts
    /// only for a single-column key and only when its predicate is exactly
    /// `<that column> IS NOT NULL`, which the delete's equality lookup implies.
    #[sqlx::test(migrations = "./migrations")]
    async fn every_engine_foreign_key_has_a_leading_index(pool: PgPool) {
        let unindexed: Vec<String> = sqlx::query_scalar(
            "SELECT t.relname || '.' || c.conname \
               FROM pg_constraint c \
               JOIN pg_class t ON t.oid = c.conrelid \
               JOIN pg_namespace n ON n.oid = t.relnamespace \
              WHERE c.contype = 'f' \
                AND n.nspname = 'engine' \
                AND NOT EXISTS ( \
                    SELECT 1 \
                      FROM pg_index i \
                     WHERE i.indrelid = c.conrelid \
                       AND i.indisvalid \
                       AND (i.indpred IS NULL \
                            OR (cardinality(c.conkey) = 1 \
                                AND pg_get_expr(i.indpred, i.indrelid) = \
                                    '(' || (SELECT quote_ident(attname) \
                                              FROM pg_attribute \
                                             WHERE attrelid = c.conrelid \
                                               AND attnum = c.conkey[1]) \
                                        || ' IS NOT NULL)')) \
                       AND i.indnkeyatts >= cardinality(c.conkey) \
                       AND NOT EXISTS ( \
                           SELECT 1 \
                             FROM unnest(c.conkey) WITH ORDINALITY AS k(attnum, pos) \
                            WHERE i.indkey[k.pos - 1] IS DISTINCT FROM k.attnum)) \
              ORDER BY 1",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(
            unindexed.is_empty(),
            "foreign keys with no leading index: {unindexed:?}"
        );
    }
}
