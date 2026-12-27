// SPDX-License-Identifier: AGPL-3.0-only
//! Views (`engine.user_views`): their evidence, the lines a reader takes them
//! from, and the reader's bookkeeping (spec
//! 2026-12-24-insight-3-0-views-design.md §5, §6).
//!
//! One reader works per user, across every persona. Its state is three columns
//! of `engine.user_metadata`: `views_read_through`, the `sent_at` it has read
//! up to; `views_claimed_at`, when the run in flight claimed the user, which is
//! also that claim's token; and `views_failures`, the failed runs in a row. No
//! count of pending lines is stored: unread lines are counted from the cursor
//! (§4.10). None of these statements writes `user_metadata.updated_at`, which
//! follows the facts kept about the user. A view's level is computed when the
//! view is read, from the evidence as it then is.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use eros_engine_core::views::{
    confidence, Cited, Confidence, Evidence, Line, Rule, Stance, Strength, ViewRef, Write,
};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::row_deletion::{RowDeletionRepo, KIND_VIEW};

/// The `views_claimed_at` a claim wrote.
pub type ClaimToken = DateTime<Utc>;

/// The failed runs in a row after which the reader gives up on a batch.
pub const MAX_VIEW_FAILURES: i16 = 3;

/// What a line is (§6.2), over `engine.chat_messages m` joined to its session
/// `s`. A product-QA question is marked on its own row after it is stored, and
/// that write can fail, so its answer is read too.
const IS_LINE: &str = "m.role = 'user' AND m.content ~ '\\S' \
     AND m.channel IS DISTINCT FROM 'product_qa' \
     AND NOT EXISTS (SELECT 1 FROM engine.chat_messages q \
                      WHERE q.user_message_id = m.id AND q.role = 'assistant' \
                        AND q.channel = 'product_qa') \
     AND COALESCE(m.metadata ->> 'image_edit', '') <> 'true' \
     AND NOT s.archived";

/// The columns of one [`ReadRow`].
const READ_COLUMNS: &str = "v.id, v.user_id, v.category, v.statement, v.created_at, v.updated_at, \
     e.stance, e.strength, m.sent_at, s.instance_id, m.session_id";

/// A view `v` joined to its evidence, one row a piece; a view with none is one
/// row whose evidence columns are null.
const READ_JOINS: &str = "LEFT JOIN engine.user_view_evidence e ON e.view_id = v.id \
     LEFT JOIN engine.chat_messages m ON m.id = e.message_id \
     LEFT JOIN engine.chat_sessions s ON s.id = m.session_id";

/// A line the user typed, with what stood before it.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct LineRow {
    pub id: Uuid,
    pub session_id: Uuid,
    /// The session's instance, or the session itself for a group.
    pub persona: Uuid,
    pub sent_at: DateTime<Utc>,
    pub content: String,
    /// The nearest earlier reply of the session that has text.
    pub prev_id: Option<Uuid>,
    pub prev: Option<String>,
    /// The user row before this one, typed or pressed, was answered with a
    /// refusal.
    pub refused: bool,
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ViewRow {
    pub id: Uuid,
    pub category: String,
    pub statement: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct EvidenceRow {
    pub view_id: Uuid,
    pub message_id: Uuid,
    pub persona: Uuid,
    pub sent_at: DateTime<Utc>,
    pub stance: String,
    pub strength: String,
}

impl EvidenceRow {
    pub fn cited(&self) -> Cited {
        Cited {
            line: Line {
                message: self.message_id,
                persona: self.persona,
                at: self.sent_at,
            },
            strength: Strength::parse(&self.strength).expect("the table checks the strength"),
            stance: Stance::parse(&self.stance).expect("the table checks the stance"),
        }
    }
}

/// One persona on one UTC day, on one side of a view. Exactly one of
/// `instance_id` and `session_id` is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scene {
    pub instance_id: Option<Uuid>,
    /// A group session, which has no instance.
    pub session_id: Option<Uuid>,
    pub day: NaiveDate,
    pub stance: Stance,
    /// The strongest of the scene's pieces.
    pub strength: Strength,
}

/// A view as read, with what its evidence says.
#[derive(Debug, Clone, PartialEq)]
pub struct LeveledView {
    pub id: Uuid,
    pub user_id: Uuid,
    pub category: String,
    pub statement: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// `None` when read without a rule.
    pub confidence: Option<Confidence>,
    /// The latest `sent_at` among the view's pieces.
    pub newest: Option<DateTime<Utc>>,
    /// Every scene, uncapped: by day, newest first, support before opposition,
    /// then by persona.
    pub scenes: Vec<Scene>,
}

#[derive(sqlx::FromRow)]
struct ReadRow {
    id: Uuid,
    user_id: Uuid,
    category: String,
    statement: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    stance: Option<String>,
    strength: Option<String>,
    sent_at: Option<DateTime<Utc>>,
    instance_id: Option<Uuid>,
    session_id: Option<Uuid>,
}

/// One extraction call, as `engine.view_extraction_events` holds it.
pub struct ViewEventInsert<'a> {
    pub run_id: Uuid,
    pub kind: &'a str,
    pub status: &'a str,
    pub first_message_id: Option<Uuid>,
    pub last_message_id: Option<Uuid>,
    pub lines: i32,
    /// Counts by operation.
    pub applied: serde_json::Value,
    /// Counts by reason.
    pub rejected: serde_json::Value,
    pub evicted: i32,
    pub generation_id: Option<String>,
}

pub struct UserViewRepo<'a> {
    pub pool: &'a PgPool,
}

