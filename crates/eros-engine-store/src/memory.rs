// SPDX-License-Identifier: AGPL-3.0-only
//! pgvector-backed companion memory layer.
//!
//! Layer selection:
//!   - `MemoryLayer::Profile`      → cross-persona facts about the user
//!     (companion_memories.instance_id IS NULL)
//!   - `MemoryLayer::Relationship` → user × persona conversational memory
//!     (companion_memories.instance_id = persona instance id)

use chrono::{DateTime, Utc};
use eros_engine_core::memory_domain::{known_labels, RecallFilter};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

/// Format an `&[f32]` as the pgvector textual representation, e.g.
/// `"[0.1,0.2,0.3]"`. Bound as `String` and cast with `$N::vector` in SQL.
pub(crate) fn format_vector(values: &[f32]) -> String {
    let mut out = String::with_capacity(values.len() * 8 + 2);
    out.push('[');
    for (i, v) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&v.to_string());
    }
    out.push(']');
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryLayer {
    Profile,
    Relationship,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct MemoryRow {
    pub id: Uuid,
    pub session_id: Uuid,
    pub user_id: Uuid,
    pub instance_id: Option<Uuid>,
    pub content: String,
    /// Optional classifier tag (e.g. `"fact"`, `"preference"`, `"event"`).
    /// `None` for rows written by the raw-turn writer; populated once the
    /// classifier extraction step lands.
    pub category: Option<String>,
    /// Extraction metadata. The engine reads `domain`; the other keys are the
    /// extraction prompt's and are stored as written. `None` for raw-turn
    /// rows.
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
    /// Cosine similarity to the query of the search that returned the row.
    pub similarity: f64,
}

/// An extracted profile-layer row (`instance_id IS NULL`, `category` set), as
/// the memories export reads it.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ProfileMemoryChange {
    pub id: Uuid,
    pub user_id: Uuid,
    pub content: String,
    pub category: String,
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

/// An extracted row of either layer (`category` set), as its owner lists it.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ExtractedMemory {
    pub id: Uuid,
    pub instance_id: Option<Uuid>,
    pub content: String,
    pub category: String,
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

/// The condition a `RecallFilter` puts on a row's stored domain label, read as
/// `memory_domain::normalise` reads it: trimmed of the six ASCII whitespace
/// characters and lower-cased in ASCII only. Every query
/// that uses it binds `$2` = the named labels (NULL = no filter, every row
/// passes), `$3` = whether unlabelled rows pass, `$4` = `known_labels()`.
pub(crate) const RECALL_FILTER_SQL: &str = "($2::text[] IS NULL \
     OR lower(btrim(metadata ->> 'domain', E' \\t\\n\\x0B\\f\\r') COLLATE \"C\") = ANY($2) \
     OR ($3 AND (metadata ->> 'domain' IS NULL \
         OR lower(btrim(metadata ->> 'domain', E' \\t\\n\\x0B\\f\\r') COLLATE \"C\") <> ALL($4))))";

pub struct MemoryRepo<'a> {
    pub pool: &'a PgPool,
}

/// The one INSERT behind `MemoryRepo::upsert` and `upsert_if_live`.
#[allow(clippy::too_many_arguments)] // each arg is a distinct concern
async fn insert<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    layer: MemoryLayer,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Option<Uuid>,
    content: &str,
    embedding: &[f32],
    category: Option<&str>,
    metadata: Option<&serde_json::Value>,
) -> Result<Uuid, sqlx::Error> {
    let resolved_instance = match layer {
        MemoryLayer::Profile => None,
        MemoryLayer::Relationship => instance_id,
    };
    let vec_text = format_vector(embedding);

    sqlx::query_scalar(
        "INSERT INTO engine.companion_memories \
             (session_id, user_id, instance_id, content, embedding, category, metadata) \
         VALUES ($1, $2, $3, $4, $5::vector, $6, $7) RETURNING id",
    )
    .bind(session_id)
    .bind(user_id)
    .bind(resolved_instance)
    .bind(content)
    .bind(vec_text)
    .bind(category)
    .bind(metadata)
    .fetch_one(executor)
    .await
}

impl<'a> MemoryRepo<'a> {
    /// Insert a memory row. For `Profile`, `instance_id` is forced to `None`.
    /// For `Relationship`, the caller MUST pass `Some(instance_id)`.
    /// `category` is an optional classifier tag — pass `None` from
    /// the raw-turn writer; the future extraction step will populate it.
    #[allow(clippy::too_many_arguments)] // each arg is a distinct concern
    pub async fn upsert(
        &self,
        layer: MemoryLayer,
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Option<Uuid>,
        content: &str,
        embedding: &[f32],
        category: Option<&str>,
        metadata: Option<&serde_json::Value>,
    ) -> Result<Uuid, sqlx::Error> {
        insert(
            self.pool,
            layer,
            session_id,
            user_id,
            instance_id,
            content,
            embedding,
            category,
            metadata,
        )
        .await
    }

