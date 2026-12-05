// SPDX-License-Identifier: AGPL-3.0-only
//! `chat_video_events`: one row per video-prompt job, the job and its audit
//! (spec 2026-12-05-video-prompt-compose-design.md §7).

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// A job as its reader needs it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct VideoEvent {
    pub id: Uuid,
    pub message_id: Uuid,
    /// `pending`, `ok` or `exhausted`.
    pub status: String,
    pub prompt: Option<String>,
    pub last_failure: Option<String>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// How a job ended.
pub struct VideoEventFinish<'a> {
    /// `ok` or `exhausted`.
    pub status: &'a str,
    /// The model's prompt, verbatim; `None` unless `ok`.
    pub prompt: Option<&'a str>,
    /// `record_generation`'s return value for the call that answered.
    pub generation_id: Option<&'a str>,
    /// Models called.
    pub attempts: i16,
    /// The coarse tag `chat_images_events.last_failure` holds; `None` on `ok`.
    pub last_failure: Option<&'a str>,
    pub llm_attempts: Option<serde_json::Value>,
    pub gateway_errors: Option<serde_json::Value>,
}

pub struct VideoEventRepo<'a> {
    pub pool: &'a PgPool,
}

impl VideoEventRepo<'_> {
    /// Insert a job as `pending` on the picture's message and return its id,
    /// in one transaction that holds the session row (see
    /// `session_archive::lock_live_session`). `None` = nothing was written:
    /// the session is archived or its owner erased, or the message is not the
    /// session's. The guard is what keeps a job's inputs from landing after
    /// an erasure has passed over the table.
    pub async fn insert_pending_if_live(
        &self,
        session_id: Uuid,
        message_id: Uuid,
        inputs: &serde_json::Value,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, session_id).await? {
            return Ok(None);
        }
        let id = sqlx::query_scalar(
            "INSERT INTO engine.chat_video_events (message_id, status, inputs) \
             SELECT m.id, 'pending', $3 FROM engine.chat_messages m \
             WHERE m.id = $2 AND m.session_id = $1 \
             RETURNING id",
        )
        .bind(session_id)
        .bind(message_id)
        .bind(inputs)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(id)
    }

    /// End a `pending` job, in one transaction that holds the session row
    /// (see `session_archive::lock_live_session`). `false` = nothing was
    /// written: the session is archived or its owner erased, the job is not
    /// one of that session's messages', the row is gone with its message, or
    /// the job already ended.
    pub async fn finish_if_live(
        &self,
        session_id: Uuid,
        id: Uuid,
        f: VideoEventFinish<'_>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, session_id).await? {
            return Ok(false);
        }
        let written = sqlx::query(
            "UPDATE engine.chat_video_events \
             SET status = $2, prompt = $3, generation_id = $4, attempts = $5, \
                 last_failure = $6, llm_attempts = $7, gateway_errors = $8, \
                 finished_at = clock_timestamp() \
             WHERE id = $1 AND status = 'pending' \
               AND message_id IN (SELECT m.id FROM engine.chat_messages m \
                                   WHERE m.session_id = $9)",
        )
        .bind(id)
        .bind(f.status)
        .bind(f.prompt)
        .bind(f.generation_id)
        .bind(f.attempts)
        .bind(f.last_failure)
        .bind(f.llm_attempts)
        .bind(f.gateway_errors)
        .bind(session_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(written > 0)
    }

    /// The job `id` of the message `message_id`; `None` when it is another
    /// message's or does not exist.
    pub async fn get(&self, id: Uuid, message_id: Uuid) -> Result<Option<VideoEvent>, sqlx::Error> {
        sqlx::query_as::<_, VideoEvent>(
            "SELECT id, message_id, status, prompt, last_failure, created_at, finished_at \
             FROM engine.chat_video_events WHERE id = $1 AND message_id = $2",
        )
        .bind(id)
        .bind(message_id)
        .fetch_optional(self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{seed_chat_message, seed_chat_session, seed_generation};

    fn ok<'a>(prompt: &'a str, generation_id: Option<&'a str>) -> VideoEventFinish<'a> {
        VideoEventFinish {
            status: "ok",
            prompt: Some(prompt),
            generation_id,
            attempts: 1,
            last_failure: None,
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_job_is_inserted_pending_and_finished_once(pool: PgPool) {
        let session = seed_chat_session(&pool, Uuid::new_v4()).await;
        let message = seed_chat_message(&pool, session).await;
        seed_generation(&pool, "gen_video_1").await;
        let repo = VideoEventRepo { pool: &pool };
        let id = repo
            .insert_pending_if_live(
                session,
                message,
                &serde_json::json!({"said": "看我", "image_attached": true}),
            )
            .await
            .unwrap()
            .expect("a live session");
        let job = repo.get(id, message).await.unwrap().unwrap();
        assert_eq!(job.status, "pending");
        assert_eq!((job.prompt, job.finished_at), (None, None));

        assert!(repo
            .finish_if_live(session, id, ok("she turns", Some("gen_video_1")))
            .await
            .unwrap());
        let job = repo.get(id, message).await.unwrap().unwrap();
        assert_eq!(job.status, "ok");
        assert_eq!(job.prompt.as_deref(), Some("she turns"));
        assert!(job.finished_at.unwrap() >= job.created_at);

        // A finished job is not finished again.
        let again = VideoEventFinish {
            status: "exhausted",
            prompt: None,
            generation_id: None,
            attempts: 2,
            last_failure: Some("empty"),
            llm_attempts: None,
            gateway_errors: None,
        };
        assert!(!repo.finish_if_live(session, id, again).await.unwrap());
        let job = repo.get(id, message).await.unwrap().unwrap();
        assert_eq!(
            (job.status.as_str(), job.last_failure),
            ("ok", None),
            "the first outcome stands"
        );
        let (generation, attempts): (Option<String>, i16) = sqlx::query_as(
            "SELECT generation_id, attempts FROM engine.chat_video_events WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((generation.as_deref(), attempts), (Some("gen_video_1"), 1));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_exhausted_job_keeps_its_failures(pool: PgPool) {
        let session = seed_chat_session(&pool, Uuid::new_v4()).await;
        let message = seed_chat_message(&pool, session).await;
        let repo = VideoEventRepo { pool: &pool };
        let id = repo
            .insert_pending_if_live(session, message, &serde_json::json!({}))
            .await
            .unwrap()
            .expect("a live session");
        let finish = VideoEventFinish {
            status: "exhausted",
            prompt: None,
            generation_id: None,
            attempts: 2,
            last_failure: Some("upstream_error"),
            llm_attempts: Some(serde_json::json!([{"status": 503}])),
            gateway_errors: None,
        };
        assert!(repo.finish_if_live(session, id, finish).await.unwrap());
        let job = repo.get(id, message).await.unwrap().unwrap();
        assert_eq!(job.status, "exhausted");
        assert_eq!(job.last_failure.as_deref(), Some("upstream_error"));
        assert!(job.finished_at.is_some());
        let attempts: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT llm_attempts FROM engine.chat_video_events WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(attempts, Some(serde_json::json!([{"status": 503}])));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_finish_skips_an_archived_session(pool: PgPool) {
        let session = seed_chat_session(&pool, Uuid::new_v4()).await;
        let message = seed_chat_message(&pool, session).await;
        let repo = VideoEventRepo { pool: &pool };
        let id = repo
            .insert_pending_if_live(session, message, &serde_json::json!({}))
            .await
            .unwrap()
            .expect("a live session");
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(session)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!repo
            .finish_if_live(session, id, ok("she turns", None))
            .await
            .unwrap());
        assert_eq!(
            repo.get(id, message).await.unwrap().unwrap().status,
            "pending"
        );
    }

    /// A job is not started on a session that is archived or whose user is
    /// erased: its inputs would outlive the erasure.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_job_is_not_inserted_on_an_archived_session(pool: PgPool) {
        let session = seed_chat_session(&pool, Uuid::new_v4()).await;
        let message = seed_chat_message(&pool, session).await;
        let other = seed_chat_session(&pool, Uuid::new_v4()).await;
        let repo = VideoEventRepo { pool: &pool };
        // The message must be the session's.
        assert!(repo
            .insert_pending_if_live(other, message, &serde_json::json!({"said": "x"}))
            .await
            .unwrap()
            .is_none());
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(session)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo
            .insert_pending_if_live(session, message, &serde_json::json!({"said": "x"}))
            .await
            .unwrap()
            .is_none());
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.chat_video_events")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }

    /// The closing write takes the session it locked: a job of another
    /// session is not closed through a live one.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_finish_is_bound_to_the_jobs_session(pool: PgPool) {
        let session = seed_chat_session(&pool, Uuid::new_v4()).await;
        let message = seed_chat_message(&pool, session).await;
        let other = seed_chat_session(&pool, Uuid::new_v4()).await;
        let repo = VideoEventRepo { pool: &pool };
        let id = repo
            .insert_pending_if_live(session, message, &serde_json::json!({}))
            .await
            .unwrap()
            .expect("a live session");
        assert!(!repo
            .finish_if_live(other, id, ok("she turns", None))
            .await
            .unwrap());
        assert_eq!(
            repo.get(id, message).await.unwrap().unwrap().status,
            "pending"
        );
    }

    /// The row belongs to the picture's message and goes with it; a job still
    /// running then finishes onto nothing.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_job_goes_with_its_message(pool: PgPool) {
        let session = seed_chat_session(&pool, Uuid::new_v4()).await;
        let message = seed_chat_message(&pool, session).await;
        let repo = VideoEventRepo { pool: &pool };
        let id = repo
            .insert_pending_if_live(session, message, &serde_json::json!({}))
            .await
            .unwrap()
            .expect("a live session");
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(message)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo.get(id, message).await.unwrap().is_none());
        assert!(!repo
            .finish_if_live(session, id, ok("she turns", None))
            .await
            .unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_is_scoped_to_the_message(pool: PgPool) {
        let session = seed_chat_session(&pool, Uuid::new_v4()).await;
        let message = seed_chat_message(&pool, session).await;
        let other = seed_chat_message(&pool, session).await;
        let repo = VideoEventRepo { pool: &pool };
        let id = repo
            .insert_pending_if_live(session, message, &serde_json::json!({}))
            .await
            .unwrap()
            .expect("a live session");
        assert!(repo.get(id, message).await.unwrap().is_some());
        assert!(repo.get(id, other).await.unwrap().is_none());
        assert!(repo.get(Uuid::new_v4(), message).await.unwrap().is_none());
    }
}
