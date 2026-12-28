// SPDX-License-Identifier: AGPL-3.0-only
//! World Memories persistence: enrollment reads, director scheduling state,
//! and script-fragment storage/recall.
//!
//! Ownership split (spec §1): `world_enrollments` is downstream-written and
//! engine-read; `world_states` / `world_memories` are engine-private.
//! Scheduling claims owners in one
//! `UPDATE ... WHERE ... IN (SELECT ... FOR UPDATE SKIP LOCKED)` statement so
//! concurrent engine instances claim disjoint owners.

use crate::memory::format_vector;
use crate::memory::RECALL_FILTER_SQL;
use crate::relations::{write_philia, PhiliaWrite};
use chrono::{DateTime, NaiveDate, Utc};
use eros_engine_core::memory_domain::{known_labels, RecallFilter};
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RosterEntry {
    pub instance_id: Uuid,
    pub name: String,
    pub tip_personality: Option<String>,
    pub art_metadata: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct FragmentInsert {
    pub instance_id: Uuid,
    pub content: String,
    pub embedding: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct PostInsert {
    pub instance_id: Uuid,
    pub content: String,
    pub scheduled_at: DateTime<Utc>,
}

/// What [`WorldRepo::worldview_state`] reads: the owner's custom worldview,
/// the hash its last completed round stored, and the worldview row's
/// `updated_at`.
pub type WorldviewState = (Option<String>, Option<String>, Option<DateTime<Utc>>);

/// [`WorldRepo::has_world`] on any executor.
async fn has_world_on<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    owner_uid: Uuid,
) -> Result<bool, sqlx::Error> {
    let has: Option<bool> = sqlx::query_scalar(
        "SELECT worldview_hash IS NOT NULL OR seed <> '{}'::jsonb \
         FROM engine.world_states WHERE owner_uid = $1",
    )
    .bind(owner_uid)
    .fetch_optional(executor)
    .await?;
    Ok(has.unwrap_or(false))
}

/// The activity gate, for a query with the owner's enrollment as `we` and the
/// oldest activity that counts in the parameter `since`, NULL for no gate: one
/// of their sessions that is not archived was active, or they commented in the
/// town.
fn owner_active_sql(since: &str) -> String {
    format!(
        "({since}::timestamptz IS NULL \
          OR EXISTS (SELECT 1 FROM engine.chat_sessions cs \
                     WHERE cs.user_id = we.owner_uid AND NOT cs.archived \
                       AND cs.last_active_at > {since}) \
          OR EXISTS (SELECT 1 FROM engine.world_posts p \
                     WHERE p.owner_uid = we.owner_uid AND p.last_user_comment_at > {since}))"
    )
}

pub struct WorldRepo<'a> {
    pub pool: &'a PgPool,
}

