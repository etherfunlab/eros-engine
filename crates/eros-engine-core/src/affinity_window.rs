// SPDX-License-Identifier: AGPL-3.0-only
//! The lines are judged over several turns: what a turn counts as, and one
//! turn's math for each line by what the turn asks of it.

use crate::affinity::{
    gate, line_reads, Affinity, AffinityDeltas, AffinityTuning, AxisGrades, AxisTurn,
    GradeTurnOutcome, LineRead, PendingDeltas,
};
use crate::types::{ActionResponse, UserAction};

/// A user turn that is a button press and nothing more: it carries an action,
/// no text of the user's own, and the action holds no words the user typed.
/// The marker of such a turn is worded whole by the engine.
pub fn button_only(action: Option<&UserAction>, content: &str) -> bool {
    action.is_some_and(|a| content.trim().is_empty() && !a.carries_user_words())
}

/// What a turn counts as toward the lines' windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    Typed,
    ButtonOnly,
    /// An action she refused.
    Refused {
        button_only: bool,
    },
}

/// The kind of the turn that carries `action`, the user's `content` and her
/// `response` to the action.
pub fn turn_kind(
    action: Option<&UserAction>,
    content: &str,
    response: Option<ActionResponse>,
) -> TurnKind {
    let button_only = button_only(action, content);
    if action.is_some() && response == Some(ActionResponse::Refuse) {
        TurnKind::Refused { button_only }
    } else if button_only {
        TurnKind::ButtonOnly
    } else {
        TurnKind::Typed
    }
}

impl TurnKind {
    /// Whether the turn counts toward a window's length.
    pub fn counts(self) -> bool {
        self == TurnKind::Typed
    }
}

/// What this turn does to one line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineTurn {
    /// Not asked: only a nudge, which is held.
    Held,
    /// The line's window closes on `turns` counted turns, worth `weight`.
    Close { turns: u32, weight: f64 },
    /// A refused action, one turn's worth; `gains` false = it can only fall.
    Alone { gains: bool },
}

