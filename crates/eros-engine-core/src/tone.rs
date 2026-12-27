// SPDX-License-Identifier: AGPL-3.0-only
//! The tone of a chat turn, drawn by the engine and never by the judge
//! (spec 2026-11-12-chat-tone-emotional-design.md §3; the `focused` tone is
//! spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-design.md §5;
//! the `erotic` tone is spec 2026-11-27-erotic-tone-design.md; the `mean` and
//! `drowsy` tones are spec
//! 2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-design.md §6–§8).

use crate::events::{ActionGroup, Employment, EventKind};
use crate::needs::{Levels, NeedLevel};

/// How a turn's reply is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// The considered reply: history, profile, memories and the affinity
    /// conclusions are all in front of the model.
    #[default]
    Default,
    /// The least-hint reply: persona, the user's line and little else.
    Emotional,
    /// The reply of someone at work: the default request and system prompt
    /// keep the history, the memories and the relationship, drop `[feelings]`
    /// and `[emotional_context]`, hold `[reply_length]` at the lowest tier
    /// and put one work line in `[this_turn]` (spec §5.4).
    Focused,
    /// The alluring version of `Emotional`: its template, plus the
    /// `[relationship]` block and one line set by the chemistry tier (spec
    /// 2026-11-27-erotic-tone-design.md §7).
    Erotic,
    /// The reply of someone in a cold war: `Focused`'s prompt, with one line
    /// set by the bond tier in place of the work line.
    Mean,
    /// The reply of someone who just woke beside the user: `Erotic`'s prompt,
    /// with one line set by the chemistry tier in place of the erotic one.
    Drowsy,
}

impl Tone {
    /// The value stored as an assistant row's `metadata.tone`.
    pub fn as_str(self) -> &'static str {
        match self {
            Tone::Default => "default",
            Tone::Emotional => "emotional",
            Tone::Focused => "focused",
            Tone::Erotic => "erotic",
            Tone::Mean => "mean",
            Tone::Drowsy => "drowsy",
        }
    }

    /// The tone named `name`, as [`Tone::as_str`] writes it.
    pub fn from_name(name: &str) -> Option<Tone> {
        match name {
            "default" => Some(Tone::Default),
            "emotional" => Some(Tone::Emotional),
            "focused" => Some(Tone::Focused),
            "erotic" => Some(Tone::Erotic),
            "mean" => Some(Tone::Mean),
            "drowsy" => Some(Tone::Drowsy),
            _ => None,
        }
    }

    /// Whether the message is built on the `emotional` template: whatever
    /// holds for an `emotional` message holds for it (spec
    /// 2026-11-27-erotic-tone-design.md §7.3).
    pub fn on_emotional_template(self) -> bool {
        matches!(self, Tone::Emotional | Tone::Erotic | Tone::Drowsy)
    }

    /// Whether the message is built as a `focused` one is: the default prompt
    /// with one line alone in `[this_turn]`, and whatever holds for a
    /// `focused` message holds for it.
    pub fn on_focused_template(self) -> bool {
        matches!(self, Tone::Focused | Tone::Mean)
    }
}

/// A persona whose `moody` key is `true` draws `emotional` this many times
/// as often; `false`, this many times less.
const MOODY_FACTOR: f64 = 3.0;
/// Applied once when she is craving, wants to be cared about, or is anxious,
/// low or afraid, whichever of them holds.
const NEEDS_FACTOR: f64 = 3.0;
/// Applied when the pair is romantically compatible.
const COMPATIBLE_FACTOR: f64 = 2.0;

/// The persona's side of the `emotional` chance, read as
/// [`emotional_probability`]'s `moody` is: `sentimental` pulls the way
/// `moody: true` does, both together no further than either, and it cancels a
/// `moody: false` (spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-
/// focus-design.md §3).
pub fn temperament(moody: Option<bool>, sentimental: bool) -> Option<bool> {
    match (moody, sentimental) {
        (Some(false), true) => None,
        (_, true) => Some(true),
        (moody, false) => moody,
    }
}

