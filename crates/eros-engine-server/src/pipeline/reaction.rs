// SPDX-License-Identifier: AGPL-3.0-only
//! `chat_reaction`: after a chat turn she may tap an emoji onto the user's
//! message (spec 2026-12-05-chat-reaction-design.md). The engine's dice
//! decides whether the model is asked (`post_process`); this module is the
//! call: the payload, the answer, the validation and the write.

use uuid::Uuid;

use eros_engine_core::persona::CompanionPersona;
use eros_engine_llm::model_config::{ResolvedReaction, REACTION_TASK};
use eros_engine_store::chat::ChatRepo;

use crate::state::AppState;

/// The body a section writes when it has nothing.
const NONE: &str = "（无）";

/// The user message of the call (spec 2026-12-05-chat-reaction-design.md §6):
/// the judge's persona block, which carries its own `[角色人格]` heading and
/// is left out when blank, then `[最近对话]`, `[对方这条消息]`, `[她的回复]`,
/// and `[可用表情]` only when the deployment narrows the range.
pub(crate) fn payload(
    persona_brief: &str,
    transcript: &str,
    user_line: &str,
    reply: &str,
    allowed: Option<&[&'static str]>,
) -> String {
    let transcript = if transcript.trim().is_empty() {
        NONE
    } else {
        transcript
    };
    let mut sections = Vec::new();
    if !persona_brief.trim().is_empty() {
        sections.push(persona_brief.trim().to_string());
    }
    sections.push(format!("[最近对话]\n{transcript}"));
    sections.push(format!("[对方这条消息]\n{user_line}"));
    sections.push(format!("[她的回复]\n{reply}"));
    if let Some(allowed) = allowed {
        sections.push(format!("[可用表情]\n{}", allowed.join(" ")));
    }
    sections.join("\n\n")
}

#[derive(serde::Deserialize)]
struct Answer {
    emoji: String,
}

/// The `emoji` field of the model's answer, fences and surrounding prose
/// tolerated; `None` when the answer has no such object.
pub(crate) fn parse_emoji(answer: &str) -> Option<String> {
    super::parse_llm_json::<Answer>(answer).map(|a| a.emoji)
}

/// Ask the model which emoji she taps onto `user_message_id`, and write it.
/// Returns the stored emoji; `None` when she taps none.
///
/// The fallback chain is walked only on a transport failure or a timeout.
/// An answer that came back is definitive, as the input filter's is: a blank
/// emoji, one that is not exactly one standard emoji within the deployment's
/// range, or an answer that does not parse is "no reaction". Each answered
/// call is recorded in `llm_generations`. Never fails the turn.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn react(
    state: &AppState,
    c: &ResolvedReaction,
    persona: &CompanionPersona,
    session_id: Uuid,
    user_message_id: Uuid,
    user_line: &str,
    reply: &str,
    romance_compatible: bool,
    client_id: Option<&str>,
) -> Option<String> {
    use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
    let chat_repo = ChatRepo { pool: &state.pool };
    let transcript = super::stream::transcript_before(
        &chat_repo,
        session_id,
        user_message_id,
        romance_compatible,
    )
    .await;
    let allow = state.config.reaction_emoji.as_ref();
    let user_payload = payload(
        &super::stream::build_persona_brief(persona),
        &transcript,
        user_line,
        reply,
        allow.map(|a| a.listing()),
    );
    for model_id in std::iter::once(&c.model).chain(&c.fallback_model) {
        let req = ChatRequest {
            model: model_id.clone(),
            fallback_model: vec![],
            messages: vec![
                ChatMessage {
                    role: "system".into(),
                    content: c.prompt.clone(),
                },
                ChatMessage {
                    role: "user".into(),
                    content: user_payload.clone(),
                },
            ],
            temperature: c.temperature as f32,
            max_tokens: c.max_tokens,
            sampling: c.sampling,
            user: client_id.map(str::to_string),
            session_id: Some(session_id.to_string()),
            task: Some(REACTION_TASK.into()),
            ..Default::default()
        };
        let resp = match tokio::time::timeout(
            super::stream::FILTER_TIMEOUT,
            state.openrouter.execute(req),
        )
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                tracing::warn!(model = %model_id, error = %e, "reaction: model error; next");
                continue;
            }
            Err(_) => {
                tracing::warn!(model = %model_id, "reaction: timeout; next");
                continue;
            }
        };
        super::record_generation(
            &state.pool,
            super::GenerationRecord {
                task: REACTION_TASK,
                session_id: Some(session_id),
                generation_id: resp.generation_id.as_deref(),
                model: resp.model.as_deref(),
                usage: resp.usage.as_ref(),
            },
        )
        .await;
        let emoji = parse_emoji(&resp.reply)?;
        let emoji = crate::reaction::validate(emoji.trim(), allow).ok()?;
        return match chat_repo
            .set_character_reaction_if_live(session_id, user_message_id, emoji)
            .await
        {
            Ok(true) => Some(emoji.to_string()),
            Ok(false) => None,
            Err(e) => {
                tracing::warn!(%session_id, error = %e, "reaction: write failed");
                None
            }
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use eros_engine_core::persona::{PersonaGenome, PersonaInstance};
    use eros_engine_llm::model_config::ModelConfig;
    use eros_engine_llm::openrouter::OpenRouterClient;
    use serde_json::json;
    use sqlx::PgPool;
    use wiremock::matchers::{body_partial_json, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn the_payload_has_its_sections_in_order() {
        assert_eq!(
            payload(
                "[角色人格] Mia，24岁",
                "用户: 在吗\nAI: 在",
                "我升职了",
                "恭喜你呀",
                None
            ),
            "[角色人格] Mia，24岁\n\n[最近对话]\n用户: 在吗\nAI: 在\n\n\
             [对方这条消息]\n我升职了\n\n[她的回复]\n恭喜你呀"
        );
        assert_eq!(
            payload("", " ", "我升职了", "恭喜你呀", None),
            "[最近对话]\n（无）\n\n[对方这条消息]\n我升职了\n\n[她的回复]\n恭喜你呀"
        );
    }

    #[test]
    fn the_payload_lists_allowed_emoji_only_when_narrowed() {
        let p = payload("", "", "hi", "嗨", Some(&["👍", "❤️"]));
        assert!(p.ends_with("[她的回复]\n嗨\n\n[可用表情]\n👍 ❤️"), "{p}");
        assert!(!payload("", "", "hi", "嗨", None).contains("可用表情"));
    }

    #[test]
    fn parse_emoji_reads_the_field() {
        assert_eq!(parse_emoji(r#"{"emoji":"❤️"}"#).as_deref(), Some("❤️"));
        assert_eq!(
            parse_emoji("```json\n{\"emoji\": \"🎉\"}\n```").as_deref(),
            Some("🎉")
        );
        assert_eq!(
            parse_emoji(r#"好的 {"emoji":"👍"} 就这个"#).as_deref(),
            Some("👍")
        );
        assert_eq!(parse_emoji(r#"{"emoji":""}"#).as_deref(), Some(""));
        assert_eq!(parse_emoji("nope"), None);
        assert_eq!(parse_emoji(r#"{"other":"❤️"}"#), None);
    }

    struct Turn {
        session_id: Uuid,
        message_id: Uuid,
        persona: CompanionPersona,
    }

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
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', '我升职了') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap();
        Turn {
            session_id,
            message_id,
            persona: CompanionPersona {
                instance_id,
                genome: PersonaGenome {
                    id: Some(genome_id),
                    name: "Mia".into(),
                    system_prompt: "sp".into(),
                    tip_personality: None,
                    art_metadata: json!({}),
                },
                instance: PersonaInstance {
                    id: instance_id,
                    genome_id: Some(genome_id),
                    owner_uid: user_id,
                    status: "active".into(),
                },
                items: vec![],
            },
        }
    }

    const CONFIG: &str = "[tasks.chat_reaction]\nmodel = \"primary\"\nfallback = [\"backup\"]\n\
                          filter_prompt = \"pick one\"\n";

    fn state_for(pool: &PgPool, mock: &MockServer) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(ModelConfig::from_toml_str(CONFIG).unwrap());
        state.openrouter = Arc::new(OpenRouterClient::with_base_url(
            "k".into(),
            format!("{}/api/v1/chat/completions", mock.uri()),
        ));
        state
    }

    fn answers(content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "id": "gen-reaction",
            "model": "served/model",
            "choices": [{"message": {"content": content}}],
            "usage": {"total_tokens": 10}
        }))
    }

    async fn run(state: &AppState, turn: &Turn) -> Option<String> {
        let c = state.model_config.resolve_reaction().unwrap();
        react(
            state,
            &c,
            &turn.persona,
            turn.session_id,
            turn.message_id,
            "我升职了",
            "恭喜你呀",
            false,
            None,
        )
        .await
    }

    async fn stored(pool: &PgPool, id: Uuid) -> Option<String> {
        sqlx::query_scalar("SELECT reaction FROM engine.chat_messages WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn answering(content: &str) -> MockServer {
        let mock = MockServer::start().await;
        Mock::given(path("/api/v1/chat/completions"))
            .respond_with(answers(content))
            .mount(&mock)
            .await;
        mock
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_valid_answer_lands_on_the_user_row(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        // Unqualified in the answer, fully qualified once stored.
        let mock = answering("{\"emoji\":\"\u{2764}\"}").await;
        let state = state_for(&pool, &mock);
        assert_eq!(run(&state, &turn).await.as_deref(), Some("❤️"));
        assert_eq!(stored(&pool, turn.message_id).await.as_deref(), Some("❤️"));
        let reqs = mock.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
        assert_eq!(body["messages"][0]["content"], "pick one");
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(user.starts_with("[角色人格] Mia"), "{user}");
        assert!(
            user.ends_with("[对方这条消息]\n我升职了\n\n[她的回复]\n恭喜你呀"),
            "{user}"
        );
        let tasks: Vec<String> = sqlx::query_scalar("SELECT task FROM engine.llm_generations")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(tasks, vec!["chat_reaction".to_string()]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_answer_writes_nothing_and_calls_no_fallback(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = answering(r#"{"emoji":""}"#).await;
        let state = state_for(&pool, &mock);
        assert_eq!(run(&state, &turn).await, None);
        assert_eq!(stored(&pool, turn.message_id).await, None);
        assert_eq!(mock.received_requests().await.unwrap().len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn two_emoji_or_text_writes_nothing(pool: PgPool) {
        for answer in [r#"{"emoji":"❤️🔥"}"#, r#"{"emoji":"❤️ yes"}"#, "sure thing"] {
            let turn = seed_turn(&pool).await;
            let mock = answering(answer).await;
            let state = state_for(&pool, &mock);
            assert_eq!(run(&state, &turn).await, None, "{answer}");
            assert_eq!(stored(&pool, turn.message_id).await, None, "{answer}");
            assert_eq!(mock.received_requests().await.unwrap().len(), 1, "{answer}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emoji_outside_the_allowlist_writes_nothing(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = answering(r#"{"emoji":"🔥"}"#).await;
        let mut state = state_for(&pool, &mock);
        state.config.reaction_emoji =
            crate::reaction::ReactionAllowlist::parse(Some("👍,❤️")).unwrap();
        assert_eq!(run(&state, &turn).await, None);
        assert_eq!(stored(&pool, turn.message_id).await, None);
        let reqs = mock.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(user.ends_with("[可用表情]\n👍 ❤️"), "{user}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_transport_failure_moves_to_the_fallback(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        Mock::given(path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": "primary"})))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        Mock::given(path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": "backup"})))
            .respond_with(answers(r#"{"emoji":"🎉"}"#))
            .mount(&mock)
            .await;
        let state = state_for(&pool, &mock);
        assert_eq!(run(&state, &turn).await.as_deref(), Some("🎉"));
        assert_eq!(stored(&pool, turn.message_id).await.as_deref(), Some("🎉"));
    }
}
