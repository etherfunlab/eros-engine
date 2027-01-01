// SPDX-License-Identifier: AGPL-3.0-only
//! The wardrobe steward (`[tasks.pde_wardrobe]`): a task beside the judge
//! whose one answer is what she is wearing in the picture about to be drawn.
//! [`dress`] asks it and returns that line for the composer's `[此刻穿着]`.
//! [`asked_wear`] says how the picture of an accepted `ask_wear` is dressed;
//! [`inherited`], what she keeps on into a wet together event.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::types::{wear_words, ItemKind, WearStyle};
use eros_engine_llm::failure::AttemptFailure;
use eros_engine_llm::model_config::{ResolvedWardrobe, WARDROBE_TASK};
use eros_engine_store::image_events::{ImageComposeEventRepo, LastWorn};

use super::stream::{filter_timeout_failure, sanitize_inner_state};
use super::turn::{TurnFacts, WINDOW_MINUTES};
use crate::prompt::{
    item_list, lucky_color, meta_str, persona_local_time, persona_traits, swimsuit, towel_line,
    underwear_leaning, NowContext, WaterWear,
};
use crate::state::AppState;

/// The values of a picture row's `inputs.clothing_source`: who dressed her.
/// The picture entrance takes four sources in order (spec 2026-11-28-
/// wardrobe-steward-design.md §5.1, §9; spec 2026-12-01-ask-wear-design.md
/// §8): the engine's own clothing, the plan's clothing, the steward's answer,
/// and an accepted ask's fallback. `engine` is the first and the last: the
/// water (an outfit kept into it included, §10), naturism and sex, and an
/// accepted `ask_wear`'s towel or swimsuit line, its words and the `topless`
/// line.
pub(crate) const BY_ENGINE: &str = "engine";
pub(crate) const BY_PLAN: &str = "plan";
pub(crate) const BY_STEWARD: &str = "steward";

/// The body the payload writes for a section that has nothing.
const NONE: &str = "（无）";

/// How an accepted `ask_wear` dresses its picture (spec
/// 2026-12-01-ask-wear-design.md §8).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AskedWear {
    /// `inputs.wear`: the style's wire name, `none` without one.
    pub wear: &'static str,
    /// The engine's line, over the steward: the swim ladder, the towel.
    pub engine: Option<String>,
    /// The body of the steward's `[对方想让她换上]`.
    pub asked: String,
    /// The slot when no steward answers; `None` for `favorite` and an ask
    /// without a style, which leave her to the plan's clothing or the
    /// composer.
    pub fallback: Option<String>,
}

/// Her clothing on an accepted `leaf` (spec 2026-12-09-world-classes-six-
/// together-actions-leaf-makeup-thunder-design.md §3).
const LEAF: &str = "身上只用几片树叶遮着";

/// Her clothing on an accepted `foam` (spec 2027-01-01-ask-wear-foam-
/// design.md).
const FOAM: &str = "身上只用泡沫遮着";

/// The bare half of the `topless` line.
const TOPLESS: &str = "上身什么都没穿";

/// How an accepted `ask_wear` of `style` (with `name` for `custom`) dresses
/// its picture, by the table of spec 2026-12-01-ask-wear-design.md §8: a
/// swimsuit by the swim ladder without its naked rung, 泳衣 for a gender it
/// does not dress; a towel by the two towel lines; `leaf` by its one line;
/// `topless` over `last`, the
/// turn's last picture; the style's words, a custom name quoted. A `custom`
/// without a name reads as an ask without a style. Pure.
pub(crate) fn asked_wear(
    style: Option<WearStyle>,
    name: Option<&str>,
    water: &WaterWear,
    last: Option<&LastWorn>,
) -> AskedWear {
    let engine = match style {
        Some(WearStyle::Swimsuit) => swimsuit(water, false),
        Some(WearStyle::Towel) => Some(towel_line(water.romance_compatible)),
        Some(WearStyle::Leaf) => Some(LEAF),
        Some(WearStyle::Foam) => Some(FOAM),
        _ => None,
    }
    .map(String::from);
    let (asked, words) = match style {
        Some(WearStyle::Topless) => (
            "上空：上身什么都不穿，下半身保持 [上次穿着] 的样子".to_string(),
            Some(topless_line(last)),
        ),
        // The §4 words address her; the steward reads this section.
        Some(WearStyle::Favorite) => ("她最喜欢的那身衣服".to_string(), None),
        _ => match style.and_then(|s| wear_words(s, name)) {
            Some(words) => (words.clone(), Some(words)),
            None => ("她自己挑的一身".to_string(), None),
        },
    };
    AskedWear {
        wear: style.map_or("none", WearStyle::as_str),
        fallback: engine.clone().or(words),
        engine,
        asked,
    }
}

/// `topless` over the last picture: its lower half kept, nothing above; a
/// `topless` picture's line as it is; bare above the waist without a last
/// picture or over one whose slot was empty.
fn topless_line(last: Option<&LastWorn>) -> String {
    match last.filter(|w| !w.clothing.is_empty()) {
        None => TOPLESS.to_string(),
        Some(w) if w.wear.as_deref() == Some(WearStyle::Topless.as_str()) => w.clothing.clone(),
        Some(w) => format!("{TOPLESS}，下半身还是原来的：{}", w.clothing),
    }
}

/// What [`dress`] concluded: the line for `[此刻穿着]` (`None` when the chain
/// gave no answer), the `inputs.wardrobe` audit object, and the failed
/// attempts under the task name `pde_wardrobe`.
#[derive(Debug, Clone)]
pub(crate) struct Dressed {
    pub clothing: Option<String>,
    pub audit: serde_json::Value,
    pub failures: Vec<AttemptFailure>,
}

/// Her last picture inside [`WINDOW_MINUTES`] before the turn's moment, read
/// from the picture rows by the two reads that name one particular picture:
/// the lower half of a `topless` ask and the outfit kept into the water (spec
/// 2026-12-04-turn-facts-and-scene-state-design.md §6.6). `now` stands in for
/// the moment when the turn answers no message; `None` is no fallback to the
/// present (spec 2026-12-01-ask-wear-design.md §10). A failed read is warned
/// and reads as none.
pub(crate) async fn last_worn(
    pool: &sqlx::PgPool,
    instance_id: Uuid,
    driving_message: Option<Uuid>,
    now: Option<DateTime<Utc>>,
) -> Option<LastWorn> {
    let repo = ImageComposeEventRepo { pool };
    match repo
        .last_worn(instance_id, driving_message, now, WINDOW_MINUTES)
        .await
    {
        Ok(worn) => worn,
        Err(e) => {
            tracing::warn!(instance = %instance_id, error = %e, "wardrobe: last-worn read failed");
            None
        }
    }
}

/// Whether the outfit she changed into is kept into `kind` instead of the
/// engine dressing her for it: every wet kind outside the naturism and
/// passion groups (spec 2026-12-01-ask-wear-design.md §10; spec 2026-12-05-
/// fkk-and-thrill-moves-design.md §4), and two dry ones the engine dresses:
/// sunbathing as a swim (spec 2026-12-06-together-actions-dances-items-habits-
/// and-lucky-color-design.md §2.1), and the sauna.
pub(crate) fn keeps_into_the_water(kind: eros_engine_core::events::EventKind) -> bool {
    use eros_engine_core::events::{ActionGroup, EventKind};
    let dry = matches!(
        kind,
        EventKind::SaunaTogether | EventKind::SunbathingTogether
    );
    (kind.is_wet() || dry)
        && !matches!(
            kind.together_group(),
            Some(ActionGroup::Nude | ActionGroup::Sex)
        )
}

