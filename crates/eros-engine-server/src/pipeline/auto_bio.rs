// SPDX-License-Identifier: AGPL-3.0-only
//! The writer of a user's bio: one short paragraph, written whole from their
//! shared memories and views (spec 2026-12-27-auto-bio-design.md). The model
//! never sees the bio it replaces, so a row the user deleted cannot come back
//! out of it.

use std::time::Duration;

use sha2::{Digest, Sha256};
use uuid::Uuid;

use eros_engine_core::memory_domain::{recall_filter, Domain};
use eros_engine_core::views::{one_line, Level};
use eros_engine_llm::failure::AttemptFailure;
use eros_engine_llm::model_config::{BioSettings, AUTO_BIO_TASK};
use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::memory::MemoryRepo;
use eros_engine_store::user_bio::UserBioRepo;
use eros_engine_store::user_view::{ClaimToken, UserViewRepo};

use crate::pipeline::{parse_llm_json, record_generation, GenerationRecord};
use crate::state::AppState;

/// The `user` a bio's call is audited under.
const AUTO_BIO_AUDIT_USER: &str = "11111111-1111-1111-1111-111111111116";
/// How long a user is left alone after a look at them, whatever came of it.
const LOOK_EVERY: Duration = Duration::from_secs(86_400);
/// The most material one bio is written from.
const MAX_MEMORIES: i64 = 60;
const MAX_VIEWS: usize = 40;
/// The longest bio stored. The prompt asks for far less; this keeps out a
/// reply that did not summarise.
const MAX_BIO_CHARS: usize = 1500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// A new bio was stored.
    Written,
    /// Nothing changed since the last one, or there is too little to write.
    Quiet,
    Failed,
}

/// The looks of one sweep, by outcome.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SweepTally {
    pub(crate) written: u32,
    pub(crate) quiet: u32,
    pub(crate) failed: u32,
}

/// What a bio is written from: shared memories, newest first, and views, the
/// `high` ones first and newest first in each level.
#[derive(Debug, Default, PartialEq, Eq)]
struct Material {
    memories: Vec<String>,
    views: Vec<String>,
}

impl Material {
    fn len(&self) -> usize {
        self.memories.len() + self.views.len()
    }

    /// The user message. A part with nothing in it is left out.
    fn render(&self) -> String {
        let mut parts = Vec::new();
        for (title, lines) in [
            ("【相处中记下的事】", &self.memories),
            ("【他怎样看待人和事】", &self.views),
        ] {
            if !lines.is_empty() {
                let lines: Vec<String> = lines
                    .iter()
                    .map(|line| format!("- {}", one_line(line)))
                    .collect();
                parts.push(format!("{title}\n{}", lines.join("\n")));
            }
        }
        parts.join("\n\n")
    }
}

async fn material(
    state: &AppState,
    settings: &BioSettings,
    user_id: Uuid,
) -> Result<Material, sqlx::Error> {
    let domains = state
        .model_config
        .recall_domains()
        .unwrap_or_else(|| vec![Domain::Romance, Domain::Everyday, Domain::Other]);
    let memories = MemoryRepo { pool: &state.pool }
        .recent_shared(user_id, &recall_filter(&domains), MAX_MEMORIES)
        .await?;

    let Some(reader) = state.model_config.view_settings() else {
        return Ok(Material {
            memories,
            views: Vec::new(),
        });
    };
    let (mut high, mut mid) = (Vec::new(), Vec::new());
    for view in (UserViewRepo { pool: &state.pool })
        .read(user_id, Some(&reader.rule))
        .await?
    {
        if !settings
            .view_categories
            .iter()
            .any(|c| c.as_str() == view.category)
        {
            continue;
        }
        match view.confidence.map(|c| c.level) {
            Some(Level::High) => high.push(view.statement),
            Some(Level::Mid) => mid.push(view.statement),
            _ => {}
        }
    }
    high.append(&mut mid);
    high.truncate(MAX_VIEWS);
    Ok(Material {
        memories,
        views: high,
    })
}

/// The digest of what a bio is written from. A changed prompt changes it, so a
/// deployment that rewrites the prompt gets every bio written again.
fn digest(prompt: &str, input: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(prompt.as_bytes());
    hash.update([0]);
    hash.update(input.as_bytes());
    format!("{:x}", hash.finalize())
}

