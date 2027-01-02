// SPDX-License-Identifier: AGPL-3.0-only
//! POST /v2/comp/session/{session_id}/events — the caller asks for something
//! to happen in the persona's day; the engine decides whether and what. The
//! persona tells the user in a message, except for an offline kind she does
//! not announce, which is only her silence (spec
//! docs/superpowers/specs/2026-10-16-life-events-offline-and-scares-design.md).

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum::Json;
use chrono::{DateTime, Datelike, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::cycle::{self, CycleRows};
use eros_engine_core::events::{self, DrawInput, EventKind};
use eros_engine_core::scope::{AffinityScope, MemoryScope};
use eros_engine_store::activity::ActivityRepo;
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::chat::ChatRepo;
use eros_engine_store::events::EventRepo;
use eros_engine_store::life_choices::LifeChoiceRepo;

use crate::auth::middleware::AuthUser;
use crate::error::{AppError, StreamPreError};
use crate::holiday::{self, UserLocale};
use crate::pipeline::handlers::recall_query_text;
use crate::pipeline::life_choice::desire_turned_angry;
use crate::pipeline::proactive::{
    bare_final, frame_message_id, greet, greet_stream, replay_frames, Greeting, Occasion,
};
use crate::pipeline::stream::ProtocolFrame;
use crate::prompt::NowContext;
use crate::routes::companion::{
    image_request_payload, validate_llm_audit, validate_prompt_traits, ImageRequestPayloadResponse,
    LlmAuditDto, PromptTraitDto,
};
use crate::routes::companion_stream::{
    resolve_text_turn, validate_image_params, validate_tier, validated_outfit, AffinityScopeDto,
    ImageReplyParams, StreamPreErrorBody,
};
use crate::routes::dto::{sse_response, wants_stream};
use crate::routes::session_open::GreetingDto;
use crate::state::AppState;
use eros_engine_llm::model_config::StyleKey;

/// Same per-user in-flight cap as every other LLM entry point.
const CONCURRENT_STREAMS_PER_USER: u32 = 3;
const MAX_EVENT_KEY_CHARS: usize = 128;

/// A kind of life event. `taking_space`, `fell_out`, `taken_away`, `traveling_together`,
/// `bathing_together`, `on_a_date`, `showering_together`,
/// `body_washing_together`, `hot_tub_together`, `sauna_together`,
/// the twelve kinds from `using_toilet_together` to `drinking_together`,
/// `hot_spring_together`, `fighting_together`, `working_out_together`,
/// `swimming_together`, `cycling_together`, `hiking_together`,
/// `dancing_together`, `adventuring_together`, `playing_with_fire_together`,
/// `singing_together`,
/// `committing_crime_together`, `fishing_together`,
/// `naked_horse_riding_together`, `naked_yoga_together`,
/// `naked_hiking_together`, `naked_hot_spring_together` and
/// `custom_together` are placed by the
/// engine, never drawn: they appear in responses only, and a `kinds` filter
/// that lists one is rejected. The `message_id` of a together kind a user's
/// action placed is the user's message that asked, not hers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventKindDto {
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
    TakenAway,
    FellOut,
    TravelingTogether,
    Strip,
    BirdEncounter,
    ExWantsBack,
    WantToQuitJob,
    PonderingLife,
    Streaking,
    WantToSeeSea,
    WantHotSpring,
    WantSauna,
    BathingTogether,
    OnADate,
    GotLost,
    Drinking,
    Smoking,
    SmokingWeed,
    JustHaveSex,
    Masturbating,
    MissedRide,
    OnABoat,
    OnACruise,
    OnABus,
    OnATrain,
    OnAPlane,
    Driving,
    OnATaxi,
    OnACarriage,
    UsingToilet,
    Raining,
    Snowing,
    DoingMakeup,
    ChangingClothes,
    Thundering,
    FlashOfInspiration,
    Creating,
    WatchingTv,
    ListeningToRadio,
    ReadingNewspaper,
    WantToPlayWater,
    WantToSwim,
    ShoweringTogether,
    BodyWashingTogether,
    HotTubTogether,
    SaunaTogether,
    UsingToiletTogether,
    SmokingTogether,
    AsleepTogether,
    HavingSexTogether,
    WalkingTogether,
    SmokingWeedTogether,
    JoggingTogether,
    YogaTogether,
    StargazingTogether,
    HorseRidingTogether,
    StreakingTogether,
    DrinkingTogether,
    HotSpringTogether,
    FightingTogether,
    WorkingOutTogether,
    SwimmingTogether,
    ScubaDivingTogether,
    SurfingTogether,
    WindsurfingTogether,
    CyclingTogether,
    HikingTogether,
    SkiingTogether,
    DancingTogether,
    AdventuringTogether,
    PlayingWithFireTogether,
    SingingTogether,
    FreeDivingTogether,
    CommittingCrimeTogether,
    FishingTogether,
    NakedHorseRidingTogether,
    NakedYogaTogether,
    NakedHikingTogether,
    NakedHotSpringTogether,
    NakedDancingTogether,
    MassagingTogether,
    NakedMassagingTogether,
    DiscoTogether,
    RockClimbingTogether,
    EatingMushroomsTogether,
    SunbathingTogether,
    HouseViewingTogether,
    EatingHotpotTogether,
    OnHighSpeedRailTogether,
    EatingTogether,
    DrinkingMilkTeaTogether,
    CookingTogether,
    FormalDinnerTogether,
    SparringTogether,
    CarBuyingTogether,
    CampingTogether,
    BarbecuingTogether,
    HuntingTogether,
    FarmingTogether,
    CatchingFishTogether,
    NakedCatchingFishTogether,
    EatingSeafoodTogether,
    AtInternetCafeTogether,
    CustomTogether,
}

/// Reads the drawable kinds only: a request names kinds to draw, and the
/// engine's own (`EventKind::SPECIAL`) are never drawn.
impl<'de> Deserialize<'de> for EventKindDto {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let name = String::deserialize(d)?;
        match EventKind::parse(&name) {
            Some(k) if !EventKind::SPECIAL.contains(&k) => Ok(k.into()),
            Some(_) => Err(D::Error::custom(format!(
                "`{name}` is placed by the engine and cannot be listed in kinds"
            ))),
            None => Err(D::Error::custom(format!("unknown kind `{name}`"))),
        }
    }
}

impl From<EventKindDto> for EventKind {
    fn from(k: EventKindDto) -> Self {
        match k {
            EventKindDto::PoliceEncounter => EventKind::PoliceEncounter,
            EventKindDto::AnimalEncounter => EventKind::AnimalEncounter,
            EventKindDto::HitStranger => EventKind::HitStranger,
            EventKindDto::HitSuperior => EventKind::HitSuperior,
            EventKindDto::HitClient => EventKind::HitClient,
            EventKindDto::SuddenDesire => EventKind::SuddenDesire,
            EventKindDto::Showering => EventKind::Showering,
            EventKindDto::Bathing => EventKind::Bathing,
            EventKindDto::OnTheWay => EventKind::OnTheWay,
            EventKindDto::PeriodScare => EventKind::PeriodScare,
            EventKindDto::PregnancyScare => EventKind::PregnancyScare,
            EventKindDto::GotBumped => EventKind::GotBumped,
            EventKindDto::WantQuarrel => EventKind::WantQuarrel,
            EventKindDto::WantQuarrelStranger => EventKind::WantQuarrelStranger,
            EventKindDto::WantQuarrelSuperior => EventKind::WantQuarrelSuperior,
            EventKindDto::WantQuarrelClient => EventKind::WantQuarrelClient,
            EventKindDto::ScoldedByStranger => EventKind::ScoldedByStranger,
            EventKindDto::ScoldedBySuperior => EventKind::ScoldedBySuperior,
            EventKindDto::ScoldedByClient => EventKind::ScoldedByClient,
            EventKindDto::SawBag => EventKind::SawBag,
            EventKindDto::SawClothes => EventKind::SawClothes,
            EventKindDto::TempWork => EventKind::TempWork,
            EventKindDto::ExMessage => EventKind::ExMessage,
            EventKindDto::GotHitByStranger => EventKind::GotHitByStranger,
            EventKindDto::GotHitBySuperior => EventKind::GotHitBySuperior,
            EventKindDto::GotHitByClient => EventKind::GotHitByClient,
            EventKindDto::Breakup => EventKind::Breakup,
            EventKindDto::WorkingOut => EventKind::WorkingOut,
            EventKindDto::Reading => EventKind::Reading,
            EventKindDto::Gaming => EventKind::Gaming,
            EventKindDto::AwayFromPhone => EventKind::AwayFromPhone,
            EventKindDto::Unwell => EventKind::Unwell,
            EventKindDto::Irritable => EventKind::Irritable,
            EventKindDto::Busy => EventKind::Busy,
            EventKindDto::InBattle => EventKind::InBattle,
            EventKindDto::Napping => EventKind::Napping,
            EventKindDto::OutShopping => EventKind::OutShopping,
            EventKindDto::BrosGathering => EventKind::BrosGathering,
            EventKindDto::SisGathering => EventKind::SisGathering,
            EventKindDto::AdmiringScenery => EventKind::AdmiringScenery,
            EventKindDto::AdmiringArt => EventKind::AdmiringArt,
            EventKindDto::TakingSelfie => EventKind::TakingSelfie,
            EventKindDto::OnTheRoad => EventKind::OnTheRoad,
            EventKindDto::WatchingShow => EventKind::WatchingShow,
            EventKindDto::HavingSex => EventKind::HavingSex,
            EventKindDto::WantToGoOut => EventKind::WantToGoOut,
            EventKindDto::WantToGoHome => EventKind::WantToGoHome,
            EventKindDto::Sick => EventKind::Sick,
            EventKindDto::Period => EventKind::Period,
            EventKindDto::Hospitalized => EventKind::Hospitalized,
            EventKindDto::PostSurgery => EventKind::PostSurgery,
            EventKindDto::BusinessTrip => EventKind::BusinessTrip,
            EventKindDto::ShortTrip => EventKind::ShortTrip,
            EventKindDto::LongTrip => EventKind::LongTrip,
            EventKindDto::HometownVisit => EventKind::HometownVisit,
            EventKindDto::TakingSpace => EventKind::TakingSpace,
            EventKindDto::TakenAway => EventKind::TakenAway,
            EventKindDto::FellOut => EventKind::FellOut,
            EventKindDto::TravelingTogether => EventKind::TravelingTogether,
            EventKindDto::Strip => EventKind::Strip,
            EventKindDto::BirdEncounter => EventKind::BirdEncounter,
            EventKindDto::ExWantsBack => EventKind::ExWantsBack,
            EventKindDto::WantToQuitJob => EventKind::WantToQuitJob,
            EventKindDto::PonderingLife => EventKind::PonderingLife,
            EventKindDto::Streaking => EventKind::Streaking,
            EventKindDto::WantToSeeSea => EventKind::WantToSeeSea,
            EventKindDto::WantHotSpring => EventKind::WantHotSpring,
            EventKindDto::WantSauna => EventKind::WantSauna,
            EventKindDto::BathingTogether => EventKind::BathingTogether,
            EventKindDto::OnADate => EventKind::OnADate,
            EventKindDto::GotLost => EventKind::GotLost,
            EventKindDto::Drinking => EventKind::Drinking,
            EventKindDto::Smoking => EventKind::Smoking,
            EventKindDto::SmokingWeed => EventKind::SmokingWeed,
            EventKindDto::JustHaveSex => EventKind::JustHaveSex,
            EventKindDto::Masturbating => EventKind::Masturbating,
            EventKindDto::MissedRide => EventKind::MissedRide,
            EventKindDto::OnABoat => EventKind::OnABoat,
            EventKindDto::OnACruise => EventKind::OnACruise,
            EventKindDto::OnABus => EventKind::OnABus,
            EventKindDto::OnATrain => EventKind::OnATrain,
            EventKindDto::OnAPlane => EventKind::OnAPlane,
            EventKindDto::Driving => EventKind::Driving,
            EventKindDto::OnATaxi => EventKind::OnATaxi,
            EventKindDto::OnACarriage => EventKind::OnACarriage,
            EventKindDto::UsingToilet => EventKind::UsingToilet,
            EventKindDto::Raining => EventKind::Raining,
            EventKindDto::DoingMakeup => EventKind::DoingMakeup,
            EventKindDto::ChangingClothes => EventKind::ChangingClothes,
            EventKindDto::Thundering => EventKind::Thundering,
            EventKindDto::FlashOfInspiration => EventKind::FlashOfInspiration,
            EventKindDto::Creating => EventKind::Creating,
            EventKindDto::WatchingTv => EventKind::WatchingTv,
            EventKindDto::ListeningToRadio => EventKind::ListeningToRadio,
            EventKindDto::ReadingNewspaper => EventKind::ReadingNewspaper,
            EventKindDto::WantToPlayWater => EventKind::WantToPlayWater,
            EventKindDto::WantToSwim => EventKind::WantToSwim,
            EventKindDto::Snowing => EventKind::Snowing,
            EventKindDto::ShoweringTogether => EventKind::ShoweringTogether,
            EventKindDto::BodyWashingTogether => EventKind::BodyWashingTogether,
            EventKindDto::HotTubTogether => EventKind::HotTubTogether,
            EventKindDto::SaunaTogether => EventKind::SaunaTogether,
            EventKindDto::UsingToiletTogether => EventKind::UsingToiletTogether,
            EventKindDto::SmokingTogether => EventKind::SmokingTogether,
            EventKindDto::AsleepTogether => EventKind::AsleepTogether,
            EventKindDto::HavingSexTogether => EventKind::HavingSexTogether,
            EventKindDto::WalkingTogether => EventKind::WalkingTogether,
            EventKindDto::SmokingWeedTogether => EventKind::SmokingWeedTogether,
            EventKindDto::JoggingTogether => EventKind::JoggingTogether,
            EventKindDto::YogaTogether => EventKind::YogaTogether,
            EventKindDto::StargazingTogether => EventKind::StargazingTogether,
            EventKindDto::HorseRidingTogether => EventKind::HorseRidingTogether,
            EventKindDto::StreakingTogether => EventKind::StreakingTogether,
            EventKindDto::DrinkingTogether => EventKind::DrinkingTogether,
            EventKindDto::HotSpringTogether => EventKind::HotSpringTogether,
            EventKindDto::FightingTogether => EventKind::FightingTogether,
            EventKindDto::WorkingOutTogether => EventKind::WorkingOutTogether,
            EventKindDto::SwimmingTogether => EventKind::SwimmingTogether,
            EventKindDto::ScubaDivingTogether => EventKind::ScubaDivingTogether,
            EventKindDto::SurfingTogether => EventKind::SurfingTogether,
            EventKindDto::WindsurfingTogether => EventKind::WindsurfingTogether,
            EventKindDto::CyclingTogether => EventKind::CyclingTogether,
            EventKindDto::HikingTogether => EventKind::HikingTogether,
            EventKindDto::SkiingTogether => EventKind::SkiingTogether,
            EventKindDto::DancingTogether => EventKind::DancingTogether,
            EventKindDto::AdventuringTogether => EventKind::AdventuringTogether,
            EventKindDto::PlayingWithFireTogether => EventKind::PlayingWithFireTogether,
            EventKindDto::SingingTogether => EventKind::SingingTogether,
            EventKindDto::FreeDivingTogether => EventKind::FreeDivingTogether,
            EventKindDto::CommittingCrimeTogether => EventKind::CommittingCrimeTogether,
            EventKindDto::FishingTogether => EventKind::FishingTogether,
            EventKindDto::NakedHorseRidingTogether => EventKind::NakedHorseRidingTogether,
            EventKindDto::NakedYogaTogether => EventKind::NakedYogaTogether,
            EventKindDto::NakedHikingTogether => EventKind::NakedHikingTogether,
            EventKindDto::NakedHotSpringTogether => EventKind::NakedHotSpringTogether,
            EventKindDto::NakedDancingTogether => EventKind::NakedDancingTogether,
            EventKindDto::MassagingTogether => EventKind::MassagingTogether,
            EventKindDto::NakedMassagingTogether => EventKind::NakedMassagingTogether,
            EventKindDto::DiscoTogether => EventKind::DiscoTogether,
            EventKindDto::RockClimbingTogether => EventKind::RockClimbingTogether,
            EventKindDto::EatingMushroomsTogether => EventKind::EatingMushroomsTogether,
            EventKindDto::SunbathingTogether => EventKind::SunbathingTogether,
            EventKindDto::HouseViewingTogether => EventKind::HouseViewingTogether,
            EventKindDto::EatingHotpotTogether => EventKind::EatingHotpotTogether,
            EventKindDto::OnHighSpeedRailTogether => EventKind::OnHighSpeedRailTogether,
            EventKindDto::EatingTogether => EventKind::EatingTogether,
            EventKindDto::DrinkingMilkTeaTogether => EventKind::DrinkingMilkTeaTogether,
            EventKindDto::CookingTogether => EventKind::CookingTogether,
            EventKindDto::SparringTogether => EventKind::SparringTogether,
            EventKindDto::CarBuyingTogether => EventKind::CarBuyingTogether,
            EventKindDto::CampingTogether => EventKind::CampingTogether,
            EventKindDto::BarbecuingTogether => EventKind::BarbecuingTogether,
            EventKindDto::HuntingTogether => EventKind::HuntingTogether,
            EventKindDto::FarmingTogether => EventKind::FarmingTogether,
            EventKindDto::CatchingFishTogether => EventKind::CatchingFishTogether,
            EventKindDto::NakedCatchingFishTogether => EventKind::NakedCatchingFishTogether,
            EventKindDto::EatingSeafoodTogether => EventKind::EatingSeafoodTogether,
            EventKindDto::AtInternetCafeTogether => EventKind::AtInternetCafeTogether,
            EventKindDto::FormalDinnerTogether => EventKind::FormalDinnerTogether,
            EventKindDto::CustomTogether => EventKind::CustomTogether,
        }
    }
}

