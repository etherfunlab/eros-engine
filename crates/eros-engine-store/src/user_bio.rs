// SPDX-License-Identifier: AGPL-3.0-only
//! The bio kept on a user's `engine.user_metadata` row (spec
//! 2026-12-27-auto-bio-design.md): who is due for a look, the claim, the write,
//! the clear a delete makes, and the export.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::user_view::{hold_against_erase, ClaimToken};

/// A bio as exported. `bio` is `None` for one that was cleared.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct BioChange {
    pub user_id: Uuid,
    pub bio: Option<String>,
    pub changed_at: DateTime<Utc>,
}

pub struct UserBioRepo<'a> {
    pub pool: &'a PgPool,
}

impl UserBioRepo<'_> {
    /// Up to `limit` users to look at, the longest unseen first: not looked at
    /// within `every`, and holding a bio or at least `min_rows` shared
    /// memories and views. `only_users`, when set, keeps it to those.
    pub async fn due(
        &self,
        every: Duration,
        min_rows: i64,
        only_users: Option<&[Uuid]>,
        limit: i64,
    ) -> Result<Vec<Uuid>, sqlx::Error> {
        sqlx::query_scalar(
            "WITH held AS ( \
                 SELECT user_id, count(*) AS n FROM ( \
                     SELECT user_id FROM engine.companion_memories \
                      WHERE instance_id IS NULL AND category IS NOT NULL \
                     UNION ALL \
                     SELECT user_id FROM engine.user_views) r \
                  GROUP BY user_id) \
             SELECT user_id \
               FROM held FULL JOIN engine.user_metadata u USING (user_id) \
              WHERE (held.n >= $2 OR u.bio IS NOT NULL) \
                AND (u.bio_tried_at IS NULL \
                     OR u.bio_tried_at < now() - make_interval(secs => $1::float8)) \
                AND ($3::uuid[] IS NULL OR user_id = ANY($3)) \
                AND NOT EXISTS (SELECT 1 FROM engine.user_erasures e \
                                 WHERE e.user_id = COALESCE(held.user_id, u.user_id)) \
              ORDER BY u.bio_tried_at NULLS FIRST, user_id \
              LIMIT $4",
        )
        .bind(every.as_secs() as i64)
        .bind(min_rows)
        .bind(only_users)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// Claim the user for one look. `None` when they were looked at within
    /// `every`, and for an erased user.
    pub async fn claim(
        &self,
        user_id: Uuid,
        every: Duration,
    ) -> Result<Option<ClaimToken>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        hold_against_erase(&mut tx, user_id).await?;
        let token = sqlx::query_scalar(
            "INSERT INTO engine.user_metadata (user_id, bio_tried_at) \
             SELECT $1, clock_timestamp() \
              WHERE NOT EXISTS (SELECT 1 FROM engine.user_erasures WHERE user_id = $1) \
             ON CONFLICT (user_id) DO UPDATE SET bio_tried_at = EXCLUDED.bio_tried_at \
              WHERE user_metadata.bio_tried_at IS NULL \
                 OR user_metadata.bio_tried_at < now() - make_interval(secs => $2::float8) \
             RETURNING bio_tried_at",
        )
        .bind(user_id)
        .bind(every.as_secs() as i64)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(token)
    }

    /// The digest the user's bio was written from. `None` without a bio.
    pub async fn sources(&self, user_id: Uuid) -> Result<Option<String>, sqlx::Error> {
        let row: Option<Option<String>> =
            sqlx::query_scalar("SELECT bio_sources FROM engine.user_metadata WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(self.pool)
                .await?;
        Ok(row.flatten())
    }

    pub async fn bio(&self, user_id: Uuid) -> Result<Option<String>, sqlx::Error> {
        let row: Option<Option<String>> =
            sqlx::query_scalar("SELECT bio FROM engine.user_metadata WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(self.pool)
                .await?;
        Ok(row.flatten())
    }

    /// Store the bio written from the material `sources` digests. `false` when
    /// `token` is no longer the claim (the user deleted a row, or was erased),
    /// and then nothing was written.
    pub async fn write(
        &self,
        user_id: Uuid,
        token: ClaimToken,
        bio: &str,
        sources: &str,
    ) -> Result<bool, sqlx::Error> {
        let done = sqlx::query(
            "UPDATE engine.user_metadata \
                SET bio = $3, bio_sources = $4, bio_changed_at = now() \
              WHERE user_id = $1 AND bio_tried_at = $2",
        )
        .bind(user_id)
        .bind(token)
        .bind(bio)
        .bind(sources)
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Drop the bio of a user whose material no longer makes one.
    pub async fn drop_bio(&self, user_id: Uuid, token: ClaimToken) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.user_metadata \
                SET bio = NULL, bio_sources = NULL, bio_changed_at = now() \
              WHERE user_id = $1 AND bio_tried_at = $2 AND bio IS NOT NULL",
        )
        .bind(user_id)
        .bind(token)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// The bios written or cleared strictly after `(since, after_user)` in
    /// `(changed_at, user_id)` order, at most `limit`.
    pub async fn list_changes(
        &self,
        since: DateTime<Utc>,
        after_user: Uuid,
        limit: i64,
    ) -> Result<Vec<BioChange>, sqlx::Error> {
        sqlx::query_as(
            "SELECT user_id, bio, bio_changed_at AS changed_at \
               FROM engine.user_metadata \
              WHERE bio_changed_at IS NOT NULL AND (bio_changed_at, user_id) > ($1, $2) \
              ORDER BY bio_changed_at, user_id \
              LIMIT $3",
        )
        .bind(since)
        .bind(after_user)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }
}

/// Lock the user's row, made here when there is none, before a delete of a row
/// a bio may rest on. A first claim then waits for the delete, and does not
/// read the row that is going. An erased user gets no row.
pub(crate) async fn lock_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    hold_against_erase(tx, user_id).await?;
    sqlx::query(
        "INSERT INTO engine.user_metadata (user_id) \
         SELECT $1 WHERE NOT EXISTS (SELECT 1 FROM engine.user_erasures WHERE user_id = $1) \
         ON CONFLICT (user_id) DO NOTHING",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("SELECT 1 FROM engine.user_metadata WHERE user_id = $1 FOR UPDATE")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The user deleted a row a bio may rest on: clear the bio and the look, so a
/// run under way loses its claim and the next sweep writes a new one.
pub(crate) async fn clear_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE engine.user_metadata \
            SET bio_changed_at = CASE WHEN bio IS NULL THEN bio_changed_at ELSE now() END, \
                bio = NULL, bio_sources = NULL, bio_tried_at = NULL \
          WHERE user_id = $1",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{seed_persona_instance, seed_session};

    /// A first claim made while a delete holds the user's lock waits for it,
    /// though the user had no row to lock.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_first_claim_waits_for_a_delete_under_way(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        seed_session(&pool, user, instance, false).await;

        let mut delete = pool.begin().await.unwrap();
        lock_in_tx(&mut delete, user).await.unwrap();
        let claiming = pool.clone();
        let mut claim = tokio::spawn(async move {
            UserBioRepo { pool: &claiming }
                .claim(user, Duration::from_secs(60))
                .await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(300), &mut claim)
                .await
                .is_err(),
            "the claim must wait"
        );
        clear_in_tx(&mut delete, user).await.unwrap();
        delete.commit().await.unwrap();
        assert!(claim.await.unwrap().unwrap().is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_erased_user_gets_no_row_from_the_lock(pool: PgPool) {
        let user = Uuid::new_v4();
        sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, now())")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        lock_in_tx(&mut tx, user).await.unwrap();
        tx.commit().await.unwrap();
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.user_metadata WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0);
    }
}
