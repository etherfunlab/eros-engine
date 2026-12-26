// SPDX-License-Identifier: AGPL-3.0-only
//! Persona Decision Engine — produces an ActionPlan per event.
//!
//! Strategy: deterministic rules first, LLM fallback only when rules cannot
//! decide. Ghost / energy mappings are all rule-based.

use crate::affinity::AffinityDeltas;
use crate::effects::is_valuable;
use crate::ghost::{self, GhostDecision, GhostSignals};
use crate::relationship::{RelationshipStatus, StatusAsk};
use crate::types::{
    ActionPlan, ActionResponse, ActionType, DateDuration, DecisionInput, Event, ImageRef,
    ReplyMode, ReplyStyle, TurnNudges, UserAction,
};

// Decision thresholds — tune here rather than at call sites.
const LONG_MSG_CHARS: usize = 30;
const STALE_HOURS: f64 = 24.0;

const INTRIGUE_LONG_BUMP: f64 = 0.02;
const TENSION_STALE_BUMP: f64 = 0.03;

const ENERGY_COST_REPLY: f64 = 0.05;
const ENERGY_COST_PROACTIVE: f64 = 0.10;
const ENERGY_COST_GHOST: f64 = 0.0;
const ENERGY_COST_APP_OPEN: f64 = 0.0;

const GHOST_DELTA_TENSION: f64 = 0.05;

/// The response in effect for this turn's user action: the judge's when it
/// gave one, accept otherwise; `None` on a turn without an action (spec
/// 2026-10-05-chat-user-actions-design.md §4.3).
pub fn settle_action_response(
    event: &Event,
    judged: Option<ActionResponse>,
) -> Option<ActionResponse> {
    match event {
        Event::UserMessage {
            action: Some(_), ..
        } => Some(judged.unwrap_or(ActionResponse::Accept)),
        _ => None,
    }
}

/// How often she still takes something the habit roll is made on
/// (`Habits::rolls_on`), of the times she would otherwise take it (spec
/// 2026-10-28-outing-indulgence-needs-and-habits-design.md §3.1, 2026-11-08 §4).
pub const UNUSED_SUBSTANCE_ACCEPT: f64 = 1.0 / 3.0;

/// Whether the habit roll refuses this turn's give: a `give` the persona's
/// keys roll on (`Habits::rolls_on`: an item whose habit key is explicitly
/// `false`, or food, a dish, a dessert or an ice treat while she is on a
/// diet), with `roll` (uniform in [0, 1)) at or above
/// `UNUSED_SUBSTANCE_ACCEPT`. Rolled before the judge, so the judge can be
/// told. A `smoke_together`, `smoke_weed_together` or `drink_together` is
/// rolled as a give of its item is (spec 2026-11-23-twelve-together-actions-
/// and-propose-design.md §5); a `hotpot_together` on `hotpot` and `diet`
/// (`Habits::rolls_on_action`), and on `fear_heat` as one more reason for the
/// same roll (spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-
/// design.md §2.4). An `ask_treat_meal` or `ask_treat_milk_tea` is rolled as
/// a give of what she takes, and on `loves_money` as one more reason (spec
/// 2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-design.md
/// §3.2).
pub fn refuses_give(event: &Event, persona: &crate::events::PersonaTraits, roll: f64) -> bool {
    match event {
        Event::UserMessage {
            action: Some(action),
            ..
        } => {
            (persona.habits.rolls_on_action(action)
                || (matches!(action, UserAction::HotpotTogether) && persona.fear_heat)
                || (matches!(
                    action,
                    UserAction::AskTreatMeal | UserAction::AskTreatMilkTea
                ) && persona.loves_money))
                && roll >= UNUSED_SUBSTANCE_ACCEPT
        }
        _ => false,
    }
}

/// How often a persona who loves what an action is takes it before the
/// judge is asked (spec 2026-11-28-dance-styles-design.md §7).
pub const LOVER_ACCEPT: f64 = 2.0 / 3.0;

/// How she takes sex without protection (spec 2026-12-07-sex-together-
/// protection-design.md §6): the card's `risky` and `is_virgin` folded into
/// one taste. Loving risk raises it and being a virgin lowers it, so a
/// persona who is both reads as neutral; disliking risk lowers it as being a
/// virgin does, and the two do not add up.
fn unprotected_taste(persona: &crate::events::PersonaTraits) -> crate::events::Taste {
    use crate::events::Taste;
    match (persona.risky, persona.is_virgin) {
        (Taste::Love, false) => Taste::Love,
        (Taste::Love, true) | (Taste::Neutral, false) => Taste::Neutral,
        (Taste::Neutral, true) | (Taste::Dislike, _) => Taste::Dislike,
    }
}

/// One step down a taste: what a fear (spec 2026-12-08-card-v1-5-persona-keys-
/// weather-rides-and-coat-design.md §2.4) does to the taste that reads its
/// action, as `is_virgin` does to `risky` for sex without protection.
fn lowered(taste: crate::events::Taste) -> crate::events::Taste {
    use crate::events::Taste;
    match taste {
        Taste::Love => Taste::Neutral,
        Taste::Neutral | Taste::Dislike => Taste::Dislike,
    }
}

/// Whether one of the persona's fears covers this action (spec 2026-12-08-
/// card-v1-5-persona-keys-weather-rides-and-coat-design.md §2.4): `fear_cold`
/// a ski, naked or not; `fear_heat` a sauna, a hot spring (naked or not) and
/// sunbathing. A `hotpot_together` is the habit roll's ([`refuses_give`]).
fn fears(action: &UserAction, persona: &crate::events::PersonaTraits) -> bool {
    match action {
        UserAction::SkiTogether | UserAction::SkiNakedTogether => persona.fear_cold,
        UserAction::SaunaTogether
        | UserAction::HotSpringTogether
        | UserAction::HotSpringNakedTogether
        | UserAction::SunbatheTogether => persona.fear_heat,
        _ => false,
    }
}

/// The card key an action reads in the taste roll: `dance` for an
/// `ask_dancing` or a `dance_together`, `naturism` for a naturism-group
/// together action (the naked dance included) or an `ask_wear` of the group,
/// `risky` for a thrill-group together action and an `ask_wear` of the group.
/// A `bet` reads `bet` when it is `love` or `dislike`, `risky` otherwise
/// (spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
/// §2.2). A `play_mahjong` or `play_poker` reads `bet` when it is `love` or
/// `dislike` and nothing otherwise, never `risky`; a `challenge_cooking`
/// reads none (spec
/// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
/// §5). A `tip`, and a `give` of a valuable, read `love` for a persona who
/// `loves_money` (§2.3). A `sex_together` without protection reads `risky`
/// and `is_virgin` together ([`unprotected_taste`]); with protection it reads
/// none. An `ask_wear` of `underwear` reads `underwear` when it is `love` or
/// `dislike` and `naturism` otherwise, and one of `lingerie` reads
/// `underwear` when it is `love` or `dislike` and nothing otherwise (spec
/// 2026-12-09-card-v1-6-1-design.md §5.5); in `no_underwear` neither ask
/// gets here, the world refusing both first ([`world_ruled_out`]; spec
/// 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-four-
/// give-items-and-two-life-events-design.md §5.3). A `fight_together` or
/// `spar_together` reads `fighting` when it is `love` or `dislike`, `risky`
/// otherwise, and a `camp_together` reads `camping` (spec 2026-12-09-world-
/// classes-six-together-actions-leaf-makeup-thunder-design.md §5). A
/// `commit_crime_together` reads `love` for a persona who `loves_stealing`,
/// in place of `risky` (spec 2026-12-10-card-v1-7-composite-worlds-world-
/// system-follows-the-card-and-four-keys-design.md §4). A `surf_together`, a
/// `windsurf_together` or a `scuba_dive_together` reads `sea_activities` when
/// it is `love` or `dislike`; a `swim_together` reads
/// `water` when it is `love` or `dislike`; a `give` of `jewelry`, `necklace`
/// or `gem`, ahead of `loves_money`, and an `ask_wear_accessory` of
/// `necklace` or `earrings` read `jewelry` when it is `love` or `dislike`
/// (spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-
/// five-life-events-served-model-and-card-v1-7-3-design.md §6). Every
/// together action of the outdoor group reads `outdoorsy` ([`outdoorsy_taste`])
/// after its own key (`water`, `sea_activities`, `camping`) and, for the three
/// sea actions, ahead of `risky` (spec 2026-12-14-outdoor-group-design.md §3).
/// An `internet_cafe_together` reads `gaming`: `love` for any of its
/// platforms, `dislike` for `none`.
/// An action her fear covers
/// ([`fears`]) reads one step lower than it would, and as a `dislike` when it
/// reads none (§2.4). `None` for every other action.
fn taste_of(
    action: &UserAction,
    persona: &crate::events::PersonaTraits,
) -> Option<crate::events::Taste> {
    use crate::events::{ActionGroup, Taste};
    use crate::types::{Accessory, GivenItem, WearStyle};
    let today = match action {
        UserAction::AskDancing { .. } | UserAction::DanceTogether { .. } => Some(persona.dance),
        UserAction::Bet => Some(match persona.bet {
            Taste::Neutral => persona.risky,
            bet => bet,
        }),
        UserAction::PlayMahjong | UserAction::PlayPoker if persona.bet != Taste::Neutral => {
            Some(persona.bet)
        }
        UserAction::FightTogether | UserAction::SparTogether => Some(match persona.fighting {
            Taste::Neutral => persona.risky,
            fighting => fighting,
        }),
        // Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
        // design.md §1: any platform of hers is a `love`, `none` a `dislike`.
        UserAction::InternetCafeTogether => {
            persona
                .gamer
                .map(|plays| if plays { Taste::Love } else { Taste::Dislike })
        }
        // Spec 2026-12-14-outdoor-group-design.md §3: an outdoor-group action
        // reads its own key, then `outdoorsy`, then (the sea three) `risky`.
        UserAction::CampTogether => Some(match persona.camping {
            Taste::Neutral => outdoorsy_taste(persona).unwrap_or(Taste::Neutral),
            camping => camping,
        }),
        // Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
        // windsurf-five-life-events-served-model-and-card-v1-7-3-design.md
        // §6.1–§6.3.
        UserAction::SurfTogether | UserAction::WindsurfTogether | UserAction::ScubaDiveTogether => {
            Some(match persona.sea_activities {
                Taste::Neutral => outdoorsy_taste(persona).unwrap_or(persona.risky),
                sea => sea,
            })
        }
        UserAction::SwimTogether if persona.water != Taste::Neutral => Some(persona.water),
        UserAction::Give {
            item: GivenItem::Jewelry | GivenItem::Necklace | GivenItem::Gem,
            ..
        } if persona.jewelry != Taste::Neutral => Some(persona.jewelry),
        UserAction::AskWearAccessory {
            accessory: Accessory::Necklace | Accessory::Earrings,
        } if persona.jewelry != Taste::Neutral => Some(persona.jewelry),
        UserAction::CommitCrimeTogether if persona.loves_stealing => Some(Taste::Love),
        UserAction::Tip { .. } if persona.loves_money => Some(Taste::Love),
        UserAction::Give { item, .. } if persona.loves_money && is_valuable(*item) => {
            Some(Taste::Love)
        }
        UserAction::SexTogether {
            protection: false, ..
        } => Some(unprotected_taste(persona)),
        UserAction::AskWear {
            style: Some(WearStyle::Underwear),
            ..
        } => match persona.underwear {
            Taste::Neutral => naturism_taste(persona),
            underwear => Some(underwear),
        },
        UserAction::AskWear {
            style: Some(WearStyle::Lingerie),
            ..
        } if persona.underwear != Taste::Neutral => Some(persona.underwear),
        a => match a.group() {
            Some(ActionGroup::Nude) => naturism_taste(persona),
            Some(ActionGroup::Thrill) => Some(persona.risky),
            Some(ActionGroup::Outdoor) => outdoorsy_taste(persona),
            _ => None,
        },
    };
    if fears(action, persona) {
        Some(today.map_or(Taste::Dislike, lowered))
    } else {
        today
    }
}

/// `outdoorsy` as the taste roll reads it on an outdoor-group action (spec
/// 2026-12-14-outdoor-group-design.md §3): a persona who leans outdoors loves
/// it, one who stays in dislikes it. `None` for a neutral one.
fn outdoorsy_taste(persona: &crate::events::PersonaTraits) -> Option<crate::events::Taste> {
    use crate::events::{Outdoorsy, Taste};
    match persona.outdoorsy {
        Outdoorsy::Outdoor => Some(Taste::Love),
        Outdoorsy::Indoor => Some(Taste::Dislike),
        Outdoorsy::Neutral => None,
    }
}

/// The taste roll (spec 2026-11-28-dance-styles-design.md §7), made before
/// the judge on an action one of the persona's taste keys reads (`taste_of`):
/// a persona who loves it accepts when `roll` (uniform in [0, 1)) is below
/// `LOVER_ACCEPT`; one who dislikes it refuses as the habit roll does, when
/// `roll` is at or above `UNUSED_SUBSTANCE_ACCEPT`. `None` leaves the turn to
/// the judge: the rest of each roll, a neutral key, and every other action.
/// A `sex_together` without protection is rolled on `risky` and `is_virgin`
/// folded into one taste (spec 2026-12-07-sex-together-protection-design.md
/// §6).
/// `relief` comes off the refusal of one who dislikes it: what goodwill and
/// the bond take off the card's refusal of unprotected sex
/// (`goodwill::refusal_relief`; spec 2026-12-19-goodwill-and-bond-lifts-on-
/// fkk-and-unprotected-sex-design.md §4), zero on every other turn.
pub fn taste_roll(
    event: &Event,
    persona: &crate::events::PersonaTraits,
    relief: f64,
    roll: f64,
) -> Option<ActionResponse> {
    use crate::events::Taste;
    let Event::UserMessage {
        action: Some(action),
        ..
    } = event
    else {
        return None;
    };
    match taste_of(action, persona)? {
        Taste::Love if roll < LOVER_ACCEPT => Some(ActionResponse::Accept),
        Taste::Dislike if roll >= UNUSED_SUBSTANCE_ACCEPT + relief => Some(ActionResponse::Refuse),
        _ => None,
    }
}

/// The chance the taste roll refuses this turn once `relief` is off it (spec
/// 2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-design.md
/// §5): `Some` only on an action the persona dislikes with a relief to take
/// off, for the decision audit.
pub fn softened_refuse_chance(
    event: &Event,
    persona: &crate::events::PersonaTraits,
    relief: f64,
) -> Option<f64> {
    let Event::UserMessage {
        action: Some(action),
        ..
    } = event
    else {
        return None;
    };
    (relief > 0.0 && taste_of(action, persona) == Some(crate::events::Taste::Dislike))
        .then_some(1.0 - UNUSED_SUBSTANCE_ACCEPT - relief)
}

/// Whether this turn's gesture is ruled out before the judge for romance:
/// a `strip` (spec 2026-11-08-strip-and-world-setting-design.md §2.1), an
/// `ask_strip` (spec 2026-11-28-ask-strip-design.md §4), a
/// gesture with the passion attribute (spec 2026-11-28-dance-massage-and-
/// passion-actions-design.md §6.1) or an `ask_wear` of the passion group
/// (spec 2026-12-01-ask-wear-design.md §5) from a pair whose scopes are not
/// romance-compatible. Not a roll, and no bypass: such a pair always refuses.
/// The pair is read through `scope::pair_read` with its `chemistry` score, so
/// at chemistry tier 5 no pair is ruled out (spec 2026-12-05-sauna-ladder-and-
/// ask-wear-fkk-design.md §5).
pub fn romance_ruled_out(event: &Event, chemistry: f64) -> bool {
    match event {
        Event::UserMessage {
            action: Some(a),
            affinity_scope,
            ..
        } if matches!(a, UserAction::Strip | UserAction::AskStrip)
            || a.is_passion()
            || matches!(
                a,
                UserAction::AskWear { style: Some(s), .. }
                    if s.group() == crate::events::ActionGroup::Sex
            ) =>
        {
            !crate::scope::pair_read(*affinity_scope, chemistry).compatible
        }
        _ => false,
    }
}

/// Whether this turn's together action is ruled out before the judge: a
/// `toilet_together` when the persona is a `machine` (spec 2026-11-23-twelve-
/// together-actions-and-propose-design.md §4.1), and a `sex_together` from a
/// pair that is not romance-compatible unless it says `ignore_orientation`
/// (spec 2026-11-27-passion-group-design.md §4, §5.4). Of the naturism
/// actions only a `body_wash_together` and a `hot_tub_together` are ruled out
/// for compatibility, with no bypass (spec 2026-11-27-together-action-groups-
/// design.md §5.1; spec 2026-12-22-body-wash-and-hot-tub-together-design.md
/// §3). The pair is read through `scope::pair_read` with its
/// `chemistry` score, as [`romance_ruled_out`] reads it.
pub fn together_ruled_out(event: &Event, machine: bool, chemistry: f64) -> bool {
    match event {
        Event::UserMessage {
            action: Some(UserAction::ToiletTogether),
            ..
        } => machine,
        Event::UserMessage {
            action: Some(UserAction::BodyWashTogether | UserAction::HotTubTogether),
            affinity_scope,
            ..
        } => !crate::scope::pair_read(*affinity_scope, chemistry).compatible,
        // The passion group's gate, and its bypass (spec 2026-11-27-passion-
        // group-design.md §4, §5.4).
        Event::UserMessage {
            action:
                Some(UserAction::SexTogether {
                    ignore_orientation: false,
                    ..
                }),
            affinity_scope,
            ..
        } => !crate::scope::pair_read(*affinity_scope, chemistry).compatible,
        _ => false,
    }
}

/// Whether this turn's action is a together action she cannot take up from
/// where she is, ruled out before the judge (spec 2026-12-21-together-
/// actions-on-a-vehicle-design.md §4): her `foreground` is a vehicle
/// ([`crate::events::EventKind::is_vehicle`]) and the action would place a
/// together event. A `sex_together` and a `custom_together` are left to the
/// judge; accepted, they do not replace the vehicle either. Such a refusal
/// drops no tier.
pub fn vehicle_ruled_out(event: &Event, foreground: Option<crate::events::EventKind>) -> bool {
    let Event::UserMessage {
        action: Some(action),
        ..
    } = event
    else {
        return false;
    };
    foreground.is_some_and(crate::events::EventKind::is_vehicle)
        && action.together_kind().is_some()
        && !matches!(
            action,
            UserAction::SexTogether { .. } | UserAction::CustomTogether { .. }
        )
}

/// Whether this turn's action is one the persona's world does not have,
/// ruled out before the judge (spec 2026-11-23-hot-spring-fight-challenge-
/// bet-design.md §4; spec 2026-11-24-focused-tone-four-together-actions-and-
/// user-gender-design.md §6): a together action whose event does not fit
/// `setting`, so a `fight_together` outside `fantasy` and a `cycle_together`
/// in it; and in a world without clothes, an action about clothes
/// ([`is_about_clothes`]; spec 2026-12-09-unclothed-world-battle-maidens-
/// and-four-wear-styles-design.md §2.3); and in a world without toilets, a
/// `toilet_together` (spec 2026-12-10-break-up-chemistry-ex-relations-seven-
/// actions-and-card-v1-6-2-worlds-design.md §6.2). Such a refusal drops no
/// line. Of several worlds, a together action is ruled out when its event
/// fits none of them, and one member without clothes or without toilets
/// rules out for them all (spec 2026-12-10-card-v1-7-composite-worlds-world-
/// system-follows-the-card-and-four-keys-design.md §2.2). So does a
/// member without firearms for a `give` of `gun`, and one without weapons for
/// a `give` of `knife` or `gun` (spec 2026-12-10-one-pass-over-the-worlds-the-
/// nature-class-world-rules-four-give-items-and-two-life-events-design.md
/// §5.1), and an `ask_wear` of a style one member's clothing rule does not
/// leave ([`crate::events::Worlds::wears`]; §5.3); an ask without a style is
/// left to the judge.
pub fn world_ruled_out(event: &Event, setting: impl Into<crate::events::Worlds>) -> bool {
    use crate::types::GivenItem;
    let setting = setting.into();
    let Event::UserMessage {
        action: Some(action),
        ..
    } = event
    else {
        return false;
    };
    action
        .together_kind()
        .is_some_and(|kind| !kind.fits(setting))
        || (!setting.has_clothes() && is_about_clothes(action))
        || match action {
            UserAction::ToiletTogether => !setting.has_toilets(),
            UserAction::Give {
                item: GivenItem::Gun,
                ..
            } => !setting.has_firearms(),
            UserAction::Give {
                item: GivenItem::Knife,
                ..
            } => !setting.has_weapons(),
            UserAction::AskWear {
                style: Some(style), ..
            } => !setting.wears(*style),
            _ => false,
        }
}