impl From<EventKind> for EventKindDto {
    fn from(k: EventKind) -> Self {
        match k {
            EventKind::PoliceEncounter => EventKindDto::PoliceEncounter,
            EventKind::AnimalEncounter => EventKindDto::AnimalEncounter,
            EventKind::HitStranger => EventKindDto::HitStranger,
            EventKind::HitSuperior => EventKindDto::HitSuperior,
            EventKind::HitClient => EventKindDto::HitClient,
            EventKind::SuddenDesire => EventKindDto::SuddenDesire,
            EventKind::Showering => EventKindDto::Showering,
            EventKind::Bathing => EventKindDto::Bathing,
            EventKind::OnTheWay => EventKindDto::OnTheWay,
            EventKind::PeriodScare => EventKindDto::PeriodScare,
            EventKind::PregnancyScare => EventKindDto::PregnancyScare,
            EventKind::GotBumped => EventKindDto::GotBumped,
            EventKind::WantQuarrel => EventKindDto::WantQuarrel,
            EventKind::WantQuarrelStranger => EventKindDto::WantQuarrelStranger,
            EventKind::WantQuarrelSuperior => EventKindDto::WantQuarrelSuperior,
            EventKind::WantQuarrelClient => EventKindDto::WantQuarrelClient,
            EventKind::ScoldedByStranger => EventKindDto::ScoldedByStranger,
            EventKind::ScoldedBySuperior => EventKindDto::ScoldedBySuperior,
            EventKind::ScoldedByClient => EventKindDto::ScoldedByClient,
            EventKind::SawBag => EventKindDto::SawBag,
            EventKind::SawClothes => EventKindDto::SawClothes,
            EventKind::TempWork => EventKindDto::TempWork,
            EventKind::ExMessage => EventKindDto::ExMessage,
            EventKind::GotHitByStranger => EventKindDto::GotHitByStranger,
            EventKind::GotHitBySuperior => EventKindDto::GotHitBySuperior,
            EventKind::GotHitByClient => EventKindDto::GotHitByClient,
            EventKind::Breakup => EventKindDto::Breakup,
            EventKind::WorkingOut => EventKindDto::WorkingOut,
            EventKind::Reading => EventKindDto::Reading,
            EventKind::Gaming => EventKindDto::Gaming,
            EventKind::AwayFromPhone => EventKindDto::AwayFromPhone,
            EventKind::Unwell => EventKindDto::Unwell,
            EventKind::Irritable => EventKindDto::Irritable,
            EventKind::Busy => EventKindDto::Busy,
            EventKind::InBattle => EventKindDto::InBattle,
            EventKind::Napping => EventKindDto::Napping,
            EventKind::OutShopping => EventKindDto::OutShopping,
            EventKind::BrosGathering => EventKindDto::BrosGathering,
            EventKind::SisGathering => EventKindDto::SisGathering,
            EventKind::AdmiringScenery => EventKindDto::AdmiringScenery,
            EventKind::AdmiringArt => EventKindDto::AdmiringArt,
            EventKind::TakingSelfie => EventKindDto::TakingSelfie,
            EventKind::OnTheRoad => EventKindDto::OnTheRoad,
            EventKind::WatchingShow => EventKindDto::WatchingShow,
            EventKind::HavingSex => EventKindDto::HavingSex,
            EventKind::WantToGoOut => EventKindDto::WantToGoOut,
            EventKind::WantToGoHome => EventKindDto::WantToGoHome,
            EventKind::Sick => EventKindDto::Sick,
            EventKind::Period => EventKindDto::Period,
            EventKind::Hospitalized => EventKindDto::Hospitalized,
            EventKind::PostSurgery => EventKindDto::PostSurgery,
            EventKind::BusinessTrip => EventKindDto::BusinessTrip,
            EventKind::ShortTrip => EventKindDto::ShortTrip,
            EventKind::LongTrip => EventKindDto::LongTrip,
            EventKind::HometownVisit => EventKindDto::HometownVisit,
            EventKind::TakingSpace => EventKindDto::TakingSpace,
            EventKind::TakenAway => EventKindDto::TakenAway,
            EventKind::FellOut => EventKindDto::FellOut,
            EventKind::TravelingTogether => EventKindDto::TravelingTogether,
            EventKind::Strip => EventKindDto::Strip,
            EventKind::BirdEncounter => EventKindDto::BirdEncounter,
            EventKind::ExWantsBack => EventKindDto::ExWantsBack,
            EventKind::WantToQuitJob => EventKindDto::WantToQuitJob,
            EventKind::PonderingLife => EventKindDto::PonderingLife,
            EventKind::Streaking => EventKindDto::Streaking,
            EventKind::WantToSeeSea => EventKindDto::WantToSeeSea,
            EventKind::WantHotSpring => EventKindDto::WantHotSpring,
            EventKind::WantSauna => EventKindDto::WantSauna,
            EventKind::BathingTogether => EventKindDto::BathingTogether,
            EventKind::OnADate => EventKindDto::OnADate,
            EventKind::GotLost => EventKindDto::GotLost,
            EventKind::Drinking => EventKindDto::Drinking,
            EventKind::Smoking => EventKindDto::Smoking,
            EventKind::SmokingWeed => EventKindDto::SmokingWeed,
            EventKind::JustHaveSex => EventKindDto::JustHaveSex,
            EventKind::Masturbating => EventKindDto::Masturbating,
            EventKind::MissedRide => EventKindDto::MissedRide,
            EventKind::OnABoat => EventKindDto::OnABoat,
            EventKind::OnACruise => EventKindDto::OnACruise,
            EventKind::OnABus => EventKindDto::OnABus,
            EventKind::OnATrain => EventKindDto::OnATrain,
            EventKind::OnAPlane => EventKindDto::OnAPlane,
            EventKind::Driving => EventKindDto::Driving,
            EventKind::OnATaxi => EventKindDto::OnATaxi,
            EventKind::OnACarriage => EventKindDto::OnACarriage,
            EventKind::UsingToilet => EventKindDto::UsingToilet,
            EventKind::Raining => EventKindDto::Raining,
            EventKind::DoingMakeup => EventKindDto::DoingMakeup,
            EventKind::ChangingClothes => EventKindDto::ChangingClothes,
            EventKind::Thundering => EventKindDto::Thundering,
            EventKind::FlashOfInspiration => EventKindDto::FlashOfInspiration,
            EventKind::Creating => EventKindDto::Creating,
            EventKind::WatchingTv => EventKindDto::WatchingTv,
            EventKind::ListeningToRadio => EventKindDto::ListeningToRadio,
            EventKind::ReadingNewspaper => EventKindDto::ReadingNewspaper,
            EventKind::WantToPlayWater => EventKindDto::WantToPlayWater,
            EventKind::WantToSwim => EventKindDto::WantToSwim,
            EventKind::Snowing => EventKindDto::Snowing,
            EventKind::ShoweringTogether => EventKindDto::ShoweringTogether,
            EventKind::BodyWashingTogether => EventKindDto::BodyWashingTogether,
            EventKind::HotTubTogether => EventKindDto::HotTubTogether,
            EventKind::SaunaTogether => EventKindDto::SaunaTogether,
            EventKind::UsingToiletTogether => EventKindDto::UsingToiletTogether,
            EventKind::SmokingTogether => EventKindDto::SmokingTogether,
            EventKind::AsleepTogether => EventKindDto::AsleepTogether,
            EventKind::HavingSexTogether => EventKindDto::HavingSexTogether,
            EventKind::WalkingTogether => EventKindDto::WalkingTogether,
            EventKind::SmokingWeedTogether => EventKindDto::SmokingWeedTogether,
            EventKind::JoggingTogether => EventKindDto::JoggingTogether,
            EventKind::YogaTogether => EventKindDto::YogaTogether,
            EventKind::StargazingTogether => EventKindDto::StargazingTogether,
            EventKind::HorseRidingTogether => EventKindDto::HorseRidingTogether,
            EventKind::StreakingTogether => EventKindDto::StreakingTogether,
            EventKind::DrinkingTogether => EventKindDto::DrinkingTogether,
            EventKind::HotSpringTogether => EventKindDto::HotSpringTogether,
            EventKind::FightingTogether => EventKindDto::FightingTogether,
            EventKind::WorkingOutTogether => EventKindDto::WorkingOutTogether,
            EventKind::SwimmingTogether => EventKindDto::SwimmingTogether,
            EventKind::ScubaDivingTogether => EventKindDto::ScubaDivingTogether,
            EventKind::SurfingTogether => EventKindDto::SurfingTogether,
            EventKind::WindsurfingTogether => EventKindDto::WindsurfingTogether,
            EventKind::CyclingTogether => EventKindDto::CyclingTogether,
            EventKind::HikingTogether => EventKindDto::HikingTogether,
            EventKind::SkiingTogether => EventKindDto::SkiingTogether,
            EventKind::DancingTogether => EventKindDto::DancingTogether,
            EventKind::AdventuringTogether => EventKindDto::AdventuringTogether,
            EventKind::PlayingWithFireTogether => EventKindDto::PlayingWithFireTogether,
            EventKind::SingingTogether => EventKindDto::SingingTogether,
            EventKind::FreeDivingTogether => EventKindDto::FreeDivingTogether,
            EventKind::CommittingCrimeTogether => EventKindDto::CommittingCrimeTogether,
            EventKind::FishingTogether => EventKindDto::FishingTogether,
            EventKind::NakedHorseRidingTogether => EventKindDto::NakedHorseRidingTogether,
            EventKind::NakedYogaTogether => EventKindDto::NakedYogaTogether,
            EventKind::NakedHikingTogether => EventKindDto::NakedHikingTogether,
            EventKind::NakedHotSpringTogether => EventKindDto::NakedHotSpringTogether,
            EventKind::NakedDancingTogether => EventKindDto::NakedDancingTogether,
            EventKind::MassagingTogether => EventKindDto::MassagingTogether,
            EventKind::NakedMassagingTogether => EventKindDto::NakedMassagingTogether,
            EventKind::DiscoTogether => EventKindDto::DiscoTogether,
            EventKind::RockClimbingTogether => EventKindDto::RockClimbingTogether,
            EventKind::EatingMushroomsTogether => EventKindDto::EatingMushroomsTogether,
            EventKind::SunbathingTogether => EventKindDto::SunbathingTogether,
            EventKind::HouseViewingTogether => EventKindDto::HouseViewingTogether,
            EventKind::EatingHotpotTogether => EventKindDto::EatingHotpotTogether,
            EventKind::OnHighSpeedRailTogether => EventKindDto::OnHighSpeedRailTogether,
            EventKind::EatingTogether => EventKindDto::EatingTogether,
            EventKind::DrinkingMilkTeaTogether => EventKindDto::DrinkingMilkTeaTogether,
            EventKind::CookingTogether => EventKindDto::CookingTogether,
            EventKind::SparringTogether => EventKindDto::SparringTogether,
            EventKind::CarBuyingTogether => EventKindDto::CarBuyingTogether,
            EventKind::CampingTogether => EventKindDto::CampingTogether,
            EventKind::BarbecuingTogether => EventKindDto::BarbecuingTogether,
            EventKind::HuntingTogether => EventKindDto::HuntingTogether,
            EventKind::FarmingTogether => EventKindDto::FarmingTogether,
            EventKind::CatchingFishTogether => EventKindDto::CatchingFishTogether,
            EventKind::NakedCatchingFishTogether => EventKindDto::NakedCatchingFishTogether,
            EventKind::EatingSeafoodTogether => EventKindDto::EatingSeafoodTogether,
            EventKind::AtInternetCafeTogether => EventKindDto::AtInternetCafeTogether,
            EventKind::FormalDinnerTogether => EventKindDto::FormalDinnerTogether,
            EventKind::CustomTogether => EventKindDto::CustomTogether,
        }
    }
}

/// A life event's category: `short` and `mid` are incidents, `body` and
/// `trip` backgrounds that last days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventCategoryDto {
    Short,
    Mid,
    Body,
    Trip,
}

impl From<eros_engine_core::events::EventCategory> for EventCategoryDto {
    fn from(c: eros_engine_core::events::EventCategory) -> Self {
        use eros_engine_core::events::EventCategory;
        match c {
            EventCategory::Short => EventCategoryDto::Short,
            EventCategory::Mid => EventCategoryDto::Mid,
            EventCategory::Body => EventCategoryDto::Body,
            EventCategory::Trip => EventCategoryDto::Trip,
        }
    }
}

/// A life event: what happened, when it started and ends, whether it keeps
/// the persona offline while it lasts, and the message that told it (`null`
/// for an event that is not told). On a together kind a user's action placed,
/// `message_id` is the user's message that asked, not hers.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct EventView {
    pub kind: EventKindDto,
    pub category: EventCategoryDto,
    /// While it lasts, her 1:1 text turns in any of her sessions ghost,
    /// except turns carrying a user `action` or `image.force`, and except on
    /// a deployment with ghosting off; `/open` returns no greeting.
    pub offline: bool,
    pub started_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub message_id: Option<Uuid>,
    /// The user's words of a `custom_together`, or the words of the style a
    /// dance names (`dancing_together`, `naked_dancing_together`), read from
    /// the message that asked; `null` once that message is gone, for a dance
    /// without a style, and for every other kind.
    pub text: Option<String>,
    /// The beats of the event's script not yet spoken; `0` for an event with
    /// no script (spec 2026-12-29-event-scriptwriter-design.md §10).
    pub beats_left: u32,
}

impl EventView {
    /// The event as `traits`' persona lives it: whether it keeps her offline
    /// depends on the persona for `out_shopping`.
    pub(crate) fn new(
        e: &eros_engine_store::events::EventRecord,
        traits: &eros_engine_core::events::PersonaTraits,
    ) -> Self {
        Self {
            kind: e.kind.into(),
            category: e.kind.category().into(),
            offline: e.kind.is_offline(traits),
            started_at: e.started_at,
            ends_at: e.ends_at,
            message_id: e.message_id,
            text: e.text.clone(),
            beats_left: 0,
        }
    }

    /// With `left` beats of its script still to speak.
    pub(crate) fn with_beats(self, left: usize) -> Self {
        Self {
            beats_left: left as u32,
            ..self
        }
    }

    /// Her period or a late-period scare under way (spec
    /// 2026-11-24-period-cycle-design.md §10): never offline, and a period
    /// her cycle derived has no message.
    pub(crate) fn from_cycle(e: &eros_engine_store::events::CycleEvent) -> Self {
        Self {
            kind: e.kind.into(),
            category: e.kind.category().into(),
            offline: false,
            started_at: e.started_at,
            ends_at: e.ends_at,
            message_id: e.message_id,
            text: None,
            beats_left: 0,
        }
    }
}

/// The kinds a draw may pick: a list of the allowed kinds, or an object of
/// rules (spec 2026-10-17-life-events-run-ins-and-kind-filters-design.md §3).
#[derive(Debug, Clone, PartialEq, utoipa::ToSchema)]
#[serde(untagged)]
pub enum KindsDto {
    /// Only these kinds; `[]` allows none.
    List(Vec<EventKindDto>),
    Rules(KindRulesDto),
}

/// An array reads as the list and an object as the rules; nothing else is
/// accepted. A derived untagged enum would also read an array into the rules
/// struct by position, so `[null]` would allow every kind.
impl<'de> Deserialize<'de> for KindsDto {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Kinds;
        impl<'de> serde::de::Visitor<'de> for Kinds {
            type Value = KindsDto;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an array of kinds or an object of allow and disallow")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> Result<KindsDto, A::Error> {
                Vec::deserialize(serde::de::value::SeqAccessDeserializer::new(seq))
                    .map(KindsDto::List)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<KindsDto, A::Error> {
                KindRulesDto::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(KindsDto::Rules)
            }
        }
        d.deserialize_any(Kinds)
    }
}

/// `allow` is what may be drawn, `disallow` what may not; a kind in both is
/// not drawn. `{}` allows every kind.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct KindRulesDto {
    /// Absent: every kind. `[]`: none.
    #[serde(default)]
    pub allow: Option<Vec<EventKindDto>>,
    /// Absent or `[]`: nothing removed.
    #[serde(default)]
    pub disallow: Option<Vec<EventKindDto>>,
}

