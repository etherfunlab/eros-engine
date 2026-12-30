// SPDX-License-Identifier: AGPL-3.0-only
//! World Stories director (spec: docs/superpowers/specs/2026-07-23-world-stories-design.md §3).
//!
//! Per claimed instance: one structured LLM round — persona canon + current
//! insight + recent events + affinity snapshot + 7d chat evidence → full
//! insight replacement + digest + life events (1:1 embedded as recall
//! memories). Runs on a sweeper loop of its own.

use serde::Deserialize;
use uuid::Uuid;

use eros_engine_llm::model_config::ResolvedWorldStories;
use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::life_choices::LifeChoiceKind;
use eros_engine_store::relations::RelationRepo;
use eros_engine_store::story::{
    StoryAffinity, StoryEventInsert, StoryInsight, StoryInsightRow, StoryLifeChoice,
    StoryLifeEvent, StoryPersona, StoryRepo,
};

use crate::state::AppState;

pub(super) const STORY_TASK: &str = "world_stories_director";
/// Sentinel OpenRouter `user` for story-subsystem calls. dreaming=…111,
/// world=…112 — stories continue the sequence for per-subsystem attribution.
pub(crate) const STORY_AUDIT_USER: &str = "11111111-1111-1111-1111-111111111113";
const STORY_PICK_BATCH: i64 = 8;
pub(super) const STORY_CLAIM_STALE: std::time::Duration = std::time::Duration::from_secs(1800);
// A round at the default deadline, two tries, ends inside the stale-claim
// window.
const _: () = assert!(
    super::world::DIRECTOR_TRIES
        * eros_engine_llm::model_config::DEFAULT_WORLD_DIRECTOR_TIMEOUT_SECS
        < STORY_CLAIM_STALE.as_secs()
);
/// Defensive cap on events accepted per round.
const STORY_EVENTS_CAP: usize = 6;
/// Recent events fed back for continuity + repetition guard.
const STORY_RECENT_EVENTS: i64 = 12;
/// Max chat turns fed as evidence (inside the context_days window).
const STORY_CHAT_TURNS_CAP: u8 = 60;
/// Max life events fed per round; events under way are kept beyond it.
const STORY_LIFE_EVENTS_CAP: i64 = 30;
/// Max status choices fed per round.
const STORY_LIFE_CHOICES_CAP: i64 = 10;

/// Fixed engine-owned rules (spec §3.3). The operator filter_prompt carries
/// tone / genre / category vocabulary / per-field richness; these are the floor.
/// Rule 7, the world her life is set in, follows them in one of its three
/// wordings (`worldview_sentence`), then [`STORY_DIRECTOR_RULES_TAIL`].
const STORY_DIRECTOR_RULES: &str = "规则：\
1) 用户在场：感情线应当包含用户，但用户的言行只能取自聊天记录，绝不编造用户做过的事或说过的话。\
2) 关系定性以聊天记录为准（例：用户明确告白且角色答应，才能视为情侣）；亲密度数值仅供参考。\
3) insight 是人生底座：只输出固定 schema 中的栏位，不要新增/改名。首轮先把 backstory 烤入再丰富；\
backstory 是 canon，不可与之冲突。每轮输出更新后的完整 insight（全量替换）。\
4) 经历类内容用相对时间（n年前/n个月前/n天前）和人生阶段（x岁时、上大学时）记录；\
每轮根据 current_time 刷新相对时间表述。\
5) events：当期发生的具体生活事件（工作进展、感情进展、生活进展等，类目见系统指示），\
每条一句、自成一体、适合单独召回；避免与近期事件重复。\
6) digest：1-2 句该角色当前人生近况。";

/// Rule 7 under a custom worldview.
const STORY_WORLDVIEW_RULE: &str = "\
7) 一切生活设定（职业、居所、日常事件）必须发生在 worldview 描述的世界观内，\
不得引入与其冲突的元素。";

/// What rule 7 ends with when the persona carries a `world`.
const STORY_WORLDVIEW_CLAUSE: &str =
    "；persona 的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。";

/// Rule 7 for an owner with no custom worldview.
const STORY_CARD_WORLD_RULE: &str = "\
7) 一切生活设定（职业、居所、日常事件）必须发生在 persona 的 world 里，没有 world 就发生在现代，\
不得引入与其冲突的元素。";

/// The rules after rule 7.
const STORY_DIRECTOR_RULES_TAIL: &str = "\
8) life_events 与 life_choices 是引擎记录的、已经发生的事：不得改写、否认或挪动时间，\
也不得与 told / asked 的讲述原文矛盾；可以作为 events 与 insight 的素材展开\
（例：刚分手之后更新 romance_history；告白、求婚或分手之后更新 user_relationship）。\
current_background 是角色此刻所处的状态，会按 when 结束：digest 与 insight 不得与它矛盾；\
写到它时写成有终点的事（这几天在外地出差），不要写成长期状态。\
9) affinity_reference.relationship_status 是引擎记录的关系状态（none=引擎尚未记录，以聊天记录为准，\
dating=交往中，partner=伙伴，peer=同事，fwb=伙伴也是情人，situationship=同事私下交往，engaged=已订婚，ex=前任），\
affinity_reference.cold_war=true 表示两人正在冷战：user_relationship 不得与之矛盾。";

/// The last rule, for a persona with `friths` alone (spec 2026-12-22-persona-
/// relations-frith-and-philia-design.md §8).
const STORY_FRITHS_RULE: &str = "\
10) persona.friths 是该角色与其他角色的既定关系：不得改写或违背，可以作为 events 与 insight 的素材展开。";

/// Persona-side life-base schema: flat profile-style fields (city, hometown,
/// occupation, interests, ...) written to describe the persona, plus the four
/// story-exclusive columns. The field LIST is the engine's contract — the
/// operator filter_prompt may steer richness, never the list. Kept in lockstep
/// with `STORY_INSIGHT_FIELDS` + the 0038 DDL (tested).
pub const PERSONA_STORY_INSIGHTS_SCHEMA: &str = r#"
persona_story_insights schema（角色人生底座；所有字段可选；只输出下列字段，不要新增/编造字段名）：
{
  "city": "string — 角色常住城市，写出具体地点与生活痕迹",
  "location": "string — 此刻/近期所在地（出差、旅行），仅当明显不同于常住城市才填",
  "hometown": "string — 老家 / 出生成长地",
  "nationality": "string — 国籍/地区身份",
  "occupation": "string — 当前职业与工作状态，写出行业/日常细节",
  "mbti_guess": "string — MBTI（角色自认或由性格推断，带推测措辞）",
  "love_values": "string — 对爱情/亲密关系的态度与期待，一两句具体总结",
  "emotional_needs": "string — 角色需要什么样的情感支持",
  "life_rhythm": "string — 作息与生活节奏的具体模式",
  "education": "string — 教育背景：学历/学校/专业",
  "family": "string — 家庭结构：成员、婚育状况概况",
  "relationship_history": "string — 感情经历概况：过往恋情、单身多久等，一两句总结",
  "social_pattern": "string — 社交模式：独处/聚会倾向、朋友圈子状态",
  "future_plans": "string — 近期目标、人生方向、正在筹划的事",
  "finance_status": "string — 收入水平/消费习惯/经济压力",
  "interests": ["array of strings — 兴趣爱好，每项 4~12 个汉字的具体短语"],
  "personality_traits": ["array of strings — 性格特质，每项带依据/情境"],
  "preferred_gender": "string — 感情上偏好的对象性别",
  "age_min": 0,
  "age_max": 0,
  "deal_breakers": ["array of strings — 感情里无法接受的点"],
  "work_history": "string — 工作经历：历任工作与转折，用相对时间/人生阶段锚定（如「3年前」「上大学时」）",
  "romance_history": "string — 感情史：过往恋情如何开始与结束，用相对时间锚定",
  "family_of_origin": "string — 与原生家庭的关系：现状与渊源，不只写结构",
  "user_relationship": "string — 与用户的当前关系状态；必须以聊天记录为据（规则 2），不可臆测升级"
}
"#;

