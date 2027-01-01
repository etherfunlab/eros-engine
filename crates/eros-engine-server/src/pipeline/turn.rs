// SPDX-License-Identifier: AGPL-3.0-only
//! The facts of one turn, in one object that the reply prompt and the picture
//! composer both render from, built by every entrance that builds a reply or a
//! picture; the 1:1 turn fills all of it (spec 2026-12-04-turn-facts-and-
//! scene-state-design.md §4.1, §4.6). It sits beside the judge's `ActionPlan`
//! and never replaces it: the plan is the verdict, this is what is settled
//! after it.

use uuid::Uuid;

use eros_engine_core::events::Undress;
use eros_engine_core::types::{Accessory, ActionPlan, ActionResponse, UserAction};
use eros_engine_store::image_events::LastWorn;
use eros_engine_store::scene_state::{SceneBefore, StoredPlace};

use super::handlers::build_image_preamble;
use super::wardrobe::{AskedWear, Dressed, BY_ENGINE, BY_PLAN, BY_STEWARD};
use crate::prompt::{composer_user_text, half_over, EventLines, NowContext};

/// How long after a write a stored place or outfit counts for the prompts
/// that read it: the steward's `[上次穿着]`, the outfit a reply carries, and
/// the `刚才所在` of a reply and a picture (spec 2026-12-04-turn-facts-and-
/// scene-state-design.md §6.3).
pub(crate) const WINDOW_MINUTES: i32 = 45;

/// Whether a value written `seconds_ago` seconds before the turn's moment is
/// inside the window, its lower edge included.
pub(crate) fn within_window(seconds_ago: i64) -> bool {
    seconds_ago <= i64::from(WINDOW_MINUTES) * 60
}

/// Her stored outfit as a passion act that keeps clothes on reads it: what
/// she had on when no event dressed her, and when that was written (spec
/// 2026-12-07-sex-together-remain-clothing-reads-what-she-wears-design.md
/// §4.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Worn<'a> {
    pub clothing: &'a str,
    pub written: chrono::DateTime<chrono::Utc>,
}

impl<'a> Worn<'a> {
    /// The clothing, when it was inside the window at `moment`, the user's
    /// message that asked for the act: an outfit written after it counts.
    pub(crate) fn at(&self, moment: chrono::DateTime<chrono::Utc>) -> Option<&'a str> {
        within_window((moment - self.written).num_seconds()).then_some(self.clothing)
    }
}

/// Her stored outfit when it is not blank, whoever dressed her. `moment` is
/// the turn's, the one `before` was read at, which its age counts back from.
pub(crate) fn stored_outfit(
    before: &SceneBefore,
    moment: chrono::DateTime<chrono::Utc>,
) -> Option<Worn<'_>> {
    let outfit = before.outfit.as_ref()?;
    let clothing = outfit.clothing.trim();
    (!clothing.is_empty()).then(|| Worn {
        clothing,
        written: moment - chrono::Duration::seconds(outfit.seconds_ago),
    })
}

/// The preamble of a picture the user sent that the vision run could not read.
const UNDESCRIBED: &str = "[用户发送了一张图片，但内容无法识别]";

/// The preamble of a picture the reply model reads itself (spec 2026-12-20-
/// no-earlier-scene-on-a-together-start-reply-model-vision-and-inline-
/// softening-design.md §6.3).
const SEEN: &str = "[用户发送了一张图片]";

/// The body a picture-only line carries in place of the user's text.
const NO_TEXT: &str = "[用户未附文字]";

/// What `[此刻状态]` says of her on a turn that accepts an `ask_wear` (spec
/// 2026-12-05-ask-wear-turn-picture-inputs-design.md §4.2).
const CHANGED: &str = "刚换上对方想看的这一身，正在给对方看";

/// What the turn knows of the picture the user sent (spec 2026-12-04-turn-
/// facts-and-scene-state-design.md §4.4).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum UserImage {
    /// The stored `metadata.vision` object of a described picture.
    Described(serde_json::Value),
    /// A picture the vision run could not describe.
    Undescribed,
    /// A picture handed to the reply model itself, not described yet.
    Seen,
}

impl UserImage {
    /// The preamble the reply model reads for this picture: the description
    /// when it was described, the "could not be recognised" placeholder when
    /// it was not, or its description is blank, and the neutral placeholder
    /// for a picture the reply model reads itself.
    pub(crate) fn preamble(&self) -> String {
        match self {
            UserImage::Described(vision) => {
                build_image_preamble(vision).unwrap_or_else(|| UNDESCRIBED.to_string())
            }
            UserImage::Undescribed => UNDESCRIBED.to_string(),
            UserImage::Seen => SEEN.to_string(),
        }
    }
}

/// `text` with the picture's preamble in front: the preamble, a blank line,
/// then the text (the "no text" marker for a blank one). With no picture the
/// text is unchanged (spec 2026-12-04-turn-facts-and-scene-state-design.md
/// §4.4).
pub(crate) fn with_image(image: Option<&UserImage>, text: &str) -> String {
    match image {
        Some(image) => {
            let body = if text.trim().is_empty() {
                NO_TEXT
            } else {
                text
            };
            format!("{}\n\n{body}", image.preamble())
        }
        None => text.to_string(),
    }
}

