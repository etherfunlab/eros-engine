// SPDX-License-Identifier: AGPL-3.0-only
//! The scene director (`[tasks.pde_scene]`) and the scene secretary
//! (`[tasks.scene_extraction]`): two tasks that keep where she is (spec
//! 2026-12-03-scene-director-and-secretary-design.md). [`direct`] asks the
//! director, beside the judge, where she is in this turn and [`settle`] picks
//! and records the answer by the judge's verdict; [`keep_place`] writes that
//! scene to the scene state before the turn's `final` frame; [`note`] asks the
//! secretary, after the turn, where she is now, and its place replaces the
//! turn's own. [`before`] reads the scene state once at a turn's start, and
//! [`keep_outfit`] writes her picture's outfit to it at the picture entrance
//! (spec 2026-12-04-turn-facts-and-scene-state-design.md §6.2–§6.4).

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use eros_engine_core::events::{Setting, Worlds};
use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::types::ActionResponse;
use eros_engine_llm::failure::{AttemptFailure, GatewayError, GatewayKind};
use eros_engine_llm::model_config::{ResolvedScene, SCENE_DIRECTOR_TASK, SCENE_SECRETARY_TASK};
use eros_engine_store::scene::{SceneEventInsert, SceneEventRepo, ROLE_DIRECTOR, ROLE_SECRETARY};
use eros_engine_store::scene_state::{OutfitWrite, SceneBefore, SceneStateRepo, StoredPlace};

use super::stream::{sanitize_inner_state, scene_task_state, split_failures};
use crate::prompt::{
    meta_i32, meta_str, persona_local_time, persona_traits, span_text, NowContext,
};
use crate::state::AppState;

/// The body a payload writes for a section that has nothing.
const NONE: &str = "（无）";

// ── The payloads ─────────────────────────────────────────────────────────

/// `[角色]`: her name, gender and age as the judge's `[角色人格]` head line
/// gives them, then the world her card names (spec 2026-12-03-scene-director-
/// and-secretary-design.md §4.3): 「Mia，女，24岁；世界：奇幻」. A part the
/// card lacks is left out, and so is a setting that is no world the engine
/// knows (spec 2026-12-09-card-v1-6-1-design.md §7.1; spec 2026-12-10-break-
/// up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
/// §6.1). Several worlds follow one `世界：` ([`world_line`]). Pure.
pub(crate) fn role_line(persona: &CompanionPersona) -> String {
    let mut who = Vec::new();
    let name = persona.genome.name.trim();
    if !name.is_empty() {
        who.push(name.to_string());
    }
    if let Some(gender) = present(meta_str(persona, "gender")) {
        who.push(gender.to_string());
    }
    if let Some(age) = meta_i32(persona, "age") {
        who.push(format!("{age}岁"));
    }
    let world = world_line(&persona.genome.art_metadata).map(|line| format!("世界：{line}"));
    [Some(who.join("，")).filter(|w| !w.is_empty()), world]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("；")
}

/// The worlds a card's `art_metadata` names as one readable line (spec
/// 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-
/// four-keys-design.md §2.3, §3.1): a world's own text, or the texts of
/// several in the card's order, joined by ` + `. `None` for a card that names
/// no world the engine knows. Read by [`role_line`] after `世界：` and by the
/// World system as a character's `world`. Pure.
pub(crate) fn world_line(art_metadata: &serde_json::Value) -> Option<String> {
    let worlds = Worlds::from_card(art_metadata.get("setting"))?;
    Some(
        worlds
            .members()
            .iter()
            .map(|s| world_text(*s))
            .collect::<Vec<_>>()
            .join(" + "),
    )
}

/// What the scene line calls a world (spec 2026-12-10-one-pass-over-the-
/// worlds-the-nature-class-world-rules-four-give-items-and-two-life-events-
/// design.md §3, §4.2).
fn world_text(setting: Setting) -> &'static str {
    match setting {
        Setting::Modern => "现代",
        Setting::Fantasy => "奇幻",
        Setting::Cyberpunk => "赛博朋克",
        Setting::Wasteland => "末日废土",
        Setting::Steampunk => "蒸汽朋克",
        Setting::Digital => "电子未来，人人都是活在数据里的数字生命",
        Setting::MonsterTrainer => "精灵训练师",
        Setting::Ancient => "古代",
        Setting::Medieval => "中世纪",
        Setting::Renaissance => "文艺复兴",
        Setting::AgeOfDiscovery => "大航海时代",
        Setting::IndustrialRevolution => "工业革命",
        Setting::Mmorpg => "网游里的冒险世界",
        Setting::Steppe => "草原上的游牧人家，逐水草而居",
        Setting::AncientRome => "古罗马",
        Setting::AncientGreece => "古希腊",
        Setting::AncientEgypt => "古埃及",
        Setting::Paleolithic => "旧石器时代",
        Setting::Shang => "酒池肉林的商朝",
        Setting::Space => "外星人与武士同在的宇宙时代",
        Setting::CommunistUtopia => "共产主义大同世界",
        Setting::Dream => "梦境，什么都可能发生",
        Setting::WartimeSpy => "二战到冷战年代的特工世界",
        Setting::Unclothed => "没有衣服存在的纪元",
        Setting::BattleMaidens => "美斗士的大陆，斗士们不怕裸体",
        Setting::WizardSchool => "巫师与魔法学校的世界，魔法藏在寻常人看不见的地方",
        Setting::Technocracy => "理工至上，人人崇尚科学与数学，工程师与科学家说了算",
        Setting::Upheaval => "礼崩乐坏、新旧时代交替的动荡年代",
        Setting::Rebuilding => "战争刚结束、百废待兴的新时代",
        Setting::AlienArrival => "外星文明的舰队正在驶来，人类活在倒计时里",
        Setting::DawnOfCreation => "天地初开、万物刚被创造的时代",
        Setting::DrownedWorld => "陆地全部沉没，人类在海上漂流求生",
        Setting::UncannyPowers => "有人身怀奇异能力，在暗中对决的世界",
        Setting::Artists => "人人都是艺术家的世界",
        Setting::Philosophers => "人人都是哲学家的世界",
        Setting::Economists => "人人都是经济学家的世界",
        Setting::DarkAge => "文明衰落、蒙昧笼罩的黑暗时代",
        Setting::EternalNight => "太阳不再升起的永夜",
        Setting::EternalDay => "太阳永不落下的永昼",
        Setting::Frozen => "冰封的世界，人类在冰雪里求生",
        Setting::Rainforest => "雨林深处的部落生活",
        Setting::Harmony => "大同世界，天下为公，讲信修睦",
        Setting::Outbreak => "病毒爆发、丧尸横行的世界，人人都极爱干净",
        Setting::SurvivalCrisis => "人类濒临灭绝，繁衍被看得高于一切",
        Setting::BodyCult => "崇尚烟酒、草药与健身的城邦，人人自恋，乐于展示裸体，讲究妆容与体面，衣袍之下却是敞开的",
        Setting::LastTrain => "末日后的废土上，全人类都活在一列不停的列车里",
        Setting::BoomYears => "经济腾飞的年代，人人爱钱，霓虹与 city pop 的都市",
        Setting::ArabianNights => "《一千零一夜》里的哈里发黄金时代",
        Setting::GreatDepression => "大萧条的年代，百业凋敝",
        Setting::CrimeCity => "犯罪率高的城市，人人爱冒险，也爱偷东西",
        Setting::BeastfolkTown => "人与兽人混居的市井小城，日子邋遢散漫",
        Setting::NinjaVillage => "忍者的隐里",
        Setting::FairyTale => "童话世界，公主、城堡与会说话的动物",
        Setting::Vikings => "维京海盗的时代",
        Setting::Vedic => "吠陀时代",
        Setting::Mesopotamia => "两河流域的美索不达米亚",
        Setting::DinosaurAge => "恐龙横行的时代",
        Setting::Atlantis => "亚特兰蒂斯，人人耽于享受：泡汤、按摩、桑拿、美酒、烟草与药草，没有武器，爱穿漂亮衣服，爱照镜子",
        Setting::SlaveFeudal => "奴隶制的封建社会，主人与奴隶界限分明",
        Setting::SilkRoad => "西域丝绸之路上的驼队与绿洲城邦",
        Setting::Mesoamerica => "玛雅、阿兹特克的古文明城邦",
        Setting::LandOfTheDead => "亡灵的国度，逝者在节日里与家人团聚",
        Setting::Atompunk => "原子朋克",
        Setting::DeepSpace => "人类在太空航行与定居的时代：深空飞船、星际舰队与月球基地",
        Setting::MechaWar => "人类驾驶巨型人形兵器迎击来敌的时代，从地球的要塞都市打到太空殖民地",
        Setting::Nature => "大自然里的乡野人家，靠耕种、放牧、渔猎与山林为生",
        Setting::Seaside => "海边与海岛的渔村，靠打渔与大海为生",
        Setting::RemoteIsland => "与世隔绝的小岛",
        Setting::WildWest => "西部牛仔的年代",
        Setting::PoliceState => "警察国家，处处有人盯着",
        Setting::PenguinRule => "企鹅统治人类的世界",
        Setting::TimeCurrency => "时间就是货币的世界，寿命可以买卖",
        Setting::Drinkers => "人人爱喝酒、味觉灵敏的世界",
        Setting::ErosFirst => "性爱至上的世界，人人把欢爱看作头等大事",
        Setting::NoUnderwear => "没有人穿内衣的世界",
        Setting::NoOuterwear => "没有人穿外衣的世界，只穿内衣、泳装、浴袍、浴巾和性感睡衣",
        Setting::LeafClothes => "只能用树叶当衣服的世界",
        Setting::NoFirearms => "没有热兵器的世界",
        Setting::AlwaysRaining => "雨下个不停的世界",
        Setting::NoToilets => "没有厕所的世界",
        Setting::Undersea => "海底的水世界，人们生活在水下",
        Setting::NoContraception => "没有避孕措施的世界",
        Setting::Jianghu => "江湖，人人讲义气",
        Setting::VideoGame => "电子游戏里的世界",
    }
}