#[derive(Debug, Deserialize)]
struct StoryOutput {
    insight: StoryInsight,
    digest: String,
    #[serde(default)]
    events: Vec<StoryEventOut>,
}

#[derive(Debug, Deserialize)]
struct StoryEventOut {
    category: String,
    content: String,
}

/// Everything a round reads besides the persona, its story row and the
/// worldview.
#[derive(Debug, Default)]
pub(crate) struct StoryEvidence {
    pub recent_events: Vec<(String, String)>,
    pub affinity: Option<StoryAffinity>,
    pub chat: Vec<(String, String)>,
    pub life_events: Vec<StoryLifeEvent>,
    pub life_choices: Vec<StoryLifeChoice>,
    /// Her fixed relations with other personas: name and text.
    pub friths: Vec<(String, String)>,
}

/// One `life_events` entry (spec 2026-10-23-life-events-world-wiring-design.md
/// §3.1): label, category, relative time, the narration when told, and the
/// outcome of an ended false alarm.
fn life_event_value(e: &StoryLifeEvent, now: chrono::DateTime<chrono::Utc>) -> serde_json::Value {
    let ev = &e.event;
    let mut v = serde_json::json!({
        "label": crate::prompt::event_label(ev.kind),
        "category": serde_json::to_value(ev.kind.category()).unwrap_or_default(),
        "when": crate::prompt::event_when_text(ev.started_at, ev.ends_at, now),
    });
    if let Some(told) = &e.told {
        v["told"] = serde_json::Value::String(told.clone());
    }
    if ev.kind.is_false_alarm() && ev.ends_at <= now {
        v["outcome"] = serde_json::Value::String("虚惊一场".into());
    }
    v
}

/// One `life_choices` entry (spec §3.3): the label and outcome each kind the
/// director reads has for the user's answer; `None` for a kind or a status the
/// director does not read.
fn life_choice_value(
    c: &StoryLifeChoice,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<serde_json::Value> {
    // (label, accepted, declined, ignored)
    let (label, accepted, declined, ignored): (&str, String, &str, &str) =
        match LifeChoiceKind::parse(&c.choice.kind)? {
            LifeChoiceKind::AskForSpace => (
                "角色提出想先分开一阵子",
                match c.separation_hours {
                    Some(n) => format!("用户同意了，两人说好暂时分开 {n} 小时"),
                    None => "用户同意了，两人说好暂时分开".to_string(),
                },
                "用户不同意分开",
                "用户没有回应这个请求，接着说了别的，两人为此闹得不愉快",
            ),
            LifeChoiceKind::Confess => (
                "角色向用户告白",
                "用户答应了告白".to_string(),
                "用户拒绝了告白",
                "用户没有正面回应告白，接着说了别的",
            ),
            LifeChoiceKind::PartnerUp => (
                "角色提出和用户结成伙伴",
                "用户答应了，两人成了伙伴".to_string(),
                "用户没有答应，两人只是同事",
                "用户没有正面回应，接着说了别的",
            ),
            LifeChoiceKind::Propose => (
                "角色向用户求婚",
                "用户答应了，两人订婚了".to_string(),
                "用户拒绝了求婚",
                "用户没有正面回应求婚，接着说了别的",
            ),
            LifeChoiceKind::BreakUp => (
                "角色提出分手",
                "用户同意了，两人分手了".to_string(),
                "用户不同意分手，两人还在冷战",
                "用户没有正面回应，接着说了别的",
            ),
            _ => return None,
        };
    let outcome = match c.choice.status.as_str() {
        "pending" if c.choice.is_pending(now) => "还在等用户答复".to_string(),
        "pending" => "用户一直没有答复，这件事不了了之".to_string(),
        "accepted" => accepted,
        "declined" => declined.to_string(),
        "ignored" => ignored.to_string(),
        _ => return None,
    };
    let mut v = serde_json::json!({
        "label": label,
        "when": format!("{}前", crate::prompt::span_text(now - c.choice.asked_at)),
        "outcome": outcome,
    });
    if let Some(asked) = &c.asked {
        v["asked"] = serde_json::Value::String(asked.clone());
    }
    Some(v)
}

/// Assemble the story director's user message. `worldview` is the owner's
/// custom text, absent from the data for an owner with none; a persona whose
/// card names a world carries it as `persona.world` (spec 2026-12-10-card-
/// v1-7-composite-worlds-world-system-follows-the-card-and-four-keys-
/// design.md §3.1, §3.2).
fn story_user_payload(
    now: chrono::DateTime<chrono::Utc>,
    persona: &StoryPersona,
    row: &StoryInsightRow,
    evidence: &StoryEvidence,
    worldview: Option<&str>,
) -> String {
    let recent_events = &evidence.recent_events;
    let affinity = evidence.affinity.as_ref();
    let chat_pairs = &evidence.chat;
    let is_init = row.last_run_at.is_none();
    let header = if is_init {
        "初始化这个角色的人生：先把 backstory 烤入 insight 底座，再补足其余栏位的丰富度，并生成当期 events。"
    } else {
        "延续这个角色的人生：在现有 insight 与近期 events 的基础上推进生活，输出更新后的完整 insight 与当期 events。"
    };
    let affinity_json = affinity.map(|a| {
        use eros_engine_core::affinity::{BondLabel, ChemistryLabel};
        // Named tiers rather than the retired 4-name legacy label (4.1): they
        // carry more, they match what the user is shown, and an LLM can use a
        // discrete absolute label where it cannot use a continuous reading.
        serde_json::json!({
            "warmth": a.warmth, "trust": a.trust, "intrigue": a.intrigue,
            "intimacy": a.intimacy, "patience": a.patience, "tension": a.tension,
            "bond": a.bond, "chemistry": a.chemistry,
            "bond_label": BondLabel::from_score(a.bond).as_key(),
            "chemistry_label": ChemistryLabel::from_score(a.chemistry).as_key(),
            "relationship_status": a.relationship_status,
            "cold_war": a.cold_war,
        })
    });
    let chat: Vec<serde_json::Value> = chat_pairs
        .iter()
        .map(|(u, a)| serde_json::json!({"用户": u, "角色": a}))
        .collect();
    let life_events: Vec<serde_json::Value> = evidence
        .life_events
        .iter()
        .map(|e| life_event_value(e, now))
        .collect();
    // Her period is no background here (spec 2026-11-24-period-cycle-
    // design.md §7, "Not the world system").
    let current_background = background_of(&evidence.life_events, now)
        .map(|e| life_event_value(e, now))
        .unwrap_or(serde_json::Value::Null);
    let life_choices: Vec<serde_json::Value> = evidence
        .life_choices
        .iter()
        .filter_map(|c| life_choice_value(c, now))
        .collect();
    let world = super::scene::world_line(&persona.art_metadata);
    let mut data = serde_json::json!({
        "current_time": now.to_rfc3339(),
        "persona": {
            "name": persona.name,
            "personality": persona.tip_personality,
            "profile": persona.art_metadata,
        },
        "current_insight": if is_init { serde_json::Value::Null } else {
            serde_json::to_value(&row.insight).unwrap_or_default()
        },
        "current_digest": if is_init { serde_json::Value::Null } else {
            serde_json::Value::String(row.digest.clone())
        },
        "recent_events": recent_events
            .iter()
            .map(|(cat, c)| serde_json::json!({"category": cat, "content": c}))
            .collect::<Vec<_>>(),
        "affinity_reference": affinity_json,
        "recent_chat": chat,
        "life_events": life_events,
        "current_background": current_background,
        "life_choices": life_choices,
    });
    if let Some(worldview) = worldview {
        data["worldview"] = serde_json::Value::String(worldview.to_string());
    }
    let rule = super::world::worldview_sentence(
        worldview,
        world.is_some(),
        STORY_WORLDVIEW_RULE,
        STORY_WORLDVIEW_CLAUSE,
        STORY_CARD_WORLD_RULE,
    );
    if let Some(world) = world {
        data["persona"]["world"] = serde_json::Value::String(world);
    }
    let mut friths_rule = "";
    if !evidence.friths.is_empty() {
        data["persona"]["friths"] = evidence
            .friths
            .iter()
            .map(|(name, content)| serde_json::json!({"name": name, "content": content}))
            .collect();
        friths_rule = STORY_FRITHS_RULE;
    }
    format!(
        "{header}\n\n{}\n\n{PERSONA_STORY_INSIGHTS_SCHEMA}\n{STORY_DIRECTOR_RULES}{rule}{STORY_DIRECTOR_RULES_TAIL}{friths_rule}",
        serde_json::to_string_pretty(&data).unwrap_or_default()
    )
}

/// OpenRouter response_format for the story round. strict=false — `insight`
/// keys are validated engine-side by the typed deserialize.
fn story_response_format() -> serde_json::Value {
    serde_json::json!({
        "type": "json_schema",
        "json_schema": {
            "name": "world_stories_round",
            "strict": false,
            "schema": {
                "type": "object",
                "required": ["insight", "digest", "events"],
                "properties": {
                    "insight": { "type": "object" },
                    "digest": { "type": "string" },
                    "events": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["category", "content"],
                            "properties": {
                                "category": { "type": "string" },
                                "content": { "type": "string" }
                            }
                        }
                    }
                }
            }
        }
    })
}

