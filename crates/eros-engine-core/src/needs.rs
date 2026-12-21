// SPDX-License-Identifier: AGPL-3.0-only
//! The persona's basic needs: rated by the PDE judge, carried forward in time
//! by the engine (spec 2026-10-13-persona-needs-design.md §3).

use serde::{Deserialize, Serialize};

use crate::drives::{Delta, Dim};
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

/// Where each need settles with time, and the hours one step takes (§3.2).
const SOCIAL_DRIFT: (NeedLevel, f64) = (NeedLevel::High, 12.0);
const EMOTIONAL_DRIFT: (NeedLevel, f64) = (NeedLevel::Mid, 12.0);
const OUTING_DRIFT: (NeedLevel, f64) = (NeedLevel::Mid, 8.0);

/// Where `indulgence` settles and how fast, by how many habits are `true`
/// (spec 2026-10-28 §2.2): the more she uses, the sooner the urge returns.
/// Three or more share the fastest pace.
fn indulgence_drift(habits: Habits) -> (NeedLevel, f64) {
    match habits.count_true() {
        0 => (NeedLevel::Mid, 8.0),
        1 => (NeedLevel::High, 12.0),
        2 => (NeedLevel::High, 8.0),
        _ => (NeedLevel::High, 4.0),
    }
}

impl NeedLevel {
    fn rank(self) -> i8 {
        match self {
            NeedLevel::Low => 0,
            NeedLevel::Mid => 1,
            NeedLevel::High => 2,
        }
    }

    fn from_rank(rank: i8) -> Self {
        match rank {
            ..=0 => NeedLevel::Low,
            1 => NeedLevel::Mid,
            _ => NeedLevel::High,
        }
    }
}

/// One level toward `rest` for every full `period` hours, stopping there.
fn drift(level: NeedLevel, (rest, period): (NeedLevel, f64), hours: f64) -> NeedLevel {
    if hours <= 0.0 {
        return level;
    }
    // `as` saturates, so a huge or NaN span cannot overflow.
    let steps = (hours / period).floor() as i8;
    let (from, to) = (level.rank(), rest.rank());
    let moved = if from < to {
        from + steps.min(to - from)
    } else {
        from - steps.min(from - to)
    };
    NeedLevel::from_rank(moved)
}

/// Levels rated `hours` ago, carried forward to now (§3.2).
pub fn carried(rated: Needs, hours: f64, habits: Habits) -> Needs {
    Needs {
        social: drift(rated.social, SOCIAL_DRIFT, hours),
        emotional: drift(rated.emotional, EMOTIONAL_DRIFT, hours),
        outing: drift(rated.outing, OUTING_DRIFT, hours),
        indulgence: drift(rated.indulgence, indulgence_drift(habits), hours),
    }
}

/// Hours after the rating at which one need, rated `hours` ago, takes its
/// next step; `None` once it is at rest.
fn next_step(level: NeedLevel, (rest, period): (NeedLevel, f64), hours: f64) -> Option<f64> {
    if drift(level, (rest, period), hours) == rest {
        return None;
    }
    let done = (hours.max(0.0) / period).floor();
    Some((done + 1.0) * period)
}

/// Hours after the rating at which levels rated `hours` ago next change under
/// `carried`, or `None` when every need is at rest.
pub fn next_change(rated: Needs, hours: f64, habits: Habits) -> Option<f64> {
    [
        next_step(rated.social, SOCIAL_DRIFT, hours),
        next_step(rated.emotional, EMOTIONAL_DRIFT, hours),
        next_step(rated.outing, OUTING_DRIFT, hours),
        next_step(rated.indulgence, indulgence_drift(habits), hours),
    ]
    .into_iter()
    .flatten()
    .min_by(f64::total_cmp)
}

/// What an accepted give of `item` does to (social, indulgence), in levels
/// (spec 2026-10-30 §2.1, 2026-11-08 §3, 2026-11-16 §4.2): tobacco, drink,
/// weed, a dish, a dessert and an ice treat loosen her up; medicine and
/// coffee do the opposite. `None` for an item that moves nothing, plain food and soup
/// included.
fn give_move(item: GivenItem) -> Option<(i8, i8)> {
    use GivenItem::*;
    Some(match item {
        Cigarette | Alcohol | Herb | Cuisine | Dessert | IceTreat => (1, 1),
        Medicine | Coffee => (-1, -1),
        _ => return None,
    })
}

/// `base` moved `by` levels, stopping at the ends; `rest` when the item does
/// not move this need at all.
fn step(base: NeedLevel, rest: NeedLevel, by: i8) -> NeedLevel {
    if by == 0 {
        rest
    } else {
        NeedLevel::from_rank(base.rank() + by)
    }
}

