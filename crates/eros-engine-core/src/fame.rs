// SPDX-License-Identifier: AGPL-3.0-only
//! Fame: one value in -1..=1 per user, shared by every persona they talk to
//! (spec 2026-12-19-fame-design.md).
//!
//! It rises when the user's actions are accepted and falls when they are
//! refused: a refusal costs [`REFUSE_VALUE`], an accept adds [`accept_value`],
//! and storing a new answer over an old one moves it by the difference
//! ([`moved`], §4). Before the judge it joins goodwill in the roll on an
//! action turn, scaled by [`SCALE`], except on a lifted turn and a
//! `sex_together` ([`in_roll`], [`crate::goodwill::action_roll`], §5). One
//! `sex_together` does read it: on an ask without protection on her period,
//! positive fame adds to the accept ([`crate::goodwill::chance_to_accept`];
//! spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md Part A).
//! Its value is written into no prompt, no composer input and no reply; a
//! card's phase can place its author's text because of it ([`crate::phase`]).

use crate::events::ActionGroup;
use crate::goodwill::Lift;
use crate::types::{ActionResponse, UserAction};

/// What any stored refusal adds to fame (§4).
pub const REFUSE_VALUE: f64 = -0.01;
/// Fame's part of the sum the roll is held to (§5): at fame 1 and goodwill 0,
/// the share of judge-bound action turns accepted outright; at fame -1 and
/// goodwill 0, the share refused.
pub const SCALE: f64 = 0.3;
/// What an accept adds on a `sex_together`, on a lifted turn, and on every
/// action no higher tier names.
pub const ACCEPT_TIER_1: f64 = 0.01;
/// What an accept adds on a kiss, a hug, a strip, falling asleep together
/// and every naturism action.
pub const ACCEPT_TIER_2: f64 = 0.02;
/// What an accept adds on a passion gesture and on every action of the
/// passion group but a `sex_together`.
pub const ACCEPT_TIER_3: f64 = 0.03;

/// What an accept of `action` adds to fame (§4); `None` for `tip` and
/// `break_up`, which move nothing either way. A `sex_together` and a lifted
/// turn add the lowest tier whatever the action would otherwise take.
pub fn accept_value(action: &UserAction, lift: Lift) -> Option<f64> {
    if matches!(action, UserAction::Tip { .. } | UserAction::BreakUp) {
        return None;
    }
    if matches!(action, UserAction::SexTogether { .. }) || lift != Lift::None {
        return Some(ACCEPT_TIER_1);
    }
    let group = action.group();
    // The rest of the passion group takes tier 3: a body wash, a hot tub and
    // an `ask_wear` of a passion style.
    Some(if action.is_passion() || group == Some(ActionGroup::Sex) {
        ACCEPT_TIER_3
    } else if matches!(
        action,
        UserAction::Kiss
            | UserAction::Hug
            | UserAction::HugFromBehind
            | UserAction::Strip
            | UserAction::AskStrip
            | UserAction::FallAsleepTogether
    ) || group == Some(ActionGroup::Nude)
    {
        ACCEPT_TIER_2
    } else {
        ACCEPT_TIER_1
    })
}

/// The move from the answer the row held (`None` = none) to the one now
/// stored (§4): the value of the new answer less the value of the old, so a
/// re-stored answer moves nothing and a flipped one moves by the difference.
/// `accept_value` is what an accept of this action adds.
pub fn moved(old: Option<ActionResponse>, new: ActionResponse, accept_value: f64) -> f64 {
    let worth = |answer| match answer {
        ActionResponse::Accept => accept_value,
        ActionResponse::Refuse => REFUSE_VALUE,
    };
    worth(new) - old.map_or(0.0, worth)
}

