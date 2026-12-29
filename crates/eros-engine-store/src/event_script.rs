// SPDX-License-Identifier: AGPL-3.0-only
//! An event's script and the beats of it already spoken (spec
//! 2026-12-29-event-scriptwriter-design.md §7).

use chrono::{DateTime, Utc};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

/// One event's row, as its writer leaves it.
pub struct NewScript<'a> {
    pub event_id: Uuid,
    pub group_name: &'a str,
    /// `Some((premise, beats))` writes `ok`; `None` writes `exhausted`.
    pub script: Option<(&'a str, &'a [String])>,
    pub generation_id: Option<&'a str>,
    pub llm_attempts: Option<serde_json::Value>,
    pub gateway_errors: Option<serde_json::Value>,
}

/// An `ok` script and how many of its beats were spoken as of a moment.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptRead {
    pub event_id: Uuid,
    pub premise: String,
    pub beats: Vec<String>,
    pub spoken: usize,
}

impl ScriptRead {
    /// The next beat's index and text; `None` when all are spoken.
    pub fn next(&self) -> Option<(i16, &str)> {
        self.beats
            .get(self.spoken)
            .map(|beat| (self.spoken as i16, beat.as_str()))
    }

    pub fn left(&self) -> usize {
        self.beats.len().saturating_sub(self.spoken)
    }
}

pub struct ScriptRepo<'a> {
    pub pool: &'a PgPool,
}

