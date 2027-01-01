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
//!
//! Its value is written into no prompt; a card's phase can place its author's
//! text because of it ([`crate::phase`]).
//!
//! Two kinds of action turn are lifted ([`Lift`]; spec 2026-12-19-goodwill-
//! and-bond-lifts-on-fkk-and-unprotected-sex-design.md): positive goodwill
//! counts double on them, and on unprotected sex the bond tier adds to the
//! accept ([`accept_chance`]) and, with goodwill, comes off the card's
//! refusal in the taste roll ([`refusal_relief`]).
//!
//! The same two readings soften what a refusal costs ([`drop_relief`]; spec
//! 2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md).
//!
//! On an action turn that is neither lifted nor a `sex_together`, the roll
//! before the judge reads the user's fame beside goodwill ([`action_roll`];
//! spec 2026-12-19-fame-design.md §5).
//!
//! Her cycle changes the roll on a `sex_together` ([`CycleLift`],
//! [`chance_to_accept`]; spec 2027-01-01-her-cycle-period-asks-and-ovulation-
//! day-design.md Part A, Part C).

use crate::affinity::{AffinityLine, EndpointLevelReads};
use crate::fame;
use crate::pde::CycleLift;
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
/// `ACCEPT_SCALE` on a lifted turn ([`Lift`]).
pub const LIFTED_ACCEPT_SCALE: f64 = 0.6;
/// At goodwill 1, the share taken off a refused action's drop
/// ([`drop_relief`]).
pub const REFUSAL_DROP_RELIEF: f64 = 0.5;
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

/// What the turn's action lifts in the rolls before the judge (spec
/// 2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-design.md
/// §3). A turn is lifted once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lift {
    #[default]
    None,
    /// The user's `fkk` undresses this pair on this action.
    Fkk,
    /// A `sex_together` without protection from a pair that reads as
    /// compatible, at this bond tier.
    Unprotected { bond_tier: u8 },
}

/// The lift an action carries. `compatible` is the pair as
/// `scope::pair_read` reads it, `bond_tier` the 1..=5 read. Unprotected sex
/// is lifted for a compatible pair alone, so a pair here only by
/// `ignore_orientation` is not; `fkk` lifts where it undresses
/// (`UserAction::fkk_undress`), which is never on a `sex_together`.
pub fn lift_of(action: &UserAction, fkk: bool, compatible: bool, bond_tier: u8) -> Lift {
    match action {
        UserAction::SexTogether {
            protection: false, ..
        } if compatible => Lift::Unprotected { bond_tier },
        a if a.fkk_undress(fkk, compatible).is_some() => Lift::Fkk,
        _ => Lift::None,
    }
}

/// What the bond tier adds to the accept of unprotected sex, and takes off a
/// refusal's chemistry drop ([`drop_relief`]): from tier 3.
fn bond_lift(bond_tier: u8) -> f64 {
    match bond_tier {
        0..=2 => 0.0,
        3 => 0.1,
        4 => 0.2,
        _ => 0.3,
    }
}

/// What the bond tier adds to the softening of the card's refusal of
/// unprotected sex: from tier 4.
fn bond_soften(bond_tier: u8) -> f64 {
    match bond_tier {
        0..=3 => 0.0,
        4 => 0.2,
        _ => 0.3,
    }
}

/// The share of judge-bound action turns the goodwill roll accepts outright
/// (§3): positive goodwill at `ACCEPT_SCALE`, or `LIFTED_ACCEPT_SCALE` on a
/// lifted turn, plus the bond lift on unprotected sex.
pub fn accept_chance(lift: Lift, goodwill: f64) -> f64 {
    let (scale, bond) = match lift {
        Lift::None => (ACCEPT_SCALE, 0.0),
        Lift::Fkk => (LIFTED_ACCEPT_SCALE, 0.0),
        Lift::Unprotected { bond_tier } => (LIFTED_ACCEPT_SCALE, bond_lift(bond_tier)),
    };
    scale * goodwill.max(0.0) + bond
}

