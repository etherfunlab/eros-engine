// SPDX-License-Identifier: AGPL-3.0-only
//! The video prompt job (spec 2026-12-05-video-prompt-compose-design.md §6):
//! for a picture she sent, one short motion instruction for an image-to-video
//! model, written from what the picture cannot show. The route gathers the
//! inputs and inserts the job's row; [`run`] is the detached task that asks
//! the model chain and ends the row. Nothing here touches the session.

use eros_engine_llm::failure::{AttemptFailure, GatewayError, GatewayKind};
use eros_engine_llm::model_config::{ResolvedVideoPromptCompose, VIDEO_PROMPT_COMPOSE_TASK};
use eros_engine_llm::openrouter::{ChatMessage as LlmMessage, ChatRequest, VisionRequest};
use eros_engine_store::chat::ChatMessage;
use eros_engine_store::image_events::ImageComposeEventRepo;
use eros_engine_store::video_events::{VideoEventFinish, VideoEventRepo};
use sqlx::PgPool;
use uuid::Uuid;

use crate::state::AppState;

/// What the job tells the model, one field per payload section. A blank field
/// has nothing to say and its section is left out.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct VideoInputs {
    /// `[此刻状态]`: the events under way when the picture was composed.
    pub current_state: String,
    /// `[亲密]`: which side leads, as the picture's composer read it.
    pub intimacy: String,
    /// `[她随图说的话]`: the image row's own text.
    pub said: String,
    /// `[配文]`: the picture's caption.
    pub caption: String,
    /// `[对方想看到的]`: what the user asks to see happen.
    pub wanted: String,
    /// `[画面]`: the picture's subject, told only when no image is attached.
    pub picture: String,
}

impl VideoInputs {
    /// The user message's text. With an image attached the picture speaks for
    /// itself and `[画面]` is left out; with every section left out the text
    /// is `（无）` and the model works from the picture alone.
    pub(crate) fn payload(&self, image_attached: bool) -> String {
        let picture = if image_attached { "" } else { &self.picture };
        let sections: Vec<String> = [
            ("此刻状态", self.current_state.as_str()),
            ("亲密", self.intimacy.as_str()),
            ("她随图说的话", self.said.as_str()),
            ("配文", self.caption.as_str()),
            ("对方想看到的", self.wanted.as_str()),
            ("画面", picture),
        ]
        .into_iter()
        .filter(|(_, body)| !body.trim().is_empty())
        .map(|(name, body)| format!("[{name}]\n{}", body.trim()))
        .collect();
        if sections.is_empty() {
            "（无）".to_string()
        } else {
            sections.join("\n\n")
        }
    }

    /// The job row's `inputs`: the sections as given and whether an image was
    /// attached. The image's URL is not kept.
    pub(crate) fn to_json(&self, image_attached: bool) -> serde_json::Value {
        serde_json::json!({
            "current_state": self.current_state,
            "intimacy": self.intimacy,
            "said": self.said,
            "caption": self.caption,
            "wanted": self.wanted,
            "picture": if image_attached { "" } else { self.picture.as_str() },
            "image_attached": image_attached,
        })
    }
}

/// The job's inputs for the image turn `message` (its `metadata.image` is
/// `marker`). `[此刻状态]` and `[亲密]` are the scene as the picture's
/// composer read it: the `inputs` of the audit row the marker names. A
/// picture with no audit row, or whose row lacks a key, has neither; a failed
/// read is treated the same.
pub(crate) async fn gather(
    pool: &PgPool,
    session_id: Uuid,
    message: &ChatMessage,
    marker: &serde_json::Value,
    content: Option<&str>,
) -> VideoInputs {
    let text = |v: &serde_json::Value, key: &str| {
        v.get(key)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let event_id = marker
        .get("compose_event_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok());
    let composed = match event_id {
        Some(id) => ImageComposeEventRepo { pool }
            .inputs_in_session(id, session_id)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(%session_id, error = %e, "video-compose: picture inputs read failed");
                None
            }),
        None => None,
    }
    .unwrap_or(serde_json::Value::Null);
    VideoInputs {
        current_state: text(&composed, "current_state"),
        intimacy: text(&composed, "intimacy"),
        said: message.content.trim().to_string(),
        caption: text(marker, "caption"),
        wanted: content.map(str::trim).unwrap_or_default().to_string(),
        picture: text(marker, "prompt"),
    }
}

