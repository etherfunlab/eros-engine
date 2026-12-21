// SPDX-License-Identifier: AGPL-3.0-only AND MIT
//
// The dynamics in this file are ported from Drivesoid v2.0.0
// (https://github.com/A1batr055/Drivesoid, `src/worker.js`), which is under
// the MIT License:
//
// Copyright (c) 2026 A1batr055
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! The persona's own state as eight continuous values, and how they move
//! (spec 2026-12-20-need-system-2-0-design.md §5–§7): the four needs and four
//! feelings, under the dynamics of Drivesoid v2.0.0. Pure: a state and its
//! inputs go in, a state comes out; no clock and no randomness.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::needs::NeedLevel;

/// One dimension of her state. The first four are needs: they rest in the
/// middle and mean something at both ends. The last four are feelings: they
/// rest low and mean something only as they rise (spec §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dim {
    Social,
    Emotional,
    Outing,
    Indulgence,
    Anxiety,
    Dejection,
    Irritability,
    Fear,
}

impl Dim {
    pub const ALL: [Dim; 8] = [
        Dim::Social,
        Dim::Emotional,
        Dim::Outing,
        Dim::Indulgence,
        Dim::Anxiety,
        Dim::Dejection,
        Dim::Irritability,
        Dim::Fear,
    ];

    /// Drivesoid's `NEG_DIMS`: relief on these stops at the mood.
    pub fn is_feeling(self) -> bool {
        matches!(
            self,
            Dim::Anxiety | Dim::Dejection | Dim::Irritability | Dim::Fear
        )
    }

    /// Whether the dimension has a slow `mood` under its `base` (spec §5.2).
    /// The two appetites do not: their mood is their temperament.
    pub fn has_mood_layer(self) -> bool {
        !matches!(self, Dim::Outing | Dim::Indulgence)
    }
}

/// One value in `0..=1` per dimension.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Values {
    pub social: f64,
    pub emotional: f64,
    pub outing: f64,
    pub indulgence: f64,
    pub anxiety: f64,
    pub dejection: f64,
    pub irritability: f64,
    pub fear: f64,
}

impl Values {
    pub fn get(&self, dim: Dim) -> f64 {
        match dim {
            Dim::Social => self.social,
            Dim::Emotional => self.emotional,
            Dim::Outing => self.outing,
            Dim::Indulgence => self.indulgence,
            Dim::Anxiety => self.anxiety,
            Dim::Dejection => self.dejection,
            Dim::Irritability => self.irritability,
            Dim::Fear => self.fear,
        }
    }

    pub fn set(&mut self, dim: Dim, value: f64) {
        *match dim {
            Dim::Social => &mut self.social,
            Dim::Emotional => &mut self.emotional,
            Dim::Outing => &mut self.outing,
            Dim::Indulgence => &mut self.indulgence,
            Dim::Anxiety => &mut self.anxiety,
            Dim::Dejection => &mut self.dejection,
            Dim::Irritability => &mut self.irritability,
            Dim::Fear => &mut self.fear,
        } = value;
    }
}

/// Where a dimension rests, how fast its `base` returns, and the lowest it
/// goes (spec §5.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub temperament: f64,
    pub tau_hours: f64,
    pub floor: f64,
}

/// The parameters of `dim` for a persona with `habits` habit keys set to
/// `true`. The feelings' rows are Drivesoid's `DIMS` and `DIM_FLOOR`; only
/// `indulgence` reads `habits`: with one or more it rests high, and the more
/// there are the sooner it returns.
pub fn params(dim: Dim, habits: usize) -> Params {
    let (temperament, tau_hours, floor) = match dim {
        Dim::Social => (0.50, 6.0, 0.10),
        Dim::Emotional | Dim::Outing => (0.50, 8.0, 0.10),
        Dim::Indulgence => match habits {
            0 => (0.50, 8.0, 0.10),
            1 => (0.70, 12.0, 0.10),
            2 => (0.70, 8.0, 0.10),
            _ => (0.70, 4.0, 0.10),
        },
        Dim::Anxiety => (0.20, 5.0, 0.02),
        Dim::Dejection => (0.15, 8.0, 0.0),
        Dim::Irritability => (0.15, 3.0, 0.0),
        Dim::Fear => (0.0, 7.0, 0.0),
    };
    Params {
        temperament,
        tau_hours,
        floor,
    }
}