/// The kinds a request allows, in draw order.
fn allowed_kinds(kinds: Option<&KindsDto>) -> Vec<EventKind> {
    let listed =
        |ks: &[EventKindDto]| -> Vec<EventKind> { ks.iter().map(|k| (*k).into()).collect() };
    match kinds {
        None => EventKind::ALL.to_vec(),
        Some(KindsDto::List(ks)) => listed(ks),
        Some(KindsDto::Rules(r)) => {
            let allow = r.allow.as_deref().map(listed);
            let disallow = listed(r.disallow.as_deref().unwrap_or_default());
            EventKind::ALL
                .into_iter()
                .filter(|k| allow.as_ref().is_none_or(|a| a.contains(k)))
                .filter(|k| !disallow.contains(k))
                .collect()
        }
    }
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub struct DrawEventRequest {
    /// The caller's idempotency key, scoped to the session: the same key
    /// returns the same event. 1–128 chars of `[A-Za-z0-9_.:-]`.
    pub event_key: String,
    /// The kinds that may be drawn. Absent: all of them. An array allows
    /// the listed kinds (`[]`: none); `{"allow": […], "disallow": […]}`
    /// allows what `allow` lists (absent: every kind) minus what `disallow`
    /// lists.
    #[serde(default)]
    pub kinds: Option<KindsDto>,
    /// As on `/open`: the user's IANA timezone, for `[now]`, and for the month
    /// `snowing` is drawn by when the persona has no timezone of her own.
    #[serde(default)]
    pub user_timezone: Option<String>,
    #[serde(default)]
    pub user_country: Option<String>,
    #[serde(default)]
    pub user_region: Option<String>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub prompt_traits: Option<Vec<PromptTraitDto>>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub memory_scope: Option<MemoryScope>,
    #[serde(default)]
    pub affinity_scope: Option<AffinityScopeDto>,
    #[serde(default)]
    pub audit: Option<LlmAuditDto>,
    /// The caller handles images: a kind about a photo (`taking_selfie`)
    /// then carries her picture, when the deployment configures
    /// `[tasks.chat_image_prompt_compose]`. Absent: words only.
    #[serde(default)]
    pub image: Option<EventImageParams>,
    /// The outfit the persona wears, as on a chat turn: typically one of her
    /// wardrobe entries, not checked against it. 1–64 chars after trim; blank
    /// reads as absent. Her words follow it, and so does her picture.
    #[serde(default)]
    #[schema(max_length = 64)]
    pub outfit: Option<String>,
    /// Answer as a server-sent event stream instead of JSON; an
    /// `Accept: text/event-stream` header asks for the same.
    #[serde(default)]
    pub stream: bool,
}

/// How her picture is composed; each field as on a chat turn's `image`.
#[derive(Debug, Clone, Default, Deserialize, utoipa::ToSchema)]
pub struct EventImageParams {
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub style: Option<StyleKey>,
    #[serde(default)]
    pub style_text: Option<String>,
    #[serde(default)]
    pub aspect_ratio: Option<String>,
    /// Which `[tasks.chat_image_prompt_compose].filter_prompt` variant to use:
    /// an index (`"0"`, `"1"`) for the array shape, or a key (`"a"`, `"b"`)
    /// for the table shape. An unknown one falls back to the built-in
    /// composer prompt.
    #[serde(default)]
    pub prompt_variant: Option<String>,
}

impl From<EventImageParams> for ImageReplyParams {
    fn from(p: EventImageParams) -> Self {
        Self {
            force: false,
            style: p.style,
            style_text: p.style_text,
            aspect_ratio: p.aspect_ratio,
            prompt_variant: p.prompt_variant,
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DrawEventResponse {
    /// The event drawn (or the key's existing one); `null` when nothing
    /// happened.
    pub event: Option<EventView>,
    /// The persona's message telling it; `null` with `event`.
    pub message: Option<GreetingDto>,
    /// Her picture on the message, the restore route's payload. Absent when
    /// the message carries none, or its composed prompt was never recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_request: Option<ImageRequestPayloadResponse>,
}

impl DrawEventResponse {
    fn none() -> Self {
        Self {
            event: None,
            message: None,
            image_request: None,
        }
    }
}

/// The event written under `event_key` in this session, with the message
/// that told it; nulls when there is none.
async fn respond(
    state: &AppState,
    session_id: Uuid,
    event_key: &str,
    traits: &events::PersonaTraits,
) -> Result<DrawEventResponse, AppError> {
    let (event, message, image_request) = stored(state, session_id, event_key, traits).await?;
    Ok(DrawEventResponse {
        event,
        message: message.map(Into::into),
        image_request,
    })
}

/// [`respond`]'s parts: the event, the row that told it, her picture. The
/// `message_id` of a row a user's together action placed is the user's
/// message that asked, never hers
/// ([`eros_engine_store::events::points_at_the_user`]): it returns no message.
async fn stored(
    state: &AppState,
    session_id: Uuid,
    event_key: &str,
    traits: &events::PersonaTraits,
) -> Result<
    (
        Option<EventView>,
        Option<eros_engine_store::chat::ChatMessage>,
        Option<ImageRequestPayloadResponse>,
    ),
    AppError,
> {
    let Some(event) = EventRepo { pool: &state.pool }
        .by_key(session_id, event_key)
        .await?
    else {
        return Ok((None, None, None));
    };
    let told_by = event
        .message_id
        .filter(|_| !eros_engine_store::events::points_at_the_user(event.kind));
    let message = match told_by {
        Some(id) => {
            ChatRepo { pool: &state.pool }
                .message_by_id_in_session(session_id, id)
                .await?
        }
        None => None,
    };
    let image_request = match &message {
        Some(m) => match image_request_payload(state, session_id, m).await {
            Ok(p) => Some(p),
            Err(AppError::NotFound(_)) => None,
            Err(e) => return Err(e),
        },
        None => None,
    };
    Ok((Some(EventView::new(&event, traits)), message, image_request))
}

/// Ask for something to happen in the persona's day.
///
/// The engine draws one kind of event, or none (a short or mid-length
/// incident is under way, every allowed kind is cooling down, she has put a
/// choice to the user and waits for the answer, in any session of the persona,
/// until it is answered or lapses, or a date of the persona has not been
/// settled yet). During a background event (a trip or an
/// illness) only incidents are drawn. A `period` is drawn once per persona
/// and later comes on its own 28-day cycle; `period_scare` is drawn only in
/// the three days before a period is due, lasts until one to three days
/// after it, and does not keep other incidents from happening. The
/// persona then tells the user in one proactive message, persisted like any
/// reply and returned with the event. The offline kinds (`away_from_phone`,
/// `busy`, `in_battle`, `napping`, `bros_gathering`, `sis_gathering`,
/// `having_sex`, and `out_shopping` for a female persona) make her
/// unreachable while they last.
/// `busy`, `in_battle` and a female persona's `out_shopping` are announced in
/// a message at intimacy rung 2 and up; below that, and always for
/// `away_from_phone`, `napping`, `having_sex` and the gatherings, the event comes back with
/// `message: null`. For any other persona `out_shopping` is not offline and
/// is announced at every rung. The same `event_key` returns the same event.
///
/// With `image` in the request and `[tasks.chat_image_prompt_compose]`
/// configured, a `taking_selfie` message also carries her picture: her words
/// are written first, the composer draws from them, and the response's
/// `image_request` is the `image-request` route's payload (absent without a
/// picture). `outfit` dresses her as on a chat turn, in her words and in the
/// picture.
#[utoipa::path(
    post,
    path = "/v2/comp/session/{session_id}/events",
    tag = "companion",
    params(("session_id" = Uuid, Path, description = "Chat session id")),
    request_body = DrawEventRequest,
    responses(
        (status = 200, description = "The event and her message. With `stream: true` in the \
            body or `Accept: text/event-stream`, a server-sent event stream instead: an `event` \
            frame first (`{type, event}`, the event or `null`), then the chat stream's frames \
            for her message: `meta` → `delta`… → `done` → `image_request`? → `final`, or \
            `final` alone when she tells nothing. An `event` that names a `message_id` is not \
            stored until that message's `done` arrives, and then starts at `done.sent_at`. \
            A `sudden_desire` she tells as an ask of hers is the exception: it is stored \
            before the `event` frame, starts at its own `started_at`, and stays if no `done` \
            follows.",
            content(
                (DrawEventResponse = "application/json"),
                (String = "text/event-stream")
            )),
        (status = 400, body = StreamPreErrorBody),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, body = StreamPreErrorBody),
        (status = 404, body = StreamPreErrorBody),
        (status = 409, body = StreamPreErrorBody),
        (status = 422, description = "unknown kind, `taking_space` or `fell_out` in `kinds`, \
            an `outfit` over 64 chars, an unsupported `image.aspect_ratio`, \
            or another malformed body field"),
        (status = 429, description = "per-user in-flight cap reached"),
        (status = "5XX", description = "companion chain exhausted; the provider's own status \
            passes through. Nothing is persisted, except that a `sudden_desire` she was \
            telling as an ask of hers stays, with no message.")
    ),
    security(("bearer" = []))
)]
async fn draw_event(
    State(state): State<AppState>,
    Path(session_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    headers: HeaderMap,
    Json(req): Json<DrawEventRequest>,
) -> Result<Response, AppError> {
    // The generator is not `Send`: it is dropped before the first await.
    let rolls = {
        let mut rng = rand::thread_rng();
        events::Rolls {
            category: rng.gen(),
            kind: rng.gen(),
            duration: rng.gen(),
        }
    };
    if wants_stream(&headers, req.stream) {
        return draw_event_stream_at(&state, session_id, user_id, req, Utc::now(), rolls).await;
    }
    Ok(
        Json(draw_event_at(&state, session_id, user_id, req, Utc::now(), rolls).await?)
            .into_response(),
    )
}

fn invalid_payload(message: String) -> AppError {
    AppError::StreamPre(StreamPreError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_payload",
        message,
        user_message: "请求无效".into(),
        original_user_message_id: None,
    })
}

/// The request, decided: everything the route does before generating.
enum EventPlan {
    /// The key holds an event, or holds one now: an earlier call's, or a kind
    /// she does not tell, just written. Answer by reading the key.
    Stored,
    /// Nothing happens.
    Nothing,
    /// Generate her message. The guard is the user's in-flight slot; `view`
    /// is the event as drawn, not yet stored, but for a sudden desire that
    /// became her `angry` ask, which is.
    Tell {
        guard: crate::state::StreamSlotGuard,
        greeting: Box<Greeting>,
        view: EventView,
    },
}

/// The JSON handler with its clock and rolls injected, for tests.
pub(crate) async fn draw_event_at(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    req: DrawEventRequest,
    now: DateTime<Utc>,
    rolls: events::Rolls,
) -> Result<DrawEventResponse, AppError> {
    let key = req.event_key.clone();
    let (plan, traits) = plan_event(state, session_id, user_id, req, now, rolls).await?;
    let mut ask = None;
    match plan {
        EventPlan::Nothing => return Ok(DrawEventResponse::none()),
        EventPlan::Stored => {}
        EventPlan::Tell {
            guard, greeting, ..
        } => {
            let _guard = guard;
            let asks = matches!(greeting.occasion, Occasion::LifeChoice(_));
            ask = greet(state, *greeting).await?.filter(|_| asks);
        }
    }
    let mut out = respond(state, session_id, &key, &traits).await?;
    // The event's row names no message when what she said is an ask: both are
    // put together here, as the stream's `event` frame has them.
    if let (Some(event), Some(ask)) = (&mut out.event, ask) {
        event.message_id = Some(ask.id);
        out.message = Some(ask.into());
    }
    Ok(out)
}

/// The SSE handler (spec 2026-11-10-proactive-reply-streaming-design.md
/// §4): `event` first, then her message as it is generated.
pub(crate) async fn draw_event_stream_at(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    req: DrawEventRequest,
    now: DateTime<Utc>,
    rolls: events::Rolls,
) -> Result<Response, AppError> {
    let key = req.event_key.clone();
    let tier = req.tier.clone();
    let (plan, traits) = plan_event(state, session_id, user_id, req, now, rolls).await?;
    Ok(match plan {
        EventPlan::Nothing => sse_response(futures_util::stream::iter([
            ProtocolFrame::Event { event: None },
            bare_final(tier),
        ])),
        EventPlan::Stored => {
            let (event, message, image_request) = stored(state, session_id, &key, &traits).await?;
            let mut frames = vec![ProtocolFrame::Event { event }];
            match message {
                Some(row) => frames.extend(replay_frames(
                    &row,
                    image_request.map(|p| ProtocolFrame::ImageRequest {
                        message_id: frame_message_id(p.message_id),
                        composed_prompt: p.composed_prompt,
                        image_ref: p
                            .image_ref
                            .and_then(|r| serde_json::from_value(r.into()).ok())
                            .unwrap_or(eros_engine_core::types::ImageRef::Face),
                        aspect_ratio: p.aspect_ratio,
                        companion: p.companion,
                    }),
                )),
                None => frames.push(bare_final(tier)),
            }
            sse_response(futures_util::stream::iter(frames))
        }
        EventPlan::Tell {
            guard,
            greeting,
            view,
        } => {
            let state = state.clone();
            sse_response(async_stream::stream! {
                // Held while she speaks; a dropped connection drops it with the stream.
                let _guard = guard;
                yield ProtocolFrame::Event { event: Some(view) };
                for await frame in greet_stream(state, *greeting, None) {
                    yield frame;
                }
            })
        }
    })
}

/// The month (1–12) of `now` on her clock (spec 2026-12-08-card-v1-5-persona-
/// keys-weather-rides-and-coat-design.md §4): the zone `[now]` gives her, her
/// own `timezone`, else the user's, else Singapore. The user's zone is parsed
/// as `UserLocale::resolve` parses it, without its warning: the route's own
/// resolve logs an unparseable one.
fn local_month(now: DateTime<Utc>, persona_tz: Option<&str>, user_tz: Option<&str>) -> u32 {
    let user_tz = user_tz
        .map(str::trim)
        .and_then(|s| s.parse::<chrono_tz::Tz>().ok());
    let tz = crate::prompt::persona_clock_tz(persona_tz, user_tz);
    now.with_timezone(&tz).month()
}

/// Whether sex started inside the ovulation day of the cycle `now` is in
/// (spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md Part C),
/// read from the draw's own history: `events::lookback()` covers a whole cycle.
fn sex_on_ovulation_day(
    rows: &CycleRows,
    history: &[events::PastEvent],
    now: DateTime<Utc>,
) -> bool {
    cycle::ovulation_day(rows, now).is_some_and(|(start, end)| {
        history.iter().any(|e| {
            EventKind::SEX.contains(&e.kind)
                && start <= e.started_at
                && e.started_at < end
                && e.started_at <= now
        })
    })
}

/// Validate the request, draw, and decide what the route does next. Also
/// returns the persona's traits, which the answer is read with.
async fn plan_event(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    req: DrawEventRequest,
    now: DateTime<Utc>,
    rolls: events::Rolls,
) -> Result<(EventPlan, events::PersonaTraits), AppError> {
    validate_tier(req.tier.as_deref())?;
    let prompt_traits = validate_prompt_traits(req.prompt_traits.as_deref().unwrap_or(&[]))
        .map_err(|e| invalid_payload(e.to_string()))?;
    let audit =
        validate_llm_audit(req.audit.clone()).map_err(|e| invalid_payload(e.to_string()))?;
    let outfit = validated_outfit(req.outfit.as_deref()).map_err(|message| {
        AppError::StreamPre(StreamPreError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message,
            user_message: "穿着无效".into(),
            original_user_message_id: None,
        })
    })?;
    validate_image_params(req.image.clone().map(ImageReplyParams::from).as_ref())?;
    let key = req.event_key.clone();
    let well_formed = (1..=MAX_EVENT_KEY_CHARS).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'));
    if !well_formed {
        return Err(invalid_payload(format!(
            "event_key must be 1..={MAX_EVENT_KEY_CHARS} chars of [A-Za-z0-9_.:-]"
        )));
    }
    let (_session, persona, instance_id) =
        resolve_text_turn(state, session_id, user_id, "life events").await?;

    let chat_repo = ChatRepo { pool: &state.pool };
    let event_repo = EventRepo { pool: &state.pool };
    let traits = crate::prompt::persona_traits(&persona);
    if event_repo.by_key(session_id, &key).await?.is_some() {
        return Ok((EventPlan::Stored, traits));
    }
    // Inside her sleep window, by her card's clock alone, nothing happens to
    // her (spec 2026-12-20-need-system-2-0-design.md §11.4).
    if crate::prompt::persona_sleeper(&persona)
        .is_some_and(|s| eros_engine_core::sleep::window_at(&s.tz, s.chronotype, now).is_some())
    {
        return Ok((EventPlan::Nothing, traits));
    }
    // She has put a choice to the user and waits for an answer: the ask is
    // the foreground drama, and it keeps an offline stretch from starting
    // mid-question (spec 2026-10-19 §3.1). Any session of the instance.
    let waiting = LifeChoiceRepo { pool: &state.pool }
        .pending_for_instance(instance_id, now)
        .await?;
    if waiting {
        return Ok((EventPlan::Nothing, traits));
    }
    // A date of hers not yet settled (spec 2026-11-12-activity-sub-session-
    // design.md §5.3, §8): she is out with the user, or back with the date
    // not yet in her memory. Any session of the instance.
    if (ActivityRepo { pool: &state.pool })
        .unsettled_for_instance(instance_id)
        .await?
        .is_some()
    {
        return Ok((EventPlan::Nothing, traits));
    }

    let needs = if state.model_config.pde_enabled() {
        crate::pipeline::handlers::load_needs(
            &state.pool,
            instance_id,
            None,
            now,
            crate::prompt::persona_habits(&persona),
            crate::prompt::persona_sleeper(&persona),
        )
        .await?
    } else {
        None
    };
    let mut affinity = AffinityRepo { pool: &state.pool }
        .load_or_create(session_id, user_id, instance_id)
        .await?;
    affinity.apply_time_decay();
    affinity.refresh_endpoints(&state.config.affinity_tuning);
    let history: Vec<events::PastEvent> = event_repo
        .recent(instance_id, now - events::lookback())
        .await?
        .iter()
        .map(|e| e.past())
        .collect();
    // Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    // design.md §2.
    let fkk_lately = traits.health == events::Health::Weak
        && event_repo
            .undressed_since(instance_id, events::follows_since(now))
            .await?;
    let mut allowed = allowed_kinds(req.kinds.as_ref());
    // An offline kind is silence: it follows the ghost protection (the
    // deployment's ghosting switch and the session's message floor).
    let signals =
        crate::pipeline::compute_signals_for_session(&state.pool, session_id, &affinity, None)
            .await?;
    if !state.model_config.pde_ghosting_enabled()
        || signals.message_count < eros_engine_core::ghost::GHOST_MIN_MESSAGES
    {
        allowed.retain(|k| !k.is_offline(&traits));
    }
    let rung = affinity.intimacy_rung();
    // The gate on `strip` (spec 2026-11-08 §3): the session's newest
    // recorded scopes; none recorded reads as not compatible.
    let recorded = chat_repo.latest_scopes(session_id).await?;
    let romance_compatible =
        recorded.is_some_and(|(_, scope)| eros_engine_core::scope::romance_compatible(scope));
    // Any kind of sex ends her virginity (spec 2026-11-11-stocks-lost-
    // habit-events-and-just-have-sex-design.md §4, 2026-11-23-twelve-
    // together-actions-and-propose-design.md §6).
    let ever_had_sex = event_repo
        .ever(instance_id, &events::EventKind::SEX)
        .await?;
    // What is under way at the draw (spec 2026-11-24-period-cycle-design.md
    // §5, §7): the cycle rows the draw reads, and the background and whether
    // her period is under way, which her cue opens with.
    let current = event_repo
        .current(instance_id, None, now, traits.cycle_health())
        .await?;
    let Some(drawn) = events::draw(
        &DrawInput {
            fkk_lately,
            now,
            month: local_month(
                now,
                crate::prompt::meta_str(&persona, "timezone"),
                req.user_timezone.as_deref(),
            ),
            needs: needs.map(|l| l.needs),
            intimacy_rung: rung,
            persona: &traits,
            history: &history,
            allowed: &allowed,
            ever_had_sex,
            romance_compatible,
            cycle: current.cycle_rows,
            sex_on_ovulation_day: sex_on_ovulation_day(&current.cycle_rows, &history, now),
        },
        rolls,
    ) else {
        return Ok((EventPlan::Nothing, traits));
    };

    // A kind she does not tell is written without a message (spec
    // 2026-10-16-life-events-offline-and-scares-design.md §4.1).
    let untold = eros_engine_store::events::NewEvent {
        instance_id,
        session_id,
        event_key: &key,
        kind: drawn.kind,
        started_at: now,
        ends_at: now + drawn.lasts,
    };
    if !events::is_told(drawn.kind, rung, &traits) {
        event_repo.insert(&untold, None).await?;
        return Ok((EventPlan::Stored, traits));
    }

    // What the drawn event is told from: the background, or the
    // middle-ground event that gives way to it (spec 2027-01-02-middle-
    // ground-events-and-four-draw-changes-design.md §5.6).
    let background = current
        .under(drawn.kind)
        .background
        .as_ref()
        .map(|e| e.kind);
    let on_period = current
        .cycle
        .as_ref()
        .is_some_and(|c| c.kind == EventKind::Period);
    // On her period or her ovulation day a sudden desire is her `angry` ask
    // (spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md Parts
    // B and C).
    let angry = if drawn.kind == EventKind::SuddenDesire
        && (on_period || cycle::ovulating(&current.cycle_rows, now))
        && romance_compatible
    {
        desire_turned_angry(state, session_id, user_id, instance_id, now).await?
    } else {
        None
    };
    // Her picture: a kind about a photo, a caller that handles images, and a
    // configured composer (spec 2026-10-26-event-message-image-design.md §3).
    let image = req
        .image
        .filter(|_| {
            drawn.kind.is_photo() && crate::pipeline::stream::pictures_possible(&state.model_config)
        })
        .map(ImageReplyParams::from);

    let guard = state
        .stream_slots
        .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
        .ok_or_else(|| AppError::TooManyRequests("per-user in-flight cap reached".into()))?;
    let locale = UserLocale::resolve(
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );
    let mut metadata = serde_json::Map::new();
    holiday::record_raw(
        &mut metadata,
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );
    let recall_query = chat_repo
        .latest_user_message(session_id)
        .await?
        .as_ref()
        .map(recall_query_text)
        .unwrap_or_default();
    let now_ctx = NowContext::for_user(&locale, now);
    // The id her message is stored under on the streamed path, where the
    // `event` frame names it before she speaks.
    let message_id: Uuid = ulid::Ulid::new().into();
    let view = EventView {
        kind: drawn.kind.into(),
        category: drawn.kind.category().into(),
        offline: drawn.kind.is_offline(&traits),
        started_at: now,
        ends_at: now + drawn.lasts,
        message_id: Some(message_id),
        text: None,
        beats_left: 0,
    };
    let requested = (
        req.memory_scope.unwrap_or_default(),
        req.affinity_scope
            .as_ref()
            .map(AffinityScopeDto::resolve)
            .unwrap_or_default(),
    );
    let (occasion, (memory_scope, affinity_scope)) = match angry {
        // The event is written here with no message of its own, and the ask is
        // what she says, under the scopes the pair's replies recorded, as
        // every ask of hers. An event or an ask that landed meanwhile keeps
        // both from being written.
        Some(cue) => {
            if event_repo.insert(&untold, None).await?.is_none() {
                return Ok((EventPlan::Stored, traits));
            }
            (
                Occasion::LifeChoice(cue),
                recorded.unwrap_or((MemoryScope::default(), AffinityScope::full())),
            )
        }
        None => (
            Occasion::Event {
                event_key: key.clone(),
                kind: drawn.kind,
                lasts: drawn.lasts,
                background,
                on_period,
                image,
                outfit,
            },
            requested,
        ),
    };
    let plan = EventPlan::Tell {
        guard,
        view,
        greeting: Box::new(Greeting {
            session_id,
            user_id,
            instance_id,
            persona: persona.clone(),
            now: now_ctx,
            occasion,
            recall_query,
            since: now,
            tier: req.tier,
            prompt_traits,
            memory_scope,
            affinity_scope,
            audit,
            metadata,
            message_id: Some(message_id),
            image: None,
            placed: None,
        }),
    };
    Ok((plan, traits))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(draw_event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sqlx::PgPool;
    use std::sync::Arc;
    use wiremock::matchers::{body_string_contains, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        assert_scriptwriter_calls, frame_types, mount_composer, mount_scriptwriter, read_sse,
        scripted_event, scriptwriter_on, scriptwriter_payloads, seed_byoc_session, seed_genome,
        seed_instance, seed_session, session_footprint, upstream_sse,
    };

    fn with_companion(mut state: AppState, mock_uri: &str) -> AppState {
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{mock_uri}/api/v1/chat/completions"),
            ),
        );
        state
    }

    async fn mount_companion(mock: &MockServer, reply: &str) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-event",
                "model": "served/companion",
                "choices": [{"message": {"content": reply}}],
            })))
            .mount(mock)
            .await;
    }

    /// The companion plus the image composer (its prompt is "COMPOSE").
    fn with_companion_and_composer(mut state: AppState, mock_uri: &str) -> AppState {
        state = with_companion(state, mock_uri);
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\n\
                 [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\nfilter_prompt = \"COMPOSE\"\n",
            )
            .unwrap(),
        );
        state
    }

    fn selfie_req(key: &str, image: bool) -> DrawEventRequest {
        DrawEventRequest {
            image: image.then(|| EventImageParams {
                aspect_ratio: Some("3:4".into()),
                ..Default::default()
            }),
            ..req(key, Some(vec![EventKindDto::TakingSelfie]))
        }
    }

    /// The message row's metadata.
    async fn row_meta(pool: &PgPool, message_id: Uuid) -> serde_json::Value {
        sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
            .bind(message_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// The compose audit row a marker names: (source, status, inputs).
    async fn compose_row(
        pool: &PgPool,
        marker: &serde_json::Value,
    ) -> (String, String, serde_json::Value) {
        let id: Uuid = marker["compose_event_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        sqlx::query_as("SELECT source, status, inputs FROM engine.chat_images_events WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    fn last_content(call: &serde_json::Value) -> String {
        call["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn calls(mock: &MockServer) -> Vec<serde_json::Value> {
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    /// A persona (`seed_genome`'s prompt is "you are a companion") with one
    /// text session; returns (instance, session).
    async fn setup(pool: &PgPool, user_id: Uuid) -> (Uuid, Uuid) {
        let genome_id = seed_genome(pool, "Aria").await;
        let instance_id = seed_instance(pool, genome_id, user_id).await;
        let session_id = seed_session(pool, user_id, instance_id).await;
        (instance_id, session_id)
    }

    // ── The SSE response (spec 2026-11-10-proactive-reply-streaming-design.md) ──

    async fn mount_streamed(mock: &MockServer, chunks: &[&str]) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(upstream_sse(chunks))
            .mount(mock)
            .await;
    }

    async fn stream_frames(
        state: &AppState,
        session_id: Uuid,
        user_id: Uuid,
        req: DrawEventRequest,
        r: f64,
    ) -> Vec<serde_json::Value> {
        let resp = draw_event_stream_at(state, session_id, user_id, req, Utc::now(), rolls(r))
            .await
            .unwrap();
        assert!(resp.headers()[axum::http::header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream"));
        read_sse(resp).await
    }

    fn temp_work(key: &str) -> DrawEventRequest {
        req(key, Some(vec![EventKindDto::TempWork]))
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn events_stream_leads_with_event(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["外面突然", "下大雨了"]).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let frames = stream_frames(&state, session_id, user_id, temp_work("k1"), 0.1).await;
        assert_eq!(
            frame_types(&frames),
            ["event", "meta", "delta", "delta", "done", "final"]
        );
        let event = &frames[0]["event"];
        assert_eq!(event["kind"], "temp_work");
        let announced: Uuid = event["message_id"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            frames[1]["message_id"],
            crate::pipeline::proactive::frame_message_id(announced),
            "the event names the message meta opens"
        );
        assert_eq!(frames[4]["occasion"], "event");
        assert_eq!(event["beats_left"], 0);

        // The stored event starts when the narration was stored, and keeps
        // the length the frame announced.
        let stored = EventRepo { pool: &pool }
            .by_key(session_id, "k1")
            .await
            .unwrap()
            .expect("stored");
        assert_eq!(stored.message_id, Some(announced));
        let sent_at: DateTime<Utc> = frames[4]["sent_at"].as_str().unwrap().parse().unwrap();
        assert_eq!(stored.started_at, sent_at);
        let started: DateTime<Utc> = event["started_at"].as_str().unwrap().parse().unwrap();
        let ends: DateTime<Utc> = event["ends_at"].as_str().unwrap().parse().unwrap();
        assert_eq!(stored.ends_at - stored.started_at, ends - started);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn events_stream_not_told(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        let state = test_state(pool.clone());

        let frames = stream_frames(
            &state,
            session_id,
            user_id,
            req("a1", Some(vec![EventKindDto::AwayFromPhone])),
            0.1,
        )
        .await;
        assert_eq!(frame_types(&frames), ["event", "final"]);
        assert_eq!(frames[0]["event"]["kind"], "away_from_phone");
        assert!(frames[0]["event"]["message_id"].is_null());
        assert_eq!(frames[0]["event"]["beats_left"], 0);
        assert_eq!(
            event_count(&pool, session_id).await,
            1,
            "stored before the frame"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn events_stream_nothing_drawn(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, tier_gap, asked_at) \
             VALUES ($1, 'ask_for_space', 3, now() - interval '1 hour')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = test_state(pool.clone());

        let frames = stream_frames(&state, session_id, user_id, temp_work("k1"), 0.5).await;
        assert_eq!(frame_types(&frames), ["event", "final"]);
        assert!(frames[0]["event"].is_null());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn events_stream_replay(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["外面突然", "下大雨了"]).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let first = stream_frames(&state, session_id, user_id, temp_work("same"), 0.1).await;
        let again = stream_frames(&state, session_id, user_id, temp_work("same"), 0.9).await;
        assert_eq!(
            frame_types(&again),
            ["event", "meta", "delta", "done", "final"]
        );
        assert_eq!(again[1]["message_id"], first[1]["message_id"]);
        assert_eq!(again[2]["content"], "外面突然下大雨了");
        // A replayed event is the stored one: it starts where `done` said.
        assert_eq!(again[0]["event"]["started_at"], first[4]["sent_at"]);
        assert_eq!(calls(&mock).await.len(), 1, "no second generation");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn events_stream_selfie_carries_image_request(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["刚拍的，好看吗"]).await;
        mount_composer(&mock, "在海边对着镜头笑", "海边自拍").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());

        let frames = stream_frames(&state, session_id, user_id, selfie_req("k1", true), 0.5).await;
        assert_eq!(
            frame_types(&frames),
            ["event", "meta", "delta", "done", "image_request", "final"]
        );
        let img = &frames[4];
        assert_eq!(img["message_id"], frames[1]["message_id"]);
        assert_eq!(img["image_ref"], "face");
        assert_eq!(img["aspect_ratio"], "3:4");
        assert!(!img["composed_prompt"].as_str().unwrap().is_empty());

        // A replay carries the same picture.
        let again = stream_frames(&state, session_id, user_id, selfie_req("k1", true), 0.5).await;
        assert_eq!(
            frame_types(&again),
            ["event", "meta", "delta", "done", "image_request", "final"]
        );
        assert_eq!(again[4]["composed_prompt"], img["composed_prompt"]);
        assert_eq!(again[4]["message_id"], img["message_id"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn events_stream_failure_stores_no_event(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        let body = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": "外面"}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "error"}],
                   "error": {"code": 502, "message": "upstream died"}}),
        );
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
            .mount(&mock)
            .await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let frames = stream_frames(&state, session_id, user_id, temp_work("k1"), 0.1).await;
        assert_eq!(frame_types(&frames), ["event", "meta", "delta", "error"]);
        assert!(frames[0]["event"]["message_id"].is_string());
        assert_eq!(event_count(&pool, session_id).await, 0);
        assert_eq!(event_rows(&pool, session_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn events_stream_blank_stores_no_event(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["  "]).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let frames = stream_frames(&state, session_id, user_id, temp_work("k1"), 0.1).await;
        assert_eq!(frame_types(&frames), ["event", "final"]);
        assert!(
            frames[0]["event"]["message_id"].is_string(),
            "announced with a message that never reached done: withdrawn"
        );
        assert_eq!(event_count(&pool, session_id).await, 0);
    }

    fn req(key: &str, kinds: Option<Vec<EventKindDto>>) -> DrawEventRequest {
        DrawEventRequest {
            event_key: key.into(),
            kinds: kinds.map(KindsDto::List),
            user_timezone: Some("Asia/Taipei".into()),
            ..Default::default()
        }
    }

    // ── Her event's script (spec 2026-12-29-event-scriptwriter-design.md §6) ──

    /// The companion plus a scriptwriter for `temp_work`.
    fn with_companion_and_scriptwriter(state: AppState, mock_uri: &str) -> AppState {
        let mut state = with_companion(state, mock_uri);
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_companion]\nmodel = \"companion\"\n{}",
                scriptwriter_on("temp_work")
            ))
            .unwrap(),
        );
        state
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_drawn_event_gets_its_script(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚被老板叫去加班，晚点聊").await;
        mount_scriptwriter(&mock).await;
        let state = with_companion_and_scriptwriter(test_state(pool.clone()), &mock.uri());

        draw_event_at(
            &state,
            session_id,
            user_id,
            temp_work("k1"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert_eq!(scripted_event(&pool).await, "k1");
        let sent = scriptwriter_payloads(&mock).await;
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0].contains("AI: 刚被老板叫去加班，晚点聊"),
            "{}",
            sent[0]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_streamed_event_gets_its_script(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["刚被老板", "叫去加班"]).await;
        mount_scriptwriter(&mock).await;
        let state = with_companion_and_scriptwriter(test_state(pool.clone()), &mock.uri());

        stream_frames(&state, session_id, user_id, temp_work("k1"), 0.5).await;
        assert_eq!(scripted_event(&pool).await, "k1");
        let sent = scriptwriter_payloads(&mock).await;
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("AI: 刚被老板叫去加班"), "{}", sent[0]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_replayed_by_key_starts_no_second_writer(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚被老板叫去加班，晚点聊").await;
        mount_scriptwriter(&mock).await;
        let state = with_companion_and_scriptwriter(test_state(pool.clone()), &mock.uri());

        for r in [0.1, 0.9] {
            let out = draw_event_at(
                &state,
                session_id,
                user_id,
                temp_work("same"),
                Utc::now(),
                rolls(r),
            )
            .await
            .unwrap();
            assert!(out.event.is_some());
            assert_eq!(scripted_event(&pool).await, "same");
        }
        assert_scriptwriter_calls(&mock, 1).await;
    }

    async fn event_rows(pool: &PgPool, session_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND metadata->>'proactive' = 'event'",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_draw_tells_the_event_and_returns_it(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚被老板叫去加班，晚点聊").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let now = Utc::now() - chrono::Duration::minutes(1);

        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::TempWork])),
            now,
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.expect("an event");
        let m = out.message.expect("a message");
        assert_eq!(e.kind, EventKindDto::TempWork);
        assert_eq!(e.category, EventCategoryDto::Mid);
        assert_eq!(e.message_id, Some(m.message_id));
        assert_eq!(m.content, "刚被老板叫去加班，晚点聊");
        assert_eq!(
            m.occasion,
            crate::routes::session_open::GreetingOccasion::Event
        );
        assert_eq!((e.ends_at - e.started_at).num_hours(), 4);
        assert!(e.started_at > now, "the event's time is when it is written");

        let meta: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(m.message_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(meta["proactive"], json!("event"));
        assert!(meta.get("event").is_none() && meta.get("event_key").is_none());
        let (key, kind): (String, String) = sqlx::query_as(
            "SELECT event_key, kind FROM engine.persona_events WHERE message_id = $1",
        )
        .bind(m.message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((key.as_str(), kind.as_str()), ("k1", "temp_work"));
        assert_eq!(meta["user_timezone"], json!("Asia/Taipei"));

        let c = calls(&mock).await;
        assert_eq!(c.len(), 1);
        let msgs = c[0]["messages"].as_array().unwrap();
        let last = msgs.last().unwrap();
        assert_eq!(last["role"], json!("user"));
        assert_eq!(
            last["content"],
            json!("（你刚临时接到一份工作，得马上去处理。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）")
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_same_key_returns_the_same_event(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "外面突然下大雨了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let kinds = Some(vec![EventKindDto::TempWork]);
        let first = draw_event_at(
            &state,
            session_id,
            user_id,
            req("same", kinds.clone()),
            Utc::now(),
            rolls(0.1),
        )
        .await
        .unwrap();
        let again = draw_event_at(
            &state,
            session_id,
            user_id,
            req("same", kinds),
            Utc::now(),
            rolls(0.9),
        )
        .await
        .unwrap();
        assert_eq!(
            first.message.as_ref().map(|m| m.message_id),
            again.message.as_ref().map(|m| m.message_id)
        );
        assert!(again.event.is_some());
        assert_eq!(calls(&mock).await.len(), 1, "no second generation");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn nothing_is_drawn_while_an_event_is_under_way(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "路上遇到一只小猫").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let first = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::AnimalEncounter])),
            Utc::now(),
            rolls(0.1),
        )
        .await
        .unwrap();
        assert!(first.event.is_some());
        let second = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k2", None),
            Utc::now(),
            rolls(0.1),
        )
        .await
        .unwrap();
        assert!(second.event.is_none() && second.message.is_none());
        assert_eq!(calls(&mock).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_in_another_session_blocks_the_draw(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let other = seed_session(&pool, user_id, instance_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "被警察拦下来问话了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        assert!(draw_event_at(
            &state,
            other,
            user_id,
            req("k1", Some(vec![EventKindDto::PoliceEncounter])),
            Utc::now(),
            rolls(0.1)
        )
        .await
        .unwrap()
        .event
        .is_some());
        let here = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k2", None),
            Utc::now(),
            rolls(0.1),
        )
        .await
        .unwrap();
        assert!(
            here.event.is_none(),
            "the persona is already in the middle of something"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_kind_in_cooldown_is_not_drawn(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        // A temp job that started 5 hours ago and ended an hour ago: over,
        // but still inside its 24-hour cooldown.
        let started = Utc::now() - chrono::Duration::hours(5);
        eros_engine_store::events::EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "old",
                    kind: EventKind::TempWork,
                    started_at: started,
                    ends_at: started + chrono::Duration::hours(4),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "又下雨了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::TempWork])),
            Utc::now(),
            rolls(0.1),
        )
        .await
        .unwrap();
        assert!(out.event.is_none());
        assert!(calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn ex_message_needs_closeness(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "前任给我发消息了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        // A fresh session sits on rung 1; the ex only writes from rung 2.
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::ExMessage])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none() && out.message.is_none());
        assert!(calls(&mock).await.is_empty());
        assert_eq!(event_rows(&pool, session_id).await, 0);
    }

    /// A strip needs rung 3 and a romance-compatible pair, read from the
    /// session's newest recorded scopes (spec 2026-11-08 §3).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_strip_event_needs_a_compatible_pair(pool: PgPool) {
        use eros_engine_core::scope::{AffinityScope, MemoryScope};
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        AffinityRepo { pool: &pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity SET trust = 0.9, intrigue = 0.9, updated_at = now() \
             WHERE session_id = $1",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚把衣服脱了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let draw = |key: &'static str| {
            draw_event_at(
                &state,
                session_id,
                user_id,
                req(key, Some(vec![EventKindDto::Strip])),
                Utc::now(),
                rolls(0.5),
            )
        };
        let out = draw("s1").await.unwrap();
        assert!(
            out.event.is_none(),
            "no recorded scopes reads as not compatible"
        );

        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'assistant', '嗯', $2)",
        )
        .bind(session_id)
        .bind(serde_json::json!({
            "memory_scope": serde_json::to_value(MemoryScope::Full).unwrap(),
            "affinity_scope": serde_json::to_value(AffinityScope::full()).unwrap(),
        }))
        .execute(&pool)
        .await
        .unwrap();
        let out = draw("s2").await.unwrap();
        assert_eq!(
            out.event.map(|e| e.kind),
            Some(EventKindDto::Strip),
            "a compatible pair at rung 3 can draw it"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_allowlist_draws_nothing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none());
        assert!(calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_disallowed_kind_is_not_drawn(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "我现在有点憋着火").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let request = DrawEventRequest {
            kinds: Some(KindsDto::Rules(KindRulesDto {
                allow: Some(vec![EventKindDto::WantQuarrel, EventKindDto::Reading]),
                disallow: Some(vec![EventKindDto::Reading]),
            })),
            ..req("k1", None)
        };
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            request,
            Utc::now(),
            rolls(0.99),
        )
        .await
        .unwrap();
        let e = out.event.expect("an event");
        assert_eq!(e.kind, EventKindDto::WantQuarrel);
        assert_eq!(e.category, EventCategoryDto::Short);
        assert_eq!((e.ends_at - e.started_at).num_minutes(), 60);
        let c = calls(&mock).await;
        let last = c[0]["messages"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(
            last["content"],
            json!("（你现在心里憋着火，很想跟对方吵一架。）")
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_reply_leaves_no_event(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "   ").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::TempWork])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none() && out.message.is_none());
        assert_eq!(event_rows(&pool, session_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_malformed_key_is_rejected(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let state = test_state(pool.clone());
        for key in ["", "has space", &"x".repeat(129)] {
            let err = draw_event_at(
                &state,
                session_id,
                user_id,
                req(key, None),
                Utc::now(),
                rolls(0.5),
            )
            .await
            .err()
            .unwrap_or_else(|| panic!("{key:?} accepted"));
            assert!(
                matches!(
                    err,
                    AppError::StreamPre(StreamPreError {
                        status: StatusCode::BAD_REQUEST,
                        ..
                    })
                ),
                "{key:?}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_session_gate_applies(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let state = test_state(pool.clone());
        let status = |e: AppError| match e {
            AppError::StreamPre(p) => p.status,
            other => panic!("{other:?}"),
        };
        let stranger = draw_event_at(
            &state,
            session_id,
            Uuid::new_v4(),
            req("k", None),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(status(stranger), StatusCode::FORBIDDEN);
        let missing = draw_event_at(
            &state,
            Uuid::new_v4(),
            user_id,
            req("k", None),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(status(missing), StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn events_refuse_a_byoc_session(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = seed_byoc_session(&pool, user_id).await;
        let before = session_footprint(&pool, session_id).await;
        let err = draw_event_at(
            &test_state(pool.clone()),
            session_id,
            user_id,
            req("k", None),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .err()
        .unwrap();
        let AppError::StreamPre(e) = err else {
            panic!("expected a coded error")
        };
        assert_eq!(
            (e.status, e.code),
            (StatusCode::BAD_REQUEST, "byoc_unsupported")
        );
        assert_eq!(session_footprint(&pool, session_id).await, before);
    }

    fn rolls(r: f64) -> events::Rolls {
        events::Rolls {
            category: r,
            kind: r,
            duration: r,
        }
    }

    async fn set_art(pool: &PgPool, instance_id: Uuid, art: serde_json::Value) {
        sqlx::query(
            "UPDATE engine.persona_genomes SET art_metadata = $2 \
             WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
        )
        .bind(instance_id)
        .bind(art)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_drawn_length_sets_when_the_event_ends(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "我出发去旅行啦").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::LongTrip])),
            Utc::now(),
            events::Rolls {
                category: 0.5,
                kind: 0.5,
                duration: 0.0,
            },
        )
        .await
        .unwrap();
        let e = out.event.expect("a trip");
        assert_eq!(e.kind, EventKindDto::LongTrip);
        assert_eq!(e.category, EventCategoryDto::Trip);
        assert_eq!((e.ends_at - e.started_at).num_hours(), 72);
        let c = calls(&mock).await;
        let last = c[0]["messages"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(
            last["content"],
            json!("（你刚出发去长途旅行，要去 3 天。）")
        );
    }

    /// Spec 2027-01-02-middle-ground-events-and-four-draw-changes-design.md
    /// §5.3, §5.6: an incident is drawn over her work when no background is
    /// under way, told from her work, which goes on behind it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_incident_over_her_work_is_told_from_her_work(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let started = Utc::now() - chrono::Duration::hours(1);
        eros_engine_store::events::EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "work",
                    kind: EventKind::TempWork,
                    started_at: started,
                    ends_at: started + chrono::Duration::hours(4),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "忙里偷闲看到一只小猫").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::AnimalEncounter])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_some());
        let c = calls(&mock).await;
        let msgs = c[0]["messages"].as_array().unwrap();
        assert_eq!(
            msgs.last().unwrap()["content"],
            json!("（你临时接到一份工作，正在处理。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）")
        );
        assert!(
            c[0]
                .to_string()
                .contains("- 正在经历：临时接到工作（约 3 小时后结束）"),
            "{}",
            c[0]
        );
        let now = eros_engine_store::events::EventRepo { pool: &pool }
            .current(instance_id, None, Utc::now(), None)
            .await
            .unwrap();
        assert_eq!(
            now.foreground.map(|e| e.kind),
            Some(EventKind::AnimalEncounter)
        );
        assert_eq!(now.background.map(|e| e.kind), Some(EventKind::TempWork));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_incident_during_a_trip_is_told_from_the_trip(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let started = Utc::now() - chrono::Duration::hours(2);
        eros_engine_store::events::EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "trip",
                    kind: EventKind::BusinessTrip,
                    started_at: started,
                    ends_at: started + chrono::Duration::hours(24),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "出差路上遇到一只小猫").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::AnimalEncounter])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_some());
        let c = calls(&mock).await;
        let msgs = c[0]["messages"].as_array().unwrap();
        assert_eq!(
            msgs.last().unwrap()["content"],
            json!("（你正在外地出差。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）")
        );
        assert!(
            c[0].to_string()
                .contains("- 正在经历：出差（约 22 小时后结束）"),
            "{}",
            c[0]
        );
    }

    /// Spec 2026-11-24-period-cycle-design.md §7.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_incident_during_her_period_opens_with_it(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        set_art(&pool, instance_id, json!({"gender": "female"})).await;
        // Fifty hours of it remain: the prompt reads a span of 48 hours or
        // more in whole days, rounded, so this sits inside 「2 天」.
        let started = Utc::now() - chrono::Duration::hours(22);
        EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "period",
                    kind: EventKind::Period,
                    started_at: started,
                    ends_at: started + chrono::Duration::days(3),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "肚子痛还遇到一只小猫").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::AnimalEncounter])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_some());
        let c = calls(&mock).await;
        let msgs = c[0]["messages"].as_array().unwrap();
        assert_eq!(
            msgs.last().unwrap()["content"],
            json!("（你正在经期。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）")
        );
        assert!(
            c[0].to_string()
                .contains("- 正在经历：月经中（约 2 天后结束）"),
            "{}",
            c[0]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn period_is_drawn_only_for_a_female_persona(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "那个来了，肚子好痛").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let only = || req("k", Some(vec![EventKindDto::Period]));
        let out = draw_event_at(&state, session_id, user_id, only(), Utc::now(), rolls(0.5))
            .await
            .unwrap();
        assert!(out.event.is_none());
        assert!(calls(&mock).await.is_empty());
        set_art(&pool, instance_id, json!({"gender": "female"})).await;
        let out = draw_event_at(&state, session_id, user_id, only(), Utc::now(), rolls(0.5))
            .await
            .unwrap();
        assert_eq!(out.event.map(|e| e.kind), Some(EventKindDto::Period));
    }

    /// Spec 2026-11-24-period-cycle-design.md §5: `period` is drawn only
    /// without an anchor, and lasts the days her health gives.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_second_period_is_never_drawn(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        set_art(&pool, instance_id, json!({"gender": "female"})).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "那个来了，肚子好痛").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let only = |key: &str| req(key, Some(vec![EventKindDto::Period]));
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            only("k1"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let first = out.event.expect("her first period");
        assert_eq!(first.kind, EventKindDto::Period);
        assert_eq!(first.ends_at - first.started_at, chrono::Duration::days(3));
        // The row moves back in time rather than the draw forward: a told
        // event is stored at the clock. Forty days on, every cooldown has
        // passed and the period her cycle derives has ended.
        for (key, days) in [("k2", 10), ("k3", 40)] {
            sqlx::query(
                "UPDATE engine.persona_events \
                    SET started_at = $2, ends_at = $2 + interval '3 days' \
                  WHERE session_id = $1 AND kind = 'period'",
            )
            .bind(session_id)
            .bind(first.started_at - chrono::Duration::days(days))
            .execute(&pool)
            .await
            .unwrap();
            let out = draw_event_at(
                &state,
                session_id,
                user_id,
                only(key),
                Utc::now(),
                rolls(0.5),
            )
            .await
            .unwrap();
            assert!(out.event.is_none(), "{days} days on");
        }
    }

    /// Spec 2026-11-24-period-cycle-design.md §6.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_scare_is_drawn_before_the_due_moment_and_outlives_it(pool: PgPool) {
        use chrono::SubsecRound;
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        set_art(&pool, instance_id, json!({"gender": "female"})).await;
        rung_two(&pool, session_id, user_id, instance_id).await;
        let now = Utc::now().trunc_subsecs(6);
        // Her period started 27 days ago: the next one is due tomorrow.
        let anchor = now - chrono::Duration::days(27);
        EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "anchor",
                    kind: EventKind::Period,
                    started_at: anchor,
                    ends_at: anchor + chrono::Duration::days(3),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["按日子该来了"]).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        let resp = draw_event_stream_at(
            &state,
            session_id,
            user_id,
            req("s1", Some(vec![EventKindDto::PeriodScare])),
            now,
            events::Rolls {
                category: 0.5,
                kind: 0.5,
                duration: 0.0,
            },
        )
        .await
        .unwrap();
        let frames = read_sse(resp).await;
        let scare = &frames[0]["event"];
        assert_eq!(scare["kind"], "period_scare", "{frames:?}");
        let ends_at: DateTime<Utc> = scare["ends_at"].as_str().unwrap().parse().unwrap();
        assert_eq!(ends_at, now + chrono::Duration::hours(48));
        assert_eq!(scare["offline"], false);

        // An hour into the scare, an incident still happens.
        let resp = draw_event_stream_at(
            &state,
            session_id,
            user_id,
            req("s2", Some(vec![EventKindDto::AnimalEncounter])),
            now + chrono::Duration::hours(1),
            rolls(0.5),
        )
        .await
        .unwrap();
        let frames = read_sse(resp).await;
        assert_eq!(frames[0]["event"]["kind"], "animal_encounter", "{frames:?}");
    }

    /// Spec 2026-11-24-period-cycle-design.md §4.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_species_draws_period_only_when_her_card_says_so(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "那个来了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let only = || req("k", Some(vec![EventKindDto::Period]));
        set_art(
            &pool,
            instance_id,
            json!({"gender": "female", "species": "elf"}),
        )
        .await;
        let out = draw_event_at(&state, session_id, user_id, only(), Utc::now(), rolls(0.5))
            .await
            .unwrap();
        assert!(out.event.is_none());
        set_art(
            &pool,
            instance_id,
            json!({"gender": "female", "species": "elf", "period": true}),
        )
        .await;
        let out = draw_event_at(&state, session_id, user_id, only(), Utc::now(), rolls(0.5))
            .await
            .unwrap();
        assert_eq!(out.event.map(|e| e.kind), Some(EventKindDto::Period));
    }

    /// `n` user rows in the session: what the ghost protection counts.
    async fn seed_user_messages(pool: &PgPool, session_id: Uuid, n: usize) {
        for _ in 0..n {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content) \
                 VALUES ($1, 'user', 'hi')",
            )
            .bind(session_id)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    async fn event_count(pool: &PgPool, session_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.persona_events WHERE session_id = $1")
            .bind(session_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn away_from_phone_is_not_drawn_before_the_ghost_threshold(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let state = test_state(pool.clone());
        let only = |key: &str| req(key, Some(vec![EventKindDto::AwayFromPhone]));

        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            only("a1"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none(), "a fresh session has no messages");
        assert_eq!(event_count(&pool, session_id).await, 0);

        seed_user_messages(&pool, session_id, 9).await;
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            only("a2"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none(), "nine messages are still below ten");
        assert_eq!(event_count(&pool, session_id).await, 0);

        seed_user_messages(&pool, session_id, 1).await;
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            only("a3"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert_eq!(
            out.event.map(|e| e.kind),
            Some(EventKindDto::AwayFromPhone),
            "ten messages lift the veto"
        );
        assert_eq!(event_count(&pool, session_id).await, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_ghost_threshold_leaves_other_kinds_alone(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "外面突然下大雨了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::TempWork])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert_eq!(
            out.event.map(|e| e.kind),
            Some(EventKindDto::TempWork),
            "a fresh session still draws the kinds that tell a message"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn away_from_phone_is_not_drawn_while_ghosting_is_off(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        let only = |key: &str| req(key, Some(vec![EventKindDto::AwayFromPhone]));
        let mut off = test_state(pool.clone());
        off.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.pde_decision]\nmodel = \"judge\"\nghosting = false\n",
            )
            .unwrap(),
        );
        assert!(!off.model_config.pde_ghosting_enabled());

        let out = draw_event_at(
            &off,
            session_id,
            user_id,
            only("a1"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none() && out.message.is_none());
        assert_eq!(event_count(&pool, session_id).await, 0);

        // The same session draws it once the switch is on.
        let on = test_state(pool.clone());
        assert!(on.model_config.pde_ghosting_enabled());
        let out = draw_event_at(&on, session_id, user_id, only("a2"), Utc::now(), rolls(0.5))
            .await
            .unwrap();
        assert_eq!(out.event.map(|e| e.kind), Some(EventKindDto::AwayFromPhone));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn having_sex_is_stripped_like_any_offline_kind(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        // `having_sex` is drawn for a sex addict only.
        set_art(&pool, instance_id, json!({"sex_addict": true})).await;
        let only = |key: &str| req(key, Some(vec![EventKindDto::HavingSex]));
        let mut off = test_state(pool.clone());
        off.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.pde_decision]\nmodel = \"judge\"\nghosting = false\n",
            )
            .unwrap(),
        );
        let out = draw_event_at(
            &off,
            session_id,
            user_id,
            only("x1"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none() && out.message.is_none());
        assert_eq!(event_count(&pool, session_id).await, 0);

        // Ghosting on: written without a message at rung 1 …
        let mock = MockServer::start().await;
        let on = with_companion(test_state(pool.clone()), &mock.uri());
        let earlier = Utc::now() - chrono::Duration::hours(61);
        let out = draw_event_at(&on, session_id, user_id, only("x2"), earlier, rolls(0.5))
            .await
            .unwrap();
        let e = out.event.expect("having_sex at rung 1");
        assert!(e.offline && e.message_id.is_none() && out.message.is_none());

        // … and at rung 2 alike: it is never announced.
        let other = seed_session(&pool, user_id, instance_id).await;
        seed_user_messages(&pool, other, 10).await;
        rung_two(&pool, other, user_id, instance_id).await;
        let out = draw_event_at(&on, other, user_id, only("x3"), Utc::now(), rolls(0.5))
            .await
            .unwrap();
        let e = out.event.expect("having_sex at rung 2");
        assert!(e.offline && e.message_id.is_none() && out.message.is_none());
        assert!(calls(&mock).await.is_empty(), "nothing is generated");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn draw_reads_whether_she_ever_had_sex(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        set_art(
            &pool,
            instance_id,
            json!({"is_virgin": true, "sex_addict": true}),
        )
        .await;
        let long_ago = Utc::now() - chrono::Duration::days(200);
        eros_engine_store::events::EventRepo { pool: &pool }
            .insert_preempting(&eros_engine_store::events::NewEvent {
                instance_id,
                session_id,
                event_key: "old",
                kind: EventKind::HavingSex,
                started_at: long_ago,
                ends_at: long_ago + chrono::Duration::hours(1),
            })
            .await
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "在看书").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req(
                "x1",
                Some(vec![EventKindDto::HavingSex, EventKindDto::Reading]),
            ),
            Utc::now(),
            rolls(0.8),
        )
        .await
        .unwrap();
        // Draw order is Reading 2 then HavingSex: 1 once she has (0.8 × 3 =
        // 2.4 lands on HavingSex), 0.2 if the read were not wired (0.8 × 2.2
        // = 1.76 would land on Reading).
        assert_eq!(
            out.event.map(|e| e.kind),
            Some(EventKindDto::HavingSex),
            "the ever-had-sex read reaches the draw"
        );
    }

    /// Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §2: `fkk` is read back from the message
    /// for the draw, for a persona of weak health alone.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_fkk_event_makes_a_weak_persona_likelier_unwell(pool: PgPool) {
        for (health, fkk, kind) in [
            ("weak", true, EventKindDto::Unwell),
            ("weak", false, EventKindDto::Reading),
            ("normal", true, EventKindDto::Reading),
        ] {
            let user_id = Uuid::new_v4();
            let (instance_id, session_id) = setup(&pool, user_id).await;
            seed_user_messages(&pool, session_id, 10).await;
            set_art(&pool, instance_id, json!({ "health": health })).await;
            let then = Utc::now() - chrono::Duration::hours(5);
            let asked: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
                 VALUES ($1, 'user', '', $2, $3) RETURNING id",
            )
            .bind(session_id)
            .bind(json!({"action": {"type": "jog_together", "fkk": fkk, "response": "accept"}}))
            .bind(then)
            .fetch_one(&pool)
            .await
            .unwrap();
            let mut tx = pool.begin().await.unwrap();
            eros_engine_store::events::EventRepo::place_together_in_tx(
                &mut tx,
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "jog",
                    kind: EventKind::JoggingTogether,
                    started_at: then,
                    ends_at: then + chrono::Duration::hours(1),
                },
                asked,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            let mock = MockServer::start().await;
            mount_companion(&mock, "在看书").await;
            let state = with_companion(test_state(pool.clone()), &mock.uri());
            // Draw order is Reading 2 then Unwell 1, or 3 for a weak persona:
            // 0.5 × 3 = 1.5 is Reading, 0.5 × 5 = 2.5 is Unwell.
            let out = draw_event_at(
                &state,
                session_id,
                user_id,
                req(
                    "x1",
                    Some(vec![EventKindDto::Reading, EventKindDto::Unwell]),
                ),
                Utc::now(),
                rolls(0.5),
            )
            .await
            .unwrap();
            assert_eq!(out.event.map(|e| e.kind), Some(kind), "{health} {fkk}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_just_have_sex_row_ends_her_virginity_too(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        set_art(
            &pool,
            instance_id,
            json!({"is_virgin": true, "sex_addict": true}),
        )
        .await;
        let long_ago = Utc::now() - chrono::Duration::days(200);
        eros_engine_store::events::EventRepo { pool: &pool }
            .insert_preempting(&eros_engine_store::events::NewEvent {
                instance_id,
                session_id,
                event_key: "old",
                kind: EventKind::JustHaveSex,
                started_at: long_ago,
                ends_at: long_ago + chrono::Duration::hours(1),
            })
            .await
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "在看书").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req(
                "x1",
                Some(vec![EventKindDto::HavingSex, EventKindDto::Reading]),
            ),
            Utc::now(),
            rolls(0.8),
        )
        .await
        .unwrap();
        // Draw order is Reading 2 then HavingSex: 1 once she has (0.8 × 3 =
        // 2.4 lands on HavingSex), 0.2 if the read were not wired (0.8 × 2.2
        // = 1.76 would land on Reading).
        assert_eq!(
            out.event.map(|e| e.kind),
            Some(EventKindDto::HavingSex),
            "a just_have_sex row counts as having had sex"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn away_from_phone_is_drawn_without_a_message(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        let mock = MockServer::start().await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("a1", Some(vec![EventKindDto::AwayFromPhone])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.expect("an away stretch");
        assert_eq!(e.kind, EventKindDto::AwayFromPhone);
        assert_eq!(e.message_id, None);
        assert!(out.message.is_none());
        // 1–3 h, duration roll 0.5 → 1 + ⌊0.5 × 3⌋ = 2 h.
        assert_eq!((e.ends_at - e.started_at).num_hours(), 2);
        assert!(calls(&mock).await.is_empty(), "nothing is generated");
        assert_eq!(event_rows(&pool, session_id).await, 0, "no message row");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_same_key_returns_the_same_away_event(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        let state = test_state(pool.clone());
        let only = || req("a1", Some(vec![EventKindDto::AwayFromPhone]));
        let first = draw_event_at(&state, session_id, user_id, only(), Utc::now(), rolls(0.1))
            .await
            .unwrap()
            .event
            .expect("drawn");
        let again = draw_event_at(&state, session_id, user_id, only(), Utc::now(), rolls(0.9))
            .await
            .unwrap()
            .event
            .expect("the same");
        assert_eq!(
            (first.started_at, first.ends_at),
            (again.started_at, again.ends_at)
        );
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.persona_events WHERE session_id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 1);
    }

    /// Put the session's relationship on rung 2: bond (0.6 + 0.6) / 2 = 0.6.
    async fn rung_two(pool: &PgPool, session_id: Uuid, user_id: Uuid, instance_id: Uuid) {
        AffinityRepo { pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity SET trust = 0.6, intrigue = 0.6, updated_at = now() \
             WHERE session_id = $1",
        )
        .bind(session_id)
        .execute(pool)
        .await
        .unwrap();
    }

    const OFFLINE: [EventKindDto; 4] = [
        EventKindDto::AwayFromPhone,
        EventKindDto::Busy,
        EventKindDto::InBattle,
        EventKindDto::Napping,
    ];

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_ghost_protection_keeps_every_offline_kind_out(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let state = test_state(pool.clone());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("a1", Some(OFFLINE.to_vec())),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none(), "a fresh session is below the floor");

        seed_user_messages(&pool, session_id, 10).await;
        let mut off = test_state(pool.clone());
        off.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.pde_decision]\nmodel = \"judge\"\nghosting = false\n",
            )
            .unwrap(),
        );
        let out = draw_event_at(
            &off,
            session_id,
            user_id,
            req("a2", Some(OFFLINE.to_vec())),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none(), "ghosting is off");
        assert_eq!(event_count(&pool, session_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn busy_is_announced_only_to_someone_close(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "我先去忙了，晚点找你").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());

        // Rung 1, 13 hours ago: she goes quiet without a word.
        let earlier = Utc::now() - chrono::Duration::hours(13);
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("b1", Some(vec![EventKindDto::Busy])),
            earlier,
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.expect("busy");
        assert!(e.offline);
        assert_eq!((e.message_id, out.message.is_none()), (None, true));
        assert!(calls(&mock).await.is_empty());

        // Rung 2, a fresh session of the same persona: she says so first.
        let other = seed_session(&pool, user_id, instance_id).await;
        seed_user_messages(&pool, other, 10).await;
        rung_two(&pool, other, user_id, instance_id).await;
        let out = draw_event_at(
            &state,
            other,
            user_id,
            req("b2", Some(vec![EventKindDto::Busy])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.expect("busy, announced");
        assert!(e.offline && e.message_id.is_some());
        assert_eq!(
            out.message.expect("the announcement").content,
            "我先去忙了，晚点找你"
        );
        assert!(calls(&mock).await[0]
            .to_string()
            .contains("（你接下来要忙一阵，这段时间顾不上看手机。）"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn asleep_is_never_announced(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        rung_two(&pool, session_id, user_id, instance_id).await;
        let mock = MockServer::start().await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("s1", Some(vec![EventKindDto::Napping])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.expect("napping");
        assert!(e.offline && e.message_id.is_none() && out.message.is_none());
        assert!(calls(&mock).await.is_empty());
    }

    /// Spec 2026-12-20-need-system-2-0-design.md §11.4: nothing is drawn
    /// inside her window, by her card's clock alone. 19:00 UTC is 03:00 in
    /// Taipei: a night owl is still up, and a persona whose card has no
    /// clock draws at night as she always did.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn nothing_is_drawn_while_she_sleeps(pool: PgPool) {
        let night: DateTime<Utc> = "2026-12-20T19:00:00Z".parse().unwrap();
        let mock = MockServer::start().await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let draw = |session_id, user_id, key: &'static str| {
            let state = state.clone();
            async move {
                draw_event_at(
                    &state,
                    session_id,
                    user_id,
                    req(key, Some(vec![EventKindDto::Napping])),
                    night,
                    rolls(0.5),
                )
                .await
                .unwrap()
                .event
            }
        };

        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        set_art(&pool, instance_id, json!({"timezone": "Asia/Taipei"})).await;
        assert!(draw(session_id, user_id, "n1").await.is_none());
        set_art(
            &pool,
            instance_id,
            json!({"timezone": "Asia/Taipei", "chronotype": "nightowl"}),
        )
        .await;
        assert!(draw(session_id, user_id, "n2").await.is_some());

        let other = Uuid::new_v4();
        let (_, session_id) = setup(&pool, other).await;
        seed_user_messages(&pool, session_id, 10).await;
        assert!(draw(session_id, other, "n3").await.is_some());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_announcement_writes_nothing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        rung_two(&pool, session_id, user_id, instance_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "   ").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("b1", Some(vec![EventKindDto::Busy])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none() && out.message.is_none());
        assert_eq!(event_count(&pool, session_id).await, 0, "no silence either");
    }

    #[test]
    fn each_form_of_kinds_resolves_to_its_set() {
        use EventKind::{Reading, SuddenDesire, WantQuarrel};
        let parse = |kinds: Option<serde_json::Value>| -> Vec<EventKind> {
            let mut body = json!({"event_key": "k"});
            if let Some(v) = kinds {
                body["kinds"] = v;
            }
            let r: DrawEventRequest = serde_json::from_value(body).unwrap();
            allowed_kinds(r.kinds.as_ref())
        };
        let all = EventKind::ALL.to_vec();
        let cases: [(Option<serde_json::Value>, Vec<EventKind>); 9] = [
            (None, all.clone()),
            (Some(json!(null)), all.clone()),
            (Some(json!([])), vec![]),
            (
                Some(json!(["reading", "want_quarrel"])),
                vec![Reading, WantQuarrel],
            ),
            (Some(json!({})), all.clone()),
            (Some(json!({"allow": null, "disallow": []})), all.clone()),
            (Some(json!({"allow": []})), vec![]),
            (
                Some(json!({"allow": ["reading", "want_quarrel"]})),
                vec![WantQuarrel, Reading],
            ),
            (
                Some(json!({"allow": ["reading", "want_quarrel"], "disallow": ["want_quarrel"]})),
                vec![Reading],
            ),
        ];
        for (kinds, want) in cases {
            assert_eq!(parse(kinds.clone()), want, "{kinds:?}");
        }
        let without = parse(Some(json!({"disallow": ["sudden_desire"]})));
        assert_eq!(without.len(), EventKind::ALL.len() - 1);
        assert!(!without.contains(&SuddenDesire));
    }

    #[test]
    fn a_kinds_object_rejects_unknown_keys_and_kinds() {
        for kinds in [
            json!({"deny": ["sudden_desire"]}),
            json!({"disallow": ["dragon"]}),
            json!({"allow": ["dragon"]}),
            json!({"allow": "reading"}),
            json!("reading"),
            json!(5),
            json!([null]),
            json!([["reading"]]),
            json!([{"allow": ["reading"]}]),
        ] {
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": kinds})
                )
                .is_err(),
                "{kinds}"
            );
        }
    }

    #[test]
    fn a_deleted_kind_in_kinds_is_unknown() {
        for name in [
            "grocery_shopping",
            "weather_change",
            "watching_match",
            "quarrel",
            "hit_someone",
            "got_hit",
            "scolded_superior",
        ] {
            for kinds in [
                json!([name]),
                json!({"allow": [name]}),
                json!({"disallow": [name]}),
            ] {
                assert!(
                    serde_json::from_value::<DrawEventRequest>(
                        json!({"event_key": "k", "kinds": kinds})
                    )
                    .is_err(),
                    "{kinds}"
                );
            }
        }
    }

    /// Spec 2026-11-19-vehicles-actions-species-design.md §2.
    #[test]
    fn the_vehicle_kinds_cross_the_wire() {
        for (name, kind) in [
            ("on_a_boat", EventKind::OnABoat),
            ("on_a_cruise", EventKind::OnACruise),
            ("on_a_bus", EventKind::OnABus),
            ("on_a_train", EventKind::OnATrain),
            ("on_a_plane", EventKind::OnAPlane),
            ("driving", EventKind::Driving),
        ] {
            let dto: EventKindDto =
                serde_json::from_value(json!(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(EventKind::from(dto), kind, "{name}");
            assert_eq!(
                serde_json::to_value(EventKindDto::from(kind)).unwrap(),
                json!(name)
            );
        }
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §4, §5: the weather and the two rides are drawable, so a request may
    /// list them.
    #[test]
    fn the_weather_and_the_two_ride_kinds_cross_the_wire() {
        for (name, kind) in [
            ("raining", EventKind::Raining),
            ("snowing", EventKind::Snowing),
            ("on_a_taxi", EventKind::OnATaxi),
            ("on_a_carriage", EventKind::OnACarriage),
        ] {
            let dto: EventKindDto =
                serde_json::from_value(json!(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(EventKind::from(dto), kind, "{name}");
            assert_eq!(
                serde_json::to_value(EventKindDto::from(kind)).unwrap(),
                json!(name)
            );
            for kinds in [
                json!([name]),
                json!({"allow": [name]}),
                json!({"disallow": [name]}),
            ] {
                assert!(
                    serde_json::from_value::<DrawEventRequest>(
                        json!({"event_key": "k", "kinds": kinds})
                    )
                    .is_ok(),
                    "{kinds}"
                );
            }
        }
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §7: the two creative
    /// kinds are drawable, so a request may list them.
    #[test]
    fn the_two_creative_kinds_cross_the_wire() {
        for (name, kind) in [
            ("flash_of_inspiration", EventKind::FlashOfInspiration),
            ("creating", EventKind::Creating),
            ("watching_tv", EventKind::WatchingTv),
            ("listening_to_radio", EventKind::ListeningToRadio),
            ("reading_newspaper", EventKind::ReadingNewspaper),
            ("want_to_play_water", EventKind::WantToPlayWater),
            ("want_to_swim", EventKind::WantToSwim),
        ] {
            let dto: EventKindDto =
                serde_json::from_value(json!(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(EventKind::from(dto), kind, "{name}");
            assert_eq!(
                serde_json::to_value(EventKindDto::from(kind)).unwrap(),
                json!(name)
            );
            for kinds in [
                json!([name]),
                json!({"allow": [name]}),
                json!({"disallow": [name]}),
            ] {
                assert!(
                    serde_json::from_value::<DrawEventRequest>(
                        json!({"event_key": "k", "kinds": kinds})
                    )
                    .is_ok(),
                    "{kinds}"
                );
            }
        }
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §4: snow falls by the month on her clock, not on UTC's.
    #[test]
    fn her_month_is_the_month_on_her_clock() {
        use chrono::TimeZone;
        let end_of_november = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();
        // Auckland is a day ahead and already in December.
        assert_eq!(
            local_month(end_of_november, Some("Pacific/Auckland"), None),
            12
        );
        assert_eq!(
            local_month(end_of_november, Some("America/New_York"), None),
            11
        );
        // Neither zone: Singapore, eight hours ahead of UTC.
        let late = Utc.with_ymd_and_hms(2026, 11, 30, 20, 0, 0).unwrap();
        assert_eq!(local_month(late, None, None), 12);
        assert_eq!(local_month(end_of_november, None, None), 11);
        // Her own zone wins over the user's; the user's stands in when hers
        // is absent, blank or not a zone, as `persona_clock_tz` reads it.
        assert_eq!(
            local_month(
                end_of_november,
                Some("America/New_York"),
                Some("Pacific/Auckland")
            ),
            11
        );
        for hers in [None, Some(""), Some("Mars/Olympus")] {
            assert_eq!(
                local_month(end_of_november, hers, Some("Pacific/Auckland")),
                12,
                "{hers:?}"
            );
        }
        // The user's zone is read as the locale reads it: padding trimmed, an
        // unparseable zone absent.
        assert_eq!(
            local_month(end_of_november, None, Some(" Pacific/Auckland ")),
            12
        );
        assert_eq!(local_month(late, None, Some("Not/AZone")), 12);
        assert_eq!(local_month(end_of_november, None, Some("")), 11);
        // The year turns on her clock too.
        let new_year = Utc.with_ymd_and_hms(2026, 12, 31, 20, 0, 0).unwrap();
        assert_eq!(local_month(new_year, Some("Asia/Tokyo"), None), 1);
        assert_eq!(local_month(new_year, Some("America/Los_Angeles"), None), 12);
    }

    /// Every kind maps to the DTO and back, and goes over the wire as its
    /// stored name.
    #[test]
    fn every_kind_crosses_the_wire() {
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert_eq!(EventKind::from(EventKindDto::from(k)), k, "{k:?}");
            assert_eq!(
                serde_json::to_value(EventKindDto::from(k)).unwrap(),
                json!(k.as_str()),
                "{k:?}"
            );
        }
    }

    /// Spec 2026-11-20-together-actions-state-in-picture-and-genome-routes-
    /// design.md §4.
    #[test]
    fn using_toilet_crosses_the_wire() {
        let dto: EventKindDto = serde_json::from_value(json!("using_toilet")).unwrap();
        assert_eq!(EventKind::from(dto), EventKind::UsingToilet);
        assert_eq!(
            serde_json::to_value(EventKindDto::from(EventKind::UsingToilet)).unwrap(),
            json!("using_toilet")
        );
        for kinds in [
            json!(["using_toilet"]),
            json!({"allow": ["using_toilet"]}),
            json!({"disallow": ["using_toilet"]}),
        ] {
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": kinds})
                )
                .is_ok(),
                "{kinds}"
            );
        }
    }

    #[test]
    fn an_unknown_kind_fails_deserialization() {
        assert!(serde_json::from_value::<DrawEventRequest>(
            json!({"event_key": "k", "kinds": ["dragon"]})
        )
        .is_err());
        assert!(
            serde_json::from_value::<DrawEventRequest>(json!({"kinds": []})).is_err(),
            "event_key is required"
        );
    }

    /// `taking_space` and `fell_out` are placed by the writers, never drawn:
    /// the DTO carries them for responses only.
    /// Spec 2026-11-23-hot-spring-fight-challenge-bet-design.md §5.
    #[test]
    fn the_hot_spring_and_the_fight_are_placed_kinds_on_the_wire() {
        for (kind, wire) in [
            (EventKind::HotSpringTogether, "hot_spring_together"),
            (EventKind::FightingTogether, "fighting_together"),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(wire));
            assert_eq!(EventKind::from(dto), kind);
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": [wire]})
                )
                .is_err(),
                "{wire}"
            );
        }
    }

    /// Spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-
    /// design.md §6.
    #[test]
    fn working_out_swimming_cycling_and_hiking_together_are_placed_kinds_on_the_wire() {
        for (kind, wire) in [
            (EventKind::WorkingOutTogether, "working_out_together"),
            (EventKind::SwimmingTogether, "swimming_together"),
            (EventKind::CyclingTogether, "cycling_together"),
            (EventKind::HikingTogether, "hiking_together"),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(wire));
            assert_eq!(EventKind::from(dto), kind);
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": [wire]})
                )
                .is_err(),
                "{wire}"
            );
        }
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §4.
    #[test]
    fn the_new_together_kinds_are_placed_kinds_on_the_wire() {
        for (kind, wire) in [
            (EventKind::DancingTogether, "dancing_together"),
            (EventKind::AdventuringTogether, "adventuring_together"),
            (
                EventKind::PlayingWithFireTogether,
                "playing_with_fire_together",
            ),
            (EventKind::SingingTogether, "singing_together"),
            (
                EventKind::CommittingCrimeTogether,
                "committing_crime_together",
            ),
            // Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §6.
            (EventKind::FishingTogether, "fishing_together"),
            (
                EventKind::NakedHorseRidingTogether,
                "naked_horse_riding_together",
            ),
            // Spec 2026-11-27-together-action-groups-design.md §6.
            (EventKind::NakedYogaTogether, "naked_yoga_together"),
            (EventKind::NakedHikingTogether, "naked_hiking_together"),
            (
                EventKind::NakedHotSpringTogether,
                "naked_hot_spring_together",
            ),
            // Spec 2026-11-28-dance-massage-and-passion-actions-design.md §4.2, §5.
            (EventKind::NakedDancingTogether, "naked_dancing_together"),
            (EventKind::MassagingTogether, "massaging_together"),
            (
                EventKind::NakedMassagingTogether,
                "naked_massaging_together",
            ),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(wire));
            assert_eq!(EventKind::from(dto), kind);
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": [wire]})
                )
                .is_err(),
                "{wire}"
            );
        }
    }

    /// Spec 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
    /// design.md §2: placed, never drawn.
    #[test]
    fn the_seven_together_kinds_of_v2_10_2_are_placed_kinds_on_the_wire() {
        for (kind, wire) in [
            (EventKind::DiscoTogether, "disco_together"),
            (EventKind::RockClimbingTogether, "rock_climbing_together"),
            (
                EventKind::EatingMushroomsTogether,
                "eating_mushrooms_together",
            ),
            (EventKind::SunbathingTogether, "sunbathing_together"),
            (EventKind::HouseViewingTogether, "house_viewing_together"),
            (EventKind::EatingHotpotTogether, "eating_hotpot_together"),
            (
                EventKind::OnHighSpeedRailTogether,
                "on_high_speed_rail_together",
            ),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(wire));
            assert_eq!(EventKind::from(dto), kind);
            assert_eq!(EventKind::parse(wire), Some(kind));
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": [wire]})
                )
                .is_err(),
                "{wire}"
            );
        }
    }

    /// Spec 2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-
    /// design.md §3, §4.1: placed, never drawn.
    #[test]
    fn the_four_together_kinds_of_card_v1_6_are_placed_kinds_on_the_wire() {
        for (kind, wire) in [
            (EventKind::EatingTogether, "eating_together"),
            (
                EventKind::DrinkingMilkTeaTogether,
                "drinking_milk_tea_together",
            ),
            (EventKind::CookingTogether, "cooking_together"),
            (EventKind::FormalDinnerTogether, "formal_dinner_together"),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(wire));
            assert_eq!(EventKind::from(dto), kind);
            assert_eq!(EventKind::parse(wire), Some(kind));
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": [wire]})
                )
                .is_err(),
                "{wire}"
            );
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §4.1: placed, never drawn.
    #[test]
    fn the_six_together_kinds_of_this_batch_are_placed_kinds_on_the_wire() {
        for (kind, wire) in [
            (EventKind::SparringTogether, "sparring_together"),
            (EventKind::CarBuyingTogether, "car_buying_together"),
            (EventKind::CampingTogether, "camping_together"),
            (EventKind::BarbecuingTogether, "barbecuing_together"),
            (EventKind::HuntingTogether, "hunting_together"),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(wire));
            assert_eq!(EventKind::from(dto), kind);
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": [wire]})
                )
                .is_err(),
                "{wire}"
            );
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §4: placed, never drawn.
    #[test]
    fn the_four_together_kinds_of_v2_11_3_are_placed_kinds_on_the_wire() {
        for (kind, wire) in [
            (EventKind::FarmingTogether, "farming_together"),
            (EventKind::CatchingFishTogether, "catching_fish_together"),
            (
                EventKind::NakedCatchingFishTogether,
                "naked_catching_fish_together",
            ),
            (EventKind::EatingSeafoodTogether, "eating_seafood_together"),
            (
                EventKind::AtInternetCafeTogether,
                "at_internet_cafe_together",
            ),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(wire));
            assert_eq!(EventKind::from(dto), kind);
            assert_eq!(EventKind::parse(wire), Some(kind));
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": [wire]})
                )
                .is_err(),
                "{wire}"
            );
        }
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §8.4.
    #[test]
    fn custom_together_is_a_placed_kind_on_the_wire() {
        let dto = EventKindDto::from(EventKind::CustomTogether);
        assert_eq!(serde_json::to_value(dto).unwrap(), json!("custom_together"));
        assert_eq!(EventKind::from(dto), EventKind::CustomTogether);
        assert!(serde_json::from_value::<DrawEventRequest>(
            json!({"event_key": "k", "kinds": ["custom_together"]})
        )
        .is_err());
    }

    #[test]
    fn special_kinds_are_rejected_in_the_kinds_filter() {
        for kinds in [
            json!(["taking_space"]),
            json!(["reading", "fell_out"]),
            json!({"allow": ["taking_space"]}),
            json!({"allow": ["reading", "fell_out"]}),
            json!({"disallow": ["taking_space"]}),
            json!({"disallow": ["fell_out"]}),
            json!(["taken_away"]),
            json!({"allow": ["reading", "taken_away"]}),
            json!(["bathing_together"]),
            json!(["on_a_date"]),
            json!(["showering_together"]),
            json!({"allow": ["sauna_together"]}),
            json!(["asleep_together"]),
            json!({"allow": ["having_sex_together"]}),
            json!(["body_washing_together"]),
            json!({"allow": ["hot_tub_together"]}),
        ] {
            assert!(
                serde_json::from_value::<DrawEventRequest>(
                    json!({"event_key": "k", "kinds": kinds})
                )
                .is_err(),
                "{kinds}"
            );
        }
        // Placed kinds still serialize in a response.
        assert_eq!(
            serde_json::to_value(EventKindDto::TakingSpace).unwrap(),
            json!("taking_space")
        );
        assert_eq!(
            serde_json::to_value(EventKindDto::FellOut).unwrap(),
            json!("fell_out")
        );
        for (kind, wire) in [
            (EventKind::ShoweringTogether, "showering_together"),
            (EventKind::BodyWashingTogether, "body_washing_together"),
            (EventKind::HotTubTogether, "hot_tub_together"),
            (EventKind::SaunaTogether, "sauna_together"),
            (EventKind::UsingToiletTogether, "using_toilet_together"),
            (EventKind::SmokingTogether, "smoking_together"),
            (EventKind::AsleepTogether, "asleep_together"),
            (EventKind::HavingSexTogether, "having_sex_together"),
            (EventKind::WalkingTogether, "walking_together"),
            (EventKind::SmokingWeedTogether, "smoking_weed_together"),
            (EventKind::JoggingTogether, "jogging_together"),
            (EventKind::YogaTogether, "yoga_together"),
            (EventKind::StargazingTogether, "stargazing_together"),
            (EventKind::HorseRidingTogether, "horse_riding_together"),
            (EventKind::StreakingTogether, "streaking_together"),
            (EventKind::DrinkingTogether, "drinking_together"),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), json!(wire));
            assert_eq!(EventKind::from(dto), kind);
        }
    }

    /// Draw `kind` for a fresh persona (`art_metadata` `art`, `tip_personality`
    /// `tip`) whose session is on rung 2 when `close`, else rung 1, with the
    /// ghost floor met. Returns the event, its message and the cue the model
    /// read (`None` when no message was generated).
    async fn draw_told(
        pool: &PgPool,
        kind: EventKindDto,
        art: serde_json::Value,
        tip: Option<&str>,
        close: bool,
    ) -> (
        EventView,
        Option<crate::routes::session_open::GreetingDto>,
        Option<String>,
    ) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(pool, user_id).await;
        set_art(pool, instance_id, art).await;
        sqlx::query(
            "UPDATE engine.persona_genomes SET tip_personality = $2 \
             WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
        )
        .bind(instance_id)
        .bind(tip)
        .execute(pool)
        .await
        .unwrap();
        seed_user_messages(pool, session_id, 10).await;
        if close {
            rung_two(pool, session_id, user_id, instance_id).await;
        }
        let mock = MockServer::start().await;
        mount_companion(&mock, "好").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k", Some(vec![kind])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let cue = calls(&mock).await.first().map(|c| {
            let msgs = c["messages"].as_array().unwrap();
            msgs.last().unwrap()["content"]
                .as_str()
                .unwrap()
                .to_string()
        });
        (out.event.expect("drawn"), out.message, cue)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_found_bag_is_told_by_rung_and_tip_personality(pool: PgPool) {
        let female = || json!({"gender": "female"});
        for (kind, rung_one, wants, tipped) in [
            (
                EventKindDto::SawBag,
                "（你在逛街，随手看到一个挺好看的包。）",
                "（你在逛街，看到一个特别喜欢的包，很想要。）",
                "（你在逛街，看到一个特别喜欢的包，很想要。代入你「傲娇」的打赏人格，把这份心动告诉对方。）",
            ),
            (
                EventKindDto::SawClothes,
                "（你在逛街，随手看到一件挺好看的衣服。）",
                "（你在逛街，看到一件特别喜欢的衣服，很想要。）",
                "（你在逛街，看到一件特别喜欢的衣服，很想要。代入你「傲娇」的打赏人格，把这份心动告诉对方。）",
            ),
        ] {
            for (close, tip, want) in [
                (false, Some("傲娇"), rung_one),
                (true, None, wants),
                (true, Some("傲娇"), tipped),
            ] {
                let (e, message, cue) = draw_told(&pool, kind, female(), tip, close).await;
                assert!(!e.offline && message.is_some(), "{kind:?}");
                assert_eq!(cue.as_deref(), Some(want), "{kind:?} close={close} {tip:?}");
            }
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn out_shopping_is_offline_and_told_by_rung_only_for_a_female_persona(pool: PgPool) {
        let kind = EventKindDto::OutShopping;
        // She says she is going, from rung 2, and goes dark.
        let (e, message, cue) =
            draw_told(&pool, kind, json!({"gender": "female"}), None, true).await;
        assert!(e.offline && message.is_some());
        assert_eq!(
            cue.as_deref(),
            Some("（你接下来要出门逛街，这段时间顾不上看手机。）")
        );
        // Below rung 2 she goes dark without a word.
        let (e, message, cue) =
            draw_told(&pool, kind, json!({"gender": "female"}), None, false).await;
        assert!(e.offline && e.message_id.is_none() && message.is_none() && cue.is_none());
        // Anyone else keeps replying: she is shopping, not away, at any rung.
        for close in [false, true] {
            let (e, message, cue) =
                draw_told(&pool, kind, json!({"gender": "male"}), None, close).await;
            assert!(!e.offline && message.is_some(), "close={close}");
            assert_eq!(
                cue.as_deref(),
                Some("（你正在外面逛街。）"),
                "close={close}"
            );
        }
    }

    /// She has put a choice to the user and waits for an answer, whatever
    /// its kind: the ask is the foreground drama, so nothing is drawn for the
    /// instance, from any of its sessions, until it is answered or lapses.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_draw_while_a_choice_is_pending(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let sibling = seed_session(&pool, user_id, instance_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚被老板叫去加班，晚点聊").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let choice: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.life_choices (session_id, kind, tier_gap, asked_at) \
             VALUES ($1, 'ask_for_space', 3, now() - interval '1 hour') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let temp_work = |key: &str| req(key, Some(vec![EventKindDto::TempWork]));

        // Pending: the asking session and its sibling both draw nothing, and
        // nothing is generated or written.
        for session in [session_id, sibling] {
            let out = draw_event_at(
                &state,
                session,
                user_id,
                temp_work("k1"),
                Utc::now(),
                rolls(0.5),
            )
            .await
            .unwrap();
            assert!(out.event.is_none() && out.message.is_none());
            assert_eq!(
                serde_json::to_value(&out).unwrap(),
                json!({"event": null, "message": null})
            );
        }
        assert!(calls(&mock).await.is_empty(), "no generation");
        assert_eq!(event_count(&pool, session_id).await, 0);
        assert_eq!(event_count(&pool, sibling).await, 0);
        assert_eq!(event_rows(&pool, session_id).await, 0);

        // Another persona's choice has no say over this one.
        let (_, elsewhere) = setup(&pool, user_id).await;
        assert!(draw_event_at(
            &state,
            elsewhere,
            user_id,
            temp_work("k1"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap()
        .event
        .is_some());

        // Lapsed (still `pending` in the table): the draw works again.
        sqlx::query(
            "UPDATE engine.life_choices SET asked_at = asked_at - interval '24 hours' \
              WHERE id = $1",
        )
        .bind(choice)
        .execute(&pool)
        .await
        .unwrap();
        let drawn = draw_event_at(
            &state,
            session_id,
            user_id,
            temp_work("k2"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert_eq!(drawn.event.map(|e| e.kind), Some(EventKindDto::TempWork));
        assert!(drawn.message.is_some());
    }

    /// Back from a date nobody has settled yet: nothing is drawn, generated
    /// or written until it is settled; then the draw works again.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_draw_while_a_date_awaits_its_settlement(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let date = crate::routes::companion::testutil::seed_date(
            &pool,
            session_id,
            user_id,
            instance_id,
            Utc::now() - chrono::Duration::minutes(90),
        )
        .await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚被老板叫去加班，晚点聊").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let temp_work = |key: &str| req(key, Some(vec![EventKindDto::TempWork]));

        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            temp_work("k1"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert_eq!(
            serde_json::to_value(&out).unwrap(),
            json!({"event": null, "message": null})
        );
        assert!(calls(&mock).await.is_empty(), "no generation");
        assert_eq!(event_rows(&pool, session_id).await, 0);
        let keyed: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.persona_events WHERE event_key = 'k1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(keyed, 0);

        sqlx::query("UPDATE engine.activities SET settled_at = now() WHERE id = $1")
            .bind(date.id)
            .execute(&pool)
            .await
            .unwrap();
        let drawn = draw_event_at(
            &state,
            session_id,
            user_id,
            temp_work("k2"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert_eq!(drawn.event.map(|e| e.kind), Some(EventKindDto::TempWork));
    }

    /// A key that already drew its event returns it even when a choice is
    /// pending: the replay reads, it draws nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_replayed_key_still_returns_its_event_while_a_choice_is_pending(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚被老板叫去加班，晚点聊").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let first = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", Some(vec![EventKindDto::TempWork])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, tier_gap, asked_at) \
             VALUES ($1, 'ask_for_space', 3, now() - interval '1 minute')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let again = draw_event_at(
            &state,
            session_id,
            user_id,
            req("k1", None),
            Utc::now(),
            rolls(0.9),
        )
        .await
        .unwrap();
        assert_eq!(
            again.message.map(|m| m.message_id),
            first.message.map(|m| m.message_id)
        );
        assert!(again.event.is_some());
        assert_eq!(calls(&mock).await.len(), 1, "no second generation");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_selfie_with_image_carries_its_picture(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍的，好看吗").await;
        mount_composer(&mock, "在海边对着镜头笑", "海边自拍").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            selfie_req("k1", true),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.expect("an event");
        let m = out.message.expect("a message");
        assert_eq!(e.message_id, Some(m.message_id));

        let c = calls(&mock).await;
        assert_eq!(c.len(), 2, "the companion, then the composer");
        assert_eq!(last_content(&c[0]), "（你刚拍了一张自拍，发给了对方。）");
        let payload = last_content(&c[1]);
        assert!(payload.contains("[最近场景]\n"), "{payload}");
        assert!(
            payload.contains("AI: 刚拍的，好看吗\n\n[对方最新消息]\n（无）"),
            "{payload}"
        );
        assert!(payload.contains("[画幅]\n3:4"), "{payload}");

        let img = out.image_request.expect("an image request");
        assert_eq!(img.message_id, m.message_id);
        assert_eq!(img.image_ref.as_deref(), Some("face"));
        assert_eq!(img.aspect_ratio.as_deref(), Some("3:4"));
        use base64::Engine as _;
        let prompt = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(&img.composed_prompt)
                .unwrap(),
        )
        .unwrap();
        assert!(prompt.contains("在海边对着镜头笑"), "{prompt}");

        let marker = row_meta(&pool, m.message_id).await["image"].clone();
        assert_eq!(marker["caption"], json!("海边自拍"));
        assert_eq!(marker["image_ref"], json!("face"));
        let (source, status, _) = compose_row(&pool, &marker).await;
        assert_eq!((source.as_str(), status.as_str()), ("event", "ok"));
    }

    /// The event being drawn is not stored when the composer runs; her picture
    /// still names it, as it names a trip she is already on.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_picture_names_the_event_it_starts(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍的，好看吗").await;
        mount_composer(&mock, "对着镜头笑", "自拍").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            selfie_req("k1", true),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let c = calls(&mock).await;
        let payload = last_content(&c[1]);
        assert!(
            crate::prompt::without_day_part(&payload)
                .contains("[身体状态]\n（无）\n\n[此刻状态]\n刚拍了张自拍\n\n[最近场景]"),
            "{payload}"
        );
        let m = out.message.expect("a message");
        let marker = row_meta(&pool, m.message_id).await["image"].clone();
        let (_, _, inputs) = compose_row(&pool, &marker).await;
        assert_eq!(inputs["current_state"], json!("刚拍了张自拍"));
    }

    /// A lingering accepted give reaches her picture's `[身体状态]` and the
    /// audit `inputs.body_state`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_selfie_picture_hears_her_body_state(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, now() - make_interval(mins => 1))",
        )
        .bind(session_id)
        .bind(json!({"action": {"type": "give", "item": "cigarette", "quantity": 1, "response": "accept"}}))
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍的").await;
        mount_composer(&mock, "叼着烟自拍", "叼烟自拍").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            selfie_req("k1", true),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let c = calls(&mock).await;
        let payload = last_content(&c[1]);
        assert!(
            payload.contains("[身体状态]\n1 支烟，烟劲很足，正在劲头上"),
            "{payload}"
        );
        let m = out.message.expect("a message");
        let marker = row_meta(&pool, m.message_id).await["image"].clone();
        let (_, _, inputs) = compose_row(&pool, &marker).await;
        assert_eq!(inputs["body_state"], json!("1 支烟，烟劲很足，正在劲头上"));
    }

    /// A selfie drawn during a trip is told from inside it, and still says
    /// she sent the picture.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_selfie_during_a_trip_is_sent_from_the_trip(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let started = Utc::now() - chrono::Duration::hours(2);
        EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "trip",
                    kind: EventKind::ShortTrip,
                    started_at: started,
                    ends_at: started + chrono::Duration::hours(48),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "在海边拍的").await;
        mount_composer(&mock, "海边自拍", "海边自拍").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            selfie_req("k1", true),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.image_request.is_some());
        let c = calls(&mock).await;
        assert_eq!(
            last_content(&c[0]),
            "（你正在短途旅行。你刚拍了一张自拍，发给了对方。）"
        );
        assert!(
            crate::prompt::without_day_part(&last_content(&c[1]))
                .contains("[此刻状态]\n短途旅游；刚拍了张自拍\n\n[最近场景]"),
            "the trip first, then the selfie she is taking: {}",
            last_content(&c[1])
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_selfie_without_image_is_words_only(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍了张自拍").await;
        mount_composer(&mock, "p", "c").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            selfie_req("k1", false),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let c = calls(&mock).await;
        assert_eq!(c.len(), 1);
        assert_eq!(
            last_content(&c[0]),
            "（你刚拍了一张自拍，想发给对方看看。）"
        );
        assert!(out.image_request.is_none());
        let m = out.message.expect("a message");
        assert!(row_meta(&pool, m.message_id).await.get("image").is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_selfie_without_a_composer_is_words_only(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍了张自拍").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            selfie_req("k1", true),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let c = calls(&mock).await;
        assert_eq!(c.len(), 1);
        assert_eq!(
            last_content(&c[0]),
            "（你刚拍了一张自拍，想发给对方看看。）"
        );
        assert!(out.message.is_some() && out.image_request.is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn another_kind_with_image_gets_no_picture(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "要去加班了").await;
        mount_composer(&mock, "p", "c").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                image: Some(EventImageParams::default()),
                ..req("k1", Some(vec![EventKindDto::TempWork]))
            },
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let c = calls(&mock).await;
        assert_eq!(c.len(), 1);
        assert_eq!(
            last_content(&c[0]),
            "（你刚临时接到一份工作，得马上去处理。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        assert!(out.message.is_some() && out.image_request.is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_selfie_calls_no_composer(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "").await;
        mount_composer(&mock, "p", "c").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            selfie_req("k1", true),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.event.is_none() && out.message.is_none() && out.image_request.is_none());
        assert_eq!(calls(&mock).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_replayed_selfie_key_returns_its_picture(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍的").await;
        mount_composer(&mock, "在窗边", "窗边自拍").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let draw = || {
            draw_event_at(
                &state,
                session_id,
                user_id,
                selfie_req("k1", true),
                Utc::now(),
                rolls(0.5),
            )
        };
        let first = draw().await.unwrap();
        let again = draw().await.unwrap();
        assert!(first.image_request.is_some());
        assert_eq!(
            serde_json::to_value(&again.image_request).unwrap(),
            serde_json::to_value(&first.image_request).unwrap()
        );
        assert_eq!(calls(&mock).await.len(), 2, "no second generation");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_selfie_whose_composer_fails_still_carries_a_portrait(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍的").await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("COMPOSE"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            selfie_req("k1", true),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.image_request.is_some(), "the portrait fallback");
        let m = out.message.expect("a message");
        let marker = row_meta(&pool, m.message_id).await["image"].clone();
        assert!(marker.get("caption").is_none() && marker.get("compose_model").is_none());
        let (source, status, _) = compose_row(&pool, &marker).await;
        assert_eq!((source.as_str(), status.as_str()), ("event", "exhausted"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_selfie_without_a_recorded_compose_returns_no_image_request(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍的").await;
        mount_composer(&mock, "在窗边", "窗边自拍").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let draw = || {
            draw_event_at(
                &state,
                session_id,
                user_id,
                selfie_req("k1", true),
                Utc::now(),
                rolls(0.5),
            )
        };
        let first = draw().await.unwrap();
        let m = first.message.expect("a message");
        // As when the fail-open audit write did not land.
        sqlx::query(
            "UPDATE engine.chat_messages SET metadata = metadata #- '{image,compose_event_id}' \
             WHERE id = $1",
        )
        .bind(m.message_id)
        .execute(&pool)
        .await
        .unwrap();
        let again = draw().await.unwrap();
        assert_eq!(again.message.map(|m| m.message_id), Some(m.message_id));
        assert!(again.image_request.is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_untold_kind_with_image_composes_nothing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_user_messages(&pool, session_id, 10).await;
        rung_two(&pool, session_id, user_id, instance_id).await;
        let mock = MockServer::start().await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                image: Some(EventImageParams::default()),
                ..req("s1", Some(vec![EventKindDto::Napping]))
            },
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.expect("napping");
        assert!(e.message_id.is_none() && out.message.is_none() && out.image_request.is_none());
        assert!(calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_outfit_dresses_the_event(pool: PgPool) {
        // Told without a picture: her words follow it.
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "要去加班了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                outfit: Some("红色旗袍".into()),
                ..req("k1", Some(vec![EventKindDto::TempWork]))
            },
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let c = calls(&mock).await;
        assert!(
            c[0].to_string().contains("- 此刻的穿着：红色旗袍"),
            "{}",
            c[0]
        );
        let m = out.message.expect("a message");
        assert_eq!(
            row_meta(&pool, m.message_id).await["outfit"],
            json!("红色旗袍")
        );

        // With a picture: the composer dresses her in it too.
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "刚拍的").await;
        mount_composer(&mock, "穿着旗袍自拍", "旗袍自拍").await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                outfit: Some("红色旗袍".into()),
                ..selfie_req("k1", true)
            },
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let c = calls(&mock).await;
        assert!(
            last_content(&c[1]).contains("[此刻穿着]\n红色旗袍"),
            "{}",
            last_content(&c[1])
        );
        let m = out.message.expect("a message");
        let marker = row_meta(&pool, m.message_id).await["image"].clone();
        let (_, _, inputs) = compose_row(&pool, &marker).await;
        assert_eq!(inputs["clothing"], json!("红色旗袍"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_outfit_is_absent(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "要去加班了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                outfit: Some("   ".into()),
                ..req("k1", Some(vec![EventKindDto::TempWork]))
            },
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let c = calls(&mock).await;
        assert!(!c[0].to_string().contains("此刻的穿着"), "{}", c[0]);
        let m = out.message.expect("a message");
        assert!(row_meta(&pool, m.message_id).await.get("outfit").is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_unsupported_aspect_ratio_is_422(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        let state = with_companion_and_composer(test_state(pool.clone()), &mock.uri());
        let err = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                image: Some(EventImageParams {
                    aspect_ratio: Some("2:1".into()),
                    ..Default::default()
                }),
                ..req("k1", Some(vec![EventKindDto::TakingSelfie]))
            },
            Utc::now(),
            rolls(0.5),
        )
        .await
        .expect_err("rejected");
        assert!(
            matches!(
                err,
                AppError::StreamPre(StreamPreError {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    code: "unprocessable",
                    ..
                })
            ),
            "{err:?}"
        );
        assert!(calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_long_outfit_is_422(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let err = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                outfit: Some("字".repeat(65)),
                ..req("k1", None)
            },
            Utc::now(),
            rolls(0.5),
        )
        .await
        .expect_err("rejected");
        assert!(
            matches!(
                err,
                AppError::StreamPre(StreamPreError {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    code: "unprocessable",
                    ..
                })
            ),
            "{err:?}"
        );
        assert!(calls(&mock).await.is_empty());
    }

    // ── Emotional event messages (spec 2026-11-12-emotional-event-messages-design.md) ──

    fn with_tones(mut state: AppState) -> AppState {
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\ntones = { emotional = 0.05 }\n",
            )
            .unwrap(),
        );
        state
    }

    /// `metadata.tone` of the session's event message.
    async fn event_tone(pool: &PgPool, session_id: Uuid) -> Option<String> {
        sqlx::query_scalar(
            "SELECT metadata->>'tone' FROM engine.chat_messages \
             WHERE session_id = $1 AND metadata->>'proactive' = 'event'",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// The ghost floor's ten rows plus one exchange that survives echo
    /// cancellation, so the default request carries history.
    async fn seed_history(pool: &PgPool, session_id: Uuid) {
        seed_user_messages(pool, session_id, 10).await;
        for (role, content) in [
            ("user", "EARLIER-USER"),
            ("assistant", "EARLIER-REPLY。还有一句。"),
        ] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content) VALUES ($1, $2, $3)",
            )
            .bind(session_id)
            .bind(role)
            .bind(content)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    /// The companion call's messages.
    async fn companion_messages(mock: &MockServer) -> Vec<serde_json::Value> {
        let c = calls(mock).await;
        assert_eq!(c.len(), 1, "one companion call");
        c[0]["messages"].as_array().unwrap().clone()
    }

    async fn draw_one(state: &AppState, session_id: Uuid, user_id: Uuid, kind: EventKindDto) {
        let out = draw_event_at(
            state,
            session_id,
            user_id,
            req("k", Some(vec![kind])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(
            out.event.is_some() && out.message.is_some(),
            "{kind:?} told"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_listed_kind_speaks_emotionally_when_tones_are_on(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_history(&pool, session_id).await;
        let started = Utc::now() - chrono::Duration::hours(2);
        EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "trip",
                    kind: EventKind::BusinessTrip,
                    started_at: started,
                    ends_at: started + chrono::Duration::hours(24),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let mock = MockServer::start().await;
        mount_companion(&mock, "气死我了").await;
        let state = with_tones(with_companion(test_state(pool.clone()), &mock.uri()));
        draw_one(&state, session_id, user_id, EventKindDto::GotBumped).await;

        let msgs = companion_messages(&mock).await;
        assert_eq!(msgs.len(), 2, "system + the cue: {msgs:?}");
        let cue = msgs[1]["content"].as_str().unwrap();
        assert!(cue.starts_with("（你正在外地出差。"), "{cue}");
        let system = msgs[0]["content"].as_str().unwrap();
        assert!(!system.contains("EARLIER-"), "{system}");
        assert!(!system.contains("[user_profile]"), "{system}");
        assert!(system.contains("- 正在经历：出差"), "{system}");
        assert_eq!(
            event_tone(&pool, session_id).await.as_deref(),
            Some("emotional")
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_unlisted_kind_keeps_its_history_when_tones_are_on(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        seed_history(&pool, session_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "下雨了").await;
        let state = with_tones(with_companion(test_state(pool.clone()), &mock.uri()));
        draw_one(&state, session_id, user_id, EventKindDto::TempWork).await;

        assert!(companion_messages(&mock).await.len() > 2);
        assert_eq!(event_tone(&pool, session_id).await, None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_listed_kind_keeps_its_history_without_tones(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        seed_history(&pool, session_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "气死我了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        draw_one(&state, session_id, user_id, EventKindDto::WantQuarrel).await;

        let msgs = companion_messages(&mock).await;
        assert!(msgs.len() > 2, "{msgs:?}");
        assert!(msgs[0]["content"]
            .as_str()
            .unwrap()
            .contains("[user_profile]"));
        assert_eq!(event_tone(&pool, session_id).await, None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_streamed_listed_kind_speaks_emotionally(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (_, session_id) = setup(&pool, user_id).await;
        seed_history(&pool, session_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["气死", "我了"]).await;
        let state = with_tones(with_companion(test_state(pool.clone()), &mock.uri()));
        let frames = stream_frames(
            &state,
            session_id,
            user_id,
            req("k", Some(vec![EventKindDto::WantQuarrel])),
            0.1,
        )
        .await;
        assert_eq!(frames[0]["event"]["kind"], "want_quarrel", "{frames:?}");

        let msgs = companion_messages(&mock).await;
        assert_eq!(msgs.len(), 2, "system + the cue: {msgs:?}");
        assert_eq!(
            event_tone(&pool, session_id).await.as_deref(),
            Some("emotional")
        );
    }

    // ── The erotic `sudden_desire` message (spec 2026-11-27-erotic-tone-design.md §4) ──

    const EROTIC_TIER_4_LINE: &str = "- 你现在很想要对方：语气放软、放慢，带着勾人的意味";

    fn with_tones_of(mut state: AppState, tones: &str) -> AppState {
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_companion]\nmodel = \"companion\"\ntones = {tones}\n"
            ))
            .unwrap(),
        );
        state
    }

    /// The pair's chemistry at 0.8: tier 4, and intimacy rung 3, which
    /// `sudden_desire` needs.
    async fn make_lovers(pool: &PgPool, user_id: Uuid, instance_id: Uuid, session_id: Uuid) {
        AffinityRepo { pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity \
                SET intimacy = 0.8, tension = 0.8, updated_at = now() WHERE session_id = $1",
        )
        .bind(session_id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// A `sudden_desire` draw under the full affinity scope.
    fn desire_req(key: &str) -> DrawEventRequest {
        DrawEventRequest {
            affinity_scope: Some(serde_json::from_value(serde_json::json!("full")).unwrap()),
            ..req(key, Some(vec![EventKindDto::SuddenDesire]))
        }
    }

    async fn draw_desire(state: &AppState, session_id: Uuid, user_id: Uuid, r: DrawEventRequest) {
        let out = draw_event_at(state, session_id, user_id, r, Utc::now(), rolls(0.5))
            .await
            .unwrap();
        assert!(
            out.event.is_some() && out.message.is_some(),
            "sudden_desire told"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn sudden_desire_speaks_erotically(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_history(&pool, session_id).await;
        make_lovers(&pool, user_id, instance_id, session_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "想你了").await;
        let state = with_tones_of(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ emotional = 0.05, erotic = 1.0 }",
        );
        draw_desire(&state, session_id, user_id, desire_req("k")).await;

        let msgs = companion_messages(&mock).await;
        assert_eq!(msgs.len(), 2, "system + the cue: {msgs:?}");
        let system = msgs[0]["content"].as_str().unwrap();
        for kept in ["[relationship]\n", EROTIC_TIER_4_LINE] {
            assert!(system.contains(kept), "{kept}: {system}");
        }
        for gone in ["EARLIER-", "[user_profile]", "[mood]", "[feelings]"] {
            assert!(!system.contains(gone), "{gone} must not render: {system}");
        }
        assert_eq!(
            event_tone(&pool, session_id).await.as_deref(),
            Some("erotic")
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_streamed_sudden_desire_speaks_erotically(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_history(&pool, session_id).await;
        make_lovers(&pool, user_id, instance_id, session_id).await;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["想", "你了"]).await;
        let state = with_tones_of(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ emotional = 0.05, erotic = 1.0 }",
        );
        let frames = stream_frames(&state, session_id, user_id, desire_req("k"), 0.5).await;
        assert_eq!(frames[0]["event"]["kind"], "sudden_desire", "{frames:?}");

        let msgs = companion_messages(&mock).await;
        assert_eq!(msgs.len(), 2, "system + the cue: {msgs:?}");
        assert!(
            msgs[0]["content"]
                .as_str()
                .unwrap()
                .contains(EROTIC_TIER_4_LINE),
            "{msgs:?}"
        );
        assert_eq!(
            event_tone(&pool, session_id).await.as_deref(),
            Some("erotic")
        );
    }

    /// The common conditions hold at a fixed moment too: in a cold war, or
    /// under a scope that is not romantically compatible, the message is the
    /// `emotional` one it is today.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn sudden_desire_outside_the_common_conditions_stays_emotional(pool: PgPool) {
        for cold_war in [true, false] {
            let user_id = Uuid::new_v4();
            let (instance_id, session_id) = setup(&pool, user_id).await;
            make_lovers(&pool, user_id, instance_id, session_id).await;
            if cold_war {
                sqlx::query(
                    "UPDATE engine.companion_affinity SET cold_war_since = now() \
                      WHERE session_id = $1",
                )
                .bind(session_id)
                .execute(&pool)
                .await
                .unwrap();
            }
            let mock = MockServer::start().await;
            mount_companion(&mock, "想你了").await;
            let state = with_tones_of(
                with_companion(test_state(pool.clone()), &mock.uri()),
                "{ emotional = 0.05, erotic = 1.0 }",
            );
            // In the cold war the scope is compatible; outside it, the
            // request names no scope and reads the default.
            let r = if cold_war {
                desire_req("k")
            } else {
                req("k", Some(vec![EventKindDto::SuddenDesire]))
            };
            draw_desire(&state, session_id, user_id, r).await;
            let msgs = companion_messages(&mock).await;
            let system = msgs[0]["content"].as_str().unwrap();
            for gone in ["[relationship]", "[this_turn]", EROTIC_TIER_4_LINE] {
                assert!(
                    !system.contains(gone),
                    "cold_war={cold_war} {gone}: {system}"
                );
            }
            assert_eq!(
                event_tone(&pool, session_id).await.as_deref(),
                Some("emotional"),
                "cold_war={cold_war}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn another_listed_kind_is_untouched_by_erotic(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        make_lovers(&pool, user_id, instance_id, session_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "气死我了").await;
        let state = with_tones_of(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ emotional = 0.05, erotic = 1.0 }",
        );
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                affinity_scope: Some(serde_json::from_value(serde_json::json!("full")).unwrap()),
                ..req("k", Some(vec![EventKindDto::WantQuarrel]))
            },
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.message.is_some());
        let msgs = companion_messages(&mock).await;
        let system = msgs[0]["content"].as_str().unwrap();
        for gone in ["[relationship]", "[this_turn]", EROTIC_TIER_4_LINE] {
            assert!(!system.contains(gone), "{gone}: {system}");
        }
        assert_eq!(
            event_tone(&pool, session_id).await.as_deref(),
            Some("emotional")
        );
    }

    /// With `erotic` alone and a roll that cannot win, the message is the
    /// default one, history and all, and records `default`: a roll was made.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_lost_erotic_roll_on_sudden_desire_records_default(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        seed_history(&pool, session_id).await;
        make_lovers(&pool, user_id, instance_id, session_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "想你了").await;
        let state = with_tones_of(
            with_companion(test_state(pool.clone()), &mock.uri()),
            "{ erotic = 1e-12 }",
        );
        draw_desire(&state, session_id, user_id, desire_req("k")).await;
        let msgs = companion_messages(&mock).await;
        assert!(msgs.len() > 2, "history is sent: {msgs:?}");
        assert_eq!(
            event_tone(&pool, session_id).await.as_deref(),
            Some("default")
        );
    }

    // ── Her cycle and her sudden desire (spec 2027-01-01-her-cycle-period-
    // asks-and-ovulation-day-design.md Parts B and C) ──

    const ANGRY_TEXT: &str = "我现在一肚子火，你来不来？";

    /// A lover of a compatible pair whose anchor `period` row began `ago` ago,
    /// with `messages` exchanged.
    struct Lover {
        pool: PgPool,
        user_id: Uuid,
        instance_id: Uuid,
        session_id: Uuid,
    }

    /// Her period began an hour ago, by the row 28 days older.
    fn on_her_period() -> chrono::Duration {
        chrono::Duration::days(28) + chrono::Duration::hours(1)
    }

    /// Her ovulation day began an hour ago.
    fn on_her_day() -> chrono::Duration {
        chrono::Duration::days(14) + chrono::Duration::hours(1)
    }

    async fn lover(pool: &PgPool, ago: chrono::Duration, messages: usize) -> Lover {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(pool, user_id).await;
        set_art(pool, instance_id, json!({"gender": "female"})).await;
        make_lovers(pool, user_id, instance_id, session_id).await;
        let s = Lover {
            pool: pool.clone(),
            user_id,
            instance_id,
            session_id,
        };
        s.event_row(EventKind::Period, ago, chrono::Duration::days(3))
            .await;
        // Her reply that records the scopes is one of them.
        seed_user_messages(pool, session_id, messages - 1).await;
        s.record_scope(eros_engine_core::scope::AffinityScope::full())
            .await;
        s
    }

    impl Lover {
        /// A `kind` row that started `ago` ago.
        async fn event_row(&self, kind: EventKind, ago: chrono::Duration, lasts: chrono::Duration) {
            let started_at = Utc::now() - ago;
            EventRepo { pool: &self.pool }
                .insert_preempting(&eros_engine_store::events::NewEvent {
                    instance_id: self.instance_id,
                    session_id: self.session_id,
                    event_key: &Uuid::new_v4().to_string(),
                    kind,
                    started_at,
                    ends_at: started_at + lasts,
                })
                .await
                .unwrap();
        }

        /// Her reply that recorded `scope`.
        async fn record_scope(&self, scope: eros_engine_core::scope::AffinityScope) {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
                 VALUES ($1, 'assistant', '嗯', $2)",
            )
            .bind(self.session_id)
            .bind(json!({"memory_scope": "full", "affinity_scope": scope}))
            .execute(&self.pool)
            .await
            .unwrap();
        }

        async fn draw(&self, state: &AppState, key: &str) -> DrawEventResponse {
            draw_event_at(
                state,
                self.session_id,
                self.user_id,
                desire_req(key),
                Utc::now(),
                rolls(0.5),
            )
            .await
            .unwrap()
        }

        /// The `message_id` of every `sudden_desire` row.
        async fn desires(&self) -> Vec<Option<Uuid>> {
            sqlx::query_scalar(
                "SELECT message_id FROM engine.persona_events \
                  WHERE session_id = $1 AND kind = 'sudden_desire'",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// (kind, variant, message_id) of the pending choices.
        async fn pending(&self) -> Vec<(String, Option<String>, Option<Uuid>)> {
            sqlx::query_as(
                "SELECT kind, variant, message_id FROM engine.life_choices \
                  WHERE session_id = $1 AND status = 'pending'",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// (id, `metadata.proactive`) of the messages she opened with.
        async fn proactive(&self) -> Vec<(Uuid, String)> {
            sqlx::query_as(
                "SELECT id, metadata->>'proactive' FROM engine.chat_messages \
                  WHERE session_id = $1 AND metadata ? 'proactive' ORDER BY sent_at",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// The one message is the ordinary `sudden_desire` one.
        async fn told_as_an_event(&self, label: &str) {
            let proactive = self.proactive().await;
            assert_eq!(proactive.len(), 1, "{label}");
            assert_eq!(proactive[0].1, "event", "{label}");
            assert_eq!(self.desires().await, vec![Some(proactive[0].0)], "{label}");
            assert!(self.pending().await.is_empty(), "{label}");
        }

        /// One event row with no message, and one `angry` ask that is `message`.
        async fn asked_out_of_temper(&self, message: Uuid) {
            assert_eq!(self.desires().await, vec![None]);
            assert_eq!(
                self.proactive().await,
                vec![(message, "life_choice".to_string())]
            );
            assert_eq!(
                self.pending().await,
                vec![(
                    "sleep_together".to_string(),
                    Some("angry".to_string()),
                    Some(message)
                )]
            );
        }
    }

    /// The JSON draw on a day of hers: the event, and the ask as its message.
    async fn the_draw_is_her_angry_ask(pool: &PgPool, ago: chrono::Duration) {
        let mock = MockServer::start().await;
        mount_companion(&mock, ANGRY_TEXT).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = lover(pool, ago, 51).await;
        let out = s.draw(&state, "k").await;
        let event = out.event.expect("drawn");
        let message = out.message.expect("she asks");
        assert_eq!(event.kind, EventKindDto::SuddenDesire);
        assert_eq!(event.message_id, Some(message.message_id));
        assert_eq!(message.content, ANGRY_TEXT);
        assert_eq!(
            serde_json::to_value(message.occasion).unwrap(),
            "life_choice"
        );
        s.asked_out_of_temper(message.message_id).await;
        let c = calls(&mock).await;
        assert_eq!(c.len(), 1, "one message");
        let wire = c[0].to_string();
        assert!(wire.contains("你心里憋着一股火"), "{wire}");
        assert!(!wire.contains("你突然很想要"), "{wire}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn on_her_period_sudden_desire_is_an_angry_ask(pool: PgPool) {
        the_draw_is_her_angry_ask(&pool, on_her_period()).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn on_her_ovulation_day_too(pool: PgPool) {
        the_draw_is_her_angry_ask(&pool, on_her_day()).await;
    }

    /// Streamed: the same rows, and the ask is already there to be read when
    /// `done` arrives.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_same_over_a_stream(pool: PgPool) {
        use futures_util::StreamExt as _;
        let mock = MockServer::start().await;
        mount_streamed(&mock, &["我现在一肚子火，", "你来不来？"]).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = lover(&pool, on_her_period(), 51).await;
        // The turn whose event the affinity route answers with.
        sqlx::query(
            "INSERT INTO engine.companion_affinity_events \
                 (affinity_id, event_type, deltas, effective_deltas) \
             SELECT id, 'message', '{}'::jsonb, '{}'::jsonb \
               FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(s.session_id)
        .execute(&pool)
        .await
        .unwrap();
        let resp = draw_event_stream_at(
            &state,
            s.session_id,
            s.user_id,
            desire_req("k"),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        let mut app = crate::routes::companion::testutil::build_router(state.clone());
        let token = crate::routes::companion::testutil::mint_test_jwt(s.user_id);
        let mut body = resp.into_body().into_data_stream();
        let mut frames: Vec<serde_json::Value> = Vec::new();
        let mut at_done = None;
        while let Some(chunk) = body.next().await {
            let chunk = chunk.unwrap();
            for data in String::from_utf8_lossy(&chunk)
                .lines()
                .filter_map(|l| l.strip_prefix("data: "))
            {
                frames.push(serde_json::from_str(data).unwrap());
            }
            if at_done.is_none() && frames.last().is_some_and(|f| f["type"] == "done") {
                let req = axum::http::Request::builder()
                    .uri(format!("/bff/v1/comp/affinity/{}/event", s.session_id))
                    .header("authorization", format!("Bearer {token}"))
                    .body(axum::body::Body::empty())
                    .unwrap();
                let (status, answer) =
                    crate::routes::companion::testutil::send_request(&mut app, req).await;
                assert_eq!(status, StatusCode::OK, "{answer}");
                at_done = Some((s.pending().await, answer));
            }
        }
        assert_eq!(
            frame_types(&frames),
            ["event", "meta", "delta", "delta", "done", "final"]
        );
        let event = &frames[0]["event"];
        assert_eq!(event["kind"], "sudden_desire");
        let message: Uuid = event["message_id"].as_str().unwrap().parse().unwrap();
        assert_eq!(frames[1]["message_id"], frame_message_id(message));
        assert_eq!(frames[4]["occasion"], "life_choice");
        s.asked_out_of_temper(message).await;

        let (pending, answer) = at_done.expect("done was read off the stream");
        assert_eq!(pending.len(), 1, "committed before `done`");
        let choice = &answer["event"]["life_choice"];
        assert_eq!(choice["kind"], "sleep_together", "{answer}");
        assert_eq!(choice["message_id"], json!(message), "{answer}");
    }

    /// Too few messages, or a pair that is not compatible: the ordinary
    /// message, on either day.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn what_keeps_sudden_desire_an_ordinary_message(pool: PgPool) {
        let mock = MockServer::start().await;
        mount_companion(&mock, "想你了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for (day, ago) in [("period", on_her_period()), ("ovulation", on_her_day())] {
            let s = lover(&pool, ago, 50).await;
            assert!(s.draw(&state, "k").await.message.is_some());
            s.told_as_an_event(&format!("{day}: 50 messages")).await;

            let s = lover(&pool, ago, 51).await;
            s.record_scope(eros_engine_core::scope::AffinityScope::bond())
                .await;
            assert!(s.draw(&state, "k").await.message.is_some());
            s.told_as_an_event(&format!("{day}: not compatible")).await;
        }
        let wire = calls(&mock).await;
        assert!(wire.iter().all(|c| c.to_string().contains("你突然很想要")));
    }

    /// An ask that waits, and a bath or sex together under way, keep the draw
    /// itself from happening: no event, and no second ask.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn nothing_is_drawn_over_an_ask_or_in_the_water(pool: PgPool) {
        let mock = MockServer::start().await;
        mount_companion(&mock, ANGRY_TEXT).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        for ago in [on_her_period(), on_her_day()] {
            let s = lover(&pool, ago, 51).await;
            sqlx::query(
                "INSERT INTO engine.life_choices (session_id, kind, asked_at) \
                 VALUES ($1, 'eat_together', now() - interval '1 minute')",
            )
            .bind(s.session_id)
            .execute(&pool)
            .await
            .unwrap();
            assert!(s.draw(&state, "k").await.event.is_none(), "an ask waits");
            assert_eq!(s.pending().await.len(), 1);

            for kind in [EventKind::BathingTogether, EventKind::HavingSexTogether] {
                let s = lover(&pool, ago, 51).await;
                s.event_row(
                    kind,
                    chrono::Duration::minutes(1),
                    chrono::Duration::minutes(30),
                )
                .await;
                assert!(s.draw(&state, "k").await.event.is_none(), "{kind:?}");
                assert!(s.pending().await.is_empty(), "{kind:?}");
            }
        }
        assert!(calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn on_an_ordinary_day_sudden_desire_is_told_as_today(pool: PgPool) {
        let mock = MockServer::start().await;
        mount_companion(&mock, "想你了").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        // Neither her period nor her day; her period rows on a card with none.
        for (ago, art) in [
            (chrono::Duration::days(10), json!({"gender": "female"})),
            (on_her_period(), json!({"gender": "male"})),
            (on_her_day(), json!({"gender": "male"})),
        ] {
            let s = lover(&pool, ago, 51).await;
            set_art(&pool, s.instance_id, art.clone()).await;
            assert!(s.draw(&state, "k").await.message.is_some());
            s.told_as_an_event(&format!("{ago} {art}")).await;
        }
        // On her period another kind is told as ever.
        let s = lover(&pool, on_her_period(), 51).await;
        let out = draw_event_at(
            &state,
            s.session_id,
            s.user_id,
            req("k", Some(vec![EventKindDto::AnimalEncounter])),
            Utc::now(),
            rolls(0.5),
        )
        .await
        .unwrap();
        assert!(out.message.is_some());
        assert!(s.pending().await.is_empty());
    }

    /// The three days between `angry` asks are the ordinary path's.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_angry_ask_an_hour_ago_does_not_hold_it_back(pool: PgPool) {
        let mock = MockServer::start().await;
        mount_companion(&mock, ANGRY_TEXT).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = lover(&pool, on_her_period(), 51).await;
        sqlx::query(
            "INSERT INTO engine.life_choices \
                 (session_id, kind, variant, status, asked_at, resolved_at) \
             VALUES ($1, 'sleep_together', 'angry', 'declined', \
                     now() - interval '1 hour', now() - interval '59 minutes')",
        )
        .bind(s.session_id)
        .execute(&pool)
        .await
        .unwrap();
        let message = s.draw(&state, "k").await.message.expect("she asks again");
        s.asked_out_of_temper(message.message_id).await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_ask_leaves_the_event_and_no_message(pool: PgPool) {
        let mock = MockServer::start().await;
        mount_companion(&mock, "  ").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = lover(&pool, on_her_period(), 51).await;
        let out = s.draw(&state, "k").await;
        let event = out.event.expect("the event stays");
        assert_eq!(event.kind, EventKindDto::SuddenDesire);
        assert_eq!(event.message_id, None);
        assert!(out.message.is_none());
        assert_eq!(s.desires().await, vec![None]);
        assert!(s.proactive().await.is_empty());
        assert!(s.pending().await.is_empty());
        assert_eq!(calls(&mock).await.len(), 1, "nothing in its place");
    }

    /// The chain fails on the ask: the event stays, and the key gives it back
    /// with no message.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_ask_leaves_the_event_and_no_message(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&mock)
            .await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = lover(&pool, on_her_period(), 51).await;
        let failed = draw_event_at(
            &state,
            s.session_id,
            s.user_id,
            desire_req("k"),
            Utc::now(),
            rolls(0.5),
        )
        .await;
        assert!(matches!(failed, Err(AppError::Upstream(_))));
        let asked = calls(&mock).await.len();

        let again = s.draw(&state, "k").await;
        let event = again.event.expect("the event stays");
        assert_eq!(event.kind, EventKindDto::SuddenDesire);
        assert_eq!(event.message_id, None);
        assert!(again.message.is_none());
        assert_eq!(calls(&mock).await.len(), asked, "she is not asked again");
        assert_eq!(s.desires().await, vec![None]);
        let hers: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
              WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(s.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(hers, 1, "only the reply `lover` recorded");
        let choices: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.life_choices WHERE session_id = $1")
                .bind(s.session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(choices, 0);
    }

    /// Her ask is written under the scopes the pair's replies recorded, as an
    /// ask of hers after a turn is, and not under the request's: at (3, 4) the
    /// pair reads its own composed name. The ordinary message reads the
    /// request's.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_angry_ask_reads_the_recorded_scopes(pool: PgPool) {
        for (ago, name, scope) in [
            (on_her_period(), "两情相悦的人", AffinityScope::full()),
            (chrono::Duration::days(10), "死党", AffinityScope::default()),
        ] {
            let mock = MockServer::start().await;
            mount_companion(&mock, ANGRY_TEXT).await;
            let state = with_companion(test_state(pool.clone()), &mock.uri());
            let s = lover(&pool, ago, 51).await;
            sqlx::query(
                "UPDATE engine.companion_affinity \
                    SET trust = 0.5, intrigue = 0.5, updated_at = now() \
                  WHERE session_id = $1",
            )
            .bind(s.session_id)
            .execute(&pool)
            .await
            .unwrap();
            let out = draw_event_at(
                &state,
                s.session_id,
                s.user_id,
                req("k", Some(vec![EventKindDto::SuddenDesire])),
                Utc::now(),
                rolls(0.5),
            )
            .await
            .unwrap();
            let message = out.message.expect("she speaks");
            let wire = calls(&mock).await[0].to_string();
            let line = format!("你是用户的{name}");
            assert!(wire.contains(&line), "{line}: {wire}");
            assert_eq!(
                row_meta(&pool, message.message_id).await["affinity_scope"],
                json!(scope),
                "{name}"
            );
        }
    }

    /// A call over the cap writes nothing, the event included.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_angry_ask_over_the_cap_writes_nothing(pool: PgPool) {
        let state = test_state(pool.clone());
        let s = lover(&pool, on_her_period(), 51).await;
        let _held: Vec<_> = (0..CONCURRENT_STREAMS_PER_USER)
            .map(|_| {
                state
                    .stream_slots
                    .try_acquire(s.user_id, CONCURRENT_STREAMS_PER_USER)
                    .unwrap()
            })
            .collect();
        let refused = draw_event_at(
            &state,
            s.session_id,
            s.user_id,
            desire_req("k"),
            Utc::now(),
            rolls(0.5),
        )
        .await;
        assert!(matches!(refused, Err(AppError::TooManyRequests(_))));
        assert!(s.desires().await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_angry_ask_on_her_period_can_be_accepted(pool: PgPool) {
        let mock = MockServer::start().await;
        mount_companion(&mock, ANGRY_TEXT).await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let s = lover(&pool, on_her_period(), 51).await;
        s.draw(&state, "k").await.message.expect("she asks");
        let choice: Uuid = sqlx::query_scalar(
            "SELECT id FROM engine.life_choices WHERE session_id = $1 AND status = 'pending'",
        )
        .bind(s.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        crate::routes::life_choices::respond_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            serde_json::from_value(json!({"response": "accept"})).unwrap(),
            Utc::now(),
        )
        .await
        .unwrap();
        let (status, kind): (String, String) = sqlx::query_as(
            "SELECT c.status, e.kind FROM engine.life_choices c \
               JOIN engine.persona_events e ON e.id = c.event_id WHERE c.id = $1",
        )
        .bind(choice)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (status.as_str(), kind.as_str()),
            ("accepted", "having_sex_together")
        );
    }

    /// The day read is this cycle's, and what has started by now.
    #[test]
    fn sex_on_this_cycles_ovulation_day() {
        use chrono::Duration;
        let now = Utc::now();
        let past = |kind, ago: Duration| events::PastEvent {
            kind,
            started_at: now - ago,
            ends_at: now - ago + Duration::minutes(30),
        };
        // Her cycle began 48 days ago, the one under way 20 days ago: its day
        // ran from 6 to 5 days ago, the last one's from 34 to 33.
        let rows = CycleRows {
            period: Some(past(EventKind::Period, Duration::days(48))),
            scare: None,
        };
        let read =
            |kind, ago, rows: &CycleRows| sex_on_ovulation_day(rows, &[past(kind, ago)], now);
        let on_the_day = Duration::days(5) + Duration::hours(12);
        for kind in EventKind::SEX {
            assert!(read(kind, on_the_day, &rows), "{kind:?}");
        }
        assert!(read(EventKind::HavingSex, Duration::days(6), &rows));
        for (label, ago) in [
            ("before it", Duration::days(6) + Duration::hours(1)),
            ("as it ends", Duration::days(5)),
            ("last cycle's", Duration::days(33) + Duration::hours(12)),
        ] {
            assert!(!read(EventKind::HavingSex, ago, &rows), "{label}");
        }
        assert!(!read(EventKind::Masturbating, on_the_day, &rows));
        assert!(!read(
            EventKind::HavingSex,
            on_the_day,
            &CycleRows::default()
        ));
        // On the day itself, a row that has not started yet does not count.
        let today = CycleRows {
            period: Some(past(EventKind::Period, on_her_day())),
            scare: None,
        };
        assert!(read(EventKind::HavingSex, Duration::minutes(5), &today));
        assert!(!read(EventKind::HavingSex, -Duration::minutes(5), &today));
        assert!(events::lookback() >= Duration::days(cycle::CYCLE_DAYS));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn sex_on_this_cycles_ovulation_day_is_what_the_draw_hears(pool: PgPool) {
        use chrono::Duration;
        let mock = MockServer::start().await;
        mount_companion(&mock, "算了算日子").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let on_the_day = Duration::days(5) + Duration::hours(12);
        let an_hour = Duration::hours(1);
        // Draw order is animal_encounter 3 then pregnancy_scare 0.5, or 1.5:
        // 0.8 × 3.5 = 2.8 is the animal, 0.8 × 4.5 = 3.6 the scare.
        for (label, anchor, sex, kind) in [
            (
                "this cycle's day",
                Some(Duration::days(48)),
                on_the_day,
                EventKindDto::PregnancyScare,
            ),
            (
                "last cycle's day",
                Some(Duration::days(48)),
                on_the_day + Duration::days(28),
                EventKindDto::AnimalEncounter,
            ),
            ("no anchor", None, on_the_day, EventKindDto::AnimalEncounter),
        ] {
            let user_id = Uuid::new_v4();
            let (instance_id, session_id) = setup(&pool, user_id).await;
            set_art(&pool, instance_id, json!({"gender": "female"})).await;
            make_lovers(&pool, user_id, instance_id, session_id).await;
            let s = Lover {
                pool: pool.clone(),
                user_id,
                instance_id,
                session_id,
            };
            if let Some(ago) = anchor {
                s.event_row(EventKind::Period, ago, Duration::days(3)).await;
            }
            s.event_row(EventKind::HavingSexTogether, sex, an_hour)
                .await;
            let out = draw_event_at(
                &state,
                session_id,
                user_id,
                req(
                    "k",
                    Some(vec![
                        EventKindDto::AnimalEncounter,
                        EventKindDto::PregnancyScare,
                    ]),
                ),
                Utc::now(),
                rolls(0.8),
            )
            .await
            .unwrap();
            assert_eq!(out.event.map(|e| e.kind), Some(kind), "{label}");
        }
    }

    // ── custom_together (spec 2026-11-26-more-together-actions-bath-outfit-
    // chemistry-drop-and-custom-together-design.md §8.3–§8.4) ──

    /// The user's row of `session_id` asking `action`, sent at `from` and
    /// accepted, with the event of `kind` it places from `from` for an hour.
    /// Returns the row and the event's key.
    async fn accept_together(
        pool: &PgPool,
        instance_id: Uuid,
        session_id: Uuid,
        action: serde_json::Value,
        kind: EventKind,
        from: DateTime<Utc>,
    ) -> (Uuid, String) {
        let asked: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', jsonb_build_object('action', $2::jsonb), $3) RETURNING id",
        )
        .bind(session_id)
        .bind(action)
        .bind(from)
        .fetch_one(pool)
        .await
        .unwrap();
        let key = format!("action:{asked}:{}", kind.as_str());
        ChatRepo { pool }
            .set_action_response(
                asked,
                eros_engine_core::types::ActionResponse::Accept,
                eros_engine_core::types::DecidedBy::Judge,
                instance_id,
                None,
                Some(&eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: &key,
                    kind,
                    started_at: from,
                    ends_at: from + chrono::Duration::hours(1),
                }),
                None,
                None,
            )
            .await
            .unwrap();
        (asked, key)
    }

    fn custom_together() -> serde_json::Value {
        json!({"type": "custom_together", "text": "去海边放烟花"})
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_event_view_carries_the_custom_text(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let now = Utc::now();
        let (asked, _) = accept_together(
            &pool,
            instance_id,
            session_id,
            custom_together(),
            EventKind::CustomTogether,
            now - chrono::Duration::minutes(10),
        )
        .await;
        let view = || {
            let pool = pool.clone();
            async move {
                let current = eros_engine_store::events::EventRepo { pool: &pool }
                    .current(instance_id, None, Utc::now(), None)
                    .await
                    .unwrap();
                let e = current.together.expect("a together row under way");
                serde_json::to_value(EventView::new(&e, &Default::default())).unwrap()
            }
        };
        let event = view().await;
        assert_eq!(event["kind"], json!("custom_together"), "{event}");
        assert_eq!(event["text"], json!("去海边放烟花"), "{event}");
        assert_eq!(event["message_id"], json!(asked), "the user's row");

        // The next accepted together action ends it; its event has no text.
        accept_together(
            &pool,
            instance_id,
            session_id,
            json!({"type": "jog_together"}),
            EventKind::JoggingTogether,
            now - chrono::Duration::minutes(5),
        )
        .await;
        let event = view().await;
        assert_eq!(event["kind"], json!("jogging_together"), "{event}");
        assert_eq!(event.get("text"), Some(&json!(null)), "{event}");
    }

    /// Review Focus 5: a draw asked under the key a `custom_together` was
    /// placed under returns that event, and never the user's row it points at
    /// as her message.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_draw_under_the_action_key_never_returns_the_user_row(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "好").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let now = Utc::now();
        let (asked, key) = accept_together(
            &pool,
            instance_id,
            session_id,
            custom_together(),
            EventKind::CustomTogether,
            now - chrono::Duration::minutes(10),
        )
        .await;
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                image: Some(EventImageParams::default()),
                ..req(&key, None)
            },
            now,
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.as_ref().expect("the placed event");
        assert_eq!(e.kind, EventKindDto::CustomTogether);
        assert_eq!(e.message_id, Some(asked));
        assert_eq!(e.text.as_deref(), Some("去海边放烟花"));
        let body = serde_json::to_value(&out).unwrap();
        assert_eq!(body["message"], json!(null), "{body}");
        assert!(body.get("image_request").is_none(), "{body}");
        assert!(calls(&mock).await.is_empty(), "nothing is generated");
    }

    /// Spec 2026-11-27-passion-group-design.md §5.3: a user's sex row points
    /// at the user's message too, so a draw under its key returns no message
    /// and no act text.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_draw_under_a_sex_rows_key_never_returns_the_user_row(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (instance_id, session_id) = setup(&pool, user_id).await;
        let mock = MockServer::start().await;
        mount_companion(&mock, "好").await;
        let state = with_companion(test_state(pool.clone()), &mock.uri());
        let now = Utc::now();
        let (asked, key) = accept_together(
            &pool,
            instance_id,
            session_id,
            json!({"type": "sex_together", "name": "姿势甲"}),
            EventKind::HavingSexTogether,
            now - chrono::Duration::minutes(10),
        )
        .await;
        let out = draw_event_at(
            &state,
            session_id,
            user_id,
            DrawEventRequest {
                image: Some(EventImageParams::default()),
                ..req(&key, None)
            },
            now,
            rolls(0.5),
        )
        .await
        .unwrap();
        let e = out.event.as_ref().expect("the placed event");
        assert_eq!(e.kind, EventKindDto::HavingSexTogether);
        assert_eq!(e.message_id, Some(asked));
        assert_eq!(e.text, None);
        let body = serde_json::to_value(&out).unwrap();
        assert_eq!(body["message"], json!(null), "{body}");
        assert!(body.get("image_request").is_none(), "{body}");
        assert!(!body.to_string().contains("姿势甲"), "{body}");
        assert!(calls(&mock).await.is_empty(), "nothing is generated");
    }

    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md: the kinds
    /// are on the wire under their own names.
    #[test]
    fn the_dive_ski_and_surf_kinds_are_on_the_wire() {
        use eros_engine_core::events::EventKind;
        for (kind, wire) in [
            (EventKind::ScubaDivingTogether, "scuba_diving_together"),
            (EventKind::FreeDivingTogether, "free_diving_together"),
            (EventKind::SkiingTogether, "skiing_together"),
            (EventKind::SurfingTogether, "surfing_together"),
            (EventKind::WindsurfingTogether, "windsurfing_together"),
        ] {
            let dto = EventKindDto::from(kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), wire);
            assert_eq!(EventKind::from(dto), kind);
        }
    }
}