/// What she changed into before the wet together event `kind` (one that
/// [`keeps_into_the_water`]) that the user message `placing` placed, and keeps
/// through it (spec 2026-12-01-ask-wear-design.md §10): her last picture inside
/// [`WINDOW_MINUTES`] before that message, when its `wear` is a style kept
/// into `kind` and its slot is not empty. Every picture of the event reads
/// from the same message, so gets the same row. No read for any other kind;
/// a message that is gone reads nothing, with no fallback to the present.
pub(crate) async fn inherited(
    pool: &sqlx::PgPool,
    instance_id: Uuid,
    kind: eros_engine_core::events::EventKind,
    placing: Uuid,
) -> Option<LastWorn> {
    if !keeps_into_the_water(kind) {
        return None;
    }
    last_worn(pool, instance_id, Some(placing), None)
        .await
        .filter(|w| {
            !w.clothing.is_empty()
                && w.wear
                    .as_deref()
                    .and_then(WearStyle::parse)
                    .is_some_and(|style| style.kept_in(kind))
        })
}

/// The steward's user message: each section as the composer's payload writes
/// its own (`[label]`, a newline, the body, a blank line), `（无）` for an
/// empty body. `[此刻状态]`, `[此刻所在]`, `[最近场景]` and `[对方最新消息]` are
/// the composer's own sections, verbatim; `[此刻状态]` and `[此刻所在]` are
/// absent when the composer's are (spec 2026-12-03-scene-director-and-
/// secretary-design.md §5); so is `[刚才所在]`, right after `[此刻所在]` (spec
/// 2026-12-04-turn-facts-and-scene-state-design.md §4.3).
/// `[对方想让她换上]`, after `[上次穿着]`, is `asked`, and absent without an
/// accepted `ask_wear` (spec 2026-12-01-ask-wear-design.md §8). `[幸运色]`,
/// right after `[穿搭设定]`, is the card's `lucky_color`, and absent without
/// it (spec 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
/// design.md §6). `[穿衣倾向]`, right after `[幸运色]` (after `[穿搭设定]`
/// without one), is [`leanings`], and absent without one (spec
/// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md §8.1).
/// `[世界规则]`, right before `[衣柜]`, is [`world_rules`], and absent when no
/// world of hers has a clothing line (spec 2026-12-10-one-pass-over-the-
/// worlds-the-nature-class-world-rules-four-give-items-and-two-life-events-
/// design.md §5.3).
/// Pure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn steward_payload(
    persona: &CompanionPersona,
    worn: Option<&LastWorn>,
    asked: Option<&str>,
    current_state: Option<&str>,
    place: Option<&str>,
    last_place: Option<&str>,
    now: &NowContext,
    recent_scene: &str,
    latest_user_msg: &str,
) -> String {
    let asked = asked
        .map(|a| format!("[对方想让她换上]\n{a}\n\n"))
        .unwrap_or_default();
    let state = present(current_state)
        .map(|s| format!("[此刻状态]\n{s}\n\n"))
        .unwrap_or_default();
    let place = present(place)
        .map(|s| format!("[此刻所在]\n{s}\n\n"))
        .unwrap_or_default();
    let last_place = present(last_place)
        .map(|s| format!("[刚才所在]\n{s}\n\n"))
        .unwrap_or_default();
    let lucky = lucky_color(persona)
        .map(|c| format!("[幸运色]\n{c}\n\n"))
        .unwrap_or_default();
    let leanings = leanings(persona)
        .map(|l| format!("[穿衣倾向]\n{l}\n\n"))
        .unwrap_or_default();
    let rules = world_rules(persona)
        .map(|r| format!("[世界规则]\n{r}\n\n"))
        .unwrap_or_default();
    format!(
        "[人物外观]\n{appearance}\n\n[穿搭设定]\n{brief}\n\n{lucky}{leanings}{rules}[衣柜]\n{items}\n\n\
         [上次穿着]\n{last_worn}\n\n{asked}{state}{place}{last_place}[此刻时间]\n{now}\n\n\
         [最近场景]\n{scene}\n\n[对方最新消息]\n{latest}",
        appearance = present(meta_str(persona, "appearance")).unwrap_or(NONE),
        brief = brief(persona).unwrap_or(NONE),
        items = items(persona).as_deref().unwrap_or(NONE),
        last_worn = worn.and_then(worn_line).as_deref().unwrap_or(NONE),
        now = persona_local_time(persona, now),
        scene = verbatim(recent_scene),
        latest = verbatim(latest_user_msg),
    )
}

/// The `inputs.wardrobe` audit object: `status`, `generation_id` when an
/// attempt answered, and the payload sections the picture's row does not
/// already hold, each as sent, the empty string where the payload wrote
/// `（无）`; `asked` only when the payload has `[对方想让她换上]` (spec
/// 2026-12-01-ask-wear-design.md §8), `lucky_color` only when it has
/// `[幸运色]`, and `fear_cold: true`, `fear_heat: true`, `decorum` and
/// `underwear` (`"love"` or `"dislike"`) each only when `[穿衣倾向]` has its
/// line (spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-
/// design.md §8.1; spec 2026-12-09-card-v1-6-1-design.md §5.5), and
/// `world_rules`, the `[世界规则]` section as sent, only when the payload has
/// it (spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
/// four-give-items-and-two-life-events-design.md §5.3).
/// Pure.
fn steward_audit(
    persona: &CompanionPersona,
    worn: Option<&LastWorn>,
    asked: Option<&str>,
    now: &NowContext,
    status: &str,
    generation_id: Option<&str>,
) -> serde_json::Value {
    let mut v = serde_json::json!({
        "status": status,
        "brief": brief(persona).unwrap_or(""),
        "items": items(persona).unwrap_or_default(),
        "last_worn": worn.and_then(worn_line).unwrap_or_default(),
        "now": persona_local_time(persona, now),
    });
    if let Some(asked) = asked {
        v["asked"] = asked.into();
    }
    if let Some(c) = lucky_color(persona) {
        v["lucky_color"] = c.into();
    }
    for key in ["fear_cold", "fear_heat"] {
        if leaning_flag(persona, key) {
            v[key] = true.into();
        }
    }
    if let Some(d) = decorum(persona) {
        v["decorum"] = d.into();
    }
    if let Some(u) = underwear_leaning(persona) {
        v["underwear"] = u.into();
    }
    if let Some(r) = world_rules(persona) {
        v["world_rules"] = r.into();
    }
    if let Some(id) = generation_id {
        v["generation_id"] = id.into();
    }
    v
}

/// `fear_cold` and `fear_heat` read `true` only as a JSON `true`.
fn leaning_flag(persona: &CompanionPersona, key: &str) -> bool {
    persona
        .genome
        .art_metadata
        .get(key)
        .and_then(|v| v.as_bool())
        == Some(true)
}