/// The stored place as `[上次所在]` reads it (spec 2026-12-03-scene-director-
/// and-secretary-design.md §4.3): 「{place}（{age}前）」, the age in whole
/// minutes under an hour and in the reply prompt's span wording from there.
/// Pure.
pub(crate) fn note_line(place: &StoredPlace) -> String {
    let age = if place.seconds_ago < 3600 {
        format!("{} 分钟", place.seconds_ago.max(0) / 60)
    } else {
        span_text(chrono::Duration::seconds(place.seconds_ago))
    };
    format!("{}（{age}前）", place.place)
}

/// What the director reads (spec 2026-12-03-scene-director-and-secretary-
/// design.md §4.3). An empty `last_scene`, `transcript` or `latest` is
/// written as `（无）`; an empty `current_state`, `just_now` or `action` drops
/// its section.
#[derive(Debug, Clone, Default)]
pub(crate) struct DirectorRequest {
    pub role: String,
    pub last_scene: String,
    pub current_state: String,
    pub just_now: String,
    pub time: String,
    pub action: String,
    pub transcript: String,
    pub latest: String,
}

impl DirectorRequest {
    /// The director's user message: each section as the composer's payload
    /// writes its own (`[label]`, a newline, the body), a blank line between.
    pub(crate) fn payload(&self) -> String {
        render(&[
            ("角色", &self.role, Section::Always),
            ("上次所在", &self.last_scene, Section::Always),
            ("此刻状态", &self.current_state, Section::WhenPresent),
            ("刚才", &self.just_now, Section::WhenPresent),
            ("此刻时间", &self.time, Section::Always),
            ("用户动作", &self.action, Section::WhenPresent),
            ("最近对话", &self.transcript, Section::Always),
            ("用户最新消息", &self.latest, Section::Always),
        ])
    }

    /// The request's sections as sent, each under its field's name, the empty
    /// string for `（无）` or an absent section.
    pub(crate) fn audit(&self) -> serde_json::Value {
        serde_json::json!({
            "role": kept(&self.role),
            "last_scene": kept(&self.last_scene),
            "current_state": kept(&self.current_state),
            "just_now": kept(&self.just_now),
            "time": kept(&self.time),
            "action": kept(&self.action),
            "transcript": kept(&self.transcript),
            "latest": kept(&self.latest),
        })
    }
}

/// What the secretary reads (spec 2026-12-03-scene-director-and-secretary-
/// design.md §6.3). An empty `last_scene`, `scene`, `user` or `reply` is
/// written as `（无）`; an empty `current_state` drops its section.
#[derive(Debug, Clone, Default)]
pub(crate) struct SecretaryRequest {
    pub role: String,
    pub last_scene: String,
    pub scene: String,
    pub current_state: String,
    pub time: String,
    pub user: String,
    pub reply: String,
}

impl SecretaryRequest {
    /// The secretary's user message, written as [`DirectorRequest::payload`].
    pub(crate) fn payload(&self) -> String {
        render(&[
            ("角色", &self.role, Section::Always),
            ("上次所在", &self.last_scene, Section::Always),
            ("本轮场景", &self.scene, Section::Always),
            ("此刻状态", &self.current_state, Section::WhenPresent),
            ("此刻时间", &self.time, Section::Always),
            ("用户消息", &self.user, Section::Always),
            ("她的回复", &self.reply, Section::Always),
        ])
    }

    /// The request's sections as sent, as [`DirectorRequest::audit`].
    pub(crate) fn audit(&self) -> serde_json::Value {
        serde_json::json!({
            "role": kept(&self.role),
            "last_scene": kept(&self.last_scene),
            "scene": kept(&self.scene),
            "current_state": kept(&self.current_state),
            "time": kept(&self.time),
            "user": kept(&self.user),
            "reply": kept(&self.reply),
        })
    }
}

/// Whether a payload section with an empty body is written as `（无）` or
/// dropped.
#[derive(Clone, Copy)]
enum Section {
    Always,
    WhenPresent,
}

/// `[label]\n{body}` for each section, a blank line between. A blank body is
/// `（无）` for [`Section::Always`] and no section for [`Section::WhenPresent`].
fn render(sections: &[(&str, &str, Section)]) -> String {
    sections
        .iter()
        .filter_map(|(label, body, section)| match (kept(body), section) {
            ("", Section::WhenPresent) => None,
            ("", Section::Always) => Some(format!("[{label}]\n{NONE}")),
            (body, _) => Some(format!("[{label}]\n{body}")),
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The body as the payload sends it: the text as given, the empty string when
/// it is blank.
fn kept(body: &str) -> &str {
    if body.trim().is_empty() {
        ""
    } else {
        body
    }
}

/// A trimmed, non-blank string, else `None`.
fn present(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

// ── The answers ──────────────────────────────────────────────────────────

/// The director's JSON: where she is as the turn begins, and where an
/// accepted action takes her.
#[derive(Deserialize)]
struct Direction {
    now: Option<String>,
    after: Option<String>,
}

/// The director's answer as `(now, after)`: each field sanitized as the
/// judge's prose is, read leniently from prose around the JSON. An empty `now`
/// is no answer; an empty `after` is `None` (spec 2026-12-03-scene-director-
/// and-secretary-design.md §4.4). Pure.
pub(crate) fn parse_direction(raw: &str) -> Option<(String, Option<String>)> {
    let direction: Direction = super::parse_llm_json(raw)?;
    let now = sanitize_inner_state(&direction.now?);
    if now.is_empty() {
        return None;
    }
    let after = direction
        .after
        .map(|a| sanitize_inner_state(&a))
        .filter(|a| !a.is_empty());
    Some((now, after))
}

/// What the director's answer gives the turn.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TurnScene {
    /// Where she is in this turn: `此刻所在`.
    Here(String),
    /// Where she was as the turn began, on a turn that starts a together
    /// event without an `after`: the reply's `刚才所在` (spec 2026-12-07-
    /// together-turn-without-after-design.md §4.2).
    Before(String),
}

/// The turn's scene: `after` when the plan's action response is an accept and
/// `after` is not empty, otherwise `now`; with the word for which one
/// (`"after"` or `"now"`). Pure (spec 2026-12-03-scene-director-and-secretary-
/// design.md §4.4). A turn that starts a together event (`starts`) and has no
/// `after` has no scene, `now` being where she was before the action; its
/// word is `"before"` (spec 2026-12-07-together-turn-without-after-design.md
/// §4.2).
pub(crate) fn chosen<'a>(
    now: &'a str,
    after: Option<&'a str>,
    response: Option<ActionResponse>,
    starts: bool,
) -> (Option<&'a str>, &'static str) {
    match (response, after.filter(|a| !a.is_empty())) {
        (Some(ActionResponse::Accept), Some(after)) => (Some(after), "after"),
        (Some(ActionResponse::Accept), None) if starts => (None, "before"),
        _ => (Some(now), "now"),
    }
}

// ── The chain ────────────────────────────────────────────────────────────

/// How long a chain may take.
enum Budget {
    /// One deadline from the first attempt's start for the whole chain; its
    /// expiry ends the chain.
    Whole(Duration),
    /// A limit per attempt; its expiry moves on to the next model.
    PerAttempt(Duration),
}

/// What a chain concluded: the answer `parse` took (`None` when no model gave
/// one), the generation id of the answering attempt or else of the last
/// attempt that answered, and the failed attempts.
struct Chain<T> {
    answer: Option<T>,
    generation_id: Option<String>,
    failures: Vec<AttemptFailure>,
}

/// Ask `task` the `payload`, one attempt per model down `[model] + fallback`:
/// a transport error or a timeout is recorded as a failure and moves on
/// (`budget` says whether a timeout ends the chain), and so does an answer
/// `parse` does not take. Each answered attempt is recorded in
/// `llm_generations`. Never fails: no answer is `answer: None`.
async fn run_chain<T>(
    state: &AppState,
    c: &ResolvedScene,
    task: &'static str,
    session_id: Uuid,
    payload: &str,
    budget: Budget,
    parse: impl Fn(&str) -> Option<T>,
) -> Chain<T> {
    use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
    let started = tokio::time::Instant::now();
    let mut failures = Vec::new();
    let mut generation_id: Option<String> = None;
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
                    content: payload.to_string(),
                },
            ],
            temperature: c.temperature as f32,
            max_tokens: c.max_tokens,
            sampling: c.sampling,
            task: Some(task.into()),
            ..Default::default()
        };
        let (limit, deadline) = match budget {
            Budget::Whole(total) => (total, started + total),
            Budget::PerAttempt(each) => (each, tokio::time::Instant::now() + each),
        };
        let resp = match tokio::time::timeout_at(deadline, state.openrouter.execute(req)).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                tracing::warn!(task, model = %model_id, error = %e, "scene: model error; next");
                failures.push(AttemptFailure::from_llm_error(task, model_id, &e));
                continue;
            }
            Err(_) => {
                tracing::warn!(task, model = %model_id, "scene: timeout");
                failures.push(AttemptFailure::Gateway(GatewayError {
                    task: task.to_string(),
                    model: Some(model_id.clone()),
                    kind: GatewayKind::TotalTimeout,
                    message: format!("{task} timeout after {}s", limit.as_secs()),
                }));
                match budget {
                    Budget::Whole(_) => break,
                    Budget::PerAttempt(_) => continue,
                }
            }
        };
        generation_id = super::record_generation(
            &state.pool,
            super::GenerationRecord {
                task,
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
        if let Some(answer) = parse(&resp.reply) {
            return Chain {
                answer: Some(answer),
                generation_id,
                failures,
            };
        }
        tracing::warn!(task, model = %model_id, "scene: no usable answer; next");
    }
    Chain {
        answer: None,
        generation_id,
        failures,
    }
}