/// Lenient parse: direct JSON, then the shared balanced-brace extractor.
/// An `insight` with no field set is a schema's empty shell, not a life: it
/// would replace the whole insight, so it reads as no output.
/// Warns (once per round) on unknown insight keys — the fixed field list is
/// the contract; unknown keys are dropped by the typed deserialize.
fn parse_story_output(raw: &str) -> Option<StoryOutput> {
    let value: serde_json::Value = super::parse_llm_json(raw)?;
    if let Some(obj) = value.get("insight").and_then(|v| v.as_object()) {
        let unknown: Vec<&str> = obj
            .keys()
            .map(String::as_str)
            .filter(|k| !eros_engine_store::story::STORY_INSIGHT_FIELDS.contains(k))
            .collect();
        if !unknown.is_empty() {
            tracing::warn!(?unknown, "story: unknown insight keys dropped");
        }
    }
    serde_json::from_value::<StoryOutput>(value)
        .ok()
        .filter(|o| says_anything(&o.insight))
}

/// Whether any field of `insight` holds something.
fn says_anything(insight: &StoryInsight) -> bool {
    let fields = serde_json::to_value(insight).unwrap_or_default();
    fields.as_object().is_some_and(|o| {
        o.values().any(|v| match v {
            serde_json::Value::Null => false,
            serde_json::Value::String(s) => !s.trim().is_empty(),
            serde_json::Value::Array(a) => !a.is_empty(),
            _ => true,
        })
    })
}

/// Trim, drop blanks, cap at STORY_EVENTS_CAP (warn on truncation).
fn cap_events(events: Vec<StoryEventOut>, instance: Uuid) -> Vec<StoryEventOut> {
    let mut out: Vec<StoryEventOut> = events
        .into_iter()
        .map(|e| StoryEventOut {
            category: e.category.trim().to_string(),
            content: e.content.trim().to_string(),
        })
        .filter(|e| !e.content.is_empty())
        .collect();
    if out.len() > STORY_EVENTS_CAP {
        tracing::warn!(%instance, cap = STORY_EVENTS_CAP, "story: events truncated");
        out.truncate(STORY_EVENTS_CAP);
    }
    out
}

/// The background event among `events` that is under way.
fn background_of(
    events: &[StoryLifeEvent],
    now: chrono::DateTime<chrono::Utc>,
) -> Option<&StoryLifeEvent> {
    events.iter().find(|e| {
        e.event.kind.slot() == eros_engine_core::events::Slot::Background && e.event.ends_at > now
    })
}

/// What a story round reads as her background under way, by its label.
pub(super) async fn background(
    pool: &sqlx::PgPool,
    instance: Uuid,
) -> Result<Option<&'static str>, sqlx::Error> {
    let now = chrono::Utc::now();
    let events = StoryRepo { pool }
        .life_events(instance, now, now, STORY_LIFE_EVENTS_CAP)
        .await?;
    Ok(background_of(&events, now).map(|e| crate::prompt::event_label(e.event.kind)))
}

/// The round's reads, with the life events and choices of the last
/// `context_days` as of `now` (the instant the payload sends as
/// `current_time`).
async fn load_evidence(
    pool: &sqlx::PgPool,
    owner: Uuid,
    instance: Uuid,
    context_days: u32,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<StoryEvidence, String> {
    let repo = StoryRepo { pool };
    let since = now - chrono::Duration::days(i64::from(context_days));
    Ok(StoryEvidence {
        recent_events: repo
            .recent_events(instance, STORY_RECENT_EVENTS)
            .await
            .map_err(|e| format!("recent events load failed: {e}"))?,
        affinity: repo
            .affinity_snapshot(owner, instance)
            .await
            .map_err(|e| format!("affinity load failed: {e}"))?,
        chat: repo
            .chat_evidence(owner, instance, context_days, STORY_CHAT_TURNS_CAP)
            .await
            .map_err(|e| format!("chat evidence load failed: {e}"))?,
        life_events: repo
            .life_events(instance, since, now, STORY_LIFE_EVENTS_CAP)
            .await
            .map_err(|e| format!("life events load failed: {e}"))?,
        life_choices: repo
            .life_choices(owner, instance, since, STORY_LIFE_CHOICES_CAP)
            .await
            .map_err(|e| format!("life choices load failed: {e}"))?,
        friths: RelationRepo { pool }
            .of(instance, false, i64::MAX)
            .await
            .map_err(|e| format!("relations load failed: {e}"))?
            .into_iter()
            .filter_map(|r| {
                let name = r.other(instance).1.to_owned();
                r.frith.map(|f| (name, f.content))
            })
            .collect(),
    })
}

/// How long after a chat a persona's life goes on.
fn active_window(resolved: &ResolvedWorldStories) -> std::time::Duration {
    std::time::Duration::from_secs(u64::from(resolved.active_window_hours) * 3600)
}

/// [`active_window`] where the sweeper runs story rounds at all; `None` where
/// a switch or a missing task block keeps it from running any.
pub(crate) fn running_window(state: &AppState) -> Option<std::time::Duration> {
    let world = &state.config.world;
    if world.disabled || world.stories_disabled || world.tick.is_zero() {
        return None;
    }
    state.model_config.resolve_world_director()?;
    let resolved = state.model_config.resolve_world_stories_director()?;
    Some(active_window(&resolved))
}

/// Run forever; spawn once at boot. Inert where [`running_window`] is `None`.
pub async fn sweeper(state: AppState) {
    if running_window(&state).is_none() {
        tracing::info!(
            stories_disabled = state.config.world.stories_disabled,
            "world stories are off or not configured — story sweeper inert"
        );
        return;
    }
    let Some(resolved) = state.model_config.resolve_world_stories_director() else {
        return;
    };
    let tick_interval = state.config.world.tick;
    tracing::info!(
        ?tick_interval,
        interval_hours = resolved.interval_hours,
        active_window_hours = resolved.active_window_hours,
        "story sweeper starting"
    );
    let mut tick = tokio::time::interval(tick_interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        match run_stories_scan(&state, &resolved).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(processed = n, "story: rounds completed"),
            Err(e) => tracing::warn!("story: scan failed: {e}"),
        }
    }
}

