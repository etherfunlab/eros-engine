// SPDX-License-Identifier: AGPL-3.0-only
//! Goodwill: what she makes of the user as a person, apart from where the
//! two of them stand (spec 2026-12-13-water-group-and-goodwill-design.md
//! §3–§5).
//!
//! The value moves only by the judge's endpoint levels, one step per
//! committed affinity evaluation ([`stepped`]). It changes four
//! probabilities before the judge: accepting or refusing an action
//! ([`action_roll`]), answering while she is offline ([`replies_offline`])
//! and ghosting a text turn ([`ghosts`]). Each takes the goodwill read at the
//! start of the turn and a uniform `roll` in [0, 1), and at goodwill 0 none of
//! them acts.

use crate::affinity::EndpointLevelReads;
use crate::types::{ActionResponse, UserAction};

/// One step up, on a turn the judge read warmth level 3.
pub const STEP_UP: f64 = 0.01;
/// One step down, on a turn the judge read patience level 1. One offended turn
/// weighs five warm ones.
pub const STEP_DOWN: f64 = 0.05;
/// At goodwill 1, the share of judge-bound action turns accepted outright.
pub const ACCEPT_SCALE: f64 = 0.3;
/// At goodwill -1, the share of judge-bound action turns refused outright.
pub const REFUSE_SCALE: f64 = 0.3;
/// At goodwill 1, the share of offline text turns she answers anyway.
pub const OFFLINE_REPLY_SCALE: f64 = 0.5;
/// At goodwill -1, the share of text turns she lets go unanswered.
pub const GHOST_SCALE: f64 = 0.3;

/// The goodwill after one committed affinity evaluation, clamped to
/// [-1, 1]: up by `STEP_UP` on warmth level 3, down by `STEP_DOWN` on
/// patience level 1, both when both. A level the judge omitted moves nothing.
pub fn stepped(goodwill: f64, levels: EndpointLevelReads) -> f64 {
    let mut step = 0.0;
    if levels.warmth == Some(3) {
        step += STEP_UP;
    }
    if levels.patience == Some(1) {
        step -= STEP_DOWN;
    }
    (goodwill + step).clamp(-1.0, 1.0)
}

/// The goodwill roll on an action turn no rule refused and the taste roll
/// left to the judge: accepted when `goodwill > 0` and `roll` is below
/// `ACCEPT_SCALE * goodwill`, refused when `goodwill < 0` and `roll` is below
/// `REFUSE_SCALE * |goodwill|`. `None` leaves the turn to the judge, always
/// for `break_up` and `propose`, which only the judge decides.
pub fn action_roll(action: &UserAction, goodwill: f64, roll: f64) -> Option<ActionResponse> {
    if matches!(action, UserAction::BreakUp | UserAction::Propose) {
        return None;
    }
    if goodwill > 0.0 && roll < ACCEPT_SCALE * goodwill {
        Some(ActionResponse::Accept)
    } else if goodwill < 0.0 && roll < REFUSE_SCALE * -goodwill {
        Some(ActionResponse::Refuse)
    } else {
        None
    }
}

/// Whether a text turn while her foreground event is offline skips the
/// offline ghost and runs as a normal turn.
pub fn replies_offline(goodwill: f64, roll: f64) -> bool {
    goodwill > 0.0 && roll < OFFLINE_REPLY_SCALE * goodwill
}

/// Whether a text turn ghosts without the judge. The caller has already
/// checked that ghosting is permitted and that she owes no reply.
pub fn ghosts(goodwill: f64, roll: f64) -> bool {
    goodwill < 0.0 && roll < GHOST_SCALE * -goodwill
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lv(w: Option<i16>, p: Option<i16>) -> EndpointLevelReads {
        EndpointLevelReads {
            warmth: w,
            patience: p,
        }
    }

    #[test]
    fn step_reads_the_levels() {
        assert!((stepped(0.0, lv(Some(3), Some(2))) - 0.01).abs() < 1e-12);
        assert!((stepped(0.0, lv(Some(2), Some(1))) + 0.05).abs() < 1e-12);
        assert!((stepped(0.0, lv(Some(3), Some(1))) + 0.04).abs() < 1e-12);
        assert_eq!(stepped(0.3, lv(Some(2), Some(3))), 0.3);
        assert_eq!(stepped(0.3, lv(None, None)), 0.3);
        assert_eq!(stepped(0.3, lv(Some(1), Some(3))), 0.3); // warmth 1 and patience 3 move nothing
    }

    #[test]
    fn step_clamps_at_bounds() {
        let mut g = 0.0;
        for _ in 0..150 {
            g = stepped(g, lv(Some(3), None));
        }
        assert_eq!(g, 1.0);
        for _ in 0..50 {
            g = stepped(g, lv(None, Some(1)));
        }
        assert_eq!(g, -1.0);
    }

    #[test]
    fn zero_goodwill_never_acts() {
        for r in [0.0, 0.1, 0.5, 0.999] {
            assert_eq!(action_roll(&UserAction::Hug, 0.0, r), None);
            assert!(!replies_offline(0.0, r));
            assert!(!ghosts(0.0, r));
        }
    }

    #[test]
    fn action_roll_scales_with_goodwill() {
        use ActionResponse::{Accept, Refuse};
        assert_eq!(action_roll(&UserAction::Hug, 1.0, 0.29), Some(Accept));
        assert_eq!(action_roll(&UserAction::Hug, 1.0, 0.30), None);
        assert_eq!(action_roll(&UserAction::Hug, 0.5, 0.14), Some(Accept));
        assert_eq!(action_roll(&UserAction::Hug, 0.5, 0.15), None);
        assert_eq!(action_roll(&UserAction::Hug, -1.0, 0.29), Some(Refuse));
        assert_eq!(action_roll(&UserAction::Hug, -1.0, 0.30), None);
    }

    #[test]
    fn break_up_and_propose_are_left_to_the_judge() {
        for g in [-1.0, 1.0] {
            assert_eq!(action_roll(&UserAction::BreakUp, g, 0.0), None);
            assert_eq!(action_roll(&UserAction::Propose, g, 0.0), None);
        }
    }

    #[test]
    fn offline_reply_and_ghost_are_one_sided() {
        assert!(replies_offline(1.0, 0.49));
        assert!(!replies_offline(1.0, 0.50));
        assert!(!replies_offline(-1.0, 0.0));
        assert!(ghosts(-1.0, 0.29));
        assert!(!ghosts(-1.0, 0.30));
        assert!(!ghosts(1.0, 0.0));
    }
}
