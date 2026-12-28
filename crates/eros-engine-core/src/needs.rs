// SPDX-License-Identifier: AGPL-3.0-only
//! The persona's needs and feelings as levels, read from her state
//! (`drives::State`), and what a give, a gesture and an event do to that
//! state (spec 2026-12-20-need-system-2-0-design.md §5.3, §7.3, §7.4, §8.1),
//! and what she wants of the user from it.

use serde::{Deserialize, Serialize};

use chrono::{DateTime, Utc};

use crate::drives::{self, Delta, Dim, State};
use crate::events::{ActionGroup, EventKind};
use crate::types::{GivenItem, UserAction};

/// One need's level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedLevel {
    Low,
    #[default]
    Mid,
    High,
}

/// The needs at one moment. Stored as a user row's `metadata.needs` and in a
/// voice call's snapshot, so the serde shape is a persisted contract. A value
/// stored before `outing` and `indulgence` existed reads them as `mid` (spec
/// 2026-10-28-outing-indulgence-needs-and-habits-design.md §2.1); one that
/// still carries `hunger` and `stamina` reads with the two keys ignored (spec
/// 2026-11-16-remove-hunger-stamina-design.md §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Needs {
    pub social: NeedLevel,
    pub emotional: NeedLevel,
    /// `high` wants to go out, `low` wants to stay in.
    #[serde(default)]
    pub outing: NeedLevel,
    /// `high` craves what she's hooked on: a smoke, a drink, weed, a coffee,
    /// a good meal, something sweet, salty or spicy, a hot pot, something
    /// cold, a milk tea, cooking a meal.
    #[serde(default)]
    pub indulgence: NeedLevel,
}

/// Whether the persona smokes, drinks, uses weed, drinks coffee, loves good
/// food, has a sweet tooth, a taste for salt or for spice, loves hot pot,
/// loves something cold, loves milk tea or loves to cook:
/// `art_metadata.smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`,
/// `sugar`, `salty`, `spicy`, `hotpot`, `ice`, `milk_tea`, `cooking`, each
/// `None` when unset (spec 2026-10-28 §3,
/// 2026-11-08 §4, 2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-
/// design.md §5.1, 2026-12-06-together-actions-dances-items-habits-and-lucky-
/// color-design.md §5, 2026-12-08-card-v1-5-persona-keys-weather-rides-and-
/// coat-design.md §3, 2026-12-08-card-v1-6-cooking-treats-and-meal-
/// invitations-design.md §2).
/// `diet` (`art_metadata.diet`) is carried with them for the give roll alone:
/// it is not a habit (§5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Habits {
    pub smoking: Option<bool>,
    pub alcoholic: Option<bool>,
    pub drug: Option<bool>,
    pub coffee: Option<bool>,
    pub gluttony: Option<bool>,
    pub sugar: Option<bool>,
    pub salty: Option<bool>,
    pub spicy: Option<bool>,
    pub hotpot: Option<bool>,
    pub ice: Option<bool>,
    pub milk_tea: Option<bool>,
    pub cooking: Option<bool>,
    /// `true` is on a diet.
    pub diet: Option<bool>,
}

impl Habits {
    /// How many of the twelve habits are `true`. `diet` is not one.
    pub fn count_true(self) -> usize {
        [
            self.smoking,
            self.alcoholic,
            self.drug,
            self.coffee,
            self.gluttony,
            self.sugar,
            self.salty,
            self.spicy,
            self.hotpot,
            self.ice,
            self.milk_tea,
            self.cooking,
        ]
        .into_iter()
        .filter(|h| *h == Some(true))
        .count()
    }

    /// The key for what `item` is: tobacco, alcohol, weed, coffee, a dish, a
    /// dessert, an ice treat or milk tea. `None` for any other item, or when
    /// the key is unset. `salty` and `spicy` are the key of no item; `hotpot`
    /// and `cooking` are the keys of the `hotpot_together` and
    /// `cook_together` actions, not of an item (`rolls_on_action`).
    pub fn uses(self, item: GivenItem) -> Option<bool> {
        match item {
            GivenItem::Cigarette => self.smoking,
            GivenItem::Alcohol => self.alcoholic,
            GivenItem::Herb => self.drug,
            GivenItem::Coffee => self.coffee,
            GivenItem::Cuisine => self.gluttony,
            GivenItem::Dessert => self.sugar,
            GivenItem::IceTreat => self.ice,
            GivenItem::MilkTea => self.milk_tea,
            _ => None,
        }
    }

    /// Whether a give of `item` takes the habit roll: its key is explicitly
    /// `false`, or she is on a diet and it is food, a dish, a dessert or an
    /// ice treat. A diet decides alone, whatever she craves; soup and every
    /// drink pass.
    pub fn rolls_on(self, item: GivenItem) -> bool {
        self.uses(item) == Some(false)
            || (self.diet == Some(true)
                && matches!(
                    item,
                    GivenItem::Food | GivenItem::Cuisine | GivenItem::Dessert | GivenItem::IceTreat
                ))
    }

    /// Whether `action` takes the habit roll: a `hotpot_together` when
    /// `hotpot` is explicitly `false` or she is on a diet (spec 2026-12-06-
    /// together-actions-dances-items-habits-and-lucky-color-design.md §2.2),
    /// a `cook_together` the same on `cooking` (spec 2026-12-08-card-v1-6-
    /// cooking-treats-and-meal-invitations-design.md §3.3), each whatever
    /// `gluttony` says; any other action as a give of what it has
    /// her take (`UserAction::consumed`). `false` for an action that hands
    /// her nothing.
    pub fn rolls_on_action(self, action: &UserAction) -> bool {
        match action {
            UserAction::HotpotTogether => self.hotpot == Some(false) || self.diet == Some(true),
            UserAction::CookTogether => self.cooking == Some(false) || self.diet == Some(true),
            a => a.consumed().is_some_and(|(item, _)| self.rolls_on(item)),
        }
    }
}

/// The six feelings as levels (spec 2026-12-20-need-system-2-0-design.md
/// §5.1). A feeling rests low; a stored value without one reads it as `low`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feelings {
    #[serde(default = "low")]
    pub anxiety: NeedLevel,
    #[serde(default = "low")]
    pub dejection: NeedLevel,
    #[serde(default = "low")]
    pub irritability: NeedLevel,
    #[serde(default = "low")]
    pub fear: NeedLevel,
    #[serde(default = "low")]
    pub elation: NeedLevel,
    #[serde(default = "low")]
    pub play: NeedLevel,
}

fn low() -> NeedLevel {
    NeedLevel::Low
}

impl Default for Feelings {
    fn default() -> Self {
        Feelings {
            anxiety: NeedLevel::Low,
            dejection: NeedLevel::Low,
            irritability: NeedLevel::Low,
            fear: NeedLevel::Low,
            elation: NeedLevel::Low,
            play: NeedLevel::Low,
        }
    }
}

/// Her state as everything outside the engine's arithmetic reads it: the
/// four needs and the six feelings, each a level. On the wire the two sit in
/// one object of ten keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Levels {
    #[serde(flatten)]
    pub needs: Needs,
    #[serde(flatten)]
    pub feelings: Feelings,
}