/// The chance that a turn is `emotional`: `base` times the three factors,
/// capped at 1. `moody` is the persona's [`temperament`]. The needs factor holds on a need at `high` (`emotional`,
/// `indulgence`) and on a heavy feeling at `high` (`anxiety`, `dejection`,
/// `fear`; spec 2026-12-20-need-system-2-0-design.md §9.5). No state yet
/// counts as none of them holding.
pub fn emotional_probability(
    base: f64,
    moody: Option<bool>,
    needs: Option<&Levels>,
    compatible: bool,
) -> f64 {
    let moody = match moody {
        Some(true) => MOODY_FACTOR,
        Some(false) => 1.0 / MOODY_FACTOR,
        None => 1.0,
    };
    let in_need = needs.is_some_and(|l| {
        [
            l.needs.emotional,
            l.needs.indulgence,
            l.feelings.anxiety,
            l.feelings.dejection,
            l.feelings.fear,
        ]
        .contains(&NeedLevel::High)
    });
    let needs = if in_need { NEEDS_FACTOR } else { 1.0 };
    let compatible = if compatible { COMPATIBLE_FACTOR } else { 1.0 };
    (base * moody * needs * compatible).min(1.0)
}

/// The tone for a probability `p` and a `roll` in `[0, 1)`.
pub fn draw(p: f64, roll: f64) -> Tone {
    if roll < p {
        Tone::Emotional
    } else {
        Tone::Default
    }
}

/// The chance of a `focused` turn for a full-time persona who is off work with
/// no incident under way (spec §5.2, §5.3). The `tones.focused` key switches it
/// on and does not scale it.
pub const CAREER_MINDED_P: f64 = 0.125;
/// What an avoidant persona adds to that chance, whatever her `employed`: a
/// full-time one is at 1/4, any other at 1/8 (spec 2026-12-27-internet-cafe-
/// weak-health-two-keys-avoidant-focus-design.md §4).
pub const AVOIDANT_FOCUS_P: f64 = 0.125;

/// Whether she is at work (spec §5.1): a `temp_work` incident is under way, or
/// the background is a `business_trip` and no incident is.
pub fn at_work(background: Option<EventKind>, foreground: Option<EventKind>) -> bool {
    foreground == Some(EventKind::TempWork)
        || (background == Some(EventKind::BusinessTrip) && foreground.is_none())
}

/// The chance that a turn is `focused` (spec §5.3), or `None` when no roll is
/// made. `key` is `tones.focused`; at `0` or below the tone is off. At work the
/// chance is `key`; off work with no incident under way it is
/// `CAREER_MINDED_P` for a `full_time` persona plus `AVOIDANT_FOCUS_P` for an
/// avoidant one; any other turn makes no roll.
pub fn focused_probability(
    key: f64,
    background: Option<EventKind>,
    foreground: Option<EventKind>,
    employed: Employment,
    avoidant: bool,
) -> Option<f64> {
    if key <= 0.0 {
        return None;
    }
    if at_work(background, foreground) {
        return Some(key);
    }
    let career = if employed == Employment::FullTime {
        CAREER_MINDED_P
    } else {
        0.0
    };
    let distance = if avoidant { AVOIDANT_FOCUS_P } else { 0.0 };
    let p = career + distance;
    (foreground.is_none() && p > 0.0).then_some(p)
}

/// The tone for a `focused` probability `p` and a `roll` in `[0, 1)`.
pub fn draw_focused(p: f64, roll: f64) -> Tone {
    if roll < p {
        Tone::Focused
    } else {
        Tone::Default
    }
}

/// The chance of an `erotic` turn in everyday chat for a persona whose card
/// says `sex_addict = true` (spec 2026-11-27-erotic-tone-design.md §5). The
/// `tones.erotic` key switches it on and does not scale it.
pub const STRONG_DESIRE_P: f64 = 0.125;