/// One tick: backfill, claim, and the claimed personas' rounds side by side. A
/// failed round releases its own claim and no other.
async fn run_stories_scan(
    state: &AppState,
    resolved: &ResolvedWorldStories,
) -> Result<usize, sqlx::Error> {
    // A round reads the owner's `world_states` row, which the world sweeper
    // may not have written yet.
    eros_engine_store::world::WorldRepo { pool: &state.pool }
        .ensure_states_for_enrollments()
        .await?;
    let repo = StoryRepo { pool: &state.pool };
    repo.ensure_insight_rows().await?;
    let interval = std::time::Duration::from_secs(u64::from(resolved.interval_hours) * 3600);
    let claimed = repo
        .claim_due(
            interval,
            STORY_CLAIM_STALE,
            active_window(resolved),
            STORY_PICK_BATCH,
        )
        .await?;
    let repo = &repo;
    let rounds = claimed
        .into_iter()
        .map(|(instance, owner, token)| async move {
            let Err(e) = direct_story(state, resolved, instance, owner, token).await else {
                return true;
            };
            tracing::warn!(%owner, %instance, "story: round failed: {e}");
            if let Err(re) = repo.release_claim(instance, token).await {
                tracing::warn!(%instance, "story: release_claim failed: {re}");
            }
            false
        });
    let done = futures_util::future::join_all(rounds).await;
    Ok(done.into_iter().filter(|ok| *ok).count())
}