/// The levels `state` reads as (spec §5.3).
pub fn levels(state: &State) -> Levels {
    let at = |dim: Dim| drives::level(dim, state.base.get(dim));
    Levels {
        needs: Needs {
            social: at(Dim::Social),
            emotional: at(Dim::Emotional),
            outing: at(Dim::Outing),
            indulgence: at(Dim::Indulgence),
        },
        feelings: Feelings {
            anxiety: at(Dim::Anxiety),
            dejection: at(Dim::Dejection),
            irritability: at(Dim::Irritability),
            fear: at(Dim::Fear),
            elation: at(Dim::Elation),
            play: at(Dim::Play),
        },
    }
}

/// How many times in a row each need has been said in the reply at the
/// level it is at (spec §9.2). Zero for a need at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Voiced {
    #[serde(default)]
    pub social: u8,
    #[serde(default)]
    pub emotional: u8,
    #[serde(default)]
    pub outing: u8,
    #[serde(default)]
    pub indulgence: u8,
}

/// Each further turn a need stays at a level, the chance it is said again
/// is this much of the last.
const VOICE_FADE: f64 = 0.7;

/// One need for [`voice`]: the level the reply's line reads and the count
/// to store. `low_counts`: whether `low` is worth saying for this need.
fn voice_one(
    was: Option<NeedLevel>,
    level: NeedLevel,
    count: u8,
    roll: f64,
    low_counts: bool,
) -> (NeedLevel, u8) {
    let up = level == NeedLevel::High || (low_counts && level == NeedLevel::Low);
    if !up {
        (NeedLevel::Mid, 0)
    } else if was != Some(level) {
        (level, 1)
    } else if roll < VOICE_FADE.powi(i32::from(count)) {
        (level, count.saturating_add(1))
    } else {
        (NeedLevel::Mid, count)
    }
}

/// What the reply says of her needs this turn, and the counts to store
/// (spec §9.2). `now` are her needs this turn, `previous` those of the
/// state stored before it, `said` its counts, `rolls` four draws in
/// `[0, 1)`, one per need. A need is worth saying when it is off `mid`
/// (`indulgence` only at `high`). It is said on the turn it arrives at a
/// level, then with a chance of 0.7 to the power of the times it has been
/// said. The needs returned are `now` with every need left unsaid at `mid`,
/// which is how the reply's line reads them.
pub fn voice(
    previous: Option<&Needs>,
    now: &Needs,
    said: Voiced,
    rolls: [f64; 4],
) -> (Needs, Voiced) {
    let was = |pick: fn(&Needs) -> NeedLevel| previous.map(pick);
    let (social, s) = voice_one(was(|p| p.social), now.social, said.social, rolls[0], true);
    let (emotional, e) = voice_one(
        was(|p| p.emotional),
        now.emotional,
        said.emotional,
        rolls[1],
        true,
    );
    let (outing, o) = voice_one(was(|p| p.outing), now.outing, said.outing, rolls[2], true);
    let (indulgence, i) = voice_one(
        was(|p| p.indulgence),
        now.indulgence,
        said.indulgence,
        rolls[3],
        false,
    );
    (
        Needs {
            social,
            emotional,
            outing,
            indulgence,
        },
        Voiced {
            social: s,
            emotional: e,
            outing: o,
            indulgence: i,
        },
    )
}

/// The counts to store after a turn on which she does not speak (a ghost,
/// a picture alone): nothing was said, so a need still at the level it was
/// stored at keeps its count, and one that has arrived at a level, or left
/// it, has none. The next reply then says what arrived.
pub fn unvoiced(previous: Option<&Needs>, now: &Needs, said: Voiced) -> Voiced {
    let keep = |was: Option<NeedLevel>, level: NeedLevel, count: u8, low_counts: bool| {
        let up = level == NeedLevel::High || (low_counts && level == NeedLevel::Low);
        if up && was == Some(level) {
            count
        } else {
            0
        }
    };
    Voiced {
        social: keep(previous.map(|p| p.social), now.social, said.social, true),
        emotional: keep(
            previous.map(|p| p.emotional),
            now.emotional,
            said.emotional,
            true,
        ),
        outing: keep(previous.map(|p| p.outing), now.outing, said.outing, true),
        indulgence: keep(
            previous.map(|p| p.indulgence),
            now.indulgence,
            said.indulgence,
            false,
        ),
    }
}

/// What a turn stores beside her state (spec §8.1): how often the reply has
/// said each need, and when a message last woke her at a cost (§11.3).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Marks {
    pub voiced: Voiced,
    pub woke_at: Option<DateTime<Utc>>,
}

/// What a user row's `metadata.needs` holds (spec §8.1): the state a turn
/// stored with its marks, or the four levels a judge rated before there was
/// a state.
// Read once per row and taken apart at once: not worth a box.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Stored {
    State(State, Marks),
    Levels(Needs),
}

/// The version of the stored form [`snapshot_json`] writes.
const SNAPSHOT_VERSION: u64 = 2;

/// `json` as a stored state or an older rating; `None` for anything else,
/// a later version's shape included.
pub fn stored(json: &serde_json::Value) -> Option<Stored> {
    match json.get("v") {
        Some(v) if v.as_u64() == Some(SNAPSHOT_VERSION) => {
            let state = serde_json::from_value(json.clone()).ok()?;
            let read = |key: &str| json.get(key).cloned();
            let marks = Marks {
                voiced: read("voiced")
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or_default(),
                woke_at: read("woke_at").and_then(|v| serde_json::from_value(v).ok()),
            };
            Some(Stored::State(state, marks))
        }
        Some(_) => None,
        None => serde_json::from_value(json.clone())
            .ok()
            .map(Stored::Levels),
    }
}

/// `state` and its marks, in the form a turn stores.
pub fn snapshot_json(state: &State, marks: &Marks) -> serde_json::Value {
    let mut json = serde_json::to_value(state).expect("State serializes");
    json["v"] = SNAPSHOT_VERSION.into();
    json["voiced"] = serde_json::to_value(marks.voiced).expect("Voiced serializes");
    json["woke_at"] = serde_json::to_value(marks.woke_at).expect("a time serializes");
    json
}

/// The state an older rating stands for (spec §8.1): each need in the middle
/// of the band it was rated in, everything else at rest.
pub fn seeded(rated: &Needs, habits: Habits) -> State {
    let mut state = State::at_rest(habits.count_true());
    for (dim, level) in [
        (Dim::Social, rated.social),
        (Dim::Emotional, rated.emotional),
        (Dim::Outing, rated.outing),
        (Dim::Indulgence, rated.indulgence),
    ] {
        state.base.set(
            dim,
            match level {
                NeedLevel::Low => 0.25,
                NeedLevel::Mid => 0.50,
                NeedLevel::High => 0.75,
            },
        );
    }
    state
}