    /// `upsert`, but only while `live_session_id` is live, checked and written
    /// in one transaction that holds the session row (see
    /// `session_archive::lock_live_session`). `None` = the session is archived
    /// or unknown and nothing was written.
    ///
    /// `live_session_id` is the session whose archive deletes this row, which
    /// is not always the row's own `session_id`: a group turn files its
    /// relationship rows under the group but they belong to each member's
    /// relationship.
    #[allow(clippy::too_many_arguments)] // upsert's arguments plus the session to check
    pub async fn upsert_if_live(
        &self,
        live_session_id: Uuid,
        layer: MemoryLayer,
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Option<Uuid>,
        content: &str,
        embedding: &[f32],
        category: Option<&str>,
        metadata: Option<&serde_json::Value>,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, live_session_id).await? {
            return Ok(None);
        }
        let id = insert(
            &mut *tx,
            layer,
            session_id,
            user_id,
            instance_id,
            content,
            embedding,
            category,
            metadata,
        )
        .await?;
        tx.commit().await?;
        Ok(Some(id))
    }

    /// The highest cosine similarity between `embedding` and the extracted rows
    /// of one layer (`instance_id = None` → profile layer) whose stored domain
    /// label, trimmed and lower-cased, is one of `labels`. `None` when there is
    /// no such row.
    pub async fn nearest_extracted(
        &self,
        user_id: Uuid,
        instance_id: Option<Uuid>,
        labels: &[&str],
        embedding: &[f32],
    ) -> Result<Option<f64>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT max(1 - (embedding <=> $4::vector)) \
             FROM engine.companion_memories \
             WHERE user_id = $1 AND instance_id IS NOT DISTINCT FROM $2 \
               AND category IS NOT NULL \
               AND lower(btrim(metadata ->> 'domain', E' \\t\\n\\x0B\\f\\r')) = ANY($3)",
        )
        .bind(user_id)
        .bind(instance_id)
        .bind(labels)
        .bind(format_vector(embedding))
        .fetch_one(self.pool)
        .await
    }

    /// The contents of the extracted rows of one relationship, newest first.
    /// Every extracted private row is a situation or health row, which the
    /// prompt reads whole, so the read takes no label list.
    pub async fn situation(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
        limit: i64,
    ) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT content FROM engine.companion_memories \
             WHERE user_id = $1 AND instance_id = $2 AND category IS NOT NULL \
             ORDER BY created_at DESC, id DESC \
             LIMIT $3",
        )
        .bind(user_id)
        .bind(instance_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// The contents of the user's shared `limit` rows, newest first. The label
    /// is matched as stored: the scan writes it normalised.
    pub async fn limits(&self, user_id: Uuid, limit: i64) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT content FROM engine.companion_memories \
             WHERE user_id = $1 AND instance_id IS NULL AND category IS NOT NULL \
               AND metadata ->> 'domain' = 'limit' \
             ORDER BY created_at DESC, id DESC \
             LIMIT $2",
        )
        .bind(user_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// Top-K profile-layer rows per category, for rows with `category` set
    /// (i.e. written by the dreaming scan — not raw write_turn
    /// rows). Single SQL using `ROW_NUMBER() OVER (PARTITION BY category
    /// ORDER BY embedding <=> $emb)` so the database picks the per-category
    /// nearest neighbours in one round-trip.
    ///
    /// `limit` rows are left out: the prompt reads them whole (`limits`).
    /// With `only`, a row it does not admit takes no place in its category.
    ///
    /// Result is ordered by `(category ASC, rn ASC)`, so callers can group
    /// by streaming through the vector — no hash needed to preserve
    /// per-category proximity ordering.
    pub async fn search_profile_grouped(
        &self,
        user_id: Uuid,
        query_embedding: &[f32],
        k_per_category: i32,
        only: Option<&RecallFilter>,
    ) -> Result<Vec<MemoryRow>, sqlx::Error> {
        let vec_text = format_vector(query_embedding);
        sqlx::query_as::<_, MemoryRow>(&format!(
            "SELECT id, session_id, user_id, instance_id, content, category, metadata, created_at, \
                    similarity \
             FROM ( \
                 SELECT id, session_id, user_id, instance_id, content, category, metadata, \
                        created_at, 1 - (embedding <=> $5::vector) AS similarity, \
                        ROW_NUMBER() OVER ( \
                            PARTITION BY category \
                            ORDER BY embedding <=> $5::vector \
                        ) AS rn \
                 FROM engine.companion_memories \
                 WHERE user_id = $1 \
                   AND instance_id IS NULL \
                   AND category IS NOT NULL \
                   AND metadata ->> 'domain' IS DISTINCT FROM 'limit' \
                   AND {RECALL_FILTER_SQL} \
             ) ranked \
             WHERE rn <= $6 \
             ORDER BY category, rn",
        ))
        .bind(user_id)
        .bind(only.map(|f| f.named.as_slice()))
        .bind(only.is_some_and(|f| f.unlabelled))
        .bind(known_labels())
        .bind(vec_text)
        .bind(k_per_category as i64)
        .fetch_all(self.pool)
        .await
    }

    /// The profile-layer rows with `category` set, in one ranking: nearest
    /// first, whatever their category (spec 2026-12-22-memory-recall-cleanup-
    /// design.md §4). Rows whose `metadata.domain` is in `withheld_domains`
    /// (lower case) sort behind all others, so they take none of the `limit`
    /// places another row could have, and a user whose rows are all withheld
    /// still reads as one who has rows. The caller drops them. `limit` rows
    /// are left out: the prompt reads them whole (`limits`). With `only`, a row
    /// it does not admit is not ranked at all.
    ///
    /// Exact: see `search`.
    pub async fn search_profile_ranked(
        &self,
        user_id: Uuid,
        query_embedding: &[f32],
        withheld_domains: &[&str],
        limit: i32,
        only: Option<&RecallFilter>,
    ) -> Result<Vec<MemoryRow>, sqlx::Error> {
        sqlx::query_as::<_, MemoryRow>(&format!(
            "WITH owned AS MATERIALIZED ( \
                 SELECT id, session_id, user_id, instance_id, content, category, metadata, \
                        created_at, embedding <=> $5::vector AS distance, \
                        COALESCE(lower(btrim(metadata ->> 'domain', E' \\t\\n\\x0B\\f\\r') COLLATE \"C\") = ANY($6), \
                                 false) AS withheld \
                 FROM engine.companion_memories \
                 WHERE user_id = $1 AND instance_id IS NULL AND category IS NOT NULL \
                   AND metadata ->> 'domain' IS DISTINCT FROM 'limit' \
                   AND {RECALL_FILTER_SQL} \
             ) \
             SELECT id, session_id, user_id, instance_id, content, category, metadata, created_at, \
                    1 - distance AS similarity \
             FROM owned \
             ORDER BY withheld, distance \
             LIMIT $7",
        ))
        .bind(user_id)
        .bind(only.map(|f| f.named.as_slice()))
        .bind(only.is_some_and(|f| f.unlabelled))
        .bind(known_labels())
        .bind(format_vector(query_embedding))
        .bind(withheld_domains)
        .bind(i64::from(limit))
        .fetch_all(self.pool)
        .await
    }

    /// Whether the user has a row the profile-layer searches would consider
    /// without a `RecallFilter`: shared, extracted and not a `limit`.
    pub async fn has_profile_rows(&self, user_id: Uuid) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS ( \
                 SELECT 1 FROM engine.companion_memories \
                 WHERE user_id = $1 AND instance_id IS NULL AND category IS NOT NULL \
                   AND metadata ->> 'domain' IS DISTINCT FROM 'limit' \
             )",
        )
        .bind(user_id)
        .fetch_one(self.pool)
        .await
    }

    /// Extracted profile-layer rows created strictly after the keyset cursor
    /// `(since, after_id)`, in `(created_at, id)` order. The row-value
    /// comparison is what keeps rows sharing one timestamp from being skipped
    /// or repeated across a page boundary. Uses
    /// `companion_memories_profile_created_idx` (0074).
    pub async fn list_profile_changes(
        &self,
        since: DateTime<Utc>,
        after_id: Uuid,
        limit: i64,
    ) -> Result<Vec<ProfileMemoryChange>, sqlx::Error> {
        sqlx::query_as::<_, ProfileMemoryChange>(
            "SELECT id, user_id, content, category, metadata, created_at \
             FROM engine.companion_memories \
             WHERE instance_id IS NULL AND category IS NOT NULL \
               AND (created_at, id) > ($1, $2) \
             ORDER BY created_at, id \
             LIMIT $3",
        )
        .bind(since)
        .bind(after_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// The user's extracted memories of both layers, newest first, strictly
    /// before the `before` keyset tuple when given. `created_at` never
    /// changes, so pages are stable.
    pub async fn list_extracted_owned(
        &self,
        user_id: Uuid,
        before: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<ExtractedMemory>, sqlx::Error> {
        let (at, id) = before.unzip();
        sqlx::query_as::<_, ExtractedMemory>(
            "SELECT id, instance_id, content, category, metadata, created_at \
             FROM engine.companion_memories \
             WHERE user_id = $1 AND category IS NOT NULL \
               AND ($2::timestamptz IS NULL OR (created_at, id) < ($2, $3)) \
             ORDER BY created_at DESC, id DESC \
             LIMIT $4",
        )
        .bind(user_id)
        .bind(at)
        .bind(id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// The user's newest shared memories in `only`'s domains, limits left out.
    pub async fn recent_shared(
        &self,
        user_id: Uuid,
        only: &RecallFilter,
        limit: i64,
    ) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(&format!(
            "SELECT content FROM engine.companion_memories \
             WHERE user_id = $1 AND instance_id IS NULL AND category IS NOT NULL \
               AND metadata ->> 'domain' IS DISTINCT FROM 'limit' \
               AND {RECALL_FILTER_SQL} \
             ORDER BY created_at DESC, id DESC LIMIT $5",
        ))
        .bind(user_id)
        .bind(only.named.as_slice())
        .bind(only.unlabelled)
        .bind(known_labels())
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// Delete one of the user's extracted memories, of either layer, and
    /// record its tombstone, in one transaction (spec 2026-11-10-row-deletion
    /// §3.2). A shared one takes the user's bio with it. `false` when the user has no such row: a raw-turn row is not
    /// deletable here.
    pub async fn delete_extracted_owned(
        &self,
        user_id: Uuid,
        memory_id: Uuid,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        // Before the memory, in the order an erasure takes the two.
        sqlx::query("SELECT 1 FROM engine.user_metadata WHERE user_id = $1 FOR UPDATE")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        let shared: Option<bool> = sqlx::query_scalar(
            "DELETE FROM engine.companion_memories \
             WHERE id = $1 AND user_id = $2 AND category IS NOT NULL \
             RETURNING instance_id IS NULL",
        )
        .bind(memory_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(shared) = shared else {
            tx.rollback().await?;
            return Ok(false);
        };
        if shared {
            crate::user_bio::clear_in_tx(&mut tx, user_id).await?;
        }
        crate::row_deletion::RowDeletionRepo::insert_in_tx(
            &mut tx,
            crate::row_deletion::KIND_MEMORY,
            memory_id,
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Cosine-distance nearest-neighbour search over the raw lines of one
    /// relationship: the extracted rows there are read by `situation`.
    ///
    /// The ranking is exact over the owner's rows: the materialized CTE
    /// filters by owner before anything is sorted. A distance order directly
    /// on the table lets the planner take the IVFFlat index, which picks its
    /// lists first and can then miss an owner's rows.
    pub async fn search(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
        query_embedding: &[f32],
        k: i32,
    ) -> Result<Vec<MemoryRow>, sqlx::Error> {
        sqlx::query_as::<_, MemoryRow>(
            "WITH owned AS MATERIALIZED ( \
                 SELECT id, session_id, user_id, instance_id, content, category, metadata, \
                        created_at, embedding <=> $4::vector AS distance \
                 FROM engine.companion_memories \
                 WHERE user_id = $1 AND instance_id = $2 \
                   AND content NOT LIKE $3 \
                   AND category IS NULL \
             ) \
             SELECT id, session_id, user_id, instance_id, content, category, metadata, \
                    created_at, 1 - distance AS similarity \
             FROM owned \
             ORDER BY distance \
             LIMIT $5",
        )
        .bind(user_id)
        .bind(instance_id)
        .bind("%\nAI：%") // #113: exclude legacy "用户：…\nAI：…" transcript rows
        .bind(format_vector(query_embedding))
        .bind(i64::from(k))
        .fetch_all(self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{seed_persona_instance, seed_session};

    fn unit_embedding(seed: usize) -> Vec<f32> {
        // Generate a deterministic 512-dim vector with a single hot index.
        let mut v = vec![0.0_f32; 512];
        v[seed % 512] = 1.0;
        v
    }

    async fn make_session(pool: &PgPool, user_id: Uuid, instance_id: Option<Uuid>) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_then_retrieve(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;

        let emb = unit_embedding(7);
        let id = repo
            .upsert(
                MemoryLayer::Relationship,
                session_id,
                user_id,
                Some(instance_id),
                "user lives in shanghai",
                &emb,
                None,
                None,
            )
            .await
            .unwrap();

        // Search with the same embedding → that row should come back first.
        let hits = repo.search(user_id, instance_id, &emb, 5).await.unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].id, id);
        assert_eq!(hits[0].content, "user lives in shanghai");
    }

    /// Few rows of one user among many of others, on a planner that takes the
    /// IVFFlat index wherever it can order by it. With the default
    /// `ivfflat.probes` that looks through one list and misses some of them.
    #[sqlx::test(migrations = "./migrations")]
    async fn every_search_ranks_exactly_over_the_owners_rows(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let other = Uuid::new_v4();
        let other_session = make_session(&pool, other, None).await;
        sqlx::query(
            "INSERT INTO engine.companion_memories (session_id, user_id, content, embedding, category) \
             SELECT $1, $2, 'other ' || n, \
                    (SELECT array_agg(random() - 0.5 + n * 0 + d * 0) \
                       FROM generate_series(1, 512) d)::real[]::vector, 'fact' \
               FROM generate_series(1, 5000) n",
        )
        .bind(other_session)
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
        let repo = MemoryRepo { pool: &pool };
        for i in 0..10 {
            for (layer, category) in [
                (MemoryLayer::Profile, Some("fact")),
                (MemoryLayer::Relationship, None),
            ] {
                repo.upsert(
                    layer,
                    session_id,
                    user_id,
                    Some(instance_id),
                    &format!("own {i}"),
                    &unit_embedding(40 * i),
                    category,
                    None,
                )
                .await
                .unwrap();
            }
        }
        sqlx::raw_sql(
            "REINDEX INDEX engine.idx_memories_embedding; ANALYZE engine.companion_memories",
        )
        .execute(&pool)
        .await
        .unwrap();

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_with(
                (*pool.connect_options())
                    .clone()
                    .options([("enable_sort", "off")]),
            )
            .await
            .unwrap();
        let repo = MemoryRepo { pool: &pool };
        let q = unit_embedding(80);
        for hits in [
            repo.search(user_id, instance_id, &q, 10).await.unwrap(),
            repo.search_profile_ranked(user_id, &q, &[], 10, None)
                .await
                .unwrap(),
        ] {
            assert_eq!(hits.len(), 10);
            assert_eq!(hits[0].content, "own 2");
            assert!((hits[0].similarity - 1.0).abs() < 1e-6);
            assert!(hits[1].similarity.abs() < 1e-6);
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn cosine_search_picks_nearest_neighbour(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;

        let target_id = repo
            .upsert(
                MemoryLayer::Relationship,
                session_id,
                user_id,
                Some(instance_id),
                "target",
                &unit_embedding(42),
                None,
                None,
            )
            .await
            .unwrap();
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "decoy a",
            &unit_embedding(100),
            None,
            None,
        )
        .await
        .unwrap();
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "decoy b",
            &unit_embedding(200),
            None,
            None,
        )
        .await
        .unwrap();

        let hits = repo
            .search(user_id, instance_id, &unit_embedding(42), 1)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, target_id);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn relationship_search_excludes_legacy_transcript_rows(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;

        // Legacy verbatim turn (contains "\nAI："). It is the NEAREST neighbour
        // to the query (same seed), so if the filter ran after LIMIT it would
        // occupy the only slot and the search would return nothing.
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "用户：你好\nAI：我看着你，轻声说。",
            &unit_embedding(7),
            None,
            None,
        )
        .await
        .unwrap();
        // New user-only row, FARTHER from the query.
        let clean_id = repo
            .upsert(
                MemoryLayer::Relationship,
                session_id,
                user_id,
                Some(instance_id),
                "用户：你好",
                &unit_embedding(8),
                None,
                None,
            )
            .await
            .unwrap();

        let hits = repo
            .search(user_id, instance_id, &unit_embedding(7), 1)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1, "filter must run before LIMIT");
        assert_eq!(
            hits[0].id, clean_id,
            "legacy transcript row must be excluded"
        );
        assert!(!hits[0].content.contains("\nAI："));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_profile_grouped_picks_top_k_per_category(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let session_id = make_session(&pool, user_id, None).await;

        // Three categories with varying counts and embedding distances.
        // Within each category, the lower seed = nearer to query seed=10.
        let inserts: &[(&str, usize)] = &[
            ("fact", 10),        // nearest
            ("fact", 50),        // mid
            ("fact", 100),       // far
            ("preference", 10),  // nearest
            ("preference", 200), // far
            ("event", 10),       // single
            ("emotion", 300),    // category exists but far
        ];
        for (cat, seed) in inserts {
            repo.upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                &format!("{cat}-{seed}"),
                &unit_embedding(*seed),
                Some(cat),
                None,
            )
            .await
            .unwrap();
        }
        // An uncategorised row that should be excluded entirely.
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "raw-untagged",
            &unit_embedding(10),
            None,
            None,
        )
        .await
        .unwrap();

        let rows = repo
            .search_profile_grouped(user_id, &unit_embedding(10), 2, None)
            .await
            .unwrap();

        // 2 fact + 2 preference + 1 event + 1 emotion = 6.
        assert_eq!(rows.len(), 6);
        for r in &rows {
            assert!(r.category.is_some());
            assert_ne!(r.content, "raw-untagged");
        }

        // Group by category, preserving SQL order.
        let mut by_cat: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for r in &rows {
            by_cat
                .entry(r.category.clone().unwrap())
                .or_default()
                .push(r.content.clone());
        }
        // Top-2 per category — fact/preference saturate, event/emotion truncate to 1.
        assert_eq!(by_cat.get("fact").map(Vec::len), Some(2));
        assert_eq!(by_cat.get("preference").map(Vec::len), Some(2));
        assert_eq!(by_cat.get("event").map(Vec::len), Some(1));
        assert_eq!(by_cat.get("emotion").map(Vec::len), Some(1));

        // Within fact: the seed=10 row (cosine distance 0) must come first.
        assert_eq!(by_cat["fact"][0], "fact-10");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn category_roundtrips_through_search(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;

        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "tagged",
            &unit_embedding(33),
            Some("preference"),
            None,
        )
        .await
        .unwrap();
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "untagged",
            &unit_embedding(34),
            None,
            None,
        )
        .await
        .unwrap();

        let hits = repo
            .search_profile_ranked(user_id, &unit_embedding(33), &[], 10, None)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].content, "tagged");
        assert_eq!(hits[0].category.as_deref(), Some("preference"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn profile_layer_isolates_from_relationship(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;

        // Profile-layer write has instance_id forced to NULL.
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            Some(instance_id), // ignored
            "profile fact",
            &unit_embedding(11),
            Some("fact"),
            None,
        )
        .await
        .unwrap();
        // Relationship-layer write keeps the instance_id.
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "relationship fact",
            &unit_embedding(11),
            None,
            None,
        )
        .await
        .unwrap();

        let profile_hits = repo
            .search_profile_ranked(user_id, &unit_embedding(11), &[], 10, None)
            .await
            .unwrap();
        assert_eq!(profile_hits.len(), 1);
        assert_eq!(profile_hits[0].content, "profile fact");
        assert_eq!(profile_hits[0].instance_id, None);

        let rel_hits = repo
            .search(user_id, instance_id, &unit_embedding(11), 10)
            .await
            .unwrap();
        assert_eq!(rel_hits.len(), 1);
        assert_eq!(rel_hits[0].content, "relationship fact");
    }

    /// The session checked is `live_session_id`, not the row's `session_id`:
    /// a group's relationship row is filed under the group but dies with the
    /// member's relationship, so here the row's session stays live and only
    /// the checked one is archived.
    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_if_live_writes_nothing_for_an_archived_session(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let row_session = seed_session(&pool, user_id, instance_id, false).await;
        let archived = seed_session(&pool, user_id, instance_id, true).await;

        let written = repo
            .upsert_if_live(
                archived,
                MemoryLayer::Relationship,
                row_session,
                user_id,
                Some(instance_id),
                "user lives in shanghai",
                &unit_embedding(7),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(written, None, "an archived session is skipped");

        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.companion_memories WHERE user_id = $1")
                .bind(user_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0, "nothing is written for an archived session");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_if_live_writes_nothing_for_an_erased_user(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, false).await;
        crate::testutil::seed_erasure(&pool, user_id).await;

        let written = repo
            .upsert_if_live(
                session_id,
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                "user lives in shanghai",
                &unit_embedding(7),
                Some("fact"),
                None,
            )
            .await
            .unwrap();
        assert_eq!(written, None, "an erased user's session is not live");

        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.companion_memories WHERE user_id = $1")
                .bind(user_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0, "nothing is written for an erased user");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_if_live_writes_what_upsert_writes_on_a_live_session(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, false).await;
        let meta = serde_json::json!({ "confidence": "high" });

        let id = repo
            .upsert_if_live(
                session_id,
                MemoryLayer::Relationship,
                session_id,
                user_id,
                Some(instance_id),
                "user lives in shanghai",
                &unit_embedding(7),
                Some("fact"),
                Some(&meta),
            )
            .await
            .unwrap()
            .expect("a live session is written");

        let row: MemoryRow = sqlx::query_as(
            "SELECT id, session_id, user_id, instance_id, content, category, metadata, created_at, 0::float8 AS similarity \
             FROM engine.companion_memories WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (
                row.session_id,
                row.user_id,
                row.instance_id,
                row.content.as_str(),
                row.category.as_deref(),
                row.metadata,
            ),
            (
                session_id,
                user_id,
                Some(instance_id),
                "user lives in shanghai",
                Some("fact"),
                Some(meta),
            )
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_roundtrips_metadata_and_defaults_to_null(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let session_id = make_session(&pool, user_id, None).await;

        let meta = serde_json::json!({
            "domain": "career",
            "evidence_type": "explicit_statement",
            "temporality": "current",
            "persistence": "ongoing",
            "confidence": "high"
        });
        let with_meta = repo
            .upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                "用户目前正在找工作",
                &unit_embedding(1),
                Some("fact"),
                Some(&meta),
            )
            .await
            .unwrap();
        let without_meta = repo
            .upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                "用户喜欢咖啡",
                &unit_embedding(2),
                Some("preference"),
                None,
            )
            .await
            .unwrap();

        let rows: Vec<(Uuid, Option<serde_json::Value>)> = sqlx::query_as(
            "SELECT id, metadata FROM engine.companion_memories WHERE user_id = $1 ORDER BY created_at",
        )
        .bind(user_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, with_meta);
        assert_eq!(rows[0].1, Some(meta));
        assert_eq!(rows[1].0, without_meta);
        assert_eq!(rows[1].1, None, "no metadata ⇒ NULL column");

        // MemoryRow surfaces the column through the search path too.
        let hits = repo
            .search_profile_ranked(user_id, &unit_embedding(1), &[], 1, None)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].metadata.is_some());
    }

    // ── The owner's list and delete (spec 2026-11-10-row-deletion) ──

    #[sqlx::test(migrations = "./migrations")]
    async fn extracted_memories_of_both_layers_list_and_delete_for_their_owner_only(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let (user, other) = (Uuid::new_v4(), Uuid::new_v4());
        let instance_id = seed_persona_instance(&pool, user).await;
        let session_id = make_session(&pool, user, Some(instance_id)).await;
        let other_session = make_session(&pool, other, None).await;
        let profile = |content: &'static str, category: Option<&'static str>| {
            let repo = MemoryRepo { pool: &pool };
            async move {
                repo.upsert(
                    MemoryLayer::Profile,
                    session_id,
                    user,
                    None,
                    content,
                    &unit_embedding(1),
                    category,
                    None,
                )
                .await
                .unwrap()
            }
        };
        let older = profile("养了一只猫", Some("fact")).await;
        let newer = profile("喜欢爬山", Some("preference")).await;
        let raw = profile("我昨天去爬山了", None).await;
        let relationship = repo
            .upsert(
                MemoryLayer::Relationship,
                session_id,
                user,
                Some(instance_id),
                "用户：我们第一次聊天",
                &unit_embedding(2),
                Some("event"),
                None,
            )
            .await
            .unwrap();
        let relationship_raw = repo
            .upsert(
                MemoryLayer::Relationship,
                session_id,
                user,
                Some(instance_id),
                "用户：今天下雨了",
                &unit_embedding(2),
                None,
                None,
            )
            .await
            .unwrap();
        let theirs = repo
            .upsert(
                MemoryLayer::Profile,
                other_session,
                other,
                None,
                "别人的事",
                &unit_embedding(3),
                Some("fact"),
                None,
            )
            .await
            .unwrap();
        sqlx::query("UPDATE engine.companion_memories SET created_at = now() - interval '1 hour' WHERE id = $1")
            .bind(older)
            .execute(&pool)
            .await
            .unwrap();

        // The relationship's row is the newest of the three.
        sqlx::query("UPDATE engine.companion_memories SET created_at = now() + interval '1 hour' WHERE id = $1")
            .bind(relationship)
            .execute(&pool)
            .await
            .unwrap();

        let page = repo.list_extracted_owned(user, None, 1).await.unwrap();
        assert_eq!(
            page.iter()
                .map(|m| (m.id, m.instance_id))
                .collect::<Vec<_>>(),
            vec![(relationship, Some(instance_id))]
        );
        let last = page.last().unwrap();
        let rest = repo
            .list_extracted_owned(user, Some((last.created_at, last.id)), 10)
            .await
            .unwrap();
        assert_eq!(
            rest.iter()
                .map(|m| (m.id, m.instance_id))
                .collect::<Vec<_>>(),
            vec![(newer, None), (older, None)],
            "only extracted rows, the owner's"
        );

        for refused in [raw, relationship_raw, theirs] {
            assert!(!repo.delete_extracted_owned(user, refused).await.unwrap());
        }
        for deleted in [relationship, newer] {
            assert!(repo.delete_extracted_owned(user, deleted).await.unwrap());
            assert!(!repo.delete_extracted_owned(user, deleted).await.unwrap());
        }
        let tombs: Vec<(String, Uuid)> =
            sqlx::query_as("SELECT kind, id FROM engine.row_deletions ORDER BY deleted_at")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            tombs,
            vec![
                ("memory".to_string(), relationship),
                ("memory".to_string(), newer)
            ]
        );
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.companion_memories")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 4);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_memory_with_a_tombstone_already_can_be_deleted_by_its_owner(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user).await;
        let session_id = make_session(&pool, user, Some(instance_id)).await;
        let repo = MemoryRepo { pool: &pool };
        let id = repo
            .upsert(
                MemoryLayer::Relationship,
                session_id,
                user,
                Some(instance_id),
                "喜欢爬山",
                &unit_embedding(1),
                Some("preference"),
                None,
            )
            .await
            .unwrap();
        sqlx::query("INSERT INTO engine.row_deletions (kind, id) VALUES ('memory', $1)")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();

        assert!(repo.delete_extracted_owned(user, id).await.unwrap());

        let left: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.companion_memories WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(left, 0);
        let tombs: Vec<(String, Uuid)> =
            sqlx::query_as("SELECT kind, id FROM engine.row_deletions")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(tombs, vec![("memory".to_string(), id)]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn nearest_extracted_reads_one_layer_and_the_given_labels(pool: PgPool) {
        use eros_engine_core::memory_domain::Domain;

        let repo = MemoryRepo { pool: &pool };
        let user = Uuid::new_v4();
        let a = seed_persona_instance(&pool, user).await;
        let b = seed_persona_instance(&pool, user).await;
        let session = make_session(&pool, user, Some(a)).await;
        for (instance, seed, label) in [
            (Some(a), 0, Some("career")),
            (Some(a), 1, None),
            (Some(b), 1, Some("circumstance")),
            (None, 2, Some("limit")),
            (None, 3, Some("everyday")),
            (Some(a), 4, Some("\u{0C}health")),
        ] {
            let layer = match instance {
                Some(_) => MemoryLayer::Relationship,
                None => MemoryLayer::Profile,
            };
            let metadata = label.map(|l| serde_json::json!({ "domain": l }));
            repo.upsert(
                layer,
                session,
                user,
                instance,
                "row",
                &unit_embedding(seed),
                label.map(|_| "fact"),
                metadata.as_ref(),
            )
            .await
            .unwrap();
        }
        let nearest = |user: Uuid, instance, labels: &'static [&'static str], seed| {
            let repo = MemoryRepo { pool: &pool };
            async move {
                repo.nearest_extracted(user, instance, labels, &unit_embedding(seed))
                    .await
                    .unwrap()
            }
        };
        let circumstance = Domain::Circumstance.labels();

        let old_label = nearest(user, Some(a), circumstance, 0).await;
        assert!(old_label.unwrap() > 0.99, "{old_label:?}");
        let other_rows = nearest(user, Some(a), circumstance, 1).await;
        assert!(other_rows.unwrap() < 0.01, "{other_rows:?}");
        let padded = nearest(user, Some(a), Domain::Health.labels(), 4).await;
        assert!(padded.unwrap() > 0.99, "{padded:?}");
        let shared = nearest(user, None, &["limit"], 2).await;
        assert!(shared.unwrap() > 0.99, "{shared:?}");
        let other_domain = nearest(user, None, &["limit"], 3).await;
        assert!(other_domain.unwrap() < 0.01, "{other_domain:?}");
        assert_eq!(nearest(Uuid::new_v4(), None, &["limit"], 2).await, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn situation_reads_the_instances_extracted_rows_newest_first(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user = Uuid::new_v4();
        let other = Uuid::new_v4();
        let a = seed_persona_instance(&pool, user).await;
        let b = seed_persona_instance(&pool, user).await;
        let theirs = seed_persona_instance(&pool, other).await;
        let session = make_session(&pool, user, Some(a)).await;
        for (owner, instance, content, category, hour) in [
            (user, Some(a), "career", Some("fact"), 10),
            (user, Some(a), "health", Some("fact"), 11),
            (user, Some(a), "circumstance", Some("fact"), 12),
            (user, Some(a), "raw", None, 13),
            (user, Some(b), "of b", Some("fact"), 14),
            (user, None, "shared", Some("fact"), 15),
            (other, Some(theirs), "theirs", Some("fact"), 16),
            (other, Some(a), "their row under a", Some("fact"), 17),
        ] {
            let layer = match instance {
                Some(_) => MemoryLayer::Relationship,
                None => MemoryLayer::Profile,
            };
            let id = repo
                .upsert(
                    layer,
                    session,
                    owner,
                    instance,
                    content,
                    &unit_embedding(1),
                    category,
                    None,
                )
                .await
                .unwrap();
            sqlx::query("UPDATE engine.companion_memories SET created_at = $2 WHERE id = $1")
                .bind(id)
                .bind(
                    format!("2026-10-01T{hour}:00:00Z")
                        .parse::<DateTime<Utc>>()
                        .unwrap(),
                )
                .execute(&pool)
                .await
                .unwrap();
        }

        assert_eq!(
            repo.situation(user, a, 10).await.unwrap(),
            ["circumstance", "health", "career"]
        );
        assert_eq!(
            repo.situation(user, a, 2).await.unwrap(),
            ["circumstance", "health"]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_relationship_search_returns_raw_lines_only(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = make_session(&pool, user, Some(instance)).await;
        for (content, category) in [("raw line", None), ("extracted", Some("fact"))] {
            repo.upsert(
                MemoryLayer::Relationship,
                session,
                user,
                Some(instance),
                content,
                &unit_embedding(5),
                category,
                None,
            )
            .await
            .unwrap();
        }
        let hits = repo
            .search(user, instance, &unit_embedding(5), 10)
            .await
            .unwrap();
        let contents: Vec<&str> = hits.iter().map(|r| r.content.as_str()).collect();
        assert_eq!(contents, ["raw line"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn limits_reads_the_users_shared_limit_rows_newest_first(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user = Uuid::new_v4();
        let other = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let session = make_session(&pool, user, Some(instance)).await;
        for (owner, instance, content, domain, hour) in [
            (user, None, "older limit", Some("limit"), 10),
            (user, None, "newer limit", Some("limit"), 11),
            (user, None, "everyday", Some("everyday"), 12),
            (user, None, "raw", None, 13),
            (user, Some(instance), "private", Some("limit"), 14),
            (other, None, "theirs", Some("limit"), 15),
            (user, None, "raw limit", Some("limit"), 16),
        ] {
            let layer = match instance {
                Some(_) => MemoryLayer::Relationship,
                None => MemoryLayer::Profile,
            };
            let metadata = domain.map(|d| serde_json::json!({ "domain": d }));
            let id = repo
                .upsert(
                    layer,
                    session,
                    owner,
                    instance,
                    content,
                    &unit_embedding(1),
                    domain
                        .filter(|_| !content.starts_with("raw"))
                        .map(|_| "preference"),
                    metadata.as_ref(),
                )
                .await
                .unwrap();
            sqlx::query("UPDATE engine.companion_memories SET created_at = $2 WHERE id = $1")
                .bind(id)
                .bind(
                    format!("2026-10-01T{hour}:00:00Z")
                        .parse::<DateTime<Utc>>()
                        .unwrap(),
                )
                .execute(&pool)
                .await
                .unwrap();
        }

        assert_eq!(
            repo.limits(user, 10).await.unwrap(),
            ["newer limit", "older limit"]
        );
        assert_eq!(repo.limits(user, 1).await.unwrap(), ["newer limit"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_shared_searches_leave_limit_rows_out(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let user = Uuid::new_v4();
        let session = make_session(&pool, user, None).await;
        let mut near = unit_embedding(1);
        near[2] = 0.5;
        let mut far = unit_embedding(1);
        far[2] = 2.0;
        for (content, domain, embedding) in [
            ("limit", Some("limit"), unit_embedding(1)),
            ("everyday", Some("everyday"), near),
            ("unlabelled", None, far),
        ] {
            let metadata = domain.map(|d| serde_json::json!({ "domain": d }));
            repo.upsert(
                MemoryLayer::Profile,
                session,
                user,
                None,
                content,
                &embedding,
                Some("preference"),
                metadata.as_ref(),
            )
            .await
            .unwrap();
        }

        let ranked = repo
            .search_profile_ranked(user, &unit_embedding(1), &[], 10, None)
            .await
            .unwrap();
        let grouped = repo
            .search_profile_grouped(user, &unit_embedding(1), 10, None)
            .await
            .unwrap();
        for rows in [ranked, grouped] {
            let contents: Vec<&str> = rows.iter().map(|r| r.content.as_str()).collect();
            assert_eq!(contents, ["everyday", "unlabelled"]);
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_recall_filter_admits_only_its_domains_rows(pool: PgPool) {
        use eros_engine_core::memory_domain::{recall_filter, Domain::*};

        let repo = MemoryRepo { pool: &pool };
        let user = Uuid::new_v4();
        let session = make_session(&pool, user, None).await;
        for (seed, (content, domain)) in [
            ("hobby", Some("hobby")),
            ("padded hobby", Some(" Hobby ")),
            ("romance", Some("romance")),
            ("other", Some("other")),
            ("unlabelled", None),
            ("weather", Some("weather")),
            ("kink", Some("kink")),
            ("career", Some("career")),
            ("limit", Some("limit")),
            ("kelvin", Some("\u{212A}INK")),
        ]
        .into_iter()
        .enumerate()
        {
            let metadata = domain.map(|d| serde_json::json!({ "domain": d }));
            repo.upsert(
                MemoryLayer::Profile,
                session,
                user,
                None,
                content,
                &unit_embedding(seed),
                Some("preference"),
                metadata.as_ref(),
            )
            .await
            .unwrap();
        }

        let sorted = |rows: Vec<MemoryRow>| {
            let mut contents: Vec<String> = rows.into_iter().map(|r| r.content).collect();
            contents.sort();
            contents
        };
        let cases = [
            (
                None,
                vec![
                    "career",
                    "hobby",
                    "kelvin",
                    "kink",
                    "other",
                    "padded hobby",
                    "romance",
                    "unlabelled",
                    "weather",
                ],
            ),
            (
                Some(recall_filter(&[Everyday])),
                vec!["hobby", "padded hobby"],
            ),
            (
                Some(recall_filter(&[Other])),
                vec!["kelvin", "other", "unlabelled", "weather"],
            ),
            (
                Some(recall_filter(&[Romance, Other])),
                vec!["kelvin", "other", "romance", "unlabelled", "weather"],
            ),
            (Some(recall_filter(&[])), vec![]),
        ];
        for (only, want) in cases {
            let q = unit_embedding(0);
            let ranked = repo
                .search_profile_ranked(user, &q, &[], 50, only.as_ref())
                .await
                .unwrap();
            let grouped = repo
                .search_profile_grouped(user, &q, 50, only.as_ref())
                .await
                .unwrap();
            assert_eq!(sorted(ranked), want, "ranked {only:?}");
            assert_eq!(sorted(grouped), want, "grouped {only:?}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_filtered_row_takes_no_place(pool: PgPool) {
        use eros_engine_core::memory_domain::{recall_filter, Domain};

        let repo = MemoryRepo { pool: &pool };
        let user = Uuid::new_v4();
        let session = make_session(&pool, user, None).await;
        let mut near = unit_embedding(1);
        near[2] = 0.5;
        let mut far = unit_embedding(1);
        far[2] = 2.0;
        for (content, domain, embedding) in [
            ("nearest romance", "romance", unit_embedding(1)),
            ("near romance", "romance", near),
            ("hobby", "hobby", far),
        ] {
            repo.upsert(
                MemoryLayer::Profile,
                session,
                user,
                None,
                content,
                &embedding,
                Some("fact"),
                Some(&serde_json::json!({ "domain": domain })),
            )
            .await
            .unwrap();
        }

        let only = recall_filter(&[Domain::Everyday]);
        let q = unit_embedding(1);
        let grouped = repo
            .search_profile_grouped(user, &q, 1, Some(&only))
            .await
            .unwrap();
        let ranked = repo
            .search_profile_ranked(user, &q, &[], 1, Some(&only))
            .await
            .unwrap();
        for rows in [grouped, ranked] {
            let contents: Vec<&str> = rows.iter().map(|r| r.content.as_str()).collect();
            assert_eq!(contents, ["hobby"]);
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn has_profile_rows_counts_shared_extracted_rows_but_limits(pool: PgPool) {
        let repo = MemoryRepo { pool: &pool };
        let instance = seed_persona_instance(&pool, Uuid::new_v4()).await;
        // (private, category, domain, expected)
        let cases = [
            (None, Some("fact"), Some("kink"), true),
            (None, Some("fact"), None, true),
            (None, Some("fact"), Some("limit"), false),
            (Some(instance), Some("fact"), Some("everyday"), false),
            (None, None, None, false),
        ];
        for (instance_id, category, domain, want) in cases {
            let user = Uuid::new_v4();
            assert!(!repo.has_profile_rows(user).await.unwrap());
            let session = make_session(&pool, user, instance_id).await;
            let layer = if instance_id.is_some() {
                MemoryLayer::Relationship
            } else {
                MemoryLayer::Profile
            };
            let metadata = domain.map(|d| serde_json::json!({ "domain": d }));
            repo.upsert(
                layer,
                session,
                user,
                instance_id,
                "row",
                &unit_embedding(1),
                category,
                metadata.as_ref(),
            )
            .await
            .unwrap();
            assert_eq!(
                repo.has_profile_rows(user).await.unwrap(),
                want,
                "{instance_id:?} {category:?} {domain:?}"
            );
        }
    }
}