/// The levels to store after an accepted give of `item` (spec 2026-10-30
/// §2.2): the needs the item moves are `baseline` (the levels the judge was
/// shown) moved one level, whatever the judge rated them; the rest are
/// `judged`, else `baseline`. `None` when there is nothing to write: no
/// baseline and no rating, or an item that moves nothing and no rating.
pub fn after_give(
    baseline: Option<Needs>,
    judged: Option<Needs>,
    item: GivenItem,
) -> Option<Needs> {
    let (Some(base), Some((s, i))) = (baseline, give_move(item)) else {
        return judged;
    };
    let rest = judged.unwrap_or(base);
    Some(Needs {
        social: step(base.social, rest.social, s),
        indulgence: step(base.indulgence, rest.indulgence, i),
        ..rest
    })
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

/// What `action`, accepted, does on its own turn (§7.3): a give, a gift or a
/// comforting gesture. Nothing for an action that starts something the two
/// do together: its event row carries that ([`event_deltas`]), so it is
/// counted once.
pub fn accepted_deltas(action: &UserAction) -> &'static [Delta] {
    if action.together_kind().is_some() {
        return &[];
    }
    match action {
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
        HavingSexTogether | AsleepTogether => &[(Emotional, -0.15), (Anxiety, -0.10)],
        // A quarrel the two play out is a story, not a mood.
        QuarrelingTogether => &[],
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

    fn all(level: NeedLevel) -> Needs {
        Needs {
            social: level,
            emotional: level,
            outing: Mid,
            indulgence: Mid,
        }
    }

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
    fn no_time_or_negative_time_changes_nothing() {
        for level in [Low, Mid, High] {
            assert_eq!(carried(all(level), 0.0, Habits::default()), all(level));
            assert_eq!(carried(all(level), -5.0, Habits::default()), all(level));
        }
    }

    /// Each need: (field, start level, hours, expected level).
    #[test]
    fn each_need_drifts_toward_its_resting_level() {
        type Pick = fn(&Needs) -> NeedLevel;
        let social: Pick = |n| n.social;
        let emotional: Pick = |n| n.emotional;
        let cases: [(&str, Pick, NeedLevel, f64, NeedLevel); 6] = [
            ("social", social, Low, 11.9, Low),
            ("social", social, Low, 12.0, Mid),
            ("social", social, Low, 24.0, High),
            ("emotional", emotional, High, 11.9, High),
            ("emotional", emotional, High, 12.0, Mid),
            ("emotional", emotional, Low, 1000.0, Mid),
        ];
        for (name, pick, from, hours, want) in cases {
            assert_eq!(
                pick(&carried(all(from), hours, Habits::default())),
                want,
                "{name} {from:?} +{hours}h"
            );
        }
    }

    fn at_rest() -> Needs {
        Needs {
            social: High,
            emotional: Mid,
            outing: Mid,
            indulgence: Mid,
        }
    }

    #[test]
    fn next_change_is_none_when_every_need_is_at_rest() {
        for hours in [0.0, 5.0, 1000.0] {
            assert_eq!(
                next_change(at_rest(), hours, Habits::default()),
                None,
                "+{hours}h"
            );
        }
    }

    /// (rated, hours since the rating, expected hours of the next change).
    #[test]
    fn next_change_is_the_earliest_pending_step() {
        let social_low = Needs {
            social: Low,
            ..at_rest()
        };
        let emotional_high = Needs {
            emotional: High,
            ..at_rest()
        };
        let social_low_outing_high = Needs {
            social: Low,
            outing: High,
            ..at_rest()
        };
        let cases = [
            (social_low, 0.0, Some(12.0)),
            (social_low, -2.0, Some(12.0)),
            (social_low, 13.0, Some(24.0)),
            (social_low, 24.0, None),
            (emotional_high, 3.0, Some(12.0)),
            (emotional_high, 12.0, None),
            (social_low_outing_high, 1.0, Some(8.0)),
            (social_low_outing_high, 9.0, Some(12.0)),
            (social_low_outing_high, 13.0, Some(24.0)),
        ];
        for (rated, hours, want) in cases {
            assert_eq!(
                next_change(rated, hours, Habits::default()),
                want,
                "{rated:?} +{hours}h"
            );
        }
    }

    /// At the reported hour, `carried` returns different levels; just before
    /// it, the same ones.
    #[test]
    fn next_change_agrees_with_carried() {
        let rated = Needs {
            social: Mid,
            emotional: Low,
            outing: High,
            indulgence: Low,
        };
        let mut hours = 0.0;
        while let Some(at) = next_change(rated, hours, Habits::default()) {
            assert_eq!(
                carried(rated, at - 0.001, Habits::default()),
                carried(rated, hours, Habits::default())
            );
            assert_ne!(
                carried(rated, at, Habits::default()),
                carried(rated, hours, Habits::default())
            );
            hours = at;
        }
        assert_eq!(
            carried(rated, hours, Habits::default()),
            carried(rated, 1000.0, Habits::default())
        );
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

    fn only(outing: NeedLevel, indulgence: NeedLevel) -> Needs {
        Needs {
            outing,
            indulgence,
            ..all(Mid)
        }
    }

    #[test]
    fn outing_drifts_to_mid_every_8h() {
        for n in 0..=3 {
            for (from, hours, want) in [
                (Low, 7.9, Low),
                (Low, 8.0, Mid),
                (High, 8.0, Mid),
                (High, 1000.0, Mid),
            ] {
                assert_eq!(
                    carried(only(from, Mid), hours, habits(n)).outing,
                    want,
                    "{n} true, {from:?} +{hours}h"
                );
            }
        }
    }

    /// (habits, start level, hours, expected level).
    #[test]
    fn indulgence_drift_follows_the_habit_count() {
        let cases = [
            (Habits::default(), High, 8.0, Mid),
            (Habits::default(), Low, 1000.0, Mid),
            (habits(0), High, 8.0, Mid),
            (habits(0), Low, 1000.0, Mid),
            (habits(1), Low, 11.9, Low),
            (habits(1), Low, 12.0, Mid),
            (habits(1), Low, 24.0, High),
            (habits(2), Low, 8.0, Mid),
            (habits(2), Low, 16.0, High),
            (habits(3), Low, 4.0, Mid),
            (habits(3), Mid, 4.0, High),
            (habits(3), High, 1000.0, High),
            (habits(4), Low, 4.0, Mid),
            (habits(4), Mid, 4.0, High),
        ];
        for (h, from, hours, want) in cases {
            assert_eq!(
                carried(only(Mid, from), hours, h).indulgence,
                want,
                "{h:?} {from:?} +{hours}h"
            );
        }
    }

    #[test]
    fn next_change_follows_the_habit_count() {
        let rested = Needs {
            social: High,
            ..only(Mid, Low)
        };
        assert_eq!(next_change(rested, 0.0, habits(0)), Some(8.0));
        assert_eq!(next_change(rested, 0.0, habits(1)), Some(12.0));
        assert_eq!(next_change(rested, 5.0, habits(3)), Some(8.0));
        assert_eq!(next_change(rested, 8.0, habits(3)), None);
    }

    /// (item, expected social / indulgence after the move), the judge
    /// abstaining. A dish loosens her up like what she is hooked on (spec
    /// 2026-11-08 §3); jewelry moves nothing.
    #[test]
    fn each_item_moves_its_needs_one_level_from_the_baseline() {
        use GivenItem::*;
        let base = all(Mid);
        let cases = [
            (Cigarette, (High, High)),
            (Alcohol, (High, High)),
            (Herb, (High, High)),
            (Cuisine, (High, High)),
            (Medicine, (Low, Low)),
            (Coffee, (Low, Low)),
        ];
        for (item, (s, i)) in cases {
            let got = after_give(Some(base), None, item).unwrap();
            assert_eq!((got.social, got.indulgence), (s, i), "{item:?}");
            assert_eq!(
                (got.emotional, got.outing),
                (Mid, Mid),
                "{item:?} leaves the rest"
            );
        }
        assert_eq!(after_give(Some(base), None, Jewelry), None);
    }

    /// A vehicle or a horse is a valuable: it moves no need and no habit
    /// reads it, whatever the judge rated.
    #[test]
    fn a_vehicle_or_a_horse_moves_nothing() {
        use GivenItem::*;
        let judged = all(High);
        for item in [Car, Motorcycle, Boat, Horse] {
            assert_eq!(after_give(Some(all(Mid)), None, item), None, "{item:?}");
            assert_eq!(
                after_give(Some(all(Mid)), Some(judged), item),
                Some(judged),
                "{item:?}"
            );
            assert_eq!(after_give(None, None, item), None, "{item:?}");
            assert_eq!(habits(5).uses(item), None, "{item:?}");
        }
    }

    /// Plain food moves no need: the judge's rating passes through, and
    /// without one there is nothing to write.
    #[test]
    fn food_moves_no_need() {
        assert_eq!(after_give(Some(all(Mid)), None, GivenItem::Food), None);
        assert_eq!(
            after_give(Some(all(Mid)), Some(all(High)), GivenItem::Food),
            Some(all(High))
        );
    }

    #[test]
    fn moves_clamp_at_the_ends() {
        let floor = Needs {
            social: Low,
            indulgence: Low,
            ..all(Mid)
        };
        let got = after_give(Some(floor), None, GivenItem::Medicine).unwrap();
        assert_eq!((got.social, got.indulgence), (Low, Low));
        let ceiling = Needs {
            social: High,
            indulgence: High,
            ..all(Mid)
        };
        let got = after_give(Some(ceiling), None, GivenItem::Alcohol).unwrap();
        assert_eq!((got.social, got.indulgence), (High, High));
    }

    #[test]
    fn the_judge_is_overridden_on_moved_needs_and_kept_on_the_rest() {
        // The judge saw the drink and already raised social low → high.
        let baseline = Needs {
            social: Low,
            ..all(Mid)
        };
        let judged = Needs {
            social: High,
            emotional: Low,
            outing: High,
            indulgence: Low,
        };
        let got = after_give(Some(baseline), Some(judged), GivenItem::Alcohol).unwrap();
        assert_eq!(
            got.social, Mid,
            "baseline low +1; the judge's high would count the drink twice"
        );
        assert_eq!(got.indulgence, High, "baseline mid +1");
        assert_eq!((got.emotional, got.outing), (Low, High), "the judge's");
    }

    #[test]
    fn a_valuable_passes_the_judge_through() {
        let judged = all(High);
        assert_eq!(
            after_give(Some(all(Mid)), Some(judged), GivenItem::Watch),
            Some(judged)
        );
        assert_eq!(
            after_give(Some(all(Mid)), None, GivenItem::Watch),
            None,
            "nothing to write"
        );
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §6: an instrument and an
    /// album move no need.
    #[test]
    fn an_instrument_and_an_album_move_no_need() {
        let judged = all(High);
        for item in [
            GivenItem::Instrument,
            GivenItem::Cassette,
            GivenItem::Cd,
            GivenItem::Vinyl,
            GivenItem::Shoes,
        ] {
            assert_eq!(give_move(item), None, "{item:?}");
            assert_eq!(
                after_give(Some(all(Mid)), Some(judged), item),
                Some(judged),
                "{item:?}"
            );
            assert_eq!(after_give(Some(all(Mid)), None, item), None, "{item:?}");
        }
    }

    #[test]
    fn without_a_baseline_the_judge_is_written_unshifted_or_nothing() {
        let judged = all(High);
        assert_eq!(
            after_give(None, Some(judged), GivenItem::Alcohol),
            Some(judged)
        );
        assert_eq!(after_give(None, None, GivenItem::Alcohol), None);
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
    fn a_dessert_moves_needs_as_a_dish_does_and_a_soup_moves_none() {
        assert_eq!(
            after_give(Some(all(Mid)), None, GivenItem::Dessert),
            after_give(Some(all(Mid)), None, GivenItem::Cuisine)
        );
        assert!(after_give(Some(all(Mid)), None, GivenItem::Dessert).is_some());
        assert_eq!(after_give(Some(all(Mid)), None, GivenItem::Soup), None);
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
        assert_eq!(indulgence_drift(h), (High, 4.0));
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

    #[test]
    fn five_habits_drift_at_the_fastest_pace() {
        assert_eq!(habits(5).count_true(), 5);
        assert_eq!(indulgence_drift(habits(5)), indulgence_drift(habits(3)));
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
        for base in [all(Low), all(Mid), all(High)] {
            assert_eq!(
                after_give(Some(base), None, GivenItem::IceTreat),
                after_give(Some(base), None, GivenItem::Dessert)
            );
        }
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
        assert_eq!(indulgence_drift(h), (High, 8.0));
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
        // It moves her needs as a soft drink does: not at all.
        for base in [all(Low), all(Mid), all(High)] {
            assert_eq!(after_give(Some(base), None, GivenItem::MilkTea), None);
            assert_eq!(
                after_give(Some(base), None, GivenItem::MilkTea),
                after_give(Some(base), None, GivenItem::SoftDrink)
            );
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
            for kind in [HavingSexTogether, AsleepTogether] {
                assert_eq!(event_deltas(kind), [(Emotional, -0.15), (Anxiety, -0.10)]);
            }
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
            for kind in [SingingTogether, CustomTogether, UsingToiletTogether] {
                assert_eq!(event_deltas(kind), [(Social, -0.10)], "{kind:?}");
            }
            // A quarrel is only a story, and most kinds move nothing.
            for kind in [QuarrelingTogether, Reading, Busy, BusinessTrip, Period] {
                assert!(event_deltas(kind).is_empty(), "{kind:?}");
            }
        }
    }
}