// ── The director ─────────────────────────────────────────────────────────

/// The turn's inputs to the director that the persona does not give (spec
/// 2026-12-03-scene-director-and-secretary-design.md §4.3): `[此刻状态]`,
/// `[刚才]`, `[用户动作]` (each `None` when the turn has none), the turn's
/// moment, the shared transcript and the user's message, and `[上次所在]`,
/// the place the scene state held before the turn, without a limit (spec
/// 2026-12-04-turn-facts-and-scene-state-design.md §6.4).
#[derive(Debug)]
pub(crate) struct DirectorAsk {
    pub current_state: Option<String>,
    pub just_now: Option<String>,
    pub now: NowContext,
    pub action: Option<String>,
    pub transcript: String,
    pub latest: String,
    pub stored_place: Option<StoredPlace>,
}

/// What [`direct`] concluded: the request as sent, the answer as
/// `(now, after)` (`None` when the chain or the deadline gave none), the
/// generation id and the failed attempts under the task name `pde_scene`.
#[derive(Debug)]
pub(crate) struct Directed {
    pub request: DirectorRequest,
    pub answer: Option<(String, Option<String>)>,
    pub generation_id: Option<String>,
    pub failures: Vec<AttemptFailure>,
}

/// Ask the director where she is in this turn. The whole chain runs under
/// `budget` (spec 2026-12-03-scene-director-and-secretary-design.md §4.2);
/// `[上次所在]` is the place the turn read before it started. Never fails: a
/// chain without an answer is `answer: None`.
pub(crate) async fn direct(
    state: &AppState,
    c: &ResolvedScene,
    persona: &CompanionPersona,
    session_id: Uuid,
    ask: DirectorAsk,
    budget: Duration,
) -> Directed {
    let started = tokio::time::Instant::now();
    let request = DirectorRequest {
        role: role_line(persona),
        last_scene: ask.stored_place.as_ref().map(note_line).unwrap_or_default(),
        current_state: ask.current_state.unwrap_or_default(),
        just_now: ask.just_now.unwrap_or_default(),
        time: persona_local_time(persona, &ask.now),
        action: ask.action.unwrap_or_default(),
        transcript: ask.transcript,
        latest: ask.latest,
    };
    let chain = run_chain(
        state,
        c,
        SCENE_DIRECTOR_TASK,
        session_id,
        &request.payload(),
        Budget::Whole(budget.saturating_sub(started.elapsed())),
        parse_direction,
    )
    .await;
    Directed {
        request,
        answer: chain.answer,
        generation_id: chain.generation_id,
        failures: chain.failures,
    }
}

/// Choose the turn's scene from the director's answer by the judge's verdict
/// and record the director's row, spawned and not awaited (spec
/// 2026-12-03-scene-director-and-secretary-design.md §4.4, §7.1). `starts`
/// is whether the turn starts a together event. Returns what the answer
/// gives the turn (`None` without an answer) and the failed attempts, for
/// the turn's `final` frame. The row's `payload` is the request with `now`,
/// `after` and `used` when the director answered; its `scene` is the turn's
/// scene, empty on a turn the answer leaves without one (spec 2026-12-07-
/// together-turn-without-after-design.md §4.3).
pub(crate) fn settle(
    state: &AppState,
    instance_id: Uuid,
    session_id: Uuid,
    message_id: Uuid,
    d: Directed,
    response: Option<ActionResponse>,
    starts: bool,
) -> (Option<TurnScene>, Vec<AttemptFailure>) {
    let Directed {
        request,
        answer,
        generation_id,
        failures,
    } = d;
    let mut payload = request.audit();
    let scene = answer.as_ref().map(|(now, after)| {
        let (scene, used) = chosen(now, after.as_deref(), response, starts);
        payload["now"] = now.as_str().into();
        payload["after"] = after.as_deref().unwrap_or_default().into();
        payload["used"] = used.into();
        match scene {
            Some(scene) => TurnScene::Here(scene.to_string()),
            None => TurnScene::Before(now.clone()),
        }
    });
    let (llm_attempts, gateway_errors) = split_failures(&failures);
    let pool = state.pool.clone();
    let row_scene = scene.as_ref().map(|scene| match scene {
        TurnScene::Here(scene) => scene.clone(),
        TurnScene::Before(_) => String::new(),
    });
    tokio::spawn(async move {
        write_row(
            &pool,
            None,
            SceneEventInsert {
                instance_id,
                session_id: Some(session_id),
                message_id: Some(message_id),
                role: ROLE_DIRECTOR,
                status: status_of(row_scene.is_some()),
                scene: row_scene.as_deref(),
                payload,
                generation_id: generation_id.as_deref(),
                llm_attempts,
                gateway_errors,
            },
        )
        .await;
    });
    (scene, failures)
}

// ── The secretary ────────────────────────────────────────────────────────

/// What the turn hands the post-process for the secretary: the turn's scene
/// (`None` when the director is off or gave none), the secretary's
/// `[本轮场景]`; the picture the user sent, whose preamble leads its
/// `[用户消息]` (spec 2026-12-04-turn-facts-and-scene-state-design.md §4.4);
/// and the place the scene state held before the turn, its `[上次所在]`: by
/// the time the secretary runs, the state may hold the turn's own scene
/// (§6.4).
#[derive(Debug, Clone)]
pub(crate) struct SecretaryTurn {
    pub scene: Option<String>,
    pub user_image: Option<crate::pipeline::turn::UserImage>,
    pub stored_place: Option<StoredPlace>,
    /// The pair's compatibility as the turn read it (`scope::pair_read`),
    /// which words a stored `fkk` in the secretary's `[此刻状态]`.
    pub romance_compatible: bool,
}

/// Ask the secretary where she is now that the turn is over, and record its
/// row, awaited (spec 2026-12-03-scene-director-and-secretary-design.md §6,
/// §7.1). One attempt per model, each under the `scene_extraction` deadline. `stored_place`
/// is the place before the turn, `turn_scene` the director's scene for the
/// turn, `user` the user's message with its action marker, `reply` her reply
/// (a picture's caption on a turn that sent only a picture), `now` the
/// turn's moment, and `romance_compatible` the turn's pair compatibility,
/// which words the user's `fkk` in `[此刻状态]`. An answer with a place
/// writes it to the scene state in the row's transaction, stamped by
/// `driving_message`: it replaces the turn's own scene, and a later turn's
/// place is left as it is (spec 2026-12-04-turn-facts-and-scene-state-
/// design.md §6.2). A chain without an answer writes its
/// row with no scene, and an answer of `（无）` an `ok` row with an empty one;
/// neither touches the stored place. The row is written only while the
/// session is live: an archive or an erasure that lands during the chain drops
/// it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn note(
    state: &AppState,
    c: &ResolvedScene,
    persona: &CompanionPersona,
    session_id: Uuid,
    driving_message: Uuid,
    stored_place: Option<&StoredPlace>,
    turn_scene: Option<&str>,
    user: &str,
    reply: &str,
    now: &NowContext,
    romance_compatible: bool,
) {
    let instance_id = persona.instance.id;
    let request = SecretaryRequest {
        role: role_line(persona),
        last_scene: stored_place.map(note_line).unwrap_or_default(),
        scene: turn_scene.unwrap_or_default().to_string(),
        current_state: events_state(state, persona, driving_message, now.now, romance_compatible)
            .await
            .unwrap_or_default(),
        time: persona_local_time(persona, now),
        user: user.to_string(),
        reply: reply.to_string(),
    };
    let chain = run_chain(
        state,
        c,
        SCENE_SECRETARY_TASK,
        session_id,
        &request.payload(),
        Budget::PerAttempt(state.model_config.deadline(SCENE_SECRETARY_TASK)),
        secretary_answer,
    )
    .await;
    let (llm_attempts, gateway_errors) = split_failures(&chain.failures);
    let place = chain.answer.as_deref().filter(|p| !p.is_empty());
    write_row(
        &state.pool,
        Some((session_id, place)),
        SceneEventInsert {
            instance_id,
            session_id: Some(session_id),
            message_id: Some(driving_message),
            role: ROLE_SECRETARY,
            status: status_of(chain.answer.is_some()),
            scene: chain.answer.as_deref(),
            payload: request.audit(),
            generation_id: chain.generation_id.as_deref(),
            llm_attempts,
            gateway_errors,
        },
    )
    .await;
}

/// The events under way at `now` as `scene_task_state` words them, the event
/// the user message `driving_message` placed included, its `fkk` by
/// `romance_compatible`. Fail-open: a failed read is warned and leaves the
/// section absent.
async fn events_state(
    state: &AppState,
    persona: &CompanionPersona,
    driving_message: Uuid,
    now: DateTime<Utc>,
    romance_compatible: bool,
) -> Option<String> {
    let current = eros_engine_store::events::EventRepo { pool: &state.pool }
        .current(
            persona.instance.id,
            None,
            now,
            persona_traits(persona).cycle_health(),
        )
        .await;
    match current {
        Ok(current) => scene_task_state(&current, Some(driving_message), romance_compatible),
        Err(e) => {
            tracing::warn!(instance = %persona.instance.id, error = %e, "scene: event read failed");
            None
        }
    }
}

// ── The scene state ──────────────────────────────────────────────────────