/// The bio in a reply, on one line. `None` for a reply that holds none, or one
/// too long to be a summary.
fn read_reply(reply: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Reply {
        bio: String,
    }
    // Postgres text takes no NUL.
    let bio = one_line(&parse_llm_json::<Reply>(reply)?.bio.replace('\0', ""));
    (!bio.is_empty() && bio.chars().count() <= MAX_BIO_CHARS).then_some(bio)
}

/// One look at a user under a claim the caller holds.
async fn look(
    state: &AppState,
    settings: &BioSettings,
    user_id: Uuid,
    token: ClaimToken,
) -> Result<Look, sqlx::Error> {
    let repo = UserBioRepo { pool: &state.pool };
    let material = material(state, settings, user_id).await?;
    if material.len() < settings.min_sources as usize {
        repo.drop_bio(user_id, token).await?;
        return Ok(Look::Quiet);
    }
    let input = material.render();
    let sources = digest(&settings.prompt, &input);
    if repo.sources(user_id).await?.as_deref() == Some(sources.as_str()) {
        return Ok(Look::Quiet);
    }

    let resolved = state.model_config.resolve(AUTO_BIO_TASK, None);
    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: settings.prompt.clone(),
            },
            ChatMessage {
                role: "user".into(),
                content: input,
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: Some(AUTO_BIO_AUDIT_USER.into()),
        task: Some(AUTO_BIO_TASK.into()),
        ..Default::default()
    };
    let limit = state.model_config.deadline(AUTO_BIO_TASK);
    let resp = match tokio::time::timeout(limit, state.openrouter.execute(req)).await {
        Ok(Ok(resp)) => resp,
        Ok(Err(e)) => {
            // The error's class only: its text can carry what the provider
            // echoed of the request.
            match AttemptFailure::from_llm_error(AUTO_BIO_TASK, "", &e) {
                AttemptFailure::Upstream(a) => {
                    tracing::warn!(%user_id, status = a.http_status, "auto-bio: call failed upstream")
                }
                AttemptFailure::Gateway(g) => {
                    tracing::warn!(%user_id, kind = ?g.kind, "auto-bio: call failed in the gateway")
                }
            }
            return Ok(Look::Failed);
        }
        Err(_elapsed) => {
            tracing::warn!(%user_id, "auto-bio: call timed out after {limit:?}");
            return Ok(Look::Failed);
        }
    };
    record_generation(
        &state.pool,
        GenerationRecord {
            task: AUTO_BIO_TASK,
            session_id: None,
            generation_id: resp.generation_id.as_deref(),
            model: resp.model.as_deref(),
            served_model: resp.model.as_deref(),
            usage: resp.usage.as_ref(),
            first_token_ms: None,
            duration_ms: Some(resp.duration_ms),
        },
    )
    .await;

    let cut = resp.finish_reason.as_deref() == Some("length");
    let Some(bio) = read_reply(&resp.reply).filter(|_| !cut) else {
        tracing::warn!(
            %user_id,
            reply_chars = resp.reply.chars().count(),
            finish_reason = ?resp.finish_reason,
            "auto-bio: reply holds no bio"
        );
        return Ok(Look::Failed);
    };
    if !repo.write(user_id, token, &bio, &sources).await? {
        tracing::info!(%user_id, "auto-bio: a row was deleted meanwhile, the text is dropped");
        return Ok(Look::Quiet);
    }
    tracing::info!(
        %user_id,
        memories = material.memories.len(),
        views = material.views.len(),
        bio_chars = bio.chars().count(),
        "auto-bio: written"
    );
    Ok(Look::Written)
}

/// One tick of the sweeper: look at the users that are due, one after another.
/// Each is claimed right before its look, so a restart costs one user a day at
/// most.
pub(crate) async fn sweep_once(state: &AppState) -> SweepTally {
    let mut tally = SweepTally::default();
    let Some(settings) = state.model_config.bio_settings() else {
        return tally;
    };
    let repo = UserBioRepo { pool: &state.pool };
    let due = match repo
        .due(
            LOOK_EVERY,
            i64::from(settings.min_sources),
            settings.only_users.as_deref(),
            state.config.auto_bio.batch,
        )
        .await
    {
        Ok(due) => due,
        Err(e) => {
            tracing::warn!("auto-bio: reading who is due failed: {e}");
            return tally;
        }
    };
    for user_id in due {
        let token = match repo.claim(user_id, LOOK_EVERY).await {
            Ok(Some(token)) => token,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(%user_id, "auto-bio: claim failed: {e}");
                continue;
            }
        };
        match look(state, &settings, user_id, token).await {
            Ok(Look::Written) => tally.written += 1,
            Ok(Look::Quiet) => tally.quiet += 1,
            Ok(Look::Failed) => tally.failed += 1,
            Err(e) => {
                tracing::warn!(%user_id, "auto-bio: a look failed: {e}");
                tally.failed += 1;
            }
        }
    }
    tally
}