/// One turn's line math, each line by its own `LineTurn`. `nudges` are the
/// engine's rule deltas and take no weight: a close adds them to the weighted
/// raw score before decay, and any other turn holds them in `pending` under the
/// line's tier decay. `raw`, `committed`, `pending` and
/// the penalty mean what they do on `grade_turn`'s outcome. No demo boost: a
/// demo session is judged by `grade_turn`. Pure; the caller owns clamping and
/// persistence.
pub fn grade_windowed(
    a: &Affinity,
    grades: &AxisGrades,
    bond: LineTurn,
    chemistry: LineTurn,
    nudges: &AffinityDeltas,
    pending: &PendingDeltas,
    t: &AffinityTuning,
) -> GradeTurnOutcome {
    let (bond_read, chem_read) = line_reads(a, t);

    let axis = |line: &LineRead, turn: LineTurn, g: i8, nudge: f64, pend: f64| -> AxisTurn {
        // A held nudge, under the line's decay.
        let damped = line.decay * nudge;
        match turn {
            LineTurn::Held => (nudge, 0.0, pend + damped, 0.0),
            LineTurn::Close { weight, .. } => {
                let r = weight * line.judge_raw(g, 1.0, t) + nudge;
                let p = weight * line.penalty(g, t);
                let (committed, pend) = gate(line.real(r, p), pend, t);
                (r, committed, pend, p)
            }
            LineTurn::Alone { gains } => {
                let g = if gains { g } else { g.min(0) };
                let r = line.judge_raw(g, 1.0, t);
                let p = line.penalty(g, t);
                let (committed, held) = gate(line.real(r, p), 0.0, t);
                (r + nudge, committed, pend + damped + held, p)
            }
        }
    };

    GradeTurnOutcome::from_axes(
        axis(&bond_read, bond, grades.trust, nudges.trust, pending.trust),
        axis(
            &bond_read,
            bond,
            grades.intrigue,
            nudges.intrigue,
            pending.intrigue,
        ),
        axis(
            &chem_read,
            chemistry,
            grades.intimacy,
            nudges.intimacy,
            pending.intimacy,
        ),
        axis(
            &chem_read,
            chemistry,
            grades.tension,
            nudges.tension,
            pending.tension,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::affinity::{grade_turn, grade_weighted, tier_mid};
    use chrono::{TimeZone, Utc};
    use uuid::Uuid;

    fn zeroed() -> Affinity {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        Affinity {
            id: Uuid::nil(),
            session_id: Uuid::nil(),
            user_id: Uuid::nil(),
            instance_id: Uuid::nil(),
            warmth: 0.0,
            trust: 0.0,
            intrigue: 0.0,
            intimacy: 0.0,
            patience: 0.0,
            tension: 0.0,
            warmth_grade: 2,
            patience_grade: 2,
            ghost_streak: 0,
            last_ghost_at: None,
            total_ghosts: 0,
            feeling_clause: None,
            feeling_clause_at: None,
            created_at: now,
            updated_at: now,
            relationship: Default::default(),
            goodwill: 0.0,
        }
    }

    /// Bond at tier 3, chemistry at tier 4: both lines are decayed, and each
    /// is taxed by the other.
    fn tiers_three_and_four() -> Affinity {
        Affinity {
            trust: tier_mid(3),
            intrigue: tier_mid(3),
            intimacy: tier_mid(4),
            tension: tier_mid(4),
            ..zeroed()
        }
    }

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// Both lines of a zeroed affinity, default tuning.
    fn run(
        grades: AxisGrades,
        bond: LineTurn,
        chemistry: LineTurn,
        nudges: AffinityDeltas,
        pending: PendingDeltas,
    ) -> GradeTurnOutcome {
        grade_windowed(
            &zeroed(),
            &grades,
            bond,
            chemistry,
            &nudges,
            &pending,
            &AffinityTuning::default(),
        )
    }

    #[test]
    fn button_only_reads_the_turn() {
        let custom = UserAction::Custom {
            text: "摸摸头".into(),
        };
        let named: UserAction =
            serde_json::from_value(serde_json::json!({"type": "sex_together", "name": "慢慢来"}))
                .unwrap();
        assert!(!button_only(None, ""));
        assert!(button_only(Some(&UserAction::Hug), ""));
        assert!(button_only(Some(&UserAction::Hug), " \n"));
        assert!(!button_only(Some(&UserAction::Hug), "抱"));
        assert!(!button_only(Some(&custom), ""));
        assert!(!button_only(Some(&named), ""));
    }

    #[test]
    fn turn_kind_reads_the_turn() {
        use ActionResponse::*;
        let custom = UserAction::Custom {
            text: "摸摸头".into(),
        };
        assert_eq!(turn_kind(None, "你好呀", None), TurnKind::Typed);
        assert_eq!(
            turn_kind(Some(&UserAction::Hug), "", Some(Accept)),
            TurnKind::ButtonOnly
        );
        assert_eq!(
            turn_kind(Some(&UserAction::Hug), " \n", None),
            TurnKind::ButtonOnly
        );
        assert_eq!(
            turn_kind(Some(&UserAction::Hug), "抱", Some(Accept)),
            TurnKind::Typed
        );
        assert_eq!(turn_kind(Some(&custom), "", Some(Accept)), TurnKind::Typed);
        assert_eq!(
            turn_kind(Some(&UserAction::Hug), "", Some(Refuse)),
            TurnKind::Refused { button_only: true }
        );
        assert_eq!(
            turn_kind(Some(&UserAction::Hug), "抱", Some(Refuse)),
            TurnKind::Refused { button_only: false }
        );
        assert!(TurnKind::Typed.counts());
        assert!(
            !TurnKind::ButtonOnly.counts() && !TurnKind::Refused { button_only: false }.counts()
        );
    }

    #[test]
    fn a_held_line_commits_nothing_and_holds_the_nudge() {
        let out = run(
            AxisGrades {
                trust: 4,
                intrigue: 4,
                intimacy: 4,
                tension: 4,
            },
            LineTurn::Held,
            LineTurn::Held,
            AffinityDeltas {
                intrigue: 0.02,
                ..Default::default()
            },
            PendingDeltas::default(),
        );
        assert_eq!(out.committed, AffinityDeltas::default());
        assert_eq!(out.pending.intrigue, 0.02);
        assert_eq!(out.raw.trust, 0.0);
        assert!(out.cross_penalty_assessed.is_zero());
    }

    #[test]
    fn a_close_scales_the_verdict_and_not_the_nudge() {
        let u_c = AffinityTuning::default().grade_unit_chem;
        let out = run(
            AxisGrades {
                tension: 2,
                ..Default::default()
            },
            LineTurn::Held,
            LineTurn::Close {
                turns: 3,
                weight: 2.0,
            },
            AffinityDeltas {
                tension: 0.03,
                ..Default::default()
            },
            PendingDeltas::default(),
        );
        close(out.committed.tension, 2.0 * 2.0 * u_c + 0.03);
        close(out.raw.tension, 2.0 * 2.0 * u_c + 0.03);
        assert_eq!(out.pending.tension, 0.0);
    }

    #[test]
    fn a_close_scales_a_loss() {
        let u_c = AffinityTuning::default().grade_unit_chem;
        let out = run(
            AxisGrades {
                intimacy: -1,
                ..Default::default()
            },
            LineTurn::Held,
            LineTurn::Close {
                turns: 3,
                weight: 2.0,
            },
            AffinityDeltas::default(),
            PendingDeltas::default(),
        );
        close(out.committed.intimacy, -2.0 * u_c * 1.5);
    }

    #[test]
    fn a_close_scales_the_penalty() {
        let t = AffinityTuning::default();
        let a = tiers_three_and_four();
        let grades = AxisGrades {
            intimacy: -2,
            tension: 2,
            ..Default::default()
        };
        let pending = PendingDeltas::default();
        let got = grade_windowed(
            &a,
            &grades,
            LineTurn::Held,
            LineTurn::Close {
                turns: 3,
                weight: 2.0,
            },
            &AffinityDeltas::default(),
            &pending,
            &t,
        );
        let want = grade_weighted(&a, &grades, &pending, 1.0, &t, 2.0);

        for (g, w) in [(&got.raw, &want.raw), (&got.committed, &want.committed)] {
            close(g.intimacy, w.intimacy);
            close(g.tension, w.tension);
        }
        close(got.pending.intimacy, want.pending.intimacy);
        close(got.pending.tension, want.pending.tension);
        let (g, w) = (got.cross_penalty_assessed, want.cross_penalty_assessed);
        assert!(w.intimacy > 0.0 && w.tension > 0.0, "{w:?}");
        close(g.intimacy, w.intimacy);
        close(g.tension, w.tension);
    }

    #[test]
    fn a_held_nudge_is_damped_by_the_tier() {
        let t = AffinityTuning::default();
        let a = tiers_three_and_four();
        let (bond, _) = line_reads(&a, &t);
        assert!(bond.decay < 1.0, "{}", bond.decay);
        let out = grade_windowed(
            &a,
            &AxisGrades::default(),
            LineTurn::Held,
            LineTurn::Held,
            &AffinityDeltas {
                intrigue: 0.02,
                ..Default::default()
            },
            &PendingDeltas::default(),
            &t,
        );
        close(out.pending.intrigue, bond.decay * 0.02);
        assert_eq!(out.committed.intrigue, 0.0);
    }

    #[test]
    fn a_close_lands_what_was_held() {
        let u_b = AffinityTuning::default().grade_unit_bond;
        let out = run(
            AxisGrades {
                intrigue: 1,
                ..Default::default()
            },
            LineTurn::Close {
                turns: 5,
                weight: 1.0,
            },
            LineTurn::Held,
            AffinityDeltas::default(),
            PendingDeltas {
                intrigue: 0.02,
                ..Default::default()
            },
        );
        close(out.committed.intrigue, u_b + 0.02);
        assert_eq!(out.pending.intrigue, 0.0);
    }

    #[test]
    fn a_close_nets_its_own_nudge_against_a_loss() {
        let u_b = AffinityTuning::default().grade_unit_bond;
        let out = run(
            AxisGrades {
                intrigue: -1,
                ..Default::default()
            },
            LineTurn::Close {
                turns: 5,
                weight: 1.0,
            },
            LineTurn::Held,
            AffinityDeltas {
                intrigue: 0.02,
                ..Default::default()
            },
            PendingDeltas::default(),
        );
        close(out.committed.intrigue, -u_b * 1.5 + 0.02);
    }

    #[test]
    fn alone_leaves_held_nudges_held() {
        let u_b = AffinityTuning::default().grade_unit_bond;
        let out = run(
            AxisGrades {
                trust: 1,
                ..Default::default()
            },
            LineTurn::Alone { gains: true },
            LineTurn::Alone { gains: true },
            AffinityDeltas {
                tension: 0.03,
                ..Default::default()
            },
            PendingDeltas {
                intrigue: 0.02,
                ..Default::default()
            },
        );
        close(out.committed.trust, u_b);
        assert_eq!(out.committed.intrigue, 0.0);
        close(out.pending.intrigue, 0.02);
        close(out.pending.tension, 0.03);
    }

    #[test]
    fn alone_holds_a_verdict_under_the_threshold_beside_what_was_held() {
        let t = AffinityTuning {
            delta_threshold: 0.5,
            ..Default::default()
        };
        let out = grade_windowed(
            &zeroed(),
            &AxisGrades {
                trust: 1,
                ..Default::default()
            },
            LineTurn::Alone { gains: true },
            LineTurn::Alone { gains: true },
            &AffinityDeltas::default(),
            &PendingDeltas {
                trust: 0.49,
                ..Default::default()
            },
            &t,
        );
        assert_eq!(out.committed.trust, 0.0);
        close(out.pending.trust, 0.49 + t.grade_unit_bond);
    }

    #[test]
    fn a_refused_press_can_only_lower() {
        let u_b = AffinityTuning::default().grade_unit_bond;
        let out = run(
            AxisGrades {
                trust: 3,
                intrigue: -1,
                ..Default::default()
            },
            LineTurn::Alone { gains: false },
            LineTurn::Alone { gains: false },
            AffinityDeltas::default(),
            PendingDeltas::default(),
        );
        assert_eq!(out.committed.trust, 0.0);
        assert_eq!(out.raw.trust, 0.0);
        close(out.committed.intrigue, -u_b * 1.5);
    }

    #[test]
    fn one_turn_windows_match_grade_turn() {
        let t = AffinityTuning::default();
        let a = tiers_three_and_four();
        let grades = AxisGrades {
            trust: 3,
            intrigue: -1,
            intimacy: -2,
            tension: 2,
        };
        let nudges = AffinityDeltas {
            intrigue: 0.02,
            tension: 0.03,
            ..Default::default()
        };
        let pending = PendingDeltas {
            trust: 0.01,
            intrigue: -0.02,
            intimacy: 0.005,
            tension: 0.015,
        };
        let one = LineTurn::Close {
            turns: 1,
            weight: 1.0,
        };
        let got = grade_windowed(&a, &grades, one, one, &nudges, &pending, &t);
        let want = grade_turn(&a, &grades, &nudges, &pending, 1.0, &t);

        for (g, w) in [(&got.raw, &want.raw), (&got.committed, &want.committed)] {
            close(g.trust, w.trust);
            close(g.intrigue, w.intrigue);
            close(g.intimacy, w.intimacy);
            close(g.tension, w.tension);
        }
        close(got.pending.trust, want.pending.trust);
        close(got.pending.intrigue, want.pending.intrigue);
        close(got.pending.intimacy, want.pending.intimacy);
        close(got.pending.tension, want.pending.tension);
        let (g, w) = (got.cross_penalty_assessed, want.cross_penalty_assessed);
        assert!(!w.is_zero());
        close(g.trust, w.trust);
        close(g.intrigue, w.intrigue);
        close(g.intimacy, w.intimacy);
        close(g.tension, w.tension);
    }
}