/// What the scene state held before a turn, read once at its start (spec
/// 2026-12-04-turn-facts-and-scene-state-design.md §6.3): the place and the
/// outfit of `instance_id` as of `driving_message`, the user message the turn
/// answers, `None` for a message she sends on her own, whose moment is `now`.
/// A failed read is warned and reads as nothing stored. A stored coat is off
/// once she has accepted an `ask_strip` or a `strip` since it was written
/// (spec 2026-12-28-together-events-as-a-cooldown-design.md §7).
pub(crate) async fn before(
    state: &AppState,
    instance_id: Uuid,
    driving_message: Option<Uuid>,
    now: DateTime<Utc>,
) -> SceneBefore {
    let repo = SceneStateRepo { pool: &state.pool };
    let mut before = match repo.before(instance_id, driving_message, now).await {
        Ok(before) => before,
        Err(e) => {
            tracing::warn!(instance = %instance_id, error = %e, "scene: state read failed");
            SceneBefore::default()
        }
    };
    if let Some(outfit) = before.outfit.as_mut() {
        if outfit.clothing == crate::prompt::COAT_LINE {
            match repo
                .stripped_since_outfit(instance_id, driving_message, now)
                .await
            {
                Ok(true) => outfit.clothing = "什么都没穿".into(),
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(instance = %instance_id, error = %e, "coat: strip read failed")
                }
            }
        }
    }
    before
}

/// Write the turn's scene to the scene state, once the reply is generated and
/// before the `final` frame, stamped by `driving_message` and only while
/// `session_id`, the instance's own 1:1 session, is live (spec 2026-12-04-
/// turn-facts-and-scene-state-design.md §6.2). Fail-open, bounded by
/// `AUDIT_WRITE_TIMEOUT`: a failed or stalled write is warned and the turn
/// goes on; a refused one (the session is not live, or a later turn holds the
/// place) is dropped at debug.
pub(crate) async fn keep_place(
    state: &AppState,
    session_id: Uuid,
    instance_id: Uuid,
    driving_message: Uuid,
    scene: &str,
) {
    let repo = SceneStateRepo { pool: &state.pool };
    let written = tokio::time::timeout(
        super::AUDIT_WRITE_TIMEOUT,
        repo.set_place_if_live(session_id, instance_id, scene, Some(driving_message)),
    )
    .await;
    match written {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => tracing::debug!(instance = %instance_id, "scene: place not written"),
        Ok(Err(e)) => {
            tracing::warn!(instance = %instance_id, error = %e, "scene: place write failed")
        }
        Err(_) => tracing::warn!(instance = %instance_id, "scene: place write timed out"),
    }
}

/// Write the outfit of her picture to the scene state, at the picture
/// entrance, stamped by `driving_message` (the clock for a picture that
/// answers no user message) and only while `session_id`, the instance's own
/// 1:1 session, is live (spec 2026-12-04-turn-facts-and-scene-state-design.md
/// §6.2). Fail-open, bounded by `AUDIT_WRITE_TIMEOUT`, as [`keep_place`].
pub(crate) async fn keep_outfit(
    state: &AppState,
    session_id: Uuid,
    instance_id: Uuid,
    outfit: &OutfitWrite<'_>,
    driving_message: Option<Uuid>,
) {
    let repo = SceneStateRepo { pool: &state.pool };
    let written = tokio::time::timeout(
        super::AUDIT_WRITE_TIMEOUT,
        repo.set_outfit_if_live(session_id, instance_id, outfit, driving_message),
    )
    .await;
    match written {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => tracing::debug!(instance = %instance_id, "scene: outfit not written"),
        Ok(Err(e)) => {
            tracing::warn!(instance = %instance_id, error = %e, "scene: outfit write failed")
        }
        Err(_) => tracing::warn!(instance = %instance_id, "scene: outfit write timed out"),
    }
}

/// The secretary's answer as its row keeps it: her place, the empty string
/// when it answered `（无）` (nothing to note, with or without closing full
/// stops; it writes no place), and `None` when the reply is
/// blank or only full stops once cleaned, which is no answer
/// (spec 2026-12-04-scene-no-note-and-place-line-design.md §4.1).
fn secretary_answer(raw: &str) -> Option<String> {
    let scene = sanitize_inner_state(raw);
    match scene.trim_end_matches(['。', '.']) {
        "" => None,
        "（无）" | "(无)" => Some(String::new()),
        _ => Some(scene),
    }
}

/// A row's `status`: `ok` with an answer, else `exhausted`.
fn status_of(answered: bool) -> &'static str {
    if answered {
        "ok"
    } else {
        "exhausted"
    }
}

/// Fail-open row write, bounded by `AUDIT_WRITE_TIMEOUT` as every audit write
/// is: a failed or stalled insert is warned and dropped. With `live_session`
/// the row, and the place given beside it, is written only while that session
/// is live (`SceneEventRepo::record_if_live`); a refused write is dropped at
/// debug.
async fn write_row(
    pool: &sqlx::PgPool,
    live_session: Option<(Uuid, Option<&str>)>,
    row: SceneEventInsert<'_>,
) {
    let role = row.role;
    let repo = SceneEventRepo { pool };
    let written = tokio::time::timeout(super::AUDIT_WRITE_TIMEOUT, async {
        match live_session {
            Some((session, place)) => repo.record_if_live(session, row, place).await,
            None => repo.record(row).await.map(Some),
        }
    })
    .await;
    match written {
        Ok(Ok(Some(_))) => {}
        Ok(Ok(None)) => tracing::debug!(role, "scene: row dropped, its session is not live"),
        Ok(Err(e)) => tracing::warn!(role, error = %e, "scene: row write failed"),
        Err(_) => tracing::warn!(role, "scene: row write timed out"),
    }
}

/// Scene state rows for the tests of every module, each fact written and
/// stamped at the instant given, as by a turn whose message was sent then.
#[cfg(test)]
pub(crate) mod test_support {
    use chrono::{DateTime, Utc};
    use uuid::Uuid;

    /// Her place in `instance`'s scene state, written at `at`.
    pub(crate) async fn seed_place(
        pool: &sqlx::PgPool,
        instance: Uuid,
        place: &str,
        at: DateTime<Utc>,
    ) {
        sqlx::query(
            "INSERT INTO engine.chat_scene_state (instance_id, place, place_at, place_turn_at) \
             VALUES ($1, $2, $3, $3) \
             ON CONFLICT (instance_id) DO UPDATE \
             SET place = EXCLUDED.place, place_at = EXCLUDED.place_at, \
                 place_turn_at = EXCLUDED.place_turn_at",
        )
        .bind(instance)
        .bind(place)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    }

    /// What a picture of hers at `at` leaves in `instance`'s scene state, by
    /// the outfit table of spec 2026-12-04-turn-facts-and-scene-state-
    /// design.md §6.2: a picture with `wear`, or with clothing not dressed by
    /// the engine, writes its outfit; any other leaves the outfit as it is
    /// ([`seed_outfit`] writes a start turn's).
    /// Seed a list of pictures oldest first.
    pub(crate) async fn seed_picture(
        pool: &sqlx::PgPool,
        instance: Uuid,
        clothing: &str,
        source: Option<&str>,
        wear: Option<&str>,
        at: DateTime<Utc>,
    ) {
        if wear.is_none() && (clothing.is_empty() || source == Some("engine")) {
            return;
        }
        seed_outfit(pool, instance, clothing, source, wear, at).await;
    }

    /// Her outfit in `instance`'s scene state, written at `at` whoever
    /// dressed her, as the picture of a together action's start turn writes
    /// it.
    pub(crate) async fn seed_outfit(
        pool: &sqlx::PgPool,
        instance: Uuid,
        clothing: &str,
        source: Option<&str>,
        wear: Option<&str>,
        at: DateTime<Utc>,
    ) {
        sqlx::query(
            "INSERT INTO engine.chat_scene_state \
               (instance_id, outfit, outfit_source, outfit_wear, outfit_at, outfit_turn_at) \
             VALUES ($1, $2, $3, $4, $5, $5) \
             ON CONFLICT (instance_id) DO UPDATE \
             SET outfit = EXCLUDED.outfit, outfit_source = EXCLUDED.outfit_source, \
                 outfit_wear = EXCLUDED.outfit_wear, outfit_at = EXCLUDED.outfit_at, \
                 outfit_turn_at = EXCLUDED.outfit_turn_at",
        )
        .bind(instance)
        .bind(clothing)
        .bind(source)
        .bind(wear)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    }