impl ScriptRepo<'_> {
    /// Write the event's row, but only while `live_session_id` is live,
    /// checked and written in one transaction that holds the session row (see
    /// `session_archive::lock_live_session`). `Ok(false)`: the session is
    /// archived, its owner erased or it is unknown, or the event already has a
    /// row.
    pub async fn insert_if_live(
        &self,
        live_session_id: Uuid,
        s: &NewScript<'_>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, live_session_id).await? {
            return Ok(false);
        }
        let status = if s.script.is_some() {
            "ok"
        } else {
            "exhausted"
        };
        let done = sqlx::query(
            "INSERT INTO engine.persona_event_scripts \
               (event_id, status, group_name, premise, beats, generation_id, llm_attempts, \
                gateway_errors) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
             ON CONFLICT (event_id) DO NOTHING",
        )
        .bind(s.event_id)
        .bind(status)
        .bind(s.group_name)
        .bind(s.script.map(|(premise, _)| premise))
        .bind(s.script.map(|(_, beats)| Json(beats)))
        .bind(s.generation_id)
        .bind(&s.llm_attempts)
        .bind(&s.gateway_errors)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(done.rows_affected() > 0)
    }

    /// The `ok` scripts among `event_ids`, in no particular order; an event
    /// without one has no row. `spoken` counts beat rows whose message is gone
    /// or was sent before `as_of`.
    pub async fn read(
        &self,
        event_ids: &[Uuid],
        as_of: DateTime<Utc>,
    ) -> Result<Vec<ScriptRead>, sqlx::Error> {
        let rows: Vec<(Uuid, String, Json<Vec<String>>, i64)> = sqlx::query_as(
            "SELECT s.event_id, s.premise, s.beats, \
                    count(b.beat) FILTER (WHERE b.message_id IS NULL OR m.sent_at < $2) \
               FROM engine.persona_event_scripts s \
               LEFT JOIN engine.persona_event_beats b ON b.event_id = s.event_id \
               LEFT JOIN engine.chat_messages m ON m.id = b.message_id \
              WHERE s.event_id = ANY($1) AND s.status = 'ok' \
              GROUP BY s.event_id",
        )
        .bind(event_ids)
        .bind(as_of)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(event_id, premise, Json(beats), spoken)| ScriptRead {
                event_id,
                premise,
                beats,
                spoken: spoken as usize,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::seed_chat_session;

    fn t(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    /// A session of `user` and an event of its instance; returns (session, event).
    async fn session_and_event(pool: &PgPool, user: Uuid) -> (Uuid, Uuid) {
        let session = seed_chat_session(pool, user).await;
        let event = sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             SELECT instance_id, id, 'e', 'busy', '2026-10-01T00:00:00Z', \
                    '2026-10-01T09:00:00Z' \
               FROM engine.chat_sessions WHERE id = $1 RETURNING id",
        )
        .bind(session)
        .fetch_one(pool)
        .await
        .unwrap();
        (session, event)
    }

    /// Beat `beat` of `event`, spoken by a message of `session` sent at `at`.
    async fn speak(pool: &PgPool, event: Uuid, session: Uuid, beat: i16, at: &str) -> Uuid {
        let message: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'assistant', 'x', $2) RETURNING id",
        )
        .bind(session)
        .bind(t(at))
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.persona_event_beats (event_id, beat, message_id) \
             VALUES ($1, $2, $3)",
        )
        .bind(event)
        .bind(beat)
        .bind(message)
        .execute(pool)
        .await
        .unwrap();
        message
    }

    fn new_script<'a>(event_id: Uuid, script: Option<(&'a str, &'a [String])>) -> NewScript<'a> {
        NewScript {
            event_id,
            group_name: "work",
            script,
            generation_id: None,
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    fn beats(of: &[&str]) -> Vec<String> {
        of.iter().map(|b| b.to_string()).collect()
    }

    async fn rows(pool: &PgPool, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT count(*) FROM engine.{table}"))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_script_is_written_once(pool: PgPool) {
        let user = Uuid::new_v4();
        let (session, event) = session_and_event(&pool, user).await;
        let repo = ScriptRepo { pool: &pool };
        let first = beats(&["one"]);
        let second = beats(&["other"]);

        assert!(repo
            .insert_if_live(session, &new_script(event, Some(("first", &first))))
            .await
            .unwrap());
        assert!(!repo
            .insert_if_live(session, &new_script(event, Some(("second", &second))))
            .await
            .unwrap());

        assert_eq!(
            repo.read(&[event], t("2026-10-01T01:00:00Z"))
                .await
                .unwrap(),
            vec![ScriptRead {
                event_id: event,
                premise: "first".into(),
                beats: first,
                spoken: 0,
            }]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_exhausted_row_is_no_script(pool: PgPool) {
        let user = Uuid::new_v4();
        let (session, event) = session_and_event(&pool, user).await;
        let repo = ScriptRepo { pool: &pool };

        assert!(repo
            .insert_if_live(session, &new_script(event, None))
            .await
            .unwrap());

        assert!(repo
            .read(&[event], t("2026-10-01T01:00:00Z"))
            .await
            .unwrap()
            .is_empty());
        let late = beats(&["one"]);
        assert!(!repo
            .insert_if_live(session, &new_script(event, Some(("late", &late))))
            .await
            .unwrap());
    }

    /// `ok` holds a premise and beats, `exhausted` neither.
    #[sqlx::test(migrations = "./migrations")]
    async fn the_table_refuses_a_half_written_row(pool: PgPool) {
        let (_, event) = session_and_event(&pool, Uuid::new_v4()).await;
        for (status, premise, beats) in [
            ("exhausted", Some("p"), None),
            ("exhausted", None, Some(serde_json::json!(["one"]))),
            ("ok", Some("p"), None),
        ] {
            let written = sqlx::query(
                "INSERT INTO engine.persona_event_scripts \
                   (event_id, status, group_name, premise, beats) \
                 VALUES ($1, $2, 'g', $3, $4)",
            )
            .bind(event)
            .bind(status)
            .bind(premise)
            .bind(&beats)
            .execute(&pool)
            .await;
            assert!(
                matches!(&written, Err(sqlx::Error::Database(e)) if e.is_check_violation()),
                "{status} {premise:?} {beats:?}: {written:?}"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn nothing_is_written_for_an_erased_user(pool: PgPool) {
        let user = Uuid::new_v4();
        let (session, event) = session_and_event(&pool, user).await;
        sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, now())")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
        let one = beats(&["one"]);

        assert!(!ScriptRepo { pool: &pool }
            .insert_if_live(session, &new_script(event, Some(("p", &one))))
            .await
            .unwrap());

        assert_eq!(rows(&pool, "persona_event_scripts").await, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn nothing_is_written_for_an_archived_session(pool: PgPool) {
        let user = Uuid::new_v4();
        let (session, event) = session_and_event(&pool, user).await;
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(session)
            .execute(&pool)
            .await
            .unwrap();
        let one = beats(&["one"]);

        assert!(!ScriptRepo { pool: &pool }
            .insert_if_live(session, &new_script(event, Some(("p", &one))))
            .await
            .unwrap());

        assert_eq!(rows(&pool, "persona_event_scripts").await, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn beats_are_counted_as_of_a_moment(pool: PgPool) {
        let user = Uuid::new_v4();
        let (session, event) = session_and_event(&pool, user).await;
        let repo = ScriptRepo { pool: &pool };
        let three = beats(&["one", "two", "three"]);
        repo.insert_if_live(session, &new_script(event, Some(("p", &three))))
            .await
            .unwrap();
        speak(&pool, event, session, 0, "2026-10-01T01:00:00Z").await;
        speak(&pool, event, session, 1, "2026-10-01T01:10:00Z").await;

        let at = |s: &'static str| repo.read(std::slice::from_ref(&event), t(s));
        let early = at("2026-10-01T01:05:00Z").await.unwrap().remove(0);
        assert_eq!(early.spoken, 1);
        assert_eq!(early.next(), Some((1, "two")));
        // A message sent at the moment itself is not before it.
        let edge = at("2026-10-01T01:10:00Z").await.unwrap().remove(0);
        assert_eq!(edge.spoken, 1);
        let late = at("2026-10-01T01:20:00Z").await.unwrap().remove(0);
        assert_eq!(late.spoken, 2);
        assert_eq!(late.left(), 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_deleted_message_leaves_its_beat_spoken(pool: PgPool) {
        let user = Uuid::new_v4();
        let (session, event) = session_and_event(&pool, user).await;
        let repo = ScriptRepo { pool: &pool };
        let one = beats(&["one"]);
        repo.insert_if_live(session, &new_script(event, Some(("p", &one))))
            .await
            .unwrap();
        let message = speak(&pool, event, session, 0, "2026-10-01T01:00:00Z").await;

        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(message)
            .execute(&pool)
            .await
            .unwrap();

        let message_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT message_id FROM engine.persona_event_beats WHERE event_id = $1",
        )
        .bind(event)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(message_id, None);
        let read = repo
            .read(&[event], t("2026-10-01T00:00:00Z"))
            .await
            .unwrap()
            .remove(0);
        assert_eq!(read.spoken, 1);
        assert_eq!(read.next(), None);
        assert_eq!(read.left(), 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deleting_the_event_takes_the_script_and_its_beats(pool: PgPool) {
        let user = Uuid::new_v4();
        let (session, event) = session_and_event(&pool, user).await;
        let one = beats(&["one"]);
        ScriptRepo { pool: &pool }
            .insert_if_live(session, &new_script(event, Some(("p", &one))))
            .await
            .unwrap();
        speak(&pool, event, session, 0, "2026-10-01T01:00:00Z").await;

        sqlx::query("DELETE FROM engine.persona_events WHERE id = $1")
            .bind(event)
            .execute(&pool)
            .await
            .unwrap();

        assert_eq!(rows(&pool, "persona_event_scripts").await, 0);
        assert_eq!(rows(&pool, "persona_event_beats").await, 0);
    }
}
