// SPDX-License-Identifier: AGPL-3.0-only
//! `turn_signal`: after a chat turn a model reads the user's message as one
//! of the drive labels, applied to the state stored on that message's row.
//! `post_process` decides whether the turn is labelled; this module is the
//! call: the payload, the answer and the write.

use uuid::Uuid;

use eros_engine_core::drives::Label;
use eros_engine_llm::model_config::{ResolvedTurnSignal, TURN_SIGNAL_TASK};
use eros_engine_store::chat::ChatRepo;

use crate::state::AppState;

/// The user message of the call.
pub(crate) fn payload(transcript: &str, user_line: &str) -> String {
    let transcript = if transcript.trim().is_empty() {
        super::reaction::NONE
    } else {
        transcript
    };
    format!("[最近对话]\n{transcript}\n\n[用户最新消息]\n{user_line}")
}

#[derive(serde::Deserialize)]
struct Answer {
    signal: Label,
}

/// The label the answer's JSON object names under `signal`; `None` when it
/// names none of them.
pub(crate) fn parse_signal(answer: &str) -> Option<Label> {
    super::parse_llm_json::<Answer>(answer).map(|a| a.signal)
}

/// Ask the model how the user's message `user_message_id` reads and apply the
/// label to the state on that row. Returns the label when it was written;
/// `None` when the call failed or ran out of time, gave no label, or the
/// write was dropped. An answered call is recorded in `llm_generations`
/// against `session_id`. Never fails the turn.
pub(crate) async fn label(
    state: &AppState,
    c: &ResolvedTurnSignal,
    session_id: Uuid,
    user_message_id: Uuid,
    user_line: &str,
    romance_compatible: bool,
    client_id: Option<&str>,
) -> Option<Label> {
    use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
    let chat_repo = ChatRepo { pool: &state.pool };
    let transcript = super::stream::transcript_before(
        &chat_repo,
        session_id,
        user_message_id,
        romance_compatible,
    )
    .await;
    let req = ChatRequest {
        model: c.model.clone(),
        fallback_model: c.fallback_model.clone(),
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: c.prompt.clone(),
            },
            ChatMessage {
                role: "user".into(),
                content: payload(&transcript, user_line),
            },
        ],
        temperature: c.temperature as f32,
        max_tokens: c.max_tokens,
        sampling: c.sampling,
        user: client_id.map(str::to_string),
        session_id: Some(session_id.to_string()),
        task: Some(TURN_SIGNAL_TASK.into()),
        ..Default::default()
    };
    let resp = match tokio::time::timeout(
        state.model_config.deadline(TURN_SIGNAL_TASK),
        state.openrouter.execute(req),
    )
    .await
    {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            tracing::warn!(%session_id, error = %e, "turn signal: model error");
            return None;
        }
        Err(_) => {
            tracing::warn!(%session_id, "turn signal: timeout");
            return None;
        }
    };
    super::record_generation(
        &state.pool,
        super::GenerationRecord {
            task: TURN_SIGNAL_TASK,
            session_id: Some(session_id),
            generation_id: resp.generation_id.as_deref(),
            model: resp.model.as_deref(),
            served_model: resp.model.as_deref(),
            usage: resp.usage.as_ref(),
            first_token_ms: None,
            duration_ms: Some(resp.duration_ms),
        },
    )
    .await;
    let label = parse_signal(&resp.reply)?;
    match chat_repo.label_needs(user_message_id, label).await {
        Ok(true) => Some(label),
        Ok(false) => None,
        Err(e) => {
            tracing::warn!(%session_id, error = %e, "turn signal: write failed");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    use chrono::{DateTime, Utc};
    use eros_engine_core::drives::{apply_label, State};
    use eros_engine_core::needs::{snapshot_json, Marks};
    use eros_engine_llm::model_config::ModelConfig;
    use eros_engine_llm::openrouter::OpenRouterClient;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn the_payload_is_the_transcript_and_the_message() {
        assert_eq!(
            payload("用户: 在吗\nAI: 在", "我升职了"),
            "[最近对话]\n用户: 在吗\nAI: 在\n\n[用户最新消息]\n我升职了"
        );
        assert_eq!(
            payload(" \n", "我升职了"),
            "[最近对话]\n（无）\n\n[用户最新消息]\n我升职了"
        );
    }

    #[test]
    fn parse_signal_reads_a_known_label_only() {
        assert_eq!(parse_signal(r#"{"signal":"cold"}"#), Some(Label::Cold));
        assert_eq!(
            parse_signal("```json\n{\"signal\": \"cold\"}\n```"),
            Some(Label::Cold)
        );
        assert_eq!(
            parse_signal(r#"好的 {"signal":"cold"} 就这个"#),
            Some(Label::Cold)
        );
        for (name, label) in [
            ("affectionate", Label::Affectionate),
            ("playful", Label::Playful),
            ("vulnerable", Label::Vulnerable),
            ("reassuring", Label::Reassuring),
            ("cold", Label::Cold),
            ("conflict", Label::Conflict),
            ("distant", Label::Distant),
            ("struggling", Label::Struggling),
            ("hostile", Label::Hostile),
            ("fear_separation", Label::FearSeparation),
            ("fear_death", Label::FearDeath),
            ("fear_concern", Label::FearConcern),
            ("fear_general", Label::FearGeneral),
            ("neutral", Label::Neutral),
        ] {
            assert_eq!(
                parse_signal(&format!("{{\"signal\":\"{name}\"}}")),
                Some(label),
                "{name}"
            );
        }
        for answer in [
            r#"{"signal":null}"#,
            r#"{"signal":"angry"}"#,
            r#"{"other":"cold"}"#,
            "nope",
        ] {
            assert_eq!(parse_signal(answer), None, "{answer}");
        }
    }

    const SENT: &str = "2026-12-01T10:00:00Z";

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    struct Turn {
        session_id: Uuid,
        message_id: Uuid,
    }

    /// A user row sent at [`SENT`] holding a state at rest.
    async fn seed_turn(pool: &PgPool) -> Turn {
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Mia', 'sp', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id)
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let message_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at, metadata) \
             VALUES ($1, 'user', '我升职了', $2, $3) RETURNING id",
        )
        .bind(session_id)
        .bind(at(SENT))
        .bind(json!({ "needs": at_rest() }))
        .fetch_one(pool)
        .await
        .unwrap();
        Turn {
            session_id,
            message_id,
        }
    }

    fn at_rest() -> Value {
        snapshot_json(&State::at_rest(0), &Marks::default())
    }

    const CONFIG: &str = "[tasks.pde_decision]\nmodel = \"judge\"\nfilter_prompt = \"judge it\"\n\
                          [tasks.turn_signal]\nmodel = \"primary\"\nfallback = [\"backup\"]\n\
                          filter_prompt = \"label it\"\n";

    fn state_for(pool: &PgPool, mock: &MockServer, config: &str) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(ModelConfig::from_toml_str(config).unwrap());
        state.openrouter = Arc::new(OpenRouterClient::with_base_url(
            "k".into(),
            format!("{}/api/v1/chat/completions", mock.uri()),
        ));
        state
    }

    fn answers(content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "id": "gen-signal",
            "model": "served/model",
            "choices": [{"message": {"content": content}}],
            "usage": {"total_tokens": 10}
        }))
    }

    async fn responding(response: ResponseTemplate) -> MockServer {
        let mock = MockServer::start().await;
        Mock::given(path("/api/v1/chat/completions"))
            .respond_with(response)
            .mount(&mock)
            .await;
        mock
    }

    async fn run(state: &AppState, turn: &Turn) -> Option<Label> {
        let c = state.model_config.resolve_turn_signal().unwrap();
        label(
            state,
            &c,
            turn.session_id,
            turn.message_id,
            "我升职了",
            false,
            None,
        )
        .await
    }

    async fn stored(pool: &PgPool, id: Uuid) -> Value {
        sqlx::query_scalar("SELECT metadata -> 'needs' FROM engine.chat_messages WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_label_lands_on_the_rows_state(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = responding(answers(r#"{"signal":"cold"}"#)).await;
        let state = state_for(&pool, &mock, CONFIG);

        assert_eq!(run(&state, &turn).await, Some(Label::Cold));

        let labelled = apply_label(&State::at_rest(0), Label::Cold, at(SENT));
        assert_eq!(
            stored(&pool, turn.message_id).await,
            snapshot_json(&labelled, &Marks::default())
        );
        let reqs = mock.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
        assert_eq!(body["messages"][0]["content"], "label it");
        assert_eq!(
            body["messages"][1]["content"],
            "[最近对话]\n（无）\n\n[用户最新消息]\n我升职了"
        );
        let generations: Vec<(String, Option<Uuid>)> =
            sqlx::query_as("SELECT task, session_id FROM engine.llm_generations")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            generations,
            vec![("turn_signal".to_string(), Some(turn.session_id))]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_null_or_unknown_label_writes_nothing(pool: PgPool) {
        for answer in [r#"{"signal":null}"#, r#"{"signal":"angry"}"#] {
            let turn = seed_turn(&pool).await;
            let mock = responding(answers(answer)).await;
            let state = state_for(&pool, &mock, CONFIG);
            assert_eq!(run(&state, &turn).await, None, "{answer}");
            assert_eq!(stored(&pool, turn.message_id).await, at_rest(), "{answer}");
            assert_eq!(mock.received_requests().await.unwrap().len(), 1, "{answer}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_or_late_call_writes_nothing(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = responding(ResponseTemplate::new(500)).await;
        let state = state_for(&pool, &mock, CONFIG);
        assert_eq!(run(&state, &turn).await, None);
        assert_eq!(stored(&pool, turn.message_id).await, at_rest());
        assert_eq!(mock.received_requests().await.unwrap().len(), 2);

        let late = answers(r#"{"signal":"cold"}"#).set_delay(Duration::from_secs(3));
        let mock = responding(late).await;
        let state = state_for(&pool, &mock, &format!("{CONFIG}timeout_secs = 1\n"));
        assert_eq!(run(&state, &turn).await, None);
        assert_eq!(stored(&pool, turn.message_id).await, at_rest());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_label_is_dropped_once_the_next_message_is_stored(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '在吗', $2)",
        )
        .bind(turn.session_id)
        .bind(at("2026-12-01T10:00:05Z"))
        .execute(&pool)
        .await
        .unwrap();
        let mock = responding(answers(r#"{"signal":"cold"}"#)).await;
        let state = state_for(&pool, &mock, CONFIG);
        assert_eq!(run(&state, &turn).await, None);
        assert_eq!(mock.received_requests().await.unwrap().len(), 1);
        assert_eq!(stored(&pool, turn.message_id).await, at_rest());
    }
}