impl<'a> WorldRepo<'a> {
    /// Backfill a `world_states` row for every enrollment that lacks one.
    /// Empty seed/digests (`{}`) marks a never-run world; the director prompt
    /// takes an "initialize world" branch for it. Returns rows inserted.
    pub async fn ensure_states_for_enrollments(&self) -> Result<u64, sqlx::Error> {
        let res = sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) \
             SELECT owner_uid, '{}'::jsonb, '{}'::jsonb FROM engine.world_enrollments \
             ON CONFLICT (owner_uid) DO NOTHING",
        )
        .execute(self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    /// Atomically claim up to `batch` due owners: enrolled AND (past their
    /// interval OR the worldview was touched since the last run OR the
    /// worldview row is gone since a round that read one) AND not freshly
    /// claimed AND not waiting after a failed round ([`Self::release_claim`]).
    /// An owner needs no worldview row to be claimed (spec
    /// 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-
    /// and-four-keys-design.md §3.3). A deleted row leaves no timestamp to
    /// compare, so an owner without a row is due when its stored hash is not
    /// `no_worldview_hash`, the hash a round stamps for an owner with no
    /// custom text, and its roster ([`Self::list_active_roster`]) is not
    /// empty (an empty roster stamps no hash, and would be claimed again
    /// every tick). Same
    /// statement shape as the dreaming picker: concurrent sweepers see
    /// disjoint sets.
    /// With `active_within`, an owner whose last activity
    /// ([`owner_active_sql`]) is older is left alone, whatever makes them due.
    /// A content-identical touch (trigger only bumps `updated_at` on real
    /// change, see Task 1) still costs at most one extra normal round —
    /// `mark_ran`/`persist_round` advance `last_run_at` past it, so it
    /// converges. Returns each owner alongside the `claimed_at` timestamp
    /// just written — the caller's ownership token, threaded back into
    /// `release_claim`/`mark_ran`/`persist_round` so a worker that outlives
    /// the stale window can never clobber a newer sweeper's claim on the
    /// same owner.
    pub async fn claim_due(
        &self,
        interval: Duration,
        stale: Duration,
        batch: i64,
        no_worldview_hash: &str,
        active_within: Option<Duration>,
    ) -> Result<Vec<(Uuid, DateTime<Utc>)>, sqlx::Error> {
        let now = Utc::now();
        let due_cutoff: DateTime<Utc> =
            now - chrono::Duration::from_std(interval).unwrap_or_default();
        let stale_cutoff: DateTime<Utc> =
            now - chrono::Duration::from_std(stale).unwrap_or_default();
        let active_cutoff =
            active_within.map(|w| now - chrono::Duration::from_std(w).unwrap_or_default());
        sqlx::query_as(&format!(
            "UPDATE engine.world_states SET claimed_at = now() \
             WHERE owner_uid IN ( \
                 SELECT ws.owner_uid FROM engine.world_states ws \
                 JOIN engine.world_enrollments we USING (owner_uid) \
                 LEFT JOIN engine.world_worldviews ww USING (owner_uid) \
                 WHERE (ws.last_run_at IS NULL OR ws.last_run_at < $1 \
                        OR ww.updated_at > ws.last_run_at \
                        OR (ww.owner_uid IS NULL \
                            AND ws.worldview_hash IS DISTINCT FROM $4 \
                            AND EXISTS ( \
                                SELECT 1 FROM engine.persona_instances pi \
                                JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
                                WHERE pi.owner_uid = ws.owner_uid \
                                  AND pi.status = 'active'))) \
                   AND (ws.claimed_at IS NULL OR ws.claimed_at < $2) \
                   AND (ws.retry_after IS NULL OR ws.retry_after <= now()) \
                   AND {} \
                 ORDER BY ws.last_run_at ASC NULLS FIRST \
                 LIMIT $3 \
                 FOR UPDATE OF ws SKIP LOCKED \
             ) \
             RETURNING owner_uid, claimed_at",
            owner_active_sql("$5")
        ))
        .bind(due_cutoff)
        .bind(stale_cutoff)
        .bind(batch)
        .bind(no_worldview_hash)
        .bind(active_cutoff)
        .fetch_all(self.pool)
        .await
    }

    /// Give back the claim of a failed round and make the owner wait before
    /// the next try: 15 minutes after the first failure in a row, twice as
    /// long after each further one, at most 6 hours. `last_run_at` stays, so
    /// a failed first round is followed by a first round. Guarded on the
    /// ownership token: if a newer sweeper has since reclaimed this owner
    /// (past `WORLD_CLAIM_STALE`), `claimed_at` no longer matches and this is
    /// a no-op — we must not clear a claim we no longer hold.
    pub async fn release_claim(
        &self,
        owner_uid: Uuid,
        claimed_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.world_states \
             SET claimed_at = NULL, failed_rounds = failed_rounds + 1, \
                 retry_after = now() + least( \
                     interval '15 minutes' * power(2, least(failed_rounds, 10)), \
                     interval '6 hours') \
             WHERE owner_uid = $1 AND claimed_at = $2",
        )
        .bind(owner_uid)
        .bind(claimed_at)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Stamp a round that produced nothing to persist (e.g. empty roster):
    /// advances last_run_at and clears the claim without touching the seed.
    /// Guarded on the ownership token — see `release_claim`.
    pub async fn mark_ran(
        &self,
        owner_uid: Uuid,
        claimed_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.world_states \
             SET last_run_at = now(), claimed_at = NULL, updated_at = now(), \
                 failed_rounds = 0, retry_after = NULL \
             WHERE owner_uid = $1 AND claimed_at = $2",
        )
        .bind(owner_uid)
        .bind(claimed_at)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Current seed for the director prompt. `None` when no state row exists.
    pub async fn load_seed(
        &self,
        owner_uid: Uuid,
    ) -> Result<Option<serde_json::Value>, sqlx::Error> {
        sqlx::query_scalar("SELECT seed FROM engine.world_states WHERE owner_uid = $1")
            .bind(owner_uid)
            .fetch_optional(self.pool)
            .await
    }

    /// Whether this owner is in the World system at all.
    pub async fn enrolled(&self, owner_uid: Uuid) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.world_enrollments WHERE owner_uid = $1)",
        )
        .bind(owner_uid)
        .fetch_one(self.pool)
        .await
    }

    /// Whether this owner has opted into the town feed. Unenrolled ⇒ false.
    pub async fn town_enabled(&self, owner_uid: Uuid) -> Result<bool, sqlx::Error> {
        let v: Option<bool> = sqlx::query_scalar(
            "SELECT town_enabled FROM engine.world_enrollments WHERE owner_uid = $1",
        )
        .bind(owner_uid)
        .fetch_optional(self.pool)
        .await?;
        Ok(v.unwrap_or(false))
    }

    /// Whether this owner has opted into the stories layer. Unenrolled ⇒ false.
    pub async fn stories_enabled(&self, owner_uid: Uuid) -> Result<bool, sqlx::Error> {
        let v: Option<bool> = sqlx::query_scalar(
            "SELECT stories_enabled FROM engine.world_enrollments WHERE owner_uid = $1",
        )
        .bind(owner_uid)
        .fetch_optional(self.pool)
        .await?;
        Ok(v.unwrap_or(false))
    }

    /// The owner's custom worldview (trimmed), the hash recorded by the last
    /// completed round, and the worldview row's own `updated_at`. The text is
    /// `None` for an owner with no custom worldview, an absent row or blank
    /// content: its rounds run on the worlds its characters' cards name (spec
    /// 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-
    /// and-four-keys-design.md §3.3). `updated_at` is `None` only when there
    /// is no row. The caller that runs a director round must thread
    /// `updated_at` back into `persist_round`'s `worldview_updated_at` —
    /// that guard is what keeps a mid-round downstream update from
    /// committing stale output (see `persist_round`). An owner with no state
    /// row reads as one with nothing stored.
    pub async fn worldview_state(&self, owner_uid: Uuid) -> Result<WorldviewState, sqlx::Error> {
        let row: Option<WorldviewState> = sqlx::query_as(
            "SELECT ww.content, ws.worldview_hash, ww.updated_at \
             FROM engine.world_states ws \
             LEFT JOIN engine.world_worldviews ww USING (owner_uid) \
             WHERE ws.owner_uid = $1",
        )
        .bind(owner_uid)
        .fetch_optional(self.pool)
        .await?;
        let (content, hash, updated_at) = row.unwrap_or_default();
        let custom = content
            .map(|c| {
                c.trim_matches(|ch: char| ch.is_ascii_whitespace())
                    .to_string()
            })
            .filter(|c| !c.is_empty());
        Ok((custom, hash, updated_at))
    }

    /// The owner's active persona roster joined to genome display data, the
    /// most recently chatted-with first (the newest `last_active_at` of her
    /// sessions with the owner that are not archived); a persona with no such
    /// session comes after those, earliest-created first. Caller passes cap+1
    /// and truncates so it can log the spec's roster-cap warning.
    pub async fn list_active_roster(
        &self,
        owner_uid: Uuid,
        limit: i64,
    ) -> Result<Vec<RosterEntry>, sqlx::Error> {
        sqlx::query_as(
            "SELECT pi.id AS instance_id, pg.name, pg.tip_personality, pg.art_metadata \
             FROM engine.persona_instances pi \
             JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             LEFT JOIN LATERAL ( \
                 SELECT max(cs.last_active_at) AS last_active_at \
                 FROM engine.chat_sessions cs \
                 WHERE cs.user_id = pi.owner_uid AND cs.instance_id = pi.id \
                   AND NOT cs.archived \
             ) chat ON true \
             WHERE pi.owner_uid = $1 AND pi.status = 'active' \
             ORDER BY chat.last_active_at DESC NULLS LAST, pi.created_at ASC, pi.id \
             LIMIT $2",
        )
        .bind(owner_uid)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// Every persona in the owner's world, in the order of
    /// [`Self::list_active_roster`] and with no cap, and whether her story is
    /// advancing: the owner's stories layer is on and she was chatted with
    /// inside `window`, the activity gate of `StoryRepo::claim_due`. With no
    /// `window` nobody advances. Empty for an owner who is not enrolled.
    pub async fn roster_activity(
        &self,
        owner_uid: Uuid,
        window: Option<Duration>,
    ) -> Result<Vec<(Uuid, bool)>, sqlx::Error> {
        let cutoff = window.map(|w| Utc::now() - chrono::Duration::from_std(w).unwrap_or_default());
        sqlx::query_as(
            "SELECT pi.id, \
                    coalesce(we.stories_enabled AND chat.last_active_at > $2, false) \
             FROM engine.persona_instances pi \
             JOIN engine.world_enrollments we ON we.owner_uid = pi.owner_uid \
             LEFT JOIN LATERAL ( \
                 SELECT max(cs.last_active_at) AS last_active_at \
                 FROM engine.chat_sessions cs \
                 WHERE cs.user_id = pi.owner_uid AND cs.instance_id = pi.id \
                   AND NOT cs.archived \
             ) chat ON true \
             WHERE pi.owner_uid = $1 AND pi.status = 'active' AND pi.genome_id IS NOT NULL \
             ORDER BY chat.last_active_at DESC NULLS LAST, pi.created_at ASC, pi.id",
        )
        .bind(owner_uid)
        .bind(cutoff)
        .fetch_all(self.pool)
        .await
    }

    /// Whether the owner is enrolled and inside `active_within`, the activity
    /// gate of [`Self::claim_due`]; without a gate, whether they are enrolled.
    pub async fn owner_advancing(
        &self,
        owner_uid: Uuid,
        active_within: Option<Duration>,
    ) -> Result<bool, sqlx::Error> {
        let cutoff =
            active_within.map(|w| Utc::now() - chrono::Duration::from_std(w).unwrap_or_default());
        sqlx::query_scalar(&format!(
            "SELECT EXISTS (SELECT 1 FROM engine.world_enrollments we \
             WHERE we.owner_uid = $1 AND {})",
            owner_active_sql("$2")
        ))
        .bind(owner_uid)
        .bind(cutoff)
        .fetch_one(self.pool)
        .await
    }

    /// Memory feedback for the director: the content of the owner's `k` newest
    /// extracted rows (`category IS NOT NULL`) in the shared layer
    /// (`instance_id IS NULL`). A row private to one relationship is left out,
    /// extracted or not. With `only`, the rows are those it admits and the
    /// `limit` rows, which stay with any list.
    pub async fn recent_extracted_memories(
        &self,
        owner_uid: Uuid,
        k: i64,
        only: Option<&RecallFilter>,
    ) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(&format!(
            "SELECT content FROM engine.companion_memories \
             WHERE user_id = $1 AND instance_id IS NULL AND category IS NOT NULL \
               AND (metadata ->> 'domain' = 'limit' OR {RECALL_FILTER_SQL}) \
             ORDER BY created_at DESC LIMIT $5",
        ))
        .bind(owner_uid)
        .bind(only.map(|f| f.named.as_slice()))
        .bind(only.is_some_and(|f| f.unlabelled))
        .bind(known_labels())
        .bind(k)
        .fetch_all(self.pool)
        .await
    }

    /// Whether an earlier round left this owner a world: a hash, or a seed
    /// from before the hash was recorded. A reset clears it; without one there
    /// is nothing to clear.
    pub async fn has_world(&self, owner_uid: Uuid) -> Result<bool, sqlx::Error> {
        has_world_on(self.pool, owner_uid).await
    }

    /// Persist one director round in a single transaction (spec §2.4):
    /// reset purge (if `reset` and there is a world to clear) + retention delete + fragment inserts +
    /// scheduled-post inserts + state update (seed_version++, last_run_at=
    /// now, claimed_at=NULL, worldview_hash stamped, worldview_set_at
    /// stamped iff `reset`). All-or-nothing: any failure rolls back and the
    /// caller releases the claim. `posts` (town-enabled owners only; empty
    /// otherwise) ride the same transaction and the same claim-ownership-
    /// token guard as everything else here, and so do `philias`, the pairs of
    /// personas the round moved.
    ///
    /// `worldview_hash` is stamped onto `world_states` every round (spec
    /// §2). `reset` is true exactly when this round's worldview hash
    /// differs from the previously stored one (or none was stored) —
    /// caller's job (Task 6); this method just executes the purge + era
    /// stamp for whatever `reset` it is given. When `reset`, the purge below
    /// runs first in the same transaction, and `worldview_set_at` is bumped
    /// to `now()` to mark the new era's start. An owner whose rounds have
    /// left neither a hash nor a seed has no earlier world: the round stamps
    /// the era and deletes nothing, and the stories written before it stay.
    ///
    /// `claimed_at` is the ownership token from `claim_due`. The final state
    /// update is guarded on it (`AND claimed_at = $N`); if a newer sweeper
    /// has since reclaimed this owner the guard matches zero rows and we
    /// return `Err(RowNotFound)` BEFORE committing — the transaction is
    /// dropped, which rolls back the reset purge, retention delete, fragment
    /// inserts, and post inserts too, so a lost-claim round writes nothing.
    ///
    /// `worldview_updated_at` is the worldview row's `updated_at` as read by
    /// the caller alongside the content that produced this round's output
    /// (`WorldRepo::worldview_state`), `None` for an owner that had no row.
    /// Before doing any purge/insert work, this method re-checks, inside
    /// this same transaction, that the worldview row still has that exact
    /// `updated_at` (`FOR SHARE`), or that there is still no row. If that
    /// no longer holds (the worldview changed, the row vanished, or one was
    /// written, between the caller's read and this commit), the round's
    /// output was generated from now-stale content: we abort with
    /// `Err(RowNotFound)` and never commit. This matters because
    /// `persist_round` also stamps `last_run_at = now()`; if a stale round
    /// were allowed to commit,
    /// `last_run_at` would land AFTER the new worldview's `updated_at`, so
    /// `claim_due`'s touch-dueness condition (`ww.updated_at >
    /// ws.last_run_at`) would never fire and the fresh worldview would sit
    /// unprocessed for up to a full `interval_hours`. Aborting instead
    /// leaves `last_run_at` untouched, so the owner re-claims on the very
    /// next tick and picks up the new content. `FOR SHARE` also closes the
    /// race window itself: it blocks a concurrent downstream `UPDATE` on
    /// that row from committing until this transaction ends, so there is no
    /// gap between "we checked" and "we committed" for a change to sneak
    /// through. An owner without a row has nothing to lock: a row written
    /// after the check is caught by the next tick, as any change is (spec
    /// 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-
    /// and-four-keys-design.md §3.3).
    #[allow(clippy::too_many_arguments)]
    pub async fn persist_round(
        &self,
        owner_uid: Uuid,
        seed: &serde_json::Value,
        digests: &serde_json::Value,
        fragments: &[FragmentInsert],
        posts: &[PostInsert],
        philias: &[PhiliaWrite],
        script_date: NaiveDate,
        retention_days: u32,
        worldview_hash: &str,
        reset: bool,
        worldview_updated_at: Option<DateTime<Utc>>,
        claimed_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let current: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT updated_at FROM engine.world_worldviews \
             WHERE owner_uid = $1 FOR SHARE",
        )
        .bind(owner_uid)
        .fetch_optional(&mut *tx)
        .await?;
        if current != worldview_updated_at {
            // The worldview changed, vanished or was written between the
            // caller's `worldview_state` read and now: this round's output
            // is stale. Roll back — see the doc comment above for why
            // aborting here (rather than committing) is what keeps
            // touch-dueness correct. Nothing failed, so the claim goes back
            // here, without the wait of `release_claim`: the owner is due at
            // the next scan.
            tx.rollback().await?;
            sqlx::query(
                "UPDATE engine.world_states SET claimed_at = NULL \
                 WHERE owner_uid = $1 AND claimed_at = $2",
            )
            .bind(owner_uid)
            .bind(claimed_at)
            .execute(self.pool)
            .await?;
            return Err(sqlx::Error::RowNotFound);
        }
        let purge = reset && has_world_on(&mut *tx, owner_uid).await?;
        if purge {
            // Worldview changed (spec §2 reset inventory): the fictional
            // world restarts. Old fragments must stop injecting into chat;
            // scheduled-but-unpublished posts carry stale-era content and
            // must not surface; published posts + comments stay as the
            // feed's history. Story rows purge so lives re-derive under the
            // new worldview — deleting a claimed persona_story_insights row
            // mid-story-round is safe: that round's token-guarded UPDATE
            // then matches zero rows and rolls itself back.
            sqlx::query("DELETE FROM engine.world_memories WHERE owner_uid = $1")
                .bind(owner_uid)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "DELETE FROM engine.world_posts WHERE owner_uid = $1 AND published_at IS NULL",
            )
            .bind(owner_uid)
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM engine.persona_story_memories WHERE owner_uid = $1")
                .bind(owner_uid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM engine.persona_story_events WHERE owner_uid = $1")
                .bind(owner_uid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM engine.persona_story_insights WHERE owner_uid = $1")
                .bind(owner_uid)
                .execute(&mut *tx)
                .await?;
            // What her personas grew to be to each other belongs to the old
            // world; their Frith is the caller's and stays. Events cascade.
            sqlx::query(
                "DELETE FROM engine.persona_philias WHERE a_instance_id IN \
                 (SELECT id FROM engine.persona_instances WHERE owner_uid = $1)",
            )
            .bind(owner_uid)
            .execute(&mut *tx)
            .await?;
        }
        let retention_cutoff = script_date - chrono::Days::new(u64::from(retention_days));
        sqlx::query("DELETE FROM engine.world_memories WHERE owner_uid = $1 AND script_date < $2")
            .bind(owner_uid)
            .bind(retention_cutoff)
            .execute(&mut *tx)
            .await?;
        for frag in fragments {
            sqlx::query(
                "INSERT INTO engine.world_memories \
                     (owner_uid, instance_id, content, embedding, script_date) \
                 VALUES ($1, $2, $3, $4::vector, $5)",
            )
            .bind(owner_uid)
            .bind(frag.instance_id)
            .bind(&frag.content)
            .bind(format_vector(&frag.embedding))
            .bind(script_date)
            .execute(&mut *tx)
            .await?;
        }
        for post in posts {
            sqlx::query(
                "INSERT INTO engine.world_posts \
                     (owner_uid, instance_id, content, scheduled_at) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(owner_uid)
            .bind(post.instance_id)
            .bind(&post.content)
            .bind(post.scheduled_at)
            .execute(&mut *tx)
            .await?;
        }
        for philia in philias {
            write_philia(&mut tx, philia).await?;
        }
        let res = sqlx::query(
            "UPDATE engine.world_states \
             SET seed = $2, digests = $3, seed_version = seed_version + 1, \
                 last_run_at = now(), claimed_at = NULL, updated_at = now(), \
                 failed_rounds = 0, retry_after = NULL, \
                 worldview_hash = $5, \
                 worldview_set_at = CASE WHEN $6 THEN now() ELSE worldview_set_at END \
             WHERE owner_uid = $1 AND claimed_at = $4",
        )
        .bind(owner_uid)
        .bind(seed)
        .bind(digests)
        .bind(claimed_at)
        .bind(worldview_hash)
        .bind(reset)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            // Lost the claim mid-round (a newer sweeper reclaimed this owner
            // past WORLD_CLAIM_STALE). Do not commit — drop `tx` so the
            // retention delete + fragment inserts above roll back too.
            return Err(sqlx::Error::RowNotFound);
        }
        tx.commit().await
    }

    /// The world digest of each of the owner's personas that has one, as
    /// [`Self::fetch_digest`] reads it.
    pub async fn digests(&self, owner_uid: Uuid) -> Result<HashMap<Uuid, String>, sqlx::Error> {
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT pi.id, ws.digests ->> pi.id::text \
             FROM engine.world_states ws \
             JOIN engine.world_enrollments we USING (owner_uid) \
             JOIN engine.persona_instances pi USING (owner_uid) \
             WHERE ws.owner_uid = $1 AND ws.digests ->> pi.id::text IS NOT NULL",
        )
        .bind(owner_uid)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter(|(_, digest)| !digest.trim().is_empty())
            .collect())
    }

    /// Chat-time resident digest for one persona. Single query that also
    /// performs the enrollment check (JOIN): unenrolled ⇒ `None`.
    pub async fn fetch_digest(
        &self,
        owner_uid: Uuid,
        instance_id: Uuid,
    ) -> Result<Option<String>, sqlx::Error> {
        let row: Option<Option<String>> = sqlx::query_scalar(
            "SELECT ws.digests ->> $2 FROM engine.world_states ws \
             JOIN engine.world_enrollments we USING (owner_uid) \
             WHERE ws.owner_uid = $1",
        )
        .bind(owner_uid)
        .bind(instance_id.to_string())
        .fetch_optional(self.pool)
        .await?;
        Ok(row.flatten().filter(|d| !d.trim().is_empty()))
    }

    /// Cosine top-k script fragments for one persona.
    pub async fn search_fragments(
        &self,
        owner_uid: Uuid,
        instance_id: Uuid,
        query_embedding: &[f32],
        k: i32,
    ) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT content FROM engine.world_memories \
             WHERE owner_uid = $1 AND instance_id = $2 \
             ORDER BY embedding <=> $3::vector \
             LIMIT $4",
        )
        .bind(owner_uid)
        .bind(instance_id)
        .bind(format_vector(query_embedding))
        .bind(k as i64)
        .fetch_all(self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the caller binds as the hash of "no custom worldview"; the repo
    /// only compares it.
    const NO_WORLDVIEW: &str = "no-worldview";

    async fn enroll(pool: &PgPool, owner: Uuid) {
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(pool)
            .await
            .unwrap();
        set_worldview(pool, owner, "现代都市").await;
    }

    /// Enrollment without a worldview row: the owner whose rounds run on its
    /// characters' own worlds.
    async fn enroll_without_worldview(pool: &PgPool, owner: Uuid) {
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(pool)
            .await
            .unwrap();
    }

    async fn set_worldview(pool: &PgPool, owner: Uuid, content: &str) {
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, $2) \
             ON CONFLICT (owner_uid) DO UPDATE SET content = EXCLUDED.content",
        )
        .bind(owner)
        .bind(content)
        .execute(pool)
        .await
        .unwrap();
    }

    /// `persist_round`'s freshness guard needs the worldview row's current
    /// `updated_at` — tests fetch it right after `enroll`/`set_worldview` so
    /// the value they pass in matches what a real caller would have read
    /// via `worldview_state` moments earlier.
    async fn worldview_updated_at(pool: &PgPool, owner: Uuid) -> DateTime<Utc> {
        sqlx::query_scalar("SELECT updated_at FROM engine.world_worldviews WHERE owner_uid = $1")
            .bind(owner)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    const DAY: Duration = Duration::from_secs(24 * 3600);
    const STALE: Duration = Duration::from_secs(1800);

    async fn seed_instance(pool: &PgPool, owner: Uuid, name: &str, status: &str) -> Uuid {
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ($1, 'sp', '{\"backstory\":\"bs\"}'::jsonb) RETURNING id",
        )
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid, status) \
             VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .bind(status)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    fn unit_embedding(seed: usize) -> Vec<f32> {
        let mut v = vec![0.0_f32; 512];
        v[seed % 512] = 1.0;
        v
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ensure_states_backfills_only_missing(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        enroll(&pool, a).await;
        enroll(&pool, b).await;

        assert_eq!(repo.ensure_states_for_enrollments().await.unwrap(), 2);
        // Idempotent: second run inserts nothing.
        assert_eq!(repo.ensure_states_for_enrollments().await.unwrap(), 0);

        let seed = repo.load_seed(a).await.unwrap().unwrap();
        assert_eq!(seed, serde_json::json!({}), "fresh world has empty seed");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_claims_never_run_enrolled_owner_once(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();

        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        assert_eq!(
            claimed.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            vec![owner],
            "never-run world is due"
        );

        // Immediately re-claiming yields nothing (claimed_at is fresh).
        let again = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        assert!(again.is_empty(), "fresh claim must block re-claim");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_skips_unenrolled_and_recently_run(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        // State row WITHOUT enrollment (unenrolled leftover) must never claim.
        let orphan = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) \
             VALUES ($1, '{}'::jsonb, '{}'::jsonb)",
        )
        .bind(orphan)
        .execute(&pool)
        .await
        .unwrap();
        // Enrolled but ran 1h ago with a 24h interval → not due.
        let recent = Uuid::new_v4();
        enroll(&pool, recent).await;
        // Pin the worldview BEFORE the last run so this owner tests pure
        // time-dueness, not the worldview-touch path.
        sqlx::query(
            "UPDATE engine.world_worldviews SET updated_at = now() - interval '2 hours' \
             WHERE owner_uid = $1",
        )
        .bind(recent)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests, last_run_at) \
             VALUES ($1, '{}'::jsonb, '{}'::jsonb, now() - interval '1 hour')",
        )
        .bind(recent)
        .execute(&pool)
        .await
        .unwrap();

        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        assert!(claimed.is_empty(), "orphan + not-due must both be skipped");
    }

    /// The activity gate: a chat or a town comment inside the window lets an
    /// owner be claimed, an archived session and a persona's comment do not.
    #[sqlx::test(migrations = "./migrations")]
    async fn the_activity_gate_leaves_a_gone_owner_unclaimed(pool: PgPool) {
        const WINDOW: Option<Duration> = Some(Duration::from_secs(72 * 3600));
        let repo = WorldRepo { pool: &pool };
        let [chatting, gone, archived, commenting, commented_on] =
            std::array::from_fn(|_| Uuid::new_v4());
        for (owner, hours, is_archived) in [
            (chatting, 71, false),
            (gone, 73, false),
            (archived, 1, true),
            (commenting, 73, false),
            (commented_on, 73, false),
        ] {
            enroll(&pool, owner).await;
            sqlx::query(
                "INSERT INTO engine.chat_sessions (user_id, archived, last_active_at) \
                 VALUES ($1, $2, now() - make_interval(hours => $3))",
            )
            .bind(owner)
            .bind(is_archived)
            .bind(hours)
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::query("UPDATE engine.world_enrollments SET town_enabled = true")
            .execute(&pool)
            .await
            .unwrap();
        for owner in [commenting, commented_on] {
            let instance = seed_instance(&pool, owner, "A", "active").await;
            let post: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.world_posts \
                     (owner_uid, instance_id, content, scheduled_at, published_at) \
                 VALUES ($1, $2, 'p', now(), now()) RETURNING id",
            )
            .bind(owner)
            .bind(instance)
            .fetch_one(&pool)
            .await
            .unwrap();
            if owner == commenting {
                crate::world_town::WorldTownRepo { pool: &pool }
                    .insert_user_comment(owner, post, "hi")
                    .await
                    .unwrap()
                    .expect("a published post takes the comment");
            } else {
                sqlx::query(
                    "INSERT INTO engine.world_post_comments \
                         (post_id, author_instance_id, source, content) \
                     VALUES ($1, $2, 'round', 'hi')",
                )
                .bind(post)
                .bind(instance)
                .execute(&pool)
                .await
                .unwrap();
            }
        }
        repo.ensure_states_for_enrollments().await.unwrap();

        for (owner, want) in [
            (chatting, true),
            (gone, false),
            (archived, false),
            (commenting, true),
            (commented_on, false),
            (Uuid::new_v4(), false),
        ] {
            assert_eq!(repo.owner_advancing(owner, WINDOW).await.unwrap(), want);
        }
        assert!(repo.owner_advancing(gone, None).await.unwrap());
        assert!(!repo.owner_advancing(Uuid::new_v4(), None).await.unwrap());

        let claim = async |window| {
            let claimed = repo.claim_due(DAY, STALE, 5, NO_WORLDVIEW, window).await;
            let mut owners: Vec<Uuid> = claimed.unwrap().into_iter().map(|(o, _)| o).collect();
            owners.sort();
            owners
        };
        let mut active = vec![chatting, commenting];
        active.sort();
        assert_eq!(claim(WINDOW).await, active);

        // Back again: claimed at once, for one round.
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE user_id = $1")
            .bind(gone)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(claim(WINDOW).await, [gone]);
        assert!(claim(WINDOW).await.is_empty());

        // No gate: whoever is left.
        let mut left = vec![archived, commented_on];
        left.sort();
        assert_eq!(claim(None).await, left);
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.3: an enrolled owner needs no
    /// worldview row to be claimed, and a blank one is no different.
    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_claims_an_enrolled_owner_without_a_worldview(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let (absent, blank) = (Uuid::new_v4(), Uuid::new_v4());
        enroll_without_worldview(&pool, absent).await;
        enroll_without_worldview(&pool, blank).await;
        // Blank (whitespace-only) content passes the DDL CHECK.
        set_worldview(&pool, blank, " \n ").await;
        repo.ensure_states_for_enrollments().await.unwrap();

        let mut claimed: Vec<Uuid> = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()
            .into_iter()
            .map(|(o, _)| o)
            .collect();
        claimed.sort();
        let mut want = vec![absent, blank];
        want.sort();
        assert_eq!(claimed, want, "never-run owners are due, worldview or not");
        assert!(
            repo.claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
                .await
                .unwrap()
                .is_empty(),
            "fresh claim must block re-claim"
        );
    }

    /// An owner that ran `ago` ago with `hash` stored, and no claim.
    async fn ran_with_hash(pool: &PgPool, owner: Uuid, ago: &str, hash: Option<&str>) {
        sqlx::query(&format!(
            "INSERT INTO engine.world_states \
                 (owner_uid, seed, digests, last_run_at, worldview_hash) \
             VALUES ($1, '{{}}'::jsonb, '{{}}'::jsonb, now() - interval '{ago}', $2) \
             ON CONFLICT (owner_uid) DO UPDATE \
             SET last_run_at = EXCLUDED.last_run_at, claimed_at = NULL, \
                 worldview_hash = EXCLUDED.worldview_hash"
        ))
        .bind(owner)
        .bind(hash)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn claimed_owners(repo: &WorldRepo<'_>) -> Vec<Uuid> {
        repo.claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()
            .into_iter()
            .map(|(o, _)| o)
            .collect()
    }

    /// §3.3: a deleted worldview row leaves no timestamp, so the owner is due
    /// when its stored hash is not the one of "no custom text" and it has an
    /// active persona; an owner that already ran without a text waits for its
    /// interval.
    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_catches_a_deleted_worldview_by_its_hash(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_without_worldview(&pool, owner).await;
        seed_instance(&pool, owner, "Aria", "active").await;

        // Ran an hour ago without a custom text: not due.
        ran_with_hash(&pool, owner, "1 hour", Some(NO_WORLDVIEW)).await;
        assert!(claimed_owners(&repo).await.is_empty());

        // Ran an hour ago on a custom text whose row is gone since: due.
        ran_with_hash(&pool, owner, "1 hour", Some("hash-of-a-custom-text")).await;
        assert_eq!(claimed_owners(&repo).await, vec![owner]);

        // The same owner past its interval is due as any owner is.
        ran_with_hash(&pool, owner, "25 hours", Some(NO_WORLDVIEW)).await;
        assert_eq!(claimed_owners(&repo).await, vec![owner]);
    }

    /// The hash alone claims no owner whose roster is empty: its round would
    /// stamp no hash, and the owner would come due every tick.
    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_by_hash_waits_for_an_active_persona(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_without_worldview(&pool, owner).await;
        seed_instance(&pool, owner, "Gone", "archived").await;
        // A BYOC instance has no genome and is on no roster.
        crate::testutil::seed_byoc_instance(&pool, owner).await;
        for hash in [None, Some("hash-of-a-custom-text")] {
            ran_with_hash(&pool, owner, "1 hour", hash).await;
            assert!(claimed_owners(&repo).await.is_empty(), "{hash:?}");
        }
        seed_instance(&pool, owner, "Aria", "active").await;
        assert_eq!(claimed_owners(&repo).await, vec![owner]);
    }

    /// §3.3: writing a text for an owner that ran without one, and blanking
    /// it again, each make the owner due within one tick.
    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_catches_a_written_and_a_blanked_worldview(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_without_worldview(&pool, owner).await;
        ran_with_hash(&pool, owner, "1 hour", Some(NO_WORLDVIEW)).await;
        assert!(claimed_owners(&repo).await.is_empty());

        set_worldview(&pool, owner, "古代仙侠").await;
        assert_eq!(claimed_owners(&repo).await, vec![owner], "written");

        // The round that read it ran; the text is then blanked.
        ran_with_hash(&pool, owner, "1 minute", Some("hash-of-a-custom-text")).await;
        sqlx::query(
            "UPDATE engine.world_worldviews SET updated_at = now() - interval '2 minutes' \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert!(claimed_owners(&repo).await.is_empty());
        set_worldview(&pool, owner, "  ").await;
        assert_eq!(claimed_owners(&repo).await, vec![owner], "blanked");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_treats_worldview_touch_as_due(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        // Ran 1h ago (24h interval ⇒ not time-due), worldview from before
        // that run ⇒ not due at all.
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests, last_run_at) \
             VALUES ($1, '{}'::jsonb, '{}'::jsonb, now() - interval '1 hour')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE engine.world_worldviews SET updated_at = now() - interval '2 hours' \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert!(repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()
            .is_empty());

        // Touch the worldview (trigger bumps updated_at past last_run_at)
        // ⇒ due ahead of the interval (spec §3: change lands within one tick).
        set_worldview(&pool, owner, "科幻星际").await;
        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        assert_eq!(
            claimed.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            vec![owner],
            "worldview touched after last run ⇒ immediately due"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn worldview_state_trims_and_carries_hash(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_without_worldview(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();

        assert_eq!(
            repo.worldview_state(owner).await.unwrap(),
            (None, None, None),
            "no row ⇒ no custom text, no timestamp"
        );
        set_worldview(&pool, owner, "  古代宫廷  ").await;
        let (content, hash, updated_at1) = repo.worldview_state(owner).await.unwrap();
        assert_eq!(content.as_deref(), Some("古代宫廷"), "content is trimmed");
        assert!(hash.is_none(), "no round yet ⇒ no stored hash");
        assert!(updated_at1.is_some());

        sqlx::query("UPDATE engine.world_states SET worldview_hash = 'abc' WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        let (_, hash, updated_at2) = repo.worldview_state(owner).await.unwrap();
        assert_eq!(hash.as_deref(), Some("abc"));
        assert_eq!(
            updated_at2, updated_at1,
            "worldview_hash lives on world_states, not the worldview row — updated_at is untouched"
        );

        set_worldview(&pool, owner, "   ").await;
        let (content, hash, updated_at3) = repo.worldview_state(owner).await.unwrap();
        assert_eq!(content, None, "blank content reads as no custom text");
        assert_eq!(hash.as_deref(), Some("abc"));
        assert!(
            updated_at3 > updated_at1,
            "the blank row keeps its own timestamp"
        );

        sqlx::query("DELETE FROM engine.world_worldviews WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            repo.worldview_state(owner).await.unwrap(),
            (None, Some("abc".to_string()), None)
        );
        // An owner with no state row reads as one with nothing stored.
        assert_eq!(
            repo.worldview_state(Uuid::new_v4()).await.unwrap(),
            (None, None, None)
        );
    }

    /// The trigger must stamp `clock_timestamp()`, not `now()`. `now()` is
    /// transaction-stable (pinned to this transaction's START), so a
    /// long-running UPDATE (e.g. one that blocked on `persist_round`'s
    /// `FOR SHARE` guard and only proceeds after that transaction commits)
    /// would stamp a time from BEFORE it actually ran, potentially earlier
    /// than the just-committed `last_run_at` — defeating touch-dueness
    /// again. `pg_sleep` inside the transaction makes the two clocks
    /// diverge deterministically: with `clock_timestamp()`, `updated_at` is
    /// stamped AFTER the sleep and so is later than `now()` (pinned before
    /// the sleep); with the old `now()` they would be equal and this
    /// assertion would fail.
    #[sqlx::test(migrations = "./migrations")]
    async fn worldview_trigger_stamps_wall_clock_time(pool: PgPool) {
        let owner = Uuid::new_v4();
        enroll_without_worldview(&pool, owner).await;
        set_worldview(&pool, owner, "现代都市").await;

        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SELECT pg_sleep(0.05)")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("UPDATE engine.world_worldviews SET content = '科幻星际' WHERE owner_uid = $1")
            .bind(owner)
            .execute(&mut *tx)
            .await
            .unwrap();
        let stamped_after_now: bool = sqlx::query_scalar(
            "SELECT updated_at > now() FROM engine.world_worldviews WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert!(
            stamped_after_now,
            "trigger must use clock_timestamp() (wall clock at execution time), \
             not now() (pinned to transaction start) — otherwise a blocked \
             UPDATE stamps a time from before it actually ran"
        );
        tx.rollback().await.unwrap();
    }

    /// "Blank" is the ASCII whitespace charset (space, tab, CR, LF, FF): a
    /// lone newline passes the DDL CHECK and reads as no custom text, while
    /// a Unicode-only whitespace character like U+3000, outside that
    /// charset, reads as content.
    #[sqlx::test(migrations = "./migrations")]
    async fn worldview_state_reads_ascii_whitespace_as_no_custom_text(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_without_worldview(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();

        for blank in ["\n", " \t\r\n\u{c}"] {
            set_worldview(&pool, owner, blank).await;
            let (content, _, updated_at) = repo.worldview_state(owner).await.unwrap();
            assert_eq!(content, None, "{blank:?}");
            assert!(updated_at.is_some(), "{blank:?}");
        }
        set_worldview(&pool, owner, "\u{3000}").await;
        let (content, _, _) = repo.worldview_state(owner).await.unwrap();
        assert_eq!(content.as_deref(), Some("\u{3000}"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_reclaims_stale_claims(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        // Claimed 2h ago (stale window 30 min) and never finished.
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests, claimed_at) \
             VALUES ($1, '{}'::jsonb, '{}'::jsonb, now() - interval '2 hours')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        assert_eq!(
            claimed.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            vec![owner],
            "stale claim must be recovered"
        );
    }

    /// `failed_rounds`, minutes until `retry_after`, and whether the owner
    /// has ever run.
    async fn wait_state(pool: &PgPool, owner: Uuid) -> (i32, Option<i32>, bool) {
        sqlx::query_as(
            "SELECT failed_rounds, \
                    round(extract(epoch FROM retry_after - now()) / 60)::int, \
                    last_run_at IS NOT NULL \
             FROM engine.world_states WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn end_wait(pool: &PgPool, owner: Uuid) {
        sqlx::query(
            "UPDATE engine.world_states SET retry_after = now() - interval '1 second' \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_failed_round_waits_longer_each_time(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();

        for (n, minutes) in [15, 30, 60, 120, 240, 360, 360].into_iter().enumerate() {
            let (_, token) = repo
                .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
                .await
                .unwrap()[0];
            repo.release_claim(owner, token).await.unwrap();
            assert_eq!(
                wait_state(&pool, owner).await,
                (n as i32 + 1, Some(minutes), false),
                "a failed round never counts as run"
            );
            assert!(
                claimed_owners(&repo).await.is_empty(),
                "nothing to claim until the wait is over"
            );
            end_wait(&pool, owner).await;
        }
        assert_eq!(claimed_owners(&repo).await, vec![owner]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_success_clears_the_wait(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_without_worldview(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let fail = || async {
            let (_, token) = repo
                .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
                .await
                .unwrap()[0];
            repo.release_claim(owner, token).await.unwrap();
            end_wait(&pool, owner).await;
            repo.claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
                .await
                .unwrap()[0]
                .1
        };

        let token = fail().await;
        repo.mark_ran(owner, token).await.unwrap();
        assert_eq!(wait_state(&pool, owner).await, (0, None, true), "mark_ran");

        sqlx::query("UPDATE engine.world_states SET last_run_at = NULL WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        let token = fail().await;
        repo.persist_round(
            owner,
            &serde_json::json!({"arc": "a"}),
            &serde_json::json!({}),
            &[],
            &[],
            &[],
            Utc::now().date_naive(),
            30,
            NO_WORLDVIEW,
            true,
            None,
            token,
        )
        .await
        .unwrap();
        assert_eq!(
            wait_state(&pool, owner).await,
            (0, None, true),
            "persist_round"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn release_claim_only_clears_matching_token(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();

        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        let (_o, token1) = claimed[0];

        // Simulate a reclaim by a newer sweeper: bump claimed_at forward.
        sqlx::query(
            "UPDATE engine.world_states SET claimed_at = now() + interval '1 second' \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        // The stale worker's release, using the OLD token, must be a no-op.
        repo.release_claim(owner, token1).await.unwrap();

        let claimed_at: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT claimed_at FROM engine.world_states WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            claimed_at.is_some(),
            "stale worker must not clear the newer sweeper's claim"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mark_ran_advances_last_run_and_clears_claim(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        let (_o, token) = claimed[0];

        repo.mark_ran(owner, token).await.unwrap();
        let (last_run, claimed): (Option<DateTime<Utc>>, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT last_run_at, claimed_at FROM engine.world_states WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(last_run.is_some());
        assert!(claimed.is_none());
        // And it's no longer due under a 24h interval.
        assert!(repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn roster_lists_active_only_in_created_order(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let first = seed_instance(&pool, owner, "First", "active").await;
        // 'archived' is the repo convention for non-active (persona.rs tests);
        // status has no CHECK constraint — the roster filter is `= 'active'`.
        let _archived = seed_instance(&pool, owner, "Gone", "archived").await;
        let second = seed_instance(&pool, owner, "Second", "active").await;
        let _other_owner = seed_instance(&pool, Uuid::new_v4(), "Foreign", "active").await;

        let roster = repo.list_active_roster(owner, 9).await.unwrap();
        let ids: Vec<Uuid> = roster.iter().map(|r| r.instance_id).collect();
        assert_eq!(ids, vec![first, second]);
        assert_eq!(roster[0].name, "First");
        assert_eq!(roster[0].art_metadata["backstory"], "bs");
    }

    /// The most recently chatted-with come first; a persona with no session
    /// sorts after every one that has one, earliest-created first.
    #[sqlx::test(migrations = "./migrations")]
    async fn roster_takes_the_most_recently_active(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let mut ids = Vec::new();
        for i in 0..9 {
            let id = seed_instance(&pool, owner, &format!("P{i}"), "active").await;
            sqlx::query(
                "UPDATE engine.persona_instances \
                 SET created_at = now() - make_interval(days => $2) WHERE id = $1",
            )
            .bind(id)
            .bind(30 - i)
            .execute(&pool)
            .await
            .unwrap();
            ids.push(id);
        }
        // ids[0] outranks ids[2] by its newest session, not its oldest; the
        // only session of ids[1] is the newest of all, but archived.
        for (id, hours, archived) in [
            (ids[8], 1, false),
            (ids[0], 90, false),
            (ids[0], 5, false),
            (ids[2], 10, false),
            (ids[1], 0, true),
        ] {
            sqlx::query(
                "INSERT INTO engine.chat_sessions (user_id, instance_id, last_active_at, archived) \
                 VALUES ($1, $2, now() - make_interval(hours => $3), $4)",
            )
            .bind(owner)
            .bind(id)
            .bind(hours)
            .bind(archived)
            .execute(&pool)
            .await
            .unwrap();
        }

        let roster = repo.list_active_roster(owner, 8).await.unwrap();
        let got: Vec<Uuid> = roster.iter().map(|r| r.instance_id).collect();
        let mut want = vec![ids[8], ids[0], ids[2], ids[1]];
        want.extend(&ids[3..7]);
        assert_eq!(
            got, want,
            "ids[7], the last created without a session, is out"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn roster_leaves_out_byoc_instances(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let genome_instance = seed_instance(&pool, owner, "Nova", "active").await;
        let _byoc = crate::testutil::seed_byoc_instance(&pool, owner).await;

        let roster = repo.list_active_roster(owner, 10).await.unwrap();
        let ids: Vec<Uuid> = roster.iter().map(|r| r.instance_id).collect();
        assert_eq!(ids, vec![genome_instance]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recent_extracted_memories_filters_layers_and_categories(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let instance = seed_instance(&pool, owner, "M", "active").await;
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(instance)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mem = crate::memory::MemoryRepo { pool: &pool };
        // Extracted profile row → included.
        mem.upsert(
            crate::memory::MemoryLayer::Profile,
            session,
            owner,
            None,
            "喜欢旅行",
            &unit_embedding(1),
            Some("preference"),
            None,
        )
        .await
        .unwrap();
        // Uncategorised profile row → excluded.
        mem.upsert(
            crate::memory::MemoryLayer::Profile,
            session,
            owner,
            None,
            "raw-profile",
            &unit_embedding(2),
            None,
            None,
        )
        .await
        .unwrap();
        // Relationship row (raw user line) → excluded even with a category.
        mem.upsert(
            crate::memory::MemoryLayer::Relationship,
            session,
            owner,
            Some(instance),
            "用户：原始台词",
            &unit_embedding(3),
            Some("fact"),
            None,
        )
        .await
        .unwrap();

        let feedback = repo
            .recent_extracted_memories(owner, 15, None)
            .await
            .unwrap();
        assert_eq!(feedback, vec!["喜欢旅行".to_string()]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_writes_fragments_bumps_state_and_prunes(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        // Claim the owner so claimed_at is actually SET before persist_round
        // runs — otherwise the `assert!(claimed.is_none())` below is vacuous
        // (never-claimed rows are already NULL).
        let claimed = repo
            .claim_due(
                Duration::from_secs(24 * 3600),
                Duration::from_secs(1800),
                5,
                NO_WORLDVIEW,
                None,
            )
            .await
            .unwrap();
        let (_o, token) = claimed[0];
        let wv_at = worldview_updated_at(&pool, owner).await;
        let instance = seed_instance(&pool, owner, "P", "active").await;
        let today = Utc::now().date_naive();

        // Pre-existing OLD fragment (41 days ago, retention 30) → pruned.
        sqlx::query(
            "INSERT INTO engine.world_memories (owner_uid, instance_id, content, embedding, script_date) \
             VALUES ($1, $2, 'ancient', $3::vector, $4)",
        )
        .bind(owner)
        .bind(instance)
        .bind(format_vector(&unit_embedding(9)))
        .bind(today - chrono::Days::new(41))
        .execute(&pool)
        .await
        .unwrap();

        let seed = serde_json::json!({"relationships": [{"a": "P", "b": "Q", "bond": "friends"}]});
        let digests = serde_json::json!({ instance.to_string(): "P 最近在忙咖啡店开业" });
        let frags = vec![FragmentInsert {
            instance_id: instance,
            content: "P 试营业当天把咖啡机弄坏了".into(),
            embedding: unit_embedding(7),
        }];
        repo.persist_round(
            owner,
            &seed,
            &digests,
            &frags,
            &[],
            &[],
            today,
            30,
            "h",
            false,
            Some(wv_at),
            token,
        )
        .await
        .unwrap();

        let contents: Vec<String> =
            sqlx::query_scalar("SELECT content FROM engine.world_memories WHERE owner_uid = $1")
                .bind(owner)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(contents, vec!["P 试营业当天把咖啡机弄坏了".to_string()]);

        let (version, last_run, claimed): (i32, Option<DateTime<Utc>>, Option<DateTime<Utc>>) =
            sqlx::query_as(
                "SELECT seed_version, last_run_at, claimed_at FROM engine.world_states \
                 WHERE owner_uid = $1",
            )
            .bind(owner)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(version, 2, "seed_version must increment");
        assert!(last_run.is_some());
        assert!(claimed.is_none());
        assert_eq!(repo.load_seed(owner).await.unwrap().unwrap(), seed);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_aborts_when_claim_lost(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let instance = seed_instance(&pool, owner, "P", "active").await;
        let wv_at = worldview_updated_at(&pool, owner).await;
        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        let (_o, token1) = claimed[0];

        // A newer sweeper reclaims this owner (simulating WORLD_CLAIM_STALE
        // having elapsed) before the original worker's round finishes.
        sqlx::query(
            "UPDATE engine.world_states SET claimed_at = now() + interval '1 second' \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let seed = serde_json::json!({"x": 1});
        let frags = vec![FragmentInsert {
            instance_id: instance,
            content: "late fragment".into(),
            embedding: unit_embedding(3),
        }];
        let today = Utc::now().date_naive();
        let result = repo
            .persist_round(
                owner,
                &seed,
                &serde_json::json!({}),
                &frags,
                &[],
                &[],
                today,
                30,
                "h",
                false,
                Some(wv_at),
                token1,
            )
            .await;
        assert!(
            result.is_err(),
            "stale worker's persist must abort once its token no longer matches"
        );

        let version: i32 =
            sqlx::query_scalar("SELECT seed_version FROM engine.world_states WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(version, 1, "state update must roll back");

        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.world_memories WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 0, "fragment insert must roll back too");
    }

    /// The story events left after a reset round of an owner who had one,
    /// with `sql` run on the state row (`$1` = owner) before the claim.
    async fn events_after_reset(pool: &PgPool, sql: &str) -> i64 {
        let repo = WorldRepo { pool };
        let owner = Uuid::new_v4();
        enroll_without_worldview(pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let inst = seed_instance(pool, owner, "P", "active").await;
        sqlx::query(
            "INSERT INTO engine.persona_story_events \
             (owner_uid, instance_id, category, content, story_date) \
             VALUES ($1, $2, 'work', '开店', current_date)",
        )
        .bind(owner)
        .bind(inst)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(sql).bind(owner).execute(pool).await.unwrap();
        let (_, token) = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()[0];
        repo.persist_round(
            owner,
            &serde_json::json!({"arc": "a"}),
            &serde_json::json!({}),
            &[],
            &[],
            &[],
            Utc::now().date_naive(),
            30,
            "h",
            true,
            None,
            token,
        )
        .await
        .unwrap();
        sqlx::query_scalar("SELECT count(*) FROM engine.persona_story_events WHERE owner_uid = $1")
            .bind(owner)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_story_written_before_the_first_round_survives_it(pool: PgPool) {
        let sql = "UPDATE engine.world_states SET last_run_at = NULL WHERE owner_uid = $1";
        assert_eq!(events_after_reset(&pool, sql).await, 1);
    }

    /// An empty roster stamps the run and leaves no world behind.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_first_round_after_an_empty_roster_run_deletes_nothing(pool: PgPool) {
        let sql = "UPDATE engine.world_states SET last_run_at = now() - interval '2 days' \
                   WHERE owner_uid = $1";
        assert_eq!(events_after_reset(&pool, sql).await, 1);
    }

    /// A round from before the hash was recorded left a seed and no hash.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_seed_with_no_hash_is_still_purged(pool: PgPool) {
        let sql = "UPDATE engine.world_states SET seed = '{\"arc\": \"旧\"}' \
                   WHERE owner_uid = $1";
        assert_eq!(events_after_reset(&pool, sql).await, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_reset_purges_world_and_story_data_keeps_published_posts(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let inst = seed_instance(&pool, owner, "P", "active").await;
        let today = Utc::now().date_naive();

        // Old-era data of every purgeable kind.
        sqlx::query(
            "INSERT INTO engine.world_memories (owner_uid, instance_id, content, embedding, script_date) \
             VALUES ($1, $2, '旧剧本', $3::vector, $4)",
        )
        .bind(owner).bind(inst).bind(format_vector(&unit_embedding(1))).bind(today)
        .execute(&pool).await.unwrap();
        let published: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1, $2, '旧贴文', now() - interval '1 day', now() - interval '1 day') RETURNING id",
        )
        .bind(owner).bind(inst).fetch_one(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO engine.world_post_comments (post_id, author_instance_id, source, content) \
             VALUES ($1, NULL, NULL, '用户旧评论')",
        )
        .bind(published).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO engine.world_posts (owner_uid, instance_id, content, scheduled_at) \
             VALUES ($1, $2, '未发布贴文', now() + interval '1 hour')",
        )
        .bind(owner)
        .bind(inst)
        .execute(&pool)
        .await
        .unwrap();
        // persona_story_insights is a flat typed table (no opaque JSONB
        // stage, per 0038's own comment) — no `insight` column exists.
        sqlx::query(
            "INSERT INTO engine.persona_story_insights (instance_id, owner_uid, digest) \
             VALUES ($1, $2, '旧近况')",
        )
        .bind(inst)
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        let old_event: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_story_events (owner_uid, instance_id, category, content, story_date) \
             VALUES ($1, $2, 'work', '旧事件', current_date) RETURNING id",
        )
        .bind(owner).bind(inst).fetch_one(&pool).await.unwrap();
        // persona_story_memories.event_id is NOT NULL (FK to
        // persona_story_events) — thread the row just inserted above.
        sqlx::query(
            "INSERT INTO engine.persona_story_memories (owner_uid, instance_id, event_id, content, embedding, story_date) \
             VALUES ($1, $2, $3, '旧记忆', $4::vector, current_date)",
        )
        .bind(owner).bind(inst).bind(old_event).bind(format_vector(&unit_embedding(2)))
        .execute(&pool).await.unwrap();

        ran_with_hash(&pool, owner, "25 hours", Some("oldhash")).await;
        let wv_at = worldview_updated_at(&pool, owner).await;
        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        let (_o, token) = claimed[0];
        let frags = vec![FragmentInsert {
            instance_id: inst,
            content: "新世界第一幕".into(),
            embedding: unit_embedding(7),
        }];
        repo.persist_round(
            owner,
            &serde_json::json!({"arc": "新"}),
            &serde_json::json!({}),
            &frags,
            &[],
            &[],
            today,
            30,
            "newhash",
            true,
            Some(wv_at),
            token,
        )
        .await
        .unwrap();

        let frag_contents: Vec<String> =
            sqlx::query_scalar("SELECT content FROM engine.world_memories WHERE owner_uid = $1")
                .bind(owner)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            frag_contents,
            vec!["新世界第一幕".to_string()],
            "old fragments purged, new kept"
        );

        let posts: Vec<String> =
            sqlx::query_scalar("SELECT content FROM engine.world_posts WHERE owner_uid = $1")
                .bind(owner)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            posts,
            vec!["旧贴文".to_string()],
            "published kept, unpublished purged"
        );
        let comments: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.world_post_comments WHERE post_id = $1",
        )
        .bind(published)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(comments, 1, "user comment on published post kept");

        for table in [
            "persona_story_insights",
            "persona_story_events",
            "persona_story_memories",
        ] {
            let n: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM engine.{table} WHERE owner_uid = $1"
            ))
            .bind(owner)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(n, 0, "{table} purged on reset");
        }

        let (hash, set_at): (Option<String>, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT worldview_hash, worldview_set_at FROM engine.world_states WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(hash.as_deref(), Some("newhash"));
        assert!(set_at.is_some(), "reset stamps the era start");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_normal_stamps_hash_without_purge_or_era(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let inst = seed_instance(&pool, owner, "P", "active").await;
        let today = Utc::now().date_naive();
        sqlx::query(
            "INSERT INTO engine.persona_story_events (owner_uid, instance_id, category, content, story_date) \
             VALUES ($1, $2, 'work', '既有事件', current_date)",
        )
        .bind(owner).bind(inst).execute(&pool).await.unwrap();

        let wv_at = worldview_updated_at(&pool, owner).await;
        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        let (_o, token) = claimed[0];
        repo.persist_round(
            owner,
            &serde_json::json!({}),
            &serde_json::json!({}),
            &[],
            &[],
            &[],
            today,
            30,
            "h1",
            false,
            Some(wv_at),
            token,
        )
        .await
        .unwrap();

        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.persona_story_events WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "normal round purges nothing");
        let (hash, set_at): (Option<String>, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT worldview_hash, worldview_set_at FROM engine.world_states WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(hash.as_deref(), Some("h1"), "hash stamped every round");
        assert!(set_at.is_none(), "era untouched on normal rounds");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_reset_rolls_back_purge_on_lost_claim(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let inst = seed_instance(&pool, owner, "P", "active").await;
        sqlx::query(
            "INSERT INTO engine.persona_story_events (owner_uid, instance_id, category, content, story_date) \
             VALUES ($1, $2, 'work', '必须幸存', current_date)",
        )
        .bind(owner).bind(inst).execute(&pool).await.unwrap();
        ran_with_hash(&pool, owner, "25 hours", Some("oldhash")).await;
        let wv_at = worldview_updated_at(&pool, owner).await;
        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        let (_o, token1) = claimed[0];
        // A newer sweeper reclaims mid-round.
        sqlx::query(
            "UPDATE engine.world_states SET claimed_at = now() + interval '1 second' \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let result = repo
            .persist_round(
                owner,
                &serde_json::json!({}),
                &serde_json::json!({}),
                &[],
                &[],
                &[],
                Utc::now().date_naive(),
                30,
                "h",
                true,
                Some(wv_at),
                token1,
            )
            .await;
        assert!(result.is_err(), "lost claim must abort the reset");
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.persona_story_events WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "the purge must roll back with the transaction");
    }

    /// The P1 fix: a downstream worldview UPDATE that lands between the
    /// caller's `worldview_state` read and `persist_round`'s commit must
    /// abort the round rather than commit stale output — and, crucially,
    /// must leave `last_run_at` untouched so `claim_due`'s touch-dueness
    /// condition (`ww.updated_at > ws.last_run_at`) fires on the very next
    /// scan instead of waiting out the full interval.
    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_aborts_when_worldview_touched_mid_round(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let inst = seed_instance(&pool, owner, "P", "active").await;
        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        let (_o, token) = claimed[0];
        // The stale value: what a caller would have read at round start,
        // BEFORE the downstream update below.
        let stale_wv_at = worldview_updated_at(&pool, owner).await;

        // Downstream changes the worldview mid-round (trigger bumps
        // updated_at because content actually changed).
        set_worldview(&pool, owner, "科幻星际").await;
        let fresh_wv_at = worldview_updated_at(&pool, owner).await;
        assert!(
            fresh_wv_at > stale_wv_at,
            "content change must bump updated_at"
        );

        let frags = vec![FragmentInsert {
            instance_id: inst,
            content: "stale-content fragment".into(),
            embedding: unit_embedding(11),
        }];
        let result = repo
            .persist_round(
                owner,
                &serde_json::json!({"arc": "stale"}),
                &serde_json::json!({}),
                &frags,
                &[],
                &[],
                Utc::now().date_naive(),
                30,
                "stalehash",
                false,
                Some(stale_wv_at),
                token,
            )
            .await;
        assert!(
            result.is_err(),
            "a worldview touched mid-round must abort persist_round"
        );

        let version: i32 =
            sqlx::query_scalar("SELECT seed_version FROM engine.world_states WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(version, 1, "state update must roll back");
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.world_memories WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 0, "fragment insert must roll back too");

        // Mirror the real caller (pipeline/world.rs `direct_world`): on a
        // persist_round error it releases the claim so the owner isn't
        // stuck behind WORLD_CLAIM_STALE.
        repo.release_claim(owner, token).await.unwrap();

        // The point of the fix: last_run_at was never advanced, so the
        // owner is immediately due again under the touch-dueness rule —
        // no waiting out DAY-length interval.
        let reclaimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        assert_eq!(
            reclaimed.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            vec![owner],
            "aborted round must not blunt touch-dueness — owner re-claims next tick"
        );
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.3: for an owner without a worldview
    /// row the freshness guard holds as "still no row". A round that read
    /// none commits and stamps its hash and its era; a text written, or a row
    /// deleted, between the read and the commit aborts the round and leaves
    /// the owner due.
    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_holds_for_an_owner_without_a_worldview(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_without_worldview(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        seed_instance(&pool, owner, "P", "active").await;
        let today = Utc::now().date_naive();
        let round = |hash: &'static str, read: Option<DateTime<Utc>>, token| {
            let repo = WorldRepo { pool: &pool };
            async move {
                repo.persist_round(
                    owner,
                    &serde_json::json!({"arc": hash}),
                    &serde_json::json!({}),
                    &[],
                    &[],
                    &[],
                    today,
                    30,
                    hash,
                    true,
                    read,
                    token,
                )
                .await
            }
        };
        let state = || async {
            sqlx::query_as::<_, (i32, Option<String>, Option<DateTime<Utc>>)>(
                "SELECT seed_version, worldview_hash, worldview_set_at \
                 FROM engine.world_states WHERE owner_uid = $1",
            )
            .bind(owner)
            .fetch_one(&pool)
            .await
            .unwrap()
        };

        // Still no row: the first round commits, and stamps hash and era.
        let (_, token) = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()[0];
        round(NO_WORLDVIEW, None, token).await.unwrap();
        let (version, hash, set_at) = state().await;
        assert_eq!(version, 2);
        assert_eq!(hash.as_deref(), Some(NO_WORLDVIEW));
        assert!(set_at.is_some(), "the first round stamps the era");
        assert!(
            claimed_owners(&repo).await.is_empty(),
            "an owner that ran without a text waits for its interval"
        );

        // A text written mid-round: the round that read no row aborts, and
        // the owner is due at the next scan.
        ran_with_hash(&pool, owner, "25 hours", Some(NO_WORLDVIEW)).await;
        let (_, token) = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()[0];
        set_worldview(&pool, owner, "古代仙侠").await;
        assert!(round("stale", None, token).await.is_err());
        assert_eq!(state().await.1.as_deref(), Some(NO_WORLDVIEW));
        repo.release_claim(owner, token).await.unwrap();
        let (_, token) = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()[0];

        // The row deleted mid-round: the round that read it aborts too, and
        // the owner stays due by its hash.
        let read = worldview_updated_at(&pool, owner).await;
        round("hash-of-a-custom-text", Some(read), token)
            .await
            .unwrap();
        ran_with_hash(&pool, owner, "25 hours", Some("hash-of-a-custom-text")).await;
        let (_, token) = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap()[0];
        sqlx::query("DELETE FROM engine.world_worldviews WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert!(round("stale", Some(read), token).await.is_err());
        assert_eq!(state().await.1.as_deref(), Some("hash-of-a-custom-text"));
        repo.release_claim(owner, token).await.unwrap();
        sqlx::query("UPDATE engine.world_states SET last_run_at = now() WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            claimed_owners(&repo).await,
            vec![owner],
            "a deleted text is caught by the stored hash"
        );
    }

    #[sqlx::test]
    async fn town_enabled_reflects_enrollment_flag(pool: PgPool) {
        let owner = Uuid::new_v4();
        let repo = WorldRepo { pool: &pool };
        assert!(
            !repo.town_enabled(owner).await.unwrap(),
            "unenrolled ⇒ false"
        );
        enroll(&pool, owner).await;
        assert!(!repo.town_enabled(owner).await.unwrap(), "default false");
        sqlx::query("UPDATE engine.world_enrollments SET town_enabled = true WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo.town_enabled(owner).await.unwrap());
    }

    #[sqlx::test]
    async fn persist_round_inserts_scheduled_posts(pool: PgPool) {
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "P", "active").await;
        enroll(&pool, owner).await;
        let repo = WorldRepo { pool: &pool };
        repo.ensure_states_for_enrollments().await.unwrap();
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(24 * 3600),
                std::time::Duration::from_secs(1800),
                5,
                NO_WORLDVIEW,
                None,
            )
            .await
            .unwrap();
        let (_o, token) = claimed[0];
        let wv_at = worldview_updated_at(&pool, owner).await;

        let at = Utc::now() + chrono::Duration::hours(3);
        let posts = vec![PostInsert {
            instance_id: inst,
            content: "今天试了新的拉花".into(),
            scheduled_at: at,
        }];
        repo.persist_round(
            owner,
            &serde_json::json!({"arc": "a"}),
            &serde_json::json!({}),
            &[],
            &posts,
            &[],
            Utc::now().date_naive(),
            30,
            "h",
            false,
            Some(wv_at),
            token,
        )
        .await
        .unwrap();

        let (content, published_at): (String, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT content, published_at FROM engine.world_posts WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(content, "今天试了新的拉花");
        assert!(published_at.is_none(), "inserted unpublished");
    }

    #[sqlx::test]
    async fn stories_enabled_reflects_flag(pool: PgPool) {
        let repo = crate::world::WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        assert!(
            !repo.stories_enabled(owner).await.unwrap(),
            "unenrolled ⇒ false"
        );
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!repo.stories_enabled(owner).await.unwrap(), "default false");
        sqlx::query(
            "UPDATE engine.world_enrollments SET stories_enabled = true WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert!(repo.stories_enabled(owner).await.unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn fetch_digest_requires_enrollment_and_nonblank_entry(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let instance = seed_instance(&pool, owner, "D", "active").await;
        let other_instance = seed_instance(&pool, owner, "E", "active").await;

        // State without enrollment → None (unenrolled stops injection).
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) \
             VALUES ($1, '{}'::jsonb, $2)",
        )
        .bind(owner)
        .bind(serde_json::json!({ instance.to_string(): "近况摘要" }))
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(repo.fetch_digest(owner, instance).await.unwrap(), None);

        enroll(&pool, owner).await;
        assert_eq!(
            repo.fetch_digest(owner, instance).await.unwrap(),
            Some("近况摘要".to_string())
        );
        // Instance with no digest entry → None.
        assert_eq!(
            repo.fetch_digest(owner, other_instance).await.unwrap(),
            None
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_fragments_scopes_by_owner_and_instance(pool: PgPool) {
        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll(&pool, owner).await;
        repo.ensure_states_for_enrollments().await.unwrap();
        let a = seed_instance(&pool, owner, "A", "active").await;
        let b = seed_instance(&pool, owner, "B", "active").await;
        let today = Utc::now().date_naive();
        let wv_at = worldview_updated_at(&pool, owner).await;
        let claimed = repo
            .claim_due(DAY, STALE, 5, NO_WORLDVIEW, None)
            .await
            .unwrap();
        let (_o, token) = claimed[0];

        let frags = vec![
            FragmentInsert {
                instance_id: a,
                content: "near-a".into(),
                embedding: unit_embedding(42),
            },
            FragmentInsert {
                instance_id: a,
                content: "far-a".into(),
                embedding: unit_embedding(400),
            },
            FragmentInsert {
                instance_id: b,
                content: "near-b".into(),
                embedding: unit_embedding(42),
            },
        ];
        repo.persist_round(
            owner,
            &serde_json::json!({}),
            &serde_json::json!({}),
            &frags,
            &[],
            &[],
            today,
            30,
            "h",
            false,
            Some(wv_at),
            token,
        )
        .await
        .unwrap();

        let hits = repo
            .search_fragments(owner, a, &unit_embedding(42), 3)
            .await
            .unwrap();
        assert_eq!(hits.len(), 2, "only instance A's fragments");
        assert_eq!(hits[0], "near-a", "cosine order");
        assert!(!hits.contains(&"near-b".to_string()));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_directors_read_follows_the_filter_and_keeps_limits(pool: PgPool) {
        use eros_engine_core::memory_domain::{recall_filter, Domain};

        let repo = WorldRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id) VALUES ($1) RETURNING id",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mem = crate::memory::MemoryRepo { pool: &pool };
        for (seed, domain) in ["hobby", "romance", "limit", "kink"]
            .into_iter()
            .enumerate()
        {
            mem.upsert(
                crate::memory::MemoryLayer::Profile,
                session,
                owner,
                None,
                domain,
                &unit_embedding(seed),
                Some("preference"),
                Some(&serde_json::json!({ "domain": domain })),
            )
            .await
            .unwrap();
        }

        let cases = [
            (None, vec!["hobby", "kink", "limit", "romance"]),
            (
                Some(recall_filter(&[Domain::Everyday])),
                vec!["hobby", "limit"],
            ),
            (Some(recall_filter(&[])), vec!["limit"]),
        ];
        for (only, want) in cases {
            let mut got = repo
                .recent_extracted_memories(owner, 15, only.as_ref())
                .await
                .unwrap();
            got.sort();
            assert_eq!(got, want, "{only:?}");
        }
    }
}