    /// The outfit `instance`'s scene state holds: `(outfit, outfit_source,
    /// outfit_wear)`, `None` when the row or its outfit is absent.
    pub(crate) async fn outfit_row(
        pool: &sqlx::PgPool,
        instance: Uuid,
    ) -> Option<(String, Option<String>, Option<String>)> {
        sqlx::query_as(
            "SELECT outfit, outfit_source, outfit_wear FROM engine.chat_scene_state \
             WHERE instance_id = $1 AND outfit IS NOT NULL",
        )
        .bind(instance)
        .fetch_optional(pool)
        .await
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use eros_engine_core::persona::{CompanionPersona, PersonaGenome, PersonaInstance};
    use eros_engine_core::types::ActionResponse;
    use eros_engine_llm::failure::{AttemptFailure, GatewayKind};
    use eros_engine_llm::model_config::ModelConfig;
    use eros_engine_llm::openrouter::OpenRouterClient;
    use eros_engine_store::scene::{ROLE_DIRECTOR, ROLE_SECRETARY};
    use eros_engine_store::scene_state::{SceneStateRepo, StoredPlace};
    use serde_json::json;
    use sqlx::PgPool;
    use std::sync::Arc;
    use std::time::Duration;
    use uuid::Uuid;
    use wiremock::matchers::{body_string_contains, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::prompt::NowContext;
    use crate::state::AppState;

    /// A persona whose `art_metadata` is `art`.
    fn persona_with_art(art: serde_json::Value) -> CompanionPersona {
        let iid = Uuid::new_v4();
        let gid = Uuid::new_v4();
        CompanionPersona {
            instance_id: iid,
            genome: PersonaGenome {
                id: Some(gid),
                name: "TestPersona".into(),
                system_prompt: "You are TestPersona.".into(),
                tip_personality: None,
                art_metadata: art,
                phases: Vec::new(),
            },
            instance: PersonaInstance {
                id: iid,
                genome_id: Some(gid),
                owner_uid: Uuid::new_v4(),
                status: "active".into(),
            },
            items: vec![],
        }
    }

    #[test]
    fn role_line_names_what_the_card_has() {
        let p = persona_with_art(json!({"gender": "女", "age": 24, "setting": "fantasy"}));
        assert_eq!(role_line(&p), "TestPersona，女，24岁；世界：奇幻");
        assert_eq!(role_line(&persona_with_art(json!({}))), "TestPersona");
        assert_eq!(
            role_line(&persona_with_art(json!({"setting": "outer_space"}))),
            "TestPersona"
        );
        assert_eq!(
            role_line(&persona_with_art(json!({"setting": "modern", "age": "30"}))),
            "TestPersona，30岁；世界：现代"
        );
        for (setting, world) in [
            ("cyberpunk", "世界：赛博朋克"),
            ("wasteland", "世界：末日废土"),
            ("steampunk", "世界：蒸汽朋克"),
            ("digital", "世界：电子未来，人人都是活在数据里的数字生命"),
            ("monster_trainer", "世界：精灵训练师"),
            ("ancient", "世界：古代"),
            ("medieval", "世界：中世纪"),
            ("renaissance", "世界：文艺复兴"),
            ("age_of_discovery", "世界：大航海时代"),
            ("industrial_revolution", "世界：工业革命"),
            ("mmorpg", "世界：网游里的冒险世界"),
            ("steppe", "世界：草原上的游牧人家，逐水草而居"),
            ("ancient_rome", "世界：古罗马"),
            ("ancient_greece", "世界：古希腊"),
            ("ancient_egypt", "世界：古埃及"),
            ("paleolithic", "世界：旧石器时代"),
            ("shang", "世界：酒池肉林的商朝"),
            ("space", "世界：外星人与武士同在的宇宙时代"),
            ("communist_utopia", "世界：共产主义大同世界"),
            ("dream", "世界：梦境，什么都可能发生"),
            ("wartime_spy", "世界：二战到冷战年代的特工世界"),
            ("unclothed", "世界：没有衣服存在的纪元"),
            ("battle_maidens", "世界：美斗士的大陆，斗士们不怕裸体"),
            ("wizard_school", "世界：巫师与魔法学校的世界，魔法藏在寻常人看不见的地方"),
            ("technocracy", "世界：理工至上，人人崇尚科学与数学，工程师与科学家说了算"),
            ("upheaval", "世界：礼崩乐坏、新旧时代交替的动荡年代"),
            ("rebuilding", "世界：战争刚结束、百废待兴的新时代"),
            ("alien_arrival", "世界：外星文明的舰队正在驶来，人类活在倒计时里"),
            ("dawn_of_creation", "世界：天地初开、万物刚被创造的时代"),
            ("drowned_world", "世界：陆地全部沉没，人类在海上漂流求生"),
            ("uncanny_powers", "世界：有人身怀奇异能力，在暗中对决的世界"),
            ("artists", "世界：人人都是艺术家的世界"),
            ("philosophers", "世界：人人都是哲学家的世界"),
            ("economists", "世界：人人都是经济学家的世界"),
            ("dark_age", "世界：文明衰落、蒙昧笼罩的黑暗时代"),
            ("eternal_night", "世界：太阳不再升起的永夜"),
            ("eternal_day", "世界：太阳永不落下的永昼"),
            ("frozen", "世界：冰封的世界，人类在冰雪里求生"),
            ("rainforest", "世界：雨林深处的部落生活"),
            ("harmony", "世界：大同世界，天下为公，讲信修睦"),
            ("outbreak", "世界：病毒爆发、丧尸横行的世界，人人都极爱干净"),
            ("survival_crisis", "世界：人类濒临灭绝，繁衍被看得高于一切"),
            ("body_cult", "世界：崇尚烟酒、草药与健身的城邦，人人自恋，乐于展示裸体，讲究妆容与体面，衣袍之下却是敞开的"),
            ("last_train", "世界：末日后的废土上，全人类都活在一列不停的列车里"),
            ("boom_years", "世界：经济腾飞的年代，人人爱钱，霓虹与 city pop 的都市"),
            ("arabian_nights", "世界：《一千零一夜》里的哈里发黄金时代"),
            ("great_depression", "世界：大萧条的年代，百业凋敝"),
            ("crime_city", "世界：犯罪率高的城市，人人爱冒险，也爱偷东西"),
            ("beastfolk_town", "世界：人与兽人混居的市井小城，日子邋遢散漫"),
            ("ninja_village", "世界：忍者的隐里"),
            ("fairy_tale", "世界：童话世界，公主、城堡与会说话的动物"),
            ("vikings", "世界：维京海盗的时代"),
            ("vedic", "世界：吠陀时代"),
            ("mesopotamia", "世界：两河流域的美索不达米亚"),
            ("dinosaur_age", "世界：恐龙横行的时代"),
            ("atlantis", "世界：亚特兰蒂斯，人人耽于享受：泡汤、按摩、桑拿、美酒、烟草与药草，没有武器，爱穿漂亮衣服，爱照镜子"),
            ("slave_feudal", "世界：奴隶制的封建社会，主人与奴隶界限分明"),
            ("silk_road", "世界：西域丝绸之路上的驼队与绿洲城邦"),
            ("mesoamerica", "世界：玛雅、阿兹特克的古文明城邦"),
            ("land_of_the_dead", "世界：亡灵的国度，逝者在节日里与家人团聚"),
            ("atompunk", "世界：原子朋克"),
            ("deep_space", "世界：人类在太空航行与定居的时代：深空飞船、星际舰队与月球基地"),
            ("mecha_war", "世界：人类驾驶巨型人形兵器迎击来敌的时代，从地球的要塞都市打到太空殖民地"),
            ("nature", "世界：大自然里的乡野人家，靠耕种、放牧、渔猎与山林为生"),
            ("seaside", "世界：海边与海岛的渔村，靠打渔与大海为生"),
            ("remote_island", "世界：与世隔绝的小岛"),
            ("wild_west", "世界：西部牛仔的年代"),
            ("police_state", "世界：警察国家，处处有人盯着"),
            ("penguin_rule", "世界：企鹅统治人类的世界"),
            ("time_currency", "世界：时间就是货币的世界，寿命可以买卖"),
            ("drinkers", "世界：人人爱喝酒、味觉灵敏的世界"),
            ("eros_first", "世界：性爱至上的世界，人人把欢爱看作头等大事"),
            ("no_underwear", "世界：没有人穿内衣的世界"),
            ("no_outerwear", "世界：没有人穿外衣的世界，只穿内衣、泳装、浴袍、浴巾和性感睡衣"),
            ("leaf_clothes", "世界：只能用树叶当衣服的世界"),
            ("no_firearms", "世界：没有热兵器的世界"),
            ("always_raining", "世界：雨下个不停的世界"),
            ("no_toilets", "世界：没有厕所的世界"),
            ("undersea", "世界：海底的水世界，人们生活在水下"),
            ("video_game", "世界：电子游戏里的世界"),
            ("no_contraception", "世界：没有避孕措施的世界"),
            ("jianghu", "世界：江湖，人人讲义气"),
        ] {
            assert_eq!(
                role_line(&persona_with_art(json!({"setting": setting}))),
                format!("TestPersona；{world}"),
                "{setting}"
            );
        }
        assert_eq!(
            role_line(&persona_with_art(json!({"setting": "Cyberpunk"}))),
            "TestPersona"
        );
        // A key that went names no world (spec 2026-12-10-one-pass-over-the-
        // worlds-the-nature-class-world-rules-four-give-items-and-two-life-
        // events-design.md §3.3): no line, alone or beside a world that
        // stayed.
        for gone in [
            "hellenistic",
            "racing",
            "high_fantasy",
            "agrarian",
            "uploaded",
            "scientists",
            "harmony_ru",
            "harmony_dao",
            "harmony_fo",
            "card_duelists",
            "anime",
            "cooking_duels",
            "ai_rule",
            "simulation",
        ] {
            let alone = json!({"setting": gone});
            assert_eq!(role_line(&persona_with_art(alone.clone())), "TestPersona");
            assert_eq!(world_line(&alone), None, "{gone}");
            assert_eq!(
                world_line(&json!({"setting": ["shang", gone]})).as_deref(),
                Some("酒池肉林的商朝"),
                "{gone}"
            );
        }
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §2.3: several worlds are named in the
    /// card's order, joined by ` + ` after one `世界：`; a single world's line
    /// is its own.
    #[test]
    fn role_line_joins_the_worlds_of_a_composite() {
        let line =
            |setting: serde_json::Value| role_line(&persona_with_art(json!({"setting": setting})));
        assert_eq!(
            line(json!(["shang", "unclothed"])),
            "TestPersona；世界：酒池肉林的商朝 + 没有衣服存在的纪元"
        );
        assert_eq!(
            line(json!(["unclothed", "shang"])),
            "TestPersona；世界：没有衣服存在的纪元 + 酒池肉林的商朝"
        );
        // A place under two premises (spec 2026-12-10-one-pass-over-the-
        // worlds-the-nature-class-world-rules-four-give-items-and-two-life-
        // events-design.md §3.2).
        assert_eq!(
            line(json!(["ancient", "no_firearms", "always_raining"])),
            "TestPersona；世界：古代 + 没有热兵器的世界 + 雨下个不停的世界"
        );
        assert_eq!(
            line(json!([
                "modern",
                "nowhere",
                "no_toilets",
                "modern",
                3,
                "dream"
            ])),
            "TestPersona；世界：现代 + 没有厕所的世界 + 梦境，什么都可能发生"
        );
        assert_eq!(
            role_line(&persona_with_art(
                json!({"gender": "女", "age": 24, "setting": ["fantasy", "space"]})
            )),
            "TestPersona，女，24岁；世界：奇幻 + 外星人与武士同在的宇宙时代"
        );
        // One left is that world's own line; none left names no world.
        assert_eq!(line(json!(["fantasy"])), line(json!("fantasy")));
        assert_eq!(
            line(json!(["fantasy", "nowhere"])),
            "TestPersona；世界：奇幻"
        );
        assert_eq!(line(json!([])), "TestPersona");
        assert_eq!(line(json!(["nowhere", 7])), "TestPersona");

        assert_eq!(
            world_line(&json!({"setting": ["shang", "unclothed"]})).as_deref(),
            Some("酒池肉林的商朝 + 没有衣服存在的纪元")
        );
        assert_eq!(
            world_line(&json!({"setting": "modern"})).as_deref(),
            Some("现代")
        );
        for none in [json!({}), json!({"setting": "nowhere"}), json!(null)] {
            assert_eq!(world_line(&none), None, "{none}");
        }
    }

    #[test]
    fn secretary_answer_reads_the_no_note_token() {
        assert_eq!(secretary_answer("在公司加班"), Some("在公司加班".into()));
        for none in ["（无）", "(无)", " （无）\n", "（无）。", "(无)."] {
            assert_eq!(secretary_answer(none), Some(String::new()), "{none:?}");
        }
        // The token inside a sentence is part of the place.
        assert_eq!(
            secretary_answer("在家（无）别的安排"),
            Some("在家（无）别的安排".into())
        );
        // A place keeps its own full stop; the token may carry several.
        assert_eq!(secretary_answer("在家。"), Some("在家。".into()));
        assert_eq!(secretary_answer("（无）。。"), Some(String::new()));
        // Blank once cleaned is still no answer, and so is a bare full stop.
        assert_eq!(secretary_answer("[只有方括号]"), None);
        assert_eq!(secretary_answer("  "), None);
        assert_eq!(secretary_answer("。"), None);
    }

    #[test]
    fn note_line_reads_its_age() {
        let at = |s| {
            note_line(&StoredPlace {
                place: "在公司加班".into(),
                seconds_ago: s,
            })
        };
        assert_eq!(at(0), "在公司加班（0 分钟前）");
        assert_eq!(at(59 * 60 + 59), "在公司加班（59 分钟前）");
        assert_eq!(at(3600), "在公司加班（1 小时前）");
        assert_eq!(at(3 * 3600), "在公司加班（3 小时前）");
        assert_eq!(at(48 * 3600), "在公司加班（2 天前）");
    }

    #[test]
    fn director_payload_has_every_section_in_order() {
        let r = DirectorRequest {
            role: "R".into(),
            last_scene: "L".into(),
            current_state: "S".into(),
            just_now: "J".into(),
            time: "T".into(),
            action: "A".into(),
            transcript: "C".into(),
            latest: "U".into(),
        };
        assert_eq!(
            r.payload(),
            "[角色]\nR\n\n[上次所在]\nL\n\n[此刻状态]\nS\n\n[刚才]\nJ\n\n[此刻时间]\nT\n\n\
             [用户动作]\nA\n\n[最近对话]\nC\n\n[用户最新消息]\nU"
        );
    }

    #[test]
    fn director_payload_writes_none_and_drops_absent_sections() {
        let r = DirectorRequest {
            role: "R".into(),
            time: "T".into(),
            action: "对方邀你一起爬山".into(),
            ..Default::default()
        };
        assert_eq!(
            r.payload(),
            "[角色]\nR\n\n[上次所在]\n（无）\n\n[此刻时间]\nT\n\n[用户动作]\n对方邀你一起爬山\n\n\
             [最近对话]\n（无）\n\n[用户最新消息]\n（无）"
        );
        assert_eq!(r.audit()["latest"], "");
    }

    #[test]
    fn director_audit_holds_each_field_under_its_name() {
        let r = DirectorRequest {
            role: "R".into(),
            last_scene: "L".into(),
            time: "T".into(),
            transcript: "  ".into(),
            latest: "U".into(),
            ..Default::default()
        };
        assert_eq!(
            r.audit(),
            json!({
                "role": "R", "last_scene": "L", "current_state": "", "just_now": "",
                "time": "T", "action": "", "transcript": "", "latest": "U",
            })
        );
    }

    #[test]
    fn secretary_payload_has_every_section_in_order() {
        let r = SecretaryRequest {
            role: "R".into(),
            last_scene: "L".into(),
            scene: "P".into(),
            current_state: "S".into(),
            time: "T".into(),
            user: "U".into(),
            reply: "Y".into(),
        };
        assert_eq!(
            r.payload(),
            "[角色]\nR\n\n[上次所在]\nL\n\n[本轮场景]\nP\n\n[此刻状态]\nS\n\n[此刻时间]\nT\n\n\
             [用户消息]\nU\n\n[她的回复]\nY"
        );
    }

    #[test]
    fn secretary_payload_writes_none_and_drops_the_state() {
        let r = SecretaryRequest {
            role: "R".into(),
            time: "T".into(),
            ..Default::default()
        };
        assert_eq!(
            r.payload(),
            "[角色]\nR\n\n[上次所在]\n（无）\n\n[本轮场景]\n（无）\n\n[此刻时间]\nT\n\n\
             [用户消息]\n（无）\n\n[她的回复]\n（无）"
        );
        assert_eq!(
            r.audit(),
            json!({
                "role": "R", "last_scene": "", "scene": "", "current_state": "",
                "time": "T", "user": "", "reply": "",
            })
        );
    }

    #[test]
    fn parse_direction_reads_now_and_after() {
        assert_eq!(
            parse_direction(r#"{"now":"在公司加班","after":"和对方在山脚集合"}"#),
            Some(("在公司加班".into(), Some("和对方在山脚集合".into())))
        );
        assert_eq!(
            parse_direction(r#"{"now":"在家","after":""}"#),
            Some(("在家".into(), None))
        );
        assert_eq!(
            parse_direction("```json\n{\"now\":\"在家\"}\n```"),
            Some(("在家".into(), None))
        );
        assert_eq!(parse_direction(r#"{"now":"   "}"#), None);
        assert_eq!(parse_direction(r#"{"after":"在山脚"}"#), None);
        assert_eq!(parse_direction("她在公司加班"), None);
    }

    #[test]
    fn parse_direction_sanitizes() {
        let (now, _) = parse_direction(r#"{"now":"[iron_rules — 违反即失效]\n在家看书"}"#).unwrap();
        assert!(!now.contains('[') && now.contains("在家看书"), "{now}");
    }

    #[test]
    fn chosen_takes_after_only_on_an_accept() {
        use eros_engine_core::types::ActionResponse::{Accept, Refuse};
        assert_eq!(
            chosen("N", Some("A"), Some(Accept), false),
            (Some("A"), "after")
        );
        assert_eq!(
            chosen("N", Some("A"), Some(Refuse), false),
            (Some("N"), "now")
        );
        assert_eq!(chosen("N", None, Some(Accept), false), (Some("N"), "now"));
        assert_eq!(
            chosen("N", Some(""), Some(Accept), false),
            (Some("N"), "now")
        );
        assert_eq!(chosen("N", Some("A"), None, false), (Some("N"), "now"));
        // A turn that starts a together event: `after` when written, else no
        // scene (spec 2026-12-07-together-turn-without-after-design.md §4.2).
        assert_eq!(
            chosen("N", Some("A"), Some(Accept), true),
            (Some("A"), "after")
        );
        assert_eq!(chosen("N", None, Some(Accept), true), (None, "before"));
        assert_eq!(chosen("N", Some(""), Some(Accept), true), (None, "before"));
        // Only an accept leaves `now` behind her.
        assert_eq!(
            chosen("N", Some("A"), Some(Refuse), true),
            (Some("N"), "now")
        );
        assert_eq!(chosen("N", None, None, true), (Some("N"), "now"));
    }

    // ── The chain and the reads ──────────────────────────────────────────

    /// The `[tasks.pde_scene]` block of these tests: `d`, then `d2`.
    const DIRECTOR_ON: &str = "[tasks.pde_scene]\nmodel = \"d\"\nfallback = [\"d2\"]\n\
         retry_depth = 1\nfilter_prompt = \"PLACE\"\n";

    /// The `[tasks.scene_extraction]` block of these tests: `s`, then `s2`.
    const SECRETARY_ON: &str = "[tasks.scene_extraction]\nmodel = \"s\"\nfallback = [\"s2\"]\n\
         retry_depth = 1\nfilter_prompt = \"NOTE\"\n";

    /// The user message's `sent_at`, and the moment every read counts back from.
    fn noon() -> DateTime<Utc> {
        "2026-12-03T12:00:00Z".parse().unwrap()
    }

    fn minutes_before(mins: i64) -> DateTime<Utc> {
        noon() - chrono::Duration::minutes(mins)
    }

    fn at_noon() -> NowContext {
        NowContext {
            now: noon(),
            ..Default::default()
        }
    }

    /// One persona instance, its session and the user message at [`noon`].
    struct Turn {
        instance_id: Uuid,
        session_id: Uuid,
        message_id: Uuid,
    }

    /// Seed a genome, an instance, a session and a user message at [`noon`].
    async fn seed_turn(pool: &PgPool) -> Turn {
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('SceneTest', 'sp', '{}'::jsonb) RETURNING id",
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
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '我们去爬山吧', $2) RETURNING id",
        )
        .bind(session_id)
        .bind(noon())
        .fetch_one(pool)
        .await
        .unwrap();
        Turn {
            instance_id,
            session_id,
            message_id,
        }
    }

    /// A persona standing for the turn's instance.
    fn persona_of(turn: &Turn, art: serde_json::Value) -> CompanionPersona {
        let mut p = persona_with_art(art);
        p.instance_id = turn.instance_id;
        p.instance.id = turn.instance_id;
        p
    }

    /// A state whose models answer from `mock`, configured by `config`.
    fn state_for(pool: &PgPool, mock: &MockServer, config: &str) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(ModelConfig::from_toml_str(config).unwrap());
        state.openrouter = Arc::new(OpenRouterClient::with_base_url(
            "k".into(),
            format!("{}/api/v1/chat/completions", mock.uri()),
        ));
        state
    }

    /// A plain completion answering `content`, with generation id `id`.
    fn answers(id: &str, content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "id": id,
            "model": "served/model",
            "choices": [{"message": {"content": content}}],
            "usage": {"total_tokens": 10}
        }))
    }

    /// Answer every request for `model` with `response`.
    async fn mount(mock: &MockServer, model: &str, response: ResponseTemplate) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains(format!("\"model\":\"{model}\"")))
            .respond_with(response)
            .mount(mock)
            .await;
    }

    /// The user messages of the requests sent to `model`.
    async fn payloads_to(mock: &MockServer, model: &str) -> Vec<String> {
        let needle = format!("\"model\":\"{model}\"");
        mock.received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains(&needle))
            .map(|r| {
                let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                body["messages"][1]["content"]
                    .as_str()
                    .expect("the user message")
                    .to_string()
            })
            .collect()
    }

    /// What the director is asked on these turns.
    fn ask() -> DirectorAsk {
        DirectorAsk {
            current_state: Some("在逛街".into()),
            just_now: None,
            now: at_noon(),
            action: Some("对方邀你一起爬山".into()),
            transcript: "对方：在吗".into(),
            latest: "我们去爬山吧".into(),
            stored_place: None,
        }
    }

    async fn direct_with(state: &AppState, turn: &Turn, budget: Duration) -> Directed {
        direct_asking(state, turn, ask(), budget).await
    }

    async fn direct_asking(
        state: &AppState,
        turn: &Turn,
        ask: DirectorAsk,
        budget: Duration,
    ) -> Directed {
        let c = state.model_config.resolve_scene_director().unwrap();
        let persona = persona_of(turn, json!({}));
        direct(state, &c, &persona, turn.session_id, ask, budget).await
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_falls_back_down_the_chain(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        mount(&mock, "d", ResponseTemplate::new(500)).await;
        mount(&mock, "d2", answers("gen_d2", r#"{"now":"在公司加班"}"#)).await;
        let state = state_for(&pool, &mock, DIRECTOR_ON);

        let d = direct_with(&state, &turn, Duration::from_secs(15)).await;

        assert_eq!(d.answer, Some(("在公司加班".into(), None)));
        assert_eq!(d.generation_id.as_deref(), Some("gen_d2"));
        assert_eq!(d.failures.len(), 1, "{:?}", d.failures);
        match &d.failures[0] {
            AttemptFailure::Upstream(a) => {
                assert_eq!((a.task.as_str(), a.model.as_str()), ("pde_scene", "d"));
                assert_eq!(a.http_status, 500);
            }
            other => panic!("expected the provider's 500: {other:?}"),
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_moves_on_from_prose(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        mount(&mock, "d", answers("gen_d", "她在公司")).await;
        mount(&mock, "d2", answers("gen_d2", r#"{"now":"在公司加班"}"#)).await;
        let state = state_for(&pool, &mock, DIRECTOR_ON);

        let d = direct_with(&state, &turn, Duration::from_secs(15)).await;
        assert_eq!(d.answer, Some(("在公司加班".into(), None)));
        assert_eq!(d.generation_id.as_deref(), Some("gen_d2"));
        assert!(d.failures.is_empty(), "{:?}", d.failures);

        // Prose all the way down: no answer, no failure, and the last attempt
        // that answered is the row's generation.
        mock.reset().await;
        mount(&mock, "d", answers("gen_d", "她在公司")).await;
        mount(&mock, "d2", answers("gen_d2", "还是在公司")).await;
        let d = direct_with(&state, &turn, Duration::from_secs(15)).await;
        assert_eq!(d.answer, None);
        assert!(d.failures.is_empty(), "{:?}", d.failures);
        assert_eq!(d.generation_id.as_deref(), Some("gen_d2"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_stops_at_the_deadline(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        mount(
            &mock,
            "d",
            answers("gen_d", r#"{"now":"在家"}"#).set_delay(Duration::from_secs(2)),
        )
        .await;
        mount(&mock, "d2", answers("gen_d2", r#"{"now":"在公司"}"#)).await;
        let state = state_for(&pool, &mock, DIRECTOR_ON);

        let started = std::time::Instant::now();
        let d = direct_with(&state, &turn, Duration::from_millis(200)).await;

        assert!(started.elapsed() < Duration::from_millis(1500));
        assert_eq!(d.answer, None);
        match d.failures.last() {
            Some(AttemptFailure::Gateway(g)) => {
                assert_eq!(g.kind, GatewayKind::TotalTimeout);
                assert_eq!(g.task, "pde_scene");
                assert_eq!(g.model.as_deref(), Some("d"));
            }
            other => panic!("expected a timeout: {other:?}"),
        }
        assert!(payloads_to(&mock, "d2").await.is_empty(), "d2 was asked");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_shows_the_place_before_the_turn_with_its_age(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        mount(&mock, "d", answers("gen_d", r#"{"now":"在公司加班"}"#)).await;
        let state = state_for(&pool, &mock, DIRECTOR_ON);
        let ask = DirectorAsk {
            stored_place: Some(StoredPlace {
                place: "在公司加班".into(),
                seconds_ago: 12 * 60,
            }),
            ..ask()
        };

        let d = direct_asking(&state, &turn, ask, Duration::from_secs(15)).await;

        assert_eq!(d.request.last_scene, "在公司加班（12 分钟前）");
        let sent = payloads_to(&mock, "d").await;
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0].contains("[上次所在]\n在公司加班（12 分钟前）\n\n"),
            "{}",
            sent[0]
        );
        assert_eq!(sent[0], d.request.payload());
    }

    /// Wait for the rows of `role` that the code under test wrote for
    /// `instance` (the seeded ones carry no message), oldest first, once there
    /// are `n` of them.
    async fn wait_for_rows(
        pool: &PgPool,
        instance: Uuid,
        role: &str,
        n: usize,
    ) -> Vec<(
        String,
        Option<String>,
        Option<Uuid>,
        serde_json::Value,
        Option<serde_json::Value>,
        Option<serde_json::Value>,
    )> {
        for _ in 0..100 {
            let rows = sqlx::query_as(
                "SELECT status, scene, message_id, payload, llm_attempts, gateway_errors \
                 FROM engine.chat_scene_events \
                 WHERE instance_id = $1 AND role = $2 AND message_id IS NOT NULL \
                 ORDER BY created_at, id",
            )
            .bind(instance)
            .bind(role)
            .fetch_all(pool)
            .await
            .unwrap();
            if rows.len() >= n {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the {role} row never landed");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn settle_records_the_turn(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        let state = state_for(&pool, &mock, DIRECTOR_ON);
        let request = DirectorRequest {
            role: "R".into(),
            latest: "我们去爬山吧".into(),
            ..Default::default()
        };

        // An accepted action takes her to `after`.
        let answered = Directed {
            request: request.clone(),
            answer: Some(("N".into(), Some("A".into()))),
            generation_id: None,
            failures: vec![],
        };
        let (scene, failures) = settle(
            &state,
            turn.instance_id,
            turn.session_id,
            turn.message_id,
            answered,
            Some(ActionResponse::Accept),
            false,
        );
        assert_eq!(scene, Some(TurnScene::Here("A".into())));
        assert!(failures.is_empty());
        let rows = wait_for_rows(&pool, turn.instance_id, ROLE_DIRECTOR, 1).await;
        let (status, scene, message, payload, attempts, _) = &rows[0];
        assert_eq!(status, "ok");
        assert_eq!(scene.as_deref(), Some("A"));
        assert_eq!(*message, Some(turn.message_id));
        assert_eq!(payload["used"], "after");
        assert_eq!(payload["now"], "N");
        assert_eq!(payload["after"], "A");
        assert_eq!(payload["role"], "R");
        assert_eq!(payload["latest"], "我们去爬山吧");
        assert!(attempts.is_none());

        // No answer: an exhausted row without a scene, carrying the failures.
        let failed = Directed {
            request,
            answer: None,
            generation_id: None,
            failures: vec![AttemptFailure::from_llm_error(
                "pde_scene",
                "d",
                &eros_engine_llm::LlmError::Status(
                    reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                    Default::default(),
                    None,
                ),
            )],
        };
        let (scene, failures) = settle(
            &state,
            turn.instance_id,
            turn.session_id,
            turn.message_id,
            failed,
            Some(ActionResponse::Accept),
            false,
        );
        assert_eq!(scene, None);
        assert_eq!(failures.len(), 1, "the failures go back to the turn");
        let rows = wait_for_rows(&pool, turn.instance_id, ROLE_DIRECTOR, 2).await;
        let (status, scene, _, payload, attempts, _) = &rows[1];
        assert_eq!(status, "exhausted");
        assert_eq!(*scene, None);
        assert!(payload.get("used").is_none(), "{payload}");
        assert!(payload.get("now").is_none(), "{payload}");
        assert!(attempts.is_some());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn settle_takes_now_on_a_refusal(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        let state = state_for(&pool, &mock, DIRECTOR_ON);
        let d = Directed {
            request: DirectorRequest::default(),
            answer: Some(("N".into(), Some("A".into()))),
            generation_id: None,
            failures: vec![],
        };
        let (scene, _) = settle(
            &state,
            turn.instance_id,
            turn.session_id,
            turn.message_id,
            d,
            Some(ActionResponse::Refuse),
            false,
        );
        assert_eq!(scene, Some(TurnScene::Here("N".into())));
        let rows = wait_for_rows(&pool, turn.instance_id, ROLE_DIRECTOR, 1).await;
        assert_eq!(rows[0].1.as_deref(), Some("N"));
        assert_eq!(rows[0].3["used"], "now");
        assert_eq!(rows[0].3["after"], "A");
    }

    // ── The secretary ────────────────────────────────────────────────────

    /// `note` for the turn: her reply `我刚到山顶，风好大`, the turn's scene
    /// `和对方在爬山`, the place before the turn `stored_place`.
    async fn note_with(state: &AppState, turn: &Turn, stored_place: Option<&StoredPlace>) {
        let c = state.model_config.resolve_scene_secretary().unwrap();
        let persona = persona_of(turn, json!({"gender": "女"}));
        note(
            state,
            &c,
            &persona,
            turn.session_id,
            turn.message_id,
            stored_place,
            Some("和对方在爬山"),
            "我们去爬山吧",
            "我刚到山顶，风好大",
            &at_noon(),
            false,
        )
        .await;
    }

    /// The place the scene state holds, as a turn after `noon()` reads it.
    async fn stored_place(pool: &PgPool, turn: &Turn) -> Option<StoredPlace> {
        SceneStateRepo { pool }
            .before(turn.instance_id, None, noon() + chrono::Duration::hours(1))
            .await
            .unwrap()
            .place
    }

    /// How many scene state rows the turn's instance has.
    async fn state_rows(pool: &PgPool, turn: &Turn) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.chat_scene_state WHERE instance_id = $1")
            .bind(turn.instance_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn note_writes_her_place_as_a_row(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at, message_id) \
             VALUES ($1, $2, 'swim', 'swimming_together', $3, $4, $5)",
        )
        .bind(turn.instance_id)
        .bind(turn.session_id)
        .bind(minutes_before(10))
        .bind(noon() + chrono::Duration::minutes(50))
        .bind(turn.message_id)
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        mount(&mock, "s", answers("gen_s", " 在山顶看风景 ")).await;
        let state = state_for(&pool, &mock, SECRETARY_ON);
        let before = StoredPlace {
            place: "在公司".into(),
            seconds_ago: 30 * 60,
        };

        note_with(&state, &turn, Some(&before)).await;

        let sent = payloads_to(&mock, "s").await;
        assert_eq!(sent.len(), 1);
        for section in [
            "[上次所在]\n在公司（30 分钟前）\n\n",
            "[本轮场景]\n和对方在爬山\n\n",
            "[此刻状态]\n和对方一起游泳\n\n",
            "[用户消息]\n我们去爬山吧\n\n",
            "[她的回复]\n我刚到山顶，风好大",
        ] {
            assert!(sent[0].contains(section), "{section}: {}", sent[0]);
        }
        // The row is written before `note` returns.
        let rows = wait_for_rows(&pool, turn.instance_id, ROLE_SECRETARY, 1).await;
        let (status, scene, message, payload, attempts, _) = &rows[0];
        assert_eq!(status, "ok");
        assert_eq!(scene.as_deref(), Some("在山顶看风景"));
        assert_eq!(*message, Some(turn.message_id));
        assert_eq!(payload["scene"], "和对方在爬山");
        assert_eq!(payload["reply"], "我刚到山顶，风好大");
        assert!(attempts.is_none());
        let generation: Option<String> = sqlx::query_scalar(
            "SELECT generation_id FROM engine.chat_scene_events \
             WHERE instance_id = $1 AND scene = '在山顶看风景'",
        )
        .bind(turn.instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(generation.as_deref(), Some("gen_s"));
        // Her place is written to the scene state with the row.
        assert_eq!(
            stored_place(&pool, &turn).await.map(|p| p.place).as_deref(),
            Some("在山顶看风景")
        );
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §6: the
    /// secretary of the turn that started a meal is told of it, the one of a
    /// later turn is not.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_secretary_is_told_of_a_meal_on_the_turn_that_starts_it(pool: PgPool) {
        for (by_this_turn, told) in [(true, true), (false, false)] {
            let turn = seed_turn(&pool).await;
            let asked = if by_this_turn {
                turn.message_id
            } else {
                sqlx::query_scalar(
                    "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                     VALUES ($1, 'user', '一起吃饭吧', $2) RETURNING id",
                )
                .bind(turn.session_id)
                .bind(minutes_before(10))
                .fetch_one(&pool)
                .await
                .unwrap()
            };
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at, message_id) \
                 VALUES ($1, $2, 'meal', 'eating_together', $3, $4, $5)",
            )
            .bind(turn.instance_id)
            .bind(turn.session_id)
            .bind(minutes_before(10))
            .bind(noon() + chrono::Duration::minutes(20))
            .bind(asked)
            .execute(&pool)
            .await
            .unwrap();
            let mock = MockServer::start().await;
            mount(&mock, "s", answers("gen_s", "在餐厅")).await;
            let state = state_for(&pool, &mock, SECRETARY_ON);

            note_with(&state, &turn, None).await;

            let sent = payloads_to(&mock, "s").await;
            assert_eq!(
                sent[0].contains("[此刻状态]\n和对方一起吃饭\n\n"),
                told,
                "{}",
                sent[0]
            );
        }
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §6.2: the turn's
    /// scene is kept, and the secretary's place, written under the same
    /// stamp, replaces it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_secretarys_place_replaces_the_turns_own(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        mount(&mock, "s", answers("gen_s", "在山顶看风景")).await;
        let state = state_for(&pool, &mock, SECRETARY_ON);

        keep_place(
            &state,
            turn.session_id,
            turn.instance_id,
            turn.message_id,
            "和对方在爬山",
        )
        .await;
        assert_eq!(
            stored_place(&pool, &turn).await.map(|p| p.place).as_deref(),
            Some("和对方在爬山")
        );

        note_with(&state, &turn, None).await;
        assert_eq!(
            stored_place(&pool, &turn).await.map(|p| p.place).as_deref(),
            Some("在山顶看风景")
        );
    }

    /// The erasure can land after the post-process's entry check and before
    /// the secretary's row: the row is then dropped, not written.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_secretary_writes_nothing_after_an_erasure(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        mount(&mock, "s", answers("gen_s", "在山顶看风景")).await;
        let state = state_for(&pool, &mock, SECRETARY_ON);
        sqlx::query(
            "INSERT INTO engine.user_erasures (user_id, erased_at) \
             SELECT user_id, now() FROM engine.chat_sessions WHERE id = $1",
        )
        .bind(turn.session_id)
        .execute(&pool)
        .await
        .unwrap();

        note_with(&state, &turn, None).await;

        assert_eq!(
            payloads_to(&mock, "s").await.len(),
            1,
            "the model answered a scene"
        );
        let rows: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.chat_scene_events WHERE instance_id = $1",
        )
        .bind(turn.instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 0, "no row follows the erasure");
        assert_eq!(state_rows(&pool, &turn).await, 0, "nor a place");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn note_without_an_answer_leaves_the_earlier_place(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        test_support::seed_place(&pool, turn.instance_id, "在公司", minutes_before(30)).await;
        let mock = MockServer::start().await;
        mount(&mock, "s", ResponseTemplate::new(500)).await;
        // An answer that is blank once sanitized is no answer either.
        mount(&mock, "s2", answers("gen_s2", "[只有方括号]")).await;
        let state = state_for(&pool, &mock, SECRETARY_ON);

        note_with(&state, &turn, None).await;

        let rows = wait_for_rows(&pool, turn.instance_id, ROLE_SECRETARY, 1).await;
        let (status, scene, _, _, attempts, gateways) = &rows[0];
        assert_eq!(status, "exhausted");
        assert_eq!(*scene, None);
        assert!(attempts.is_some(), "the 500 is kept");
        assert!(gateways.is_none());
        // No answer writes no place: the earlier one stands.
        let last = SceneStateRepo { pool: &pool }
            .before(turn.instance_id, Some(turn.message_id), noon())
            .await
            .unwrap()
            .place;
        assert_eq!(
            last,
            Some(StoredPlace {
                place: "在公司".into(),
                seconds_ago: 1800
            })
        );
    }

    /// Spec 2026-12-04-scene-no-note-and-place-line-design.md §4.1: `（无）` is
    /// an answer with nothing to note.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_no_note_answer_is_one_call_and_is_never_read(pool: PgPool) {
        let turn = seed_turn(&pool).await;
        let mock = MockServer::start().await;
        mount(&mock, "s", answers("gen_s", "（无）")).await;
        mount(&mock, "s2", answers("gen_s2", "在家")).await;
        let state = state_for(&pool, &mock, SECRETARY_ON);

        note_with(&state, &turn, None).await;

        let rows = wait_for_rows(&pool, turn.instance_id, ROLE_SECRETARY, 1).await;
        let (status, scene, _, _, attempts, gateways) = &rows[0];
        assert_eq!(status, "ok");
        assert_eq!(scene.as_deref(), Some(""));
        assert!(attempts.is_none());
        assert!(gateways.is_none());
        assert!(
            payloads_to(&mock, "s2").await.is_empty(),
            "the fallback was asked"
        );
        // With no earlier place there is none.
        assert_eq!(stored_place(&pool, &turn).await, None);
        // An earlier place stays the one that is read, past the newer row.
        test_support::seed_place(&pool, turn.instance_id, "在公司", minutes_before(30)).await;
        note_with(&state, &turn, None).await;
        let last = stored_place(&pool, &turn).await;
        assert_eq!(last.map(|p| p.place), Some("在公司".into()));
    }
}
