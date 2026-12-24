// SPDX-License-Identifier: AGPL-3.0-only
//! One run of the views reader: take the oldest lines the user typed since the
//! reader's cursor, show them to the model beside the user's views, check the
//! operations it returns, store what passes as views and evidence, move the
//! cursor and leave one `engine.view_extraction_events` row.
//!
//! The model gives no level: it says how strongly a line shows a view, and a
//! view's level is read from its evidence. This module shows stored views to
//! the reader only; nothing reads them from here.

// The triggers that call a run live outside this module.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use eros_engine_core::views::{check, Cited, Limits, Line, StoredView};
use eros_engine_llm::model_config::VIEW_EXTRACTION_TASK;
use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::user_view::{
    ClaimToken, EvidenceRow, LineRow, UserViewRepo, ViewEventInsert, ViewRow,
};

use crate::pipeline::{parse_llm_json, record_generation, GenerationRecord};
use crate::state::AppState;

/// The `user` a reader's call is audited under.
pub(crate) const VIEW_EXTRACTION_AUDIT_USER: &str = "11111111-1111-1111-1111-111111111115";
/// The age at which a reader's claim on a user can be taken over.
pub(crate) const CLAIM_STALE: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunOutcome {
    Ok,
    Empty,
    Failed,
    Skipped,
}

/// The user message of one run: the views under the numbers [`check`] reads
/// them by, then the typed lines and the habit lines under one numbering.
pub(crate) fn render_input(
    views: &[ViewRow],
    lines: &[LineRow],
    habits: &[String],
    context_chars: usize,
) -> String {
    let mut out = String::from("【已有观念】");
    for (i, view) in views.iter().enumerate() {
        out += &format!("\n{} [{}] {}", i + 1, view.category, view.statement);
    }
    if views.is_empty() {
        out += "\n（还没有）";
    }

    out += "\n\n【用户新打的字】";
    let mut personas: Vec<Uuid> = Vec::new();
    let mut shown: HashSet<Uuid> = HashSet::new();
    for (i, line) in lines.iter().enumerate() {
        if let (Some(id), Some(prev)) = (line.prev_id, line.prev.as_deref()) {
            if shown.insert(id) {
                if let Some(prev) = context(prev, context_chars) {
                    out += &format!("\n〔AI：{prev}〕");
                }
            }
        }
        let persona = personas
            .iter()
            .position(|&p| p == line.persona)
            .unwrap_or_else(|| {
                personas.push(line.persona);
                personas.len() - 1
            });
        let mark = if line.refused {
            "（AI 刚拒绝了用户）"
        } else {
            ""
        };
        out += &format!(
            "\n[{}] {} 角色{}{mark} 用户：{}",
            i + 1,
            line.sent_at.date_naive(),
            letter(persona),
            line.content.trim()
        );
    }

    if !habits.is_empty() {
        out += "\n\n【按钮习惯】";
        for (i, habit) in habits.iter().enumerate() {
            out += &format!("\n[{}] {habit}", lines.len() + i + 1);
        }
    }
    out
}

/// The persona's previous line as it is shown: on one line, cut to
/// `max_chars`. `None` when nothing is left to show.
fn context(prev: &str, max_chars: usize) -> Option<String> {
    let flat = prev.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() || max_chars == 0 {
        return None;
    }
    Some(match flat.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}…", &flat[..cut]),
        None => flat,
    })
}

/// `A` to `Z`, then `A1`, `B1` and on.
fn letter(index: usize) -> String {
    let letter = char::from(b'A' + (index % 26) as u8);
    match index / 26 {
        0 => letter.to_string(),
        round => format!("{letter}{round}"),
    }
}

/// The views in their input order, each with its evidence.
fn stored_views(views: &[ViewRow], evidence: &[EvidenceRow]) -> Vec<StoredView> {
    let mut cited: HashMap<Uuid, Vec<Cited>> = HashMap::new();
    for row in evidence {
        cited.entry(row.view_id).or_default().push(row.cited());
    }
    views
        .iter()
        .map(|view| StoredView {
            id: view.id,
            evidence: cited.remove(&view.id).unwrap_or_default(),
        })
        .collect()
}