/// `decorum` as `love` or `dislike`; any other value reads as absent.
fn decorum(persona: &CompanionPersona) -> Option<&'static str> {
    match meta_str(persona, "decorum") {
        Some("love") => Some("love"),
        Some("dislike") => Some("dislike"),
        _ => None,
    }
}

/// `[世界规则]` (spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-
/// world-rules-four-give-items-and-two-life-events-design.md §5.3, §4.3): the
/// clothing lines of her worlds, `；`-joined in the card's order. `None` when
/// no world of hers has one.
fn world_rules(persona: &CompanionPersona) -> Option<String> {
    let lines = persona_traits(persona).setting.clothing_lines();
    (!lines.is_empty()).then(|| lines.join("；"))
}

/// `[穿衣倾向]` (spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-
/// coat-design.md §8.1; spec 2026-12-09-card-v1-6-1-design.md §5.5): one line per card
/// key that says something, `\n`-joined, in this order: `怕冷`
/// (`fear_cold: true`), `怕热` (`fear_heat: true`), `爱体面`
/// (`decorum: love`) or `不在乎体面` (`decorum: dislike`), `爱穿好看的内衣`
/// (`underwear: love`) or `不爱穿内衣` (`underwear: dislike`), neither with
/// `no_underwear` among her worlds ([`underwear_leaning`]). `None` when no key does.
fn leanings(persona: &CompanionPersona) -> Option<String> {
    let lines: Vec<&str> = [
        leaning_flag(persona, "fear_cold").then_some("怕冷"),
        leaning_flag(persona, "fear_heat").then_some("怕热"),
        decorum(persona).map(|d| {
            if d == "love" {
                "爱体面"
            } else {
                "不在乎体面"
            }
        }),
        underwear_leaning(persona).map(|u| {
            if u == "love" {
                "爱穿好看的内衣"
            } else {
                "不爱穿内衣"
            }
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// `[穿搭设定]`: the card's `art_metadata.clothing`; a value of the wrong
/// shape reads as absent.
fn brief(persona: &CompanionPersona) -> Option<&str> {
    present(meta_str(persona, "clothing"))
}

/// `[衣柜]`: her clothing items, as `[你的衣柜]` lists them.
fn items(persona: &CompanionPersona) -> Option<String> {
    item_list(persona, ItemKind::Clothing)
}

/// `[上次穿着]`: 「{clothing}（{n} 分钟前）」; `None` for a picture whose
/// clothing slot was empty (an accepted ask that left the choice to the
/// composer), which reads as `（无）` (spec 2026-12-01-ask-wear-design.md §9).
fn worn_line(w: &LastWorn) -> Option<String> {
    (!w.clothing.is_empty()).then(|| format!("{}（{} 分钟前）", w.clothing, w.minutes))
}

/// Ask the steward what she is wearing. One attempt per model down
/// `[model] + fallback`, each under the `pde_wardrobe` deadline: a transport error or a
/// timeout is recorded as a failure and moves on, and so does an answer that
/// is empty once sanitized. Each answered attempt is recorded in
/// `llm_generations`. Never fails: a chain without an answer is
/// `clothing: None` with the audit status `exhausted`.
///
/// The payload reads the turn's facts (spec 2026-12-04-turn-facts-and-scene-
/// state-design.md §4.3, §6.4): `[上次穿着]` is the outfit the scene state
/// held before the turn, inside the window, whoever dressed her; the ask, the
/// place and the carried place are its sections; `[此刻状态]` is
/// `facts.picture_state()`, and `recent_scene` is the caller's
/// `facts.picture_scene` (spec 2026-12-05-ask-wear-turn-picture-inputs-
/// design.md §4); `[对方最新消息]` is `facts.user_line()`.
pub(crate) async fn dress(
    state: &AppState,
    c: &ResolvedWardrobe,
    persona: &CompanionPersona,
    session_id: Uuid,
    facts: &TurnFacts,
    recent_scene: &str,
) -> Dressed {
    use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
    let worn = facts.last_worn();
    let asked = facts.asked.as_ref().map(|a| a.asked.as_str());
    let payload = steward_payload(
        persona,
        worn.as_ref(),
        asked,
        facts.picture_state().as_deref(),
        facts.scene.as_deref(),
        facts.picture_last_scene(),
        &facts.now,
        recent_scene,
        &facts.user_line(),
    );
    let audit = |status, generation_id: Option<&str>| {
        steward_audit(
            persona,
            worn.as_ref(),
            asked,
            &facts.now,
            status,
            generation_id,
        )
    };
    let mut failures = Vec::new();
    // The generation id of the last attempt that answered.
    let mut generation_id: Option<String> = None;
    for model_id in std::iter::once(&c.model).chain(&c.fallback_model) {
        let req = ChatRequest {
            model: model_id.clone(),
            fallback_model: vec![],
            messages: vec![
                ChatMessage {
                    role: "system".into(),
                    content: c.steward_prompt.clone(),
                },
                ChatMessage {
                    role: "user".into(),
                    content: payload.clone(),
                },
            ],
            temperature: c.temperature as f32,
            max_tokens: c.max_tokens,
            sampling: c.sampling,
            task: Some(WARDROBE_TASK.into()),
            ..Default::default()
        };
        let limit = state.model_config.deadline(WARDROBE_TASK);
        let resp = match tokio::time::timeout(limit, state.openrouter.execute(req)).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                tracing::warn!(model = %model_id, error = %e, "wardrobe: model error; next");
                failures.push(AttemptFailure::from_llm_error(WARDROBE_TASK, model_id, &e));
                continue;
            }
            Err(_) => {
                tracing::warn!(model = %model_id, "wardrobe: timeout; next");
                failures.push(filter_timeout_failure(WARDROBE_TASK, model_id, limit));
                continue;
            }
        };
        generation_id = super::record_generation(
            &state.pool,
            super::GenerationRecord {
                task: WARDROBE_TASK,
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
        let clothing = sanitize_inner_state(&resp.reply);
        if clothing.is_empty() {
            tracing::warn!(model = %model_id, "wardrobe: empty answer; next");
            continue;
        }
        return Dressed {
            clothing: Some(clothing),
            audit: audit("ok", generation_id.as_deref()),
            failures,
        };
    }
    Dressed {
        clothing: None,
        audit: audit("exhausted", generation_id.as_deref()),
        failures,
    }
}

/// A trimmed, non-blank string, else `None`.
fn present(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// The composer's rule for `[最近场景]` and `[对方最新消息]`: the text as
/// given, `（无）` when blank.
fn verbatim(s: &str) -> &str {
    if s.trim().is_empty() {
        NONE
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::Wearer;
    use eros_engine_core::persona::{PersonaGenome, PersonaInstance, PersonaItem};

    /// A persona whose `art_metadata` is `art`.
    fn test_persona_with_art(art: serde_json::Value) -> CompanionPersona {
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

    /// A persona whose `art_metadata` holds these string keys.
    fn test_persona_with_meta(pairs: &[(&str, &str)]) -> CompanionPersona {
        test_persona_with_art(serde_json::Value::Object(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.to_string())))
                .collect(),
        ))
    }

    fn taipei_evening() -> NowContext {
        NowContext {
            now: "2026-11-28T13:05:00Z".parse().unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn payload_has_every_section_in_order() {
        let p = test_persona_with_meta(&[
            ("appearance", "auburn hair"),
            ("clothing", "平时穿白衬衫配百褶裙"),
            ("timezone", "Asia/Taipei"),
        ]);
        let worn = LastWorn {
            clothing: "米色开衫".into(),
            source: Some("steward".into()),
            wear: None,
            minutes: 10,
        };
        let s = steward_payload(
            &p,
            Some(&worn),
            None,
            Some("短途旅游；在坐火车"),
            None,
            None,
            &taipei_evening(),
            "SCENE",
            "LATEST",
        );
        assert_eq!(s, EVERY_SECTION);
    }

    /// Spec 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
    /// design.md §6: `[幸运色]` right after `[穿搭设定]`, in the audit too;
    /// without the key, or with a blank or wrong-shaped one, neither changes.
    #[test]
    fn the_lucky_color_follows_the_brief() {
        let worn = LastWorn {
            clothing: "米色开衫".into(),
            source: Some("steward".into()),
            wear: None,
            minutes: 10,
        };
        let build = |p: &CompanionPersona| {
            steward_payload(
                p,
                Some(&worn),
                None,
                Some("短途旅游；在坐火车"),
                None,
                None,
                &taipei_evening(),
                "SCENE",
                "LATEST",
            )
        };
        let meta = [
            ("appearance", "auburn hair"),
            ("clothing", "平时穿白衬衫配百褶裙"),
            ("timezone", "Asia/Taipei"),
        ];
        let mut with = test_persona_with_meta(&meta);
        with.genome.art_metadata["lucky_color"] = serde_json::json!(" 红色 ");
        assert_eq!(
            build(&with),
            EVERY_SECTION.replace(
                "平时穿白衬衫配百褶裙\n\n[衣柜]",
                "平时穿白衬衫配百褶裙\n\n[幸运色]\n红色\n\n[衣柜]"
            )
        );
        let now = taipei_evening();
        assert_eq!(
            steward_audit(&with, Some(&worn), None, &now, "ok", None)["lucky_color"],
            "红色"
        );
        for absent in [serde_json::json!(""), serde_json::json!(7)] {
            let mut p = test_persona_with_meta(&meta);
            p.genome.art_metadata["lucky_color"] = absent;
            assert_eq!(build(&p), EVERY_SECTION);
            assert!(steward_audit(&p, Some(&worn), None, &now, "ok", None)
                .get("lucky_color")
                .is_none());
        }
    }

    /// The steward payload for `p`, with the sections of [`EVERY_SECTION`].
    fn payload_for(p: &CompanionPersona) -> String {
        let worn = LastWorn {
            clothing: "米色开衫".into(),
            source: Some("steward".into()),
            wear: None,
            minutes: 10,
        };
        steward_payload(
            p,
            Some(&worn),
            None,
            Some("短途旅游；在坐火车"),
            None,
            None,
            &taipei_evening(),
            "SCENE",
            "LATEST",
        )
    }

    fn audit_for(p: &CompanionPersona) -> serde_json::Value {
        let worn = LastWorn {
            clothing: "米色开衫".into(),
            source: Some("steward".into()),
            wear: None,
            minutes: 10,
        };
        steward_audit(p, Some(&worn), None, &taipei_evening(), "ok", None)
    }

    const LEANINGS_META: [(&str, &str); 3] = [
        ("appearance", "auburn hair"),
        ("clothing", "平时穿白衬衫配百褶裙"),
        ("timezone", "Asia/Taipei"),
    ];

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §8.1: `[穿衣倾向]` right after `[幸运色]` (after `[穿搭设定]` without
    /// one), one line per key in the table's order.
    #[test]
    fn the_leanings_follow_the_lucky_color() {
        let mut with = test_persona_with_meta(&LEANINGS_META);
        with.genome.art_metadata["lucky_color"] = serde_json::json!("红色");
        with.genome.art_metadata["fear_cold"] = serde_json::json!(true);
        with.genome.art_metadata["fear_heat"] = serde_json::json!(true);
        with.genome.art_metadata["decorum"] = serde_json::json!("love");
        assert_eq!(
            payload_for(&with),
            EVERY_SECTION.replace(
                "平时穿白衬衫配百褶裙\n\n[衣柜]",
                "平时穿白衬衫配百褶裙\n\n[幸运色]\n红色\n\n[穿衣倾向]\n怕冷\n怕热\n爱体面\n\n[衣柜]"
            )
        );

        // Without a lucky colour the section follows `[穿搭设定]`.
        let mut plain = test_persona_with_meta(&LEANINGS_META);
        plain.genome.art_metadata["fear_cold"] = serde_json::json!(true);
        plain.genome.art_metadata["fear_heat"] = serde_json::json!(true);
        plain.genome.art_metadata["decorum"] = serde_json::json!("love");
        assert_eq!(
            payload_for(&plain),
            EVERY_SECTION.replace(
                "平时穿白衬衫配百褶裙\n\n[衣柜]",
                "平时穿白衬衫配百褶裙\n\n[穿衣倾向]\n怕冷\n怕热\n爱体面\n\n[衣柜]"
            )
        );

        // Each key alone, and `decorum: dislike`.
        for (key, val, line) in [
            ("fear_cold", serde_json::json!(true), "怕冷"),
            ("fear_heat", serde_json::json!(true), "怕热"),
            ("decorum", serde_json::json!("love"), "爱体面"),
            ("decorum", serde_json::json!("dislike"), "不在乎体面"),
        ] {
            let mut p = test_persona_with_meta(&LEANINGS_META);
            p.genome.art_metadata[key] = val;
            assert_eq!(
                payload_for(&p),
                EVERY_SECTION.replace(
                    "平时穿白衬衫配百褶裙\n\n[衣柜]",
                    &format!("平时穿白衬衫配百褶裙\n\n[穿衣倾向]\n{line}\n\n[衣柜]")
                ),
                "{key}"
            );
        }
        assert_eq!(
            leanings(&with).as_deref(),
            Some("怕冷\n怕热\n爱体面"),
            "lines joined by a newline"
        );
    }

    #[test]
    fn no_leanings_no_section() {
        let bare = test_persona_with_meta(&LEANINGS_META);
        assert_eq!(payload_for(&bare), EVERY_SECTION);
        assert_eq!(leanings(&bare), None);
        for (key, val) in [
            ("fear_cold", serde_json::json!(false)),
            ("fear_cold", serde_json::json!("yes")),
            ("fear_heat", serde_json::json!(false)),
            ("fear_heat", serde_json::json!(1)),
            ("decorum", serde_json::json!("neutral")),
            ("decorum", serde_json::json!(true)),
            ("decorum", serde_json::json!("Love")),
            ("decorum", serde_json::json!("")),
            ("decorum", serde_json::Value::Null),
        ] {
            let mut p = test_persona_with_meta(&LEANINGS_META);
            p.genome.art_metadata[key] = val.clone();
            assert_eq!(payload_for(&p), EVERY_SECTION, "{key}: {val}");
            assert_eq!(leanings(&p), None, "{key}: {val}");
            let audit = audit_for(&p);
            for field in ["fear_cold", "fear_heat", "decorum"] {
                assert!(audit.get(field).is_none(), "{key}: {val}: {audit}");
            }
        }
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §5.5.
    #[test]
    fn the_underwear_key_is_a_leaning_after_decorum() {
        let with = |meta: serde_json::Value| {
            let mut p = test_persona_with_meta(&LEANINGS_META);
            for (k, v) in meta.as_object().unwrap() {
                p.genome.art_metadata[k] = v.clone();
            }
            p
        };
        let love = with(serde_json::json!({"underwear": "love"}));
        assert_eq!(leanings(&love).as_deref(), Some("爱穿好看的内衣"));
        assert_eq!(audit_for(&love)["underwear"], "love");
        let dislike = with(serde_json::json!({"decorum": "love", "underwear": "dislike"}));
        assert_eq!(leanings(&dislike).as_deref(), Some("爱体面\n不爱穿内衣"));
        assert_eq!(audit_for(&dislike)["underwear"], "dislike");
        for other in [
            serde_json::json!("neutral"),
            serde_json::json!("Love"),
            serde_json::json!(true),
            serde_json::Value::Null,
        ] {
            let p = with(serde_json::json!({ "underwear": other }));
            assert_eq!(payload_for(&p), EVERY_SECTION, "{other}");
            assert_eq!(leanings(&p), None, "{other}");
            assert!(audit_for(&p).get("underwear").is_none(), "{other}");
        }
    }

    /// The audit records each key only when its line was sent.
    #[test]
    fn the_audit_records_the_leanings_it_sent() {
        let mut all = test_persona_with_meta(&LEANINGS_META);
        all.genome.art_metadata["fear_cold"] = serde_json::json!(true);
        all.genome.art_metadata["fear_heat"] = serde_json::json!(true);
        all.genome.art_metadata["decorum"] = serde_json::json!("love");
        let audit = audit_for(&all);
        assert_eq!(audit["fear_cold"], true);
        assert_eq!(audit["fear_heat"], true);
        assert_eq!(audit["decorum"], "love");

        let mut p = test_persona_with_meta(&LEANINGS_META);
        p.genome.art_metadata["decorum"] = serde_json::json!("dislike");
        let audit = audit_for(&p);
        assert_eq!(audit["decorum"], "dislike");
        assert!(audit.get("fear_cold").is_none());
        assert!(audit.get("fear_heat").is_none());

        let mut p = test_persona_with_meta(&LEANINGS_META);
        p.genome.art_metadata["fear_heat"] = serde_json::json!(true);
        let audit = audit_for(&p);
        assert_eq!(audit["fear_heat"], true);
        assert!(audit.get("fear_cold").is_none());
        assert!(audit.get("decorum").is_none());
    }

    const NO_UNDERWEAR_LINE: &str = "这个世界没有人穿内衣";
    const NO_OUTERWEAR_LINE: &str = "这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣";
    const LEAF_CLOTHES_LINE: &str = "这个世界的衣服只有树叶做的";
    const NATURE_LINE: &str = "她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走";

    /// The [`LEANINGS_META`] persona with `art` laid over it.
    fn persona_with(art: serde_json::Value) -> CompanionPersona {
        let mut p = test_persona_with_meta(&LEANINGS_META);
        for (k, v) in art.as_object().unwrap() {
            p.genome.art_metadata[k] = v.clone();
        }
        p
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §5.3, §4.3: `[世界规则]`
    /// right before `[衣柜]`, the line of each of the four kinds of world,
    /// and several joined with `；` in the card's order; in the audit too.
    #[test]
    fn the_world_rules_precede_the_wardrobe() {
        use serde_json::json;
        for (setting, line) in [
            (json!("no_underwear"), NO_UNDERWEAR_LINE.to_string()),
            (json!("no_outerwear"), NO_OUTERWEAR_LINE.to_string()),
            (json!("leaf_clothes"), LEAF_CLOTHES_LINE.to_string()),
            (json!("nature"), NATURE_LINE.to_string()),
            (json!("steppe"), NATURE_LINE.to_string()),
            (json!("seaside"), NATURE_LINE.to_string()),
            (json!("remote_island"), NATURE_LINE.to_string()),
            (json!("wild_west"), NATURE_LINE.to_string()),
            (json!("drowned_world"), NATURE_LINE.to_string()),
            (json!("frozen"), NATURE_LINE.to_string()),
            // A member without a line adds nothing, in either order.
            (json!(["modern", "frozen"]), NATURE_LINE.to_string()),
            (json!(["seaside", "fantasy"]), NATURE_LINE.to_string()),
            (
                json!(["dream", "no_underwear", "artists"]),
                NO_UNDERWEAR_LINE.to_string(),
            ),
            // Two joined, in the card's order.
            (
                json!(["no_underwear", "leaf_clothes"]),
                format!("{NO_UNDERWEAR_LINE}；{LEAF_CLOTHES_LINE}"),
            ),
            (
                json!(["leaf_clothes", "no_underwear"]),
                format!("{LEAF_CLOTHES_LINE}；{NO_UNDERWEAR_LINE}"),
            ),
            (
                json!(["seaside", "no_outerwear"]),
                format!("{NATURE_LINE}；{NO_OUTERWEAR_LINE}"),
            ),
            (
                json!(["no_outerwear", "fantasy", "seaside"]),
                format!("{NO_OUTERWEAR_LINE}；{NATURE_LINE}"),
            ),
            // Two nature places say the line once.
            (json!(["nature", "steppe"]), NATURE_LINE.to_string()),
        ] {
            let p = persona_with(json!({ "setting": setting }));
            assert_eq!(
                payload_for(&p),
                EVERY_SECTION.replace(
                    "平时穿白衬衫配百褶裙\n\n[衣柜]",
                    &format!("平时穿白衬衫配百褶裙\n\n[世界规则]\n{line}\n\n[衣柜]")
                ),
                "{setting}"
            );
            assert_eq!(audit_for(&p)["world_rules"], line, "{setting}");
        }

        // After `[幸运色]` and `[穿衣倾向]` when the card has them.
        let p = persona_with(json!({
            "setting": ["no_outerwear", "nature"],
            "lucky_color": "红色",
            "fear_cold": true,
            "underwear": "love",
        }));
        assert_eq!(
            payload_for(&p),
            EVERY_SECTION.replace(
                "平时穿白衬衫配百褶裙\n\n[衣柜]",
                &format!(
                    "平时穿白衬衫配百褶裙\n\n[幸运色]\n红色\n\n[穿衣倾向]\n怕冷\n爱穿好看的内衣\n\n\
                     [世界规则]\n{NO_OUTERWEAR_LINE}；{NATURE_LINE}\n\n[衣柜]"
                )
            )
        );
    }

    /// §5.3: with no clothing line among her worlds the payload is the one
    /// a card without `setting` gets, byte for byte, and the audit has no
    /// `world_rules`.
    #[test]
    fn no_world_line_no_section() {
        use serde_json::json;
        for setting in [
            json!("modern"),
            json!("fantasy"),
            json!("cyberpunk"),
            json!("space"),
            json!("no_toilets"),
            json!("atlantis"),
            json!("no_firearms"),
            json!("always_raining"),
            json!("artists"),
            json!("agrarian"),
            json!(["modern", "fantasy", "artists"]),
            json!(["shang", "fantasy", "no_firearms"]),
            json!(7),
        ] {
            let p = persona_with(json!({ "setting": setting }));
            assert_eq!(payload_for(&p), EVERY_SECTION, "{setting}");
            assert_eq!(world_rules(&p), None, "{setting}");
            assert!(audit_for(&p).get("world_rules").is_none(), "{setting}");
        }
        let bare = test_persona_with_meta(&LEANINGS_META);
        assert_eq!(payload_for(&bare), EVERY_SECTION);
        assert!(audit_for(&bare).get("world_rules").is_none());
    }

    /// §5.3: with `no_underwear` among her worlds the `underwear` key says
    /// nothing to the steward; under every other clothing line it does.
    #[test]
    fn the_underwear_key_is_silent_in_no_underwear() {
        use serde_json::json;
        for setting in [
            json!("no_underwear"),
            json!(["modern", "no_underwear"]),
            json!(["no_underwear", "seaside"]),
        ] {
            for taste in ["love", "dislike"] {
                let p = persona_with(json!({ "setting": setting, "underwear": taste }));
                assert_eq!(leanings(&p), None, "{setting} {taste}");
                assert!(audit_for(&p).get("underwear").is_none(), "{setting}");
                // The payload is the one the card gets without the key.
                assert_eq!(
                    payload_for(&p),
                    payload_for(&persona_with(json!({ "setting": setting }))),
                    "{setting} {taste}"
                );
                // The other leanings stay.
                let p = persona_with(json!({
                    "setting": setting, "underwear": taste, "fear_cold": true, "decorum": "love",
                }));
                assert_eq!(leanings(&p).as_deref(), Some("怕冷\n爱体面"), "{setting}");
                assert!(audit_for(&p).get("underwear").is_none(), "{setting}");
            }
        }
        for setting in [
            json!("no_outerwear"),
            json!("leaf_clothes"),
            json!("nature"),
            json!("modern"),
        ] {
            let p = persona_with(json!({ "setting": setting, "underwear": "dislike" }));
            assert_eq!(leanings(&p).as_deref(), Some("不爱穿内衣"), "{setting}");
            assert_eq!(audit_for(&p)["underwear"], "dislike", "{setting}");
        }
    }

    /// §5.3: with `unclothed` among her worlds the engine dresses her in
    /// nothing, whatever line another member has, so the steward is not
    /// asked; without it the engine writes no line and the steward is.
    #[test]
    fn unclothed_still_bypasses_the_steward() {
        use eros_engine_core::types::{ActionPlan, ActionType, ImageRef, ReplyStyle};
        use serde_json::json;
        let plan = ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let facts = |setting: &serde_json::Value| TurnFacts {
            engine_clothing: crate::prompt::world_clothing(&persona_with(
                json!({ "setting": setting }),
            )),
            ..Default::default()
        };
        for setting in [
            json!("unclothed"),
            json!(["unclothed", "no_underwear"]),
            json!(["no_outerwear", "unclothed"]),
            json!(["leaf_clothes", "unclothed", "fantasy"]),
            json!(["seaside", "unclothed"]),
        ] {
            let f = facts(&setting);
            assert_eq!(
                f.engine_clothing.as_deref(),
                Some(crate::prompt::NOTHING_ON),
                "{setting}"
            );
            assert!(!f.needs_steward(&plan), "{setting}");
        }
        for setting in [
            json!("no_underwear"),
            json!("no_outerwear"),
            json!("leaf_clothes"),
            json!("nature"),
            json!(["no_underwear", "leaf_clothes"]),
            json!(["seaside", "no_outerwear"]),
        ] {
            let f = facts(&setting);
            assert_eq!(f.engine_clothing, None, "{setting}");
            assert!(f.needs_steward(&plan), "{setting}");
        }
    }

    /// The payload [`payload_has_every_section_in_order`] builds.
    const EVERY_SECTION: &str =
        "[人物外观]\nauburn hair\n\n[穿搭设定]\n平时穿白衬衫配百褶裙\n\n[衣柜]\n（无）\n\n\
         [上次穿着]\n米色开衫（10 分钟前）\n\n[此刻状态]\n短途旅游；在坐火车\n\n\
         [此刻时间]\n2026-11-28（周六）21:05，晚上\n\n[最近场景]\nSCENE\n\n[对方最新消息]\nLATEST";

    /// Spec 2026-12-03-scene-director-and-secretary-design.md §5:
    /// `[此刻所在]` follows `[此刻状态]` (the slot, when there is no state)
    /// and precedes `[此刻时间]`; blank is absent.
    #[test]
    fn steward_payload_places_the_scene_after_the_state() {
        let p = test_persona_with_meta(&[
            ("appearance", "auburn hair"),
            ("clothing", "平时穿白衬衫配百褶裙"),
            ("timezone", "Asia/Taipei"),
        ]);
        let worn = LastWorn {
            clothing: "米色开衫".into(),
            source: Some("steward".into()),
            wear: None,
            minutes: 10,
        };
        let payload = |state: Option<&str>, place: Option<&str>| {
            steward_payload(
                &p,
                Some(&worn),
                None,
                state,
                place,
                None,
                &taipei_evening(),
                "SCENE",
                "LATEST",
            )
        };
        let with = payload(Some("短途旅游；在坐火车"), Some("在山顶"));
        assert!(
            with.contains("[此刻状态]\n短途旅游；在坐火车\n\n[此刻所在]\n在山顶\n\n[此刻时间]"),
            "{with}"
        );
        assert_eq!(with.replace("[此刻所在]\n在山顶\n\n", ""), EVERY_SECTION);
        let stateless = payload(None, Some("在山顶"));
        assert!(
            stateless
                .contains("[上次穿着]\n米色开衫（10 分钟前）\n\n[此刻所在]\n在山顶\n\n[此刻时间]"),
            "{stateless}"
        );
        assert_eq!(payload(Some("短途旅游；在坐火车"), None), EVERY_SECTION);
        assert_eq!(
            payload(Some("短途旅游；在坐火车"), Some("  ")),
            EVERY_SECTION
        );
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §4.3:
    /// `[刚才所在]` sits where `[此刻所在]` would, before `[此刻时间]`.
    #[test]
    fn the_steward_reads_the_carried_place() {
        let p = steward_payload(
            &test_persona_with_meta(&[]),
            None,
            None,
            Some("慢跑"),
            None,
            Some("在地铁上"),
            &taipei_evening(),
            "s",
            "m",
        );
        assert!(
            p.contains("[此刻状态]\n慢跑\n\n[刚才所在]\n在地铁上\n\n[此刻时间]"),
            "{p}"
        );
    }

    #[test]
    fn payload_writes_none_for_empty_sections_and_drops_the_state() {
        let p = test_persona_with_meta(&[]);
        let s = steward_payload(
            &p,
            None,
            None,
            None,
            None,
            None,
            &NowContext::default(),
            "  ",
            "",
        );
        for label in [
            "人物外观",
            "穿搭设定",
            "衣柜",
            "上次穿着",
            "最近场景",
            "对方最新消息",
        ] {
            assert!(s.contains(&format!("[{label}]\n（无）")), "{label}: {s}");
        }
        assert!(!s.contains("[此刻状态]"));
    }

    #[test]
    fn payload_reads_a_wrong_shaped_brief_as_absent() {
        let p = test_persona_with_art(serde_json::json!({ "clothing": ["a", "b"] }));
        let s = steward_payload(
            &p,
            None,
            None,
            None,
            None,
            None,
            &NowContext::default(),
            "S",
            "L",
        );
        assert!(s.contains("[穿搭设定]\n（无）"));
    }

    #[test]
    fn payload_lists_her_clothing_items() {
        let mut p = test_persona_with_meta(&[]);
        p.items = vec![
            PersonaItem {
                kind: ItemKind::Clothing,
                name: "红色旗袍".into(),
                gifted: true,
            },
            PersonaItem {
                kind: ItemKind::Item,
                name: "吉他".into(),
                gifted: false,
            },
        ];
        let s = steward_payload(
            &p,
            None,
            None,
            None,
            None,
            None,
            &NowContext::default(),
            "S",
            "L",
        );
        assert!(s.contains("[衣柜]\n「红色旗袍」（对方送的）\n\n"), "{s}");
    }

    #[test]
    fn audit_holds_the_sections_as_sent() {
        let mut p =
            test_persona_with_meta(&[("clothing", " 只穿裙子 "), ("timezone", "Asia/Taipei")]);
        p.items = vec![PersonaItem {
            kind: ItemKind::Clothing,
            name: "白色开衫".into(),
            gifted: false,
        }];
        let worn = LastWorn {
            clothing: "毛衣".into(),
            source: None,
            wear: None,
            minutes: 10,
        };
        let now = taipei_evening();
        let a = steward_audit(&p, Some(&worn), None, &now, "ok", Some("gen_1"));
        assert_eq!(
            a,
            serde_json::json!({
                "status": "ok",
                "generation_id": "gen_1",
                "brief": "只穿裙子",
                "items": "「白色开衫」",
                "last_worn": "毛衣（10 分钟前）",
                "now": "2026-11-28（周六）21:05，晚上",
            })
        );
        let s = steward_payload(&p, Some(&worn), None, None, None, None, &now, "S", "L");
        for (label, key) in [
            ("穿搭设定", "brief"),
            ("衣柜", "items"),
            ("上次穿着", "last_worn"),
            ("此刻时间", "now"),
        ] {
            let body = a[key].as_str().unwrap();
            assert!(
                s.contains(&format!("[{label}]\n{body}\n\n")),
                "{label}: {s}"
            );
        }
    }

    /// Spec 2026-12-01-ask-wear-design.md §9: a last picture whose clothing
    /// slot was empty reads as `（无）` in the payload and `""` in the audit.
    #[test]
    fn a_last_picture_with_an_empty_slot_reads_as_none() {
        let p = test_persona_with_meta(&[]);
        let worn = LastWorn {
            clothing: String::new(),
            source: None,
            wear: Some("favorite".into()),
            minutes: 10,
        };
        let s = steward_payload(
            &p,
            Some(&worn),
            None,
            None,
            None,
            None,
            &NowContext::default(),
            "S",
            "L",
        );
        assert!(s.contains("[上次穿着]\n（无）\n\n"), "{s}");
        let a = steward_audit(&p, Some(&worn), None, &taipei_evening(), "ok", None);
        assert_eq!(a["last_worn"], "");
    }

    /// Spec 2026-12-01-ask-wear-design.md §8: with the steward on the payload
    /// gains `[对方想让她换上]` right after `[上次穿着]`; without an ask it is
    /// the payload [`payload_has_every_section_in_order`] pins.
    #[test]
    fn payload_carries_the_ask_after_the_last_picture() {
        let p = test_persona_with_meta(&[]);
        let s = steward_payload(
            &p,
            None,
            Some("女仆装"),
            None,
            None,
            None,
            &NowContext::default(),
            "S",
            "L",
        );
        assert!(
            s.contains("[上次穿着]\n（无）\n\n[对方想让她换上]\n女仆装\n\n"),
            "{s}"
        );
        let p = test_persona_with_meta(&[
            ("appearance", "auburn hair"),
            ("clothing", "平时穿白衬衫配百褶裙"),
            ("timezone", "Asia/Taipei"),
        ]);
        let worn = LastWorn {
            clothing: "米色开衫".into(),
            source: Some("steward".into()),
            wear: None,
            minutes: 10,
        };
        let s = steward_payload(
            &p,
            Some(&worn),
            None,
            Some("短途旅游；在坐火车"),
            None,
            None,
            &taipei_evening(),
            "SCENE",
            "LATEST",
        );
        assert_eq!(s, EVERY_SECTION);
        assert!(!s.contains("对方想让她换上"), "{s}");
    }

    /// The audit records the ask as sent, and only when there is one.
    #[test]
    fn audit_records_the_ask() {
        let p = test_persona_with_meta(&[]);
        let now = taipei_evening();
        let a = steward_audit(&p, None, Some("女仆装"), &now, "ok", None);
        assert_eq!(a["asked"], "女仆装", "{a}");
        let a = steward_audit(&p, None, None, &now, "ok", None);
        assert!(a.get("asked").is_none(), "{a}");
    }

    /// A persona of `wearer`, a romance-compatible pair or not, at
    /// `chemistry`, not a virgin.
    fn water(wearer: Wearer, compatible: bool, chemistry: f64) -> WaterWear {
        WaterWear {
            romance_compatible: compatible,
            wearer,
            virgin: false,
            chemistry,
            coin: true,
            cold: false,
            decorum: Default::default(),
        }
    }

    /// Spec 2026-12-05-sauna-ladder-and-ask-wear-fkk-design.md §4, §6: an
    /// asked-for towel reads compatibility alone, never the sauna's ladder,
    /// and a yukata is its words.
    #[test]
    fn an_asked_for_towel_is_off_the_sauna_ladder_and_a_yukata_is_its_words() {
        for chemistry in [0.0, 0.2, 0.5, 0.97] {
            let ask = |compatible| {
                asked_wear(
                    Some(WearStyle::Towel),
                    None,
                    &water(Wearer::Female, compatible, chemistry),
                    None,
                )
                .engine
            };
            assert_eq!(ask(true).as_deref(), Some("身上只松松地裹着一条浴巾"));
            assert_eq!(ask(false).as_deref(), Some("身上只裹着一条浴巾"));
        }
        assert_eq!(
            asked_wear(
                Some(WearStyle::Yukata),
                None,
                &water(Wearer::Female, true, 0.5),
                None
            ),
            AskedWear {
                wear: "yukata",
                engine: None,
                asked: "日式浴衣".into(),
                fallback: Some("日式浴衣".into()),
            }
        );
    }

    /// Spec 2026-12-01-ask-wear-design.md §8, the table.
    #[test]
    fn asked_wear_by_style() {
        use WearStyle::*;
        let her = water(Wearer::Female, true, 0.97);
        let ask = |style, name, w: &WaterWear| asked_wear(style, name, w, None);

        // A swimsuit: the ladder without its naked rung.
        let a = ask(Some(Swimsuit), None, &her);
        assert_eq!(a.engine.as_deref(), Some("String bikini"));
        assert_eq!(a.fallback.as_deref(), Some("String bikini"));
        assert_eq!((a.asked.as_str(), a.wear), ("泳衣", "swimsuit"));
        let a = ask(Some(Swimsuit), None, &water(Wearer::Male, true, 0.97));
        assert_eq!(a.engine.as_deref(), Some("swim briefs"));
        let a = ask(Some(Swimsuit), None, &water(Wearer::Female, false, 0.97));
        assert_eq!(a.engine.as_deref(), Some("plain one-piece swimsuit"));
        // A gender the ladder does not dress: the steward's, else 泳衣.
        let a = ask(Some(Swimsuit), None, &water(Wearer::Other, true, 0.97));
        assert_eq!(a.engine, None);
        assert_eq!(a.fallback.as_deref(), Some("泳衣"));
        assert_eq!(a.asked, "泳衣");

        // A towel: the two towel lines.
        let a = ask(Some(Towel), None, &her);
        assert_eq!(a.engine.as_deref(), Some("身上只松松地裹着一条浴巾"));
        assert_eq!(a.fallback, a.engine);
        assert_eq!((a.asked.as_str(), a.wear), ("浴巾", "towel"));
        let a = ask(Some(Towel), None, &water(Wearer::Female, false, 0.97));
        assert_eq!(a.engine.as_deref(), Some("身上只裹着一条浴巾"));
        assert_eq!(a.fallback, a.engine);

        // A few leaves (spec 2026-12-09-world-classes-six-together-actions-
        // leaf-makeup-thunder-design.md §3): the engine's line for any pair.
        for w in [&her, &water(Wearer::Female, false, 0.97)] {
            let a = ask(Some(Leaf), None, w);
            assert_eq!(a.engine.as_deref(), Some("身上只用几片树叶遮着"));
            assert_eq!(a.fallback, a.engine);
            assert_eq!(a.wear, "leaf");
        }

        // Foam (spec 2027-01-01-ask-wear-foam-design.md): the engine's line
        // for any pair.
        for w in [&her, &water(Wearer::Female, false, 0.97)] {
            let a = ask(Some(Foam), None, w);
            assert_eq!(a.engine.as_deref(), Some("身上只用泡沫遮着"));
            assert_eq!(a.fallback, a.engine);
            assert_eq!(a.wear, "foam");
        }

        assert_eq!(
            ask(Some(Maid), None, &her),
            AskedWear {
                wear: "maid",
                engine: None,
                asked: "女仆装".into(),
                fallback: Some("女仆装".into()),
            }
        );
        // `favorite` names no garment: the steward's, else the plan's.
        let a = ask(Some(Favorite), None, &her);
        assert_eq!(
            (a.engine, a.asked.as_str(), a.fallback, a.wear),
            (None, "她最喜欢的那身衣服", None, "favorite")
        );
        let a = ask(None, None, &her);
        assert_eq!(
            (a.engine, a.asked.as_str(), a.fallback, a.wear),
            (None, "她自己挑的一身", None, "none")
        );
        let a = ask(Some(Custom), Some("白衬衫配百褶裙"), &her);
        assert_eq!(
            (a.engine, a.asked.as_str(), a.fallback.as_deref(), a.wear),
            (
                None,
                "「白衬衫配百褶裙」",
                Some("「白衬衫配百褶裙」"),
                "custom"
            )
        );
        // A custom without a name reads as an ask without a style (Review
        // Focus 1).
        let a = ask(Some(Custom), None, &her);
        assert_eq!(
            (a.engine, a.asked.as_str(), a.fallback, a.wear),
            (None, "她自己挑的一身", None, "custom")
        );

        for style in WearStyle::ALL {
            if matches!(
                style,
                Swimsuit | Towel | Leaf | Foam | Topless | Favorite | Custom
            ) {
                continue;
            }
            let a = ask(Some(style), None, &her);
            let zh = style.zh().unwrap();
            assert_eq!(a.engine, None, "{style:?}");
            assert_eq!(a.asked, zh, "{style:?}");
            assert_eq!(a.fallback.as_deref(), Some(zh), "{style:?}");
            assert_eq!(a.wear, style.as_str(), "{style:?}");
        }
    }

    /// Spec 2026-12-01-ask-wear-design.md §8: `topless` over the last
    /// picture, for any gender; a `wear` row with an empty slot reads as no
    /// last picture (Review Focus 3).
    #[test]
    fn topless_over_the_last_picture() {
        let last = |clothing: &str, wear: &str| LastWorn {
            clothing: clothing.into(),
            source: Some("engine".into()),
            wear: Some(wear.into()),
            minutes: 10,
        };
        const WRAPPED: &str = "上身什么都没穿，下半身还是原来的：女仆装";
        for wearer in [Wearer::Female, Wearer::Male, Wearer::Other] {
            let w = water(wearer, true, 0.97);
            let topless = |l: Option<&LastWorn>| {
                let a = asked_wear(Some(WearStyle::Topless), None, &w, l);
                assert_eq!(a.engine, None);
                assert_eq!(a.wear, "topless");
                assert_eq!(
                    a.asked,
                    "上空：上身什么都不穿，下半身保持 [上次穿着] 的样子"
                );
                a.fallback
            };
            assert_eq!(topless(None).as_deref(), Some("上身什么都没穿"));
            assert_eq!(
                topless(Some(&last("女仆装", "maid"))).as_deref(),
                Some(WRAPPED),
                "{wearer:?}"
            );
            assert_eq!(
                topless(Some(&last(WRAPPED, "topless"))).as_deref(),
                Some(WRAPPED),
                "{wearer:?}"
            );
            assert_eq!(
                topless(Some(&last("", "favorite"))).as_deref(),
                Some("上身什么都没穿"),
                "{wearer:?}"
            );
        }
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §4: the outfit is kept
    /// into every wet kind outside the naturism and passion groups, a sauna
    /// and sunbathing.
    #[test]
    fn an_outfit_is_kept_into_every_wet_kind_but_naturism_and_passion() {
        use eros_engine_core::events::EventKind::*;
        for k in [
            SwimmingTogether,
            ScubaDivingTogether,
            SurfingTogether,
            WindsurfingTogether,
            HotSpringTogether,
            SaunaTogether,
            SunbathingTogether,
        ] {
            assert!(keeps_into_the_water(k), "{k:?}");
        }
        for k in [
            FreeDivingTogether,
            BodyWashingTogether,
            HotTubTogether,
            JoggingTogether,
        ] {
            assert!(!keeps_into_the_water(k), "{k:?}");
        }
    }

    #[test]
    fn audit_writes_the_empty_string_for_none_and_no_generation_id_when_none_answered() {
        let p = test_persona_with_meta(&[]);
        let a = steward_audit(&p, None, None, &taipei_evening(), "exhausted", None);
        assert_eq!(a["status"], "exhausted");
        assert!(a.get("generation_id").is_none(), "{a}");
        for key in ["brief", "items", "last_worn"] {
            assert_eq!(a[key], "", "{key}: {a}");
        }
    }
}