/// The lowest chemistry tier at which the everyday draw is made.
const EVERYDAY_MIN_CHEM_TIER: u8 = 3;
/// The lowest chemistry tier at which a persona whose card says
/// `is_virgin = true` is `erotic` at all, at a fixed moment or in everyday
/// chat. The card's key alone decides: having had sex since does not lift it
/// (the tone reads the key as character, the event draw as a fact).
const VIRGIN_MIN_CHEM_TIER: u8 = 4;

/// What every `erotic` message is gated on (spec
/// 2026-11-27-erotic-tone-design.md §4.1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EroticGate {
    /// `tones.erotic`; at `0` or below the tone is off.
    pub key: f64,
    /// `scope::romance_compatible` for the message's affinity scope.
    pub compatible: bool,
    pub cold_war: bool,
    /// The card's `is_virgin`.
    pub is_virgin: bool,
    /// The pair's chemistry tier as the message's prompt reads it.
    pub chem_tier: u8,
}

impl EroticGate {
    /// The common conditions: the key above 0, a romantically compatible
    /// pair, no cold war, and a virgin persona at her floor or above.
    pub fn open(&self) -> bool {
        self.key > 0.0
            && self.compatible
            && !self.cold_war
            && (!self.is_virgin || self.chem_tier >= VIRGIN_MIN_CHEM_TIER)
    }
}

/// The chance that a fixed moment is `erotic` (spec §4): `tones.erotic` when
/// the gate is open, `None` (no roll) otherwise.
pub fn fixed_erotic_probability(gate: &EroticGate) -> Option<f64> {
    gate.open().then_some(gate.key)
}

/// Whether the incident under way lets the everyday draw roll (spec §5): none,
/// or one of the desire kinds, or a naturism- or passion-group kind.
fn everyday_foreground_allows(foreground: Option<EventKind>) -> bool {
    match foreground {
        None => true,
        Some(
            EventKind::SuddenDesire
            | EventKind::Strip
            | EventKind::Streaking
            | EventKind::JustHaveSex
            | EventKind::Masturbating,
        ) => true,
        Some(k) => matches!(
            k.together_group(),
            Some(ActionGroup::Nude | ActionGroup::Sex)
        ),
    }
}

/// The chance that an everyday turn is `erotic` (spec §5), or `None` when no
/// roll is made: `STRONG_DESIRE_P` for a `sex_addict = true` persona behind an
/// open gate, at chemistry tier 3 or above, with no incident under way or one
/// that allows it.
pub fn everyday_erotic_probability(
    gate: &EroticGate,
    sex_addict: Option<bool>,
    foreground: Option<EventKind>,
) -> Option<f64> {
    (gate.open()
        && sex_addict == Some(true)
        && gate.chem_tier >= EVERYDAY_MIN_CHEM_TIER
        && everyday_foreground_allows(foreground))
    .then_some(STRONG_DESIRE_P)
}

/// Why a turn may be `mean` (spec 2026-12-20-need-system-2-0-design.md
/// §9.5). `mean` is aimed at the user, so being on edge alone does not draw
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeanCause {
    /// The session's cold war is on.
    ColdWar,
    /// She is on edge and her patience with him is already low.
    Impatient,
    /// She is on edge and a moody persona: she takes it out on him.
    Moody,
}

/// The reason this turn may be `mean`, the first that holds; `None` when
/// none does. `irritable`: her `irritability` is `high`. `impatient`: her
/// patience with him reads low, as the `[mood]` directive reads it. `moody`:
/// the card's key.
pub fn mean_cause(
    cold_war: bool,
    irritable: bool,
    impatient: bool,
    moody: Option<bool>,
) -> Option<MeanCause> {
    if cold_war {
        Some(MeanCause::ColdWar)
    } else if irritable && impatient {
        Some(MeanCause::Impatient)
    } else if irritable && moody == Some(true) {
        Some(MeanCause::Moody)
    } else {
        None
    }
}