impl UserViewRepo<'_> {
    /// The user's unread lines, counted no further than `bound`.
    pub async fn unread_count(&self, user_id: Uuid, bound: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(&format!(
            "SELECT count(*) FROM ( \
                 SELECT 1 FROM engine.chat_messages m \
                   JOIN engine.chat_sessions s ON s.id = m.session_id \
                  WHERE s.user_id = $1 AND {IS_LINE} \
                    AND m.sent_at > COALESCE((SELECT u.views_read_through \
                                                FROM engine.user_metadata u \
                                               WHERE u.user_id = $1), '-infinity') \
                  LIMIT $2) t"
        ))
        .bind(user_id)
        .bind(bound)
        .fetch_one(self.pool)
        .await
    }

    /// Every user holding an unread line, with the count, the most first and
    /// then by id. Erased users are left out; `only`, when set, keeps the count
    /// to those.
    pub async fn unread_by_user(
        &self,
        only: Option<&[Uuid]>,
    ) -> Result<Vec<(Uuid, i64)>, sqlx::Error> {
        sqlx::query_as(&format!(
            "SELECT s.user_id, count(*) AS unread \
               FROM engine.chat_messages m \
               JOIN engine.chat_sessions s ON s.id = m.session_id \
               LEFT JOIN engine.user_metadata u ON u.user_id = s.user_id \
              WHERE ($1::uuid[] IS NULL OR s.user_id = ANY($1)) \
                AND NOT EXISTS (SELECT 1 FROM engine.user_erasures e \
                                 WHERE e.user_id = s.user_id) \
                AND {IS_LINE} \
                AND m.sent_at > COALESCE(u.views_read_through, '-infinity') \
              GROUP BY s.user_id \
              ORDER BY count(*) DESC, s.user_id"
        ))
        .bind(only)
        .fetch_all(self.pool)
        .await
    }

    /// Every user with a session, by id. Erased users are left out; `only`,
    /// when set, keeps the list to those.
    pub async fn users_with_sessions(
        &self,
        only: Option<&[Uuid]>,
    ) -> Result<Vec<Uuid>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT DISTINCT s.user_id FROM engine.chat_sessions s \
              WHERE ($1::uuid[] IS NULL OR s.user_id = ANY($1)) \
                AND NOT EXISTS (SELECT 1 FROM engine.user_erasures e \
                                 WHERE e.user_id = s.user_id) \
              ORDER BY s.user_id",
        )
        .bind(only)
        .fetch_all(self.pool)
        .await
    }

    /// Move the cursor of every user [`Self::users_with_sessions`] names to
    /// now, never backwards, clear the failure streak of the passed-over
    /// batches, and return the users written.
    pub async fn skip_history(&self, only: Option<&[Uuid]>) -> Result<u64, sqlx::Error> {
        let mut written = 0;
        for user_id in self.users_with_sessions(only).await? {
            let mut tx = self.pool.begin().await?;
            hold_against_erase(&mut tx, user_id).await?;
            let done = sqlx::query(
                "INSERT INTO engine.user_metadata (user_id, views_read_through) \
                 SELECT $1, now() \
                  WHERE NOT EXISTS (SELECT 1 FROM engine.user_erasures WHERE user_id = $1) \
                 ON CONFLICT (user_id) DO UPDATE \
                    SET views_read_through = \
                            GREATEST(COALESCE(user_metadata.views_read_through, '-infinity'), \
                                     EXCLUDED.views_read_through), \
                        views_failures = 0",
            )
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            written += done.rows_affected();
        }
        Ok(written)
    }

    /// The oldest `limit` unread lines and every further one that shares the
    /// last one's `sent_at`, so a timestamp cursor skips nothing. Ordered by
    /// `(sent_at, id)`.
    pub async fn unread_lines(
        &self,
        user_id: Uuid,
        limit: i64,
    ) -> Result<Vec<LineRow>, sqlx::Error> {
        sqlx::query_as(&format!(
            "SELECT l.id, l.session_id, l.persona, l.sent_at, l.content, \
                    a.id AS prev_id, a.content AS prev, COALESCE(p.refused, false) AS refused \
               FROM (SELECT m.id, m.session_id, COALESCE(s.instance_id, s.id) AS persona, \
                            m.sent_at, m.content \
                       FROM engine.chat_messages m \
                       JOIN engine.chat_sessions s ON s.id = m.session_id \
                      WHERE s.user_id = $1 AND {IS_LINE} \
                        AND m.sent_at > COALESCE((SELECT u.views_read_through \
                                                    FROM engine.user_metadata u \
                                                   WHERE u.user_id = $1), '-infinity') \
                      ORDER BY m.sent_at \
                      FETCH FIRST ($2::bigint) ROWS WITH TIES) l \
               LEFT JOIN LATERAL ( \
                     SELECT x.id, x.content FROM engine.chat_messages x \
                      WHERE x.session_id = l.session_id AND x.role = 'assistant' \
                        AND x.channel IS DISTINCT FROM 'product_qa' AND x.content ~ '\\S' \
                        AND (x.sent_at, x.id) < (l.sent_at, l.id) \
                      ORDER BY x.sent_at DESC, x.id DESC LIMIT 1) a ON true \
               LEFT JOIN LATERAL ( \
                     SELECT x.metadata -> 'action' ->> 'response' = 'refuse' AS refused \
                       FROM engine.chat_messages x \
                      WHERE x.session_id = l.session_id AND x.role = 'user' \
                        AND (x.sent_at, x.id) < (l.sent_at, l.id) \
                      ORDER BY x.sent_at DESC, x.id DESC LIMIT 1) p ON true \
              ORDER BY l.sent_at, l.id"
        ))
        .bind(user_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// The user's views by `(created_at, id)`: the order a reader's input
    /// numbers them in.
    pub async fn views(&self, user_id: Uuid) -> Result<Vec<ViewRow>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, category, statement, created_at, updated_at FROM engine.user_views \
             WHERE user_id = $1 ORDER BY created_at, id",
        )
        .bind(user_id)
        .fetch_all(self.pool)
        .await
    }

    /// Every piece of evidence of the user's views, with its message's persona
    /// and time, by `(view_id, sent_at, message_id)`.
    pub async fn evidence(&self, user_id: Uuid) -> Result<Vec<EvidenceRow>, sqlx::Error> {
        sqlx::query_as(
            "SELECT e.view_id, e.message_id, COALESCE(s.instance_id, s.id) AS persona, \
                    m.sent_at, e.stance, e.strength \
               FROM engine.user_views v \
               JOIN engine.user_view_evidence e ON e.view_id = v.id \
               JOIN engine.chat_messages m ON m.id = e.message_id \
               JOIN engine.chat_sessions s ON s.id = m.session_id \
              WHERE v.user_id = $1 \
              ORDER BY e.view_id, m.sent_at, e.message_id",
        )
        .bind(user_id)
        .fetch_all(self.pool)
        .await
    }

    /// Every view of the user, newest created first, with its level under
    /// `rule`.
    pub async fn read(
        &self,
        user_id: Uuid,
        rule: Option<&Rule>,
    ) -> Result<Vec<LeveledView>, sqlx::Error> {
        let rows: Vec<ReadRow> = sqlx::query_as(&format!(
            "SELECT {READ_COLUMNS} FROM engine.user_views v {READ_JOINS} \
              WHERE v.user_id = $1 \
              ORDER BY v.created_at DESC, v.id DESC, m.sent_at, e.message_id, e.stance"
        ))
        .bind(user_id)
        .fetch_all(self.pool)
        .await?;
        Ok(leveled(&rows, rule))
    }

    /// The views strictly after `(since, after_id)` in `(updated_at, id)`
    /// order, at most `limit`, each with its level under `rule`.
    pub async fn list_changes(
        &self,
        since: DateTime<Utc>,
        after_id: Uuid,
        limit: i64,
        rule: Option<&Rule>,
    ) -> Result<Vec<LeveledView>, sqlx::Error> {
        // The page is cut over views, before the joins, so it never splits a
        // view's evidence.
        let rows: Vec<ReadRow> = sqlx::query_as(&format!(
            "SELECT {READ_COLUMNS} \
               FROM (SELECT * FROM engine.user_views \
                      WHERE (updated_at, id) > ($1, $2) \
                      ORDER BY updated_at, id \
                      LIMIT $3) v {READ_JOINS} \
              ORDER BY v.updated_at, v.id, m.sent_at, e.message_id, e.stance"
        ))
        .bind(since)
        .bind(after_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        Ok(leveled(&rows, rule))
    }

    /// The instant of the owner's last view delete: the floor under the action
    /// presses counted for the user. `None` when the owner has deleted none.
    pub async fn presses_after(&self, user_id: Uuid) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
        let floor: Option<Option<DateTime<Utc>>> = sqlx::query_scalar(
            "SELECT views_presses_after FROM engine.user_metadata WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(floor.flatten())
    }

    /// Delete one view of the user and leave its tombstone; the evidence goes
    /// with the view, `views_presses_after` is set to this instant and the
    /// user's bio is cleared. `false` when the user has no such view. The user's `user_metadata` row is locked
    /// first: a run's [`Self::apply`] holds it until it commits, so the delete
    /// lands wholly before a run's writes or wholly after them.
    pub async fn delete_owned(&self, user_id: Uuid, view_id: Uuid) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT 1 FROM engine.user_metadata WHERE user_id = $1 FOR UPDATE")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        let gone = sqlx::query("DELETE FROM engine.user_views WHERE id = $2 AND user_id = $1")
            .bind(user_id)
            .bind(view_id)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
        if gone {
            RowDeletionRepo::insert_in_tx(&mut tx, KIND_VIEW, view_id).await?;
            sqlx::query(
                "UPDATE engine.user_metadata SET views_presses_after = clock_timestamp() \
                  WHERE user_id = $1",
            )
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
            crate::user_bio::clear_in_tx(&mut tx, user_id).await?;
        }
        tx.commit().await?;
        Ok(gone)
    }

    /// Claim the user for one run. `None` while another claim younger than
    /// `stale` holds them, and for an erased user.
    pub async fn claim(
        &self,
        user_id: Uuid,
        stale: Duration,
    ) -> Result<Option<ClaimToken>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        hold_against_erase(&mut tx, user_id).await?;
        let token = sqlx::query_scalar(
            "INSERT INTO engine.user_metadata (user_id, views_claimed_at) \
             SELECT $1, clock_timestamp() \
              WHERE NOT EXISTS (SELECT 1 FROM engine.user_erasures WHERE user_id = $1) \
             ON CONFLICT (user_id) DO UPDATE SET views_claimed_at = EXCLUDED.views_claimed_at \
              WHERE user_metadata.views_claimed_at IS NULL \
                 OR user_metadata.views_claimed_at < now() - make_interval(secs => $2::float8) \
             RETURNING views_claimed_at",
        )
        .bind(user_id)
        .bind(stale.as_secs() as i64)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(token)
    }

    /// Claim up to `limit` users that are due: idle for `idle`, active since
    /// their cursor and holding `min_lines` unread lines, the longest idle
    /// first. `only_users`, when set, keeps the claim to those. Each user comes
    /// with its claim's token. A claim that errors is logged and left out, so
    /// the claims already taken still reach the caller.
    pub async fn claim_due(
        &self,
        idle: Duration,
        stale: Duration,
        min_lines: i64,
        only_users: Option<&[Uuid]>,
        limit: i64,
    ) -> Result<Vec<(Uuid, ClaimToken)>, sqlx::Error> {
        let due: Vec<Uuid> = sqlx::query_scalar(&format!(
            "SELECT o.user_id \
               FROM engine.chat_sessions o \
               LEFT JOIN engine.user_metadata u ON u.user_id = o.user_id \
              WHERE ($5::uuid[] IS NULL OR o.user_id = ANY($5)) \
                AND NOT EXISTS (SELECT 1 FROM engine.user_erasures e \
                                 WHERE e.user_id = o.user_id) \
              GROUP BY o.user_id, u.views_read_through, u.views_claimed_at \
             HAVING max(o.last_active_at) < now() - make_interval(secs => $1::float8) \
                AND max(o.last_active_at) > COALESCE(u.views_read_through, '-infinity') \
                AND (u.views_claimed_at IS NULL \
                     OR u.views_claimed_at < now() - make_interval(secs => $2::float8)) \
                AND (SELECT count(*) FROM ( \
                         SELECT 1 FROM engine.chat_messages m \
                           JOIN engine.chat_sessions s ON s.id = m.session_id \
                          WHERE s.user_id = o.user_id AND {IS_LINE} \
                            AND m.sent_at > COALESCE(u.views_read_through, '-infinity') \
                          LIMIT $3) t) >= $3 \
              ORDER BY max(o.last_active_at) \
              LIMIT $4"
        ))
        .bind(idle.as_secs() as i64)
        .bind(stale.as_secs() as i64)
        .bind(min_lines)
        .bind(limit)
        .bind(only_users)
        .fetch_all(self.pool)
        .await?;
        let mut claimed = Vec::with_capacity(due.len());
        for user_id in due {
            match self.claim(user_id, stale).await {
                Ok(Some(token)) => claimed.push((user_id, token)),
                Ok(None) => {}
                Err(e) => tracing::warn!(%user_id, "view extraction: claim failed: {e}"),
            }
        }
        Ok(claimed)
    }

    /// Restart the claim's stale clock. Returns the new token, or `None` when
    /// `token` is no longer the claim.
    pub async fn refresh_claim(
        &self,
        user_id: Uuid,
        token: ClaimToken,
    ) -> Result<Option<ClaimToken>, sqlx::Error> {
        sqlx::query_scalar(
            "UPDATE engine.user_metadata SET views_claimed_at = clock_timestamp() \
             WHERE user_id = $1 AND views_claimed_at = $2 \
             RETURNING views_claimed_at",
        )
        .bind(user_id)
        .bind(token)
        .fetch_optional(self.pool)
        .await
    }

    /// Free the claim and settle nothing.
    pub async fn release(&self, user_id: Uuid, token: ClaimToken) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.user_metadata SET views_claimed_at = NULL \
             WHERE user_id = $1 AND views_claimed_at = $2",
        )
        .bind(user_id)
        .bind(token)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Store one run's writes, move the cursor to `read_through` and release
    /// the claim, all in one transaction. `false` when `token` is no longer the
    /// claim, and then nothing was written.
    ///
    /// No evidence is written on a message of an archived session, by a citation
    /// or by a merge. A revision none of whose cited messages can be evidence is
    /// not applied, and neither is the merge it came with. An added view left with nothing to cite is not written,
    /// nor is any later citation of it, and a write naming a view the user no
    /// longer has is skipped.
    ///
    /// The cited sessions are locked before the claim's row: an erasure locks
    /// the user's sessions and then deletes that row, so the other order could
    /// deadlock with it.
    pub async fn apply(
        &self,
        user_id: Uuid,
        token: ClaimToken,
        writes: &[Write],
        read_through: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let citable = lock_citable(&mut tx, user_id, writes).await?;
        let held = sqlx::query(
            "SELECT 1 FROM engine.user_metadata \
             WHERE user_id = $1 AND views_claimed_at = $2 FOR UPDATE",
        )
        .bind(user_id)
        .bind(token)
        .fetch_optional(&mut *tx)
        .await?;
        if held.is_none() {
            tx.rollback().await?;
            return Ok(false);
        }

        let changed = write_views(&mut tx, user_id, writes, &citable).await?;
        sqlx::query(
            "UPDATE engine.user_views SET updated_at = now() \
             WHERE id = ANY($2) AND user_id = $1",
        )
        .bind(user_id)
        .bind(changed.into_iter().collect::<Vec<_>>())
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE engine.user_metadata \
                SET views_read_through = \
                        GREATEST(COALESCE(views_read_through, '-infinity'), $2), \
                    views_failures = 0, \
                    views_claimed_at = NULL \
              WHERE user_id = $1",
        )
        .bind(user_id)
        .bind(read_through)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Settle a failed run: the streak grows and the claim is released, and the
    /// cursor stays so the batch is read again. The failure that reaches
    /// [`MAX_VIEW_FAILURES`] gives up on the batch instead: the cursor moves to
    /// `read_through` and the streak restarts.
    pub async fn finish_failed(
        &self,
        user_id: Uuid,
        token: ClaimToken,
        read_through: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.user_metadata \
                SET views_read_through = CASE WHEN views_failures + 1 >= $4 \
                        THEN GREATEST(COALESCE(views_read_through, '-infinity'), $3) \
                        ELSE views_read_through END, \
                    views_failures = CASE WHEN views_failures + 1 >= $4 \
                        THEN 0 ELSE views_failures + 1 END, \
                    views_claimed_at = NULL \
              WHERE user_id = $1 AND views_claimed_at = $2",
        )
        .bind(user_id)
        .bind(token)
        .bind(read_through)
        .bind(MAX_VIEW_FAILURES)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    pub async fn record_event(&self, ev: ViewEventInsert<'_>) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO engine.view_extraction_events \
                 (run_id, kind, status, first_message_id, last_message_id, lines, \
                  applied, rejected, evicted, generation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(ev.run_id)
        .bind(ev.kind)
        .bind(ev.status)
        .bind(ev.first_message_id)
        .bind(ev.last_message_id)
        .bind(ev.lines)
        .bind(ev.applied)
        .bind(ev.rejected)
        .bind(ev.evicted)
        .bind(ev.generation_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }
}