/// Whether the roll before the judge reads fame on this action (§5): not on a
/// lifted turn and not on a `sex_together`, whose roll is goodwill's; the one
/// case that adds fame to it is the ask without protection on her period
/// ([`crate::goodwill::chance_to_accept`]).
pub fn in_roll(action: &UserAction, lift: Lift) -> bool {
    lift == Lift::None && !matches!(action, UserAction::SexTogether { .. })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Accessory, GivenItem, ItemKind, WearStyle};
    use ActionResponse::{Accept, Refuse};

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    fn wear(style: Option<WearStyle>) -> UserAction {
        UserAction::AskWear { style, name: None }
    }

    /// Spec 2026-12-19-fame-design.md §4: the three tiers of an accept.
    #[test]
    fn accept_value_follows_the_tiers() {
        let text = || "x".to_string();
        let give = UserAction::Give {
            item: GivenItem::Food,
            name: None,
            quantity: 1,
        };
        let gift = UserAction::Gift {
            kind: ItemKind::Item,
            name: text(),
        };
        let date = UserAction::Date {
            duration: crate::types::DateDuration::Short,
            place: text(),
            content: text(),
        };
        let accessory = UserAction::AskWearAccessory {
            accessory: Accessory::Necklace,
        };
        let tier_3 = [
            UserAction::FrenchKiss,
            UserAction::Tease,
            UserAction::Lick,
            UserAction::Touch,
            UserAction::AskMassage,
            UserAction::BodyWashTogether,
            UserAction::HotTubTogether,
            wear(Some(WearStyle::Lingerie)),
            wear(Some(WearStyle::SexyPajamas)),
        ];
        let tier_2 = [
            UserAction::Kiss,
            UserAction::Hug,
            UserAction::HugFromBehind,
            UserAction::Strip,
            UserAction::AskStrip,
            UserAction::FallAsleepTogether,
            UserAction::ShowerTogether,
            UserAction::BathTogether,
            UserAction::FreeDiveTogether,
            UserAction::MassageNakedTogether,
            wear(Some(WearStyle::Underwear)),
        ];
        let tier_1 = [
            UserAction::Pat,
            UserAction::Wink,
            UserAction::Photo,
            UserAction::Propose,
            UserAction::Bluff,
            UserAction::Threaten,
            UserAction::Trick,
            UserAction::Challenge,
            UserAction::JogTogether,
            UserAction::ToiletTogether,
            UserAction::MassageTogether,
            UserAction::SaunaTogether,
            UserAction::Custom { text: text() },
            UserAction::CustomTogether { text: text() },
            give,
            gift,
            date,
            wear(None),
            accessory,
        ];
        for (want, actions) in [
            (0.03, &tier_3[..]),
            (0.02, &tier_2[..]),
            (0.01, &tier_1[..]),
        ] {
            for a in actions {
                let got = accept_value(a, Lift::None);
                assert!(got.is_some_and(|v| near(v, want)), "{a:?}: {got:?}");
            }
        }
        for a in [UserAction::Tip { amount_usd: 5.0 }, UserAction::BreakUp] {
            assert_eq!(accept_value(&a, Lift::None), None, "{a:?}");
        }
    }

    /// §4: a `sex_together` and a lifted turn add the lowest, whatever tier the
    /// action would otherwise take.
    #[test]
    fn a_sex_together_or_a_lifted_turn_adds_the_lowest() {
        let unprotected = UserAction::SexTogether {
            name: None,
            active: None,
            remain_clothing: Default::default(),
            ignore_orientation: false,
            protection: false,
        };
        assert_eq!(
            accept_value(&UserAction::sex_together(), Lift::None),
            Some(0.01)
        );
        assert_eq!(
            accept_value(&unprotected, Lift::Unprotected { bond_tier: 5 }),
            Some(0.01)
        );
        assert_eq!(
            accept_value(&wear(Some(WearStyle::Lingerie)), Lift::Fkk),
            Some(0.01)
        );
        assert_eq!(
            accept_value(&UserAction::JogTogether, Lift::Fkk),
            Some(0.01)
        );
    }

    /// §4: the move is the value of the answer now stored less the value of the
    /// one the row held.
    #[test]
    fn moved_is_the_difference_of_the_two_answers() {
        for (old, new, want) in [
            (None, Accept, 0.02),
            (None, Refuse, -0.01),
            (Some(Accept), Refuse, -0.03),
            (Some(Refuse), Accept, 0.03),
        ] {
            assert!(near(moved(old, new, 0.02), want), "{old:?} {new:?}");
        }
        // An unchanged answer is exactly zero: the store skips its write on it.
        for (answer, accept_value) in [
            (Accept, 0.01),
            (Accept, 0.02),
            (Accept, 0.03),
            (Refuse, 0.02),
        ] {
            assert_eq!(moved(Some(answer), answer, accept_value), 0.0);
        }
    }

    /// §5: a lifted turn and a `sex_together` do not read fame.
    #[test]
    fn in_roll_leaves_out_sex_and_lifted_turns() {
        let unprotected = UserAction::SexTogether {
            name: None,
            active: None,
            remain_clothing: Default::default(),
            ignore_orientation: false,
            protection: false,
        };
        assert!(in_roll(&UserAction::Hug, Lift::None));
        assert!(!in_roll(&UserAction::sex_together(), Lift::None));
        assert!(!in_roll(&UserAction::JogTogether, Lift::Fkk));
        assert!(!in_roll(&unprotected, Lift::Unprotected { bond_tier: 3 }));
    }
}