/// Everything settled about a turn that builds a reply or a picture once the
/// judge has ruled and the scene director has answered (spec 2026-12-04-turn-
/// facts-and-scene-state-design.md §4.1). It owns its strings, so a spawned
/// task takes a copy.
#[derive(Debug, Clone, Default)]
pub(crate) struct TurnFacts {
    /// The turn's `[now]` context.
    pub now: NowContext,
    /// The chat model the turn drew before its reply request is built, so
    /// the turn can read the first hop of its chain first (spec 2026-12-20-
    /// no-earlier-scene-on-a-together-start-reply-model-vision-and-inline-
    /// softening-design.md §6.2). `None`: the reply builder draws its own.
    pub reply_model: Option<eros_engine_llm::model_config::ResolvedModel>,
    /// The user message the turn answers; `None` for a turn that answers none.
    pub driving_message: Option<Uuid>,
    /// The instance's own 1:1 session when the picture is recorded under
    /// another (a group's): the session the scene state's writes check (spec
    /// 2026-12-04-turn-facts-and-scene-state-design.md §6.2).
    pub home_session: Option<Uuid>,
    /// The place and the outfit the scene state held before the turn, read
    /// once at its start (spec 2026-12-04-turn-facts-and-scene-state-
    /// design.md §6.3).
    pub before: SceneBefore,
    /// `此刻所在`: where the scene director placed the turn.
    pub scene: Option<String>,
    /// `刚才所在`: the place carried from before, when the director gave none.
    pub last_scene: Option<String>,
    /// Whether the turn starts a together event, set while the scene director
    /// is on: the place it carries is from before the action (spec
    /// 2026-12-07-together-turn-without-after-design.md §4.1).
    pub starts_event: bool,
    /// Whether the turn places a together action whose row is a cooldown
    /// (`Slot::Together`): its picture stores what she is shown wearing (spec
    /// 2026-12-28-together-events-as-a-cooldown-design.md §7).
    pub starts_together: bool,
    /// The composer's `[此刻状态]`: what she is doing, an accepted together
    /// action included.
    pub doing: Option<String>,
    /// The reply's `正在经历`, counting the event this turn starts.
    pub under_way: Option<String>,
    /// What the scripts of the events in `under_way` have told so far, read by
    /// the reply alone (spec 2026-12-29-event-scriptwriter-design.md §8).
    pub scripts: Vec<(String, String)>,
    /// The reply's `刚才`.
    pub just_now: Option<String>,
    /// The reply's `约会`.
    pub date: Option<String>,
    /// Her body state, read by the reply and the composer.
    pub body_state: Option<String>,
    /// Her needs, read by the reply.
    pub needs: Option<String>,
    /// Her feelings and, on a `mean` turn, its cause, read by the reply.
    pub own: crate::prompt::OwnState,
    /// The partner's gender, read by the composer.
    pub partner_gender: Option<&'static str>,
    /// The picture's passion section.
    pub intimacy: Option<String>,
    /// The engine's own clothing line (spec 2026-12-04-turn-facts-and-scene-
    /// state-design.md §4.5, step 1).
    pub engine_clothing: Option<String>,
    /// The `wear` of the outfit she keeps into the water, the picture row's
    /// `inputs.wear` when no ask sets it.
    pub inherited: Option<String>,
    /// The accepted `ask_wear`.
    pub asked: Option<AskedWear>,
    /// The accepted `ask_wear_accessory`'s accessory (spec 2026-12-11-ask-
    /// wear-accessory-four-worlds-removed-and-card-v1-7-1-design.md §4.3).
    pub accessory: Option<Accessory>,
    /// The user's text as the reply model reads it.
    pub user_text: String,
    /// The picture the user sent, described or not.
    pub user_image: Option<UserImage>,
    /// The user's action of the turn.
    pub action: Option<UserAction>,
    /// How far the user's `fkk` on that action undresses the pair, by the
    /// turn's compatibility (spec 2026-12-05-fkk-and-thrill-moves-design.md
    /// §6; for an `ask_wear`, spec 2026-12-05-sauna-ladder-and-ask-wear-fkk-
    /// design.md §7.2).
    pub action_undress: Option<Undress>,
    /// Her answer to the user's action.
    pub action_response: Option<ActionResponse>,
    /// She accepted a `sex_together` on her ovulation day, read by the reply
    /// alone (spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-
    /// design.md Part C).
    pub rough: bool,
    /// How far the user's `fkk` undresses her this turn, by the turn's
    /// compatibility: the foreground's on the event under way; on a turn an
    /// accepted `ask_wear` dresses, that ask's own, the event's never (spec
    /// 2026-12-05-sauna-ladder-and-ask-wear-fkk-design.md §7.3); `None` on a
    /// turn a passion act dresses. It shows over her clothing in the picture
    /// and the reply ([`Self::shown_clothing`]); the scene state keeps the
    /// clothing itself (spec 2026-12-05-fkk-and-thrill-moves-design.md §6).
    pub undress: Option<Undress>,
    /// A fight in the battle maidens' world tears what she wears, in the
    /// picture and the reply ([`Self::shown_clothing`]); the scene state keeps
    /// the untorn line (spec 2026-12-09-unclothed-world-battle-maidens-and-
    /// four-wear-styles-design.md §3.3). Set by [`torn_in_fight`].
    pub torn: bool,
    /// What the wardrobe steward concluded for this turn, when the turn asked
    /// it ahead of the reply: a 1:1 `reply_text_image` turn whose steward
    /// answered inside its wait (spec 2026-12-19-steward-answer-in-the-reply-
    /// underwear-under-a-world-and-after-on-together-actions-design.md §5.1).
    /// `None` leaves the picture entrance to ask.
    pub steward: Option<Dressed>,
}

/// What a fight adds after her line.
const TORN: &str = "，在战斗中被撕破了大半";
/// A torn line when she has no line.
const TORN_CLOTHES: &str = "衣服在战斗中被撕破了大半";

/// Whether her clothes are torn this turn (spec 2026-12-09-unclothed-world-
/// battle-maidens-and-four-wear-styles-design.md §3.3): her world is the
/// battle maidens' and `foreground`, the kind under way or starting this
/// turn, is `fighting_together` or `sparring_together` (spec 2026-12-09-
/// world-classes-six-together-actions-leaf-makeup-thunder-design.md §4.2).
/// Of several worlds, the battle maidens' is among them and none is without
/// clothes (spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-
/// the-card-and-four-keys-design.md §2.2).
pub(crate) fn torn_in_fight(
    setting: impl Into<eros_engine_core::events::Worlds>,
    foreground: Option<eros_engine_core::events::EventKind>,
) -> bool {
    let worlds = setting.into();
    worlds.contains(eros_engine_core::events::Setting::BattleMaidens)
        && worlds.has_clothes()
        && matches!(
            foreground,
            Some(
                eros_engine_core::events::EventKind::FightingTogether
                    | eros_engine_core::events::EventKind::SparringTogether
            )
        )
}

impl TurnFacts {
    /// The lines the reply prompt renders for the persona's events.
    pub(crate) fn event_lines(&self) -> EventLines {
        EventLines {
            scene: self.scene.clone(),
            last_scene: self.last_scene.clone(),
            under_way: self.under_way.clone(),
            scripts: self.scripts.clone(),
            just_now: self.just_now.clone(),
            date: self.date.clone(),
        }
    }