/// The actions a world without clothes has no use for (spec 2026-12-09-
/// unclothed-world-battle-maidens-and-four-wear-styles-design.md §2.3): an
/// `ask_wear`, a `strip`, an `ask_strip`, a `gift` of clothing.
fn is_about_clothes(action: &UserAction) -> bool {
    matches!(
        action,
        UserAction::AskWear { .. }
            | UserAction::Strip
            | UserAction::AskStrip
            | UserAction::Gift {
                kind: crate::types::ItemKind::Clothing,
                ..
            }
    )
}

/// What the taste roll reads as her `naturism` (spec 2026-12-09-unclothed-
/// world-battle-maidens-and-four-wear-styles-design.md §2.4, §3.2; spec
/// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-
/// worlds-design.md §6.2): nothing in a world without clothes; `love` for a
/// neutral key in the battle maidens' world and in `body_cult`; the key
/// otherwise. Of several worlds, one without clothes comes first, then
/// either of those two among them (spec 2026-12-10-card-v1-7-composite-
/// worlds-world-system-follows-the-card-and-four-keys-design.md §2.2).
fn naturism_taste(persona: &crate::events::PersonaTraits) -> Option<crate::events::Taste> {
    use crate::events::{Setting, Taste};
    let worlds = persona.setting;
    let bare = worlds.contains(Setting::BattleMaidens) || worlds.contains(Setting::BodyCult);
    match persona.naturism {
        _ if !worlds.has_clothes() => None,
        Taste::Neutral if bare => Some(Taste::Love),
        taste => Some(taste),
    }
}

/// How often she still goes along with sex or water during her period, of
/// the times it would reach the judge (spec 2026-11-24-period-cycle-design.md
/// §8).
pub const PERIOD_ACCEPT: f64 = 1.0 / 3.0;

/// Whether her period refuses this turn's action before the judge (spec
/// 2026-11-24-period-cycle-design.md §8): a `sex_together`, or a together
/// action whose kind is wet (spec 2026-11-27-together-action-groups-
/// design.md §5.2), while `on_period`, with `roll` (uniform in [0, 1)) at or
/// above `PERIOD_ACCEPT`. Such a refusal drops no line.
pub fn period_refuses(event: &Event, on_period: bool, roll: f64) -> bool {
    on_period
        && roll >= PERIOD_ACCEPT
        && match event {
            Event::UserMessage {
                action: Some(a), ..
            } => {
                matches!(a, UserAction::SexTogether { .. })
                    || a.together_kind()
                        .is_some_and(crate::events::EventKind::is_wet)
            }
            _ => false,
        }
}

/// Whether this turn's status ask is ruled out before the judge (spec
/// 2026-11-23-affinity-50-design.md §6.5, §8): on a genome instance, a
/// `propose` from a status it is not put from (only `dating`, `fwb` and
/// `situationship` are); a `break_up` without a breakable status, and on a
/// BYOC instance always. A BYOC `propose` goes to the judge as before. Such
/// a refusal drops no line.
pub fn status_ruled_out(event: &Event, status: RelationshipStatus, genome: bool) -> bool {
    match event {
        Event::UserMessage {
            action: Some(UserAction::Propose),
            ..
        } => genome && !StatusAsk::Propose.asked_from(status),
        Event::UserMessage {
            action: Some(UserAction::BreakUp),
            ..
        } => !genome || !status.is_breakable(),
        _ => false,
    }
}

/// Whether this turn's `date` is ruled out before the judge (spec
/// 2026-11-12-activity-sub-session-design.md): she is out of reach, or the
/// date is a `mid` one and the bond is below tier 2. Not a roll: such an
/// invitation is always turned down.
pub fn date_ruled_out(event: &Event, bond_tier: u8, offline_now: bool) -> bool {
    match event {
        Event::UserMessage {
            action: Some(UserAction::Date { duration, .. }),
            ..
        } => offline_now || (*duration == DateDuration::Mid && bond_tier < 2),
        _ => false,
    }
}

/// The outfit the caller named for this turn, if any (spec
/// 2026-10-12-persona-items-and-gift-design.md §6.2).
fn named_outfit(event: &Event) -> Option<String> {
    match event {
        Event::UserMessage { outfit, .. } => outfit.clone(),
        _ => None,
    }
}

