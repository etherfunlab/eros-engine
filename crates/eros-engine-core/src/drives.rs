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
}