/// Run the job `job_id`: ask each model of the chain in turn and end the row.
/// With `image_url` the request carries the picture as an image block after
/// the text; without it the same task is a plain text request. An attempt
/// that fails in transport, runs past `c.timeout`, or answers with nothing
/// moves to the next model. The stored prompt is the model's, verbatim. Every
/// answered call is recorded in `llm_generations` under the task.
pub(crate) async fn run(
    state: AppState,
    c: ResolvedVideoPromptCompose,
    session_id: Uuid,
    job_id: Uuid,
    payload: String,
    image_url: Option<String>,
) {
    const TASK: &str = VIDEO_PROMPT_COMPOSE_TASK;
    let mut attempts: i16 = 0;
    let mut last_failure: Option<&'static str> = None;
    let mut last_generation_id: Option<String> = None;
    let mut failures: Vec<AttemptFailure> = Vec::new();
    let mut outcome: Option<(String, Option<String>)> = None;
    for model_id in std::iter::once(&c.model).chain(&c.fallback_model) {
        attempts += 1;
        let call = async {
            match &image_url {
                Some(url) => {
                    state
                        .openrouter
                        .execute_vision(VisionRequest {
                            model: model_id.clone(),
                            fallback_model: vec![],
                            system_prompt: c.prompt.clone(),
                            image_url: url.clone(),
                            caption: Some(payload.clone()),
                            temperature: c.temperature as f32,
                            max_tokens: c.max_tokens,
                            sampling: c.sampling,
                            task: Some(TASK.into()),
                        })
                        .await
                }
                None => {
                    state
                        .openrouter
                        .execute(ChatRequest {
                            model: model_id.clone(),
                            fallback_model: vec![],
                            messages: vec![
                                LlmMessage {
                                    role: "system".into(),
                                    content: c.prompt.clone(),
                                },
                                LlmMessage {
                                    role: "user".into(),
                                    content: payload.clone(),
                                },
                            ],
                            temperature: c.temperature as f32,
                            max_tokens: c.max_tokens,
                            sampling: c.sampling,
                            task: Some(TASK.into()),
                            ..Default::default()
                        })
                        .await
                }
            }
        };
        let started = std::time::Instant::now();
        let resp = match tokio::time::timeout(c.timeout, call).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                tracing::warn!(model = %model_id, error = %e, "video-compose: model error; next");
                failures.push(AttemptFailure::from_llm_error(TASK, model_id, &e));
                last_failure = Some(super::stream::operation_failure_pointer(&failures));
                // Nothing came back: an earlier answered call must not be
                // named as the one behind this outcome.
                last_generation_id = None;
                continue;
            }
            Err(_) => {
                tracing::warn!(model = %model_id, "video-compose: timeout; next");
                failures.push(AttemptFailure::Gateway(GatewayError {
                    task: TASK.to_string(),
                    model: Some(model_id.clone()),
                    kind: GatewayKind::TotalTimeout,
                    message: format!("no answer within {}s", c.timeout.as_secs()),
                }));
                last_failure = Some(super::stream::operation_failure_pointer(&failures));
                last_generation_id = None;
                continue;
            }
        };
        let generation_id = super::record_generation(
            &state.pool,
            super::GenerationRecord {
                task: TASK,
                session_id: Some(session_id),
                generation_id: resp.generation_id.as_deref(),
                model: resp.model.as_deref(),
                served_model: resp.model.as_deref(),
                usage: resp.usage.as_ref(),
                first_token_ms: None,
                duration_ms: Some(super::elapsed_ms(started)),
            },
        )
        .await;
        let text = resp.reply.trim();
        if text.is_empty() {
            tracing::warn!(model = %model_id, "video-compose: empty reply; next");
            last_failure = Some("empty");
            last_generation_id = generation_id;
            continue;
        }
        let (prompt, _) = super::stream::parse_compose_reply(text);
        if prompt.is_empty() {
            tracing::warn!(model = %model_id, "video-compose: empty prompt after parse; next");
            last_failure = Some("empty_prompt");
            last_generation_id = generation_id;
            continue;
        }
        outcome = Some((prompt, generation_id));
        break;
    }
    let (llm_attempts, gateway_errors) = super::stream::split_failures(&failures);
    let finish = match &outcome {
        Some((prompt, generation_id)) => VideoEventFinish {
            status: "ok",
            prompt: Some(prompt),
            generation_id: generation_id.as_deref(),
            attempts,
            last_failure: None,
            llm_attempts,
            gateway_errors,
        },
        None => VideoEventFinish {
            status: "exhausted",
            prompt: None,
            generation_id: last_generation_id.as_deref(),
            attempts,
            last_failure,
            llm_attempts,
            gateway_errors,
        },
    };
    match (VideoEventRepo { pool: &state.pool })
        .finish_if_live(session_id, job_id, finish)
        .await
    {
        Ok(true) => {}
        Ok(false) => tracing::info!(%job_id, "video-compose: the job's row is gone or closed"),
        Err(e) => tracing::warn!(%job_id, error = %e, "video-compose: finish write failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use eros_engine_store::chat::ChatRepo;

    use eros_engine_llm::model_config::ModelConfig;
    use eros_engine_llm::openrouter::OpenRouterClient;
    use eros_engine_store::image_events::{ImageComposeEventInsert, ImageComposeEventRepo};
    use serde_json::json;
    use sqlx::PgPool;
    use wiremock::matchers::{body_partial_json, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn full() -> VideoInputs {
        VideoInputs {
            current_state: "短途旅游；在坐火车".into(),
            intimacy: "她主导".into(),
            said: "看我".into(),
            caption: "车窗边的她".into(),
            wanted: "让她回头笑".into(),
            picture: "she leans on the window".into(),
        }
    }

    #[test]
    fn payload_orders_the_sections_and_drops_the_blank_ones() {
        assert_eq!(
            full().payload(true),
            "[此刻状态]\n短途旅游；在坐火车\n\n[亲密]\n她主导\n\n[她随图说的话]\n看我\n\n\
             [配文]\n车窗边的她\n\n[对方想看到的]\n让她回头笑"
        );
        let some = VideoInputs {
            intimacy: " ".into(),
            said: String::new(),
            wanted: String::new(),
            ..full()
        };
        assert_eq!(
            some.payload(true),
            "[此刻状态]\n短途旅游；在坐火车\n\n[配文]\n车窗边的她"
        );
    }

    #[test]
    fn payload_without_a_section_is_none() {
        assert_eq!(VideoInputs::default().payload(true), "（无）");
        // The picture's subject is all there is, and the picture is attached.
        let only_picture = VideoInputs {
            picture: "she waves".into(),
            ..Default::default()
        };
        assert_eq!(only_picture.payload(true), "（无）");
    }

    #[test]
    fn the_picture_section_shows_only_without_an_image() {
        assert!(!full().payload(true).contains("[画面]"));
        assert!(full()
            .payload(false)
            .ends_with("[对方想看到的]\n让她回头笑\n\n[画面]\nshe leans on the window"));
        let attached = full().to_json(true);
        assert_eq!(attached["image_attached"], true);
        assert_eq!(attached["picture"], "");
        assert_eq!(attached["current_state"], "短途旅游；在坐火车");
        let text_only = full().to_json(false);
        assert_eq!(text_only["image_attached"], false);
        assert_eq!(text_only["picture"], "she leans on the window");
        for key in ["intimacy", "said", "caption", "wanted"] {
            assert!(text_only[key].is_string(), "{key}");
        }
    }

    struct Picture {
        session_id: Uuid,
        message: ChatMessage,
        marker: serde_json::Value,
    }

    /// An image turn: its row carries `content` and a marker whose audit row
    /// holds `inputs` when given.
    async fn seed_picture(
        pool: &PgPool,
        content: &str,
        inputs: Option<serde_json::Value>,
    ) -> Picture {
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
        let mut marker = json!({"prompt": "she leans on the window", "caption": "车窗边的她"});
        if let Some(inputs) = inputs {
            let event = ImageComposeEventRepo { pool }
                .record(ImageComposeEventInsert {
                    source: "chat_reply_image",
                    user_id,
                    instance_id: Some(instance_id),
                    session_id: Some(session_id),
                    status: "ok",
                    inputs,
                    subject: Some("she leans on the window"),
                    caption: Some("车窗边的她"),
                    composed_prompt: Some("she leans on the window"),
                    variant: None,
                    generation_id: None,
                    attempts: 1,
                    last_failure: None,
                    llm_attempts: None,
                    gateway_errors: None,
                })
                .await
                .unwrap();
            marker["compose_event_id"] = json!(event.to_string());
        }
        let message_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'assistant', $2, $3) RETURNING id",
        )
        .bind(session_id)
        .bind(content)
        .bind(json!({"image": marker}))
        .fetch_one(pool)
        .await
        .unwrap();
        let message = ChatRepo { pool }
            .message_by_id_in_session(session_id, message_id)
            .await
            .unwrap()
            .unwrap();
        Picture {
            session_id,
            message,
            marker,
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn gather_reads_the_state_and_intimacy_of_the_pictures_audit_row(pool: PgPool) {
        let p = seed_picture(
            &pool,
            " 看我 ",
            Some(json!({"current_state": "在坐火车", "intimacy": "她主导", "clothing": "西装"})),
        )
        .await;
        let got = gather(
            &pool,
            p.session_id,
            &p.message,
            &p.marker,
            Some(" 让她回头笑 "),
        )
        .await;
        assert_eq!(
            got,
            VideoInputs {
                current_state: "在坐火车".into(),
                intimacy: "她主导".into(),
                said: "看我".into(),
                caption: "车窗边的她".into(),
                wanted: "让她回头笑".into(),
                picture: "she leans on the window".into(),
            }
        );
    }

    /// A picture with no audit row, or whose row lacks the keys, has neither
    /// section; the rest is still read.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn gather_without_an_audit_row_has_neither(pool: PgPool) {
        let bare = seed_picture(&pool, "", None).await;
        let got = gather(&pool, bare.session_id, &bare.message, &bare.marker, None).await;
        assert_eq!(
            got,
            VideoInputs {
                caption: "车窗边的她".into(),
                picture: "she leans on the window".into(),
                ..Default::default()
            }
        );
        let old = seed_picture(&pool, "", Some(json!({"appearance": "long hair"}))).await;
        let got = gather(&pool, old.session_id, &old.message, &old.marker, None).await;
        assert_eq!(
            (got.current_state.as_str(), got.intimacy.as_str()),
            ("", "")
        );
        // An event of another session is not read.
        let theirs = seed_picture(&pool, "", Some(json!({"current_state": "在海边"}))).await;
        let got = gather(&pool, bare.session_id, &bare.message, &theirs.marker, None).await;
        assert_eq!(got.current_state, "");
    }

    const CONFIG: &str = "[tasks.chat_video_prompt_compose]\nmodel = \"primary\"\n\
                          fallback = [\"backup\"]\nmax_tokens = 4000\n";

    fn state_for(pool: &PgPool, mock: &MockServer) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(ModelConfig::from_toml_str(CONFIG).unwrap());
        state.openrouter = Arc::new(OpenRouterClient::with_base_url(
            "k".into(),
            format!("{}/api/v1/chat/completions", mock.uri()),
        ));
        state
    }

    fn answers(id: &str, content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "id": id,
            "model": "served/model",
            "choices": [{"message": {"content": content}}],
            "usage": {"total_tokens": 10}
        }))
    }

    async fn mount(mock: &MockServer, model: &str, response: ResponseTemplate) {
        Mock::given(path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": model})))
            .respond_with(response)
            .mount(mock)
            .await;
    }

    /// Starts and runs one job for `p`, and returns its row.
    async fn run_job(
        pool: &PgPool,
        mock: &MockServer,
        p: &Picture,
        image_url: Option<&str>,
    ) -> (
        String,
        Option<String>,
        Option<String>,
        i16,
        Option<String>,
        serde_json::Value,
    ) {
        let state = state_for(pool, mock);
        let c = state.model_config.resolve_video_prompt_compose().unwrap();
        let inputs = gather(pool, p.session_id, &p.message, &p.marker, None).await;
        let attached = image_url.is_some();
        let job = VideoEventRepo { pool }
            .insert_pending_if_live(p.session_id, p.message.id, &inputs.to_json(attached))
            .await
            .unwrap()
            .unwrap();
        run(
            state,
            c,
            p.session_id,
            job,
            inputs.payload(attached),
            image_url.map(str::to_string),
        )
        .await;
        sqlx::query_as(
            "SELECT status, prompt, last_failure, attempts, generation_id, \
                    jsonb_build_object('llm', llm_attempts, 'gateway', gateway_errors, \
                                       'finished', finished_at IS NOT NULL) \
             FROM engine.chat_video_events WHERE id = $1",
        )
        .bind(job)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn bodies(mock: &MockServer) -> Vec<serde_json::Value> {
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_job_with_an_image_sends_the_block_array_and_stores_the_prompt(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(
            &mock,
            "primary",
            answers("gen-video", r#"{"prompt":"she turns and laughs"}"#),
        )
        .await;
        let p = seed_picture(&pool, "看我", Some(json!({"current_state": "在坐火车"}))).await;
        let (status, prompt, failure, attempts, generation, extra) =
            run_job(&pool, &mock, &p, Some("https://img.test/a.png")).await;
        assert_eq!(status, "ok");
        assert_eq!(prompt.as_deref(), Some("she turns and laughs"));
        assert_eq!((failure, attempts), (None, 1));
        assert_eq!(generation.as_deref(), Some("gen-video"));
        assert_eq!(extra["finished"], true);

        let sent = bodies(&mock).await;
        assert_eq!(sent.len(), 1);
        let messages = &sent[0]["messages"];
        assert_eq!(
            messages[0]["content"],
            eros_engine_llm::model_config::DEFAULT_VIDEO_PROMPT
        );
        let blocks = messages[1]["content"].as_array().expect("a block array");
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(
            blocks[0]["text"],
            "[此刻状态]\n在坐火车\n\n[她随图说的话]\n看我\n\n[配文]\n车窗边的她"
        );
        assert_eq!(blocks[1]["image_url"]["url"], "https://img.test/a.png");
        assert_eq!(sent[0]["max_tokens"], 4000);
        // The call is recorded under the task.
        let task: String =
            sqlx::query_scalar("SELECT task FROM engine.llm_generations WHERE generation_id = $1")
                .bind("gen-video")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(task, "chat_video_prompt_compose");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_job_without_an_image_sends_plain_text(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(
            &mock,
            "primary",
            answers("gen-video", r#"{"prompt":"she waves"}"#),
        )
        .await;
        let p = seed_picture(&pool, "", None).await;
        let (status, prompt, ..) = run_job(&pool, &mock, &p, None).await;
        assert_eq!(
            (status.as_str(), prompt.as_deref()),
            ("ok", Some("she waves"))
        );
        let sent = bodies(&mock).await;
        assert_eq!(
            sent[0]["messages"][1]["content"],
            "[配文]\n车窗边的她\n\n[画面]\nshe leans on the window"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_answer_that_is_not_json_is_the_prompt(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(
            &mock,
            "primary",
            answers("gen-video", " she turns toward the camera \n"),
        )
        .await;
        let p = seed_picture(&pool, "", None).await;
        let (status, prompt, ..) = run_job(&pool, &mock, &p, None).await;
        assert_eq!(
            (status.as_str(), prompt.as_deref()),
            ("ok", Some("she turns toward the camera"))
        );
    }

    /// An answer with nothing in it is a failure of that model, not of the
    /// job: the fallback is asked.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_answer_moves_to_the_fallback(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", answers("gen-empty", r#"{"prompt":"  "}"#)).await;
        mount(
            &mock,
            "backup",
            answers("gen-backup", r#"{"prompt":"she waves"}"#),
        )
        .await;
        let p = seed_picture(&pool, "", None).await;
        let (status, prompt, failure, attempts, generation, _) =
            run_job(&pool, &mock, &p, Some("https://img.test/a.png")).await;
        assert_eq!(
            (status.as_str(), prompt.as_deref()),
            ("ok", Some("she waves"))
        );
        assert_eq!((failure, attempts), (None, 2));
        assert_eq!(generation.as_deref(), Some("gen-backup"));
        assert_eq!(bodies(&mock).await.len(), 2);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_exhausted_chain_is_stored_with_its_failures(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(
            &mock,
            "primary",
            ResponseTemplate::new(503).set_body_string("down"),
        )
        .await;
        mount(&mock, "backup", answers("gen-blank", "")).await;
        let p = seed_picture(&pool, "", None).await;
        let (status, prompt, failure, attempts, generation, extra) =
            run_job(&pool, &mock, &p, None).await;
        assert_eq!((status.as_str(), prompt), ("exhausted", None));
        assert_eq!(failure.as_deref(), Some("empty"));
        assert_eq!(attempts, 2);
        assert_eq!(generation.as_deref(), Some("gen-blank"));
        assert_eq!(extra["finished"], true);
        let llm = extra["llm"].as_array().expect("the failed call is kept");
        assert_eq!(llm.len(), 1, "{extra}");
        assert_eq!(llm[0]["task"], "chat_video_prompt_compose", "{extra}");

        // Every model failing in transport is tagged as the image audit rows
        // tag it.
        let down = MockServer::start().await;
        mount(
            &down,
            "primary",
            ResponseTemplate::new(503).set_body_string("down"),
        )
        .await;
        mount(
            &down,
            "backup",
            ResponseTemplate::new(503).set_body_string("down"),
        )
        .await;
        let (status, _, failure, attempts, generation, _) =
            run_job(&pool, &down, &p, Some("https://img.test/a.png")).await;
        assert_eq!(status, "exhausted");
        assert_eq!(failure.as_deref(), Some("upstream_error"));
        assert_eq!((attempts, generation), (2, None));
    }
}