/// The views of `rows`, in their order; the rows of one view stand together.
fn leveled(rows: &[ReadRow], rule: Option<&Rule>) -> Vec<LeveledView> {
    rows.chunk_by(|a, b| a.id == b.id)
        .map(|rows| {
            let mut evidence = Vec::new();
            let mut newest = None;
            let mut scenes: BTreeMap<(Reverse<NaiveDate>, bool, Uuid), Scene> = BTreeMap::new();
            for row in rows {
                let (Some(stance), Some(strength), Some(sent_at), Some(session_id)) =
                    (&row.stance, &row.strength, row.sent_at, row.session_id)
                else {
                    continue;
                };
                let piece = Evidence {
                    persona: row.instance_id.unwrap_or(session_id),
                    day: sent_at.date_naive(),
                    strength: Strength::parse(strength).expect("the table checks the strength"),
                    stance: Stance::parse(stance).expect("the table checks the stance"),
                };
                evidence.push(piece);
                newest = newest.max(Some(sent_at));
                let key = (
                    Reverse(piece.day),
                    piece.stance == Stance::Oppose,
                    piece.persona,
                );
                let scene = scenes.entry(key).or_insert(Scene {
                    instance_id: row.instance_id,
                    session_id: row.instance_id.is_none().then_some(session_id),
                    day: piece.day,
                    stance: piece.stance,
                    strength: piece.strength,
                });
                scene.strength = scene.strength.max(piece.strength);
            }
            let view = &rows[0];
            LeveledView {
                id: view.id,
                user_id: view.user_id,
                category: view.category.clone(),
                statement: view.statement.clone(),
                created_at: view.created_at,
                updated_at: view.updated_at,
                confidence: rule.map(|rule| confidence(&evidence, rule)),
                newest,
                scenes: scenes.into_values().collect(),
            }
        })
        .collect()
}

