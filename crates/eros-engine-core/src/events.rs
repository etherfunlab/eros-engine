// SPDX-License-Identifier: AGPL-3.0-only
//! Life events: what may happen in the persona's day, and which one does
//! (spec 2026-10-15-life-events-v2-design.md §3–§5).

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::cycle::{self, CycleRows};
use crate::needs::{Habits, NeedLevel, Needs};
use crate::types::WearStyle;

const DAY: i64 = 24;

/// Where a kind sits (§3.1). `Short` and `Mid` are foreground incidents;
/// `Body` and `Trip` are background states that last days; the slot a row
/// under way takes is `EventKind::slot`'s, which gives `period` and
/// `period_scare` one of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventCategory {
    Short,
    Mid,
    Body,
    Trip,
}

impl EventCategory {
    /// Every category, in draw order.
    pub const ALL: [EventCategory; 4] = [
        EventCategory::Short,
        EventCategory::Mid,
        EventCategory::Body,
        EventCategory::Trip,
    ];

    /// A background lasts days, and incidents happen inside it.
    pub fn is_background(self) -> bool {
        matches!(self, EventCategory::Body | EventCategory::Trip)
    }
}

/// A category's weight in the first stage, and the hours before any of its
/// kinds can start again.
struct CategoryRule {
    weight: f64,
    cooldown_hours: i64,
}

fn category_rule(category: EventCategory) -> CategoryRule {
    let (weight, cooldown_hours) = match category {
        EventCategory::Short => (5.0, 0),
        EventCategory::Mid => (4.0, 0),
        EventCategory::Body => (0.5, 14 * DAY),
        EventCategory::Trip => (0.5, 7 * DAY),
    };
    CategoryRule {
        weight,
        cooldown_hours,
    }
}

/// The group of an action (spec 2026-11-27-together-action-groups-design.md §4.1;
/// spec 2026-12-01-ask-wear-design.md §5): a together action's, by the kind it
/// places, and an `ask_wear`'s, by its style. What the engine does with the
/// action follows from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionGroup {
    General,
    Nude,
    Thrill,
    /// Passion in the docs (spec 2026-11-27-passion-group-design.md §4).
    Sex,
    /// The everyday together actions done outdoors, the four in water among
    /// them. The taste roll reads `outdoorsy` on each; every other reader
    /// treats it as general (spec 2026-12-14-outdoor-group-design.md §2–§4).
    Outdoor,
}

/// How far the `fkk` flag undresses a together kind (spec 2026-12-05-fkk-and-
/// thrill-moves-design.md §6): `Half` is what a kind that has a naturism
/// counterpart gets, the clothes staying on, half undone (the counterpart is
/// the naked version); `Naked` is what a together kind without one gets, both
/// of them bare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undress {
    Half,
    Naked,
}

/// What happens to the persona.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    PoliceEncounter,
    AnimalEncounter,
    HitStranger,
    HitSuperior,
    HitClient,
    SuddenDesire,
    Showering,
    Bathing,
    OnTheWay,
    PeriodScare,
    PregnancyScare,
    GotBumped,
    WantQuarrel,
    WantQuarrelStranger,
    WantQuarrelSuperior,
    WantQuarrelClient,
    ScoldedByStranger,
    ScoldedBySuperior,
    ScoldedByClient,
    SawBag,
    SawClothes,
    AdmiringScenery,
    AdmiringArt,
    TakingSelfie,
    TempWork,
    ExMessage,
    GotHitByStranger,
    GotHitBySuperior,
    GotHitByClient,
    Breakup,
    WorkingOut,
    Reading,
    Gaming,
    AwayFromPhone,
    Unwell,
    Irritable,
    Busy,
    InBattle,
    Napping,
    OutShopping,
    BrosGathering,
    SisGathering,
    OnTheRoad,
    WatchingShow,
    HavingSex,
    WantToGoOut,
    WantToGoHome,
    Sick,
    Period,
    Hospitalized,
    PostSurgery,
    BusinessTrip,
    ShortTrip,
    LongTrip,
    HometownVisit,
    TakingSpace,
    FellOut,
    /// She was arrested and the user did not bail her out: written when the
    /// user declines her `bail_out` ask (spec 2026-12-13-five-accessories-
    /// shoes-six-card-keys-two-worlds-windsurf-five-life-events-served-model-
    /// and-card-v1-7-3-design.md §10.3). Twelve hours out of reach.
    TakenAway,
    /// She and the user are away together: written when the user accepts her
    /// `travel_together` ask.
    TravelingTogether,
    /// She undresses for the user and sends a picture (spec
    /// 2026-11-08-strip-and-world-setting-design.md §3).
    Strip,
    BirdEncounter,
    ExWantsBack,
    WantToQuitJob,
    PonderingLife,
    Streaking,
    WantToSeeSea,
    WantHotSpring,
    WantSauna,
    GotLost,
    Drinking,
    Smoking,
    SmokingWeed,
    JustHaveSex,
    Masturbating,
    /// She missed her ride: only on a trip.
    MissedRide,
    /// She is on a boat: only on a trip (spec 2026-11-19-vehicles-actions-
    /// species-design.md §2).
    OnABoat,
    /// She is on a cruise ship: only on a leisure trip.
    OnACruise,
    /// She is on a coach: only on a trip.
    OnABus,
    /// She is on a train: only on a trip.
    OnATrain,
    /// She is on a plane: only on a trip.
    OnAPlane,
    /// She is driving: only on a trip.
    Driving,
    /// She is in a taxi: only on a trip, in a modern world (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md §5).
    OnATaxi,
    /// She is in a carriage: only on a trip, in a fantasy world (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md §5).
    OnACarriage,
    /// She and the user take a bath together: written when the user accepts
    /// her `bathe_together` ask, or she accepts the user's `bath_together`.
    BathingTogether,
    /// She is out on a date with the user: written when the user's `date`
    /// invitation is accepted, and ended when the activity does.
    OnADate,
    /// She is in the bathroom for a few minutes: any world, not a machine.
    UsingToilet,
    /// It is raining where she is (spec 2026-12-08-card-v1-5-persona-keys-
    /// weather-rides-and-coat-design.md §4).
    Raining,
    /// It is snowing where she is: drawn only in December, January and
    /// February on her clock (spec 2026-12-08-card-v1-5-persona-keys-weather-
    /// rides-and-coat-design.md §4).
    Snowing,
    /// It is thundering where she is: drawn only while rain is her newest
    /// event and ended within the hour (spec 2026-12-09-world-classes-six-
    /// together-actions-leaf-makeup-thunder-design.md §7).
    Thundering,
    /// She is doing her makeup, or changing clothes: a female persona's, half
    /// an hour, and every picture while either is under way shows her half
    /// undone (spec 2026-12-09-world-classes-six-together-actions-leaf-
    /// makeup-thunder-design.md §6). She changes only in a world with clothes.
    DoingMakeup,
    ChangingClothes,
    /// An idea has just struck her, or she is creating something (spec
    /// 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-four-
    /// give-items-and-two-life-events-design.md §7): the idea makes the
    /// creating likelier, and both weigh more in a world of artists.
    FlashOfInspiration,
    Creating,
    /// She is watching television, listening to the radio or reading a
    /// newspaper: each in the worlds that have it (spec 2026-12-13-five-
    /// accessories-shoes-six-card-keys-two-worlds-windsurf-five-life-events-
    /// served-model-and-card-v1-7-3-design.md §9).
    WatchingTv,
    ListeningToRadio,
    ReadingNewspaper,
    /// She wants to go and play in the water, or to swim (§9.1): wishes, as
    /// `want_to_see_sea` is.
    WantToPlayWater,
    WantToSwim,
    /// She and the user shower together: written when she accepts the user's
    /// `shower_together`.
    ShoweringTogether,
    /// She and the user take a sauna together: written when she accepts the
    /// user's `sauna_together`.
    SaunaTogether,
    /// She and the user use the toilet together: written when she accepts the user's
    /// `toilet_together`.
    UsingToiletTogether,
    /// She and the user smoke together: written when she accepts the user's
    /// `smoke_together`.
    SmokingTogether,
    /// She and the user sleep side by side; she still answers: written when she accepts the user's
    /// `fall_asleep_together`.
    AsleepTogether,
    /// She and the user are in bed together: written when she accepts the user's
    /// `sex_together`.
    HavingSexTogether,
    /// She and the user take a walk together: written when she accepts the user's
    /// `walk_together`.
    WalkingTogether,
    /// She and the user smoke weed together: written when she accepts the user's
    /// `smoke_weed_together`.
    SmokingWeedTogether,
    /// She and the user jog together: written when she accepts the user's
    /// `jog_together`.
    JoggingTogether,
    /// She and the user do yoga together: written when she accepts the user's
    /// `yoga_together`.
    YogaTogether,
    /// She and the user watch the stars together: written when she accepts the user's
    /// `stargaze_together`.
    StargazingTogether,
    /// She and the user ride horses together: written when she accepts the user's
    /// `ride_horse_together`.
    HorseRidingTogether,
    /// She and the user streak together: written when she accepts the user's
    /// `streak_together`.
    StreakingTogether,
    /// She and the user drink together: written when she accepts the user's
    /// `drink_together`.
    DrinkingTogether,
    /// She and the user soak in a hot spring: written when she accepts the
    /// user's `hot_spring_together`.
    HotSpringTogether,
    /// She and the user fight side by side: written when she accepts the
    /// user's `fight_together`; only in a `fantasy` world.
    FightingTogether,
    /// She and the user work out together: written when she accepts the
    /// user's `workout_together` (spec 2026-11-24-focused-tone-four-together-
    /// actions-and-user-gender-design.md §6).
    WorkingOutTogether,
    /// She and the user swim together: written when she accepts the user's
    /// `swim_together`.
    SwimmingTogether,
    /// She and the user scuba-dive together: written when she accepts the
    /// user's `scuba_dive_together`.
    ScubaDivingTogether,
    /// She and the user surf together: written when she accepts the user's
    /// `surf_together`.
    SurfingTogether,
    /// She and the user windsurf together: written when she accepts the
    /// user's `windsurf_together` (spec 2026-12-13-five-accessories-shoes-six-
    /// card-keys-two-worlds-windsurf-five-life-events-served-model-and-card-
    /// v1-7-3-design.md §8). It has no naked counterpart.
    WindsurfingTogether,
    /// She and the user cycle together: written when she accepts the user's
    /// `cycle_together`; only in a `modern` world.
    CyclingTogether,
    /// She and the user hike together: written when she accepts the user's
    /// `hike_together`.
    HikingTogether,
    /// She and the user ski together: written when she accepts the user's
    /// `ski_together`.
    SkiingTogether,
    /// She and the user dance together: written when she accepts the user's
    /// `dance_together` (spec 2026-11-26-more-together-actions-bath-outfit-
    /// chemistry-drop-and-custom-together-design.md §4).
    DancingTogether,
    /// She and the user go adventuring together: written when she accepts
    /// the user's `adventure_together`.
    AdventuringTogether,
    /// She and the user play with fire together: written when she accepts
    /// the user's `play_with_fire_together`.
    PlayingWithFireTogether,
    /// She and the user sing together: written when she accepts the user's
    /// `sing_together`.
    SingingTogether,
    /// She and the user free-dive naked together: written when she accepts
    /// the user's `free_dive_together`.
    FreeDivingTogether,
    /// She and the user commit a crime together: written when she accepts
    /// the user's `commit_crime_together`; it names no crime.
    CommittingCrimeTogether,
    /// She and the user go fishing together: written when she accepts the
    /// user's `fish_together` (spec 2026-11-27-swim-outfit-ladder-and-fish-
    /// together-design.md §6.1).
    FishingTogether,
    /// She and the user ride a horse naked together: written when she accepts
    /// the user's `ride_horse_naked_together` (spec 2026-11-27 §6.2).
    NakedHorseRidingTogether,
    /// She and the user do yoga, hike or take a hot spring naked together:
    /// written when she accepts the user's `yoga_naked_together`,
    /// `hike_naked_together` or `hot_spring_naked_together` (spec
    /// 2026-11-27-together-action-groups-design.md §6).
    NakedYogaTogether,
    NakedHikingTogether,
    NakedHotSpringTogether,
    /// She and the user dance naked together: written when she accepts the
    /// user's `dance_naked_together` (spec 2026-11-28-dance-massage-and-
    /// passion-actions-design.md §4.2).
    NakedDancingTogether,
    /// The user gives her a massage: written when she accepts the user's
    /// `massage_together` (spec 2026-11-28 §5).
    MassagingTogether,
    /// She and the user undress and massage each other: written when she
    /// accepts the user's `massage_naked_together` (spec 2026-11-28 §5).
    NakedMassagingTogether,
    /// She and the user go to a disco, climb rock, eat magic mushrooms,
    /// sunbathe, view a house, eat hot pot or ride a high-speed train:
    /// written when she accepts the user's `disco_together`,
    /// `rock_climb_together`, `mushroom_together`, `sunbathe_together`,
    /// `view_house_together`, `hotpot_together` or
    /// `high_speed_rail_together` (spec 2026-12-06-together-actions-dances-
    /// items-habits-and-lucky-color-design.md §2). The disco, the house and
    /// the train only in a `modern` world.
    DiscoTogether,
    RockClimbingTogether,
    EatingMushroomsTogether,
    SunbathingTogether,
    HouseViewingTogether,
    EatingHotpotTogether,
    OnHighSpeedRailTogether,
    /// She and the user eat a meal, drink a milk tea or cook: written when
    /// she accepts the user's `treat_meal` or `ask_treat_meal`,
    /// `treat_milk_tea` or `ask_treat_milk_tea`, or `cook_together`; a meal
    /// also when the user accepts her `eat_together` (spec 2026-12-08-card-
    /// v1-6-cooking-treats-and-meal-invitations-design.md §3, §4).
    EatingTogether,
    DrinkingMilkTeaTogether,
    CookingTogether,
    /// She and the user dine formally: written only when the user accepts
    /// her `formal_dinner` (spec 2026-12-08-card-v1-6-cooking-treats-and-
    /// meal-invitations-design.md §4.1).
    FormalDinnerTogether,
    /// She and the user spar, buy a car, camp, barbecue or hunt: written when
    /// she accepts the user's `spar_together`, `buy_car_together`,
    /// `camp_together`, `bbq_together` or `hunt_together` (spec 2026-12-09-
    /// world-classes-six-together-actions-leaf-makeup-thunder-design.md §4).
    /// A car is bought only in a world that has it (§4.3).
    SparringTogether,
    CarBuyingTogether,
    CampingTogether,
    BarbecuingTogether,
    HuntingTogether,
    /// She and the user farm, catch fish, catch fish naked or eat seafood:
    /// written when she accepts the user's `farm_together`,
    /// `catch_fish_together`, `catch_fish_naked_together` or
    /// `seafood_together` (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §4). None is world-bound and none is in water.
    FarmingTogether,
    CatchingFishTogether,
    NakedCatchingFishTogether,
    EatingSeafoodTogether,
    /// She and the user are online at an internet café: written when she
    /// accepts the user's `internet_cafe_together` (spec 2026-12-27-internet-
    /// cafe-weak-health-two-keys-avoidant-focus-design.md §1). It fits the
    /// worlds `gaming` fits.
    AtInternetCafeTogether,
    /// She and the user wash each other with their bodies: written when she
    /// accepts the user's `body_wash_together`, or the user accepts her offer
    /// of the same name (spec 2026-12-22-body-wash-and-hot-tub-together-
    /// design.md §3, §4). A passion kind in water, which a chemistry drop
    /// ends.
    BodyWashingTogether,
    /// She and the user soak in a tub with water jets: written when she
    /// accepts the user's `hot_tub_together`, or the user accepts her offer of
    /// the same name (spec 2026-12-22-body-wash-and-hot-tub-together-design.md
    /// §3, §4, §6). As `BodyWashingTogether`, and only in a world that has a
    /// disco.
    HotTubTogether,
    /// She and the user do the thing the user named: written when she
    /// accepts the user's `custom_together` (spec 2026-11-26 §8). The row's
    /// `message_id` is the user's message, which holds the text.
    CustomTogether,
}

/// Where a row under way sits: at most one event is live in each slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Foreground,
    /// What a together action started, for half an hour (spec 2026-12-28-
    /// together-events-as-a-cooldown-design.md §5): nothing is drawn while it
    /// runs, and what she wears and where she is are the scene tasks' to say.
    Together,
    Background,
    Cycle,
}

impl Slot {
    /// Whether a row here is something she is in the middle of: a kind that
    /// starts in either of the two ends what both hold.
    pub fn is_incident(self) -> bool {
        matches!(self, Slot::Foreground | Slot::Together)
    }
}

/// Every kind (`ALL`, then `SPECIAL`) that occupies `slot`.
pub fn kinds_in(slot: Slot) -> Vec<EventKind> {
    EventKind::ALL
        .into_iter()
        .chain(EventKind::SPECIAL)
        .filter(|k| k.slot() == slot)
        .collect()
}

/// Where the foreground-slot rows under way sit, as indexes into the list
/// [`arrange`] was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grounds {
    /// The row that is her foreground.
    pub front: Option<usize>,
    /// The middle-ground row that reads as her background.
    pub behind: Option<usize>,
}

/// Where a middle-ground event sits (spec 2027-01-02-middle-ground-events-
/// and-four-draw-changes-design.md §5.2). `foreground` is the kinds of the
/// foreground-slot rows under way, newest first; `together` is whether a
/// together row is in its cooldown; `background` is whether a background row
/// is under way. A guarded event with no room behind it is in front over a
/// row written beside it; one with room behind it steps back behind whatever
/// came after it; any other list reads its newest row.
pub fn arrange(foreground: &[EventKind], together: bool, background: bool) -> Grounds {
    let newest = (!foreground.is_empty()).then_some(0);
    let middle = foreground.iter().rposition(|k| k.is_middle());
    let other = foreground.iter().position(|k| !k.is_middle());
    let (front, behind) = match middle {
        None => (newest, None),
        Some(m) if foreground[m].guards_front(background) => (Some(m), None),
        Some(m) if foreground[m].has_room_behind(background) => {
            if other.is_some() || together {
                (other, Some(m))
            } else {
                (Some(m), None)
            }
        }
        Some(_) => (newest, None),
    };
    Grounds { front, behind }
}

impl EventKind {
    /// Every drawable kind, in draw order.
    pub const ALL: [EventKind; 92] = [
        EventKind::PoliceEncounter,
        EventKind::AnimalEncounter,
        EventKind::HitStranger,
        EventKind::HitSuperior,
        EventKind::HitClient,
        EventKind::SuddenDesire,
        EventKind::Showering,
        EventKind::Bathing,
        EventKind::OnTheWay,
        EventKind::PeriodScare,
        EventKind::PregnancyScare,
        EventKind::GotBumped,
        EventKind::WantQuarrel,
        EventKind::WantQuarrelStranger,
        EventKind::WantQuarrelSuperior,
        EventKind::WantQuarrelClient,
        EventKind::ScoldedByStranger,
        EventKind::ScoldedBySuperior,
        EventKind::ScoldedByClient,
        EventKind::SawBag,
        EventKind::SawClothes,
        EventKind::AdmiringScenery,
        EventKind::AdmiringArt,
        EventKind::TakingSelfie,
        EventKind::TempWork,
        EventKind::ExMessage,
        EventKind::GotHitByStranger,
        EventKind::GotHitBySuperior,
        EventKind::GotHitByClient,
        EventKind::Breakup,
        EventKind::WorkingOut,
        EventKind::Reading,
        EventKind::Gaming,
        EventKind::AwayFromPhone,
        EventKind::Unwell,
        EventKind::Irritable,
        EventKind::Busy,
        EventKind::InBattle,
        EventKind::Napping,
        EventKind::OutShopping,
        EventKind::BrosGathering,
        EventKind::SisGathering,
        EventKind::OnTheRoad,
        EventKind::WatchingShow,
        EventKind::HavingSex,
        EventKind::WantToGoOut,
        EventKind::WantToGoHome,
        EventKind::Sick,
        EventKind::Period,
        EventKind::Hospitalized,
        EventKind::PostSurgery,
        EventKind::BusinessTrip,
        EventKind::ShortTrip,
        EventKind::LongTrip,
        EventKind::HometownVisit,
        EventKind::Strip,
        EventKind::BirdEncounter,
        EventKind::ExWantsBack,
        EventKind::WantToQuitJob,
        EventKind::PonderingLife,
        EventKind::Streaking,
        EventKind::WantToSeeSea,
        EventKind::WantHotSpring,
        EventKind::WantSauna,
        EventKind::GotLost,
        EventKind::Drinking,
        EventKind::Smoking,
        EventKind::SmokingWeed,
        EventKind::JustHaveSex,
        EventKind::Masturbating,
        EventKind::MissedRide,
        EventKind::OnABoat,
        EventKind::OnACruise,
        EventKind::OnABus,
        EventKind::OnATrain,
        EventKind::OnAPlane,
        EventKind::Driving,
        EventKind::OnATaxi,
        EventKind::OnACarriage,
        EventKind::UsingToilet,
        EventKind::Raining,
        EventKind::Snowing,
        EventKind::DoingMakeup,
        EventKind::ChangingClothes,
        EventKind::Thundering,
        EventKind::FlashOfInspiration,
        EventKind::Creating,
        EventKind::WatchingTv,
        EventKind::ListeningToRadio,
        EventKind::ReadingNewspaper,
        EventKind::WantToPlayWater,
        EventKind::WantToSwim,
    ];

    /// Kinds the writers place directly, never drawn: parsed and stored, not in `ALL`.
    pub const SPECIAL: [EventKind; 68] = [
        EventKind::TakingSpace,
        EventKind::FellOut,
        EventKind::TakenAway,
        EventKind::TravelingTogether,
        EventKind::BathingTogether,
        EventKind::OnADate,
        EventKind::ShoweringTogether,
        EventKind::SaunaTogether,
        EventKind::UsingToiletTogether,
        EventKind::SmokingTogether,
        EventKind::AsleepTogether,
        EventKind::HavingSexTogether,
        EventKind::WalkingTogether,
        EventKind::SmokingWeedTogether,
        EventKind::JoggingTogether,
        EventKind::YogaTogether,
        EventKind::StargazingTogether,
        EventKind::HorseRidingTogether,
        EventKind::StreakingTogether,
        EventKind::DrinkingTogether,
        EventKind::HotSpringTogether,
        EventKind::FightingTogether,
        EventKind::WorkingOutTogether,
        EventKind::SwimmingTogether,
        EventKind::ScubaDivingTogether,
        EventKind::SurfingTogether,
        EventKind::WindsurfingTogether,
        EventKind::CyclingTogether,
        EventKind::HikingTogether,
        EventKind::SkiingTogether,
        EventKind::DancingTogether,
        EventKind::AdventuringTogether,
        EventKind::PlayingWithFireTogether,
        EventKind::SingingTogether,
        EventKind::FreeDivingTogether,
        EventKind::CommittingCrimeTogether,
        EventKind::FishingTogether,
        EventKind::NakedHorseRidingTogether,
        EventKind::NakedYogaTogether,
        EventKind::NakedHikingTogether,
        EventKind::NakedHotSpringTogether,
        EventKind::NakedDancingTogether,
        EventKind::MassagingTogether,
        EventKind::NakedMassagingTogether,
        EventKind::DiscoTogether,
        EventKind::RockClimbingTogether,
        EventKind::EatingMushroomsTogether,
        EventKind::SunbathingTogether,
        EventKind::HouseViewingTogether,
        EventKind::EatingHotpotTogether,
        EventKind::OnHighSpeedRailTogether,
        EventKind::EatingTogether,
        EventKind::DrinkingMilkTeaTogether,
        EventKind::CookingTogether,
        EventKind::FormalDinnerTogether,
        EventKind::SparringTogether,
        EventKind::CarBuyingTogether,
        EventKind::CampingTogether,
        EventKind::BarbecuingTogether,
        EventKind::HuntingTogether,
        EventKind::FarmingTogether,
        EventKind::CatchingFishTogether,
        EventKind::NakedCatchingFishTogether,
        EventKind::EatingSeafoodTogether,
        EventKind::AtInternetCafeTogether,
        EventKind::BodyWashingTogether,
        EventKind::HotTubTogether,
        EventKind::CustomTogether,
    ];

    /// The kinds a chemistry drop ends while they are under way: the naturism
    /// kinds other than a shower and a bath, and the passion kinds, whoever
    /// asked, so a row her accepted `sleep_together` ask placed ends too. A
    /// shower and a bath carry no sexual meaning and are not in the list; a
    /// body wash and a hot tub are passion kinds. A hot spring and a sauna are
    /// not in it either (spec 2026-11-26-more-together-actions-bath-outfit-
    /// chemistry-drop-and-custom-together-design.md §6; spec 2026-11-27-
    /// together-action-groups-design.md §5.1). A test pins it to
    /// `together_group`.
    pub const ENDS_ON_CHEMISTRY_DROP: [EventKind; 11] = [
        EventKind::HavingSexTogether,
        EventKind::FreeDivingTogether,
        EventKind::NakedHorseRidingTogether,
        EventKind::NakedYogaTogether,
        EventKind::NakedHikingTogether,
        EventKind::NakedHotSpringTogether,
        EventKind::NakedDancingTogether,
        EventKind::NakedMassagingTogether,
        EventKind::NakedCatchingFishTogether,
        EventKind::BodyWashingTogether,
        EventKind::HotTubTogether,
    ];

    /// The kinds under which she holds back her `sleep_together` ask (spec
    /// 2026-11-26 §7): the wet kinds, a body wash and a hot tub among them,
    /// and `having_sex_together` (spec 2026-11-27-together-action-groups-
    /// design.md §5.2). A test pins it to `is_wet`.
    pub const HOLDS_BACK_INTIMATE_ASKS: [EventKind; 12] = [
        EventKind::BathingTogether,
        EventKind::ShoweringTogether,
        EventKind::HotSpringTogether,
        EventKind::HavingSexTogether,
        EventKind::SwimmingTogether,
        EventKind::ScubaDivingTogether,
        EventKind::SurfingTogether,
        EventKind::WindsurfingTogether,
        EventKind::FreeDivingTogether,
        EventKind::NakedHotSpringTogether,
        EventKind::BodyWashingTogether,
        EventKind::HotTubTogether,
    ];

    /// The kinds bad enough that she may ask for sex out of temper within the
    /// hour (spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-
    /// actions-design.md §5.2): a quarrel, a scolding or a blow, a bad mood,
    /// an ex, the police.
    pub const BAD_EVENTS: [EventKind; 18] = [
        EventKind::WantQuarrel,
        EventKind::WantQuarrelStranger,
        EventKind::WantQuarrelSuperior,
        EventKind::WantQuarrelClient,
        EventKind::ScoldedByStranger,
        EventKind::ScoldedBySuperior,
        EventKind::ScoldedByClient,
        EventKind::HitStranger,
        EventKind::HitSuperior,
        EventKind::HitClient,
        EventKind::GotHitByStranger,
        EventKind::GotHitBySuperior,
        EventKind::GotHitByClient,
        EventKind::Irritable,
        EventKind::ExMessage,
        EventKind::ExWantsBack,
        EventKind::Breakup,
        EventKind::PoliceEncounter,
    ];

    /// The kinds that are sex: any row of one, ever, ends her virginity
    /// (spec 2026-11-11-stocks-lost-habit-events-and-just-have-sex-design.md
    /// §4, 2026-11-23-twelve-together-actions-and-propose-design.md §6).
    pub const SEX: [EventKind; 3] = [
        EventKind::HavingSex,
        EventKind::JustHaveSex,
        EventKind::HavingSexTogether,
    ];

    /// The kinds that have her riding something (spec 2026-11-19-vehicles-
    /// actions-species-design.md §2; spec 2026-12-08-card-v1-5-persona-keys-
    /// weather-rides-and-coat-design.md §5). While one is her foreground a
    /// together action neither is accepted nor replaces it (spec 2026-12-21-
    /// together-actions-on-a-vehicle-design.md). `on_the_way` and
    /// `on_the_road` name no vehicle and are not among them.
    pub const VEHICLES: [EventKind; 8] = [
        EventKind::OnABoat,
        EventKind::OnACruise,
        EventKind::OnABus,
        EventKind::OnATrain,
        EventKind::OnAPlane,
        EventKind::Driving,
        EventKind::OnATaxi,
        EventKind::OnACarriage,
    ];

    /// Whether the kind is one of [`Self::VEHICLES`].
    pub fn is_vehicle(self) -> bool {
        Self::VEHICLES.contains(&self)
    }

    /// The middle-ground kinds (spec 2027-01-02-middle-ground-events-and-
    /// four-draw-changes-design.md §5.1): incidents that are not the whole
    /// of her attention. One with room behind it gives way to what comes
    /// after it and goes on as the background; see [`arrange`].
    pub const MIDDLE: [EventKind; 13] = [
        EventKind::TempWork,
        EventKind::OnABoat,
        EventKind::OnACruise,
        EventKind::OnABus,
        EventKind::OnATrain,
        EventKind::OnAPlane,
        EventKind::Driving,
        EventKind::OnATaxi,
        EventKind::OnACarriage,
        EventKind::WatchingShow,
        EventKind::WantToGoOut,
        EventKind::WantToGoHome,
        EventKind::Breakup,
    ];

    /// Whether the kind is one of [`Self::MIDDLE`].
    pub fn is_middle(self) -> bool {
        Self::MIDDLE.contains(&self)
    }

    /// Whether a middle-ground event of this kind gives way: it is not a
    /// vehicle, which is only drawn on a trip and keeps the front for its
    /// whole length, and no background is under way (`background`).
    pub fn has_room_behind(self, background: bool) -> bool {
        self.is_middle() && !self.is_vehicle() && !background
    }

    /// Whether an event of this kind in front is guarded by the vehicle rule
    /// (spec 2026-12-21-together-actions-on-a-vehicle-design.md §4): a
    /// vehicle, or a `temp_work` with no room behind it.
    pub fn guards_front(self, background: bool) -> bool {
        (self == EventKind::TempWork || self.is_vehicle()) && !self.has_room_behind(background)
    }

    /// The kinds she wakes from beside the user: once one has ended, her
    /// first reply may be `drowsy` (spec
    /// 2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-design.md
    /// §7.1).
    pub const WAKES_FROM: [EventKind; 2] =
        [EventKind::AsleepTogether, EventKind::HavingSexTogether];

    /// The stored and wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::PoliceEncounter => "police_encounter",
            EventKind::AnimalEncounter => "animal_encounter",
            EventKind::HitStranger => "hit_stranger",
            EventKind::HitSuperior => "hit_superior",
            EventKind::HitClient => "hit_client",
            EventKind::SuddenDesire => "sudden_desire",
            EventKind::Showering => "showering",
            EventKind::Bathing => "bathing",
            EventKind::OnTheWay => "on_the_way",
            EventKind::PeriodScare => "period_scare",
            EventKind::PregnancyScare => "pregnancy_scare",
            EventKind::GotBumped => "got_bumped",
            EventKind::WantQuarrel => "want_quarrel",
            EventKind::WantQuarrelStranger => "want_quarrel_stranger",
            EventKind::WantQuarrelSuperior => "want_quarrel_superior",
            EventKind::WantQuarrelClient => "want_quarrel_client",
            EventKind::ScoldedByStranger => "scolded_by_stranger",
            EventKind::ScoldedBySuperior => "scolded_by_superior",
            EventKind::ScoldedByClient => "scolded_by_client",
            EventKind::SawBag => "saw_bag",
            EventKind::SawClothes => "saw_clothes",
            EventKind::TempWork => "temp_work",
            EventKind::ExMessage => "ex_message",
            EventKind::GotHitByStranger => "got_hit_by_stranger",
            EventKind::GotHitBySuperior => "got_hit_by_superior",
            EventKind::GotHitByClient => "got_hit_by_client",
            EventKind::Breakup => "breakup",
            EventKind::WorkingOut => "working_out",
            EventKind::Reading => "reading",
            EventKind::Gaming => "gaming",
            EventKind::AwayFromPhone => "away_from_phone",
            EventKind::Unwell => "unwell",
            EventKind::Irritable => "irritable",
            EventKind::Busy => "busy",
            EventKind::InBattle => "in_battle",
            EventKind::Napping => "napping",
            EventKind::OutShopping => "out_shopping",
            EventKind::BrosGathering => "bros_gathering",
            EventKind::SisGathering => "sis_gathering",
            EventKind::OnTheRoad => "on_the_road",
            EventKind::WatchingShow => "watching_show",
            EventKind::HavingSex => "having_sex",
            EventKind::WantToGoOut => "want_to_go_out",
            EventKind::WantToGoHome => "want_to_go_home",
            EventKind::AdmiringScenery => "admiring_scenery",
            EventKind::AdmiringArt => "admiring_art",
            EventKind::TakingSelfie => "taking_selfie",
            EventKind::Sick => "sick",
            EventKind::Period => "period",
            EventKind::Hospitalized => "hospitalized",
            EventKind::PostSurgery => "post_surgery",
            EventKind::BusinessTrip => "business_trip",
            EventKind::ShortTrip => "short_trip",
            EventKind::LongTrip => "long_trip",
            EventKind::HometownVisit => "hometown_visit",
            EventKind::TakingSpace => "taking_space",
            EventKind::FellOut => "fell_out",
            EventKind::TakenAway => "taken_away",
            EventKind::TravelingTogether => "traveling_together",
            EventKind::Strip => "strip",
            EventKind::BirdEncounter => "bird_encounter",
            EventKind::ExWantsBack => "ex_wants_back",
            EventKind::WantToQuitJob => "want_to_quit_job",
            EventKind::PonderingLife => "pondering_life",
            EventKind::Streaking => "streaking",
            EventKind::WantToSeeSea => "want_to_see_sea",
            EventKind::WantHotSpring => "want_hot_spring",
            EventKind::WantSauna => "want_sauna",
            EventKind::BathingTogether => "bathing_together",
            EventKind::OnADate => "on_a_date",
            EventKind::GotLost => "got_lost",
            EventKind::Drinking => "drinking",
            EventKind::Smoking => "smoking",
            EventKind::SmokingWeed => "smoking_weed",
            EventKind::JustHaveSex => "just_have_sex",
            EventKind::Masturbating => "masturbating",
            EventKind::MissedRide => "missed_ride",
            EventKind::OnABoat => "on_a_boat",
            EventKind::OnACruise => "on_a_cruise",
            EventKind::OnABus => "on_a_bus",
            EventKind::OnATrain => "on_a_train",
            EventKind::OnAPlane => "on_a_plane",
            EventKind::Driving => "driving",
            EventKind::OnATaxi => "on_a_taxi",
            EventKind::OnACarriage => "on_a_carriage",
            EventKind::UsingToilet => "using_toilet",
            EventKind::Raining => "raining",
            EventKind::Snowing => "snowing",
            EventKind::Thundering => "thundering",
            EventKind::DoingMakeup => "doing_makeup",
            EventKind::ChangingClothes => "changing_clothes",
            EventKind::FlashOfInspiration => "flash_of_inspiration",
            EventKind::Creating => "creating",
            EventKind::WatchingTv => "watching_tv",
            EventKind::ListeningToRadio => "listening_to_radio",
            EventKind::ReadingNewspaper => "reading_newspaper",
            EventKind::WantToPlayWater => "want_to_play_water",
            EventKind::WantToSwim => "want_to_swim",
            EventKind::ShoweringTogether => "showering_together",
            EventKind::SaunaTogether => "sauna_together",
            EventKind::UsingToiletTogether => "using_toilet_together",
            EventKind::SmokingTogether => "smoking_together",
            EventKind::AsleepTogether => "asleep_together",
            EventKind::HavingSexTogether => "having_sex_together",
            EventKind::WalkingTogether => "walking_together",
            EventKind::SmokingWeedTogether => "smoking_weed_together",
            EventKind::JoggingTogether => "jogging_together",
            EventKind::YogaTogether => "yoga_together",
            EventKind::StargazingTogether => "stargazing_together",
            EventKind::HorseRidingTogether => "horse_riding_together",
            EventKind::StreakingTogether => "streaking_together",
            EventKind::DrinkingTogether => "drinking_together",
            EventKind::HotSpringTogether => "hot_spring_together",
            EventKind::FightingTogether => "fighting_together",
            EventKind::WorkingOutTogether => "working_out_together",
            EventKind::SwimmingTogether => "swimming_together",
            EventKind::ScubaDivingTogether => "scuba_diving_together",
            EventKind::SurfingTogether => "surfing_together",
            EventKind::WindsurfingTogether => "windsurfing_together",
            EventKind::CyclingTogether => "cycling_together",
            EventKind::HikingTogether => "hiking_together",
            EventKind::SkiingTogether => "skiing_together",
            EventKind::DancingTogether => "dancing_together",
            EventKind::AdventuringTogether => "adventuring_together",
            EventKind::PlayingWithFireTogether => "playing_with_fire_together",
            EventKind::SingingTogether => "singing_together",
            EventKind::FreeDivingTogether => "free_diving_together",
            EventKind::CommittingCrimeTogether => "committing_crime_together",
            EventKind::FishingTogether => "fishing_together",
            EventKind::NakedHorseRidingTogether => "naked_horse_riding_together",
            EventKind::NakedYogaTogether => "naked_yoga_together",
            EventKind::NakedHikingTogether => "naked_hiking_together",
            EventKind::NakedHotSpringTogether => "naked_hot_spring_together",
            EventKind::NakedDancingTogether => "naked_dancing_together",
            EventKind::MassagingTogether => "massaging_together",
            EventKind::NakedMassagingTogether => "naked_massaging_together",
            EventKind::CustomTogether => "custom_together",
            EventKind::DiscoTogether => "disco_together",
            EventKind::RockClimbingTogether => "rock_climbing_together",
            EventKind::EatingMushroomsTogether => "eating_mushrooms_together",
            EventKind::SunbathingTogether => "sunbathing_together",
            EventKind::HouseViewingTogether => "house_viewing_together",
            EventKind::EatingHotpotTogether => "eating_hotpot_together",
            EventKind::OnHighSpeedRailTogether => "on_high_speed_rail_together",
            EventKind::EatingTogether => "eating_together",
            EventKind::DrinkingMilkTeaTogether => "drinking_milk_tea_together",
            EventKind::CookingTogether => "cooking_together",
            EventKind::FormalDinnerTogether => "formal_dinner_together",
            EventKind::SparringTogether => "sparring_together",
            EventKind::CarBuyingTogether => "car_buying_together",
            EventKind::CampingTogether => "camping_together",
            EventKind::BarbecuingTogether => "barbecuing_together",
            EventKind::HuntingTogether => "hunting_together",
            EventKind::FarmingTogether => "farming_together",
            EventKind::CatchingFishTogether => "catching_fish_together",
            EventKind::NakedCatchingFishTogether => "naked_catching_fish_together",
            EventKind::EatingSeafoodTogether => "eating_seafood_together",
            EventKind::AtInternetCafeTogether => "at_internet_cafe_together",
            EventKind::BodyWashingTogether => "body_washing_together",
            EventKind::HotTubTogether => "hot_tub_together",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .chain(Self::SPECIAL)
            .find(|k| k.as_str() == s)
    }

    pub fn category(self) -> EventCategory {
        use EventKind::*;
        match self {
            PoliceEncounter
            | AnimalEncounter
            | HitStranger
            | HitSuperior
            | HitClient
            | SuddenDesire
            | Showering
            | Bathing
            | OnTheWay
            | PeriodScare
            | PregnancyScare
            | GotBumped
            | WantQuarrel
            | WantQuarrelStranger
            | WantQuarrelSuperior
            | WantQuarrelClient
            | ScoldedByStranger
            | ScoldedBySuperior
            | ScoldedByClient
            | SawBag
            | SawClothes
            | AdmiringScenery
            | AdmiringArt
            | TakingSelfie
            | Strip
            | BirdEncounter
            | ExWantsBack
            | WantToQuitJob
            | PonderingLife
            | Streaking
            | WantToSeeSea
            | WantHotSpring
            | WantSauna
            | BathingTogether
            | OnADate
            | GotLost
            | Drinking
            | Smoking
            | SmokingWeed
            | JustHaveSex
            | Masturbating
            | MissedRide
            | UsingToilet
            | Raining
            | Snowing
            | Thundering
            | DoingMakeup
            | ChangingClothes
            | FlashOfInspiration
            | Creating
            | WatchingTv
            | ListeningToRadio
            | ReadingNewspaper
            | WantToPlayWater
            | WantToSwim
            | ShoweringTogether
            | SaunaTogether
            | UsingToiletTogether
            | SmokingTogether
            | HavingSexTogether
            | WalkingTogether
            | SmokingWeedTogether
            | JoggingTogether
            | YogaTogether
            | StargazingTogether
            | HorseRidingTogether
            | StreakingTogether
            | DrinkingTogether
            | HotSpringTogether
            | WorkingOutTogether
            | SwimmingTogether
            | ScubaDivingTogether
            | SurfingTogether
            | WindsurfingTogether
            | CyclingTogether
            | DancingTogether
            | PlayingWithFireTogether
            | SingingTogether
            | FreeDivingTogether
            | CommittingCrimeTogether
            | NakedHorseRidingTogether
            | NakedYogaTogether
            | NakedHotSpringTogether
            | NakedDancingTogether
            | MassagingTogether
            | NakedMassagingTogether
            | SunbathingTogether
            | HouseViewingTogether
            | EatingHotpotTogether
            | EatingTogether
            | DrinkingMilkTeaTogether
            | CookingTogether
            | SparringTogether
            | CarBuyingTogether
            | BarbecuingTogether
            | EatingSeafoodTogether
            | BodyWashingTogether
            | HotTubTogether
            | CustomTogether => EventCategory::Short,
            AsleepTogether
            | FightingTogether
            | HikingTogether
            | SkiingTogether
            | AdventuringTogether
            | FishingTogether
            | NakedHikingTogether
            | DiscoTogether
            | RockClimbingTogether
            | EatingMushroomsTogether
            | OnHighSpeedRailTogether
            | FormalDinnerTogether
            | CampingTogether
            | HuntingTogether
            | FarmingTogether
            | CatchingFishTogether
            | NakedCatchingFishTogether
            | AtInternetCafeTogether
            | TempWork
            | ExMessage
            | GotHitByStranger
            | GotHitBySuperior
            | GotHitByClient
            | Breakup
            | WorkingOut
            | Reading
            | Gaming
            | AwayFromPhone
            | Unwell
            | Irritable
            | Busy
            | InBattle
            | Napping
            | OutShopping
            | BrosGathering
            | SisGathering
            | OnTheRoad
            | WatchingShow
            | HavingSex
            | WantToGoOut
            | WantToGoHome
            | TakingSpace
            | FellOut
            | TakenAway
            | OnABoat
            | OnACruise
            | OnABus
            | OnATrain
            | OnAPlane
            | Driving
            | OnATaxi
            | OnACarriage => EventCategory::Mid,
            Sick | Period | Hospitalized | PostSurgery => EventCategory::Body,
            BusinessTrip | ShortTrip | LongTrip | HometownVisit | TravelingTogether => {
                EventCategory::Trip
            }
        }
    }

    pub fn is_background(self) -> bool {
        self.category().is_background()
    }

    /// The slot a row of this kind occupies while it is under way: the cycle
    /// for `period` and `period_scare`, the background for every other `body`
    /// or `trip` kind, the together slot for what a together action starts but
    /// sex and falling asleep, the foreground for the rest.
    pub fn slot(self) -> Slot {
        match self {
            EventKind::Period | EventKind::PeriodScare => Slot::Cycle,
            k if k.is_background() => Slot::Background,
            EventKind::HavingSexTogether | EventKind::AsleepTogether => Slot::Foreground,
            k if k.together_group().is_some() => Slot::Together,
            _ => Slot::Foreground,
        }
    }

    /// Whether a script can be written for the kind (spec
    /// 2026-12-29-event-scriptwriter-design.md): an incident of her own or a
    /// background, but not a date, `taking_space` or `fell_out`.
    pub fn scriptable(self) -> bool {
        matches!(self.slot(), Slot::Foreground | Slot::Background)
            && !matches!(
                self,
                EventKind::OnADate | EventKind::TakingSpace | EventKind::FellOut
            )
    }

    /// Whether the scene director and the secretary are told of the kind for
    /// as long as its cooldown runs (spec 2026-12-28-together-events-as-a-
    /// cooldown-design.md §6): an outdoor, thrill or passion kind, or one of
    /// playing in water. The four clothed water-play kinds are outdoor already.
    pub fn told_to_scene(self) -> bool {
        matches!(
            self.together_group(),
            Some(ActionGroup::Outdoor | ActionGroup::Thrill | ActionGroup::Sex)
        ) || self == EventKind::FreeDivingTogether
    }

    /// Where the kind happens, as `outdoorsy` reads it (spec
    /// 2026-11-11-outdoorsy-missed-ride-and-accept-ends-incident-design.md
    /// §4): out in the open air, indoors, or either. Every kind that can
    /// take her offline is `Neutral`, so the key never moves how often she
    /// is out of reach.
    pub fn place(self) -> Place {
        use EventKind::*;
        match self {
            PoliceEncounter | AnimalEncounter | OnTheWay | GotBumped | AdmiringScenery
            | BirdEncounter | WantToSeeSea | WantHotSpring | WantToPlayWater | GotLost
            | MissedRide | OnTheRoad | WantToGoOut | OnABoat | OnACruise | OnABus | OnATrain
            | OnAPlane | Driving | OnATaxi | OnACarriage | WantQuarrelStranger
            | ScoldedByStranger | HitStranger | GotHitByStranger => Place::Outdoor,
            Showering | Bathing | AdmiringArt | WantSauna | Reading | Gaming | WantToGoHome
            | UsingToilet | WantQuarrelSuperior | WantQuarrelClient | ScoldedBySuperior
            | ScoldedByClient | HitSuperior | HitClient | GotHitBySuperior | GotHitByClient
            | DoingMakeup | ChangingClothes | Creating | WatchingTv => Place::Indoor,
            _ => Place::Neutral,
        }
    }

    /// Whether the message this kind sends when it starts is written in the
    /// `emotional` tone, when the deployment has the tone on (spec
    /// 2026-11-12-emotional-event-messages-design.md §2).
    pub fn speaks_emotionally(self) -> bool {
        use EventKind::*;
        matches!(
            self,
            WantQuarrel
                | WantQuarrelStranger
                | WantQuarrelSuperior
                | WantQuarrelClient
                | ScoldedByStranger
                | ScoldedBySuperior
                | ScoldedByClient
                | HitStranger
                | HitSuperior
                | HitClient
                | GotHitByStranger
                | GotHitBySuperior
                | GotHitByClient
                | GotBumped
                | PoliceEncounter
                | ExWantsBack
                | Irritable
                | WantToQuitJob
                | Unwell
                | Sick
                | Period
                | SuddenDesire
                | Drinking
                | SmokingWeed
                | JustHaveSex
        )
    }

    /// A kind whose message can carry her picture.
    pub fn is_photo(self) -> bool {
        matches!(self, EventKind::TakingSelfie | EventKind::Strip)
    }

    /// The group of a kind a together action places (spec 2026-11-27-
    /// together-action-groups-design.md §4.1; spec 2026-12-05-fkk-and-thrill-
    /// moves-design.md §4). The thrill group holds the adventure, crime, play
    /// with fire, fight, toilet, weed and ski kinds, the disco,
    /// rock-climbing and mushroom kinds (spec 2026-12-06-together-actions-
    /// dances-items-habits-and-lucky-color-design.md §2), and a streak, bare
    /// as a naturism kind is (spec 2026-12-29-angry-sex-unprotected-ask-and-
    /// two-together-actions-design.md §7); the outdoor
    /// group holds swim, scuba dive, surf and windsurf and fourteen kinds done
    /// on land (spec 2026-12-14-outdoor-group-design.md §2). The naturism
    /// counterparts of outdoor kinds (free diving, naked hiking and the
    /// rest) stay in the naturism group, which
    /// also holds a shower and a bath. The passion group holds sex, a body wash
    /// and a hot tub (spec 2026-12-28-together-events-as-a-cooldown-design.md
    /// §8). `None` for every kind no together action places.
    pub fn together_group(self) -> Option<ActionGroup> {
        use EventKind::*;
        match self {
            HavingSexTogether | BodyWashingTogether | HotTubTogether => Some(ActionGroup::Sex),
            ShoweringTogether
            | BathingTogether
            | FreeDivingTogether
            | NakedHorseRidingTogether
            | NakedYogaTogether
            | NakedHikingTogether
            | NakedHotSpringTogether
            | NakedDancingTogether
            | NakedMassagingTogether
            | NakedCatchingFishTogether => Some(ActionGroup::Nude),
            AdventuringTogether
            | CommittingCrimeTogether
            | PlayingWithFireTogether
            | FightingTogether
            | UsingToiletTogether
            | SmokingWeedTogether
            | SkiingTogether
            | DiscoTogether
            | RockClimbingTogether
            | EatingMushroomsTogether
            | SparringTogether
            | HuntingTogether
            | StreakingTogether => Some(ActionGroup::Thrill),
            SwimmingTogether | ScubaDivingTogether | SurfingTogether | WindsurfingTogether
            | WalkingTogether | JoggingTogether | WorkingOutTogether | YogaTogether
            | CyclingTogether | HikingTogether | HorseRidingTogether | FishingTogether
            | CatchingFishTogether | CampingTogether | FarmingTogether | StargazingTogether
            | SunbathingTogether | BarbecuingTogether => Some(ActionGroup::Outdoor),
            DrinkingTogether
            | SmokingTogether
            | AsleepTogether
            | DancingTogether
            | SingingTogether
            | HotSpringTogether
            | SaunaTogether
            | MassagingTogether
            | CustomTogether
            | HouseViewingTogether
            | EatingHotpotTogether
            | OnHighSpeedRailTogether
            | EatingTogether
            | DrinkingMilkTeaTogether
            | CookingTogether
            | FormalDinnerTogether
            | CarBuyingTogether
            | EatingSeafoodTogether
            | AtInternetCafeTogether => Some(ActionGroup::General),
            _ => None,
        }
    }

    /// Whether the kind happens in water (spec 2026-11-27 §4.2): it drives
    /// her period roll, her held asks and what counts as having washed. A
    /// sauna does not (spec 2026-12-28-together-events-as-a-cooldown-design.md
    /// §8).
    pub fn is_wet(self) -> bool {
        use EventKind::*;
        matches!(
            self,
            SwimmingTogether
                | ScubaDivingTogether
                | SurfingTogether
                | WindsurfingTogether
                | HotSpringTogether
                | ShoweringTogether
                | BathingTogether
                | FreeDivingTogether
                | NakedHotSpringTogether
                | BodyWashingTogether
                | HotTubTogether
        )
    }

    /// The clothed kind this one is the naked version of (spec 2026-11-27
    /// §4.3): a jog for a streak, and one each for the naturism kinds that
    /// have it. `None` for every other kind.
    pub fn clothed_counterpart(self) -> Option<EventKind> {
        use EventKind::*;
        match self {
            StreakingTogether => Some(JoggingTogether),
            NakedHikingTogether => Some(HikingTogether),
            FreeDivingTogether => Some(ScubaDivingTogether),
            NakedHotSpringTogether => Some(HotSpringTogether),
            NakedYogaTogether => Some(YogaTogether),
            NakedHorseRidingTogether => Some(HorseRidingTogether),
            NakedDancingTogether => Some(DancingTogether),
            NakedMassagingTogether => Some(MassagingTogether),
            NakedCatchingFishTogether => Some(CatchingFishTogether),
            _ => None,
        }
    }

    /// Whether another kind is the naked version of this one: the kinds
    /// `clothed_counterpart` returns.
    pub fn has_naked_counterpart(self) -> bool {
        EventKind::SPECIAL
            .into_iter()
            .any(|k| k.clothed_counterpart() == Some(self))
    }

    /// How far this kind undresses her while it is her foreground, whatever
    /// the pair (spec 2026-12-09-world-classes-six-together-actions-leaf-
    /// makeup-thunder-design.md §6.2): half while she changes clothes, half
    /// while she does her makeup unless her `decorum` is `love`. `None` for
    /// every other kind. It reaches her clothing alone, never a label.
    pub fn dressing_undress(self, decorum: Taste) -> Option<Undress> {
        match self {
            EventKind::ChangingClothes => Some(Undress::Half),
            EventKind::DoingMakeup if decorum != Taste::Love => Some(Undress::Half),
            _ => None,
        }
    }

    /// How far a user's `fkk` undresses this together kind (spec
    /// 2026-12-05-fkk-and-thrill-moves-design.md §6). `None` without `fkk`,
    /// for a kind no together action places, for the naturism and passion
    /// groups, which are bare or intimate already, and for a streak, bare as
    /// they are. A kind with a naked counterpart goes half-and-half when the pair is romance-compatible and
    /// stays clothed otherwise; every other kind has both of them bare.
    pub fn undressed_by_fkk(self, fkk: bool, romance_compatible: bool) -> Option<Undress> {
        if !fkk {
            return None;
        }
        match self.together_group()? {
            ActionGroup::Nude | ActionGroup::Sex => None,
            _ if self == EventKind::StreakingTogether => None,
            _ if self.has_naked_counterpart() => romance_compatible.then_some(Undress::Half),
            _ => Some(Undress::Naked),
        }
    }

    /// Whether she does it with the user: the date, the trip together and
    /// every kind a together action places (spec
    /// 2026-11-24-focused-tone-four-together-actions-and-user-gender-design.md
    /// §7.2).
    pub fn is_shared(self) -> bool {
        matches!(self, EventKind::TravelingTogether | EventKind::OnADate)
            || self.together_group().is_some()
    }

    /// Offline kinds make the persona unreachable while they last
    /// (spec 2026-10-16-life-events-offline-and-scares-design.md §2). Whether
    /// `out_shopping` does depends on the persona (spec 2026-10-19-life-events-
    /// shopping-gatherings-and-ask-for-space-design.md §2.1): a female persona
    /// goes dark, any other keeps replying.
    pub fn is_offline(self, persona: &PersonaTraits) -> bool {
        match self {
            EventKind::OutShopping => persona.female,
            k => k.may_be_offline(),
        }
    }

    /// Whether the kind takes any persona offline; `is_offline` narrows it to
    /// one persona. For a reader with no persona in hand, such as a query over
    /// stored events.
    pub fn may_be_offline(self) -> bool {
        use EventKind::*;
        matches!(
            self,
            AwayFromPhone
                | Busy
                | InBattle
                | Napping
                | OutShopping
                | BrosGathering
                | SisGathering
                | HavingSex
                | TakingSpace
                | TakenAway
        )
    }

    /// Whether the kind takes every persona offline, not only a female one as
    /// `out_shopping` does.
    pub fn is_always_offline(self) -> bool {
        self.may_be_offline() && self != EventKind::OutShopping
    }

    /// Whether the kind belongs in a persona's world (spec
    /// 2026-11-08-strip-and-world-setting-design.md §4): the kinds that need
    /// modern life fit only `modern`, among them the five modern-life ones
    /// (`saw_bag`, `saw_clothes`, `out_shopping`, `want_to_quit_job`,
    /// `admiring_art`; spec 2026-11-24-focused-tone-four-together-actions-
    /// and-user-gender-design.md §4), `cycling_together` (§6), and
    /// `disco_together`, `house_viewing_together` and
    /// `on_high_speed_rail_together` (spec 2026-12-06-together-actions-dances-
    /// items-habits-and-lucky-color-design.md §2.1) and `on_a_taxi` (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md §5);
    /// `hot_tub_together` fits the worlds `disco_together` does (spec
    /// 2026-12-22-body-wash-and-hot-tub-together-design.md §6);
    /// `on_the_road` fits only `fantasy`, where the vehicles do not exist
    /// (spec 2026-11-19-vehicles-actions-species-design.md §3), and so do
    /// `on_a_carriage` (spec 2026-12-08-card-v1-5-persona-keys-weather-rides-
    /// and-coat-design.md §5) and `fighting_together` (spec 2026-11-23-hot-
    /// spring-fight-challenge-bet-design.md §5); every other kind fits both.
    /// `car_buying_together` fits the modern, sci-fi and cyber classes but
    /// `communist_utopia`, `drowned_world` and `last_train`, and no fantasy
    /// world (spec 2026-12-09-world-classes-six-together-actions-
    /// leaf-makeup-thunder-design.md §4.3). The other worlds each have or
    /// lack each kind of [`WORLD_BOUND`] (spec 2026-12-09-card-v1-6-1-
    /// design.md §7.3; spec 2026-12-10-break-up-chemistry-ex-relations-
    /// seven-actions-and-card-v1-6-2-worlds-design.md §6.1), written as their
    /// class's base and each world's difference (§2 of the world-classes
    /// spec); a kind bound to no world fits every world.
    /// `strip` and `streaking` fit every world that has clothes (spec
    /// 2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-
    /// design.md §2.1), and so does `changing_clothes` (spec 2026-12-09-
    /// world-classes-six-together-actions-leaf-makeup-thunder-design.md
    /// §6.1). Of several worlds (spec 2026-12-10-card-v1-7-composite-worlds-
    /// world-system-follows-the-card-and-four-keys-design.md §2.2), a bound
    /// kind fits when any place among them has it ([`Worlds`]), and the four
    /// clothes kinds (`strip`, `streaking`, `changing_clothes`,
    /// `saw_clothes`) fit none that holds a world without clothes. Nor does
    /// `fighting_together` fit any that holds a world without weapons (spec
    /// 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-four-
    /// give-items-and-two-life-events-design.md §5.1).
    pub fn fits(self, worlds: impl Into<Worlds>) -> bool {
        let worlds = worlds.into();
        let exists = match self {
            EventKind::Strip
            | EventKind::Streaking
            | EventKind::ChangingClothes
            | EventKind::SawClothes => worlds.has_clothes(),
            EventKind::FightingTogether => worlds.has_weapons(),
            _ => true,
        };
        // An internet café is where `gaming` is (spec 2026-12-27-internet-
        // cafe-weak-health-two-keys-avoidant-focus-design.md §1).
        let bound = match self {
            EventKind::AtInternetCafeTogether => EventKind::Gaming,
            k => k,
        };
        exists && (!WORLD_BOUND.contains(&bound) || worlds.has_bound(bound))
    }

    /// A scare that turns out to be nothing once it ends (spec
    /// 2026-10-16-life-events-offline-and-scares-design.md §5).
    pub fn is_false_alarm(self) -> bool {
        matches!(self, EventKind::PeriodScare | EventKind::PregnancyScare)
    }
}

/// How long a kind lasts.
#[derive(Clone, Copy)]
enum Lasts {
    /// A fixed length in minutes.
    Minutes(i64),
    /// Whole hours, drawn uniformly in `lo..=hi`.
    Hours(i64, i64),
}

/// One kind's place in the second stage (§3.2): relative weight within its
/// category, hours before it can happen again, how long it lasts.
struct Rule {
    weight: f64,
    cooldown_hours: i64,
    lasts: Lasts,
}

fn rule(kind: EventKind) -> Rule {
    use EventKind::*;
    let (weight, cooldown_hours, lasts) = match kind {
        PoliceEncounter => (1.0, 48, Lasts::Minutes(30)),
        AnimalEncounter => (3.0, 12, Lasts::Hours(1, 1)),
        HitStranger | HitSuperior | HitClient => (1.0 / 6.0, 14 * DAY, Lasts::Hours(1, 1)),
        SuddenDesire => (2.0, 24, Lasts::Hours(1, 1)),
        Showering => (2.0, 12, Lasts::Minutes(30)),
        Bathing => (1.0, 48, Lasts::Hours(1, 1)),
        OnTheWay => (2.0, 12, Lasts::Minutes(30)),
        // The `Lasts` of `period` and `period_scare` only bound `lookback()`:
        // `draw` sets their real length from the cycle (spec
        // 2026-11-24-period-cycle-design.md §5, §6). A scare starts at most
        // three days before its due moment and ends at most three after.
        PeriodScare => (0.5, 0, Lasts::Hours(DAY, 6 * DAY)),
        PregnancyScare => (0.5, 60 * DAY, Lasts::Hours(1, 1)),
        GotBumped => (1.0, 72, Lasts::Minutes(30)),
        WantQuarrel | WantQuarrelStranger | WantQuarrelSuperior | WantQuarrelClient => {
            (0.25, 48, Lasts::Hours(1, 1))
        }
        ScoldedByStranger | ScoldedBySuperior | ScoldedByClient => {
            (1.0 / 3.0, 72, Lasts::Hours(1, 1))
        }
        SawBag => (2.0, 48, Lasts::Hours(1, 1)),
        SawClothes => (2.0, 48, Lasts::Hours(1, 1)),
        AdmiringScenery => (2.0, 24, Lasts::Hours(1, 1)),
        AdmiringArt => (1.0, 48, Lasts::Hours(1, 1)),
        TakingSelfie => (2.0, 24, Lasts::Minutes(30)),
        TempWork => (3.0, 24, Lasts::Hours(4, 4)),
        ExMessage => (1.0, 72, Lasts::Hours(3, 3)),
        GotHitByStranger | GotHitBySuperior | GotHitByClient => {
            (1.0 / 6.0, 14 * DAY, Lasts::Hours(4, 4))
        }
        Breakup => (0.5, 30 * DAY, Lasts::Hours(4, 4)),
        WorkingOut => (2.0, 24, Lasts::Hours(1, 2)),
        Reading => (2.0, 12, Lasts::Hours(1, 3)),
        Gaming => (2.0, 12, Lasts::Hours(2, 4)),
        AwayFromPhone => (1.0, 48, Lasts::Hours(1, 3)),
        Unwell => (1.0, 24, Lasts::Hours(1, 4)),
        Irritable => (1.0, 24, Lasts::Hours(2, 4)),
        Busy => (2.0, 12, Lasts::Hours(1, 3)),
        InBattle => (1.0, 48, Lasts::Hours(2, 4)),
        Napping => (2.0, 24, Lasts::Hours(1, 4)),
        OutShopping => (2.0, 24, Lasts::Hours(2, 4)),
        BrosGathering => (1.0, 72, Lasts::Hours(2, 4)),
        SisGathering => (1.0, 72, Lasts::Hours(2, 4)),
        OnTheRoad => (2.0, 24, Lasts::Hours(2, 4)),
        WatchingShow => (1.0, 72, Lasts::Hours(2, 3)),
        HavingSex => (1.0, 48, Lasts::Hours(1, 2)),
        WantToGoOut => (1.0, 24, Lasts::Hours(1, 3)),
        WantToGoHome => (1.0, 24, Lasts::Hours(1, 3)),
        Sick => (3.0, 14 * DAY, Lasts::Hours(DAY, 3 * DAY)),
        Period => (3.0, 28 * DAY, Lasts::Hours(DAY, 5 * DAY)),
        Hospitalized => (0.5, 60 * DAY, Lasts::Hours(2 * DAY, 5 * DAY)),
        PostSurgery => (0.5, 90 * DAY, Lasts::Hours(3 * DAY, 7 * DAY)),
        BusinessTrip => (3.0, 0, Lasts::Hours(DAY, DAY)),
        ShortTrip => (2.0, 0, Lasts::Hours(2 * DAY, 2 * DAY)),
        LongTrip => (1.0, 0, Lasts::Hours(3 * DAY, 7 * DAY)),
        HometownVisit => (1.0, 0, Lasts::Hours(3 * DAY, 3 * DAY)),
        TakingSpace => (0.0, 0, Lasts::Hours(12, 24)),
        FellOut => (0.0, 0, Lasts::Hours(1, 1)),
        TakenAway => (0.0, 0, Lasts::Hours(12, 12)),
        TravelingTogether => (0.0, 0, Lasts::Hours(2 * DAY, 3 * DAY)),
        Strip => (1.0, 48, Lasts::Minutes(30)),
        BirdEncounter => (2.0, 12, Lasts::Minutes(30)),
        ExWantsBack => (0.5, 30 * DAY, Lasts::Hours(1, 1)),
        WantToQuitJob => (1.0, 7 * DAY, Lasts::Hours(1, 1)),
        PonderingLife => (2.0, 48, Lasts::Hours(1, 1)),
        Streaking => (0.5, 30 * DAY, Lasts::Minutes(30)),
        WantToSeeSea => (2.0, 72, Lasts::Hours(1, 1)),
        WantHotSpring => (1.0, 72, Lasts::Hours(1, 1)),
        WantSauna => (1.0, 72, Lasts::Hours(1, 1)),
        // Never drawn: the activity sets its own end.
        OnADate => (0.0, 0, Lasts::Hours(1, 4)),
        GotLost => (3.0, 48, Lasts::Hours(1, 1)),
        Drinking => (2.0, 12, Lasts::Minutes(30)),
        Smoking => (2.0, 12, Lasts::Minutes(30)),
        SmokingWeed => (2.0, 12, Lasts::Minutes(30)),
        JustHaveSex => (1.0, 48, Lasts::Minutes(30)),
        Masturbating => (1.0, 24, Lasts::Minutes(30)),
        MissedRide => (3.0, 48, Lasts::Hours(1, 1)),
        OnABoat => (1.0, 48, Lasts::Hours(1, 2)),
        OnACruise => (1.0, 48, Lasts::Hours(2, 4)),
        OnABus => (1.0, 48, Lasts::Hours(2, 4)),
        OnATrain => (1.0, 48, Lasts::Hours(2, 4)),
        OnAPlane => (1.0, 48, Lasts::Hours(2, 4)),
        Driving => (1.0, 48, Lasts::Hours(1, 3)),
        OnATaxi => (1.0, 48, Lasts::Hours(1, 1)),
        OnACarriage => (1.0, 48, Lasts::Hours(1, 3)),
        UsingToilet => (1.0, 12, Lasts::Minutes(30)),
        Raining => (2.0, 24, Lasts::Hours(1, 1)),
        Snowing => (1.0, 48, Lasts::Hours(1, 1)),
        Thundering => (2.0, 24, Lasts::Minutes(30)),
        DoingMakeup => (2.0, 24, Lasts::Minutes(30)),
        ChangingClothes => (2.0, 12, Lasts::Minutes(30)),
        FlashOfInspiration => (2.0, 24, Lasts::Minutes(30)),
        Creating => (2.0, 24, Lasts::Hours(1, 1)),
        WatchingTv => (2.0, 12, Lasts::Hours(1, 1)),
        ListeningToRadio => (2.0, 24, Lasts::Minutes(30)),
        ReadingNewspaper => (1.0, 24, Lasts::Minutes(30)),
        WantToPlayWater => (1.0, 72, Lasts::Hours(1, 1)),
        WantToSwim => (1.0, 72, Lasts::Hours(1, 1)),
        AsleepTogether => (0.0, 0, Lasts::Hours(1, 4)),
        // What a together action starts, sex included (spec 2026-12-28-
        // together-events-as-a-cooldown-design.md §5).
        BathingTogether
        | ShoweringTogether
        | SaunaTogether
        | UsingToiletTogether
        | SmokingTogether
        | HavingSexTogether
        | WalkingTogether
        | SmokingWeedTogether
        | JoggingTogether
        | YogaTogether
        | StargazingTogether
        | HorseRidingTogether
        | StreakingTogether
        | DrinkingTogether
        | HotSpringTogether
        | FightingTogether
        | WorkingOutTogether
        | SwimmingTogether
        | ScubaDivingTogether
        | SurfingTogether
        | WindsurfingTogether
        | CyclingTogether
        | HikingTogether
        | SkiingTogether
        | DancingTogether
        | AdventuringTogether
        | PlayingWithFireTogether
        | SingingTogether
        | FreeDivingTogether
        | CommittingCrimeTogether
        | FishingTogether
        | NakedHorseRidingTogether
        | NakedYogaTogether
        | NakedHikingTogether
        | NakedHotSpringTogether
        | NakedDancingTogether
        | MassagingTogether
        | NakedMassagingTogether
        | CustomTogether
        | DiscoTogether
        | RockClimbingTogether
        | EatingMushroomsTogether
        | SunbathingTogether
        | HouseViewingTogether
        | EatingHotpotTogether
        | OnHighSpeedRailTogether
        | EatingTogether
        | DrinkingMilkTeaTogether
        | CookingTogether
        | FormalDinnerTogether
        | SparringTogether
        | CarBuyingTogether
        | CampingTogether
        | BarbecuingTogether
        | HuntingTogether
        | FarmingTogether
        | CatchingFishTogether
        | NakedCatchingFishTogether
        | EatingSeafoodTogether
        | AtInternetCafeTogether
        | BodyWashingTogether
        | HotTubTogether => (0.0, 0, Lasts::Minutes(30)),
    };
    Rule {
        weight,
        cooldown_hours,
        lasts,
    }
}

/// The lowest intimacy rung at which she confides an ex or a breakup.
const CONFIDE_MIN_RUNG: u8 = 2;
/// The lowest intimacy rung at which she tells of sudden desire.
const DESIRE_MIN_RUNG: u8 = 3;
/// What a preferred `mid` kind, and a travel-loving persona's `trip`
/// category, weigh relative to the base (§4).
const PREFERENCE_FACTOR: f64 = 3.0;
/// What a kind weighs while an event that leads to it is live (spec
/// 2026-10-25-life-events-follow-ons-and-persona-keys-design.md §2.1), per
/// live prior.
const FOLLOW_FACTOR: f64 = 3.0;
/// How long after it ended a prior stays live.
const FOLLOW_WINDOW_HOURS: i64 = 48;
/// What a kind weighs while what leads to it in life has never happened
/// (spec §3, §4): rare, not impossible.
const UNLIKELY_FACTOR: f64 = 0.2;
/// Hours after any offline kind started before any offline kind can start
/// again (spec 2026-10-16-life-events-offline-and-scares-design.md §3.4): it
/// bounds how often she goes silent.
const OFFLINE_COOLDOWN_HOURS: i64 = 12;

/// How the persona's body fares (§4): it scales the `body` category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Health {
    Weak,
    #[default]
    Normal,
    Strong,
}

impl Health {
    /// `art_metadata.health`; `None` for any other value.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "weak" => Some(Health::Weak),
            "normal" => Some(Health::Normal),
            "strong" => Some(Health::Strong),
            _ => None,
        }
    }
}

/// The kinds bound to a world: each fits only the worlds that have it
/// (`Setting::has_bound`). Every other kind fits every world.
const WORLD_BOUND: [EventKind; 32] = {
    use EventKind::*;
    [
        PoliceEncounter,
        Showering,
        TakingSelfie,
        Gaming,
        WatchingShow,
        BusinessTrip,
        Hospitalized,
        PostSurgery,
        TempWork,
        WantToQuitJob,
        OnACruise,
        OnABus,
        OnATaxi,
        OnATrain,
        OnAPlane,
        Driving,
        SawBag,
        SawClothes,
        OutShopping,
        AdmiringArt,
        CyclingTogether,
        DiscoTogether,
        HotTubTogether,
        HouseViewingTogether,
        OnHighSpeedRailTogether,
        OnTheRoad,
        OnACarriage,
        FightingTogether,
        CarBuyingTogether,
        // Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
        // windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §9.2.
        WatchingTv,
        ListeningToRadio,
        ReadingNewspaper,
    ]
};

/// The world a persona lives in, `art_metadata.setting` (spec
/// 2026-11-08-strip-and-world-setting-design.md §4; spec 2026-12-09-card-v1-6-1-design.md
/// §7; spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-
/// card-v1-6-2-worlds-design.md §6.1; spec 2026-12-10-one-pass-over-the-
/// worlds-the-nature-class-world-rules-four-give-items-and-two-life-events-
/// design.md §3). Absent or unknown reads as `Modern`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Setting {
    #[default]
    Modern,
    Fantasy,
    /// A neon city run by corporations.
    Cyberpunk,
    /// After the end of the world.
    Wasteland,
    /// Brass, steam and gaslight.
    Steampunk,
    /// An electronic future where everyone is digital life, a mind living in
    /// data.
    Digital,
    /// A world of creatures their trainers catch, raise and battle.
    MonsterTrainer,
    /// Antiquity.
    Ancient,
    /// The Middle Ages.
    Medieval,
    /// The Renaissance.
    Renaissance,
    /// The age of sail and discovery.
    AgeOfDiscovery,
    /// Steam, factories and railways.
    IndustrialRevolution,
    /// The adventure world of an online role-playing game.
    Mmorpg,
    /// Nomad households on the grassland, following water and grass: a world
    /// of the nature class (spec 2026-12-10-one-pass-over-the-worlds-the-
    /// nature-class-world-rules-four-give-items-and-two-life-events-design.md
    /// §4).
    Steppe,
    AncientRome,
    AncientGreece,
    AncientEgypt,
    /// The Old Stone Age.
    Paleolithic,
    /// The Shang court of the lake of wine and the forest of meat.
    Shang,
    /// A space age where aliens have come and samurai are still about.
    Space,
    /// The communist world of great harmony.
    CommunistUtopia,
    /// A dream, where anything can happen: every kind fits.
    Dream,
    /// Secret agents from the Second World War through the Cold War (spec
    /// 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-event-
    /// cue-absence-design.md §4.2).
    WartimeSpy,
    /// An era in which clothes do not exist (spec 2026-12-09-unclothed-world-
    /// battle-maidens-and-four-wear-styles-design.md §2).
    Unclothed,
    /// The battle maidens' land, whose fighters do not mind being seen (§3).
    BattleMaidens,
    /// Wizards and a school of magic, hidden from ordinary eyes (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-
    /// v1-6-2-worlds-design.md §6, as are the worlds below).
    WizardSchool,
    /// A society that honours science and mathematics, run by engineers and
    /// scientists.
    Technocracy,
    /// Turbulent years between an old order and a new one.
    Upheaval,
    /// A new era just after a war, everything to rebuild.
    Rebuilding,
    /// An alien fleet is on its way, and mankind lives on a countdown.
    AlienArrival,
    /// The age when the world had just been made.
    DawnOfCreation,
    /// All land has sunk, and people drift on the sea.
    DrownedWorld,
    /// A premise: some people have strange powers and duel in secret (spec
    /// 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-event-
    /// cue-absence-design.md §5).
    UncannyPowers,
    /// A world where everyone is an artist.
    Artists,
    /// A world where everyone is a philosopher.
    Philosophers,
    /// A world where everyone is an economist.
    Economists,
    /// A dark age of fallen civilisation.
    DarkAge,
    /// The sun no longer rises.
    EternalNight,
    /// The sun never sets.
    EternalDay,
    /// A world of ice, where people survive in the snow.
    Frozen,
    /// Tribal life deep in the rainforest.
    Rainforest,
    /// The world of great harmony, where all under heaven is held in common
    /// (spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §3.3).
    Harmony,
    /// A virus and the walking dead; everyone keeps very clean (§6.2).
    Outbreak,
    /// Mankind is near extinction.
    SurvivalCrisis,
    /// A city-state that worships the body and likes to show it (§6.2).
    BodyCult,
    /// After the end, all of mankind lives on one train that never stops.
    LastTrain,
    /// The boom years of neon and city pop; everyone loves money (§6.2).
    BoomYears,
    /// The golden age of the caliphs, as the Thousand and One Nights tell it.
    ArabianNights,
    /// The years of the Great Depression (spec 2026-12-10-one-pass-over-the-
    /// worlds-the-nature-class-world-rules-four-give-items-and-two-life-
    /// events-design.md §3, as are the worlds below), every trade withered.
    GreatDepression,
    /// A premise: a city with a high crime rate, where everyone takes risks
    /// and steals (v3.0.2 §5.4).
    CrimeCity,
    /// A small market town where humans and beastfolk live together, slovenly
    /// and easy-going.
    BeastfolkTown,
    /// The hidden village of the ninja.
    NinjaVillage,
    /// A fairy-tale world of princesses, castles and talking animals.
    FairyTale,
    /// The age of the Viking raiders.
    Vikings,
    /// The Vedic age.
    Vedic,
    /// Mesopotamia, the land between the two rivers.
    Mesopotamia,
    /// The age when dinosaurs roam.
    DinosaurAge,
    /// Atlantis, given over to pleasure, a world without weapons (§5.1).
    Atlantis,
    /// A feudal society of slavery, masters and slaves sharply apart.
    SlaveFeudal,
    /// The caravans and oasis city-states of the Silk Road.
    SilkRoad,
    /// The city-states of the old civilisations of the Maya and the Aztecs.
    Mesoamerica,
    /// The land of the dead, where the departed join their families on feast
    /// days.
    LandOfTheDead,
    Atompunk,
    /// The age when mankind sails and settles space: deep-space ships, star
    /// fleets and a base on the Moon.
    DeepSpace,
    /// Mankind pilots giant humanoid weapons against the enemy that comes,
    /// from the fortress cities of Earth out to the space colonies.
    MechaWar,
    /// Country households out in nature, living by farming, herding, fishing,
    /// hunting and the woods (§4).
    Nature,
    /// Fishing villages by the sea and on its islands, living by the catch
    /// (§4).
    Seaside,
    /// A small island cut off from the world (§4).
    RemoteIsland,
    /// The age of the cowboys of the West (§4).
    WildWest,
    /// A police state, with someone watching everywhere.
    PoliceState,
    /// A world where penguins rule mankind.
    PenguinRule,
    /// A world where time is the currency and lifespans are bought and sold.
    TimeCurrency,
    /// A world where everyone loves a drink and has a keen palate (§5.2).
    Drinkers,
    /// A world that puts sex above everything (§5.2).
    ErosFirst,
    /// A world where nobody wears underwear (§5.3).
    NoUnderwear,
    /// A world where nobody wears outer clothes: underwear, swimwear,
    /// bathrobes, towels and sexy nightwear only (§5.3).
    NoOuterwear,
    /// A world where leaves are the only clothes (§5.3).
    LeafClothes,
    /// A world without firearms (§5.1).
    NoFirearms,
    /// A world where the rain never stops (§5.4).
    AlwaysRaining,
    /// A world without toilets (spec 2026-12-12-worlds-into-premises-eight-
    /// premises-card-v1-7-2-and-event-cue-absence-design.md §5.5).
    NoToilets,
    /// A premise: the world is under the sea, and people live in the water
    /// (spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §7).
    /// It has no weather, and no sea to go and see.
    Undersea,
    /// A premise: a world without contraception (spec 2026-12-26-v3-3-2-
    /// recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
    /// §5.6). It rules nothing in or out.
    NoContraception,
    /// A premise: the jianghu, where everyone stands by their friends (spec
    /// 2026-12-31-jianghu-and-the-loyal-key-design.md §3).
    Jianghu,
    /// The world inside a video game (§7): a place of the `cyber` class.
    VideoGame,
}

impl Setting {
    pub const ALL: [Setting; 84] = [
        Setting::Modern,
        Setting::Fantasy,
        Setting::Cyberpunk,
        Setting::Wasteland,
        Setting::Steampunk,
        Setting::Digital,
        Setting::MonsterTrainer,
        Setting::Ancient,
        Setting::Medieval,
        Setting::Renaissance,
        Setting::AgeOfDiscovery,
        Setting::IndustrialRevolution,
        Setting::Mmorpg,
        Setting::Steppe,
        Setting::AncientRome,
        Setting::AncientGreece,
        Setting::AncientEgypt,
        Setting::Paleolithic,
        Setting::Shang,
        Setting::Space,
        Setting::CommunistUtopia,
        Setting::Dream,
        Setting::WartimeSpy,
        Setting::Unclothed,
        Setting::BattleMaidens,
        Setting::WizardSchool,
        Setting::Technocracy,
        Setting::Upheaval,
        Setting::Rebuilding,
        Setting::AlienArrival,
        Setting::DawnOfCreation,
        Setting::DrownedWorld,
        Setting::UncannyPowers,
        Setting::Artists,
        Setting::Philosophers,
        Setting::Economists,
        Setting::DarkAge,
        Setting::EternalNight,
        Setting::EternalDay,
        Setting::Frozen,
        Setting::Rainforest,
        Setting::Harmony,
        Setting::Outbreak,
        Setting::SurvivalCrisis,
        Setting::BodyCult,
        Setting::LastTrain,
        Setting::BoomYears,
        Setting::ArabianNights,
        Setting::GreatDepression,
        Setting::CrimeCity,
        Setting::BeastfolkTown,
        Setting::NinjaVillage,
        Setting::FairyTale,
        Setting::Vikings,
        Setting::Vedic,
        Setting::Mesopotamia,
        Setting::DinosaurAge,
        Setting::Atlantis,
        Setting::SlaveFeudal,
        Setting::SilkRoad,
        Setting::Mesoamerica,
        Setting::LandOfTheDead,
        Setting::Atompunk,
        Setting::DeepSpace,
        Setting::MechaWar,
        Setting::Nature,
        Setting::Seaside,
        Setting::RemoteIsland,
        Setting::WildWest,
        Setting::PoliceState,
        Setting::PenguinRule,
        Setting::TimeCurrency,
        Setting::Drinkers,
        Setting::ErosFirst,
        Setting::NoUnderwear,
        Setting::NoOuterwear,
        Setting::LeafClothes,
        Setting::NoFirearms,
        Setting::AlwaysRaining,
        Setting::NoToilets,
        Setting::Undersea,
        Setting::NoContraception,
        Setting::Jianghu,
        Setting::VideoGame,
    ];

    /// Whether clothes exist in this world: `false` for `unclothed` alone
    /// (spec 2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-
    /// design.md §2).
    pub fn has_clothes(self) -> bool {
        self != Setting::Unclothed
    }

    /// Whether toilets exist in this world: `false` for `no_toilets` alone
    /// (spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §5.5). Without them `using_toilet` is
    /// never drawn and a `toilet_together` is refused before the judge.
    pub fn has_toilets(self) -> bool {
        self != Setting::NoToilets
    }

    /// Whether firearms exist in this world: `false` for `no_firearms`, and
    /// for `atlantis`, which has no weapons at all (spec 2026-12-10-one-pass-
    /// over-the-worlds-the-nature-class-world-rules-four-give-items-and-two-
    /// life-events-design.md §5.1). Without them a `give` of `gun` is refused
    /// before the judge.
    pub fn has_firearms(self) -> bool {
        self != Setting::NoFirearms && self.has_weapons()
    }

    /// Whether weapons exist in this world: `false` for `atlantis` alone
    /// (§5.1). Without them `fighting_together` never fits and a `give` of
    /// `knife` is refused before the judge.
    pub fn has_weapons(self) -> bool {
        self != Setting::Atlantis
    }

    /// The line this world gives the wardrobe steward for `[世界规则]`, when
    /// it has one (spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-
    /// world-rules-four-give-items-and-two-life-events-design.md §5.3): the
    /// rule of each of the three clothing premises, and the one line every
    /// world of the nature class shares (§4.3), the `nature` premise among
    /// them.
    pub fn clothing_line(self) -> Option<&'static str> {
        match self {
            Setting::NoUnderwear => Some("这个世界没有人穿内衣"),
            Setting::NoOuterwear => {
                Some("这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣")
            }
            Setting::LeafClothes => Some("这个世界的衣服只有树叶做的"),
            s if s.class() == WorldClass::Nature => {
                Some("她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走")
            }
            _ => None,
        }
    }

    /// Whether an `ask_wear` of `style` remains in this world (§5.3):
    /// `no_underwear` leaves every style but `underwear` and `lingerie`;
    /// `no_outerwear` leaves `underwear`, `lingerie`, `sexy_pajamas`,
    /// `swimsuit`, `bathrobe` and `towel`; `leaf_clothes` leaves `leaves` and
    /// `leaf`; every other world leaves them all. An ask for a style that
    /// does not remain is refused before the judge.
    pub fn wears(self, style: WearStyle) -> bool {
        use WearStyle::*;
        match self {
            Setting::NoUnderwear => !matches!(style, Underwear | Lingerie),
            Setting::NoOuterwear => matches!(
                style,
                Underwear | Lingerie | SexyPajamas | Swimsuit | Bathrobe | Towel
            ),
            Setting::LeafClothes => matches!(style, Leaves | Leaf),
            _ => true,
        }
    }

    /// Whether this world is a premise, a statement about how things are
    /// with no era or land of its own, and not a place (spec 2026-12-10-
    /// card-v1-7-composite-worlds-world-system-follows-the-card-and-four-
    /// keys-design.md §2.2; spec 2026-12-10-one-pass-over-the-worlds-the-
    /// nature-class-world-rules-four-give-items-and-two-life-events-design.md
    /// §3.2). Among several worlds a premise brings its rules and no list,
    /// but for `fighting_together` with `uncanny_powers`, `crime_city` or
    /// `jianghu`,
    /// and `ancient` or `nature` give the list when no place does (spec
    /// 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-event-
    /// cue-absence-design.md §5.1, §5.3); alone it is read as every world
    /// is.
    pub fn is_premise(self) -> bool {
        matches!(
            self,
            Setting::Unclothed
                | Setting::Technocracy
                | Setting::AlienArrival
                | Setting::Artists
                | Setting::Philosophers
                | Setting::Economists
                | Setting::EternalNight
                | Setting::EternalDay
                | Setting::SurvivalCrisis
                | Setting::PoliceState
                | Setting::PenguinRule
                | Setting::TimeCurrency
                | Setting::Drinkers
                | Setting::ErosFirst
                | Setting::NoUnderwear
                | Setting::NoOuterwear
                | Setting::LeafClothes
                | Setting::NoFirearms
                | Setting::AlwaysRaining
                | Setting::Ancient
                | Setting::Nature
                | Setting::UncannyPowers
                | Setting::CrimeCity
                | Setting::NoToilets
                | Setting::Undersea
                | Setting::NoContraception
                | Setting::Jianghu
        )
    }

    /// `art_metadata.hygienic` as this world reads it (§6.2): what the card
    /// writes, and in `outbreak` an absent key reads `true`.
    pub fn hygienic(self, card: Option<bool>) -> Option<bool> {
        card.or((self == Setting::Outbreak).then_some(true))
    }

    /// `art_metadata.loves_money` as this world reads it (§6.2): what the
    /// card writes; an absent key reads `true` in `boom_years` and `false`
    /// everywhere else.
    pub fn loves_money(self, card: Option<bool>) -> bool {
        card.unwrap_or(self == Setting::BoomYears)
    }

    /// `art_metadata.risky` as this world reads it (spec 2026-12-12-worlds-
    /// into-premises-eight-premises-card-v1-7-2-and-event-cue-absence-
    /// design.md §5.4): in `crime_city` a neutral or absent key reads
    /// `love`; what the card writes otherwise is kept.
    pub fn risky(self, card: Taste) -> Taste {
        match card {
            Taste::Neutral if self == Setting::CrimeCity => Taste::Love,
            card => card,
        }
    }

    /// `art_metadata.loves_stealing` as this world reads it (§5.4): what the
    /// card writes; an absent key reads `true` in `crime_city` and `false`
    /// everywhere else.
    pub fn loves_stealing(self, card: Option<bool>) -> bool {
        card.unwrap_or(self == Setting::CrimeCity)
    }

    /// `art_metadata.loyal` as this world reads it (spec 2026-12-31-jianghu-
    /// and-the-loyal-key-design.md §4): what the card writes; an absent key
    /// reads `true` in `jianghu` and `false` everywhere else.
    pub fn loyal(self, card: Option<bool>) -> bool {
        card.unwrap_or(self == Setting::Jianghu)
    }

    /// `art_metadata.alcoholic` as this world reads it (spec 2026-12-10-one-
    /// pass-over-the-worlds-the-nature-class-world-rules-four-give-items-and-
    /// two-life-events-design.md §5.2): what the card writes, and in
    /// `drinkers` an absent key reads `true`.
    pub fn alcoholic(self, card: Option<bool>) -> Option<bool> {
        card.or((self == Setting::Drinkers).then_some(true))
    }

    /// `art_metadata.sex_addict` as this world reads it (§5.2): what the
    /// card writes, and in `eros_first` an absent key reads `true`.
    pub fn sex_addict(self, card: Option<bool>) -> Option<bool> {
        card.or((self == Setting::ErosFirst).then_some(true))
    }

    /// The class this world belongs to (spec 2026-12-09-world-classes-six-
    /// together-actions-leaf-makeup-thunder-design.md §2.1; spec 2026-12-10-
    /// break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-
    /// design.md §6.1; spec 2026-12-10-one-pass-over-the-worlds-the-nature-
    /// class-world-rules-four-give-items-and-two-life-events-design.md §3). It
    /// carries the part of the bound kinds its worlds share; the nature class
    /// alone also reaches two prompts, through its places (§4.3).
    pub fn class(self) -> WorldClass {
        use Setting::*;
        match self {
            Modern | MonsterTrainer | IndustrialRevolution | CommunistUtopia | Dream
            | WartimeSpy | Unclothed | Technocracy | Upheaval | Rebuilding | AlienArrival
            | UncannyPowers | Artists | Philosophers | Economists | EternalNight | EternalDay
            | Outbreak | SurvivalCrisis | BoomYears | GreatDepression | CrimeCity
            | BeastfolkTown | PoliceState | PenguinRule | TimeCurrency | Drinkers | ErosFirst
            | NoUnderwear | NoOuterwear | LeafClothes | NoFirearms | AlwaysRaining | NoToilets
            | Undersea | NoContraception | Jianghu => WorldClass::Modern,
            Fantasy | Ancient | Medieval | Renaissance | AgeOfDiscovery | Mmorpg | AncientRome
            | AncientGreece | AncientEgypt | Paleolithic | Shang | BattleMaidens | WizardSchool
            | DawnOfCreation | DarkAge | Rainforest | Harmony | BodyCult | ArabianNights
            | NinjaVillage | FairyTale | Vikings | Vedic | Mesopotamia | DinosaurAge | Atlantis
            | SlaveFeudal | SilkRoad | Mesoamerica | LandOfTheDead => WorldClass::Fantasy,
            Wasteland | Steampunk | Space | LastTrain | Atompunk | DeepSpace | MechaWar => {
                WorldClass::Scifi
            }
            Cyberpunk | Digital | VideoGame => WorldClass::Cyber,
            Steppe | DrownedWorld | Frozen | Nature | Seaside | RemoteIsland | WildWest => {
                WorldClass::Nature
            }
        }
    }

    /// Whether this world has a kind of [`WORLD_BOUND`]: its class's base
    /// list, plus the kinds it adds, minus the kinds it removes; `dream` has
    /// every one (spec 2026-12-09-world-classes-six-together-actions-leaf-
    /// makeup-thunder-design.md §2.2, §2.3; spec 2026-12-10-break-up-
    /// chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §6.1; spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-
    /// rules-four-give-items-and-two-life-events-design.md §3).
    fn has_bound(self, kind: EventKind) -> bool {
        if self == Setting::Dream {
            return WORLD_BOUND.contains(&kind);
        }
        (self.class().base().contains(&kind) || self.adds().contains(&kind))
            && !self.removes().contains(&kind)
    }

    /// The bound kinds this world has beyond its class's base (§2.3).
    fn adds(self) -> &'static [EventKind] {
        use EventKind::*;
        const RENAISSANCE: &[EventKind] = &[
            WatchingShow,
            BusinessTrip,
            TempWork,
            WantToQuitJob,
            SawBag,
            SawClothes,
            OutShopping,
            AdmiringArt,
            HouseViewingTogether,
        ];
        const CLASSICAL: &[EventKind] = &[
            WatchingShow,
            BusinessTrip,
            TempWork,
            WantToQuitJob,
            SawBag,
            SawClothes,
            OutShopping,
            AdmiringArt,
            HouseViewingTogether,
            Showering,
        ];
        match self {
            Setting::IndustrialRevolution | Setting::Upheaval | Setting::GreatDepression => {
                &[OnACarriage]
            }
            Setting::WartimeSpy
            | Setting::UncannyPowers
            | Setting::Outbreak
            | Setting::LastTrain
            | Setting::CrimeCity
            | Setting::Jianghu
            | Setting::WildWest
            | Setting::DrownedWorld
            | Setting::Frozen => &[FightingTogether],
            Setting::MonsterTrainer => &[OnTheRoad, FightingTogether],
            Setting::Ancient
            | Setting::Medieval
            | Setting::Harmony
            | Setting::FairyTale
            | Setting::Vedic
            | Setting::SlaveFeudal
            | Setting::Mesoamerica
            | Setting::LandOfTheDead => &[WatchingShow],
            Setting::Shang => &[WatchingShow, Showering],
            Setting::Renaissance | Setting::AgeOfDiscovery | Setting::SilkRoad => RENAISSANCE,
            Setting::AncientRome
            | Setting::AncientGreece
            | Setting::AncientEgypt
            | Setting::BodyCult
            | Setting::ArabianNights
            | Setting::Mesopotamia
            | Setting::Atlantis => CLASSICAL,
            Setting::Mmorpg => &[WatchingShow, SawBag, SawClothes, OutShopping],
            Setting::WizardSchool => &[
                OnATrain,
                WatchingShow,
                SawBag,
                SawClothes,
                OutShopping,
                Showering,
            ],
            Setting::Wasteland => &[Driving, OnTheRoad, FightingTogether, ListeningToRadio],
            Setting::Space | Setting::DeepSpace | Setting::MechaWar => &[
                TakingSelfie,
                Gaming,
                OnABus,
                OnATaxi,
                OnAPlane,
                Driving,
                DiscoTogether,
                HotTubTogether,
                OnHighSpeedRailTogether,
                FightingTogether,
                WatchingTv,
                ListeningToRadio,
            ],
            Setting::Steampunk => &[ReadingNewspaper],
            Setting::Atompunk => &[WatchingTv, ListeningToRadio, ReadingNewspaper],
            _ => &[],
        }
    }

    /// The bound kinds of its class's base this world lacks (§2.3).
    fn removes(self) -> &'static [EventKind] {
        use EventKind::*;
        match self {
            Setting::IndustrialRevolution => &[
                TakingSelfie,
                Gaming,
                OnABus,
                OnATaxi,
                OnAPlane,
                Driving,
                DiscoTogether,
                HotTubTogether,
                OnHighSpeedRailTogether,
                WatchingTv,
                ListeningToRadio,
            ],
            Setting::WartimeSpy
            | Setting::Upheaval
            | Setting::Rebuilding
            | Setting::GreatDepression => &[
                TakingSelfie,
                Gaming,
                DiscoTogether,
                HotTubTogether,
                OnHighSpeedRailTogether,
                WatchingTv,
            ],
            Setting::BoomYears => &[TakingSelfie],
            Setting::CommunistUtopia => &[
                PoliceEncounter,
                SawBag,
                SawClothes,
                OutShopping,
                HouseViewingTogether,
                WantToQuitJob,
                CarBuyingTogether,
            ],
            Setting::MonsterTrainer => &[OnAPlane],
            Setting::Unclothed => &[SawClothes],
            Setting::Paleolithic
            | Setting::Space
            | Setting::DawnOfCreation
            | Setting::Rainforest
            | Setting::DinosaurAge
            | Setting::DeepSpace
            | Setting::MechaWar => &[OnACarriage],
            Setting::Atlantis => &[FightingTogether],
            Setting::RemoteIsland => &[OnAPlane, OnATrain, BusinessTrip, OnACarriage],
            Setting::WildWest => &[
                TakingSelfie,
                Gaming,
                OnABus,
                OnATaxi,
                OnAPlane,
                Driving,
                WatchingTv,
                ListeningToRadio,
            ],
            // Every kind of the steampunk base but cycling; a car is still
            // bought (§2.3).
            Setting::Wasteland => &[
                PoliceEncounter,
                Showering,
                WatchingShow,
                BusinessTrip,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnACruise,
                OnATrain,
                SawBag,
                SawClothes,
                OutShopping,
                AdmiringArt,
                HouseViewingTogether,
                OnACarriage,
            ],
            // Every kind of the nature base but cycling, driving, the road on
            // foot and the car she buys (spec 2026-12-10-one-pass-over-the-
            // worlds-the-nature-class-world-rules-four-give-items-and-two-
            // life-events-design.md §4.2), and the radio (spec 2026-12-13-
            // five-accessories-shoes-six-card-keys-two-worlds-windsurf-five-
            // life-events-served-model-and-card-v1-7-3-design.md §9.2).
            Setting::Frozen => &[
                PoliceEncounter,
                Showering,
                TakingSelfie,
                Gaming,
                WatchingShow,
                BusinessTrip,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnACruise,
                OnABus,
                OnATaxi,
                OnATrain,
                OnAPlane,
                SawBag,
                SawClothes,
                OutShopping,
                OnACarriage,
                WatchingTv,
                ReadingNewspaper,
            ],
            // Every kind of the nature base but the cruise (§4.2).
            Setting::DrownedWorld => &[
                PoliceEncounter,
                Showering,
                TakingSelfie,
                Gaming,
                WatchingShow,
                BusinessTrip,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnABus,
                OnATaxi,
                OnATrain,
                OnAPlane,
                Driving,
                SawBag,
                SawClothes,
                OutShopping,
                CyclingTogether,
                OnTheRoad,
                OnACarriage,
                CarBuyingTogether,
                WatchingTv,
                ListeningToRadio,
                ReadingNewspaper,
            ],
            Setting::LastTrain => &[
                BusinessTrip,
                OnACruise,
                SawBag,
                SawClothes,
                OutShopping,
                AdmiringArt,
                CyclingTogether,
                HouseViewingTogether,
                OnACarriage,
                CarBuyingTogether,
            ],
            Setting::Digital => &[
                Hospitalized,
                PostSurgery,
                OnACruise,
                OnABus,
                OnATaxi,
                OnAPlane,
                SawBag,
                SawClothes,
                OutShopping,
                AdmiringArt,
                CyclingTogether,
                HouseViewingTogether,
            ],
            _ => &[],
        }
    }
}

/// The five classes the worlds fall into (spec 2026-12-09-world-classes-six-
/// together-actions-leaf-makeup-thunder-design.md §2.1): `modern` from the
/// Industrial Revolution on; `fantasy`, and every age before it, the ancient
/// ones as a literary backdrop; `scifi`, science fiction and steampunk, the
/// wasteland included; `cyber`; and `nature`, life lived off the land, close
/// to modern (spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-
/// rules-four-give-items-and-two-life-events-design.md §4). It follows from
/// `setting` and reaches no wire field, and no prompt but through a world of
/// the nature class, the `nature` premise included ([`Worlds::lives_off_the_land`];
/// §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldClass {
    Modern,
    Fantasy,
    Scifi,
    Cyber,
    Nature,
}

impl WorldClass {
    /// The bound kinds every world of the class has unless it removes them
    /// (§2.2): the list of its namesake world, and `car_buying_together` in
    /// every class but fantasy (§4.3). The nature class has `modern`'s
    /// without the disco, the high-speed rail, the gallery, the house viewing
    /// and the hot tub, and with the road on foot and the carriage (spec
    /// 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-four-
    /// give-items-and-two-life-events-design.md §4.1).
    fn base(self) -> &'static [EventKind] {
        use EventKind::*;
        match self {
            WorldClass::Modern => &[
                PoliceEncounter,
                Showering,
                TakingSelfie,
                Gaming,
                WatchingShow,
                BusinessTrip,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnACruise,
                OnABus,
                OnATaxi,
                OnATrain,
                OnAPlane,
                Driving,
                SawBag,
                SawClothes,
                OutShopping,
                AdmiringArt,
                CyclingTogether,
                DiscoTogether,
                HotTubTogether,
                HouseViewingTogether,
                OnHighSpeedRailTogether,
                CarBuyingTogether,
                WatchingTv,
                ListeningToRadio,
                ReadingNewspaper,
            ],
            WorldClass::Fantasy => &[OnTheRoad, OnACarriage, FightingTogether],
            WorldClass::Scifi => &[
                PoliceEncounter,
                Showering,
                WatchingShow,
                BusinessTrip,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnACruise,
                OnATrain,
                SawBag,
                SawClothes,
                OutShopping,
                AdmiringArt,
                CyclingTogether,
                HouseViewingTogether,
                OnACarriage,
                CarBuyingTogether,
            ],
            WorldClass::Cyber => &[
                PoliceEncounter,
                Showering,
                TakingSelfie,
                Gaming,
                WatchingShow,
                BusinessTrip,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnACruise,
                OnABus,
                OnATaxi,
                OnATrain,
                OnAPlane,
                Driving,
                SawBag,
                SawClothes,
                OutShopping,
                AdmiringArt,
                CyclingTogether,
                DiscoTogether,
                HotTubTogether,
                HouseViewingTogether,
                OnHighSpeedRailTogether,
                FightingTogether,
                CarBuyingTogether,
                WatchingTv,
                ListeningToRadio,
            ],
            WorldClass::Nature => &[
                PoliceEncounter,
                Showering,
                TakingSelfie,
                Gaming,
                WatchingShow,
                BusinessTrip,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnACruise,
                OnABus,
                OnATaxi,
                OnATrain,
                OnAPlane,
                Driving,
                SawBag,
                SawClothes,
                OutShopping,
                CyclingTogether,
                OnTheRoad,
                OnACarriage,
                CarBuyingTogether,
                WatchingTv,
                ListeningToRadio,
                ReadingNewspaper,
            ],
        }
    }
}

impl Setting {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "modern" => Some(Setting::Modern),
            "fantasy" => Some(Setting::Fantasy),
            "cyberpunk" => Some(Setting::Cyberpunk),
            "wasteland" => Some(Setting::Wasteland),
            "steampunk" => Some(Setting::Steampunk),
            "digital" => Some(Setting::Digital),
            "monster_trainer" => Some(Setting::MonsterTrainer),
            "ancient" => Some(Setting::Ancient),
            "medieval" => Some(Setting::Medieval),
            "renaissance" => Some(Setting::Renaissance),
            "age_of_discovery" => Some(Setting::AgeOfDiscovery),
            "industrial_revolution" => Some(Setting::IndustrialRevolution),
            "mmorpg" => Some(Setting::Mmorpg),
            "steppe" => Some(Setting::Steppe),
            "ancient_rome" => Some(Setting::AncientRome),
            "ancient_greece" => Some(Setting::AncientGreece),
            "ancient_egypt" => Some(Setting::AncientEgypt),
            "paleolithic" => Some(Setting::Paleolithic),
            "shang" => Some(Setting::Shang),
            "space" => Some(Setting::Space),
            "communist_utopia" => Some(Setting::CommunistUtopia),
            "dream" => Some(Setting::Dream),
            "wartime_spy" => Some(Setting::WartimeSpy),
            "unclothed" => Some(Setting::Unclothed),
            "battle_maidens" => Some(Setting::BattleMaidens),
            "wizard_school" => Some(Setting::WizardSchool),
            "technocracy" => Some(Setting::Technocracy),
            "upheaval" => Some(Setting::Upheaval),
            "rebuilding" => Some(Setting::Rebuilding),
            "alien_arrival" => Some(Setting::AlienArrival),
            "dawn_of_creation" => Some(Setting::DawnOfCreation),
            "drowned_world" => Some(Setting::DrownedWorld),
            "uncanny_powers" => Some(Setting::UncannyPowers),
            "artists" => Some(Setting::Artists),
            "philosophers" => Some(Setting::Philosophers),
            "economists" => Some(Setting::Economists),
            "dark_age" => Some(Setting::DarkAge),
            "eternal_night" => Some(Setting::EternalNight),
            "eternal_day" => Some(Setting::EternalDay),
            "frozen" => Some(Setting::Frozen),
            "rainforest" => Some(Setting::Rainforest),
            "harmony" => Some(Setting::Harmony),
            "outbreak" => Some(Setting::Outbreak),
            "survival_crisis" => Some(Setting::SurvivalCrisis),
            "body_cult" => Some(Setting::BodyCult),
            "last_train" => Some(Setting::LastTrain),
            "boom_years" => Some(Setting::BoomYears),
            "arabian_nights" => Some(Setting::ArabianNights),
            "great_depression" => Some(Setting::GreatDepression),
            "crime_city" => Some(Setting::CrimeCity),
            "beastfolk_town" => Some(Setting::BeastfolkTown),
            "ninja_village" => Some(Setting::NinjaVillage),
            "fairy_tale" => Some(Setting::FairyTale),
            "vikings" => Some(Setting::Vikings),
            "vedic" => Some(Setting::Vedic),
            "mesopotamia" => Some(Setting::Mesopotamia),
            "dinosaur_age" => Some(Setting::DinosaurAge),
            "atlantis" => Some(Setting::Atlantis),
            "slave_feudal" => Some(Setting::SlaveFeudal),
            "silk_road" => Some(Setting::SilkRoad),
            "mesoamerica" => Some(Setting::Mesoamerica),
            "land_of_the_dead" => Some(Setting::LandOfTheDead),
            "atompunk" => Some(Setting::Atompunk),
            "deep_space" => Some(Setting::DeepSpace),
            "mecha_war" => Some(Setting::MechaWar),
            "nature" => Some(Setting::Nature),
            "seaside" => Some(Setting::Seaside),
            "remote_island" => Some(Setting::RemoteIsland),
            "wild_west" => Some(Setting::WildWest),
            "police_state" => Some(Setting::PoliceState),
            "penguin_rule" => Some(Setting::PenguinRule),
            "time_currency" => Some(Setting::TimeCurrency),
            "drinkers" => Some(Setting::Drinkers),
            "eros_first" => Some(Setting::ErosFirst),
            "no_underwear" => Some(Setting::NoUnderwear),
            "no_outerwear" => Some(Setting::NoOuterwear),
            "leaf_clothes" => Some(Setting::LeafClothes),
            "no_firearms" => Some(Setting::NoFirearms),
            "always_raining" => Some(Setting::AlwaysRaining),
            "no_toilets" => Some(Setting::NoToilets),
            "undersea" => Some(Setting::Undersea),
            "no_contraception" => Some(Setting::NoContraception),
            "jianghu" => Some(Setting::Jianghu),
            "video_game" => Some(Setting::VideoGame),
            _ => None,
        }
    }
}

/// The worlds a persona lives in at once, `art_metadata.setting` (spec
/// 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-
/// four-keys-design.md §2): up to five distinct places and eight distinct
/// premises ([`Worlds::of`]), in the card's order. One member is that world and nothing more; several combine as the
/// union of what the places among them have, and a member's prohibition (no
/// clothes, no toilets, and those of spec 2026-12-10-one-pass-over-the-worlds-
/// the-nature-class-world-rules-four-give-items-and-two-life-events-design.md
/// §5.1) holds for them all. `Default` is `modern` alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Worlds {
    members: [Setting; Worlds::PLACES + Worlds::PREMISES],
    len: usize,
}

impl Default for Worlds {
    fn default() -> Self {
        Setting::default().into()
    }
}

impl From<Setting> for Worlds {
    fn from(setting: Setting) -> Self {
        Worlds {
            members: [setting; Worlds::PLACES + Worlds::PREMISES],
            len: 1,
        }
    }
}

impl Worlds {
    /// How many places a card can live in at once (spec 2026-12-12-worlds-
    /// into-premises-eight-premises-card-v1-7-2-and-event-cue-absence-
    /// design.md §6).
    pub const PLACES: usize = 5;

    /// How many premises a card can lay over them, counted apart (§6).
    pub const PREMISES: usize = 8;

    /// The first [`Worlds::PLACES`] distinct places and the first
    /// [`Worlds::PREMISES`] distinct premises of `settings`, in their order:
    /// a member past its own cap is dropped where it stands and the members
    /// after it are still read. `modern` alone when there is none.
    pub fn of(settings: &[Setting]) -> Self {
        let mut worlds = Worlds {
            members: [settings.first().copied().unwrap_or_default();
                Worlds::PLACES + Worlds::PREMISES],
            len: 0,
        };
        let (mut places, mut premises) = (0, 0);
        for &setting in settings {
            if worlds.contains(setting) {
                continue;
            }
            let count = if setting.is_premise() {
                &mut premises
            } else {
                &mut places
            };
            let cap = if setting.is_premise() {
                Worlds::PREMISES
            } else {
                Worlds::PLACES
            };
            if *count < cap {
                *count += 1;
                worlds.members[worlds.len] = setting;
                worlds.len += 1;
            }
        }
        worlds.len = worlds.len.max(1);
        worlds
    }

    /// The worlds a card's `setting` names (§2.1): a string names one, an
    /// array up to five places and eight premises ([`Worlds::of`]), its
    /// unknown keys, non-strings and repeats dropped.
    /// `None` when it names no world the engine knows; that card lives in
    /// `modern` ([`Worlds::default`]).
    pub fn from_card(setting: Option<&serde_json::Value>) -> Option<Self> {
        let named: Vec<Setting> = match setting? {
            serde_json::Value::String(key) => Setting::parse(key).into_iter().collect(),
            serde_json::Value::Array(keys) => keys
                .iter()
                .filter_map(|key| key.as_str())
                .filter_map(Setting::parse)
                .collect(),
            _ => Vec::new(),
        };
        (!named.is_empty()).then(|| Worlds::of(&named))
    }

    /// Her worlds, in the card's order.
    pub fn members(&self) -> &[Setting] {
        &self.members[..self.len]
    }

    pub fn contains(&self, setting: Setting) -> bool {
        self.members().contains(&setting)
    }

    /// Whether clothes exist: `false` with a world without them among her
    /// worlds ([`Setting::has_clothes`]; §2.2).
    pub fn has_clothes(&self) -> bool {
        self.members().iter().all(|s| s.has_clothes())
    }

    /// Whether toilets exist: `false` with a world without them among her
    /// worlds ([`Setting::has_toilets`]; §2.2).
    pub fn has_toilets(&self) -> bool {
        self.members().iter().all(|s| s.has_toilets())
    }

    /// Whether firearms exist: `false` with a world without them among her
    /// worlds ([`Setting::has_firearms`]; spec 2026-12-10-one-pass-over-the-
    /// worlds-the-nature-class-world-rules-four-give-items-and-two-life-
    /// events-design.md §5.1).
    pub fn has_firearms(&self) -> bool {
        self.members().iter().all(|s| s.has_firearms())
    }

    /// Whether weapons exist ([`Setting::has_weapons`]; §5.1).
    pub fn has_weapons(&self) -> bool {
        self.members().iter().all(|s| s.has_weapons())
    }

    /// The lines her worlds give the wardrobe steward, in the card's order
    /// ([`Setting::clothing_line`]; §5.3); empty when none of them has one.
    /// The nature class's line is there once, however many of its places are
    /// among them (§4.3).
    pub fn clothing_lines(&self) -> Vec<&'static str> {
        let mut lines = Vec::new();
        for line in self.members().iter().filter_map(|s| s.clothing_line()) {
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        lines
    }

    /// Whether an `ask_wear` of `style` remains: `true` when every one of
    /// her worlds leaves it ([`Setting::wears`]; §5.3).
    pub fn wears(&self, style: WearStyle) -> bool {
        self.members().iter().all(|s| s.wears(style))
    }

    /// Whether a world of the nature class is among her worlds (§4.3): one
    /// is enough, in any order. The `nature` premise counts, over any place
    /// (spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §5.2).
    pub fn lives_off_the_land(&self) -> bool {
        self.members()
            .iter()
            .any(|s| s.class() == WorldClass::Nature)
    }

    /// `art_metadata.hygienic` as her worlds read it: what the card writes,
    /// else what any of them gives an absent key ([`Setting::hygienic`]).
    pub fn hygienic(&self, card: Option<bool>) -> Option<bool> {
        card.or_else(|| self.members().iter().find_map(|s| s.hygienic(None)))
    }

    /// `art_metadata.loves_money` as her worlds read it: `true` when any of
    /// them reads it so ([`Setting::loves_money`]).
    pub fn loves_money(&self, card: Option<bool>) -> bool {
        self.members().iter().any(|s| s.loves_money(card))
    }

    /// `art_metadata.risky` as her worlds read it: `love` for a neutral or
    /// absent key when any of them reads it so ([`Setting::risky`]).
    pub fn risky(&self, card: Taste) -> Taste {
        self.members()
            .iter()
            .map(|s| s.risky(card))
            .find(|t| *t != card)
            .unwrap_or(card)
    }

    /// `art_metadata.loves_stealing` as her worlds read it: `true` when any
    /// of them reads it so ([`Setting::loves_stealing`]).
    pub fn loves_stealing(&self, card: Option<bool>) -> bool {
        self.members().iter().any(|s| s.loves_stealing(card))
    }

    /// `art_metadata.loyal` as her worlds read it: `true` when any of them
    /// reads it so ([`Setting::loyal`]).
    pub fn loyal(&self, card: Option<bool>) -> bool {
        self.members().iter().any(|s| s.loyal(card))
    }

    /// `art_metadata.alcoholic` as her worlds read it: what the card writes,
    /// else what any of them gives an absent key ([`Setting::alcoholic`]).
    pub fn alcoholic(&self, card: Option<bool>) -> Option<bool> {
        card.or_else(|| self.members().iter().find_map(|s| s.alcoholic(None)))
    }

    /// `art_metadata.sex_addict` as her worlds read it: what the card
    /// writes, else what any of them gives an absent key
    /// ([`Setting::sex_addict`]).
    pub fn sex_addict(&self, card: Option<bool>) -> Option<bool> {
        card.or_else(|| self.members().iter().find_map(|s| s.sex_addict(None)))
    }

    /// Whether her worlds have a kind of [`WORLD_BOUND`] (§2.2): a single
    /// world by its own list; several when any place among them has it, a
    /// premise ([`Setting::is_premise`]) bringing no list. With no place
    /// among them the list is `ancient`'s, else `nature`'s, else `modern`'s;
    /// and `uncanny_powers`, `crime_city` or `jianghu` among them gives
    /// `fighting_together` whatever the places have (spec 2026-12-12-worlds-
    /// into-premises-eight-premises-card-v1-7-2-and-event-cue-absence-
    /// design.md §5.1, §5.3).
    fn has_bound(&self, kind: EventKind) -> bool {
        if let [alone] = self.members() {
            return alone.has_bound(kind);
        }
        let fights = kind == EventKind::FightingTogether
            && [Setting::UncannyPowers, Setting::CrimeCity, Setting::Jianghu]
                .into_iter()
                .any(|s| self.contains(s));
        let mut places = self.members().iter().filter(|s| !s.is_premise()).peekable();
        if places.peek().is_none() {
            let lister = [Setting::Ancient, Setting::Nature]
                .into_iter()
                .find(|s| self.contains(*s))
                .unwrap_or(Setting::Modern);
            return fights || lister.has_bound(kind);
        }
        fights || places.any(|s| s.has_bound(kind))
    }
}

/// How much of her day is work, `art_metadata.employed` (spec
/// 2026-11-11-eight-short-events-and-hygienic-design.md §4). Absent or
/// unknown reads as `PartTime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Employment {
    Free,
    #[default]
    PartTime,
    FullTime,
}

impl Employment {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "free" => Some(Employment::Free),
            "part_time" => Some(Employment::PartTime),
            "full_time" => Some(Employment::FullTime),
            _ => None,
        }
    }
}

/// Where a foreground kind happens (spec 2026-11-11-outdoorsy-missed-ride-
/// and-accept-ends-incident-design.md §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Outdoor,
    Neutral,
    Indoor,
}

/// How she takes something a card key names: `art_metadata.dance`,
/// `naturism` and `risky` (spec 2026-11-28-dance-styles-design.md §7).
/// Absent or unknown reads as `Neutral`. Read by the taste roll alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Taste {
    Love,
    #[default]
    Neutral,
    Dislike,
}

impl Taste {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "love" => Some(Taste::Love),
            "neutral" => Some(Taste::Neutral),
            "dislike" => Some(Taste::Dislike),
            _ => None,
        }
    }
}

/// `art_metadata.outdoorsy`: whether she leans outdoors or stays in (spec
/// 2026-11-11-outdoorsy-missed-ride-and-accept-ends-incident-design.md §5).
/// Absent or unknown reads as `Neutral`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Outdoorsy {
    Outdoor,
    #[default]
    Neutral,
    Indoor,
}

impl Outdoorsy {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "outdoor" => Some(Outdoorsy::Outdoor),
            "neutral" => Some(Outdoorsy::Neutral),
            "indoor" => Some(Outdoorsy::Indoor),
            _ => None,
        }
    }
}

/// The persona's settings the draw reads (§4). `Default` is a persona with
/// none of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PersonaTraits {
    /// `art_metadata.gender` is `"female"`: the gate on the shopping finds
    /// and `pregnancy_scare`, and what takes `out_shopping` offline.
    pub female: bool,
    pub health: Health,
    pub prefer_trip: bool,
    /// Weighs only `mid` kinds; any other kind listed has no effect.
    pub prefer_events: Vec<EventKind>,
    /// `art_metadata.is_virgin`. Her virginity as the draw sees it is this
    /// and no `having_sex` or `just_have_sex` row ever
    /// (`DrawInput::ever_had_sex`); the first such row ends it with no write.
    pub is_virgin: bool,
    /// `art_metadata.sentimental`: `true` weighs `pondering_life` three times
    /// (spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §3); the `emotional` tone reads it too ([`crate::tone::temperament`]).
    pub sentimental: bool,
    /// `art_metadata.avoidant` is `true`: she draws the two gatherings three
    /// times as often (spec 2027-01-02-middle-ground-events-and-four-draw-
    /// changes-design.md §6.1).
    pub avoidant: bool,
    /// `art_metadata.homesick`: `true`, her home is her base; `false`, she
    /// roams; `None`, no preference. Steers where a trip goes (§5).
    pub homesick: Option<bool>,
    /// `art_metadata.sex_addict` as her worlds read it
    /// ([`Worlds::sex_addict`]): `true` or `false` scales `sudden_desire`,
    /// `strip`, `streaking` and `just_have_sex`; `None` leaves them be. Only
    /// `true` draws `having_sex` and `masturbating`.
    pub sex_addict: Option<bool>,
    /// `art_metadata.setting`: the kinds that do not fit her worlds are
    /// never drawn.
    pub setting: Worlds,
    /// `art_metadata.hygienic` as her worlds read it ([`Worlds::hygienic`]):
    /// `true` or `false` scales the bathing kinds; `None` leaves them be.
    pub hygienic: Option<bool>,
    /// `art_metadata.employed`: scales the work kinds; `Free` never wants to
    /// quit a job.
    pub employed: Employment,
    /// `art_metadata.moody`: `true` or `false` scales the thirteen conflict
    /// kinds; `None` leaves them be.
    pub moody: Option<bool>,
    /// What she is hooked on (`smoking`, `alcoholic`, `drug`, …): the gates
    /// on `drinking`, `smoking` and `smoking_weed`. `alcoholic` is read as
    /// her worlds read it ([`Worlds::alcoholic`]).
    pub habits: Habits,
    /// `art_metadata.outdoorsy`: scales the outdoor and indoor kinds.
    pub outdoorsy: Outdoorsy,
    /// `art_metadata.dance`, `naturism`, `risky`: read by the taste roll,
    /// not by the draw.
    pub dance: Taste,
    pub naturism: Taste,
    /// `risky` as her worlds read it ([`Worlds::risky`]).
    pub risky: Taste,
    /// `art_metadata.reading`: a reply sentence, and what the draw reads on
    /// the `reading` life event: three times as likely for `love`, a third as
    /// likely for `dislike` (spec 2026-12-08-card-v1-5-persona-keys-weather-
    /// rides-and-coat-design.md §2).
    pub reading: Taste,
    /// `art_metadata.bet`: a reply sentence, and what the taste roll reads on
    /// a `bet` action when it is `love` or `dislike`, ahead of `risky` (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §2.2).
    pub bet: Taste,
    /// `art_metadata.loves_money` as her worlds read it
    /// ([`Worlds::loves_money`]): `true` only for a JSON `true`, or for an
    /// absent key in `boom_years`. A reply sentence, and the taste roll reads
    /// a `tip` and a `give` of a valuable as `love` (spec 2026-12-08-card-
    /// v1-5-persona-keys-weather-rides-and-coat-design.md §2.3).
    pub loves_money: bool,
    /// `art_metadata.fear_cold`: `true` only for a JSON `true`. A reply
    /// sentence, and the taste roll lowers what it reads on `ski_together`
    /// one step (spec 2026-12-08-card-v1-5-persona-
    /// keys-weather-rides-and-coat-design.md §2.4). It also keeps a coat on
    /// her over the engine's naked line on a dry naked event and in bed, read
    /// through the server's `WaterWear` (§8.2).
    pub fear_cold: bool,
    /// `art_metadata.fear_heat`: `true` only for a JSON `true`. A reply
    /// sentence, and the taste roll lowers what it reads on `sauna_together`,
    /// `hot_spring_together`, `hot_spring_naked_together` and
    /// `sunbathe_together` one step, as a `dislike` where it reads none; the
    /// habit roll takes it as a reason to refuse `hotpot_together`; the draw
    /// reads `want_hot_spring` and `want_sauna` a third as likely (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §2, §2.4).
    pub fear_heat: bool,
    /// `art_metadata.narcissistic`: `true` only for a JSON `true`. A reply
    /// sentence, and what the draw reads on the `taking_selfie` life event:
    /// three times as likely (spec 2026-12-08-card-v1-5-persona-keys-weather-
    /// rides-and-coat-design.md §2).
    pub narcissistic: bool,
    /// `art_metadata.carsick`: `true` only for a JSON `true`. A reply
    /// sentence, and one more sentence in the cue of `on_a_bus`, `on_a_taxi`
    /// and `on_a_carriage` (spec 2026-12-09-card-v1-6-1-design.md §5.1). The draw does
    /// not read it.
    pub carsick: bool,
    /// `art_metadata.gaming`: `Some(true)` for one of its five platforms,
    /// `Some(false)` for `none`, `None` when unset or any other word. A
    /// platform weighs the `gaming` life event three times; `none` never
    /// draws it (spec 2026-12-09-card-v1-6-1-design.md §5.3).
    pub gamer: Option<bool>,
    /// `art_metadata.love_animal` names an animal she loves (`dog`, `cat`,
    /// `cow`, `sheep`, `chicken`, `bird`, `penguin` or `monkey`): the
    /// `animal_encounter` life event weighs three times (spec
    /// 2026-12-09-card-v1-6-1-design.md §5.4).
    pub animal_lover: bool,
    /// `art_metadata.love_animal` is `bird`: the `bird_encounter` life event
    /// weighs three times too (§5.4).
    pub bird_lover: bool,
    /// `art_metadata.underwear`: a reply sentence, a line for the wardrobe
    /// steward, and what the taste roll reads on an `ask_wear` of `underwear`
    /// or `lingerie` when it is `love` or `dislike` (spec 2026-12-09-card-v1-6-1-design.md §5.5).
    pub underwear: Taste,
    /// `art_metadata.fighting` and `camping`: a reply sentence each, and what
    /// the taste roll reads on a `fight_together` or `spar_together` ahead of
    /// `risky` when it is `love` or `dislike`, and on a `camp_together`
    /// (spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §5).
    pub fighting: Taste,
    pub camping: Taste,
    /// `art_metadata.decorum`: a reply sentence, a line for the wardrobe
    /// steward, and, as `love`, what keeps her dressed while she does her
    /// makeup (spec 2026-12-09-world-classes-six-together-actions-leaf-
    /// makeup-thunder-design.md §6.2).
    pub decorum: Taste,
    /// `art_metadata.lucky`: a reply sentence, and `true` or `false` scales
    /// the three mishap kinds (`got_bumped`, `got_lost`, `missed_ride`);
    /// `None` leaves them be (spec 2026-12-10-card-v1-7-composite-worlds-
    /// world-system-follows-the-card-and-four-keys-design.md §4).
    pub lucky: Option<bool>,
    /// `art_metadata.loves_stealing` as her worlds read it
    /// ([`Worlds::loves_stealing`]): a JSON `true`, or absent in
    /// `crime_city`. A reply sentence, and the taste roll reads a
    /// `commit_crime_together` as `love`, in place of `risky` (§4).
    pub loves_stealing: bool,
    /// `art_metadata.loyal` as her worlds read it ([`Worlds::loyal`]): a JSON
    /// `true`, or absent in `jianghu`. A reply sentence, and the taste roll
    /// reads a `fight_together` as `love` in place of `risky` (spec
    /// 2026-12-31-jianghu-and-the-loyal-key-design.md §4).
    pub loyal: bool,
    /// `art_metadata.sea_activities`, `water`, `tv`, `radio` and `jewelry`
    /// (spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §6):
    /// a reply sentence each. The draw weighs `want_to_see_sea`, `on_a_boat`
    /// and `on_a_cruise` by `sea_activities`, `want_to_play_water` and
    /// `want_to_swim` by `water`, `watching_tv` by `tv` and
    /// `listening_to_radio` by `radio`: three times for `love`, a third for
    /// `dislike`. The taste roll reads `sea_activities` on a surf, a windsurf
    /// and a scuba dive ahead of `risky`, `water` on a swim, and `jewelry` on
    /// a give of jewellery and on a necklace or earrings she is asked to
    /// wear.
    pub sea_activities: Taste,
    pub water: Taste,
    pub tv: Taste,
    pub radio: Taste,
    pub jewelry: Taste,
    /// `art_metadata.species` is `robot` or `android`: never draws
    /// `pregnancy_scare` or `using_toilet`, and never has a period (spec
    /// 2026-11-19-vehicles-actions-species-design.md §5; spec 2026-11-20-
    /// together-actions-state-in-picture-and-genome-routes-design.md §4).
    pub machine: bool,
    /// She has a period (spec 2026-11-24-period-cycle-design.md §4): a female
    /// human unless the card says `period: false`, a female of another
    /// species that is no machine only when it says `period: true`. The gate
    /// on `period` and `period_scare`, and what gives her a cycle.
    pub period: bool,
}

impl PersonaTraits {
    /// `Some(health)` for a persona with a period: what the cycle reads to
    /// size it. `None` for one with no cycle.
    pub fn cycle_health(&self) -> Option<Health> {
        self.period.then_some(self.health)
    }
}

fn passes_gate(
    kind: EventKind,
    rung: u8,
    persona: &PersonaTraits,
    romance_compatible: bool,
) -> bool {
    match kind {
        EventKind::Strip | EventKind::Streaking => rung >= DESIRE_MIN_RUNG && romance_compatible,
        // A virgin has never been in a relationship, so she has no ex: the
        // card's key, which her first time does not lift (spec 2027-01-02-
        // middle-ground-events-and-four-draw-changes-design.md §6.2).
        EventKind::ExMessage | EventKind::Breakup | EventKind::ExWantsBack => {
            rung >= CONFIDE_MIN_RUNG && !persona.is_virgin
        }
        EventKind::SuddenDesire | EventKind::JustHaveSex => rung >= DESIRE_MIN_RUNG,
        EventKind::HavingSex => persona.sex_addict == Some(true),
        EventKind::Masturbating => persona.sex_addict == Some(true) && rung >= DESIRE_MIN_RUNG,
        EventKind::Drinking => persona.habits.alcoholic == Some(true),
        EventKind::Smoking => persona.habits.smoking == Some(true),
        EventKind::SmokingWeed => persona.habits.drug == Some(true),
        EventKind::WantToQuitJob => persona.employed != Employment::Free,
        EventKind::SawBag
        | EventKind::SawClothes
        | EventKind::DoingMakeup
        | EventKind::ChangingClothes => persona.female,
        EventKind::Period => persona.period,
        EventKind::PeriodScare => persona.period && rung >= CONFIDE_MIN_RUNG,
        EventKind::PregnancyScare => persona.female && !persona.machine && rung >= DESIRE_MIN_RUNG,
        EventKind::UsingToilet => !persona.machine && persona.setting.has_toilets(),
        // Under the sea there is no weather, and no sea to go and see (spec
        // 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-
        // five-life-events-served-model-and-card-v1-7-3-design.md §7).
        EventKind::Raining
        | EventKind::Snowing
        | EventKind::Thundering
        | EventKind::WantToSeeSea => !persona.setting.contains(Setting::Undersea),
        EventKind::Gaming => persona.gamer != Some(false),
        _ => true,
    }
}

/// How the persona's needs scale a kind within its category; 1 without a
/// rating.
fn needs_factor(kind: EventKind, needs: Option<&Needs>) -> f64 {
    use EventKind::*;
    let Some(n) = needs else {
        return 1.0;
    };
    match kind {
        ExMessage if n.emotional == NeedLevel::High => 3.0,
        AnimalEncounter | Irritable | WantQuarrel | WantQuarrelStranger | WantQuarrelSuperior
        | WantQuarrelClient
            if n.emotional == NeedLevel::High =>
        {
            2.0
        }
        WantToGoOut if n.outing == NeedLevel::High => 3.0,
        WantToSeeSea if n.outing == NeedLevel::High => 2.0,
        WantToGoHome if n.outing == NeedLevel::Low => 3.0,
        _ => 1.0,
    }
}

/// How the craving for what she's hooked on scales a kind within its
/// category (spec 2026-10-28-outing-indulgence-needs-and-habits-design.md
/// §5.2): it sends her out and frays her temper. Its own factor, so it
/// multiplies with `needs_factor`. 1 without a rating.
fn indulgence_factor(kind: EventKind, needs: Option<&Needs>) -> f64 {
    match (kind, needs) {
        (EventKind::WantToGoOut | EventKind::Irritable, Some(n))
            if n.indulgence == NeedLevel::High =>
        {
            2.0
        }
        (EventKind::Drinking | EventKind::Smoking | EventKind::SmokingWeed, Some(n))
            if n.indulgence == NeedLevel::High =>
        {
            3.0
        }
        _ => 1.0,
    }
}

/// How the persona's settings scale a category in the first stage.
fn category_factor(category: EventCategory, persona: &PersonaTraits) -> f64 {
    match category {
        EventCategory::Body => match persona.health {
            Health::Weak => 2.0,
            Health::Normal => 1.0,
            Health::Strong => 0.5,
        },
        EventCategory::Trip if persona.prefer_trip => PREFERENCE_FACTOR,
        _ => 1.0,
    }
}

/// How `prefer_events` scales a kind in the second stage: `mid` kinds only.
fn preference_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    if kind.category() == EventCategory::Mid && persona.prefer_events.contains(&kind) {
        PREFERENCE_FACTOR
    } else {
        1.0
    }
}

/// Whether `prior` makes `kind` likelier while it is live (spec §2.2).
fn follows(prior: EventKind, kind: EventKind) -> bool {
    use EventKind::*;
    matches!(
        (prior, kind),
        (ExMessage | SuddenDesire | Strip, HavingSex | JustHaveSex)
            | (SuddenDesire, Strip | Masturbating)
            | (Sick, PeriodScare)
            | (HavingSex | JustHaveSex | HavingSexTogether, PregnancyScare)
            | (BusinessTrip, OnTheWay | Busy | TempWork)
            | (
                ShortTrip | LongTrip | HometownVisit | TravelingTogether,
                OnTheRoad | AdmiringScenery | TakingSelfie
            )
            | (HometownVisit, BrosGathering | SisGathering)
            | (
                Hospitalized | PostSurgery,
                Reading | Gaming | WatchingTv | ListeningToRadio | ReadingNewspaper
            )
            | (Period, Irritable | Unwell)
            | (
                Breakup
                    | WantQuarrel
                    | WantQuarrelStranger
                    | WantQuarrelSuperior
                    | WantQuarrelClient
                    | ScoldedByStranger
                    | ScoldedBySuperior
                    | ScoldedByClient
                    | InBattle,
                Irritable
            )
            | (
                GotHitByStranger | GotHitBySuperior | GotHitByClient | GotBumped,
                Unwell
            )
            | (WorkingOut, Showering | Bathing)
            | (ExMessage | Breakup, ExWantsBack)
            | (
                ScoldedBySuperior | ScoldedByClient | TempWork,
                WantToQuitJob
            )
            | (
                Breakup
                    | WantQuarrel
                    | WantQuarrelStranger
                    | WantQuarrelSuperior
                    | WantQuarrelClient
                    | WantToQuitJob,
                PonderingLife
            )
            | (PonderingLife, WantToSeeSea)
            | (Raining, Thundering)
            | (FlashOfInspiration, Creating)
    )
}

/// How long after rain ends thunder can still be drawn (spec 2026-12-09-
/// world-classes-six-together-actions-leaf-makeup-thunder-design.md §7).
const THUNDER_WINDOW_MINUTES: i64 = 60;

/// Whether rain has just ended: her newest event, of any kind, is `raining`,
/// and it ended no more than [`THUNDER_WINDOW_MINUTES`] before `now` (§7).
fn just_rained(history: &[PastEvent], now: DateTime<Utc>) -> bool {
    history
        .iter()
        .max_by_key(|e| e.started_at)
        .is_some_and(|e| {
            e.kind == EventKind::Raining
                && e.ends_at <= now
                && now - e.ends_at <= Duration::minutes(THUNDER_WINDOW_MINUTES)
        })
}

/// `FOLLOW_FACTOR` once for every distinct live prior of `kind`: under way
/// at `now`, or ended within `FOLLOW_WINDOW_HOURS` before it. `latest_period`
/// is the period the cycle derives, which has no row in `history` (spec
/// 2026-11-24-period-cycle-design.md §7): one more prior, and the same one as
/// a `period` row of `history` when both are there.
fn follow_factor(
    kind: EventKind,
    history: &[PastEvent],
    latest_period: Option<&PastEvent>,
    now: DateTime<Utc>,
) -> f64 {
    let since = follows_since(now);
    let mut live: Vec<EventKind> = history
        .iter()
        .chain(latest_period)
        .filter(|e| e.ends_at > since && follows(e.kind, kind))
        .map(|e| e.kind)
        .collect();
    live.sort_by_key(|k| k.as_str());
    live.dedup();
    FOLLOW_FACTOR.powi(live.len() as i32)
}

/// `FOLLOW_FACTOR`, once, for `unwell` in a persona of weak health who has
/// smoked, drunk or used weed, alone or with the user, or done something
/// undressed with the user (`fkk_lately`), under way at `now` or ended within
/// `FOLLOW_WINDOW_HOURS` before it (spec 2026-12-27-internet-cafe-weak-health-
/// two-keys-avoidant-focus-design.md §2).
fn frail_factor(
    kind: EventKind,
    persona: &PersonaTraits,
    history: &[PastEvent],
    fkk_lately: bool,
    now: DateTime<Utc>,
) -> f64 {
    use EventKind::*;
    if kind != Unwell || persona.health != Health::Weak {
        return 1.0;
    }
    let since = follows_since(now);
    let indulged = history.iter().any(|e| {
        e.ends_at > since
            && matches!(
                e.kind,
                Smoking
                    | Drinking
                    | SmokingWeed
                    | SmokingTogether
                    | DrinkingTogether
                    | SmokingWeedTogether
            )
    });
    if indulged || fkk_lately {
        FOLLOW_FACTOR
    } else {
        1.0
    }
}

/// The moment an event must have ended after to bear on a draw at `now`.
pub fn follows_since(now: DateTime<Utc>) -> DateTime<Utc> {
    now - Duration::hours(FOLLOW_WINDOW_HOURS)
}

/// `UNLIKELY_FACTOR` for `having_sex` and `just_have_sex` while she is a virgin, and for
/// `pregnancy_scare` while she has never had sex (spec §3, §4).
fn prior_factor(kind: EventKind, persona: &PersonaTraits, ever_had_sex: bool) -> f64 {
    match kind {
        EventKind::HavingSex | EventKind::JustHaveSex if persona.is_virgin && !ever_had_sex => {
            UNLIKELY_FACTOR
        }
        EventKind::PregnancyScare if !ever_had_sex => UNLIKELY_FACTOR,
        _ => 1.0,
    }
}

/// `FOLLOW_FACTOR`, once, for `period_scare` when any kind of sex started
/// since `window` opened, the three days before her next period is due (spec
/// 2026-11-24-period-cycle-design.md §6); 1 for every other kind, and without
/// a window.
fn sex_before_period_factor(
    kind: EventKind,
    history: &[PastEvent],
    window: Option<DateTime<Utc>>,
) -> f64 {
    match window {
        Some(since) if kind == EventKind::PeriodScare && had_sex_since(history, since) => {
            FOLLOW_FACTOR
        }
        _ => 1.0,
    }
}

/// What her ovulation day does (spec 2027-01-01-her-cycle-period-asks-and-
/// ovulation-day-design.md Part C): on it `sudden_desire` is three times as
/// likely, and after sex on it both scares are, until that cycle ends.
fn ovulation_factor(kind: EventKind, ovulating: bool, sex_on_ovulation_day: bool) -> f64 {
    match kind {
        EventKind::SuddenDesire if ovulating => PREFERENCE_FACTOR,
        EventKind::PeriodScare | EventKind::PregnancyScare if sex_on_ovulation_day => {
            PREFERENCE_FACTOR
        }
        _ => 1.0,
    }
}

/// How `homesick` steers a trip within its category (spec §5): home three
/// times or a third as likely, and leisure trips a third as likely for a
/// persona whose home is her base. `business_trip` is work and untouched.
fn homesick_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    use EventKind::*;
    match (kind, persona.homesick) {
        (HometownVisit, Some(true)) => PREFERENCE_FACTOR,
        (HometownVisit, Some(false)) | (ShortTrip | LongTrip, Some(true)) => {
            1.0 / PREFERENCE_FACTOR
        }
        _ => 1.0,
    }
}

/// How `sex_addict` scales `sudden_desire`, `strip`, `streaking` and
/// `just_have_sex` within their category:
/// three times or a third as likely. Their gates hold either way.
fn sex_addict_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    match (kind, persona.sex_addict) {
        (
            EventKind::SuddenDesire
            | EventKind::Strip
            | EventKind::Streaking
            | EventKind::JustHaveSex,
            Some(true),
        ) => PREFERENCE_FACTOR,
        (
            EventKind::SuddenDesire
            | EventKind::Strip
            | EventKind::Streaking
            | EventKind::JustHaveSex,
            Some(false),
        ) => 1.0 / PREFERENCE_FACTOR,
        _ => 1.0,
    }
}

/// How `hygienic` scales the bathing kinds within their category: three
/// times or a third as likely.
fn hygienic_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    use EventKind::*;
    match (kind, persona.hygienic) {
        (Showering | Bathing | WantHotSpring | WantSauna, Some(true)) => PREFERENCE_FACTOR,
        (Showering | Bathing | WantHotSpring | WantSauna, Some(false)) => 1.0 / PREFERENCE_FACTOR,
        _ => 1.0,
    }
}

/// How `lucky` scales the three mishap kinds within their category (spec
/// 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-
/// four-keys-design.md §4): a third as likely for a lucky persona, three
/// times for an unlucky one.
fn lucky_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    use EventKind::*;
    match (kind, persona.lucky) {
        (GotBumped | GotLost | MissedRide, Some(true)) => 1.0 / PREFERENCE_FACTOR,
        (GotBumped | GotLost | MissedRide, Some(false)) => PREFERENCE_FACTOR,
        _ => 1.0,
    }
}

/// How her worlds scale a kind within its category (spec 2026-12-10-one-pass-
/// over-the-worlds-the-nature-class-world-rules-four-give-items-and-two-life-
/// events-design.md §5.4): `raining` three times with `always_raining` among
/// them, `flash_of_inspiration` and `creating` three times each with
/// `artists` among them, and `pregnancy_scare` three times with
/// `no_contraception` among them (spec 2026-12-26-v3-3-2-recall-domains-view-
/// rotation-scan-basis-and-no-contraception-design.md §5.6).
fn world_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    use EventKind::*;
    let worlds = persona.setting;
    let weighs = match kind {
        Raining => worlds.contains(Setting::AlwaysRaining),
        FlashOfInspiration | Creating => worlds.contains(Setting::Artists),
        PregnancyScare => worlds.contains(Setting::NoContraception),
        _ => false,
    };
    if weighs {
        PREFERENCE_FACTOR
    } else {
        1.0
    }
}

/// How `employed` scales the work kinds within their category: a third as
/// likely for a persona with no job, three times for a full-time one.
fn employed_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    use EventKind::*;
    let work = matches!(
        kind,
        TempWork
            | BusinessTrip
            | WantQuarrelSuperior
            | WantQuarrelClient
            | ScoldedBySuperior
            | ScoldedByClient
            | HitSuperior
            | HitClient
            | GotHitBySuperior
            | GotHitByClient
    );
    match persona.employed {
        Employment::Free if work => 1.0 / PREFERENCE_FACTOR,
        Employment::FullTime if work => PREFERENCE_FACTOR,
        _ => 1.0,
    }
}

/// How `avoidant` scales the two gatherings within their category: three
/// times as likely for an avoidant persona, and untouched for any other.
fn avoidant_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    match kind {
        EventKind::BrosGathering | EventKind::SisGathering if persona.avoidant => {
            PREFERENCE_FACTOR
        }
        _ => 1.0,
    }
}

/// How `moody` scales the thirteen conflict kinds within their category:
/// three times or a third as likely.
fn moody_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    use EventKind::*;
    let conflict = matches!(
        kind,
        WantQuarrel
            | WantQuarrelStranger
            | WantQuarrelSuperior
            | WantQuarrelClient
            | ScoldedByStranger
            | ScoldedBySuperior
            | ScoldedByClient
            | HitStranger
            | HitSuperior
            | HitClient
            | GotHitByStranger
            | GotHitBySuperior
            | GotHitByClient
    );
    match (conflict, persona.moody) {
        (true, Some(true)) => PREFERENCE_FACTOR,
        (true, Some(false)) => 1.0 / PREFERENCE_FACTOR,
        _ => 1.0,
    }
}

/// How `outdoorsy` scales a kind within its category by its place: three
/// times her side's kinds, a third the other side's; neutral kinds and a
/// neutral persona are left be.
fn outdoorsy_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    match (persona.outdoorsy, kind.place()) {
        (Outdoorsy::Outdoor, Place::Outdoor) | (Outdoorsy::Indoor, Place::Indoor) => {
            PREFERENCE_FACTOR
        }
        (Outdoorsy::Outdoor, Place::Indoor) | (Outdoorsy::Indoor, Place::Outdoor) => {
            1.0 / PREFERENCE_FACTOR
        }
        _ => 1.0,
    }
}

/// How the card's trait keys scale a kind within its category (spec
/// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md §2):
/// `reading` weighs the `reading` event three times for `love` and a third
/// for `dislike`, `narcissistic` weighs `taking_selfie` three times, and
/// `fear_heat` weighs the two kinds that go into the heat (`want_hot_spring`,
/// `want_sauna`) a third. A `gaming` platform weighs the `gaming` event
/// three times (spec 2026-12-09-card-v1-6-1-design.md §5.3), and an animal she loves
/// weighs `animal_encounter` three times, `bird` the `bird_encounter` too
/// (§5.4). `sea_activities`, `water`, `tv` and `radio` weigh their kinds as
/// `reading` weighs its own, and a persona who `loves_stealing` meets the
/// police three times as often (spec 2026-12-13-five-accessories-shoes-six-
/// card-keys-two-worlds-windsurf-five-life-events-served-model-and-card-
/// v1-7-3-design.md §6, §10.1).
fn trait_factor(kind: EventKind, persona: &PersonaTraits) -> f64 {
    use EventKind::*;
    let taste = |t: Taste| match t {
        Taste::Love => PREFERENCE_FACTOR,
        Taste::Dislike => 1.0 / PREFERENCE_FACTOR,
        Taste::Neutral => 1.0,
    };
    match kind {
        Reading => taste(persona.reading),
        TakingSelfie if persona.narcissistic => PREFERENCE_FACTOR,
        Gaming if persona.gamer == Some(true) => PREFERENCE_FACTOR,
        AnimalEncounter if persona.animal_lover => PREFERENCE_FACTOR,
        BirdEncounter if persona.bird_lover => PREFERENCE_FACTOR,
        WantHotSpring | WantSauna if persona.fear_heat => 1.0 / PREFERENCE_FACTOR,
        WantToSeeSea | OnABoat | OnACruise => taste(persona.sea_activities),
        WantToPlayWater | WantToSwim => taste(persona.water),
        WatchingTv => taste(persona.tv),
        ListeningToRadio => taste(persona.radio),
        PoliceEncounter if persona.loves_stealing => PREFERENCE_FACTOR,
        PonderingLife if persona.sentimental => PREFERENCE_FACTOR,
        _ => 1.0,
    }
}

/// The backgrounds a kind can happen only during, or `None` for a kind
/// that needs none (spec 2026-11-11-stocks-lost-habit-events-and-just-have-
/// sex-design.md §2.1): she gets lost only on a trip; she misses a ride on
/// any trip, a business trip included (spec 2026-11-11-outdoorsy-missed-
/// ride-and-accept-ends-incident-design.md §3), and is on her way or on the
/// road only then (spec 2026-11-16-prune-life-events-design.md §4.2). The
/// vehicles ride on any trip, except a cruise, which is never business (spec
/// 2026-11-19-vehicles-actions-species-design.md §2); so do a taxi and a
/// carriage (spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-
/// design.md §5).
fn needs_background(kind: EventKind) -> Option<&'static [EventKind]> {
    use EventKind::*;
    match kind {
        GotLost | OnACruise => Some(&[ShortTrip, LongTrip, HometownVisit, TravelingTogether]),
        MissedRide | OnTheWay | OnTheRoad | OnABoat | OnABus | OnATrain | OnAPlane | Driving
        | OnATaxi | OnACarriage => Some(&[
            BusinessTrip,
            ShortTrip,
            LongTrip,
            HometownVisit,
            TravelingTogether,
        ]),
        _ => None,
    }
}

/// Whether a background rules a foreground kind out (spec
/// 2026-10-15-life-events-v2-design.md §3.3; spec 2026-10-16-life-events-
/// offline-and-scares-design.md §3.2; spec 2026-10-17-life-events-run-ins-and-
/// kind-filters-design.md §2.2): in hospital or recovering from surgery,
/// she is not out and about; during her period, a late-period or pregnancy
/// scare cannot happen.
fn rules_out(background: EventKind, kind: EventKind) -> bool {
    use EventKind::*;
    match background {
        Hospitalized | PostSurgery => matches!(
            kind,
            TempWork
                | PoliceEncounter
                | AnimalEncounter
                | WantQuarrelStranger
                | ScoldedByStranger
                | HitStranger
                | HitSuperior
                | HitClient
                | GotHitByStranger
                | GotHitBySuperior
                | GotHitByClient
                | WorkingOut
                | OnTheWay
                | InBattle
                | GotBumped
                | SawBag
                | SawClothes
                | OutShopping
                | BrosGathering
                | SisGathering
                | AdmiringScenery
                | AdmiringArt
                | WatchingShow
                | OnTheRoad
                | HavingSex
                | BirdEncounter
                | Streaking
                | GotLost
                | Drinking
                | Smoking
                | SmokingWeed
                | JustHaveSex
        ),
        Period => kind.is_false_alarm(),
        // She is with the user: nothing takes her out of reach.
        TravelingTogether => kind.may_be_offline() || kind == JustHaveSex,
        _ => false,
    }
}

/// An event that already happened (or is under way).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PastEvent {
    pub kind: EventKind,
    pub started_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
}

/// What a draw reads.
pub struct DrawInput<'a> {
    pub now: DateTime<Utc>,
    /// The month (1–12) of `now` on her clock: `snowing` is drawn only in
    /// December, January and February (spec 2026-12-08-card-v1-5-persona-keys-
    /// weather-rides-and-coat-design.md §4), and never with `always_raining`
    /// among her worlds (spec 2026-12-10-one-pass-over-the-worlds-the-nature-
    /// class-world-rules-four-give-items-and-two-life-events-design.md §5.4).
    pub month: u32,
    /// The persona's needs carried to now; `None` without a rating.
    pub needs: Option<Needs>,
    pub intimacy_rung: u8,
    pub persona: &'a PersonaTraits,
    /// The instance's events, at least `lookback()` back.
    pub history: &'a [PastEvent],
    /// Whether something she did with the user undressed (`fkk`) is under way
    /// or ended after [`follows_since`]; read for a persona of weak health
    /// only, `false` for any other.
    pub fkk_lately: bool,
    /// The kinds the caller allows.
    pub allowed: &'a [EventKind],
    /// Whether the instance has a row of any kind in [`EventKind::SEX`], ever
    /// (not bounded by `lookback()`).
    pub ever_had_sex: bool,
    /// Whether the session's scopes are romance-compatible
    /// (`scope::romance_compatible`): the gate on `strip`.
    pub romance_compatible: bool,
    /// The newest `period` and `period_scare` rows started at or before
    /// `now`, however old (spec 2026-11-24-period-cycle-design.md §5);
    /// `CycleRows::default()` for a persona with no period.
    pub cycle: CycleRows,
    /// Whether sex (any of [`EventKind::SEX`]) started inside the ovulation
    /// day of the cycle `now` is in (spec 2027-01-01-her-cycle-period-asks-
    /// and-ovulation-day-design.md Part C).
    pub sex_on_ovulation_day: bool,
}

/// Three uniform draws in [0, 1): one per stage, one for the length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rolls {
    pub category: f64,
    pub kind: f64,
    pub duration: f64,
}

/// The kind drawn and how long it lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drawn {
    pub kind: EventKind,
    pub lasts: Duration,
}

/// Whether `history` holds a kind of [`EventKind::SEX`] that started at or
/// after `since`.
fn had_sex_since(history: &[PastEvent], since: DateTime<Utc>) -> bool {
    history
        .iter()
        .any(|e| EventKind::SEX.contains(&e.kind) && e.started_at >= since)
}

/// The kind drawn, or `None` (§5). Her cycle (spec
/// 2026-11-24-period-cycle-design.md §5–§7) enters as `input.cycle`: a
/// period under way keeps backgrounds out and the false alarms ruled out as
/// a `period` background does, `period` is drawn only without an anchor and
/// `period_scare` only in the days before her next period is due.
pub fn draw(input: &DrawInput, rolls: Rolls) -> Option<Drawn> {
    let under_way = |e: &&PastEvent| e.ends_at > input.now;
    let behind = input
        .history
        .iter()
        .filter(under_way)
        .any(|e| e.kind.slot() == Slot::Background);
    // A middle-ground event with room behind it does not stop the draw: what
    // is drawn takes the front (spec 2027-01-02-middle-ground-events-and-
    // four-draw-changes-design.md §5.3).
    let mut over = None;
    for e in input.history.iter().filter(under_way) {
        if !e.kind.slot().is_incident() {
            continue;
        }
        if !e.kind.has_room_behind(behind) || over.is_some() {
            return None;
        }
        over = Some(e.kind);
    }
    // A persona with no period has no cycle, whatever rows her instance holds.
    let cycle = if input.persona.period {
        input.cycle
    } else {
        CycleRows::default()
    };
    let health = input.persona.health;
    let cycle_state = cycle::state(&cycle, health, input.now);
    let on_period = cycle_state.is_some_and(|s| s.kind == EventKind::Period);
    let latest_period = cycle::latest_period(&cycle, health, input.now);
    let ovulating = cycle::ovulating(&cycle, input.now);
    // Her next due moment, and the window before it that a scare can start in.
    let due = cycle
        .period
        .map(|anchor| cycle::next_due(anchor.started_at, input.now));
    let window = due.map(|due| due - Duration::days(cycle::SCARE_WINDOW_DAYS));
    let scare_allowed = cycle_state.is_none() && window.is_some_and(|w| input.now >= w);
    let background = input
        .history
        .iter()
        .filter(under_way)
        .find(|e| e.kind.slot() == Slot::Background)
        .map(|e| e.kind);
    let cooling =
        |started_at: DateTime<Utc>, hours: i64| started_at + Duration::hours(hours) > input.now;
    let eligible: Vec<EventKind> = EventKind::ALL
        .into_iter()
        .filter(|k| input.allowed.contains(k))
        .filter(|k| {
            passes_gate(
                *k,
                input.intimacy_rung,
                input.persona,
                input.romance_compatible,
            )
        })
        .filter(|k| k.fits(input.persona.setting))
        .filter(|k| match k {
            EventKind::Period => cycle.period.is_none(),
            EventKind::PeriodScare => scare_allowed,
            EventKind::Snowing => {
                matches!(input.month, 12 | 1 | 2)
                    && !input.persona.setting.contains(Setting::AlwaysRaining)
            }
            EventKind::Thundering => just_rained(input.history, input.now),
            _ => true,
        })
        .filter(|k| {
            !input
                .history
                .iter()
                .any(|e| e.kind == *k && cooling(e.started_at, rule(*k).cooldown_hours))
        })
        .filter(|k| {
            let c = k.category();
            !input.history.iter().any(|e| {
                e.kind.category() == c && cooling(e.started_at, category_rule(c).cooldown_hours)
            })
        })
        .filter(|k| {
            !k.is_offline(input.persona)
                || !input.history.iter().any(|e| {
                    e.kind.is_offline(input.persona)
                        && cooling(e.started_at, OFFLINE_COOLDOWN_HOURS)
                })
        })
        .filter(|k| {
            let kept_out = (background.is_some() || on_period) && k.is_background();
            let ruled_out = background.is_some_and(|b| rules_out(b, *k))
                || (on_period && rules_out(EventKind::Period, *k));
            !kept_out && !ruled_out
        })
        .filter(|k| match needs_background(*k) {
            Some(during) => input
                .history
                .iter()
                .filter(under_way)
                .any(|e| during.contains(&e.kind)),
            None => true,
        })
        // `unwell` follows her health (spec 2027-01-02-middle-ground-events-
        // and-four-draw-changes-design.md §6.4): day to day for a weak
        // persona, only while something that leads to it is live for a
        // normal one, never for a strong one.
        .filter(|k| {
            *k != EventKind::Unwell
                || match health {
                    Health::Weak => true,
                    Health::Normal => {
                        follow_factor(*k, input.history, latest_period.as_ref(), input.now) > 1.0
                    }
                    Health::Strong => false,
                }
        })
        // Over a middle-ground event: no second one, and no background that
        // would have ruled it out.
        .filter(|k| {
            over.is_none_or(|m| !k.is_middle() && !(k.is_background() && rules_out(*k, m)))
        })
        .collect();
    let categories: Vec<(EventCategory, f64)> = EventCategory::ALL
        .into_iter()
        .filter(|c| eligible.iter().any(|k| k.category() == *c))
        .map(|c| {
            (
                c,
                category_rule(c).weight * category_factor(c, input.persona),
            )
        })
        .collect();
    let category = pick(&categories, rolls.category)?;
    let kinds: Vec<(EventKind, f64)> = eligible
        .into_iter()
        .filter(|k| k.category() == category)
        .map(|k| {
            let weight = rule(k).weight
                * needs_factor(k, input.needs.as_ref())
                * indulgence_factor(k, input.needs.as_ref())
                * preference_factor(k, input.persona)
                * follow_factor(k, input.history, latest_period.as_ref(), input.now)
                * frail_factor(k, input.persona, input.history, input.fkk_lately, input.now)
                * prior_factor(k, input.persona, input.ever_had_sex)
                * homesick_factor(k, input.persona)
                * sex_addict_factor(k, input.persona)
                * hygienic_factor(k, input.persona)
                * lucky_factor(k, input.persona)
                * world_factor(k, input.persona)
                * employed_factor(k, input.persona)
                * moody_factor(k, input.persona)
                * avoidant_factor(k, input.persona)
                * outdoorsy_factor(k, input.persona)
                * trait_factor(k, input.persona)
                * sex_before_period_factor(k, input.history, window)
                * ovulation_factor(k, ovulating, input.sex_on_ovulation_day);
            (k, weight)
        })
        .collect();
    let kind = pick(&kinds, rolls.kind)?;
    let lasts = match (kind, due) {
        (EventKind::Period, _) => Duration::days(cycle::period_days(health)),
        (EventKind::PeriodScare, Some(due)) => cycle::scare_ends(due, rolls.duration) - input.now,
        _ => lasts(kind, rolls.duration),
    };
    Some(Drawn { kind, lasts })
}

/// One entry by cumulative weight; a roll of exactly 1.0 (or float residue)
/// lands on the last entry.
fn pick<T: Copy>(weighted: &[(T, f64)], roll: f64) -> Option<T> {
    let total: f64 = weighted.iter().map(|(_, w)| w).sum();
    if total <= 0.0 {
        return None;
    }
    let mut target = roll.clamp(0.0, 1.0) * total;
    for (item, weight) in weighted {
        if target < *weight {
            return Some(*item);
        }
        target -= weight;
    }
    weighted.last().map(|(item, _)| *item)
}

/// How long `kind` lasts for a uniform `roll` in [0, 1). The table only
/// bounds `period` and `period_scare` (for `lookback()`); `draw` sets their
/// length from the cycle.
pub fn lasts(kind: EventKind, roll: f64) -> Duration {
    match rule(kind).lasts {
        Lasts::Minutes(m) => Duration::minutes(m),
        Lasts::Hours(lo, hi) => {
            let span = (hi - lo + 1) as f64;
            let step = ((roll.clamp(0.0, 1.0) * span).floor() as i64).min(hi - lo);
            Duration::hours(lo + step)
        }
    }
}

fn max_hours(lasts: Lasts) -> i64 {
    match lasts {
        Lasts::Minutes(m) => (m + 59) / 60,
        Lasts::Hours(_, hi) => hi,
    }
}

/// How far back a draw, and every under-way read, looks: the longest of all
/// cooldowns and all maximum durations.
pub fn lookback() -> Duration {
    let kinds = EventKind::ALL.into_iter().map(|k| {
        let r = rule(k);
        r.cooldown_hours.max(max_hours(r.lasts))
    });
    let categories = EventCategory::ALL
        .into_iter()
        .map(|c| category_rule(c).cooldown_hours);
    Duration::hours(kinds.chain(categories).max().unwrap_or(0))
}

/// The kinds whose category is a background, in draw order.
pub fn background_kinds() -> Vec<EventKind> {
    EventKind::ALL
        .into_iter()
        .chain(EventKind::SPECIAL)
        .filter(|k| k.is_background())
        .collect()
}

/// The kinds that take this persona offline: the drawn ones that
/// `is_offline`, and `taking_space`, which is written directly and never
/// drawn. What a query over stored events asks for.
pub fn offline_kinds(persona: &PersonaTraits) -> Vec<EventKind> {
    EventKind::ALL
        .into_iter()
        .chain(EventKind::SPECIAL)
        .filter(|k| k.is_offline(persona))
        .collect()
}

/// Whether a drawn kind is told in a message when it starts (spec
/// 2026-10-16-life-events-offline-and-scares-design.md §3.5): every kind that
/// is not offline; `busy` and `in_battle` from rung 2, so she says she will be
/// away only to someone she is close to, and so does a female persona's
/// `out_shopping` (spec 2026-10-19-life-events-shopping-gatherings-and-ask-for-
/// space-design.md §2.1); never `napping`, `away_from_phone`, a gathering, or
/// the placed kinds (`EventKind::SPECIAL`).
pub fn is_told(kind: EventKind, rung: u8, persona: &PersonaTraits) -> bool {
    match kind {
        k if EventKind::SPECIAL.contains(&k) => false,
        EventKind::Busy | EventKind::InBattle => rung >= CONFIDE_MIN_RUNG,
        EventKind::OutShopping if persona.female => rung >= CONFIDE_MIN_RUNG,
        k => !k.is_offline(persona),
    }
}

#[cfg(test)]
mod tests {
    use super::EventKind::*;
    use super::*;
    use chrono::{Datelike, TimeZone};

    const E: f64 = 1e-9;

    /// The conflict kinds by family (spec
    /// 2026-12-04-conflict-events-by-target-design.md §4.1).
    const WANT_QUARREL: [EventKind; 4] = [
        WantQuarrel,
        WantQuarrelStranger,
        WantQuarrelSuperior,
        WantQuarrelClient,
    ];
    const SCOLDED_BY: [EventKind; 3] = [ScoldedByStranger, ScoldedBySuperior, ScoldedByClient];
    const HIT: [EventKind; 3] = [HitStranger, HitSuperior, HitClient];
    const GOT_HIT_BY: [EventKind; 3] = [GotHitByStranger, GotHitBySuperior, GotHitByClient];

    /// All thirteen conflict kinds.
    fn conflict() -> impl Iterator<Item = EventKind> {
        WANT_QUARREL
            .into_iter()
            .chain(SCOLDED_BY)
            .chain(HIT)
            .chain(GOT_HIT_BY)
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 15, 12, 0, 0).unwrap()
    }

    fn past(kind: EventKind, started_hours_ago: i64, lasts_hours: i64) -> PastEvent {
        let started_at = now() - Duration::hours(started_hours_ago);
        PastEvent {
            kind,
            started_at,
            ends_at: started_at + Duration::hours(lasts_hours),
        }
    }

    fn rolls(category: f64, kind: f64) -> Rolls {
        Rolls {
            category,
            kind,
            duration: 0.0,
        }
    }

    fn female() -> PersonaTraits {
        PersonaTraits {
            female: true,
            period: true,
            ..Default::default()
        }
    }

    fn needs(emotional: NeedLevel) -> Option<Needs> {
        Some(Needs {
            social: NeedLevel::Mid,
            emotional,
            outing: NeedLevel::Mid,
            indulgence: NeedLevel::Mid,
        })
    }

    fn pick_with(
        persona: &PersonaTraits,
        needs: Option<Needs>,
        rung: u8,
        history: &[PastEvent],
        allowed: &[EventKind],
        r: Rolls,
    ) -> Option<EventKind> {
        draw(
            &DrawInput {
                fkk_lately: false,
                sex_on_ovulation_day: false,
                now: now(),
                month: now().month(),
                needs,
                intimacy_rung: rung,
                persona,
                history,
                allowed,
                ever_had_sex: false,
                romance_compatible: false,
                cycle: CycleRows::default(),
            },
            r,
        )
        .map(|d| d.kind)
    }

    /// `pick_with` for a female persona whose pair is romance-compatible.
    fn pick_romantic(rung: u8, allowed: &[EventKind], r: Rolls) -> Option<EventKind> {
        draw(
            &DrawInput {
                fkk_lately: false,
                sex_on_ovulation_day: false,
                now: now(),
                month: now().month(),
                needs: None,
                intimacy_rung: rung,
                persona: &female(),
                history: &[],
                allowed,
                ever_had_sex: false,
                romance_compatible: true,
                cycle: CycleRows::default(),
            },
            r,
        )
        .map(|d| d.kind)
    }

    /// A female persona at rung 3 without needs: every gate open.
    fn pick(history: &[PastEvent], allowed: &[EventKind], r: Rolls) -> Option<EventKind> {
        pick_with(&female(), None, 3, history, allowed, r)
    }

    /// A draw for `persona` with no needs, handed the cycle rows.
    fn draw_cycle(
        persona: &PersonaTraits,
        cycle: CycleRows,
        history: &[PastEvent],
        allowed: &[EventKind],
        rung: u8,
        r: Rolls,
    ) -> Option<Drawn> {
        draw(
            &DrawInput {
                fkk_lately: false,
                sex_on_ovulation_day: false,
                now: now(),
                month: now().month(),
                needs: None,
                intimacy_rung: rung,
                persona,
                history,
                allowed,
                ever_had_sex: false,
                romance_compatible: false,
                cycle,
            },
            r,
        )
    }

    /// The anchor row: a three-day `period` that started `hours_ago`.
    fn anchor(hours_ago: i64) -> PastEvent {
        past(Period, hours_ago, 72)
    }

    /// An anchor whose next due moment is `now() + 24h`: inside the scare
    /// window.
    fn due_tomorrow() -> PastEvent {
        anchor(27 * 24)
    }

    /// An anchor whose period 1 started an hour ago: a derived period is
    /// under way.
    fn on_period() -> PastEvent {
        anchor(28 * 24 + 1)
    }

    /// The cycle rows of an instance whose only row is `anchor`.
    fn cycle_of(anchor: PastEvent) -> CycleRows {
        CycleRows {
            period: Some(anchor),
            scare: None,
        }
    }

    /// Only sex decides whether a kind takes a persona offline, so a kind is
    /// always offline when it is for a female persona and for any other.
    #[test]
    fn always_offline_is_offline_for_every_persona() {
        for k in EventKind::ALL {
            assert_eq!(
                k.is_always_offline(),
                k.is_offline(&female()) && k.is_offline(&PersonaTraits::default()),
                "{k:?}"
            );
        }
    }

    #[test]
    fn scriptable_is_her_own_incidents_and_backgrounds() {
        use EventKind::*;
        for k in [
            TempWork,
            BusinessTrip,
            SuddenDesire,
            HavingSexTogether,
            AsleepTogether,
            TravelingTogether,
        ] {
            assert!(k.scriptable(), "{k:?}");
        }
        for k in [OnADate, TakingSpace, FellOut, Period, PeriodScare] {
            assert!(!k.scriptable(), "{k:?}");
        }
        for k in kinds_in(Slot::Together)
            .into_iter()
            .chain(kinds_in(Slot::Cycle))
        {
            assert!(!k.scriptable(), "{k:?}");
        }
    }

    #[test]
    fn nothing_is_drawn_while_a_foreground_event_is_under_way() {
        let h = [past(Reading, 1, 4)];
        assert_eq!(pick(&h, &EventKind::ALL, rolls(0.99, 0.5)), None);
        assert_eq!(pick(&h, &EventKind::ALL, rolls(0.0, 0.0)), None);
    }

    #[test]
    fn a_background_keeps_backgrounds_out_and_lets_incidents_in() {
        let h = [past(LongTrip, 24, 96)];
        for i in 0..=20 {
            let r = i as f64 / 20.0;
            let k = pick(&h, &EventKind::ALL, rolls(r, 0.5)).expect("an incident");
            assert!(!k.is_background(), "{k:?} at {r}");
        }
        assert_eq!(pick(&h, &[Sick, BusinessTrip], rolls(0.5, 0.5)), None);
    }

    #[test]
    fn hospital_and_surgery_rule_out_the_outdoor_incidents() {
        let outdoor = [
            TempWork,
            PoliceEncounter,
            AnimalEncounter,
            HitStranger,
            HitSuperior,
            HitClient,
            GotHitByStranger,
            GotHitBySuperior,
            GotHitByClient,
            WantQuarrelStranger,
            ScoldedByStranger,
            WorkingOut,
            GotBumped,
        ];
        for bg in [Hospitalized, PostSurgery] {
            let h = [past(bg, 1, 72)];
            assert_eq!(pick(&h, &outdoor, rolls(0.0, 0.0)), None, "{bg:?}");
            assert_eq!(pick(&h, &[Reading], rolls(0.0, 0.0)), Some(Reading));
        }
        for bg in [Hospitalized, PostSurgery] {
            let h = [past(bg, 1, 72)];
            for k in [
                Showering,
                Bathing,
                WantQuarrel,
                WantQuarrelSuperior,
                WantQuarrelClient,
                ScoldedBySuperior,
                ScoldedByClient,
            ] {
                assert_eq!(pick(&h, &[k], rolls(0.0, 0.0)), Some(k), "{bg:?} {k:?}");
            }
        }
        for bg in [
            Sick,
            Period,
            BusinessTrip,
            ShortTrip,
            LongTrip,
            HometownVisit,
        ] {
            let h = [past(bg, 1, 48)];
            for k in outdoor {
                assert_eq!(pick(&h, &[k], rolls(0.0, 0.0)), Some(k), "{bg:?} {k:?}");
            }
        }
    }

    #[test]
    fn a_kind_is_eligible_again_exactly_one_cooldown_after_it_started() {
        let only = [Reading];
        let cooling = [PastEvent {
            started_at: now() - Duration::hours(12) + Duration::seconds(1),
            ..past(Reading, 12, 2)
        }];
        assert_eq!(pick(&cooling, &only, rolls(0.0, 0.0)), None);
        let ready = [past(Reading, 12, 2)];
        assert_eq!(pick(&ready, &only, rolls(0.0, 0.0)), Some(Reading));
    }

    #[test]
    fn a_trip_starts_at_most_once_a_week_across_its_kinds() {
        let week = Duration::hours(7 * 24);
        let trip = |started_at: DateTime<Utc>| PastEvent {
            kind: BusinessTrip,
            started_at,
            ends_at: started_at + Duration::hours(24),
        };
        let only = [ShortTrip];
        let cooling = [trip(now() - week + Duration::seconds(1))];
        assert_eq!(pick(&cooling, &only, rolls(0.0, 0.0)), None);
        let ready = [trip(now() - week)];
        assert_eq!(pick(&ready, &only, rolls(0.0, 0.0)), Some(ShortTrip));
    }

    #[test]
    fn a_body_state_starts_at_most_once_a_fortnight() {
        let fortnight = Duration::hours(14 * 24);
        let sick = |started_at: DateTime<Utc>| PastEvent {
            kind: Sick,
            started_at,
            ends_at: started_at + Duration::hours(24),
        };
        let only = [Hospitalized];
        let cooling = [sick(now() - fortnight + Duration::seconds(1))];
        assert_eq!(pick(&cooling, &only, rolls(0.0, 0.0)), None);
        let ready = [sick(now() - fortnight)];
        assert_eq!(pick(&ready, &only, rolls(0.0, 0.0)), Some(Hospitalized));
    }

    #[test]
    fn the_gates() {
        let none = PersonaTraits::default();
        for k in [ExMessage, Breakup] {
            assert_eq!(pick_with(&none, None, 1, &[], &[k], rolls(0.0, 0.0)), None);
            assert_eq!(
                pick_with(&none, None, 2, &[], &[k], rolls(0.0, 0.0)),
                Some(k)
            );
        }
        let desire = [SuddenDesire];
        assert_eq!(
            pick_with(&none, None, 2, &[], &desire, rolls(0.0, 0.0)),
            None
        );
        assert_eq!(
            pick_with(&none, None, 3, &[], &desire, rolls(0.0, 0.0)),
            Some(SuddenDesire)
        );
        let period = [Period];
        assert_eq!(
            pick_with(&none, None, 3, &[], &period, rolls(0.0, 0.0)),
            None
        );
        assert_eq!(
            pick_with(&female(), None, 3, &[], &period, rolls(0.0, 0.0)),
            Some(Period)
        );
    }

    #[test]
    fn a_category_without_an_eligible_kind_takes_no_part() {
        // A category roll of 0 would land on `short` if it took part.
        assert_eq!(pick(&[], &[Reading], rolls(0.0, 0.0)), Some(Reading));
        let none = PersonaTraits::default();
        assert_eq!(
            pick_with(
                &none,
                None,
                2,
                &[],
                &[SuddenDesire, Reading],
                rolls(0.0, 0.0)
            ),
            Some(Reading)
        );
    }

    #[test]
    fn health_scales_the_body_category() {
        let allowed = [Reading, Sick];
        let with = |health| PersonaTraits {
            health,
            ..Default::default()
        };
        // mid 4 : body 0.5 (4.5) — 0.85 → 3.825 < 4 → mid; 0.92 → 4.14 → body.
        assert_eq!(
            pick_with(
                &with(Health::Normal),
                None,
                3,
                &[],
                &allowed,
                rolls(0.85, 0.0)
            ),
            Some(Reading)
        );
        assert_eq!(
            pick_with(
                &with(Health::Normal),
                None,
                3,
                &[],
                &allowed,
                rolls(0.92, 0.0)
            ),
            Some(Sick)
        );
        // weak: body 1 (5) — 0.85 → 4.25 → body.
        assert_eq!(
            pick_with(
                &with(Health::Weak),
                None,
                3,
                &[],
                &allowed,
                rolls(0.85, 0.0)
            ),
            Some(Sick)
        );
        // strong: body 0.25 (4.25) — 0.92 → 3.91 → mid.
        assert_eq!(
            pick_with(
                &with(Health::Strong),
                None,
                3,
                &[],
                &allowed,
                rolls(0.92, 0.0)
            ),
            Some(Reading)
        );
    }

    #[test]
    fn prefer_trip_scales_the_trip_category() {
        let allowed = [Reading, BusinessTrip];
        // mid 4 : trip 0.5 — 0.85 → 3.825 → mid; trip ×3 = 1.5 (5.5) — 4.675 → trip.
        assert_eq!(
            pick_with(
                &PersonaTraits::default(),
                None,
                3,
                &[],
                &allowed,
                rolls(0.85, 0.0)
            ),
            Some(Reading)
        );
        let traveller = PersonaTraits {
            prefer_trip: true,
            ..Default::default()
        };
        assert_eq!(
            pick_with(&traveller, None, 3, &[], &allowed, rolls(0.85, 0.0)),
            Some(BusinessTrip)
        );
    }

    #[test]
    fn prefer_events_scales_mid_kinds_only() {
        let allowed = [Reading, Gaming];
        // reading 2 : gaming 2 — kind roll 0.4 → 1.6 → reading.
        assert_eq!(pick(&[], &allowed, rolls(0.0, 0.4)), Some(Reading));
        // gaming ×3: 2 : 6 — 0.4 → 3.2 ≥ 2 → gaming.
        let gamer = PersonaTraits {
            prefer_events: vec![Gaming],
            ..female()
        };
        assert_eq!(
            pick_with(&gamer, None, 3, &[], &allowed, rolls(0.0, 0.4)),
            Some(Gaming)
        );
        // A body kind in the list weighs nothing: sick 3 : period 3 — 0.6 → period.
        let listed_sick = PersonaTraits {
            prefer_events: vec![Sick],
            ..female()
        };
        assert_eq!(
            pick_with(&listed_sick, None, 3, &[], &[Sick, Period], rolls(0.0, 0.6)),
            Some(Period)
        );
    }

    #[test]
    fn needs_scale_kinds_within_their_category() {
        use NeedLevel::High;
        let cases: [(&[EventKind], Option<Needs>, f64, EventKind); 12] = [
            // temp_work 3 : ex 1 — 0.6 → 2.4 → temp_work.
            (&[ExMessage, TempWork], None, 0.6, TempWork),
            // emotional high: 3 : 3 — 0.6 → 3.6 → ex.
            (&[ExMessage, TempWork], needs(High), 0.6, ExMessage),
            // police 1 : animal 3 — 0.2 → 0.8 → police.
            (
                &[PoliceEncounter, AnimalEncounter],
                None,
                0.2,
                PoliceEncounter,
            ),
            // emotional high: 1 : 6 — 0.2 → 1.4 → animal.
            (
                &[PoliceEncounter, AnimalEncounter],
                needs(High),
                0.2,
                AnimalEncounter,
            ),
            // got_bumped 1 : want_quarrel 0.25 — 0.9 → 1.125 → want_quarrel.
            (&[GotBumped, WantQuarrel], None, 0.9, WantQuarrel),
            // 1 : 0.25 — 0.7 → 0.875 → got_bumped.
            (&[GotBumped, WantQuarrel], None, 0.7, GotBumped),
            // emotional high: 1 : 0.5 — 0.7 → 1.05 → want_quarrel.
            (&[GotBumped, WantQuarrel], needs(High), 0.7, WantQuarrel),
            // temp_work 3 : reading 2 — 0.3 → 1.5 → temp_work.
            (&[TempWork, Reading], None, 0.3, TempWork),
            // working_out 2 : reading 2 — 0.4 → 1.6 → working_out.
            (&[WorkingOut, Reading], None, 0.4, WorkingOut),
            // sick 3 : hospitalized 0.5 — 0.9 → 3.15 → hospitalized.
            (&[Sick, Hospitalized], None, 0.9, Hospitalized),
            // showering 2 : selfie 2 — 0.6 → 2.4 → selfie.
            (&[Showering, TakingSelfie], None, 0.6, TakingSelfie),
            // police 1 : bathing 1 — 0.6 → 1.2 → bathing.
            (&[PoliceEncounter, Bathing], None, 0.6, Bathing),
        ];
        for (allowed, n, roll, want) in cases {
            assert_eq!(
                pick_with(&female(), n, 3, &[], allowed, rolls(0.0, roll)),
                Some(want),
                "{allowed:?} {n:?} {roll}"
            );
        }
    }

    /// Every kind in `earlier()`, rung 3, a female persona, no needs:
    /// categories short 5, mid 4, body 0.5, trip 0.5 (10); within short
    /// police 1, animal 3, the three hits 1/6 each, desire 2, showering 2,
    /// bathing 1 (9.5);
    /// on_the_way needs a trip.
    #[test]
    fn the_stages_pick_by_cumulative_weight() {
        let allowed = earlier();
        let at = |c: f64, k: f64| pick(&[], &allowed, rolls(c, k)).unwrap();
        assert_eq!(at(0.0, 0.0), PoliceEncounter);
        assert_eq!(at(0.5 - E, 0.0).category(), EventCategory::Short);
        assert_eq!(at(0.5 + E, 0.0), TempWork);
        assert_eq!(at(0.9 - E, 0.0).category(), EventCategory::Mid);
        assert_eq!(at(0.9 + E, 0.0), Sick);
        assert_eq!(at(0.95 - E, 0.0).category(), EventCategory::Body);
        assert_eq!(at(0.95 + E, 0.0), BusinessTrip);
        assert_eq!(at(1.0, 1.0), HometownVisit);
        let b = |w: f64| w / 9.5;
        assert_eq!(at(0.0, b(1.0) - E), PoliceEncounter);
        assert_eq!(at(0.0, b(1.0) + E), AnimalEncounter);
        assert_eq!(at(0.0, b(4.0) - E), AnimalEncounter);
        assert_eq!(at(0.0, b(4.0) + E), HitStranger);
        assert_eq!(at(0.0, b(4.0 + 1.0 / 6.0) - E), HitStranger);
        assert_eq!(at(0.0, b(4.0 + 1.0 / 6.0) + E), HitSuperior);
        assert_eq!(at(0.0, b(4.0 + 2.0 / 6.0) - E), HitSuperior);
        assert_eq!(at(0.0, b(4.0 + 2.0 / 6.0) + E), HitClient);
        assert_eq!(at(0.0, b(4.5) - E), HitClient);
        assert_eq!(at(0.0, b(4.5) + E), SuddenDesire);
        assert_eq!(at(0.0, b(6.5) - E), SuddenDesire);
        assert_eq!(at(0.0, b(6.5) + E), Showering);
        assert_eq!(at(0.0, b(8.5) + E), Bathing);
        assert_eq!(at(0.0, 1.0), Bathing);
    }

    #[test]
    fn fixed_and_ranged_durations() {
        let lasts = |kind: EventKind, duration: f64| {
            draw(
                &DrawInput {
                    fkk_lately: false,
                    sex_on_ovulation_day: false,
                    now: now(),
                    month: now().month(),
                    needs: None,
                    intimacy_rung: 3,
                    persona: &female(),
                    history: &[],
                    allowed: &[kind],
                    ever_had_sex: false,
                    romance_compatible: false,
                    cycle: CycleRows::default(),
                },
                Rolls {
                    category: 0.0,
                    kind: 0.0,
                    duration,
                },
            )
            .unwrap()
            .lasts
        };
        assert_eq!(lasts(PoliceEncounter, 0.0), Duration::minutes(30));
        assert_eq!(lasts(PoliceEncounter, 0.99), Duration::minutes(30));
        assert_eq!(lasts(TempWork, 0.7), Duration::hours(4));
        assert_eq!(lasts(WorkingOut, 0.49), Duration::hours(1));
        assert_eq!(lasts(WorkingOut, 0.5), Duration::hours(2));
        assert_eq!(lasts(BusinessTrip, 0.5), Duration::hours(24));
        assert_eq!(lasts(LongTrip, 0.0), Duration::hours(72));
        assert_eq!(lasts(LongTrip, 1.0 - E), Duration::hours(168));
        assert_eq!(lasts(LongTrip, 1.0), Duration::hours(168));
        assert_eq!(lasts(Showering, 0.9), Duration::minutes(30));
    }

    #[test]
    fn lookback_and_background_kinds() {
        assert_eq!(lookback(), Duration::hours(90 * 24));
        assert_eq!(
            background_kinds(),
            vec![
                Sick,
                Period,
                Hospitalized,
                PostSurgery,
                BusinessTrip,
                ShortTrip,
                LongTrip,
                HometownVisit,
                TravelingTogether
            ]
        );
    }

    #[test]
    fn every_category_holds_its_kinds() {
        let count = |c| EventKind::ALL.iter().filter(|k| k.category() == c).count();
        assert_eq!(
            EventCategory::ALL.map(count),
            [53, 31, 4, 4],
            "short, mid, body, trip"
        );
        assert!(!EventCategory::Short.is_background());
        assert!(!EventCategory::Mid.is_background());
        assert!(EventCategory::Body.is_background());
        assert!(EventCategory::Trip.is_background());
    }

    #[test]
    fn kind_wire_values_round_trip() {
        for k in EventKind::ALL {
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
            assert_eq!(EventKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(EventKind::parse("dragon"), None);
    }

    #[test]
    fn health_parses_its_three_values() {
        assert_eq!(Health::parse("weak"), Some(Health::Weak));
        assert_eq!(Health::parse("normal"), Some(Health::Normal));
        assert_eq!(Health::parse("strong"), Some(Health::Strong));
        assert_eq!(Health::parse("fragile"), None);
        assert_eq!(Health::default(), Health::Normal);
    }

    /// The kinds added after the v2 kinds; tests pinned to the weights of
    /// those draw from `earlier()`.
    const ADDED: [EventKind; 62] = [
        WatchingTv,
        ListeningToRadio,
        ReadingNewspaper,
        WantToPlayWater,
        WantToSwim,
        FlashOfInspiration,
        Creating,
        Thundering,
        DoingMakeup,
        ChangingClothes,
        Raining,
        Snowing,
        OnATaxi,
        OnACarriage,
        UsingToilet,
        OnABoat,
        OnACruise,
        OnABus,
        OnATrain,
        OnAPlane,
        Driving,
        MissedRide,
        GotLost,
        Drinking,
        Smoking,
        SmokingWeed,
        JustHaveSex,
        Masturbating,
        BirdEncounter,
        ExWantsBack,
        WantToQuitJob,
        PonderingLife,
        Streaking,
        WantToSeeSea,
        WantHotSpring,
        WantSauna,
        PeriodScare,
        PregnancyScare,
        Busy,
        InBattle,
        Napping,
        GotBumped,
        WantQuarrel,
        WantQuarrelStranger,
        WantQuarrelSuperior,
        WantQuarrelClient,
        ScoldedByStranger,
        ScoldedBySuperior,
        ScoldedByClient,
        SawBag,
        SawClothes,
        OutShopping,
        BrosGathering,
        SisGathering,
        AdmiringScenery,
        AdmiringArt,
        TakingSelfie,
        OnTheRoad,
        WatchingShow,
        HavingSex,
        WantToGoOut,
        WantToGoHome,
    ];

    fn earlier() -> Vec<EventKind> {
        EventKind::ALL
            .into_iter()
            .filter(|k| !ADDED.contains(k))
            .collect()
    }

    #[test]
    fn the_false_alarm_gates() {
        let male = PersonaTraits::default();
        for (k, min_rung) in [(PeriodScare, 2), (PregnancyScare, 3)] {
            // A late-period scare is drawn only in the days before her
            // period is due.
            let cycle = if k == PeriodScare {
                cycle_of(due_tomorrow())
            } else {
                CycleRows::default()
            };
            let kind = |p: &PersonaTraits, rung| {
                draw_cycle(p, cycle, &[], &[k], rung, rolls(0.0, 0.0)).map(|d| d.kind)
            };
            assert_eq!(kind(&female(), min_rung - 1), None, "{k:?} below its rung");
            assert_eq!(kind(&female(), min_rung), Some(k), "{k:?} at its rung");
            assert_eq!(kind(&male, 3), None, "{k:?} needs a female persona");
        }
    }

    #[test]
    fn a_period_rules_the_false_alarms_out() {
        // The anchor row under way is her period: it is in the cycle rows
        // and in the history, as the server reads it.
        let period = past(Period, 24, 96);
        let h = [period];
        let kind = |cycle: CycleRows, history: &[PastEvent], k: EventKind| {
            draw_cycle(&female(), cycle, history, &[k], 3, rolls(0.0, 0.0)).map(|d| d.kind)
        };
        for k in [PeriodScare, PregnancyScare] {
            assert_eq!(kind(cycle_of(period), &h, k), None, "{k:?}");
        }
        assert_eq!(
            kind(cycle_of(period), &h, Reading),
            Some(Reading),
            "an incident is still drawn"
        );
        let trip = [past(BusinessTrip, 2, 24)];
        assert_eq!(
            kind(cycle_of(due_tomorrow()), &trip, PeriodScare),
            Some(PeriodScare)
        );
    }

    /// Spec 2026-11-24-period-cycle-design.md §5.
    #[test]
    fn period_is_drawn_once() {
        // No anchor: drawn, and it lasts by health.
        for (health, days) in [(Health::Strong, 1), (Health::Normal, 3), (Health::Weak, 5)] {
            let persona = PersonaTraits { health, ..female() };
            let d = draw_cycle(
                &persona,
                CycleRows::default(),
                &[],
                &[Period],
                3,
                rolls(0.0, 0.0),
            )
            .unwrap();
            assert_eq!(
                (d.kind, d.lasts),
                (Period, Duration::days(days)),
                "{health:?}"
            );
        }
        // With an anchor, however old: never again.
        let rows = cycle_of(anchor(400 * 24));
        assert_eq!(
            draw_cycle(&female(), rows, &[], &[Period], 3, rolls(0.0, 0.0)),
            None
        );
    }

    /// Spec 2026-11-24-period-cycle-design.md §6.
    #[test]
    fn a_scare_is_drawn_only_in_the_three_days_before_her_period() {
        let scare = |rows: CycleRows, persona: &PersonaTraits, rung: u8, duration: f64| {
            draw_cycle(
                persona,
                rows,
                &[],
                &[PeriodScare],
                rung,
                Rolls {
                    category: 0.0,
                    kind: 0.0,
                    duration,
                },
            )
        };
        let due = cycle_of(due_tomorrow());
        let d = scare(due, &female(), 2, 0.0).unwrap();
        assert_eq!((d.kind, d.lasts), (PeriodScare, Duration::hours(24 + 24)));
        let d = scare(due, &female(), 2, 0.99).unwrap();
        assert_eq!(d.lasts, Duration::hours(24 + 72));
        // Mid-cycle.
        assert_eq!(scare(cycle_of(anchor(10 * 24)), &female(), 2, 0.0), None);
        // No anchor.
        assert_eq!(scare(CycleRows::default(), &female(), 2, 0.0), None);
        // The rung gate.
        assert_eq!(scare(due, &female(), 1, 0.0), None);
        let no_trait = PersonaTraits {
            period: false,
            ..female()
        };
        assert_eq!(scare(due, &no_trait, 2, 0.0), None);
        // The window opens exactly three days before the due moment.
        assert!(scare(cycle_of(anchor(25 * 24)), &female(), 2, 0.0).is_some());
        assert_eq!(
            scare(cycle_of(anchor(25 * 24 - 1)), &female(), 2, 0.0),
            None
        );
    }

    #[test]
    fn sex_before_her_period_makes_a_scare_likelier() {
        // Short, in draw order: animal_encounter 3.0 then period_scare 0.5. A
        // kind roll of 0.7 lands on the animal (2.45 of 3.5) and, with the
        // scare at 1.5, on the scare (3.15 of 4.5).
        let rows = cycle_of(due_tomorrow());
        let both = [AnimalEncounter, PeriodScare];
        let kind = |h: &[PastEvent]| {
            draw_cycle(&female(), rows, h, &both, 2, rolls(0.0, 0.7)).map(|d| d.kind)
        };
        assert_eq!(kind(&[]), Some(AnimalEncounter));
        assert_eq!(kind(&[past(JustHaveSex, 24, 1)]), Some(PeriodScare));
        assert_eq!(kind(&[past(HavingSexTogether, 24, 1)]), Some(PeriodScare));
        // Before the window.
        assert_eq!(kind(&[past(JustHaveSex, 5 * 24, 1)]), Some(AnimalEncounter));
        // Once, however many: the scare weighs 1.5, not 4.5, so it takes
        // the roll from 3/4.5 on and not from 3/7.5.
        let twice = [past(JustHaveSex, 24, 1), past(HavingSexTogether, 30, 1)];
        let at = |roll: f64| {
            draw_cycle(&female(), rows, &twice, &both, 2, rolls(0.0, roll)).map(|d| d.kind)
        };
        assert_eq!(at(0.5), Some(AnimalEncounter));
        assert_eq!(at(0.68), Some(PeriodScare));
    }

    /// Spec 2026-11-24-period-cycle-design.md §7: a derived period does what
    /// a `period` row under way does.
    #[test]
    fn a_derived_period_acts_as_a_period_background() {
        // The anchor row under way, and period 1 derived from an anchor that
        // started 28 days ago; the history holds the anchor row as the server
        // reads it.
        let row = anchor(24);
        let derived = on_period();
        for (rows, history) in [(cycle_of(row), [row]), (cycle_of(derived), [derived])] {
            let kind = |k: EventKind| {
                draw_cycle(&female(), rows, &history, &[k], 3, rolls(0.0, 0.0)).map(|d| d.kind)
            };
            for k in [ShortTrip, Sick] {
                assert_eq!(kind(k), None, "{k:?}");
            }
            assert_eq!(kind(PregnancyScare), None);
            assert_eq!(kind(AnimalEncounter), Some(AnimalEncounter));
        }
        // No trait, no cycle.
        let no_trait = PersonaTraits {
            period: false,
            ..female()
        };
        for k in [ShortTrip, Sick, PregnancyScare] {
            assert_eq!(
                draw_cycle(&no_trait, cycle_of(derived), &[], &[k], 3, rolls(0.0, 0.0))
                    .map(|d| d.kind),
                Some(k),
                "{k:?}"
            );
        }
    }

    #[test]
    fn irritable_follows_a_period_for_two_days_after() {
        // Mid, in draw order: reading 2 then irritable 1.
        let kind = |rows: CycleRows, history: &[PastEvent], roll: f64| {
            draw_cycle(
                &female(),
                rows,
                history,
                &[Reading, Irritable],
                3,
                rolls(0.0, roll),
            )
            .map(|d| d.kind)
        };
        // Irritable weighs 3 with a live period: it takes the roll from 2/5.
        let weighs_three = |rows: CycleRows, history: &[PastEvent]| {
            kind(rows, history, 0.39) == Some(Reading)
                && kind(rows, history, 0.41) == Some(Irritable)
        };
        // Irritable weighs 1 otherwise: it takes the roll from 2/3.
        let weighs_one = |rows: CycleRows, history: &[PastEvent]| {
            kind(rows, history, 0.65) == Some(Reading)
                && kind(rows, history, 0.68) == Some(Irritable)
        };
        assert!(weighs_one(CycleRows::default(), &[]));
        // The anchor row under way, a derived period under way, and one
        // that ended 24 hours ago.
        assert!(weighs_three(cycle_of(anchor(24)), &[]));
        assert!(weighs_three(cycle_of(on_period()), &[]));
        assert!(weighs_three(cycle_of(anchor(32 * 24)), &[]));
        // One that ended 72 hours ago.
        assert!(weighs_one(cycle_of(anchor(34 * 24)), &[]));
        // The anchor row, held in the history and in the cycle rows, is one
        // prior and not two.
        assert!(weighs_three(cycle_of(anchor(24)), &[anchor(24)]));
        // The multiplier itself: the latest period is one more prior.
        let latest = cycle::latest_period(&cycle_of(on_period()), Health::Normal, now());
        assert_eq!(
            follow_factor(Irritable, &[], latest.as_ref(), now()),
            FOLLOW_FACTOR * follow_factor(Irritable, &[], None, now())
        );
    }

    #[test]
    fn a_derived_period_does_not_cool_the_body_category() {
        // Period 1 started five days ago; the anchor row is 33 days old.
        let rows = cycle_of(anchor(33 * 24));
        assert_eq!(
            draw_cycle(&female(), rows, &[], &[Sick], 3, rolls(0.0, 0.0)).map(|d| d.kind),
            Some(Sick)
        );
    }

    #[test]
    fn a_scare_under_way_stops_nothing() {
        let s = past(PeriodScare, 24, 96);
        let rows = CycleRows {
            period: Some(anchor(27 * 24 + 12)),
            scare: Some(s),
        };
        for k in [AnimalEncounter, ShortTrip] {
            assert_eq!(
                draw_cycle(&female(), rows, &[s], &[k], 3, rolls(0.0, 0.0)).map(|d| d.kind),
                Some(k),
                "{k:?}"
            );
        }
        // One per cycle.
        assert_eq!(
            draw_cycle(&female(), rows, &[s], &[PeriodScare], 3, rolls(0.0, 0.0)),
            None
        );
    }

    #[test]
    fn a_scare_waits_for_a_foreground_to_end() {
        let rows = cycle_of(due_tomorrow());
        assert_eq!(
            draw_cycle(
                &female(),
                rows,
                &[past(Reading, 1, 3)],
                &[PeriodScare],
                2,
                rolls(0.0, 0.0)
            ),
            None
        );
    }

    #[test]
    fn hospital_and_surgery_rule_out_a_hard_battle() {
        for bg in [Hospitalized, PostSurgery] {
            assert_eq!(
                pick(&[past(bg, 1, 72)], &[InBattle], rolls(0.0, 0.0)),
                None,
                "{bg:?}"
            );
            assert_eq!(
                pick(&[past(bg, 1, 72)], &[Napping], rolls(0.0, 0.0)),
                Some(Napping)
            );
            assert_eq!(
                pick(&[past(bg, 1, 72)], &[Busy], rolls(0.0, 0.0)),
                Some(Busy)
            );
        }
        assert_eq!(
            pick(&[past(Sick, 1, 48)], &[InBattle], rolls(0.0, 0.0)),
            Some(InBattle)
        );
    }

    #[test]
    fn offline_kinds_share_a_twelve_hour_cooldown() {
        let asleep_at = |hours_ago: i64| PastEvent {
            kind: Napping,
            started_at: now() - Duration::hours(hours_ago),
            ends_at: now() - Duration::hours(hours_ago) + Duration::hours(1),
        };
        let cooling = [PastEvent {
            started_at: now() - Duration::hours(12) + Duration::seconds(1),
            ends_at: now() - Duration::hours(11),
            kind: Napping,
        }];
        for k in [Busy, InBattle, AwayFromPhone] {
            assert_eq!(pick(&cooling, &[k], rolls(0.0, 0.0)), None, "{k:?}");
            assert_eq!(
                pick(&[asleep_at(12)], &[k], rolls(0.0, 0.0)),
                Some(k),
                "{k:?}"
            );
        }
        assert_eq!(pick(&cooling, &[Reading], rolls(0.0, 0.0)), Some(Reading));
    }

    #[test]
    fn offline_false_alarm_and_told() {
        let none = PersonaTraits::default();
        for k in EventKind::ALL {
            // `out_shopping` is the one kind whose answer follows the persona.
            assert_eq!(
                k.is_offline(&none),
                matches!(
                    k,
                    AwayFromPhone
                        | Busy
                        | InBattle
                        | Napping
                        | BrosGathering
                        | SisGathering
                        | HavingSex
                ),
                "{k:?}"
            );
            assert_eq!(
                k.is_false_alarm(),
                matches!(k, PeriodScare | PregnancyScare),
                "{k:?}"
            );
        }
        assert!(!is_told(Busy, 1, &none));
        assert!(is_told(Busy, 2, &none));
        assert!(!is_told(InBattle, 1, &none));
        assert!(is_told(InBattle, 3, &none));
        assert!(!is_told(Napping, 3, &none));
        assert!(!is_told(AwayFromPhone, 3, &none));
        assert!(is_told(Reading, 1, &none));
        assert!(is_told(PeriodScare, 2, &none));
        for k in conflict().chain([GotBumped]) {
            assert!(is_told(k, 0, &none), "{k:?}");
        }
    }

    #[test]
    fn the_added_kinds_last() {
        let lasts = |kind: EventKind, duration: f64| {
            draw(
                &DrawInput {
                    fkk_lately: false,
                    sex_on_ovulation_day: false,
                    now: now(),
                    month: now().month(),
                    needs: None,
                    intimacy_rung: 3,
                    persona: &female(),
                    history: &[],
                    allowed: &[kind],
                    ever_had_sex: false,
                    romance_compatible: false,
                    cycle: cycle_of(due_tomorrow()),
                },
                Rolls {
                    category: 0.0,
                    kind: 0.0,
                    duration,
                },
            )
            .unwrap()
            .lasts
        };
        // Due in 24 hours; a duration of 0.5 ends it two days after that.
        assert_eq!(lasts(PeriodScare, 0.5), Duration::hours(24 + 48));
        assert_eq!(lasts(PregnancyScare, 0.9), Duration::hours(1));
        assert_eq!(lasts(Busy, 0.0), Duration::hours(1));
        assert_eq!(lasts(Busy, 1.0), Duration::hours(3));
        assert_eq!(lasts(InBattle, 0.0), Duration::hours(2));
        assert_eq!(lasts(InBattle, 1.0), Duration::hours(4));
        assert_eq!(lasts(Napping, 0.0), Duration::hours(1));
        assert_eq!(lasts(Napping, 1.0), Duration::hours(4));
        for (k, want) in [(GotBumped, Duration::minutes(30))]
            .into_iter()
            .chain(
                WANT_QUARREL
                    .into_iter()
                    .chain(SCOLDED_BY)
                    .chain(HIT)
                    .map(|k| (k, Duration::hours(1))),
            )
            .chain(GOT_HIT_BY.map(|k| (k, Duration::hours(4))))
        {
            assert_eq!(lasts(k, 0.0), want, "{k:?}");
            assert_eq!(lasts(k, 1.0), want, "{k:?}");
        }
    }

    #[test]
    fn the_run_ins_have_no_gate() {
        let none = PersonaTraits::default();
        for k in conflict().chain([GotBumped]) {
            assert_eq!(
                pick_with(&none, None, 0, &[], &[k], rolls(0.0, 0.0)),
                Some(k),
                "{k:?}"
            );
        }
    }

    #[test]
    fn a_quarrel_weighs_double_when_she_needs_to_be_cared_for() {
        // police 1 : quarrel 0.25 — 0.75 × 1.25 = 0.94 lands on police; with
        // emotional high, the quarrel weighs 0.5: 0.75 × 1.5 = 1.125 lands
        // on the quarrel.
        let r = rolls(0.0, 0.75);
        for k in WANT_QUARREL {
            let at = |n| pick_with(&female(), n, 3, &[], &[PoliceEncounter, k], r);
            assert_eq!(at(None), Some(PoliceEncounter), "{k:?}");
            assert_eq!(at(needs(NeedLevel::High)), Some(k), "{k:?}");
        }
    }

    #[test]
    fn new_kinds_parse_and_count() {
        for (k, s) in [
            (SawBag, "saw_bag"),
            (SawClothes, "saw_clothes"),
            (OutShopping, "out_shopping"),
            (BrosGathering, "bros_gathering"),
            (SisGathering, "sis_gathering"),
        ] {
            assert_eq!(k.as_str(), s);
            assert_eq!(EventKind::parse(s), Some(k));
            assert!(EventKind::ALL.contains(&k), "{k:?}");
        }
        assert_eq!(EventKind::ALL.len(), 92);
    }

    #[test]
    fn special_kinds_parse_but_are_never_drawn() {
        assert_eq!(EventKind::parse("taking_space"), Some(TakingSpace));
        assert_eq!(EventKind::parse("fell_out"), Some(FellOut));
        assert!(!EventKind::ALL.contains(&TakingSpace));
        assert!(!EventKind::ALL.contains(&FellOut));
        assert_eq!(EventKind::ALL.len(), 92);
        assert_eq!(EventKind::SPECIAL.len(), 68);
        for k in EventKind::SPECIAL {
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
            assert_eq!(EventKind::parse(k.as_str()), Some(k));
            for i in 0..=10 {
                let r = i as f64 / 10.0;
                assert_eq!(pick(&[], &EventKind::SPECIAL, rolls(r, r)), None, "{k:?}");
                assert_ne!(pick(&[], &EventKind::ALL, rolls(r, r)), Some(k), "{k:?}");
            }
        }
    }

    #[test]
    fn taking_space_is_offline_fell_out_is_not() {
        let personas = [
            PersonaTraits::default(),
            female(),
            PersonaTraits {
                prefer_trip: true,
                ..Default::default()
            },
        ];
        for p in &personas {
            assert!(TakingSpace.is_offline(p), "{p:?}");
            assert!(!FellOut.is_offline(p), "{p:?}");
            for rung in 0..=4 {
                assert!(!is_told(TakingSpace, rung, p), "{p:?} rung {rung}");
                assert!(!is_told(FellOut, rung, p), "{p:?} rung {rung}");
            }
        }
        assert!(TakingSpace.may_be_offline());
        assert!(!FellOut.may_be_offline());
    }

    #[test]
    fn a_separation_blocks_the_draw() {
        assert_eq!(TakingSpace.category(), EventCategory::Mid);
        assert!(!TakingSpace.is_background());
        let h = [past(TakingSpace, 1, 24)];
        assert_eq!(pick(&h, &EventKind::ALL, rolls(0.99, 0.5)), None);
        assert_eq!(pick(&h, &EventKind::ALL, rolls(0.0, 0.0)), None);
    }

    #[test]
    fn shopping_finds_need_a_female_persona() {
        let male = PersonaTraits::default();
        for rung in 1..=3 {
            for k in [SawBag, SawClothes] {
                assert_eq!(
                    pick_with(&male, None, rung, &[], &[k], rolls(0.0, 0.0)),
                    None,
                    "{k:?} at rung {rung}"
                );
                assert_eq!(
                    pick_with(&female(), None, rung, &[], &[k], rolls(0.0, 0.0)),
                    Some(k),
                    "{k:?} at rung {rung}"
                );
            }
            for k in [OutShopping, BrosGathering, SisGathering] {
                for persona in [&male, &female()] {
                    assert_eq!(
                        pick_with(persona, None, rung, &[], &[k], rolls(0.0, 0.0)),
                        Some(k),
                        "{k:?} at rung {rung}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_new_kinds_weigh_cool_and_last_as_specified() {
        // Short: police 1 : find 2 — 0.32 × 3 = 0.96 lands on police, 0.34 on the find.
        for k in [SawBag, SawClothes] {
            assert_eq!(
                pick(&[], &[PoliceEncounter, k], rolls(0.0, 0.32)),
                Some(PoliceEncounter)
            );
            assert_eq!(pick(&[], &[PoliceEncounter, k], rolls(0.0, 0.34)), Some(k));
        }
        // Mid: out_shopping 2 : gathering 1 — 0.66 × 3 = 1.98 lands on
        // out_shopping, 0.68 on the gathering.
        for k in [BrosGathering, SisGathering] {
            assert_eq!(
                pick(&[], &[OutShopping, k], rolls(0.0, 0.66)),
                Some(OutShopping)
            );
            assert_eq!(pick(&[], &[OutShopping, k], rolls(0.0, 0.68)), Some(k));
        }
        for (k, cooldown) in [
            (SawBag, 48),
            (SawClothes, 48),
            (OutShopping, 24),
            (BrosGathering, 72),
            (SisGathering, 72),
        ] {
            let cooling = [PastEvent {
                started_at: now() - Duration::hours(cooldown) + Duration::seconds(1),
                ..past(k, cooldown, 1)
            }];
            assert_eq!(pick(&cooling, &[k], rolls(0.0, 0.0)), None, "{k:?}");
            assert_eq!(
                pick(&[past(k, cooldown, 1)], &[k], rolls(0.0, 0.0)),
                Some(k),
                "{k:?}"
            );
        }
        let lasts = |kind: EventKind, duration: f64| {
            draw(
                &DrawInput {
                    fkk_lately: false,
                    sex_on_ovulation_day: false,
                    now: now(),
                    month: now().month(),
                    needs: None,
                    intimacy_rung: 3,
                    persona: &female(),
                    history: &[],
                    allowed: &[kind],
                    ever_had_sex: false,
                    romance_compatible: false,
                    cycle: CycleRows::default(),
                },
                Rolls {
                    category: 0.0,
                    kind: 0.0,
                    duration,
                },
            )
            .unwrap()
            .lasts
        };
        for k in [SawBag, SawClothes] {
            assert_eq!(lasts(k, 0.0), Duration::hours(1), "{k:?}");
            assert_eq!(lasts(k, 1.0), Duration::hours(1), "{k:?}");
        }
        for k in [OutShopping, BrosGathering, SisGathering] {
            assert_eq!(lasts(k, 0.0), Duration::hours(2), "{k:?}");
            assert_eq!(lasts(k, 1.0), Duration::hours(4), "{k:?}");
        }
    }

    #[test]
    fn offline_follows_the_persona() {
        let male = PersonaTraits::default();
        for persona in [&male, &female()] {
            for k in [
                BrosGathering,
                SisGathering,
                AwayFromPhone,
                Busy,
                InBattle,
                Napping,
            ] {
                assert!(k.is_offline(persona), "{k:?}");
            }
            for k in [SawBag, SawClothes, Reading] {
                assert!(!k.is_offline(persona), "{k:?}");
            }
        }
        assert!(OutShopping.is_offline(&female()));
        assert!(!OutShopping.is_offline(&male));
        for k in EventKind::ALL {
            assert_eq!(
                k.may_be_offline(),
                matches!(
                    k,
                    AwayFromPhone
                        | Busy
                        | InBattle
                        | Napping
                        | OutShopping
                        | BrosGathering
                        | SisGathering
                        | HavingSex
                ),
                "{k:?}"
            );
        }
    }

    #[test]
    fn offline_kinds_list_what_takes_this_persona_offline() {
        let male_kinds = offline_kinds(&PersonaTraits::default());
        let female_kinds = offline_kinds(&female());
        for persona in [&male_kinds, &female_kinds] {
            for k in [
                AwayFromPhone,
                Busy,
                InBattle,
                Napping,
                BrosGathering,
                SisGathering,
                TakingSpace,
            ] {
                assert!(persona.contains(&k), "{k:?}");
            }
            assert!(!persona.contains(&FellOut));
            assert!(!persona.contains(&Reading));
        }
        assert!(!male_kinds.contains(&OutShopping));
        assert!(female_kinds.contains(&OutShopping));
        for (traits, kinds) in [
            (PersonaTraits::default(), &male_kinds),
            (female(), &female_kinds),
        ] {
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                assert_eq!(kinds.contains(&k), k.is_offline(&traits), "{k:?}");
            }
        }
    }

    #[test]
    fn twenty_five_kinds_speak_emotionally() {
        let listed = [
            WantQuarrel,
            WantQuarrelStranger,
            WantQuarrelSuperior,
            WantQuarrelClient,
            ScoldedByStranger,
            ScoldedBySuperior,
            ScoldedByClient,
            HitStranger,
            HitSuperior,
            HitClient,
            GotHitByStranger,
            GotHitBySuperior,
            GotHitByClient,
            GotBumped,
            PoliceEncounter,
            ExWantsBack,
            Irritable,
            WantToQuitJob,
            Unwell,
            Sick,
            Period,
            SuddenDesire,
            Drinking,
            SmokingWeed,
            JustHaveSex,
        ];
        assert_eq!(listed.len(), 25);
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert_eq!(k.speaks_emotionally(), listed.contains(&k), "{k:?}");
        }
    }

    #[test]
    fn told_follows_offline_and_rung() {
        let male = PersonaTraits::default();
        assert!(!is_told(OutShopping, 1, &female()));
        assert!(is_told(OutShopping, 2, &female()));
        assert!(is_told(OutShopping, 3, &female()));
        for rung in 0..=3 {
            assert!(is_told(OutShopping, rung, &male), "rung {rung}");
            for persona in [&male, &female()] {
                assert!(!is_told(BrosGathering, rung, persona), "rung {rung}");
                assert!(!is_told(SisGathering, rung, persona), "rung {rung}");
                assert!(is_told(SawBag, rung, persona), "rung {rung}");
                assert!(is_told(SawClothes, rung, persona), "rung {rung}");
            }
        }
    }

    #[test]
    fn shopping_and_gatherings_stay_home_from_hospital() {
        let five = [SawBag, SawClothes, OutShopping, BrosGathering, SisGathering];
        for bg in [Hospitalized, PostSurgery] {
            let h = [past(bg, 1, 72)];
            for k in five {
                assert_eq!(pick(&h, &[k], rolls(0.0, 0.0)), None, "{bg:?} {k:?}");
            }
        }
        let h = [past(Sick, 1, 48)];
        for k in five {
            assert_eq!(pick(&h, &[k], rolls(0.0, 0.0)), Some(k), "Sick {k:?}");
        }
    }

    #[test]
    fn offline_cooldown_is_persona_aware() {
        let male = PersonaTraits::default();
        let shopping = |started_hours_ago: i64| [past(OutShopping, started_hours_ago, 2)];
        for k in [Busy, InBattle, Napping, AwayFromPhone, BrosGathering] {
            // Her shopping went dark 5 h ago: another offline kind waits.
            assert_eq!(
                pick_with(&female(), None, 3, &shopping(5), &[k], rolls(0.0, 0.0)),
                None,
                "{k:?}"
            );
            // The same history under a persona who kept replying blocks nothing.
            assert_eq!(
                pick_with(&male, None, 3, &shopping(5), &[k], rolls(0.0, 0.0)),
                Some(k),
                "{k:?}"
            );
            // And 12 h after it started it is over for her too.
            assert_eq!(
                pick_with(&female(), None, 3, &shopping(12), &[k], rolls(0.0, 0.0)),
                Some(k),
                "{k:?}"
            );
        }
        // The other way round: an offline kind in the history holds back her
        // shopping only when shopping would take her offline.
        let asleep = [past(Napping, 5, 2)];
        assert_eq!(
            pick_with(&female(), None, 3, &asleep, &[OutShopping], rolls(0.0, 0.0)),
            None
        );
        assert_eq!(
            pick_with(&male, None, 3, &asleep, &[OutShopping], rolls(0.0, 0.0)),
            Some(OutShopping)
        );
    }

    #[test]
    fn seven_more_kinds_parse_and_categorise() {
        for (k, s, c) in [
            (AdmiringScenery, "admiring_scenery", EventCategory::Short),
            (AdmiringArt, "admiring_art", EventCategory::Short),
            (TakingSelfie, "taking_selfie", EventCategory::Short),
            (OnTheRoad, "on_the_road", EventCategory::Mid),
            (WatchingShow, "watching_show", EventCategory::Mid),
            (HavingSex, "having_sex", EventCategory::Mid),
        ] {
            assert_eq!(k.as_str(), s);
            assert_eq!(EventKind::parse(s), Some(k));
            assert_eq!(k.category(), c, "{k:?}");
            assert!(EventKind::ALL.contains(&k), "{k:?}");
        }
    }

    #[test]
    fn having_sex_is_offline_for_everyone_and_never_told() {
        let none = PersonaTraits::default();
        assert!(HavingSex.is_offline(&none));
        assert!(HavingSex.is_offline(&female()));
        assert!(!is_told(HavingSex, 3, &none));
        for k in [
            AdmiringScenery,
            AdmiringArt,
            TakingSelfie,
            OnTheRoad,
            WatchingShow,
        ] {
            assert!(!k.is_offline(&none), "{k:?}");
            assert!(!k.is_offline(&female()), "{k:?}");
            assert!(is_told(k, 1, &none), "{k:?}");
        }
    }

    #[test]
    fn hospital_keeps_the_sights_and_shows_in_but_allows_a_selfie() {
        let allowed = [
            AdmiringScenery,
            AdmiringArt,
            WatchingShow,
            OnTheRoad,
            HavingSex,
            TakingSelfie,
        ];
        for bg in [Hospitalized, PostSurgery] {
            let h = [past(bg, 24, 72)];
            for c in [0.0, 0.99] {
                for k in [0.0, 0.25, 0.5, 0.75, 0.99] {
                    let got = pick(&h, &allowed, rolls(c, k));
                    assert!(matches!(got, Some(TakingSelfie)), "{bg:?} {c} {k} {got:?}");
                }
            }
        }
    }

    #[test]
    fn seven_more_rules() {
        for (k, weight, cooldown, lo, hi) in [
            (AdmiringScenery, 2.0, 24, 1, 1),
            (AdmiringArt, 1.0, 48, 1, 1),
            (OnTheRoad, 2.0, 24, 2, 4),
            (WatchingShow, 1.0, 72, 2, 3),
            (HavingSex, 1.0, 48, 1, 2),
        ] {
            let r = rule(k);
            assert!((r.weight - weight).abs() < E, "{k:?}");
            assert_eq!(r.cooldown_hours, cooldown, "{k:?}");
            assert_eq!(lasts(k, 0.0), Duration::hours(lo), "{k:?}");
            assert_eq!(lasts(k, 0.999), Duration::hours(hi), "{k:?}");
        }
        let r = rule(TakingSelfie);
        assert!((r.weight - 2.0).abs() < E);
        assert_eq!(r.cooldown_hours, 24);
        assert_eq!(lasts(TakingSelfie, 0.5), Duration::minutes(30));
    }

    #[test]
    fn only_a_selfie_and_a_strip_are_photos() {
        for k in EventKind::ALL {
            assert_eq!(
                k.is_photo(),
                matches!(k, EventKind::TakingSelfie | EventKind::Strip),
                "{k:?}"
            );
        }
    }

    #[test]
    fn a_live_prior_triples_its_follow_on() {
        // HavingSex 1 : Reading 2. With ex_message live, HavingSex weighs 3:
        // 0.5 × 5 = 2.5 lands on HavingSex; without, 0.5 × 3 = 1.5 on Reading.
        // `having_sex` is drawn for a sex addict only; the factor leaves it be.
        let none = addict(Some(true));
        let live = [past(ExMessage, 20, 3)];
        let r = rolls(0.0, 0.5);
        assert_eq!(
            pick_with(&none, None, 3, &live, &[HavingSex, Reading], r),
            Some(HavingSex)
        );
        assert_eq!(
            pick_with(&none, None, 3, &[], &[HavingSex, Reading], r),
            Some(Reading)
        );
    }

    #[test]
    fn a_prior_ended_49_hours_ago_is_not_live() {
        // The draw of `a_live_prior_triples_its_follow_on`: a prior that
        // counted as live would land 0.5 on HavingSex. `having_sex` is drawn
        // for a sex addict only, so only for her does the window decide.
        let addicted = addict(Some(true));
        let r = rolls(0.0, 0.5);
        let stale = [past(ExMessage, 52, 3)];
        assert_eq!(
            pick_with(&addicted, None, 3, &stale, &[HavingSex, Reading], r),
            Some(Reading)
        );
        // One that ended 47 hours ago still counts.
        let live = [past(ExMessage, 50, 3)];
        assert_eq!(
            pick_with(&addicted, None, 3, &live, &[HavingSex, Reading], r),
            Some(HavingSex)
        );
    }

    #[test]
    fn a_background_under_way_is_live() {
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..Default::default()
        };
        let trip = [past(ShortTrip, 2, 48)];
        assert_eq!(
            pick_with(
                &fantasy,
                None,
                3,
                &trip,
                &[OnTheRoad, Reading],
                rolls(0.0, 0.5)
            ),
            Some(OnTheRoad)
        );
    }

    #[test]
    fn two_live_priors_multiply() {
        // HavingSex 1 × 3 × 3 = 9 : Reading 2 — 0.8 × 11 = 8.8 lands on HavingSex.
        // `having_sex` is drawn for a sex addict only; the factor leaves it be.
        let none = addict(Some(true));
        let live = [past(ExMessage, 20, 3), past(SuddenDesire, 10, 1)];
        assert_eq!(
            pick_with(
                &none,
                None,
                3,
                &live,
                &[HavingSex, Reading],
                rolls(0.0, 0.8)
            ),
            Some(HavingSex)
        );
    }

    #[test]
    fn a_live_prior_never_lifts_a_gate() {
        let male = PersonaTraits::default();
        let sick = [past(Sick, 2, 72)];
        for k in [0.0, 0.5, 0.99] {
            assert_eq!(
                pick_with(
                    &male,
                    None,
                    3,
                    &sick,
                    &[PeriodScare, Reading],
                    rolls(0.0, k)
                ),
                Some(Reading)
            );
        }
    }

    #[test]
    fn follow_table_is_what_the_spec_says() {
        for (prior, kind) in [
            (ExMessage, HavingSex),
            (SuddenDesire, HavingSex),
            (Sick, PeriodScare),
            (HavingSex, PregnancyScare),
            (BusinessTrip, OnTheWay),
            (BusinessTrip, Busy),
            (BusinessTrip, TempWork),
            (ShortTrip, OnTheRoad),
            (LongTrip, AdmiringScenery),
            (HometownVisit, TakingSelfie),
            (TravelingTogether, OnTheRoad),
            (TravelingTogether, AdmiringScenery),
            (TravelingTogether, TakingSelfie),
            (HometownVisit, BrosGathering),
            (HometownVisit, SisGathering),
            (Hospitalized, Reading),
            (PostSurgery, Gaming),
            (Period, Irritable),
            (Period, Unwell),
            (Breakup, Irritable),
            (InBattle, Irritable),
            (GotBumped, Unwell),
            (WorkingOut, Showering),
            (WorkingOut, Bathing),
        ] {
            assert!(follows(prior, kind), "{prior:?} -> {kind:?}");
        }
        // Spec 2026-12-04-conflict-events-by-target-design.md §4.3.
        for k in WANT_QUARREL.into_iter().chain(SCOLDED_BY) {
            assert!(follows(k, Irritable), "{k:?}");
        }
        for k in GOT_HIT_BY {
            assert!(follows(k, Unwell), "{k:?}");
        }
        for k in [ScoldedBySuperior, ScoldedByClient] {
            assert!(follows(k, WantToQuitJob), "{k:?}");
        }
        for k in WANT_QUARREL {
            assert!(follows(k, PonderingLife), "{k:?}");
        }
        for k in [ScoldedByStranger, HitStranger, HitSuperior, HitClient] {
            assert!(!follows(k, WantToQuitJob), "{k:?}");
            assert!(!follows(k, PonderingLife), "{k:?}");
        }
        for k in HIT.into_iter().chain(GOT_HIT_BY) {
            assert!(!follows(k, Irritable), "{k:?}");
        }
        for k in HIT {
            assert!(!follows(k, Unwell), "{k:?}");
        }
        assert!(!follows(Reading, HavingSex));
        assert!(!follows(HavingSex, HavingSex));
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §6: bed
    /// with the user leads to a scare as her own sex does, and ends her
    /// virginity.
    #[test]
    fn sex_together_counts_as_sex() {
        assert!(follows(HavingSexTogether, PregnancyScare));
        assert!(!follows(HavingSexTogether, HavingSex));
        assert!(!follows(AsleepTogether, PregnancyScare));
        assert_eq!(EventKind::SEX, [HavingSex, JustHaveSex, HavingSexTogether]);
    }

    /// A draw with no history for `persona`, with or without a `having_sex`
    /// row ever.
    fn pick_ever(
        persona: &PersonaTraits,
        ever_had_sex: bool,
        allowed: &[EventKind],
        r: Rolls,
    ) -> Option<EventKind> {
        draw(
            &DrawInput {
                fkk_lately: false,
                sex_on_ovulation_day: false,
                now: now(),
                month: now().month(),
                needs: None,
                intimacy_rung: 3,
                persona,
                history: &[],
                allowed,
                ever_had_sex,
                romance_compatible: false,
                cycle: CycleRows::default(),
            },
            r,
        )
        .map(|d| d.kind)
    }

    #[test]
    fn a_virgin_rarely_has_sex_until_she_has() {
        // Draw order is `ALL` order: Reading 2 then HavingSex 0.2 — 0.8 × 2.2
        // = 1.76 lands on Reading; once she has, Reading 2 then HavingSex 1 —
        // 0.8 × 3 = 2.4 lands on HavingSex.
        // `having_sex` is drawn for a sex addict only; the factor leaves it be.
        let virgin = PersonaTraits {
            is_virgin: true,
            ..addict(Some(true))
        };
        let both = [HavingSex, Reading];
        let r = rolls(0.0, 0.8);
        assert_eq!(pick_ever(&virgin, false, &both, r), Some(Reading));
        assert_eq!(pick_ever(&virgin, true, &both, r), Some(HavingSex));
        assert_eq!(
            pick_ever(&addict(Some(true)), false, &both, r),
            Some(HavingSex)
        );
    }

    #[test]
    fn a_pregnancy_scare_is_unlikely_without_sex() {
        // AnimalEncounter 3 then PregnancyScare 0.5 × 0.2 = 0.1 — 0.9 × 3.1 =
        // 2.79 lands on AnimalEncounter; with a row, 3 then 0.5 — 0.9 × 3.5 =
        // 3.15 on PregnancyScare.
        let both = [PregnancyScare, AnimalEncounter];
        let r = rolls(0.0, 0.9);
        assert_eq!(pick_ever(&female(), false, &both, r), Some(AnimalEncounter));
        assert_eq!(pick_ever(&female(), true, &both, r), Some(PregnancyScare));
    }

    #[test]
    fn homesick_steers_her_leave() {
        let trips = [HometownVisit, ShortTrip, BusinessTrip];
        let with = |homesick| PersonaTraits {
            homesick,
            ..Default::default()
        };
        let at = |p: &PersonaTraits, k| pick_ever(p, false, &trips, rolls(0.0, k));
        // Draw order is `ALL` order: BusinessTrip, ShortTrip, HometownVisit.
        // true: 3, 2/3, 3 (6 2/3) — spans [0, .45), [.45, .55), [.55, 1].
        let home = with(Some(true));
        assert_eq!(at(&home, 0.44), Some(BusinessTrip));
        assert_eq!(at(&home, 0.5), Some(ShortTrip));
        assert_eq!(at(&home, 0.6), Some(HometownVisit));
        // false: 3, 2, 1/3 (5 1/3) — spans [0, .5625), [.5625, .9375), [.9375, 1].
        let roams = with(Some(false));
        assert_eq!(at(&roams, 0.5), Some(BusinessTrip));
        assert_eq!(at(&roams, 0.8), Some(ShortTrip));
        assert_eq!(at(&roams, 0.95), Some(HometownVisit));
        // absent: 3, 2, 1 (6) — spans [0, .5), [.5, .833), [.833, 1].
        let none = with(None);
        assert_eq!(at(&none, 0.4), Some(BusinessTrip));
        assert_eq!(at(&none, 0.6), Some(ShortTrip));
        assert_eq!(at(&none, 0.9), Some(HometownVisit));
    }

    #[test]
    fn sex_addict_scales_sudden_desire() {
        let both = [SuddenDesire, Showering];
        let with = |sex_addict| PersonaTraits {
            sex_addict,
            ..Default::default()
        };
        let at = |p: &PersonaTraits, k| pick_ever(p, false, &both, rolls(0.0, k));
        // Draw order is `ALL` order: SuddenDesire, Showering.
        // true: 6, 2 (8) — spans [0, .75), [.75, 1].
        let addict = with(Some(true));
        assert_eq!(at(&addict, 0.7), Some(SuddenDesire));
        assert_eq!(at(&addict, 0.8), Some(Showering));
        // false: 2/3, 2 (8/3) — spans [0, .25), [.25, 1].
        let not = with(Some(false));
        assert_eq!(at(&not, 0.2), Some(SuddenDesire));
        assert_eq!(at(&not, 0.3), Some(Showering));
        // absent: 2, 2 (4) — spans [0, .5), [.5, 1].
        let none = with(None);
        assert_eq!(at(&none, 0.45), Some(SuddenDesire));
        assert_eq!(at(&none, 0.55), Some(Showering));
        // The rung gate holds for an addict.
        assert_eq!(
            pick_with(&addict, None, 2, &[], &[SuddenDesire], rolls(0.0, 0.0)),
            None
        );
    }

    /// An anchor 14 days and an hour ago: her ovulation day began an hour ago.
    fn ovulating_now() -> CycleRows {
        cycle_of(anchor(14 * 24 + 1))
    }

    /// Spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md Part C.
    #[test]
    fn her_ovulation_day_triples_sudden_desire() {
        let both = [SuddenDesire, Showering];
        let at = |sex_addict, rows, k| {
            let p = PersonaTraits {
                sex_addict,
                ..female()
            };
            draw_cycle(&p, rows, &[], &both, 3, rolls(0.0, k)).map(|d| d.kind)
        };
        // Draw order: SuddenDesire, Showering at 2. The roll the two part at:
        // (sex_addict, on the day, on any other).
        for (sex_addict, on_the_day, ordinary) in [
            (None, 6.0 / 8.0, 2.0 / 4.0),
            (Some(true), 18.0 / 20.0, 6.0 / 8.0),
            (Some(false), 2.0 / 4.0, (2.0 / 3.0) / (8.0 / 3.0)),
        ] {
            for (rows, parts) in [
                (ovulating_now(), on_the_day),
                // An hour before the day, and an hour after it.
                (cycle_of(anchor(14 * 24 - 1)), ordinary),
                (cycle_of(anchor(15 * 24 + 1)), ordinary),
                (CycleRows::default(), ordinary),
            ] {
                let label = format!("{sex_addict:?} {rows:?}");
                assert_eq!(
                    at(sex_addict, rows, parts - 0.01),
                    Some(SuddenDesire),
                    "{label}"
                );
                assert_eq!(
                    at(sex_addict, rows, parts + 0.01),
                    Some(Showering),
                    "{label}"
                );
            }
        }
    }

    /// A card with no period has no such day, whatever rows its instance holds.
    #[test]
    fn a_persona_with_no_period_has_no_ovulation_day() {
        let p = PersonaTraits {
            period: false,
            ..female()
        };
        let both = [SuddenDesire, Showering];
        let d = draw_cycle(&p, ovulating_now(), &[], &both, 3, rolls(0.0, 0.6)).unwrap();
        assert_eq!(d.kind, Showering);
    }

    #[test]
    fn sex_on_her_ovulation_day_triples_both_scares() {
        // In the window of `period_scare`, rung 3, sex ever: an animal at 3
        // against the scare at 0.5 times its factors.
        let parts = |scare, history: &[PastEvent], sex_on_ovulation_day, k| {
            draw(
                &DrawInput {
                    fkk_lately: false,
                    sex_on_ovulation_day,
                    now: now(),
                    month: now().month(),
                    needs: None,
                    intimacy_rung: 3,
                    persona: &female(),
                    history,
                    allowed: &[AnimalEncounter, scare],
                    ever_had_sex: true,
                    romance_compatible: false,
                    cycle: cycle_of(due_tomorrow()),
                },
                rolls(0.0, k),
            )
            .map(|d| d.kind)
        };
        let lately = [past(HavingSexTogether, 24, 1)];
        for scare in [PeriodScare, PregnancyScare] {
            // Sex yesterday is `sex_before_period_factor` to the one and a
            // live prior to the other: three times, either way.
            for (history, on_the_day, weight) in [
                (&[][..], false, 0.5),
                (&[][..], true, 1.5),
                (&lately[..], false, 1.5),
                (&lately[..], true, 4.5),
            ] {
                let at = 3.0 / (3.0 + weight);
                let label = format!("{scare:?} {on_the_day} {weight}");
                assert_eq!(
                    parts(scare, history, on_the_day, at - 0.01),
                    Some(AnimalEncounter),
                    "{label}"
                );
                assert_eq!(
                    parts(scare, history, on_the_day, at + 0.01),
                    Some(scare),
                    "{label}"
                );
            }
        }
    }

    #[test]
    fn her_ovulation_day_moves_three_kinds_only() {
        for k in EventKind::ALL {
            let (on_it, after_it) = match k {
                SuddenDesire => (PREFERENCE_FACTOR, 1.0),
                PeriodScare | PregnancyScare => (1.0, PREFERENCE_FACTOR),
                _ => (1.0, 1.0),
            };
            assert_eq!(ovulation_factor(k, true, false), on_it, "{k:?}");
            assert_eq!(ovulation_factor(k, false, true), after_it, "{k:?}");
            assert_eq!(ovulation_factor(k, false, false), 1.0, "{k:?}");
        }
    }

    fn rated(outing: NeedLevel, indulgence: NeedLevel, emotional: NeedLevel) -> Option<Needs> {
        Some(Needs {
            social: NeedLevel::Mid,
            emotional,
            outing,
            indulgence,
        })
    }

    #[test]
    fn going_out_and_going_home_are_told_mid_kinds() {
        for (k, s) in [
            (WantToGoOut, "want_to_go_out"),
            (WantToGoHome, "want_to_go_home"),
        ] {
            assert_eq!(k.as_str(), s);
            assert_eq!(EventKind::parse(s), Some(k));
            assert_eq!(k.category(), EventCategory::Mid);
            let r = rule(k);
            assert_eq!((r.weight, r.cooldown_hours), (1.0, 24), "{k:?}");
            assert_eq!(max_hours(r.lasts), 3, "{k:?}");
            assert!(!k.may_be_offline(), "{k:?}");
            assert!(is_told(k, 1, &PersonaTraits::default()), "{k:?}");
            for bg in [Hospitalized, PostSurgery, Period, LongTrip] {
                assert_eq!(
                    pick(&[past(bg, 1, 72)], &[k], rolls(0.0, 0.0)),
                    Some(k),
                    "{k:?} in {bg:?}"
                );
            }
        }
    }

    #[test]
    fn traveling_together_is_a_placed_background_she_does_not_tell() {
        let t = TravelingTogether;
        assert!(EventKind::SPECIAL.contains(&t) && !EventKind::ALL.contains(&t));
        assert_eq!(EventKind::parse("traveling_together"), Some(t));
        assert_eq!(t.category(), EventCategory::Trip);
        assert!(!t.may_be_offline());
        for rung in 1..=3 {
            assert!(!is_told(t, rung, &PersonaTraits::default()), "rung {rung}");
        }
    }

    #[test]
    fn bathing_together_is_a_placed_incident_she_does_not_tell() {
        let b = BathingTogether;
        assert!(EventKind::SPECIAL.contains(&b) && !EventKind::ALL.contains(&b));
        assert_eq!(EventKind::parse("bathing_together"), Some(b));
        assert_eq!(b.category(), EventCategory::Short);
        assert!(!b.may_be_offline());
        assert!(b.fits(Setting::Fantasy));
        assert_eq!(lasts(b, 0.5), Duration::minutes(30));
        for rung in 1..=5 {
            assert!(!is_told(b, rung, &PersonaTraits::default()), "rung {rung}");
        }
    }

    /// Spec 2026-11-20-together-actions-state-in-picture-and-genome-routes-
    /// design.md §5.
    #[test]
    fn the_together_kinds_are_placed_incidents_she_does_not_tell() {
        for (k, wire) in [
            (ShoweringTogether, "showering_together"),
            (SaunaTogether, "sauna_together"),
            // Spec 2026-11-23-twelve-together-actions-and-propose-design.md §4.
            (UsingToiletTogether, "using_toilet_together"),
            (SmokingTogether, "smoking_together"),
            (HavingSexTogether, "having_sex_together"),
            (WalkingTogether, "walking_together"),
            (SmokingWeedTogether, "smoking_weed_together"),
            (JoggingTogether, "jogging_together"),
            (YogaTogether, "yoga_together"),
            (StargazingTogether, "stargazing_together"),
            (HorseRidingTogether, "horse_riding_together"),
            (StreakingTogether, "streaking_together"),
            (DrinkingTogether, "drinking_together"),
        ] {
            assert!(
                EventKind::SPECIAL.contains(&k) && !EventKind::ALL.contains(&k),
                "{k:?}"
            );
            assert_eq!(k.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), wire);
            assert_eq!(k.category(), EventCategory::Short);
            assert_eq!(k.place(), Place::Neutral);
            assert!(k.fits(Setting::Modern) && k.fits(Setting::Fantasy), "{k:?}");
            assert!(!k.may_be_offline(), "{k:?}");
            assert!(!k.is_offline(&female()), "{k:?}");
            let r = rule(k);
            assert_eq!((r.weight, r.cooldown_hours), (0.0, 0), "{k:?}");
            for rung in 0..=5 {
                assert!(!is_told(k, rung, &PersonaTraits::default()), "rung {rung}");
            }
        }
    }

    /// Spec 2026-11-23-hot-spring-fight-challenge-bet-design.md §5.
    #[test]
    fn the_hot_spring_and_the_fight_are_placed_kinds() {
        let h = HotSpringTogether;
        assert_eq!(h.as_str(), "hot_spring_together");
        assert_eq!(h.category(), EventCategory::Short);
        assert!(h.fits(Setting::Modern) && h.fits(Setting::Fantasy));
        let f = FightingTogether;
        assert_eq!(f.as_str(), "fighting_together");
        assert_eq!(f.category(), EventCategory::Mid);
        assert!(f.fits(Setting::Fantasy) && !f.fits(Setting::Modern));
        for k in [h, f] {
            assert!(
                EventKind::SPECIAL.contains(&k) && !EventKind::ALL.contains(&k),
                "{k:?}"
            );
            assert_eq!(EventKind::parse(k.as_str()), Some(k));
            let r = rule(k);
            assert_eq!((r.weight, r.cooldown_hours), (0.0, 0), "{k:?}");
            assert_eq!(k.place(), Place::Neutral, "{k:?}");
            assert!(!k.may_be_offline() && !k.is_offline(&female()), "{k:?}");
            for rung in 0..=5 {
                assert!(
                    !is_told(k, rung, &PersonaTraits::default()),
                    "{k:?} rung {rung}"
                );
            }
        }
    }

    /// Spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-
    /// design.md §6.
    #[test]
    fn the_four_new_together_kinds_are_placed_kinds() {
        for (k, wire, category) in [
            (
                WorkingOutTogether,
                "working_out_together",
                EventCategory::Short,
            ),
            (SwimmingTogether, "swimming_together", EventCategory::Short),
            (CyclingTogether, "cycling_together", EventCategory::Short),
            (HikingTogether, "hiking_together", EventCategory::Mid),
        ] {
            assert!(
                EventKind::SPECIAL.contains(&k) && !EventKind::ALL.contains(&k),
                "{k:?}"
            );
            assert_eq!(k.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), wire);
            assert_eq!(k.category(), category, "{k:?}");
            let r = rule(k);
            assert_eq!((r.weight, r.cooldown_hours), (0.0, 0), "{k:?}");
            assert_eq!(k.place(), Place::Neutral, "{k:?}");
            assert!(!k.may_be_offline() && !k.is_offline(&female()), "{k:?}");
            assert!(!k.speaks_emotionally(), "{k:?}");
            for rung in 0..=5 {
                assert!(
                    !is_told(k, rung, &PersonaTraits::default()),
                    "{k:?} rung {rung}"
                );
            }
            assert!(k.fits(Setting::Modern), "{k:?}");
            assert_eq!(k.fits(Setting::Fantasy), k != CyclingTogether, "{k:?}");
        }
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §4: the
    /// one together kind that is `mid`, and she still answers during it.
    #[test]
    fn asleep_together_is_a_mid_kind_of_one_to_four_hours() {
        let a = AsleepTogether;
        assert!(EventKind::SPECIAL.contains(&a) && !EventKind::ALL.contains(&a));
        assert_eq!(a.as_str(), "asleep_together");
        assert_eq!(EventKind::parse("asleep_together"), Some(a));
        assert_eq!(a.category(), EventCategory::Mid);
        assert_eq!(a.place(), Place::Neutral);
        assert!(a.fits(Setting::Modern) && a.fits(Setting::Fantasy));
        assert!(!a.may_be_offline());
        assert!(!a.is_offline(&female()));
        let r = rule(a);
        assert_eq!((r.weight, r.cooldown_hours), (0.0, 0));
        assert_eq!(lasts(a, 0.0), Duration::hours(1));
        assert_eq!(lasts(a, 0.999_999), Duration::hours(4));
        assert_eq!(lasts(a, 1.0), Duration::hours(4));
        for rung in 0..=5 {
            assert!(!is_told(a, rung, &PersonaTraits::default()), "rung {rung}");
        }
    }

    #[test]
    fn on_a_date_is_a_placed_incident_she_does_not_tell() {
        let d = OnADate;
        assert!(EventKind::SPECIAL.contains(&d) && !EventKind::ALL.contains(&d));
        assert_eq!(EventKind::parse("on_a_date"), Some(OnADate));
        assert_eq!(d.as_str(), "on_a_date");
        assert_eq!(d.category(), EventCategory::Short);
        assert!(!d.may_be_offline());
        assert!(!d.is_offline(&PersonaTraits::default()));
        assert!(!d.is_offline(&female()));
        assert_eq!(d.place(), Place::Neutral);
        for rung in 1..=5 {
            assert!(!is_told(d, rung, &PersonaTraits::default()), "rung {rung}");
        }
    }

    #[test]
    fn a_trip_together_lasts_two_to_three_days() {
        assert_eq!(lasts(TravelingTogether, 0.0), Duration::hours(48));
        assert_eq!(lasts(TravelingTogether, 1.0), Duration::hours(72));
    }

    /// She is with the user, so nothing may take her out of reach.
    #[test]
    fn no_offline_kind_is_drawn_on_a_trip_together() {
        let persona = PersonaTraits::default();
        let at = |bg| {
            pick_with(
                &persona,
                None,
                3,
                &[past(bg, 1, 48)],
                &[Napping],
                rolls(0.0, 0.0),
            )
        };
        assert_eq!(
            at(ShortTrip),
            Some(Napping),
            "alone on a trip she can sleep"
        );
        assert_eq!(at(TravelingTogether), None);
    }

    /// Draw order is `ALL` order: Reading 2, WantToGoOut 1, WantToGoHome 1.
    #[test]
    fn outing_steers_going_out_and_going_home() {
        use NeedLevel::{High, Low, Mid};
        let allowed = [Reading, WantToGoOut, WantToGoHome];
        let at = |n, k| {
            pick_with(
                &PersonaTraits::default(),
                n,
                3,
                &[],
                &allowed,
                rolls(0.0, k),
            )
        };
        // 2 : 1 : 1 — 0.6 → 2.4 → out; 0.8 → 3.2 → home.
        assert_eq!(at(rated(Mid, Mid, Mid), 0.6), Some(WantToGoOut));
        assert_eq!(at(rated(Mid, Mid, Mid), 0.8), Some(WantToGoHome));
        // outing high: 2 : 3 : 1 — 0.8 → 4.8 → out.
        assert_eq!(at(rated(High, Mid, Mid), 0.8), Some(WantToGoOut));
        // outing low: 2 : 1 : 3 — 0.6 → 3.6 → home.
        assert_eq!(at(rated(Low, Mid, Mid), 0.6), Some(WantToGoHome));
    }

    #[test]
    fn the_urge_to_let_loose_sends_her_out_and_frays_her_temper() {
        use NeedLevel::{High, Mid};
        let none = PersonaTraits::default();
        // Reading 2 : WantToGoOut 1 — 0.55 → 1.65 → reading; indulgence high
        // ×2: 2 : 2 — 0.55 → 2.2 → out.
        let out = [Reading, WantToGoOut];
        let at = |n, k| pick_with(&none, n, 3, &[], &out, rolls(0.0, k));
        assert_eq!(at(rated(Mid, Mid, Mid), 0.55), Some(Reading));
        assert_eq!(at(rated(Mid, High, Mid), 0.55), Some(WantToGoOut));
        // Outing too: 2 : 6 — 0.3 → 2.4 → out; outing alone 2 : 3 — 0.3 →
        // 1.5 → reading.
        assert_eq!(at(rated(High, High, Mid), 0.3), Some(WantToGoOut));
        assert_eq!(at(rated(High, Mid, Mid), 0.3), Some(Reading));
        // Irritable 1 : Busy 2 (ALL order) — 0.4 → 1.2 → busy; ×2: 2 : 2 —
        // 0.4 → 1.6 → irritable; with emotional high ×4: 4 : 2 — 0.6 → 3.6
        // → irritable; emotional alone 2 : 2 — 0.6 → 2.4 → busy.
        let temper = [Irritable, Busy];
        let at = |n, k| pick_with(&none, n, 3, &[], &temper, rolls(0.0, k));
        assert_eq!(at(rated(Mid, Mid, Mid), 0.4), Some(Busy));
        assert_eq!(at(rated(Mid, High, Mid), 0.4), Some(Irritable));
        assert_eq!(at(rated(Mid, High, High), 0.6), Some(Irritable));
        assert_eq!(at(rated(Mid, Mid, High), 0.6), Some(Busy));
    }

    /// Spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §6: five places and eight premises,
    /// counted apart, in the card's order.
    #[test]
    fn five_places_and_eight_premises_are_kept_apart() {
        use Setting::*;
        let card = [
            Shang,
            Fantasy,
            Medieval,
            Vikings,
            Vedic,
            Renaissance,
            Unclothed,
            Artists,
            Philosophers,
            Economists,
            EternalNight,
            EternalDay,
            PoliceState,
            PenguinRule,
            Drinkers,
            Ancient,
        ];
        assert_eq!(
            Worlds::of(&card).members(),
            &[
                Shang,
                Fantasy,
                Medieval,
                Vikings,
                Vedic,
                Unclothed,
                Artists,
                Philosophers,
                Economists,
                EternalNight,
                EternalDay,
                PoliceState,
                PenguinRule,
            ]
        );
        // A sixth place does not push out a later premise.
        let w = Worlds::of(&[
            Shang,
            Fantasy,
            Medieval,
            Vikings,
            Vedic,
            Renaissance,
            NoFirearms,
        ]);
        assert!(w.contains(NoFirearms) && !w.contains(Renaissance));
        // A ninth premise does not push out a later place.
        let w = Worlds::of(&[
            Unclothed,
            Artists,
            Philosophers,
            Economists,
            EternalNight,
            EternalDay,
            PoliceState,
            PenguinRule,
            Drinkers,
            Shang,
        ]);
        assert!(w.contains(Shang) && !w.contains(Drinkers));
        // Places and premises interleave as the card writes them.
        assert_eq!(
            Worlds::of(&[Artists, Shang, Ancient]).members(),
            &[Artists, Shang, Ancient]
        );
    }

    /// §5.1: with no place among her worlds, `ancient` gives the list, then
    /// `nature`, then `modern`; a place among them decides alone.
    #[test]
    fn ancient_then_nature_then_modern_give_the_list_without_a_place() {
        use Setting::*;
        for alone in [Ancient, Nature, UncannyPowers, CrimeCity, NoToilets] {
            for k in WORLD_BOUND {
                assert_eq!(
                    k.fits(Worlds::of(&[alone])),
                    k.fits(alone),
                    "{k:?} {alone:?}"
                );
            }
        }
        assert!(
            WatchingShow.fits(Ancient) && !OnAPlane.fits(Ancient) && !TakingSelfie.fits(Ancient)
        );
        for k in WORLD_BOUND {
            assert_eq!(
                k.fits(Worlds::of(&[Ancient, Philosophers])),
                k.fits(Ancient),
                "{k:?}"
            );
            assert_eq!(
                k.fits(Worlds::of(&[Nature, Ancient])),
                k.fits(Ancient),
                "{k:?}"
            );
            assert_eq!(
                k.fits(Worlds::of(&[Nature, Artists])),
                k.fits(Nature),
                "{k:?}"
            );
            assert_eq!(
                k.fits(Worlds::of(&[Shang, Ancient])),
                k.fits(Shang),
                "{k:?}"
            );
            assert_eq!(
                k.fits(Worlds::of(&[Fantasy, Nature])),
                k.fits(Fantasy),
                "{k:?}"
            );
        }
        assert!(!OnAPlane.fits(Worlds::of(&[Fantasy, Nature])));
        // The replacement §4.1 names for `savanna` has its list.
        let savanna = Worlds::of(&[Paleolithic, Nature, NoToilets]);
        for k in WORLD_BOUND {
            assert_eq!(k.fits(savanna), k.fits(DawnOfCreation), "{k:?}");
        }
        assert!(!savanna.has_toilets());
    }

    /// §5.3: `uncanny_powers` and `crime_city` give the fight over any place,
    /// and nothing else, as `jianghu` does (spec 2026-12-31-jianghu-and-the-
    /// loyal-key-design.md §3); a world without weapons still takes it away.
    #[test]
    fn three_premises_give_the_fight() {
        use Setting::*;
        assert!(!FightingTogether.fits(Modern));
        for p in [UncannyPowers, CrimeCity, Jianghu] {
            assert!(FightingTogether.fits(p));
            assert!(FightingTogether.fits(Worlds::of(&[Modern, p])));
            assert!(FightingTogether.fits(Worlds::of(&[p, Artists])));
            assert!(!FightingTogether.fits(Worlds::of(&[Atlantis, p])));
            for k in WORLD_BOUND.into_iter().filter(|k| *k != FightingTogether) {
                assert_eq!(
                    k.fits(Worlds::of(&[Shang, p])),
                    k.fits(Shang),
                    "{k:?} {p:?}"
                );
            }
        }
    }

    /// Spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §5.4: `crime_city`, alone or among her
    /// worlds, reads a neutral or absent `risky` as `love` and an absent
    /// `loves_stealing` as `true`; what the card writes otherwise is kept.
    #[test]
    fn crime_city_reads_risky_and_loves_stealing() {
        use Setting::*;
        for w in [
            Worlds::from(CrimeCity),
            Worlds::of(&[Shang, CrimeCity]),
            Worlds::of(&[CrimeCity, Artists]),
        ] {
            assert_eq!(w.risky(Taste::Neutral), Taste::Love, "{w:?}");
            assert_eq!(w.risky(Taste::Dislike), Taste::Dislike, "{w:?}");
            assert_eq!(w.risky(Taste::Love), Taste::Love, "{w:?}");
            assert!(w.loves_stealing(None), "{w:?}");
            assert!(w.loves_stealing(Some(true)), "{w:?}");
            assert!(!w.loves_stealing(Some(false)), "{w:?}");
        }
        for s in Setting::ALL.into_iter().filter(|s| *s != CrimeCity) {
            assert_eq!(
                Worlds::from(s).risky(Taste::Neutral),
                Taste::Neutral,
                "{s:?}"
            );
            assert!(!Worlds::from(s).loves_stealing(None), "{s:?}");
        }
    }

    /// Spec 2026-12-31-jianghu-and-the-loyal-key-design.md §3: `jianghu`,
    /// alone or among her worlds, reads an absent `loyal` as `true`, keeps
    /// what the card writes, and reads no other key its own way.
    #[test]
    fn jianghu_reads_loyal() {
        use Setting::*;
        for w in [
            Worlds::from(Jianghu),
            Worlds::of(&[Ancient, Jianghu]),
            Worlds::of(&[Jianghu, Modern]),
        ] {
            assert!(w.loyal(None), "{w:?}");
            assert!(w.loyal(Some(true)), "{w:?}");
            assert!(!w.loyal(Some(false)), "{w:?}");
            assert_eq!(w.risky(Taste::Neutral), Taste::Neutral, "{w:?}");
            assert!(!w.loves_stealing(None), "{w:?}");
        }
        for s in Setting::ALL.into_iter().filter(|s| *s != Jianghu) {
            assert!(!Worlds::from(s).loyal(None), "{s:?}");
            assert!(Worlds::from(s).loyal(Some(true)), "{s:?}");
        }
    }

    /// §5.2: the nature premise over any place carries the class's effects,
    /// its steward line once.
    #[test]
    fn the_nature_premise_lives_off_the_land_over_any_place() {
        use Setting::*;
        assert!(Worlds::of(&[Medieval, Nature]).lives_off_the_land());
        assert_eq!(Worlds::of(&[Medieval, Nature]).clothing_lines().len(), 1);
        assert_eq!(
            Worlds::of(&[Seaside, Nature, Steppe])
                .clothing_lines()
                .len(),
            1
        );
        assert!(!Worlds::of(&[Medieval, Ancient]).lives_off_the_land());
    }

    /// Spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §4, §5: eighty worlds, six keys gone with
    /// no alias, `no_toilets` new, and twenty-seven premises.
    #[test]
    fn six_worlds_are_gone_and_no_toilets_is_new() {
        assert_eq!(Setting::ALL.len(), 84);
        for gone in [
            "doomsday_eve",
            "cataclysm",
            "iron_curtain",
            "literati",
            "savanna",
            "mythology",
        ] {
            assert_eq!(Setting::parse(gone), None, "{gone}");
        }
        assert_eq!(Setting::parse("no_toilets"), Some(Setting::NoToilets));
        assert!(Setting::NoToilets.is_premise());
        assert!(!Setting::NoToilets.has_toilets());
        assert_eq!(Setting::ALL.iter().filter(|s| !s.has_toilets()).count(), 1);
        assert_eq!(Setting::ALL.iter().filter(|s| s.is_premise()).count(), 27);
        for p in [
            Setting::Ancient,
            Setting::Nature,
            Setting::UncannyPowers,
            Setting::CrimeCity,
        ] {
            assert!(p.is_premise(), "{p:?}");
        }
    }

    #[test]
    fn setting_parses_every_world() {
        assert_eq!(Setting::parse("modern"), Some(Setting::Modern));
        assert_eq!(Setting::parse("fantasy"), Some(Setting::Fantasy));
        assert_eq!(Setting::parse("cyberpunk"), Some(Setting::Cyberpunk));
        assert_eq!(Setting::parse("wasteland"), Some(Setting::Wasteland));
        assert_eq!(Setting::parse("steampunk"), Some(Setting::Steampunk));
        assert_eq!(Setting::parse("digital"), Some(Setting::Digital));
        assert_eq!(
            Setting::parse("monster_trainer"),
            Some(Setting::MonsterTrainer)
        );
        assert_eq!(Setting::parse("ancient"), Some(Setting::Ancient));
        assert_eq!(Setting::parse("medieval"), Some(Setting::Medieval));
        assert_eq!(Setting::parse("renaissance"), Some(Setting::Renaissance));
        assert_eq!(
            Setting::parse("age_of_discovery"),
            Some(Setting::AgeOfDiscovery)
        );
        assert_eq!(
            Setting::parse("industrial_revolution"),
            Some(Setting::IndustrialRevolution)
        );
        for (word, world) in [
            ("mmorpg", Setting::Mmorpg),
            ("steppe", Setting::Steppe),
            ("ancient_rome", Setting::AncientRome),
            ("ancient_greece", Setting::AncientGreece),
            ("ancient_egypt", Setting::AncientEgypt),
            ("paleolithic", Setting::Paleolithic),
            ("shang", Setting::Shang),
            ("space", Setting::Space),
            ("communist_utopia", Setting::CommunistUtopia),
            ("dream", Setting::Dream),
            ("wartime_spy", Setting::WartimeSpy),
            ("unclothed", Setting::Unclothed),
            ("battle_maidens", Setting::BattleMaidens),
            ("wizard_school", Setting::WizardSchool),
            ("technocracy", Setting::Technocracy),
            ("upheaval", Setting::Upheaval),
            ("rebuilding", Setting::Rebuilding),
            ("alien_arrival", Setting::AlienArrival),
            ("dawn_of_creation", Setting::DawnOfCreation),
            ("drowned_world", Setting::DrownedWorld),
            ("uncanny_powers", Setting::UncannyPowers),
            ("artists", Setting::Artists),
            ("philosophers", Setting::Philosophers),
            ("economists", Setting::Economists),
            ("dark_age", Setting::DarkAge),
            ("eternal_night", Setting::EternalNight),
            ("eternal_day", Setting::EternalDay),
            ("frozen", Setting::Frozen),
            ("rainforest", Setting::Rainforest),
            ("harmony", Setting::Harmony),
            ("outbreak", Setting::Outbreak),
            ("survival_crisis", Setting::SurvivalCrisis),
            ("body_cult", Setting::BodyCult),
            ("last_train", Setting::LastTrain),
            ("boom_years", Setting::BoomYears),
            ("arabian_nights", Setting::ArabianNights),
            ("great_depression", Setting::GreatDepression),
            ("crime_city", Setting::CrimeCity),
            ("beastfolk_town", Setting::BeastfolkTown),
            ("ninja_village", Setting::NinjaVillage),
            ("fairy_tale", Setting::FairyTale),
            ("vikings", Setting::Vikings),
            ("vedic", Setting::Vedic),
            ("mesopotamia", Setting::Mesopotamia),
            ("dinosaur_age", Setting::DinosaurAge),
            ("atlantis", Setting::Atlantis),
            ("slave_feudal", Setting::SlaveFeudal),
            ("silk_road", Setting::SilkRoad),
            ("mesoamerica", Setting::Mesoamerica),
            ("land_of_the_dead", Setting::LandOfTheDead),
            ("atompunk", Setting::Atompunk),
            ("deep_space", Setting::DeepSpace),
            ("mecha_war", Setting::MechaWar),
            ("nature", Setting::Nature),
            ("seaside", Setting::Seaside),
            ("remote_island", Setting::RemoteIsland),
            ("wild_west", Setting::WildWest),
            ("police_state", Setting::PoliceState),
            ("penguin_rule", Setting::PenguinRule),
            ("time_currency", Setting::TimeCurrency),
            ("drinkers", Setting::Drinkers),
            ("eros_first", Setting::ErosFirst),
            ("no_underwear", Setting::NoUnderwear),
            ("no_outerwear", Setting::NoOuterwear),
            ("leaf_clothes", Setting::LeafClothes),
            ("no_firearms", Setting::NoFirearms),
            ("always_raining", Setting::AlwaysRaining),
            ("no_toilets", Setting::NoToilets),
            ("undersea", Setting::Undersea),
            ("no_contraception", Setting::NoContraception),
            ("jianghu", Setting::Jianghu),
            ("video_game", Setting::VideoGame),
        ] {
            assert_eq!(Setting::parse(word), Some(world), "{word}");
            assert!(Setting::ALL.contains(&world), "{word}");
        }
        assert_eq!(Setting::ALL.len(), 84);
        for (i, s) in Setting::ALL.into_iter().enumerate() {
            assert!(!Setting::ALL[..i].contains(&s), "{s:?} listed twice");
        }
        for other in [
            "outer_space",
            "Cyberpunk",
            "steam-punk",
            " digital",
            "monster-trainer",
            "pokemon",
            "Medieval",
            "industrial",
            "maplestory",
            "race_car",
            "rome",
            "egypt",
            "",
        ] {
            assert_eq!(Setting::parse(other), None, "{other:?}");
        }
        assert_eq!(Setting::default(), Setting::Modern);
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §3.3, §3.4: a released
    /// key that went is an unknown key, with no alias, and so is every world
    /// asked for and not added; a card that writes one lives in `modern`.
    #[test]
    fn a_key_that_went_or_never_came_does_not_parse() {
        let went = [
            "hellenistic",
            "racing",
            "high_fantasy",
            "agrarian",
            "uploaded",
            "scientists",
            "harmony_ru",
            "harmony_dao",
            "harmony_fo",
            "card_duelists",
            "anime",
            "cooking_duels",
            "ai_rule",
            "simulation",
            // Spec 2026-12-11-ask-wear-accessory-four-worlds-removed-and-card-
            // v1-7-1-design.md §5.
            "edo",
            "great_leap",
            "late_qing",
            "war_torn",
        ];
        assert_eq!(went.len(), 18);
        let never_added = [
            "poland",
            "baltic",
            "hawaii",
            "kazakhstan",
            "mongolia",
            "caucasus",
            "berlin",
            "scotland",
            "java",
            "mexico",
            "macau",
            "portugal",
            "interwar_vienna",
            "balkan_powder_keg",
            "victorian_hong_kong",
            "minguo",
            "holy_roman_empire",
            "feudal_wars",
            "babylon",
            "dutch_east_india",
            "pirates",
            "matriarchal_tribe",
            "superheroes",
            "galactic_war",
            "twisted_fairy_tale",
            "manga_artists",
            "mathematics_supreme",
            "alien_visitor",
            "global_village",
            "analog_era",
            "fengshen",
            "iga",
            "aztec",
            "fortress_city",
            "starship_explorers",
            "moon",
            "koga",
            "maya",
            "vedic_india",
            "surveillance_state",
            "doll_land",
            "social_experiment",
            "gatherers",
            "zen",
            "madness",
            "speechless",
            "no_cameras",
            "no_computers",
            "all_women",
            "all_men",
            "everyone_armed",
            "foul_mouthed",
            "sweet_talk",
        ];
        for key in went.into_iter().chain(never_added) {
            assert_eq!(Setting::parse(key), None, "{key}");
            let card = serde_json::json!(key);
            assert_eq!(Worlds::from_card(Some(&card)), None, "{key}");
            // Beside a world that stayed it is dropped, as any unknown key is.
            let beside = serde_json::json!(["shang", key]);
            assert_eq!(
                Worlds::from_card(Some(&beside)),
                Some(Setting::Shang.into()),
                "{key}"
            );
        }
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §7.3, row for row: `x` fits,
    /// `.` does not. Columns, in [`FIT_COLUMNS`] order.
    #[rustfmt::skip]
    const FIT_TABLE: [(EventKind, &str); 28] = [
        (PoliceEncounter, "x.xxx....x......x.xxx.x."),
        (Showering, "x.xxx....x.xxx.xxxxxx.x."),
        (TakingSelfie, "x..xx...........xxx.x.x."),
        (Gaming, "x..xx...........xxx.x.x."),
        (WatchingShow, "x.xxxxxxxxxxxx.xxxxxx.x."),
        (BusinessTrip, "x.xxx..xxx.xxx..xxxxx.x."),
        (Hospitalized, "x.x.x....x......xxxxx.x."),
        (PostSurgery, "x.x.x....x......xxxxx.x."),
        (TempWork, "x.xxx..xxx.xxx..xxxxx.x."),
        (WantToQuitJob, "x.xxx..xxx.xxx..x.xxx.x."),
        (OnACruise, "x.x.x....x......xxxxx.x."),
        (OnABus, "x...x...........xxxxx.x."),
        (OnATaxi, "x...x...........xxxxx.x."),
        (OnATrain, "x.xxx....x......xxxxx.x."),
        (OnAPlane, "x...............xxxxx.x."),
        (Driving, "xx.xx...........xxxxx.x."),
        (SawBag, "x.x.x..xxxxxxx..x.xxx.x."),
        (SawClothes, "x.x.x..xxxxxxx..x.xx..x."),
        (OutShopping, "x.x.x..xxxxxxx..x.xxx.x."),
        (AdmiringArt, "x.x.x..xxx.xxx..xxxxx.x."),
        (CyclingTogether, "xxx.x....x......xxxxx.x."),
        (DiscoTogether, "x..xx...........xxx.x.x."),
        (HouseViewingTogether, "x.x.x..xxx.xxx..x.xxx.x."),
        (OnHighSpeedRailTogether, "x..xx...........xxx.x.x."),
        (OnTheRoad, ".x..xxxxx.xxxxxx..x..x.x"),
        (OnACarriage, "..x..xxxxxxxxx.x..x..x.x"),
        (FightingTogether, "xx.xxxxxx.xxxxxxx.xx.x.x"),
        // Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
        // thunder-design.md §4.3.
        (CarBuyingTogether, "xxxxx....x......x.xxx.x."),
    ];

    const FIT_COLUMNS: [Setting; 24] = [
        Setting::Cyberpunk,
        Setting::Wasteland,
        Setting::Steampunk,
        Setting::Digital,
        Setting::MonsterTrainer,
        Setting::Ancient,
        Setting::Medieval,
        Setting::Renaissance,
        Setting::AgeOfDiscovery,
        Setting::IndustrialRevolution,
        Setting::Mmorpg,
        Setting::AncientRome,
        Setting::AncientGreece,
        Setting::AncientEgypt,
        Setting::Paleolithic,
        Setting::Shang,
        Setting::Space,
        Setting::CommunistUtopia,
        Setting::Dream,
        Setting::WartimeSpy,
        Setting::Unclothed,
        Setting::BattleMaidens,
        Setting::Modern,
        Setting::Fantasy,
    ];

    #[test]
    fn the_fit_table() {
        for (kind, row) in FIT_TABLE {
            assert_eq!(row.len(), FIT_COLUMNS.len(), "{kind:?}");
            for (setting, cell) in FIT_COLUMNS.into_iter().zip(row.chars()) {
                assert_eq!(kind.fits(setting), cell == 'x', "{kind:?} in {setting:?}");
            }
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-
    /// card-v1-6-2-worlds-design.md §6.1, world for world: the bound kinds
    /// each has, in the row order of [`FIT_TABLE`]; `x` has it, `.` does not.
    #[rustfmt::skip]
    const WORLD_ROWS: [(Setting, &str); 22] = [
        (Setting::WizardSchool, ".x..x........x..xxx.....xxx."),
        (Setting::Technocracy, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::Upheaval, "xx..xxxxxxxxxxxxxxxxx.x..x.x"),
        (Setting::Rebuilding, "xx..xxxxxxxxxxxxxxxxx.x....x"),
        (Setting::AlienArrival, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::DawnOfCreation, "........................x.x."),
        (Setting::DrownedWorld, "..........x...............x."),
        (Setting::UncannyPowers, "xxxxxxxxxxxxxxxxxxxxxxxx..xx"),
        (Setting::Artists, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::Philosophers, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::Economists, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::DarkAge, "........................xxx."),
        (Setting::EternalNight, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::EternalDay, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::Frozen, "...............x....x...x.xx"),
        (Setting::Rainforest, "........................x.x."),
        (Setting::Outbreak, "xxxxxxxxxxxxxxxxxxxxxxxx..xx"),
        (Setting::SurvivalCrisis, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::BodyCult, ".x..xx..xx......xxxx..x.xxx."),
        (Setting::LastTrain, "xx..x.xxxx...x............x."),
        (Setting::BoomYears, "xx.xxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::ArabianNights, ".x..xx..xx......xxxx..x.xxx."),
    ];

    #[test]
    fn the_v1_6_2_worlds_have_their_bound_kinds() {
        for (setting, row) in WORLD_ROWS {
            assert_eq!(row.len(), FIT_TABLE.len(), "{setting:?}");
            for ((kind, _), cell) in FIT_TABLE.into_iter().zip(row.chars()) {
                assert_eq!(kind.fits(setting), cell == 'x', "{kind:?} in {setting:?}");
            }
        }
        // With the twenty-four of `FIT_COLUMNS` and the thirty-eight of
        // `MORE_WORLD_ROWS`, every world there is.
        for s in Setting::ALL {
            assert_eq!(
                FIT_COLUMNS.contains(&s),
                !WORLD_ROWS
                    .iter()
                    .chain(&MORE_WORLD_ROWS)
                    .any(|(w, _)| *w == s),
                "{s:?}"
            );
        }
    }

    /// §6.1: the drowned world keeps the cruise alone of its class's base and
    /// fights; the train keeps what a train can hold, and fights.
    #[test]
    fn the_drowned_world_and_the_last_train_have_short_lists() {
        let bound = |s: Setting| -> Vec<EventKind> {
            FIT_TABLE
                .into_iter()
                .map(|(k, _)| k)
                .filter(|k| k.fits(s))
                .collect()
        };
        assert_eq!(bound(Setting::DrownedWorld), [OnACruise, FightingTogether]);
        assert_eq!(
            bound(Setting::LastTrain),
            [
                PoliceEncounter,
                Showering,
                WatchingShow,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnATrain,
                FightingTogether,
            ]
        );
    }

    /// §6.1: the worlds whose list is another world's.
    #[test]
    fn some_v1_6_2_worlds_copy_a_column() {
        use Setting as S;
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            for (copy, source) in [
                (S::BodyCult, S::AncientRome),
                (S::ArabianNights, S::AncientRome),
                (S::Frozen, S::Wasteland),
                (S::DawnOfCreation, S::Paleolithic),
                (S::Rainforest, S::Paleolithic),
                (S::Harmony, S::Ancient),
                (S::DarkAge, S::Fantasy),
                (S::Technocracy, S::Modern),
                (S::AlienArrival, S::Modern),
                (S::Artists, S::Modern),
                (S::Philosophers, S::Modern),
                (S::Economists, S::Modern),
                (S::EternalNight, S::Modern),
                (S::EternalDay, S::Modern),
                (S::SurvivalCrisis, S::Modern),
            ] {
                assert_eq!(k.fits(copy), k.fits(source), "{k:?} {copy:?}");
            }
        }
    }

    /// Spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §5.5: `no_toilets` has no toilets, so
    /// `using_toilet` is never drawn there; every other world draws it. The
    /// kind is bound to no world.
    #[test]
    fn only_no_toilets_has_no_toilets() {
        for setting in Setting::ALL {
            assert_eq!(
                setting.has_toilets(),
                setting != Setting::NoToilets,
                "{setting:?}"
            );
            let p = PersonaTraits {
                setting: setting.into(),
                ..Default::default()
            };
            for rung in 0..=3 {
                assert_eq!(
                    pick_with(&p, None, rung, &[], &[UsingToilet], rolls(0.0, 0.0)),
                    (setting != Setting::NoToilets).then_some(UsingToilet),
                    "{setting:?} rung {rung}"
                );
            }
            assert!(UsingToilet.fits(setting), "{setting:?}");
            assert!(UsingToiletTogether.fits(setting), "{setting:?}");
        }
        // A persona without toilets still draws any other short kind.
        let no_toilets = PersonaTraits {
            setting: Setting::NoToilets.into(),
            ..Default::default()
        };
        assert_eq!(
            pick_with(&no_toilets, None, 3, &[], &[Bathing], rolls(0.0, 0.0)),
            Some(Bathing)
        );
    }

    /// §6.2: in `outbreak` an absent `hygienic` reads `true` and what the
    /// card writes is kept; every other world reads the card as it is.
    #[test]
    fn outbreak_reads_an_absent_hygienic_as_true() {
        assert_eq!(Setting::Outbreak.hygienic(None), Some(true));
        assert_eq!(Setting::Outbreak.hygienic(Some(true)), Some(true));
        assert_eq!(Setting::Outbreak.hygienic(Some(false)), Some(false));
        for s in Setting::ALL {
            if s == Setting::Outbreak {
                continue;
            }
            for card in [None, Some(true), Some(false)] {
                assert_eq!(s.hygienic(card), card, "{s:?} {card:?}");
            }
        }
    }

    /// §6.2: in `boom_years` `loves_money` reads `true` unless the card
    /// writes `false`; every other world reads `true` only for a `true`.
    #[test]
    fn boom_years_reads_loves_money_unless_the_card_says_no() {
        assert!(Setting::BoomYears.loves_money(None));
        assert!(Setting::BoomYears.loves_money(Some(true)));
        assert!(!Setting::BoomYears.loves_money(Some(false)));
        for s in Setting::ALL {
            if s == Setting::BoomYears {
                continue;
            }
            assert!(!s.loves_money(None), "{s:?}");
            assert!(s.loves_money(Some(true)), "{s:?}");
            assert!(!s.loves_money(Some(false)), "{s:?}");
        }
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §3 and §4.2, world for
    /// world: the bound kinds each has alone, in the row order of
    /// [`FIT_TABLE`]; `x` has it, `.` does not. `steppe`, now of the nature
    /// class, and `harmony`; then the new places by class (modern, fantasy,
    /// scifi, nature) and the new premises, which read `modern`'s list.
    #[rustfmt::skip]
    const MORE_WORLD_ROWS: [(Setting, &str); 38] = [
        (Setting::Steppe, "xxxxxxxxxxxxxxxxxxx.x...xx.x"),
        (Setting::Harmony, "....x...................xxx."),
        (Setting::GreatDepression, "xx..xxxxxxxxxxxxxxxxx.x..x.x"),
        (Setting::CrimeCity, "xxxxxxxxxxxxxxxxxxxxxxxx..xx"),
        (Setting::BeastfolkTown, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::NinjaVillage, "........................xxx."),
        (Setting::FairyTale, "....x...................xxx."),
        (Setting::Vikings, "........................xxx."),
        (Setting::Vedic, "....x...................xxx."),
        (Setting::Mesopotamia, ".x..xx..xx......xxxx..x.xxx."),
        (Setting::DinosaurAge, "........................x.x."),
        (Setting::Atlantis, ".x..xx..xx......xxxx..x.xx.."),
        (Setting::SlaveFeudal, "....x...................xxx."),
        (Setting::SilkRoad, "....xx..xx......xxxx..x.xxx."),
        (Setting::Mesoamerica, "....x...................xxx."),
        (Setting::LandOfTheDead, "....x...................xxx."),
        (Setting::Atompunk, "xx..xxxxxxx..x..xxxxx.x..x.x"),
        (Setting::DeepSpace, "xxxxxxxxxxxxxxxxxxxxxxxx..xx"),
        (Setting::MechaWar, "xxxxxxxxxxxxxxxxxxxxxxxx..xx"),
        (Setting::Nature, "xxxxxxxxxxxxxxxxxxx.x...xx.x"),
        (Setting::Seaside, "xxxxxxxxxxxxxxxxxxx.x...xx.x"),
        (Setting::RemoteIsland, "xxxxx.xxxxxxx..xxxx.x...x..x"),
        (Setting::WildWest, "xx..xxxxxxx..x..xxx.x...xxxx"),
        (Setting::PoliceState, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::PenguinRule, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::TimeCurrency, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::Drinkers, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::ErosFirst, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::NoUnderwear, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::NoOuterwear, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::LeafClothes, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::NoFirearms, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::AlwaysRaining, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::NoToilets, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        // Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
        // windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §7:
        // a premise, and a place with `cyberpunk`'s list.
        (Setting::Undersea, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        (Setting::VideoGame, "xxxxxxxxxxxxxxxxxxxxxxxx..xx"),
        // Spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-
        // no-contraception-design.md §5.6: a premise that rules nothing out.
        (Setting::NoContraception, "xxxxxxxxxxxxxxxxxxxxxxxx...x"),
        // Spec 2026-12-31-jianghu-and-the-loyal-key-
        // design.md §3: `crime_city`'s list.
        (Setting::Jianghu, "xxxxxxxxxxxxxxxxxxxxxxxx..xx"),
    ];

    #[test]
    fn the_new_and_the_moved_worlds_have_their_bound_kinds() {
        for (setting, row) in MORE_WORLD_ROWS {
            assert_eq!(row.len(), FIT_TABLE.len(), "{setting:?}");
            for ((kind, _), cell) in FIT_TABLE.into_iter().zip(row.chars()) {
                assert_eq!(kind.fits(setting), cell == 'x', "{kind:?} in {setting:?}");
                assert_eq!(
                    kind.fits(Worlds::of(&[setting])),
                    cell == 'x',
                    "{kind:?} in {setting:?}"
                );
            }
        }
        assert_eq!(Setting::ALL.len(), 84);
        for (i, (s, _)) in MORE_WORLD_ROWS.into_iter().enumerate() {
            assert!(
                !MORE_WORLD_ROWS[..i].iter().any(|(w, _)| *w == s),
                "{s:?} twice"
            );
        }
        // Every one of them has clothes, every one but `no_toilets` has
        // toilets, and the kinds bound to no world fit each.
        for (s, _) in MORE_WORLD_ROWS {
            assert!(s.has_clothes(), "{s:?}");
            assert_eq!(s.has_toilets(), s != Setting::NoToilets, "{s:?}");
            for k in [
                Strip,
                Streaking,
                ChangingClothes,
                UsingToilet,
                Raining,
                Reading,
                FlashOfInspiration,
                Creating,
                HuntingTogether,
                SparringTogether,
            ] {
                assert!(k.fits(s), "{k:?} in {s:?}");
            }
        }
    }

    /// §4.1, §4.2: the nature class's base is `modern`'s without the disco,
    /// the high-speed rail, the gallery and the house viewing, and with the
    /// road on foot and the carriage; its seven worlds each have their list,
    /// `drowned_world` and `frozen` the ones they had in the scifi class.
    #[test]
    fn the_nature_class_and_its_seven_worlds() {
        let bound = |s: Setting| -> Vec<EventKind> {
            FIT_TABLE
                .into_iter()
                .map(|(k, _)| k)
                .filter(|k| k.fits(s))
                .collect()
        };
        let base = vec![
            PoliceEncounter,
            Showering,
            TakingSelfie,
            Gaming,
            WatchingShow,
            BusinessTrip,
            Hospitalized,
            PostSurgery,
            TempWork,
            WantToQuitJob,
            OnACruise,
            OnABus,
            OnATaxi,
            OnATrain,
            OnAPlane,
            Driving,
            SawBag,
            SawClothes,
            OutShopping,
            CyclingTogether,
            OnTheRoad,
            OnACarriage,
            CarBuyingTogether,
        ];
        let modern = bound(Setting::Modern);
        for (k, _) in FIT_TABLE {
            let want = match k {
                DiscoTogether | OnHighSpeedRailTogether | AdmiringArt | HouseViewingTogether => {
                    false
                }
                OnTheRoad | OnACarriage => true,
                k => modern.contains(&k),
            };
            assert_eq!(base.contains(&k), want, "{k:?}");
            assert_eq!(WorldClass::Nature.base().contains(&k), want, "{k:?}");
        }
        for s in [Setting::Nature, Setting::Steppe, Setting::Seaside] {
            assert_eq!(bound(s), base, "{s:?}");
        }
        assert_eq!(
            bound(Setting::RemoteIsland),
            [
                PoliceEncounter,
                Showering,
                TakingSelfie,
                Gaming,
                WatchingShow,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnACruise,
                OnABus,
                OnATaxi,
                Driving,
                SawBag,
                SawClothes,
                OutShopping,
                CyclingTogether,
                OnTheRoad,
                CarBuyingTogether,
            ]
        );
        assert_eq!(
            bound(Setting::WildWest),
            [
                PoliceEncounter,
                Showering,
                WatchingShow,
                BusinessTrip,
                Hospitalized,
                PostSurgery,
                TempWork,
                WantToQuitJob,
                OnACruise,
                OnATrain,
                SawBag,
                SawClothes,
                OutShopping,
                CyclingTogether,
                OnTheRoad,
                OnACarriage,
                FightingTogether,
                CarBuyingTogether,
            ]
        );
        assert_eq!(bound(Setting::DrownedWorld), [OnACruise, FightingTogether]);
        assert_eq!(
            bound(Setting::Frozen),
            [
                Driving,
                CyclingTogether,
                OnTheRoad,
                FightingTogether,
                CarBuyingTogether,
            ]
        );
        let nature = [
            Setting::Nature,
            Setting::Steppe,
            Setting::Seaside,
            Setting::RemoteIsland,
            Setting::WildWest,
            Setting::DrownedWorld,
            Setting::Frozen,
        ];
        for s in Setting::ALL {
            assert_eq!(
                s.class() == WorldClass::Nature,
                nature.contains(&s),
                "{s:?}"
            );
        }
        // `nature` is a premise of the class; the six others are places.
        assert!(Setting::Nature.is_premise());
        for s in nature {
            assert_eq!(s.is_premise(), s == Setting::Nature, "{s:?}");
            assert!(s.has_clothes() && s.has_toilets(), "{s:?}");
            assert!(s.has_weapons() && s.has_firearms(), "{s:?}");
        }
        // A world before industry stays in the fantasy class.
        for s in [
            Setting::Rainforest,
            Setting::Paleolithic,
            Setting::DawnOfCreation,
            Setting::Vikings,
            Setting::DinosaurAge,
        ] {
            assert_eq!(s.class(), WorldClass::Fantasy, "{s:?}");
        }
        // Among several worlds a nature place gives what it has, as any
        // place does, and is found by its class.
        let village = Worlds::of(&[Setting::Fantasy, Setting::Seaside, Setting::Drinkers]);
        assert!(OnAPlane.fits(village) && FightingTogether.fits(village));
        assert!(!DiscoTogether.fits(village) && !AdmiringArt.fits(village));
        let of_nature = |w: Worlds| w.members().iter().any(|s| s.class() == WorldClass::Nature);
        assert!(of_nature(village) && of_nature(Setting::Seaside.into()));
        assert!(!of_nature(Worlds::of(&[
            Setting::Fantasy,
            Setting::Drinkers
        ])));
    }

    /// The twenty-seven premises (§3.2; spec 2026-12-12-worlds-into-premises-
    /// eight-premises-card-v1-7-2-and-event-cue-absence-design.md §5).
    const PREMISES: [Setting; 27] = [
        Setting::Unclothed,
        Setting::Technocracy,
        Setting::AlienArrival,
        Setting::Artists,
        Setting::Philosophers,
        Setting::Economists,
        Setting::EternalNight,
        Setting::EternalDay,
        Setting::SurvivalCrisis,
        Setting::PoliceState,
        Setting::PenguinRule,
        Setting::TimeCurrency,
        Setting::Drinkers,
        Setting::ErosFirst,
        Setting::NoUnderwear,
        Setting::NoOuterwear,
        Setting::LeafClothes,
        Setting::NoFirearms,
        Setting::AlwaysRaining,
        Setting::Ancient,
        Setting::Nature,
        Setting::UncannyPowers,
        Setting::CrimeCity,
        Setting::NoToilets,
        Setting::Undersea,
        Setting::NoContraception,
        Setting::Jianghu,
    ];

    /// The premises that bring no list of their own: every premise but the
    /// four that were places before v3.0.2 (§5.1, §5.3) and `jianghu`, which
    /// brings the fight.
    const LISTLESS: [Setting; 22] = [
        Setting::Unclothed,
        Setting::Technocracy,
        Setting::AlienArrival,
        Setting::Artists,
        Setting::Philosophers,
        Setting::Economists,
        Setting::EternalNight,
        Setting::EternalDay,
        Setting::SurvivalCrisis,
        Setting::PoliceState,
        Setting::PenguinRule,
        Setting::TimeCurrency,
        Setting::Drinkers,
        Setting::ErosFirst,
        Setting::NoUnderwear,
        Setting::NoOuterwear,
        Setting::LeafClothes,
        Setting::NoFirearms,
        Setting::AlwaysRaining,
        Setting::NoToilets,
        Setting::Undersea,
        Setting::NoContraception,
    ];

    /// §3.2: a listless premise alone reads `modern`'s list, and laid over a
    /// place it brings none of it; fifty-seven of the eighty-four worlds are
    /// places.
    #[test]
    fn a_premise_brings_no_list() {
        for s in Setting::ALL {
            assert_eq!(s.is_premise(), PREMISES.contains(&s), "{s:?}");
        }
        assert_eq!(Setting::ALL.len() - PREMISES.len(), 57);
        for premise in LISTLESS {
            assert_eq!(premise.class(), WorldClass::Modern, "{premise:?}");
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                let bare = premise == Setting::Unclothed && CLOTHES_KINDS.contains(&k);
                let modern = k.fits(Setting::Modern) && !bare;
                assert_eq!(k.fits(premise), modern, "{k:?} in {premise:?}");
                // Over a place it adds nothing: `shang` has no plane and no
                // selfie of its own.
                for over in [
                    Worlds::of(&[Setting::Shang, premise]),
                    Worlds::of(&[premise, Setting::Shang]),
                ] {
                    assert_eq!(
                        k.fits(over),
                        k.fits(Setting::Shang) && !bare,
                        "{k:?} in {over:?}"
                    );
                }
                // With another premise and no place, `modern`'s list.
                let two = Worlds::of(&[premise, Setting::EternalNight]);
                assert_eq!(k.fits(two), modern, "{k:?} in {two:?}");
            }
        }
        for premise in [Setting::PoliceState, Setting::AlienArrival] {
            assert!(OnAPlane.fits(premise) && TakingSelfie.fits(premise));
            let court = Worlds::of(&[Setting::Shang, premise]);
            assert!(!OnAPlane.fits(court) && !TakingSelfie.fits(court));
        }
    }

    /// Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §7:
    /// under the sea there is no weather and no sea to go and see, beside a
    /// place too; every other world draws them as before. `video_game` has
    /// the list `cyberpunk` has.
    #[test]
    fn undersea_has_no_weather_and_video_game_reads_as_cyberpunk() {
        let draws = |worlds: Worlds, k: EventKind| {
            let p = PersonaTraits {
                setting: worlds,
                ..Default::default()
            };
            // January, so that snow can fall.
            draw_in_month(1, &p, &[], &[k], rolls(0.0, 0.0)) == Some(k)
        };
        let dry = [Raining, Snowing, WantToSeeSea];
        for worlds in [
            Worlds::of(&[Setting::Undersea]),
            Worlds::of(&[Setting::Atlantis, Setting::Undersea]),
            Worlds::of(&[Setting::Undersea, Setting::Fantasy, Setting::Drinkers]),
        ] {
            for k in dry {
                assert!(!draws(worlds, k), "{k:?} in {worlds:?}");
                for rung in 0..=4 {
                    let p = PersonaTraits {
                        setting: worlds,
                        ..Default::default()
                    };
                    assert!(!passes_gate(k, rung, &p, true), "{k:?} in {worlds:?}");
                    assert!(!passes_gate(Thundering, rung, &p, true), "{worlds:?}");
                }
            }
            // Every other short kind is still drawn.
            assert!(draws(worlds, Bathing), "{worlds:?}");
            assert!(draws(worlds, WantToSwim), "{worlds:?}");
        }
        for s in Setting::ALL {
            if s == Setting::Undersea {
                continue;
            }
            for k in dry {
                // It never snows where the rain never stops.
                let snowless = s == Setting::AlwaysRaining && k == Snowing;
                assert_eq!(draws(s.into(), k), !snowless, "{k:?} in {s:?}");
            }
        }
        assert!(Setting::Undersea.is_premise());
        assert_eq!(Setting::Undersea.class(), WorldClass::Modern);
        assert!(!Setting::VideoGame.is_premise());
        assert_eq!(Setting::VideoGame.class(), WorldClass::Cyber);
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert_eq!(
                k.fits(Setting::VideoGame),
                k.fits(Setting::Cyberpunk),
                "{k:?}"
            );
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §2.1; spec 2026-12-10-one-pass-over-the-worlds-the-
    /// nature-class-world-rules-four-give-items-and-two-life-events-design.md
    /// §3, §4.2. A premise is of the modern class, whose list it reads alone.
    #[test]
    fn each_world_has_its_class() {
        use Setting as S;
        let classes = [
            (
                WorldClass::Modern,
                &[
                    S::Modern,
                    S::MonsterTrainer,
                    S::IndustrialRevolution,
                    S::CommunistUtopia,
                    S::Dream,
                    S::WartimeSpy,
                    S::Unclothed,
                    S::Technocracy,
                    S::Upheaval,
                    S::Rebuilding,
                    S::AlienArrival,
                    S::UncannyPowers,
                    S::Artists,
                    S::Philosophers,
                    S::Economists,
                    S::EternalNight,
                    S::EternalDay,
                    S::Outbreak,
                    S::SurvivalCrisis,
                    S::BoomYears,
                    S::GreatDepression,
                    S::CrimeCity,
                    S::BeastfolkTown,
                    S::PoliceState,
                    S::PenguinRule,
                    S::TimeCurrency,
                    S::Drinkers,
                    S::ErosFirst,
                    S::NoUnderwear,
                    S::NoOuterwear,
                    S::LeafClothes,
                    S::NoFirearms,
                    S::AlwaysRaining,
                    S::NoToilets,
                    S::Undersea,
                    S::NoContraception,
                    S::Jianghu,
                ][..],
            ),
            (
                WorldClass::Fantasy,
                &[
                    S::Fantasy,
                    S::Ancient,
                    S::Medieval,
                    S::Renaissance,
                    S::AgeOfDiscovery,
                    S::Mmorpg,
                    S::AncientRome,
                    S::AncientGreece,
                    S::AncientEgypt,
                    S::Paleolithic,
                    S::Shang,
                    S::BattleMaidens,
                    S::WizardSchool,
                    S::DawnOfCreation,
                    S::DarkAge,
                    S::Rainforest,
                    S::Harmony,
                    S::BodyCult,
                    S::ArabianNights,
                    S::NinjaVillage,
                    S::FairyTale,
                    S::Vikings,
                    S::Vedic,
                    S::Mesopotamia,
                    S::DinosaurAge,
                    S::Atlantis,
                    S::SlaveFeudal,
                    S::SilkRoad,
                    S::Mesoamerica,
                    S::LandOfTheDead,
                ][..],
            ),
            (
                WorldClass::Scifi,
                &[
                    S::Wasteland,
                    S::Steampunk,
                    S::Space,
                    S::LastTrain,
                    S::Atompunk,
                    S::DeepSpace,
                    S::MechaWar,
                ][..],
            ),
            (
                WorldClass::Cyber,
                &[S::Cyberpunk, S::Digital, S::VideoGame][..],
            ),
            (
                WorldClass::Nature,
                &[
                    S::Steppe,
                    S::DrownedWorld,
                    S::Frozen,
                    S::Nature,
                    S::Seaside,
                    S::RemoteIsland,
                    S::WildWest,
                ][..],
            ),
        ];
        let mut seen = Vec::new();
        for (class, worlds) in classes {
            for s in worlds {
                assert_eq!(s.class(), class, "{s:?}");
                assert!(!seen.contains(s), "{s:?} twice");
                seen.push(*s);
            }
        }
        assert_eq!(seen.len(), Setting::ALL.len());
        assert_eq!(Setting::default().class(), WorldClass::Modern);
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §4.3: a car is bought in every world of the modern,
    /// scifi and cyber classes but `communist_utopia`, and in no fantasy one.
    /// Nor in `drowned_world` and `last_train`, which remove it (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-
    /// v1-6-2-worlds-design.md §6.1).
    #[test]
    fn every_world_class_but_fantasy_buys_cars() {
        for s in Setting::ALL {
            assert_eq!(
                CarBuyingTogether.fits(s),
                s.class() != WorldClass::Fantasy
                    && !matches!(
                        s,
                        Setting::CommunistUtopia | Setting::DrownedWorld | Setting::LastTrain
                    ),
                "{s:?}"
            );
        }
    }

    /// The worlds whose column copies another's (§7.3).
    #[test]
    fn some_worlds_copy_a_column() {
        use Setting as S;
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            for (copy, source) in [
                (S::AgeOfDiscovery, S::Renaissance),
                (S::IndustrialRevolution, S::Steampunk),
                (S::Medieval, S::Ancient),
                (S::AncientGreece, S::AncientRome),
                (S::AncientEgypt, S::AncientRome),
                (S::Space, S::Cyberpunk),
                (S::BattleMaidens, S::Fantasy),
            ] {
                assert_eq!(k.fits(copy), k.fits(source), "{k:?} {copy:?}");
            }
        }
    }

    /// Spec 2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-
    /// design.md §2.1.
    #[test]
    fn strip_and_streaking_fit_every_world_but_unclothed() {
        for s in Setting::ALL {
            assert_eq!(Strip.fits(s), s.has_clothes(), "{s:?}");
            assert_eq!(Streaking.fits(s), s.has_clothes(), "{s:?}");
        }
        assert!(!Setting::Unclothed.has_clothes());
        assert!(Setting::BattleMaidens.has_clothes());
    }

    #[test]
    fn every_other_kind_fits_every_world() {
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            if FIT_TABLE.iter().any(|(bound, _)| *bound == k)
                || matches!(
                    k,
                    Strip
                        | Streaking
                        | ChangingClothes
                        | WatchingTv
                        | ListeningToRadio
                        | ReadingNewspaper
                        | HotTubTogether
                        | AtInternetCafeTogether
                )
            {
                continue;
            }
            for setting in Setting::ALL {
                assert!(k.fits(setting), "{k:?} in {setting:?}");
            }
        }
    }

    /// A kind her world lacks is never drawn, from the request's kinds or
    /// from her `prefer_events`.
    #[test]
    fn a_kind_her_world_lacks_is_never_drawn() {
        for (setting, lacks, has) in [
            (Setting::Wasteland, OnABus, Driving),
            (Setting::Steampunk, Gaming, WatchingShow),
            (Setting::Digital, OutShopping, Gaming),
            (Setting::Cyberpunk, OnACarriage, OnATaxi),
            (Setting::MonsterTrainer, OnAPlane, OnTheRoad),
            (Setting::Ancient, Showering, OnACarriage),
            (Setting::Medieval, OutShopping, WatchingShow),
            (Setting::Renaissance, Gaming, AdmiringArt),
            (Setting::AgeOfDiscovery, OnATrain, OnTheRoad),
            (Setting::IndustrialRevolution, OnTheRoad, OnATrain),
            (Setting::Mmorpg, Driving, OutShopping),
            (Setting::Steppe, DiscoTogether, OnTheRoad),
            (Setting::AncientRome, PoliceEncounter, Showering),
            (Setting::Paleolithic, OnACarriage, OnTheRoad),
            (Setting::Shang, OutShopping, Showering),
            (Setting::CommunistUtopia, HouseViewingTogether, Gaming),
            (Setting::WartimeSpy, TakingSelfie, FightingTogether),
            (Setting::Unclothed, Strip, Reading),
            (Setting::Unclothed, SawClothes, OnABus),
            (Setting::Unclothed, Streaking, Gaming),
            (Setting::WizardSchool, Gaming, OnATrain),
            (Setting::Upheaval, TakingSelfie, OnACarriage),
            (Setting::Rebuilding, OnACarriage, OnATrain),
            (Setting::DrownedWorld, OnATrain, OnACruise),
            (Setting::Frozen, OnABus, Driving),
            (Setting::Outbreak, OnTheRoad, FightingTogether),
            (Setting::BodyCult, Gaming, Showering),
            (Setting::LastTrain, OnACruise, OnATrain),
            (Setting::BoomYears, TakingSelfie, Gaming),
            (Setting::ArabianNights, OnATrain, AdmiringArt),
        ] {
            assert!(!lacks.fits(setting) && has.fits(setting), "{setting:?}");
            let p = PersonaTraits {
                setting: setting.into(),
                prefer_events: vec![lacks],
                ..female()
            };
            for r in [0.0, 0.5, 0.99] {
                assert_eq!(
                    pick_with(&p, None, 3, &[], &[lacks], rolls(0.0, r)),
                    None,
                    "{setting:?} {lacks:?} {r}"
                );
            }
        }
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §5.4.
    #[test]
    fn an_animal_she_loves_weighs_the_encounters() {
        let with = |animal_lover, bird_lover| PersonaTraits {
            animal_lover,
            bird_lover,
            ..Default::default()
        };
        let f = trait_factor;
        for (p, animal, bird) in [
            (with(false, false), 1.0, 1.0),
            (with(true, false), PREFERENCE_FACTOR, 1.0),
            (with(true, true), PREFERENCE_FACTOR, PREFERENCE_FACTOR),
        ] {
            assert!((f(AnimalEncounter, &p) - animal).abs() < 1e-9);
            assert!((f(BirdEncounter, &p) - bird).abs() < 1e-9);
            assert!((f(Reading, &p) - 1.0).abs() < 1e-9);
            // Neither is gated, whatever the card says.
            for k in [AnimalEncounter, BirdEncounter] {
                assert!(passes_gate(k, 3, &p, false), "{k:?}");
            }
        }
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §5.3.
    /// Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §1.
    #[test]
    fn an_internet_cafe_is_where_gaming_is() {
        let k = AtInternetCafeTogether;
        assert_eq!(k.as_str(), "at_internet_cafe_together");
        assert_eq!(EventKind::parse("at_internet_cafe_together"), Some(k));
        assert_eq!(k.category(), EventCategory::Mid);
        assert_eq!(k.together_group(), Some(ActionGroup::General));
        assert!(!k.may_be_offline());
        for s in Setting::ALL {
            assert_eq!(k.fits(s), Gaming.fits(s), "{s:?}");
        }
        assert!(k.fits(Worlds::of(&[Setting::Fantasy, Setting::Modern])));
        assert!(!k.fits(Worlds::of(&[Setting::Fantasy, Setting::Medieval])));
    }

    /// Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §3.
    #[test]
    fn sentimental_weighs_pondering_life() {
        let p = PersonaTraits {
            sentimental: true,
            ..Default::default()
        };
        assert_eq!(trait_factor(PonderingLife, &p), PREFERENCE_FACTOR);
        assert_eq!(trait_factor(Reading, &p), 1.0);
        assert_eq!(trait_factor(PonderingLife, &PersonaTraits::default()), 1.0);
        for k in [WantQuarrel, GotHitByStranger] {
            assert_eq!(moody_factor(k, &p), 1.0, "{k:?}");
        }
    }

    /// Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §2: any trigger, once, for a weak persona
    /// alone, and only within the follow-on window.
    #[test]
    fn a_weak_persona_is_unwell_after_a_night_out() {
        let with = |health| PersonaTraits {
            health,
            ..Default::default()
        };
        let ended = |kind, hours_ago| PastEvent {
            kind,
            started_at: now() - Duration::hours(hours_ago + 1),
            ends_at: now() - Duration::hours(hours_ago),
        };
        let weak = with(Health::Weak);
        let f = |kind, p: &PersonaTraits, history: &[PastEvent], fkk| {
            frail_factor(kind, p, history, fkk, now())
        };
        for k in [
            Smoking,
            Drinking,
            SmokingWeed,
            SmokingTogether,
            DrinkingTogether,
            SmokingWeedTogether,
        ] {
            assert_eq!(f(Unwell, &weak, &[ended(k, 47)], false), 3.0, "{k:?}");
            assert_eq!(f(Unwell, &weak, &[ended(k, 48)], false), 1.0, "{k:?}");
            assert_eq!(f(Sick, &weak, &[ended(k, 1)], false), 1.0, "{k:?}");
            for health in [Health::Normal, Health::Strong] {
                assert_eq!(f(Unwell, &with(health), &[ended(k, 1)], true), 1.0);
            }
        }
        assert_eq!(f(Unwell, &weak, &[], true), 3.0);
        let both = [ended(Drinking, 1), ended(SmokingTogether, 2)];
        assert_eq!(f(Unwell, &weak, &both, true), 3.0, "once, however many");
        assert_eq!(f(Unwell, &weak, &[ended(HavingSexTogether, 1)], false), 1.0);
        // It reaches the draw: `reading` 2 then `unwell` 1, or 3.
        let at = |history: &[PastEvent]| {
            pick_with(&weak, None, 3, history, &[Reading, Unwell], rolls(0.0, 0.5))
        };
        assert_eq!(at(&[]), Some(Reading));
        assert_eq!(at(&[ended(Drinking, 1)]), Some(Unwell));
        // Beside a hit, itself a follow-on, the two multiply: `reading` 2 then
        // `unwell` 3, or 9.
        let at = |history: &[PastEvent]| {
            pick_with(&weak, None, 3, history, &[Reading, Unwell], rolls(0.0, 0.3))
        };
        let hit = ended(GotHitByStranger, 1);
        assert_eq!(at(&[hit]), Some(Reading));
        assert_eq!(at(&[hit, ended(Drinking, 1)]), Some(Unwell));
    }

    #[test]
    fn a_gaming_taste_weighs_the_gaming_event_and_none_never_draws_it() {
        let with = |gamer| PersonaTraits {
            gamer,
            ..Default::default()
        };
        let third = (trait_factor(Gaming, &with(Some(true))) - PREFERENCE_FACTOR).abs();
        assert!(third < 1e-9);
        assert!((trait_factor(Gaming, &with(None)) - 1.0).abs() < 1e-9);
        assert!((trait_factor(Reading, &with(Some(true))) - 1.0).abs() < 1e-9);
        let pick = |p: &PersonaTraits, allowed: &[EventKind], kind: f64| {
            pick_with(p, None, 3, &[], allowed, rolls(0.0, kind))
        };
        // `reading` 2 then `gaming` 2: 2 : 2 unset, 2 : 6 with a platform.
        let both = [Reading, Gaming];
        assert_eq!(pick(&with(None), &both, 0.3), Some(Reading));
        assert_eq!(pick(&with(Some(true)), &both, 0.3), Some(Gaming));
        // `none`: never, from the request's kinds or from `prefer_events`.
        for r in [0.0, 0.5, 0.99] {
            assert_eq!(pick(&with(Some(false)), &[Gaming], r), None, "{r}");
            assert_eq!(pick(&with(Some(false)), &both, r), Some(Reading), "{r}");
            let prefers = PersonaTraits {
                prefer_events: vec![Gaming],
                ..with(Some(false))
            };
            assert_eq!(pick(&prefers, &[Gaming], r), None, "{r}");
        }
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §4.
    #[test]
    fn the_six_new_together_kinds_are_placed_kinds() {
        for (k, wire, category) in [
            (DancingTogether, "dancing_together", EventCategory::Short),
            (
                AdventuringTogether,
                "adventuring_together",
                EventCategory::Mid,
            ),
            (
                PlayingWithFireTogether,
                "playing_with_fire_together",
                EventCategory::Short,
            ),
            (SingingTogether, "singing_together", EventCategory::Short),
            (
                CommittingCrimeTogether,
                "committing_crime_together",
                EventCategory::Short,
            ),
        ] {
            assert!(
                EventKind::SPECIAL.contains(&k) && !EventKind::ALL.contains(&k),
                "{k:?}"
            );
            assert_eq!(k.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), wire);
            assert_eq!(k.category(), category, "{k:?}");
            let r = rule(k);
            assert_eq!((r.weight, r.cooldown_hours), (0.0, 0), "{k:?}");
            assert_eq!(k.place(), Place::Neutral, "{k:?}");
            assert!(k.is_shared(), "{k:?}");
            assert!(!k.may_be_offline() && !k.is_offline(&female()), "{k:?}");
            assert!(!k.speaks_emotionally(), "{k:?}");
            for rung in 0..=5 {
                assert!(
                    !is_told(k, rung, &PersonaTraits::default()),
                    "{k:?} rung {rung}"
                );
            }
            assert!(k.fits(Setting::Modern) && k.fits(Setting::Fantasy), "{k:?}");
        }
    }

    /// Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §6.
    #[test]
    fn fishing_and_naked_horse_riding_are_placed_kinds() {
        for (k, wire, category) in [
            (FishingTogether, "fishing_together", EventCategory::Mid),
            (
                NakedHorseRidingTogether,
                "naked_horse_riding_together",
                EventCategory::Short,
            ),
            // Spec 2026-11-27-together-action-groups-design.md §6.
            (
                NakedYogaTogether,
                "naked_yoga_together",
                EventCategory::Short,
            ),
            (
                NakedHikingTogether,
                "naked_hiking_together",
                EventCategory::Mid,
            ),
            (
                NakedHotSpringTogether,
                "naked_hot_spring_together",
                EventCategory::Short,
            ),
        ] {
            assert!(
                EventKind::SPECIAL.contains(&k) && !EventKind::ALL.contains(&k),
                "{k:?}"
            );
            assert_eq!(k.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), wire);
            assert_eq!(k.category(), category, "{k:?}");
            let r = rule(k);
            assert_eq!((r.weight, r.cooldown_hours), (0.0, 0), "{k:?}");
            assert_eq!(k.place(), Place::Neutral, "{k:?}");
            assert!(k.is_shared(), "{k:?}");
            assert!(!k.may_be_offline() && !k.is_offline(&female()), "{k:?}");
            assert!(!k.speaks_emotionally(), "{k:?}");
            for rung in 0..=5 {
                assert!(
                    !is_told(k, rung, &PersonaTraits::default()),
                    "{k:?} rung {rung}"
                );
            }
            assert!(k.fits(Setting::Modern) && k.fits(Setting::Fantasy), "{k:?}");
        }
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §8.2.
    #[test]
    fn custom_together_is_a_placed_kind_in_neither_intimate_list() {
        let k = CustomTogether;
        assert!(
            EventKind::SPECIAL.contains(&k) && !EventKind::ALL.contains(&k),
            "{k:?}"
        );
        assert_eq!(k.as_str(), "custom_together");
        assert_eq!(EventKind::parse("custom_together"), Some(k));
        assert_eq!(serde_json::to_value(k).unwrap(), "custom_together");
        assert_eq!(k.category(), EventCategory::Short);
        let r = rule(k);
        assert_eq!((r.weight, r.cooldown_hours), (0.0, 0));
        assert_eq!(k.place(), Place::Neutral);
        assert!(k.is_shared());
        assert!(!k.may_be_offline() && !k.is_offline(&female()));
        assert!(!k.speaks_emotionally());
        for rung in 0..=5 {
            assert!(!is_told(k, rung, &PersonaTraits::default()), "rung {rung}");
        }
        assert!(k.fits(Setting::Modern) && k.fits(Setting::Fantasy));
        assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&k));
        assert!(!EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&k));
        assert!(!EventKind::SEX.contains(&k));
    }

    /// Spec 2026-11-26 §6, §7.
    #[test]
    fn the_two_intimate_lists() {
        assert_eq!(
            EventKind::ENDS_ON_CHEMISTRY_DROP,
            [
                HavingSexTogether,
                FreeDivingTogether,
                NakedHorseRidingTogether,
                NakedYogaTogether,
                NakedHikingTogether,
                NakedHotSpringTogether,
                NakedDancingTogether,
                NakedMassagingTogether,
                NakedCatchingFishTogether,
                BodyWashingTogether,
                HotTubTogether,
            ]
        );
        assert_eq!(
            EventKind::HOLDS_BACK_INTIMATE_ASKS.to_vec(),
            vec![
                BathingTogether,
                ShoweringTogether,
                HotSpringTogether,
                HavingSexTogether,
                SwimmingTogether,
                ScubaDivingTogether,
                SurfingTogether,
                WindsurfingTogether,
                FreeDivingTogether,
                NakedHotSpringTogether,
                BodyWashingTogether,
                HotTubTogether,
            ]
        );
        // Both are what the group and water properties derive (spec
        // 2026-11-27-together-action-groups-design.md §5.1, §5.2): the
        // naturism kinds but a shower and a bath, and the passion kinds.
        let set = |mut v: Vec<EventKind>| {
            v.sort_by_key(|k| k.as_str());
            v
        };
        let every = || EventKind::ALL.into_iter().chain(EventKind::SPECIAL);
        assert_eq!(
            set(EventKind::ENDS_ON_CHEMISTRY_DROP.to_vec()),
            set(every()
                .filter(|k| {
                    matches!(
                        k.together_group(),
                        Some(ActionGroup::Nude | ActionGroup::Sex)
                    ) && !matches!(k, ShoweringTogether | BathingTogether)
                })
                .collect())
        );
        assert_eq!(
            set(EventKind::HOLDS_BACK_INTIMATE_ASKS.to_vec()),
            set(every()
                .filter(|k| k.is_wet() || *k == HavingSexTogether)
                .collect())
        );
    }

    /// Spec 2026-11-27-together-action-groups-design.md §4.2, §4.3.
    #[test]
    fn wet_kinds_and_counterparts() {
        let every = || EventKind::ALL.into_iter().chain(EventKind::SPECIAL);
        let wet: Vec<EventKind> = every().filter(|k| k.is_wet()).collect();
        assert_eq!(
            wet,
            vec![
                BathingTogether,
                ShoweringTogether,
                HotSpringTogether,
                SwimmingTogether,
                ScubaDivingTogether,
                SurfingTogether,
                WindsurfingTogether,
                FreeDivingTogether,
                NakedHotSpringTogether,
                BodyWashingTogether,
                HotTubTogether,
            ]
        );
        let pairs = [
            (StreakingTogether, JoggingTogether),
            (NakedHikingTogether, HikingTogether),
            (NakedHotSpringTogether, HotSpringTogether),
            (NakedYogaTogether, YogaTogether),
            (NakedHorseRidingTogether, HorseRidingTogether),
            (NakedDancingTogether, DancingTogether),
            (NakedMassagingTogether, MassagingTogether),
            (FreeDivingTogether, ScubaDivingTogether),
            (NakedCatchingFishTogether, CatchingFishTogether),
        ];
        for k in every() {
            let want = pairs.iter().find(|(n, _)| *n == k).map(|(_, c)| *c);
            assert_eq!(k.clothed_counterpart(), want, "{k:?}");
        }
        assert_eq!(
            HavingSexTogether.together_group(),
            Some(ActionGroup::Sex),
            "spec 2026-11-27-passion-group-design.md §4"
        );
        for (naked, clothed) in pairs {
            // A streak is a thrill (spec 2026-12-29-angry-sex-unprotected-
            // ask-and-two-together-actions-design.md §7).
            let group = match naked {
                StreakingTogether => ActionGroup::Thrill,
                _ => ActionGroup::Nude,
            };
            assert_eq!(naked.together_group(), Some(group), "{naked:?}");
            // Hot spring, dancing and massage are general
            // (spec 2026-12-05-fkk-and-thrill-moves-design.md §4); every
            // other clothed counterpart is in the outdoor group (spec
            // 2026-12-14-outdoor-group-design.md §2).
            let group = match clothed {
                HotSpringTogether | DancingTogether | MassagingTogether => ActionGroup::General,
                _ => ActionGroup::Outdoor,
            };
            assert_eq!(clothed.together_group(), Some(group), "{clothed:?}");
        }
        for k in [Bathing, Showering, TravelingTogether, OnADate] {
            assert_eq!(k.together_group(), None, "{k:?}");
            assert!(!k.is_wet(), "{k:?}");
        }
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §4: five kinds the
    /// general group held read as thrill, three of them now in the outdoor
    /// group (spec 2026-12-14-outdoor-group-design.md §2); a free dive stays
    /// naturism.
    #[test]
    fn five_general_kinds_moved_to_thrill_or_outdoor() {
        for k in [UsingToiletTogether, SmokingWeedTogether, SkiingTogether] {
            assert_eq!(k.together_group(), Some(ActionGroup::Thrill), "{k:?}");
        }
        for k in [ScubaDivingTogether, SurfingTogether, WindsurfingTogether] {
            assert_eq!(k.together_group(), Some(ActionGroup::Outdoor), "{k:?}");
        }
        assert_eq!(FreeDivingTogether.together_group(), Some(ActionGroup::Nude));
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §7: a streak reads as a thrill, bare all the same, and is no
    /// naturism kind to anything that asks.
    #[test]
    fn a_streak_is_a_thrill() {
        assert_eq!(
            StreakingTogether.together_group(),
            Some(ActionGroup::Thrill)
        );
        assert_eq!(
            StreakingTogether.clothed_counterpart(),
            Some(JoggingTogether)
        );
        for compatible in [true, false] {
            assert_eq!(StreakingTogether.undressed_by_fkk(true, compatible), None);
        }
        assert_eq!(
            JoggingTogether.undressed_by_fkk(true, true),
            Some(Undress::Half)
        );
        assert!(StreakingTogether.told_to_scene());
        assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&StreakingTogether));
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §6: a stored quarrel is no event.
    #[test]
    fn a_stored_quarrel_together_is_no_kind() {
        assert_eq!(EventKind::parse("quarreling_together"), None);
    }

    /// Spec 2026-12-14-outdoor-group-design.md §2: the eighteen kinds of the
    /// outdoor group and the kinds the general group keeps.
    #[test]
    fn the_outdoor_group_holds_its_eighteen_kinds() {
        let outdoor = [
            SwimmingTogether,
            ScubaDivingTogether,
            SurfingTogether,
            WindsurfingTogether,
            WalkingTogether,
            JoggingTogether,
            WorkingOutTogether,
            YogaTogether,
            CyclingTogether,
            HikingTogether,
            HorseRidingTogether,
            FishingTogether,
            CatchingFishTogether,
            CampingTogether,
            FarmingTogether,
            StargazingTogether,
            SunbathingTogether,
            BarbecuingTogether,
        ];
        for k in outdoor {
            assert_eq!(k.together_group(), Some(ActionGroup::Outdoor), "{k:?}");
            assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&k), "{k:?}");
        }
        let general = [
            MassagingTogether,
            SingingTogether,
            DrinkingTogether,
            SmokingTogether,
            HotSpringTogether,
            SaunaTogether,
            AsleepTogether,
            HouseViewingTogether,
            EatingHotpotTogether,
            EatingTogether,
            DrinkingMilkTeaTogether,
            CookingTogether,
            CarBuyingTogether,
            EatingSeafoodTogether,
            OnHighSpeedRailTogether,
            DancingTogether,
            CustomTogether,
            FormalDinnerTogether,
            AtInternetCafeTogether,
        ];
        for k in general {
            assert_eq!(k.together_group(), Some(ActionGroup::General), "{k:?}");
        }
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            match k.together_group() {
                Some(ActionGroup::Outdoor) => assert!(outdoor.contains(&k), "{k:?}"),
                Some(ActionGroup::General) => assert!(general.contains(&k), "{k:?}"),
                _ => {}
            }
        }
    }

    /// The four kinds of the outdoor group that happen in water: wet, their
    /// naturism counterparts in the naturism group, and the fkk undress read
    /// from the counterpart, not the group.
    #[test]
    fn the_four_water_kinds_of_the_outdoor_group() {
        for k in [
            SwimmingTogether,
            ScubaDivingTogether,
            SurfingTogether,
            WindsurfingTogether,
        ] {
            assert!(k.is_wet(), "{k:?}");
        }
        assert_eq!(FreeDivingTogether.together_group(), Some(ActionGroup::Nude));
        assert_eq!(
            ScubaDivingTogether.undressed_by_fkk(true, true),
            Some(Undress::Half)
        );
        assert_eq!(ScubaDivingTogether.undressed_by_fkk(true, false), None);
        assert_eq!(ScubaDivingTogether.undressed_by_fkk(false, true), None);
        for k in [SwimmingTogether, SurfingTogether, WindsurfingTogether] {
            for compatible in [true, false] {
                assert_eq!(
                    k.undressed_by_fkk(true, compatible),
                    Some(Undress::Naked),
                    "{k:?}"
                );
            }
        }
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §8.
    #[test]
    fn the_three_removed_kinds_do_not_parse() {
        for kind in [
            "skinny_dipping_together",
            "naked_skiing_together",
            "naked_surfing_together",
        ] {
            assert_eq!(EventKind::parse(kind), None, "{kind}");
        }
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §8.
    #[test]
    fn fkk_leaves_a_swim_a_ski_and_a_surf_naked_for_every_pair() {
        use EventKind::*;
        for k in [SwimmingTogether, SkiingTogether, SurfingTogether] {
            for compatible in [true, false] {
                assert_eq!(
                    k.undressed_by_fkk(true, compatible),
                    Some(Undress::Naked),
                    "{k:?} {compatible}"
                );
            }
        }
    }

    /// Spec 2026-11-08-strip-and-world-setting-design.md §4; spec
    /// 2026-11-16-prune-life-events-design.md §4.3; spec
    /// 2026-11-24-focused-tone-four-together-actions-and-user-gender-design.md
    /// §4, §6; spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-
    /// design.md §5.
    const MODERN_ONLY: [EventKind; 30] = [
        OnATaxi,
        OnACruise,
        OnABus,
        OnATrain,
        OnAPlane,
        Driving,
        PoliceEncounter,
        Showering,
        TakingSelfie,
        Gaming,
        WatchingShow,
        BusinessTrip,
        Hospitalized,
        PostSurgery,
        TempWork,
        SawBag,
        SawClothes,
        OutShopping,
        WantToQuitJob,
        AdmiringArt,
        CyclingTogether,
        DiscoTogether,
        HouseViewingTogether,
        OnHighSpeedRailTogether,
        CarBuyingTogether,
        WatchingTv,
        ListeningToRadio,
        ReadingNewspaper,
        HotTubTogether,
        AtInternetCafeTogether,
    ];

    /// Spec 2026-11-19-vehicles-actions-species-design.md §3; spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md §5.
    const FANTASY_ONLY: [EventKind; 3] = [OnTheRoad, OnACarriage, FightingTogether];

    #[test]
    fn the_shared_kinds_are_the_date_and_everything_done_together() {
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            let expected = k == OnADate || k.as_str().ends_with("_together");
            assert_eq!(k.is_shared(), expected, "{k:?}");
        }
        assert!(TravelingTogether.is_shared() && HikingTogether.is_shared());
        assert!(!TakingSelfie.is_shared() && !ShortTrip.is_shared());
    }

    #[test]
    fn modern_only_kinds_never_fit_fantasy() {
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert_eq!(k.fits(Setting::Modern), !FANTASY_ONLY.contains(&k), "{k:?}");
            assert_eq!(k.fits(Setting::Fantasy), !MODERN_ONLY.contains(&k), "{k:?}");
        }
    }

    #[test]
    fn a_fantasy_persona_never_draws_a_modern_only_kind() {
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..female()
        };
        assert_eq!(
            pick_with(&fantasy, None, 3, &[], &[TakingSelfie], rolls(0.5, 0.5)),
            None
        );
        assert_eq!(
            pick_with(&female(), None, 3, &[], &[TakingSelfie], rolls(0.5, 0.5)),
            Some(TakingSelfie)
        );
        let fan = PersonaTraits {
            prefer_events: vec![Gaming],
            ..fantasy
        };
        for r in [0.0, 0.5, 0.99] {
            assert_eq!(
                pick_with(&fan, None, 3, &[], &[Gaming, Reading], rolls(r, r)),
                Some(Reading),
                "{r}"
            );
        }
        let worker = PersonaTraits {
            prefer_events: vec![TempWork],
            ..fan
        };
        for r in [0.0, 0.5, 0.99] {
            assert_eq!(
                pick_with(&worker, None, 3, &[], &[TempWork, Reading], rolls(r, r)),
                Some(Reading),
                "{r}"
            );
        }
    }

    /// Spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-design.md §4.
    #[test]
    fn five_modern_life_kinds_never_fit_fantasy() {
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..female()
        };
        for k in [SawBag, SawClothes, OutShopping, WantToQuitJob, AdmiringArt] {
            assert!(
                k.fits(Setting::Modern) && !k.fits(Setting::Fantasy),
                "{k:?}"
            );
            let fan = PersonaTraits {
                prefer_events: vec![k],
                ..fantasy.clone()
            };
            for r in [0.0, 0.5, 0.99] {
                assert_eq!(
                    pick_with(&fan, None, 3, &[], &[k, Reading], rolls(r, r)),
                    Some(Reading),
                    "{k:?} {r}"
                );
            }
        }
    }

    #[test]
    fn a_strip_needs_closeness_and_a_compatible_pair() {
        assert_eq!(pick_romantic(3, &[Strip], rolls(0.5, 0.5)), Some(Strip));
        assert_eq!(pick_romantic(2, &[Strip], rolls(0.5, 0.5)), None);
        assert_eq!(
            pick_with(&female(), None, 3, &[], &[Strip], rolls(0.5, 0.5)),
            None
        );
    }

    #[test]
    fn strip_is_a_short_photo_kind() {
        assert_eq!(Strip.category(), EventCategory::Short);
        assert!(Strip.is_photo());
        assert_eq!(EventKind::parse("strip"), Some(Strip));
        assert!(Strip.fits(Setting::Fantasy));
    }

    #[test]
    fn strip_follows_desire_and_leads_to_sex() {
        assert!(follows(SuddenDesire, Strip));
        assert!(follows(Strip, HavingSex));
    }

    #[test]
    fn sex_addict_scales_strip() {
        let with = |sex_addict| PersonaTraits {
            sex_addict,
            ..Default::default()
        };
        assert_eq!(sex_addict_factor(Strip, &with(Some(true))), 3.0);
        assert_eq!(sex_addict_factor(Strip, &with(Some(false))), 1.0 / 3.0);
        assert_eq!(sex_addict_factor(Strip, &with(None)), 1.0);
    }

    #[test]
    fn the_eight_short_kinds() {
        for (k, w, cd, want) in [
            (BirdEncounter, 2.0, 12, Duration::minutes(30)),
            (ExWantsBack, 0.5, 30 * DAY, Duration::hours(1)),
            (WantToQuitJob, 1.0, 7 * DAY, Duration::hours(1)),
            (PonderingLife, 2.0, 48, Duration::hours(1)),
            (Streaking, 0.5, 30 * DAY, Duration::minutes(30)),
            (WantToSeeSea, 2.0, 72, Duration::hours(1)),
            (WantHotSpring, 1.0, 72, Duration::hours(1)),
            (WantSauna, 1.0, 72, Duration::hours(1)),
        ] {
            assert_eq!(k.category(), EventCategory::Short, "{k:?}");
            assert_eq!(rule(k).weight, w, "{k:?}");
            assert_eq!(rule(k).cooldown_hours, cd, "{k:?}");
            assert_eq!(lasts(k, 0.5), want, "{k:?}");
            assert!(!k.may_be_offline() && !k.is_photo(), "{k:?}");
            assert_eq!(k.fits(Setting::Fantasy), k != WantToQuitJob, "{k:?}");
            assert!(is_told(k, 0, &PersonaTraits::default()), "{k:?}");
            assert!(EventKind::ALL.contains(&k), "{k:?}");
            assert_eq!(EventKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(BirdEncounter.as_str(), "bird_encounter");
        assert_eq!(ExWantsBack.as_str(), "ex_wants_back");
        assert_eq!(WantToQuitJob.as_str(), "want_to_quit_job");
        assert_eq!(PonderingLife.as_str(), "pondering_life");
        assert_eq!(Streaking.as_str(), "streaking");
        assert_eq!(WantToSeeSea.as_str(), "want_to_see_sea");
        assert_eq!(WantHotSpring.as_str(), "want_hot_spring");
        assert_eq!(WantSauna.as_str(), "want_sauna");
    }

    #[test]
    fn the_eight_gates() {
        let p = PersonaTraits::default();
        assert!(!passes_gate(ExWantsBack, 1, &p, false));
        assert!(passes_gate(ExWantsBack, 2, &p, false));
        assert!(!passes_gate(Streaking, 3, &p, false));
        assert!(!passes_gate(Streaking, 2, &p, true));
        assert!(passes_gate(Streaking, 3, &p, true));
        assert!(passes_gate(PonderingLife, 0, &p, false));
        // Not compatible at rung 3: never drawn.
        assert_eq!(pick_ever(&p, false, &[Streaking], rolls(0.0, 0.0)), None);
    }

    #[test]
    fn the_former_stamina_and_hunger_kinds_do_not_scale() {
        for level in [NeedLevel::Low, NeedLevel::High] {
            let n = Needs {
                social: level,
                emotional: level,
                outing: level,
                indulgence: level,
            };
            for k in [
                TempWork,
                WorkingOut,
                Unwell,
                Sick,
                Bathing,
                Napping,
                WantHotSpring,
                WantSauna,
            ] {
                assert_eq!(needs_factor(k, Some(&n)), 1.0, "{k:?} {level:?}");
            }
        }
    }

    #[test]
    fn the_eight_factors_follows_and_rule_outs() {
        let mid = Needs {
            social: NeedLevel::Mid,
            emotional: NeedLevel::Mid,
            outing: NeedLevel::Mid,
            indulgence: NeedLevel::Mid,
        };
        let outing_high = Needs {
            outing: NeedLevel::High,
            ..mid
        };
        assert_eq!(needs_factor(WantToSeeSea, Some(&outing_high)), 2.0);
        assert_eq!(needs_factor(WantToSeeSea, Some(&mid)), 1.0);
        let addict = |sex_addict| PersonaTraits {
            sex_addict,
            ..Default::default()
        };
        assert_eq!(sex_addict_factor(Streaking, &addict(Some(true))), 3.0);
        assert_eq!(
            sex_addict_factor(Streaking, &addict(Some(false))),
            1.0 / 3.0
        );
        for (prior, kind) in [
            (ExMessage, ExWantsBack),
            (Breakup, ExWantsBack),
            (ScoldedBySuperior, WantToQuitJob),
            (ScoldedByClient, WantToQuitJob),
            (TempWork, WantToQuitJob),
            (Breakup, PonderingLife),
            (WantQuarrel, PonderingLife),
            (WantQuarrelStranger, PonderingLife),
            (WantQuarrelSuperior, PonderingLife),
            (WantQuarrelClient, PonderingLife),
            (WantToQuitJob, PonderingLife),
            (PonderingLife, WantToSeeSea),
        ] {
            assert!(follows(prior, kind), "{prior:?} -> {kind:?}");
        }
        for bg in [Hospitalized, PostSurgery] {
            assert!(rules_out(bg, BirdEncounter) && rules_out(bg, Streaking));
            for k in [
                ExWantsBack,
                WantToQuitJob,
                PonderingLife,
                WantToSeeSea,
                WantHotSpring,
                WantSauna,
            ] {
                assert!(!rules_out(bg, k), "{bg:?} {k:?}");
            }
        }
    }

    fn with_hygienic(hygienic: Option<bool>) -> PersonaTraits {
        PersonaTraits {
            hygienic,
            ..Default::default()
        }
    }

    #[test]
    fn every_kind_has_its_place() {
        let outdoor = [
            PoliceEncounter,
            AnimalEncounter,
            OnTheWay,
            GotBumped,
            AdmiringScenery,
            BirdEncounter,
            WantToSeeSea,
            WantHotSpring,
            WantToPlayWater,
            GotLost,
            MissedRide,
            OnTheRoad,
            WantToGoOut,
            OnABoat,
            OnACruise,
            OnABus,
            OnATrain,
            OnAPlane,
            Driving,
            OnATaxi,
            OnACarriage,
            WantQuarrelStranger,
            ScoldedByStranger,
            HitStranger,
            GotHitByStranger,
        ];
        let indoor = [
            Showering,
            Bathing,
            WantQuarrelSuperior,
            WantQuarrelClient,
            ScoldedBySuperior,
            ScoldedByClient,
            HitSuperior,
            HitClient,
            GotHitBySuperior,
            GotHitByClient,
            AdmiringArt,
            WantSauna,
            Reading,
            Gaming,
            WantToGoHome,
            UsingToilet,
            DoingMakeup,
            ChangingClothes,
            Creating,
            WatchingTv,
        ];
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            let want = if outdoor.contains(&k) {
                Place::Outdoor
            } else if indoor.contains(&k) {
                Place::Indoor
            } else {
                Place::Neutral
            };
            assert_eq!(k.place(), want, "{k:?}");
        }
    }

    #[test]
    fn offline_kinds_are_neutral() {
        for k in EventKind::ALL.into_iter().filter(|k| k.may_be_offline()) {
            assert_eq!(k.place(), Place::Neutral, "{k:?}");
        }
    }

    #[test]
    fn the_outdoorsy_factor() {
        let with = |outdoorsy| PersonaTraits {
            outdoorsy,
            ..Default::default()
        };
        let (out, neutral, ind) = (
            with(Outdoorsy::Outdoor),
            with(Outdoorsy::Neutral),
            with(Outdoorsy::Indoor),
        );
        assert_eq!(outdoorsy_factor(AnimalEncounter, &out), 3.0);
        assert_eq!(outdoorsy_factor(Reading, &out), 1.0 / 3.0);
        assert_eq!(outdoorsy_factor(WantQuarrel, &out), 1.0);
        assert_eq!(outdoorsy_factor(AnimalEncounter, &ind), 1.0 / 3.0);
        assert_eq!(outdoorsy_factor(Reading, &ind), 3.0);
        assert_eq!(outdoorsy_factor(WantQuarrel, &ind), 1.0);
        for k in [AnimalEncounter, Reading, WantQuarrel] {
            assert_eq!(outdoorsy_factor(k, &neutral), 1.0, "{k:?}");
        }
        assert_eq!(Outdoorsy::default(), Outdoorsy::Neutral);
        assert_eq!(Outdoorsy::parse("outdoor"), Some(Outdoorsy::Outdoor));
        assert_eq!(Outdoorsy::parse("neutral"), Some(Outdoorsy::Neutral));
        assert_eq!(Outdoorsy::parse("indoor"), Some(Outdoorsy::Indoor));
        assert_eq!(Outdoorsy::parse("yes"), None);
    }

    /// An outdoor persona draws an outdoor kind she would not otherwise: both
    /// halves of the factor reach the draw. Reading 2 : WantToGoOut 1, Reading
    /// drawn first, so Reading wins below 2/3. For her it is 2/3 : 3, Reading
    /// below 2/11. With only the third on Reading it would be below 2/5, with
    /// only the triple on WantToGoOut below 2/5 as well: 0.3 sits under both.
    #[test]
    fn an_outdoor_persona_leans_outdoors() {
        let only = [Reading, WantToGoOut];
        let roll = rolls(0.0, 0.3);
        let at = |p: &PersonaTraits| pick_with(p, None, 1, &[], &only, roll);
        assert_eq!(at(&PersonaTraits::default()), Some(Reading));
        let out = PersonaTraits {
            outdoorsy: Outdoorsy::Outdoor,
            ..Default::default()
        };
        assert_eq!(at(&out), Some(WantToGoOut));
    }

    fn with_employed(employed: Employment) -> PersonaTraits {
        PersonaTraits {
            employed,
            ..Default::default()
        }
    }

    #[test]
    fn hygienic_scales_the_bathing_kinds() {
        for k in [Showering, Bathing, WantHotSpring, WantSauna] {
            assert_eq!(hygienic_factor(k, &with_hygienic(Some(true))), 3.0);
            assert_eq!(hygienic_factor(k, &with_hygienic(Some(false))), 1.0 / 3.0);
            assert_eq!(hygienic_factor(k, &with_hygienic(None)), 1.0);
        }
        assert_eq!(
            hygienic_factor(PonderingLife, &with_hygienic(Some(true))),
            1.0
        );
        // Draw order is `ALL` order: Showering, PonderingLife, both 2.
        let both = [Showering, PonderingLife];
        let at = |p: &PersonaTraits, k| pick_ever(p, false, &both, rolls(0.0, k));
        // true: 6, 2 — Showering below .75.
        assert_eq!(at(&with_hygienic(Some(true)), 0.7), Some(Showering));
        assert_eq!(at(&with_hygienic(Some(true)), 0.8), Some(PonderingLife));
        // false: 2/3, 2 — Showering below .25.
        assert_eq!(at(&with_hygienic(Some(false)), 0.2), Some(Showering));
        assert_eq!(at(&with_hygienic(Some(false)), 0.3), Some(PonderingLife));
        // unset: 2, 2 — Showering below .5.
        assert_eq!(at(&with_hygienic(None), 0.45), Some(Showering));
        assert_eq!(at(&with_hygienic(None), 0.55), Some(PonderingLife));
    }

    #[test]
    fn employed_scales_the_work_kinds() {
        for k in [
            TempWork,
            BusinessTrip,
            WantQuarrelSuperior,
            WantQuarrelClient,
            ScoldedBySuperior,
            ScoldedByClient,
            HitSuperior,
            HitClient,
            GotHitBySuperior,
            GotHitByClient,
        ] {
            assert_eq!(
                employed_factor(k, &with_employed(Employment::Free)),
                1.0 / 3.0,
                "{k:?}"
            );
            assert_eq!(
                employed_factor(k, &with_employed(Employment::PartTime)),
                1.0,
                "{k:?}"
            );
            assert_eq!(
                employed_factor(k, &with_employed(Employment::FullTime)),
                3.0,
                "{k:?}"
            );
        }
        for k in [
            Reading,
            WantQuarrel,
            WantQuarrelStranger,
            ScoldedByStranger,
            HitStranger,
            GotHitByStranger,
        ] {
            for e in [Employment::Free, Employment::PartTime, Employment::FullTime] {
                assert_eq!(employed_factor(k, &with_employed(e)), 1.0, "{k:?} {e:?}");
            }
        }
        // Draw order is `ALL` order: WantQuarrel (0.25), ScoldedBySuperior
        // (1/3).
        let both = [WantQuarrel, ScoldedBySuperior];
        let at = |p: &PersonaTraits, k| pick_ever(p, false, &both, rolls(0.0, k));
        // full_time: 0.25, 1 — WantQuarrel below .2.
        let full = with_employed(Employment::FullTime);
        assert_eq!(at(&full, 0.15), Some(WantQuarrel));
        assert_eq!(at(&full, 0.25), Some(ScoldedBySuperior));
        // free: 0.25, 1/9 — WantQuarrel below .69.
        let free = with_employed(Employment::Free);
        assert_eq!(at(&free, 0.65), Some(WantQuarrel));
        assert_eq!(at(&free, 0.75), Some(ScoldedBySuperior));
    }

    #[test]
    fn moody_scales_the_conflict_kinds() {
        let with = |moody| PersonaTraits {
            moody,
            ..Default::default()
        };
        for k in [
            WantQuarrel,
            WantQuarrelStranger,
            WantQuarrelSuperior,
            WantQuarrelClient,
            ScoldedByStranger,
            ScoldedBySuperior,
            ScoldedByClient,
            HitStranger,
            HitSuperior,
            HitClient,
            GotHitByStranger,
            GotHitBySuperior,
            GotHitByClient,
        ] {
            assert_eq!(moody_factor(k, &with(Some(true))), 3.0, "{k:?}");
            assert_eq!(moody_factor(k, &with(Some(false))), 1.0 / 3.0, "{k:?}");
            assert_eq!(moody_factor(k, &with(None)), 1.0, "{k:?}");
        }
        for k in [GotBumped, Irritable, Reading] {
            assert_eq!(moody_factor(k, &with(Some(true))), 1.0, "{k:?}");
        }
    }

    #[test]
    fn moody_multiplies_with_employed_and_needs() {
        // police 1 : want_quarrel_superior 0.25 × employed 3 × needs 2 = 1.5 —
        // 0.3 × 2.5 = 0.75 lands on police; × moody 3 = 4.5 — 0.3 × 5.5 = 1.65
        // lands on want_quarrel_superior; 0.1 × 5.5 = 0.55 still lands on
        // police, where moody applied twice (13.5) would not.
        let p = |moody| PersonaTraits {
            moody,
            employed: Employment::FullTime,
            ..female()
        };
        let at = |p: &PersonaTraits, roll| {
            pick_with(
                p,
                needs(NeedLevel::High),
                3,
                &[],
                &[PoliceEncounter, WantQuarrelSuperior],
                rolls(0.0, roll),
            )
        };
        assert_eq!(at(&p(None), 0.3), Some(PoliceEncounter));
        assert_eq!(at(&p(Some(true)), 0.3), Some(WantQuarrelSuperior));
        assert_eq!(at(&p(Some(true)), 0.1), Some(PoliceEncounter));
    }

    /// Spec 2026-12-04-conflict-events-by-target-design.md §4.3: `mid` kinds
    /// only, so the three `got_hit_by_*` and not the three `hit_*`.
    #[test]
    fn prefer_events_reaches_the_got_hit_kinds_only() {
        let fan = PersonaTraits {
            prefer_events: GOT_HIT_BY.into_iter().chain(HIT).collect(),
            ..Default::default()
        };
        for k in GOT_HIT_BY {
            assert_eq!(preference_factor(k, &fan), PREFERENCE_FACTOR, "{k:?}");
        }
        for k in HIT {
            assert_eq!(preference_factor(k, &fan), 1.0, "{k:?}");
        }
    }

    #[test]
    fn a_free_persona_never_wants_to_quit() {
        let only = [WantToQuitJob];
        let at = |e| pick_ever(&with_employed(e), false, &only, rolls(0.0, 0.0));
        assert_eq!(at(Employment::Free), None);
        assert_eq!(at(Employment::PartTime), Some(WantToQuitJob));
        assert_eq!(at(Employment::FullTime), Some(WantToQuitJob));
    }

    #[test]
    fn employment_parses_its_three_values() {
        assert_eq!(Employment::parse("free"), Some(Employment::Free));
        assert_eq!(Employment::parse("part_time"), Some(Employment::PartTime));
        assert_eq!(Employment::parse("full_time"), Some(Employment::FullTime));
        assert_eq!(Employment::parse("retired"), None);
        assert_eq!(Employment::default(), Employment::PartTime);
    }

    fn addict(sex_addict: Option<bool>) -> PersonaTraits {
        PersonaTraits {
            sex_addict,
            ..Default::default()
        }
    }

    #[test]
    fn the_stock_lost_habit_and_sex_kinds() {
        for (k, wire, w, cd, want) in [
            (GotLost, "got_lost", 3.0, 48, Duration::hours(1)),
            (Drinking, "drinking", 2.0, 12, Duration::minutes(30)),
            (Smoking, "smoking", 2.0, 12, Duration::minutes(30)),
            (SmokingWeed, "smoking_weed", 2.0, 12, Duration::minutes(30)),
            (JustHaveSex, "just_have_sex", 1.0, 48, Duration::minutes(30)),
            (Masturbating, "masturbating", 1.0, 24, Duration::minutes(30)),
            (MissedRide, "missed_ride", 3.0, 48, Duration::hours(1)),
        ] {
            assert_eq!(k.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(k));
            assert!(EventKind::ALL.contains(&k), "{k:?}");
            assert_eq!(k.category(), EventCategory::Short, "{k:?}");
            assert_eq!(rule(k).weight, w, "{k:?}");
            assert_eq!(rule(k).cooldown_hours, cd, "{k:?}");
            assert_eq!(lasts(k, 0.5), want, "{k:?}");
            assert!(!k.may_be_offline() && !k.is_photo(), "{k:?}");
            assert!(is_told(k, 3, &PersonaTraits::default()), "{k:?}");
            assert!(k.fits(Setting::Fantasy), "{k:?}");
        }
    }

    #[test]
    fn the_habit_kinds_need_their_habit() {
        let with = |habits| PersonaTraits {
            habits,
            ..Default::default()
        };
        let on = Some(true);
        for (k, habits) in [
            (
                Drinking,
                Habits {
                    alcoholic: on,
                    ..Default::default()
                },
            ),
            (
                Smoking,
                Habits {
                    smoking: on,
                    ..Default::default()
                },
            ),
            (
                SmokingWeed,
                Habits {
                    drug: on,
                    ..Default::default()
                },
            ),
        ] {
            assert!(passes_gate(k, 0, &with(habits), false), "{k:?}");
            assert!(!passes_gate(k, 5, &PersonaTraits::default(), true), "{k:?}");
            let off = Habits {
                alcoholic: Some(false),
                smoking: Some(false),
                drug: Some(false),
                ..Default::default()
            };
            assert!(!passes_gate(k, 5, &with(off), true), "{k:?}");
        }
        let high = Needs {
            social: NeedLevel::Mid,
            emotional: NeedLevel::Mid,
            outing: NeedLevel::Mid,
            indulgence: NeedLevel::High,
        };
        for k in [Drinking, Smoking, SmokingWeed] {
            assert_eq!(indulgence_factor(k, Some(&high)), 3.0, "{k:?}");
        }
    }

    /// Spec 2026-10-28-outing-indulgence-needs-and-habits-design.md §5.2: a
    /// high craving doubles the two kinds it sends her to, and only a high one.
    #[test]
    fn a_high_craving_doubles_going_out_and_irritable() {
        let at = |indulgence| Needs {
            social: NeedLevel::Mid,
            emotional: NeedLevel::Mid,
            outing: NeedLevel::Mid,
            indulgence,
        };
        for k in [WantToGoOut, Irritable] {
            assert_eq!(indulgence_factor(k, Some(&at(NeedLevel::High))), 2.0);
            assert_eq!(indulgence_factor(k, Some(&at(NeedLevel::Mid))), 1.0);
            assert_eq!(indulgence_factor(k, None), 1.0, "{k:?}");
        }
    }

    #[test]
    fn having_sex_and_masturbating_only_for_a_sex_addict() {
        for p in [addict(None), addict(Some(false))] {
            assert!(!passes_gate(HavingSex, 5, &p, true));
            assert!(!passes_gate(Masturbating, 5, &p, true));
            assert_eq!(pick_ever(&p, true, &[HavingSex], rolls(0.0, 0.0)), None);
        }
        let yes = addict(Some(true));
        assert!(passes_gate(HavingSex, 0, &yes, false));
        assert!(passes_gate(Masturbating, 3, &yes, false));
        assert!(!passes_gate(Masturbating, 2, &yes, false));
    }

    #[test]
    fn just_have_sex_is_told_from_rung_3() {
        let p = PersonaTraits::default();
        assert!(!passes_gate(JustHaveSex, 2, &p, false));
        assert!(passes_gate(JustHaveSex, 3, &p, false));
        assert_eq!(sex_addict_factor(JustHaveSex, &addict(Some(true))), 3.0);
        assert_eq!(
            sex_addict_factor(JustHaveSex, &addict(Some(false))),
            1.0 / 3.0
        );
        let virgin = PersonaTraits {
            is_virgin: true,
            ..Default::default()
        };
        assert_eq!(prior_factor(JustHaveSex, &virgin, false), UNLIKELY_FACTOR);
        assert_eq!(prior_factor(JustHaveSex, &virgin, true), 1.0);
        for prior in [ExMessage, SuddenDesire, Strip] {
            assert!(follows(prior, JustHaveSex), "{prior:?}");
        }
        assert!(follows(JustHaveSex, PregnancyScare));
        assert!(follows(SuddenDesire, Masturbating));
    }

    #[test]
    fn the_rule_outs_of_the_new_kinds() {
        for bg in [Hospitalized, PostSurgery] {
            for k in [GotLost, Drinking, Smoking, SmokingWeed, JustHaveSex] {
                assert!(rules_out(bg, k), "{bg:?} {k:?}");
            }
            assert!(!rules_out(bg, Masturbating), "{bg:?}");
        }
        assert!(rules_out(TravelingTogether, JustHaveSex));
        assert!(!rules_out(TravelingTogether, GotLost));
    }

    /// Spec 2026-11-16-prune-life-events-design.md §4.1.
    const DELETED: [&str; 7] = [
        "grocery_shopping",
        "in_class",
        "watching_stocks",
        "trading",
        "bumped_someone",
        "weather_change",
        "watching_match",
    ];

    #[test]
    fn the_deleted_kinds_are_gone() {
        for name in DELETED {
            assert_eq!(EventKind::parse(name), None, "{name}");
        }
        assert_eq!(EventKind::ALL.len(), 92);
    }

    /// Spec 2026-12-04-conflict-events-by-target-design.md §4.2.
    const REPLACED: [&str; 4] = ["quarrel", "scolded_superior", "hit_someone", "got_hit"];

    #[test]
    fn the_replaced_conflict_kinds_are_gone() {
        for name in REPLACED {
            assert_eq!(EventKind::parse(name), None, "{name}");
        }
    }

    /// Spec 2026-12-04-conflict-events-by-target-design.md §4.1.
    #[test]
    fn the_conflict_kinds_take_their_rules() {
        use EventCategory::{Mid, Short};
        use Place::{Indoor, Neutral, Outdoor};
        let q = 0.25;
        let s = 1.0 / 3.0;
        let h = 1.0 / 6.0;
        for (k, name, category, weight, cooldown, place) in [
            (WantQuarrel, "want_quarrel", Short, q, 48, Neutral),
            (
                WantQuarrelStranger,
                "want_quarrel_stranger",
                Short,
                q,
                48,
                Outdoor,
            ),
            (
                WantQuarrelSuperior,
                "want_quarrel_superior",
                Short,
                q,
                48,
                Indoor,
            ),
            (
                WantQuarrelClient,
                "want_quarrel_client",
                Short,
                q,
                48,
                Indoor,
            ),
            (
                ScoldedByStranger,
                "scolded_by_stranger",
                Short,
                s,
                72,
                Outdoor,
            ),
            (
                ScoldedBySuperior,
                "scolded_by_superior",
                Short,
                s,
                72,
                Indoor,
            ),
            (ScoldedByClient, "scolded_by_client", Short, s, 72, Indoor),
            (HitStranger, "hit_stranger", Short, h, 14 * DAY, Outdoor),
            (HitSuperior, "hit_superior", Short, h, 14 * DAY, Indoor),
            (HitClient, "hit_client", Short, h, 14 * DAY, Indoor),
            (
                GotHitByStranger,
                "got_hit_by_stranger",
                Mid,
                h,
                14 * DAY,
                Outdoor,
            ),
            (
                GotHitBySuperior,
                "got_hit_by_superior",
                Mid,
                h,
                14 * DAY,
                Indoor,
            ),
            (
                GotHitByClient,
                "got_hit_by_client",
                Mid,
                h,
                14 * DAY,
                Indoor,
            ),
        ] {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), Some(k));
            assert!(EventKind::ALL.contains(&k), "{k:?}");
            assert_eq!(k.category(), category, "{k:?}");
            assert!((rule(k).weight - weight).abs() < E, "{k:?}");
            assert_eq!(rule(k).cooldown_hours, cooldown, "{k:?}");
            assert_eq!(k.place(), place, "{k:?}");
            assert!(k.fits(Setting::Modern) && k.fits(Setting::Fantasy), "{k:?}");
        }
        assert_eq!(conflict().count(), 13);
        assert_eq!(EventKind::ALL.len(), 92);
    }

    /// Spec 2026-11-16-prune-life-events-design.md §4.2.
    #[test]
    fn the_commute_kinds_come_up_only_on_a_trip() {
        let modern = PersonaTraits::default();
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..Default::default()
        };
        for (k, p) in [(OnTheWay, &modern), (OnTheRoad, &fantasy)] {
            let at = |history: &[PastEvent]| pick_with(p, None, 1, history, &[k], rolls(0.0, 0.0));
            assert_eq!(at(&[]), None, "{k:?} no background");
            for bg in [
                BusinessTrip,
                ShortTrip,
                LongTrip,
                HometownVisit,
                TravelingTogether,
            ] {
                assert_eq!(at(&[past(bg, 1, 48)]), Some(k), "{k:?} {bg:?}");
            }
            assert_eq!(at(&[past(Sick, 1, 48)]), None, "{k:?} not a trip");
            // Ended an hour ago: inside the follow window, still not drawn.
            assert_eq!(
                at(&[past(BusinessTrip, 25, 24)]),
                None,
                "{k:?} the trip is over"
            );
        }
    }

    #[test]
    fn she_gets_lost_only_on_a_trip() {
        let only = [GotLost];
        let p = PersonaTraits::default();
        let at = |history: &[PastEvent]| pick_with(&p, None, 1, history, &only, rolls(0.0, 0.0));
        assert_eq!(at(&[]), None, "no background");
        for bg in [ShortTrip, LongTrip, HometownVisit, TravelingTogether] {
            assert_eq!(at(&[past(bg, 1, 48)]), Some(GotLost), "{bg:?}");
        }
        for bg in [BusinessTrip, Sick] {
            assert_eq!(at(&[past(bg, 1, 48)]), None, "{bg:?}");
        }
        assert_eq!(at(&[past(ShortTrip, 72, 48)]), None, "the trip is over");
    }

    #[test]
    fn she_misses_a_ride_only_on_a_trip() {
        let only = [MissedRide];
        let p = PersonaTraits::default();
        let at = |history: &[PastEvent]| pick_with(&p, None, 1, history, &only, rolls(0.0, 0.0));
        assert_eq!(at(&[]), None, "no background");
        for bg in [
            BusinessTrip,
            ShortTrip,
            LongTrip,
            HometownVisit,
            TravelingTogether,
        ] {
            assert_eq!(at(&[past(bg, 1, 48)]), Some(MissedRide), "{bg:?}");
        }
        assert_eq!(at(&[past(Sick, 1, 48)]), None, "not a trip");
        assert_eq!(at(&[past(BusinessTrip, 72, 48)]), None, "the trip is over");
    }

    /// Spec 2026-11-19-vehicles-actions-species-design.md §2.
    const VEHICLES: [(EventKind, &str, i64, i64); 6] = [
        (OnABoat, "on_a_boat", 1, 2),
        (OnACruise, "on_a_cruise", 2, 4),
        (OnABus, "on_a_bus", 2, 4),
        (OnATrain, "on_a_train", 2, 4),
        (OnAPlane, "on_a_plane", 2, 4),
        (Driving, "driving", 1, 3),
    ];

    /// Spec 2026-12-21-together-actions-on-a-vehicle-design.md §2: the
    /// eight kinds that name what she rides, and no other.
    #[test]
    fn the_vehicles_are_the_eight_rides() {
        let rides = [
            OnABoat,
            OnACruise,
            OnABus,
            OnATrain,
            OnAPlane,
            Driving,
            OnATaxi,
            OnACarriage,
        ];
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert_eq!(k.is_vehicle(), rides.contains(&k), "{k:?}");
        }
        assert!(!OnTheWay.is_vehicle() && !OnTheRoad.is_vehicle() && !MissedRide.is_vehicle());
    }

    #[test]
    fn six_vehicle_kinds_parse_and_rule() {
        for (k, s, lo, hi) in VEHICLES {
            assert_eq!(k.as_str(), s);
            assert_eq!(EventKind::parse(s), Some(k));
            assert!(EventKind::ALL.contains(&k), "{k:?}");
            assert_eq!(k.category(), EventCategory::Mid, "{k:?}");
            assert_eq!(k.place(), Place::Outdoor, "{k:?}");
            let r = rule(k);
            assert!((r.weight - 1.0).abs() < E, "{k:?}");
            assert_eq!(r.cooldown_hours, 48, "{k:?}");
            assert_eq!(lasts(k, 0.0), Duration::hours(lo), "{k:?}");
            assert_eq!(lasts(k, 0.999), Duration::hours(hi), "{k:?}");
            assert!(
                !k.may_be_offline() && !k.is_photo() && !k.speaks_emotionally(),
                "{k:?}"
            );
            assert!(is_told(k, 1, &PersonaTraits::default()), "{k:?}");
            assert!(k.fits(Setting::Modern), "{k:?}");
            assert_eq!(k.fits(Setting::Fantasy), k == OnABoat, "{k:?}");
        }
    }

    #[test]
    fn the_vehicles_come_up_only_on_a_trip() {
        let p = PersonaTraits::default();
        for (k, ..) in VEHICLES {
            let at = |h: &[PastEvent]| pick_with(&p, None, 1, h, &[k], rolls(0.0, 0.0));
            assert_eq!(at(&[]), None, "{k:?} no background");
            for bg in [ShortTrip, LongTrip, HometownVisit, TravelingTogether] {
                assert_eq!(at(&[past(bg, 1, 48)]), Some(k), "{k:?} {bg:?}");
            }
            assert_eq!(
                at(&[past(BusinessTrip, 1, 48)]),
                (k != OnACruise).then_some(k),
                "{k:?}"
            );
            assert_eq!(at(&[past(Sick, 1, 48)]), None, "{k:?} not a trip");
            assert_eq!(
                at(&[past(ShortTrip, 72, 48)]),
                None,
                "{k:?} the trip is over"
            );
        }
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..Default::default()
        };
        for (k, ..) in VEHICLES {
            let got = pick_with(
                &fantasy,
                None,
                1,
                &[past(ShortTrip, 1, 48)],
                &[k],
                rolls(0.0, 0.0),
            );
            assert_eq!(got, (k == OnABoat).then_some(k), "{k:?}");
        }
    }

    /// Spec 2026-11-19-vehicles-actions-species-design.md §3.
    #[test]
    fn on_the_road_is_drawn_only_in_a_fantasy_world() {
        let trip = [past(ShortTrip, 1, 48)];
        let modern = PersonaTraits {
            prefer_events: vec![OnTheRoad],
            ..Default::default()
        };
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..Default::default()
        };
        assert_eq!(
            pick_with(&modern, None, 1, &trip, &[OnTheRoad], rolls(0.0, 0.0)),
            None
        );
        assert_eq!(
            pick_with(&fantasy, None, 1, &trip, &[OnTheRoad], rolls(0.0, 0.0)),
            Some(OnTheRoad)
        );
        assert_eq!(EventKind::parse("on_the_road"), Some(OnTheRoad));
        assert!(!follows(BusinessTrip, OnTheRoad));
        assert!(follows(ShortTrip, OnTheRoad));
    }

    /// A draw in `month` on her clock for `persona` at rung 3 with no needs,
    /// every other input permissive.
    fn draw_in_month(
        month: u32,
        persona: &PersonaTraits,
        history: &[PastEvent],
        allowed: &[EventKind],
        r: Rolls,
    ) -> Option<EventKind> {
        draw(
            &DrawInput {
                fkk_lately: false,
                sex_on_ovulation_day: false,
                now: now(),
                month,
                needs: None,
                intimacy_rung: 3,
                persona,
                history,
                allowed,
                ever_had_sex: false,
                romance_compatible: true,
                cycle: CycleRows::default(),
            },
            r,
        )
        .map(|d| d.kind)
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §5.
    #[test]
    fn the_two_rides_mirror_on_a_bus() {
        let p = PersonaTraits::default();
        for (k, name, lo, hi) in [
            (OnATaxi, "on_a_taxi", 1, 1),
            (OnACarriage, "on_a_carriage", 1, 3),
        ] {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), name);
            assert!(EventKind::ALL.contains(&k) && !EventKind::SPECIAL.contains(&k));
            assert_eq!(k.category(), OnABus.category(), "{k:?}");
            assert_eq!(k.category(), EventCategory::Mid, "{k:?}");
            assert!((rule(k).weight - rule(OnABus).weight).abs() < E, "{k:?}");
            assert!((rule(k).weight - 1.0).abs() < E, "{k:?}");
            assert_eq!(rule(k).cooldown_hours, rule(OnABus).cooldown_hours);
            assert_eq!(rule(k).cooldown_hours, 48, "{k:?}");
            assert_eq!(k.place(), OnABus.place(), "{k:?}");
            assert_eq!(k.place(), Place::Outdoor, "{k:?}");
            assert_eq!(needs_background(k), needs_background(OnABus), "{k:?}");
            assert_eq!(needs_background(k), needs_background(MissedRide), "{k:?}");
            assert_eq!(is_told(k, 0, &p), is_told(OnABus, 0, &p), "{k:?}");
            assert!(is_told(k, 0, &p), "{k:?}");
            assert_eq!(k.is_offline(&p), OnABus.is_offline(&p), "{k:?}");
            assert!(!k.may_be_offline(), "{k:?}");
            assert_eq!(k.is_photo(), OnABus.is_photo(), "{k:?}");
            assert!(!k.is_photo(), "{k:?}");
            assert_eq!(k.speaks_emotionally(), OnABus.speaks_emotionally());
            assert!(!k.speaks_emotionally(), "{k:?}");
            assert!(!k.is_shared(), "{k:?}");
            assert_eq!(lasts(k, 0.0), Duration::hours(lo), "{k:?}");
            assert_eq!(lasts(k, 0.999), Duration::hours(hi), "{k:?}");
            // No gate, no `follows` row, ruled out by no background.
            for rung in 0..=4 {
                assert!(passes_gate(k, rung, &p, false), "{k:?} rung {rung}");
            }
            for other in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                assert!(!follows(other, k), "{other:?} -> {k:?}");
                assert!(!rules_out(other, k), "{other:?} -> {k:?}");
            }
            // Nameable in `prefer_events`, as every `mid` kind is.
            let fond = PersonaTraits {
                prefer_events: vec![k],
                ..Default::default()
            };
            assert!((preference_factor(k, &fond) - PREFERENCE_FACTOR).abs() < E);
        }
        assert!(OnATaxi.fits(Setting::Modern) && !OnATaxi.fits(Setting::Fantasy));
        assert!(OnACarriage.fits(Setting::Fantasy) && !OnACarriage.fits(Setting::Modern));
    }

    #[test]
    fn the_two_rides_come_up_on_any_trip_in_their_own_world() {
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..Default::default()
        };
        for (k, p, other) in [
            (OnATaxi, PersonaTraits::default(), &fantasy),
            (OnACarriage, fantasy.clone(), &PersonaTraits::default()),
        ] {
            let at = |p: &PersonaTraits, h: &[PastEvent]| {
                pick_with(p, None, 1, h, &[k], rolls(0.0, 0.0))
            };
            assert_eq!(at(&p, &[]), None, "{k:?} no background");
            for bg in [
                BusinessTrip,
                ShortTrip,
                LongTrip,
                HometownVisit,
                TravelingTogether,
            ] {
                assert_eq!(at(&p, &[past(bg, 1, 48)]), Some(k), "{k:?} {bg:?}");
                assert_eq!(at(other, &[past(bg, 1, 48)]), None, "{k:?} {bg:?} other");
            }
            assert_eq!(at(&p, &[past(Sick, 1, 48)]), None, "{k:?} not a trip");
            assert_eq!(
                at(&p, &[past(ShortTrip, 72, 48)]),
                None,
                "{k:?} the trip is over"
            );
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §6.1.
    #[test]
    fn makeup_and_changing_are_hers_alone() {
        let her = female();
        let him = PersonaTraits::default();
        for (k, name, weight, cooldown) in [
            (DoingMakeup, "doing_makeup", 2.0, 24),
            (ChangingClothes, "changing_clothes", 2.0, 12),
        ] {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), name);
            assert!(EventKind::ALL.contains(&k) && !EventKind::SPECIAL.contains(&k));
            assert_eq!(k.category(), EventCategory::Short, "{k:?}");
            assert_eq!(k.place(), Place::Indoor, "{k:?}");
            assert_eq!(needs_background(k), None, "{k:?}");
            assert!((rule(k).weight - weight).abs() < E, "{k:?}");
            assert_eq!(rule(k).cooldown_hours, cooldown, "{k:?}");
            assert_eq!(lasts(k, 0.0), Duration::minutes(30), "{k:?}");
            assert_eq!(lasts(k, 0.999), Duration::minutes(30), "{k:?}");
            assert!(is_told(k, 0, &her), "{k:?}");
            assert!(!k.is_offline(&her) && !k.may_be_offline(), "{k:?}");
            assert!(!k.is_photo() && !k.speaks_emotionally(), "{k:?}");
            assert!(!k.is_shared(), "{k:?}");
            assert_eq!(k.together_group(), None, "{k:?}");
            for rung in [1, 3] {
                assert!(passes_gate(k, rung, &her, false), "{k:?} rung {rung}");
                assert!(!passes_gate(k, rung, &him, true), "{k:?} rung {rung}");
            }
            for background in [Hospitalized, PostSurgery, TravelingTogether] {
                assert!(!rules_out(background, k), "{background:?} -> {k:?}");
            }
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §6.2: half undone while she changes, whatever her
    /// `decorum`; while she does her makeup unless it is `love`; no other
    /// kind. The labels stay plain: no fkk undress.
    #[test]
    fn decorum_love_keeps_her_dressed_only_for_makeup() {
        for decorum in [Taste::Love, Taste::Neutral, Taste::Dislike] {
            assert_eq!(
                ChangingClothes.dressing_undress(decorum),
                Some(Undress::Half),
                "{decorum:?}"
            );
            let makeup = (decorum != Taste::Love).then_some(Undress::Half);
            assert_eq!(DoingMakeup.dressing_undress(decorum), makeup, "{decorum:?}");
            for k in [Reading, Showering, JoggingTogether, Strip] {
                assert_eq!(k.dressing_undress(decorum), None, "{k:?}");
            }
        }
        for k in [DoingMakeup, ChangingClothes] {
            for compatible in [true, false] {
                assert_eq!(k.undressed_by_fkk(true, compatible), None, "{k:?}");
            }
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §6.1: she changes clothes only where there are
    /// clothes; she does her makeup everywhere.
    #[test]
    fn changing_clothes_needs_clothes() {
        for s in Setting::ALL {
            assert_eq!(ChangingClothes.fits(s), s.has_clothes(), "{s:?}");
            assert!(DoingMakeup.fits(s), "{s:?}");
        }
    }

    /// `kind` started `started` minutes ago and lasting `lasts` minutes.
    fn past_minutes(kind: EventKind, started: i64, lasts: i64) -> PastEvent {
        let started_at = now() - Duration::minutes(started);
        PastEvent {
            kind,
            started_at,
            ends_at: started_at + Duration::minutes(lasts),
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §7: thunder only while rain is her newest event and
    /// ended within the hour.
    #[test]
    fn thunder_needs_rain_to_be_her_newest_event() {
        let thunder = |history: &[PastEvent]| pick(history, &[Thundering], rolls(0.0, 0.0));
        // Rain of an hour that ended 1, 60 and 61 minutes ago.
        assert_eq!(thunder(&[past_minutes(Raining, 61, 60)]), Some(Thundering));
        assert_eq!(thunder(&[past_minutes(Raining, 120, 60)]), Some(Thundering));
        assert_eq!(thunder(&[past_minutes(Raining, 121, 60)]), None);
        // Something started after the rain: no thunder.
        let rain = past_minutes(Raining, 70, 60);
        assert_eq!(thunder(&[rain, past_minutes(Reading, 5, 2)]), None);
        assert_eq!(thunder(&[rain, past_minutes(ShortTrip, 5, 24 * 60)]), None);
        // A trip that began before the rain and is still under way leaves
        // the rain her newest event.
        assert_eq!(
            thunder(&[past_minutes(ShortTrip, 24 * 60, 48 * 60), rain]),
            Some(Thundering)
        );
        // No rain, or snow: no thunder.
        assert_eq!(thunder(&[]), None);
        assert_eq!(thunder(&[past_minutes(Snowing, 70, 60)]), None);
    }

    /// §7: rain weighs thunder three times while it is live.
    #[test]
    fn rain_weighs_thunder_three_times() {
        let rain = [past_minutes(Raining, 70, 60)];
        assert!((follow_factor(Thundering, &rain, None, now()) - FOLLOW_FACTOR).abs() < E);
        assert!(follows(Raining, Thundering));
        assert!((follow_factor(Thundering, &[], None, now()) - 1.0).abs() < E);
    }

    /// §7: short, told, neutral, every world, no gate.
    #[test]
    fn thunder_is_short_and_told() {
        let p = PersonaTraits::default();
        let k = Thundering;
        assert_eq!(k.as_str(), "thundering");
        assert_eq!(EventKind::parse("thundering"), Some(k));
        assert_eq!(serde_json::to_value(k).unwrap(), "thundering");
        assert!(EventKind::ALL.contains(&k) && !EventKind::SPECIAL.contains(&k));
        assert_eq!(k.category(), EventCategory::Short);
        assert_eq!(k.place(), Place::Neutral);
        assert_eq!(needs_background(k), None);
        assert!((rule(k).weight - 2.0).abs() < E);
        assert_eq!(rule(k).cooldown_hours, 24);
        assert_eq!(lasts(k, 0.0), Duration::minutes(30));
        assert_eq!(lasts(k, 0.999), Duration::minutes(30));
        assert!(is_told(k, 0, &p));
        assert!(!k.is_offline(&p) && !k.may_be_offline());
        assert!(!k.is_photo() && !k.speaks_emotionally() && !k.is_shared());
        for s in Setting::ALL {
            assert!(k.fits(s), "{s:?}");
        }
        for rung in 0..=4 {
            assert!(passes_gate(k, rung, &p, false), "rung {rung}");
        }
        for other in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert!(!rules_out(other, k), "{other:?}");
        }
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §4.
    #[test]
    fn rain_and_snow_are_short_and_told() {
        let p = PersonaTraits::default();
        for (k, name, weight, cooldown) in
            [(Raining, "raining", 2.0, 24), (Snowing, "snowing", 1.0, 48)]
        {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), name);
            assert!(EventKind::ALL.contains(&k) && !EventKind::SPECIAL.contains(&k));
            assert_eq!(k.category(), EventCategory::Short, "{k:?}");
            assert_eq!(k.place(), Place::Neutral, "{k:?}");
            assert!(k.fits(Setting::Modern) && k.fits(Setting::Fantasy), "{k:?}");
            assert_eq!(needs_background(k), None, "{k:?}");
            assert!((rule(k).weight - weight).abs() < E, "{k:?}");
            assert_eq!(rule(k).cooldown_hours, cooldown, "{k:?}");
            assert_eq!(lasts(k, 0.0), Duration::hours(1), "{k:?}");
            assert_eq!(lasts(k, 0.999), Duration::hours(1), "{k:?}");
            assert!(is_told(k, 0, &p), "{k:?}");
            assert!(!k.is_offline(&p) && !k.may_be_offline(), "{k:?}");
            assert!(!k.is_photo() && !k.speaks_emotionally(), "{k:?}");
            assert!(!k.is_shared(), "{k:?}");
            for rung in 0..=4 {
                assert!(passes_gate(k, rung, &p, false), "{k:?} rung {rung}");
            }
            // Ruled out by no background (she sees it from a hospital window
            // too), and no row leads to it.
            for other in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                assert!(!follows(other, k), "{other:?} -> {k:?}");
                assert!(!rules_out(other, k), "{other:?} -> {k:?}");
            }
            // The cooldown holds to the hour (in January, when snow is in season).
            let at = |ago: i64| {
                draw_in_month(1, &p, &[past(k, ago, 1)], &[k], rolls(0.0, 0.0)).is_some()
            };
            assert!(!at(cooldown - 1), "{k:?} cooling");
            assert!(at(cooldown), "{k:?} cooled");
        }
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §4: snow is drawn only in December, January and February on her clock,
    /// whatever the caller names; rain has no season.
    #[test]
    fn snow_falls_only_in_winter_months() {
        let modern = PersonaTraits::default();
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..Default::default()
        };
        for month in 1..=12 {
            let winter = matches!(month, 12 | 1 | 2);
            for p in [&modern, &fantasy] {
                for r in [rolls(0.0, 0.0), rolls(0.99, 0.99)] {
                    assert_eq!(
                        draw_in_month(month, p, &[], &[Snowing], r),
                        winter.then_some(Snowing),
                        "month {month}"
                    );
                    assert_eq!(
                        draw_in_month(month, p, &[], &[Raining], r),
                        Some(Raining),
                        "month {month}"
                    );
                }
            }
        }
        // Naming both, out of season only the rain is left; in season they
        // share the category by weight, 2 : 1 in `ALL` order.
        for r in [rolls(0.0, 0.0), rolls(0.99, 0.99)] {
            assert_eq!(
                draw_in_month(7, &modern, &[], &[Snowing, Raining], r),
                Some(Raining)
            );
        }
        assert_eq!(
            draw_in_month(12, &modern, &[], &[Snowing, Raining], rolls(0.99, 0.66)),
            Some(Raining)
        );
        assert_eq!(
            draw_in_month(12, &modern, &[], &[Snowing, Raining], rolls(0.99, 0.67)),
            Some(Snowing)
        );
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §2: `reading` weighs `reading`, `narcissistic` weighs `taking_selfie`,
    /// `fear_heat` weighs the two kinds that go into the heat.
    #[test]
    fn the_trait_factors() {
        let with = |reading, narcissistic, fear_heat| PersonaTraits {
            reading,
            narcissistic,
            fear_heat,
            ..Default::default()
        };
        let third = 1.0 / PREFERENCE_FACTOR;
        let f = trait_factor;
        assert!((f(Reading, &with(Taste::Love, false, false)) - 3.0).abs() < E);
        assert!((f(Reading, &with(Taste::Dislike, false, false)) - third).abs() < E);
        assert!((f(Reading, &with(Taste::Neutral, false, false)) - 1.0).abs() < E);
        assert!((f(TakingSelfie, &with(Taste::Neutral, true, false)) - 3.0).abs() < E);
        assert!((f(TakingSelfie, &with(Taste::Neutral, false, false)) - 1.0).abs() < E);
        for k in [WantHotSpring, WantSauna] {
            assert!(
                (f(k, &with(Taste::Neutral, false, true)) - third).abs() < E,
                "{k:?}"
            );
            assert!(
                (f(k, &with(Taste::Neutral, false, false)) - 1.0).abs() < E,
                "{k:?}"
            );
        }
        // Each key moves only its own kinds, and a default card moves none.
        let all = with(Taste::Love, true, true);
        let dislikes = with(Taste::Dislike, true, true);
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert!((f(k, &PersonaTraits::default()) - 1.0).abs() < E, "{k:?}");
            if !matches!(k, Reading | TakingSelfie | WantHotSpring | WantSauna) {
                assert!((f(k, &all) - 1.0).abs() < E, "{k:?}");
                assert!((f(k, &dislikes) - 1.0).abs() < E, "{k:?}");
            }
        }
        // The keys do not cross: `narcissistic` leaves `reading` alone, and
        // `reading: love` leaves the selfie and the heat alone.
        assert!((f(Reading, &with(Taste::Neutral, true, true)) - 1.0).abs() < E);
        assert!((f(TakingSelfie, &with(Taste::Love, false, true)) - 1.0).abs() < E);
        assert!((f(WantSauna, &with(Taste::Love, true, false)) - 1.0).abs() < E);
    }

    #[test]
    fn the_trait_factors_reach_the_draw() {
        let pick = |p: &PersonaTraits, allowed: &[EventKind], kind: f64| {
            pick_with(p, None, 3, &[], allowed, rolls(0.0, kind))
        };
        // `reading` 2 and `gaming` 2, in `ALL` order: 2 : 2 neutral, 6 : 2
        // with `love`, 2/3 : 2 with `dislike`.
        let reader = |reading| PersonaTraits {
            reading,
            ..Default::default()
        };
        let both = [Reading, Gaming];
        assert_eq!(pick(&reader(Taste::Neutral), &both, 0.6), Some(Gaming));
        assert_eq!(pick(&reader(Taste::Love), &both, 0.6), Some(Reading));
        assert_eq!(pick(&reader(Taste::Neutral), &both, 0.3), Some(Reading));
        assert_eq!(pick(&reader(Taste::Dislike), &both, 0.3), Some(Gaming));
        // `admiring_scenery` 2 then `taking_selfie` 2.
        let vain = |narcissistic| PersonaTraits {
            narcissistic,
            ..Default::default()
        };
        let both = [AdmiringScenery, TakingSelfie];
        assert_eq!(pick(&vain(false), &both, 0.3), Some(AdmiringScenery));
        assert_eq!(pick(&vain(true), &both, 0.3), Some(TakingSelfie));
        // `admiring_scenery` 2 then `want_hot_spring` 1: a third of it with
        // `fear_heat`.
        let wary = |fear_heat| PersonaTraits {
            fear_heat,
            ..Default::default()
        };
        let both = [AdmiringScenery, WantHotSpring];
        assert_eq!(pick(&wary(false), &both, 0.7), Some(WantHotSpring));
        assert_eq!(pick(&wary(true), &both, 0.7), Some(AdmiringScenery));
    }

    /// Spec 2026-11-19-vehicles-actions-species-design.md §5.
    #[test]
    fn a_machine_never_draws_the_period_kinds() {
        let machine = PersonaTraits {
            machine: true,
            period: false,
            ..female()
        };
        // Even an anchor inside the scare window gives a machine nothing.
        let cycle = cycle_of(due_tomorrow());
        for k in [Period, PeriodScare, PregnancyScare] {
            let cycle = if k == Period {
                CycleRows::default()
            } else {
                cycle
            };
            let kind = |p: &PersonaTraits| {
                draw_cycle(p, cycle, &[], &[k], 3, rolls(0.0, 0.0)).map(|d| d.kind)
            };
            assert_eq!(kind(&machine), None, "{k:?}");
            assert_eq!(kind(&female()), Some(k), "{k:?}");
        }
        for k in [Sick, SawBag] {
            assert_eq!(
                pick_with(&machine, None, 3, &[], &[k], rolls(0.0, 0.0)),
                Some(k),
                "{k:?}"
            );
        }
    }

    /// Spec 2026-11-20-together-actions-state-in-picture-and-genome-routes-
    /// design.md §4.
    #[test]
    fn using_toilet_is_a_drawn_half_hour_indoor_short_kind() {
        assert_eq!(UsingToilet.as_str(), "using_toilet");
        assert_eq!(EventKind::parse("using_toilet"), Some(UsingToilet));
        assert_eq!(serde_json::to_value(UsingToilet).unwrap(), "using_toilet");
        assert!(EventKind::ALL.contains(&UsingToilet));
        assert!(!EventKind::SPECIAL.contains(&UsingToilet));
        assert_eq!(UsingToilet.category(), EventCategory::Short);
        assert_eq!(UsingToilet.place(), Place::Indoor);
        let r = rule(UsingToilet);
        assert!((r.weight - 1.0).abs() < E);
        assert_eq!(r.cooldown_hours, 12);
        assert_eq!(lasts(UsingToilet, 0.0), Duration::minutes(30));
        assert_eq!(lasts(UsingToilet, 0.99), Duration::minutes(30));
    }

    #[test]
    fn using_toilet_fits_both_worlds_and_is_told_not_offline() {
        assert!(UsingToilet.fits(Setting::Modern));
        assert!(UsingToilet.fits(Setting::Fantasy));
        let none = PersonaTraits::default();
        assert!(!UsingToilet.is_offline(&none));
        assert!(!UsingToilet.may_be_offline());
        assert!(!UsingToilet.is_photo());
        assert!(!UsingToilet.speaks_emotionally());
        assert!(!UsingToilet.is_false_alarm());
        assert!(!UsingToilet.is_background());
        assert!(!offline_kinds(&none).contains(&UsingToilet));
        for rung in 0..=3 {
            assert!(is_told(UsingToilet, rung, &none), "rung {rung}");
            assert!(is_told(UsingToilet, rung, &female()), "rung {rung}");
        }
        for persona in [PersonaTraits::default(), female()] {
            for rung in 0..=3 {
                assert_eq!(
                    pick_with(&persona, None, rung, &[], &[UsingToilet], rolls(0.0, 0.0)),
                    Some(UsingToilet),
                    "rung {rung}"
                );
            }
        }
        let fantasy = PersonaTraits {
            setting: Setting::Fantasy.into(),
            ..Default::default()
        };
        assert_eq!(
            pick_with(&fantasy, None, 0, &[], &[UsingToilet], rolls(0.0, 0.0)),
            Some(UsingToilet)
        );
    }

    #[test]
    fn using_toilet_has_no_follow_on() {
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert!(!follows(k, UsingToilet), "{k:?}");
            assert!(!follows(UsingToilet, k), "{k:?}");
        }
    }

    /// Spec 2026-11-20-together-actions-state-in-picture-and-genome-routes-
    /// design.md §4.
    #[test]
    fn a_machine_never_draws_using_toilet() {
        for (species, traits) in [
            (
                "machine",
                PersonaTraits {
                    machine: true,
                    ..Default::default()
                },
            ),
            (
                "female machine",
                PersonaTraits {
                    machine: true,
                    ..female()
                },
            ),
        ] {
            assert_eq!(
                pick_with(&traits, None, 3, &[], &[UsingToilet], rolls(0.0, 0.0)),
                None,
                "{species}"
            );
        }
        for traits in [PersonaTraits::default(), female()] {
            assert_eq!(
                pick_with(&traits, None, 3, &[], &[UsingToilet], rolls(0.0, 0.0)),
                Some(UsingToilet)
            );
        }
        // A machine still draws any other short kind.
        let machine = PersonaTraits {
            machine: true,
            ..Default::default()
        };
        assert_eq!(
            pick_with(&machine, None, 3, &[], &[Bathing], rolls(0.0, 0.0)),
            Some(Bathing)
        );
    }

    #[test]
    fn the_period_trait_gates_period_and_its_scare() {
        let no_period = PersonaTraits {
            period: false,
            ..female()
        };
        // The trait alone decides, not gender: a persona the card gives a
        // period draws it.
        let card_period = PersonaTraits {
            period: true,
            ..Default::default()
        };
        for k in [Period, PeriodScare] {
            // The scare also needs an anchor whose due moment is near.
            let cycle = if k == Period {
                CycleRows::default()
            } else {
                cycle_of(due_tomorrow())
            };
            let kind = |p: &PersonaTraits| {
                draw_cycle(p, cycle, &[], &[k], 3, rolls(0.0, 0.0)).map(|d| d.kind)
            };
            assert_eq!(kind(&no_period), None, "{k:?}");
            assert_eq!(kind(&card_period), Some(k), "{k:?}");
        }
        // `pregnancy_scare` keeps reading gender.
        assert_eq!(
            pick_with(
                &card_period,
                None,
                3,
                &[],
                &[PregnancyScare],
                rolls(0.0, 0.0)
            ),
            None
        );
        assert_eq!(
            pick_with(&no_period, None, 3, &[], &[PregnancyScare], rolls(0.0, 0.0)),
            Some(PregnancyScare)
        );
    }

    #[test]
    fn cycle_health_is_the_health_of_a_persona_with_a_period() {
        assert_eq!(PersonaTraits::default().cycle_health(), None);
        for health in [Health::Weak, Health::Normal, Health::Strong] {
            let traits = PersonaTraits {
                health,
                period: true,
                ..Default::default()
            };
            assert_eq!(traits.cycle_health(), Some(health));
            let none = PersonaTraits {
                health,
                ..Default::default()
            };
            assert_eq!(none.cycle_health(), None);
        }
    }

    #[test]
    fn slots() {
        for k in [Period, PeriodScare] {
            assert_eq!(k.slot(), Slot::Cycle, "{k:?}");
        }
        for k in [Sick, LongTrip, TravelingTogether] {
            assert_eq!(k.slot(), Slot::Background, "{k:?}");
        }
        for k in [PregnancyScare, Napping, OnADate] {
            assert_eq!(k.slot(), Slot::Foreground, "{k:?}");
        }
        // The four slots partition every kind, `ALL` and `SPECIAL` alike.
        let mut all: Vec<EventKind> = EventKind::ALL
            .into_iter()
            .chain(EventKind::SPECIAL)
            .collect();
        let mut parted: Vec<EventKind> = [
            Slot::Foreground,
            Slot::Together,
            Slot::Background,
            Slot::Cycle,
        ]
        .into_iter()
        .flat_map(kinds_in)
        .collect();
        all.sort_by_key(|k| k.as_str());
        parted.sort_by_key(|k| k.as_str());
        assert_eq!(all, parted);
        // A slot other than the cycle still follows the category.
        for k in kinds_in(Slot::Background) {
            assert!(k.is_background(), "{k:?}");
        }
        assert!(Period.is_background());
    }

    /// Every kind a together action places (spec 2026-12-28-together-events-
    /// as-a-cooldown-design.md §5).
    fn together_kinds() -> impl Iterator<Item = EventKind> {
        EventKind::ALL
            .into_iter()
            .chain(EventKind::SPECIAL)
            .filter(|k| k.together_group().is_some())
    }

    #[test]
    fn the_together_slot_holds_every_together_kind_but_sex_and_sleep() {
        for k in together_kinds() {
            let want = if matches!(k, HavingSexTogether | AsleepTogether) {
                Slot::Foreground
            } else {
                Slot::Together
            };
            assert_eq!(k.slot(), want, "{k:?}");
        }
        for k in kinds_in(Slot::Together) {
            assert!(k.together_group().is_some(), "{k:?}");
        }
        assert!(Slot::Foreground.is_incident() && Slot::Together.is_incident());
        assert!(!Slot::Background.is_incident() && !Slot::Cycle.is_incident());
    }

    #[test]
    fn every_kind_of_the_together_slot_lasts_thirty_minutes() {
        for roll in [0.0, 0.999] {
            for k in kinds_in(Slot::Together)
                .into_iter()
                .chain([HavingSexTogether])
            {
                assert_eq!(lasts(k, roll), Duration::minutes(30), "{k:?}");
            }
        }
        assert_eq!(lasts(AsleepTogether, 0.0), Duration::hours(1));
        assert_eq!(lasts(AsleepTogether, 0.999_999), Duration::hours(4));
    }

    /// §6: outdoor, thrill, passion and water play.
    #[test]
    fn the_kinds_told_to_the_scene_tasks() {
        for k in together_kinds() {
            let want = matches!(
                k.together_group(),
                Some(ActionGroup::Outdoor | ActionGroup::Thrill | ActionGroup::Sex)
            ) || k == FreeDivingTogether;
            assert_eq!(k.told_to_scene(), want, "{k:?}");
        }
        for k in [
            HikingTogether,
            SkiingTogether,
            BodyWashingTogether,
            SwimmingTogether,
            FreeDivingTogether,
        ] {
            assert!(k.told_to_scene(), "{k:?}");
        }
        for k in [
            EatingTogether,
            ShoweringTogether,
            HotSpringTogether,
            NakedHotSpringTogether,
            SaunaTogether,
            NakedHikingTogether,
            Reading,
        ] {
            assert!(!k.told_to_scene(), "{k:?}");
        }
    }

    #[test]
    fn nothing_is_drawn_for_thirty_minutes_after_a_together_action() {
        let at = |minutes: i64| {
            let h = [past_minutes(EatingTogether, minutes, 30)];
            pick(&h, &EventKind::ALL, rolls(0.5, 0.5))
        };
        assert_eq!(at(1), None);
        assert_eq!(at(29), None);
        assert!(at(31).is_some());
    }

    /// Spec 2026-11-28-dance-massage-and-passion-actions-design.md §4.2, §5.
    #[test]
    fn the_three_dance_and_massage_kinds() {
        use EventKind::*;
        for (k, name) in [
            (NakedDancingTogether, "naked_dancing_together"),
            (MassagingTogether, "massaging_together"),
            (NakedMassagingTogether, "naked_massaging_together"),
        ] {
            assert!(EventKind::SPECIAL.contains(&k), "{k:?}");
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), Some(k));
            assert_eq!(k.category(), EventCategory::Short, "{k:?}");
            assert_eq!(k.place(), Place::Neutral, "{k:?}");
            assert!(k.fits(Setting::Modern) && k.fits(Setting::Fantasy), "{k:?}");
            assert!(!k.is_wet(), "{k:?}");
            assert!(k.is_shared(), "{k:?}");
        }
        assert!(EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&NakedDancingTogether));
        assert!(EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&NakedMassagingTogether));
        assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&MassagingTogether));
    }

    #[test]
    fn the_dance_taste_reads_its_three_values() {
        assert_eq!(Taste::parse("love"), Some(Taste::Love));
        assert_eq!(Taste::parse("neutral"), Some(Taste::Neutral));
        assert_eq!(Taste::parse("dislike"), Some(Taste::Dislike));
        for other in ["LOVE", "like", "hate", ""] {
            assert_eq!(Taste::parse(other), None, "{other}");
        }
        assert_eq!(Taste::default(), Taste::Neutral);
        assert_eq!(PersonaTraits::default().dance, Taste::Neutral);
        assert_eq!(PersonaTraits::default().naturism, Taste::Neutral);
        assert_eq!(PersonaTraits::default().risky, Taste::Neutral);
    }

    /// Six together kinds that mirror existing ones (spec
    /// 2026-11-28-dives-ski-and-surf-together-design.md): each has every
    /// property of its model but its name, for a nude kind its clothed
    /// counterpart and, for the clothed ski, its group (thrill).
    #[test]
    fn the_dives_the_ski_and_the_surf_mirror_their_models() {
        use EventKind::*;
        let persona = PersonaTraits::default();
        for (kind, wire, model) in [
            (
                ScubaDivingTogether,
                "scuba_diving_together",
                SwimmingTogether,
            ),
            (SurfingTogether, "surfing_together", SwimmingTogether),
            // Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
            // windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §8.
            (
                WindsurfingTogether,
                "windsurfing_together",
                SwimmingTogether,
            ),
            (SkiingTogether, "skiing_together", HikingTogether),
            (
                FreeDivingTogether,
                "free_diving_together",
                NakedHotSpringTogether,
            ),
        ] {
            assert_eq!(kind.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(kind));
            assert!(
                EventKind::SPECIAL.contains(&kind),
                "{kind:?} is placed, never drawn"
            );
            assert!(!EventKind::ALL.contains(&kind), "{kind:?} is never drawn");
            // The one property the clothed ski does not take from its model:
            // it is thrill (spec 2026-12-05-fkk-and-thrill-moves-design.md §4).
            let group = if kind == SkiingTogether {
                Some(ActionGroup::Thrill)
            } else {
                model.together_group()
            };
            assert_eq!(kind.together_group(), group, "{kind:?}");
            assert_eq!(kind.category(), model.category(), "{kind:?}");
            assert_eq!(kind.slot(), model.slot(), "{kind:?}");
            assert_eq!(kind.place(), model.place(), "{kind:?}");
            assert_eq!(kind.is_wet(), model.is_wet(), "{kind:?}");
            assert_eq!(kind.is_shared(), model.is_shared(), "{kind:?}");
            assert_eq!(
                kind.is_offline(&persona),
                model.is_offline(&persona),
                "{kind:?}"
            );
            assert_eq!(
                kind.speaks_emotionally(),
                model.speaks_emotionally(),
                "{kind:?}"
            );
            for roll in [0.0, 1.0] {
                assert_eq!(lasts(kind, roll), lasts(model, roll), "{kind:?}");
            }
            assert_eq!(
                EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&kind),
                EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&model),
                "{kind:?}"
            );
            assert_eq!(
                EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&kind),
                EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&model),
                "{kind:?}"
            );
        }
        assert_eq!(
            FreeDivingTogether.clothed_counterpart(),
            Some(ScubaDivingTogether)
        );
        for clothed in [
            ScubaDivingTogether,
            SurfingTogether,
            WindsurfingTogether,
            SkiingTogether,
        ] {
            let group = if clothed == SkiingTogether {
                ActionGroup::Thrill
            } else {
                ActionGroup::Outdoor
            };
            assert_eq!(clothed.clothed_counterpart(), None);
            assert_eq!(clothed.together_group(), Some(group), "{clothed:?}");
        }
    }

    #[test]
    fn fkk_undresses_by_kind_and_pair() {
        use Undress::*;
        let cases = [
            (JoggingTogether, true, Some(Half)),
            (JoggingTogether, false, None),
            (WalkingTogether, true, Some(Naked)),
            (WalkingTogether, false, Some(Naked)),
            (ScubaDivingTogether, true, Some(Half)),
            (SurfingTogether, true, Some(Naked)),
            (SurfingTogether, false, Some(Naked)),
            // Windsurfing has no naked counterpart (spec 2026-12-13-five-
            // accessories-shoes-six-card-keys-two-worlds-windsurf-five-life-
            // events-served-model-and-card-v1-7-3-design.md §8).
            (WindsurfingTogether, true, Some(Naked)),
            (WindsurfingTogether, false, Some(Naked)),
            (CommittingCrimeTogether, false, Some(Naked)),
            (UsingToiletTogether, false, Some(Naked)),
            (CustomTogether, false, Some(Naked)),
            (FreeDivingTogether, true, None),
            (HavingSexTogether, true, None),
            (Reading, true, None),
        ];
        for (kind, compatible, want) in cases {
            assert_eq!(
                kind.undressed_by_fkk(true, compatible),
                want,
                "{kind:?} {compatible}"
            );
            assert_eq!(kind.undressed_by_fkk(false, compatible), None, "{kind:?}");
        }
    }

    #[test]
    fn the_kinds_with_a_naked_counterpart_are_the_nine() {
        let have: Vec<_> = EventKind::SPECIAL
            .into_iter()
            .filter(|k| k.has_naked_counterpart())
            .collect();
        assert_eq!(have.len(), 9);
        for k in [
            JoggingTogether,
            HikingTogether,
            ScubaDivingTogether,
            HotSpringTogether,
            YogaTogether,
            HorseRidingTogether,
            DancingTogether,
            MassagingTogether,
            CatchingFishTogether,
        ] {
            assert!(k.has_naked_counterpart(), "{k:?}");
        }
        assert!(!WindsurfingTogether.has_naked_counterpart());
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §4: each of the four has every property of the kind it mirrors. None
    /// is drawn, world-bound or in water.
    #[test]
    fn the_four_together_kinds_of_v2_11_3_mirror_their_models() {
        for (kind, model, wire) in [
            (FarmingTogether, CampingTogether, "farming_together"),
            (
                CatchingFishTogether,
                HikingTogether,
                "catching_fish_together",
            ),
            (
                NakedCatchingFishTogether,
                NakedHikingTogether,
                "naked_catching_fish_together",
            ),
            (
                EatingSeafoodTogether,
                BarbecuingTogether,
                "eating_seafood_together",
            ),
        ] {
            assert_eq!(kind.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(kind));
            assert!(EventKind::SPECIAL.contains(&kind) && !EventKind::ALL.contains(&kind));
            // Seafood stays general; the barbecue it mirrors is in the outdoor
            // group (spec 2026-12-14-outdoor-group-design.md §2).
            let group = if kind == EatingSeafoodTogether {
                Some(ActionGroup::General)
            } else {
                model.together_group()
            };
            assert_eq!(kind.together_group(), group, "{kind:?}");
            assert_eq!(kind.category(), model.category(), "{kind:?}");
            assert_eq!(kind.slot(), model.slot(), "{kind:?}");
            assert_eq!(kind.place(), model.place(), "{kind:?}");
            assert_eq!(kind.is_shared(), model.is_shared(), "{kind:?}");
            assert!(!kind.speaks_emotionally(), "{kind:?}");
            for roll in [0.0, 0.5, 0.99] {
                assert_eq!(lasts(kind, roll), lasts(model, roll), "{kind:?}");
            }
            assert_eq!(
                kind.has_naked_counterpart(),
                model.has_naked_counterpart(),
                "{kind:?}"
            );
            for compatible in [true, false] {
                assert_eq!(
                    kind.undressed_by_fkk(true, compatible),
                    model.undressed_by_fkk(true, compatible),
                    "{kind:?} {compatible}"
                );
            }
            assert_eq!(
                EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&kind),
                EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&model),
                "{kind:?}"
            );
            assert!(!EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&kind));
            assert!(!EventKind::SEX.contains(&kind));
            assert!(!kind.is_wet(), "{kind:?}");
            assert!(!kind.may_be_offline(), "{kind:?}");
            for s in Setting::ALL {
                assert!(kind.fits(s), "{kind:?} fits {s:?}");
            }
            for rung in 0..=5 {
                assert!(
                    !is_told(kind, rung, &PersonaTraits::default()),
                    "rung {rung}"
                );
            }
        }
        for (k, group) in [
            (FarmingTogether, ActionGroup::Outdoor),
            (CatchingFishTogether, ActionGroup::Outdoor),
            (EatingSeafoodTogether, ActionGroup::General),
        ] {
            assert_eq!(k.together_group(), Some(group), "{k:?}");
            assert_eq!(k.clothed_counterpart(), None, "{k:?}");
        }
        assert_eq!(
            NakedCatchingFishTogether.together_group(),
            Some(ActionGroup::Nude)
        );
        assert_eq!(
            NakedCatchingFishTogether.clothed_counterpart(),
            Some(CatchingFishTogether)
        );
        // Catching fish is half-and-half under `fkk` for a compatible pair,
        // as a hike is; farming and seafood have no naturism counterpart.
        assert_eq!(
            CatchingFishTogether.undressed_by_fkk(true, true),
            Some(Undress::Half)
        );
        assert_eq!(CatchingFishTogether.undressed_by_fkk(true, false), None);
        for k in [FarmingTogether, EatingSeafoodTogether] {
            assert_eq!(k.undressed_by_fkk(true, false), Some(Undress::Naked));
        }
    }

    /// Spec 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
    /// design.md §2: each of the seven has every property of the kind it
    /// mirrors, but the ones the spec names. None has a naturism twin, so
    /// `fkk` leaves both of them bare whatever the pair. Sunbathing is a dry
    /// swim, in the outdoor group with it (spec 2026-12-14-outdoor-group-
    /// design.md §2).
    #[test]
    fn the_seven_together_kinds_of_v2_10_2_mirror_their_models() {
        for (kind, model, wire) in [
            (DiscoTogether, AdventuringTogether, "disco_together"),
            (
                RockClimbingTogether,
                SkiingTogether,
                "rock_climbing_together",
            ),
            (
                EatingMushroomsTogether,
                AdventuringTogether,
                "eating_mushrooms_together",
            ),
            (SunbathingTogether, SwimmingTogether, "sunbathing_together"),
            (
                HouseViewingTogether,
                WalkingTogether,
                "house_viewing_together",
            ),
            (
                EatingHotpotTogether,
                DrinkingTogether,
                "eating_hotpot_together",
            ),
            (
                OnHighSpeedRailTogether,
                HikingTogether,
                "on_high_speed_rail_together",
            ),
        ] {
            assert_eq!(kind.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(kind));
            assert!(EventKind::SPECIAL.contains(&kind) && !EventKind::ALL.contains(&kind));
            // House viewing and the train stay general; the walk and the
            // hike they mirror are in the outdoor group (spec
            // 2026-12-14-outdoor-group-design.md §2).
            let group = if matches!(kind, HouseViewingTogether | OnHighSpeedRailTogether) {
                Some(ActionGroup::General)
            } else {
                model.together_group()
            };
            assert_eq!(kind.together_group(), group, "{kind:?}");
            assert_eq!(kind.category(), model.category(), "{kind:?}");
            assert_eq!(kind.slot(), model.slot(), "{kind:?}");
            assert_eq!(kind.place(), model.place(), "{kind:?}");
            assert_eq!(kind.is_shared(), model.is_shared(), "{kind:?}");
            assert_eq!(
                kind.speaks_emotionally(),
                model.speaks_emotionally(),
                "{kind:?}"
            );
            for roll in [0.0, 0.5, 1.0] {
                assert_eq!(lasts(kind, roll), lasts(model, roll), "{kind:?}");
            }
            assert_eq!(kind.clothed_counterpart(), None);
            assert!(!kind.has_naked_counterpart(), "{kind:?}");
            for compatible in [true, false] {
                assert_eq!(
                    kind.undressed_by_fkk(true, compatible),
                    Some(Undress::Naked)
                );
                assert_eq!(kind.undressed_by_fkk(false, compatible), None);
            }
            assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&kind));
            assert!(!EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&kind));
            let modern_only = matches!(
                kind,
                DiscoTogether | HouseViewingTogether | OnHighSpeedRailTogether
            );
            assert!(kind.fits(Setting::Modern), "{kind:?}");
            assert_eq!(kind.fits(Setting::Fantasy), !modern_only, "{kind:?}");
            // Sunbathing is dressed as a swim but is no water kind.
            assert!(!kind.is_wet(), "{kind:?}");
        }
        assert_eq!(DiscoTogether.together_group(), Some(ActionGroup::Thrill));
        assert_eq!(
            SunbathingTogether.together_group(),
            Some(ActionGroup::Outdoor)
        );
        assert!(SwimmingTogether.is_wet());
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §4.1: placed, never drawn, each as a kind of its
    /// group and length.
    #[test]
    fn the_five_together_kinds_of_this_batch_mirror_their_models() {
        for (kind, model, wire) in [
            (
                SparringTogether,
                PlayingWithFireTogether,
                "sparring_together",
            ),
            (
                CarBuyingTogether,
                HouseViewingTogether,
                "car_buying_together",
            ),
            (CampingTogether, HikingTogether, "camping_together"),
            (
                BarbecuingTogether,
                EatingHotpotTogether,
                "barbecuing_together",
            ),
            (HuntingTogether, AdventuringTogether, "hunting_together"),
        ] {
            assert_eq!(kind.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(kind));
            assert!(EventKind::SPECIAL.contains(&kind) && !EventKind::ALL.contains(&kind));
            // A barbecue is in the outdoor group; the hotpot it mirrors is
            // general (spec 2026-12-14-outdoor-group-design.md §2).
            let group = match kind {
                BarbecuingTogether => Some(ActionGroup::Outdoor),
                _ => model.together_group(),
            };
            assert_eq!(kind.together_group(), group, "{kind:?}");
            assert_eq!(kind.category(), model.category(), "{kind:?}");
            assert_eq!(kind.slot(), model.slot(), "{kind:?}");
            assert_eq!(kind.place(), model.place(), "{kind:?}");
            assert_eq!(kind.is_shared(), model.is_shared(), "{kind:?}");
            assert!(!kind.speaks_emotionally(), "{kind:?}");
            for roll in [0.0, 0.5, 0.99] {
                assert_eq!(lasts(kind, roll), lasts(model, roll), "{kind:?}");
            }
            assert_eq!(kind.clothed_counterpart(), None);
            assert!(!kind.has_naked_counterpart(), "{kind:?}");
            for compatible in [true, false] {
                assert_eq!(
                    kind.undressed_by_fkk(true, compatible),
                    Some(Undress::Naked)
                );
            }
            assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&kind));
            assert!(!EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&kind));
            assert!(!kind.is_wet(), "{kind:?}");
        }
        for k in [SparringTogether, HuntingTogether] {
            assert_eq!(k.together_group(), Some(ActionGroup::Thrill), "{k:?}");
        }
        assert_eq!(
            CarBuyingTogether.together_group(),
            Some(ActionGroup::General)
        );
        for k in [CampingTogether, BarbecuingTogether] {
            assert_eq!(k.together_group(), Some(ActionGroup::Outdoor), "{k:?}");
        }
    }

    /// Spec 2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-
    /// design.md §3.1, §4.1: each of the four has every property of the kind
    /// it mirrors. All fit both worlds, none is wet, none has a naturism twin,
    /// so `fkk` leaves both of them bare whatever the pair.
    #[test]
    fn the_four_together_kinds_of_card_v1_6_mirror_their_models() {
        for (kind, model, wire) in [
            (EatingTogether, DrinkingTogether, "eating_together"),
            (
                DrinkingMilkTeaTogether,
                DrinkingTogether,
                "drinking_milk_tea_together",
            ),
            (CookingTogether, EatingHotpotTogether, "cooking_together"),
            (
                FormalDinnerTogether,
                OnHighSpeedRailTogether,
                "formal_dinner_together",
            ),
        ] {
            assert_eq!(kind.as_str(), wire);
            assert_eq!(EventKind::parse(wire), Some(kind));
            assert!(EventKind::SPECIAL.contains(&kind) && !EventKind::ALL.contains(&kind));
            assert_eq!(kind.together_group(), model.together_group(), "{kind:?}");
            assert_eq!(kind.category(), model.category(), "{kind:?}");
            assert_eq!(kind.slot(), model.slot(), "{kind:?}");
            assert_eq!(kind.place(), model.place(), "{kind:?}");
            assert_eq!(kind.is_shared(), model.is_shared(), "{kind:?}");
            assert_eq!(
                kind.speaks_emotionally(),
                model.speaks_emotionally(),
                "{kind:?}"
            );
            for roll in [0.0, 0.5, 1.0] {
                assert_eq!(lasts(kind, roll), lasts(model, roll), "{kind:?}");
            }
            assert_eq!(kind.clothed_counterpart(), None);
            assert!(!kind.has_naked_counterpart(), "{kind:?}");
            for compatible in [true, false] {
                assert_eq!(
                    kind.undressed_by_fkk(true, compatible),
                    Some(Undress::Naked)
                );
                assert_eq!(kind.undressed_by_fkk(false, compatible), None);
            }
            assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&kind));
            assert!(!EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&kind));
            assert!(kind.fits(Setting::Modern), "{kind:?}");
            assert!(kind.fits(Setting::Fantasy), "{kind:?}");
            assert!(!kind.is_wet(), "{kind:?}");
        }
        assert_eq!(
            FormalDinnerTogether.together_group(),
            Some(ActionGroup::General)
        );
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §2.1.
    #[test]
    fn worlds_read_a_string_or_an_array() {
        use serde_json::json;
        let read = |v: serde_json::Value| Worlds::from_card(Some(&v));
        // A string names one world, as an absent or unknown one names none.
        assert_eq!(read(json!("fantasy")), Some(Setting::Fantasy.into()));
        assert_eq!(read(json!("modern")), Some(Setting::Modern.into()));
        assert_eq!(read(json!("outer_space")), None);
        assert_eq!(read(json!("Fantasy")), None);
        assert_eq!(Worlds::from_card(None), None);
        for wrong in [json!(7), json!(true), json!(null), json!({"a": "modern"})] {
            assert_eq!(read(wrong.clone()), None, "{wrong}");
        }
        // An array names two to five, in the card's order.
        let two = read(json!(["shang", "unclothed"])).unwrap();
        assert_eq!(two.members(), [Setting::Shang, Setting::Unclothed]);
        assert_ne!(two, read(json!(["unclothed", "shang"])).unwrap());
        let five = read(json!([
            "shang",
            "unclothed",
            "dream",
            "paleolithic",
            "modern"
        ]))
        .unwrap();
        assert_eq!(
            five.members(),
            [
                Setting::Shang,
                Setting::Unclothed,
                Setting::Dream,
                Setting::Paleolithic,
                Setting::Modern
            ]
        );
        // Unknown keys, non-strings and repeats are dropped.
        assert_eq!(
            read(json!([
                "shang",
                "pokemon",
                7,
                null,
                "shang",
                ["dream"],
                "Dream",
                "unclothed",
                "shang"
            ])),
            Some(two)
        );
        // More than five places: the first five places that remain, with
        // the premises beside them (spec 2026-12-12-worlds-into-premises-
        // eight-premises-card-v1-7-2-and-event-cue-absence-design.md §6).
        assert_eq!(
            read(json!([
                "shang",
                "nowhere",
                "unclothed",
                "dream",
                "shang",
                "paleolithic",
                "modern",
                "fantasy",
                "space"
            ]))
            .unwrap()
            .members(),
            [
                Setting::Shang,
                Setting::Unclothed,
                Setting::Dream,
                Setting::Paleolithic,
                Setting::Modern,
                Setting::Fantasy
            ]
        );
        // One left is that world, exactly as the string reads.
        for s in ["fantasy", "modern", "unclothed"] {
            assert_eq!(read(json!([s])), read(json!(s)), "{s}");
            assert_eq!(read(json!([s, "nowhere", s, 3])), read(json!(s)), "{s}");
        }
        // None left names no world: she lives in `modern`.
        for empty in [json!([]), json!(["nowhere"]), json!([1, null, ["modern"]])] {
            assert_eq!(read(empty.clone()), None, "{empty}");
        }
        assert_eq!(Worlds::default(), Setting::Modern.into());
        assert_eq!(Worlds::default().members(), [Setting::Modern]);
        assert_eq!(Worlds::of(&[]), Worlds::default());
        assert_eq!(PersonaTraits::default().setting, Setting::Modern.into());
    }

    /// The four kinds a world without clothes takes with it (§2.2).
    const CLOTHES_KINDS: [EventKind; 4] = [Strip, Streaking, ChangingClothes, SawClothes];

    /// §7, no change for a single world: each world, alone or repeated, fits
    /// exactly the kinds its own lists give it.
    #[test]
    fn a_single_world_fits_what_its_own_lists_give_it() {
        for s in Setting::ALL {
            let alone = Worlds::of(&[s]);
            assert_eq!(alone, Worlds::from(s), "{s:?}");
            assert_eq!(Worlds::of(&[s, s, s]), alone, "{s:?}");
            assert_eq!(alone.members(), [s]);
            assert_eq!(alone.has_clothes(), s.has_clothes(), "{s:?}");
            assert_eq!(alone.has_toilets(), s.has_toilets(), "{s:?}");
            for card in [None, Some(true), Some(false)] {
                assert_eq!(alone.hygienic(card), s.hygienic(card), "{s:?} {card:?}");
                assert_eq!(
                    alone.loves_money(card),
                    s.loves_money(card),
                    "{s:?} {card:?}"
                );
            }
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                let own = if matches!(k, Strip | Streaking | ChangingClothes) {
                    s.has_clothes()
                } else if k == AtInternetCafeTogether {
                    s.has_bound(Gaming)
                } else {
                    !WORLD_BOUND.contains(&k) || s.has_bound(k)
                };
                assert_eq!(k.fits(s), own, "{k:?} in {s:?}");
                assert_eq!(k.fits(alone), own, "{k:?} in {s:?}");
            }
        }
    }

    /// §2.2: a kind fits when any place among her worlds has it, and a kind
    /// no place has does not; a premise brings no list, and two premises
    /// alone read `modern`'s; the four clothes kinds fit none with
    /// `unclothed` among them. Order changes nothing.
    #[test]
    fn several_worlds_unite_what_their_places_have() {
        for s in Setting::ALL {
            assert_eq!(s.is_premise(), PREMISES.contains(&s), "{s:?}");
        }
        for a in Setting::ALL {
            for b in Setting::ALL {
                if a == b {
                    continue;
                }
                let both = Worlds::of(&[a, b]);
                let clothed = a.has_clothes() && b.has_clothes();
                assert_eq!(both.has_clothes(), clothed);
                for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                    // With no place, `ancient`, then `nature`, then `modern`
                    // gives the list; three premises give the fight over any
                    // place (spec 2026-12-12-worlds-into-premises-eight-
                    // premises-card-v1-7-2-and-event-cue-absence-design.md
                    // §5.1, §5.3).
                    let lister = [Setting::Ancient, Setting::Nature]
                        .into_iter()
                        .find(|s| *s == a || *s == b)
                        .unwrap_or(Setting::Modern);
                    let fights = k == FightingTogether
                        && [a, b].iter().any(|s| {
                            matches!(
                                s,
                                Setting::UncannyPowers | Setting::CrimeCity | Setting::Jianghu
                            )
                        });
                    let united = fights
                        || match (a.is_premise(), b.is_premise()) {
                            (false, false) => k.fits(a) || k.fits(b),
                            (false, true) => k.fits(a),
                            (true, false) => k.fits(b),
                            (true, true) => k.fits(lister),
                        };
                    // A world without weapons takes the fight from the
                    // other too (spec 2026-12-10-one-pass-over-the-worlds-
                    // the-nature-class-world-rules-four-give-items-and-two-
                    // life-events-design.md §5.1).
                    let forbidden = k == FightingTogether && !(a.has_weapons() && b.has_weapons());
                    let want = if (CLOTHES_KINDS.contains(&k) && !clothed) || forbidden {
                        false
                    } else {
                        united
                    };
                    assert_eq!(k.fits(both), want, "{k:?} in {a:?} + {b:?}");
                    assert_eq!(k.fits(Worlds::of(&[b, a])), want, "{k:?} in {b:?} + {a:?}");
                }
            }
        }
        // `fantasy` has no plane and `modern` no road on foot: together, both.
        let mixed = Worlds::of(&[Setting::Fantasy, Setting::Modern]);
        assert!(!OnAPlane.fits(Setting::Fantasy) && !OnTheRoad.fits(Setting::Modern));
        assert!(OnAPlane.fits(mixed) && OnTheRoad.fits(mixed));
        // A kind none of them has still does not fit.
        let old = Worlds::of(&[
            Setting::Paleolithic,
            Setting::DawnOfCreation,
            Setting::Rainforest,
        ]);
        assert!(!OnAPlane.fits(old) && !Gaming.fits(old));
        // `dream` has every bound kind, so its composite has them all.
        let dreamt = Worlds::of(&[Setting::Paleolithic, Setting::Dream]);
        for k in WORLD_BOUND {
            assert!(k.fits(dreamt), "{k:?}");
        }
        // What a world merely lacks is no prohibition: `communist_utopia`
        // with `modern` shops and meets the police.
        let commune = Worlds::of(&[Setting::CommunistUtopia, Setting::Modern]);
        for k in [OutShopping, PoliceEncounter, SawBag, WantToQuitJob] {
            assert!(!k.fits(Setting::CommunistUtopia), "{k:?}");
            assert!(k.fits(commune), "{k:?}");
        }
        // A premise over a place brings none of `modern`'s kinds: `shang`
        // with `unclothed` fits what `shang` fits, less the clothes kinds.
        for bare in [
            Worlds::of(&[Setting::Shang, Setting::Unclothed]),
            Worlds::of(&[Setting::Unclothed, Setting::Shang]),
            Worlds::of(&[Setting::EternalNight, Setting::Shang, Setting::Unclothed]),
        ] {
            assert!(OnAPlane.fits(Setting::Unclothed) && TakingSelfie.fits(Setting::Unclothed));
            assert!(!OnAPlane.fits(bare) && !TakingSelfie.fits(bare));
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                assert_eq!(
                    k.fits(bare),
                    k.fits(Setting::Shang) && !CLOTHES_KINDS.contains(&k),
                    "{k:?}"
                );
            }
        }
        // Each listless premise alone fits what its own list gives it,
        // `modern`'s for every one but the clothes kinds of `unclothed`.
        for premise in LISTLESS {
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                let bare = premise == Setting::Unclothed && CLOTHES_KINDS.contains(&k);
                assert_eq!(
                    k.fits(premise),
                    k.fits(Setting::Modern) && !bare,
                    "{k:?} in {premise:?}"
                );
            }
        }
        // Premises with no place among them read `modern`'s list.
        for premises in [
            Worlds::of(&[Setting::Unclothed, Setting::EternalNight]),
            Worlds::of(&[Setting::Modern, Setting::Unclothed]),
            Worlds::of(&[Setting::Artists, Setting::Unclothed, Setting::EternalDay]),
        ] {
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                assert_eq!(
                    k.fits(premises),
                    k.fits(Setting::Modern) && !CLOTHES_KINDS.contains(&k),
                    "{k:?} in {premises:?}"
                );
            }
        }
        // A third and a fifth member count as the first two do.
        let five = Worlds::of(&[
            Setting::Paleolithic,
            Setting::DawnOfCreation,
            Setting::Rainforest,
            Setting::Vikings,
            Setting::Modern,
        ]);
        assert!(OnAPlane.fits(five));
        // The draw reads them.
        let draws = |worlds, k| {
            let p = PersonaTraits {
                setting: worlds,
                prefer_events: vec![k],
                ..female()
            };
            pick_with(&p, None, 3, &[], &[k], rolls(0.0, 0.0))
        };
        assert_eq!(draws(old, Gaming), None);
        assert_eq!(draws(Setting::CommunistUtopia.into(), SawBag), None);
        assert_eq!(draws(commune, SawBag), Some(SawBag));
        assert_eq!(draws(five, Gaming), Some(Gaming));
    }

    /// §2.2: a member's prohibition holds for the composite, whatever the
    /// other members have and in either order.
    #[test]
    fn a_world_without_clothes_or_toilets_holds_for_them_all() {
        for worlds in [
            Worlds::of(&[Setting::Shang, Setting::Unclothed]),
            Worlds::of(&[Setting::Unclothed, Setting::Shang]),
            Worlds::of(&[Setting::Modern, Setting::Dream, Setting::Unclothed]),
        ] {
            assert!(!worlds.has_clothes());
            assert!(worlds.has_toilets());
            for k in CLOTHES_KINDS {
                assert!(!k.fits(worlds), "{k:?} in {worlds:?}");
                let p = PersonaTraits {
                    setting: worlds,
                    prefer_events: vec![k],
                    ..female()
                };
                assert_eq!(pick_romantic_as(&p, &[k]), None, "{k:?} in {worlds:?}");
            }
            // The rest of what her worlds have is still drawn.
            assert!(WatchingShow.fits(worlds));
        }
        // With clothes in every member the four are drawn as today.
        let clothed = PersonaTraits {
            setting: Worlds::of(&[Setting::Shang, Setting::Modern]),
            ..female()
        };
        for k in CLOTHES_KINDS {
            assert_eq!(pick_romantic_as(&clothed, &[k]), Some(k), "{k:?}");
        }

        for worlds in [
            Worlds::of(&[Setting::Modern, Setting::NoToilets]),
            Worlds::of(&[Setting::NoToilets, Setting::Modern]),
        ] {
            assert!(!worlds.has_toilets());
            assert!(worlds.has_clothes());
            let p = PersonaTraits {
                setting: worlds,
                ..Default::default()
            };
            for rung in 0..=3 {
                assert_eq!(
                    pick_with(&p, None, rung, &[], &[UsingToilet], rolls(0.0, 0.0)),
                    None,
                    "{worlds:?} rung {rung}"
                );
            }
            assert_eq!(
                pick_with(&p, None, 3, &[], &[Bathing], rolls(0.0, 0.0)),
                Some(Bathing)
            );
        }
        let plumbed = PersonaTraits {
            setting: Worlds::of(&[Setting::Modern, Setting::Paleolithic]),
            ..Default::default()
        };
        assert_eq!(
            pick_with(&plumbed, None, 0, &[], &[UsingToilet], rolls(0.0, 0.0)),
            Some(UsingToilet)
        );
    }

    /// `draw` for `persona` at rung 3 in a romance-compatible pair: every
    /// gate of the clothes kinds open.
    fn pick_romantic_as(persona: &PersonaTraits, allowed: &[EventKind]) -> Option<EventKind> {
        draw(
            &DrawInput {
                fkk_lately: false,
                sex_on_ovulation_day: false,
                now: now(),
                month: now().month(),
                needs: None,
                intimacy_rung: 3,
                persona,
                history: &[],
                allowed,
                ever_had_sex: false,
                romance_compatible: true,
                cycle: CycleRows::default(),
            },
            rolls(0.0, 0.0),
        )
        .map(|d| d.kind)
    }

    /// §2.2: what a world gives a card key holds with that world among the
    /// members, and is absent without it.
    #[test]
    fn any_member_gives_its_reading_of_a_card_key() {
        for worlds in [
            Worlds::of(&[Setting::Modern, Setting::Outbreak]),
            Worlds::of(&[Setting::Outbreak, Setting::Fantasy, Setting::Dream]),
        ] {
            assert_eq!(worlds.hygienic(None), Some(true));
            assert_eq!(worlds.hygienic(Some(true)), Some(true));
            assert_eq!(worlds.hygienic(Some(false)), Some(false));
            for card in [None, Some(true), Some(false)] {
                assert_eq!(worlds.loves_money(card), card == Some(true), "{card:?}");
            }
        }
        for worlds in [
            Worlds::of(&[Setting::Modern, Setting::BoomYears]),
            Worlds::of(&[Setting::BoomYears, Setting::Cyberpunk, Setting::Dream]),
        ] {
            assert!(worlds.loves_money(None));
            assert!(worlds.loves_money(Some(true)));
            assert!(!worlds.loves_money(Some(false)));
            for card in [None, Some(true), Some(false)] {
                assert_eq!(worlds.hygienic(card), card, "{card:?}");
            }
        }
        let both = Worlds::of(&[Setting::BoomYears, Setting::Outbreak]);
        assert_eq!(both.hygienic(None), Some(true));
        assert!(both.loves_money(None));
        let neither = Worlds::of(&[Setting::Modern, Setting::Fantasy, Setting::Unclothed]);
        assert_eq!(neither.hygienic(None), None);
        assert!(!neither.loves_money(None));
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §4: `lucky` weighs the three mishap kinds
    /// a third, an unlucky card three times, and no other kind.
    #[test]
    fn lucky_scales_the_three_mishap_kinds() {
        let with = |lucky| PersonaTraits {
            lucky,
            ..Default::default()
        };
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            let mishap = matches!(k, GotBumped | GotLost | MissedRide);
            let (lucky, unlucky) = if mishap {
                (1.0 / PREFERENCE_FACTOR, PREFERENCE_FACTOR)
            } else {
                (1.0, 1.0)
            };
            assert!(
                (lucky_factor(k, &with(Some(true))) - lucky).abs() < E,
                "{k:?}"
            );
            assert!(
                (lucky_factor(k, &with(Some(false))) - unlucky).abs() < E,
                "{k:?}"
            );
            assert!((lucky_factor(k, &with(None)) - 1.0).abs() < E, "{k:?}");
            // No other factor of the card reads the key.
            for lucky in [Some(true), Some(false)] {
                assert!((trait_factor(k, &with(lucky)) - 1.0).abs() < E, "{k:?}");
                assert!((hygienic_factor(k, &with(lucky)) - 1.0).abs() < E, "{k:?}");
            }
        }
        // Draw order is `ALL` order: GotBumped 1, PonderingLife 2.
        let both = [GotBumped, PonderingLife];
        let at = |p: &PersonaTraits, k| pick_ever(p, false, &both, rolls(0.0, k));
        // unset: 1, 2 — GotBumped below 1/3.
        assert_eq!(at(&with(None), 0.3), Some(GotBumped));
        assert_eq!(at(&with(None), 0.4), Some(PonderingLife));
        // true: 1/3, 2 — GotBumped below 1/7.
        assert_eq!(at(&with(Some(true)), 0.1), Some(GotBumped));
        assert_eq!(at(&with(Some(true)), 0.2), Some(PonderingLife));
        // false: 3, 2 — GotBumped below .6.
        assert_eq!(at(&with(Some(false)), 0.5), Some(GotBumped));
        assert_eq!(at(&with(Some(false)), 0.7), Some(PonderingLife));
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §5.1: firearms are
    /// missing from `no_firearms` and from `atlantis`, weapons from
    /// `atlantis` alone, and any member's lack holds for them all.
    #[test]
    fn two_worlds_lack_firearms_and_one_all_weapons() {
        for s in Setting::ALL {
            assert_eq!(
                s.has_firearms(),
                !matches!(s, Setting::NoFirearms | Setting::Atlantis),
                "{s:?}"
            );
            assert_eq!(s.has_weapons(), s != Setting::Atlantis, "{s:?}");
            let alone = Worlds::from(s);
            assert_eq!(alone.has_firearms(), s.has_firearms(), "{s:?}");
            assert_eq!(alone.has_weapons(), s.has_weapons(), "{s:?}");
        }
        for (lacking, has) in [
            (
                Setting::NoFirearms,
                Worlds::has_firearms as fn(&Worlds) -> bool,
            ),
            (Setting::Atlantis, Worlds::has_firearms),
            (Setting::Atlantis, Worlds::has_weapons),
        ] {
            for worlds in [
                Worlds::of(&[Setting::Modern, lacking]),
                Worlds::of(&[lacking, Setting::Dream]),
                Worlds::of(&[Setting::Fantasy, Setting::WartimeSpy, lacking]),
            ] {
                assert!(!has(&worlds), "{worlds:?}");
            }
        }
        let plain = Worlds::of(&[Setting::Modern, Setting::Fantasy, Setting::WartimeSpy]);
        assert!(plain.has_firearms() && plain.has_weapons());
        // A world without firearms still has weapons.
        assert!(Setting::NoFirearms.has_weapons());
        assert!(Worlds::of(&[Setting::Fantasy, Setting::NoFirearms]).has_weapons());
    }

    const NO_UNDERWEAR_LINE: &str = "这个世界没有人穿内衣";
    const NO_OUTERWEAR_LINE: &str = "这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣";
    const LEAF_CLOTHES_LINE: &str = "这个世界的衣服只有树叶做的";
    const NATURE_LINE: &str = "她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走";

    /// The seven places of the nature class (§4.2).
    const NATURE_PLACES: [Setting; 7] = [
        Setting::Nature,
        Setting::Steppe,
        Setting::Seaside,
        Setting::RemoteIsland,
        Setting::WildWest,
        Setting::DrownedWorld,
        Setting::Frozen,
    ];

    /// §5.3, §4.3: the steward's line of each of the three clothing premises
    /// and of every nature place; no other world has one.
    #[test]
    fn four_kinds_of_world_have_a_line_for_the_steward() {
        for s in Setting::ALL {
            let want = match s {
                Setting::NoUnderwear => Some(NO_UNDERWEAR_LINE),
                Setting::NoOuterwear => Some(NO_OUTERWEAR_LINE),
                Setting::LeafClothes => Some(LEAF_CLOTHES_LINE),
                s if NATURE_PLACES.contains(&s) => Some(NATURE_LINE),
                _ => None,
            };
            assert_eq!(s.clothing_line(), want, "{s:?}");
            assert_eq!(
                Worlds::from(s).clothing_lines(),
                want.into_iter().collect::<Vec<_>>(),
                "{s:?}"
            );
        }
    }

    /// §5.3: several lines come in the card's order; a member without one
    /// adds nothing; the nature line is there once (§4.3).
    #[test]
    fn the_lines_of_several_worlds_come_in_the_cards_order() {
        use Setting::*;
        for (worlds, want) in [
            (
                vec![NoUnderwear, LeafClothes],
                vec![NO_UNDERWEAR_LINE, LEAF_CLOTHES_LINE],
            ),
            (
                vec![LeafClothes, NoUnderwear],
                vec![LEAF_CLOTHES_LINE, NO_UNDERWEAR_LINE],
            ),
            (
                vec![Seaside, NoOuterwear],
                vec![NATURE_LINE, NO_OUTERWEAR_LINE],
            ),
            (
                vec![NoOuterwear, Fantasy, Seaside],
                vec![NO_OUTERWEAR_LINE, NATURE_LINE],
            ),
            (vec![Modern, NoUnderwear, Dream], vec![NO_UNDERWEAR_LINE]),
            (
                vec![Nature, NoUnderwear, Steppe, Frozen],
                vec![NATURE_LINE, NO_UNDERWEAR_LINE],
            ),
            (vec![Modern, Fantasy, Artists], vec![]),
        ] {
            assert_eq!(Worlds::of(&worlds).clothing_lines(), want, "{worlds:?}");
        }
    }

    /// §5.3, row for row: the styles each clothing rule leaves; every other
    /// world leaves them all; of several worlds, those every rule leaves.
    #[test]
    fn a_clothing_rule_leaves_some_styles() {
        use crate::types::WearStyle::{self, *};
        let but_underwear: Vec<WearStyle> = WearStyle::ALL
            .into_iter()
            .filter(|s| !matches!(s, Underwear | Lingerie))
            .collect();
        assert_eq!(but_underwear.len(), WearStyle::ALL.len() - 2);
        let without_outerwear = vec![Underwear, Lingerie, SexyPajamas, Swimsuit, Bathrobe, Towel];
        let leaves = vec![Leaves, Leaf];
        let left = |worlds: Worlds| -> Vec<WearStyle> {
            WearStyle::ALL
                .into_iter()
                .filter(|s| worlds.wears(*s))
                .collect()
        };
        let sorted = |styles: &[WearStyle]| -> Vec<WearStyle> {
            WearStyle::ALL
                .into_iter()
                .filter(|s| styles.contains(s))
                .collect()
        };
        for s in Setting::ALL {
            let want = match s {
                Setting::NoUnderwear => sorted(&but_underwear),
                Setting::NoOuterwear => sorted(&without_outerwear),
                Setting::LeafClothes => sorted(&leaves),
                _ => WearStyle::ALL.to_vec(),
            };
            assert_eq!(left(s.into()), want, "{s:?}");
            for style in WearStyle::ALL {
                assert_eq!(s.wears(style), want.contains(&style), "{s:?} {style:?}");
            }
            // Over a place, and beside a nature place, the rule holds as it
            // does alone.
            for worlds in [
                Worlds::of(&[Setting::Fantasy, s]),
                Worlds::of(&[s, Setting::Seaside]),
            ] {
                assert_eq!(left(worlds), want, "{worlds:?}");
            }
        }
        // `custom` stays in `no_underwear` alone.
        assert!(Setting::NoUnderwear.wears(Custom));
        assert!(!Setting::NoOuterwear.wears(Custom));
        assert!(!Setting::LeafClothes.wears(Custom));
        // Per pair, in either order.
        for (a, b, want) in [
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
                assert_eq!(left(worlds), sorted(&want), "{worlds:?}");
            }
        }
        assert_eq!(
            left(Worlds::of(&[
                Setting::NoUnderwear,
                Setting::NoOuterwear,
                Setting::LeafClothes
            ])),
            vec![]
        );
    }

    /// §4.3: a place of the nature class among her worlds, alone or in a
    /// composite in either order, and never a premise or a place of another
    /// class.
    #[test]
    fn a_nature_place_among_her_worlds_is_enough() {
        for s in Setting::ALL {
            let nature = NATURE_PLACES.contains(&s);
            assert_eq!(s.class() == WorldClass::Nature, nature, "{s:?}");
            assert_eq!(Worlds::from(s).lives_off_the_land(), nature, "{s:?}");
            for worlds in [
                Worlds::of(&[Setting::Modern, s]),
                Worlds::of(&[s, Setting::Fantasy, Setting::Artists]),
            ] {
                assert_eq!(worlds.lives_off_the_land(), nature, "{worlds:?}");
            }
            for worlds in [
                Worlds::of(&[Setting::Seaside, s]),
                Worlds::of(&[s, Setting::Dream, Setting::Frozen]),
            ] {
                assert!(worlds.lives_off_the_land(), "{worlds:?}");
            }
        }
    }

    /// §5.1: `fighting_together` never fits with `atlantis` among her
    /// worlds, alone or over a place that has it, `dream` included; no other
    /// kind is touched, and a world without firearms takes no kind.
    #[test]
    fn the_fight_never_fits_with_atlantis_among_her_worlds() {
        let fight = FightingTogether;
        assert!(!fight.fits(Setting::Atlantis));
        for has_it in [
            Setting::Fantasy,
            Setting::WartimeSpy,
            Setting::Cyberpunk,
            Setting::WildWest,
            Setting::Dream,
        ] {
            assert!(fight.fits(has_it), "{has_it:?}");
            for worlds in [
                Worlds::of(&[has_it, Setting::Atlantis]),
                Worlds::of(&[Setting::Atlantis, has_it]),
                Worlds::of(&[has_it, Setting::Dream, Setting::Drinkers, Setting::Atlantis]),
            ] {
                assert!(!fight.fits(worlds), "{worlds:?}");
                // Everything else either place has is still there.
                for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                    if k != fight && (k.fits(has_it) || k.fits(Setting::Atlantis)) {
                        assert!(k.fits(worlds), "{k:?} in {worlds:?}");
                    }
                }
            }
        }
        // The spar and the hunt beside her remain.
        for k in [SparringTogether, HuntingTogether] {
            assert!(k.fits(Setting::Atlantis), "{k:?}");
        }
        // No firearms takes no kind: the fight fits as the place has it.
        for place in [Setting::Modern, Setting::Fantasy, Setting::Space] {
            for worlds in [
                Worlds::of(&[place, Setting::NoFirearms]),
                Worlds::of(&[Setting::NoFirearms, place]),
            ] {
                for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                    assert_eq!(k.fits(worlds), k.fits(place), "{k:?} in {worlds:?}");
                }
            }
        }
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert_eq!(
                k.fits(Setting::NoFirearms),
                k.fits(Setting::Modern),
                "{k:?}"
            );
        }
    }

    /// §5.2: in `drinkers` an absent `alcoholic` reads `true`, in
    /// `eros_first` an absent `sex_addict`; what the card writes stands, and
    /// every other world reads the card as it is. Any member's reading
    /// holds.
    #[test]
    fn drinkers_and_eros_first_read_an_absent_key_as_true() {
        type Reading = fn(Setting, Option<bool>) -> Option<bool>;
        type Readings = fn(&Worlds, Option<bool>) -> Option<bool>;
        for (world, one, several) in [
            (
                Setting::Drinkers,
                Setting::alcoholic as Reading,
                Worlds::alcoholic as Readings,
            ),
            (Setting::ErosFirst, Setting::sex_addict, Worlds::sex_addict),
        ] {
            assert_eq!(one(world, None), Some(true));
            assert_eq!(one(world, Some(true)), Some(true));
            assert_eq!(one(world, Some(false)), Some(false));
            for s in Setting::ALL {
                if s == world {
                    continue;
                }
                for card in [None, Some(true), Some(false)] {
                    assert_eq!(one(s, card), card, "{s:?} {card:?}");
                    assert_eq!(several(&s.into(), card), card, "{s:?} {card:?}");
                }
            }
            for worlds in [
                Worlds::from(world),
                Worlds::of(&[Setting::Modern, world]),
                Worlds::of(&[world, Setting::Fantasy, Setting::Dream]),
            ] {
                assert_eq!(several(&worlds, None), Some(true), "{worlds:?}");
                assert_eq!(several(&worlds, Some(true)), Some(true), "{worlds:?}");
                assert_eq!(several(&worlds, Some(false)), Some(false), "{worlds:?}");
            }
            let without = Worlds::of(&[Setting::Modern, Setting::Fantasy, Setting::PoliceState]);
            for card in [None, Some(true), Some(false)] {
                assert_eq!(several(&without, card), card, "{card:?}");
            }
        }
        // Each world reads its own key and not the other's.
        assert_eq!(Setting::Drinkers.sex_addict(None), None);
        assert_eq!(Setting::ErosFirst.alcoholic(None), None);
        let both = Worlds::of(&[Setting::Drinkers, Setting::ErosFirst]);
        assert_eq!(both.alcoholic(None), Some(true));
        assert_eq!(both.sex_addict(None), Some(true));
        assert_eq!(both.hygienic(None), None);
        assert!(!both.loves_money(None));
    }

    /// §5.4: with `always_raining` among her worlds `raining` weighs three
    /// times and `snowing` is never drawn, winter or not; no other world and
    /// no other kind is touched.
    #[test]
    fn it_always_rains_and_never_snows_in_always_raining() {
        let in_worlds = |settings: &[Setting]| PersonaTraits {
            setting: Worlds::of(settings),
            ..Default::default()
        };
        let wet = [
            in_worlds(&[Setting::AlwaysRaining]),
            in_worlds(&[Setting::Modern, Setting::AlwaysRaining]),
            in_worlds(&[
                Setting::AlwaysRaining,
                Setting::Fantasy,
                Setting::PoliceState,
            ]),
        ];
        for p in &wet {
            assert!((world_factor(Raining, p) - PREFERENCE_FACTOR).abs() < E);
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                if k != Raining {
                    assert!((world_factor(k, p) - 1.0).abs() < E, "{k:?}");
                }
            }
            for month in 1..=12 {
                for r in [rolls(0.0, 0.0), rolls(0.99, 0.99)] {
                    assert_eq!(
                        draw_in_month(month, p, &[], &[Snowing], r),
                        None,
                        "month {month}"
                    );
                    assert_eq!(
                        draw_in_month(month, p, &[], &[Snowing, Raining], r),
                        Some(Raining),
                        "month {month}"
                    );
                }
            }
        }
        for s in Setting::ALL {
            // Under the sea there is no weather at all (spec 2026-12-13-five-
            // accessories-shoes-six-card-keys-two-worlds-windsurf-five-life-
            // events-served-model-and-card-v1-7-3-design.md §7).
            if matches!(s, Setting::AlwaysRaining | Setting::Undersea) {
                continue;
            }
            let p = in_worlds(&[s]);
            assert!((world_factor(Raining, &p) - 1.0).abs() < E, "{s:?}");
            assert!((world_factor(Snowing, &p) - 1.0).abs() < E, "{s:?}");
            assert_eq!(
                draw_in_month(1, &p, &[], &[Snowing], rolls(0.0, 0.0)),
                Some(Snowing),
                "{s:?}"
            );
            assert_eq!(
                draw_in_month(7, &p, &[], &[Snowing], rolls(0.0, 0.0)),
                None,
                "{s:?}"
            );
        }
        // Draw order is `ALL` order: PonderingLife 2, Raining 2 or 6.
        let both = [PonderingLife, Raining];
        let at = |p: &PersonaTraits, k| pick_ever(p, false, &both, rolls(0.0, k));
        let dry = PersonaTraits::default();
        assert_eq!(at(&dry, 0.4), Some(PonderingLife));
        assert_eq!(at(&dry, 0.6), Some(Raining));
        assert_eq!(at(&wet[0], 0.2), Some(PonderingLife));
        assert_eq!(at(&wet[0], 0.3), Some(Raining));
    }

    /// §5.4: `flash_of_inspiration` and `creating` weigh three times each
    /// with `artists` among her worlds; no other world and no other kind is
    /// touched.
    #[test]
    fn the_creative_kinds_weigh_more_among_artists() {
        let in_worlds = |settings: &[Setting]| PersonaTraits {
            setting: Worlds::of(settings),
            ..Default::default()
        };
        for settings in [
            &[Setting::Artists][..],
            &[Setting::Shang, Setting::Artists],
            &[Setting::Artists, Setting::Modern, Setting::PoliceState],
        ] {
            let p = in_worlds(settings);
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                let want = if matches!(k, FlashOfInspiration | Creating) {
                    PREFERENCE_FACTOR
                } else {
                    1.0
                };
                assert!((world_factor(k, &p) - want).abs() < E, "{k:?} {settings:?}");
            }
        }
        for s in Setting::ALL {
            if s == Setting::Artists {
                continue;
            }
            let p = in_worlds(&[s]);
            for k in [FlashOfInspiration, Creating] {
                assert!((world_factor(k, &p) - 1.0).abs() < E, "{k:?} {s:?}");
            }
        }
        // Draw order is `ALL` order: PonderingLife 2, Creating 2 or 6.
        let both = [PonderingLife, Creating];
        let at = |p: &PersonaTraits, k| pick_ever(p, false, &both, rolls(0.0, k));
        let plain = PersonaTraits::default();
        assert_eq!(at(&plain, 0.4), Some(PonderingLife));
        assert_eq!(at(&plain, 0.6), Some(Creating));
        let artist = in_worlds(&[Setting::Artists]);
        assert_eq!(at(&artist, 0.2), Some(PonderingLife));
        assert_eq!(at(&artist, 0.3), Some(Creating));
    }

    /// §7: short, told, never offline, no picture, no gate, every world; the
    /// idea lasts half an hour anywhere, the creating an hour indoors.
    #[test]
    fn the_two_creative_kinds_are_short_and_told() {
        let p = PersonaTraits::default();
        for (k, name, minutes, place) in [
            (
                FlashOfInspiration,
                "flash_of_inspiration",
                30,
                Place::Neutral,
            ),
            (Creating, "creating", 60, Place::Indoor),
        ] {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), name);
            assert!(EventKind::ALL.contains(&k) && !EventKind::SPECIAL.contains(&k));
            assert_eq!(k.category(), EventCategory::Short, "{k:?}");
            assert_eq!(k.slot(), Slot::Foreground, "{k:?}");
            assert_eq!(k.place(), place, "{k:?}");
            assert_eq!(needs_background(k), None, "{k:?}");
            assert!((rule(k).weight - 2.0).abs() < E, "{k:?}");
            assert_eq!(rule(k).cooldown_hours, 24, "{k:?}");
            for roll in [0.0, 0.999] {
                assert_eq!(lasts(k, roll), Duration::minutes(minutes), "{k:?}");
            }
            for rung in 0..=4 {
                assert!(is_told(k, rung, &p), "{k:?} rung {rung}");
                assert!(is_told(k, rung, &female()), "{k:?} rung {rung}");
                assert!(passes_gate(k, rung, &p, false), "{k:?} rung {rung}");
            }
            assert!(!k.is_offline(&p) && !k.is_offline(&female()), "{k:?}");
            assert!(!k.may_be_offline(), "{k:?}");
            assert!(!k.is_photo() && !k.speaks_emotionally(), "{k:?}");
            assert!(!k.is_shared(), "{k:?}");
            assert_eq!(k.dressing_undress(Taste::Neutral), None, "{k:?}");
            for s in Setting::ALL {
                assert!(k.fits(s), "{k:?} in {s:?}");
            }
            // No background rules it out, and each is drawn with no history.
            for other in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                assert!(!rules_out(other, k), "{other:?} -> {k:?}");
            }
            for (persona, rung) in [(&p, 0), (&female(), 3)] {
                assert_eq!(
                    pick_with(persona, None, rung, &[], &[k], rolls(0.0, 0.0)),
                    Some(k),
                    "{k:?}"
                );
            }
            // The cooldown holds to the hour.
            let at = |ago: i64| pick_with(&p, None, 0, &[past(k, ago, 1)], &[k], rolls(0.0, 0.0));
            assert_eq!(at(23), None, "{k:?} cooling");
            assert_eq!(at(24), Some(k), "{k:?} cooled");
        }
    }

    /// Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §6:
    /// each of the four keys the draw reads weighs its kinds three times for
    /// `love` and a third for `dislike`, and no other kind.
    #[test]
    fn the_v1_7_3_keys_weigh_their_kinds() {
        type Set = fn(Taste) -> PersonaTraits;
        let keys: [(Set, &[EventKind]); 4] = [
            (
                |t| PersonaTraits {
                    sea_activities: t,
                    ..Default::default()
                },
                &[WantToSeeSea, OnABoat, OnACruise],
            ),
            (
                |t| PersonaTraits {
                    water: t,
                    ..Default::default()
                },
                &[WantToPlayWater, WantToSwim],
            ),
            (
                |t| PersonaTraits {
                    tv: t,
                    ..Default::default()
                },
                &[WatchingTv],
            ),
            (
                |t| PersonaTraits {
                    radio: t,
                    ..Default::default()
                },
                &[ListeningToRadio],
            ),
        ];
        for (set, kinds) in keys {
            for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                for (t, on) in [
                    (Taste::Love, PREFERENCE_FACTOR),
                    (Taste::Dislike, 1.0 / PREFERENCE_FACTOR),
                    (Taste::Neutral, 1.0),
                ] {
                    let want = if kinds.contains(&k) { on } else { 1.0 };
                    assert!((trait_factor(k, &set(t)) - want).abs() < E, "{k:?} {t:?}");
                }
            }
        }
        // `jewelry` is the taste roll's alone.
        let jeweller = PersonaTraits {
            jewelry: Taste::Love,
            ..Default::default()
        };
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert!((trait_factor(k, &jeweller) - 1.0).abs() < E, "{k:?}");
        }
    }

    /// §10.1: the police come three times as often for a persona who loves
    /// stealing, by her card or by `crime_city`, and as often as before for
    /// anyone else.
    #[test]
    fn a_thief_meets_the_police_more_often() {
        let thief = PersonaTraits {
            loves_stealing: true,
            ..Default::default()
        };
        assert!((trait_factor(PoliceEncounter, &thief) - PREFERENCE_FACTOR).abs() < E);
        assert!((trait_factor(PoliceEncounter, &PersonaTraits::default()) - 1.0).abs() < E);
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            if k != PoliceEncounter {
                assert!((trait_factor(k, &thief) - 1.0).abs() < E, "{k:?}");
            }
        }
        // As her worlds read the key.
        let city = Worlds::of(&[Setting::CrimeCity]);
        assert!(city.loves_stealing(None) && !city.loves_stealing(Some(false)));
        // Draw order is `ALL` order: PoliceEncounter 1 or 3, AnimalEncounter 3.
        let both = [PoliceEncounter, AnimalEncounter];
        let at = |p: &PersonaTraits, k| pick_ever(p, false, &both, rolls(0.0, k));
        assert_eq!(at(&PersonaTraits::default(), 0.3), Some(AnimalEncounter));
        assert_eq!(at(&thief, 0.3), Some(PoliceEncounter));
    }

    /// §10.3: `taken_away` is placed by a declined `bail_out`, never drawn
    /// and never told; she is out of reach for its twelve hours, whoever she
    /// is.
    #[test]
    fn taken_away_is_special_and_offline_for_twelve_hours() {
        assert_eq!(TakenAway.as_str(), "taken_away");
        assert_eq!(EventKind::parse("taken_away"), Some(TakenAway));
        assert!(EventKind::SPECIAL.contains(&TakenAway) && !EventKind::ALL.contains(&TakenAway));
        assert_eq!(EventKind::SPECIAL.len(), 68);
        assert_eq!(TakenAway.category(), EventCategory::Mid);
        assert_eq!(TakenAway.slot(), Slot::Foreground);
        assert_eq!(TakenAway.place(), Place::Neutral);
        assert!(TakenAway.may_be_offline());
        for p in [&PersonaTraits::default(), &female()] {
            assert!(TakenAway.is_offline(p));
            for rung in 0..=4 {
                assert!(!is_told(TakenAway, rung, p), "rung {rung}");
            }
        }
        for roll in [0.0, 0.5, 0.999] {
            assert_eq!(lasts(TakenAway, roll), Duration::hours(12));
        }
        assert!((rule(TakenAway).weight).abs() < E);
        assert!(!TakenAway.is_shared() && !TakenAway.is_wet());
        assert_eq!(TakenAway.together_group(), None);
        for s in Setting::ALL {
            assert!(TakenAway.fits(s), "{s:?}");
        }
    }

    /// Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §9.1:
    /// short, told, never offline, no picture, no gate, no emotional tone.
    #[test]
    fn the_five_kinds_of_v3_0_3_are_short_and_told() {
        let p = PersonaTraits::default();
        for (k, name, weight, cooldown, minutes, place) in [
            (WatchingTv, "watching_tv", 2.0, 12, 60, Place::Indoor),
            (
                ListeningToRadio,
                "listening_to_radio",
                2.0,
                24,
                30,
                Place::Neutral,
            ),
            (
                ReadingNewspaper,
                "reading_newspaper",
                1.0,
                24,
                30,
                Place::Neutral,
            ),
            (
                WantToPlayWater,
                "want_to_play_water",
                1.0,
                72,
                60,
                Place::Outdoor,
            ),
            (WantToSwim, "want_to_swim", 1.0, 72, 60, Place::Neutral),
        ] {
            assert_eq!(k.as_str(), name);
            assert_eq!(EventKind::parse(name), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), name);
            assert!(EventKind::ALL.contains(&k) && !EventKind::SPECIAL.contains(&k));
            assert_eq!(k.category(), EventCategory::Short, "{k:?}");
            assert_eq!(k.slot(), Slot::Foreground, "{k:?}");
            assert_eq!(k.place(), place, "{k:?}");
            assert_eq!(needs_background(k), None, "{k:?}");
            assert!((rule(k).weight - weight).abs() < E, "{k:?}");
            assert_eq!(rule(k).cooldown_hours, cooldown, "{k:?}");
            for roll in [0.0, 0.999] {
                assert_eq!(lasts(k, roll), Duration::minutes(minutes), "{k:?}");
            }
            for rung in 0..=4 {
                assert!(is_told(k, rung, &p), "{k:?} rung {rung}");
                assert!(passes_gate(k, rung, &p, false), "{k:?} rung {rung}");
            }
            assert!(!k.is_offline(&p) && !k.is_offline(&female()), "{k:?}");
            assert!(!k.may_be_offline(), "{k:?}");
            assert!(!k.is_photo() && !k.speaks_emotionally(), "{k:?}");
            assert!(!k.is_shared(), "{k:?}");
            for other in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
                assert!(!rules_out(other, k), "{other:?} -> {k:?}");
            }
            // No need moves it.
            for level in [NeedLevel::Low, NeedLevel::Mid, NeedLevel::High] {
                let n = Needs {
                    social: level,
                    emotional: level,
                    outing: level,
                    indulgence: level,
                };
                assert!((needs_factor(k, Some(&n)) - 1.0).abs() < E, "{k:?}");
                assert!((indulgence_factor(k, Some(&n)) - 1.0).abs() < E, "{k:?}");
            }
            assert_eq!(
                pick_with(&p, None, 0, &[], &[k], rolls(0.0, 0.0)),
                Some(k),
                "{k:?}"
            );
            let at = |ago: i64| pick_with(&p, None, 0, &[past(k, ago, 1)], &[k], rolls(0.0, 0.0));
            assert_eq!(at(cooldown - 1), None, "{k:?} cooling");
            assert_eq!(at(cooldown), Some(k), "{k:?} cooled");
        }
        assert_eq!(EventKind::ALL.len(), 92);
        // The two wishes fit every world.
        for s in Setting::ALL {
            assert!(WantToPlayWater.fits(s) && WantToSwim.fits(s), "{s:?}");
        }
        // In hospital or after surgery she turns to the three, as to a book
        // or a game; nothing else leads to any of the five.
        let five = [
            WatchingTv,
            ListeningToRadio,
            ReadingNewspaper,
            WantToPlayWater,
            WantToSwim,
        ];
        for prior in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            for k in five {
                let want = matches!(prior, Hospitalized | PostSurgery)
                    && matches!(k, WatchingTv | ListeningToRadio | ReadingNewspaper);
                assert_eq!(follows(prior, k), want, "{prior:?} -> {k:?}");
                assert!(!follows(k, prior), "{k:?} -> {prior:?}");
            }
        }
    }

    /// §9.2: the worlds of the three, world by world. A world has a kind when
    /// its class's base has it or the world adds it, unless the world removes
    /// it; `dream` has all three.
    #[test]
    fn television_radio_and_newspapers_follow_the_world_table() {
        use Setting as S;
        use WorldClass as C;
        type Row = (EventKind, &'static [C], &'static [S], &'static [S]);
        let table: [Row; 3] = [
            (
                WatchingTv,
                &[C::Modern, C::Cyber, C::Nature],
                &[S::Space, S::DeepSpace, S::MechaWar, S::Atompunk],
                &[
                    S::IndustrialRevolution,
                    S::WartimeSpy,
                    S::Upheaval,
                    S::Rebuilding,
                    S::GreatDepression,
                    S::WildWest,
                    S::Frozen,
                    S::DrownedWorld,
                ],
            ),
            (
                ListeningToRadio,
                &[C::Modern, C::Cyber, C::Nature],
                &[
                    S::Space,
                    S::DeepSpace,
                    S::MechaWar,
                    S::Atompunk,
                    S::Wasteland,
                ],
                &[S::IndustrialRevolution, S::WildWest, S::DrownedWorld],
            ),
            (
                ReadingNewspaper,
                &[C::Modern, C::Nature],
                &[S::Steampunk, S::Atompunk],
                &[S::Frozen, S::DrownedWorld],
            ),
        ];
        for (kind, bases, adds, removes) in table {
            assert!(WORLD_BOUND.contains(&kind), "{kind:?}");
            for s in S::ALL {
                let want = s == S::Dream
                    || ((bases.contains(&s.class()) || adds.contains(&s)) && !removes.contains(&s));
                assert_eq!(kind.fits(s), want, "{kind:?} in {s:?}");
                assert_eq!(kind.fits(Worlds::of(&[s])), want, "{kind:?} in [{s:?}]");
            }
        }
        assert_eq!(WORLD_BOUND.len(), 32);
        // Television is wherever video games are, and in `atompunk`.
        for s in S::ALL {
            assert_eq!(
                WatchingTv.fits(s),
                Gaming.fits(s) || s == S::Atompunk,
                "{s:?}"
            );
        }
        // A premise beside a place brings none of them.
        for k in [WatchingTv, ListeningToRadio, ReadingNewspaper] {
            assert!(k.fits(Worlds::of(&[S::Technocracy])), "{k:?}");
            assert!(!k.fits(Worlds::of(&[S::Shang, S::Technocracy])), "{k:?}");
            assert!(k.fits(Worlds::of(&[S::Shang, S::Modern])), "{k:?}");
        }
    }

    /// §7: an idea makes creating three times as likely while it is live,
    /// and creating is drawn without one; nothing leads to the idea, and
    /// creating leads nowhere.
    #[test]
    fn an_idea_leads_to_creating() {
        assert!(follows(FlashOfInspiration, Creating));
        for other in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert!(!follows(other, FlashOfInspiration), "{other:?} -> the idea");
            assert!(!follows(Creating, other), "creating -> {other:?}");
            assert_eq!(
                follows(other, Creating),
                other == FlashOfInspiration,
                "{other:?} -> creating"
            );
            assert_eq!(
                follows(FlashOfInspiration, other),
                other == Creating,
                "the idea -> {other:?}"
            );
        }
        let idea = [past_minutes(FlashOfInspiration, 40, 30)];
        assert!((follow_factor(Creating, &idea, None, now()) - FOLLOW_FACTOR).abs() < E);
        assert!((follow_factor(Creating, &[], None, now()) - 1.0).abs() < E);
        assert!((FOLLOW_FACTOR - 3.0).abs() < E);
        // Draw order is `ALL` order: PonderingLife 2, Creating 2 or 6.
        let both = [PonderingLife, Creating];
        let at = |history: &[PastEvent], k| {
            pick_with(
                &PersonaTraits::default(),
                None,
                0,
                history,
                &both,
                rolls(0.0, k),
            )
        };
        assert_eq!(at(&[], 0.4), Some(PonderingLife));
        assert_eq!(at(&[], 0.6), Some(Creating));
        assert_eq!(at(&idea, 0.2), Some(PonderingLife));
        assert_eq!(at(&idea, 0.3), Some(Creating));
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §8: a sauna is
    /// an ordinary general kind, not a wet one.
    #[test]
    fn a_sauna_is_a_dry_general_kind() {
        assert_eq!(SaunaTogether.together_group(), Some(ActionGroup::General));
        assert!(!SaunaTogether.is_wet());
        assert!(!EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&SaunaTogether));
    }

    /// Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §3, §6; the
    /// group is spec 2026-12-28-together-events-as-a-cooldown-design.md §8's.
    #[test]
    fn body_wash_and_hot_tub_are_passion_kinds_in_water() {
        for k in [BodyWashingTogether, HotTubTogether] {
            assert_eq!(k.together_group(), Some(ActionGroup::Sex), "{k:?}");
            assert!(k.is_wet(), "{k:?}");
            assert!(EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&k), "{k:?}");
            assert!(EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&k), "{k:?}");
            assert!(
                EventKind::SPECIAL.contains(&k) && !EventKind::ALL.contains(&k),
                "{k:?}"
            );
            assert_eq!(EventKind::parse(k.as_str()), Some(k), "{k:?}");
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str(), "{k:?}");
            assert_eq!(k.category(), EventCategory::Short, "{k:?}");
            assert_eq!(k.place(), Place::Neutral, "{k:?}");
            let r = rule(k);
            assert_eq!((r.weight, r.cooldown_hours), (0.0, 0), "{k:?}");
            for roll in [0.0, 0.5, 0.99] {
                assert_eq!(lasts(k, roll), Duration::minutes(30), "{k:?}");
            }
            for rung in 0..=5 {
                assert!(!is_told(k, rung, &PersonaTraits::default()), "rung {rung}");
            }
        }
        assert_eq!(BodyWashingTogether.as_str(), "body_washing_together");
        assert_eq!(HotTubTogether.as_str(), "hot_tub_together");
        // A shower and a bath stay out of the list a chemistry drop ends.
        assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&ShoweringTogether));
        assert!(!EventKind::ENDS_ON_CHEMISTRY_DROP.contains(&BathingTogether));
    }

    /// Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §6: the hot
    /// tub is bound to the worlds a disco is, the body wash to none.
    #[test]
    fn a_hot_tub_needs_a_modern_world_and_a_body_wash_does_not() {
        assert!(HotTubTogether.fits(Setting::Modern));
        assert!(!HotTubTogether.fits(Setting::Fantasy));
        assert!(WORLD_BOUND.contains(&HotTubTogether));
        for s in Setting::ALL {
            assert_eq!(HotTubTogether.fits(s), DiscoTogether.fits(s), "{s:?}");
            assert_eq!(
                BodyWashingTogether.fits(s),
                BathingTogether.fits(s),
                "{s:?}"
            );
        }
    }

    /// Spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-
    /// contraception-design.md §5.6.
    #[test]
    fn no_contraception_is_a_premise_of_the_modern_class() {
        assert_eq!(
            Setting::parse("no_contraception"),
            Some(Setting::NoContraception)
        );
        assert!(Setting::NoContraception.is_premise());
        assert_eq!(Setting::NoContraception.class(), WorldClass::Modern);
        assert!(Setting::NoContraception.has_toilets());
        assert!(Setting::NoContraception.has_clothes());
    }

    /// Spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-
    /// contraception-design.md §5.6.
    #[test]
    fn no_contraception_weighs_the_pregnancy_scare() {
        let here = PersonaTraits {
            setting: Setting::NoContraception.into(),
            ..Default::default()
        };
        let both = PersonaTraits {
            setting: Worlds::of(&[Setting::Fantasy, Setting::NoContraception]),
            ..Default::default()
        };
        let modern = PersonaTraits::default();
        let scare = EventKind::PregnancyScare;
        assert_eq!(world_factor(scare, &here), PREFERENCE_FACTOR);
        assert_eq!(world_factor(scare, &both), PREFERENCE_FACTOR);
        assert_eq!(world_factor(scare, &modern), 1.0);
        assert_eq!(world_factor(EventKind::PeriodScare, &here), 1.0);
        assert_eq!(world_factor(EventKind::HavingSex, &here), 1.0);
    }

    /// Spec 2027-01-02-middle-ground-events-and-four-draw-changes-design.md
    /// §5.1.
    #[test]
    fn the_middle_ground_is_thirteen_kinds() {
        let middle: Vec<_> = EventKind::ALL
            .into_iter()
            .chain(EventKind::SPECIAL)
            .filter(|k| k.is_middle())
            .collect();
        assert_eq!(middle.len(), 13);
        for k in [TempWork, WatchingShow, WantToGoOut, WantToGoHome, Breakup] {
            assert!(
                k.is_middle() && k.has_room_behind(false) && !k.has_room_behind(true),
                "{k:?}"
            );
        }
        for v in EventKind::VEHICLES {
            assert!(v.is_middle() && !v.has_room_behind(false), "{v:?}");
            assert!(v.guards_front(false) && v.guards_front(true), "{v:?}");
        }
        assert!(!AdmiringArt.is_middle());
        assert!(TempWork.guards_front(true) && !TempWork.guards_front(false));
        assert!(!WatchingShow.guards_front(true) && !Reading.guards_front(true));
    }

    /// §5.2.
    #[test]
    fn a_middle_ground_event_sits_where_the_table_says() {
        let g = |front, behind| Grounds { front, behind };
        assert_eq!(arrange(&[TempWork], false, false), g(Some(0), None));
        assert_eq!(arrange(&[TempWork], false, true), g(Some(0), None));
        assert_eq!(
            arrange(&[Reading, TempWork], false, false),
            g(Some(0), Some(1))
        );
        assert_eq!(arrange(&[TempWork], true, false), g(None, Some(0)));
        assert_eq!(
            arrange(&[HavingSexTogether, TempWork], false, true),
            g(Some(1), None)
        );
        assert_eq!(
            arrange(&[HavingSexTogether, OnAPlane], false, false),
            g(Some(1), None)
        );
        assert_eq!(
            arrange(&[Reading, WatchingShow], false, true),
            g(Some(0), None)
        );
        assert_eq!(arrange(&[Reading], false, true), g(Some(0), None));
        assert_eq!(arrange(&[], true, false), g(None, None));
    }

    /// §5.3.
    #[test]
    fn the_draw_goes_on_over_a_middle_ground_event_with_room_behind() {
        let work = [past(TempWork, 1, 4)];
        let r = rolls(0.0, 0.0);
        assert_eq!(pick(&work, &[Reading], r), Some(Reading));
        assert_eq!(pick(&work, &[BusinessTrip], r), Some(BusinessTrip));
        for k in [
            WatchingShow,
            WantToGoOut,
            WantToGoHome,
            Breakup,
            Hospitalized,
            PostSurgery,
        ] {
            assert_eq!(pick(&work, &[k], r), None, "{k:?}");
        }
        let split = [past(Breakup, 1, 4)];
        assert_eq!(pick(&split, &[PonderingLife], r), Some(PonderingLife));
        assert_eq!(pick(&split, &[Hospitalized], r), Some(Hospitalized));
        let wish = [past(WantToGoOut, 1, 3)];
        assert_eq!(pick(&wish, &[Hospitalized], r), Some(Hospitalized));
        assert_eq!(pick(&wish, &[TempWork], r), None);
        // No room behind: nothing, as before.
        let away = [past(BusinessTrip, 2, 24), past(TempWork, 1, 4)];
        assert_eq!(pick(&away, &[Reading], r), None);
        let ride = [past(OnAPlane, 1, 4)];
        assert_eq!(pick(&ride, &[Reading], r), None);
        // Something in front of it: nothing.
        let cooling = [past(TempWork, 2, 4), past(HikingTogether, 0, 1)];
        assert_eq!(pick(&cooling, &[Reading], r), None);
    }

    #[test]
    fn her_period_keeps_backgrounds_out_over_a_middle_ground_event() {
        let work = [past(TempWork, 1, 4)];
        let at = |allowed: &[EventKind]| {
            draw_cycle(
                &female(),
                cycle_of(on_period()),
                &work,
                allowed,
                3,
                rolls(0.0, 0.0),
            )
            .map(|d| d.kind)
        };
        assert_eq!(at(&[BusinessTrip]), None);
        assert_eq!(at(&[Reading]), Some(Reading));
    }

    /// Spec 2027-01-02-middle-ground-events-and-four-draw-changes-design.md
    /// §6.1.
    #[test]
    fn an_avoidant_persona_goes_to_gatherings_more() {
        let avoidant = PersonaTraits {
            avoidant: true,
            ..Default::default()
        };
        for k in [BrosGathering, SisGathering] {
            assert_eq!(avoidant_factor(k, &avoidant), PREFERENCE_FACTOR, "{k:?}");
            assert_eq!(avoidant_factor(k, &PersonaTraits::default()), 1.0, "{k:?}");
        }
        assert_eq!(avoidant_factor(Reading, &avoidant), 1.0);
    }

    /// §6.2: the card's key alone, whatever she has done since.
    #[test]
    fn a_virgin_has_no_ex() {
        let virgin = PersonaTraits {
            is_virgin: true,
            ..female()
        };
        for k in [ExMessage, Breakup, ExWantsBack] {
            assert!(!passes_gate(k, 3, &virgin, true), "{k:?}");
            assert_eq!(
                pick_ever(&virgin, true, &[k], rolls(0.0, 0.0)),
                None,
                "{k:?}"
            );
            assert!(passes_gate(k, 2, &female(), false), "{k:?}");
            assert!(!passes_gate(k, 1, &female(), false), "{k:?}");
        }
    }

    /// §6.4.
    #[test]
    fn unwell_follows_her_health() {
        let with = |health| PersonaTraits { health, ..female() };
        let at = |p: &PersonaTraits, h: &[PastEvent]| {
            pick_with(p, None, 3, h, &[Unwell], rolls(0.0, 0.0))
        };
        let bumped = [past(GotBumped, 2, 1)];
        let drank = [past(Drinking, 2, 1)];
        assert_eq!(at(&with(Health::Weak), &[]), Some(Unwell));
        assert_eq!(at(&with(Health::Normal), &[]), None);
        assert_eq!(at(&with(Health::Normal), &bumped), Some(Unwell));
        assert_eq!(at(&with(Health::Normal), &drank), None);
        assert_eq!(at(&with(Health::Strong), &bumped), None);
        assert_eq!(at(&with(Health::Strong), &[]), None);
        // Her period weighs it up too.
        let on_her_period = |p: &PersonaTraits| {
            draw_cycle(p, cycle_of(on_period()), &[], &[Unwell], 3, rolls(0.0, 0.0))
                .map(|d| d.kind)
        };
        assert_eq!(on_her_period(&with(Health::Normal)), Some(Unwell));
        assert_eq!(on_her_period(&with(Health::Strong)), None);
    }
}