/// How far ahead the next change of a level is looked for, and in what
/// steps.
pub const CHANGE_HORIZON_HOURS: i64 = 72;
const CHANGE_STEP_MINUTES: i64 = 15;
/// A state stored longer ago than this has come to rest: no change is
/// looked for.
const SETTLED_AFTER_DAYS: i64 = 10;

/// The first moment after `now` at which `state`, stored at `stored_at`,
/// reads as other levels than it does at `now`, with nothing new happening
/// and her asleep over the `asleep` spans; `None` when no level changes
/// within the horizon. The fold has no closed
/// form, so this steps it forward.
pub fn next_level_change(
    state: &State,
    stored_at: DateTime<Utc>,
    now: DateTime<Utc>,
    inputs: &[drives::Timed],
    asleep: &[drives::Span],
    habits: Habits,
) -> Option<DateTime<Utc>> {
    if now - stored_at > chrono::Duration::days(SETTLED_AFTER_DAYS) {
        return None;
    }
    let at = |t| {
        levels(&drives::advance(
            state,
            stored_at,
            t,
            inputs,
            asleep,
            habits.count_true(),
        ))
    };
    let current = at(now);
    (1..=CHANGE_HORIZON_HOURS * 60 / CHANGE_STEP_MINUTES)
        .map(|n| now + chrono::Duration::minutes(n * CHANGE_STEP_MINUTES))
        .find(|t| at(*t) != current)
}

// What her state takes from the things that happen around a turn, as
// nominal deltas for `drives::apply_deltas` (spec
// 2026-12-20-need-system-2-0-design.md §7.3, §7.4). These tables are the
// engine's own: Drivesoid has nothing for a give, a gesture or a life event.

/// Something she is hooked on eases the craving and loosens her up.
const HABIT_ITEM: &[Delta] = &[
    (Dim::Social, 0.15),
    (Dim::Indulgence, -0.30),
    (Dim::Elation, 0.10),
];
/// Medicine and coffee do the opposite of loosening her up.
const SOBERING: &[Delta] = &[(Dim::Social, -0.15), (Dim::Indulgence, -0.15)];
/// Anything else given to her is being cared about.
const GIFT: &[Delta] = &[(Dim::Emotional, -0.08), (Dim::Elation, 0.12)];
/// A hug, a kiss, a pat.
const COMFORT: &[Delta] = &[
    (Dim::Anxiety, -0.15),
    (Dim::Dejection, -0.10),
    (Dim::Emotional, -0.15),
];
/// Company, whatever the two of them do.
const COMPANY: Delta = (Dim::Social, -0.10);

/// What an accepted give of `item` does (§7.3). The quantity does not count.
pub fn give_deltas(item: GivenItem) -> &'static [Delta] {
    use GivenItem::*;
    match item {
        Cigarette | Alcohol | Herb | Cuisine | Dessert | IceTreat => HABIT_ITEM,
        Medicine | Coffee => SOBERING,
        _ => GIFT,
    }
}

/// Sex together asked without protection, accepted: she is taken to want it.
/// `protection` is on the action, not on the event, so the row is here; it is
/// also what an accepted ask of hers without protection adds to its event
/// (spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
/// design.md §5.6).
pub const UNPROTECTED_SEX: &[Delta] = &[(Dim::Play, 0.20)];

/// What `action`, accepted, does on its own turn (§7.3): a give, a gift, a
/// comforting gesture, or sex together without protection. Nothing for any
/// other action that starts something the two do together: its event row
/// carries that ([`event_deltas`]), so it is counted once.
pub fn accepted_deltas(action: &UserAction) -> &'static [Delta] {
    match action {
        UserAction::SexTogether {
            protection: false, ..
        } => UNPROTECTED_SEX,
        _ if action.together_kind().is_some() => &[],
        UserAction::Give { item, .. } => give_deltas(*item),
        UserAction::Gift { .. } => GIFT,
        UserAction::Hug
        | UserAction::HugFromBehind
        | UserAction::Kiss
        | UserAction::FrenchKiss
        | UserAction::Pat => COMFORT,
        _ => &[],
    }
}

/// What she might want of the user (spec 2026-12-22-life-choices-2-0-design.md
/// §7, §8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Meal,
    FormalDinner,
    Trip,
    Bed,
    Bath,
}

/// Whether she wants it. `returned` is her state as the first message of
/// the run found her, read for `social` only; `left` is her state as the
/// turn left her, read for everything else.
///
/// Every want but the bath needs her not upset: none of the four negative
/// feelings `high`. A meal is wanted when `social` was `high` on her
/// return, or when she has a food habit (`gluttony` or `cooking`) and
/// `indulgence` is `high`. A formal dinner is wanted when `elation` is
/// `high`, a trip when `outing` is, and a bed when `play` or `elation` is.
/// A bath is wanted when `elation` is `mid` or `high` and none of the four
/// negative feelings is `mid` or `high`.
pub fn wants(want: Want, returned: &State, left: &State, habits: Habits) -> bool {
    let level = |state: &State, dim: Dim| drives::level(dim, state.base.get(dim));
    let high = |state: &State, dim: Dim| level(state, dim) == NeedLevel::High;
    let negative = || Dim::ALL.into_iter().filter(|dim| dim.is_negative());
    let upset = negative().any(|dim| high(left, dim));
    match want {
        Want::Meal => {
            let food_habit = habits.gluttony == Some(true) || habits.cooking == Some(true);
            !upset && (high(returned, Dim::Social) || (food_habit && high(left, Dim::Indulgence)))
        }
        Want::FormalDinner => !upset && high(left, Dim::Elation),
        Want::Trip => !upset && high(left, Dim::Outing),
        Want::Bed => !upset && (high(left, Dim::Play) || high(left, Dim::Elation)),
        Want::Bath => {
            level(left, Dim::Elation) != NeedLevel::Low
                && negative().all(|dim| level(left, dim) == NeedLevel::Low)
        }
    }
}

/// How many of the four negative feelings are `high`.
pub fn bad_feelings(state: &State) -> usize {
    Dim::ALL
        .into_iter()
        .filter(|dim| dim.is_negative())
        .filter(|dim| drives::level(*dim, state.base.get(*dim)) == NeedLevel::High)
        .count()
}

/// The item a together kind stands for a give of, as `UserAction::consumed`
/// has it for the action that places the kind.
fn shared_item(kind: EventKind) -> Option<GivenItem> {
    use EventKind::*;
    Some(match kind {
        SmokingTogether => GivenItem::Cigarette,
        SmokingWeedTogether => GivenItem::Herb,
        DrinkingTogether => GivenItem::Alcohol,
        EatingHotpotTogether
        | EatingTogether
        | CookingTogether
        | BarbecuingTogether
        | EatingSeafoodTogether
        | FormalDinnerTogether => GivenItem::Cuisine,
        DrinkingMilkTeaTogether => GivenItem::MilkTea,
        _ => return None,
    })
}

/// Whether an event of `kind` is the two of them eating together: a together
/// kind that stands for a shared dish.
pub fn is_shared_meal(kind: EventKind) -> bool {
    shared_item(kind) == Some(GivenItem::Cuisine)
}