/// Hold one of the user's sessions `FOR SHARE` for the rest of `tx`. An
/// erasure commits its tombstone and then locks every one of those rows before
/// it deletes, so a write made under this lock either lands first and is
/// deleted, or runs in a later statement, which sees the tombstone. One row is
/// enough, and holding only one means never waiting on a second.
pub(crate) async fn hold_against_erase(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT 1 FROM engine.chat_sessions WHERE user_id = $1 ORDER BY id LIMIT 1 FOR SHARE",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The messages the writes may put evidence on: those they cite or revise by,
/// and those the
/// views they merge away rest on, outside any archived session, locked so that
/// neither an archive nor a delete lands before `tx` ends.
async fn lock_citable(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    writes: &[Write],
) -> Result<HashSet<Uuid>, sqlx::Error> {
    let mut cited = Vec::new();
    let mut merged = Vec::new();
    for write in writes {
        match write {
            Write::Cite { message, .. } => cited.push(*message),
            Write::Merge { from, .. } => merged.push(*from),
            Write::Revise { cites, .. } => cited.extend(cites),
            _ => {}
        }
    }
    let citable: Vec<Uuid> = sqlx::query_scalar(
        "SELECT m.id FROM engine.chat_messages m \
           JOIN engine.chat_sessions s ON s.id = m.session_id \
          WHERE m.id = ANY($1::uuid[] || ARRAY( \
                    SELECT e.message_id FROM engine.user_view_evidence e \
                      JOIN engine.user_views v ON v.id = e.view_id \
                     WHERE v.id = ANY($2) AND v.user_id = $3)) \
            AND NOT s.archived \
            FOR SHARE OF s FOR KEY SHARE OF m",
    )
    .bind(cited)
    .bind(merged)
    .bind(user_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(citable.into_iter().collect())
}

/// Apply the writes in order and return the views they changed.
async fn write_views(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    writes: &[Write],
    citable: &HashSet<Uuid>,
) -> Result<HashSet<Uuid>, sqlx::Error> {
    let supported: HashSet<usize> = writes
        .iter()
        .filter_map(|write| match write {
            Write::Cite {
                view: ViewRef::New(new),
                message,
                ..
            } if citable.contains(message) => Some(*new),
            _ => None,
        })
        .collect();
    let uncitable = |cites: &[Uuid]| !cites.iter().any(|m| citable.contains(m));
    let mut added = HashMap::new();
    let mut changed = HashSet::new();
    let mut writes = writes.iter().peekable();
    while let Some(write) = writes.next() {
        match write {
            Write::Add {
                new,
                category,
                statement,
            } => {
                if !supported.contains(new) {
                    continue;
                }
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO engine.user_views (user_id, category, statement) \
                     VALUES ($1, $2, $3) RETURNING id",
                )
                .bind(user_id)
                .bind(category.as_str())
                .bind(statement)
                .fetch_one(&mut **tx)
                .await?;
                added.insert(*new, id);
            }
            Write::Revise {
                view,
                statement,
                cites,
            } => {
                if uncitable(cites) {
                    continue;
                }
                sqlx::query(
                    "UPDATE engine.user_views SET statement = $3 WHERE id = $2 AND user_id = $1",
                )
                .bind(user_id)
                .bind(view)
                .bind(statement)
                .execute(&mut **tx)
                .await?;
                changed.insert(*view);
            }
            Write::Merge { from, into } => {
                if matches!(
                    writes.peek(),
                    Some(Write::Revise { view, cites, .. }) if view == into && uncitable(cites)
                ) {
                    continue;
                }
                sqlx::query(
                    "INSERT INTO engine.user_view_evidence AS held \
                         (view_id, message_id, stance, strength) \
                     SELECT k.id, e.message_id, e.stance, e.strength \
                       FROM engine.user_view_evidence e \
                       JOIN engine.user_views g ON g.id = e.view_id AND g.user_id = $1 \
                       JOIN engine.user_views k ON k.id = $3 AND k.user_id = $1 \
                      WHERE e.view_id = $2 AND e.message_id = ANY($4) \
                     ON CONFLICT (view_id, message_id, stance) \
                     DO UPDATE SET strength = EXCLUDED.strength \
                      WHERE array_position(ARRAY['weak','strong','stated'], EXCLUDED.strength) \
                          > array_position(ARRAY['weak','strong','stated'], held.strength)",
                )
                .bind(user_id)
                .bind(from)
                .bind(into)
                .bind(citable.iter().copied().collect::<Vec<_>>())
                .execute(&mut **tx)
                .await?;
                let gone = sqlx::query(
                    "DELETE FROM engine.user_views WHERE id = $2 AND user_id = $1 \
                        AND EXISTS (SELECT 1 FROM engine.user_views \
                                     WHERE id = $3 AND user_id = $1)",
                )
                .bind(user_id)
                .bind(from)
                .bind(into)
                .execute(&mut **tx)
                .await?;
                if gone.rows_affected() > 0 {
                    RowDeletionRepo::insert_in_tx(tx, KIND_VIEW, *from).await?;
                    changed.insert(*into);
                }
            }
            Write::Evict { view } => {
                let gone =
                    sqlx::query("DELETE FROM engine.user_views WHERE id = $2 AND user_id = $1")
                        .bind(user_id)
                        .bind(view)
                        .execute(&mut **tx)
                        .await?;
                if gone.rows_affected() > 0 {
                    RowDeletionRepo::insert_in_tx(tx, KIND_VIEW, *view).await?;
                }
            }
            Write::Cite {
                view,
                message,
                stance,
                strength,
            } => {
                let view = match view {
                    ViewRef::Stored(id) => Some(*id),
                    ViewRef::New(new) => added.get(new).copied(),
                };
                let Some(view) = view.filter(|_| citable.contains(message)) else {
                    continue;
                };
                let cited = sqlx::query(
                    "INSERT INTO engine.user_view_evidence AS held \
                         (view_id, message_id, stance, strength) \
                     SELECT id, $3, $4, $5 FROM engine.user_views \
                      WHERE id = $2 AND user_id = $1 \
                     ON CONFLICT (view_id, message_id, stance) \
                     DO UPDATE SET strength = EXCLUDED.strength \
                      WHERE array_position(ARRAY['weak','strong','stated'], EXCLUDED.strength) \
                          > array_position(ARRAY['weak','strong','stated'], held.strength)",
                )
                .bind(user_id)
                .bind(view)
                .bind(message)
                .bind(stance.as_str())
                .bind(strength.as_str())
                .execute(&mut **tx)
                .await?;
                if cited.rows_affected() > 0 {
                    changed.insert(view);
                }
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::erasure::ErasureRepo;
    use crate::row_deletion::KIND_VIEW;
    use crate::testutil::{seed_erasure, seed_generation, seed_persona_instance, seed_session};
    use chrono::{DateTime, TimeZone, Utc};
    use eros_engine_core::views::{
        Category, Confidence, Level, Rule, Stance, Strength, ViewRef, Write,
    };
    use serde_json::json;
    use sqlx::PgPool;
    use std::time::Duration;
    use uuid::Uuid;

    const STALE: Duration = Duration::from_secs(600);
    const IDLE: Duration = Duration::from_secs(3600);

    /// Minutes after `2026-12-01T00:00:00Z`.
    fn at(minute: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap() + chrono::Duration::minutes(minute)
    }

    fn repo(pool: &PgPool) -> UserViewRepo<'_> {
        UserViewRepo { pool }
    }

    /// A user with one live 1:1 session: `(user, instance, session)`.
    async fn seed_user(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(pool, user).await;
        let session = seed_session(pool, user, instance, false).await;
        (user, instance, session)
    }

    async fn session_on(pool: &PgPool, user: Uuid, instance: Option<Uuid>, channel: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(user)
        .bind(instance)
        .bind(channel)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn message(
        pool: &PgPool,
        session: Uuid,
        role: &str,
        minute: i64,
        content: &str,
        channel: Option<&str>,
        metadata: Option<serde_json::Value>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, sent_at, channel, metadata) \
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        )
        .bind(session)
        .bind(role)
        .bind(content)
        .bind(at(minute))
        .bind(channel)
        .bind(metadata)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn typed(pool: &PgPool, session: Uuid, minute: i64) -> Uuid {
        message(pool, session, "user", minute, "想去海边", None, None).await
    }

    async fn archive(pool: &PgPool, session: Uuid) {
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(session)
            .execute(pool)
            .await
            .unwrap();
    }

    async fn set_cursor(pool: &PgPool, user: Uuid, minute: i64) {
        sqlx::query(
            "INSERT INTO engine.user_metadata (user_id, views_read_through) VALUES ($1, $2) \
             ON CONFLICT (user_id) DO UPDATE SET views_read_through = EXCLUDED.views_read_through",
        )
        .bind(user)
        .bind(at(minute))
        .execute(pool)
        .await
        .unwrap();
    }

    /// `(views_read_through, views_claimed_at, views_failures, fame)`.
    async fn state(
        pool: &PgPool,
        user: Uuid,
    ) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>, i16, f64) {
        sqlx::query_as(
            "SELECT views_read_through, views_claimed_at, views_failures, fame \
               FROM engine.user_metadata WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn age_claim(pool: &PgPool, user: Uuid, minutes: i32) {
        sqlx::query(
            "UPDATE engine.user_metadata \
                SET views_claimed_at = now() - make_interval(mins => $2) WHERE user_id = $1",
        )
        .bind(user)
        .bind(minutes)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn claimed(pool: &PgPool, user: Uuid) -> ClaimToken {
        repo(pool).claim(user, STALE).await.unwrap().unwrap()
    }

    /// Claim and apply `writes`, leaving the cursor at minute `through`.
    async fn applied(pool: &PgPool, user: Uuid, writes: &[Write], through: i64) {
        let token = claimed(pool, user).await;
        assert!(repo(pool)
            .apply(user, token, writes, at(through))
            .await
            .unwrap());
    }

    fn add(new: usize, statement: &str) -> Write {
        Write::Add {
            new,
            category: Category::Love,
            statement: statement.to_string(),
        }
    }

    fn cite(view: ViewRef, message: Uuid, stance: Stance, strength: Strength) -> Write {
        Write::Cite {
            view,
            message,
            stance,
            strength,
        }
    }

    /// A stored view that holds no evidence.
    async fn bare_view(pool: &PgPool, user: Uuid, statement: &str) {
        sqlx::query(
            "INSERT INTO engine.user_views (user_id, category, statement) \
             VALUES ($1, 'love', $2)",
        )
        .bind(user)
        .bind(statement)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn view_named(pool: &PgPool, user: Uuid, statement: &str) -> ViewRow {
        repo(pool)
            .views(user)
            .await
            .unwrap()
            .into_iter()
            .find(|v| v.statement == statement)
            .unwrap()
    }

    /// The evidence of one view as `(message, stance, strength)`.
    async fn pieces(pool: &PgPool, user: Uuid, view: Uuid) -> Vec<(Uuid, String, String)> {
        repo(pool)
            .evidence(user)
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.view_id == view)
            .map(|e| (e.message_id, e.stance, e.strength))
            .collect()
    }

    fn piece(message: Uuid, stance: &str, strength: &str) -> (Uuid, String, String) {
        (message, stance.to_string(), strength.to_string())
    }

    async fn tombstones(pool: &PgPool) -> Vec<(String, Uuid)> {
        sqlx::query_as("SELECT kind, id FROM engine.row_deletions ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    fn is_check_violation<T: std::fmt::Debug>(result: Result<T, sqlx::Error>) -> bool {
        matches!(&result, Err(sqlx::Error::Database(e)) if e.is_check_violation())
    }

    #[sqlx::test]
    async fn the_tables_are_locked_down_and_checked(pool: PgPool) {
        for table in ["user_views", "user_view_evidence", "view_extraction_events"] {
            let locked: bool = sqlx::query_scalar(
                "SELECT relrowsecurity FROM pg_class \
                  WHERE oid = ('engine.' || $1)::regclass",
            )
            .bind(table)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(locked, "{table}");
        }

        let (_, _, session) = seed_user(&pool).await;
        let line = typed(&pool, session, 1).await;
        let view = |category: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO engine.user_views (user_id, category, statement) \
                 VALUES (gen_random_uuid(), $1, 'x') RETURNING id",
            )
            .bind(category)
            .fetch_one(&pool)
        };
        assert!(is_check_violation(view("job").await));
        let id = view("taste").await.unwrap();

        for (stance, strength) in [("maybe", "weak"), ("support", "certain")] {
            let result = sqlx::query(
                "INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(id)
            .bind(line)
            .bind(stance)
            .bind(strength)
            .execute(&pool)
            .await;
            assert!(is_check_violation(result), "{stance} {strength}");
        }

        for (kind, status) in [("replay", "ok"), ("run", "done")] {
            let result = repo(&pool)
                .record_event(ViewEventInsert {
                    run_id: Uuid::new_v4(),
                    kind,
                    status,
                    first_message_id: None,
                    last_message_id: None,
                    lines: 0,
                    applied: json!({}),
                    rejected: json!({}),
                    evicted: 0,
                    generation_id: None,
                })
                .await;
            assert!(is_check_violation(result), "{kind} {status}");
        }
    }

    #[sqlx::test]
    async fn what_a_line_is(pool: PgPool) {
        let (user, instance, session) = seed_user(&pool).await;
        let voice_instance = seed_persona_instance(&pool, user).await;
        let voice = session_on(&pool, user, Some(voice_instance), "voice").await;
        let group = session_on(&pool, user, None, "group").await;
        let activity_instance = seed_persona_instance(&pool, user).await;
        let activity = session_on(&pool, user, Some(activity_instance), "activity").await;
        let old_instance = seed_persona_instance(&pool, user).await;
        let archived = seed_session(&pool, user, old_instance, true).await;
        let (_, _, other) = seed_user(&pool).await;

        let action = json!({"action": {"kind": "hug"}});
        let plain = typed(&pool, session, 1).await;
        let acted = message(
            &pool,
            session,
            "user",
            2,
            "抱抱",
            None,
            Some(action.clone()),
        )
        .await;
        message(&pool, session, "user", 3, "", None, Some(action)).await;
        message(&pool, session, "user", 4, "  \n", None, None).await;
        message(
            &pool,
            session,
            "user",
            5,
            "怎么充值",
            Some("product_qa"),
            None,
        )
        .await;
        let edit = json!({"image_edit": true});
        message(&pool, session, "user", 6, "换套衣服", None, Some(edit)).await;
        let spoken = message(&pool, voice, "user", 7, "喂", Some("voice"), None).await;
        let in_group = typed(&pool, group, 8).await;
        let in_activity = typed(&pool, activity, 9).await;
        typed(&pool, archived, 10).await;
        message(&pool, session, "assistant", 11, "好呀", None, None).await;
        message(&pool, session, "system_error", 12, "boom", None, None).await;
        typed(&pool, other, 13).await;

        let lines = repo(&pool).unread_lines(user, 100).await.unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|l| (l.id, l.session_id, l.persona))
                .collect::<Vec<_>>(),
            [
                (plain, session, instance),
                (acted, session, instance),
                (spoken, voice, voice_instance),
                (in_group, group, group),
                (in_activity, activity, activity_instance),
            ]
        );
        assert_eq!(lines[0].sent_at, at(1));
        assert_eq!(lines[1].content, "抱抱");
        assert_eq!(repo(&pool).unread_count(user, 100).await.unwrap(), 5);
        assert_eq!(repo(&pool).unread_count(user, 3).await.unwrap(), 3);
    }

    #[sqlx::test]
    async fn a_line_carries_the_reply_before_it_and_whether_she_had_refused(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let say = |role: &'static str, minute, content: &'static str, channel| {
            message(&pool, session, role, minute, content, channel, None)
        };
        let a1 = say("assistant", 1, "你好呀", None).await;
        let u1 = say("user", 2, "一", None).await;
        let u2 = say("user", 3, "二", None).await;
        let refused = json!({"action": {"response": "refuse"}});
        message(&pool, session, "user", 4, "", None, Some(refused)).await;
        say("assistant", 5, "", None).await;
        let u3 = say("user", 6, "三", None).await;
        say("assistant", 7, "充值在设置里", Some("product_qa")).await;
        let u4 = say("user", 8, "四", None).await;
        let bare_instance = seed_persona_instance(&pool, user).await;
        let bare = seed_session(&pool, user, bare_instance, false).await;
        let first = typed(&pool, bare, 9).await;

        let got: Vec<_> = repo(&pool)
            .unread_lines(user, 100)
            .await
            .unwrap()
            .into_iter()
            .map(|l| (l.id, l.prev_id, l.prev, l.refused))
            .collect();
        let before = Some("你好呀".to_string());
        assert_eq!(
            got,
            [
                (u1, Some(a1), before.clone(), false),
                (u2, Some(a1), before.clone(), false),
                (u3, Some(a1), before.clone(), true),
                (u4, Some(a1), before, false),
                (first, None, None, false),
            ]
        );
    }

    #[sqlx::test]
    async fn a_batch_starts_after_the_cursor_and_never_splits_a_timestamp(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let other_instance = seed_persona_instance(&pool, user).await;
        let other = seed_session(&pool, user, other_instance, false).await;
        let one = typed(&pool, session, 1).await;
        let two = typed(&pool, session, 2).await;
        let mut tied = [typed(&pool, session, 3).await, typed(&pool, other, 3).await];
        tied.sort();
        let four = typed(&pool, session, 4).await;
        let ids = |lines: Vec<LineRow>| lines.into_iter().map(|l| l.id).collect::<Vec<_>>();

        let batch = repo(&pool).unread_lines(user, 3).await.unwrap();
        assert_eq!(ids(batch), [one, two, tied[0], tied[1]]);

        set_cursor(&pool, user, 3).await;
        let rest = repo(&pool).unread_lines(user, 3).await.unwrap();
        assert_eq!(ids(rest), [four]);
        assert_eq!(repo(&pool).unread_count(user, 10).await.unwrap(), 1);
    }

    #[sqlx::test]
    async fn a_claim_is_exclusive_until_settled_or_stale(pool: PgPool) {
        let user = Uuid::new_v4();
        let views = repo(&pool);
        let first = claimed(&pool, user).await;
        assert_eq!(state(&pool, user).await, (None, Some(first), 0, 0.0));
        assert_eq!(views.claim(user, STALE).await.unwrap(), None);

        age_claim(&pool, user, 9).await;
        assert_eq!(views.claim(user, STALE).await.unwrap(), None);
        age_claim(&pool, user, 11).await;
        let second = claimed(&pool, user).await;
        assert_ne!(second, first);

        assert_eq!(views.refresh_claim(user, first).await.unwrap(), None);
        let third = views.refresh_claim(user, second).await.unwrap().unwrap();
        assert!(third > second);
        views.release(user, second).await.unwrap();
        assert_eq!(state(&pool, user).await.1, Some(third));
        views.release(user, third).await.unwrap();
        assert_eq!(state(&pool, user).await, (None, None, 0, 0.0));

        let (a, b) = tokio::join!(views.claim(user, STALE), views.claim(user, STALE));
        assert_eq!(
            [a.unwrap(), b.unwrap()].iter().flatten().count(),
            1,
            "one of two claims at once"
        );

        let erased = Uuid::new_v4();
        seed_erasure(&pool, erased).await;
        assert_eq!(views.claim(erased, STALE).await.unwrap(), None);
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.user_metadata WHERE user_id = $1")
                .bind(erased)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0);
    }

    /// A user last active `ago_mins` ago who typed `lines` lines, at minutes
    /// 1 onwards.
    async fn seed_due(pool: &PgPool, ago_mins: i32, lines: i64) -> Uuid {
        let (user, _, session) = seed_user(pool).await;
        for minute in 1..=lines {
            typed(pool, session, minute).await;
        }
        sqlx::query(
            "UPDATE engine.chat_sessions \
                SET last_active_at = now() - make_interval(mins => $2) WHERE id = $1",
        )
        .bind(session)
        .bind(ago_mins)
        .execute(pool)
        .await
        .unwrap();
        user
    }

    async fn due(pool: &PgPool, only: Option<&[Uuid]>, limit: i64) -> Vec<Uuid> {
        repo(pool)
            .claim_due(IDLE, STALE, 2, only, limit)
            .await
            .unwrap()
            .into_iter()
            .map(|(user, _)| user)
            .collect()
    }

    #[sqlx::test]
    async fn claim_due_takes_idle_users_with_enough_unread_lines(pool: PgPool) {
        let idle = seed_due(&pool, 120, 2).await;
        let busy = seed_due(&pool, 10, 5).await;
        let few = seed_due(&pool, 180, 1).await;
        let read = seed_due(&pool, 120, 3).await;
        set_cursor(&pool, read, 3).await;
        let erased = seed_due(&pool, 120, 3).await;
        seed_erasure(&pool, erased).await;
        let held = seed_due(&pool, 120, 3).await;
        claimed(&pool, held).await;
        age_claim(&pool, held, 1).await;

        assert_eq!(due(&pool, Some(&[busy, few]), 10).await, Vec::<Uuid>::new());
        // `few` is the longest idle of all and takes no slot.
        let taken = repo(&pool)
            .claim_due(IDLE, STALE, 2, None, 1)
            .await
            .unwrap();
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].0, idle);
        assert_eq!(state(&pool, idle).await.1, Some(taken[0].1));
        assert_eq!(due(&pool, None, 10).await, Vec::<Uuid>::new());

        age_claim(&pool, held, 11).await;
        assert_eq!(due(&pool, None, 10).await, [held]);

        age_claim(&pool, idle, 11).await;
        assert_eq!(due(&pool, Some(&[idle]), 10).await, [idle]);

        let newer = seed_due(&pool, 300, 2).await;
        let older = seed_due(&pool, 400, 2).await;
        assert_eq!(due(&pool, None, 1).await, [older]);
        assert_eq!(due(&pool, None, 1).await, [newer]);
    }

    #[sqlx::test]
    async fn apply_writes_views_evidence_and_cursor_in_one_transaction(pool: PgPool) {
        let (user, instance, session) = seed_user(&pool).await;
        sqlx::query("INSERT INTO engine.user_metadata (user_id, fame) VALUES ($1, 0.5)")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
        let m1 = typed(&pool, session, 1).await;
        let m2 = typed(&pool, session, 2).await;
        applied(
            &pool,
            user,
            &[
                add(0, "用户在感情里先说出口"),
                cite(ViewRef::New(0), m1, Stance::Support, Strength::Stated),
                cite(ViewRef::New(0), m2, Stance::Support, Strength::Weak),
            ],
            2,
        )
        .await;

        let views = repo(&pool).views(user).await.unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].category, "love");
        assert_eq!(views[0].statement, "用户在感情里先说出口");
        let evidence = repo(&pool).evidence(user).await.unwrap();
        let expected = |message_id, minute, strength: &str| EvidenceRow {
            view_id: views[0].id,
            message_id,
            persona: instance,
            sent_at: at(minute),
            stance: "support".to_string(),
            strength: strength.to_string(),
        };
        assert_eq!(
            evidence,
            [expected(m1, 1, "stated"), expected(m2, 2, "weak")]
        );
        let cited = evidence[0].cited();
        assert_eq!(
            (cited.line.message, cited.line.persona, cited.line.at),
            (m1, instance, at(1))
        );
        assert_eq!(
            (cited.stance, cited.strength),
            (Stance::Support, Strength::Stated)
        );
        assert_eq!(state(&pool, user).await, (Some(at(2)), None, 0, 0.5));

        // The gap a self-eviction leaves in the numbers of a reply's adds.
        let group = session_on(&pool, user, None, "group").await;
        let m3 = typed(&pool, group, 3).await;
        applied(
            &pool,
            user,
            &[
                add(1, "乙"),
                cite(ViewRef::New(1), m3, Stance::Oppose, Strength::Strong),
            ],
            3,
        )
        .await;
        let second = view_named(&pool, user, "乙").await;
        let evidence = repo(&pool).evidence(user).await.unwrap();
        let on_second: Vec<_> = evidence.iter().filter(|e| e.view_id == second.id).collect();
        assert_eq!(on_second.len(), 1);
        assert_eq!((on_second[0].message_id, on_second[0].persona), (m3, group));
    }

    #[sqlx::test]
    async fn apply_that_fails_part_way_writes_nothing(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let line = typed(&pool, session, 1).await;
        let token = claimed(&pool, user).await;
        let writes = [
            add(0, "甲"),
            cite(ViewRef::New(0), line, Stance::Support, Strength::Weak),
            // Postgres stores no NUL, so this insert fails.
            add(1, "\0"),
            cite(ViewRef::New(1), line, Stance::Support, Strength::Weak),
        ];

        assert!(repo(&pool)
            .apply(user, token, &writes, at(1))
            .await
            .is_err());

        assert!(repo(&pool).views(user).await.unwrap().is_empty());
        let evidence: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.user_view_evidence")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(evidence, 0);
        assert_eq!(state(&pool, user).await, (None, Some(token), 0, 0.0));
    }

    #[sqlx::test]
    async fn a_claim_that_fails_does_not_strand_the_others(pool: PgPool) {
        let (refused, _, refused_session) = seed_user(&pool).await;
        let (taken, _, taken_session) = seed_user(&pool).await;
        for (session, ago) in [(refused_session, "3 hours"), (taken_session, "2 hours")] {
            typed(&pool, session, 1).await;
            sqlx::query(
                "UPDATE engine.chat_sessions SET last_active_at = now() - $2::interval \
                  WHERE id = $1",
            )
            .bind(session)
            .bind(ago)
            .execute(&pool)
            .await
            .unwrap();
        }
        // The first user in line cannot be claimed.
        sqlx::raw_sql(&format!(
            "CREATE FUNCTION public.refuse_claim() RETURNS trigger LANGUAGE plpgsql AS \
                 $$ BEGIN RAISE EXCEPTION 'refused'; END $$; \
             CREATE TRIGGER refuse_claim BEFORE INSERT ON engine.user_metadata \
                 FOR EACH ROW WHEN (NEW.user_id = '{refused}') \
                 EXECUTE FUNCTION public.refuse_claim();"
        ))
        .execute(&pool)
        .await
        .unwrap();

        let claimed = repo(&pool)
            .claim_due(IDLE, STALE, 1, None, 10)
            .await
            .unwrap();

        assert_eq!(claimed.iter().map(|c| c.0).collect::<Vec<_>>(), [taken]);
    }

    #[sqlx::test]
    async fn the_cursor_moves_on_an_empty_reply(pool: PgPool) {
        let user = Uuid::new_v4();
        applied(&pool, user, &[], 5).await;
        assert_eq!(state(&pool, user).await, (Some(at(5)), None, 0, 0.0));
        applied(&pool, user, &[], 4).await;
        assert_eq!(state(&pool, user).await, (Some(at(5)), None, 0, 0.0));
    }

    #[sqlx::test]
    async fn a_lost_claim_writes_nothing(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let line = typed(&pool, session, 1).await;
        let writes = [
            add(0, "甲"),
            cite(ViewRef::New(0), line, Stance::Support, Strength::Weak),
        ];
        let views = repo(&pool);

        let first = claimed(&pool, user).await;
        sqlx::query("UPDATE engine.user_metadata SET views_claimed_at = NULL WHERE user_id = $1")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
        let second = claimed(&pool, user).await;
        assert!(!views.apply(user, first, &writes, at(1)).await.unwrap());
        assert!(views.views(user).await.unwrap().is_empty());
        assert_eq!(state(&pool, user).await, (None, Some(second), 0, 0.0));

        sqlx::query("DELETE FROM engine.user_metadata WHERE user_id = $1")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!views.apply(user, second, &writes, at(1)).await.unwrap());
        assert!(views.views(user).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn merge_and_evict_delete_with_a_tombstone(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let m1 = typed(&pool, session, 1).await;
        let m2 = typed(&pool, session, 2).await;
        applied(
            &pool,
            user,
            &[
                add(0, "一"),
                add(1, "二"),
                cite(ViewRef::New(0), m1, Stance::Support, Strength::Weak),
                cite(ViewRef::New(1), m1, Stance::Support, Strength::Strong),
                cite(ViewRef::New(1), m2, Stance::Oppose, Strength::Weak),
            ],
            2,
        )
        .await;
        bare_view(&pool, user, "三").await;
        let v1 = view_named(&pool, user, "一").await;
        let v2 = view_named(&pool, user, "二").await;
        let v3 = view_named(&pool, user, "三").await;

        applied(
            &pool,
            user,
            &[
                Write::Merge {
                    from: v2.id,
                    into: v1.id,
                },
                Write::Revise {
                    view: v1.id,
                    statement: "新".to_string(),
                    cites: vec![m1],
                },
                Write::Evict { view: v3.id },
            ],
            2,
        )
        .await;
        let kept = repo(&pool).views(user).await.unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].id, kept[0].statement.as_str()), (v1.id, "新"));
        assert!(kept[0].updated_at > v1.updated_at);
        assert_eq!(
            pieces(&pool, user, v1.id).await,
            [piece(m1, "support", "strong"), piece(m2, "oppose", "weak")]
        );
        let mut gone = [v2.id, v3.id];
        gone.sort();
        let expected = gone.map(|id| (KIND_VIEW.to_string(), id));
        assert_eq!(tombstones(&pool).await, expected);

        let (stranger, _, _) = seed_user(&pool).await;
        bare_view(&pool, stranger, "别人的").await;
        let theirs = view_named(&pool, stranger, "别人的").await;
        applied(
            &pool,
            user,
            &[
                Write::Evict { view: v3.id },
                Write::Evict { view: theirs.id },
                Write::Revise {
                    view: theirs.id,
                    statement: "改".to_string(),
                    cites: vec![m1],
                },
                cite(
                    ViewRef::Stored(theirs.id),
                    m1,
                    Stance::Support,
                    Strength::Weak,
                ),
                Write::Merge {
                    from: theirs.id,
                    into: v1.id,
                },
                // Nothing is deleted into a view that is not there.
                Write::Merge {
                    from: v1.id,
                    into: v2.id,
                },
            ],
            2,
        )
        .await;
        assert_eq!(tombstones(&pool).await, expected);
        assert_eq!(
            repo(&pool).views(stranger).await.unwrap(),
            std::slice::from_ref(&theirs)
        );
        assert!(pieces(&pool, stranger, theirs.id).await.is_empty());
        assert_eq!(pieces(&pool, user, v1.id).await.len(), 2);
    }

    #[sqlx::test]
    async fn the_owners_delete_stamps_the_presses_floor(pool: PgPool) {
        let (user, _, _) = seed_user(&pool).await;
        let (stranger, _, _) = seed_user(&pool).await;
        sqlx::query("INSERT INTO engine.user_metadata (user_id, updated_at) VALUES ($1, $2)")
            .bind(user)
            .bind(at(0))
            .execute(&pool)
            .await
            .unwrap();
        bare_view(&pool, user, "一").await;
        bare_view(&pool, stranger, "别人的").await;
        let view = view_named(&pool, user, "一").await.id;
        let theirs = view_named(&pool, stranger, "别人的").await.id;
        let repo = repo(&pool);
        assert_eq!(repo.presses_after(user).await.unwrap(), None);
        assert_eq!(repo.presses_after(Uuid::new_v4()).await.unwrap(), None);

        for id in [Uuid::new_v4(), theirs] {
            assert!(!repo.delete_owned(user, id).await.unwrap());
        }
        assert_eq!(repo.presses_after(user).await.unwrap(), None);

        let before: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(repo.delete_owned(user, view).await.unwrap());
        let floor = repo.presses_after(user).await.unwrap();
        assert!(floor.is_some_and(|t| t >= before), "{floor:?} {before}");
        let updated: DateTime<Utc> =
            sqlx::query_scalar("SELECT updated_at FROM engine.user_metadata WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(updated, at(0));

        assert!(!repo.delete_owned(user, view).await.unwrap());
        assert_eq!(repo.presses_after(user).await.unwrap(), floor);
    }

    #[sqlx::test]
    async fn an_eviction_and_a_merge_do_not_stamp_the_floor(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let message = typed(&pool, session, 1).await;
        for statement in ["一", "二", "三"] {
            bare_view(&pool, user, statement).await;
        }
        let v1 = view_named(&pool, user, "一").await.id;
        let v2 = view_named(&pool, user, "二").await.id;
        let v3 = view_named(&pool, user, "三").await.id;
        applied(
            &pool,
            user,
            &[
                add(0, "四"),
                cite(ViewRef::New(0), message, Stance::Support, Strength::Weak),
                Write::Evict { view: v3 },
                Write::Merge { from: v2, into: v1 },
                Write::Revise {
                    view: v1,
                    statement: "新".to_string(),
                    cites: vec![message],
                },
            ],
            1,
        )
        .await;
        assert_eq!(repo(&pool).views(user).await.unwrap().len(), 2);
        assert_eq!(repo(&pool).presses_after(user).await.unwrap(), None);
    }

    #[sqlx::test]
    async fn an_add_with_nothing_citable_writes_no_view(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let other_instance = seed_persona_instance(&pool, user).await;
        let other = seed_session(&pool, user, other_instance, false).await;
        let live = typed(&pool, session, 1).await;
        let dead = typed(&pool, other, 2).await;
        let token = claimed(&pool, user).await;
        archive(&pool, other).await;
        let writes = [
            add(0, "甲"),
            cite(ViewRef::New(0), dead, Stance::Support, Strength::Weak),
            add(1, "乙"),
            cite(ViewRef::New(1), dead, Stance::Support, Strength::Weak),
            cite(ViewRef::New(1), live, Stance::Support, Strength::Weak),
            // A later citation of the dropped add goes with it.
            cite(ViewRef::New(0), dead, Stance::Oppose, Strength::Weak),
        ];
        assert!(repo(&pool)
            .apply(user, token, &writes, at(2))
            .await
            .unwrap());

        let views = repo(&pool).views(user).await.unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].statement, "乙");
        assert_eq!(
            pieces(&pool, user, views[0].id).await,
            [piece(live, "support", "weak")]
        );
        assert!(tombstones(&pool).await.is_empty());
    }

    #[sqlx::test]
    async fn a_citation_of_a_stored_view_touches_it(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let line = typed(&pool, session, 1).await;
        bare_view(&pool, user, "甲").await;
        let before = view_named(&pool, user, "甲").await;
        let writes = [cite(
            ViewRef::Stored(before.id),
            line,
            Stance::Oppose,
            Strength::Strong,
        )];
        applied(&pool, user, &writes, 1).await;
        assert_eq!(
            pieces(&pool, user, before.id).await,
            [piece(line, "oppose", "strong")]
        );
        assert!(view_named(&pool, user, "甲").await.updated_at > before.updated_at);
    }

    #[sqlx::test]
    async fn a_merge_alone_touches_the_kept_view(pool: PgPool) {
        let user = Uuid::new_v4();
        bare_view(&pool, user, "留").await;
        bare_view(&pool, user, "并").await;
        let kept = view_named(&pool, user, "留").await;
        let gone = view_named(&pool, user, "并").await;
        let merge = Write::Merge {
            from: gone.id,
            into: kept.id,
        };
        applied(&pool, user, &[merge], 1).await;
        assert!(view_named(&pool, user, "留").await.updated_at > kept.updated_at);
    }

    #[sqlx::test]
    async fn a_merge_leaves_an_archived_sessions_evidence_behind(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let other_instance = seed_persona_instance(&pool, user).await;
        let other = seed_session(&pool, user, other_instance, false).await;
        let live = typed(&pool, session, 1).await;
        let dead = typed(&pool, other, 2).await;
        applied(
            &pool,
            user,
            &[
                add(0, "留"),
                cite(ViewRef::New(0), live, Stance::Support, Strength::Weak),
                add(1, "并"),
                cite(ViewRef::New(1), live, Stance::Oppose, Strength::Weak),
                cite(ViewRef::New(1), dead, Stance::Support, Strength::Weak),
            ],
            2,
        )
        .await;
        let kept = view_named(&pool, user, "留").await;
        let gone = view_named(&pool, user, "并").await;

        archive(&pool, other).await;
        let merge = Write::Merge {
            from: gone.id,
            into: kept.id,
        };
        applied(&pool, user, &[merge], 2).await;
        let mut got = pieces(&pool, user, kept.id).await;
        got.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(
            got,
            [
                piece(live, "oppose", "weak"),
                piece(live, "support", "weak")
            ]
        );
        assert_eq!(tombstones(&pool).await, [(KIND_VIEW.to_string(), gone.id)]);
    }

    #[sqlx::test]
    async fn a_revision_with_nothing_citable_changes_nothing(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let other_instance = seed_persona_instance(&pool, user).await;
        let other = seed_session(&pool, user, other_instance, false).await;
        let live = typed(&pool, session, 1).await;
        let dead = typed(&pool, other, 2).await;
        applied(
            &pool,
            user,
            &[
                add(0, "留"),
                cite(ViewRef::New(0), live, Stance::Support, Strength::Weak),
                add(1, "并"),
                cite(ViewRef::New(1), live, Stance::Oppose, Strength::Weak),
            ],
            2,
        )
        .await;
        let kept = view_named(&pool, user, "留").await;
        let gone = view_named(&pool, user, "并").await;
        let before = repo(&pool).evidence(user).await.unwrap();

        archive(&pool, other).await;
        let writes = [
            Write::Merge {
                from: gone.id,
                into: kept.id,
            },
            Write::Revise {
                view: kept.id,
                statement: "新".to_string(),
                cites: vec![dead],
            },
            cite(
                ViewRef::Stored(kept.id),
                dead,
                Stance::Support,
                Strength::Weak,
            ),
        ];
        applied(&pool, user, &writes, 2).await;

        assert_eq!(view_named(&pool, user, "留").await, kept);
        assert_eq!(view_named(&pool, user, "并").await, gone);
        assert_eq!(repo(&pool).evidence(user).await.unwrap(), before);
        assert!(tombstones(&pool).await.is_empty());

        // One citable message is enough, held by the view already or not.
        let revise = Write::Revise {
            view: kept.id,
            statement: "新".to_string(),
            cites: vec![dead, live],
        };
        applied(&pool, user, &[revise], 2).await;
        assert_eq!(view_named(&pool, user, "新").await.id, kept.id);
    }

    #[sqlx::test]
    async fn a_question_answered_as_product_qa_is_no_line(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let question = typed(&pool, session, 1).await;
        let line = typed(&pool, session, 3).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, sent_at, channel, user_message_id) \
             VALUES ($1, 'assistant', '充值在设置里', $2, 'product_qa', $3)",
        )
        .bind(session)
        .bind(at(2))
        .bind(question)
        .execute(&pool)
        .await
        .unwrap();

        let lines = repo(&pool).unread_lines(user, 10).await.unwrap();
        assert_eq!(lines.iter().map(|l| l.id).collect::<Vec<_>>(), [line]);
        assert_eq!(repo(&pool).unread_count(user, 10).await.unwrap(), 1);
    }

    #[sqlx::test]
    async fn evidence_is_not_written_into_an_archived_session(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let other_instance = seed_persona_instance(&pool, user).await;
        let other = seed_session(&pool, user, other_instance, false).await;
        let live = typed(&pool, session, 1).await;
        let dead = typed(&pool, other, 2).await;
        let token = claimed(&pool, user).await;
        archive(&pool, other).await;
        let writes = [
            add(0, "甲"),
            cite(ViewRef::New(0), live, Stance::Support, Strength::Weak),
            cite(ViewRef::New(0), dead, Stance::Support, Strength::Weak),
        ];
        assert!(repo(&pool)
            .apply(user, token, &writes, at(2))
            .await
            .unwrap());
        let view = view_named(&pool, user, "甲").await;
        assert_eq!(
            pieces(&pool, user, view.id).await,
            [piece(live, "support", "weak")]
        );
    }

    #[sqlx::test]
    async fn a_repeat_citation_raises_a_stored_strength_and_never_lowers_it(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let line = typed(&pool, session, 1).await;
        let weak = cite(ViewRef::New(0), line, Stance::Support, Strength::Weak);
        applied(&pool, user, &[add(0, "甲"), weak], 1).await;
        let id = view_named(&pool, user, "甲").await.id;

        for (cited, stored, touched) in [
            (Strength::Strong, "strong", true),
            (Strength::Strong, "strong", false),
            (Strength::Stated, "stated", true),
            (Strength::Weak, "stated", false),
            (Strength::Strong, "stated", false),
        ] {
            let before = view_named(&pool, user, "甲").await.updated_at;
            let write = cite(ViewRef::Stored(id), line, Stance::Support, cited);
            applied(&pool, user, &[write], 1).await;
            assert_eq!(
                pieces(&pool, user, id).await,
                [piece(line, "support", stored)],
                "{cited:?}"
            );
            let after = view_named(&pool, user, "甲").await.updated_at;
            assert_eq!(after > before, touched, "{cited:?}");
        }

        // A merge brings the stronger piece along.
        bare_view(&pool, user, "留").await;
        let kept = view_named(&pool, user, "留").await.id;
        let weak = cite(ViewRef::Stored(kept), line, Stance::Support, Strength::Weak);
        let merge = Write::Merge {
            from: id,
            into: kept,
        };
        applied(&pool, user, &[weak, merge], 1).await;
        assert_eq!(
            pieces(&pool, user, kept).await,
            [piece(line, "support", "stated")]
        );
    }

    /// An erasure locks the user's sessions and then deletes their
    /// `user_metadata` row; a run takes the two in the same order.
    #[sqlx::test]
    async fn apply_waits_for_a_session_lock_without_holding_the_claim_row(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let line = typed(&pool, session, 1).await;
        let token = claimed(&pool, user).await;

        let mut holder = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM engine.chat_sessions WHERE id = $1 FOR NO KEY UPDATE")
            .bind(session)
            .execute(&mut *holder)
            .await
            .unwrap();
        let run = tokio::spawn({
            let pool = pool.clone();
            async move {
                let writes = [
                    add(0, "甲"),
                    cite(ViewRef::New(0), line, Stance::Support, Strength::Weak),
                ];
                repo(&pool).apply(user, token, &writes, at(1)).await
            }
        });
        crate::testutil::wait_for_lock_wait(&pool).await;
        sqlx::query("DELETE FROM engine.user_metadata WHERE user_id = $1")
            .bind(user)
            .execute(&mut *holder)
            .await
            .unwrap();
        holder.commit().await.unwrap();
        assert!(!run.await.unwrap().unwrap());
        assert!(repo(&pool).views(user).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn evidence_follows_its_message_and_its_view(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let m1 = typed(&pool, session, 1).await;
        let m2 = typed(&pool, session, 2).await;
        applied(
            &pool,
            user,
            &[
                add(0, "甲"),
                cite(ViewRef::New(0), m1, Stance::Support, Strength::Weak),
                cite(ViewRef::New(0), m2, Stance::Support, Strength::Weak),
            ],
            2,
        )
        .await;
        let view = view_named(&pool, user, "甲").await;

        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(m1)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            pieces(&pool, user, view.id).await,
            [piece(m2, "support", "weak")]
        );
        assert_eq!(
            repo(&pool).views(user).await.unwrap(),
            std::slice::from_ref(&view)
        );

        sqlx::query("DELETE FROM engine.user_views WHERE id = $1")
            .bind(view.id)
            .execute(&pool)
            .await
            .unwrap();
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.user_view_evidence")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn the_third_failure_in_a_row_gives_up_on_the_batch(pool: PgPool) {
        let user = Uuid::new_v4();
        let views = repo(&pool);
        let fail = |minute| {
            let pool = pool.clone();
            async move {
                let token = claimed(&pool, user).await;
                repo(&pool)
                    .finish_failed(user, token, at(minute))
                    .await
                    .unwrap();
            }
        };
        for failures in [1, 2] {
            fail(7).await;
            assert_eq!(state(&pool, user).await, (None, None, failures, 0.0));
        }
        fail(7).await;
        assert_eq!(state(&pool, user).await, (Some(at(7)), None, 0, 0.0));

        fail(8).await;
        applied(&pool, user, &[], 8).await;
        assert_eq!(state(&pool, user).await, (Some(at(8)), None, 0, 0.0));

        let stale = claimed(&pool, user).await;
        age_claim(&pool, user, 11).await;
        let live = claimed(&pool, user).await;
        views.finish_failed(user, stale, at(9)).await.unwrap();
        assert_eq!(state(&pool, user).await, (Some(at(8)), Some(live), 0, 0.0));
    }

    #[sqlx::test]
    async fn an_event_row_holds_counts_and_pointers(pool: PgPool) {
        let (_, _, session) = seed_user(&pool).await;
        let first = typed(&pool, session, 1).await;
        let last = typed(&pool, session, 2).await;
        seed_generation(&pool, "gen-views").await;
        let run_id = Uuid::new_v4();
        repo(&pool)
            .record_event(ViewEventInsert {
                run_id,
                kind: "run",
                status: "ok",
                first_message_id: Some(first),
                last_message_id: Some(last),
                lines: 2,
                applied: json!({"add": 1}),
                rejected: json!({"lines": 2}),
                evicted: 1,
                generation_id: Some("gen-views".to_string()),
            })
            .await
            .unwrap();

        type Row = (
            Uuid,
            String,
            String,
            Option<Uuid>,
            Option<Uuid>,
            i32,
            serde_json::Value,
            serde_json::Value,
            i32,
            Option<String>,
        );
        let read = || {
            sqlx::query_as::<_, Row>(
                "SELECT run_id, kind, status, first_message_id, last_message_id, lines, \
                        applied, rejected, evicted, generation_id \
                   FROM engine.view_extraction_events",
            )
            .fetch_one(&pool)
        };
        assert_eq!(
            read().await.unwrap(),
            (
                run_id,
                "run".to_string(),
                "ok".to_string(),
                Some(first),
                Some(last),
                2,
                json!({"add": 1}),
                json!({"lines": 2}),
                1,
                Some("gen-views".to_string()),
            )
        );

        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(first)
            .execute(&pool)
            .await
            .unwrap();
        let row = read().await.unwrap();
        assert_eq!((row.3, row.4), (None, Some(last)));
    }

    #[sqlx::test]
    async fn unread_by_user_counts_what_each_user_has_left(pool: PgPool) {
        let (a, _, a_session) = seed_user(&pool).await;
        let (b, _, b_session) = seed_user(&pool).await;
        let (c, _, c_session) = seed_user(&pool).await;
        let (erased, _, erased_session) = seed_user(&pool).await;
        for minute in 1..=7 {
            typed(&pool, a_session, minute).await;
        }
        let action = json!({"action": {"kind": "hug"}});
        message(&pool, a_session, "user", 8, "", None, Some(action)).await;
        message(
            &pool,
            a_session,
            "user",
            9,
            "怎么充值",
            Some("product_qa"),
            None,
        )
        .await;
        let old_instance = seed_persona_instance(&pool, a).await;
        let archived = seed_session(&pool, a, old_instance, true).await;
        typed(&pool, archived, 10).await;
        for minute in 1..=2 {
            typed(&pool, b_session, minute).await;
        }
        for minute in 1..=3 {
            typed(&pool, c_session, minute).await;
        }
        set_cursor(&pool, c, 3).await;
        typed(&pool, erased_session, 1).await;
        seed_erasure(&pool, erased).await;

        assert_eq!(
            repo(&pool).unread_by_user(None).await.unwrap(),
            [(a, 7), (b, 2)]
        );
        assert_eq!(
            repo(&pool).unread_by_user(Some(&[b])).await.unwrap(),
            [(b, 2)]
        );
    }

    #[sqlx::test]
    async fn skip_history_sets_the_cursor_and_never_moves_it_back(pool: PgPool) {
        let (a, _, a_session) = seed_user(&pool).await;
        let (b, _, b_session) = seed_user(&pool).await;
        let (c, _, c_session) = seed_user(&pool).await;
        let (erased, _, erased_session) = seed_user(&pool).await;
        for session in [a_session, b_session, c_session, erased_session] {
            typed(&pool, session, 1).await;
        }
        set_cursor(&pool, b, 0).await;
        sqlx::query("UPDATE engine.user_metadata SET views_failures = 2 WHERE user_id = $1")
            .bind(b)
            .execute(&pool)
            .await
            .unwrap();
        let ahead: DateTime<Utc> = sqlx::query_scalar(
            "INSERT INTO engine.user_metadata (user_id, views_read_through) \
             VALUES ($1, now() + interval '1 day') RETURNING views_read_through",
        )
        .bind(c)
        .fetch_one(&pool)
        .await
        .unwrap();
        seed_erasure(&pool, erased).await;

        assert_eq!(repo(&pool).skip_history(None).await.unwrap(), 3);

        for user in [a, b] {
            let recent: bool = sqlx::query_scalar(
                "SELECT views_read_through > now() - interval '1 minute' \
                   FROM engine.user_metadata WHERE user_id = $1",
            )
            .bind(user)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(recent);
        }
        assert_eq!(state(&pool, c).await.0, Some(ahead));
        assert_eq!(state(&pool, b).await.2, 0);
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.user_metadata WHERE user_id = $1")
                .bind(erased)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0);
        assert!(repo(&pool).unread_by_user(None).await.unwrap().is_empty());
        assert_eq!(repo(&pool).skip_history(Some(&[a])).await.unwrap(), 1);
    }

    /// Run `write` for a user with no metadata row, hold it between its
    /// erasure check and its row, and erase the user meanwhile.
    async fn erased_while_writing<F, Fut>(pool: PgPool, write: F)
    where
        F: FnOnce(PgPool, Uuid) -> Fut,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (user, _, _) = seed_user(&pool).await;
        // An uncommitted row under the same key: the write's insert waits on it.
        let mut holder = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO engine.user_metadata (user_id) VALUES ($1)")
            .bind(user)
            .execute(&mut *holder)
            .await
            .unwrap();
        let writer = tokio::spawn(write(pool.clone(), user));
        crate::testutil::wait_for_lock_wait(&pool).await;

        let erase = tokio::spawn({
            let pool = pool.clone();
            async move { ErasureRepo { pool: &pool }.erase_user(user).await }
        });
        // The erasure has either run to its end or queued behind the write.
        for _ in 0..1000 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if erase.is_finished() || waiting >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        holder.rollback().await.unwrap();
        writer.await.unwrap();
        erase.await.unwrap().unwrap();

        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.user_metadata WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0);
    }

    #[sqlx::test]
    async fn a_claim_cannot_recreate_an_erased_users_row(pool: PgPool) {
        erased_while_writing(pool, |pool, user| async move {
            repo(&pool).claim(user, STALE).await.unwrap();
        })
        .await;
    }

    #[sqlx::test]
    async fn skip_history_cannot_recreate_an_erased_users_row(pool: PgPool) {
        erased_while_writing(pool, |pool, user| async move {
            repo(&pool).skip_history(Some(&[user])).await.unwrap();
        })
        .await;
    }

    const RULE: Rule = Rule {
        scenes_per_persona: 2,
        mid_from: 2,
        high_from: 4,
        high_strong_share: 0.5,
        stated_floor: Level::Mid,
    };

    /// Minutes [`at`] takes to reach `hour`:00 on December `day`, 2026.
    fn dec(day: i64, hour: i64) -> i64 {
        ((day - 1) * 24 + hour) * 60
    }

    /// A user line at `minute` and its evidence on `view`; the line's id.
    async fn evidenced(
        pool: &PgPool,
        view: Uuid,
        session: Uuid,
        minute: i64,
        stance: Stance,
        strength: Strength,
    ) -> Uuid {
        let line = typed(pool, session, minute).await;
        sqlx::query(
            "INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(view)
        .bind(line)
        .bind(stance.as_str())
        .bind(strength.as_str())
        .execute(pool)
        .await
        .unwrap();
        line
    }

    async fn read_one(pool: &PgPool, user: Uuid, rule: Option<&Rule>) -> LeveledView {
        let mut views = repo(pool).read(user, rule).await.unwrap();
        assert_eq!(views.len(), 1);
        views.remove(0)
    }

    fn scene(
        instance_id: Option<Uuid>,
        session_id: Option<Uuid>,
        day: u32,
        stance: Stance,
        strength: Strength,
    ) -> Scene {
        Scene {
            instance_id,
            session_id,
            day: chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap(),
            stance,
            strength,
        }
    }

    #[sqlx::test]
    async fn a_view_reads_with_its_level_its_newest_piece_and_its_scenes(pool: PgPool) {
        let (user, a, a_session) = seed_user(&pool).await;
        let b = seed_persona_instance(&pool, user).await;
        let b_session = seed_session(&pool, user, b, false).await;
        let group = session_on(&pool, user, None, "group").await;
        bare_view(&pool, user, "甲").await;
        let stored = view_named(&pool, user, "甲").await;
        for (session, day, hour, stance, strength) in [
            (a_session, 1, 10, Stance::Support, Strength::Weak),
            (a_session, 1, 11, Stance::Support, Strength::Strong),
            (b_session, 2, 9, Stance::Support, Strength::Stated),
            (group, 3, 8, Stance::Oppose, Strength::Weak),
        ] {
            evidenced(&pool, stored.id, session, dec(day, hour), stance, strength).await;
        }

        let view = read_one(&pool, user, Some(&RULE)).await;
        assert_eq!(
            view,
            LeveledView {
                id: stored.id,
                user_id: user,
                category: "love".to_string(),
                statement: "甲".to_string(),
                created_at: stored.created_at,
                updated_at: stored.updated_at,
                confidence: Some(Confidence {
                    level: Level::Mid,
                    net: 1,
                    scenes: 2,
                    strong: 2,
                }),
                newest: Some(at(dec(3, 8))),
                scenes: vec![
                    scene(None, Some(group), 3, Stance::Oppose, Strength::Weak),
                    scene(Some(b), None, 2, Stance::Support, Strength::Stated),
                    scene(Some(a), None, 1, Stance::Support, Strength::Strong),
                ],
            }
        );

        let unleveled = read_one(&pool, user, None).await;
        assert_eq!(
            unleveled,
            LeveledView {
                confidence: None,
                ..view
            }
        );
    }

    #[sqlx::test]
    async fn a_view_with_no_evidence_reads_as_past(pool: PgPool) {
        let user = Uuid::new_v4();
        bare_view(&pool, user, "甲").await;

        let view = read_one(&pool, user, Some(&RULE)).await;

        assert_eq!(
            view.confidence,
            Some(Confidence {
                level: Level::Past,
                net: 0,
                scenes: 0,
                strong: 0,
            })
        );
        assert_eq!(view.newest, None);
        assert!(view.scenes.is_empty());
    }

    #[sqlx::test]
    async fn two_sessions_of_one_persona_on_one_day_are_one_scene(pool: PgPool) {
        let (user, a, text) = seed_user(&pool).await;
        let voice = session_on(&pool, user, Some(a), "voice").await;
        bare_view(&pool, user, "甲").await;
        let id = view_named(&pool, user, "甲").await.id;
        for (session, hour) in [(text, 10), (voice, 11)] {
            let minute = dec(1, hour);
            evidenced(&pool, id, session, minute, Stance::Support, Strength::Weak).await;
        }

        let view = read_one(&pool, user, Some(&RULE)).await;

        assert_eq!(
            view.scenes,
            [scene(Some(a), None, 1, Stance::Support, Strength::Weak)]
        );
        let confidence = view.confidence.unwrap();
        assert_eq!((confidence.level, confidence.net), (Level::Low, 1));
    }

    #[sqlx::test]
    async fn one_persona_for_and_against_on_a_day_is_two_scenes(pool: PgPool) {
        let (user, a, session) = seed_user(&pool).await;
        bare_view(&pool, user, "甲").await;
        let id = view_named(&pool, user, "甲").await.id;
        for (hour, stance) in [(10, Stance::Oppose), (11, Stance::Support)] {
            evidenced(&pool, id, session, dec(1, hour), stance, Strength::Weak).await;
        }

        let view = read_one(&pool, user, Some(&RULE)).await;

        assert_eq!(
            view.scenes,
            [
                scene(Some(a), None, 1, Stance::Support, Strength::Weak),
                scene(Some(a), None, 1, Stance::Oppose, Strength::Weak),
            ]
        );
    }

    #[sqlx::test]
    async fn two_personas_on_one_day_are_listed_by_persona_id(pool: PgPool) {
        let (user, a, a_session) = seed_user(&pool).await;
        let b = seed_persona_instance(&pool, user).await;
        let b_session = seed_session(&pool, user, b, false).await;
        bare_view(&pool, user, "甲").await;
        let id = view_named(&pool, user, "甲").await.id;
        let mut personas = [(a, a_session), (b, b_session)];
        personas.sort();
        let [(first, first_session), (second, second_session)] = personas;
        // The larger id speaks first, so time order is not the answer.
        for (session, hour) in [(second_session, 10), (first_session, 11)] {
            let minute = dec(1, hour);
            evidenced(&pool, id, session, minute, Stance::Support, Strength::Weak).await;
        }

        let view = read_one(&pool, user, Some(&RULE)).await;

        assert_eq!(
            view.scenes,
            [
                scene(Some(first), None, 1, Stance::Support, Strength::Weak),
                scene(Some(second), None, 1, Stance::Support, Strength::Weak),
            ]
        );
    }

    #[sqlx::test]
    async fn read_returns_the_users_views_newest_created_first(pool: PgPool) {
        let (user, other) = (Uuid::new_v4(), Uuid::new_v4());
        for (owner, statement, day) in [(user, "旧", 1), (user, "新", 2), (other, "别人的", 3)]
        {
            sqlx::query(
                "INSERT INTO engine.user_views (user_id, category, statement, created_at) \
                 VALUES ($1, 'love', $2, $3)",
            )
            .bind(owner)
            .bind(statement)
            .bind(at(dec(day, 0)))
            .execute(&pool)
            .await
            .unwrap();
        }

        let views = repo(&pool).read(user, Some(&RULE)).await.unwrap();

        assert_eq!(
            views
                .iter()
                .map(|v| (v.statement.as_str(), v.user_id))
                .collect::<Vec<_>>(),
            [("新", user), ("旧", user)]
        );
        assert!(repo(&pool)
            .read(Uuid::new_v4(), Some(&RULE))
            .await
            .unwrap()
            .is_empty());
    }

    async fn page(
        pool: &PgPool,
        since: DateTime<Utc>,
        after_id: Uuid,
        rule: Option<&Rule>,
    ) -> Vec<LeveledView> {
        repo(pool)
            .list_changes(since, after_id, 2, rule)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn list_changes_pages_by_updated_at_then_id(pool: PgPool) {
        let (user, a, session) = seed_user(&pool).await;
        let other = Uuid::new_v4();
        let early = Utc.with_ymd_and_hms(2026, 12, 10, 8, 0, 0).unwrap();
        let late = early + chrono::Duration::hours(1);
        let mut ids = Vec::new();
        for (owner, statement, updated_at) in [
            (user, "甲", early),
            (other, "乙", early),
            (user, "丙", early),
            (user, "丁", late),
        ] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.user_views (user_id, category, statement, updated_at) \
                 VALUES ($1, 'love', $2, $3) RETURNING id",
            )
            .bind(owner)
            .bind(statement)
            .bind(updated_at)
            .fetch_one(&pool)
            .await
            .unwrap();
            ids.push(id);
        }
        let (mut tied, bare) = ([ids[0], ids[1], ids[2]], ids[3]);
        // Two scenes on each tied view: a page counts views, not joined rows.
        for view in tied {
            for day in [1, 2] {
                let minute = dec(day, 10);
                evidenced(
                    &pool,
                    view,
                    session,
                    minute,
                    Stance::Support,
                    Strength::Stated,
                )
                .await;
            }
        }
        tied.sort();
        let ids_of = |views: &[LeveledView]| views.iter().map(|v| v.id).collect::<Vec<_>>();
        let both_days = [
            scene(Some(a), None, 2, Stance::Support, Strength::Stated),
            scene(Some(a), None, 1, Stance::Support, Strength::Stated),
        ];

        let first = page(&pool, DateTime::<Utc>::UNIX_EPOCH, Uuid::nil(), Some(&RULE)).await;
        assert_eq!(ids_of(&first), tied[..2]);
        let second = page(&pool, first[1].updated_at, first[1].id, Some(&RULE)).await;
        assert_eq!(ids_of(&second), [tied[2], bare]);
        let done = page(&pool, second[1].updated_at, second[1].id, Some(&RULE)).await;
        assert!(done.is_empty());

        let level = |v: &LeveledView| v.confidence.map(|c| c.level);
        for view in first.iter().chain(&second[..1]) {
            assert_eq!(view.scenes, both_days);
            assert_eq!(level(view), Some(Level::Mid));
        }
        assert_eq!(level(&second[1]), Some(Level::Past));

        let unleveled = page(&pool, DateTime::<Utc>::UNIX_EPOCH, Uuid::nil(), None).await;
        assert!(unleveled.iter().all(|v| v.confidence.is_none()));
    }

    #[sqlx::test]
    async fn a_deleted_message_moves_the_level_on_the_next_read(pool: PgPool) {
        let (user, a, a_session) = seed_user(&pool).await;
        let b = seed_persona_instance(&pool, user).await;
        let b_session = seed_session(&pool, user, b, false).await;
        bare_view(&pool, user, "甲").await;
        let id = view_named(&pool, user, "甲").await.id;
        let weak = (Stance::Support, Strength::Weak);
        evidenced(&pool, id, a_session, dec(1, 10), weak.0, weak.1).await;
        let line = evidenced(&pool, id, b_session, dec(1, 11), weak.0, weak.1).await;

        let before = read_one(&pool, user, Some(&RULE)).await;
        let confidence = before.confidence.unwrap();
        assert_eq!((confidence.level, confidence.net), (Level::Mid, 2));

        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(line)
            .execute(&pool)
            .await
            .unwrap();

        let after = read_one(&pool, user, Some(&RULE)).await;
        let confidence = after.confidence.unwrap();
        assert_eq!((confidence.level, confidence.net), (Level::Low, 1));
        assert_eq!(after.scenes, [scene(Some(a), None, 1, weak.0, weak.1)]);
        assert_eq!(after.updated_at, before.updated_at);
    }

    #[sqlx::test]
    async fn delete_owned_takes_the_view_and_its_evidence_and_leaves_a_tombstone(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        bare_view(&pool, user, "甲").await;
        let id = view_named(&pool, user, "甲").await.id;
        for minute in [10, 20] {
            evidenced(&pool, id, session, minute, Stance::Support, Strength::Weak).await;
        }
        let other = Uuid::new_v4();
        bare_view(&pool, other, "别人的").await;
        let theirs = view_named(&pool, other, "别人的").await.id;

        assert!(!repo(&pool).delete_owned(user, theirs).await.unwrap());
        assert_eq!(repo(&pool).views(other).await.unwrap().len(), 1);
        assert!(repo(&pool).delete_owned(user, id).await.unwrap());
        assert!(!repo(&pool).delete_owned(user, id).await.unwrap());

        assert!(repo(&pool).views(user).await.unwrap().is_empty());
        let left: (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM engine.user_view_evidence), \
                    (SELECT count(*) FROM engine.chat_messages), \
                    (SELECT count(*) FROM engine.user_metadata)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(left, (0, 2, 0));
        assert_eq!(tombstones(&pool).await, [(KIND_VIEW.to_string(), id)]);
    }

    #[sqlx::test]
    async fn a_deleted_view_is_not_written_back_by_a_run_in_flight(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let line = typed(&pool, session, 10).await;
        bare_view(&pool, user, "甲").await;
        let id = view_named(&pool, user, "甲").await.id;
        let token = claimed(&pool, user).await;

        assert!(repo(&pool).delete_owned(user, id).await.unwrap());
        let writes = [
            cite(ViewRef::Stored(id), line, Stance::Support, Strength::Strong),
            Write::Revise {
                view: id,
                statement: "新".into(),
                cites: vec![line],
            },
        ];
        assert!(repo(&pool)
            .apply(user, token, &writes, at(10))
            .await
            .unwrap());

        assert!(repo(&pool).views(user).await.unwrap().is_empty());
        assert!(repo(&pool).evidence(user).await.unwrap().is_empty());
        let read_through: DateTime<Utc> = sqlx::query_scalar(
            "SELECT views_read_through FROM engine.user_metadata WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(read_through, at(10));
    }

    #[sqlx::test]
    async fn the_delete_waits_for_a_run_that_is_applying(pool: PgPool) {
        let (user, _, session) = seed_user(&pool).await;
        let line = typed(&pool, session, 10).await;
        bare_view(&pool, user, "甲").await;
        let id = view_named(&pool, user, "甲").await.id;
        claimed(&pool, user).await;
        // What a run holds from its first statement to its commit.
        let mut run = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM engine.user_metadata WHERE user_id = $1 FOR UPDATE")
            .bind(user)
            .execute(&mut *run)
            .await
            .unwrap();

        let delete = tokio::spawn({
            let pool = pool.clone();
            async move { repo(&pool).delete_owned(user, id).await }
        });
        crate::testutil::wait_for_lock_wait(&pool).await;
        // The delete has not reached the view, so the run can still write on it.
        sqlx::query(
            "INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
             VALUES ($1, $2, 'support', 'weak')",
        )
        .bind(id)
        .bind(line)
        .execute(&mut *run)
        .await
        .unwrap();
        run.commit().await.unwrap();

        assert!(delete.await.unwrap().unwrap());
        assert!(repo(&pool).evidence(user).await.unwrap().is_empty());
        assert!(repo(&pool).views(user).await.unwrap().is_empty());
    }
}