/// The level `value` reads as (spec §5.3). A need is `mid` from 0.35 to
/// 0.65, a feeling from 0.45 to 0.65.
pub fn level(dim: Dim, value: f64) -> NeedLevel {
    let low_under = if dim.is_feeling() { 0.45 } else { 0.35 };
    if value < low_under {
        NeedLevel::Low
    } else if value > 0.65 {
        NeedLevel::High
    } else {
        NeedLevel::Mid
    }
}

/// A nominal change to one dimension; see [`apply_deltas`].
pub type Delta = (Dim, f64);

/// What the judge reads the user's message as (spec §7.1): Drivesoid's
/// classifier labels, without the two that move only dimensions left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Label {
    Affectionate,
    Playful,
    Vulnerable,
    Reassuring,
    Cold,
    Conflict,
    Distant,
    Struggling,
    Hostile,
    FearSeparation,
    FearDeath,
    FearConcern,
    FearGeneral,
    Neutral,
}

/// A label and the time of the message it was given to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Labelled {
    pub label: Label,
    pub at: DateTime<Utc>,
}

/// How many recent labels are kept (Drivesoid's `RECENT_LABEL_KEEP`).
const LABELS_KEPT: usize = 8;

/// Her state at the moment of one user message. The time itself is the
/// message row's, not stored here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// The fast value of each dimension: what she feels now.
    pub base: Values,
    /// The slow value under it, which `base` returns to.
    pub mood: Values,
    /// The most recent labels, newest first.
    #[serde(default)]
    pub labels: Vec<Labelled>,
    /// What `fear_*` labels have added to `fear` in the current run of
    /// messages.
    #[serde(default)]
    pub fear_run: f64,
    /// Whether the turn ended with her speaking, so that she is now waiting
    /// on an answer (spec §7.5).
    #[serde(default = "yes")]
    pub replied: bool,
}

fn yes() -> bool {
    true
}

impl State {
    /// The state of a persona nothing has happened to: every dimension at
    /// its temperament.
    pub fn at_rest(habits: usize) -> State {
        let mut base = Values {
            social: 0.0,
            emotional: 0.0,
            outing: 0.0,
            indulgence: 0.0,
            anxiety: 0.0,
            dejection: 0.0,
            irritability: 0.0,
            fear: 0.0,
        };
        for dim in Dim::ALL {
            base.set(dim, params(dim, habits).temperament);
        }
        State {
            base,
            mood: base,
            labels: Vec::new(),
            fear_run: 0.0,
            replied: true,
        }
    }
}