/// The accept chance of the roll on goodwill once her cycle is read (spec
/// 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md Part A,
/// Part C): [`accept_chance`]; on the ask without protection on her period,
/// plus fame's positive part (it can exceed 1); on her ovulation day, tripled
/// and capped at 1.
pub fn chance_to_accept(lift: Lift, goodwill: f64, fame: f64, cycle: CycleLift) -> f64 {
    let base = accept_chance(lift, goodwill);
    match cycle {
        CycleLift::None => base,
        CycleLift::PeriodUnprotected => base + fame::SCALE * fame.max(0.0),
        CycleLift::Ovulation => (3.0 * base).min(1.0),
    }
}

/// What comes off the taste roll's refusal of unprotected sex (§4): half of
/// positive goodwill at `LIFTED_ACCEPT_SCALE` plus the bond soften. Zero on
/// every other turn.
pub fn refusal_relief(lift: Lift, goodwill: f64) -> f64 {
    match lift {
        Lift::Unprotected { bond_tier } => {
            (LIFTED_ACCEPT_SCALE * goodwill.max(0.0) + bond_soften(bond_tier)) / 2.0
        }
        Lift::None | Lift::Fkk => 0.0,
    }
}

/// The share taken off the drop a refused action makes on `line` (spec
/// 2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md §3):
/// positive goodwill at `REFUSAL_DROP_RELIEF` on either line, plus the bond
/// tier's part on the chemistry line alone. At most 0.8, so a refusal always
/// costs something.
pub fn drop_relief(goodwill: f64, bond_tier: u8, line: AffinityLine) -> f64 {
    let bond = match line {
        AffinityLine::Chemistry => bond_lift(bond_tier),
        AffinityLine::Bond => 0.0,
    };
    REFUSAL_DROP_RELIEF * goodwill.max(0.0) + bond
}