/// One instance's round (spec §3.3-§3.4). Any Err ⇒ caller releases the claim;
/// persist_round is transactional and token-guarded.
async fn direct_story(
    state: &AppState,
    resolved: &ResolvedWorldStories,
    instance: Uuid,
    owner: Uuid,
    token: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let repo = StoryRepo { pool: &state.pool };
    let Some(persona) = repo
        .instance_persona(instance)
        .await
        .map_err(|e| format!("persona load failed: {e}"))?
    else {
        // Instance vanished between claim and load — stamp and move on.
        return repo
            .mark_ran(instance, token)
            .await
            .map_err(|e| format!("mark_ran (gone) failed: {e}"));
    };
    let Some(row) = repo
        .load_insight_row(instance)
        .await
        .map_err(|e| format!("insight load failed: {e}"))?
    else {
        return Err("story row missing after claim".into());
    };
    let world_repo = eros_engine_store::world::WorldRepo { pool: &state.pool };
    let (worldview, _, _) = world_repo
        .worldview_state(owner)
        .await
        .map_err(|e| format!("worldview load failed: {e}"))?;
    let now = chrono::Utc::now();
    let evidence = load_evidence(&state.pool, owner, instance, resolved.context_days, now).await?;
    let payload = story_user_payload(now, &persona, &row, &evidence, worldview.as_deref());
    let req = ChatRequest {
        model: resolved.model.clone(),
        fallback_model: resolved.fallback_model.clone(),
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.director_prompt.clone(),
            },
            ChatMessage {
                role: "user".into(),
                content: payload,
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: Some(STORY_AUDIT_USER.into()),
        response_format: resolved.structured_output.then(story_response_format),
        task: Some(STORY_TASK.into()),
        ..Default::default()
    };
    let (output, _) = super::world::call_director(
        state,
        STORY_TASK,
        req,
        state.model_config.deadline(STORY_TASK),
        parse_story_output,
    )
    .await?;
    let events = cap_events(output.events, instance);

    let texts: Vec<&str> = events.iter().map(|e| e.content.as_str()).collect();
    let embeddings = if texts.is_empty() {
        Vec::new()
    } else {
        state
            .embed
            .embed_documents(&texts)
            .await
            .map_err(|e| format!("embed_documents failed: {e}"))?
    };
    let inserts: Vec<StoryEventInsert> = events
        .into_iter()
        .zip(embeddings)
        .map(|(e, embedding)| StoryEventInsert {
            category: e.category,
            content: e.content,
            embedding,
        })
        .collect();

    let digest = output.digest.trim().to_string();
    repo.persist_round(
        instance,
        owner,
        &output.insight,
        &digest,
        &inserts,
        chrono::Utc::now().date_naive(),
        resolved.retention_days,
        token,
    )
    .await
    .map_err(|e| format!("story persist_round failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eros_engine_core::events::EventKind;
    use eros_engine_store::events::EventRecord;
    use eros_engine_store::life_choices::LifeChoiceRecord;
    use eros_engine_store::story::{
        StoryInsight, StoryInsightRow, StoryPersona, STORY_INSIGHT_FIELDS,
    };

    fn fixture_persona() -> StoryPersona {
        StoryPersona {
            name: "Aria".into(),
            tip_personality: Some("温柔".into()),
            art_metadata: serde_json::json!({"backstory": "咖啡店店主"}),
        }
    }

    fn fixture_row(run_before: bool) -> StoryInsightRow {
        StoryInsightRow {
            insight: StoryInsight::default(),
            digest: if run_before {
                "近况".into()
            } else {
                String::new()
            },
            insight_version: 1,
            last_run_at: run_before.then(chrono::Utc::now),
        }
    }

    #[test]
    fn schema_constant_covers_every_column() {
        for f in STORY_INSIGHT_FIELDS {
            assert!(
                PERSONA_STORY_INSIGHTS_SCHEMA.contains(&format!("\"{f}\"")),
                "schema constant must describe {f}"
            );
        }
    }

    #[test]
    fn payload_flags_init_vs_continuation_and_carries_rules() {
        let init = story_user_payload(
            chrono::Utc::now(),
            &fixture_persona(),
            &fixture_row(false),
            &StoryEvidence::default(),
            Some("现代都市"),
        );
        assert!(init.contains("初始化这个角色的人生"));
        assert!(init.contains("咖啡店店主"), "backstory in payload");
        assert!(init.contains("用户在场"), "rule 1");
        assert!(init.contains("关系定性以聊天记录为准"), "rule 2");
        assert!(init.contains("相对时间"), "rule 4");
        assert!(init.contains("current_time"), "clock present");

        let cont = story_user_payload(
            chrono::Utc::now(),
            &fixture_persona(),
            &fixture_row(true),
            &StoryEvidence {
                recent_events: vec![("work".into(), "上周修好了咖啡机".into())],
                chat: vec![("最近好吗".into(), "在忙开店".into())],
                ..Default::default()
            },
            Some("现代都市"),
        );
        assert!(cont.contains("延续这个角色的人生"));
        assert!(cont.contains("上周修好了咖啡机"));
        assert!(cont.contains("最近好吗"));
    }

    #[test]
    fn payload_carries_worldview_and_rule() {
        let p = story_user_payload(
            chrono::Utc::now(),
            &fixture_persona(),
            &fixture_row(false),
            &StoryEvidence::default(),
            Some("古代宫廷"),
        );
        assert!(p.contains("\"worldview\""));
        assert!(p.contains("古代宫廷"));
        assert!(
            p.contains("必须发生在 worldview"),
            "worldview rule appended"
        );
    }

    /// The story director's rules under a custom worldview, as one line.
    const RULES_UNDER_WORLDVIEW: &str = "规则：1) 用户在场：感情线应当包含用户，但用户的言行只能取自聊天记录，绝不编造用户做过的事或说过的话。2) 关系定性以聊天记录为准（例：用户明确告白且角色答应，才能视为情侣）；亲密度数值仅供参考。3) insight 是人生底座：只输出固定 schema 中的栏位，不要新增/改名。首轮先把 backstory 烤入再丰富；backstory 是 canon，不可与之冲突。每轮输出更新后的完整 insight（全量替换）。4) 经历类内容用相对时间（n年前/n个月前/n天前）和人生阶段（x岁时、上大学时）记录；每轮根据 current_time 刷新相对时间表述。5) events：当期发生的具体生活事件（工作进展、感情进展、生活进展等，类目见系统指示），每条一句、自成一体、适合单独召回；避免与近期事件重复。6) digest：1-2 句该角色当前人生近况。7) 一切生活设定（职业、居所、日常事件）必须发生在 worldview 描述的世界观内，不得引入与其冲突的元素。8) life_events 与 life_choices 是引擎记录的、已经发生的事：不得改写、否认或挪动时间，也不得与 told / asked 的讲述原文矛盾；可以作为 events 与 insight 的素材展开（例：刚分手之后更新 romance_history；告白、求婚或分手之后更新 user_relationship）。current_background 是角色此刻所处的状态，会按 when 结束：digest 与 insight 不得与它矛盾；写到它时写成有终点的事（这几天在外地出差），不要写成长期状态。9) affinity_reference.relationship_status 是引擎记录的关系状态（none=引擎尚未记录，以聊天记录为准，dating=交往中，partner=伙伴，peer=同事，fwb=伙伴也是情人，situationship=同事私下交往，engaged=已订婚，ex=前任），affinity_reference.cold_war=true 表示两人正在冷战：user_relationship 不得与之矛盾。";

    fn persona_in(art: serde_json::Value) -> StoryPersona {
        StoryPersona {
            art_metadata: art,
            ..fixture_persona()
        }
    }

    fn payload_in(persona: &StoryPersona, worldview: Option<&str>) -> String {
        story_user_payload(
            fixed_now(),
            persona,
            &fixture_row(false),
            &StoryEvidence::default(),
            worldview,
        )
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.2: with a custom worldview and a
    /// persona that carries no `world`, the payload is what it was, to the
    /// byte.
    #[test]
    fn payload_under_a_worldview_and_no_world_is_unchanged() {
        for art in [
            serde_json::json!({"backstory": "咖啡店店主"}),
            serde_json::json!({"setting": "nowhere", "funny": true}),
            serde_json::json!({"setting": ["nowhere", 3]}),
        ] {
            let data = serde_json::json!({
                "current_time": fixed_now().to_rfc3339(),
                "worldview": "现代都市",
                "persona": {
                    "name": "Aria",
                    "personality": "温柔",
                    "profile": art,
                },
                "current_insight": null,
                "current_digest": null,
                "recent_events": [],
                "affinity_reference": null,
                "recent_chat": [],
                "life_events": [],
                "current_background": null,
                "life_choices": [],
            });
            assert_eq!(
                payload_in(&persona_in(art.clone()), Some("现代都市")),
                format!(
                    "初始化这个角色的人生：先把 backstory 烤入 insight 底座，再补足其余栏位的丰富度，并生成当期 events。\n\n{}\n\n{PERSONA_STORY_INSIGHTS_SCHEMA}\n{RULES_UNDER_WORLDVIEW}",
                    serde_json::to_string_pretty(&data).unwrap()
                ),
                "{art}"
            );
        }
    }

    /// §3.1, §3.2: a persona whose card names a known world carries it as
    /// `persona.world`, a composite as its joined line, and rule 7 takes the
    /// wording that fits, between rules 6 and 8.
    #[test]
    fn payload_carries_the_personas_world() {
        let (before, after) = RULES_UNDER_WORLDVIEW.split_once("7) ").unwrap();
        let (rule_7, tail) = after.split_once("8) ").unwrap();
        let composite = persona_in(serde_json::json!({"setting": ["shang", "unclothed"]}));

        let p = payload_in(&composite, Some("古代宫廷"));
        let d = data(&p);
        assert_eq!(d["worldview"], "古代宫廷");
        assert_eq!(d["persona"]["world"], "酒池肉林的商朝 + 没有衣服存在的纪元");
        assert_eq!(
            d["persona"]["profile"]["setting"],
            serde_json::json!(["shang", "unclothed"])
        );
        assert!(
            p.ends_with(&format!(
                "{before}7) {}；persona 的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。8) {tail}",
                rule_7.strip_suffix('。').unwrap()
            )),
            "{p}"
        );

        let by_card = format!(
            "{before}7) 一切生活设定（职业、居所、日常事件）必须发生在 persona 的 world 里，没有 world 就发生在现代，不得引入与其冲突的元素。8) {tail}"
        );
        for (persona, world) in [
            (composite, Some("酒池肉林的商朝 + 没有衣服存在的纪元")),
            (
                persona_in(serde_json::json!({"setting": "modern"})),
                Some("现代"),
            ),
            (fixture_persona(), None),
        ] {
            let p = payload_in(&persona, None);
            let d = data(&p);
            assert!(d.get("worldview").is_none(), "{p}");
            assert!(!p.contains("worldview"), "{p}");
            assert_eq!(d["persona"].get("world").and_then(|w| w.as_str()), world);
            assert!(p.ends_with(&by_card), "{p}");
        }
    }

    /// The payload's data object: header, blank line, pretty JSON, blank
    /// line, schema and rules.
    fn data(p: &str) -> serde_json::Value {
        serde_json::from_str(p.split("\n\n").nth(1).unwrap()).unwrap()
    }

    fn fixed_now() -> chrono::DateTime<chrono::Utc> {
        use chrono::TimeZone;
        chrono::Utc.with_ymd_and_hms(2026, 10, 23, 8, 0, 0).unwrap()
    }

    fn life(
        kind: EventKind,
        started_at: chrono::DateTime<chrono::Utc>,
        ends_at: chrono::DateTime<chrono::Utc>,
        told: Option<&str>,
    ) -> StoryLifeEvent {
        StoryLifeEvent {
            event: EventRecord {
                id: Uuid::new_v4(),
                kind,
                session_id: None,
                started_at,
                ends_at,
                message_id: None,
                text: None,
                fkk: false,
            },
            told: told.map(str::to_string),
        }
    }

    fn choice(
        status: &str,
        asked_at: chrono::DateTime<chrono::Utc>,
        asked: Option<&str>,
        separation_hours: Option<i64>,
    ) -> StoryLifeChoice {
        StoryLifeChoice {
            choice: LifeChoiceRecord {
                id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                kind: "ask_for_space".into(),
                status: status.into(),
                tier_gap: Some(2),
                asked_at,
                resolved_at: None,
                message_id: None,
                event_id: None,
                variant: None,
            },
            asked: asked.map(str::to_string),
            separation_hours,
        }
    }

    fn payload_with(evidence: &StoryEvidence) -> String {
        story_user_payload(
            fixed_now(),
            &fixture_persona(),
            &fixture_row(true),
            evidence,
            Some("现代都市"),
        )
    }

    #[test]
    fn payload_carries_life_events_background_and_choices() {
        let now = fixed_now();
        let m = chrono::Duration::minutes;
        let h = chrono::Duration::hours;
        let d = chrono::Duration::days;
        let p = payload_with(&StoryEvidence {
            life_events: vec![
                life(
                    EventKind::Reading,
                    now - m(30),
                    now + h(2),
                    Some("在看小说"),
                ),
                life(
                    EventKind::LongTrip,
                    now - d(2),
                    now + d(3),
                    Some("我去云南了"),
                ),
                life(EventKind::Napping, now - d(3), now - d(3) + h(6), None),
                life(
                    EventKind::PregnancyScare,
                    now - d(4),
                    now - d(4) + h(1),
                    Some("我验出两条杠"),
                ),
            ],
            life_choices: vec![choice(
                "declined",
                now - d(5),
                Some("我们先分开一阵子好吗"),
                None,
            )],
            ..Default::default()
        });
        let d = data(&p);
        assert_eq!(d["life_events"].as_array().unwrap().len(), 4);
        assert_eq!(d["life_events"][0]["label"], "在看书");
        assert_eq!(
            d["life_events"][0]["when"],
            "不到 1 小时前开始，约 2 小时后结束"
        );
        assert!(d["life_events"][0].get("outcome").is_none());
        assert_eq!(d["life_events"][1]["category"], "trip");
        assert_eq!(d["life_events"][2]["when"], "3 天前开始，持续 6 小时");
        assert!(d["life_events"][2].get("told").is_none());
        assert_eq!(d["life_events"][3]["outcome"], "虚惊一场");
        assert_eq!(d["current_background"]["label"], "长途旅游");
        assert_eq!(d["current_background"]["told"], "我去云南了");
        assert_eq!(d["life_choices"][0]["when"], "5 天前");
        assert_eq!(d["life_choices"][0]["outcome"], "用户不同意分开");
        assert_eq!(d["life_choices"][0]["asked"], "我们先分开一阵子好吗");
    }

    #[test]
    fn payload_without_life_inputs() {
        let p = payload_with(&StoryEvidence::default());
        let d = data(&p);
        assert_eq!(d["life_events"], serde_json::json!([]));
        assert!(d["current_background"].is_null());
        assert_eq!(d["life_choices"], serde_json::json!([]));
        assert!(
            p.contains("life_events 与 life_choices 是引擎记录的"),
            "rule 8"
        );
    }

    #[test]
    fn the_story_payload_carries_friths() {
        let without = payload_with(&StoryEvidence::default());
        assert!(!without.contains("friths"), "{without}");
        let p = payload_with(&StoryEvidence {
            friths: vec![("云\"儿".into(), "若岚是云的姐姐".into())],
            ..Default::default()
        });
        assert_eq!(
            data(&p)["persona"]["friths"],
            serde_json::json!([{"name": "云\"儿", "content": "若岚是云的姐姐"}])
        );
        assert!(p.contains("10) persona.friths "), "{p}");
    }

    #[test]
    fn incident_under_way_is_not_the_background() {
        let now = fixed_now();
        let p = payload_with(&StoryEvidence {
            life_events: vec![life(
                EventKind::Reading,
                now - chrono::Duration::minutes(30),
                now + chrono::Duration::hours(2),
                None,
            )],
            ..Default::default()
        });
        let d = data(&p);
        assert!(d["current_background"].is_null());
        assert!(d["life_events"][0]["when"]
            .as_str()
            .unwrap()
            .ends_with("后结束"));
    }

    /// Spec 2026-11-24-period-cycle-design.md §7 ("Not the world system").
    #[test]
    fn a_period_is_no_background_to_the_story() {
        let now = fixed_now();
        let (h, d) = (chrono::Duration::hours, chrono::Duration::days);
        let period = || life(EventKind::Period, now - h(5), now + d(2), None);
        let p = payload_with(&StoryEvidence {
            life_events: vec![
                period(),
                life(EventKind::LongTrip, now - d(2), now + d(3), None),
            ],
            ..Default::default()
        });
        assert_eq!(data(&p)["current_background"]["label"], "长途旅游");
        let p = payload_with(&StoryEvidence {
            life_events: vec![period()],
            ..Default::default()
        });
        let d = data(&p);
        assert!(d["current_background"].is_null());
        assert_eq!(d["life_events"][0]["label"], "月经中");
    }

    #[test]
    fn life_choice_outcomes() {
        let now = fixed_now();
        let h = chrono::Duration::hours;
        let p = payload_with(&StoryEvidence {
            life_choices: vec![
                choice("pending", now - h(1), Some("a"), None),
                choice("pending", now - h(30), Some("b"), None),
                choice("accepted", now - h(40), Some("c"), Some(12)),
                choice("accepted", now - h(50), Some("d"), None),
                choice("declined", now - h(60), None, None),
                choice("ignored", now - h(70), Some("f"), None),
            ],
            ..Default::default()
        });
        let d = data(&p);
        let outcomes: Vec<_> = d["life_choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["outcome"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            outcomes,
            vec![
                "还在等用户答复",
                "用户一直没有答复，这件事不了了之",
                "用户同意了，两人说好暂时分开 12 小时",
                "用户同意了，两人说好暂时分开",
                "用户不同意分开",
                "用户没有回应这个请求，接着说了别的，两人为此闹得不愉快",
            ]
        );
        assert!(d["life_choices"][4].get("asked").is_none());
        assert_eq!(d["life_choices"][0]["label"], "角色提出想先分开一阵子");
    }

    /// One life choice of `kind` asked `now - 2h` ago.
    fn choice_of(kind: &str, status: &str) -> StoryLifeChoice {
        let mut c = choice(status, fixed_now() - chrono::Duration::hours(2), None, None);
        c.choice.kind = kind.into();
        c
    }

    #[test]
    fn status_choices_read_as_their_own_kind() {
        // (kind, label, accepted, declined, ignored)
        let table = [
            (
                "confess",
                "角色向用户告白",
                "用户答应了告白",
                "用户拒绝了告白",
                "用户没有正面回应告白，接着说了别的",
            ),
            (
                "partner_up",
                "角色提出和用户结成伙伴",
                "用户答应了，两人成了伙伴",
                "用户没有答应，两人只是同事",
                "用户没有正面回应，接着说了别的",
            ),
            (
                "propose",
                "角色向用户求婚",
                "用户答应了，两人订婚了",
                "用户拒绝了求婚",
                "用户没有正面回应求婚，接着说了别的",
            ),
            (
                "break_up",
                "角色提出分手",
                "用户同意了，两人分手了",
                "用户不同意分手，两人还在冷战",
                "用户没有正面回应，接着说了别的",
            ),
        ];
        for (kind, label, accepted, declined, ignored) in table {
            for (status, want) in [
                ("accepted", accepted),
                ("declined", declined),
                ("ignored", ignored),
                ("pending", "还在等用户答复"),
            ] {
                let v = life_choice_value(&choice_of(kind, status), fixed_now()).unwrap();
                assert_eq!(v["label"], label, "{kind} label");
                assert_eq!(v["outcome"], want, "{kind} {status}");
            }
            let mut expired = choice_of(kind, "pending");
            expired.choice.asked_at = fixed_now() - chrono::Duration::hours(30);
            let v = life_choice_value(&expired, fixed_now()).unwrap();
            assert_eq!(
                v["outcome"], "用户一直没有答复，这件事不了了之",
                "{kind} expired"
            );
        }
    }

    #[test]
    fn a_kind_the_director_does_not_read_gets_no_entry() {
        assert!(life_choice_value(&choice_of("sleep_together", "declined"), fixed_now()).is_none());
    }

    #[test]
    fn payload_affinity_carries_the_status_and_cold_war() {
        let affinity = |status: &str, cold_war: bool| StoryAffinity {
            warmth: 0.5,
            trust: 0.5,
            intrigue: 0.5,
            intimacy: 0.5,
            patience: 0.5,
            tension: 0.5,
            bond: 0.5,
            chemistry: 0.5,
            relationship_status: status.into(),
            cold_war,
        };
        let d = data(&payload_with(&StoryEvidence {
            affinity: Some(affinity("dating", true)),
            ..Default::default()
        }));
        assert_eq!(d["affinity_reference"]["relationship_status"], "dating");
        assert_eq!(d["affinity_reference"]["cold_war"], true);
        let d = data(&payload_with(&StoryEvidence {
            affinity: Some(affinity("none", false)),
            ..Default::default()
        }));
        assert_eq!(d["affinity_reference"]["relationship_status"], "none");
        assert_eq!(d["affinity_reference"]["cold_war"], false);
    }

    #[test]
    fn rule_9_ties_user_relationship_to_the_status() {
        let p = payload_with(&StoryEvidence::default());
        assert!(p.contains("user_relationship 不得与之矛盾"), "rule 9");
        // The rule names the keys the payload carries.
        assert!(p.contains("affinity_reference.relationship_status"));
        assert!(p.contains("affinity_reference.cold_war"));
        // `none` defers to the chat, never reads as undetermined.
        assert!(p.contains("none=引擎尚未记录，以聊天记录为准，"));
        assert!(!p.contains("未确定"));
    }

    fn proactive(content: &str, occasion: &str) -> eros_engine_store::chat::ProactiveInsert {
        eros_engine_store::chat::ProactiveInsert {
            id: Uuid::new_v4(),
            content: content.into(),
            generation_id: None,
            metadata: serde_json::json!({ "proactive": occasion }),
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    /// The path the life-event specs assumed: an event and an ask written
    /// the way the engine writes them reach the story director, and not as
    /// chat evidence.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn event_and_choice_reach_the_story_payload_not_the_chat_evidence(pool: sqlx::PgPool) {
        use eros_engine_store::events::{EventRepo, NewEvent};
        use eros_engine_store::life_choices::{LifeChoiceKind, LifeChoiceRepo};
        let owner = Uuid::new_v4();
        let genome: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Aria', 'sp', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let inst: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid, status) \
             VALUES ($1, $2, 'active') RETURNING id",
        )
        .bind(genome)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        // A user row she never answered: before, the event message paired with it.
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '在吗', now() - interval '30 minutes')",
        )
        .bind(session)
        .execute(&pool)
        .await
        .unwrap();

        let events = EventRepo { pool: &pool };
        let started = chrono::Utc::now();
        events
            .insert(
                &NewEvent {
                    instance_id: inst,
                    session_id: session,
                    event_key: "day:test",
                    kind: EventKind::BusinessTrip,
                    started_at: started,
                    ends_at: started + chrono::Duration::hours(24),
                },
                Some(&proactive("我刚到机场，要去外地出差一天", "event")),
            )
            .await
            .unwrap()
            .expect("the trip is written");
        let choices = LifeChoiceRepo { pool: &pool };
        let ask = choices
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(2),
                None,
                &proactive("我们先分开一阵子好吗", "life_choice"),
            )
            .await
            .unwrap()
            .expect("the ask is written");
        let sep_start = chrono::Utc::now();
        let separation = events
            .insert_preempting(&NewEvent {
                instance_id: inst,
                session_id: session,
                event_key: "life_choice:test",
                kind: EventKind::TakingSpace,
                started_at: sep_start,
                ends_at: sep_start + chrono::Duration::hours(12),
            })
            .await
            .unwrap();
        choices
            .resolve(ask.id, "accepted", chrono::Utc::now())
            .await
            .unwrap()
            .expect("the accept lands");
        choices.set_event(ask.id, separation.id).await.unwrap();

        let now = chrono::Utc::now();
        let evidence = load_evidence(&pool, owner, inst, 7, now).await.unwrap();
        let p = story_user_payload(
            now,
            &fixture_persona(),
            &fixture_row(true),
            &evidence,
            Some("现代都市"),
        );
        let d = data(&p);
        let labels: Vec<_> = d["life_events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["label"].as_str().unwrap())
            .collect();
        assert!(labels.contains(&"出差") && labels.contains(&"说好暂时分开"));
        assert_eq!(d["current_background"]["label"], "出差");
        assert_eq!(
            d["current_background"]["told"],
            "我刚到机场，要去外地出差一天"
        );
        assert_eq!(
            d["life_choices"][0]["outcome"],
            "用户同意了，两人说好暂时分开 12 小时"
        );
        assert_eq!(d["life_choices"][0]["asked"], "我们先分开一阵子好吗");
        assert_eq!(d["recent_chat"], serde_json::json!([]));
    }

    #[test]
    fn story_response_format_shape() {
        let v = story_response_format();
        assert_eq!(v["type"], "json_schema");
        assert_eq!(v["json_schema"]["strict"], false);
        let required = v["json_schema"]["schema"]["required"].as_array().unwrap();
        for k in ["insight", "digest", "events"] {
            assert!(required.iter().any(|r| r == k));
        }
    }

    #[test]
    fn parse_story_output_clean_fenced_and_garbage() {
        let clean = r#"{"insight":{"occupation":"店主"},"digest":"d","events":[{"category":"work","content":"c"}]}"#;
        let out = parse_story_output(clean).expect("clean parses");
        assert_eq!(out.insight.occupation.as_deref(), Some("店主"));
        assert_eq!(out.events.len(), 1);
        let fenced = format!("好的：\n```json\n{clean}\n```");
        assert!(parse_story_output(&fenced).is_some());
        assert!(parse_story_output("nope").is_none());
        assert!(
            parse_story_output(r#"{"digest":"d"}"#).is_none(),
            "missing insight ⇒ None"
        );
        for shell in [
            r#"{"insight":{},"digest":"","events":[]}"#,
            r#"{"insight":{"city":null,"occupation":" ","interests":[]},"digest":"d"}"#,
        ] {
            assert!(parse_story_output(shell).is_none(), "{shell}");
        }
    }

    #[test]
    fn events_truncated_at_cap() {
        let events: Vec<String> = (0..10).map(|i| format!("e{i}")).collect();
        let json = serde_json::json!({
            "insight": {"city": "东京"},
            "digest": "d",
            "events": events.iter().map(|c| serde_json::json!({"category":"life","content":c})).collect::<Vec<_>>()
        });
        let out = parse_story_output(&json.to_string()).unwrap();
        let capped = cap_events(out.events, uuid::Uuid::nil());
        assert_eq!(capped.len(), STORY_EVENTS_CAP);
        assert_eq!(capped[0].content, "e0");
    }

    #[test]
    fn story_audit_user_is_distinct() {
        assert_eq!(STORY_AUDIT_USER, "11111111-1111-1111-1111-111111111113");
        assert_ne!(STORY_AUDIT_USER, crate::pipeline::world::WORLD_AUDIT_USER);
    }

    // NOTE: both integration tests below mock `world_stories_director` with an
    // EMPTY `events: []` array. The runner's `texts.is_empty()` guard in
    // `direct_story` then skips the embedding call entirely (mirrors world.rs's
    // `direct_world_persists_seed_and_digests_without_fragments`, which dodges
    // the embedding router the same way via empty script_fragments). `test_state`'s
    // default embedding router resolves to the built-in Voyage backend and is
    // kept but never invoked — `VoyageClient` has no `with_base_url` constructor
    // to mock against (only `new`), unlike `OpenRouterClient`, which does and is
    // wiremocked normally below.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_story_persists_full_round(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S','p','{\"backstory\":\"bs\"}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let inst: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        // direct_story now fetches WorldRepo::worldview_state, which JOINs
        // world_states — in production `ensure_states_for_enrollments` backfills
        // this row every tick before run_stories_scan runs (world.rs), so seed it
        // here too.
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) VALUES ($1, '{}', '{}')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2)")
            .bind(owner)
            .bind(inst)
            .execute(&pool)
            .await
            .unwrap();

        let reply = serde_json::json!({
            "insight": {"occupation": "咖啡店店主", "user_relationship": "暧昧升温"},
            "digest": "开店倒计时一周",
            "events": []
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-story", "model": "w/s",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_stories_director]\nmodel=\"w/s\"\nfilter_prompt=\"live\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_world_stories_director().unwrap();
        let repo = StoryRepo { pool: &pool };
        repo.ensure_insight_rows().await.unwrap();
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(8 * 3600),
                std::time::Duration::from_secs(1800),
                std::time::Duration::from_secs(72 * 3600),
                8,
            )
            .await
            .unwrap();
        let (i, o, token) = claimed[0];
        assert_eq!((i, o), (inst, owner));

        direct_story(&state, &resolved, inst, owner, token)
            .await
            .expect("round ok");

        let (occ, digest, version): (Option<String>, String, i32) = sqlx::query_as(
            "SELECT occupation, digest, insight_version FROM engine.persona_story_insights \
             WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(occ.as_deref(), Some("咖啡店店主"));
        assert_eq!(digest, "开店倒计时一周");
        assert_eq!(version, 2);
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.persona_story_memories WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "empty events ⇒ no memory rows");

        let model: Option<String> = sqlx::query_scalar(
            "SELECT model FROM engine.llm_generations WHERE task = 'world_stories_director'",
        )
        .fetch_one(&pool)
        .await
        .expect("the sweeper must record its generation");
        assert!(model.is_some());
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.3: an owner without a worldview row is
    /// claimed by the stories scan and its round runs on the world the
    /// persona's card names.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_owner_without_a_worldview_is_storied(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S','p','{\"setting\":[\"fantasy\",\"dream\"]}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let inst: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) VALUES ($1, '{}', '{}')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2)")
            .bind(owner)
            .bind(inst)
            .execute(&pool)
            .await
            .unwrap();

        let reply = serde_json::json!({
            "insight": {"occupation": "游吟诗人"},
            "digest": "在集市上卖唱",
            "events": []
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-story", "model": "w/s",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_stories_director]\nmodel=\"w/s\"\nfilter_prompt=\"live\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let resolved = state.model_config.resolve_world_stories_director().unwrap();

        assert_eq!(run_stories_scan(&state, &resolved).await.unwrap(), 1);

        let reqs = mock.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
        let p = body["messages"][1]["content"].as_str().unwrap();
        let d = data(p);
        assert!(d.get("worldview").is_none(), "{p}");
        assert_eq!(d["persona"]["world"], "奇幻 + 梦境，什么都可能发生");
        assert!(
            p.contains("7) 一切生活设定（职业、居所、日常事件）必须发生在 persona 的 world 里，没有 world 就发生在现代，不得引入与其冲突的元素。8) "),
            "{p}"
        );
        let (occ, digest): (Option<String>, String) = sqlx::query_as(
            "SELECT occupation, digest FROM engine.persona_story_insights WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(occ.as_deref(), Some("游吟诗人"));
        assert_eq!(digest, "在集市上卖唱");
    }

    /// Rounds done, digest, failures in a row and generations after two ticks
    /// on `replies`.
    async fn two_ticks(
        pool: &sqlx::PgPool,
        fallbacks: &[&str],
        replies: &[(&str, &str)],
    ) -> (usize, String, i32, Vec<String>) {
        use crate::pipeline::world::tests::{director_state, enrolled_persona, generations};
        let (_, inst) = enrolled_persona(pool).await;
        let (state, _mock) = director_state(pool, STORY_TASK, fallbacks, replies).await;
        let resolved = state.model_config.resolve_world_stories_director().unwrap();
        let mut done = 0;
        for _ in 0..2 {
            done += run_stories_scan(&state, &resolved).await.unwrap();
        }
        let (digest, failed) = sqlx::query_as(
            "SELECT digest, failed_rounds FROM engine.persona_story_insights \
             WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(pool)
        .await
        .unwrap();
        (done, digest, failed, generations(pool, STORY_TASK).await)
    }

    /// The personas of a batch side by side, and with no `world_states` row
    /// yet: the scan runs apart from the world sweeper that writes it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_claimed_batch_of_stories_runs_side_by_side(pool: sqlx::PgPool) {
        use crate::pipeline::world::tests::{
            director_state, enrolled_persona, slow_director, DIRECTOR_DELAY,
        };
        let mut personas = Vec::new();
        for _ in 0..4 {
            personas.push(enrolled_persona(&pool).await.1);
        }
        let failing = personas[1];
        sqlx::query(
            "UPDATE engine.persona_genomes SET name = '坏' \
             WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
        )
        .bind(failing)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("DELETE FROM engine.world_states")
            .execute(&pool)
            .await
            .unwrap();
        let (mut state, _unused) = director_state(&pool, STORY_TASK, &[], &[]).await;
        let _mock = slow_director(&mut state, GOOD_STORY).await;
        let resolved = state.model_config.resolve_world_stories_director().unwrap();
        let started = std::time::Instant::now();
        assert_eq!(run_stories_scan(&state, &resolved).await.unwrap(), 3);
        assert!(started.elapsed() < DIRECTOR_DELAY * 2);
        let failed: Vec<(Uuid, i32)> = sqlx::query_as(
            "SELECT instance_id, failed_rounds FROM engine.persona_story_insights \
             WHERE failed_rounds > 0 OR claimed_at IS NOT NULL OR last_run_at IS NULL",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(failed, [(failing, 1)]);
    }

    const GOOD_STORY: &str = r#"{"insight": {"city": "东京"}, "digest": "近况", "events": []}"#;

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_story_reply_that_does_not_parse_goes_to_the_fallback(pool: sqlx::PgPool) {
        let replies = [("a/m", "not json"), ("b/m", GOOD_STORY)];
        assert_eq!(
            two_ticks(&pool, &["b/m"], &replies).await,
            (1, "近况".into(), 0, vec!["a/m".into(), "b/m".into()])
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_story_round_that_fails_twice_waits(pool: sqlx::PgPool) {
        let replies = [("a/m", "not json"), ("b/m", "not json")];
        assert_eq!(
            two_ticks(&pool, &["b/m"], &replies).await,
            (0, String::new(), 1, vec!["a/m".into(), "b/m".into()])
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_story_without_a_fallback_costs_one_call(pool: sqlx::PgPool) {
        assert_eq!(
            two_ticks(&pool, &[], &[("a/m", "not json")]).await,
            (0, String::new(), 1, vec!["a/m".into()])
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_story_parse_failure_writes_nothing(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S','p','{\"backstory\":\"bs\"}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let inst: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        // direct_story now fetches WorldRepo::worldview_state, which JOINs
        // world_states — in production `ensure_states_for_enrollments` backfills
        // this row every tick before run_stories_scan runs (world.rs), so seed it
        // here too.
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) VALUES ($1, '{}', '{}')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2)")
            .bind(owner)
            .bind(inst)
            .execute(&pool)
            .await
            .unwrap();

        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-story-bad", "model": "w/s",
                "choices": [{"message": {"content": "这不是 JSON"}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_stories_director]\nmodel=\"w/s\"\nfilter_prompt=\"live\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_world_stories_director().unwrap();
        let repo = StoryRepo { pool: &pool };
        repo.ensure_insight_rows().await.unwrap();
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(8 * 3600),
                std::time::Duration::from_secs(1800),
                std::time::Duration::from_secs(72 * 3600),
                8,
            )
            .await
            .unwrap();
        let (i, o, token) = claimed[0];
        assert_eq!((i, o), (inst, owner));

        let err = direct_story(&state, &resolved, inst, owner, token)
            .await
            .unwrap_err();
        assert!(err.contains("did not parse"));

        let (digest, version): (String, i32) = sqlx::query_as(
            "SELECT digest, insight_version FROM engine.persona_story_insights \
             WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(digest, "", "nothing persisted ⇒ digest still blank");
        assert_eq!(version, 1, "insight_version stays 1 on parse failure");

        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.persona_story_events WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 0);
        let memories: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.persona_story_memories WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(memories, 0);
    }
}
