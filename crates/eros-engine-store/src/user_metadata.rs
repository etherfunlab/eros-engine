// SPDX-License-Identifier: AGPL-3.0-only
//! What the engine keeps per user (`engine.user_metadata`, spec
//! 2026-12-19-fame-design.md §3): fame, and every per-user fact added later.

use eros_engine_core::fame;
use eros_engine_core::types::ActionResponse;
use sqlx::PgPool;
use uuid::Uuid;

pub struct UserMetadataRepo<'a> {
    pub pool: &'a PgPool,
}

impl UserMetadataRepo<'_> {
    /// The user's fame; 0 for a user with no row (§3).
    pub async fn fame(&self, user_id: Uuid) -> Result<f64, sqlx::Error> {
        let fame: Option<f64> =
            sqlx::query_scalar("SELECT fame FROM engine.user_metadata WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(self.pool)
                .await?;
        Ok(fame.unwrap_or(0.0))
    }
}

/// Move the user's fame by the answer about to be stored on `user_message_id`
/// (§4). Call it in the transaction that stores the answer, BEFORE the
/// statement that writes `metadata.action.response`: it locks the message
/// row, reads the answer the row holds, and upserts the user's row last.
/// `accept_value` is what an accept of this action adds.
///
/// Returns the move applied, before the clamp to `[-1, 1]`; 0.0 when nothing
/// moved: the message is unknown or carries no action, or it already holds
/// this answer. An erased user (`engine.user_erasures`) gets no row and no
/// move on an existing one.
pub(crate) async fn move_fame_in_tx(
    conn: &mut sqlx::PgConnection,
    user_message_id: Uuid,
    response: ActionResponse,
    accept_value: f64,
) -> Result<f64, sqlx::Error> {
    let held: Option<(Option<String>, Uuid)> = sqlx::query_as(
        "SELECT m.metadata -> 'action' ->> 'response', s.user_id \
           FROM engine.chat_messages m \
           JOIN engine.chat_sessions s ON s.id = m.session_id \
          WHERE m.id = $1 AND m.metadata ? 'action' \
            FOR UPDATE OF m",
    )
    .bind(user_message_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((old, user_id)) = held else {
        return Ok(0.0);
    };
    let old = match old.as_deref() {
        Some("accept") => Some(ActionResponse::Accept),
        Some("refuse") => Some(ActionResponse::Refuse),
        _ => None,
    };
    let by = fame::moved(old, response, accept_value);
    if by == 0.0 {
        return Ok(0.0);
    }
    sqlx::query(
        "INSERT INTO engine.user_metadata (user_id, fame) \
         SELECT $1, GREATEST(-1, LEAST(1, $2)) \
          WHERE NOT EXISTS (SELECT 1 FROM engine.user_erasures WHERE user_id = $1) \
         ON CONFLICT (user_id) DO UPDATE \
            SET fame = GREATEST(-1, LEAST(1, user_metadata.fame + $2)), updated_at = now()",
    )
    .bind(user_id)
    .bind(by)
    .execute(&mut *conn)
    .await?;
    Ok(by)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{seed_chat_message, seed_chat_session, seed_erasure};
    use eros_engine_core::types::ActionResponse::{Accept, Refuse};
    use sqlx::PgPool;
    use uuid::Uuid;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    /// A user message of `session` that carries an action and no answer yet.
    async fn action_message(pool: &PgPool, session: Uuid) -> Uuid {
        let id = seed_chat_message(pool, session).await;
        sqlx::query(
            "UPDATE engine.chat_messages \
                SET metadata = '{\"action\": {\"type\": \"hug\"}}'::jsonb WHERE id = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
        id
    }

    /// The answer the row holds, as the writer of §4 would have stored it.
    async fn store_answer(pool: &PgPool, message: Uuid, answer: &str) {
        sqlx::query(
            "UPDATE engine.chat_messages \
                SET metadata = jsonb_set(metadata, '{action,response}', to_jsonb($2::text)) \
              WHERE id = $1",
        )
        .bind(message)
        .bind(answer)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn set_fame(pool: &PgPool, user: Uuid, fame: f64) {
        sqlx::query("INSERT INTO engine.user_metadata (user_id, fame) VALUES ($1, $2)")
            .bind(user)
            .bind(fame)
            .execute(pool)
            .await
            .unwrap();
    }

    /// One move in its own transaction, committed.
    async fn moved_by(
        pool: &PgPool,
        message: Uuid,
        response: eros_engine_core::types::ActionResponse,
        accept_value: f64,
    ) -> f64 {
        let mut tx = pool.begin().await.unwrap();
        let by = move_fame_in_tx(&mut tx, message, response, accept_value)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        by
    }

    async fn rows(pool: &PgPool, user: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.user_metadata WHERE user_id = $1")
            .bind(user)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_user_without_a_row_reads_zero(pool: PgPool) {
        let repo = UserMetadataRepo { pool: &pool };
        assert_eq!(repo.fame(Uuid::new_v4()).await.unwrap(), 0.0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_first_answer_creates_the_row(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = action_message(&pool, session).await;
        assert_eq!(rows(&pool, user).await, 0);

        let by = moved_by(&pool, message, Accept, 0.02).await;

        assert!(near(by, 0.02), "{by}");
        assert_eq!(rows(&pool, user).await, 1);
        let fame = UserMetadataRepo { pool: &pool }.fame(user).await.unwrap();
        assert!(near(fame, 0.02), "{fame}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_refusal_costs_a_hundredth(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = action_message(&pool, session).await;

        let by = moved_by(&pool, message, Refuse, 0.03).await;

        assert!(near(by, -0.01), "{by}");
        let fame = UserMetadataRepo { pool: &pool }.fame(user).await.unwrap();
        assert!(near(fame, -0.01), "{fame}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_same_answer_stored_again_moves_nothing(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = action_message(&pool, session).await;
        store_answer(&pool, message, "accept").await;

        let by = moved_by(&pool, message, Accept, 0.02).await;

        assert_eq!(by, 0.0);
        assert_eq!(rows(&pool, user).await, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_flipped_answer_moves_by_the_difference(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = action_message(&pool, session).await;
        store_answer(&pool, message, "accept").await;
        set_fame(&pool, user, 0.5).await;

        let by = moved_by(&pool, message, Refuse, 0.02).await;

        assert!(near(by, -0.03), "{by}");
        let fame = UserMetadataRepo { pool: &pool }.fame(user).await.unwrap();
        assert!(near(fame, 0.47), "{fame}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn fame_stays_inside_its_range(pool: PgPool) {
        let repo = UserMetadataRepo { pool: &pool };

        let high = Uuid::new_v4();
        let session = seed_chat_session(&pool, high).await;
        let first = action_message(&pool, session).await;
        let second = action_message(&pool, session).await;
        set_fame(&pool, high, 1.0).await;
        moved_by(&pool, first, Accept, 0.03).await;
        assert!(near(repo.fame(high).await.unwrap(), 1.0));
        moved_by(&pool, second, Refuse, 0.03).await;
        assert!(near(repo.fame(high).await.unwrap(), 0.99));

        let low = Uuid::new_v4();
        let session = seed_chat_session(&pool, low).await;
        let message = action_message(&pool, session).await;
        set_fame(&pool, low, -1.0).await;
        moved_by(&pool, message, Refuse, 0.03).await;
        assert!(near(repo.fame(low).await.unwrap(), -1.0));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_erased_user_gets_no_row(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = action_message(&pool, session).await;
        seed_erasure(&pool, user).await;

        moved_by(&pool, message, Accept, 0.02).await;

        assert_eq!(rows(&pool, user).await, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_message_without_an_action_moves_nothing(pool: PgPool) {
        let user = Uuid::new_v4();
        let session = seed_chat_session(&pool, user).await;
        let message = seed_chat_message(&pool, session).await;

        let by = moved_by(&pool, message, Accept, 0.02).await;

        assert_eq!(by, 0.0);
        assert_eq!(rows(&pool, user).await, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn two_sessions_of_one_user_both_land(pool: PgPool) {
        let user = Uuid::new_v4();
        let (a, b) = (
            seed_chat_session(&pool, user).await,
            seed_chat_session(&pool, user).await,
        );
        let (first, second) = (
            action_message(&pool, a).await,
            action_message(&pool, b).await,
        );

        tokio::join!(
            moved_by(&pool, first, Accept, 0.02),
            moved_by(&pool, second, Accept, 0.02),
        );

        let fame = UserMetadataRepo { pool: &pool }.fame(user).await.unwrap();
        assert!(near(fame, 0.04), "{fame}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_table_is_locked_down(pool: PgPool) {
        let enabled: bool = sqlx::query_scalar(
            "SELECT relrowsecurity FROM pg_class \
             WHERE oid = 'engine.user_metadata'::regclass",
        )
        .fetch_one(&pool)
        .await
        .expect("query relrowsecurity for user_metadata");
        assert!(enabled, "RLS must be enabled on engine.user_metadata");
    }
}
