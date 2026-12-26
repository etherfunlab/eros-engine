// SPDX-License-Identifier: AGPL-3.0-only
//! Injection by chance: the probability that a row or line a chat prompt
//! would carry is shown, from an affinity tier and a lift (spec
//! 2026-12-26-injection-by-chance-and-view-sources-design.md §5.1).

/// The rungs of the bond line, lowest first.
pub const BOND_RUNGS: [i8; 8] = [-3, -2, -1, 1, 2, 3, 4, 5];
/// The rungs of the chemistry line, lowest first.
pub const CHEM_RUNGS: [i8; 7] = [-2, -1, 1, 2, 3, 4, 5];

/// What a deployment sets for one roll.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chance {
    pub base_max: f64,
    pub lift_max: f64,
}

impl Chance {
    /// The probability on `tier` of the line whose rungs are `rungs`, lifted
    /// by `lift` (a value in -1..=1): equal steps from 0 on the lowest rung
    /// to `base_max` on the highest, plus `lift_max` times the positive part
    /// of `lift`, never above 1. A line of fewer than two rungs has no step,
    /// so its base is 0.
    pub fn at(&self, rungs: &[i8], tier: i8, lift: f64) -> f64 {
        let rung = rungs.iter().rposition(|&r| r <= tier).unwrap_or(0);
        let base = if rungs.len() < 2 {
            0.0
        } else {
            self.base_max * (rung as f64 / (rungs.len() - 1) as f64)
        };
        // A NaN is not above 0, so it lifts nothing.
        let lift = if lift > 0.0 { lift.min(1.0) } else { 0.0 };
        (base + self.lift_max * lift).min(1.0)
    }
}

/// Whether a roll in [0, 1) shows a row or line at `probability`.
pub fn shows(probability: f64, roll: f64) -> bool {
    roll < probability
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEM: Chance = Chance {
        base_max: 0.7,
        lift_max: 0.3,
    };
    const VIEW: Chance = Chance {
        base_max: 0.5,
        lift_max: 0.3,
    };
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_base_rises_in_equal_steps_from_the_lowest_rung() {
        for (tier, p) in [
            (-3, 0.0),
            (-2, 0.1),
            (-1, 0.2),
            (1, 0.3),
            (2, 0.4),
            (3, 0.5),
            (4, 0.6),
            (5, 0.7),
        ] {
            assert!(close(MEM.at(&BOND_RUNGS, tier, 0.0), p), "{tier}");
        }
        // The top rung is `base_max` itself, not an ulp off it.
        assert_eq!(
            Chance {
                base_max: 0.235,
                lift_max: 0.0
            }
            .at(&BOND_RUNGS, 5, 0.0),
            0.235
        );
        for (tier, sixths) in [
            (-2, 0.0),
            (-1, 1.0),
            (1, 2.0),
            (2, 3.0),
            (3, 4.0),
            (4, 5.0),
            (5, 6.0),
        ] {
            assert!(
                close(VIEW.at(&CHEM_RUNGS, tier, 0.0), 0.5 * sixths / 6.0),
                "{tier}"
            );
        }
    }

    #[test]
    fn the_lift_is_the_positive_part_and_the_sum_stops_at_one() {
        assert!(close(MEM.at(&BOND_RUNGS, 1, 1.0), 0.6));
        assert!(close(MEM.at(&BOND_RUNGS, 1, 0.5), 0.45));
        assert!(close(MEM.at(&BOND_RUNGS, 1, -1.0), 0.3));
        assert!(close(MEM.at(&BOND_RUNGS, 5, 1.0), 1.0));
        let over = Chance {
            base_max: 1.0,
            lift_max: 1.0,
        };
        assert!(close(over.at(&BOND_RUNGS, 5, 1.0), 1.0));
        assert!(close(MEM.at(&BOND_RUNGS, 1, 7.0), 0.6));
        assert!(close(MEM.at(&BOND_RUNGS, 1, f64::NAN), 0.3));
    }

    #[test]
    fn a_tier_that_is_no_rung_reads_as_the_rung_below() {
        assert!(close(MEM.at(&BOND_RUNGS, 0, 0.0), 0.2)); // below 1: the rung -1
        assert!(close(MEM.at(&BOND_RUNGS, -9, 0.0), 0.0));
        assert!(close(MEM.at(&BOND_RUNGS, 9, 0.0), 0.7));
        assert!(close(VIEW.at(&CHEM_RUNGS, -3, 0.0), 0.0));
    }

    #[test]
    fn a_line_of_fewer_than_two_rungs_has_no_base() {
        const C: Chance = Chance {
            base_max: 0.7,
            lift_max: 0.3,
        };
        assert_eq!(C.at(&[1], 1, 0.0), 0.0);
        assert_eq!(C.at(&[], 1, 0.0), 0.0);
        assert!((C.at(&[1], 1, 1.0) - 0.3).abs() < 1e-9);
        assert!((C.at(&[], 5, 0.5) - 0.15).abs() < 1e-9);
    }

    #[test]
    fn zero_never_shows_and_one_always_shows() {
        for roll in [0.0, 0.5, 0.999_999] {
            assert!(!shows(0.0, roll));
            assert!(shows(1.0, roll));
        }
        assert!(shows(0.3, 0.299));
        assert!(!shows(0.3, 0.3));
    }
}