/// Run [`sweep_once`] every `AUTO_BIO_TICK_SECS`. Returns at once when the tick
/// is zero or `[tasks.auto_bio]` is absent.
pub async fn sweeper(state: AppState) {
    let cfg = state.config.auto_bio.clone();
    if cfg.tick.is_zero() || state.model_config.bio_settings().is_none() {
        tracing::info!(
            "auto-bio sweeper disabled (AUTO_BIO_DISABLED=1, tick=0 or no [tasks.auto_bio])"
        );
        return;
    }
    tracing::info!(tick = ?cfg.tick, batch = cfg.batch, "auto-bio sweeper starting");

    let mut tick = tokio::time::interval(cfg.tick);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let SweepTally {
            written,
            quiet,
            failed,
        } = sweep_once(&state).await;
        if written + failed > 0 {
            tracing::info!(written, quiet, failed, "auto-bio: users looked at");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pipeline::dreaming::scan::tests::{
        answer, completion, request_bodies, wait_for_call,
    };
    use crate::pipeline::view_extraction::tests::views_toml;
    use crate::routes::companion::testutil::seed_persona_instance;
    use crate::view_context::tests::seed_view;
    use chrono::{DateTime, Utc};
    use eros_engine_llm::model_config::ModelConfig;
    use serde_json::json;
    use sqlx::PgPool;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer};

    const MODEL: &str = "bio/m";

    /// A state with the views reader and `[tasks.auto_bio]`, needing three
    /// pieces, whose chat calls go to `llm`. `extra` lands in the bio section.
    fn state_with(pool: PgPool, llm: &MockServer, extra: &str) -> AppState {
        let mut state = crate::routes::companion::test_state(pool);
        let toml = format!(
            "{}\n[tasks.auto_bio]\nmodel = \"{MODEL}\"\nfilter_prompt = \"写小传\"\n\
             min_sources = 3\n{extra}\n",
            views_toml("")
        );
        state.model_config = std::sync::Arc::new(ModelConfig::from_toml_str(&toml).unwrap());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", llm.uri()),
            ),
        );
        state
    }

    fn at(minute: i64) -> DateTime<Utc> {
        "2026-12-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap() + chrono::Duration::minutes(minute)
    }

    async fn memory(pool: &PgPool, user: Uuid, domain: &str, content: &str, minute: i64) -> Uuid {
        let instance = seed_persona_instance(pool, user).await;
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user)
        .bind(instance)
        .fetch_one(pool)
        .await
        .unwrap();
        let private = ["circumstance", "health"].contains(&domain);
        sqlx::query_scalar(
            "INSERT INTO engine.companion_memories \
             (session_id, user_id, instance_id, content, embedding, category, metadata, created_at) \
             VALUES ($1, $2, $3, $4, array_fill(0.1::real, ARRAY[512])::vector, 'fact', $5, $6) \
             RETURNING id",
        )
        .bind(session)
        .bind(user)
        .bind(private.then_some(instance))
        .bind(content)
        .bind(json!({ "domain": domain }))
        .bind(at(minute))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Three everyday memories, the last one's id returned with the user.
    async fn seed_user(pool: &PgPool) -> (Uuid, Uuid) {
        let user = Uuid::new_v4();
        memory(pool, user, "everyday", "周末爱爬山", 0).await;
        memory(pool, user, "hobby", "在学做面包", 1).await;
        let last = memory(pool, user, "everyday", "怕吵", 2).await;
        (user, last)
    }

    async fn bio(pool: &PgPool, user: Uuid) -> Option<String> {
        UserBioRepo { pool }.bio(user).await.unwrap()
    }

    /// Let the day since the last look go by.
    async fn next_day(pool: &PgPool) {
        sqlx::query(
            "UPDATE engine.user_metadata SET bio_tried_at = bio_tried_at - interval '25 hours'",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    fn tally(written: u32, quiet: u32, failed: u32) -> SweepTally {
        SweepTally {
            written,
            quiet,
            failed,
        }
    }

    #[test]
    fn a_reply_is_read_only_when_it_holds_a_short_bio() {
        assert_eq!(
            read_reply("```json\n{\"bio\":\" 这位用户\\n爱安静。\"}\n```").as_deref(),
            Some("这位用户 爱安静。")
        );
        let long = json!({ "bio": "长".repeat(MAX_BIO_CHARS + 1) }).to_string();
        for reply in [
            "抱歉，我不能写。",
            r#"{"bio":" "}"#,
            r#"{"bio":null}"#,
            &long,
        ] {
            assert_eq!(read_reply(reply), None, "{reply}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_material_is_what_the_bio_may_say(pool: PgPool) {
        let llm = MockServer::start().await;
        let user = Uuid::new_v4();
        for (i, (domain, content)) in [
            ("everyday", "日常旧"),
            ("romance", "感情"),
            ("limit", "界限"),
            ("sexuality", "性"),
            ("circumstance", "处境"),
            ("health", "健康"),
            ("everyday", "日常新"),
        ]
        .into_iter()
        .enumerate()
        {
            memory(&pool, user, domain, content, i as i64).await;
        }
        // A row of one relationship and a raw chat line, each in a domain that
        // would pass.
        for (set, content) in [
            ("instance_id = s.instance_id", "只对她说过"),
            ("category = NULL", "原话"),
        ] {
            let id = memory(&pool, user, "everyday", content, 8).await;
            sqlx::query(&format!(
                "UPDATE engine.companion_memories m SET {set} FROM engine.chat_sessions s \
                  WHERE s.id = m.session_id AND m.id = $1"
            ))
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }
        for (category, statement, level, minute) in [
            ("love", "中档", Level::Mid, 9),
            ("values", "高档", Level::High, 1),
            ("taste", "低档", Level::Low, 9),
            ("kink", "性癖", Level::High, 9),
        ] {
            seed_view(&pool, user, category, statement, level, at(minute)).await;
        }
        let read = |state: AppState| async move {
            let settings = state.model_config.bio_settings().unwrap();
            material(&state, &settings, user).await.unwrap()
        };

        let found = read(state_with(pool.clone(), &llm, "")).await;
        assert_eq!(found.memories, ["日常新", "感情", "日常旧"]);
        assert_eq!(found.views, ["高档", "中档"]);
        assert_eq!(
            found.render(),
            "【相处中记下的事】\n- 日常新\n- 感情\n- 日常旧\n\n【他怎样看待人和事】\n- 高档\n- 中档"
        );

        let named = "view_categories = [\"kink\"]\n\
                     [tasks.embedding]\nmodel = \"e\"\nrecall_domains = [\"everyday\"]";
        let found = read(state_with(pool.clone(), &llm, named)).await;
        assert_eq!(found.memories, ["日常新", "日常旧"]);
        assert_eq!(found.views, ["性癖"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bio_is_written_once_and_again_when_the_material_changes(pool: PgPool) {
        let llm = MockServer::start().await;
        answer(&llm, MODEL, "g1", r#"{"bio":"这位用户爱安静。"}"#).await;
        let state = state_with(pool.clone(), &llm, "");
        let (user, _) = seed_user(&pool).await;
        let few = Uuid::new_v4();
        memory(&pool, few, "everyday", "只有一条", 0).await;

        assert_eq!(sweep_once(&state).await, tally(1, 0, 0));
        assert_eq!(bio(&pool, user).await.as_deref(), Some("这位用户爱安静。"));
        assert_eq!(bio(&pool, few).await, None);
        let body = &request_bodies(&llm).await[0];
        assert!(body.contains("怕吵") && body.contains("写小传"), "{body}");
        let audited: (String, Option<Uuid>) = sqlx::query_as(
            "SELECT task, session_id FROM engine.llm_generations WHERE generation_id = 'g1'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audited, ("auto_bio".into(), None));

        // The same day nobody is looked at; the next day the same material
        // makes no call.
        memory(&pool, few, "everyday", "又一条", 1).await;
        assert_eq!(sweep_once(&state).await, tally(0, 0, 0));
        next_day(&pool).await;
        assert_eq!(sweep_once(&state).await, tally(0, 1, 0));
        assert_eq!(request_bodies(&llm).await.len(), 1);

        memory(&pool, user, "everyday", "养了一只猫", 9).await;
        next_day(&pool).await;
        assert_eq!(sweep_once(&state).await, tally(1, 0, 0));
        let bodies = request_bodies(&llm).await;
        assert!(bodies[1].contains("养了一只猫"));
        assert!(
            !bodies[1].contains("这位用户爱安静"),
            "the old text is not shown"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_delete_clears_the_bio_and_the_next_sweep_writes_a_new_one(pool: PgPool) {
        let llm = MockServer::start().await;
        answer(&llm, MODEL, "g1", r#"{"bio":"旧文。"}"#).await;
        let state = state_with(pool.clone(), &llm, "");
        let (user, last) = seed_user(&pool).await;
        memory(&pool, user, "everyday", "常熬夜", 3).await;
        let private = memory(&pool, user, "health", "过敏", 4).await;
        assert_eq!(sweep_once(&state).await, tally(1, 0, 0));

        let memories = MemoryRepo { pool: &pool };
        assert!(memories
            .delete_extracted_owned(user, private)
            .await
            .unwrap());
        assert!(bio(&pool, user).await.is_some(), "no bio rests on it");
        assert!(memories.delete_extracted_owned(user, last).await.unwrap());
        assert_eq!(bio(&pool, user).await, None);

        assert_eq!(sweep_once(&state).await, tally(1, 0, 0));
        let bodies = request_bodies(&llm).await;
        assert!(bodies[0].contains("怕吵") && !bodies[1].contains("怕吵"));
        assert!(bio(&pool, user).await.is_some());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_text_written_while_its_row_was_deleted_is_not_stored(pool: PgPool) {
        let llm = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                completion(MODEL, "g1", r#"{"bio":"还写着怕吵。"}"#)
                    .set_delay(Duration::from_millis(500)),
            )
            .mount(&llm)
            .await;
        let state = state_with(pool.clone(), &llm, "");
        let (user, last) = seed_user(&pool).await;

        let job = tokio::spawn(async move { sweep_once(&state).await });
        wait_for_call(&llm, &job).await;
        assert!(MemoryRepo { pool: &pool }
            .delete_extracted_owned(user, last)
            .await
            .unwrap());
        assert_eq!(job.await.unwrap(), tally(0, 1, 0));
        assert_eq!(bio(&pool, user).await, None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn material_that_shrank_drops_the_bio_and_a_failure_keeps_it(pool: PgPool) {
        let llm = MockServer::start().await;
        answer(&llm, MODEL, "g1", r#"{"bio":"旧文。"}"#).await;
        let state = state_with(pool.clone(), &llm, "");
        let (user, last) = seed_user(&pool).await;
        assert_eq!(sweep_once(&state).await, tally(1, 0, 0));

        llm.reset().await;
        answer(&llm, MODEL, "g2", "抱歉，我不能写。").await;
        memory(&pool, user, "everyday", "养了一只猫", 9).await;
        next_day(&pool).await;
        assert_eq!(sweep_once(&state).await, tally(0, 0, 1));
        assert_eq!(bio(&pool, user).await.as_deref(), Some("旧文。"));

        // Rows can go without the user deleting them one by one.
        sqlx::query("DELETE FROM engine.companion_memories WHERE user_id = $1 AND id <> $2")
            .bind(user)
            .bind(last)
            .execute(&pool)
            .await
            .unwrap();
        next_day(&pool).await;
        assert_eq!(sweep_once(&state).await, tally(0, 1, 0));
        assert_eq!(bio(&pool, user).await, None);
        assert_eq!(request_bodies(&llm).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn nobody_outside_only_users_and_no_erased_user_gets_a_bio(pool: PgPool) {
        let llm = MockServer::start().await;
        answer(&llm, MODEL, "g1", r#"{"bio":"有。"}"#).await;
        let (named, _) = seed_user(&pool).await;
        let (other, _) = seed_user(&pool).await;
        let (erased, _) = seed_user(&pool).await;
        sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, now())")
            .bind(erased)
            .execute(&pool)
            .await
            .unwrap();
        let state = state_with(
            pool.clone(),
            &llm,
            &format!("only_users = [\"{named}\", \"{erased}\"]"),
        );
        assert_eq!(sweep_once(&state).await, tally(1, 0, 0));
        assert!(bio(&pool, named).await.is_some());
        assert_eq!(bio(&pool, other).await, None);
        assert_eq!(bio(&pool, erased).await, None);
        let repo = UserBioRepo { pool: &pool };
        assert_eq!(repo.claim(erased, LOOK_EVERY).await.unwrap(), None);
    }
}