/// The roll before the judge on an action turn no rule refused and the taste
/// roll left to the judge. `None` leaves the turn to the judge, always for
/// `break_up` and `propose`, which only the judge decides.
///
/// On a turn that is not lifted and whose action is not a `sex_together`
/// ([`fame::in_roll`]), one roll reads the sum of goodwill's part
/// (`ACCEPT_SCALE` of positive goodwill, `REFUSE_SCALE` of negative) and
/// fame's (`fame::SCALE * fame`), so one can cancel the other: accepted when
/// `roll` is below a positive sum, refused when `roll` is below a negative
/// sum's magnitude (spec 2026-12-19-fame-design.md §5). At fame 0 that is
/// the goodwill roll alone.
///
/// Every other turn is accepted when `roll` is below [`chance_to_accept`],
/// which reads goodwill alone unless `cycle` says otherwise, else refused
/// when `goodwill < 0` and `roll` is within `REFUSE_SCALE * |goodwill|` above
/// it, so each zone keeps its own share (spec 2026-12-19-goodwill-and-bond-
/// lifts-on-fkk-and-unprotected-sex-design.md §3.2), except that under
/// [`CycleLift::Ovulation`] the tripled accept can leave the refusal less
/// than its share below 1. Under [`CycleLift::PeriodUnprotected`] nothing is
/// refused.
pub fn action_roll(
    action: &UserAction,
    lift: Lift,
    goodwill: f64,
    fame: f64,
    cycle: CycleLift,
    roll: f64,
) -> Option<ActionResponse> {
    if matches!(action, UserAction::BreakUp | UserAction::Propose) {
        return None;
    }
    if fame::in_roll(action, lift) {
        let scale = if goodwill > 0.0 {
            ACCEPT_SCALE
        } else {
            REFUSE_SCALE
        };
        let net = scale * goodwill + fame::SCALE * fame;
        return if net > 0.0 && roll < net {
            Some(ActionResponse::Accept)
        } else if net < 0.0 && roll < -net {
            Some(ActionResponse::Refuse)
        } else {
            None
        };
    }
    let accept = chance_to_accept(lift, goodwill, fame, cycle);
    if roll < accept {
        Some(ActionResponse::Accept)
    } else if cycle != CycleLift::PeriodUnprotected
        && goodwill < 0.0
        && roll < accept + REFUSE_SCALE * -goodwill
    {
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
    use crate::pde::CycleLift;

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
            assert_eq!(
                action_roll(&UserAction::Hug, Lift::None, 0.0, 0.0, CycleLift::None, r),
                None
            );
            assert!(!replies_offline(0.0, r));
            assert!(!ghosts(0.0, r));
        }
    }

    #[test]
    fn action_roll_scales_with_goodwill() {
        use ActionResponse::{Accept, Refuse};
        assert_eq!(
            action_roll(
                &UserAction::Hug,
                Lift::None,
                1.0,
                0.0,
                CycleLift::None,
                0.29
            ),
            Some(Accept)
        );
        assert_eq!(
            action_roll(
                &UserAction::Hug,
                Lift::None,
                1.0,
                0.0,
                CycleLift::None,
                0.30
            ),
            None
        );
        assert_eq!(
            action_roll(
                &UserAction::Hug,
                Lift::None,
                0.5,
                0.0,
                CycleLift::None,
                0.14
            ),
            Some(Accept)
        );
        assert_eq!(
            action_roll(
                &UserAction::Hug,
                Lift::None,
                0.5,
                0.0,
                CycleLift::None,
                0.15
            ),
            None
        );
        assert_eq!(
            action_roll(
                &UserAction::Hug,
                Lift::None,
                -1.0,
                0.0,
                CycleLift::None,
                0.29
            ),
            Some(Refuse)
        );
        assert_eq!(
            action_roll(
                &UserAction::Hug,
                Lift::None,
                -1.0,
                0.0,
                CycleLift::None,
                0.30
            ),
            None
        );
    }

    #[test]
    fn break_up_and_propose_are_left_to_the_judge() {
        for g in [-1.0, 1.0] {
            assert_eq!(
                action_roll(
                    &UserAction::BreakUp,
                    Lift::None,
                    g,
                    0.0,
                    CycleLift::None,
                    0.0
                ),
                None
            );
            assert_eq!(
                action_roll(
                    &UserAction::Propose,
                    Lift::None,
                    g,
                    0.0,
                    CycleLift::None,
                    0.0
                ),
                None
            );
        }
    }

    /// Spec 2026-12-19-fame-design.md §5: one roll on the sum of goodwill's
    /// part and fame's, so one cancels the other.
    #[test]
    fn fame_joins_the_roll_and_cancels_goodwill() {
        use ActionResponse::{Accept, Refuse};
        let hug =
            |g, f, roll| action_roll(&UserAction::Hug, Lift::None, g, f, CycleLift::None, roll);
        assert_eq!(hug(1.0, 1.0, 0.59), Some(Accept));
        assert_eq!(hug(1.0, 1.0, 0.60), None);
        // The two cancel: the judge decides every turn.
        assert_eq!(hug(1.0, -1.0, 0.0), None);
        assert_eq!(hug(0.0, -1.0, 0.29), Some(Refuse));
        assert_eq!(hug(0.0, -1.0, 0.30), None);
        assert_eq!(hug(-1.0, -1.0, 0.59), Some(Refuse));
        assert_eq!(hug(-1.0, -1.0, 0.60), None);
        // Goodwill -0.5 and fame 1: net 0.15, an accept zone.
        assert_eq!(hug(-0.5, 1.0, 0.14), Some(Accept));
        assert_eq!(hug(-0.5, 1.0, 0.15), None);
        // Fame 0 is goodwill's roll alone.
        assert_eq!(hug(1.0, 0.0, 0.29), Some(Accept));
        assert_eq!(hug(1.0, 0.0, 0.30), None);
    }

    /// §5: a lifted turn and a `sex_together` roll as before, whatever fame is;
    /// `break_up` and `propose` stay with the judge.
    #[test]
    fn fame_is_not_read_on_sex_or_a_lifted_turn() {
        use ActionResponse::{Accept, Refuse};
        for f in [1.0, -1.0] {
            assert_eq!(
                action_roll(
                    &UserAction::JogTogether,
                    Lift::Fkk,
                    0.0,
                    f,
                    CycleLift::None,
                    0.0
                ),
                None
            );
            assert_eq!(
                action_roll(
                    &UserAction::sex_together(),
                    Lift::None,
                    0.0,
                    f,
                    CycleLift::None,
                    0.0
                ),
                None
            );
        }
        assert_eq!(
            action_roll(
                &UserAction::sex_together(),
                Lift::None,
                1.0,
                -1.0,
                CycleLift::None,
                0.29
            ),
            Some(Accept)
        );
        let sex = unprotected();
        let u5 = Lift::Unprotected { bond_tier: 5 };
        assert_eq!(
            action_roll(&sex, u5, -1.0, 1.0, CycleLift::None, 0.29),
            Some(Accept)
        );
        assert_eq!(
            action_roll(&sex, u5, -1.0, 1.0, CycleLift::None, 0.30),
            Some(Refuse)
        );
        for action in [UserAction::BreakUp, UserAction::Propose] {
            assert_eq!(
                action_roll(&action, Lift::None, 1.0, 1.0, CycleLift::None, 0.0),
                None
            );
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

    fn unprotected() -> UserAction {
        UserAction::SexTogether {
            name: None,
            active: None,
            remain_clothing: Default::default(),
            ignore_orientation: false,
            protection: false,
        }
    }

    /// Spec 2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-
    /// design.md §3: what lifts a turn.
    #[test]
    fn lift_of_reads_the_action_and_the_pair() {
        use crate::types::WearStyle;
        assert_eq!(
            lift_of(&unprotected(), false, true, 4),
            Lift::Unprotected { bond_tier: 4 }
        );
        // With `fkk` too it is lifted once, as unprotected.
        assert_eq!(
            lift_of(&unprotected(), true, true, 4),
            Lift::Unprotected { bond_tier: 4 }
        );
        // An incompatible pair, here only by `ignore_orientation`.
        assert_eq!(lift_of(&unprotected(), false, false, 5), Lift::None);
        // `fkk` on sex only words the clothing.
        assert_eq!(
            lift_of(&UserAction::sex_together(), true, true, 5),
            Lift::None
        );
        assert_eq!(lift_of(&UserAction::JogTogether, true, true, 1), Lift::Fkk);
        assert_eq!(
            lift_of(&UserAction::JogTogether, true, false, 1),
            Lift::None
        );
        assert_eq!(
            lift_of(&UserAction::JogTogether, false, true, 5),
            Lift::None
        );
        assert_eq!(
            lift_of(&UserAction::WalkTogether, true, false, 1),
            Lift::Fkk
        );
        assert_eq!(
            lift_of(&UserAction::HotSpringNakedTogether, true, true, 5),
            Lift::None
        );
        assert_eq!(lift_of(&UserAction::Hug, true, true, 5), Lift::None);
        let wear = |style| UserAction::AskWear {
            style: Some(style),
            name: None,
        };
        assert_eq!(
            lift_of(&wear(WearStyle::Underwear), true, true, 1),
            Lift::Fkk
        );
        assert_eq!(
            lift_of(&wear(WearStyle::Underwear), true, false, 1),
            Lift::None
        );
        assert_eq!(
            lift_of(&wear(WearStyle::Topless), true, true, 1),
            Lift::None
        );
    }

    /// §3.3: the chances before the judge.
    #[test]
    fn accept_chance_follows_the_table() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        let u = |bond_tier| Lift::Unprotected { bond_tier };
        for (lift, g, want) in [
            (Lift::None, 0.5, 0.15),
            (Lift::None, 1.0, 0.3),
            (Lift::None, -1.0, 0.0),
            (Lift::Fkk, 0.0, 0.0),
            (Lift::Fkk, -1.0, 0.0),
            (Lift::Fkk, 0.5, 0.3),
            (Lift::Fkk, 1.0, 0.6),
            (u(1), 1.0, 0.6),
            (u(2), 0.0, 0.0),
            (u(2), 0.5, 0.3),
            (u(3), 0.0, 0.1),
            (u(3), 0.5, 0.4),
            (u(3), 1.0, 0.7),
            (u(4), 0.0, 0.2),
            (u(4), 0.5, 0.5),
            (u(4), 1.0, 0.8),
            (u(5), 0.0, 0.3),
            (u(5), 0.5, 0.6),
            (u(5), 1.0, 0.9),
            (u(5), -1.0, 0.3),
        ] {
            assert!(near(accept_chance(lift, g), want), "{lift:?} {g}");
        }
    }

    /// §4: half the soften comes off the refusal, on unprotected sex alone.
    #[test]
    fn refusal_relief_is_half_the_soften_and_only_unprotected() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        let u = |bond_tier| Lift::Unprotected { bond_tier };
        for (lift, g, want) in [
            (u(3), 0.0, 0.0),
            (u(3), 1.0, 0.3),
            (u(3), 0.5, 0.15),
            (u(3), -1.0, 0.0),
            (u(4), 0.0, 0.1),
            (u(4), 1.0, 0.4),
            (u(5), 0.0, 0.15),
            (u(5), 1.0, 0.45),
            (u(5), -1.0, 0.15),
            (Lift::Fkk, 1.0, 0.0),
            (Lift::None, 1.0, 0.0),
        ] {
            assert!(near(refusal_relief(lift, g), want), "{lift:?} {g}");
        }
    }

    /// §3.2: one draw settles the accept zone and the refuse zone.
    #[test]
    fn lifted_action_roll_and_its_two_zones() {
        use ActionResponse::{Accept, Refuse};
        let jog = UserAction::JogTogether;
        assert_eq!(
            action_roll(&jog, Lift::Fkk, 1.0, 0.0, CycleLift::None, 0.59),
            Some(Accept)
        );
        assert_eq!(
            action_roll(&jog, Lift::Fkk, 1.0, 0.0, CycleLift::None, 0.60),
            None
        );
        assert_eq!(
            action_roll(&jog, Lift::Fkk, -1.0, 0.0, CycleLift::None, 0.29),
            Some(Refuse)
        );
        let sex = unprotected();
        let u = |bond_tier| Lift::Unprotected { bond_tier };
        assert_eq!(
            action_roll(&sex, u(3), 0.0, 0.0, CycleLift::None, 0.09),
            Some(Accept)
        );
        assert_eq!(
            action_roll(&sex, u(3), 0.0, 0.0, CycleLift::None, 0.10),
            None
        );
        // Bond 5 at goodwill -1: accepted below 0.3, refused from there to 0.6.
        assert_eq!(
            action_roll(&sex, u(5), -1.0, 0.0, CycleLift::None, 0.29),
            Some(Accept)
        );
        assert_eq!(
            action_roll(&sex, u(5), -1.0, 0.0, CycleLift::None, 0.30),
            Some(Refuse)
        );
        assert_eq!(
            action_roll(&sex, u(5), -1.0, 0.0, CycleLift::None, 0.59),
            Some(Refuse)
        );
        assert_eq!(
            action_roll(&sex, u(5), -1.0, 0.0, CycleLift::None, 0.60),
            None
        );
    }

    /// Spec 2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md §3.
    #[test]
    fn drop_relief_reads_goodwill_and_the_bond_on_chemistry_alone() {
        use crate::affinity::AffinityLine::{Bond, Chemistry};
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        for (g, tier, line, want) in [
            (0.0, 2, Chemistry, 0.0),
            (-1.0, 2, Chemistry, 0.0),
            (0.5, 1, Chemistry, 0.25),
            (1.0, 2, Chemistry, 0.5),
            (0.0, 3, Chemistry, 0.1),
            (0.0, 4, Chemistry, 0.2),
            (0.0, 5, Chemistry, 0.3),
            (-1.0, 5, Chemistry, 0.3),
            (1.0, 5, Chemistry, 0.8),
            (0.0, 5, Bond, 0.0),
            (0.5, 5, Bond, 0.25),
            (1.0, 5, Bond, 0.5),
        ] {
            assert!(
                near(drop_relief(g, tier, line), want),
                "{g} {tier} {line:?}"
            );
        }
    }

    /// Spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md
    /// Part A: on her period the ask without protection is only accepted,
    /// fame's part added.
    #[test]
    fn period_unprotected_only_accepts_and_reads_fame() {
        use ActionResponse::Accept;
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        let cycle = CycleLift::PeriodUnprotected;
        let sex = unprotected();
        let u = |bond_tier| Lift::Unprotected { bond_tier };
        let roll = |lift, g, f, r| action_roll(&sex, lift, g, f, cycle, r);
        assert!(near(chance_to_accept(u(5), 1.0, 1.0, cycle), 1.2));
        assert_eq!(roll(u(5), 1.0, 1.0, 0.99), Some(Accept));
        assert!(near(chance_to_accept(u(3), 0.5, 0.5, cycle), 0.55));
        assert_eq!(roll(u(3), 0.5, 0.5, 0.54), Some(Accept));
        assert_eq!(roll(u(3), 0.5, 0.5, 0.56), None);
        assert!(near(chance_to_accept(u(2), -1.0, -1.0, cycle), 0.0));
        for r in [0.0, 0.5, 0.99] {
            assert_eq!(roll(u(2), -1.0, -1.0, r), None);
        }
        assert!(near(chance_to_accept(Lift::None, 0.5, 1.0, cycle), 0.45));
    }

    /// Part C: on her ovulation day the accept chance is tripled, capped at 1.
    #[test]
    fn ovulation_triples_the_accept_chance() {
        use ActionResponse::{Accept, Refuse};
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        let cycle = CycleLift::Ovulation;
        let sex = UserAction::sex_together();
        let roll = |lift, g, f, r| action_roll(&sex, lift, g, f, cycle, r);
        assert!(near(chance_to_accept(Lift::None, 0.3, 0.0, cycle), 0.27));
        assert_eq!(roll(Lift::None, 0.3, 0.0, 0.26), Some(Accept));
        assert_eq!(roll(Lift::None, 0.3, 0.0, 0.28), None);
        assert!(near(chance_to_accept(Lift::None, 1.0, 0.0, cycle), 0.9));
        let u3 = Lift::Unprotected { bond_tier: 3 };
        assert!(near(chance_to_accept(u3, 0.5, 0.0, cycle), 1.0));
        assert_eq!(
            action_roll(&unprotected(), u3, 0.5, 0.0, cycle, 0.99),
            Some(Accept)
        );
        assert!(near(chance_to_accept(Lift::None, 0.0, 0.0, cycle), 0.0));
        for r in [0.0, 0.5, 0.99] {
            assert_eq!(roll(Lift::None, 0.0, 0.0, r), None);
        }
        assert_eq!(roll(Lift::None, -1.0, 0.0, 0.29), Some(Refuse));
        assert_eq!(roll(Lift::None, -1.0, 0.0, 0.31), None);
        // Over a lifted accept the refusal starts where the tripled one ends.
        let u5 = Lift::Unprotected { bond_tier: 5 };
        assert!(near(chance_to_accept(u5, -1.0, 0.0, cycle), 0.9));
        let lifted = |r| action_roll(&unprotected(), u5, -1.0, 0.0, cycle, r);
        assert_eq!(lifted(0.89), Some(Accept));
        assert_eq!(lifted(0.91), Some(Refuse));
        // Fame is not read.
        assert!(near(chance_to_accept(Lift::None, 0.3, 1.0, cycle), 0.27));
        assert_eq!(roll(Lift::None, 0.3, 1.0, 0.28), None);
        assert_eq!(roll(Lift::None, -1.0, 1.0, 0.29), Some(Refuse));
    }

    /// Off both, a `sex_together` rolls on [`accept_chance`] and goodwill's
    /// refusal zone, whatever fame is.
    #[test]
    fn no_cycle_lift_leaves_the_sex_roll_as_it_was() {
        use ActionResponse::{Accept, Refuse};
        let none = CycleLift::None;
        for (sex, lift) in [
            (unprotected(), Lift::Unprotected { bond_tier: 5 }),
            (UserAction::sex_together(), Lift::None),
        ] {
            for g in [-1.0, 0.0, 0.5, 1.0] {
                let accept = accept_chance(lift, g);
                for f in [-1.0, 1.0] {
                    assert_eq!(chance_to_accept(lift, g, f, none), accept);
                    for step in 0..20 {
                        let r = f64::from(step) * 0.05;
                        let want = if r < accept {
                            Some(Accept)
                        } else if g < 0.0 && r < accept + REFUSE_SCALE * -g {
                            Some(Refuse)
                        } else {
                            None
                        };
                        assert_eq!(
                            action_roll(&sex, lift, g, f, none, r),
                            want,
                            "{lift:?} {g} {f} {r}"
                        );
                    }
                }
            }
        }
    }
}