/// One run under a claim the caller holds; every path releases it. With fewer
/// than `min_lines` unread lines, or none, no call is made and no event is
/// written. A run that reached the call leaves one event row under `kind`.
pub(crate) async fn run_batch(
    state: &AppState,
    user_id: Uuid,
    token: ClaimToken,
    kind: &'static str,
    min_lines: usize,
) -> RunOutcome {
    let pool = &state.pool;
    let repo = UserViewRepo { pool };
    let Some(settings) = state.model_config.view_settings() else {
        release(&repo, user_id, token).await;
        return RunOutcome::Skipped;
    };
    let lines = match repo
        .unread_lines(user_id, i64::from(settings.batch_lines))
        .await
    {
        Ok(lines) => lines,
        Err(e) => {
            tracing::warn!(%user_id, "view extraction: line read failed: {e}");
            release(&repo, user_id, token).await;
            return RunOutcome::Failed;
        }
    };
    let (Some(first), Some(last)) = (
        lines.first(),
        lines.last().filter(|_| lines.len() >= min_lines),
    ) else {
        release(&repo, user_id, token).await;
        return RunOutcome::Skipped;
    };
    let read = async {
        let views = repo.views(user_id).await?;
        let evidence = repo.evidence(user_id).await?;
        Ok::<_, sqlx::Error>((views, evidence))
    };
    let (views, evidence) = match read.await {
        Ok(read) => read,
        Err(e) => {
            tracing::warn!(%user_id, "view extraction: view read failed: {e}");
            release(&repo, user_id, token).await;
            return RunOutcome::Failed;
        }
    };
    let Some(resolved) = state.model_config.resolve_view_extraction() else {
        release(&repo, user_id, token).await;
        return RunOutcome::Skipped;
    };

    let input = render_input(&views, &lines, &[], settings.context_chars as usize);
    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.prompt,
            },
            ChatMessage {
                role: "user".into(),
                content: input,
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: Some(VIEW_EXTRACTION_AUDIT_USER.into()),
        task: Some(VIEW_EXTRACTION_TASK.into()),
        ..Default::default()
    };
    let mut event = ViewEventInsert {
        run_id: Uuid::new_v4(),
        kind,
        status: "failed",
        first_message_id: Some(first.id),
        last_message_id: Some(last.id),
        lines: lines.len() as i32,
        applied: serde_json::json!({}),
        rejected: serde_json::json!({}),
        evicted: 0,
        generation_id: None,
    };
    let limit = state.model_config.deadline(VIEW_EXTRACTION_TASK);
    let resp = match tokio::time::timeout(limit, state.openrouter.execute(req)).await {
        Ok(Ok(resp)) => resp,
        Ok(Err(e)) => {
            tracing::warn!(%user_id, "view extraction: LLM call failed: {e}");
            return fail(&repo, user_id, token, last.sent_at, event).await;
        }
        Err(_elapsed) => {
            tracing::warn!(%user_id, "view extraction: LLM call timed out after {limit:?}");
            return fail(&repo, user_id, token, last.sent_at, event).await;
        }
    };
    event.generation_id = record_generation(
        pool,
        GenerationRecord {
            task: VIEW_EXTRACTION_TASK,
            session_id: Some(last.session_id),
            generation_id: resp.generation_id.as_deref(),
            model: resp.model.as_deref(),
            served_model: resp.model.as_deref(),
            usage: resp.usage.as_ref(),
            first_token_ms: None,
            duration_ms: Some(resp.duration_ms),
        },
    )
    .await;

    let Some(reply) = parse_llm_json::<serde_json::Value>(&resp.reply).filter(|v| v.is_object())
    else {
        tracing::warn!(
            %user_id,
            reply_chars = resp.reply.chars().count(),
            finish_reason = ?resp.finish_reason,
            "view extraction: reply holds no JSON object"
        );
        event.status = "parse_error";
        return fail(&repo, user_id, token, last.sent_at, event).await;
    };

    let typed: Vec<Line> = lines
        .iter()
        .map(|line| Line {
            message: line.id,
            persona: line.persona,
            at: line.sent_at,
        })
        .collect();
    let limits = Limits {
        max_views: settings.max_views as usize,
        statement_max_chars: settings.statement_max_chars as usize,
    };
    let checked = check(
        &stored_views(&views, &evidence),
        &typed,
        &[],
        &reply,
        &settings.rule,
        &limits,
    );
    match repo
        .apply(user_id, token, &checked.writes, last.sent_at)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            tracing::warn!(%user_id, "view extraction: claim gone before the writes");
            record_event(&repo, event).await;
            return RunOutcome::Failed;
        }
        Err(e) => {
            tracing::warn!(%user_id, "view extraction: writing failed: {e}");
            return fail(&repo, user_id, token, last.sent_at, event).await;
        }
    }
    let (status, outcome) = if checked.applied.is_empty() {
        ("empty", RunOutcome::Empty)
    } else {
        ("ok", RunOutcome::Ok)
    };
    event.status = status;
    event.applied = serde_json::json!(checked.applied);
    event.rejected = serde_json::json!(checked.rejected);
    event.evicted = checked.evicted as i32;
    record_event(&repo, event).await;
    outcome
}