/// What an event of `kind` does to her state when it starts (§7.4). A kind
/// takes the first row it matches; most kinds move nothing.
pub fn event_deltas(kind: EventKind) -> Vec<Delta> {
    use Dim::*;
    use EventKind::*;
    let row: &[Delta] = match kind {
        WantQuarrel | WantQuarrelStranger | WantQuarrelSuperior | WantQuarrelClient
        | ScoldedByStranger | ScoldedBySuperior | ScoldedByClient => {
            &[(Irritability, 0.20), (Dejection, 0.10)]
        }
        GotHitByStranger | GotHitBySuperior | GotHitByClient => {
            &[(Irritability, 0.20), (Dejection, 0.10), (Fear, 0.15)]
        }
        Irritable => &[(Irritability, 0.25)],
        ExMessage | ExWantsBack => &[(Anxiety, 0.12), (Emotional, 0.15)],
        Unwell | Sick | Hospitalized | PostSurgery => &[(Dejection, 0.12), (Emotional, 0.15)],
        PeriodScare | PregnancyScare => &[(Fear, 0.25), (Anxiety, 0.20)],
        GotLost | MissedRide => &[(Anxiety, 0.10), (Irritability, 0.10)],
        WantToQuitJob | PonderingLife => &[(Dejection, 0.10)],
        WantToGoOut => &[(Outing, 0.25)],
        WantToGoHome => &[(Outing, -0.25)],
        BrosGathering | SisGathering => &[(Social, -0.20), (Elation, 0.10)],
        FlashOfInspiration => &[(Elation, 0.20)],
        OnADate | TravelingTogether => &[
            (Outing, -0.25),
            (Social, -0.15),
            (Emotional, -0.10),
            (Elation, 0.20),
        ],
        HavingSexTogether => &[(Emotional, -0.15), (Anxiety, -0.10), (Elation, 0.20)],
        AsleepTogether => &[(Emotional, -0.15), (Anxiety, -0.10)],
        k if k.together_group() == Some(ActionGroup::Outdoor) => {
            &[(Outing, -0.25), (Social, -0.10), (Elation, 0.10)]
        }
        k => {
            return match shared_item(k) {
                Some(item) => {
                    let mut deltas = give_deltas(item).to_vec();
                    deltas.push(COMPANY);
                    deltas
                }
                None if k.together_group().is_some() => vec![COMPANY],
                None => Vec::new(),
            };
        }
    };
    row.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::GivenItem;
    use serde_json::json;
    use NeedLevel::{High, Low, Mid};

    fn habits(true_keys: usize) -> Habits {
        let set = |i: usize| Some(i < true_keys);
        Habits {
            smoking: set(0),
            alcoholic: set(1),
            drug: set(2),
            coffee: set(3),
            gluttony: set(4),
            ..Habits::default()
        }
    }

    #[test]
    fn needs_serde_shape() {
        let n = Needs {
            social: Low,
            emotional: Mid,
            outing: High,
            indulgence: Low,
        };
        let v = serde_json::to_value(n).unwrap();
        assert_eq!(
            v,
            json!({"social": "low", "emotional": "mid", "outing": "high", "indulgence": "low"})
        );
        assert_eq!(serde_json::from_value::<Needs>(v).unwrap(), n);
        assert!(serde_json::from_value::<Needs>(json!({"social": "low"})).is_err());
        assert!(
            serde_json::from_value::<Needs>(json!({"social": "medium", "emotional": "mid"}))
                .is_err()
        );
    }

    /// Rows written before `hunger` and `stamina` were removed keep reading;
    /// the two keys are ignored.
    #[test]
    fn a_rating_stored_with_hunger_and_stamina_still_reads() {
        let four =
            json!({"hunger": "high", "social": "low", "stamina": "mid", "emotional": "high"});
        assert_eq!(
            serde_json::from_value::<Needs>(four).unwrap(),
            Needs {
                social: Low,
                emotional: High,
                outing: Mid,
                indulgence: Mid,
            }
        );
        let six = json!({"hunger": "high", "social": "low", "stamina": "mid", "emotional": "high",
            "outing": "low", "indulgence": "high"});
        assert_eq!(
            serde_json::from_value::<Needs>(six).unwrap(),
            Needs {
                social: Low,
                emotional: High,
                outing: Low,
                indulgence: High,
            }
        );
        assert!(
            serde_json::from_value::<Needs>(json!({"hunger": "high", "stamina": "mid"})).is_err()
        );
    }

    #[test]
    fn habits_count_and_uses() {
        assert_eq!(Habits::default().count_true(), 0);
        assert_eq!(habits(0).count_true(), 0);
        assert_eq!(habits(2).count_true(), 2);
        assert_eq!(habits(4).count_true(), 4);
        let h = Habits {
            smoking: Some(true),
            alcoholic: Some(false),
            drug: None,
            coffee: Some(false),
            gluttony: None,
            ..Habits::default()
        };
        assert_eq!(h.uses(GivenItem::Cigarette), Some(true));
        assert_eq!(h.uses(GivenItem::Alcohol), Some(false));
        assert_eq!(h.uses(GivenItem::Herb), None);
        assert_eq!(h.uses(GivenItem::Coffee), Some(false));
        assert_eq!(h.uses(GivenItem::Tea), None);
    }

    #[test]
    fn the_three_tastes_are_habits_and_diet_is_not() {
        let h = Habits {
            sugar: Some(true),
            salty: Some(true),
            spicy: Some(true),
            diet: Some(true),
            ..Habits::default()
        };
        assert_eq!(h.count_true(), 3);
        assert_eq!(h.uses(GivenItem::Dessert), Some(true));
        assert_eq!(h.uses(GivenItem::Soup), None);
        assert_eq!(
            drives::params(Dim::Indulgence, h.count_true()).tau_hours,
            4.0
        );
        let dieting = Habits {
            diet: Some(true),
            ..Habits::default()
        };
        assert_eq!(dieting.count_true(), 0);
    }

    #[test]
    fn what_takes_the_roll() {
        use GivenItem::*;
        let diet = Habits {
            diet: Some(true),
            gluttony: Some(true),
            sugar: Some(true),
            ..Habits::default()
        };
        for i in [Food, Cuisine, Dessert] {
            assert!(diet.rolls_on(i), "{i:?}");
        }
        for i in [Soup, SoftDrink, Tea, Coffee, Alcohol, Flower] {
            assert!(!diet.rolls_on(i), "{i:?}");
        }
        for d in [Some(false), None] {
            let h = Habits {
                diet: d,
                ..Habits::default()
            };
            for i in [Food, Cuisine, Dessert] {
                assert!(!h.rolls_on(i), "{d:?} {i:?}");
            }
        }
        let no_sugar = Habits {
            sugar: Some(false),
            ..Habits::default()
        };
        assert!(no_sugar.rolls_on(Dessert) && !no_sugar.rolls_on(Food));
        for (k, h) in [
            (
                "salty",
                Habits {
                    salty: Some(false),
                    ..Habits::default()
                },
            ),
            (
                "spicy",
                Habits {
                    spicy: Some(false),
                    ..Habits::default()
                },
            ),
        ] {
            for i in [Food, Cuisine, Dessert, Soup] {
                assert!(!h.rolls_on(i), "{k} {i:?}");
            }
        }
    }

    /// `ice` is the habit for an ice treat, which a diet rolls on as it does
    /// a dessert, and which moves her needs as a dessert does (spec
    /// 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
    /// design.md §4.2, §5).
    #[test]
    fn an_ice_treat_reads_ice_and_diet() {
        let no_ice = Habits {
            ice: Some(false),
            ..Habits::default()
        };
        assert!(no_ice.rolls_on(GivenItem::IceTreat));
        assert!(!no_ice.rolls_on(GivenItem::Dessert));
        let dieting = Habits {
            diet: Some(true),
            ice: Some(true),
            ..Habits::default()
        };
        assert!(dieting.rolls_on(GivenItem::IceTreat));
        assert!(!Habits::default().rolls_on(GivenItem::IceTreat));
        assert_eq!(
            Habits {
                ice: Some(true),
                ..Habits::default()
            }
            .uses(GivenItem::IceTreat),
            Some(true)
        );
        assert_eq!(
            give_deltas(GivenItem::IceTreat),
            give_deltas(GivenItem::Dessert)
        );
    }

    /// The ten habits count toward the drift; `hotpot` is the key of no item.
    #[test]
    fn hotpot_and_ice_are_habits() {
        let h = Habits {
            hotpot: Some(true),
            ice: Some(true),
            ..Habits::default()
        };
        assert_eq!(h.count_true(), 2);
        assert_eq!(
            drives::params(Dim::Indulgence, h.count_true()).tau_hours,
            8.0
        );
        let no_hotpot = Habits {
            hotpot: Some(false),
            ..Habits::default()
        };
        for i in [GivenItem::Cuisine, GivenItem::Food, GivenItem::Soup] {
            assert!(!no_hotpot.rolls_on(i), "{i:?}");
        }
        let every = Habits {
            smoking: Some(true),
            alcoholic: Some(true),
            drug: Some(true),
            coffee: Some(true),
            gluttony: Some(true),
            sugar: Some(true),
            salty: Some(true),
            spicy: Some(true),
            hotpot: Some(true),
            ice: Some(true),
            milk_tea: None,
            cooking: None,
            diet: Some(true),
        };
        assert_eq!(every.count_true(), 10);
    }

    /// `milk_tea` is a habit in full: it counts, it is the key of the item,
    /// an explicit `false` rolls a give of it, and a diet does not (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md §3).
    #[test]
    fn milk_tea_is_a_habit() {
        let h = Habits {
            milk_tea: Some(true),
            ..Habits::default()
        };
        assert_eq!(h.count_true(), 1);
        assert_eq!(h.uses(GivenItem::MilkTea), Some(true));
        assert_eq!(Habits::default().uses(GivenItem::MilkTea), None);
        let no_milk_tea = Habits {
            milk_tea: Some(false),
            ..Habits::default()
        };
        assert!(no_milk_tea.rolls_on(GivenItem::MilkTea));
        assert!(!no_milk_tea.rolls_on(GivenItem::SoftDrink));
        assert!(!h.rolls_on(GivenItem::MilkTea));
        let dieting = Habits {
            diet: Some(true),
            ..Habits::default()
        };
        assert!(!dieting.rolls_on(GivenItem::MilkTea));
        // It moves her state as a soft drink does: a gift, no appetite.
        assert_eq!(
            give_deltas(GivenItem::MilkTea),
            give_deltas(GivenItem::SoftDrink)
        );
        assert!(!give_deltas(GivenItem::MilkTea)
            .iter()
            .any(|(dim, _)| *dim == Dim::Indulgence));
        let every = Habits {
            smoking: Some(true),
            alcoholic: Some(true),
            drug: Some(true),
            coffee: Some(true),
            gluttony: Some(true),
            sugar: Some(true),
            salty: Some(true),
            spicy: Some(true),
            hotpot: Some(true),
            ice: Some(true),
            milk_tea: Some(true),
            cooking: None,
            diet: Some(true),
        };
        assert_eq!(every.count_true(), 11);
    }

    /// `cooking` is a habit of no item: it counts toward the drift, and no
    /// give is the key's (spec 2026-12-08-card-v1-6-cooking-treats-and-meal-
    /// invitations-design.md §2).
    #[test]
    fn cooking_is_a_habit_of_no_item() {
        let h = Habits {
            cooking: Some(true),
            ..Habits::default()
        };
        assert_eq!(h.count_true(), 1);
        let no_cooking = Habits {
            cooking: Some(false),
            ..Habits::default()
        };
        for i in [
            GivenItem::Food,
            GivenItem::Cuisine,
            GivenItem::Soup,
            GivenItem::Dessert,
            GivenItem::IceTreat,
            GivenItem::MilkTea,
            GivenItem::SoftDrink,
            GivenItem::Coffee,
            GivenItem::Alcohol,
        ] {
            assert!(!no_cooking.rolls_on(i), "{i:?}");
            assert_eq!(no_cooking.uses(i), None, "{i:?}");
        }
    }

    /// `gluttony` is the habit for a dish; plain food has none (spec
    /// 2026-11-08 §4).
    #[test]
    fn cuisine_is_the_gluttony_habit() {
        let h = Habits {
            gluttony: Some(false),
            ..Habits::default()
        };
        assert_eq!(h.uses(GivenItem::Cuisine), Some(false));
        assert_eq!(h.uses(GivenItem::Food), None);
    }

    fn at(hours_after: i64) -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp(1_800_000_000 + hours_after * 3600, 0).unwrap()
    }

    #[test]
    fn levels_read_each_dimension_by_its_thresholds() {
        let mut s = State::at_rest(0);
        s.base.social = 0.70;
        s.base.outing = 0.30;
        s.base.anxiety = 0.50;
        s.base.play = 0.70;
        s.base.fear = 0.40;
        let l = levels(&s);
        assert_eq!(
            l.needs,
            Needs {
                social: High,
                emotional: Mid,
                outing: Low,
                indulgence: Mid
            }
        );
        assert_eq!(
            l.feelings,
            Feelings {
                anxiety: Mid,
                play: High,
                ..Feelings::default()
            }
        );
    }

    #[test]
    fn levels_are_one_object_of_ten_keys_on_the_wire() {
        let json = serde_json::to_value(levels(&State::at_rest(0))).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 10);
        assert_eq!(json["social"], "mid");
        assert_eq!(json["elation"], "low");
        // A value written before there were feelings reads them as low.
        let old: Levels =
            serde_json::from_value(json!({"social": "high", "emotional": "low"})).unwrap();
        assert_eq!(old.feelings, Feelings::default());
        assert_eq!(old.needs.outing, Mid);
    }

    #[test]
    fn a_snapshot_round_trips() {
        let mut s = State::at_rest(2);
        s.base.anxiety = 0.61;
        s.replied = false;
        let said = Voiced {
            social: 2,
            ..Voiced::default()
        };
        let marks = Marks {
            voiced: said,
            woke_at: Some(at(3)),
        };
        let json = snapshot_json(&s, &marks);
        assert_eq!(json["v"], 2);
        assert_eq!(json["voiced"]["social"], 2);
        assert_eq!(json["woke_at"], serde_json::json!(at(3)));
        assert_eq!(stored(&json), Some(Stored::State(s.clone(), marks)));
        // One stored before there were marks reads as nothing said yet and
        // never woken.
        let mut bare = json.clone();
        bare.as_object_mut().unwrap().remove("voiced");
        bare.as_object_mut().unwrap().remove("woke_at");
        assert_eq!(
            stored(&bare),
            Some(Stored::State(s.clone(), Marks::default()))
        );
        // Never woken is written as null and reads back as none.
        let json = snapshot_json(&s, &Marks::default());
        assert!(json["woke_at"].is_null());
        assert_eq!(stored(&json), Some(Stored::State(s, Marks::default())));
    }

    fn four(
        social: NeedLevel,
        emotional: NeedLevel,
        outing: NeedLevel,
        indulgence: NeedLevel,
    ) -> Needs {
        Needs {
            social,
            emotional,
            outing,
            indulgence,
        }
    }

    /// Spec §9.2: a need is said on the turn it arrives at a level, and with
    /// a falling chance on each turn it stays there.
    #[test]
    fn a_need_is_said_when_it_arrives_and_less_and_less_after() {
        let rest = four(Mid, Mid, Mid, Mid);
        let lonely = four(High, Mid, Mid, Mid);
        let never = [0.999; 4];
        // It arrived: said whatever the roll.
        let (shown, said) = voice(Some(&rest), &lonely, Voiced::default(), never);
        assert_eq!(shown, lonely);
        assert_eq!(said.social, 1);
        // Still there: 0.7 this time.
        let (shown, again) = voice(Some(&lonely), &lonely, said, [0.69; 4]);
        assert_eq!(shown, lonely);
        assert_eq!(again.social, 2);
        let (shown, kept) = voice(Some(&lonely), &lonely, said, [0.71; 4]);
        assert_eq!(shown, rest, "not said this turn");
        assert_eq!(kept.social, 1, "an unsaid turn does not count");
        // Then 0.49.
        let (shown, _) = voice(Some(&lonely), &lonely, again, [0.48; 4]);
        assert_eq!(shown, lonely);
        let (shown, _) = voice(Some(&lonely), &lonely, again, [0.50; 4]);
        assert_eq!(shown, rest);
    }

    #[test]
    fn a_need_at_rest_is_not_said_and_forgets_its_count() {
        let rest = four(Mid, Mid, Mid, Mid);
        let said = Voiced {
            social: 3,
            emotional: 1,
            outing: 2,
            indulgence: 4,
        };
        let (shown, after) = voice(Some(&four(High, Low, High, High)), &rest, said, [0.0; 4]);
        assert_eq!(shown, rest);
        assert_eq!(after, Voiced::default());
    }

    #[test]
    fn a_change_of_level_starts_over() {
        let said = Voiced {
            outing: 5,
            ..Voiced::default()
        };
        let (shown, after) = voice(
            Some(&four(Mid, Mid, High, Mid)),
            &four(Mid, Mid, Low, Mid),
            said,
            [0.999; 4],
        );
        assert_eq!(shown.outing, Low);
        assert_eq!(after.outing, 1);
    }

    #[test]
    fn low_indulgence_is_never_said() {
        let (shown, after) = voice(
            Some(&four(Mid, Mid, Mid, High)),
            &four(Mid, Mid, Mid, Low),
            Voiced::default(),
            [0.0; 4],
        );
        assert_eq!(shown.indulgence, Mid);
        assert_eq!(after.indulgence, 0);
    }

    #[test]
    fn with_nothing_stored_before_what_she_wants_is_said() {
        let now = four(Low, High, Mid, High);
        let (shown, after) = voice(None, &now, Voiced::default(), [0.999; 4]);
        assert_eq!(shown, now);
        assert_eq!(
            after,
            Voiced {
                social: 1,
                emotional: 1,
                outing: 0,
                indulgence: 1
            }
        );
    }

    /// A turn on which she does not speak says nothing: a need that has
    /// just arrived is still to be said, and one already said keeps its
    /// count.
    #[test]
    fn a_turn_without_a_reply_says_nothing() {
        let was = four(High, Mid, Low, High);
        let now = four(High, High, Mid, High);
        let said = Voiced {
            social: 2,
            emotional: 0,
            outing: 3,
            indulgence: 0,
        };
        let after = unvoiced(Some(&was), &now, said);
        assert_eq!(
            after,
            Voiced {
                social: 2,     // unchanged level: the count stands
                emotional: 0,  // just arrived: not said yet
                outing: 0,     // back at rest
                indulgence: 0, // was never said
            }
        );
        // So the next reply says what arrived, whatever the roll.
        let (shown, _) = voice(Some(&now), &now, after, [0.999; 4]);
        assert_eq!(shown.emotional, High);
        assert_eq!(shown.indulgence, High);
        // A level that changed while she was silent starts over too.
        let flipped = unvoiced(
            Some(&four(Low, Mid, Mid, Mid)),
            &four(High, Mid, Mid, Mid),
            said,
        );
        assert_eq!(flipped.social, 0);
        assert_eq!(unvoiced(None, &now, said).social, 0);
    }

    /// Each need takes its own roll.
    #[test]
    fn the_four_rolls_are_independent() {
        let now = four(High, High, High, High);
        let said = Voiced {
            social: 1,
            emotional: 1,
            outing: 1,
            indulgence: 1,
        };
        let (shown, after) = voice(Some(&now), &now, said, [0.1, 0.9, 0.1, 0.9]);
        assert_eq!(shown, four(High, Mid, High, Mid));
        assert_eq!(
            after,
            Voiced {
                social: 2,
                emotional: 1,
                outing: 2,
                indulgence: 1
            }
        );
    }

    #[test]
    fn an_old_rating_reads_as_levels() {
        for json in [
            json!({"social": "low", "emotional": "high"}),
            json!({"social": "low", "emotional": "high", "hunger": "high", "stamina": "low"}),
        ] {
            assert_eq!(
                stored(&json),
                Some(Stored::Levels(Needs {
                    social: Low,
                    emotional: High,
                    outing: Mid,
                    indulgence: Mid
                }))
            );
        }
    }

    #[test]
    fn anything_else_is_no_snapshot() {
        let mut headless = snapshot_json(&State::at_rest(0), &Marks::default());
        headless.as_object_mut().unwrap().remove("mood");
        for json in [
            json!({}),
            json!({"v": 3}),
            json!("x"),
            json!(null),
            headless,
        ] {
            assert_eq!(stored(&json), None, "{json}");
        }
    }

    #[test]
    fn a_seed_reads_back_as_the_levels_it_came_from() {
        for level in [Low, Mid, High] {
            let rated = Needs {
                social: level,
                emotional: level,
                outing: level,
                indulgence: level,
            };
            let seed = seeded(&rated, habits(1));
            let l = levels(&seed);
            assert_eq!(l.needs, rated);
            assert_eq!(l.feelings, Feelings::default());
            assert_eq!(seed.mood, State::at_rest(1).mood);
            assert!(seed.replied);
        }
    }

    #[test]
    fn the_next_change_is_found() {
        let alone = State {
            replied: false,
            ..State::at_rest(0)
        };
        // Five hours on, `social` is still mid; it reads high from about
        // nine hours.
        let change = next_level_change(&alone, at(0), at(5), &[], &[], Habits::default()).unwrap();
        let hours = (change - at(0)).num_minutes() as f64 / 60.0;
        assert!((8.5..=9.25).contains(&hours), "{hours}");
        // Six hours asleep on the way are not time away: six hours later.
        let night = [drives::Span {
            from: at(2),
            to: at(8),
        }];
        let change =
            next_level_change(&alone, at(0), at(5), &[], &night, Habits::default()).unwrap();
        let hours = (change - at(0)).num_minutes() as f64 / 60.0;
        assert!((14.5..=15.25).contains(&hours), "{hours}");
        // At its cap, with everything else at rest, nothing is coming.
        assert_eq!(
            next_level_change(&alone, at(0), at(30), &[], &[], Habits::default()),
            None
        );
        // Nor is anything looked for in a state long settled.
        assert_eq!(
            next_level_change(&alone, at(0), at(24 * 30), &[], &[], Habits::default()),
            None
        );
    }

    mod want {
        use super::super::*;

        fn at(dims: &[(Dim, f64)]) -> State {
            let mut s = State::at_rest(0);
            for &(d, v) in dims {
                s.base.set(d, v);
            }
            s
        }
        fn foodie() -> Habits {
            Habits {
                gluttony: Some(true),
                ..Habits::default()
            }
        }

        #[test]
        fn a_meal_is_wanted_after_time_alone_or_by_a_food_habit() {
            let rest = at(&[]);
            // `social` is read from the return, not from the turn's end.
            assert!(wants(
                Want::Meal,
                &at(&[(Dim::Social, 0.66)]),
                &rest,
                Habits::default()
            ));
            assert!(!wants(
                Want::Meal,
                &at(&[(Dim::Social, 0.65)]),
                &rest,
                Habits::default()
            ));
            assert!(!wants(
                Want::Meal,
                &rest,
                &at(&[(Dim::Social, 0.9)]),
                Habits::default()
            ));
            // `indulgence` is read from the turn's end, and only with a food habit.
            let craving = at(&[(Dim::Indulgence, 0.70)]);
            assert!(wants(Want::Meal, &rest, &craving, foodie()));
            assert!(wants(
                Want::Meal,
                &rest,
                &craving,
                Habits {
                    cooking: Some(true),
                    ..Habits::default()
                }
            ));
            assert!(!wants(
                Want::Meal,
                &rest,
                &craving,
                Habits {
                    sugar: Some(true),
                    ..Habits::default()
                }
            ));
            assert!(!wants(Want::Meal, &craving, &rest, foodie()));
        }

        #[test]
        fn each_want_reads_its_own_dimension_at_high() {
            let rest = at(&[]);
            let h = Habits::default();
            assert!(wants(
                Want::FormalDinner,
                &rest,
                &at(&[(Dim::Elation, 0.66)]),
                h
            ));
            assert!(!wants(
                Want::FormalDinner,
                &rest,
                &at(&[(Dim::Elation, 0.65)]),
                h
            ));
            assert!(wants(Want::Trip, &rest, &at(&[(Dim::Outing, 0.66)]), h));
            assert!(!wants(Want::Trip, &at(&[(Dim::Outing, 0.9)]), &rest, h));
            assert!(wants(Want::Bed, &rest, &at(&[(Dim::Play, 0.66)]), h));
            assert!(wants(Want::Bed, &rest, &at(&[(Dim::Elation, 0.66)]), h));
            assert!(!wants(
                Want::Bed,
                &rest,
                &at(&[(Dim::Play, 0.65), (Dim::Elation, 0.65)]),
                h
            ));
        }

        #[test]
        fn a_negative_feeling_at_high_blocks_every_want_but_the_baths_own_rule() {
            let h = foodie();
            for neg in [Dim::Anxiety, Dim::Dejection, Dim::Irritability, Dim::Fear] {
                let upset = at(&[
                    (neg, 0.66),
                    (Dim::Elation, 0.9),
                    (Dim::Play, 0.9),
                    (Dim::Outing, 0.9),
                    (Dim::Indulgence, 0.9),
                ]);
                let lonely = at(&[(Dim::Social, 0.9)]);
                for want in [Want::Meal, Want::FormalDinner, Want::Trip, Want::Bed] {
                    assert!(
                        !wants(want, &lonely, &upset, h),
                        "{want:?} with {neg:?} high"
                    );
                }
                // At `mid` they still ask.
                let uneasy = at(&[(neg, 0.65), (Dim::Elation, 0.9)]);
                assert!(wants(Want::FormalDinner, &lonely, &uneasy, h));
            }
        }

        #[test]
        fn a_bath_is_wanted_in_good_spirits_with_nothing_weighing_on_her() {
            let rest = at(&[]);
            let h = Habits::default();
            assert!(wants(Want::Bath, &rest, &at(&[(Dim::Elation, 0.45)]), h));
            assert!(!wants(Want::Bath, &rest, &at(&[(Dim::Elation, 0.44)]), h));
            for neg in [Dim::Anxiety, Dim::Dejection, Dim::Irritability, Dim::Fear] {
                assert!(!wants(
                    Want::Bath,
                    &rest,
                    &at(&[(Dim::Elation, 0.9), (neg, 0.45)]),
                    h
                ));
                assert!(wants(
                    Want::Bath,
                    &rest,
                    &at(&[(Dim::Elation, 0.9), (neg, 0.44)]),
                    h
                ));
            }
        }
    }

    mod tables {
        use super::super::*;
        use crate::drives::Dim::*;
        use crate::events::EventKind;
        use crate::types::{GivenItem, UserAction};

        fn give(item: GivenItem) -> UserAction {
            UserAction::Give {
                item,
                name: None,
                quantity: 1,
            }
        }

        #[test]
        fn a_habit_item_eases_the_craving() {
            use GivenItem::*;
            for item in [Cigarette, Alcohol, Herb, Cuisine, Dessert, IceTreat] {
                assert_eq!(
                    give_deltas(item),
                    [(Social, 0.15), (Indulgence, -0.30), (Elation, 0.10)],
                    "{item:?}"
                );
            }
        }

        #[test]
        fn medicine_and_coffee_lower_both() {
            for item in [GivenItem::Medicine, GivenItem::Coffee] {
                assert_eq!(give_deltas(item), [(Social, -0.15), (Indulgence, -0.15)]);
            }
        }

        #[test]
        fn any_other_gift_is_care() {
            for item in [GivenItem::Food, GivenItem::MilkTea, GivenItem::Flower] {
                assert_eq!(
                    give_deltas(item),
                    [(Emotional, -0.08), (Elation, 0.12)],
                    "{item:?}"
                );
            }
        }

        #[test]
        fn what_an_accepted_action_does_on_its_turn() {
            let comfort = [(Anxiety, -0.15), (Dejection, -0.10), (Emotional, -0.15)];
            for action in [
                UserAction::Hug,
                UserAction::HugFromBehind,
                UserAction::Kiss,
                UserAction::FrenchKiss,
                UserAction::Pat,
            ] {
                assert_eq!(accepted_deltas(&action), comfort, "{action:?}");
            }
            assert_eq!(
                accepted_deltas(&give(GivenItem::Cigarette)),
                give_deltas(GivenItem::Cigarette)
            );
            // An action that starts something together is carried by its
            // event row, not by the turn; the rest move nothing.
            for action in [
                UserAction::SmokeTogether,
                UserAction::WalkTogether,
                UserAction::TreatMeal,
                UserAction::Tip { amount_usd: 5.0 },
                UserAction::Wink,
                UserAction::Tease,
            ] {
                assert!(accepted_deltas(&action).is_empty(), "{action:?}");
            }
        }

        #[test]
        fn sex_together_lifts_her_spirits_and_falling_asleep_together_does_not() {
            assert_eq!(
                event_deltas(EventKind::HavingSexTogether),
                [(Emotional, -0.15), (Anxiety, -0.10), (Elation, 0.20)]
            );
            assert_eq!(
                event_deltas(EventKind::AsleepTogether),
                [(Emotional, -0.15), (Anxiety, -0.10)]
            );
        }

        #[test]
        fn accepted_sex_without_protection_is_playful() {
            let sex = |protection| UserAction::SexTogether {
                name: None,
                active: None,
                remain_clothing: Default::default(),
                ignore_orientation: false,
                protection,
            };
            assert_eq!(accepted_deltas(&sex(false)), [(Play, 0.20)]);
            assert!(accepted_deltas(&sex(true)).is_empty());
        }

        #[test]
        fn events_move_by_kind() {
            use EventKind::*;
            let quarrel = vec![(Irritability, 0.20), (Dejection, 0.10)];
            for kind in [WantQuarrel, WantQuarrelClient, ScoldedBySuperior] {
                assert_eq!(event_deltas(kind), quarrel, "{kind:?}");
            }
            assert_eq!(
                event_deltas(GotHitByStranger),
                [(Irritability, 0.20), (Dejection, 0.10), (Fear, 0.15)]
            );
            assert_eq!(event_deltas(Irritable), [(Irritability, 0.25)]);
            for kind in [ExMessage, ExWantsBack] {
                assert_eq!(event_deltas(kind), [(Anxiety, 0.12), (Emotional, 0.15)]);
            }
            for kind in [Unwell, Sick, Hospitalized, PostSurgery] {
                assert_eq!(event_deltas(kind), [(Dejection, 0.12), (Emotional, 0.15)]);
            }
            for kind in [PeriodScare, PregnancyScare] {
                assert_eq!(event_deltas(kind), [(Fear, 0.25), (Anxiety, 0.20)]);
            }
            for kind in [GotLost, MissedRide] {
                assert_eq!(event_deltas(kind), [(Anxiety, 0.10), (Irritability, 0.10)]);
            }
            for kind in [WantToQuitJob, PonderingLife] {
                assert_eq!(event_deltas(kind), [(Dejection, 0.10)]);
            }
            assert_eq!(event_deltas(WantToGoOut), [(Outing, 0.25)]);
            assert_eq!(event_deltas(WantToGoHome), [(Outing, -0.25)]);
            for kind in [BrosGathering, SisGathering] {
                assert_eq!(event_deltas(kind), [(Social, -0.20), (Elation, 0.10)]);
            }
            assert_eq!(event_deltas(FlashOfInspiration), [(Elation, 0.20)]);
            for kind in [OnADate, TravelingTogether] {
                assert_eq!(
                    event_deltas(kind),
                    [
                        (Outing, -0.25),
                        (Social, -0.15),
                        (Emotional, -0.10),
                        (Elation, 0.20)
                    ]
                );
            }
            assert_eq!(
                event_deltas(AsleepTogether),
                [(Emotional, -0.15), (Anxiety, -0.10)]
            );
        }

        #[test]
        fn together_kinds_by_what_they_are() {
            use EventKind::*;
            // Outdoors.
            for kind in [HikingTogether, SwimmingTogether] {
                assert_eq!(
                    event_deltas(kind),
                    [(Outing, -0.25), (Social, -0.10), (Elation, 0.10)],
                    "{kind:?}"
                );
            }
            // One that stands for a give: the item's row, then the company.
            let mut smoke = give_deltas(GivenItem::Cigarette).to_vec();
            smoke.push((Social, -0.10));
            assert_eq!(event_deltas(SmokingTogether), smoke);
            let mut meal = give_deltas(GivenItem::Cuisine).to_vec();
            meal.push((Social, -0.10));
            for kind in [EatingTogether, CookingTogether, FormalDinnerTogether] {
                assert_eq!(event_deltas(kind), meal, "{kind:?}");
            }
            let mut tea = give_deltas(GivenItem::MilkTea).to_vec();
            tea.push((Social, -0.10));
            assert_eq!(event_deltas(DrinkingMilkTeaTogether), tea);
            // Any other: company.
            for kind in [
                SingingTogether,
                CustomTogether,
                UsingToiletTogether,
                BodyWashingTogether,
                HotTubTogether,
            ] {
                assert_eq!(event_deltas(kind), [(Social, -0.10)], "{kind:?}");
            }
            // A quarrel is only a story, and most kinds move nothing.
            for kind in [Reading, Busy, BusinessTrip, Period] {
                assert!(event_deltas(kind).is_empty(), "{kind:?}");
            }
        }

        #[test]
        fn bad_feelings_counts_the_high_negative_ones() {
            use Dim::*;
            let mut state = State::at_rest(0);
            assert_eq!(bad_feelings(&state), 0);
            // A need or a positive feeling is not one, however high.
            for dim in [Social, Play, Elation] {
                state.base.set(dim, 1.0);
            }
            assert_eq!(bad_feelings(&state), 0);
            for (n, dim) in [Anxiety, Dejection, Irritability, Fear]
                .into_iter()
                .enumerate()
            {
                state.base.set(dim, 0.45);
                assert_eq!(bad_feelings(&state), n, "{dim:?} at mid");
                state.base.set(dim, 0.90);
                assert_eq!(bad_feelings(&state), n + 1, "{dim:?} at high");
            }
        }

        #[test]
        fn shared_meals_are_the_shared_dishes() {
            use EventKind::*;
            for kind in [
                EatingTogether,
                FormalDinnerTogether,
                EatingHotpotTogether,
                BarbecuingTogether,
                EatingSeafoodTogether,
                CookingTogether,
            ] {
                assert!(is_shared_meal(kind), "{kind:?}");
            }
            for kind in [
                DrinkingMilkTeaTogether,
                DrinkingTogether,
                SmokingTogether,
                HavingSexTogether,
                Reading,
            ] {
                assert!(!is_shared_meal(kind), "{kind:?}");
            }
        }
    }
}