/// Core decision function.
///
/// Phase 2: rules only. Phase 6 adds the LLM fallback path.
pub fn decide(input: &DecisionInput) -> ActionPlan {
    // 0. A user action — always reply, never ghost: the persona answers an
    //     action, and with no judge to decide, it accepts (spec 2026-10-05 §4.3–4.4).
    if let Event::UserMessage {
        action: Some(_), ..
    } = &input.event
    {
        return ActionPlan {
            action_type: ActionType::ReplyText,
            reply_style: ReplyStyle::Neutral,
            affinity_deltas: predict_reply_deltas(input),
            energy_cost: ENERGY_COST_REPLY,
            context_hints: vec![],
            reply_mode: None,
            nudges: TurnNudges::default(),
            clothing: named_outfit(&input.event),
            image_caption: None,
            image_ref: ImageRef::Face,
            aspect_ratio: None,
            action_response: Some(ActionResponse::Accept),
            refusal_free: false,
        };
    }

    // 1. Ghost judgement (via existing ghost module)
    let ghost_signals = GhostSignals {
        message_count: input.signals.message_count,
        hours_since_last_ghost: input.signals.hours_since_last_ghost,
    };
    if ghost::decide(&input.affinity, ghost_signals) == GhostDecision::Ghost {
        return ActionPlan {
            action_type: ActionType::Ghost,
            reply_style: ReplyStyle::Cold,
            affinity_deltas: ghost_affinity_deltas(),
            energy_cost: ENERGY_COST_GHOST,
            context_hints: vec![],
            reply_mode: None,
            nudges: TurnNudges::default(),
            clothing: None,
            image_caption: None,
            image_ref: ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
    }

    // 2. Proactive trigger is passed through — Phase 6 defines full behaviour
    if matches!(input.event, Event::ProactiveTrigger) {
        return ActionPlan {
            action_type: ActionType::Proactive,
            reply_style: ReplyStyle::Neutral,
            affinity_deltas: AffinityDeltas::default(),
            energy_cost: ENERGY_COST_PROACTIVE,
            context_hints: vec![],
            reply_mode: None,
            nudges: TurnNudges::default(),
            clothing: None,
            image_caption: None,
            image_ref: ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
    }

    // 3. AppOpen: user just opened the app — route to Proactive path with no cost.
    // Handler / post-process decide whether to actually send anything.
    if matches!(input.event, Event::AppOpen) {
        return ActionPlan {
            action_type: ActionType::Proactive,
            reply_style: ReplyStyle::Neutral,
            affinity_deltas: AffinityDeltas::default(),
            energy_cost: ENERGY_COST_APP_OPEN,
            context_hints: vec![],
            reply_mode: None,
            nudges: TurnNudges::default(),
            clothing: None,
            image_caption: None,
            image_ref: ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
    }

    // 4. Regular reply
    ActionPlan {
        action_type: ActionType::ReplyText,
        reply_style: ReplyStyle::Neutral,
        affinity_deltas: predict_reply_deltas(input),
        energy_cost: ENERGY_COST_REPLY,
        context_hints: vec![],
        reply_mode: None,
        nudges: TurnNudges::default(),
        clothing: named_outfit(&input.event),
        image_caption: None,
        image_ref: ImageRef::Face,
        aspect_ratio: None,
        action_response: None,
        refusal_free: false,
    }
}

/// Build the `ActionPlan` for an LLM-chosen action, reusing the rule heuristic
/// and energy constants internally. Per action:
///   ReplyText / ReplyImage / ReplyTextImage → Neutral, predict_reply_deltas,
///                                              ENERGY_COST_REPLY, context_hints = hints,
///                                              reply_mode kept (ReplyImage drops it); clothing kept, a named outfit wins
///   Ghost                                   → Cold, ghost_affinity_deltas,
///                                              ENERGY_COST_GHOST, hints discarded, mode discarded
///   ProductQa                               → Neutral, all-zero deltas, zero energy,
///                                              hints/mode dropped (out-of-character aside)
///   action_response is settled on the reply arms (settle_action_response) and None on Ghost / ProductQa
///   Proactive                               → unreachable! (comes only from decide)
#[allow(clippy::too_many_arguments)]
pub fn plan_for(
    input: &DecisionInput,
    action: ActionType,
    hints: Vec<String>,
    reply_mode: Option<ReplyMode>,
    clothing: Option<String>,
    image_ref: ImageRef,
    aspect_ratio: Option<String>,
    action_response: Option<ActionResponse>,
) -> ActionPlan {
    match action {
        ActionType::ReplyText | ActionType::ReplyImage | ActionType::ReplyTextImage => ActionPlan {
            action_type: action,
            reply_style: ReplyStyle::Neutral,
            affinity_deltas: predict_reply_deltas(input),
            energy_cost: ENERGY_COST_REPLY,
            context_hints: hints,
            // Mode only makes sense where there is text to deliver; a bare
            // image turn drops it (clothing, unlike mode, is kept: the picture wears it).
            reply_mode: if matches!(action, ActionType::ReplyImage) {
                None
            } else {
                reply_mode
            },
            nudges: TurnNudges::default(),
            // A named outfit wins; a bare image turn keeps it, since the
            // composer dresses the picture with it.
            clothing: named_outfit(&input.event).or(clothing),
            image_caption: None,
            image_ref,
            aspect_ratio,
            action_response: settle_action_response(&input.event, action_response),
            refusal_free: false,
        },
        ActionType::Ghost => ActionPlan {
            action_type: ActionType::Ghost,
            reply_style: ReplyStyle::Cold,
            affinity_deltas: ghost_affinity_deltas(),
            energy_cost: ENERGY_COST_GHOST,
            context_hints: vec![],
            reply_mode: None,
            nudges: TurnNudges::default(),
            clothing: None,
            image_caption: None,
            image_ref: ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        },
        ActionType::ProductQa => ActionPlan {
            action_type: ActionType::ProductQa,
            reply_style: ReplyStyle::Neutral,
            // Out-of-character aside: no relationship movement, no energy,
            // no persona-prompt inputs (hints/mode are dropped — there is no
            // companion prompt to fold them into).
            affinity_deltas: AffinityDeltas::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: TurnNudges::default(),
            clothing: None,
            image_caption: None,
            image_ref: ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        },
        ActionType::Proactive => {
            unreachable!("plan_for is never called with Proactive; it comes only from pde::decide")
        }
    }
}

/// Predict affinity delta sign based on user message length / signals.
/// Conservative: small positive/negative heuristics only. Full evaluation
/// remains deterministic so no LLM JSON parsing is needed here.
/// As of 4.0 patience is judge-owned and derived (`refresh_endpoints`), so no
/// rule delta touches it: the stale rule is absorbed by the endpoint time
/// decay, and the message-length nudges were noise-level.
fn predict_reply_deltas(input: &DecisionInput) -> AffinityDeltas {
    let mut d = AffinityDeltas::default();

    if let Event::UserMessage { content, .. } = &input.event {
        let chars = content.chars().count();
        // Long, thoughtful user message — small intrigue bump
        if chars >= LONG_MSG_CHARS {
            d.intrigue += INTRIGUE_LONG_BUMP;
        }
    }

    // Time gap large — tension bump
    if input.signals.hours_since_last_message > STALE_HOURS {
        d.tension += TENSION_STALE_BUMP;
    }

    d
}

fn ghost_affinity_deltas() -> AffinityDeltas {
    AffinityDeltas {
        tension: GHOST_DELTA_TENSION,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::affinity::Affinity;
    use crate::persona::{CompanionPersona, PersonaGenome, PersonaInstance};
    use crate::types::ConversationSignals;
    use chrono::Utc;
    use uuid::Uuid;

    fn base_persona() -> CompanionPersona {
        let iid = Uuid::new_v4();
        let gid = Uuid::new_v4();
        let oid = Uuid::new_v4();
        CompanionPersona {
            instance_id: iid,
            genome: PersonaGenome {
                id: Some(gid),
                name: "Mia".into(),
                system_prompt: "You are Mia.".into(),
                tip_personality: Some("normal".into()),
                art_metadata: serde_json::json!({}),
            },
            instance: PersonaInstance {
                id: iid,
                genome_id: Some(gid),
                owner_uid: oid,
                status: "active".into(),
            },
            items: vec![],
        }
    }

    fn base_affinity() -> Affinity {
        let now = Utc::now();
        Affinity {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            instance_id: Uuid::new_v4(),
            warmth: 0.4,
            trust: 0.3,
            intrigue: 0.5,
            intimacy: 0.2,
            patience: 0.5,
            tension: 0.1,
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

    fn base_signals() -> ConversationSignals {
        ConversationSignals {
            message_count: 20,
            hours_since_last_message: 1.0,
            ghost_streak: 0,
            hours_since_last_ghost: Some(10.0),
        }
    }

    fn user_msg(content: &str) -> Event {
        Event::UserMessage {
            content: content.into(),
            message_id: Uuid::new_v4(),
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        }
    }

    #[test]
    fn test_ghost_threshold_triggers_ghost_action() {
        let mut affinity = base_affinity();
        affinity.intrigue = 0.05;
        affinity.patience = 0.05;
        affinity.tension = 0.5;

        let input = DecisionInput {
            event: user_msg("."),
            affinity,
            persona: base_persona(),
            signals: base_signals(),
        };
        let plan = decide(&input);
        assert_eq!(plan.action_type, ActionType::Ghost);
    }

    #[test]
    fn test_new_relationship_never_ghosts() {
        let mut affinity = base_affinity();
        affinity.intrigue = 0.05;
        affinity.patience = 0.05;
        affinity.tension = 0.5;

        let mut signals = base_signals();
        signals.message_count = 3; // within protection window

        let input = DecisionInput {
            event: user_msg("hello"),
            affinity,
            persona: base_persona(),
            signals,
        };
        let plan = decide(&input);
        assert_eq!(plan.action_type, ActionType::ReplyText);
    }

    #[test]
    fn test_long_message_predicts_positive_intrigue() {
        let input = DecisionInput {
            event: user_msg(&"deep content".repeat(10)),
            affinity: base_affinity(),
            persona: base_persona(),
            signals: base_signals(),
        };
        let plan = decide(&input);
        assert!(plan.affinity_deltas.intrigue > 0.0);
    }

    #[test]
    fn test_long_absence_bumps_tension_not_patience() {
        // 4.0: patience is judge-owned and derived; the stale rule only nudges
        // tension now (absence cooling lives in the endpoint time decay).
        let mut signals = base_signals();
        signals.hours_since_last_message = 48.0;

        let input = DecisionInput {
            event: user_msg("hey"),
            affinity: base_affinity(),
            persona: base_persona(),
            signals,
        };
        let plan = decide(&input);
        assert!(plan.affinity_deltas.tension > 0.0);
        assert_eq!(plan.affinity_deltas.patience, 0.0);
    }

    #[test]
    fn test_app_open_does_not_reply_and_has_zero_cost() {
        let input = DecisionInput {
            event: Event::AppOpen,
            affinity: base_affinity(),
            persona: base_persona(),
            signals: base_signals(),
        };
        let plan = decide(&input);
        assert_eq!(plan.action_type, ActionType::Proactive);
        assert_eq!(plan.energy_cost, 0.0);
    }

    #[test]
    fn test_rule_deltas_never_touch_patience() {
        // Even the old worst case (one-word message after a long gap) leaves
        // patience alone — no rule path writes it any more.
        let mut signals = base_signals();
        signals.hours_since_last_message = 48.0;
        let input = DecisionInput {
            event: user_msg("k"),
            affinity: base_affinity(),
            persona: base_persona(),
            signals,
        };
        let plan = decide(&input);
        assert_eq!(plan.affinity_deltas.patience, 0.0);
    }

    fn test_decision_input() -> DecisionInput {
        DecisionInput {
            event: user_msg("hello"),
            affinity: base_affinity(),
            persona: base_persona(),
            signals: base_signals(),
        }
    }

    #[test]
    fn plan_for_reply_text_is_neutral_with_hints() {
        let input = test_decision_input();
        let plan = plan_for(
            &input,
            ActionType::ReplyText,
            vec!["有点开心".into()],
            None,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(plan.action_type, ActionType::ReplyText);
        assert_eq!(plan.reply_style, ReplyStyle::Neutral);
        assert_eq!(plan.context_hints, vec!["有点开心".to_string()]);
        assert_eq!(plan.energy_cost, ENERGY_COST_REPLY);
    }

    #[test]
    fn plan_for_ghost_is_cold_and_drops_hints() {
        let input = test_decision_input();
        let plan = plan_for(
            &input,
            ActionType::Ghost,
            vec!["想躲".into()],
            None,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(plan.action_type, ActionType::Ghost);
        assert_eq!(plan.reply_style, ReplyStyle::Cold);
        assert!(plan.context_hints.is_empty());
        assert_eq!(plan.energy_cost, ENERGY_COST_GHOST);
    }

    #[test]
    fn plan_for_threads_image_prompt() {
        let input = test_decision_input();
        let plan = plan_for(
            &input,
            ActionType::ReplyTextImage,
            vec![],
            None,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(plan.action_type, ActionType::ReplyTextImage);
        assert_eq!(
            plan.image_caption, None,
            "no caption exists at decision time — the composer has not run"
        );

        let ghost = plan_for(
            &input,
            ActionType::Ghost,
            vec![],
            None,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(ghost.image_caption, None, "ghost carries no image prompt");
    }

    #[test]
    fn plan_for_threads_image_ref_and_aspect() {
        let input = test_decision_input(); // reuse the helper the sibling plan_for tests use
        let plan = plan_for(
            &input,
            ActionType::ReplyImage,
            vec![],
            None,
            None,
            ImageRef::Previous,
            Some("9:16".into()),
            None,
        );
        assert_eq!(plan.image_ref, ImageRef::Previous);
        assert_eq!(plan.aspect_ratio.as_deref(), Some("9:16"));

        // ghost discards image fields → defaults
        let ghost = plan_for(
            &input,
            ActionType::Ghost,
            vec![],
            None,
            None,
            ImageRef::Previous,
            Some("9:16".into()),
            None,
        );
        assert_eq!(ghost.image_ref, ImageRef::Face);
        assert_eq!(ghost.aspect_ratio, None);
    }

    #[test]
    fn plan_for_keeps_mode_for_text_bearing_drops_for_image_and_ghost() {
        let input = test_decision_input();
        let mode = Some(ReplyMode::Listen);

        let text = plan_for(
            &input,
            ActionType::ReplyText,
            vec![],
            mode,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(text.reply_mode, Some(ReplyMode::Listen));

        let text_image = plan_for(
            &input,
            ActionType::ReplyTextImage,
            vec![],
            mode,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(text_image.reply_mode, Some(ReplyMode::Listen));

        let image_only = plan_for(
            &input,
            ActionType::ReplyImage,
            vec![],
            mode,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(
            image_only.reply_mode, None,
            "bare image turn drops the mode"
        );

        let ghost = plan_for(
            &input,
            ActionType::Ghost,
            vec![],
            mode,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(ghost.reply_mode, None, "ghost carries no mode");

        let qa = plan_for(
            &input,
            ActionType::ProductQa,
            vec![],
            mode,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(qa.reply_mode, None, "product_qa carries no mode");
    }

    #[test]
    fn plans_start_with_default_nudges() {
        let input = test_decision_input();
        let plan = plan_for(
            &input,
            ActionType::ReplyText,
            vec![],
            None,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(
            plan.nudges,
            TurnNudges::default(),
            "roll happens in the stream, not here"
        );
        assert_eq!(decide(&input).nudges, TurnNudges::default());
        assert_eq!(decide(&input).reply_mode, None);
    }

    #[test]
    fn plan_for_keeps_clothing_for_text_bearing_drops_elsewhere() {
        let input = test_decision_input(); // the module's existing DecisionInput helper
        let clothing = Some("米色针织开衫和短裤".to_string());

        let text = plan_for(
            &input,
            ActionType::ReplyText,
            vec![],
            None,
            clothing.clone(),
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(text.clothing.as_deref(), Some("米色针织开衫和短裤"));

        let text_image = plan_for(
            &input,
            ActionType::ReplyTextImage,
            vec![],
            None,
            clothing.clone(),
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(text_image.clothing.as_deref(), Some("米色针织开衫和短裤"));

        let image_only = plan_for(
            &input,
            ActionType::ReplyImage,
            vec![],
            None,
            clothing.clone(),
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(
            image_only.clothing.as_deref(),
            Some("米色针织开衫和短裤"),
            "the composer dresses a bare image turn (spec 2026-10-12 §6.2)"
        );

        let ghost = plan_for(
            &input,
            ActionType::Ghost,
            vec![],
            None,
            clothing.clone(),
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(ghost.clothing, None, "ghost discards clothing like tone");

        let qa = plan_for(
            &input,
            ActionType::ProductQa,
            vec![],
            None,
            clothing,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(qa.clothing, None, "product_qa is an out-of-character aside");

        // Rule engine never dresses the character.
        assert_eq!(decide(&input).clothing, None);
    }

    #[test]
    fn plan_for_product_qa_is_inert_out_of_character_plan() {
        let input = test_decision_input(); // the module's existing DecisionInput helper
        let plan = plan_for(
            &input,
            ActionType::ProductQa,
            vec!["ignored".into()],
            None,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(plan.action_type, ActionType::ProductQa);
        assert_eq!(plan.reply_style, ReplyStyle::Neutral);
        // zero deltas — a product answer moves no relationship axis
        assert_eq!(plan.affinity_deltas.warmth, 0.0);
        assert_eq!(plan.affinity_deltas.trust, 0.0);
        assert_eq!(plan.affinity_deltas.intrigue, 0.0);
        assert_eq!(plan.affinity_deltas.intimacy, 0.0);
        assert_eq!(plan.affinity_deltas.patience, 0.0);
        assert_eq!(plan.affinity_deltas.tension, 0.0);
        assert_eq!(plan.energy_cost, 0.0);
        assert!(plan.context_hints.is_empty()); // hints/mode dropped — no persona prompt
        assert!(plan.reply_mode.is_none());
        assert!(!ActionType::ProductQa.is_text_reply());
    }

    fn action_msg(action: crate::types::UserAction) -> Event {
        Event::UserMessage {
            content: String::new(),
            message_id: Uuid::new_v4(),
            prompt_traits: Vec::new(),
            audit: None,
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: Some(action),
            outfit: None,
            fkk: false,
        }
    }

    /// A persona with these habits and nothing else set.
    fn with_habits(habits: crate::needs::Habits) -> crate::events::PersonaTraits {
        crate::events::PersonaTraits {
            habits,
            ..Default::default()
        }
    }

    fn with_outfit(mut event: Event, outfit: &str) -> Event {
        if let Event::UserMessage { outfit: o, .. } = &mut event {
            *o = Some(outfit.into());
        }
        event
    }

    #[test]
    fn a_named_outfit_wins_over_the_judge_on_every_reply_plan() {
        let input = DecisionInput {
            event: with_outfit(user_msg("hi"), "红色旗袍"),
            affinity: base_affinity(),
            persona: base_persona(),
            signals: base_signals(),
        };
        for action in [
            ActionType::ReplyText,
            ActionType::ReplyTextImage,
            ActionType::ReplyImage,
        ] {
            let plan = plan_for(
                &input,
                action,
                vec![],
                None,
                Some("运动服".into()),
                ImageRef::Face,
                None,
                None,
            );
            assert_eq!(plan.clothing.as_deref(), Some("红色旗袍"), "{action:?}");
        }
        let ghost = plan_for(
            &input,
            ActionType::Ghost,
            vec![],
            None,
            None,
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(ghost.clothing, None, "a ghost has nobody to dress");
        assert_eq!(
            decide(&input).clothing.as_deref(),
            Some("红色旗袍"),
            "the rule PDE wears it too"
        );
    }

    #[test]
    fn decide_dresses_an_action_turn_in_the_named_outfit() {
        let input = DecisionInput {
            event: with_outfit(action_msg(crate::types::UserAction::Hug), "红色旗袍"),
            affinity: base_affinity(),
            persona: base_persona(),
            signals: base_signals(),
        };
        assert_eq!(decide(&input).clothing.as_deref(), Some("红色旗袍"));
    }

    #[test]
    fn a_bare_image_turn_keeps_clothing_but_still_drops_the_reply_mode() {
        let input = test_decision_input();
        let plan = plan_for(
            &input,
            ActionType::ReplyImage,
            vec![],
            Some(crate::types::ReplyMode::Ask),
            Some("运动服".into()),
            ImageRef::Face,
            None,
            None,
        );
        assert_eq!(plan.clothing.as_deref(), Some("运动服"));
        assert_eq!(plan.reply_mode, None);
    }

    #[test]
    fn decide_on_an_action_turn_replies_and_accepts_even_when_ghost_signals_present() {
        use crate::types::{ActionResponse, UserAction};
        // Same affinity that drives test_ghost_threshold_triggers_ghost_action.
        let mut affinity = base_affinity();
        affinity.intrigue = 0.05;
        affinity.patience = 0.05;
        affinity.tension = 0.5;
        let input = DecisionInput {
            event: action_msg(UserAction::Kiss),
            affinity,
            persona: base_persona(),
            signals: base_signals(),
        };
        let plan = decide(&input);
        assert_eq!(plan.action_type, ActionType::ReplyText);
        assert_eq!(plan.action_response, Some(ActionResponse::Accept));
    }

    #[test]
    fn decide_without_an_action_carries_no_response() {
        let input = DecisionInput {
            event: user_msg("hi"),
            affinity: base_affinity(),
            persona: base_persona(),
            signals: base_signals(),
        };
        assert_eq!(decide(&input).action_response, None);
    }

    #[test]
    fn plan_for_settles_the_response_on_action_turns_only() {
        use crate::types::{ActionResponse, UserAction};
        let with_action = DecisionInput {
            event: action_msg(UserAction::Hug),
            affinity: base_affinity(),
            persona: base_persona(),
            signals: base_signals(),
        };
        let text = |input: &DecisionInput, r| {
            plan_for(
                input,
                ActionType::ReplyText,
                vec![],
                None,
                None,
                ImageRef::Face,
                None,
                r,
            )
        };
        assert_eq!(
            text(&with_action, Some(ActionResponse::Refuse)).action_response,
            Some(ActionResponse::Refuse)
        );
        assert_eq!(
            text(&with_action, None).action_response,
            Some(ActionResponse::Accept),
            "a judge that abstained falls back to accept"
        );
        let plain = DecisionInput {
            event: user_msg("hi"),
            ..with_action.clone()
        };
        assert_eq!(
            text(&plain, Some(ActionResponse::Refuse)).action_response,
            None,
            "a stray verdict on a turn without an action is ignored"
        );
        // A forced image-only reply still answers the action.
        let image = plan_for(
            &with_action,
            ActionType::ReplyImage,
            vec![],
            None,
            None,
            ImageRef::Face,
            None,
            Some(ActionResponse::Refuse),
        );
        assert_eq!(image.action_response, Some(ActionResponse::Refuse));
    }

    /// A strip is ruled out before the judge for a pair whose scopes are not
    /// romance-compatible (spec 2026-11-08-strip-and-world-setting-design.md
    /// §2.1).
    #[test]
    fn strip_needs_a_compatible_pair() {
        use crate::scope::{AffinityScope, MemoryScope};
        let strip = action_msg(UserAction::Strip);
        assert!(
            romance_ruled_out(&strip, 0.0),
            "engine defaults are not compatible"
        );
        let mut romantic = strip.clone();
        if let Event::UserMessage {
            memory_scope,
            affinity_scope,
            ..
        } = &mut romantic
        {
            *memory_scope = MemoryScope::Full;
            *affinity_scope = AffinityScope::full();
        }
        assert!(!romance_ruled_out(&romantic, 0.0));
        let mut neutral_fallback = strip.clone();
        if let Event::UserMessage {
            memory_scope,
            affinity_scope,
            ..
        } = &mut neutral_fallback
        {
            *memory_scope = MemoryScope::NeutralOnly;
            *affinity_scope = AffinityScope::full();
        }
        assert!(!romance_ruled_out(&neutral_fallback, 0.0));
        assert!(!romance_ruled_out(&action_msg(UserAction::Kiss), 0.0));
        assert!(!romance_ruled_out(&user_msg("hi"), 0.0));
    }

    /// No naturism action but a body wash and a hot tub is ruled out before
    /// the judge for romance compatibility: a shower, a bath and a sauna reach
    /// the judge on any scopes (spec 2026-11-27-together-action-groups-
    /// design.md §5.1).
    #[test]
    fn a_shower_or_a_bath_together_reaches_the_judge_on_any_scopes() {
        use crate::scope::{AffinityScope, MemoryScope};
        let scoped = |a: UserAction, memory: MemoryScope, affinity: AffinityScope| {
            let mut e = action_msg(a);
            if let Event::UserMessage {
                memory_scope,
                affinity_scope,
                ..
            } = &mut e
            {
                *memory_scope = memory;
                *affinity_scope = affinity;
            }
            e
        };
        let scopes = [
            (MemoryScope::default(), AffinityScope::default(), false),
            (MemoryScope::Full, AffinityScope::full(), true),
            (MemoryScope::NeutralOnly, AffinityScope::full(), true),
        ];
        for a in [UserAction::ShowerTogether, UserAction::BathTogether] {
            for (memory, affinity, _) in scopes {
                assert!(
                    !together_ruled_out(&scoped(a.clone(), memory, affinity), false, 0.0),
                    "{a:?} {memory:?} {affinity:?}"
                );
            }
        }
        for (memory, affinity, _) in scopes {
            assert!(!together_ruled_out(
                &scoped(UserAction::SaunaTogether, memory, affinity),
                false,
                0.0
            ));
        }
        assert!(!together_ruled_out(
            &action_msg(UserAction::Strip),
            false,
            0.0
        ));
        assert!(!together_ruled_out(
            &action_msg(UserAction::Kiss),
            false,
            0.0
        ));
        assert!(!together_ruled_out(&user_msg("hi"), false, 0.0));
    }

    /// A machine never goes to the toilet, and these naturism actions are not
    /// refused before the judge for romance compatibility (spec 2026-11-27-
    /// together-action-groups-design.md §5.1); the gate of `sex_together` and
    /// that of a body wash and a hot tub are tested on their own.
    #[test]
    fn only_a_machines_toilet_is_ruled_out() {
        use crate::scope::{AffinityScope, MemoryScope};
        let scoped = |a: UserAction, compatible: bool| {
            let mut e = action_msg(a);
            if let Event::UserMessage {
                memory_scope,
                affinity_scope,
                ..
            } = &mut e
            {
                if compatible {
                    *memory_scope = MemoryScope::Full;
                    *affinity_scope = AffinityScope::full();
                } else {
                    *memory_scope = MemoryScope::default();
                    *affinity_scope = AffinityScope::default();
                }
            }
            e
        };
        for a in [
            UserAction::ShowerTogether,
            UserAction::BathTogether,
            UserAction::StreakTogether,
            UserAction::SkinnyDipTogether,
            UserAction::RideHorseNakedTogether,
            UserAction::YogaNakedTogether,
            UserAction::HikeNakedTogether,
            UserAction::HotSpringNakedTogether,
        ] {
            for compatible in [false, true] {
                for machine in [false, true] {
                    assert!(
                        !together_ruled_out(&scoped(a.clone(), compatible), machine, 0.0),
                        "{a:?} compatible {compatible} machine {machine}"
                    );
                }
            }
        }
        for compatible in [false, true] {
            let toilet = scoped(UserAction::ToiletTogether, compatible);
            assert!(together_ruled_out(&toilet, true, 0.0));
            assert!(!together_ruled_out(&toilet, false, 0.0));
        }
        for a in [
            UserAction::SaunaTogether,
            UserAction::FallAsleepTogether,
            UserAction::WalkTogether,
            UserAction::JogTogether,
            UserAction::YogaTogether,
            UserAction::StargazeTogether,
            UserAction::RideHorseTogether,
            UserAction::SmokeTogether,
            UserAction::SmokeWeedTogether,
            UserAction::DrinkTogether,
            UserAction::Propose,
        ] {
            for compatible in [false, true] {
                assert!(
                    !together_ruled_out(&scoped(a.clone(), compatible), true, 0.0),
                    "{a:?}"
                );
            }
        }
    }

    #[test]
    fn date_gate_by_duration_bond_and_offline() {
        use crate::types::DateDuration;
        let date = |duration| {
            action_msg(UserAction::Date {
                duration,
                place: "海边".into(),
                content: "看海".into(),
            })
        };
        let short = date(DateDuration::Short);
        assert!(!date_ruled_out(&short, 1, false));
        assert!(date_ruled_out(&short, 1, true));
        let mid = date(DateDuration::Mid);
        assert!(date_ruled_out(&mid, 1, false));
        assert!(!date_ruled_out(&mid, 2, false));
        assert!(date_ruled_out(&mid, 5, true));
        let kiss = action_msg(UserAction::Kiss);
        for tier in 0..=5 {
            for offline in [false, true] {
                assert!(!date_ruled_out(&kiss, tier, offline));
            }
        }
        assert!(!date_ruled_out(&user_msg("hi"), 1, true));
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §5: a
    /// habit action is rolled as a give of its item is, and only when the
    /// persona's key is explicitly `false`.
    #[test]
    fn a_habit_action_is_rolled_as_a_give_of_its_item() {
        use crate::needs::Habits;
        for (a, habits) in [
            (
                UserAction::SmokeTogether,
                Habits {
                    smoking: Some(false),
                    ..Default::default()
                },
            ),
            (
                UserAction::SmokeWeedTogether,
                Habits {
                    drug: Some(false),
                    ..Default::default()
                },
            ),
            (
                UserAction::DrinkTogether,
                Habits {
                    alcoholic: Some(false),
                    ..Default::default()
                },
            ),
        ] {
            let e = action_msg(a.clone());
            assert!(
                !refuses_give(&e, &with_habits(habits), UNUSED_SUBSTANCE_ACCEPT - 1e-9),
                "{a:?}"
            );
            assert!(
                refuses_give(&e, &with_habits(habits), UNUSED_SUBSTANCE_ACCEPT),
                "{a:?}"
            );
            assert!(refuses_give(&e, &with_habits(habits), 0.99), "{a:?}");
            // An unset key never rolls.
            assert!(
                !refuses_give(&e, &with_habits(Habits::default()), 0.99),
                "{a:?}"
            );
        }
        let all_true = Habits {
            smoking: Some(true),
            alcoholic: Some(true),
            drug: Some(true),
            ..Default::default()
        };
        let all_false = Habits {
            smoking: Some(false),
            alcoholic: Some(false),
            drug: Some(false),
            coffee: Some(false),
            gluttony: Some(false),
            ..Habits::default()
        };
        for a in [
            UserAction::SmokeTogether,
            UserAction::SmokeWeedTogether,
            UserAction::DrinkTogether,
        ] {
            assert!(
                !refuses_give(&action_msg(a.clone()), &with_habits(all_true), 0.99),
                "{a:?}"
            );
        }
        // Not a habit action: never rolled, whatever she does not use.
        for a in [
            UserAction::WalkTogether,
            UserAction::sex_together(),
            UserAction::Propose,
        ] {
            assert!(
                !refuses_give(&action_msg(a.clone()), &with_habits(all_false), 0.99),
                "{a:?}"
            );
        }
    }

    /// Spec 2026-11-23-hot-spring-fight-challenge-bet-design.md §4.
    #[test]
    fn a_fight_together_needs_a_fantasy_world() {
        use crate::events::Setting;
        let fight = action_msg(UserAction::FightTogether);
        assert!(world_ruled_out(&fight, Setting::Modern));
        assert!(world_ruled_out(&fight, Setting::default()));
        assert!(!world_ruled_out(&fight, Setting::Fantasy));
        for a in [
            UserAction::HotSpringTogether,
            UserAction::Challenge,
            UserAction::Bet,
            UserAction::SaunaTogether,
        ] {
            assert!(
                !world_ruled_out(&action_msg(a.clone()), Setting::Modern),
                "{a:?}"
            );
        }
        assert!(!world_ruled_out(&user_msg("hi"), Setting::Modern));
    }

    /// Spec 2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-
    /// design.md §2.3.
    #[test]
    fn a_world_without_clothes_rules_out_the_clothing_actions() {
        use crate::events::Setting;
        use crate::types::{GivenItem, ItemKind, WearStyle};
        let mut clothing: Vec<UserAction> = WearStyle::ALL
            .into_iter()
            .map(|style| UserAction::AskWear {
                style: Some(style),
                name: Some("x".into()),
            })
            .collect();
        clothing.extend([
            UserAction::AskWear {
                style: None,
                name: None,
            },
            UserAction::Strip,
            UserAction::AskStrip,
            UserAction::Gift {
                kind: ItemKind::Clothing,
                name: "红色旗袍".into(),
            },
        ]);
        let other = [
            UserAction::Gift {
                kind: ItemKind::Item,
                name: "摩托车".into(),
            },
            UserAction::Give {
                item: GivenItem::Book,
                name: None,
                quantity: 1,
            },
            UserAction::Kiss,
            UserAction::WalkTogether,
        ];
        for a in &clothing {
            assert!(
                world_ruled_out(&action_msg(a.clone()), Setting::Unclothed),
                "{a:?}"
            );
            for s in [Setting::Modern, Setting::BattleMaidens, Setting::Fantasy] {
                assert!(!world_ruled_out(&action_msg(a.clone()), s), "{a:?} {s:?}");
            }
        }
        for a in &other {
            for s in [Setting::Unclothed, Setting::Modern, Setting::BattleMaidens] {
                assert!(!world_ruled_out(&action_msg(a.clone()), s), "{a:?} {s:?}");
            }
        }
    }

    /// Spec 2026-12-11-ask-wear-accessory-four-worlds-removed-and-card-v1-7-1-
    /// design.md §4.2: no world refuses an accessory, a world without clothes
    /// or one that rules out kinds of clothes included, and no taste rolls it.
    #[test]
    fn an_accessory_is_not_about_clothes() {
        use crate::events::{PersonaTraits, Setting, Taste};
        use crate::types::Accessory;
        for accessory in Accessory::ALL {
            let a = action_msg(UserAction::AskWearAccessory { accessory });
            for s in [
                Setting::Unclothed,
                Setting::NoUnderwear,
                Setting::NoOuterwear,
                Setting::LeafClothes,
                Setting::Modern,
            ] {
                assert!(!world_ruled_out(&a, s), "{accessory:?} {s:?}");
            }
            // A dislike refuses on a high roll and a love accepts on a low
            // one, so both ends are rolled for each.
            for taste in [Taste::Dislike, Taste::Love] {
                let p = PersonaTraits {
                    naturism: taste,
                    risky: taste,
                    ..Default::default()
                };
                for roll in [0.0, 0.99] {
                    assert_eq!(
                        taste_roll(&a, &p, 0.0, roll),
                        None,
                        "{accessory:?} {taste:?} {roll}"
                    );
                }
            }
        }
    }

    /// Spec 2026-12-21-together-actions-on-a-vehicle-design.md §4.
    #[test]
    fn a_together_action_is_ruled_out_on_a_vehicle() {
        use crate::events::EventKind;
        let sex: UserAction =
            serde_json::from_value(serde_json::json!({"type": "sex_together"})).unwrap();
        let custom = UserAction::CustomTogether {
            text: "看窗外的云".into(),
        };
        let refused = [
            UserAction::ViewHouseTogether,
            UserAction::WalkTogether,
            UserAction::ShowerTogether,
            UserAction::FallAsleepTogether,
            UserAction::DrinkTogether,
        ];
        let never = [sex, custom, UserAction::Hug, UserAction::Photo];
        for vehicle in EventKind::VEHICLES {
            for a in &refused {
                assert!(
                    vehicle_ruled_out(&action_msg(a.clone()), Some(vehicle)),
                    "{a:?} on {vehicle:?}"
                );
            }
            for a in &never {
                assert!(
                    !vehicle_ruled_out(&action_msg(a.clone()), Some(vehicle)),
                    "{a:?} on {vehicle:?}"
                );
            }
        }
        // Off a vehicle nothing is ruled out here: on her way, on the road,
        // in any other incident, or in none.
        for foreground in [
            Some(EventKind::OnTheWay),
            Some(EventKind::OnTheRoad),
            Some(EventKind::Reading),
            None,
        ] {
            for a in &refused {
                assert!(
                    !vehicle_ruled_out(&action_msg(a.clone()), foreground),
                    "{a:?} {foreground:?}"
                );
            }
        }
    }

    /// §2.4: no naturism roll in a world without clothes.
    #[test]
    fn no_naturism_roll_in_a_world_without_clothes() {
        use crate::events::{PersonaTraits, Setting, Taste};
        let dip = action_msg(UserAction::SkinnyDipTogether);
        for naturism in [Taste::Love, Taste::Dislike] {
            let p = PersonaTraits {
                setting: Setting::Unclothed.into(),
                naturism,
                ..Default::default()
            };
            for roll in [0.0, 0.99] {
                assert_eq!(taste_roll(&dip, &p, 0.0, roll), None, "{naturism:?} {roll}");
            }
        }
    }

    /// §3.2: in the battle maidens' world a neutral or absent `naturism`
    /// reads as `love`; `dislike` stays; the fears still lower it.
    #[test]
    fn battle_maidens_take_to_the_naturism_group() {
        use crate::events::{PersonaTraits, Setting, Taste};
        use crate::types::WearStyle;
        let (yes, no) = (Some(ActionResponse::Accept), Some(ActionResponse::Refuse));
        let maiden = |naturism| PersonaTraits {
            setting: Setting::BattleMaidens.into(),
            naturism,
            ..Default::default()
        };
        let dip = action_msg(UserAction::SkinnyDipTogether);
        assert_eq!(taste_roll(&dip, &maiden(Taste::Neutral), 0.0, 0.0), yes);
        assert_eq!(taste_roll(&dip, &maiden(Taste::Neutral), 0.0, 0.99), None);
        assert_eq!(
            taste_roll(
                &dip,
                &PersonaTraits {
                    setting: Setting::BattleMaidens.into(),
                    ..Default::default()
                },
                0.0,
                0.0
            ),
            yes
        );
        assert_eq!(taste_roll(&dip, &maiden(Taste::Dislike), 0.0, 0.99), no);
        assert_eq!(taste_roll(&dip, &maiden(Taste::Love), 0.0, 0.0), yes);
        let underwear = action_msg(UserAction::AskWear {
            style: Some(WearStyle::Underwear),
            name: None,
        });
        assert_eq!(
            taste_roll(&underwear, &maiden(Taste::Neutral), 0.0, 0.0),
            yes
        );
        let leaf = action_msg(UserAction::AskWear {
            style: Some(WearStyle::Leaf),
            name: None,
        });
        assert_eq!(taste_roll(&leaf, &maiden(Taste::Neutral), 0.0, 0.0), yes);
        for roll in [0.0, 0.99] {
            assert_eq!(
                taste_roll(&leaf, &PersonaTraits::default(), 0.0, roll),
                None
            );
        }
        // `fear_heat` lowers love to neutral: no roll.
        let spring = action_msg(UserAction::HotSpringNakedTogether);
        let hot = PersonaTraits {
            fear_heat: true,
            ..maiden(Taste::Neutral)
        };
        for roll in [0.0, 0.99] {
            assert_eq!(taste_roll(&spring, &hot, 0.0, roll), None, "{roll}");
        }
        // In `modern` a neutral key makes no roll, as before.
        let modern = PersonaTraits::default();
        for e in [&dip, &underwear] {
            for roll in [0.0, 0.99] {
                assert_eq!(taste_roll(e, &modern, 0.0, roll), None);
            }
        }
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §5.5.
    #[test]
    fn the_underwear_key_reads_an_ask_wear_of_underwear_and_lingerie() {
        use crate::events::{PersonaTraits, Taste};
        use crate::types::WearStyle;
        let ask = |style| {
            action_msg(UserAction::AskWear {
                style: Some(style),
                name: None,
            })
        };
        let with = |underwear, naturism| PersonaTraits {
            underwear,
            naturism,
            ..Default::default()
        };
        let (yes, no) = (Some(ActionResponse::Accept), Some(ActionResponse::Refuse));
        let underwear = ask(WearStyle::Underwear);
        let lingerie = ask(WearStyle::Lingerie);
        // `love` and `dislike` decide both styles, ahead of `naturism`.
        for e in [&underwear, &lingerie] {
            assert_eq!(
                taste_roll(e, &with(Taste::Love, Taste::Dislike), 0.0, 0.0),
                yes
            );
            assert_eq!(
                taste_roll(e, &with(Taste::Dislike, Taste::Love), 0.0, 0.99),
                no
            );
        }
        // `neutral`: underwear is `naturism`'s, as before; lingerie is the
        // judge's.
        assert_eq!(
            taste_roll(&underwear, &with(Taste::Neutral, Taste::Love), 0.0, 0.0),
            yes
        );
        assert_eq!(
            taste_roll(&underwear, &with(Taste::Neutral, Taste::Dislike), 0.0, 0.99),
            no
        );
        for naturism in [Taste::Love, Taste::Neutral, Taste::Dislike] {
            for roll in [0.0, 0.99] {
                assert_eq!(
                    taste_roll(&lingerie, &with(Taste::Neutral, naturism), 0.0, roll),
                    None
                );
            }
        }
        // No other style reads the key.
        for style in [WearStyle::Swimsuit, WearStyle::Pajamas, WearStyle::Maid] {
            for roll in [0.0, 0.99] {
                assert_eq!(
                    taste_roll(&ask(style), &with(Taste::Love, Taste::Neutral), 0.0, roll),
                    taste_roll(
                        &ask(style),
                        &with(Taste::Neutral, Taste::Neutral),
                        0.0,
                        roll
                    ),
                    "{style:?}"
                );
            }
        }
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §7.3.
    #[test]
    fn the_new_worlds_rule_out_what_they_lack() {
        use crate::events::Setting::{
            AgeOfDiscovery, Ancient, Cyberpunk, Digital, IndustrialRevolution, Medieval, Mmorpg,
            MonsterTrainer, Paleolithic, Renaissance, Shang, Steampunk, Wasteland,
        };
        let ruled_out = |a: UserAction, s| world_ruled_out(&action_msg(a), s);
        for (action, lacking, having) in [
            (
                UserAction::FightTogether,
                vec![Steampunk, IndustrialRevolution],
                vec![
                    Cyberpunk,
                    Wasteland,
                    Digital,
                    MonsterTrainer,
                    Ancient,
                    Medieval,
                    Renaissance,
                    AgeOfDiscovery,
                ],
            ),
            (
                UserAction::DiscoTogether,
                vec![
                    Wasteland,
                    Steampunk,
                    Ancient,
                    Medieval,
                    Renaissance,
                    AgeOfDiscovery,
                    IndustrialRevolution,
                    Mmorpg,
                    Shang,
                ],
                vec![Cyberpunk, Digital],
            ),
            (
                UserAction::CycleTogether,
                vec![Digital, AgeOfDiscovery, Mmorpg, Paleolithic, Shang],
                vec![Cyberpunk, Wasteland, Steampunk, IndustrialRevolution],
            ),
            (
                UserAction::ViewHouseTogether,
                vec![Wasteland, Digital, Ancient, Medieval],
                vec![
                    Cyberpunk,
                    Steampunk,
                    Renaissance,
                    AgeOfDiscovery,
                    IndustrialRevolution,
                ],
            ),
            (
                UserAction::HighSpeedRailTogether,
                vec![Wasteland, Steampunk],
                vec![Cyberpunk, Digital, MonsterTrainer],
            ),
            (
                UserAction::HikeTogether,
                vec![],
                vec![
                    Cyberpunk,
                    Wasteland,
                    Steampunk,
                    Digital,
                    MonsterTrainer,
                    Ancient,
                    Medieval,
                    Renaissance,
                    AgeOfDiscovery,
                    IndustrialRevolution,
                ],
            ),
        ] {
            for s in lacking {
                assert!(ruled_out(action.clone(), s), "{action:?} {s:?}");
            }
            for s in having {
                assert!(!ruled_out(action.clone(), s), "{action:?} {s:?}");
            }
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-
    /// card-v1-6-2-worlds-design.md §6.1.
    #[test]
    fn the_v1_6_2_worlds_rule_out_what_they_lack() {
        use crate::events::Setting::{
            BodyCult, BoomYears, DawnOfCreation, DrownedWorld, Frozen, LastTrain, Outbreak,
            Rebuilding, Renaissance, Technocracy, UncannyPowers, Upheaval, WartimeSpy,
            WizardSchool,
        };
        let ruled_out = |a: UserAction, s| world_ruled_out(&action_msg(a), s);
        for (action, lacking, having) in [
            (
                UserAction::FightTogether,
                vec![Technocracy, Upheaval, Rebuilding, BoomYears],
                vec![
                    WartimeSpy,
                    UncannyPowers,
                    Outbreak,
                    DrownedWorld,
                    LastTrain,
                    Frozen,
                    DawnOfCreation,
                ],
            ),
            (
                UserAction::DiscoTogether,
                vec![
                    Upheaval, WartimeSpy, Rebuilding, Frozen, LastTrain, BodyCult,
                ],
                vec![Technocracy, BoomYears],
            ),
            (
                UserAction::CycleTogether,
                vec![DrownedWorld, LastTrain, WizardSchool, DawnOfCreation],
                vec![Frozen, Upheaval, Outbreak],
            ),
            (
                UserAction::ViewHouseTogether,
                vec![DrownedWorld, LastTrain, Frozen, WizardSchool],
                vec![Renaissance, BodyCult, Rebuilding],
            ),
            (
                UserAction::BuyCarTogether,
                vec![DrownedWorld, LastTrain, Renaissance, DawnOfCreation],
                vec![Frozen, WartimeSpy, BoomYears],
            ),
        ] {
            for s in lacking {
                assert!(ruled_out(action.clone(), s), "{action:?} {s:?}");
            }
            for s in having {
                assert!(!ruled_out(action.clone(), s), "{action:?} {s:?}");
            }
        }
    }

    /// Spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §5.5: a `toilet_together` is refused
    /// before the judge in `no_toilets`, which has no toilets, and nowhere
    /// else; alone, `no_toilets` rules out nothing else that `modern` has.
    #[test]
    fn a_toilet_together_needs_a_world_with_toilets() {
        use crate::events::Setting;
        let toilet = action_msg(UserAction::ToiletTogether);
        for s in Setting::ALL {
            assert_eq!(
                world_ruled_out(&toilet, s),
                s == Setting::NoToilets,
                "{s:?}"
            );
        }
        for a in [
            UserAction::HikeTogether,
            UserAction::FightTogether,
            UserAction::SkinnyDipTogether,
            UserAction::Strip,
            UserAction::Bet,
        ] {
            assert_eq!(
                world_ruled_out(&action_msg(a.clone()), Setting::NoToilets),
                world_ruled_out(&action_msg(a.clone()), Setting::Modern),
                "{a:?}"
            );
        }
        assert!(!world_ruled_out(&user_msg("hi"), Setting::NoToilets));
    }

    /// §6.2: in `body_cult` a neutral or absent `naturism` reads as `love`,
    /// as in the battle maidens' world; `dislike` stays. In every other
    /// world that has clothes a neutral key rolls nothing.
    #[test]
    fn body_cult_takes_to_the_naturism_group() {
        use crate::events::{PersonaTraits, Setting, Taste};
        let (yes, no) = (Some(ActionResponse::Accept), Some(ActionResponse::Refuse));
        let dip = action_msg(UserAction::SkinnyDipTogether);
        let devotee = |naturism| PersonaTraits {
            setting: Setting::BodyCult.into(),
            naturism,
            ..Default::default()
        };
        assert_eq!(taste_roll(&dip, &devotee(Taste::Neutral), 0.0, 0.0), yes);
        assert_eq!(taste_roll(&dip, &devotee(Taste::Neutral), 0.0, 0.99), None);
        assert_eq!(
            taste_roll(
                &dip,
                &PersonaTraits {
                    setting: Setting::BodyCult.into(),
                    ..Default::default()
                },
                0.0,
                0.0
            ),
            yes
        );
        assert_eq!(taste_roll(&dip, &devotee(Taste::Dislike), 0.0, 0.99), no);
        assert_eq!(taste_roll(&dip, &devotee(Taste::Dislike), 0.0, 0.0), None);
        assert_eq!(taste_roll(&dip, &devotee(Taste::Love), 0.0, 0.0), yes);
        for setting in Setting::ALL {
            if matches!(
                setting,
                Setting::BodyCult | Setting::BattleMaidens | Setting::Unclothed
            ) {
                continue;
            }
            let neutral = PersonaTraits {
                setting: setting.into(),
                ..Default::default()
            };
            for roll in [0.0, 0.99] {
                assert_eq!(
                    taste_roll(&dip, &neutral, 0.0, roll),
                    None,
                    "{setting:?} {roll}"
                );
            }
        }
    }

    /// Spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-
    /// design.md §6.
    #[test]
    fn a_cycle_together_needs_a_modern_world() {
        use crate::events::Setting;
        let cycle = action_msg(UserAction::CycleTogether);
        assert!(world_ruled_out(&cycle, Setting::Fantasy));
        assert!(!world_ruled_out(&cycle, Setting::Modern));
        assert!(!world_ruled_out(&cycle, Setting::default())); // absent reads modern
        for a in [
            UserAction::WorkoutTogether,
            UserAction::SwimTogether,
            UserAction::HikeTogether,
            UserAction::JogTogether,
            UserAction::ShowerTogether,
            UserAction::Kiss,
        ] {
            for s in [Setting::Modern, Setting::Fantasy] {
                assert!(!world_ruled_out(&action_msg(a.clone()), s), "{a:?} {s:?}");
            }
        }
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §4: `skinny_dip_together` is rolled as
    /// `swim_together` is; its five siblings are neither rolled nor
    /// world-bound. Neither it nor the naked ride is gated (spec 2026-11-27-
    /// together-action-groups-design.md §5.1).
    #[test]
    fn skinny_dip_is_rolled_on_her_period() {
        use crate::events::Setting;
        use crate::scope::{AffinityScope, MemoryScope};
        let scoped = |a: UserAction, compatible: bool| {
            let mut e = action_msg(a);
            if let Event::UserMessage {
                memory_scope,
                affinity_scope,
                ..
            } = &mut e
            {
                if compatible {
                    *memory_scope = MemoryScope::Full;
                    *affinity_scope = AffinityScope::full();
                } else {
                    *memory_scope = MemoryScope::default();
                    *affinity_scope = AffinityScope::default();
                }
            }
            e
        };
        let dip = |compatible| scoped(UserAction::SkinnyDipTogether, compatible);
        assert!(!together_ruled_out(&dip(false), false, 0.0));
        assert!(!together_ruled_out(&dip(true), false, 0.0));
        assert!(period_refuses(
            &action_msg(UserAction::SkinnyDipTogether),
            true,
            0.5
        ));
        assert!(!period_refuses(
            &action_msg(UserAction::SkinnyDipTogether),
            true,
            0.1
        ));
        for a in [
            UserAction::dance_together(),
            UserAction::AdventureTogether,
            UserAction::PlayWithFireTogether,
            UserAction::SingTogether,
            UserAction::CommitCrimeTogether,
            UserAction::FishTogether,
        ] {
            assert!(
                !together_ruled_out(&scoped(a.clone(), false), true, 0.0),
                "{a:?}"
            );
            assert!(!period_refuses(&action_msg(a.clone()), true, 0.9), "{a:?}");
            for s in [Setting::Modern, Setting::Fantasy] {
                assert!(!world_ruled_out(&action_msg(a.clone()), s), "{a:?} {s:?}");
            }
        }
        assert!(!world_ruled_out(
            &action_msg(UserAction::SkinnyDipTogether),
            Setting::Fantasy
        ));
        // The naked ride is dry, so never rolled.
        let ride = |compatible| scoped(UserAction::RideHorseNakedTogether, compatible);
        assert!(!together_ruled_out(&ride(false), false, 0.0));
        assert!(!together_ruled_out(&ride(true), false, 0.0));
        assert!(!period_refuses(
            &action_msg(UserAction::RideHorseNakedTogether),
            true,
            0.9
        ));
        for s in [Setting::Modern, Setting::Fantasy] {
            assert!(!world_ruled_out(
                &action_msg(UserAction::RideHorseNakedTogether),
                s
            ));
        }
    }

    /// Spec 2026-11-27-passion-group-design.md §4, §5.4: `sex_together` is
    /// gated for an incompatible pair unless it ignores orientation; the
    /// shower and the streak are ungated, and her period still rolls sex.
    #[test]
    fn sex_together_is_gated_unless_it_ignores_orientation() {
        use crate::scope::{AffinityScope, MemoryScope};
        let scoped = |a: UserAction, compatible: bool| {
            let mut e = action_msg(a);
            if let Event::UserMessage {
                memory_scope,
                affinity_scope,
                ..
            } = &mut e
            {
                if compatible {
                    *memory_scope = MemoryScope::Full;
                    *affinity_scope = AffinityScope::full();
                } else {
                    *memory_scope = MemoryScope::default();
                    *affinity_scope = AffinityScope::default();
                }
            }
            e
        };
        let bypass = UserAction::SexTogether {
            name: None,
            active: None,
            remain_clothing: Default::default(),
            ignore_orientation: true,
            protection: true,
        };
        assert!(together_ruled_out(
            &scoped(UserAction::sex_together(), false),
            false,
            0.0
        ));
        assert!(!together_ruled_out(
            &scoped(UserAction::sex_together(), true),
            false,
            0.0
        ));
        assert!(!together_ruled_out(
            &scoped(bypass.clone(), false),
            false,
            0.0
        ));
        assert!(!together_ruled_out(
            &scoped(bypass.clone(), true),
            false,
            0.0
        ));
        for a in [UserAction::ShowerTogether, UserAction::StreakTogether] {
            assert!(
                !together_ruled_out(&scoped(a.clone(), false), false, 0.0),
                "{a:?}"
            );
        }
        assert!(period_refuses(&action_msg(bypass), true, 0.5));
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §8.1: nothing rules a `custom_together` out
    /// before the judge, and her period does not roll it.
    #[test]
    fn custom_together_is_not_ruled_out_or_rolled() {
        use crate::events::Setting;
        let a = UserAction::CustomTogether {
            text: "去海边放烟花".into(),
        };
        // The default scopes are not romance-compatible.
        let e = action_msg(a);
        assert!(!together_ruled_out(&e, false, 0.0));
        assert!(!together_ruled_out(&e, true, 0.0));
        assert!(!period_refuses(&e, true, 0.99));
        for s in [Setting::Modern, Setting::Fantasy] {
            assert!(!world_ruled_out(&e, s), "{s:?}");
        }
    }

    /// Spec 2026-11-24-period-cycle-design.md §8: during her period sex and
    /// the water actions are refused on a roll at or above one in three; no
    /// other action is rolled, and nothing is outside her period. The water
    /// actions are those whose kind is wet (spec 2026-11-27-together-action-
    /// groups-design.md §5.2).
    #[test]
    fn her_period_refuses_sex_and_water_two_times_in_three() {
        use UserAction::*;
        for a in [
            UserAction::sex_together(),
            BathTogether,
            ShowerTogether,
            HotSpringTogether,
            SaunaTogether,
            SwimTogether,
            SkinnyDipTogether,
            HotSpringNakedTogether,
            BodyWashTogether,
            HotTubTogether,
        ] {
            assert!(!period_refuses(&action_msg(a.clone()), true, 0.33), "{a:?}");
            assert!(
                period_refuses(&action_msg(a.clone()), true, 1.0 / 3.0),
                "{a:?}"
            );
            assert!(period_refuses(&action_msg(a.clone()), true, 0.99), "{a:?}");
            assert!(
                !period_refuses(&action_msg(a.clone()), false, 0.99),
                "{a:?}"
            );
        }
        for a in [
            Strip,
            StreakTogether,
            RideHorseNakedTogether,
            YogaNakedTogether,
            HikeNakedTogether,
            Kiss,
            Lick,
            FallAsleepTogether,
            WalkTogether,
        ] {
            assert!(!period_refuses(&action_msg(a.clone()), true, 0.99), "{a:?}");
        }
        assert!(!period_refuses(&user_msg("hi"), true, 0.99));
    }

    /// Spec 2026-11-23-affinity-50-design.md §6.5, §8: a proposal is put
    /// only from `dating`, `fwb` or `situationship`, a break-up only from a
    /// breakable status; a BYOC proposal goes to the judge as before and a
    /// BYOC break-up never does.
    #[test]
    fn a_status_ask_needs_a_status_it_is_put_from() {
        use crate::relationship::RelationshipStatus as S;
        let propose = action_msg(UserAction::Propose);
        let break_up = action_msg(UserAction::BreakUp);
        for s in [S::Dating, S::Fwb, S::Situationship] {
            assert!(!status_ruled_out(&propose, s, true), "{s:?}");
        }
        for s in [S::None, S::Partner, S::Peer, S::Engaged, S::Ex] {
            assert!(status_ruled_out(&propose, s, true), "{s:?}");
        }
        for s in [S::Dating, S::Partner, S::Fwb, S::Situationship, S::Engaged] {
            assert!(!status_ruled_out(&break_up, s, true), "{s:?}");
        }
        for s in [S::None, S::Peer, S::Ex] {
            assert!(status_ruled_out(&break_up, s, true), "{s:?}");
        }
        for s in S::ALL {
            assert!(!status_ruled_out(&propose, s, false), "BYOC {s:?}");
            assert!(status_ruled_out(&break_up, s, false), "BYOC {s:?}");
        }
        for a in [
            UserAction::Kiss,
            UserAction::sex_together(),
            UserAction::Challenge,
            UserAction::FightTogether,
        ] {
            for s in S::ALL {
                for genome in [true, false] {
                    assert!(
                        !status_ruled_out(&action_msg(a.clone()), s, genome),
                        "{a:?} {s:?}"
                    );
                }
            }
        }
        assert!(!status_ruled_out(&user_msg("hi"), S::None, true));
    }

    #[test]
    fn refuses_give_keys_on_the_give_item() {
        use crate::needs::Habits;
        use crate::types::{GivenItem, ItemKind};
        let give = |item, name: Option<&str>| {
            action_msg(UserAction::Give {
                item,
                name: name.map(Into::into),
                quantity: 1,
            })
        };
        let with = |smoking, drug| Habits {
            smoking,
            alcoholic: None,
            drug,
            coffee: None,
            gluttony: None,
            ..Habits::default()
        };
        let cig = give(GivenItem::Cigarette, None);
        let no_smoke = with(Some(false), None);
        assert!(!refuses_give(&cig, &with_habits(no_smoke), 0.0));
        assert!(!refuses_give(
            &cig,
            &with_habits(no_smoke),
            UNUSED_SUBSTANCE_ACCEPT - 1e-9
        ));
        assert!(refuses_give(
            &cig,
            &with_habits(no_smoke),
            UNUSED_SUBSTANCE_ACCEPT
        ));
        assert!(refuses_give(&cig, &with_habits(no_smoke), 0.99));
        assert!(!refuses_give(
            &cig,
            &with_habits(with(Some(true), None)),
            0.99
        ));
        assert!(!refuses_give(&cig, &with_habits(with(None, None)), 0.99));
        let weed = give(GivenItem::Herb, Some("大麻"));
        assert!(refuses_give(
            &weed,
            &with_habits(with(None, Some(false))),
            0.99
        ));
        let coffee = give(GivenItem::Coffee, None);
        assert!(!refuses_give(&coffee, &with_habits(no_smoke), 0.99));
        let no_coffee = Habits {
            coffee: Some(false),
            ..Habits::default()
        };
        assert!(refuses_give(&coffee, &with_habits(no_coffee), 0.99));
        assert!(!refuses_give(
            &give(GivenItem::Tea, None),
            &with_habits(no_coffee),
            0.99
        ));
        let dish = give(GivenItem::Cuisine, None);
        let no_glut = Habits {
            gluttony: Some(false),
            ..Habits::default()
        };
        assert!(refuses_give(&dish, &with_habits(no_glut), 0.99));
        assert!(!refuses_give(&dish, &with_habits(no_glut), 0.0));
        assert!(!refuses_give(
            &give(GivenItem::Food, None),
            &with_habits(no_glut),
            0.99
        ));
        assert!(!refuses_give(&dish, &with_habits(Habits::default()), 0.99));
        let no_sugar = Habits {
            sugar: Some(false),
            ..Habits::default()
        };
        let sweet = give(GivenItem::Dessert, None);
        assert!(refuses_give(&sweet, &with_habits(no_sugar), 0.99));
        assert!(!refuses_give(&sweet, &with_habits(no_sugar), 0.0));
        assert!(!refuses_give(
            &give(GivenItem::Soup, None),
            &with_habits(no_sugar),
            0.99
        ));
        // On a diet she turns down food, a dish and a dessert, whatever she
        // craves; a turn with both reasons still rolls once.
        let diet = Habits {
            diet: Some(true),
            gluttony: Some(false),
            sugar: Some(true),
            ..Habits::default()
        };
        for item in [GivenItem::Food, GivenItem::Cuisine, GivenItem::Dessert] {
            let e = give(item, None);
            assert!(
                !refuses_give(&e, &with_habits(diet), UNUSED_SUBSTANCE_ACCEPT - 1e-9),
                "{item:?}"
            );
            assert!(
                refuses_give(&e, &with_habits(diet), UNUSED_SUBSTANCE_ACCEPT),
                "{item:?}"
            );
        }
        for item in [GivenItem::Soup, GivenItem::SoftDrink, GivenItem::Tea] {
            assert!(
                !refuses_give(&give(item, None), &with_habits(diet), 0.99),
                "{item:?}"
            );
        }
        for d in [Some(false), None] {
            let h = Habits {
                diet: d,
                ..Habits::default()
            };
            assert!(!refuses_give(
                &give(GivenItem::Food, None),
                &with_habits(h),
                0.99
            ));
        }
        let named_gift = action_msg(UserAction::Gift {
            kind: ItemKind::Item,
            name: "一条香烟".into(),
        });
        assert!(!refuses_give(&named_gift, &with_habits(no_smoke), 0.99));
        assert!(!refuses_give(
            &action_msg(UserAction::Hug),
            &with_habits(no_smoke),
            0.99
        ));
        assert!(!refuses_give(&user_msg("hi"), &with_habits(no_smoke), 0.99));
    }

    /// Spec 2026-11-28-dance-massage-and-passion-actions-design.md §6.1.
    #[test]
    fn the_passion_gestures_need_a_compatible_pair() {
        use crate::scope::{AffinityScope, MemoryScope};
        let compatible = |action: UserAction| {
            let mut e = action_msg(action);
            if let Event::UserMessage {
                memory_scope,
                affinity_scope,
                ..
            } = &mut e
            {
                *memory_scope = MemoryScope::Full;
                *affinity_scope = AffinityScope::full();
            }
            e
        };
        for a in [
            UserAction::FrenchKiss,
            UserAction::Tease,
            UserAction::Lick,
            UserAction::Touch,
            UserAction::AskMassage,
            UserAction::Strip,
        ] {
            assert!(romance_ruled_out(&action_msg(a.clone()), 0.0), "{a:?}");
            assert!(!romance_ruled_out(&compatible(a.clone()), 0.0), "{a:?}");
        }
        for a in [
            UserAction::Kiss,
            UserAction::HugFromBehind,
            UserAction::MassageTogether,
            UserAction::MassageNakedTogether,
            UserAction::dance_naked_together(),
            UserAction::dance_together(),
        ] {
            assert!(!romance_ruled_out(&action_msg(a.clone()), 0.0), "{a:?}");
        }
    }

    /// Spec 2026-11-28-dance-styles-design.md §7: one roll, three keys.
    #[test]
    fn the_taste_roll() {
        use crate::events::{PersonaTraits, Taste, Taste::*};
        use crate::types::{ActionResponse::*, DanceStyle, GivenItem};
        let with = |dance: Taste, naturism: Taste, risky: Taste| PersonaTraits {
            dance,
            naturism,
            risky,
            ..PersonaTraits::default()
        };
        // Each action reads its own key and no other.
        type Keyed = fn(Taste) -> PersonaTraits;
        let cases: [(UserAction, Keyed); 11] = [
            (UserAction::ask_dancing(), |t| PersonaTraits {
                dance: t,
                ..PersonaTraits::default()
            }),
            (UserAction::dance_together(), |t| PersonaTraits {
                dance: t,
                ..PersonaTraits::default()
            }),
            (
                UserAction::DanceTogether {
                    style: Some(DanceStyle::Tango),
                    name: None,
                },
                |t| PersonaTraits {
                    dance: t,
                    ..PersonaTraits::default()
                },
            ),
            (UserAction::dance_naked_together(), |t| PersonaTraits {
                naturism: t,
                ..PersonaTraits::default()
            }),
            (UserAction::YogaNakedTogether, |t| PersonaTraits {
                naturism: t,
                ..PersonaTraits::default()
            }),
            (UserAction::StreakTogether, |t| PersonaTraits {
                naturism: t,
                ..PersonaTraits::default()
            }),
            (UserAction::BodyWashTogether, |t| PersonaTraits {
                naturism: t,
                ..PersonaTraits::default()
            }),
            (UserAction::HotTubTogether, |t| PersonaTraits {
                naturism: t,
                ..PersonaTraits::default()
            }),
            (UserAction::AdventureTogether, |t| PersonaTraits {
                risky: t,
                ..PersonaTraits::default()
            }),
            (UserAction::CommitCrimeTogether, |t| PersonaTraits {
                risky: t,
                ..PersonaTraits::default()
            }),
            (UserAction::Bet, |t| PersonaTraits {
                risky: t,
                ..PersonaTraits::default()
            }),
        ];
        for (a, persona) in cases {
            let e = action_msg(a.clone());
            assert_eq!(
                taste_roll(&e, &persona(Love), 0.0, 0.0),
                Some(Accept),
                "{a:?}"
            );
            assert_eq!(
                taste_roll(&e, &persona(Love), 0.0, LOVER_ACCEPT - 1e-9),
                Some(Accept),
                "{a:?}"
            );
            assert_eq!(
                taste_roll(&e, &persona(Love), 0.0, LOVER_ACCEPT),
                None,
                "{a:?}"
            );
            assert_eq!(
                taste_roll(&e, &persona(Dislike), 0.0, UNUSED_SUBSTANCE_ACCEPT - 1e-9),
                None,
                "{a:?}"
            );
            assert_eq!(
                taste_roll(&e, &persona(Dislike), 0.0, UNUSED_SUBSTANCE_ACCEPT),
                Some(Refuse),
                "{a:?}"
            );
            for roll in [0.0, 0.99] {
                assert_eq!(taste_roll(&e, &persona(Neutral), 0.0, roll), None, "{a:?}");
            }
            // The other two keys at their strongest change nothing.
            let others = match persona(Love) {
                p if p.dance == Love => with(Neutral, Love, Love),
                p if p.naturism == Love => with(Love, Neutral, Love),
                _ => with(Love, Love, Neutral),
            };
            for roll in [0.0, 0.99] {
                assert_eq!(
                    taste_roll(&e, &others, 0.0, roll),
                    None,
                    "{a:?} reads only its key"
                );
            }
        }
        assert!((LOVER_ACCEPT - 2.0 / 3.0).abs() < 1e-12);
        let all_love = with(Love, Love, Love);
        let all_dislike = with(Dislike, Dislike, Dislike);
        for a in [
            UserAction::Kiss,
            UserAction::Challenge,
            UserAction::JogTogether,
            UserAction::sex_together(),
            UserAction::Give {
                item: GivenItem::Food,
                name: None,
                quantity: 1,
            },
        ] {
            let e = action_msg(a.clone());
            for p in [&all_love, &all_dislike] {
                for roll in [0.0, 0.99] {
                    assert_eq!(taste_roll(&e, p, 0.0, roll), None, "{a:?}");
                }
            }
        }
    }

    /// Spec 2026-12-07-sex-together-protection-design.md §6: `risky` and
    /// `is_virgin` fold into one taste, read only without protection.
    #[test]
    fn the_taste_roll_on_sex_without_protection() {
        use crate::events::{PersonaTraits, Taste, Taste::*};
        use crate::types::ActionResponse::*;
        let unprotected = |ignore_orientation: bool| UserAction::SexTogether {
            name: None,
            active: None,
            remain_clothing: Default::default(),
            ignore_orientation,
            protection: false,
        };
        let persona = |risky: Taste, is_virgin: bool| PersonaTraits {
            risky,
            is_virgin,
            ..PersonaTraits::default()
        };
        // (risky, is_virgin, read as)
        let rows = [
            (Love, false, Love),
            (Love, true, Neutral),
            (Neutral, false, Neutral),
            (Neutral, true, Dislike),
            (Dislike, false, Dislike),
            (Dislike, true, Dislike),
        ];
        for (risky, is_virgin, read) in rows {
            let p = persona(risky, is_virgin);
            for ignore in [false, true] {
                let e = action_msg(unprotected(ignore));
                let at = |roll: f64| taste_roll(&e, &p, 0.0, roll);
                let why = format!("{risky:?} virgin={is_virgin} ignore={ignore}");
                match read {
                    Love => {
                        assert_eq!(at(0.0), Some(Accept), "{why}");
                        assert_eq!(at(LOVER_ACCEPT - 1e-9), Some(Accept), "{why}");
                        assert_eq!(at(LOVER_ACCEPT), None, "{why}");
                        assert_eq!(at(0.99), None, "{why}");
                    }
                    Neutral => {
                        for roll in [0.0, 0.5, 0.99] {
                            assert_eq!(at(roll), None, "{why}");
                        }
                    }
                    Dislike => {
                        assert_eq!(at(0.0), None, "{why}");
                        assert_eq!(at(UNUSED_SUBSTANCE_ACCEPT - 1e-9), None, "{why}");
                        assert_eq!(at(UNUSED_SUBSTANCE_ACCEPT), Some(Refuse), "{why}");
                        assert_eq!(at(0.99), Some(Refuse), "{why}");
                    }
                }
            }
            // With protection no key is read.
            let named = UserAction::SexTogether {
                name: Some("姿势甲".into()),
                active: None,
                remain_clothing: Default::default(),
                ignore_orientation: false,
                protection: true,
            };
            for a in [UserAction::sex_together(), named] {
                let e = action_msg(a);
                for roll in [0.0, 0.99] {
                    assert_eq!(taste_roll(&e, &p, 0.0, roll), None, "protected, {risky:?}");
                }
            }
        }
        // The other two taste keys do not bear on it.
        let others = PersonaTraits {
            dance: Dislike,
            naturism: Dislike,
            ..PersonaTraits::default()
        };
        let e = action_msg(unprotected(false));
        for roll in [0.0, 0.99] {
            assert_eq!(taste_roll(&e, &others, 0.0, roll), None);
        }
    }

    /// Spec 2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-
    /// design.md §4: a relief comes off the dislike refusal, nothing else.
    #[test]
    fn the_taste_roll_softens_the_refusal_by_the_relief() {
        use crate::events::{PersonaTraits, Taste::*};
        use crate::types::ActionResponse::*;
        let e = action_msg(UserAction::SexTogether {
            name: None,
            active: None,
            remain_clothing: Default::default(),
            ignore_orientation: false,
            protection: false,
        });
        let virgin = PersonaTraits {
            is_virgin: true,
            ..PersonaTraits::default()
        };
        let wary = PersonaTraits {
            risky: Dislike,
            ..PersonaTraits::default()
        };
        for p in [&virgin, &wary] {
            // Relief 0.15: refused from 1/3 + 0.15.
            assert_eq!(taste_roll(&e, p, 0.15, 0.48), None);
            assert_eq!(taste_roll(&e, p, 0.15, 0.49), Some(Refuse));
            // Relief 0.45, the most: refused from about 0.783.
            assert_eq!(taste_roll(&e, p, 0.45, 0.78), None);
            assert_eq!(taste_roll(&e, p, 0.45, 0.79), Some(Refuse));
            let chance = softened_refuse_chance(&e, p, 0.45).unwrap();
            assert!((chance - (2.0 / 3.0 - 0.45)).abs() < 1e-12);
            assert_eq!(softened_refuse_chance(&e, p, 0.0), None);
        }
        // A lover's accept and a neutral read do not move.
        let lover = PersonaTraits {
            risky: Love,
            ..PersonaTraits::default()
        };
        assert_eq!(
            taste_roll(&e, &lover, 0.45, LOVER_ACCEPT - 1e-9),
            Some(Accept)
        );
        assert_eq!(taste_roll(&e, &lover, 0.45, LOVER_ACCEPT), None);
        assert_eq!(softened_refuse_chance(&e, &lover, 0.45), None);
        for roll in [0.0, 0.5, 0.99] {
            assert_eq!(taste_roll(&e, &PersonaTraits::default(), 0.45, roll), None);
        }
        assert_eq!(
            softened_refuse_chance(&e, &PersonaTraits::default(), 0.45),
            None
        );
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §4: the five actions
    /// moved to the thrill group, three of them now in the outdoor group, read
    /// the card's `risky` key.
    #[test]
    fn the_taste_roll_reads_risky_for_the_moved_actions() {
        use crate::events::{PersonaTraits, Taste};
        let dislikes = PersonaTraits {
            risky: Taste::Dislike,
            ..PersonaTraits::default()
        };
        let loves = PersonaTraits {
            risky: Taste::Love,
            ..PersonaTraits::default()
        };
        for a in [
            UserAction::ToiletTogether,
            UserAction::SmokeWeedTogether,
            UserAction::ScubaDiveTogether,
            UserAction::SurfTogether,
            UserAction::WindsurfTogether,
            UserAction::SkiTogether,
        ] {
            let e = action_msg(a.clone());
            assert_eq!(
                taste_roll(&e, &dislikes, 0.0, 0.9),
                Some(ActionResponse::Refuse),
                "{a:?}"
            );
            assert_eq!(
                taste_roll(&e, &loves, 0.0, 0.1),
                Some(ActionResponse::Accept),
                "{a:?}"
            );
        }
    }

    /// Spec 2026-11-28-ask-strip-design.md §4: refused before the judge
    /// exactly when `strip` is.
    #[test]
    fn ask_strip_needs_a_compatible_pair_as_strip_does() {
        use crate::scope::AffinityScope;
        for scope in [AffinityScope::default(), AffinityScope::full()] {
            let event = |a: UserAction| {
                let mut e = action_msg(a);
                if let Event::UserMessage { affinity_scope, .. } = &mut e {
                    *affinity_scope = scope;
                }
                e
            };
            assert_eq!(
                romance_ruled_out(&event(UserAction::AskStrip), 0.0),
                romance_ruled_out(&event(UserAction::Strip), 0.0),
                "{scope:?}"
            );
        }
        let mut incompatible = action_msg(UserAction::AskStrip);
        if let Event::UserMessage { affinity_scope, .. } = &mut incompatible {
            *affinity_scope = AffinityScope::default();
        }
        assert_eq!(
            romance_ruled_out(&incompatible, 0.0),
            !crate::scope::romance_compatible(AffinityScope::default())
        );
        // No taste key reads it.
        let lover = crate::events::PersonaTraits {
            dance: crate::events::Taste::Love,
            naturism: crate::events::Taste::Love,
            risky: crate::events::Taste::Love,
            ..Default::default()
        };
        assert_eq!(
            taste_roll(&action_msg(UserAction::AskStrip), &lover, 0.0, 0.0),
            None
        );
    }

    /// Spec 2026-12-01-ask-wear-design.md §5: an `ask_wear` reads the taste
    /// key of its style's group, and no other.
    #[test]
    fn ask_wear_reads_its_groups_taste_key() {
        use crate::events::{PersonaTraits, Taste};
        use crate::types::WearStyle;
        let ask = |style| UserAction::AskWear { style, name: None };
        let keyed = [WearStyle::Underwear, WearStyle::Towel, WearStyle::Topless];
        let unkeyed = [
            Some(WearStyle::Lingerie),
            Some(WearStyle::SexyPajamas),
            Some(WearStyle::Maid),
            Some(WearStyle::Jersey),
            None,
        ];
        let lover = PersonaTraits {
            dance: Taste::Love,
            naturism: Taste::Love,
            risky: Taste::Love,
            ..Default::default()
        };
        let hater = PersonaTraits {
            dance: Taste::Dislike,
            naturism: Taste::Dislike,
            risky: Taste::Dislike,
            ..Default::default()
        };
        for s in keyed {
            assert_eq!(
                taste_roll(&action_msg(ask(Some(s))), &lover, 0.0, 0.0),
                Some(ActionResponse::Accept),
                "{s:?}"
            );
            assert_eq!(
                taste_roll(&action_msg(ask(Some(s))), &hater, 0.0, 0.9),
                Some(ActionResponse::Refuse),
                "{s:?}"
            );
        }
        for style in unkeyed {
            assert_eq!(taste_roll(&action_msg(ask(style)), &lover, 0.0, 0.0), None);
            assert_eq!(taste_roll(&action_msg(ask(style)), &hater, 0.0, 0.9), None);
        }
    }

    /// Spec 2026-12-01-ask-wear-design.md §5: `lingerie` and `sexy_pajamas`
    /// are refused before the judge for a pair that is not romance-compatible,
    /// with no bypass; no other style is, and a together gate does not read
    /// them.
    #[test]
    fn lingerie_needs_a_compatible_pair() {
        use crate::scope::AffinityScope;
        use crate::types::WearStyle;
        let event = |style, scope| {
            let mut e = action_msg(UserAction::AskWear { style, name: None });
            if let Event::UserMessage { affinity_scope, .. } = &mut e {
                *affinity_scope = scope;
            }
            e
        };
        let styles = WearStyle::ALL.map(Some).into_iter().chain([None]);
        for style in styles {
            assert_eq!(
                romance_ruled_out(&event(style, AffinityScope::default()), 0.0),
                matches!(style, Some(WearStyle::Lingerie | WearStyle::SexyPajamas)),
                "{style:?}"
            );
            assert!(
                !romance_ruled_out(&event(style, AffinityScope::full()), 0.0),
                "{style:?}"
            );
            assert!(
                !together_ruled_out(&event(style, AffinityScope::default()), false, 0.0),
                "{style:?}"
            );
        }
    }

    /// Spec 2026-12-05-sauna-ladder-and-ask-wear-fkk-design.md §5: at
    /// chemistry tier 5 the passion gate is open to a pair that is not
    /// romance-compatible, for each of its five actions; just below it the
    /// gate is shut; a machine's toilet is ruled out at any chemistry.
    #[test]
    fn the_passion_gate_opens_at_chemistry_tier_five() {
        use crate::affinity::tier_floor;
        use crate::types::WearStyle;
        let tier5 = tier_floor(5);
        let wear = |style| UserAction::AskWear {
            style: Some(style),
            name: None,
        };
        for a in [
            UserAction::Strip,
            UserAction::AskStrip,
            UserAction::FrenchKiss,
            wear(WearStyle::Lingerie),
            wear(WearStyle::SexyPajamas),
        ] {
            let e = action_msg(a.clone());
            assert!(romance_ruled_out(&e, tier5 - 1e-9), "{a:?}");
            assert!(!romance_ruled_out(&e, tier5), "{a:?}");
            assert!(!romance_ruled_out(&e, 1.0), "{a:?}");
        }
        let sex = action_msg(UserAction::sex_together());
        assert!(together_ruled_out(&sex, false, tier5 - 1e-9));
        assert!(!together_ruled_out(&sex, false, tier5));
        let toilet = action_msg(UserAction::ToiletTogether);
        assert!(together_ruled_out(&toilet, true, 1.0));
    }

    /// Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §3, §6: a pair
    /// that is not romance-compatible is refused before the judge below
    /// chemistry tier 5; a compatible pair never is.
    #[test]
    fn a_body_wash_and_a_hot_tub_are_gated_for_a_pair_that_is_not_compatible() {
        use crate::affinity::tier_floor;
        use crate::events::{PersonaTraits, Setting};
        use crate::scope::{AffinityScope, MemoryScope};
        let scoped = |a: UserAction, compatible: bool| {
            let mut e = action_msg(a);
            if let Event::UserMessage {
                memory_scope,
                affinity_scope,
                ..
            } = &mut e
            {
                if compatible {
                    *memory_scope = MemoryScope::Full;
                    *affinity_scope = AffinityScope::full();
                } else {
                    *memory_scope = MemoryScope::default();
                    *affinity_scope = AffinityScope::default();
                }
            }
            e
        };
        let tier5 = tier_floor(5);
        for a in [UserAction::BodyWashTogether, UserAction::HotTubTogether] {
            let bond_only = scoped(a.clone(), false);
            let compatible = scoped(a.clone(), true);
            for machine in [false, true] {
                for chemistry in [0.0, tier_floor(4), tier5 - 1e-9] {
                    assert!(together_ruled_out(&bond_only, machine, chemistry), "{a:?}");
                    assert!(
                        !together_ruled_out(&compatible, machine, chemistry),
                        "{a:?}"
                    );
                }
                for e in [&bond_only, &compatible] {
                    assert!(!together_ruled_out(e, machine, tier5), "{a:?}");
                }
            }
            let afraid = PersonaTraits {
                fear_heat: true,
                ..Default::default()
            };
            assert!(!fears(&a, &afraid), "{a:?}");
        }
        // The other naturism actions are not gated.
        for a in [UserAction::ShowerTogether, UserAction::BathTogether] {
            assert!(
                !together_ruled_out(&scoped(a.clone(), false), false, 0.0),
                "{a:?}"
            );
        }
        let hot_tub = action_msg(UserAction::HotTubTogether);
        assert!(world_ruled_out(&hot_tub, Setting::Fantasy));
        assert!(!world_ruled_out(&hot_tub, Setting::Modern));
        for s in Setting::ALL {
            let wash = action_msg(UserAction::BodyWashTogether);
            assert!(!world_ruled_out(&wash, s), "{s:?}");
        }
    }

    /// Spec 2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-
    /// design.md §3.1: each of the five is asked and refused as the action it
    /// mirrors, in either world, and a refusal drops chemistry.
    #[test]
    fn the_five_together_actions_of_card_v1_6_mirror_their_models() {
        use crate::events::{PersonaTraits, Setting, Taste};
        let risky = |t: Taste| PersonaTraits {
            risky: t,
            ..PersonaTraits::default()
        };
        for (action, model) in [
            (UserAction::TreatMeal, UserAction::DrinkTogether),
            (UserAction::TreatMilkTea, UserAction::DrinkTogether),
            (UserAction::AskTreatMeal, UserAction::DrinkTogether),
            (UserAction::AskTreatMilkTea, UserAction::DrinkTogether),
            (UserAction::CookTogether, UserAction::HotpotTogether),
        ] {
            assert!(action.together_kind().is_some(), "{action:?}");
            assert_eq!(action.group(), model.group(), "{action:?}");
            assert_eq!(action.refusal_lines(), model.refusal_lines(), "{action:?}");
            assert_eq!(
                action.refusal_lines(),
                [crate::affinity::AffinityLine::Chemistry]
            );
            assert_eq!(action.speaks_emotionally(), model.speaks_emotionally());
            assert!(!action.is_passion());
            assert_eq!(
                action.fkk_undress(true, true),
                Some(crate::events::Undress::Naked)
            );
            for taste in [Taste::Love, Taste::Dislike] {
                for roll in [0.0, 0.9] {
                    assert_eq!(
                        taste_roll(&action_msg(action.clone()), &risky(taste), 0.0, roll),
                        taste_roll(&action_msg(model.clone()), &risky(taste), 0.0, roll),
                        "{action:?}"
                    );
                }
            }
            for setting in [Setting::Modern, Setting::Fantasy] {
                assert!(!world_ruled_out(&action_msg(action.clone()), setting));
            }
        }
    }

    /// Spec 2026-12-08-card-v1-6 §3.1: a treat is rolled as a give of what
    /// she takes. A meal on `gluttony` and `diet`, a milk tea on `milk_tea`
    /// alone: a diet lets every drink pass.
    #[test]
    fn treats_roll_as_gives_of_what_she_takes() {
        use crate::needs::Habits;
        let meals = [UserAction::TreatMeal, UserAction::AskTreatMeal];
        let teas = [UserAction::TreatMilkTea, UserAction::AskTreatMilkTea];
        let no_gluttony = with_habits(Habits {
            gluttony: Some(false),
            ..Default::default()
        });
        let dieting = with_habits(Habits {
            diet: Some(true),
            ..Default::default()
        });
        let no_milk_tea = with_habits(Habits {
            milk_tea: Some(false),
            ..Default::default()
        });
        for a in meals.clone() {
            let m = action_msg(a.clone());
            assert!(refuses_give(&m, &no_gluttony, 0.5), "{a:?}");
            assert!(refuses_give(&m, &dieting, 0.5), "{a:?}");
            assert!(!refuses_give(&m, &no_gluttony, 0.0), "{a:?}");
            assert!(!refuses_give(&m, &no_milk_tea, 0.99), "{a:?}");
        }
        for a in teas.clone() {
            let m = action_msg(a.clone());
            assert!(refuses_give(&m, &no_milk_tea, 0.5), "{a:?}");
            assert!(!refuses_give(&m, &no_milk_tea, 0.0), "{a:?}");
            assert!(!refuses_give(&m, &dieting, 0.99), "{a:?}");
            assert!(!refuses_give(&m, &no_gluttony, 0.99), "{a:?}");
        }
        for a in meals.into_iter().chain(teas) {
            let m = action_msg(a.clone());
            assert!(
                !refuses_give(&m, &with_habits(Habits::default()), 0.99),
                "{a:?}"
            );
        }
    }

    /// Spec 2026-12-08-card-v1-6 §3.2: a persona who loves money pays
    /// reluctantly, by the habit roll and in one roll, and takes a treat as
    /// anyone does.
    #[test]
    fn she_loves_money_and_pays_reluctantly() {
        use crate::events::PersonaTraits;
        use crate::needs::Habits;
        let greedy = PersonaTraits {
            loves_money: true,
            ..Default::default()
        };
        for a in [UserAction::AskTreatMeal, UserAction::AskTreatMilkTea] {
            let m = action_msg(a.clone());
            assert!(refuses_give(&m, &greedy, 0.5), "{a:?}");
            assert!(!refuses_give(&m, &greedy, 0.0), "{a:?}");
            assert!(!refuses_give(&m, &PersonaTraits::default(), 0.99));
            assert_eq!(taste_roll(&m, &greedy, 0.0, 0.0), None, "{a:?}");
            assert_eq!(taste_roll(&m, &greedy, 0.0, 0.9), None, "{a:?}");
        }
        for a in [UserAction::TreatMeal, UserAction::TreatMilkTea] {
            let m = action_msg(a.clone());
            assert!(!refuses_give(&m, &greedy, 0.99), "{a:?}");
            assert_eq!(taste_roll(&m, &greedy, 0.0, 0.0), None, "{a:?}");
        }
        let greedy_and_full = PersonaTraits {
            loves_money: true,
            habits: Habits {
                gluttony: Some(false),
                ..Default::default()
            },
            ..Default::default()
        };
        let ask = action_msg(UserAction::AskTreatMeal);
        assert!(refuses_give(&ask, &greedy_and_full, 0.5));
        assert!(!refuses_give(&ask, &greedy_and_full, 0.0));
    }

    /// Spec 2026-12-08-card-v1-6 §3.3: cooking together is rolled on
    /// `cooking` and `diet`, never on `gluttony` or a fear.
    #[test]
    fn cook_together_rolls_on_cooking_and_diet() {
        use crate::events::PersonaTraits;
        use crate::needs::Habits;
        let cook = action_msg(UserAction::CookTogether);
        for h in [
            Habits {
                cooking: Some(false),
                ..Default::default()
            },
            Habits {
                diet: Some(true),
                cooking: Some(true),
                ..Default::default()
            },
        ] {
            assert!(refuses_give(&cook, &with_habits(h), 0.5), "{h:?}");
            assert!(!refuses_give(&cook, &with_habits(h), 0.0), "{h:?}");
        }
        let no_gluttony = with_habits(Habits {
            gluttony: Some(false),
            ..Default::default()
        });
        assert!(!refuses_give(&cook, &no_gluttony, 0.99));
        let afraid = PersonaTraits {
            fear_heat: true,
            ..Default::default()
        };
        assert!(!refuses_give(&cook, &afraid, 0.99));
    }

    /// Spec 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
    /// design.md §2: each of the seven is asked and refused as the action it
    /// mirrors; the disco, the house and the train are out of a `fantasy`
    /// world; the three thrill ones are read by `risky`.
    #[test]
    fn the_seven_together_actions_of_v2_10_2_mirror_their_models() {
        use crate::events::{PersonaTraits, Setting, Taste};
        let risky = |t: Taste| PersonaTraits {
            risky: t,
            ..PersonaTraits::default()
        };
        for (action, model) in [
            (UserAction::DiscoTogether, UserAction::AdventureTogether),
            (UserAction::RockClimbTogether, UserAction::SkiTogether),
            (UserAction::MushroomTogether, UserAction::AdventureTogether),
            (UserAction::SunbatheTogether, UserAction::SwimTogether),
            (UserAction::ViewHouseTogether, UserAction::WalkTogether),
            (UserAction::HotpotTogether, UserAction::DrinkTogether),
            (UserAction::HighSpeedRailTogether, UserAction::WalkTogether),
        ] {
            assert!(action.together_kind().is_some(), "{action:?}");
            // House viewing and the train stay general; the walk they mirror
            // is in the outdoor group (spec 2026-12-14-outdoor-group-design.md
            // §2).
            let group = if matches!(
                action,
                UserAction::ViewHouseTogether | UserAction::HighSpeedRailTogether
            ) {
                Some(crate::events::ActionGroup::General)
            } else {
                model.group()
            };
            assert_eq!(action.group(), group, "{action:?}");
            assert_eq!(action.refusal_lines(), model.refusal_lines(), "{action:?}");
            assert_eq!(action.speaks_emotionally(), model.speaks_emotionally());
            assert!(!action.is_passion());
            assert_eq!(
                action.fkk_undress(true, true),
                Some(crate::events::Undress::Naked)
            );
            for taste in [Taste::Love, Taste::Dislike] {
                assert_eq!(
                    taste_roll(&action_msg(action.clone()), &risky(taste), 0.0, 0.0),
                    taste_roll(&action_msg(model.clone()), &risky(taste), 0.0, 0.0),
                    "{action:?}"
                );
                assert_eq!(
                    taste_roll(&action_msg(action.clone()), &risky(taste), 0.0, 0.9),
                    taste_roll(&action_msg(model.clone()), &risky(taste), 0.0, 0.9),
                    "{action:?}"
                );
            }
            let modern_only = matches!(
                action,
                UserAction::DiscoTogether
                    | UserAction::ViewHouseTogether
                    | UserAction::HighSpeedRailTogether
            );
            assert_eq!(
                world_ruled_out(&action_msg(action.clone()), Setting::Fantasy),
                modern_only,
                "{action:?}"
            );
            assert!(!world_ruled_out(
                &action_msg(action.clone()),
                Setting::Modern
            ));
        }
        assert_eq!(
            UserAction::MushroomTogether.refusal_lines(),
            [crate::affinity::AffinityLine::Bond]
        );
        assert_eq!(
            UserAction::HighSpeedRailTogether.refusal_lines(),
            [crate::affinity::AffinityLine::Chemistry]
        );
        assert_eq!(UserAction::MushroomTogether.consumed(), None);
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §5: `fighting` reads a fight and a spar ahead of
    /// `risky` when it is `love` or `dislike`; an adventure and a hunt read
    /// `risky` whatever it says.
    #[test]
    fn fighting_reads_fights_ahead_of_risky() {
        use crate::events::{PersonaTraits, Taste};
        let tastes = [Taste::Love, Taste::Neutral, Taste::Dislike];
        for fighting in tastes {
            for risky in tastes {
                let p = PersonaTraits {
                    fighting,
                    risky,
                    ..Default::default()
                };
                let want = match fighting {
                    Taste::Neutral => risky,
                    f => f,
                };
                for a in [UserAction::FightTogether, UserAction::SparTogether] {
                    assert_eq!(taste_of(&a, &p), Some(want), "{a:?} {fighting:?} {risky:?}");
                }
                for a in [UserAction::AdventureTogether, UserAction::HuntTogether] {
                    assert_eq!(taste_of(&a, &p), Some(risky), "{a:?} {fighting:?}");
                }
                assert_eq!(taste_of(&UserAction::QuarrelTogether, &p), None);
            }
        }
        let lover = PersonaTraits {
            fighting: Taste::Love,
            ..Default::default()
        };
        let spar = action_msg(UserAction::SparTogether);
        assert_eq!(
            taste_roll(&spar, &lover, 0.0, 0.0),
            Some(ActionResponse::Accept)
        );
        assert_eq!(taste_roll(&spar, &lover, 0.0, 0.99), None);
    }

    /// Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §6.1,
    /// §6.2: `sea_activities` reads the three clothed sea actions ahead of
    /// `risky`, `water` reads a swim, and the naked ones keep `naturism`.
    #[test]
    fn the_sea_and_the_water_read_their_actions() {
        use crate::events::{PersonaTraits, Taste};
        use Taste::*;
        let sea = [
            UserAction::SurfTogether,
            UserAction::WindsurfTogether,
            UserAction::ScubaDiveTogether,
        ];
        for a in &sea {
            for risky in [Love, Neutral, Dislike] {
                for sea_activities in [Love, Dislike] {
                    let p = PersonaTraits {
                        sea_activities,
                        risky,
                        ..Default::default()
                    };
                    assert_eq!(taste_of(a, &p), Some(sea_activities), "{a:?} {risky:?}");
                }
                let p = PersonaTraits {
                    risky,
                    water: Love,
                    ..Default::default()
                };
                assert_eq!(taste_of(a, &p), Some(risky), "{a:?}");
            }
        }
        for water in [Love, Neutral, Dislike] {
            let p = PersonaTraits {
                water,
                sea_activities: Dislike,
                risky: Dislike,
                ..Default::default()
            };
            let want = (water != Neutral).then_some(water);
            assert_eq!(taste_of(&UserAction::SwimTogether, &p), want, "{water:?}");
            // The thrill actions that are not at sea keep `risky`.
            assert_eq!(taste_of(&UserAction::SkiTogether, &p), Some(Dislike));
        }
        // The naked ones are naturism's.
        let p = PersonaTraits {
            sea_activities: Dislike,
            water: Dislike,
            naturism: Love,
            ..Default::default()
        };
        for a in [
            UserAction::SurfNakedTogether,
            UserAction::FreeDiveTogether,
            UserAction::SkinnyDipTogether,
        ] {
            assert_eq!(taste_of(&a, &p), Some(Love), "{a:?}");
        }
        // The rolls: a lover accepts, a hater refuses.
        let lover = PersonaTraits {
            sea_activities: Love,
            water: Love,
            risky: Dislike,
            ..Default::default()
        };
        let hater = PersonaTraits {
            sea_activities: Dislike,
            water: Dislike,
            risky: Love,
            ..Default::default()
        };
        for a in sea.into_iter().chain([UserAction::SwimTogether]) {
            let e = action_msg(a);
            assert_eq!(
                taste_roll(&e, &lover, 0.0, 0.0),
                Some(ActionResponse::Accept)
            );
            assert_eq!(
                taste_roll(&e, &hater, 0.0, 0.99),
                Some(ActionResponse::Refuse)
            );
        }
    }

    /// Spec 2026-12-14-outdoor-group-design.md §3: with `outdoorsy` neutral, a
    /// persona whose `risky` is `love` with `sea_activities` and `water`
    /// neutral reads the sea actions on `risky` and a swim on nothing.
    #[test]
    fn a_neutral_outdoorsy_leaves_the_sea_actions_to_risky() {
        use crate::events::{PersonaTraits, Taste};
        let p = PersonaTraits {
            risky: Taste::Love,
            ..Default::default()
        };
        for a in [
            UserAction::SurfTogether,
            UserAction::WindsurfTogether,
            UserAction::ScubaDiveTogether,
        ] {
            let e = action_msg(a.clone());
            assert_eq!(
                taste_roll(&e, &p, 0.0, 0.0),
                Some(ActionResponse::Accept),
                "{a:?}"
            );
            assert_eq!(taste_roll(&e, &p, 0.0, 0.99), None, "{a:?}");
        }
        let swim = action_msg(UserAction::SwimTogether);
        for roll in [0.0, 0.5, 0.99] {
            assert_eq!(taste_roll(&swim, &p, 0.0, roll), None, "{roll}");
        }
    }

    /// Spec 2026-12-14-outdoor-group-design.md §3: an outdoor-group action
    /// reads its own key first, then `outdoorsy` (`outdoor` as `love`,
    /// `indoor` as `dislike`), then `risky` for the three sea actions. The
    /// thrill and naturism groups and the general group never read it.
    #[test]
    fn the_outdoor_group_reads_outdoorsy() {
        use crate::events::{Outdoorsy, PersonaTraits, Taste};
        use Taste::{Dislike, Love, Neutral};
        let leans = |outdoorsy| PersonaTraits {
            outdoorsy,
            ..Default::default()
        };
        let (out, ind) = (leans(Outdoorsy::Outdoor), leans(Outdoorsy::Indoor));
        let no_roll = |a: &UserAction, p: &PersonaTraits| {
            let e = action_msg(a.clone());
            [0.0, 0.99]
                .into_iter()
                .all(|roll| taste_roll(&e, p, 0.0, roll).is_none())
        };

        // The actions with no key of their own.
        for a in [
            UserAction::WalkTogether,
            UserAction::JogTogether,
            UserAction::WorkoutTogether,
            UserAction::YogaTogether,
            UserAction::CycleTogether,
            UserAction::HikeTogether,
            UserAction::RideHorseTogether,
            UserAction::FishTogether,
            UserAction::CatchFishTogether,
            UserAction::FarmTogether,
            UserAction::StargazeTogether,
            UserAction::BbqTogether,
            UserAction::SunbatheTogether,
            UserAction::SwimTogether,
        ] {
            assert_eq!(taste_of(&a, &out), Some(Love), "{a:?}");
            assert_eq!(taste_of(&a, &ind), Some(Dislike), "{a:?}");
            assert!(no_roll(&a, &PersonaTraits::default()), "{a:?}");
            let e = action_msg(a.clone());
            assert_eq!(taste_roll(&e, &out, 0.0, 0.0), Some(ActionResponse::Accept));
            assert_eq!(
                taste_roll(&e, &ind, 0.0, 0.99),
                Some(ActionResponse::Refuse)
            );
        }

        // A swim reads `water` ahead of it.
        let p = PersonaTraits {
            water: Dislike,
            ..out.clone()
        };
        assert_eq!(taste_of(&UserAction::SwimTogether, &p), Some(Dislike));

        // The sea three: `sea_activities`, then `outdoorsy`, then `risky`.
        for a in [
            UserAction::SurfTogether,
            UserAction::WindsurfTogether,
            UserAction::ScubaDiveTogether,
        ] {
            let p = PersonaTraits {
                sea_activities: Love,
                ..ind.clone()
            };
            assert_eq!(taste_of(&a, &p), Some(Love), "{a:?}");
            let p = PersonaTraits {
                risky: Love,
                ..ind.clone()
            };
            assert_eq!(taste_of(&a, &p), Some(Dislike), "{a:?}");
            let p = PersonaTraits {
                risky: Dislike,
                ..out.clone()
            };
            assert_eq!(taste_of(&a, &p), Some(Love), "{a:?}");
            let p = PersonaTraits {
                risky: Love,
                ..Default::default()
            };
            assert_eq!(taste_of(&a, &p), Some(Love), "{a:?}");
        }

        // Camping: `camping`, then `outdoorsy`.
        let p = PersonaTraits {
            camping: Love,
            ..ind.clone()
        };
        assert_eq!(taste_of(&UserAction::CampTogether, &p), Some(Love));
        assert_eq!(taste_of(&UserAction::CampTogether, &ind), Some(Dislike));
        assert_eq!(taste_of(&UserAction::CampTogether, &out), Some(Love));

        // Her fear of heat lowers sunbathing one step.
        for (outdoorsy, want) in [
            (Outdoorsy::Outdoor, Neutral),
            (Outdoorsy::Neutral, Dislike),
            (Outdoorsy::Indoor, Dislike),
        ] {
            let p = PersonaTraits {
                fear_heat: true,
                ..leans(outdoorsy)
            };
            assert_eq!(
                taste_of(&UserAction::SunbatheTogether, &p),
                Some(want),
                "{outdoorsy:?}"
            );
        }
        let p = PersonaTraits {
            fear_heat: true,
            ..out.clone()
        };
        assert!(no_roll(&UserAction::SunbatheTogether, &p));

        // Thrill and naturism actions done outdoors read their own group's key.
        for a in [UserAction::SkiTogether, UserAction::RockClimbTogether] {
            let p = PersonaTraits {
                risky: Love,
                ..ind.clone()
            };
            assert_eq!(taste_of(&a, &p), Some(Love), "{a:?}");
            assert_eq!(taste_of(&a, &out), Some(Neutral), "{a:?}");
        }
        for a in [UserAction::StreakTogether, UserAction::YogaNakedTogether] {
            let p = PersonaTraits {
                naturism: Love,
                ..ind.clone()
            };
            assert_eq!(taste_of(&a, &p), Some(Love), "{a:?}");
            assert_eq!(taste_of(&a, &out), Some(Neutral), "{a:?}");
        }

        // The general group reads none.
        for a in [
            UserAction::HotSpringTogether,
            UserAction::MassageTogether,
            UserAction::SingTogether,
            UserAction::DrinkTogether,
        ] {
            assert_eq!(taste_of(&a, &out), None, "{a:?}");
            assert_eq!(taste_of(&a, &ind), None, "{a:?}");
        }
    }

    /// §6.3: `jewelry` reads a give of jewellery ahead of `loves_money`, and
    /// a necklace or earrings she is asked to wear; nothing else.
    #[test]
    fn jewelry_reads_jewellery_given_and_worn() {
        use crate::events::{PersonaTraits, Taste};
        use crate::types::{Accessory, GivenItem};
        use Taste::*;
        let give = |item| UserAction::Give {
            item,
            name: None,
            quantity: 1,
        };
        let jewels = [GivenItem::Jewelry, GivenItem::Necklace, GivenItem::Gem];
        for loves_money in [false, true] {
            for jewelry in [Love, Neutral, Dislike] {
                let p = PersonaTraits {
                    jewelry,
                    loves_money,
                    ..Default::default()
                };
                let fallback = loves_money.then_some(Love);
                for item in jewels {
                    let want = if jewelry == Neutral {
                        fallback
                    } else {
                        Some(jewelry)
                    };
                    assert_eq!(taste_of(&give(item), &p), want, "{item:?} {jewelry:?}");
                }
                // Any other valuable is `loves_money`'s, and food is no one's.
                for item in [GivenItem::Watch, GivenItem::Shoes, GivenItem::Handbag] {
                    assert_eq!(taste_of(&give(item), &p), fallback, "{item:?}");
                }
                assert_eq!(taste_of(&give(GivenItem::Food), &p), None);
                for accessory in Accessory::ALL {
                    let worn = matches!(accessory, Accessory::Necklace | Accessory::Earrings);
                    let want = (worn && jewelry != Neutral).then_some(jewelry);
                    let a = UserAction::AskWearAccessory { accessory };
                    assert_eq!(taste_of(&a, &p), want, "{accessory:?} {jewelry:?}");
                }
            }
        }
    }

    /// Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §1: her platform is a `love`, `none` a
    /// `dislike`, and a world without `gaming` refuses before the judge.
    #[test]
    fn an_internet_cafe_reads_gaming_and_needs_its_world() {
        use crate::events::{PersonaTraits, Setting, Taste};
        for (gamer, taste) in [
            (Some(true), Some(Taste::Love)),
            (Some(false), Some(Taste::Dislike)),
            (None, None),
        ] {
            let p = PersonaTraits {
                gamer,
                ..Default::default()
            };
            assert_eq!(taste_of(&UserAction::InternetCafeTogether, &p), taste);
        }
        let ask = action_msg(UserAction::InternetCafeTogether);
        assert!(!world_ruled_out(&ask, Setting::Modern));
        assert!(!world_ruled_out(&ask, Setting::Dream));
        assert!(world_ruled_out(&ask, Setting::Fantasy));
        assert!(world_ruled_out(&ask, Setting::GreatDepression));
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §5: `camping` reads `camp_together` alone.
    #[test]
    fn camping_reads_camp_together() {
        use crate::events::{PersonaTraits, Taste};
        for camping in [Taste::Love, Taste::Neutral, Taste::Dislike] {
            let p = PersonaTraits {
                camping,
                ..Default::default()
            };
            assert_eq!(taste_of(&UserAction::CampTogether, &p), Some(camping));
            assert_eq!(taste_of(&UserAction::HikeTogether, &p), None);
        }
        let camp = action_msg(UserAction::CampTogether);
        for roll in [0.0, 0.5, 0.99] {
            assert_eq!(
                taste_roll(&camp, &PersonaTraits::default(), 0.0, roll),
                None
            );
        }
        let hater = PersonaTraits {
            camping: Taste::Dislike,
            ..Default::default()
        };
        assert_eq!(
            taste_roll(&camp, &hater, 0.0, 0.99),
            Some(ActionResponse::Refuse)
        );
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §4.3: a world without `car_buying_together` refuses
    /// `buy_car_together` before the judge; the other five fit every world.
    /// `drowned_world` and `last_train` lack it too (spec 2026-12-10-break-
    /// up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-
    /// design.md §6.1).
    #[test]
    fn buy_car_follows_the_world_classes() {
        use crate::events::{Setting, WorldClass};
        let buy = action_msg(UserAction::BuyCarTogether);
        for s in Setting::ALL {
            let lacks = s.class() == WorldClass::Fantasy
                || matches!(
                    s,
                    Setting::CommunistUtopia | Setting::DrownedWorld | Setting::LastTrain
                );
            assert_eq!(world_ruled_out(&buy, s), lacks, "{s:?}");
        }
        for s in [
            Setting::IndustrialRevolution,
            Setting::Wasteland,
            Setting::Modern,
            Setting::Cyberpunk,
            Setting::Space,
            Setting::Dream,
        ] {
            assert!(!world_ruled_out(&buy, s), "{s:?}");
        }
        for a in [
            UserAction::SparTogether,
            UserAction::QuarrelTogether,
            UserAction::CampTogether,
            UserAction::BbqTogether,
            UserAction::HuntTogether,
        ] {
            for s in Setting::ALL {
                assert!(!world_ruled_out(&action_msg(a.clone()), s), "{a:?} {s:?}");
            }
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §4.2: a barbecue is rolled as a meal is, on
    /// `gluttony` and `diet`; `fear_heat` does not read it.
    #[test]
    fn a_barbecue_rolls_as_a_meal() {
        use crate::needs::Habits;
        let bbq = action_msg(UserAction::BbqTogether);
        let meal = action_msg(UserAction::TreatMeal);
        for (h, refused) in [
            (
                Habits {
                    gluttony: Some(false),
                    ..Habits::default()
                },
                true,
            ),
            (
                Habits {
                    diet: Some(true),
                    ..Habits::default()
                },
                true,
            ),
            (Habits::default(), false),
        ] {
            let p = with_habits(h);
            assert_eq!(refuses_give(&bbq, &p, 0.99), refused, "{h:?}");
            assert_eq!(refuses_give(&bbq, &p, 0.99), refuses_give(&meal, &p, 0.99));
        }
        let hot = crate::events::PersonaTraits {
            fear_heat: true,
            ..Default::default()
        };
        assert!(!refuses_give(&bbq, &hot, 0.99));
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §4: seafood is rolled as a barbecue is, on `gluttony` and `diet`.
    #[test]
    fn seafood_rolls_as_a_barbecue() {
        use crate::needs::Habits;
        let seafood = action_msg(UserAction::SeafoodTogether);
        let bbq = action_msg(UserAction::BbqTogether);
        for (h, refused) in [
            (
                Habits {
                    gluttony: Some(false),
                    ..Habits::default()
                },
                true,
            ),
            (
                Habits {
                    diet: Some(true),
                    ..Habits::default()
                },
                true,
            ),
            (Habits::default(), false),
        ] {
            let p = with_habits(h);
            assert_eq!(refuses_give(&seafood, &p, 0.99), refused, "{h:?}");
            assert!(!refuses_give(&seafood, &p, 0.0), "{h:?}");
            assert_eq!(
                refuses_give(&seafood, &p, 0.99),
                refuses_give(&bbq, &p, 0.99)
            );
        }
        let hot = crate::events::PersonaTraits {
            fear_heat: true,
            ..Default::default()
        };
        assert!(!refuses_give(&seafood, &hot, 0.99));
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §4: farming and catching fish read no taste key; catching fish naked
    /// reads `naturism` as a naked hike does; none of the four is world-bound,
    /// in water, or gated on romance.
    #[test]
    fn the_four_together_actions_read_what_their_mirrors_read() {
        use crate::events::{PersonaTraits, Setting, Taste};
        let all = |t: Taste| PersonaTraits {
            dance: t,
            naturism: t,
            risky: t,
            bet: t,
            fighting: t,
            camping: t,
            ..Default::default()
        };
        for a in [
            UserAction::FarmTogether,
            UserAction::CatchFishTogether,
            UserAction::SeafoodTogether,
        ] {
            for t in [Taste::Love, Taste::Dislike] {
                assert_eq!(taste_of(&a, &all(t)), None, "{a:?}");
            }
        }
        for t in [Taste::Love, Taste::Neutral, Taste::Dislike] {
            let p = PersonaTraits {
                naturism: t,
                ..Default::default()
            };
            assert_eq!(taste_of(&UserAction::CatchFishNakedTogether, &p), Some(t));
            assert_eq!(
                taste_of(&UserAction::CatchFishNakedTogether, &p),
                taste_of(&UserAction::HikeNakedTogether, &p)
            );
        }
        // In the world without clothes it rolls nothing, and in the battle
        // maidens' world a neutral key reads `love`, as for a naked hike.
        for s in [Setting::Unclothed, Setting::BattleMaidens] {
            let p = PersonaTraits {
                setting: s.into(),
                ..Default::default()
            };
            assert_eq!(
                taste_of(&UserAction::CatchFishNakedTogether, &p),
                taste_of(&UserAction::HikeNakedTogether, &p),
                "{s:?}"
            );
        }
        for a in [
            UserAction::FarmTogether,
            UserAction::CatchFishTogether,
            UserAction::CatchFishNakedTogether,
            UserAction::SeafoodTogether,
        ] {
            let e = action_msg(a.clone());
            for s in Setting::ALL {
                assert!(!world_ruled_out(&e, s), "{a:?} {s:?}");
            }
            for roll in [0.0, 0.99] {
                assert!(!period_refuses(&e, true, roll), "{a:?} is not in water");
            }
            assert!(!together_ruled_out(&e, true, 0.0), "{a:?}");
            assert!(!romance_ruled_out(&e, 0.0), "{a:?}");
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §5: the two games read `bet` when it is `love` or `dislike` and
    /// nothing otherwise, never `risky`; the cooking challenge reads no key.
    #[test]
    fn the_two_games_read_bet_alone_and_the_cooking_challenge_reads_nothing() {
        use crate::events::{PersonaTraits, Taste::*};
        use crate::needs::Habits;
        for a in [UserAction::PlayMahjong, UserAction::PlayPoker] {
            let e = action_msg(a.clone());
            let lover = PersonaTraits {
                bet: Love,
                risky: Dislike,
                ..Default::default()
            };
            assert_eq!(
                taste_roll(&e, &lover, 0.0, 0.0),
                Some(ActionResponse::Accept)
            );
            assert_eq!(
                taste_roll(&e, &lover, 0.0, LOVER_ACCEPT - 1e-9),
                Some(ActionResponse::Accept),
                "{a:?}"
            );
            assert_eq!(taste_roll(&e, &lover, 0.0, LOVER_ACCEPT), None, "{a:?}");
            let hater = PersonaTraits {
                bet: Dislike,
                risky: Love,
                ..Default::default()
            };
            assert_eq!(
                taste_roll(&e, &hater, 0.0, UNUSED_SUBSTANCE_ACCEPT),
                Some(ActionResponse::Refuse),
                "{a:?}"
            );
            assert_eq!(
                taste_roll(&e, &hater, 0.0, UNUSED_SUBSTANCE_ACCEPT - 1e-9),
                None,
                "{a:?}"
            );
            // A neutral or absent `bet` rolls nothing, whatever `risky` says.
            for risky in [Love, Neutral, Dislike] {
                let p = PersonaTraits {
                    risky,
                    ..Default::default()
                };
                assert_eq!(taste_of(&a, &p), None, "{a:?} {risky:?}");
                for roll in [0.0, 0.99] {
                    assert_eq!(taste_roll(&e, &p, 0.0, roll), None, "{a:?} {risky:?}");
                }
            }
        }
        let cook_off = action_msg(UserAction::ChallengeCooking);
        for t in [Love, Dislike] {
            let p = PersonaTraits {
                dance: t,
                naturism: t,
                risky: t,
                bet: t,
                fighting: t,
                camping: t,
                ..Default::default()
            };
            assert_eq!(taste_of(&UserAction::ChallengeCooking, &p), None);
            for roll in [0.0, 0.99] {
                assert_eq!(taste_roll(&cook_off, &p, 0.0, roll), None);
            }
        }
        // Not a meal: the habit roll does not read it, nor the two games.
        let no_cooking = with_habits(Habits {
            cooking: Some(false),
            gluttony: Some(false),
            diet: Some(true),
            ..Habits::default()
        });
        for a in [
            UserAction::ChallengeCooking,
            UserAction::PlayMahjong,
            UserAction::PlayPoker,
        ] {
            let e = action_msg(a.clone());
            assert!(!refuses_give(&e, &no_cooking, 0.99), "{a:?}");
            for s in crate::events::Setting::ALL {
                assert!(!world_ruled_out(&e, s), "{a:?} {s:?}");
            }
            assert!(!romance_ruled_out(&e, 0.0), "{a:?}");
        }
    }

    /// Spec 2026-12-06 §2.2: a hot pot is a dish she takes, but the habit
    /// roll reads it on `hotpot` and `diet`, never on `gluttony`.
    #[test]
    fn a_hotpot_rolls_on_hotpot_and_diet() {
        use crate::needs::Habits;
        let hotpot = action_msg(UserAction::HotpotTogether);
        assert_eq!(
            UserAction::HotpotTogether.consumed(),
            Some((crate::types::GivenItem::Cuisine, 1))
        );
        let with = |h: Habits| refuses_give(&hotpot, &with_habits(h), 0.99);
        assert!(with(Habits {
            hotpot: Some(false),
            ..Habits::default()
        }));
        assert!(with(Habits {
            diet: Some(true),
            hotpot: Some(true),
            ..Habits::default()
        }));
        assert!(!with(Habits {
            gluttony: Some(false),
            ..Habits::default()
        }));
        assert!(!with(Habits {
            hotpot: Some(true),
            ..Habits::default()
        }));
        assert!(!with(Habits::default()));
        assert!(!refuses_give(
            &hotpot,
            &with_habits(Habits {
                hotpot: Some(false),
                ..Habits::default()
            }),
            0.1
        ));
        // A give of a dish still reads `gluttony`, not `hotpot`.
        let dish = action_msg(UserAction::Give {
            item: crate::types::GivenItem::Cuisine,
            name: None,
            quantity: 1,
        });
        assert!(!refuses_give(
            &dish,
            &with_habits(Habits {
                hotpot: Some(false),
                ..Habits::default()
            }),
            0.99
        ));
        assert!(refuses_give(
            &dish,
            &with_habits(Habits {
                gluttony: Some(false),
                ..Habits::default()
            }),
            0.99
        ));
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §2.2: a `bet` reads `bet` when it is `love` or `dislike`, `risky`
    /// otherwise.
    #[test]
    fn bet_reads_bet_before_risky() {
        use crate::events::{PersonaTraits, Taste::*};
        let e = action_msg(UserAction::Bet);
        let p = PersonaTraits {
            bet: Love,
            risky: Dislike,
            ..Default::default()
        };
        assert_eq!(taste_roll(&e, &p, 0.0, 0.1), Some(ActionResponse::Accept));
        assert_eq!(taste_roll(&e, &p, 0.0, 0.9), None);
        let p = PersonaTraits {
            bet: Neutral,
            risky: Dislike,
            ..Default::default()
        };
        assert_eq!(taste_roll(&e, &p, 0.0, 0.9), Some(ActionResponse::Refuse));
        let p = PersonaTraits {
            bet: Dislike,
            risky: Love,
            ..Default::default()
        };
        assert_eq!(taste_roll(&e, &p, 0.0, 0.9), Some(ActionResponse::Refuse));
        assert_eq!(taste_roll(&e, &p, 0.0, 0.1), None);
    }

    /// Spec 2026-12-08 §2.3: `loves_money` takes a tip and a valuable, not a
    /// consumable.
    #[test]
    fn loves_money_takes_a_tip_and_a_valuable() {
        use crate::events::PersonaTraits;
        use crate::types::GivenItem;
        let give = |item| {
            action_msg(UserAction::Give {
                item,
                name: None,
                quantity: 1,
            })
        };
        let tip = action_msg(UserAction::Tip { amount_usd: 5.0 });
        let car = give(GivenItem::Car);
        let knife = give(GivenItem::Knife);
        let gun = give(GivenItem::Gun);
        // An instrument and the three albums are valuables too (spec
        // 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
        // four-give-items-and-two-life-events-design.md §6).
        let instrument = give(GivenItem::Instrument);
        let cassette = give(GivenItem::Cassette);
        let cd = give(GivenItem::Cd);
        let vinyl = give(GivenItem::Vinyl);
        let milk_tea = give(GivenItem::MilkTea);
        let greedy = PersonaTraits {
            loves_money: true,
            ..Default::default()
        };
        for e in [
            &tip,
            &car,
            &knife,
            &gun,
            &instrument,
            &cassette,
            &cd,
            &vinyl,
        ] {
            assert_eq!(
                taste_roll(e, &greedy, 0.0, 0.0),
                Some(ActionResponse::Accept),
                "{e:?}"
            );
            assert_eq!(
                taste_roll(e, &greedy, 0.0, LOVER_ACCEPT - 1e-9),
                Some(ActionResponse::Accept),
                "{e:?}"
            );
            assert_eq!(taste_roll(e, &greedy, 0.0, LOVER_ACCEPT), None, "{e:?}");
            assert_eq!(taste_roll(e, &greedy, 0.0, 0.99), None, "{e:?}");
        }
        for roll in [0.0, 0.5, 0.99] {
            assert_eq!(taste_roll(&milk_tea, &greedy, 0.0, roll), None);
            for e in [&tip, &car, &milk_tea, &instrument, &cassette, &cd, &vinyl] {
                assert_eq!(
                    taste_roll(e, &PersonaTraits::default(), 0.0, roll),
                    None,
                    "{e:?}"
                );
            }
        }
    }

    /// Spec 2026-12-08 §2.4: a fear makes her refuse its actions two times
    /// in three, as a `dislike` does.
    #[test]
    fn the_fears_refuse_their_actions() {
        use crate::events::{PersonaTraits, Taste::*};
        let cold = [UserAction::SkiTogether, UserAction::SkiNakedTogether];
        let heat = [
            UserAction::SaunaTogether,
            UserAction::HotSpringTogether,
            UserAction::HotSpringNakedTogether,
            UserAction::SunbatheTogether,
        ];
        let afraid_of_cold = PersonaTraits {
            fear_cold: true,
            ..Default::default()
        };
        let afraid_of_heat = PersonaTraits {
            fear_heat: true,
            ..Default::default()
        };
        for (actions, afraid, other) in [
            (&cold[..], &afraid_of_cold, &afraid_of_heat),
            (&heat[..], &afraid_of_heat, &afraid_of_cold),
        ] {
            for a in actions {
                let e = action_msg(a.clone());
                assert_eq!(
                    taste_roll(&e, afraid, 0.0, UNUSED_SUBSTANCE_ACCEPT - 1e-9),
                    None,
                    "{a:?}"
                );
                assert_eq!(
                    taste_roll(&e, afraid, 0.0, UNUSED_SUBSTANCE_ACCEPT),
                    Some(ActionResponse::Refuse),
                    "{a:?}"
                );
                assert_eq!(taste_roll(&e, afraid, 0.0, 0.0), None, "{a:?}");
                // The other fear reads as today: nothing for these, but the
                // taste key a ski or a naturism twin already has.
                let today = taste_roll(&e, &PersonaTraits::default(), 0.0, 0.99);
                assert_eq!(taste_roll(&e, other, 0.0, 0.99), today, "{a:?}");
                assert_eq!(today, None, "{a:?}");
            }
        }
        // A taste key already reading the action is lowered one step.
        let ski = action_msg(UserAction::SkiTogether);
        let fears_and_loves_risk = PersonaTraits {
            fear_cold: true,
            risky: Love,
            ..Default::default()
        };
        assert_eq!(taste_roll(&ski, &fears_and_loves_risk, 0.0, 0.1), None);
        assert_eq!(taste_roll(&ski, &fears_and_loves_risk, 0.0, 0.9), None);
        let naked_ski = action_msg(UserAction::SkiNakedTogether);
        let fears_and_dislikes_naturism = PersonaTraits {
            fear_cold: true,
            naturism: Dislike,
            ..Default::default()
        };
        assert_eq!(
            taste_roll(&naked_ski, &fears_and_dislikes_naturism, 0.0, 0.9),
            Some(ActionResponse::Refuse)
        );
        // Without the fear a loved ski still accepts, and a lowered one does
        // not.
        let loves_risk = PersonaTraits {
            risky: Love,
            ..Default::default()
        };
        assert_eq!(
            taste_roll(&ski, &loves_risk, 0.0, 0.1),
            Some(ActionResponse::Accept)
        );
    }

    /// Spec 2026-12-08 §2.4: a hot pot is rolled once, by the habit roll,
    /// whether the reason is `hotpot`, `diet` or `fear_heat`.
    #[test]
    fn hotpot_rolls_once_for_heat_and_diet() {
        use crate::events::PersonaTraits;
        use crate::needs::Habits;
        let hotpot = action_msg(UserAction::HotpotTogether);
        let afraid = PersonaTraits {
            fear_heat: true,
            ..Default::default()
        };
        let afraid_and_dieting = PersonaTraits {
            fear_heat: true,
            habits: Habits {
                diet: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };
        for p in [&afraid, &afraid_and_dieting] {
            assert!(refuses_give(&hotpot, p, 0.5));
            assert!(!refuses_give(&hotpot, p, 0.0));
            assert_eq!(taste_roll(&hotpot, p, 0.0, 0.9), None);
            assert_eq!(taste_roll(&hotpot, p, 0.0, 0.0), None);
        }
        // The cold fear and a persona with neither reason do not roll it.
        for p in [
            PersonaTraits {
                fear_cold: true,
                ..Default::default()
            },
            PersonaTraits::default(),
        ] {
            assert!(!refuses_give(&hotpot, &p, 0.99));
        }
        // A fear is no reason to refuse a give of a dish.
        let dish = action_msg(UserAction::Give {
            item: crate::types::GivenItem::Cuisine,
            name: None,
            quantity: 1,
        });
        assert!(!refuses_give(&dish, &afraid, 0.99));
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §2.2: a together action is ruled out when
    /// its event fits none of her worlds, and a world without clothes or
    /// without toilets among them rules out for them all, in either order.
    #[test]
    fn several_worlds_rule_out_what_none_has_and_what_one_forbids() {
        use crate::events::{Setting, Worlds};
        use crate::types::{ItemKind, WearStyle};
        let fight = action_msg(UserAction::FightTogether);
        let cycle = action_msg(UserAction::CycleTogether);
        let mixed = Worlds::of(&[Setting::Modern, Setting::Fantasy]);
        assert!(world_ruled_out(&fight, Setting::Modern));
        assert!(world_ruled_out(&cycle, Setting::Fantasy));
        assert!(!world_ruled_out(&fight, mixed));
        assert!(!world_ruled_out(&cycle, mixed));
        let old = Worlds::of(&[Setting::Fantasy, Setting::Paleolithic]);
        assert!(world_ruled_out(&cycle, old));
        assert!(!world_ruled_out(&fight, old));
        // A premise brings no list: over `fantasy` it adds no bicycle, and
        // premises with no place among them have `modern`'s.
        let night = Worlds::of(&[Setting::Fantasy, Setting::EternalNight]);
        assert!(!world_ruled_out(&cycle, Setting::EternalNight));
        assert!(world_ruled_out(&cycle, night));
        assert!(!world_ruled_out(&fight, night));
        let premises = Worlds::of(&[Setting::Artists, Setting::EternalNight]);
        assert!(!world_ruled_out(&cycle, premises));
        assert!(world_ruled_out(&fight, premises));

        let clothing = [
            UserAction::AskWear {
                style: Some(WearStyle::Underwear),
                name: None,
            },
            UserAction::AskWear {
                style: None,
                name: None,
            },
            UserAction::Strip,
            UserAction::AskStrip,
            UserAction::Gift {
                kind: ItemKind::Clothing,
                name: "红色旗袍".into(),
            },
        ];
        let toilet = UserAction::ToiletTogether;
        for bare in [
            Worlds::of(&[Setting::Shang, Setting::Unclothed]),
            Worlds::of(&[Setting::Unclothed, Setting::Shang]),
            Worlds::of(&[Setting::Modern, Setting::BattleMaidens, Setting::Unclothed]),
        ] {
            for a in &clothing {
                assert!(world_ruled_out(&action_msg(a.clone()), bare), "{a:?}");
            }
            assert!(!world_ruled_out(&action_msg(toilet.clone()), bare));
            assert!(!world_ruled_out(&action_msg(UserAction::Kiss), bare));
        }
        for dry in [
            Worlds::of(&[Setting::Modern, Setting::NoToilets]),
            Worlds::of(&[Setting::NoToilets, Setting::Modern]),
        ] {
            assert!(world_ruled_out(&action_msg(toilet.clone()), dry));
            for a in &clothing {
                assert!(!world_ruled_out(&action_msg(a.clone()), dry), "{a:?}");
            }
        }
        let both = Worlds::of(&[Setting::NoToilets, Setting::Unclothed]);
        assert!(world_ruled_out(&action_msg(toilet.clone()), both));
        assert!(world_ruled_out(&action_msg(UserAction::Strip), both));
        let neither = Worlds::of(&[Setting::Shang, Setting::Modern]);
        assert!(!world_ruled_out(&action_msg(toilet), neither));
        for a in &clothing {
            assert!(!world_ruled_out(&action_msg(a.clone()), neither), "{a:?}");
        }
    }

    /// §2.2: a neutral `naturism` reads `love` with `battle_maidens` or
    /// `body_cult` among her worlds and stays neutral without; with
    /// `unclothed` beside them no naturism roll is made.
    #[test]
    fn the_naturism_reading_of_several_worlds() {
        use crate::events::{PersonaTraits, Setting, Taste, Worlds};
        let dip = action_msg(UserAction::SkinnyDipTogether);
        let in_worlds = |settings: &[Setting], naturism| PersonaTraits {
            setting: Worlds::of(settings),
            naturism,
            ..Default::default()
        };
        let yes = Some(ActionResponse::Accept);
        for bare in [Setting::BattleMaidens, Setting::BodyCult] {
            for settings in [[Setting::Modern, bare], [bare, Setting::Modern]] {
                let p = in_worlds(&settings, Taste::Neutral);
                assert_eq!(taste_roll(&dip, &p, 0.0, 0.0), yes, "{settings:?}");
                assert_eq!(taste_roll(&dip, &p, 0.0, 0.99), None, "{settings:?}");
                // The card's own word stays.
                let p = in_worlds(&settings, Taste::Dislike);
                assert_eq!(
                    taste_roll(&dip, &p, 0.0, 0.99),
                    Some(ActionResponse::Refuse),
                    "{settings:?}"
                );
            }
            for settings in [[Setting::Unclothed, bare], [bare, Setting::Unclothed]] {
                for naturism in [Taste::Neutral, Taste::Love, Taste::Dislike] {
                    let p = in_worlds(&settings, naturism);
                    for roll in [0.0, 0.99] {
                        assert_eq!(taste_roll(&dip, &p, 0.0, roll), None, "{settings:?}");
                    }
                }
            }
        }
        let plain = in_worlds(&[Setting::Modern, Setting::Fantasy], Taste::Neutral);
        for roll in [0.0, 0.99] {
            assert_eq!(taste_roll(&dip, &plain, 0.0, roll), None);
        }
    }

    /// Spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §5.4: a `crime_city` card that writes
    /// neither key takes a crime and a bet as a lover of both does.
    #[test]
    fn crime_city_takes_a_crime_and_a_bet_as_love() {
        use crate::events::{PersonaTraits, Setting, Taste, Worlds};
        let city = Worlds::from(Setting::CrimeCity);
        let p = PersonaTraits {
            setting: city,
            risky: city.risky(Taste::Neutral),
            loves_stealing: city.loves_stealing(None),
            ..Default::default()
        };
        for a in [UserAction::CommitCrimeTogether, UserAction::Bet] {
            let msg = action_msg(a.clone());
            assert_eq!(
                taste_roll(&msg, &p, 0.0, LOVER_ACCEPT - 1e-9),
                Some(ActionResponse::Accept),
                "{a:?}"
            );
        }
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §4: `loves_stealing` reads a
    /// `commit_crime_together` as `love`, in place of `risky`, and no other
    /// action.
    #[test]
    fn loves_stealing_takes_a_crime_over_risky() {
        use crate::events::{PersonaTraits, Taste};
        let crime = action_msg(UserAction::CommitCrimeTogether);
        let thief = |risky| PersonaTraits {
            loves_stealing: true,
            risky,
            ..Default::default()
        };
        for risky in [Taste::Love, Taste::Neutral, Taste::Dislike] {
            let p = thief(risky);
            assert_eq!(
                taste_roll(&crime, &p, 0.0, 0.0),
                Some(ActionResponse::Accept),
                "{risky:?}"
            );
            assert_eq!(
                taste_roll(&crime, &p, 0.0, LOVER_ACCEPT - 1e-9),
                Some(ActionResponse::Accept),
                "{risky:?}"
            );
            for roll in [LOVER_ACCEPT, 0.99] {
                assert_eq!(taste_roll(&crime, &p, 0.0, roll), None, "{risky:?} {roll}");
            }
        }
        // Without the key the crime reads `risky`, as the thrill group does.
        let wary = PersonaTraits {
            risky: Taste::Dislike,
            ..Default::default()
        };
        assert_eq!(
            taste_roll(&crime, &wary, 0.0, 0.99),
            Some(ActionResponse::Refuse)
        );
        // The key reaches no other action: the rest of the thrill group
        // still reads `risky`, and an action no key reads is left alone.
        let adventure = action_msg(UserAction::AdventureTogether);
        assert_eq!(
            taste_roll(&adventure, &thief(Taste::Dislike), 0.0, 0.99),
            Some(ActionResponse::Refuse)
        );
        for roll in [0.0, 0.99] {
            assert_eq!(
                taste_roll(&adventure, &thief(Taste::Neutral), 0.0, roll),
                None
            );
            assert_eq!(
                taste_roll(
                    &action_msg(UserAction::Kiss),
                    &thief(Taste::Neutral),
                    0.0,
                    roll
                ),
                None
            );
        }
    }

    /// A `give` of one `item`.
    fn give_msg(item: crate::types::GivenItem) -> Event {
        action_msg(UserAction::Give {
            item,
            name: None,
            quantity: 1,
        })
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §5.1, row for row: what
    /// each of the two worlds refuses before the judge, alone and over a
    /// place that has the thing, and what every other world lets through.
    #[test]
    fn a_world_refuses_what_it_says_does_not_exist() {
        use crate::events::{Setting, Worlds};
        use crate::types::GivenItem;
        let gun = give_msg(GivenItem::Gun);
        let knife = give_msg(GivenItem::Knife);
        let fight = action_msg(UserAction::FightTogether);
        let hunt = action_msg(UserAction::HuntTogether);
        let spar = action_msg(UserAction::SparTogether);
        let camera = give_msg(GivenItem::Camera);
        // The world and what it refuses; `fantasy` has all of it.
        let rows: [(Setting, Vec<&Event>); 2] = [
            (Setting::NoFirearms, vec![&gun]),
            (Setting::Atlantis, vec![&fight, &knife, &gun]),
        ];
        let all = [&gun, &knife, &fight, &hunt, &spar, &camera];
        let place = Setting::Fantasy;
        for e in all {
            assert!(!world_ruled_out(e, place), "{e:?}");
        }
        for (world, refused) in &rows {
            for worlds in [
                Worlds::from(*world),
                Worlds::of(&[place, *world]),
                Worlds::of(&[*world, place]),
                Worlds::of(&[Setting::Dream, *world, Setting::WartimeSpy]),
            ] {
                for e in refused {
                    assert!(world_ruled_out(e, worlds), "{e:?} in {worlds:?}");
                }
            }
            // Over a place that has them, it refuses nothing else.
            let over = Worlds::of(&[place, *world]);
            for e in all {
                assert_eq!(
                    world_ruled_out(e, over),
                    refused.iter().any(|r| std::ptr::eq(*r, e)),
                    "{e:?} in {over:?}"
                );
            }
        }
        // Every other world lets each through as it did.
        for s in Setting::ALL {
            assert_eq!(
                world_ruled_out(&gun, s),
                matches!(s, Setting::NoFirearms | Setting::Atlantis),
                "{s:?}"
            );
            assert_eq!(world_ruled_out(&knife, s), s == Setting::Atlantis, "{s:?}");
            for e in [&hunt, &spar, &camera] {
                assert!(!world_ruled_out(e, s), "{e:?} in {s:?}");
            }
        }
        // A fight is refused in `atlantis` though it is a fantasy world, and
        // with it among her worlds whatever the others have; a fight is all
        // a world without firearms leaves alone.
        assert!(!world_ruled_out(&fight, Setting::Mesopotamia));
        assert!(world_ruled_out(&fight, Setting::Atlantis));
        assert!(world_ruled_out(
            &fight,
            Worlds::of(&[Setting::WartimeSpy, Setting::Atlantis])
        ));
        assert!(!world_ruled_out(
            &fight,
            Worlds::of(&[Setting::WartimeSpy, Setting::NoFirearms])
        ));
        assert!(!world_ruled_out(
            &knife,
            Worlds::of(&[Setting::WartimeSpy, Setting::NoFirearms])
        ));
    }

    /// An `ask_wear` of `style`, a `custom` one with a name.
    fn wear_msg(style: Option<crate::types::WearStyle>) -> Event {
        action_msg(UserAction::AskWear {
            style,
            name: (style == Some(crate::types::WearStyle::Custom)).then(|| "白衬衫".to_string()),
        })
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §5.3, row for row: an
    /// `ask_wear` of a style a clothing rule does not leave is refused
    /// before the judge, alone, over a place and per pair; an ask without a
    /// style, `strip`, `ask_strip` and a clothing `gift` are untouched.
    #[test]
    fn a_clothing_rule_refuses_an_ask_for_a_style_it_does_not_leave() {
        use crate::events::{Setting, Worlds};
        use crate::types::ItemKind;
        use crate::types::WearStyle::{self, *};
        let untouched = [
            wear_msg(None),
            action_msg(UserAction::Strip),
            action_msg(UserAction::AskStrip),
            action_msg(UserAction::Gift {
                kind: ItemKind::Clothing,
                name: "红色旗袍".into(),
            }),
        ];
        // The rule and the styles that remain under it.
        let rows: [(Setting, Vec<WearStyle>); 3] = [
            (
                Setting::NoUnderwear,
                WearStyle::ALL
                    .into_iter()
                    .filter(|s| !matches!(s, Underwear | Lingerie))
                    .collect(),
            ),
            (
                Setting::NoOuterwear,
                vec![Underwear, Lingerie, SexyPajamas, Swimsuit, Bathrobe, Towel],
            ),
            (Setting::LeafClothes, vec![Leaves, Leaf]),
        ];
        for (rule, remain) in &rows {
            for worlds in [
                Worlds::from(*rule),
                Worlds::of(&[Setting::Modern, *rule]),
                Worlds::of(&[*rule, Setting::Fantasy]),
                Worlds::of(&[Setting::Dream, *rule, Setting::Seaside]),
            ] {
                for style in WearStyle::ALL {
                    assert_eq!(
                        world_ruled_out(&wear_msg(Some(style)), worlds),
                        !remain.contains(&style),
                        "{style:?} in {worlds:?}"
                    );
                }
                for e in &untouched {
                    assert!(!world_ruled_out(e, worlds), "{e:?} in {worlds:?}");
                }
            }
        }
        // `custom`, with a name or without one.
        for name in [Some("白衬衫".to_string()), None] {
            let custom = action_msg(UserAction::AskWear {
                style: Some(Custom),
                name,
            });
            assert!(!world_ruled_out(&custom, Setting::NoUnderwear));
            assert!(world_ruled_out(&custom, Setting::NoOuterwear));
            assert!(world_ruled_out(&custom, Setting::LeafClothes));
        }
        // Per pair, in either order: the styles both rules leave.
        for (a, b, remain) in [
            (
                Setting::NoUnderwear,
                Setting::NoOuterwear,
                vec![SexyPajamas, Swimsuit, Bathrobe, Towel],
            ),
            (
                Setting::NoUnderwear,
                Setting::LeafClothes,
                vec![Leaves, Leaf],
            ),
            (Setting::NoOuterwear, Setting::LeafClothes, vec![]),
        ] {
            for worlds in [Worlds::of(&[a, b]), Worlds::of(&[b, a])] {
                for style in WearStyle::ALL {
                    assert_eq!(
                        world_ruled_out(&wear_msg(Some(style)), worlds),
                        !remain.contains(&style),
                        "{style:?} in {worlds:?}"
                    );
                }
                for e in &untouched {
                    assert!(!world_ruled_out(e, worlds), "{e:?} in {worlds:?}");
                }
            }
        }
        // Every other world with clothes refuses no style, the nature
        // places included (§4.3).
        for s in Setting::ALL {
            if rows.iter().any(|(rule, _)| *rule == s) || !s.has_clothes() {
                continue;
            }
            for worlds in [Worlds::from(s), Worlds::of(&[Setting::Modern, s])] {
                for style in WearStyle::ALL {
                    assert!(
                        !world_ruled_out(&wear_msg(Some(style)), worlds),
                        "{style:?} in {worlds:?}"
                    );
                }
            }
        }
        // With `unclothed` among them every ask is refused, whatever a rule
        // leaves, and so is everything else about clothes.
        for (rule, remain) in &rows {
            for worlds in [
                Worlds::of(&[Setting::Unclothed, *rule]),
                Worlds::of(&[*rule, Setting::Unclothed]),
            ] {
                for style in remain {
                    assert!(
                        world_ruled_out(&wear_msg(Some(*style)), worlds),
                        "{style:?} in {worlds:?}"
                    );
                }
                for e in &untouched {
                    assert!(world_ruled_out(e, worlds), "{e:?} in {worlds:?}");
                }
            }
        }
    }

    /// §5.3: in `no_underwear` the `underwear` key rolls nothing. Both asks
    /// the key reads are refused by the world, alone or among others, and
    /// the taste roll is made only on a turn no rule refused.
    #[test]
    fn the_asks_the_underwear_key_reads_are_refused_in_no_underwear() {
        use crate::events::{PersonaTraits, Setting, Taste, Worlds};
        use crate::types::WearStyle;
        for style in [WearStyle::Underwear, WearStyle::Lingerie] {
            let ask = wear_msg(Some(style));
            for worlds in [
                Worlds::from(Setting::NoUnderwear),
                Worlds::of(&[Setting::Modern, Setting::NoUnderwear]),
                Worlds::of(&[Setting::NoUnderwear, Setting::BattleMaidens]),
            ] {
                assert!(world_ruled_out(&ask, worlds), "{style:?} in {worlds:?}");
            }
            // Elsewhere the ask reaches the roll, and the key decides it.
            assert!(!world_ruled_out(&ask, Setting::Modern), "{style:?}");
            let loves = PersonaTraits {
                underwear: Taste::Love,
                ..Default::default()
            };
            assert_eq!(
                taste_roll(&ask, &loves, 0.0, 0.0),
                Some(ActionResponse::Accept),
                "{style:?}"
            );
        }
    }

    /// §6: the four items can be given in every world, the two that lack
    /// something included, and no habit rolls on them.
    #[test]
    fn an_instrument_and_an_album_are_given_everywhere() {
        use crate::events::Setting;
        use crate::needs::Habits;
        use crate::types::GivenItem;
        for item in [
            GivenItem::Instrument,
            GivenItem::Cassette,
            GivenItem::Cd,
            GivenItem::Vinyl,
            GivenItem::Shoes,
        ] {
            let e = give_msg(item);
            for s in Setting::ALL {
                assert!(!world_ruled_out(&e, s), "{item:?} in {s:?}");
            }
            assert!(is_valuable(item), "{item:?}");
            let abstinent = with_habits(Habits {
                smoking: Some(false),
                alcoholic: Some(false),
                drug: Some(false),
                coffee: Some(false),
                gluttony: Some(false),
                sugar: Some(false),
                ice: Some(false),
                milk_tea: Some(false),
                diet: Some(true),
                ..Habits::default()
            });
            assert!(!abstinent.habits.rolls_on(item), "{item:?}");
            assert_eq!(abstinent.habits.uses(item), None, "{item:?}");
            assert!(!refuses_give(&e, &abstinent, 0.99), "{item:?}");
        }
    }
}