/// Count a failed run against the batch ending at `read_through` and record it.
async fn fail(
    repo: &UserViewRepo<'_>,
    user_id: Uuid,
    token: ClaimToken,
    read_through: DateTime<Utc>,
    event: ViewEventInsert<'_>,
) -> RunOutcome {
    record_event(repo, event).await;
    if let Err(e) = repo.finish_failed(user_id, token, read_through).await {
        tracing::warn!(%user_id, "view extraction: settling a failed run failed: {e}");
    }
    RunOutcome::Failed
}

async fn release(repo: &UserViewRepo<'_>, user_id: Uuid, token: ClaimToken) {
    if let Err(e) = repo.release(user_id, token).await {
        tracing::warn!(%user_id, "view extraction: releasing the claim failed: {e}");
    }
}

async fn record_event(repo: &UserViewRepo<'_>, event: ViewEventInsert<'_>) {
    if let Err(e) = repo.record_event(event).await {
        tracing::warn!("view extraction: event write failed: {e}");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pipeline::dreaming::scan::tests::{answer, completion, wait_for_call};
    use crate::routes::companion::testutil::seed_persona_instance;
    use chrono::DateTime;
    use serde_json::json;
    use sqlx::PgPool;
    use wiremock::{Mock, MockServer};

    const MODEL: &str = "views/m";
    const PROMPT: &str = "views-system-prompt";

    /// A whole valid `[tasks.view_extraction]`, `extra` landing inside it.
    pub(crate) fn views_toml(extra: &str) -> String {
        format!(
            "[tasks.view_extraction]\nmodel = \"{MODEL}\"\nfilter_prompt = \"{PROMPT}\"\n\
             batch_lines = 3\nidle_secs = 3600\nidle_min_lines = 2\nmax_views = 3\n\
             statement_max_chars = 60\ncontext_chars = 60\nscenes_per_persona = 2\n\
             mid_from = 2\nhigh_from = 4\nhigh_strong_share = 0.5\nstated_floor = \"mid\"\n\
             prompt_chars = 600\n{extra}\n"
        )
    }

    /// A state reading `views_toml(extra)` whose chat calls go to `llm`.
    pub(crate) fn state_with(pool: PgPool, llm: &MockServer, extra: &str) -> AppState {
        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&views_toml(extra)).unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", llm.uri()),
            ),
        );
        state
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    /// The `sent_at` of the `i`th typed line [`seed_lines`] writes, from 0.
    fn line_at(i: usize) -> DateTime<Utc> {
        at("2026-12-01T00:00:00Z") + chrono::Duration::minutes(i as i64)
    }

    /// A user, a 1:1 session and `n` typed lines a minute apart, each after an
    /// assistant line. Returns the user, the session and the typed lines.
    pub(crate) async fn seed_lines(pool: &PgPool, n: usize) -> (Uuid, Uuid, Vec<Uuid>) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(pool, user).await;
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user)
        .bind(instance)
        .fetch_one(pool)
        .await
        .unwrap();
        let mut ids = Vec::new();
        for i in 0..n {
            for (role, content, sent_at) in [
                (
                    "assistant",
                    format!("回{i}"),
                    line_at(i) - chrono::Duration::seconds(1),
                ),
                ("user", format!("话{i}"), line_at(i)),
            ] {
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                     VALUES ($1, $2, $3, $4) RETURNING id",
                )
                .bind(session)
                .bind(role)
                .bind(content)
                .bind(sent_at)
                .fetch_one(pool)
                .await
                .unwrap();
                if role == "user" {
                    ids.push(id);
                }
            }
        }
        (user, session, ids)
    }

    fn view(category: &str, statement: &str) -> ViewRow {
        ViewRow {
            id: Uuid::new_v4(),
            category: category.into(),
            statement: statement.into(),
            created_at: at("2026-12-01T00:00:00Z"),
            updated_at: at("2026-12-01T00:00:00Z"),
        }
    }

    fn line(persona: Uuid, sent_at: &str, content: &str) -> LineRow {
        LineRow {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            persona,
            sent_at: at(sent_at),
            content: content.into(),
            prev_id: None,
            prev: None,
            refused: false,
        }
    }

    fn after(mut line: LineRow, prev_id: Uuid, prev: &str) -> LineRow {
        line.prev_id = Some(prev_id);
        line.prev = Some(prev.into());
        line
    }

    #[test]
    fn the_input_is_the_designs() {
        let (a, b, p1) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let views = [view("love", "用户甲"), view("kink", "用户乙")];
        let l1 = after(line(a, "2026-12-24T10:00:00Z", " 话一 "), p1, "你来啦");
        let mut l2 = after(line(a, "2026-12-24T10:01:00Z", "话二"), p1, "你来啦");
        l2.refused = true;
        let l3 = line(b, "2026-12-25T00:30:00Z", "话三");
        assert_eq!(
            render_input(&views, &[l1, l2, l3], &[], 60),
            "【已有观念】\n1 [love] 用户甲\n2 [kink] 用户乙\n\n【用户新打的字】\n〔AI：你来啦〕\n\
             [1] 2026-12-24 角色A 用户：话一\n\
             [2] 2026-12-24 角色A（AI 刚拒绝了用户） 用户：话二\n\
             [3] 2026-12-25 角色B 用户：话三"
        );
    }

    #[test]
    fn no_view_yet_reads_as_such() {
        let l = line(Uuid::new_v4(), "2026-12-24T10:00:00Z", "话一");
        assert_eq!(
            render_input(&[], &[l], &[], 60),
            "【已有观念】\n（还没有）\n\n【用户新打的字】\n[1] 2026-12-24 角色A 用户：话一"
        );
    }

    #[test]
    fn her_line_is_cut_to_context_chars() {
        let shown = |prev: &str, context_chars| {
            let l = line(Uuid::new_v4(), "2026-12-24T10:00:00Z", "话一");
            let text = render_input(&[], &[after(l, Uuid::new_v4(), prev)], &[], context_chars);
            text.lines()
                .find(|l| l.starts_with("〔AI："))
                .map(str::to_string)
        };
        assert_eq!(shown("  你\n好  呀  ", 60).unwrap(), "〔AI：你 好 呀〕");
        assert_eq!(
            shown(&"长".repeat(70), 60).unwrap(),
            format!("〔AI：{}…〕", "长".repeat(60))
        );
        assert_eq!(
            shown(&"长".repeat(60), 60).unwrap(),
            format!("〔AI：{}〕", "长".repeat(60))
        );
        assert_eq!(shown("你来啦", 0), None);
        assert_eq!(shown(" \n ", 60), None);
    }

    #[test]
    fn the_date_is_the_utc_date() {
        for (sent_at, date) in [
            ("2026-12-24T23:59:59Z", "2026-12-24"),
            ("2026-12-25T00:00:00Z", "2026-12-25"),
        ] {
            let l = line(Uuid::new_v4(), sent_at, "话一");
            let text = render_input(&[], &[l], &[], 60);
            assert!(text.contains(&format!("[1] {date} 角色A")), "{text}");
        }
    }

    #[test]
    fn the_twenty_seventh_persona_is_a1() {
        let lines: Vec<LineRow> = (0..28)
            .map(|_| line(Uuid::new_v4(), "2026-12-24T10:00:00Z", "话"))
            .collect();
        let text = render_input(&[], &lines, &[], 60);
        for expected in ["[26] 2026-12-24 角色Z 用户", "[27] 2026-12-24 角色A1 用户"] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(text.ends_with("[28] 2026-12-24 角色B1 用户：话"), "{text}");
    }

    #[test]
    fn habit_lines_are_numbered_on_from_the_typed_lines() {
        let a = Uuid::new_v4();
        let lines = [
            line(a, "2026-12-24T10:00:00Z", "话一"),
            line(a, "2026-12-24T10:01:00Z", "话二"),
        ];
        let habits = ["和 AI 舌吻：提出 5 次，分 2 天；最近 2026-12-02".to_string()];
        let text = render_input(&[], &lines, &habits, 60);
        assert!(
            text.ends_with("\n\n【按钮习惯】\n[3] 和 AI 舌吻：提出 5 次，分 2 天；最近 2026-12-02"),
            "{text}"
        );
        assert!(!render_input(&[], &lines, &[], 60).contains("【按钮习惯】"));
    }

    #[test]
    fn the_audit_user_is_its_own() {
        for other in [
            crate::pipeline::dreaming::SYSTEM_AUDIT_USER,
            crate::pipeline::world::WORLD_AUDIT_USER,
            crate::pipeline::story::STORY_AUDIT_USER,
            crate::pipeline::profile_rebuild::PROFILE_REBUILD_AUDIT_USER,
        ] {
            assert_ne!(VIEW_EXTRACTION_AUDIT_USER, other);
        }
    }

    async fn claimed(pool: &PgPool, user: Uuid) -> ClaimToken {
        UserViewRepo { pool }
            .claim(user, CLAIM_STALE)
            .await
            .unwrap()
            .expect("claimable")
    }

    async fn run(state: &AppState, user: Uuid, min_lines: usize) -> RunOutcome {
        let token = claimed(&state.pool, user).await;
        run_batch(state, user, token, "run", min_lines).await
    }

    /// The cursor, the failure streak and whether a claim is held.
    async fn reader(pool: &PgPool, user: Uuid) -> (Option<DateTime<Utc>>, i16, bool) {
        sqlx::query_as(
            "SELECT views_read_through, views_failures, views_claimed_at IS NOT NULL \
             FROM engine.user_metadata WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[derive(Debug, sqlx::FromRow)]
    struct Event {
        kind: String,
        status: String,
        lines: i32,
        first_message_id: Option<Uuid>,
        last_message_id: Option<Uuid>,
        applied: serde_json::Value,
        rejected: serde_json::Value,
        evicted: i32,
        generation_id: Option<String>,
    }

    async fn events(pool: &PgPool) -> Vec<Event> {
        sqlx::query_as(
            "SELECT kind, status, lines, first_message_id, last_message_id, applied, rejected, \
                    evicted, generation_id \
             FROM engine.view_extraction_events ORDER BY created_at",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    async fn statuses(pool: &PgPool) -> Vec<String> {
        events(pool).await.into_iter().map(|e| e.status).collect()
    }

    async fn views(pool: &PgPool, user: Uuid) -> Vec<ViewRow> {
        UserViewRepo { pool }.views(user).await.unwrap()
    }

    /// The system and user messages of the one call, and its `user`.
    async fn sent(llm: &MockServer) -> (String, String, String) {
        let requests = llm.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        let text = |v: &serde_json::Value| v.as_str().unwrap().to_string();
        (
            text(&body["messages"][0]["content"]),
            text(&body["messages"][1]["content"]),
            text(&body["user"]),
        )
    }

    async fn stored_view(pool: &PgPool, user: Uuid, statement: &str, message: Uuid) -> Uuid {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.user_views (user_id, category, statement, updated_at) \
             VALUES ($1, 'love', $2, '2026-12-01T00:00:00Z') RETURNING id",
        )
        .bind(user)
        .bind(statement)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
             VALUES ($1, $2, 'support', 'weak')",
        )
        .bind(id)
        .bind(message)
        .execute(pool)
        .await
        .unwrap();
        id
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_run_reads_a_batch_applies_the_reply_and_moves_the_cursor(pool: PgPool) {
        let (user, session, ids) = seed_lines(&pool, 3).await;
        let expected = render_input(
            &[],
            &UserViewRepo { pool: &pool }
                .unread_lines(user, 3)
                .await
                .unwrap(),
            &[],
            60,
        );
        let llm = MockServer::start().await;
        let reply = json!({"ops": [
            {"op": "add", "category": "love", "statement": "用户在感情里先说出口",
             "strength": "stated", "lines": [1, 3]},
            {"op": "add", "category": "job", "statement": "用户爱上班",
             "strength": "weak", "lines": [2]},
        ]});
        answer(&llm, MODEL, "gen-views", &reply.to_string()).await;
        let state = state_with(pool.clone(), &llm, "");

        assert_eq!(run(&state, user, 1).await, RunOutcome::Ok);

        let (system, message, audit_user) = sent(&llm).await;
        assert_eq!(system, PROMPT);
        assert_eq!(message, expected);
        assert_eq!(audit_user, VIEW_EXTRACTION_AUDIT_USER);

        let stored = views(&pool, user).await;
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].category, "love");
        assert_eq!(stored[0].statement, "用户在感情里先说出口");
        let mut evidence: Vec<(Uuid, String)> = UserViewRepo { pool: &pool }
            .evidence(user)
            .await
            .unwrap()
            .into_iter()
            .map(|e| (e.message_id, e.strength))
            .collect();
        evidence.sort();
        let mut cited = vec![(ids[0], "stated".into()), (ids[2], "stated".into())];
        cited.sort();
        assert_eq!(evidence, cited);
        assert_eq!(reader(&pool, user).await, (Some(line_at(2)), 0, false));

        let events = events(&pool).await;
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!((event.kind.as_str(), event.status.as_str()), ("run", "ok"));
        assert_eq!(event.lines, 3);
        assert_eq!(event.first_message_id, Some(ids[0]));
        assert_eq!(event.last_message_id, Some(ids[2]));
        assert_eq!(event.applied, json!({"add": 1}));
        assert_eq!(event.rejected, json!({"category": 1}));
        assert_eq!(event.evicted, 0);
        assert_eq!(event.generation_id.as_deref(), Some("gen-views"));
        let generation: (String, Option<Uuid>, bool) = sqlx::query_as(
            "SELECT task, session_id, duration_ms IS NOT NULL FROM engine.llm_generations \
             WHERE generation_id = 'gen-views'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            generation,
            (VIEW_EXTRACTION_TASK.into(), Some(session), true)
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_reply_still_moves_the_cursor(pool: PgPool) {
        let (user, _, _) = seed_lines(&pool, 3).await;
        let llm = MockServer::start().await;
        answer(&llm, MODEL, "gen-empty", r#"{"ops":[]}"#).await;
        let state = state_with(pool.clone(), &llm, "");

        assert_eq!(run(&state, user, 1).await, RunOutcome::Empty);

        assert!(views(&pool, user).await.is_empty());
        assert_eq!(reader(&pool, user).await, (Some(line_at(2)), 0, false));
        let events = events(&pool).await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].status, "empty");
        assert_eq!(events[0].applied, json!({}));
        assert_eq!(events[0].rejected, json!({}));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_stored_view_is_shown_under_its_number_and_supported(pool: PgPool) {
        let (user, _, ids) = seed_lines(&pool, 3).await;
        stored_view(&pool, user, "用户甲", ids[0]).await;
        let llm = MockServer::start().await;
        let reply =
            json!({"ops": [{"op": "support", "view": 1, "strength": "strong", "lines": [2]}]});
        answer(&llm, MODEL, "gen-support", &reply.to_string()).await;
        let state = state_with(pool.clone(), &llm, "");

        assert_eq!(run(&state, user, 1).await, RunOutcome::Ok);

        let (_, message, _) = sent(&llm).await;
        assert!(
            message.starts_with("【已有观念】\n1 [love] 用户甲\n"),
            "{message}"
        );
        let evidence = UserViewRepo { pool: &pool }.evidence(user).await.unwrap();
        assert!(evidence
            .iter()
            .any(|e| e.message_id == ids[1] && e.strength == "strong"));
        assert!(views(&pool, user).await[0].updated_at > at("2026-12-01T00:00:00Z"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_reply_that_is_not_json_fails_the_run_and_the_batch_is_read_again(pool: PgPool) {
        let (user, _, _) = seed_lines(&pool, 3).await;
        let llm = MockServer::start().await;
        answer(&llm, MODEL, "gen-bad", "抱歉，我不能").await;
        let state = state_with(pool.clone(), &llm, "");

        assert_eq!(run(&state, user, 1).await, RunOutcome::Failed);
        assert!(views(&pool, user).await.is_empty());
        assert_eq!(reader(&pool, user).await, (None, 1, false));
        assert_eq!(statuses(&pool).await, ["parse_error"]);

        assert_eq!(run(&state, user, 1).await, RunOutcome::Failed);
        assert_eq!(reader(&pool, user).await, (None, 2, false));
        assert_eq!(run(&state, user, 1).await, RunOutcome::Failed);
        assert_eq!(reader(&pool, user).await, (Some(line_at(2)), 0, false));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_call_past_its_deadline_fails_the_run(pool: PgPool) {
        let (user, _, _) = seed_lines(&pool, 3).await;
        let llm = MockServer::start().await;
        Mock::given(wiremock::matchers::method("POST"))
            .respond_with(
                completion(MODEL, "gen-slow", r#"{"ops":[]}"#)
                    .set_delay(std::time::Duration::from_secs(3)),
            )
            .mount(&llm)
            .await;
        let state = state_with(pool.clone(), &llm, "timeout_secs = 1");

        assert_eq!(run(&state, user, 1).await, RunOutcome::Failed);

        assert_eq!(reader(&pool, user).await, (None, 1, false));
        let events = events(&pool).await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].status, "failed");
        assert_eq!(events[0].generation_id, None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn fewer_lines_than_asked_for_make_no_call(pool: PgPool) {
        let (user, _, _) = seed_lines(&pool, 2).await;
        let llm = MockServer::start().await;
        let state = state_with(pool.clone(), &llm, "");

        assert_eq!(run(&state, user, 3).await, RunOutcome::Skipped);

        assert!(llm.received_requests().await.unwrap().is_empty());
        assert!(events(&pool).await.is_empty());
        assert_eq!(reader(&pool, user).await, (None, 0, false));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_user_with_nothing_unread_makes_no_call(pool: PgPool) {
        let (user, _, _) = seed_lines(&pool, 0).await;
        let llm = MockServer::start().await;
        let state = state_with(pool.clone(), &llm, "");

        assert_eq!(run(&state, user, 0).await, RunOutcome::Skipped);

        assert!(llm.received_requests().await.unwrap().is_empty());
        assert!(events(&pool).await.is_empty());
        assert_eq!(reader(&pool, user).await, (None, 0, false));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_run_whose_claim_is_gone_writes_nothing(pool: PgPool) {
        let (user, _, _) = seed_lines(&pool, 3).await;
        let llm = MockServer::start().await;
        let reply = json!({"ops": [{"op": "add", "category": "love", "statement": "用户甲",
                                    "strength": "weak", "lines": [1]}]});
        Mock::given(wiremock::matchers::method("POST"))
            .respond_with(
                completion(MODEL, "gen-gone", &reply.to_string())
                    .set_delay(std::time::Duration::from_millis(500)),
            )
            .mount(&llm)
            .await;
        let state = state_with(pool.clone(), &llm, "");
        let token = claimed(&pool, user).await;

        let job = tokio::spawn(async move { run_batch(&state, user, token, "run", 1).await });
        wait_for_call(&llm, &job).await;
        sqlx::query("DELETE FROM engine.user_metadata WHERE user_id = $1")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();

        assert_eq!(job.await.unwrap(), RunOutcome::Failed);
        assert!(views(&pool, user).await.is_empty());
        let events = events(&pool).await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].status, "failed");
        assert_eq!(events[0].applied, json!({}));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_eviction_leaves_a_tombstone(pool: PgPool) {
        let (user, _, ids) = seed_lines(&pool, 3).await;
        // The middle one holds the oldest line.
        let kept_a = stored_view(&pool, user, "用户甲", ids[1]).await;
        let stalest = stored_view(&pool, user, "用户乙", ids[0]).await;
        let kept_b = stored_view(&pool, user, "用户丙", ids[2]).await;
        let llm = MockServer::start().await;
        let reply = json!({"ops": [{"op": "add", "category": "taste", "statement": "用户丁",
                                    "strength": "weak", "lines": [3]}]});
        answer(&llm, MODEL, "gen-evict", &reply.to_string()).await;
        let state = state_with(pool.clone(), &llm, "");

        assert_eq!(run(&state, user, 1).await, RunOutcome::Ok);

        let left: Vec<Uuid> = views(&pool, user).await.iter().map(|v| v.id).collect();
        assert_eq!(left.len(), 3);
        assert!(left.contains(&kept_a) && left.contains(&kept_b) && !left.contains(&stalest));
        let tombstones: Vec<(String, Uuid)> =
            sqlx::query_as("SELECT kind, id FROM engine.row_deletions")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            tombstones,
            [(
                eros_engine_store::row_deletion::KIND_VIEW.to_string(),
                stalest
            )]
        );
        assert_eq!(events(&pool).await[0].evicted, 1);
    }
}