    /// What she has on in this turn and who dressed her, the first source that
    /// has a value (spec 2026-12-04-turn-facts-and-scene-state-design.md
    /// §4.5): the engine's clothing, on an accepted accessory her stored
    /// outfit ([`Self::accessory_base`], by its own source), the plan's, the
    /// steward's answer when one is passed, an accepted `ask_wear`'s words. A
    /// set value that is blank wins. [`Self::dressed`] adds the accessory.
    pub(crate) fn worn<'a>(
        &'a self,
        plan: &'a ActionPlan,
        steward: Option<&'a str>,
    ) -> Option<(&'a str, &'static str)> {
        let stored = self.accessory_outfit();
        [
            (self.engine_clothing.as_deref(), BY_ENGINE),
            (
                stored.map(|o| o.clothing.as_str()),
                stored.map_or(BY_ENGINE, |o| match o.source.as_deref() {
                    Some(BY_PLAN) => BY_PLAN,
                    Some(BY_STEWARD) => BY_STEWARD,
                    _ => BY_ENGINE,
                }),
            ),
            (plan.clothing.as_deref(), BY_PLAN),
            (steward, BY_STEWARD),
            (
                self.asked.as_ref().and_then(|a| a.fallback.as_deref()),
                BY_ENGINE,
            ),
        ]
        .into_iter()
        .find_map(|(line, by)| line.map(|line| (line, by)))
    }

    /// [`Self::worn`] with the accepted accessory's phrase after a line that
    /// is not blank: `{line}，{phrase}`, a line that already has the phrase
    /// left as it is (spec 2026-12-11-ask-wear-accessory-four-worlds-removed-
    /// and-card-v1-7-1-design.md §4.3).
    pub(crate) fn dressed(
        &self,
        plan: &ActionPlan,
        steward: Option<&str>,
    ) -> Option<(String, &'static str)> {
        let (line, by) = self.worn(plan, steward)?;
        let line = match self.accessory {
            Some(a) if !line.trim().is_empty() && !line.contains(a.worn()) => {
                format!("{line}，{}", a.worn())
            }
            _ => line.to_string(),
        };
        Some((line, by))
    }

    /// The stored outfit an accepted accessory goes over: inside the window
    /// and not blank, whoever dressed her, when the engine does not dress her
    /// this turn.
    fn accessory_outfit(&self) -> Option<&eros_engine_store::scene_state::StoredOutfit> {
        self.accessory?;
        if self.engine_clothing.is_some() {
            return None;
        }
        self.before
            .outfit
            .as_ref()
            .filter(|o| within_window(o.seconds_ago) && !o.clothing.trim().is_empty())
    }

    /// [`Self::accessory_outfit`] as the picture's record reads it: its line,
    /// source and `wear`.
    pub(crate) fn accessory_base(&self) -> Option<LastWorn> {
        self.accessory_outfit().map(|o| LastWorn {
            clothing: o.clothing.clone(),
            source: o.source.clone(),
            wear: o.wear.clone(),
            minutes: (o.seconds_ago / 60) as i32,
        })
    }

    /// Whether the steward is asked: neither the engine, the stored outfit an
    /// accessory goes over, nor the plan dresses her.
    pub(crate) fn needs_steward(&self, plan: &ActionPlan) -> bool {
        self.engine_clothing.is_none()
            && self.accessory_outfit().is_none()
            && plan.clothing.is_none()
    }

    /// The reply's outfit line: [`Self::dressed`] with the steward's answer
    /// when the turn has it ([`Self::steward`]; spec 2026-12-19-steward-
    /// answer-in-the-reply-underwear-under-a-world-and-after-on-together-
    /// actions-design.md §5.1), so that it is the line the turn's picture is
    /// composed from. A blank winner writes no line and carries nothing; with
    /// no winner the carried outfit stands, except on a turn with an accepted
    /// `ask_wear`, whose old outfit is not carried (spec 2026-12-04-turn-
    /// facts-and-scene-state-design.md §4.5). Shown through
    /// [`Self::shown_clothing`].
    pub(crate) fn reply_outfit(
        &self,
        plan: &ActionPlan,
        carried: Option<String>,
    ) -> Option<String> {
        let steward = self.steward.as_ref().and_then(|d| d.clothing.as_deref());
        let line = match self.dressed(plan, steward) {
            Some((line, _)) => (!line.trim().is_empty()).then_some(line),
            None if self.asked.is_some() => None,
            None => carried,
        };
        self.shown_clothing(line.as_deref())
    }

    /// What she is shown wearing for `line`, her clothing this turn: with a
    /// half undress, `line` half undone ([`half_over`]: over 「衣服」 when
    /// `line` is blank or missing, 「什么都没穿」 and a line already half
    /// undone left as they are); otherwise `line` unchanged (spec
    /// 2026-12-05-fkk-and-thrill-moves-design.md §6, §8). A torn turn then
    /// adds what the fight did, a naked line and a torn one left as they are
    /// ([`Self::torn`]).
    pub(crate) fn shown_clothing(&self, line: Option<&str>) -> Option<String> {
        let shown = if self.undress == Some(Undress::Half) {
            Some(half_over(line))
        } else {
            line.map(str::to_string)
        };
        if !self.torn {
            return shown;
        }
        Some(match shown {
            Some(line)
                if crate::prompt::is_naked_line(&line)
                    || line.contains(TORN)
                    || line.starts_with(TORN_CLOTHES) =>
            {
                line
            }
            Some(line) if !line.trim().is_empty() => format!("{line}{TORN}"),
            _ => TORN_CLOTHES.to_string(),
        })
    }

    /// `[上次所在]`: the stored place with its age, without a limit (spec
    /// 2026-12-04-turn-facts-and-scene-state-design.md §6.3).
    pub(crate) fn stored_place(&self) -> Option<&StoredPlace> {
        self.before.place.as_ref()
    }

    /// The stored place inside the window, which the caller carries as the
    /// reply's `刚才所在` and the picture's `[刚才所在]` when the turn has no
    /// scene (spec 2026-12-04-turn-facts-and-scene-state-design.md §6.4).
    pub(crate) fn carried_place(&self) -> Option<&str> {
        self.before
            .place
            .as_ref()
            .filter(|p| within_window(p.seconds_ago))
            .map(|p| p.place.as_str())
    }

    /// The stored outfit inside the window, whoever dressed her: the steward's
    /// `[上次穿着]`, with its age in whole minutes (spec 2026-12-04-turn-
    /// facts-and-scene-state-design.md §6.4).
    pub(crate) fn last_worn(&self) -> Option<LastWorn> {
        self.before
            .outfit
            .as_ref()
            .filter(|o| within_window(o.seconds_ago))
            .map(|o| LastWorn {
                clothing: o.clothing.clone(),
                source: o.source.clone(),
                wear: o.wear.clone(),
                minutes: (o.seconds_ago / 60) as i32,
            })
    }

    /// The outfit a reply carries: the stored one inside the window, with
    /// `wear`, by the engine (spec 2026-12-28-together-events-as-a-cooldown-
    /// design.md §7) or, while the steward is on, dressed by it, and not empty
    /// (a `wear` row whose slot was left to the composer carries nothing; spec
    /// 2026-12-04-turn-facts-and-scene-state-design.md §6.4).
    pub(crate) fn carried_outfit(&self, steward_on: bool) -> Option<&str> {
        self.before
            .outfit
            .as_ref()
            .filter(|o| within_window(o.seconds_ago))
            .filter(|o| {
                o.wear.is_some()
                    || match o.source.as_deref() {
                        Some(BY_ENGINE) => true,
                        Some(BY_STEWARD) => steward_on,
                        _ => false,
                    }
            })
            .map(|o| o.clothing.as_str())
            .filter(|c| !c.is_empty())
    }

    /// The engine's own stored line, inside the window: what dresses a
    /// picture that nothing else does (spec 2026-12-28-together-events-as-a-
    /// cooldown-design.md §7). `None` on a turn that accepts an `ask_wear`,
    /// whose old outfit is not carried.
    pub(crate) fn stored_engine_line(
        &self,
    ) -> Option<&eros_engine_store::scene_state::StoredOutfit> {
        self.before.outfit.as_ref().filter(|o| {
            self.asked.is_none()
                && within_window(o.seconds_ago)
                && o.source.as_deref() == Some(BY_ENGINE)
                && !o.clothing.trim().is_empty()
        })
    }

    /// `[此刻状态]` as the composer and the steward read it: what she is
    /// doing, and on a turn that accepts an `ask_wear` the change after it
    /// (spec 2026-12-05-ask-wear-turn-picture-inputs-design.md §4.2).
    pub(crate) fn picture_state(&self) -> Option<String> {
        let changed = match (&self.asked, self.accessory) {
            (Some(_), _) => CHANGED.to_string(),
            // Spec 2026-12-11-ask-wear-accessory-four-worlds-removed-and-
            // card-v1-7-1-design.md §4.3.
            (None, Some(a)) => format!("刚{}对方想看的{}，正在给对方看", a.verb(), a.zh()),
            (None, None) => return self.doing.clone(),
        };
        Some(match self.doing.as_deref() {
            Some(doing) => format!("{doing}；{changed}"),
            None => changed,
        })
    }

    /// `[最近场景]` as the composer and the steward read it: `scene`, the
    /// conversation with her earlier pictures without their captions (spec
    /// 2026-12-07-composer-scene-without-captions-design.md §4.1), and
    /// nothing on a turn that accepts an `ask_wear`, where every row of it
    /// predates the change (spec 2026-12-05-ask-wear-turn-picture-inputs-
    /// design.md §4.1), or on a turn that starts a together event, where
    /// every row of it predates the event (spec 2026-12-20-no-earlier-scene-
    /// on-a-together-start-reply-model-vision-and-inline-softening-design.md
    /// §5).
    pub(crate) fn picture_scene<'a>(&self, scene: &'a str) -> &'a str {
        if self.asked.is_some() || self.starts_event {
            ""
        } else {
            scene
        }
    }

    /// `[刚才所在]` as the composer and the steward read it: the place carried
    /// from before, and nothing on a turn that starts a together event, where
    /// it predates the action (spec 2026-12-07-together-turn-without-after-
    /// design.md §4.2).
    pub(crate) fn picture_last_scene(&self) -> Option<&str> {
        if self.starts_event {
            None
        } else {
            self.last_scene.as_deref()
        }
    }

    /// The user's line of the turn, as the composer and the steward read it:
    /// the action marker, the text and the outcome sentence, the action worded
    /// with `action_undress` when it leaves the pair naked, with the sent
    /// picture's preamble in front (spec 2026-12-04-turn-facts-and-scene-
    /// state-design.md §4.4).
    pub(crate) fn user_line(&self) -> String {
        with_image(
            self.user_image.as_ref(),
            &composer_user_text(
                self.action.as_ref(),
                self.action_undress,
                self.action_response,
                &self.user_text,
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::wardrobe::{AskedWear, Dressed, BY_ENGINE, BY_PLAN, BY_STEWARD};
    use crate::prompt::{half_undressed, EventLines};
    use eros_engine_core::types::{Accessory, ActionPlan, ActionType, ImageRef, ReplyStyle};
    use eros_engine_store::scene_state::StoredOutfit;

    fn plan(clothing: Option<&str>) -> ActionPlan {
        ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: Vec::new(),
            reply_mode: None,
            nudges: Default::default(),
            clothing: clothing.map(String::from),
            image_caption: None,
            image_ref: ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        }
    }

    fn asked(engine: Option<&str>, fallback: Option<&str>) -> AskedWear {
        AskedWear {
            wear: "maid",
            engine: engine.map(String::from),
            asked: "x".into(),
            fallback: fallback.map(String::from),
        }
    }

    #[test]
    fn worn_takes_the_first_source_in_order() {
        let f = TurnFacts {
            engine_clothing: Some("浴巾".into()),
            asked: Some(asked(None, Some("女仆装"))),
            ..Default::default()
        };
        assert_eq!(
            f.worn(&plan(Some("毛衣")), Some("衬衫")),
            Some(("浴巾", BY_ENGINE))
        );
        let f = TurnFacts {
            asked: Some(asked(None, Some("女仆装"))),
            ..Default::default()
        };
        assert_eq!(
            f.worn(&plan(Some("毛衣")), Some("衬衫")),
            Some(("毛衣", BY_PLAN))
        );
        assert_eq!(
            f.worn(&plan(None), Some("衬衫")),
            Some(("衬衫", BY_STEWARD))
        );
        assert_eq!(f.worn(&plan(None), None), Some(("女仆装", BY_ENGINE)));
        assert_eq!(TurnFacts::default().worn(&plan(None), None), None);
    }

    #[test]
    fn a_blank_winner_wins() {
        let f = TurnFacts {
            engine_clothing: Some(" ".into()),
            ..Default::default()
        };
        assert_eq!(f.worn(&plan(Some("毛衣")), None), Some((" ", BY_ENGINE)));
    }

    #[test]
    fn the_steward_is_needed_only_when_neither_engine_nor_plan_dresses_her() {
        assert!(TurnFacts::default().needs_steward(&plan(None)));
        assert!(!TurnFacts::default().needs_steward(&plan(Some("毛衣"))));
        let f = TurnFacts {
            engine_clothing: Some("浴巾".into()),
            ..Default::default()
        };
        assert!(!f.needs_steward(&plan(None)));
    }

    #[test]
    fn the_reply_outfit_falls_back_to_the_carried_one() {
        let f = TurnFacts::default();
        assert_eq!(
            f.reply_outfit(&plan(None), Some("毛衣".into())).as_deref(),
            Some("毛衣")
        );
        assert_eq!(
            f.reply_outfit(&plan(Some("衬衫")), Some("毛衣".into()))
                .as_deref(),
            Some("衬衫")
        );
    }

    /// What the steward concluded for the turn, with `line` its answer.
    fn steward(line: Option<&str>) -> Option<Dressed> {
        Some(Dressed {
            clothing: line.map(str::to_string),
            audit: serde_json::json!({}),
            failures: Vec::new(),
        })
    }

    /// Spec 2026-12-19-steward-answer-in-the-reply-underwear-under-a-world-and-
    /// after-on-together-actions-design.md §5.1: the reply's line is the
    /// picture's, the steward's answer in its place in the order.
    #[test]
    fn the_reply_reads_the_stewards_answer() {
        let dressed = || TurnFacts {
            steward: steward(Some("米色开衫")),
            ..Default::default()
        };
        let line = |f: &TurnFacts, plan: &ActionPlan, carried: Option<&str>| {
            f.reply_outfit(plan, carried.map(String::from))
        };
        let f = dressed();
        assert_eq!(line(&f, &plan(None), None).as_deref(), Some("米色开衫"));
        assert_eq!(
            line(&f, &plan(None), Some("毛衣")).as_deref(),
            Some("米色开衫")
        );
        for ask in [asked(None, Some("女仆装")), asked(None, None)] {
            let f = TurnFacts {
                asked: Some(ask),
                ..dressed()
            };
            assert_eq!(line(&f, &plan(None), None).as_deref(), Some("米色开衫"));
        }
        let f = TurnFacts {
            accessory: Some(Accessory::Necklace),
            ..dressed()
        };
        assert_eq!(
            line(&f, &plan(None), None),
            Some(format!("米色开衫，{}", Accessory::Necklace.worn()))
        );
        let f = TurnFacts {
            torn: true,
            ..dressed()
        };
        assert_eq!(
            line(&f, &plan(None), None).as_deref(),
            Some("米色开衫，在战斗中被撕破了大半")
        );
        let f = TurnFacts {
            undress: Some(Undress::Half),
            ..dressed()
        };
        assert_eq!(
            line(&f, &plan(None), None),
            Some(half_undressed("米色开衫"))
        );
        // The engine's clothing and the plan's come first.
        let f = TurnFacts {
            engine_clothing: Some("泳衣".into()),
            ..dressed()
        };
        assert_eq!(line(&f, &plan(None), None).as_deref(), Some("泳衣"));
        assert_eq!(
            line(&dressed(), &plan(Some("运动背心")), None).as_deref(),
            Some("运动背心")
        );
    }

    /// A chain that gave no answer leaves the reply's line as it is without a
    /// steward.
    #[test]
    fn a_steward_without_an_answer_leaves_the_reply_outfit() {
        let f = TurnFacts {
            steward: steward(None),
            ..Default::default()
        };
        assert_eq!(
            f.reply_outfit(&plan(None), Some("毛衣".into())).as_deref(),
            Some("毛衣")
        );
        assert_eq!(f.reply_outfit(&plan(None), None), None);
        let f = TurnFacts {
            asked: Some(asked(None, Some("女仆装"))),
            ..f
        };
        assert_eq!(f.reply_outfit(&plan(None), None).as_deref(), Some("女仆装"));
    }

    #[test]
    fn a_blank_winner_writes_no_line_and_carries_nothing() {
        let f = TurnFacts {
            engine_clothing: Some("".into()),
            ..Default::default()
        };
        assert_eq!(f.reply_outfit(&plan(None), Some("毛衣".into())), None);
    }

    #[test]
    fn an_accepted_ask_ends_the_carry_for_its_turn() {
        let f = TurnFacts {
            asked: Some(asked(None, None)),
            ..Default::default()
        };
        assert_eq!(f.reply_outfit(&plan(None), Some("毛衣".into())), None);
        let f = TurnFacts {
            asked: Some(asked(None, Some("女仆装"))),
            ..Default::default()
        };
        assert_eq!(
            f.reply_outfit(&plan(None), Some("毛衣".into())).as_deref(),
            Some("女仆装")
        );
    }

    #[test]
    fn the_user_line_leads_with_the_image() {
        let f = TurnFacts {
            user_text: "好看吗".into(),
            user_image: Some(UserImage::Described(
                serde_json::json!({"description": "一只橘猫"}),
            )),
            ..Default::default()
        };
        let line = f.user_line();
        assert!(
            line.contains("一只橘猫") && line.ends_with("好看吗"),
            "{line}"
        );
        let f = TurnFacts {
            user_text: "好看吗".into(),
            user_image: Some(UserImage::Undescribed),
            ..Default::default()
        };
        assert!(
            f.user_line()
                .starts_with("[用户发送了一张图片，但内容无法识别]"),
            "{}",
            f.user_line()
        );
        let f = TurnFacts {
            user_text: "".into(),
            user_image: Some(UserImage::Undescribed),
            ..Default::default()
        };
        assert!(
            f.user_line().contains("[用户未附文字]"),
            "{}",
            f.user_line()
        );
        let f = TurnFacts {
            user_text: "好看吗".into(),
            ..Default::default()
        };
        assert_eq!(f.user_line(), "好看吗");
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §6: the user's line
    /// words the action with a naked undress, its marker and its outcome; a
    /// half undress adds nothing to it (spec 2026-12-05-fkk-half-undress-
    /// wording-design.md §5).
    #[test]
    fn the_user_line_words_a_naked_fkk_undress_alone() {
        use crate::prompt::FKK_NAKED;
        let line = |action, action_undress| {
            TurnFacts {
                user_text: "走吧".into(),
                action: Some(action),
                action_undress,
                action_response: Some(ActionResponse::Accept),
                ..Default::default()
            }
            .user_line()
        };
        assert_eq!(
            line(UserAction::WalkTogether, Some(Undress::Naked)),
            format!("（想和你一起散步{FKK_NAKED}）走吧\n对方想和你一起散步{FKK_NAKED}，你接受了。")
        );
        assert_eq!(
            line(UserAction::JogTogether, Some(Undress::Half)),
            "（想和你一起慢跑）走吧\n对方想和你一起慢跑，你接受了。"
        );
    }

    /// Spec 2026-12-07-sex-together-remain-clothing-reads-what-she-wears-
    /// design.md §4.3: her stored outfit counts when it is not blank and was
    /// inside the window, its lower edge included, at the moment asked of it.
    #[test]
    fn stored_outfit_is_inside_the_window_at_the_moment_and_not_blank() {
        let before = |clothing: &str, seconds_ago| SceneBefore {
            place: None,
            outfit: Some(StoredOutfit {
                clothing: clothing.into(),
                source: Some("plan".into()),
                wear: None,
                seconds_ago,
            }),
        };
        let turn = chrono::DateTime::parse_from_rfc3339("2026-12-07T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let second = chrono::Duration::seconds(1);
        let at = |seconds_ago, moment| {
            let before = before("毛衣", seconds_ago);
            stored_outfit(&before, turn)
                .and_then(|worn| worn.at(moment))
                .map(str::to_string)
        };
        assert_eq!(at(45 * 60, turn).as_deref(), Some("毛衣"));
        assert_eq!(at(45 * 60 + 1, turn), None);
        // Asked a second before the turn, it was a second younger.
        assert_eq!(at(45 * 60 + 1, turn - second).as_deref(), Some("毛衣"));
        // Written after the moment asked of it.
        assert_eq!(
            at(60, turn - chrono::Duration::hours(1)).as_deref(),
            Some("毛衣")
        );
        assert_eq!(stored_outfit(&before(" ", 60), turn), None);
        assert_eq!(stored_outfit(&before("", 60), turn), None);
        assert_eq!(stored_outfit(&SceneBefore::default(), turn), None);
    }

    /// Spec 2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-
    /// design.md §3.3: a fight tears the line she would wear, or her clothes
    /// without one; a naked line stays as it is.
    #[test]
    fn a_fight_tears_the_line() {
        use crate::prompt::COAT_LINE;
        let torn = TurnFacts {
            torn: true,
            ..Default::default()
        };
        assert_eq!(
            torn.shown_clothing(Some("皮甲")).as_deref(),
            Some("皮甲，在战斗中被撕破了大半")
        );
        for blank in [None, Some(""), Some("  ")] {
            assert_eq!(
                torn.shown_clothing(blank).as_deref(),
                Some("衣服在战斗中被撕破了大半"),
                "{blank:?}"
            );
        }
        for naked in ["什么都没穿", COAT_LINE] {
            assert_eq!(torn.shown_clothing(Some(naked)).as_deref(), Some(naked));
        }
        let whole = TurnFacts::default();
        for line in [Some("皮甲"), None, Some("什么都没穿")] {
            assert_eq!(whole.shown_clothing(line).as_deref(), line);
        }
        assert_eq!(
            torn.reply_outfit(&plan(None), Some("旗袍".into()))
                .as_deref(),
            Some("旗袍，在战斗中被撕破了大半")
        );
    }

    #[test]
    fn only_a_fight_in_the_battle_maidens_world_tears() {
        use eros_engine_core::events::{EventKind, Setting};
        assert!(torn_in_fight(
            Setting::BattleMaidens,
            Some(EventKind::FightingTogether)
        ));
        assert!(!torn_in_fight(
            Setting::Fantasy,
            Some(EventKind::FightingTogether)
        ));
        assert!(!torn_in_fight(
            Setting::BattleMaidens,
            Some(EventKind::WalkingTogether)
        ));
        assert!(!torn_in_fight(Setting::BattleMaidens, None));
        // A spar tears as a fight does, a hunt does not (spec 2026-12-09-
        // world-classes-six-together-actions-leaf-makeup-thunder-design.md
        // §4.2).
        assert!(torn_in_fight(
            Setting::BattleMaidens,
            Some(EventKind::SparringTogether)
        ));
        assert!(!torn_in_fight(
            Setting::Fantasy,
            Some(EventKind::SparringTogether)
        ));
        assert!(!torn_in_fight(
            Setting::BattleMaidens,
            Some(EventKind::HuntingTogether)
        ));
        // `body_cult` shares the battle maidens' reading of `naturism` and
        // nothing else (spec 2026-12-10-break-up-chemistry-ex-relations-
        // seven-actions-and-card-v1-6-2-worlds-design.md §6.2).
        assert!(!torn_in_fight(
            Setting::BodyCult,
            Some(EventKind::FightingTogether)
        ));
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §2.2: the battle maidens' world among
    /// several tears as it does alone, and nothing is torn with a world
    /// without clothes beside it.
    #[test]
    fn a_fight_tears_with_the_battle_maidens_among_her_worlds() {
        use eros_engine_core::events::{EventKind, Setting, Worlds};
        for kind in [EventKind::FightingTogether, EventKind::SparringTogether] {
            for worlds in [
                [Setting::Modern, Setting::BattleMaidens],
                [Setting::BattleMaidens, Setting::Modern],
            ] {
                assert!(torn_in_fight(Worlds::of(&worlds), Some(kind)), "{worlds:?}");
            }
            for worlds in [
                [Setting::Unclothed, Setting::BattleMaidens],
                [Setting::BattleMaidens, Setting::Unclothed],
                [Setting::Modern, Setting::Fantasy],
            ] {
                assert!(
                    !torn_in_fight(Worlds::of(&worlds), Some(kind)),
                    "{worlds:?}"
                );
            }
        }
        let maidens = Worlds::of(&[Setting::Modern, Setting::BattleMaidens]);
        assert!(!torn_in_fight(maidens, Some(EventKind::HuntingTogether)));
        assert!(!torn_in_fight(maidens, None));
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §6, §8: a half
    /// undress goes over the line, or over 「衣服」 without one, and leaves
    /// 「什么都没穿」 as it is; any other undress shows the line unchanged.
    #[test]
    fn shown_clothing_by_undress() {
        let half = TurnFacts {
            undress: Some(Undress::Half),
            ..Default::default()
        };
        assert_eq!(
            half.shown_clothing(Some("瑜伽服")).as_deref(),
            Some(half_undressed("瑜伽服").as_str())
        );
        assert_eq!(
            half.shown_clothing(Some("什么都没穿")).as_deref(),
            Some("什么都没穿")
        );
        assert_eq!(
            half.shown_clothing(None).as_deref(),
            Some(half_undressed("衣服").as_str())
        );
        assert_eq!(
            half.shown_clothing(Some(" ")).as_deref(),
            Some(half_undressed("衣服").as_str())
        );
        // A line already half undone is not half undone again (spec
        // 2026-12-07-sex-together-remain-clothing-reads-what-she-wears-
        // design.md §4.1).
        assert_eq!(
            half.shown_clothing(Some("瑜伽服，解开了一半")).as_deref(),
            Some("瑜伽服，解开了一半")
        );
        for plain in [
            TurnFacts::default(),
            TurnFacts {
                undress: Some(Undress::Naked),
                ..Default::default()
            },
        ] {
            assert_eq!(
                plain.shown_clothing(Some("瑜伽服")).as_deref(),
                Some("瑜伽服")
            );
            assert_eq!(plain.shown_clothing(None), None);
        }
    }

    /// Spec 2026-12-05-sauna-ladder-and-ask-wear-fkk-design.md §7.3, §7.4: an
    /// accepted `ask_wear` with `fkk` is shown half undressed over whichever
    /// source dressed her, while `worn`, what the scene state and the picture
    /// row keep, is the outfit alone.
    #[test]
    fn an_asked_outfit_with_fkk_is_shown_half_undressed_over_its_base() {
        let asked = |engine: Option<&str>, fallback: Option<&str>| TurnFacts {
            engine_clothing: engine.map(str::to_string),
            asked: Some(AskedWear {
                wear: "maid",
                engine: None,
                asked: "女仆装".into(),
                fallback: fallback.map(str::to_string),
            }),
            undress: Some(Undress::Half),
            ..Default::default()
        };
        let no_clothing = plan(None);
        // The steward's answer.
        let f = asked(None, Some("女仆装"));
        let (base, by) = f.worn(&no_clothing, Some("黑白女仆装")).unwrap();
        assert_eq!((base, by), ("黑白女仆装", BY_STEWARD));
        assert_eq!(
            f.shown_clothing(Some(base)),
            Some(half_undressed("黑白女仆装"))
        );
        // The engine's line (a swimsuit from the ladder).
        let f = asked(Some("Bandeau bikini"), None);
        let (base, by) = f.worn(&no_clothing, None).unwrap();
        assert_eq!((base, by), ("Bandeau bikini", BY_ENGINE));
        assert_eq!(
            f.reply_outfit(&plan(None), Some("旧衣服".into())),
            Some(half_undressed("Bandeau bikini"))
        );
        // The style's words where no steward answers.
        let f = asked(None, Some("女仆装"));
        assert_eq!(
            f.reply_outfit(&plan(None), Some("旧衣服".into())),
            Some(half_undressed("女仆装"))
        );
        // The plan's clothing, for an ask that names no garment.
        let f = asked(None, None);
        assert_eq!(
            f.reply_outfit(&plan(Some("白衬衫")), None),
            Some(half_undressed("白衬衫"))
        );
        // No base at all: over 「衣服」, and the old outfit is not carried.
        assert_eq!(
            f.reply_outfit(&plan(None), Some("旧衣服".into())),
            Some(half_undressed("衣服"))
        );
        // Without `fkk` the same turn is shown as it is.
        let plain = TurnFacts {
            undress: None,
            ..asked(None, Some("女仆装"))
        };
        assert_eq!(
            plain.reply_outfit(&plan(None), Some("旧衣服".into())),
            Some("女仆装".into())
        );
    }

    /// Spec 2026-12-05-fkk-half-undress-wording-design.md §5: the user's line
    /// words an `ask_wear` with `fkk` as the plain ask; her clothing line
    /// says the half undress.
    #[test]
    fn the_user_line_words_an_ask_wear_with_fkk_as_the_plain_ask() {
        use eros_engine_core::types::WearStyle;
        let f = TurnFacts {
            user_text: "换上吧".into(),
            action: Some(UserAction::AskWear {
                style: Some(WearStyle::Maid),
                name: None,
            }),
            action_undress: Some(Undress::Half),
            action_response: Some(ActionResponse::Accept),
            ..Default::default()
        };
        assert_eq!(
            f.user_line(),
            "（想让你换上女仆装）换上吧\n对方想让你换上女仆装，你接受了。"
        );
    }

    #[test]
    fn reply_outfit_half_undresses_the_carried_outfit() {
        let f = TurnFacts {
            undress: Some(Undress::Half),
            ..Default::default()
        };
        assert_eq!(
            f.reply_outfit(&plan(None), Some("运动服".into())),
            Some(half_undressed("运动服"))
        );
    }

    /// Facts whose stored outfit is `clothing`, dressed by `source` with `wear`,
    /// written `seconds` before the turn's moment.
    fn stored(clothing: &str, source: Option<&str>, wear: Option<&str>, seconds: i64) -> TurnFacts {
        TurnFacts {
            before: SceneBefore {
                place: None,
                outfit: Some(StoredOutfit {
                    clothing: clothing.into(),
                    source: source.map(String::from),
                    wear: wear.map(String::from),
                    seconds_ago: seconds,
                }),
            },
            ..Default::default()
        }
    }

    // ── `ask_wear_accessory` (spec 2026-12-11-ask-wear-accessory-four-worlds-
    // removed-and-card-v1-7-1-design.md §4.3) ──

    fn with(f: TurnFacts, accessory: Accessory) -> TurnFacts {
        TurnFacts {
            accessory: Some(accessory),
            ..f
        }
    }

    #[test]
    fn an_accessory_layers_over_the_stored_outfit() {
        let f = with(
            stored("女仆装", Some("steward"), None, 600),
            Accessory::Necklace,
        );
        assert!(!f.needs_steward(&plan(None)));
        assert_eq!(
            f.dressed(&plan(Some("毛衣")), Some("衬衫")),
            Some(("女仆装，戴着项链".to_string(), BY_STEWARD))
        );
        assert_eq!(
            f.accessory_base().map(|w| w.clothing),
            Some("女仆装".to_string())
        );
        let f = with(
            stored("比基尼", Some("engine"), Some("swimsuit"), 600),
            Accessory::Lipstick,
        );
        assert_eq!(
            f.dressed(&plan(None), None),
            Some(("比基尼，涂着口红".to_string(), BY_ENGINE))
        );
        assert_eq!(
            f.accessory_base().and_then(|w| w.wear),
            Some("swimsuit".to_string())
        );
        assert_eq!(
            f.reply_outfit(&plan(None), None).as_deref(),
            Some("比基尼，涂着口红")
        );
    }

    #[test]
    fn the_engines_clothing_is_the_accessory_base() {
        let f = with(
            TurnFacts {
                engine_clothing: Some("什么都没穿".into()),
                ..stored("女仆装", Some("steward"), None, 600)
            },
            Accessory::Necklace,
        );
        assert_eq!(f.accessory_base(), None);
        assert_eq!(
            f.dressed(&plan(None), None),
            Some(("什么都没穿，戴着项链".to_string(), BY_ENGINE))
        );
    }

    #[test]
    fn a_second_accessory_is_appended_once() {
        let f = with(
            stored("女仆装，戴着项链", Some("steward"), None, 600),
            Accessory::Necklace,
        );
        assert_eq!(
            f.dressed(&plan(None), None).map(|(l, _)| l).as_deref(),
            Some("女仆装，戴着项链")
        );
        let f = TurnFacts {
            accessory: Some(Accessory::Earrings),
            ..f
        };
        assert_eq!(
            f.dressed(&plan(None), None).map(|(l, _)| l).as_deref(),
            Some("女仆装，戴着项链，戴着耳环")
        );
    }

    #[test]
    fn an_old_or_blank_outfit_is_no_base() {
        for f in [
            stored("女仆装", Some("steward"), None, 46 * 60),
            stored("  ", Some("steward"), None, 60),
            TurnFacts::default(),
        ] {
            let f = with(f, Accessory::Necklace);
            assert_eq!(f.accessory_base(), None);
            assert!(f.needs_steward(&plan(None)));
            assert_eq!(
                f.dressed(&plan(Some("毛衣")), None),
                Some(("毛衣，戴着项链".to_string(), BY_PLAN))
            );
            assert_eq!(
                f.dressed(&plan(None), Some("衬衫")),
                Some(("衬衫，戴着项链".to_string(), BY_STEWARD))
            );
            assert_eq!(f.dressed(&plan(None), None), None);
        }
    }

    #[test]
    fn no_accessory_no_base_and_no_phrase() {
        let f = stored("女仆装", Some("steward"), None, 600);
        assert_eq!(f.accessory_base(), None);
        assert!(f.needs_steward(&plan(None)));
        assert_eq!(
            f.dressed(&plan(Some("毛衣")), None),
            Some(("毛衣".to_string(), BY_PLAN))
        );
    }

    #[test]
    fn the_accessory_states_the_change() {
        let f = with(
            TurnFacts {
                doing: Some("在看书".into()),
                ..Default::default()
            },
            Accessory::Necklace,
        );
        assert_eq!(
            f.picture_state().as_deref(),
            Some("在看书；刚戴上对方想看的项链，正在给对方看")
        );
        let f = with(TurnFacts::default(), Accessory::Lipstick);
        assert_eq!(
            f.picture_state().as_deref(),
            Some("刚涂上对方想看的口红，正在给对方看")
        );
        // Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
        // windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §4.
        for (accessory, want) in [
            (Accessory::Shoes, "刚穿上对方想看的鞋子，正在给对方看"),
            (Accessory::Socks, "刚穿上对方想看的袜子，正在给对方看"),
            (Accessory::Stockings, "刚穿上对方想看的丝袜，正在给对方看"),
            (Accessory::Hat, "刚戴上对方想看的帽子，正在给对方看"),
            (
                Accessory::TattooSticker,
                "刚贴上对方想看的纹身贴纸，正在给对方看",
            ),
        ] {
            let f = with(TurnFacts::default(), accessory);
            assert_eq!(f.picture_state().as_deref(), Some(want));
        }
        let f = with(TurnFacts::default(), Accessory::Mask);
        assert_eq!(f.picture_scene("场景"), "场景");
    }

    #[test]
    fn the_window_includes_its_edge() {
        assert!(within_window(45 * 60));
        assert!(!within_window(45 * 60 + 1));
    }

    #[test]
    fn the_carried_outfit_needs_wear_or_the_steward() {
        assert_eq!(
            stored("毛衣", Some("steward"), None, 600).carried_outfit(true),
            Some("毛衣")
        );
        assert_eq!(
            stored("毛衣", Some("steward"), None, 600).carried_outfit(false),
            None
        );
        assert_eq!(
            stored("女仆装", Some("engine"), Some("maid"), 600).carried_outfit(false),
            Some("女仆装")
        );
        assert_eq!(
            stored("刚把衣服脱了", Some("plan"), None, 600).carried_outfit(true),
            None
        );
        assert_eq!(
            stored("", None, Some("favorite"), 600).carried_outfit(true),
            None
        );
        assert_eq!(
            stored("毛衣", Some("steward"), None, 45 * 60 + 1).carried_outfit(true),
            None
        );
        assert_eq!(TurnFacts::default().carried_outfit(true), None);
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §7: a line the
    /// engine wrote is carried with or without a steward, inside the same
    /// window.
    #[test]
    fn the_carried_outfit_takes_the_engines_line() {
        for steward_on in [true, false] {
            assert_eq!(
                stored("什么都没穿", Some("engine"), None, 45 * 60).carried_outfit(steward_on),
                Some("什么都没穿"),
                "{steward_on}"
            );
            assert_eq!(
                stored("什么都没穿", Some("engine"), None, 46 * 60).carried_outfit(steward_on),
                None,
                "{steward_on}"
            );
        }
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §7: the
    /// picture's last source is the engine's own stored line, inside the
    /// window, and never the outfit an accepted `ask_wear` replaces.
    #[test]
    fn the_stored_engine_line_is_the_engines_and_recent() {
        let line = |f: &TurnFacts| f.stored_engine_line().map(|o| o.clothing.clone());
        let engine = |seconds| stored("什么都没穿", Some("engine"), None, seconds);
        assert_eq!(line(&engine(45 * 60)).as_deref(), Some("什么都没穿"));
        for f in [
            engine(46 * 60),
            stored("毛衣", Some("steward"), None, 600),
            stored("刚把衣服脱了", Some("plan"), None, 600),
            stored(" ", Some("engine"), Some("favorite"), 600),
            TurnFacts {
                asked: Some(asked(None, None)),
                ..engine(600)
            },
            TurnFacts::default(),
        ] {
            assert_eq!(line(&f), None, "{:?}", f.before.outfit);
        }
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §7: a stored
    /// line holds what was shown over her clothing, and is not shown it twice.
    #[test]
    fn what_a_stored_line_already_shows_is_not_added_again() {
        let half = TurnFacts {
            undress: Some(Undress::Half),
            ..Default::default()
        };
        for line in ["运动服，解开了一半", "运动服，解开了一半，戴着项链"] {
            assert_eq!(half.shown_clothing(Some(line)).as_deref(), Some(line));
        }
        let torn = TurnFacts {
            torn: true,
            ..Default::default()
        };
        for line in [
            "皮甲，在战斗中被撕破了大半",
            "皮甲，在战斗中被撕破了大半，戴着项链",
            "衣服在战斗中被撕破了大半",
        ] {
            assert_eq!(torn.shown_clothing(Some(line)).as_deref(), Some(line));
        }
    }

    #[test]
    fn the_steward_reads_the_last_outfit_whoever_dressed_her() {
        let w = stored("刚把衣服脱了", Some("plan"), None, 125)
            .last_worn()
            .unwrap();
        assert_eq!((w.clothing.as_str(), w.minutes), ("刚把衣服脱了", 2));
        assert!(stored("毛衣", Some("steward"), None, 45 * 60 + 1)
            .last_worn()
            .is_none());
        assert_eq!(TurnFacts::default().last_worn(), None);
    }

    #[test]
    fn the_place_is_carried_inside_the_window_and_shown_without_a_limit() {
        let at = |seconds_ago| TurnFacts {
            before: SceneBefore {
                place: Some(StoredPlace {
                    place: "在地铁上".into(),
                    seconds_ago,
                }),
                outfit: None,
            },
            ..Default::default()
        };
        assert_eq!(at(45 * 60).carried_place(), Some("在地铁上"));
        let f = at(3 * 86_400);
        assert_eq!(f.carried_place(), None);
        assert_eq!(f.stored_place().map(|p| p.place.as_str()), Some("在地铁上"));
        assert_eq!(TurnFacts::default().stored_place(), None);
    }

    #[test]
    fn the_event_lines_are_the_facts() {
        let f = TurnFacts {
            scene: Some("a".into()),
            last_scene: Some("b".into()),
            under_way: Some("c".into()),
            scripts: vec![("s".into(), "t".into())],
            just_now: Some("d".into()),
            date: Some("e".into()),
            ..Default::default()
        };
        assert_eq!(
            f.event_lines(),
            EventLines {
                scene: Some("a".into()),
                last_scene: Some("b".into()),
                under_way: Some("c".into()),
                scripts: vec![("s".into(), "t".into())],
                just_now: Some("d".into()),
                date: Some("e".into()),
            }
        );
    }

    /// Spec 2026-12-05-ask-wear-turn-picture-inputs-design.md §4: the picture
    /// of an accepted `ask_wear` turn states the change and reads no scene.
    #[test]
    fn an_accepted_ask_wear_states_the_change_and_drops_the_scene() {
        let f = TurnFacts {
            asked: Some(asked(None, Some("女仆装"))),
            ..Default::default()
        };
        assert_eq!(
            f.picture_state().as_deref(),
            Some("刚换上对方想看的这一身，正在给对方看")
        );
        assert_eq!(f.picture_scene("上一轮的事"), "");
        let f = TurnFacts {
            doing: Some("短途旅游；在坐火车".into()),
            ..f
        };
        assert_eq!(
            f.picture_state().as_deref(),
            Some("短途旅游；在坐火车；刚换上对方想看的这一身，正在给对方看")
        );
    }

    #[test]
    fn a_turn_without_an_ask_keeps_its_state_and_scene() {
        let f = TurnFacts {
            doing: Some("在坐火车".into()),
            ..Default::default()
        };
        assert_eq!(f.picture_state().as_deref(), Some("在坐火车"));
        assert_eq!(f.picture_scene("上一轮的事"), "上一轮的事");
        assert_eq!(TurnFacts::default().picture_state(), None);
    }

    /// Spec 2026-12-20-no-earlier-scene-on-a-together-start-reply-model-
    /// vision-and-inline-softening-design.md §6.3.
    #[test]
    fn a_seen_picture_reads_as_the_neutral_placeholder() {
        assert_eq!(
            with_image(Some(&UserImage::Seen), "你看"),
            "[用户发送了一张图片]\n\n你看"
        );
        assert_eq!(
            with_image(Some(&UserImage::Seen), ""),
            "[用户发送了一张图片]\n\n[用户未附文字]"
        );
    }

    /// Spec 2026-12-20-no-earlier-scene-on-a-together-start-reply-model-
    /// vision-and-inline-softening-design.md §5.
    #[test]
    fn picture_scene_is_empty_on_a_turn_that_starts_an_event() {
        let starting = TurnFacts {
            starts_event: true,
            ..Default::default()
        };
        assert_eq!(starting.picture_scene("用户: 上床"), "");
        let continuing = TurnFacts::default();
        assert_eq!(continuing.picture_scene("用户: 上床"), "用户: 上床");
    }

    /// Spec 2026-12-07-together-turn-without-after-design.md §4.2: on a turn
    /// that starts a together event the reply keeps the place from before,
    /// and the picture reads none.
    #[test]
    fn the_picture_reads_no_carried_place_on_a_turn_that_starts_an_event() {
        let carried = TurnFacts {
            last_scene: Some("在地铁上".into()),
            ..Default::default()
        };
        assert_eq!(carried.picture_last_scene(), Some("在地铁上"));
        assert_eq!(
            carried.event_lines().last_scene.as_deref(),
            Some("在地铁上")
        );
        let starting = TurnFacts {
            starts_event: true,
            ..carried
        };
        assert_eq!(starting.picture_last_scene(), None);
        assert_eq!(
            starting.event_lines().last_scene.as_deref(),
            Some("在地铁上")
        );
    }
}