/// `value` in `0..=1`; one that is not a number reads as `fallback`.
fn in_range(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

/// `state` as the functions here read it: every value in range, a value
/// that is not a number at the dimension's temperament (with no habits),
/// and no more labels than are kept.
fn sanitized(state: &State) -> State {
    let mut s = state.clone();
    for dim in Dim::ALL {
        let rest = params(dim, 0).temperament;
        s.base.set(dim, in_range(s.base.get(dim), rest));
        s.mood.set(dim, in_range(s.mood.get(dim), rest));
    }
    s.labels.truncate(LABELS_KEPT);
    s.fear_run = in_range(s.fear_run, 0.0);
    s
}

/// Apply nominal `deltas` to `state.base` (Drivesoid's `applyDeltas`). The
/// effect depends on where the value is: a rise scales with the headroom
/// left, a fall with the level, and at 0.5 either equals the nominal delta.
/// A fall on a feeling stops at its mood: soothing calms the moment, not
/// what lies under it. Nothing goes under its floor.
pub fn apply_deltas(state: &mut State, deltas: &[Delta]) {
    for &(dim, d) in deltas {
        let x = state.base.get(dim);
        let eff = if d > 0.0 {
            d * 2.0 * (1.0 - x)
        } else {
            d * 2.0 * x
        };
        let mut next = (x + eff).max(params(dim, 0).floor);
        if d < 0.0 && dim.is_feeling() {
            next = next.max(x.min(state.mood.get(dim)));
        }
        state.base.set(dim, in_range(next, x));
    }
}

// The mood layer (Drivesoid's `MOOD_*`): `base` decays toward `mood`; `mood`
// follows `base` and slowly returns to the temperament; sleep brings it back
// faster. Following is gated by how far apart the two are, so an intense
// episode imprints on the mood faster than an everyday fluctuation.
const MOOD_FOLLOW_TAU_H: f64 = 12.0;
const MOOD_RETURN_TAU_H: f64 = 72.0;
const MOOD_SLEEP_RETURN_MULT: f64 = 3.0;
const MOOD_CONSOLIDATION_GAIN: f64 = 4.0;
const MOOD_CONSOLIDATION_MIN: f64 = 0.25;
const MOOD_CONSOLIDATION_MAX: f64 = 2.5;

/// Run the anchor chain over `hours` that are wholly awake or wholly asleep
/// (Drivesoid's `decayBaseTo`). A dimension without a mood layer holds its
/// mood at the temperament, so its base returns straight there.
fn decay(state: &mut State, hours: f64, asleep: bool, habits: usize) {
    if hours.is_nan() || hours <= 0.0 {
        return;
    }
    let return_tau = if asleep {
        MOOD_RETURN_TAU_H / MOOD_SLEEP_RETURN_MULT
    } else {
        MOOD_RETURN_TAU_H
    };
    let ret = (-hours / return_tau).exp();
    for dim in Dim::ALL {
        let p = params(dim, habits);
        let base = state.base.get(dim);
        let mood = if dim.has_mood_layer() {
            let mood = state.mood.get(dim);
            let gain = (MOOD_CONSOLIDATION_GAIN * (base - mood).abs())
                .clamp(MOOD_CONSOLIDATION_MIN, MOOD_CONSOLIDATION_MAX);
            let follow = 1.0 - (-hours * gain / MOOD_FOLLOW_TAU_H).exp();
            let followed = mood + (base - mood) * follow;
            (p.temperament + (followed - p.temperament) * ret).clamp(p.floor, 1.0)
        } else {
            p.temperament
        };
        state.mood.set(dim, mood);
        state
            .base
            .set(dim, mood + (base - mood) * (-hours / p.tau_hours).exp());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::needs::NeedLevel::{High, Low, Mid};

    #[test]
    fn params_match_the_spec_table() {
        let want = [
            (Dim::Social, 0.50, 6.0, 0.10),
            (Dim::Emotional, 0.50, 8.0, 0.10),
            (Dim::Outing, 0.50, 8.0, 0.10),
            (Dim::Indulgence, 0.50, 8.0, 0.10),
            (Dim::Anxiety, 0.20, 5.0, 0.02),
            (Dim::Dejection, 0.15, 8.0, 0.0),
            (Dim::Irritability, 0.15, 3.0, 0.0),
            (Dim::Fear, 0.0, 7.0, 0.0),
        ];
        for (dim, temperament, tau_hours, floor) in want {
            assert_eq!(
                params(dim, 0),
                Params {
                    temperament,
                    tau_hours,
                    floor
                },
                "{dim:?}"
            );
        }
    }

    #[test]
    fn indulgence_follows_the_habit_count() {
        for (habits, tau_hours) in [(1, 12.0), (2, 8.0), (3, 4.0), (12, 4.0)] {
            let p = params(Dim::Indulgence, habits);
            assert_eq!((p.temperament, p.tau_hours), (0.70, tau_hours), "{habits}");
        }
        for dim in Dim::ALL {
            if dim != Dim::Indulgence {
                assert_eq!(params(dim, 0), params(dim, 3), "{dim:?}");
            }
        }
    }

    #[test]
    fn levels_use_the_two_threshold_sets() {
        for (value, want) in [(0.349, Low), (0.35, Mid), (0.65, Mid), (0.651, High)] {
            assert_eq!(level(Dim::Social, value), want, "need {value}");
        }
        for (value, want) in [(0.449, Low), (0.45, Mid), (0.65, Mid), (0.651, High)] {
            assert_eq!(level(Dim::Anxiety, value), want, "feeling {value}");
        }
    }

    #[test]
    fn only_the_two_appetites_lack_a_mood_layer() {
        for dim in Dim::ALL {
            assert_eq!(
                dim.has_mood_layer(),
                !matches!(dim, Dim::Outing | Dim::Indulgence),
                "{dim:?}"
            );
        }
        let feelings: Vec<Dim> = Dim::ALL.into_iter().filter(|d| d.is_feeling()).collect();
        assert_eq!(
            feelings,
            [Dim::Anxiety, Dim::Dejection, Dim::Irritability, Dim::Fear]
        );
    }

    fn close(got: f64, want: f64) {
        assert!((got - want).abs() < 1e-9, "got {got}, want {want}");
    }

    /// A state at rest with `dim` at `base` over `mood`.
    fn with(dim: Dim, base: f64, mood: f64) -> State {
        let mut s = State::at_rest(0);
        s.base.set(dim, base);
        s.mood.set(dim, mood);
        s
    }

    fn after(mut s: State, dim: Dim, delta: f64) -> f64 {
        apply_deltas(&mut s, &[(dim, delta)]);
        s.base.get(dim)
    }

    #[test]
    fn a_rise_scales_with_headroom() {
        close(after(with(Dim::Emotional, 0.5, 0.5), Dim::Emotional, 0.20), 0.70);
        close(after(with(Dim::Emotional, 0.8, 0.5), Dim::Emotional, 0.20), 0.88);
    }

    #[test]
    fn a_fall_scales_with_the_level() {
        close(after(with(Dim::Emotional, 0.5, 0.5), Dim::Emotional, -0.20), 0.30);
        close(after(with(Dim::Emotional, 0.8, 0.5), Dim::Emotional, -0.20), 0.48);
    }

    #[test]
    fn relief_on_a_feeling_stops_at_its_mood() {
        close(after(with(Dim::Anxiety, 0.60, 0.40), Dim::Anxiety, -0.25), 0.40);
        // With nothing under it, the relief lands in full.
        close(after(with(Dim::Anxiety, 0.60, 0.10), Dim::Anxiety, -0.25), 0.30);
        // A mood above the moment leaves nothing to soothe.
        close(after(with(Dim::Anxiety, 0.60, 0.70), Dim::Anxiety, -0.25), 0.60);
    }

    #[test]
    fn relief_on_a_need_ignores_mood() {
        close(after(with(Dim::Emotional, 0.60, 0.55), Dim::Emotional, -0.25), 0.30);
    }

    #[test]
    fn nothing_goes_under_its_floor() {
        close(after(with(Dim::Social, 0.12, 0.5), Dim::Social, -0.25), 0.10);
        close(after(with(Dim::Anxiety, 0.03, 0.0), Dim::Anxiety, -0.25), 0.02);
    }

    fn decayed(mut s: State, hours: f64, asleep: bool, habits: usize) -> State {
        decay(&mut s, hours, asleep, habits);
        s
    }

    #[test]
    fn base_returns_toward_mood_by_tau() {
        // Mood follows to 0.395 and returns to 0.382; base keeps e^-1 of its
        // distance to it.
        let s = decayed(with(Dim::Anxiety, 0.60, 0.20), 5.0, false, 0);
        assert!(s.mood.anxiety < s.base.anxiety && s.base.anxiety < 0.60);
        assert!((s.base.anxiety - 0.462).abs() < 0.01, "{}", s.base.anxiety);
    }

    #[test]
    fn an_intense_episode_imprints_on_mood() {
        let intense = decayed(with(Dim::Anxiety, 0.80, 0.20), 2.0, false, 0);
        assert!(intense.mood.anxiety > 0.25, "{}", intense.mood.anxiety);
        let everyday = decayed(with(Dim::Anxiety, 0.25, 0.20), 2.0, false, 0);
        assert!(everyday.mood.anxiety < 0.21, "{}", everyday.mood.anxiety);
    }

    #[test]
    fn mood_returns_to_temperament_over_days() {
        let three_days = decayed(with(Dim::Anxiety, 0.50, 0.50), 72.0, false, 0);
        let want = 0.20 + 0.30 * (-1.0f64).exp();
        assert!((three_days.mood.anxiety - want).abs() < 0.03);
        let ten_days = decayed(with(Dim::Anxiety, 0.50, 0.50), 240.0, false, 0);
        assert!((ten_days.mood.anxiety - 0.20).abs() < 0.02);
    }

    #[test]
    fn sleep_returns_mood_three_times_faster() {
        let start = || with(Dim::Anxiety, 0.50, 0.50);
        let asleep = decayed(start(), 24.0, true, 0).mood.anxiety;
        let awake = decayed(start(), 24.0, false, 0).mood.anxiety;
        let awake_three_times_as_long = decayed(start(), 72.0, false, 0).mood.anxiety;
        assert!(asleep < awake);
        assert!((asleep - awake_three_times_as_long).abs() < 0.02);
    }

    #[test]
    fn an_appetite_has_no_mood() {
        let after_a_give = || {
            let mut s = State::at_rest(1);
            s.base.indulgence = 0.28;
            s.mood.indulgence = 0.30; // whatever was stored
            s
        };
        let later = decayed(after_a_give(), 26.0, false, 1);
        close(later.mood.indulgence, 0.70);
        assert!(later.base.indulgence >= 0.65, "{}", later.base.indulgence);
        let sooner = decayed(after_a_give(), 20.0, false, 1);
        assert!(sooner.base.indulgence < 0.65, "{}", sooner.base.indulgence);
        // Three habits bring it back in a third of the time.
        let hooked = decayed(after_a_give(), 9.0, false, 3);
        assert!(hooked.base.indulgence >= 0.65, "{}", hooked.base.indulgence);
    }

    #[test]
    fn zero_or_negative_hours_change_nothing() {
        let s = with(Dim::Anxiety, 0.60, 0.30);
        assert_eq!(decayed(s.clone(), 0.0, false, 0), s);
        assert_eq!(decayed(s.clone(), -3.0, true, 0), s);
        assert_eq!(decayed(s.clone(), f64::NAN, false, 0), s);
    }

    fn minute(n: i64) -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp(1_800_000_000 + n * 60, 0).unwrap()
    }

    #[test]
    fn a_stored_value_out_of_range_is_clamped() {
        let mut s = State::at_rest(0);
        s.base.anxiety = f64::NAN;
        s.base.social = 1.7;
        s.base.fear = -0.2;
        s.mood.dejection = f64::INFINITY;
        s.labels = (0..9)
            .map(|n| Labelled {
                label: Label::Neutral,
                at: minute(-n),
            })
            .collect();
        let s = sanitized(&s);
        close(s.base.anxiety, 0.20);
        close(s.base.social, 1.0);
        close(s.base.fear, 0.0);
        close(s.mood.dejection, 0.15);
        assert_eq!(s.labels.len(), 8);
        assert_eq!(s.labels[0].at, minute(0), "the newest is kept");
        assert_eq!(s.labels[7].at, minute(-7));
    }

    #[test]
    fn state_round_trips_through_json() {
        let mut s = with(Dim::Fear, 0.31, 0.12);
        s.labels.push(Labelled {
            label: Label::FearDeath,
            at: minute(3),
        });
        s.fear_run = 0.2;
        s.replied = false;
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["labels"][0]["label"], "fear_death");
        assert_eq!(json["base"]["fear"], 0.31);
        assert_eq!(serde_json::from_value::<State>(json).unwrap(), s);
    }

    #[test]
    fn a_state_without_the_optional_keys_reads() {
        let rest = State::at_rest(0);
        let json = serde_json::json!({ "base": rest.base, "mood": rest.mood });
        assert_eq!(serde_json::from_value::<State>(json).unwrap(), rest);
        assert!(rest.replied && rest.labels.is_empty() && rest.fear_run == 0.0);
    }
}