/// The chance that a turn is `mean`, or `None` when no roll is made: `key`
/// (`tones.mean`) when there is a cause. At `0` or below the tone is off.
pub fn mean_probability(key: f64, cause: Option<MeanCause>) -> Option<f64> {
    (key > 0.0 && cause.is_some()).then_some(key)
}

/// How long after an `EventKind::WAKES_FROM` event ended she still counts as
/// just awake.
pub const WOKE_WITHIN_HOURS: i64 = 12;

/// The chance that a turn is `drowsy`, or `None` when no roll is made: `key`
/// (`tones.drowsy`) when she just woke beside the user and no incident is
/// under way. At `0` or below the tone is off.
pub fn drowsy_probability(key: f64, just_woke: bool, foreground: Option<EventKind>) -> Option<f64> {
    (key > 0.0 && just_woke && foreground.is_none()).then_some(key)
}

/// Whether a `roll` in `[0, 1)` wins against the probability `p`.
pub fn won(p: f64, roll: f64) -> bool {
    roll < p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventKind::{
        BusinessTrip, Busy, Drinking, JoggingTogether, OnADate, Reading, ScoldedByClient,
        ScoldedBySuperior, ShortTrip, TempWork, WantToQuitJob,
    };
    use crate::needs::{Feelings, Needs};
    use NeedLevel::{High, Low, Mid};

    fn needs(emotional: NeedLevel, indulgence: NeedLevel) -> Levels {
        Levels {
            needs: Needs {
                social: Mid,
                emotional,
                outing: Mid,
                indulgence,
            },
            feelings: Feelings::default(),
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    #[test]
    fn the_spec_table_at_base_005() {
        let calm = needs(Mid, Mid);
        let craving = needs(Mid, High);
        assert!(close(
            emotional_probability(0.05, None, Some(&calm), false),
            0.05
        ));
        assert!(close(
            emotional_probability(0.05, None, Some(&calm), true),
            0.10
        ));
        assert!(close(
            emotional_probability(0.05, None, Some(&craving), true),
            0.30
        ));
        assert!(close(
            emotional_probability(0.05, Some(true), Some(&craving), true),
            0.90
        ));
        assert!(close(
            emotional_probability(0.05, Some(false), Some(&craving), true),
            0.10
        ));
    }

    #[test]
    fn each_of_the_two_needs_counts_and_they_do_not_stack() {
        for n in [needs(High, Mid), needs(Mid, High), needs(High, High)] {
            assert!(
                close(emotional_probability(0.1, None, Some(&n), false), 0.3),
                "{n:?}"
            );
        }
    }

    #[test]
    fn the_other_levels_and_needs_do_not_count() {
        let mut n = needs(Low, Low);
        n.needs.social = High;
        n.needs.outing = Low;
        assert!(close(
            emotional_probability(0.1, None, Some(&n), false),
            0.1
        ));
        assert!(
            close(emotional_probability(0.1, None, None, false), 0.1),
            "no rating is ×1"
        );
    }

    /// Spec 2026-12-20-need-system-2-0-design.md §9.5: three of the negative
    /// feelings count as a need does; irritability has its own tone, and a
    /// good mood is no reason to be raw.
    #[test]
    fn a_heavy_feeling_counts_like_a_need_and_does_not_stack() {
        let with = |set: fn(&mut Feelings)| {
            let mut l = needs(Mid, Mid);
            set(&mut l.feelings);
            emotional_probability(0.1, None, Some(&l), false)
        };
        assert!(close(with(|f| f.anxiety = High), 0.3));
        assert!(close(with(|f| f.dejection = High), 0.3));
        assert!(close(with(|f| f.fear = High), 0.3));
        assert!(close(
            with(|f| {
                f.anxiety = High;
                f.fear = High;
            }),
            0.3
        ));
        let mut craving_and_afraid = needs(Mid, High);
        craving_and_afraid.feelings.fear = High;
        assert!(close(
            emotional_probability(0.1, None, Some(&craving_and_afraid), false),
            0.3
        ));
        for other in [
            (|f: &mut Feelings| f.anxiety = Mid) as fn(&mut Feelings),
            |f| f.irritability = High,
            |f| f.elation = High,
            |f| f.play = High,
        ] {
            assert!(close(with(other), 0.1));
        }
    }

    #[test]
    fn what_draws_the_mean_tone() {
        use MeanCause::{ColdWar, Impatient, Moody};
        // A cold war draws it whatever else holds.
        assert_eq!(mean_cause(true, false, false, None), Some(ColdWar));
        assert_eq!(mean_cause(true, true, true, Some(true)), Some(ColdWar));
        // On edge and already short with him.
        assert_eq!(mean_cause(false, true, true, None), Some(Impatient));
        assert_eq!(mean_cause(false, true, true, Some(true)), Some(Impatient));
        // On edge, and a moody persona.
        assert_eq!(mean_cause(false, true, false, Some(true)), Some(Moody));
        // On edge alone is her own business.
        assert_eq!(mean_cause(false, true, false, None), None);
        assert_eq!(mean_cause(false, true, false, Some(false)), None);
        // Impatient or moody without being on edge draws nothing.
        assert_eq!(mean_cause(false, false, true, Some(true)), None);
    }

    #[test]
    fn capped_at_one_and_zero_stays_zero() {
        let craving = needs(Mid, High);
        assert_eq!(
            emotional_probability(1.0, Some(true), Some(&craving), true),
            1.0
        );
        assert_eq!(
            emotional_probability(0.0, Some(true), Some(&craving), true),
            0.0
        );
    }

    #[test]
    fn draw_is_emotional_below_p() {
        assert_eq!(draw(0.3, 0.29), Tone::Emotional);
        assert_eq!(draw(0.3, 0.3), Tone::Default);
        assert_eq!(draw(1.0, 0.999_999), Tone::Emotional);
        assert_eq!(draw(0.0, 0.0), Tone::Default);
        assert_eq!(Tone::Emotional.as_str(), "emotional");
        assert_eq!(Tone::Default.as_str(), "default");
    }

    #[test]
    fn she_is_at_work_on_a_temp_job_or_an_idle_business_trip() {
        assert!(at_work(None, Some(TempWork)));
        assert!(at_work(Some(ShortTrip), Some(TempWork)));
        assert!(at_work(Some(BusinessTrip), None));
        assert!(!at_work(Some(BusinessTrip), Some(Drinking)));
        assert!(!at_work(None, None));
        for k in [ScoldedBySuperior, ScoldedByClient, WantToQuitJob, Busy] {
            assert!(!at_work(None, Some(k)), "{k:?}");
        }
        assert!(!at_work(Some(ShortTrip), None));
    }

    #[test]
    fn the_focused_probability_table() {
        use Employment::{Free, FullTime, PartTime};
        // at work: the key, for any employment
        for e in [Free, PartTime, FullTime] {
            assert_eq!(
                focused_probability(1.0, None, Some(TempWork), e, false),
                Some(1.0)
            );
            assert_eq!(
                focused_probability(0.4, Some(BusinessTrip), None, e, false),
                Some(0.4)
            );
        }
        // off work: 1/8 for full_time with no incident, any background, any key above 0
        for key in [1e-12, 0.4, 1.0] {
            assert_eq!(
                focused_probability(key, None, None, FullTime, false),
                Some(0.125)
            );
            assert_eq!(
                focused_probability(key, Some(ShortTrip), None, FullTime, false),
                Some(0.125)
            );
        }
        // off work, an incident under way: no roll, a date and a together kind included
        for fg in [OnADate, Drinking, JoggingTogether, Reading] {
            assert_eq!(
                focused_probability(1.0, None, Some(fg), FullTime, false),
                None,
                "{fg:?}"
            );
        }
        for e in [Free, PartTime] {
            assert_eq!(focused_probability(1.0, None, None, e, false), None);
        }
        // the key is the switch
        for key in [0.0, -0.1] {
            assert_eq!(
                focused_probability(key, None, Some(TempWork), FullTime, false),
                None
            );
            assert_eq!(focused_probability(key, None, None, FullTime, false), None);
        }
    }

    /// Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §4.
    #[test]
    fn an_avoidant_persona_is_focused_more_often_off_work() {
        use Employment::{Free, FullTime, PartTime};
        for (e, p) in [(Free, 0.125), (PartTime, 0.125), (FullTime, 0.25)] {
            assert_eq!(focused_probability(0.4, None, None, e, true), Some(p));
            assert_eq!(
                focused_probability(0.4, None, Some(TempWork), e, true),
                Some(0.4),
                "at work the key alone counts"
            );
            assert_eq!(focused_probability(0.4, None, Some(Reading), e, true), None);
            assert_eq!(focused_probability(0.0, None, None, e, true), None);
        }
    }

    /// Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §3: both
    /// keys together go no further than one, and they cancel when they differ.
    #[test]
    fn sentimental_reads_as_moody_does_and_counts_once() {
        for (moody, sentimental, read) in [
            (None, false, None),
            (Some(true), false, Some(true)),
            (Some(false), false, Some(false)),
            (None, true, Some(true)),
            (Some(true), true, Some(true)),
            (Some(false), true, None),
        ] {
            assert_eq!(
                temperament(moody, sentimental),
                read,
                "{moody:?} {sentimental}"
            );
        }
        let p = emotional_probability(0.1, temperament(Some(true), true), None, false);
        assert!((p - 0.3).abs() < 1e-9);
    }

    #[test]
    fn a_focused_draw_and_its_stored_name() {
        assert_eq!(draw_focused(0.125, 0.1249), Tone::Focused);
        assert_eq!(draw_focused(0.125, 0.125), Tone::Default);
        assert_eq!(draw_focused(1.0, 0.999_999), Tone::Focused);
        assert_eq!(Tone::Focused.as_str(), "focused");
    }

    fn gate(chem_tier: u8) -> EroticGate {
        EroticGate {
            key: 1.0,
            compatible: true,
            cold_war: false,
            is_virgin: false,
            chem_tier,
        }
    }

    #[test]
    fn the_common_conditions() {
        assert!(gate(1).open(), "no floor for a persona who is not a virgin");
        assert!(!EroticGate {
            key: 0.0,
            ..gate(5)
        }
        .open());
        assert!(!EroticGate {
            compatible: false,
            ..gate(5)
        }
        .open());
        assert!(!EroticGate {
            cold_war: true,
            ..gate(5)
        }
        .open());
        assert!(!EroticGate {
            is_virgin: true,
            ..gate(3)
        }
        .open());
        assert!(EroticGate {
            is_virgin: true,
            ..gate(4)
        }
        .open());
    }

    #[test]
    fn a_fixed_moment_rolls_against_the_key() {
        assert_eq!(
            fixed_erotic_probability(&EroticGate {
                key: 0.4,
                ..gate(2)
            }),
            Some(0.4)
        );
        assert_eq!(
            fixed_erotic_probability(&EroticGate {
                cold_war: true,
                ..gate(5)
            }),
            None
        );
        assert_eq!(
            fixed_erotic_probability(&EroticGate {
                is_virgin: true,
                ..gate(3)
            }),
            None
        );
    }

    #[test]
    fn the_everyday_probability_table() {
        use crate::events::EventKind::{
            Bathing, HavingSexTogether, JustHaveSex, Masturbating, NakedYogaTogether, Showering,
            ShoweringTogether, Sick, Streaking, Strip, SuddenDesire, WantQuarrel,
        };
        let p = |g: &EroticGate, addict, fg| everyday_erotic_probability(g, addict, fg);
        for key in [1e-12, 0.4, 1.0] {
            assert_eq!(
                p(&EroticGate { key, ..gate(3) }, Some(true), None),
                Some(0.125)
            );
        }
        assert_eq!(p(&gate(2), Some(true), None), None, "below tier 3");
        assert_eq!(p(&gate(5), Some(false), None), None);
        assert_eq!(p(&gate(5), None, None), None);
        let virgin = |chem_tier| EroticGate {
            is_virgin: true,
            ..gate(chem_tier)
        };
        assert_eq!(p(&virgin(3), Some(true), None), None);
        assert_eq!(p(&virgin(4), Some(true), None), Some(0.125));
        for g in [
            EroticGate {
                key: 0.0,
                ..gate(5)
            },
            EroticGate {
                compatible: false,
                ..gate(5)
            },
            EroticGate {
                cold_war: true,
                ..gate(5)
            },
        ] {
            assert_eq!(p(&g, Some(true), None), None, "{g:?}");
        }
        for fg in [
            SuddenDesire,
            Strip,
            Streaking,
            JustHaveSex,
            Masturbating,
            HavingSexTogether,
            ShoweringTogether,
            NakedYogaTogether,
        ] {
            assert_eq!(p(&gate(3), Some(true), Some(fg)), Some(0.125), "{fg:?}");
        }
        for fg in [
            WantQuarrel,
            Sick,
            Showering,
            Bathing,
            TempWork,
            JoggingTogether,
            OnADate,
        ] {
            assert_eq!(p(&gate(5), Some(true), Some(fg)), None, "{fg:?}");
        }
    }

    #[test]
    fn mean_rolls_only_with_a_cause() {
        assert_eq!(mean_probability(0.4, Some(MeanCause::ColdWar)), Some(0.4));
        assert_eq!(mean_probability(1.0, Some(MeanCause::Moody)), Some(1.0));
        assert_eq!(mean_probability(1.0, None), None);
        for key in [0.0, -0.1] {
            assert_eq!(mean_probability(key, Some(MeanCause::ColdWar)), None);
        }
    }

    #[test]
    fn drowsy_rolls_when_she_just_woke_with_nothing_under_way() {
        assert_eq!(drowsy_probability(0.4, true, None), Some(0.4));
        assert_eq!(drowsy_probability(1.0, false, None), None);
        for fg in [Reading, TempWork, OnADate] {
            assert_eq!(drowsy_probability(1.0, true, Some(fg)), None, "{fg:?}");
        }
        for key in [0.0, -0.1] {
            assert_eq!(drowsy_probability(key, true, None), None);
        }
        assert_eq!(WOKE_WITHIN_HOURS, 12);
        assert_eq!(
            EventKind::WAKES_FROM,
            [EventKind::AsleepTogether, EventKind::HavingSexTogether]
        );
    }

    #[test]
    fn from_name_inverts_as_str() {
        for t in [
            Tone::Default,
            Tone::Emotional,
            Tone::Focused,
            Tone::Erotic,
            Tone::Mean,
            Tone::Drowsy,
        ] {
            assert_eq!(Tone::from_name(t.as_str()), Some(t));
        }
        assert_eq!(Tone::from_name("calm"), None);
    }

    #[test]
    fn the_templates_and_names_of_the_two_tones() {
        assert!(Tone::Drowsy.on_emotional_template() && !Tone::Mean.on_emotional_template());
        assert!(Tone::Mean.on_focused_template() && Tone::Focused.on_focused_template());
        for t in [Tone::Default, Tone::Emotional, Tone::Erotic, Tone::Drowsy] {
            assert!(!t.on_focused_template(), "{t:?}");
        }
        assert_eq!(
            (Tone::Mean.as_str(), Tone::Drowsy.as_str()),
            ("mean", "drowsy")
        );
    }

    #[test]
    fn erotic_is_built_on_the_emotional_template() {
        assert!(Tone::Erotic.on_emotional_template());
        assert!(Tone::Emotional.on_emotional_template());
        assert!(!Tone::Focused.on_emotional_template());
        assert!(!Tone::Default.on_emotional_template());
        assert_eq!(Tone::Erotic.as_str(), "erotic");
        assert!(won(0.125, 0.1249) && !won(0.125, 0.125) && !won(0.0, 0.0));
    }
}
