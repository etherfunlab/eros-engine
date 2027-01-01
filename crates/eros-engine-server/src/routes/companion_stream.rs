// SPDX-License-Identifier: AGPL-3.0-only
//! POST /comp/chat/{session_id}/message/stream — SSE streaming chat.
//!
//! Spec: docs/superpowers/specs/2026-05-19-sse-streaming-chat-0.2-design.md

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::scope::{AffinityAxis, AffinityScope, MemoryScope};
use eros_engine_core::types::QuotedMessage;
use eros_engine_llm::model_config::StyleKey;
use eros_engine_store::chat::{ChatRepo, ChatSession};
use eros_engine_store::chat_queue::{ChatQueueRepo, ClaimedEnqueueOutcome, ClaimedTurn};

use crate::auth::middleware::AuthUser;
use crate::byoc::LoadedInstance;
use crate::error::{AppError, StreamPreError};
use crate::pipeline::stream::{
    replay_stream, PersistedUserMessage, ProtocolFrame, StreamErrorCode,
};
use crate::routes::companion::{
    validate_llm_audit, validate_prompt_traits, LlmAuditDto, PromptTraitDto,
};
use crate::state::AppState;

const MAX_CONTENT_CHARS: usize = 4096;
const MAX_TIER_LEN: usize = 32;
const MAX_IMAGE_URL_LEN: usize = 2048;
const MAX_TIP_USD: f64 = 1_000_000_000.0;
const MAX_ACTION_NAME_CHARS: usize = 32;
const MAX_ACTION_TEXT_CHARS: usize = 100;
const MAX_DATE_PLACE_CHARS: usize = 40;
const MAX_DATE_CONTENT_CHARS: usize = 120;
const MAX_ACTION_QUANTITY: u32 = 99;
/// An item name or an outfit (spec 2026-10-12-persona-items-and-gift-design.md §3.2).
pub(crate) const MAX_ITEM_NAME_CHARS: usize = 64;

/// Validate an item name or an outfit: trimmed, `1..=64` chars, no line-break
/// or control characters. `Err` carries the reason for the 422, naming `field`.
pub(crate) fn item_name(raw: &str, field: &str) -> Result<String, String> {
    plain_text(raw, field, MAX_ITEM_NAME_CHARS)
}

/// One line of text a caller wrote: trimmed, `1..=max` chars, no line-break or
/// control characters. `Err` carries the reason for the 422, naming `field`.
pub(crate) fn plain_text(raw: &str, field: &str, max: usize) -> Result<String, String> {
    let t = raw.trim();
    let n = t.chars().count();
    if n == 0 || n > max {
        return Err(format!("{field} must be 1..={max} chars after trim"));
    }
    if t.chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
    {
        return Err(format!(
            "{field} must not contain line-break or control characters"
        ));
    }
    Ok(t.to_string())
}

/// The request's `outfit`, validated as an item name; blank reads as absent.
pub(crate) fn validated_outfit(raw: Option<&str>) -> Result<Option<String>, String> {
    match raw {
        Some(o) if !o.trim().is_empty() => item_name(o, "outfit").map(Some),
        _ => Ok(None),
    }
}
const MIN_CLIENT_MSG_ID_LEN: usize = 26;
const MAX_CLIENT_MSG_ID_LEN: usize = 36;
pub(crate) const CONCURRENT_STREAMS_PER_USER: u32 = 3;
const SSE_KEEPALIVE_SECS: u64 = 15;

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AffinityScopeName {
    Full,
    BondAndChemistry,
    Bond,
    Chemistry,
    None,
}

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(untagged)]
pub enum AffinityScopeDto {
    Named(AffinityScopeName),
    #[schema(value_type = Vec<String>)]
    Axes(Vec<AffinityAxis>),
}

impl AffinityScopeDto {
    pub(crate) fn resolve(&self) -> AffinityScope {
        match self {
            // bond (warmth+intimacy+tension) ∪ chemistry (trust+intrigue+patience)
            // covers all six axes — identical to Full.
            AffinityScopeDto::Named(AffinityScopeName::Full)
            | AffinityScopeDto::Named(AffinityScopeName::BondAndChemistry) => AffinityScope::full(),
            AffinityScopeDto::Named(AffinityScopeName::Bond) => AffinityScope::bond(),
            AffinityScopeDto::Named(AffinityScopeName::Chemistry) => AffinityScope::chemistry(),
            AffinityScopeDto::Named(AffinityScopeName::None) => AffinityScope::none(),
            AffinityScopeDto::Axes(axes) => AffinityScope::from_axes(axes),
        }
    }
}

/// Per-turn image parameters. Presence of this block signals the consumer
/// handles images this turn (it drives image-action availability). The engine
/// composes the prompt and emits a single `image_request` frame — it never
/// draws on the chat stream.
///
/// `force = true` overrides the judge and makes the turn `reply_image` —
/// image only, no text reply. `content` follows the ordinary non-empty rule
/// on forced turns, and forcing requires `[tasks.chat_image_prompt_compose]`
/// to be configured (422 otherwise). A leftover `mode` key from the pre-1.0.1
/// contract deserializes and is silently ignored (spec 2026-08-03 §1).
///
/// Reference-image URLs travel on the `image_request` frame; the engine
/// never draws, so there is no engine-side draw request carrying them.
#[derive(Debug, Clone, Default, Deserialize, Serialize, utoipa::ToSchema)]
pub struct ImageReplyParams {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub style: Option<StyleKey>,
    /// The style in the user's own words, at most 300 characters. The composer
    /// reads it in place of `style`, and the finished prompt then leaves out
    /// the sentence of the preset. When no composer wrote the picture it is
    /// ignored and `style` applies. Blank counts as absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_text: Option<String>,
    #[serde(default)]
    pub aspect_ratio: Option<String>,
    /// Which `[tasks.chat_image_prompt_compose].filter_prompt` variant to use
    /// for this turn: an index (`"0"`, `"1"`) for the array shape, or a key
    /// (`"a"`, `"b"`) for the table shape. Ignored when that task configures a
    /// single plain prompt.
    ///
    /// `"raw"` carries no special meaning — it selects a prompt only if a
    /// deployment actually configures one under that key.
    ///
    /// An unknown index/key falls back to the engine's built-in composer
    /// prompt — it is never an error.
    #[serde(default)]
    pub prompt_variant: Option<String>,
}

/// Which action a turn carries (spec 2026-10-05-chat-user-actions-design.md §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UserActionKind {
    Give,
    Kiss,
    Hug,
    Touch,
    Lick,
    FrenchKiss,
    HugFromBehind,
    Tease,
    Pat,
    Wink,
    Blink,
    AskMassage,
    AskDancing,
    Photo,
    Bluff,
    Threaten,
    Trick,
    Strip,
    AskStrip,
    AskWear,
    AskWearAccessory,
    ShowerTogether,
    BodyWashTogether,
    HotTubTogether,
    BathTogether,
    SaunaTogether,
    ToiletTogether,
    SmokeTogether,
    FallAsleepTogether,
    SexTogether,
    WalkTogether,
    SmokeWeedTogether,
    JogTogether,
    YogaTogether,
    StargazeTogether,
    RideHorseTogether,
    StreakTogether,
    DrinkTogether,
    Propose,
    BreakUp,
    HotSpringTogether,
    FightTogether,
    WorkoutTogether,
    SwimTogether,
    ScubaDiveTogether,
    SurfTogether,
    WindsurfTogether,
    CycleTogether,
    HikeTogether,
    SkiTogether,
    DanceTogether,
    AdventureTogether,
    PlayWithFireTogether,
    SingTogether,
    FreeDiveTogether,
    CommitCrimeTogether,
    FishTogether,
    RideHorseNakedTogether,
    YogaNakedTogether,
    HikeNakedTogether,
    HotSpringNakedTogether,
    DanceNakedTogether,
    MassageTogether,
    MassageNakedTogether,
    DiscoTogether,
    RockClimbTogether,
    MushroomTogether,
    SunbatheTogether,
    ViewHouseTogether,
    HotpotTogether,
    HighSpeedRailTogether,
    TreatMeal,
    TreatMilkTea,
    AskTreatMeal,
    AskTreatMilkTea,
    CookTogether,
    SparTogether,
    BuyCarTogether,
    CampTogether,
    BbqTogether,
    HuntTogether,
    FarmTogether,
    CatchFishTogether,
    CatchFishNakedTogether,
    SeafoodTogether,
    InternetCafeTogether,
    CustomTogether,
    Challenge,
    Bet,
    PlayMahjong,
    PlayPoker,
    ChallengeCooking,
    Custom,
    Tip,
    Gift,
    Date,
}

/// What a `give` action hands over. Consumables (`cigarette` through
/// `milk_tea`) linger on the persona; valuables (`watch` through `vinyl`) do
/// not. `cash` is refused on a request (the money action is `tip`); it is
/// still returned for a stored give of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GivenItemDto {
    Cigarette,
    Alcohol,
    Medicine,
    Food,
    SoftDrink,
    Tea,
    Coffee,
    Herb,
    Cuisine,
    Dessert,
    Soup,
    IceTreat,
    MilkTea,
    Watch,
    Gem,
    Gold,
    Camera,
    Cash,
    Antique,
    Artwork,
    Handmade,
    CreditCard,
    Flower,
    Jewelry,
    Car,
    Motorcycle,
    Boat,
    Horse,
    Bicycle,
    SportsCar,
    OffRoadVehicle,
    Truck,
    Necklace,
    Handbag,
    Book,
    Knife,
    Gun,
    Instrument,
    Cassette,
    Cd,
    Vinyl,
    Shoes,
}

impl From<GivenItemDto> for eros_engine_core::types::GivenItem {
    fn from(i: GivenItemDto) -> Self {
        use eros_engine_core::types::GivenItem;
        match i {
            GivenItemDto::Cigarette => GivenItem::Cigarette,
            GivenItemDto::Alcohol => GivenItem::Alcohol,
            GivenItemDto::Medicine => GivenItem::Medicine,
            GivenItemDto::Food => GivenItem::Food,
            GivenItemDto::SoftDrink => GivenItem::SoftDrink,
            GivenItemDto::Tea => GivenItem::Tea,
            GivenItemDto::Coffee => GivenItem::Coffee,
            GivenItemDto::Herb => GivenItem::Herb,
            GivenItemDto::Cuisine => GivenItem::Cuisine,
            GivenItemDto::Dessert => GivenItem::Dessert,
            GivenItemDto::Soup => GivenItem::Soup,
            GivenItemDto::IceTreat => GivenItem::IceTreat,
            GivenItemDto::MilkTea => GivenItem::MilkTea,
            GivenItemDto::Watch => GivenItem::Watch,
            GivenItemDto::Gem => GivenItem::Gem,
            GivenItemDto::Gold => GivenItem::Gold,
            GivenItemDto::Camera => GivenItem::Camera,
            GivenItemDto::Cash => GivenItem::Cash,
            GivenItemDto::Antique => GivenItem::Antique,
            GivenItemDto::Artwork => GivenItem::Artwork,
            GivenItemDto::Handmade => GivenItem::Handmade,
            GivenItemDto::CreditCard => GivenItem::CreditCard,
            GivenItemDto::Flower => GivenItem::Flower,
            GivenItemDto::Jewelry => GivenItem::Jewelry,
            GivenItemDto::Car => GivenItem::Car,
            GivenItemDto::Motorcycle => GivenItem::Motorcycle,
            GivenItemDto::Boat => GivenItem::Boat,
            GivenItemDto::Horse => GivenItem::Horse,
            GivenItemDto::Bicycle => GivenItem::Bicycle,
            GivenItemDto::SportsCar => GivenItem::SportsCar,
            GivenItemDto::OffRoadVehicle => GivenItem::OffRoadVehicle,
            GivenItemDto::Truck => GivenItem::Truck,
            GivenItemDto::Necklace => GivenItem::Necklace,
            GivenItemDto::Handbag => GivenItem::Handbag,
            GivenItemDto::Book => GivenItem::Book,
            GivenItemDto::Knife => GivenItem::Knife,
            GivenItemDto::Gun => GivenItem::Gun,
            GivenItemDto::Instrument => GivenItem::Instrument,
            GivenItemDto::Cassette => GivenItem::Cassette,
            GivenItemDto::Cd => GivenItem::Cd,
            GivenItemDto::Vinyl => GivenItem::Vinyl,
            GivenItemDto::Shoes => GivenItem::Shoes,
        }
    }
}

impl From<eros_engine_core::types::GivenItem> for GivenItemDto {
    fn from(i: eros_engine_core::types::GivenItem) -> Self {
        use eros_engine_core::types::GivenItem;
        match i {
            GivenItem::Cigarette => GivenItemDto::Cigarette,
            GivenItem::Alcohol => GivenItemDto::Alcohol,
            GivenItem::Medicine => GivenItemDto::Medicine,
            GivenItem::Food => GivenItemDto::Food,
            GivenItem::SoftDrink => GivenItemDto::SoftDrink,
            GivenItem::Tea => GivenItemDto::Tea,
            GivenItem::Coffee => GivenItemDto::Coffee,
            GivenItem::Herb => GivenItemDto::Herb,
            GivenItem::Cuisine => GivenItemDto::Cuisine,
            GivenItem::Dessert => GivenItemDto::Dessert,
            GivenItem::Soup => GivenItemDto::Soup,
            GivenItem::IceTreat => GivenItemDto::IceTreat,
            GivenItem::MilkTea => GivenItemDto::MilkTea,
            GivenItem::Watch => GivenItemDto::Watch,
            GivenItem::Gem => GivenItemDto::Gem,
            GivenItem::Gold => GivenItemDto::Gold,
            GivenItem::Camera => GivenItemDto::Camera,
            GivenItem::Cash => GivenItemDto::Cash,
            GivenItem::Antique => GivenItemDto::Antique,
            GivenItem::Artwork => GivenItemDto::Artwork,
            GivenItem::Handmade => GivenItemDto::Handmade,
            GivenItem::CreditCard => GivenItemDto::CreditCard,
            GivenItem::Flower => GivenItemDto::Flower,
            GivenItem::Jewelry => GivenItemDto::Jewelry,
            GivenItem::Car => GivenItemDto::Car,
            GivenItem::Motorcycle => GivenItemDto::Motorcycle,
            GivenItem::Boat => GivenItemDto::Boat,
            GivenItem::Horse => GivenItemDto::Horse,
            GivenItem::Bicycle => GivenItemDto::Bicycle,
            GivenItem::SportsCar => GivenItemDto::SportsCar,
            GivenItem::OffRoadVehicle => GivenItemDto::OffRoadVehicle,
            GivenItem::Truck => GivenItemDto::Truck,
            GivenItem::Necklace => GivenItemDto::Necklace,
            GivenItem::Handbag => GivenItemDto::Handbag,
            GivenItem::Book => GivenItemDto::Book,
            GivenItem::Knife => GivenItemDto::Knife,
            GivenItem::Gun => GivenItemDto::Gun,
            GivenItem::Instrument => GivenItemDto::Instrument,
            GivenItem::Cassette => GivenItemDto::Cassette,
            GivenItem::Cd => GivenItemDto::Cd,
            GivenItem::Vinyl => GivenItemDto::Vinyl,
            GivenItem::Shoes => GivenItemDto::Shoes,
        }
    }
}

/// Which of the persona's lists an item joins: `item` (what she owns) or
/// `clothing` (her wardrobe).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ItemKindDto {
    Item,
    Clothing,
}

impl From<ItemKindDto> for eros_engine_core::types::ItemKind {
    fn from(k: ItemKindDto) -> Self {
        match k {
            ItemKindDto::Item => Self::Item,
            ItemKindDto::Clothing => Self::Clothing,
        }
    }
}

impl From<eros_engine_core::types::ItemKind> for ItemKindDto {
    fn from(k: eros_engine_core::types::ItemKind) -> Self {
        match k {
            eros_engine_core::types::ItemKind::Item => Self::Item,
            eros_engine_core::types::ItemKind::Clothing => Self::Clothing,
        }
    }
}

/// Who leads in a `sex_together` (spec 2026-11-27-passion-group-design.md
/// §5.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartyDto {
    User,
    Persona,
}

impl From<PartyDto> for eros_engine_core::types::Party {
    fn from(p: PartyDto) -> Self {
        match p {
            PartyDto::User => Self::User,
            PartyDto::Persona => Self::Persona,
        }
    }
}

/// What one side of a `sex_together` wears (spec 2026-11-27 §5.2).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SideClothingDto {
    FullNaked,
    HalfNaked,
    Custom(String),
    CustomBase64(String),
}

/// What both sides of a `sex_together` wear (spec 2026-11-27 §5.2).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(untagged)]
pub enum RemainClothingDto {
    Flag(bool),
    Sides(ClothingSidesDto),
}

/// Each side's clothing; a missing side is `full_naked`, an unknown key is
/// malformed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClothingSidesDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<SideClothingDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passive: Option<SideClothingDto>,
}

/// How long a `date` lasts: `short` is one hour, `mid` four.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DateDurationDto {
    Short,
    Mid,
}

impl From<DateDurationDto> for eros_engine_core::types::DateDuration {
    fn from(d: DateDurationDto) -> Self {
        match d {
            DateDurationDto::Short => Self::Short,
            DateDurationDto::Mid => Self::Mid,
        }
    }
}

/// An action the user does to the persona this turn, besides talking. The
/// persona accepts or does not; a refusal costs the relationship one tier on
/// each line the action touches (`give`, `gift`, the thrill actions
/// `adventure_together`, `commit_crime_together`, `play_with_fire_together`,
/// `fight_together`, `toilet_together`, `smoke_weed_together`, `ski_together`,
/// `disco_together`, `rock_climb_together`, `mushroom_together`,
/// `spar_together`, `hunt_together`, `streak_together` and an `ask_wear` of style `topless`, the
/// water actions `scuba_dive_together`, `surf_together` and
/// `windsurf_together`, the bathing actions `shower_together`, `bath_together`,
/// `hot_spring_together` and `sauna_together`, and `jog_together`,
/// `hike_together`, `fish_together`, `cycle_together`, `ride_horse_together`,
/// `camp_together`, `farm_together` and `catch_fish_together` → bond;
/// `hike_naked_together`, `ride_horse_naked_together`,
/// `catch_fish_naked_together` and a `sex_together` with a `name` → bond and
/// chemistry; every other physical or custom action, `body_wash_together` and
/// `hot_tub_together` among them → chemistry); a refused `tip`, `bluff`,
/// `threaten`, `trick`, `date`, `propose`, `break_up`, `challenge`, `bet`,
/// `play_mahjong`, `play_poker` or `challenge_cooking`
/// costs nothing. An accepted `gift` joins the persona's items or wardrobe. A
/// `date` asks her out; accepted, it runs in a session of its own for its
/// `duration`, and nothing else is sent to the persona's text sessions
/// meanwhile. An accepted together action starts an event of 30 minutes, ending
/// the incident under way; on a date it starts none. While it runs no other
/// event is drawn for her. `fall_asleep_together` starts the one longer event,
/// `asleep_together`, of one to four hours, and she still answers. The events:
/// `shower_together` → `showering_together`, `bath_together` →
/// `bathing_together`, `sauna_together` → `sauna_together`,
/// `body_wash_together` → `body_washing_together`, `hot_tub_together` →
/// `hot_tub_together`, `toilet_together` → `using_toilet_together`,
/// `smoke_together` → `smoking_together`, `smoke_weed_together` →
/// `smoking_weed_together`, `streak_together` → `streaking_together`,
/// `sex_together` → `having_sex_together`, `walk_together` →
/// `walking_together`, `jog_together` → `jogging_together`, `yoga_together` →
/// `yoga_together`, `stargaze_together` → `stargazing_together`,
/// `ride_horse_together` → `horse_riding_together`, `drink_together` →
/// `drinking_together`, `hot_spring_together` → `hot_spring_together`,
/// `fight_together` → `fighting_together`, `workout_together` →
/// `working_out_together`, `swim_together` → `swimming_together`,
/// `cycle_together` → `cycling_together`, `hike_together` → `hiking_together`,
/// `dance_together` → `dancing_together`, `play_with_fire_together` →
/// `playing_with_fire_together`, `sing_together` → `singing_together`,
/// `commit_crime_together` → `committing_crime_together`, `adventure_together`
/// → `adventuring_together`, `fish_together` → `fishing_together`,
/// `ride_horse_naked_together` → `naked_horse_riding_together`,
/// `yoga_naked_together` → `naked_yoga_together`, `hot_spring_naked_together` →
/// `naked_hot_spring_together` and `hike_naked_together` →
/// `naked_hiking_together`; the others are named the same way. An accepted
/// `smoke_together`, `smoke_weed_together` or `drink_together` also counts as a
/// `give` of one cigarette, herb or alcohol. Refused, and costing nothing, are
/// a `hot_tub_together` to a persona whose world has no hot tub, as `fantasy`
/// has none, a `fight_together` to one whose `setting` is not `fantasy`, and a
/// `cycle_together` to one whose `setting` is `fantasy`. A `sex_together` from
/// a pair whose scopes are not romance-compatible is refused before the judge
/// unless it says `ignore_orientation`; so is a `body_wash_together` or a
/// `hot_tub_together`, whatever it says, and no other together action is
/// refused for the pair's scopes. A pair at chemistry tier 5 counts as
/// compatible. A `sex_together` may name the act (`name` or `name_base64`), say
/// who leads (`active`) and what each side wears (`remain_clothing`); these
/// shape her picture, and a read returns the act and custom clothing as base64.
/// A `sex_together` may also say it is without protection (`protection:
/// false`); her `risky` and `is_virgin` keys are then rolled before the judge.
/// During her period a `sex_together`, or a together action that happens in
/// water (`swim_together`, `scuba_dive_together`, `surf_together`,
/// `windsurf_together`, `hot_spring_together`, `shower_together`,
/// `bath_together`, `body_wash_together`, `hot_tub_together`, `free_dive_together`, `hot_spring_naked_together`), is
/// refused two times in three before the judge, and that refusal costs nothing.
/// `custom_together` asks her to do something with the user in the user's own
/// `text` (required): accepted, it starts a `custom_together` event (30
/// minutes, or one second while she is on a vehicle), and nothing rules it out
/// before the judge; refused, it costs chemistry. The `message_id` of the event an accepted together action starts
/// is the user's message that asked, not hers. `propose` asks her to marry the
/// user and starts no event: it is refused unless the pair is `dating`, `fwb`
/// or `situationship`, and accepted, the pair is `engaged`. `break_up` ends the
/// relationship and starts no event: it is refused unless the pair's status is
/// breakable (`dating`, `partner`, `fwb`, `situationship`, `engaged`);
/// accepted, the pair is `ex` and a chemistry line at `0` or above lands in
/// tier −1 (both its axes at −0.075), and refused, a cold war starts. On a BYOC
/// instance no status moves: `propose` is hers to answer and `break_up` is
/// always refused. On a date both act on the inviting session's relationship.
/// `challenge` and `bet` ask whether she takes the user up on it; no winner is
/// decided and a refusal costs nothing. `play_mahjong`, `play_poker` and
/// `challenge_cooking` are asked the same way and start no event; her `bet`
/// key, when `love` or `dislike`, is rolled before the judge on the two games.
/// `farm_together` → `farming_together`, `catch_fish_together` →
/// `catching_fish_together` and `catch_fish_naked_together` →
/// `naked_catching_fish_together` and `seafood_together` →
/// `eating_seafood_together` start an event as the other together actions do. A
/// refused `farm_together` or `catch_fish_together` costs bond, a refused
/// `catch_fish_naked_together` bond and chemistry; an accepted
/// `seafood_together` also counts as a `give` of one cuisine.
/// `internet_cafe_together` → `at_internet_cafe_together` does the same, and to
/// a persona whose world has no `gaming`, as `fantasy` has none, it is refused
/// and costs nothing.
#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub struct UserActionDto {
    #[serde(rename = "type")]
    pub kind: UserActionKind,
    /// `give` only, and required there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<GivenItemDto>,
    /// `gift` only, and required there: which list the gift joins.
    #[serde(rename = "kind", default, skip_serializing_if = "Option::is_none")]
    pub item_kind: Option<ItemKindDto>,
    /// `give`: optional, a short name for what is handed over, 1–32 chars.
    /// `gift`: required, what is given, 1–64 chars. `sex_together`:
    /// optional, the act in plain text, 1–100 chars (or `name_base64`).
    /// `ask_dancing`, `dance_together`, `dance_naked_together`: required
    /// with `style: "custom"` and refused otherwise, the dance in the user's
    /// own words, 1–32 chars. `ask_wear`: required with `style: "custom"` and
    /// refused otherwise, the outfit in the user's own words, 1–32 chars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(max_length = 100)]
    pub name: Option<String>,
    /// `ask_dancing`, `dance_together`, `dance_naked_together` and
    /// `ask_wear` only, optional: which dance, or which outfit.
    /// On a dance, one of `ballroom`, `courtly`, `sexy`, `tiktok`,
    /// `house`, `hiphop`, `flamenco`, `oriental`, `indian`, `arabic`,
    /// `ballet`, `jazz`, `latin`, `tango`, `cossack`, `austronesian`,
    /// `indigenous`, `african`, `kpop`, `pole`, `folk`, `contemporary`,
    /// `geisha`, `disco`, `street`, `breaking`, `popping`, `locking`,
    /// `waacking`, `voguing`, `krump`, `shuffle`, `hula`, `turkish`, `taike`,
    /// `belly`, or `custom` with `name`. Wording only: it names the dance to
    /// her and in the picture, and changes no rule.
    /// On `ask_wear`, one of `home`, `casual`, `sportswear`, `work_uniform`,
    /// `underwear`, `lingerie`, `swimsuit`, `formal`, `gown`, `military`,
    /// `favorite`, `folk`, `summer`, `winter`, `maid`, `kimono`, `qipao`,
    /// `hawaiian`, `towel`, `bathrobe`, `topless`, `pajamas`, `sexy_pajamas`,
    /// `hanfu`, `court_dress`, `yuppie`, `gentleman`, `jk_uniform`, `jersey`,
    /// `yukata`, `leaves`, `leaf`, `ninja`, `samurai`, `nurse`, `nun`, `monk`,
    /// `naked_apron`, or `custom` with `name`. It names the outfit to her and
    /// in the picture; `underwear`, `towel`, `leaves`, `leaf`, `naked_apron`,
    /// `lingerie`, `sexy_pajamas` and `topless` also put the ask under the
    /// rules of their group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// `sex_together` only: the act as base64 (STANDARD) of UTF-8 text,
    /// 1–100 chars once decoded; not together with `name`. A read of the
    /// action always returns the act here, never in `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_base64: Option<String>,
    /// `sex_together` only: who leads, `user` or `persona`; the other side is
    /// passive. Absent: a male user with a female persona leads, a female
    /// user with a male persona is led, the user leads otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<PartyDto>,
    /// `sex_together` only: what each side wears. `false` (the default) both
    /// fully naked, `true` both as they are, or `{"active": …, "passive": …}`
    /// with `full_naked`, `half_naked`, `{"custom": "…"}` or
    /// `{"custom_base64": "…"}` per side (a missing side is `full_naked`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remain_clothing: Option<RemainClothingDto>,
    /// `sex_together` only: `true` takes the ask past the romance gate; the
    /// judge still decides. For debugging.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_orientation: Option<bool>,
    /// `sex_together` only: `false` asks for it without protection; absent or
    /// `true`, with. Without, and when no earlier rule has refused the ask
    /// (the romance gate, her period), her `risky` and `is_virgin` keys are
    /// rolled before the judge: `risky: "love"` accepts two times in three,
    /// `is_virgin: true` or `risky: "dislike"` refuses two times in three,
    /// `love` with `is_virgin: true` rolls nothing. The judge and her reply
    /// read that the ask is without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protection: Option<bool>,
    /// `give` only: 1–99, default 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 1, maximum = 99)]
    pub quantity: Option<u32>,
    /// `custom` and `custom_together` only, and required there: the action
    /// in the user's own words, 1–100 chars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(max_length = 100)]
    pub text: Option<String>,
    /// `tip` only, and required there: the amount in USD, finite, in
    /// `(0, 1_000_000_000]`. The engine records it and never verifies it; the
    /// caller is the payment authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount_usd: Option<f64>,
    /// `date` only, and required there: how long the date lasts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<DateDurationDto>,
    /// `date` only, and required there: where, 1–40 chars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(max_length = 40)]
    pub place: Option<String>,
    /// `date` only, and required there: what the two do, 1–120 chars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(max_length = 120)]
    pub content: Option<String>,
    /// Together actions and `ask_wear` only (`422` on any other action). On a
    /// together action `true` makes the event an fkk (天体) event; a
    /// naturism-group action ignores it. On `ask_wear` `true` asks for the
    /// outfit half undressed, for that turn; `topless` ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fkk: Option<bool>,
    /// `ask_wear_accessory` only, and required there: what she puts on over
    /// what she wears, one of `mask`, `necklace`, `earrings`, `lipstick`,
    /// `shoes`, `socks`, `stockings`, `hat`, `tattoo_sticker`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessory: Option<AccessoryDto>,
}

/// What an `ask_wear_accessory` asks her to put on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccessoryDto {
    Mask,
    Necklace,
    Earrings,
    Lipstick,
    Shoes,
    Socks,
    Stockings,
    Hat,
    TattooSticker,
}

impl From<AccessoryDto> for eros_engine_core::types::Accessory {
    fn from(a: AccessoryDto) -> Self {
        use eros_engine_core::types::Accessory;
        match a {
            AccessoryDto::Mask => Accessory::Mask,
            AccessoryDto::Necklace => Accessory::Necklace,
            AccessoryDto::Earrings => Accessory::Earrings,
            AccessoryDto::Lipstick => Accessory::Lipstick,
            AccessoryDto::Shoes => Accessory::Shoes,
            AccessoryDto::Socks => Accessory::Socks,
            AccessoryDto::Stockings => Accessory::Stockings,
            AccessoryDto::Hat => Accessory::Hat,
            AccessoryDto::TattooSticker => Accessory::TattooSticker,
        }
    }
}

impl UserActionDto {
    /// Whether the user set `fkk` on this action.
    pub(crate) fn fkk(&self) -> bool {
        self.fkk == Some(true)
    }

    /// Validate and convert to the engine's action. `Err` carries the reason
    /// for the 422.
    pub(crate) fn to_core(&self) -> Result<eros_engine_core::types::UserAction, String> {
        use eros_engine_core::types::{GivenItem, UserAction};
        fn free_text(raw: Option<&str>, field: &str, max: usize) -> Result<Option<String>, String> {
            let Some(raw) = raw else {
                return Ok(None);
            };
            let t = raw.trim();
            let n = t.chars().count();
            if n == 0 || n > max {
                return Err(format!("action.{field} must be 1..={max} chars after trim"));
            }
            if t.chars()
                .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
            {
                return Err(format!(
                    "action.{field} must not contain line-break or control characters"
                ));
            }
            Ok(Some(t.to_string()))
        }
        /// The style of a dance action and, for `custom`, its name (spec
        /// 2026-11-28-dance-styles-design.md §5).
        fn dance(
            dto: &UserActionDto,
        ) -> Result<(Option<eros_engine_core::types::DanceStyle>, Option<String>), String> {
            use eros_engine_core::types::DanceStyle;
            let style = match dto.style.as_deref() {
                None => None,
                Some(s) => Some(
                    DanceStyle::parse(s)
                        .ok_or_else(|| format!("action.style is not a dance style: {s:?}"))?,
                ),
            };
            let name = free_text(dto.name.as_deref(), "name", MAX_ACTION_NAME_CHARS)?;
            match (style, name) {
                (Some(DanceStyle::Custom), None) => {
                    Err("action.name is required with style \"custom\"".into())
                }
                (Some(DanceStyle::Custom), name) => Ok((style, name)),
                (_, Some(_)) => Err("action.name goes with style \"custom\" only".into()),
                (style, None) => Ok((style, None)),
            }
        }
        /// The style of an `ask_wear` and, for `custom`, its name (spec
        /// 2026-12-01-ask-wear-design.md §6).
        fn wear(
            dto: &UserActionDto,
        ) -> Result<(Option<eros_engine_core::types::WearStyle>, Option<String>), String> {
            use eros_engine_core::types::WearStyle;
            let style = match dto.style.as_deref() {
                None => None,
                Some(s) => Some(
                    WearStyle::parse(s)
                        .ok_or_else(|| format!("action.style is not a wear style: {s:?}"))?,
                ),
            };
            let name = free_text(dto.name.as_deref(), "name", MAX_ACTION_NAME_CHARS)?;
            match (style, name) {
                (Some(WearStyle::Custom), None) => {
                    Err("action.name is required with style \"custom\"".into())
                }
                (Some(WearStyle::Custom), name) => Ok((style, name)),
                (_, Some(_)) => Err("action.name goes with style \"custom\" only".into()),
                (style, None) => Ok((style, None)),
            }
        }
        if self.style.is_some()
            && !matches!(
                self.kind,
                UserActionKind::AskDancing
                    | UserActionKind::DanceTogether
                    | UserActionKind::DanceNakedTogether
                    | UserActionKind::AskWear
            )
        {
            return Err(
                "action.style is only for ask_dancing, dance_together, dance_naked_together and ask_wear"
                    .into(),
            );
        }
        if self.accessory.is_some() && self.kind != UserActionKind::AskWearAccessory {
            return Err("action.accessory is only for ask_wear_accessory".into());
        }
        let action = match self.kind {
            UserActionKind::Give => {
                let item = self.item.ok_or("action.item is required for give")?;
                // Handing over cash is a `tip` (spec 2026-12-06-together-
                // actions-dances-items-habits-and-lucky-color-design.md §4.3).
                if item == GivenItemDto::Cash {
                    return Err("action.item cash is not accepted; use tip".into());
                }
                let item: GivenItem = item.into();
                let quantity = self.quantity.unwrap_or(1);
                if !(1..=MAX_ACTION_QUANTITY).contains(&quantity) {
                    return Err(format!("action.quantity must be 1..={MAX_ACTION_QUANTITY}"));
                }
                UserAction::Give {
                    item,
                    name: free_text(self.name.as_deref(), "name", MAX_ACTION_NAME_CHARS)?,
                    quantity: quantity as u8,
                }
            }
            UserActionKind::Kiss => UserAction::Kiss,
            UserActionKind::Hug => UserAction::Hug,
            UserActionKind::Touch => UserAction::Touch,
            UserActionKind::Lick => UserAction::Lick,
            UserActionKind::FrenchKiss => UserAction::FrenchKiss,
            UserActionKind::HugFromBehind => UserAction::HugFromBehind,
            UserActionKind::Tease => UserAction::Tease,
            UserActionKind::Pat => UserAction::Pat,
            UserActionKind::Wink => UserAction::Wink,
            UserActionKind::Blink => UserAction::Blink,
            UserActionKind::AskMassage => UserAction::AskMassage,
            UserActionKind::AskDancing => {
                let (style, name) = dance(self)?;
                UserAction::AskDancing { style, name }
            }
            UserActionKind::Photo => UserAction::Photo,
            UserActionKind::Bluff => UserAction::Bluff,
            UserActionKind::Threaten => UserAction::Threaten,
            UserActionKind::Trick => UserAction::Trick,
            UserActionKind::Strip => UserAction::Strip,
            UserActionKind::AskStrip => UserAction::AskStrip,
            UserActionKind::AskWear => {
                let (style, name) = wear(self)?;
                UserAction::AskWear { style, name }
            }
            UserActionKind::AskWearAccessory => {
                if self.name.is_some() {
                    return Err("action.name is not for ask_wear_accessory".into());
                }
                UserAction::AskWearAccessory {
                    accessory: self
                        .accessory
                        .ok_or("action.accessory is required for ask_wear_accessory")?
                        .into(),
                }
            }
            UserActionKind::ShowerTogether => UserAction::ShowerTogether,
            UserActionKind::BodyWashTogether => UserAction::BodyWashTogether,
            UserActionKind::HotTubTogether => UserAction::HotTubTogether,
            UserActionKind::BathTogether => UserAction::BathTogether,
            UserActionKind::SaunaTogether => UserAction::SaunaTogether,
            UserActionKind::ToiletTogether => UserAction::ToiletTogether,
            UserActionKind::SmokeTogether => UserAction::SmokeTogether,
            UserActionKind::FallAsleepTogether => UserAction::FallAsleepTogether,
            UserActionKind::SexTogether => {
                use eros_engine_core::types::{RemainClothing, SideClothing};
                // Plain or base64, decoded and bounded the same way (spec
                // 2026-11-27-passion-group-design.md §5.1).
                fn decoded(b64: &str, field: &str) -> Result<String, String> {
                    use base64::Engine as _;
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(b64.trim())
                        .map_err(|_| format!("action.{field} must be base64"))?;
                    String::from_utf8(bytes)
                        .map_err(|_| format!("action.{field} must decode to UTF-8 text"))
                }
                let name = match (self.name.as_deref(), self.name_base64.as_deref()) {
                    (Some(_), Some(_)) => {
                        return Err("action.name and action.name_base64 are exclusive".into())
                    }
                    (Some(n), None) => free_text(Some(n), "name", MAX_ACTION_TEXT_CHARS)?,
                    (None, Some(b)) => free_text(
                        Some(&decoded(b, "name_base64")?),
                        "name_base64",
                        MAX_ACTION_TEXT_CHARS,
                    )?,
                    (None, None) => None,
                };
                let side = |s: &SideClothingDto| -> Result<SideClothing, String> {
                    let custom = |t: &str, field: &str| {
                        free_text(Some(t), field, MAX_ACTION_TEXT_CHARS)
                            .map(|t| SideClothing::Custom(t.unwrap_or_default()))
                    };
                    match s {
                        SideClothingDto::FullNaked => Ok(SideClothing::FullNaked),
                        SideClothingDto::HalfNaked => Ok(SideClothing::HalfNaked),
                        SideClothingDto::Custom(t) => custom(t, "remain_clothing.custom"),
                        SideClothingDto::CustomBase64(b) => custom(
                            &decoded(b, "remain_clothing.custom_base64")?,
                            "remain_clothing.custom_base64",
                        ),
                    }
                };
                let remain_clothing = match &self.remain_clothing {
                    None => RemainClothing::default(),
                    Some(RemainClothingDto::Flag(b)) => RemainClothing::Flag(*b),
                    Some(RemainClothingDto::Sides(sides)) => RemainClothing::Sides {
                        active: sides.active.as_ref().map(side).transpose()?,
                        passive: sides.passive.as_ref().map(side).transpose()?,
                    },
                };
                UserAction::SexTogether {
                    name,
                    active: self.active.map(Into::into),
                    remain_clothing,
                    ignore_orientation: self.ignore_orientation.unwrap_or(false),
                    protection: self.protection.unwrap_or(true),
                }
            }
            UserActionKind::WalkTogether => UserAction::WalkTogether,
            UserActionKind::SmokeWeedTogether => UserAction::SmokeWeedTogether,
            UserActionKind::JogTogether => UserAction::JogTogether,
            UserActionKind::YogaTogether => UserAction::YogaTogether,
            UserActionKind::StargazeTogether => UserAction::StargazeTogether,
            UserActionKind::RideHorseTogether => UserAction::RideHorseTogether,
            UserActionKind::StreakTogether => UserAction::StreakTogether,
            UserActionKind::DrinkTogether => UserAction::DrinkTogether,
            UserActionKind::Propose => UserAction::Propose,
            UserActionKind::BreakUp => UserAction::BreakUp,
            UserActionKind::HotSpringTogether => UserAction::HotSpringTogether,
            UserActionKind::FightTogether => UserAction::FightTogether,
            UserActionKind::WorkoutTogether => UserAction::WorkoutTogether,
            UserActionKind::SwimTogether => UserAction::SwimTogether,
            UserActionKind::ScubaDiveTogether => UserAction::ScubaDiveTogether,
            UserActionKind::SurfTogether => UserAction::SurfTogether,
            UserActionKind::WindsurfTogether => UserAction::WindsurfTogether,
            UserActionKind::CycleTogether => UserAction::CycleTogether,
            UserActionKind::HikeTogether => UserAction::HikeTogether,
            UserActionKind::SkiTogether => UserAction::SkiTogether,
            UserActionKind::DanceTogether => {
                let (style, name) = dance(self)?;
                UserAction::DanceTogether { style, name }
            }
            UserActionKind::AdventureTogether => UserAction::AdventureTogether,
            UserActionKind::PlayWithFireTogether => UserAction::PlayWithFireTogether,
            UserActionKind::SingTogether => UserAction::SingTogether,
            UserActionKind::FreeDiveTogether => UserAction::FreeDiveTogether,
            UserActionKind::CommitCrimeTogether => UserAction::CommitCrimeTogether,
            UserActionKind::FishTogether => UserAction::FishTogether,
            UserActionKind::RideHorseNakedTogether => UserAction::RideHorseNakedTogether,
            UserActionKind::YogaNakedTogether => UserAction::YogaNakedTogether,
            UserActionKind::HikeNakedTogether => UserAction::HikeNakedTogether,
            UserActionKind::HotSpringNakedTogether => UserAction::HotSpringNakedTogether,
            UserActionKind::DanceNakedTogether => {
                let (style, name) = dance(self)?;
                UserAction::DanceNakedTogether { style, name }
            }
            UserActionKind::MassageTogether => UserAction::MassageTogether,
            UserActionKind::MassageNakedTogether => UserAction::MassageNakedTogether,
            UserActionKind::DiscoTogether => UserAction::DiscoTogether,
            UserActionKind::RockClimbTogether => UserAction::RockClimbTogether,
            UserActionKind::MushroomTogether => UserAction::MushroomTogether,
            UserActionKind::SunbatheTogether => UserAction::SunbatheTogether,
            UserActionKind::ViewHouseTogether => UserAction::ViewHouseTogether,
            UserActionKind::HotpotTogether => UserAction::HotpotTogether,
            UserActionKind::HighSpeedRailTogether => UserAction::HighSpeedRailTogether,
            UserActionKind::TreatMeal => UserAction::TreatMeal,
            UserActionKind::TreatMilkTea => UserAction::TreatMilkTea,
            UserActionKind::AskTreatMeal => UserAction::AskTreatMeal,
            UserActionKind::AskTreatMilkTea => UserAction::AskTreatMilkTea,
            UserActionKind::CookTogether => UserAction::CookTogether,
            UserActionKind::SparTogether => UserAction::SparTogether,
            UserActionKind::BuyCarTogether => UserAction::BuyCarTogether,
            UserActionKind::CampTogether => UserAction::CampTogether,
            UserActionKind::BbqTogether => UserAction::BbqTogether,
            UserActionKind::HuntTogether => UserAction::HuntTogether,
            UserActionKind::FarmTogether => UserAction::FarmTogether,
            UserActionKind::CatchFishTogether => UserAction::CatchFishTogether,
            UserActionKind::CatchFishNakedTogether => UserAction::CatchFishNakedTogether,
            UserActionKind::SeafoodTogether => UserAction::SeafoodTogether,
            UserActionKind::InternetCafeTogether => UserAction::InternetCafeTogether,
            UserActionKind::CustomTogether => UserAction::CustomTogether {
                text: free_text(self.text.as_deref(), "text", MAX_ACTION_TEXT_CHARS)?
                    .ok_or("action.text is required for custom_together")?,
            },
            UserActionKind::Challenge => UserAction::Challenge,
            UserActionKind::Bet => UserAction::Bet,
            UserActionKind::PlayMahjong => UserAction::PlayMahjong,
            UserActionKind::PlayPoker => UserAction::PlayPoker,
            UserActionKind::ChallengeCooking => UserAction::ChallengeCooking,
            UserActionKind::Custom => UserAction::Custom {
                text: free_text(self.text.as_deref(), "text", MAX_ACTION_TEXT_CHARS)?
                    .ok_or("action.text is required for custom")?,
            },
            UserActionKind::Tip => {
                let amount_usd = self
                    .amount_usd
                    .ok_or("action.amount_usd is required for tip")?;
                if !amount_usd.is_finite() || amount_usd <= 0.0 || amount_usd > MAX_TIP_USD {
                    return Err(format!(
                        "action.amount_usd must be a finite value in (0, {MAX_TIP_USD}]"
                    ));
                }
                UserAction::Tip { amount_usd }
            }
            UserActionKind::Gift => UserAction::Gift {
                kind: self
                    .item_kind
                    .ok_or("action.kind is required for gift")?
                    .into(),
                name: item_name(
                    self.name
                        .as_deref()
                        .ok_or("action.name is required for gift")?,
                    "action.name",
                )?,
            },
            UserActionKind::Date => UserAction::Date {
                duration: self
                    .duration
                    .ok_or("action.duration is required for date")?
                    .into(),
                place: free_text(self.place.as_deref(), "place", MAX_DATE_PLACE_CHARS)?
                    .ok_or("action.place is required for date")?,
                content: free_text(self.content.as_deref(), "content", MAX_DATE_CONTENT_CHARS)?
                    .ok_or("action.content is required for date")?,
            },
        };
        if self.fkk.is_some()
            && action.together_kind().is_none()
            && !matches!(action, UserAction::AskWear { .. })
        {
            return Err("action.fkk is only for together actions and ask_wear".into());
        }
        Ok(action)
    }
}

/// The persona's response to an action, as history reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionResponseDto {
    Accept,
    Refuse,
}

/// A user row's action as the history routes return it: the action fields as
/// sent (a `sex_together`'s act and custom clothing always as base64), plus
/// the decided `response` once the turn has taken effect.
#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub struct UserActionView {
    #[serde(flatten)]
    pub action: UserActionDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<ActionResponseDto>,
}

impl UserActionView {
    /// Parse a stored `metadata.action`; what does not parse is dropped rather
    /// than failing the history page. A `sex_together`'s act and custom
    /// clothing are stored in plain text and read back as base64 only (spec
    /// 2026-11-27-passion-group-design.md §5.3). A stored `ask_for_dance`, no
    /// longer an action type, reads back as `dance_together` (spec
    /// 2026-11-28-dance-massage-and-passion-actions-design.md §4.1), and a
    /// stored naked swim, ski or surf as the clothed one (spec 2026-12-28-
    /// together-events-as-a-cooldown-design.md §8).
    pub(crate) fn from_metadata_action(raw: &serde_json::Value) -> Option<Self> {
        use base64::Engine as _;
        let b64 = |t: &str| base64::engine::general_purpose::STANDARD.encode(t.as_bytes());
        let mut raw = raw.clone();
        let now = match raw.get("type").and_then(|t| t.as_str()) {
            Some("ask_for_dance") => Some("dance_together"),
            Some("skinny_dip_together") => Some("swim_together"),
            Some("ski_naked_together") => Some("ski_together"),
            Some("surf_naked_together") => Some("surf_together"),
            _ => None,
        };
        if let Some(now) = now {
            raw["type"] = serde_json::json!(now);
        }
        if raw.get("type").and_then(|t| t.as_str()) == Some("sex_together") {
            if let Some(name) = raw.as_object_mut().and_then(|o| o.remove("name")) {
                raw["name_base64"] = serde_json::json!(b64(name.as_str().unwrap_or("")));
            }
            for side in ["active", "passive"] {
                let slot = raw.pointer_mut(&format!("/remain_clothing/{side}"));
                if let Some(slot) = slot {
                    if let Some(t) = slot.get("custom").and_then(|t| t.as_str()) {
                        *slot = serde_json::json!({ "custom_base64": b64(t) });
                    }
                }
            }
        }
        serde_json::from_value(raw).ok()
    }
}

/// The user's gender as a chat request states it. Only the image composer
/// reads it (spec 2026-11-24-focused-tone-four-together-actions-and-user-
/// gender-design.md §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserGender {
    Male,
    Female,
}

impl UserGender {
    /// `"male"` / `"female"` exactly; anything else, a non-string included,
    /// is `None`.
    pub(crate) fn read(raw: Option<&serde_json::Value>) -> Option<Self> {
        match raw?.as_str()? {
            "male" => Some(Self::Male),
            "female" => Some(Self::Female),
            _ => None,
        }
    }

    /// The word the composer's `[对方]` section carries.
    pub(crate) fn zh(self) -> &'static str {
        match self {
            Self::Male => "男性",
            Self::Female => "女性",
        }
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct StreamSendRequest {
    pub content: String,
    pub client_msg_id: String,
    #[serde(default)]
    pub prompt_traits: Option<Vec<PromptTraitDto>>,
    #[serde(default)]
    pub audit: Option<LlmAuditDto>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub memory_scope: Option<MemoryScope>,
    #[serde(default)]
    pub affinity_scope: Option<AffinityScopeDto>,
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub image: Option<ImageReplyParams>,
    /// Optional id of a `chat_messages` row in this session that this turn
    /// quotes. When it resolves, the quoted line is rendered into the prompt's
    /// `[quote]` block; when present but unresolvable the turn runs without one
    /// (recorded in metadata). History is never truncated either way.
    #[serde(default)]
    pub reply_to_message_id: Option<Uuid>,
    /// The user's IANA timezone. The `[now]` persona clock falls back to it
    /// when the persona has none, and it dates the user-side holiday line.
    /// Unparseable ⇒ treated as absent; the turn proceeds.
    #[serde(default)]
    pub user_timezone: Option<String>,
    /// ISO 3166-1 alpha-2 country, as the client received it. Absent ⇒ derived
    /// from `user_timezone`; unknown ⇒ no public holidays.
    #[serde(default)]
    pub user_country: Option<String>,
    /// ISO 3166-2 subdivision without the country prefix (`CA`, `ENG`). Read
    /// only beside `user_country`; unknown ⇒ national holidays.
    #[serde(default)]
    pub user_region: Option<String>,
    /// The language the user reads, as a BCP 47 tag (`zh-Hant`, `pt-BR`), for
    /// what the World system writes them. Absent ⇒ read off their messages;
    /// not shaped like a tag ⇒ treated as absent. The chat prompt does not
    /// read it.
    #[serde(default)]
    pub user_language: Option<String>,
    /// The user's gender, `male` or `female`. Read by the image composer alone,
    /// and only for a picture of something she does with the user; any other
    /// value reads as absent. Takes no part in any judgment or gate.
    #[serde(default)]
    #[schema(value_type = Option<String>, example = "male")]
    pub user_gender: Option<serde_json::Value>,
    /// Optional action this turn carries besides the text (see
    /// [`UserActionDto`]). With an action, `content` may be empty.
    #[serde(default)]
    pub action: Option<UserActionDto>,
    /// The outfit the persona wears this turn, typically one of her wardrobe
    /// entries (`GET /v2/comp/instance/{instance_id}/items`); not checked
    /// against it. 1–64 chars after trim; blank reads as absent. Absent ⇒ the
    /// judge picks from the wardrobe. Refused (422) together with an
    /// `ask_wear` action.
    #[serde(default)]
    #[schema(max_length = 64)]
    pub outfit: Option<String>,
    /// Lets this turn's reply search the web; the model decides whether the
    /// message needs it. Default `false`. Read on a 1:1 text turn, where the
    /// deployment has a search configured for the serving endpoint; ignored
    /// anywhere else, a BYOK reply included. The pages found come as a
    /// `sources` frame and as `sources` on the history entry.
    #[serde(default)]
    pub web_search: bool,
    /// Bring-your-own-key configuration for this turn's reply (spec
    /// 2026-10-08-byok-chat). Honoured only with the deployment's
    /// `X-Byok-Caller-Secret` header; refused on the async route.
    #[serde(default)]
    pub byok: Option<crate::byok::ByokRequest>,
    /// Sealed eros-character v1 card (docs/byoc.md). Required on a BYOC
    /// instance and refused on any other; honoured only with the deployment's
    /// `X-Byoc-Caller-Secret` header. The async route refuses it.
    #[serde(default)]
    pub character: Option<String>,
}

/// Pre-stream error body per spec §1.3. Schema-only struct for utoipa;
/// runtime renders the same shape via StreamPreError.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct StreamPreErrorBody {
    pub code: String,
    pub message: String,
    pub user_message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_user_message_id: Option<String>,
}

/// True when `url` is an absolute http(s) URL with a non-empty host, no
/// whitespace anywhere, and within the length cap. Dependency-free: we never
/// dereference the URL (it is forwarded to the vision model), so we only require
/// a plausible, whitespace-free absolute URL — not full RFC-3986 parsing.
pub(crate) fn image_url_is_valid(url: &str) -> bool {
    if url.is_empty() || url.len() > MAX_IMAGE_URL_LEN {
        return false;
    }
    // A URL never contains whitespace — reject it anywhere (host, path, query),
    // not just the host segment.
    if url.chars().any(char::is_whitespace) {
        return false;
    }
    let rest = match url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        Some(r) => r,
        None => return false,
    };
    // Require a non-empty host (reject "https://").
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty()
}

pub(crate) fn validate_payload(req: &StreamSendRequest) -> Result<(), AppError> {
    // Content may be empty only when an image_url or an action is attached.
    // A forced image turn gets no exemption: the composer's strongest input is
    // the user's message (spec 2026-08-03 §2.3).
    if req.content.is_empty() && req.image_url.is_none() && req.action.is_none() {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message: "content must not be empty".into(),
            user_message: "请输入一条消息".into(),
            original_user_message_id: None,
        }));
    }
    if let Some(action) = req.action.as_ref() {
        if let Err(message) = action.to_core() {
            return Err(AppError::StreamPre(StreamPreError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "unprocessable",
                message,
                user_message: "动作无效".into(),
                original_user_message_id: None,
            }));
        }
    }
    if let Err(message) = validated_outfit(req.outfit.as_deref()) {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message,
            user_message: "穿着无效".into(),
            original_user_message_id: None,
        }));
    }
    // An `ask_wear` dresses her by itself; a named outfit would be a second
    // dresser. A blank outfit reads as absent (spec 2026-12-01-ask-wear-
    // design.md §6).
    // An `ask_wear_accessory` keeps what she wears (spec 2026-12-11-ask-wear-
    // accessory-four-worlds-removed-and-card-v1-7-1-design.md §4.1).
    let dresses = match req.action.as_ref().map(|a| a.kind) {
        Some(UserActionKind::AskWear) => Some("ask_wear"),
        Some(UserActionKind::AskWearAccessory) => Some("ask_wear_accessory"),
        _ => None,
    };
    if let Some(kind) =
        dresses.filter(|_| matches!(validated_outfit(req.outfit.as_deref()), Ok(Some(_))))
    {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message: format!("action {kind} takes no outfit"),
            user_message: "动作无效".into(),
            original_user_message_id: None,
        }));
    }
    validate_send_basics(&req.content, &req.client_msg_id, req.tier.as_deref())?;
    if let Some(url) = req.image_url.as_deref() {
        if !image_url_is_valid(url) {
            return Err(AppError::StreamPre(StreamPreError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "unprocessable",
                message: format!("image_url must be an absolute http(s) URL with a host and <= {MAX_IMAGE_URL_LEN} chars"),
                user_message: "图片链接无效".into(),
                original_user_message_id: None,
            }));
        }
    }
    validate_image_params(req.image.as_ref())
}

/// The checks every chat-shaped send body shares: the content cap, the
/// `client_msg_id` shape and `tier`.
pub(crate) fn validate_send_basics(
    content: &str,
    client_msg_id: &str,
    tier: Option<&str>,
) -> Result<(), AppError> {
    if content.chars().count() > MAX_CONTENT_CHARS {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message: format!("content exceeds {MAX_CONTENT_CHARS} chars"),
            user_message: "消息过长，请缩短后重试".into(),
            original_user_message_id: None,
        }));
    }
    let id_len = client_msg_id.len();
    if !(MIN_CLIENT_MSG_ID_LEN..=MAX_CLIENT_MSG_ID_LEN).contains(&id_len) {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid_payload",
            message: format!(
                "client_msg_id must be {MIN_CLIENT_MSG_ID_LEN}..={MAX_CLIENT_MSG_ID_LEN} chars"
            ),
            user_message: "请求无效".into(),
            original_user_message_id: None,
        }));
    }
    if client_msg_id
        .chars()
        .any(|c| c.is_whitespace() || !c.is_ascii() || !c.is_ascii_graphic())
    {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid_payload",
            message: "client_msg_id must be ASCII printable, no whitespace".into(),
            user_message: "请求无效".into(),
            original_user_message_id: None,
        }));
    }
    validate_tier(tier)
}

/// The longest `style_text`, in characters.
const MAX_STYLE_TEXT_CHARS: usize = 300;

/// `style_text` as a composer reads it: on one line, so that it cannot open a
/// section of its own there, and `None` when blank.
pub(crate) fn folded_style_text(text: Option<&str>) -> Option<String> {
    let folded = text?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!folded.is_empty()).then_some(folded)
}

/// The preset of a finished prompt and the composer's `[风格]` slot, from a
/// request's `style` and `style_text`. The user's own words fill the slot and
/// leave the preset out.
pub(crate) fn preset_and_style_slot(
    style: Option<StyleKey>,
    style_text: Option<&str>,
) -> (Option<StyleKey>, String) {
    let key = style.unwrap_or_default();
    match folded_style_text(style_text) {
        Some(text) => (None, text),
        None => {
            let slot = serde_json::to_value(key)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_else(|| "realistic".to_string());
            (Some(key), slot)
        }
    }
}

/// `style_text` is at most [`MAX_STYLE_TEXT_CHARS`] once folded.
pub(crate) fn validate_style_text(text: Option<&str>) -> Result<(), AppError> {
    if folded_style_text(text).is_some_and(|t| t.chars().count() > MAX_STYLE_TEXT_CHARS) {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message: format!("style_text exceeds {MAX_STYLE_TEXT_CHARS} chars"),
            user_message: "风格描述过长，请缩短后重试".into(),
            original_user_message_id: None,
        }));
    }
    Ok(())
}

/// The `image` block's shape: a supported aspect ratio when one is given, and
/// a `style_text` within its length.
pub(crate) fn validate_image_params(image: Option<&ImageReplyParams>) -> Result<(), AppError> {
    if let Some(img) = image {
        validate_style_text(img.style_text.as_deref())?;
        if let Some(ar) = img.aspect_ratio.as_deref() {
            if !aspect_ratio_supported(ar) {
                return Err(AppError::StreamPre(StreamPreError {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    code: "unprocessable",
                    message: "unsupported aspect_ratio".into(),
                    user_message: "不支持的画幅比例".into(),
                    original_user_message_id: None,
                }));
            }
        }
    }
    Ok(())
}

/// `tier` shape shared by every chat-shaped body.
pub(crate) fn validate_tier(tier: Option<&str>) -> Result<(), AppError> {
    if let Some(tier) = tier {
        let ok = (1..=MAX_TIER_LEN).contains(&tier.len())
            && tier
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'));
        if !ok {
            return Err(AppError::StreamPre(StreamPreError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid_payload",
                message: format!("tier must match [a-z0-9_]{{1,{MAX_TIER_LEN}}}"),
                user_message: "请求无效".into(),
                original_user_message_id: None,
            }));
        }
    }
    Ok(())
}

/// The aspect-ratio allow-list shared by the chat stream and the persona
/// compose endpoint.
pub(crate) fn aspect_ratio_supported(ar: &str) -> bool {
    matches!(ar, "1:1" | "3:4" | "4:3" | "9:16" | "16:9")
}

/// `image.force` demands the composer (spec 2026-08-03 §2.3): with no
/// `[tasks.chat_image_prompt_compose]` nothing can write the prompt, so the
/// request is refused pre-stream instead of degrading to a generic portrait.
/// Separate from `validate_payload`, which stays pure/config-free.
pub(crate) fn validate_image_capability(
    req: &StreamSendRequest,
    model_config: &eros_engine_llm::model_config::ModelConfig,
) -> Result<(), AppError> {
    if req.image.as_ref().is_some_and(|i| i.force)
        && !model_config.has_task("chat_image_prompt_compose")
    {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "unprocessable",
            message: "image.force requires [tasks.chat_image_prompt_compose] to be configured"
                .into(),
            user_message: "该服务未启用图片回复".into(),
            original_user_message_id: None,
        }));
    }
    Ok(())
}

/// Session-load / ownership / text-channel / instance_id pre-flight shared by
/// every text-session route. It reads the session only; whether the instance
/// behind it exists is up to the caller.
pub(crate) async fn resolve_text_session(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
) -> Result<(ChatSession, Uuid), AppError> {
    resolve_session(state, session_id, user_id, false).await
}

/// [`resolve_text_session`] for the send routes, which also take a date's
/// sub-session (`channel = 'activity'`); whether it may be sent to is
/// [`crate::pipeline::activity::admit_send`]'s to say.
pub(crate) async fn resolve_send_session(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
) -> Result<(ChatSession, Uuid), AppError> {
    resolve_session(state, session_id, user_id, true).await
}

async fn resolve_session(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    admit_activity: bool,
) -> Result<(ChatSession, Uuid), AppError> {
    let chat_repo = ChatRepo { pool: &state.pool };
    let session = chat_repo.get_session(session_id).await?.ok_or_else(|| {
        AppError::StreamPre(StreamPreError {
            status: StatusCode::NOT_FOUND,
            code: "session_not_found",
            message: "session not found".into(),
            user_message: "会话不存在".into(),
            original_user_message_id: None,
        })
    })?;
    if session.user_id != user_id {
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::FORBIDDEN,
            code: "session_forbidden",
            message: "session not owned by JWT user".into(),
            user_message: "无权访问该会话".into(),
            original_user_message_id: None,
        }));
    }
    // Channel-scoped, mirroring the voice endpoint's own gate: this handler
    // writes text-channel rows, so it must not operate on a voice session.
    // Without this, a text turn lands in a voice conversation's history and
    // the two channels interleave in a single transcript — and it is what let
    // a text `client_msg_id` collide with the voice barge-in lookups
    // (2026-08-11-voice-barge-in-interrupt-design.md). Those lookups now filter
    // `channel = 'voice'` themselves, so this is defence in depth on the
    // writing side rather than the only guard.
    let admitted = session.channel == "text" || (admit_activity && session.channel == "activity");
    if !admitted {
        let user_message = match session.channel.as_str() {
            "voice" => "该会话是语音会话",
            "group" => "该会话是群聊",
            _ => "会话类型不匹配",
        };
        return Err(AppError::StreamPre(StreamPreError {
            status: StatusCode::CONFLICT,
            code: "wrong_channel",
            message: format!("session is a {}-channel session", session.channel),
            user_message: user_message.into(),
            original_user_message_id: None,
        }));
    }
    let instance_id = session.instance_id.ok_or_else(|| {
        AppError::StreamPre(StreamPreError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal",
            message: "session has no instance_id".into(),
            user_message: "服务出现问题，请稍后再试".into(),
            original_user_message_id: None,
        })
    })?;
    Ok((session, instance_id))
}

/// [`resolve_text_session`] plus the session's persona, for routes that serve
/// a genome instance only. A BYOC instance is refused with
/// `byoc_unsupported` naming `route`; an instance that no longer exists or is
/// inactive is a 404. The loaded persona is handed to the caller so its turn
/// does not load it again.
pub(crate) async fn resolve_text_turn(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    route: &'static str,
) -> Result<(ChatSession, CompanionPersona, Uuid), AppError> {
    resolve_turn(state, session_id, user_id, route, false).await
}

/// [`resolve_text_turn`] for the send routes, which also take a date's
/// sub-session; see [`resolve_send_session`].
pub(crate) async fn resolve_send_turn(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    route: &'static str,
) -> Result<(ChatSession, CompanionPersona, Uuid), AppError> {
    resolve_turn(state, session_id, user_id, route, true).await
}

async fn resolve_turn(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    route: &'static str,
    admit_activity: bool,
) -> Result<(ChatSession, CompanionPersona, Uuid), AppError> {
    let (session, instance_id) =
        resolve_session(state, session_id, user_id, admit_activity).await?;
    match crate::byoc::load_instance(state, instance_id).await? {
        Some(LoadedInstance::Genome(persona)) => Ok((session, persona, instance_id)),
        Some(LoadedInstance::Byoc(_)) => Err(crate::byoc::unsupported(route)),
        None => Err(AppError::NotFound("instance not found".into())),
    }
}

/// Resolve the caller's `reply_to_message_id` into the message it quotes. A
/// present-but-unresolvable id does not fail the request and does not touch
/// history — the turn simply runs without a `[quote]` block, and
/// `build_user_row_metadata` records `reply_to_error` on the persisted row.
pub(crate) async fn resolve_quote(
    chat_repo: &ChatRepo<'_>,
    session_id: Uuid,
    reply_to: Option<Uuid>,
) -> Result<Option<QuotedMessage>, AppError> {
    let Some(id) = reply_to else {
        return Ok(None);
    };
    Ok(chat_repo
        .message_by_id_in_session(session_id, id)
        .await?
        .map(|m| QuotedMessage {
            message_id: m.id,
            // Model-facing text, not raw content: a quoted image turn reads as
            // its `[你的照片：…]` marker instead of an empty line.
            content: crate::pipeline::handlers::model_facing_assistant_text(&m, false),
            role: m.role,
            sent_at: m.sent_at,
            trigger: None,
        }))
}

/// Under `no_contraception` a `sex_together` is taken in as one with
/// protection (spec
/// 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
/// §5.6): the field is cleared before the action is stored or queued.
pub(crate) fn take_action_in(action: &mut Option<UserActionDto>, persona: &CompanionPersona) {
    let Some(action) = action else { return };
    if matches!(action.kind, UserActionKind::SexTogether)
        && crate::prompt::persona_traits(persona)
            .setting
            .contains(eros_engine_core::events::Setting::NoContraception)
    {
        action.protection = None;
    }
}

// Build metadata: conditionally include tier and image_url.
// tier is omitted entirely (not written as null) when absent — keeps JSONB shape sparse.
pub(crate) fn build_user_row_metadata(
    req: &StreamSendRequest,
    quote: Option<&QuotedMessage>,
) -> Option<serde_json::Value> {
    let mut meta_map = serde_json::Map::new();
    if let Some(t) = req.tier.as_deref() {
        meta_map.insert("tier".into(), serde_json::json!(t));
    }
    if let Some(url) = req.image_url.as_deref() {
        meta_map.insert("image_url".into(), serde_json::json!(url));
    }
    // The validated action, in the engine's own shape (spec 2026-10-05 §3.3);
    // the decided `response` is written into it once the PDE finalises.
    if let Some(dto) = req.action.as_ref() {
        if let Ok(a) = dto.to_core() {
            meta_map.insert(
                "action".into(),
                eros_engine_core::types::stored_action(&a, dto.fkk()),
            );
        }
    }
    // What the caller named for her to wear (spec 2026-10-12 §6.2).
    if let Ok(Some(o)) = validated_outfit(req.outfit.as_deref()) {
        meta_map.insert("outfit".into(), serde_json::json!(o));
    }
    // Pre-validation, pre-resolve raw snapshot of what the frontend sent.
    // The `_raw` suffix distinguishes these from the post-resolve `memory_scope`
    // / `affinity_scope` / `prompt_traits` written on the matching assistant row.
    // An operator diffing the two can spot allow-list misconfiguration or
    // frontend/backend shape drift.
    if let Some(ms) = req.memory_scope.as_ref() {
        meta_map.insert(
            "memory_scope_raw".into(),
            serde_json::to_value(ms).expect("MemoryScope serializes"),
        );
    }
    if let Some(asd) = req.affinity_scope.as_ref() {
        meta_map.insert(
            "affinity_scope_raw".into(),
            serde_json::to_value(asd).expect("AffinityScopeDto serializes"),
        );
    }
    if let Some(pt) = req.prompt_traits.as_ref() {
        // PromptTraitDto does not derive Serialize (lives in companion.rs).
        // Hand-build the JSON shape — `{tag, text}` per element — so an empty
        // input vec round-trips as `[]` (not omitted).
        let arr: Vec<serde_json::Value> = pt
            .iter()
            .map(|t| serde_json::json!({"tag": t.tag, "text": t.text}))
            .collect();
        meta_map.insert("prompt_traits_raw".into(), serde_json::Value::Array(arr));
    }
    crate::holiday::record_raw(
        &mut meta_map,
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );
    crate::user_voice::record_language(&mut meta_map, req.user_language.as_deref());
    // A quote that resolved is the anchor the history routes hand back; one the
    // caller asked for but we could not find leaves an audit-only error marker.
    match (quote, req.reply_to_message_id) {
        (Some(q), _) => {
            meta_map.insert(
                "reply_to_message_id".into(),
                serde_json::json!(q.message_id),
            );
        }
        (None, Some(_)) => {
            meta_map.insert("reply_to_error".into(), serde_json::json!("not_found"));
        }
        (None, None) => {}
    }
    if meta_map.is_empty() {
        None
    } else {
        Some(serde_json::Value::Object(meta_map))
    }
}

#[utoipa::path(
    post,
    path = "/comp/chat/{session_id}/message/stream",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id"),
        ("X-Byok-Caller-Secret" = Option<String>, Header,
            description = "The deployment's BYOK_CALLER_SECRET; required when the body carries `byok`"),
        ("X-Byoc-Caller-Secret" = Option<String>, Header,
            description = "The deployment's BYOC_CALLER_SECRET; required when the body carries `character`"),
    ),
    request_body = StreamSendRequest,
    responses(
        (status = 200, description = "SSE event stream (text/event-stream). The `meta` frame's \
            `action_type` is one of `reply` | `ghost` | `reply_image` | `reply_text_image` | \
            `product_qa`. \
            Note the asymmetry: a plain-text `reply_text` turn is reported as `reply` (there is no \
            `reply_text` on the wire), while the text+image variant keeps its full \
            `reply_text_image` name. `product_qa` is sent only when a turn answered \
            before v3.4 is replayed: an out-of-character product answer, excluded from \
            companion context. Clients must tolerate \
            unknown `action_type` values. The `final` frame of a turn whose date invitation \
            she accepted carries `activity` (`id`, `sub_session_id`, `duration`, `place`, \
            `content`, `status`, `started_at`, `ends_at`): the date it opened, whose turns are \
            sent to `sub_session_id`. It is absent on every other turn.",
            content_type = "text/event-stream"),
        (status = 400, body = StreamPreErrorBody),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, body = StreamPreErrorBody),
        (status = 404, body = StreamPreErrorBody),
        (status = 409, body = StreamPreErrorBody),
        (status = 422, body = StreamPreErrorBody),
        (status = 429, body = StreamPreErrorBody),
    ),
    security(("bearer" = []))
)]
pub async fn send_message_stream(
    State(state): State<AppState>,
    Path(session_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    headers: axum::http::HeaderMap,
    Json(req): Json<StreamSendRequest>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, AppError> {
    // A card is accepted only from the deployment's own server, checked
    // before anything else (spec 2026-10-16-byoc §4).
    if req.character.is_some() {
        crate::byoc::admit(&state.config.keys(crate::state::Gate::Byoc), &headers)?;
    }
    // Validate payload first — before any DB call — so 422/400 never waste a roundtrip.
    validate_payload(&req)?;
    validate_image_capability(&req, &state.model_config)?;
    let prompt_traits = validate_prompt_traits(req.prompt_traits.as_deref().unwrap_or(&[]))
        .map_err(|e| {
            AppError::StreamPre(StreamPreError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid_payload",
                message: e.to_string(),
                user_message: "请求无效".into(),
                original_user_message_id: None,
            })
        })?;
    let audit = validate_llm_audit(req.audit.clone()).map_err(|e| {
        AppError::StreamPre(StreamPreError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid_payload",
            message: e.to_string(),
            user_message: "请求无效".into(),
            original_user_message_id: None,
        })
    })?;

    // BYOK admission (403) and validation (400) run before any row is
    // written (spec 2026-10-08 §4.2, §5).
    let byok = match req.byok.as_ref() {
        None => None,
        Some(b) => Some(Arc::new(crate::byok::admit_and_prepare(
            &state, &headers, b, user_id,
        )?)),
    };

    let (session, instance_id) = resolve_send_session(&state, session_id, user_id).await?;
    // The turn's persona: the genome's, or a BYOC instance's opened from the
    // request's card, before any row is written (spec 2026-10-16-byoc §6.2).
    // It travels in memory into the drive task and is never stored.
    let loaded = crate::byoc::load_instance(&state, instance_id)
        .await?
        .ok_or_else(|| AppError::NotFound("instance not found".into()))?;
    let byoc = matches!(loaded, LoadedInstance::Byoc(_));
    let persona = loaded.into_persona(req.character.as_deref())?;
    // Before anything reads the action: admission, the stored row, the queue.
    let mut req = req;
    take_action_in(&mut req.action, &persona);
    // Who may send now (spec 2026-11-12-activity-sub-session-design.md §4.2,
    // §5.3, §6.1): a failure writes nothing, and an ended date is settled
    // before this turn does anything else.
    crate::pipeline::activity::admit_send(
        &state,
        &session,
        instance_id,
        &req.client_msg_id,
        req.action.as_ref().and_then(|a| a.to_core().ok()).as_ref(),
        byoc,
        chrono::Utc::now(),
    )
    .await?;
    let chat_repo = ChatRepo { pool: &state.pool };
    // Acquire a stream slot. `StreamSlotGuard` is now `'static` (holds Arc),
    // so it can be moved into the SSE body below.
    let guard = state
        .stream_slots
        .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
        .ok_or_else(|| {
            AppError::StreamPre(StreamPreError {
                status: StatusCode::TOO_MANY_REQUESTS,
                code: "rate_limited",
                message: format!("per-user stream cap reached ({CONCURRENT_STREAMS_PER_USER})"),
                user_message: "请求过多，请稍后再试".into(),
                original_user_message_id: None,
            })
        })?;
    // Held here as an Option: the Claimed arm below moves it into the
    // detached drive task (spec §8 — the cap bounds generations, not
    // connections), so the SSE body's own guard slot is `None` on that path
    // and `Some` only on Replay, where the body is still the sole owner.
    let mut guard = Some(guard);

    // Resolve the quoted message BEFORE the upsert so the outcome can be
    // recorded in the new row's metadata. A present-but-unresolvable id does not
    // fail the request — the turn just runs without a [quote] block.
    let quote = resolve_quote(&chat_repo, session_id, req.reply_to_message_id).await?;

    let persisted_metadata = build_user_row_metadata(&req, quote.as_ref());
    let user_gender = UserGender::read(req.user_gender.as_ref());
    let params_value = serde_json::to_value(crate::routes::companion_async::QueuedTurnParams {
        tier: req.tier.clone(),
        memory_scope: req.memory_scope,
        affinity_scope: req.affinity_scope.clone(),
        prompt_traits: req.prompt_traits.clone(),
        audit: req.audit.clone(),
        image_url: req.image_url.clone(),
        image: req.image.clone(),
        reply_to_message_id: req.reply_to_message_id,
        user_timezone: crate::holiday::bounded_raw(req.user_timezone.as_deref()),
        user_country: crate::holiday::bounded_raw(req.user_country.as_deref()),
        user_region: crate::holiday::bounded_raw(req.user_region.as_deref()),
        user_gender,
        action: req.action.clone(),
        outfit: validated_outfit(req.outfit.as_deref()).ok().flatten(),
        byok: req.byok.as_ref().map(|b| crate::byok::QueuedByok {
            fallback_to_platform: b.fallback_to_platform,
        }),
        web_search: req.web_search,
    })
    .expect("QueuedTurnParams serializes");
    let queue_repo = ChatQueueRepo { pool: &state.pool };
    let outcome = queue_repo
        .enqueue_user_message_claimed(
            session_id,
            &req.content,
            &req.client_msg_id,
            "user",
            persisted_metadata.as_ref(),
            user_id,
            &params_value,
        )
        .await?;
    // Resolve the proto stream. Replay returns early with a boxed stream;
    // Claimed drives the turn on a detached task and taps its frames.
    // Boxing erases the concrete type so both branches can feed the same
    // SSE wrapper.
    let proto: std::pin::Pin<Box<dyn futures_util::Stream<Item = ProtocolFrame> + Send>> =
        match outcome {
            ClaimedEnqueueOutcome::Claimed {
                user_message_id,
                queue_id,
            } => {
                let memory_scope = req.memory_scope.unwrap_or_default();
                let affinity_scope = req
                    .affinity_scope
                    .as_ref()
                    .map(AffinityScopeDto::resolve)
                    .unwrap_or_default();
                let user_msg = PersistedUserMessage {
                    user_message_id,
                    session_id,
                    user_id,
                    instance_id,
                    content: req.content.clone(),
                    prompt_traits: prompt_traits.clone(),
                    audit: audit.clone(),
                    tier: req.tier.clone(),
                    memory_scope,
                    affinity_scope,
                    image_url: req.image_url.clone(),
                    image: req.image.clone(),
                    quote: quote.clone(),
                    user_locale: crate::holiday::UserLocale::resolve(
                        req.user_timezone.as_deref(),
                        req.user_country.as_deref(),
                        req.user_region.as_deref(),
                    ),
                    user_gender,
                    action: req.action.as_ref().and_then(|a| a.to_core().ok()),
                    outfit: validated_outfit(req.outfit.as_deref()).ok().flatten(),
                    fkk: req.action.as_ref().is_some_and(UserActionDto::fkk),
                    web_search: req.web_search,
                };
                let turn = ClaimedTurn {
                    queue_id,
                    session_id,
                    user_message_id,
                    user_id,
                    attempts: 1,
                    params: Some(params_value),
                    lines: Vec::new(),
                };
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ProtocolFrame>();
                // The detached task owns the generation (spec §3): the SSE
                // body below is only a tap, so a client disconnect never
                // cancels the drive. The task also owns the StreamSlotGuard
                // (spec §8: the cap bounds generations, not connections) and
                // settles TerminalOnFailure (spec §6: no background retry).
                let drive_state = state.clone();
                let guard = guard.take();
                tokio::spawn(async move {
                    let _guard = guard;
                    // Held only until the timeout arm below has a chance to
                    // use it — see the explicit `drop` right after this
                    // `match`. Without this clone, the timeout arm would have
                    // nothing to send through: `tx` itself is moved into
                    // `drive_to_exhaustion` and dropped with that future the
                    // instant the timeout fires, which would end the SSE body
                    // on bare EOF, indistinguishable from success, even
                    // though a `system_error` row lands in history.
                    let timeout_tx = tx.clone();
                    let outcome = match tokio::time::timeout(
                        drive_state.config.chat_queue.generation_timeout,
                        crate::pipeline::chat_queue::drive_to_exhaustion(
                            Arc::new(drive_state.clone()),
                            user_msg,
                            Some(persona),
                            Some(tx),
                            byok,
                        ),
                    )
                    .await
                    {
                        Ok(o) => o,
                        Err(_) => {
                            let _ = timeout_tx.send(ProtocolFrame::Error {
                                code: StreamErrorCode::GenerationTimeout,
                                retryable: true,
                                message: "generation timeout".into(),
                                user_message: "生成超时，请稍后再试".into(),
                                upstream_status: None,
                                provider_code: None,
                            });
                            crate::pipeline::chat_queue::TurnOutcome::Failure(
                                "generation timeout".into(),
                            )
                        }
                    };
                    // `UnboundedSender::send` enqueues synchronously, so the
                    // timeout arm's Error frame (if any) is already buffered
                    // by this point — dropping the clone here, rather than
                    // holding it to the end of the task, restores the
                    // success-path behavior the tests document: the SSE body
                    // closes the instant the drive future returns, not after
                    // `settle_turn`'s DB write and `notify_one`.
                    drop(timeout_tx);
                    crate::pipeline::chat_queue::settle_turn(
                        &drive_state,
                        &turn,
                        outcome,
                        crate::pipeline::chat_queue::SettleMode::TerminalOnFailure,
                    )
                    .await;
                    // Queued async turns on this session become claimable now.
                    drive_state.chat_queue_notify.notify_one();
                });
                Box::pin(async_stream::stream! {
                    while let Some(frame) = rx.recv().await {
                        yield frame;
                    }
                })
            }
            ClaimedEnqueueOutcome::DuplicateInProgress { user_message_id } => {
                return Err(AppError::StreamPre(StreamPreError {
                    status: StatusCode::CONFLICT,
                    code: "duplicate_in_progress",
                    message: "same (session_id, client_msg_id) is still generating".into(),
                    user_message: "上一条消息正在处理中，请稍候".into(),
                    original_user_message_id: Some(user_message_id),
                }));
            }
            ClaimedEnqueueOutcome::DuplicateFailed { user_message_id } => {
                return Err(AppError::StreamPre(StreamPreError {
                    status: StatusCode::CONFLICT,
                    code: "duplicate_failed",
                    message: "same (session_id, client_msg_id) terminally failed; \
                              a same-id retry can never succeed"
                        .into(),
                    user_message: "这条消息发送失败，请重新发送".into(),
                    original_user_message_id: Some(user_message_id),
                }));
            }
            ClaimedEnqueueOutcome::Replay {
                user_message_id,
                ghost,
                assistant_chain,
            } => {
                let state_arc = Arc::new(state.clone());
                // An action turn replays its decided response ahead of the
                // reply, as the live stream sent it (spec 2026-10-05 §3.4),
                // then the turn's lingering state and its needs, recomputed
                // from the rows (spec 2026-10-12-given-item-lingering-effects-
                // design.md §9.1).
                let row = chat_repo
                    .message_by_id_in_session(session_id, user_message_id)
                    .await
                    .ok()
                    .flatten();
                let action_frame = row.as_ref().and_then(|m| {
                    crate::pipeline::stream::action_response_frame(
                        user_message_id,
                        m.metadata.as_ref(),
                    )
                });
                // Her levels at this turn, only while the judge is on (it is
                // what stores a state): those the row stored, else her last
                // stored state before the row folded forward to it, and none
                // where no state is stored (spec
                // 2026-12-20-need-system-2-0-design.md §8).
                let needs = if state.model_config.pde_enabled() {
                    use eros_engine_core::needs::{self, Stored};
                    match row
                        .as_ref()
                        .and_then(|m| m.metadata.as_ref())
                        .and_then(|m| m.get("needs"))
                        .and_then(needs::stored)
                        .map(|stored| match stored {
                            Stored::State(state, _) => needs::levels(&state),
                            Stored::Levels(rated) => needs::Levels {
                                needs: rated,
                                feelings: needs::Feelings::default(),
                            },
                        }) {
                        Some(n) => Some(n),
                        None => {
                            match crate::pipeline::handlers::load_bearing(&state.pool, instance_id)
                                .await
                            {
                                Ok((habits, sleeper)) => crate::pipeline::handlers::load_needs(
                                    &state.pool,
                                    instance_id,
                                    Some(user_message_id),
                                    chrono::Utc::now(),
                                    habits,
                                    sleeper,
                                )
                                .await
                                .ok()
                                .flatten(),
                                Err(_) => None,
                            }
                        }
                    }
                } else {
                    None
                };
                // A date's effects are its parent's, as the live turn read them.
                let effects = async {
                    let turn =
                        crate::pipeline::activity::turn_session(&state.pool, session_id).await?;
                    crate::pipeline::handlers::load_effects(
                        &state.pool,
                        turn.relationship,
                        Some(user_message_id),
                    )
                    .await
                }
                .await;
                let body_frame = match effects {
                    Ok(effects) => {
                        crate::pipeline::stream::body_state_frame(user_message_id, &effects, needs)
                    }
                    Err(e) => {
                        tracing::warn!("replay: lingering effects read failed: {e}");
                        None
                    }
                };
                let head: Vec<ProtocolFrame> = action_frame.into_iter().chain(body_frame).collect();
                Box::pin(futures_util::StreamExt::chain(
                    futures_util::stream::iter(head),
                    replay_stream(state_arc, session_id, user_id, ghost, assistant_chain),
                ))
            }
        };

    // Move the StreamSlotGuard into the stream so it is released only when
    // the response body finishes. `StreamSlotGuard` holds `Arc<StreamSlots>`
    // so it satisfies the `'static` bound required by axum's `Sse`.
    let sse = futures_util::StreamExt::map(
        async_stream::stream! {
            let _guard = guard;
            futures_util::pin_mut!(proto);
            while let Some(frame) = futures_util::StreamExt::next(&mut proto).await {
                yield frame;
            }
        },
        |frame: ProtocolFrame| {
            let json =
                serde_json::to_string(&frame).expect("ProtocolFrame serialization is infallible");
            Ok::<_, Infallible>(Event::default().data(json))
        },
    );

    Ok(Sse::new(sse).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(SSE_KEEPALIVE_SECS))
            .text("ping"),
    ))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(send_message_stream))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::companion::testutil::seed_persona_instance;
    use axum::body::{to_bytes, Body};
    use axum::http::{header, Request};
    use axum::Router;
    use jsonwebtoken::{encode, EncodingKey, Header};
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use tower::Service;

    #[test]
    fn user_gender_reads_two_words_and_nothing_else() {
        assert_eq!(
            UserGender::read(Some(&json!("male"))),
            Some(UserGender::Male)
        );
        assert_eq!(
            UserGender::read(Some(&json!("female"))),
            Some(UserGender::Female)
        );
        for raw in [
            json!("Male"),
            json!(" male"),
            json!("other"),
            json!(""),
            json!(1),
            json!(true),
            json!(null),
            json!({"g": "male"}),
        ] {
            assert_eq!(UserGender::read(Some(&raw)), None, "{raw}");
        }
        assert_eq!(UserGender::read(None), None);
        assert_eq!(
            (UserGender::Male.zh(), UserGender::Female.zh()),
            ("男性", "女性")
        );
        assert_eq!(
            serde_json::to_value(UserGender::Female).unwrap(),
            json!("female")
        );
    }

    #[test]
    fn the_send_body_takes_any_user_gender_without_failing() {
        for g in [
            json!("male"),
            json!("other"),
            json!(1),
            json!(true),
            json!(null),
        ] {
            let body = json!({"content": "hi", "client_msg_id": "c1", "user_gender": g});
            let req: StreamSendRequest = serde_json::from_value(body).unwrap();
            // The wire value is kept as sent; reading it is `UserGender::read`'s job.
            assert_eq!(
                UserGender::read(req.user_gender.as_ref()),
                (g == json!("male")).then_some(UserGender::Male),
                "{g}"
            );
        }
        let absent: StreamSendRequest =
            serde_json::from_value(json!({"content": "hi", "client_msg_id": "c1"})).unwrap();
        assert!(absent.user_gender.is_none());

        let req: StreamSendRequest = serde_json::from_value(
            json!({"content": "hi", "client_msg_id": "c1", "user_gender": "male"}),
        )
        .unwrap();
        let meta = build_user_row_metadata(&req, None);
        assert!(
            meta.as_ref().and_then(|m| m.get("user_gender")).is_none(),
            "the gender is not written to the user row: {meta:?}"
        );
    }

    fn req_with_tier(tier: Option<&str>) -> StreamSendRequest {
        StreamSendRequest {
            content: "hi".into(),
            client_msg_id: "01J5555555555555555555555A".into(),
            prompt_traits: None,
            audit: None,
            tier: tier.map(String::from),
            memory_scope: None,
            affinity_scope: None,
            image_url: None,
            image: None,
            reply_to_message_id: None,
            user_timezone: None,
            user_country: None,
            user_region: None,
            user_language: None,
            user_gender: None,
            action: None,
            byok: None,
            outfit: None,
            character: None,
            web_search: false,
        }
    }

    #[test]
    fn validate_payload_rejects_empty_content_without_image_or_action() {
        let mut r = req_with_tier(None);
        r.content = String::new();
        assert!(validate_payload(&r).is_err());
    }

    #[test]
    fn a_stale_tips_amount_usd_is_ignored() {
        let req: StreamSendRequest = serde_json::from_value(json!({
            "content": "",
            "client_msg_id": "01J0000000000000000000000A",
            "tips_amount_usd": 20.0
        }))
        .unwrap();
        assert!(
            validate_payload(&req).is_err(),
            "no tip exemption remains: an empty content is rejected"
        );
        assert!(
            build_user_row_metadata(&req, None).is_none(),
            "nothing of the stale field is stored"
        );
    }

    #[test]
    fn affinity_scope_dto_resolves_named_and_array() {
        let named: AffinityScopeDto = serde_json::from_str("\"chemistry\"").unwrap();
        assert_eq!(named.resolve(), AffinityScope::chemistry());
        let bond: AffinityScopeDto = serde_json::from_str("\"bond\"").unwrap();
        assert_eq!(bond.resolve(), AffinityScope::bond());
        let full: AffinityScopeDto = serde_json::from_str("\"full\"").unwrap();
        assert_eq!(full.resolve(), AffinityScope::full());
        let bac: AffinityScopeDto = serde_json::from_str("\"bond_and_chemistry\"").unwrap();
        assert_eq!(bac.resolve(), AffinityScope::full());
        let none: AffinityScopeDto = serde_json::from_str("\"none\"").unwrap();
        assert!(none.resolve().is_empty());
        let arr: AffinityScopeDto = serde_json::from_str("[\"warmth\",\"trust\"]").unwrap();
        assert_eq!(
            arr.resolve(),
            AffinityScope::from_axes(&[AffinityAxis::Warmth, AffinityAxis::Trust])
        );
        let empty: AffinityScopeDto = serde_json::from_str("[]").unwrap();
        assert!(empty.resolve().is_empty());
        assert!(serde_json::from_str::<AffinityScopeDto>("\"bogus\"").is_err());
    }

    #[test]
    fn validate_payload_accepts_wellformed_and_absent_tier() {
        assert!(validate_payload(&req_with_tier(Some("gold"))).is_ok());
        assert!(validate_payload(&req_with_tier(Some("free_2"))).is_ok());
        assert!(validate_payload(&req_with_tier(None)).is_ok());
    }

    #[test]
    fn validate_payload_rejects_malformed_tier() {
        // uppercase, punctuation, and over-length are all rejected.
        assert!(validate_payload(&req_with_tier(Some("Gold"))).is_err());
        assert!(validate_payload(&req_with_tier(Some("gold!"))).is_err());
        assert!(validate_payload(&req_with_tier(Some(""))).is_err());
        assert!(validate_payload(&req_with_tier(Some(&"x".repeat(MAX_TIER_LEN + 1)))).is_err());
    }

    fn mint_jwt(uid: Uuid) -> String {
        let exp = (chrono::Utc::now() + chrono::Duration::hours(1)).timestamp();
        encode(
            &Header::default(),
            &json!({ "sub": uid.to_string(), "exp": exp }),
            &EncodingKey::from_secret(crate::routes::companion::TEST_SECRET.as_ref()),
        )
        .unwrap()
    }

    fn build_router(state: AppState) -> Router {
        let (axum, _api) = crate::routes::router(state.clone()).split_for_parts();
        axum.with_state(state)
    }

    // Mirrors pipeline::chat_queue's own `wait_for_status` worker-test helper
    // (cross-module test helpers are not shared): the detached drive task's
    // settle_turn() write races the SSE body's completion, so tests must poll
    // for the terminal status rather than reading once.
    async fn wait_for_status(pool: &PgPool, queue_id: Uuid, wanted: &[&str]) -> String {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let s: String =
                    sqlx::query_scalar("SELECT status FROM engine.chat_turn_queue WHERE id = $1")
                        .bind(queue_id)
                        .fetch_one(pool)
                        .await
                        .unwrap();
                if wanted.contains(&s.as_str()) {
                    return s;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("turn should reach a terminal status")
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_turn_rides_the_queue_and_settles_done(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}],\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":2,\"total_tokens\":4},\"id\":\"gen-q\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let chat_repo = ChatRepo { pool: &pool };
        let session_id = chat_repo
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(&json!({
            "content": "hi",
            "client_msg_id": "01J4444444444444444444444Q"
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // Capture the body (rather than discard it) and assert the frame
        // sequence: without this, nothing in the suite proves frames survive
        // the mpsc hop into the SSE body — a tap forward regressed to a
        // no-op would stay green.
        let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body_text = std::str::from_utf8(&body).unwrap();
        let meta_at = body_text
            .find("\"type\":\"meta\"")
            .expect("meta frame reaches the SSE body");
        let done_at = body_text
            .find("\"type\":\"done\"")
            .expect("done frame reaches the SSE body");
        let final_at = body_text
            .find("\"type\":\"final\"")
            .expect("final frame reaches the SSE body");
        assert!(
            meta_at < done_at && done_at < final_at,
            "frame order preserved through the tap"
        );
        // Delta frames carry the actual generated text — a tap that forwarded
        // only the control frames would still pass the ordering assertions
        // above. Deltas only exist on the reply path, so gate on it (PDE may
        // ghost the turn, and a ghost yields Meta → Done → Final with no
        // Delta).
        if body_text.contains("\"action_type\":\"reply\"") {
            let delta_at = body_text
                .find("\"type\":\"delta\"")
                .expect("delta frames reach the SSE body");
            assert!(
                meta_at < delta_at && delta_at < done_at,
                "delta sits between meta and done"
            );
            assert!(
                body_text.contains("hi") && body_text.contains(" there"),
                "the generated text reaches the client; got {body_text}"
            );
        }

        // The detached drive task's settle_turn() write races the SSE body's
        // completion: the tap channel closes (ending the body) the instant
        // drive_to_exhaustion returns, which is BEFORE settle_turn's UPDATE
        // lands. Poll for the terminal status rather than reading once —
        // mirrors pipeline::chat_queue's own wait_for_status test helper,
        // used for the identical spawn-then-settle race on the worker path.
        let (status, attempts): (String, i32) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            async {
                loop {
                    let row: Option<(String, i32)> = sqlx::query_as(
                        "SELECT q.status, q.attempts FROM engine.chat_turn_queue q \
                         JOIN engine.chat_messages m ON m.id = q.user_message_id \
                         WHERE m.session_id = $1 AND m.client_msg_id = '01J4444444444444444444444Q'",
                    )
                    .bind(session_id)
                    .fetch_optional(&pool)
                    .await
                    .unwrap();
                    if let Some((status, attempts)) = row {
                        if status == "done" || status == "failed" {
                            return (status, attempts);
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            },
        )
        .await
        .expect("queue row should reach a terminal status");
        assert_eq!(status, "done", "a served stream turn settles its queue row");
        assert_eq!(
            attempts, 1,
            "born claimed: the handler drive is the only attempt"
        );
    }

    /// The request's `user_timezone` sets the persona clock when the genome
    /// has none (spec 2026-09-26 §5.1). Los Angeles, not a UTC+8 zone: the
    /// clock's last fallback is Singapore, which would match Taipei's date.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_users_timezone_reaches_the_stream_prompt(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"id\":\"gen-tz\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = ChatRepo { pool: &pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let mut app = build_router(state);
        let token = mint_jwt(user_id);

        // The clock line's date and hour in Los Angeles.
        let la_stamp = || {
            chrono::Utc::now()
                .with_timezone(&chrono_tz::America::Los_Angeles)
                .format("%Y-%m-%d %H")
                .to_string()
        };
        let before = la_stamp();
        let body = serde_json::to_vec(&json!({
            "content": "hi",
            "client_msg_id": "01J4444444444444444444444T",
            "user_timezone": "America/Los_Angeles"
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let after = la_stamp();

        let requests: Vec<Value> = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        let companion = requests
            .iter()
            .find(|b| b["stream"] == json!(true))
            .expect("a streamed companion call");
        let system = companion["messages"][0]["content"].as_str().unwrap();
        // "现在你当地时间是 2026-09-29（周二）07:15，…" → "2026-09-29 07".
        let clock = system
            .split("现在你当地时间是 ")
            .nth(1)
            .expect("the persona clock line");
        let (date, rest) = clock.split_once('（').unwrap();
        let hour = &rest.split_once('）').unwrap().1[..2];
        let seen = format!("{date} {hour}");
        assert!(
            seen == before || seen == after,
            "{seen} vs {before}/{after}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn generation_timeout_surfaces_terminal_error_frame(pool: PgPool) {
        // Proves the detached task's timeout arm no longer ends the SSE body
        // on bare EOF (indistinguishable from success) while a system_error
        // row lands in history — it now sends a terminal Error frame through
        // a held-open sender clone before settling the turn.
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream")
                    // 10s comfortably outlasts the 100ms generation_timeout
                    // below no matter how much setup work runs first — the
                    // timeout arm always wins this race.
                    .set_delay(std::time::Duration::from_secs(10)),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let chat_repo = ChatRepo { pool: &pool };
        let session_id = chat_repo
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        // Shrink the whole-turn wall-clock budget so the detached task's
        // timeout arm fires long before the mock's 10s delayed response.
        state.config.chat_queue.generation_timeout = std::time::Duration::from_millis(100);
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(&json!({
            "content": "hi",
            "client_msg_id": "01J4444444444444444444444T"
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body_text = std::str::from_utf8(&bytes).unwrap();
        assert!(
            body_text.contains("\"type\":\"error\""),
            "no error frame in body: {body_text}"
        );
        assert!(
            body_text.contains("generation timeout"),
            "error frame missing timeout message: {body_text}"
        );
        assert!(
            body_text.contains("\"code\":\"generation_timeout\""),
            "error frame missing generation_timeout code: {body_text}"
        );

        let queue_id: Uuid = sqlx::query_scalar(
            "SELECT q.id FROM engine.chat_turn_queue q \
             JOIN engine.chat_messages m ON m.id = q.user_message_id \
             WHERE m.session_id = $1 AND m.client_msg_id = '01J4444444444444444444444T'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let status = wait_for_status(&pool, queue_id, &["done", "failed"]).await;
        assert_eq!(
            status, "failed",
            "a timed-out turn goes terminal, not silently done"
        );
        let notices: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'system_error'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(notices, 1, "terminal timeout leaves exactly one signal row");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn disconnect_mid_generation_still_persists_and_settles(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}],\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":2,\"total_tokens\":4},\"id\":\"gen-q\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream")
                    // Keeps the generation in flight past the point where we
                    // drop the response below, proving the detached task
                    // survives a client disconnect mid-generation (spec §3).
                    .set_delay(std::time::Duration::from_millis(500)),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let chat_repo = ChatRepo { pool: &pool };
        let session_id = chat_repo
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(&json!({
            "content": "hi",
            "client_msg_id": "01J4444444444444444444444D"
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        drop(resp); // client disconnects: the SSE body (the tap receiver) is dropped

        // The detached task must finish the turn with nobody listening.
        let queue_id: Uuid = sqlx::query_scalar(
            "SELECT q.id FROM engine.chat_turn_queue q \
             JOIN engine.chat_messages m ON m.id = q.user_message_id \
             WHERE m.session_id = $1 AND m.client_msg_id = '01J4444444444444444444444D'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let status = wait_for_status(&pool, queue_id, &["done", "failed"]).await;
        assert_eq!(status, "done");
        let user_message_id: Uuid =
            sqlx::query_scalar("SELECT user_message_id FROM engine.chat_turn_queue WHERE id = $1")
                .bind(queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let assistant: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE user_message_id = $1 AND role = 'assistant'",
        )
        .bind(user_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let ghosted: bool =
            sqlx::query_scalar("SELECT ghost_decision FROM engine.chat_messages WHERE id = $1")
                .bind(user_message_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            assistant > 0 || ghosted,
            "the reply must persist (or ghost) after the client is gone"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn failed_stream_turn_goes_terminal_without_retry(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // The failing turn of pipeline::chat_queue's
        // `failing_turn_releases_then_goes_terminal_with_system_error`, entered
        // through the HTTP router instead of `drain_once`.
        sqlx::query(
            "UPDATE engine.error_handling_config \
             SET payload = '[]'::jsonb \
             WHERE kind = 'chat_stream_failure_fallback_phrases'",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let chat_repo = ChatRepo { pool: &pool };
        let session_id = chat_repo
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel=\"deepseek/x\"\noutput_filter=true\n\
                 [tasks.chat_output_filter]\nmodel=\"fast/m\"\nfilter_prompt=\"REWRITE\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(&json!({
            "content": "在吗",
            "client_msg_id": "01J4444444444444444444444F"
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();

        let queue_id: Uuid = sqlx::query_scalar(
            "SELECT q.id FROM engine.chat_turn_queue q \
             JOIN engine.chat_messages m ON m.id = q.user_message_id \
             WHERE m.session_id = $1 AND m.client_msg_id = '01J4444444444444444444444F'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let status = wait_for_status(&pool, queue_id, &["done", "failed"]).await;
        assert_eq!(status, "failed", "stream turns never release for retry");
        let attempts: i32 =
            sqlx::query_scalar("SELECT attempts FROM engine.chat_turn_queue WHERE id = $1")
                .bind(queue_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(attempts, 1, "terminal on the first failure — no ladder");
        let notices: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'system_error'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(notices, 1, "terminal failure leaves exactly one signal row");
    }

    /// #392: the judge's response goes out ahead of the reply, so a turn that
    /// then ends in `error` has already sent it. History must not keep it —
    /// the turn did not take effect. The action itself stays. A 500 from the
    /// reply model leaves a truncated bubble behind, so the queue settles this
    /// turn `done`: no `system_error` row marks it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn failed_action_turn_keeps_no_response_in_history(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // No fallback phrase ⇒ an exhausted reply chain ends in `error`.
        sqlx::query(
            "UPDATE engine.error_handling_config \
             SET payload = '[]'::jsonb \
             WHERE kind = 'chat_stream_failure_fallback_phrases'",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mock = MockServer::start().await;
        let verdict = serde_json::json!({"action_response": "refuse", "picture": null}).to_string();
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains("pde/judge"))
            .respond_with(
                crate::pipeline::reasoning_call::test_support::sse_completion(serde_json::json!({
                    "id": "gj", "model": "pde/judge",
                    "choices": [{"message": {"content": verdict}}],
                })),
            )
            .mount(&mock)
            .await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_string_contains("deepseek/x"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = ChatRepo { pool: &pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel=\"deepseek/x\"\n\
                 [tasks.pde_decision]\nmodel=\"pde/judge\"\nfilter_prompt=\"Decide.\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(&json!({
            "content": "",
            "client_msg_id": "01J4444444444444444444444K",
            "action": {"type": "kiss"}
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body_text = std::str::from_utf8(&bytes).unwrap();
        assert!(
            body_text.contains("\"type\":\"action_response\""),
            "{body_text}"
        );
        let last = body_text
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .next_back()
            .unwrap();
        assert!(last.contains("\"type\":\"error\""), "{body_text}");

        // The body closes when the drive returns, so the turn's writes are in.
        let req = Request::builder()
            .uri(format!("/comp/chat/{session_id}/history"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let history: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        let user_row = history["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "user")
            .expect("the user row is in history");
        assert_eq!(user_row["action"], json!({"type": "kiss"}), "{user_row}");
    }

    /// One stream turn with a picture possible, so the judge is asked: the chat model answers
    /// "好", the judge answers `judge_body` (a one-shot completion replayed
    /// as SSE). Returns the whole SSE body and the session.
    async fn judged_stream_turn(pool: &PgPool, judge_body: Value) -> (String, Uuid) {
        use wiremock::matchers::{body_string_contains, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("pde/judge"))
            .respond_with(crate::pipeline::reasoning_call::test_support::sse_completion(judge_body))
            .mount(&mock)
            .await;
        let chat_body = "data: {\"choices\":[{\"delta\":{\"content\":\"好\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2},\"id\":\"gc\",\"model\":\"deepseek/x\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("deepseek/x"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(chat_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id = ChatRepo { pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel=\"deepseek/x\"\n\
                 [tasks.pde_decision]\nmodel=\"pde/judge\"\nfilter_prompt=\"Decide.\"\n\
                 [tasks.chat_image_prompt_compose]\nmodel=\"composer\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(&json!({
            "content": "你在想什么",
            "client_msg_id": "01J4444444444444444444444R"
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        (std::str::from_utf8(&bytes).unwrap().to_string(), session_id)
    }

    /// The decision row is written by a spawned task: poll every 50ms, up to
    /// 5s, until it lands.
    async fn wait_for_decision_row(pool: &PgPool, session_id: Uuid) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let n: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM engine.companion_decision_events WHERE session_id = $1",
                )
                .bind(session_id)
                .fetch_one(pool)
                .await
                .unwrap();
                if n > 0 {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the turn writes its decision row")
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn judge_reasoning_streams_ahead_of_the_reply(pool: PgPool) {
        let verdict = json!({"action_response": null, "picture": null}).to_string();
        let (body_text, session_id) = judged_stream_turn(
            &pool,
            json!({
                "id": "gj", "model": "pde/judge",
                "choices": [{"message": {"reasoning": "她在试探我", "content": verdict}}],
            }),
        )
        .await;
        let r = body_text
            .find(r#""type":"reasoning""#)
            .expect("a reasoning frame");
        let m = body_text.find(r#""type":"meta""#).expect("a meta frame");
        assert!(r < m, "reasoning comes before meta: {body_text}");
        assert!(
            body_text.contains(r#"{"type":"reasoning","content":"她在试探我"}"#),
            "the judge's frame carries no message_id: {body_text}"
        );

        wait_for_decision_row(&pool, session_id).await;
        let reasoning: Option<String> = sqlx::query_scalar(
            "SELECT payload->>'reasoning' FROM engine.companion_decision_events WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_optional(&pool)
        .await
        .unwrap()
        .flatten();
        assert_eq!(reasoning.as_deref(), Some("她在试探我"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_reasoning_no_frame(pool: PgPool) {
        let verdict = json!({"action_response": null, "picture": null}).to_string();
        let (body_text, _session_id) = judged_stream_turn(
            &pool,
            json!({
                "id": "gj", "model": "pde/judge",
                "choices": [{"message": {"content": verdict}}],
            }),
        )
        .await;
        assert!(!body_text.contains(r#""type":"reasoning""#), "{body_text}");
        assert!(
            body_text.contains(r#""type":"meta""#) && body_text.contains(r#""type":"final""#),
            "{body_text}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_reasoning_only_judge_falls_back(pool: PgPool) {
        let (body_text, session_id) = judged_stream_turn(
            &pool,
            json!({
                "id": "gj", "model": "pde/judge",
                "choices": [{"message": {"reasoning": "想了但没说"}}],
            }),
        )
        .await;
        // The turn is still answered.
        assert!(body_text.contains(r#""type":"meta""#), "{body_text}");
        assert!(body_text.contains(r#""type":"done""#), "{body_text}");
        assert!(body_text.contains(r#""type":"final""#), "{body_text}");
        // The reasoning already streamed stays sent.
        assert!(body_text.contains(r#""type":"reasoning""#), "{body_text}");
        assert!(body_text.contains("想了但没说"), "{body_text}");

        wait_for_decision_row(&pool, session_id).await;
        let (status, payload): (String, Option<Value>) = sqlx::query_as(
            "SELECT status, payload FROM engine.companion_decision_events WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "empty");
        assert_eq!(payload, Some(json!({"reasoning": "想了但没说"})));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_422_when_content_empty(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let state = crate::routes::companion::test_state(pool);
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body =
            serde_json::to_vec(&json!({"content":"","client_msg_id":"01J2222222222222222222222A"}))
                .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["code"], "unprocessable");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_409_when_session_is_a_group(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id =
            crate::routes::companion::testutil::seed_group_session(&pool, user_id).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(
            &json!({"content":"typed","client_msg_id":"01J2222222222222222222222G"}),
        )
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["code"], "wrong_channel");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn async_409_when_session_is_a_group(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id =
            crate::routes::companion::testutil::seed_group_session(&pool, user_id).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(
            &json!({"content":"hi","client_msg_id":"01J5555555555555555555555G"}),
        )
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/v2/comp/session/{session_id}/message/async"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["code"], "wrong_channel");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_409_when_session_is_voice_channel(pool: PgPool) {
        // The text stream writes text-channel rows, so it must refuse a voice
        // session — otherwise a text turn lands in a voice conversation's
        // history and the two channels interleave in one transcript. Rejected
        // BEFORE any row is persisted.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'voice') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(
            &json!({"content":"typed","client_msg_id":"01J2222222222222222222222V"}),
        )
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["code"], "wrong_channel");

        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE session_id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0, "a rejected text turn must not persist any row");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_422_when_forced_image_without_composer(pool: PgPool) {
        // spec 2026-08-03 §2.3: image.force with no [tasks.chat_image_prompt_compose]
        // is refused pre-stream — no user row may be persisted.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Default test_state carries no chat_image_prompt_compose task.
        let state = crate::routes::companion::test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(&json!({
            "content": "draw me",
            "client_msg_id": "01J5555555555555555555555A",
            "image": {"force": true}
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["code"], "unprocessable");

        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE session_id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 0, "pre-stream rejection must not persist a user row");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_400_when_tier_malformed(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let state = crate::routes::companion::test_state(pool);
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(&json!({
            "content":"hi",
            "client_msg_id":"01J4444444444444444444444A",
            "tier":"Gold!"
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["code"], "invalid_payload");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_replay_emits_same_frames_for_repeat_client_msg_id(pool: PgPool) {
        use eros_engine_store::chat::{AssistantInsert, ChatRepo, UpsertUserOutcome};
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('R', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        ).bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Pre-seed an original-request outcome.
        let chat_repo = ChatRepo { pool: &pool };
        let user_msg_id = match chat_repo
            .upsert_user_message_idempotent(
                session_id,
                "hi",
                "01J3333333333333333333333A",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            _ => unreachable!(),
        };
        // Since 0060 chat_messages.generation_id FK-references
        // engine.llm_generations. Release A's write path creates the parent;
        // this test writes the child row directly, so it seeds one itself.
        sqlx::query(
            "INSERT INTO engine.llm_generations (generation_id, task) \
             VALUES ('gen-1', 'chat_companion')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let assistant_uuid: Uuid = ulid::Ulid::new().into();
        chat_repo
            .insert_assistant_batch(
                session_id,
                user_msg_id,
                &[AssistantInsert {
                    llm_attempts: None,
                    gateway_errors: None,
                    id: assistant_uuid,
                    content: "replayed reply".into(),
                    assistant_action_type: "reply".into(),
                    continues_from_message_id: None,
                    truncated: false,
                    generation_id: Some("gen-1".into()),
                    filter_audit: None,
                    metadata: None,
                    speaker_session_id: None,
                }],
            )
            .await
            .unwrap();

        let state = crate::routes::companion::test_state(pool);
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(
            &json!({"content":"hi","client_msg_id":"01J3333333333333333333333A"}),
        )
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(ct.starts_with("text/event-stream"));
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body_text = std::str::from_utf8(&bytes).unwrap();
        // The replayed delta carries the persisted content verbatim.
        assert!(body_text.contains("replayed reply"), "body: {body_text}");
        // And the final frame closes the stream.
        assert!(
            body_text.contains("\"type\":\"final\""),
            "body: {body_text}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_replay_re_sends_the_body_state(pool: PgPool) {
        use eros_engine_store::chat::{AssistantInsert, ChatRepo, UpsertUserOutcome};
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('R', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        ).bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, now() - make_interval(mins => 1))",
        )
        .bind(session_id)
        .bind(json!({"action": {"type": "give", "item": "cigarette", "quantity": 1, "response": "accept"}}))
        .execute(&pool)
        .await
        .unwrap();

        // Pre-seed an original-request outcome.
        let chat_repo = ChatRepo { pool: &pool };
        let user_msg_id = match chat_repo
            .upsert_user_message_idempotent(
                session_id,
                "hi",
                "01J3333333333333333333333B",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            _ => unreachable!(),
        };
        // Since 0060 chat_messages.generation_id FK-references
        // engine.llm_generations. Release A's write path creates the parent;
        // this test writes the child row directly, so it seeds one itself.
        sqlx::query(
            "INSERT INTO engine.llm_generations (generation_id, task) \
             VALUES ('gen-1', 'chat_companion')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let assistant_uuid: Uuid = ulid::Ulid::new().into();
        chat_repo
            .insert_assistant_batch(
                session_id,
                user_msg_id,
                &[AssistantInsert {
                    llm_attempts: None,
                    gateway_errors: None,
                    id: assistant_uuid,
                    content: "replayed reply".into(),
                    assistant_action_type: "reply".into(),
                    continues_from_message_id: None,
                    truncated: false,
                    generation_id: Some("gen-1".into()),
                    filter_audit: None,
                    metadata: None,
                    speaker_session_id: None,
                }],
            )
            .await
            .unwrap();

        let state = crate::routes::companion::test_state(pool);
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(
            &json!({"content":"hi","client_msg_id":"01J3333333333333333333333B"}),
        )
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(ct.starts_with("text/event-stream"));
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body_text = std::str::from_utf8(&bytes).unwrap();
        let bs = body_text.find("\"type\":\"body_state\"").expect(body_text);
        let meta = body_text.find("\"type\":\"meta\"").expect(body_text);
        assert!(bs < meta, "body: {body_text}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_replay_re_sends_the_rated_needs(pool: PgPool) {
        use eros_engine_store::chat::{AssistantInsert, ChatRepo, UpsertUserOutcome};
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('R', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        ).bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Pre-seed an original-request outcome.
        let chat_repo = ChatRepo { pool: &pool };
        let user_msg_id = match chat_repo
            .upsert_user_message_idempotent(
                session_id,
                "hi",
                "01J3333333333333333333333C",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            _ => unreachable!(),
        };
        chat_repo
            .set_needs(
                user_msg_id,
                &eros_engine_core::needs::snapshot_json(
                    &{
                        let mut state = eros_engine_core::drives::State::at_rest(0);
                        state.base.social = 0.80;
                        state.base.irritability = 0.50;
                        state
                    },
                    &Default::default(),
                ),
            )
            .await
            .unwrap();
        // Since 0060 chat_messages.generation_id FK-references
        // engine.llm_generations. Release A's write path creates the parent;
        // this test writes the child row directly, so it seeds one itself.
        sqlx::query(
            "INSERT INTO engine.llm_generations (generation_id, task) \
             VALUES ('gen-1', 'chat_companion')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let assistant_uuid: Uuid = ulid::Ulid::new().into();
        chat_repo
            .insert_assistant_batch(
                session_id,
                user_msg_id,
                &[AssistantInsert {
                    llm_attempts: None,
                    gateway_errors: None,
                    id: assistant_uuid,
                    content: "replayed reply".into(),
                    assistant_action_type: "reply".into(),
                    continues_from_message_id: None,
                    truncated: false,
                    generation_id: Some("gen-1".into()),
                    filter_audit: None,
                    metadata: None,
                    speaker_session_id: None,
                }],
            )
            .await
            .unwrap();

        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.pde_decision]\nmodel=\"j\"\nfilter_prompt=\"Decide.\"\n",
            )
            .unwrap(),
        );
        let mut app = build_router(state);
        let token = mint_jwt(user_id);
        let body = serde_json::to_vec(
            &json!({"content":"hi","client_msg_id":"01J3333333333333333333333C"}),
        )
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(ct.starts_with("text/event-stream"));
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body_text = std::str::from_utf8(&bytes).unwrap();
        let bs = body_text.find("\"type\":\"body_state\"").expect(body_text);
        let meta = body_text.find("\"type\":\"meta\"").expect(body_text);
        assert!(bs < meta, "body: {body_text}");
        assert!(
            body_text.contains(
                "\"needs\":{\"social\":\"high\",\"emotional\":\"mid\",\"outing\":\"mid\",\"indulgence\":\"mid\",\"anxiety\":\"low\",\"dejection\":\"low\",\"irritability\":\"mid\",\"fear\":\"low\",\"elation\":\"low\",\"play\":\"low\"}"
            ),
            "{body_text}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn user_row_writes_scope_raw_keys_when_request_carries_them(pool: sqlx::PgPool) {
        use eros_engine_core::scope::MemoryScope;
        use eros_engine_store::chat::ChatRepo;
        // Build raw metadata bag mirroring what the route handler would build
        // for a request with all three new fields populated.
        let mut meta_map = serde_json::Map::new();
        let ms = MemoryScope::NeutralOnly;
        let asd_value: serde_json::Value = serde_json::json!("chemistry");
        let pt_value: serde_json::Value = serde_json::json!([
            {"tag": "nsfw_boost", "text": "be daring"}
        ]);
        meta_map.insert("memory_scope_raw".into(), serde_json::to_value(ms).unwrap());
        meta_map.insert("affinity_scope_raw".into(), asd_value);
        meta_map.insert("prompt_traits_raw".into(), pt_value);
        let persisted = serde_json::Value::Object(meta_map);

        let chat_repo = ChatRepo { pool: &pool };
        let user_id = uuid::Uuid::new_v4();
        let session = chat_repo
            .create_session(user_id, seed_persona_instance(&pool, user_id).await)
            .await
            .unwrap();
        chat_repo
            .upsert_user_message_idempotent(
                session.id,
                "hi",
                "01J0000000000000000070001A",
                "user",
                Some(&persisted),
            )
            .await
            .unwrap();

        let stored: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE session_id = $1")
                .bind(session.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            stored["memory_scope_raw"],
            serde_json::json!("neutral_only")
        );
        assert_eq!(stored["affinity_scope_raw"], serde_json::json!("chemistry"));
        assert_eq!(stored["prompt_traits_raw"][0]["tag"], "nsfw_boost");
        assert_eq!(stored["prompt_traits_raw"][0]["text"], "be daring");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn resolve_quote_carries_content_and_scopes_by_session(pool: PgPool) {
        use eros_engine_store::chat::ChatRepo;
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let mut sessions = Vec::new();
        for _ in 0..2 {
            sessions.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_sessions (user_id, instance_id) \
                     VALUES ($1, $2) RETURNING id",
                )
                .bind(user_id)
                .bind(instance_id)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let chat_repo = ChatRepo { pool: &pool };
        let msg = chat_repo
            .append_message(sessions[0], "assistant", "那我们礼拜六去看展")
            .await
            .unwrap();

        // No id at all → no quote, and no DB round-trip to make one.
        assert!(resolve_quote(&chat_repo, sessions[0], None)
            .await
            .unwrap()
            .is_none());

        // Resolvable → the whole line, not just its id: the prompt renders the
        // text, so resolution has to fetch it here.
        let q = resolve_quote(&chat_repo, sessions[0], Some(msg))
            .await
            .unwrap()
            .expect("in-session id resolves");
        assert_eq!(q.message_id, msg);
        assert_eq!(q.role, "assistant");
        assert_eq!(q.content, "那我们礼拜六去看展");

        // A quoted image turn resolves to its model-facing marker, not the
        // row's empty content.
        let img: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
               (session_id, role, content, assistant_action_type, metadata) \
             VALUES ($1, 'assistant', '', 'reply', \
                     '{\"image\": {\"prompt\": \"p\", \"caption\": \"在天台看夕阳\"}}'::jsonb) \
             RETURNING id",
        )
        .bind(sessions[0])
        .fetch_one(&pool)
        .await
        .unwrap();
        let q = resolve_quote(&chat_repo, sessions[0], Some(img))
            .await
            .unwrap()
            .expect("image turn resolves");
        assert_eq!(q.content, "[你的照片：在天台看夕阳]");

        // Real id, wrong session → None (never leaks another session's text).
        assert!(resolve_quote(&chat_repo, sessions[1], Some(msg))
            .await
            .unwrap()
            .is_none());
        // Unknown id → None, not an error.
        assert!(resolve_quote(&chat_repo, sessions[0], Some(Uuid::new_v4()))
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_records_reply_to_message_id_in_metadata(pool: PgPool) {
        use eros_engine_store::chat::ChatRepo;
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // An earlier message to quote.
        let chat_repo = ChatRepo { pool: &pool };
        let quoted = chat_repo
            .append_message(session_id, "assistant", "earlier line")
            .await
            .unwrap();

        let state = crate::routes::companion::test_state(pool.clone());
        let mut app = build_router(state);
        let token = mint_jwt(user_id);

        // (a) valid quote → metadata.reply_to_message_id set, 200.
        let body = serde_json::to_vec(&json!({
            "content": "replying", "client_msg_id": "01J7777777777777777777777A",
            "reply_to_message_id": quoted.to_string()
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let meta: Value = sqlx::query_scalar(
            "SELECT metadata FROM engine.chat_messages WHERE client_msg_id = '01J7777777777777777777777A'",
        ).fetch_one(&pool).await.unwrap();
        assert_eq!(meta["reply_to_message_id"], json!(quoted.to_string()));
        assert!(meta.get("reply_to_error").is_none());

        // (b) invalid quote (random id) → metadata.reply_to_error, still 200.
        let body = serde_json::to_vec(&json!({
            "content": "replying2", "client_msg_id": "01J8888888888888888888888A",
            "reply_to_message_id": Uuid::new_v4().to_string()
        }))
        .unwrap();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let meta: Value = sqlx::query_scalar(
            "SELECT metadata FROM engine.chat_messages WHERE client_msg_id = '01J8888888888888888888888A'",
        ).fetch_one(&pool).await.unwrap();
        assert_eq!(meta["reply_to_error"], json!("not_found"));
        assert!(meta.get("reply_to_message_id").is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn user_row_omits_scope_raw_keys_when_request_fields_are_none(pool: sqlx::PgPool) {
        use eros_engine_store::chat::ChatRepo;
        let chat_repo = ChatRepo { pool: &pool };
        let user_id = uuid::Uuid::new_v4();
        let session = chat_repo
            .create_session(user_id, seed_persona_instance(&pool, user_id).await)
            .await
            .unwrap();
        // None of the three optional fields present, no tip, no tier → meta_map
        // empty → metadata = None.
        chat_repo
            .upsert_user_message_idempotent(
                session.id,
                "hi",
                "01J0000000000000000070002A",
                "user",
                None,
            )
            .await
            .unwrap();

        let stored: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE session_id = $1")
                .bind(session.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            stored.is_none(),
            "metadata must be NULL when no fields present"
        );
    }

    const BYOK_SECRET: &str = "byok-caller-secret-for-tests-0123456789";

    fn byok_state(pool: PgPool, mock_uri: &str) -> AppState {
        let mut state = crate::routes::companion::test_state(pool);
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{mock_uri}/api/v1/chat/completions"),
            ),
        );
        state.config.byok = crate::state::ByokConfig {
            caller_secret: Some(BYOK_SECRET.into()),
            allow_private_network: true,
        };
        state.byok = crate::byok::ByokRuntime::new(true);
        state
    }

    fn byok_block(mock_uri: &str) -> serde_json::Value {
        json!({
            "providers": {"mine": {
                "chat": format!("{mock_uri}/byok/v1/chat/completions"),
                "api_key": "sk-end-user-SECRET",
                "headers": {"x-org": "acme-header-secret"},
            }},
            "model": "gpt-x@mine",
        })
    }

    async fn byok_session(pool: &PgPool, user_id: Uuid) -> Uuid {
        let instance_id = seed_persona_instance(pool, user_id).await;
        ChatRepo { pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id
    }

    fn byok_send(
        uri: String,
        token: &str,
        body: serde_json::Value,
        secret: Option<&str>,
    ) -> Request<Body> {
        let mut b = Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(s) = secret {
            b = b.header("X-Byok-Caller-Secret", s);
        }
        b.body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap()
    }

    async fn byok_at_rest_text(pool: &PgPool, session_id: Uuid) -> String {
        sqlx::query_scalar(
            "SELECT coalesce(string_agg(t, ' '), '') FROM ( \
               SELECT row_to_json(m)::text AS t FROM engine.chat_messages m WHERE m.session_id = $1 \
               UNION ALL SELECT row_to_json(q)::text FROM engine.chat_turn_queue q WHERE q.session_id = $1 \
               UNION ALL SELECT row_to_json(g)::text FROM engine.llm_generations g WHERE g.session_id = $1 \
             ) s",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn byok_message_count(pool: &PgPool, session_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE session_id = $1")
            .bind(session_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byok_stream_turn_posts_to_the_end_users_endpoint_and_keeps_no_credential(
        pool: PgPool,
    ) {
        use wiremock::matchers::{header as wm_header, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hi there\"}}],\"id\":\"gen-route-byok\",\"model\":\"gpt-x\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/byok/v1/chat/completions"))
            .and(wm_header("authorization", "Bearer sk-end-user-SECRET"))
            .and(wm_header("x-org", "acme-header-secret"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let session_id = byok_session(&pool, user_id).await;
        let mut app = build_router(byok_state(pool.clone(), &mock.uri()));
        let resp = app
            .call(byok_send(
                format!("/comp/chat/{session_id}/message/stream"),
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J5555555555555555555555A", "byok": byok_block(&mock.uri())}),
                Some(BYOK_SECRET),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        assert!(std::str::from_utf8(&body).unwrap().contains("hi there"));

        let (queue_id, marker): (Uuid, serde_json::Value) = sqlx::query_as(
            "SELECT q.id, q.params->'byok' FROM engine.chat_turn_queue q WHERE q.session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            wait_for_status(&pool, queue_id, &["done", "failed"]).await,
            "done"
        );
        assert_eq!(marker, json!({"fallback_to_platform": false}));
        let (generation_id, model): (String, String) = sqlx::query_as(
            "SELECT generation_id, model FROM engine.llm_generations \
             WHERE session_id = $1 AND model = 'gpt-x@byok'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(model, "gpt-x@byok");
        assert!(
            generation_id.starts_with("byok-"),
            "the engine mints a BYOK hop's id, never the provider: {generation_id}"
        );

        let at_rest = byok_at_rest_text(&pool, session_id).await;
        for needle in [
            "sk-end-user-SECRET",
            "acme-header-secret",
            "/byok/v1/chat/completions",
            mock.uri().as_str(),
        ] {
            assert!(
                !at_rest.contains(needle),
                "`{needle}` found at rest: {at_rest}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failing_byok_turn_keeps_no_credential_at_rest(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        Mock::given(wm_path("/byok/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "error": {"message": "Incorrect API key provided: sk-end-user-SECRET"}
            })))
            .mount(&mock)
            .await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let session_id = byok_session(&pool, user_id).await;
        let mut byok = byok_block(&mock.uri());
        byok["providers"]["dead"] = json!({
            "chat": "http://127.0.0.1:1/v1/chat/completions?key=URL-QUERY-SECRET",
            "api_key": "sk-dead-SECRET",
        });
        byok["fallback"] = json!(["gpt-y@dead"]);
        let mut app = build_router(byok_state(pool.clone(), &mock.uri()));
        let resp = app
            .call(byok_send(
                format!("/comp/chat/{session_id}/message/stream"),
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J5555555555555555555555F", "byok": byok}),
                Some(BYOK_SECRET),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let sse = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        assert!(
            std::str::from_utf8(&sse)
                .unwrap()
                .contains("\"type\":\"error\""),
            "the turn ends in an Error frame"
        );

        let queue_id: Uuid =
            sqlx::query_scalar("SELECT q.id FROM engine.chat_turn_queue q WHERE q.session_id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        wait_for_status(&pool, queue_id, &["done", "failed"]).await;

        let at_rest = byok_at_rest_text(&pool, session_id).await;
        for needle in [
            "sk-end-user-SECRET",
            "sk-dead-SECRET",
            "acme-header-secret",
            "URL-QUERY-SECRET",
            "/byok/v1/chat/completions",
            "127.0.0.1:1",
            mock.uri().as_str(),
        ] {
            assert!(
                !at_rest.contains(needle),
                "`{needle}` found at rest: {at_rest}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_byok_failure_recorded_on_a_platform_reply_keeps_no_credential(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        Mock::given(wm_path("/byok/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "error": {"message": "key sk-end-user-SECRET is not valid for org acme-header-secret"}
            })))
            .expect(1)
            .mount(&mock)
            .await;
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"from platform\"}}],\"id\":\"gen-route-platform\",\"model\":\"primary\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
            .expect(1)
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let session_id = byok_session(&pool, user_id).await;
        let mut byok = byok_block(&mock.uri());
        byok["fallback_to_platform"] = json!(true);
        let mut app = build_router(byok_state(pool.clone(), &mock.uri()));
        let resp = app
            .call(byok_send(
                format!("/comp/chat/{session_id}/message/stream"),
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J5555555555555555555555G", "byok": byok}),
                Some(BYOK_SECRET),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        assert!(std::str::from_utf8(&body)
            .unwrap()
            .contains("from platform"));

        let queue_id: Uuid =
            sqlx::query_scalar("SELECT q.id FROM engine.chat_turn_queue q WHERE q.session_id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            wait_for_status(&pool, queue_id, &["done", "failed"]).await,
            "done"
        );
        let attempts: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT llm_attempts FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant' AND NOT truncated",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(attempts.is_some(), "the BYOK hop's 401 is recorded");

        let at_rest = byok_at_rest_text(&pool, session_id).await;
        for needle in [
            "sk-end-user-SECRET",
            "acme-header-secret",
            "/byok/v1/chat/completions",
            mock.uri().as_str(),
        ] {
            assert!(
                !at_rest.contains(needle),
                "`{needle}` found at rest: {at_rest}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_without_byok_leaves_no_marker(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"plain\"}}],\"id\":\"gen-plain\",\"model\":\"primary\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
            .mount(&mock)
            .await;
        let user_id = Uuid::new_v4();
        let session_id = byok_session(&pool, user_id).await;
        let mut app = build_router(byok_state(pool.clone(), &mock.uri()));
        let resp = app
            .call(byok_send(
                format!("/comp/chat/{session_id}/message/stream"),
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J5555555555555555555555B"}),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let has_key: bool = sqlx::query_scalar(
            "SELECT q.params ? 'byok' FROM engine.chat_turn_queue q WHERE q.session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!has_key, "a non-BYOK turn's params carry no byok key");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byok_without_the_caller_secret_is_403_and_writes_nothing(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = byok_session(&pool, user_id).await;
        let uri = format!("/comp/chat/{session_id}/message/stream");
        let body = json!({"content": "hi", "client_msg_id": "01J5555555555555555555555C", "byok": byok_block("https://api.example.com")});

        // BYOK on, header missing.
        let mut app = build_router(byok_state(pool.clone(), "http://127.0.0.1:1"));
        let resp = app
            .call(byok_send(
                uri.clone(),
                &mint_jwt(user_id),
                body.clone(),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let err: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
        assert_eq!(err["code"], "byok_forbidden");

        // BYOK off on this deployment, header present.
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let resp = app
            .call(byok_send(uri, &mint_jwt(user_id), body, Some(BYOK_SECRET)))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        assert_eq!(byok_message_count(&pool, session_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn invalid_byok_is_400_before_any_row(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = byok_session(&pool, user_id).await;
        let mut byok = byok_block("https://api.example.com");
        byok["model"] = json!("gpt-x");
        let mut app = build_router(byok_state(pool.clone(), "http://127.0.0.1:1"));
        let resp = app
            .call(byok_send(
                format!("/comp/chat/{session_id}/message/stream"),
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J5555555555555555555555D", "byok": byok}),
                Some(BYOK_SECRET),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let err: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
        assert_eq!(err["code"], "invalid_payload");
        assert!(!err.to_string().contains("sk-end-user-SECRET"));
        assert_eq!(byok_message_count(&pool, session_id).await, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_async_route_refuses_byok(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let session_id = byok_session(&pool, user_id).await;
        let mut app = build_router(byok_state(pool.clone(), "http://127.0.0.1:1"));
        let resp = app
            .call(byok_send(
                format!("/v2/comp/session/{session_id}/message/async"),
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J5555555555555555555555E", "byok": byok_block("https://api.example.com")}),
                Some(BYOK_SECRET),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(byok_message_count(&pool, session_id).await, 0);
    }

    const BYOC_MARKERS: [&str; 3] = ["BYOC-NAME-MARKER", "BYOC-SYSTEM-MARKER", "BYOC-ITEM-MARKER"];

    /// The card every BYOC route test sends, each field carrying a marker.
    fn marker_card(key: &[u8; 32]) -> String {
        crate::routes::companion::testutil::sealed_card(
            key,
            "BYOC-NAME-MARKER",
            "BYOC-SYSTEM-MARKER",
            json!({"possessions": ["BYOC-ITEM-MARKER"]}),
        )
    }

    /// A BYOC-enabled state whose platform chain is `mock_uri`.
    fn byoc_state(pool: PgPool, mock_uri: &str) -> AppState {
        let mut state = crate::routes::companion::test_state(pool);
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{mock_uri}/api/v1/chat/completions"),
            ),
        );
        crate::routes::companion::testutil::enable_byoc(&mut state);
        state
    }

    /// A BYOC instance with one text session; returns (session, key).
    async fn byoc_session(pool: &PgPool, user_id: Uuid) -> (Uuid, [u8; 32]) {
        let (instance_id, key) =
            crate::routes::companion::testutil::seed_byoc_instance_with_key(pool, user_id).await;
        let session_id =
            crate::routes::companion::testutil::seed_session(pool, user_id, instance_id).await;
        (session_id, key)
    }

    fn stream_send(
        session_id: Uuid,
        token: &str,
        body: serde_json::Value,
        headers: &[(&str, &str)],
    ) -> Request<Body> {
        let mut b = Request::builder()
            .method("POST")
            .uri(format!("/comp/chat/{session_id}/message/stream"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json");
        for (name, value) in headers {
            b = b.header(*name, *value);
        }
        b.body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap()
    }

    const WITH_BYOC_SECRET: [(&str, &str); 1] = [(
        "x-byoc-caller-secret",
        crate::routes::companion::testutil::BYOC_SECRET,
    )];

    /// Mount a streamed platform reply that quotes nothing of the card.
    async fn mount_plain_reply(mock: &wiremock::MockServer) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, ResponseTemplate};
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hi there\"}}],\"id\":\"gen-byoc\",\"model\":\"primary\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
            .mount(mock)
            .await;
    }

    /// Status and body of a refused request.
    async fn refusal(resp: axum::response::Response) -> (u16, String, String) {
        let status = resp.status().as_u16();
        let text = String::from_utf8(
            to_bytes(resp.into_body(), 64 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        let code = serde_json::from_str::<serde_json::Value>(&text).unwrap()["code"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        (status, code, text)
    }

    /// Every row the engine reads back to drive a BYOC session, as one text.
    async fn byoc_rows_at_rest(pool: &PgPool, session_id: Uuid, user_id: Uuid) -> String {
        sqlx::query_scalar(
            "SELECT coalesce(string_agg(t, ' '), '') FROM ( \
               SELECT row_to_json(m)::text AS t FROM engine.chat_messages m WHERE m.session_id = $1 \
               UNION ALL SELECT row_to_json(q)::text FROM engine.chat_turn_queue q WHERE q.session_id = $1 \
               UNION ALL SELECT row_to_json(p)::text FROM engine.persona_instances p WHERE p.owner_uid = $2 \
               UNION ALL SELECT row_to_json(i)::text FROM engine.persona_instance_items i \
                 JOIN engine.persona_instances p ON p.id = i.instance_id WHERE p.owner_uid = $2 \
             ) s",
        )
        .bind(session_id)
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byoc_stream_turn_runs_on_the_card(pool: PgPool) {
        let mock = wiremock::MockServer::start().await;
        mount_plain_reply(&mock).await;
        let user_id = Uuid::new_v4();
        let (session_id, key) = byoc_session(&pool, user_id).await;

        let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));
        let resp = app
            .call(stream_send(
                session_id,
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666A", "character": marker_card(&key)}),
                &WITH_BYOC_SECRET,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        assert!(std::str::from_utf8(&body).unwrap().contains("hi there"));

        let requests: Vec<Value> = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        let companion = requests
            .iter()
            .find(|b| b["stream"] == json!(true))
            .expect("a streamed companion call");
        let system = companion["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("BYOC-SYSTEM-MARKER"), "{system}");
        assert!(system.contains("BYOC-ITEM-MARKER"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byoc_stream_turn_keeps_no_card_on_the_call_path(pool: PgPool) {
        let mock = wiremock::MockServer::start().await;
        mount_plain_reply(&mock).await;
        let user_id = Uuid::new_v4();
        let (session_id, key) = byoc_session(&pool, user_id).await;

        let mut app = build_router(byoc_state(pool.clone(), &mock.uri()));
        let resp = app
            .call(stream_send(
                session_id,
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666B", "character": marker_card(&key)}),
                &WITH_BYOC_SECRET,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let queue_id: Uuid =
            sqlx::query_scalar("SELECT q.id FROM engine.chat_turn_queue q WHERE q.session_id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            wait_for_status(&pool, queue_id, &["done", "failed"]).await,
            "done"
        );

        let at_rest = byoc_rows_at_rest(&pool, session_id, user_id).await;
        assert!(
            at_rest.contains("hi there"),
            "the rows under test were read: {at_rest}"
        );
        for marker in BYOC_MARKERS {
            assert!(
                !at_rest.contains(marker),
                "`{marker}` found at rest: {at_rest}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byoc_failed_stream_turn_keeps_no_card_at_rest(pool: PgPool) {
        use wiremock::matchers::{body_string_contains, path as wm_path};
        use wiremock::{Mock, ResponseTemplate};
        let mock = wiremock::MockServer::start().await;
        // The reply call outlasts the turn's time budget, so the turn ends
        // `failed`; every other call is answered at once.
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("\"stream\":true"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw("data: [DONE]\n\n", "text/event-stream")
                    .set_delay(std::time::Duration::from_secs(30)),
            )
            .mount(&mock)
            .await;
        mount_plain_reply(&mock).await;
        let user_id = Uuid::new_v4();
        let (session_id, key) = byoc_session(&pool, user_id).await;

        let mut state = byoc_state(pool.clone(), &mock.uri());
        state.config.chat_queue.generation_timeout = std::time::Duration::from_secs(10);
        let mut app = build_router(state);
        let resp = app
            .call(stream_send(
                session_id,
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666K", "character": marker_card(&key)}),
                &WITH_BYOC_SECRET,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let queue_id: Uuid =
            sqlx::query_scalar("SELECT q.id FROM engine.chat_turn_queue q WHERE q.session_id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            wait_for_status(&pool, queue_id, &["done", "failed"]).await,
            "failed"
        );

        let sent_card = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| String::from_utf8_lossy(&r.body).contains("BYOC-SYSTEM-MARKER"));
        assert!(sent_card, "the card reached the call that failed");

        let at_rest = byoc_rows_at_rest(&pool, session_id, user_id).await;
        assert!(
            at_rest.contains("01J6666666666666666666666K") && at_rest.contains("system_error"),
            "the rows under test were read: {at_rest}"
        );
        for marker in BYOC_MARKERS {
            assert!(
                !at_rest.contains(marker),
                "`{marker}` found at rest after a failed turn: {at_rest}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byoc_session_without_character_is_400(pool: PgPool) {
        use crate::routes::companion::testutil::session_footprint;
        let user_id = Uuid::new_v4();
        let (session_id, _) = byoc_session(&pool, user_id).await;
        let before = session_footprint(&pool, session_id).await;

        let mut app = build_router(byoc_state(pool.clone(), "http://127.0.0.1:1"));
        let resp = app
            .call(stream_send(
                session_id,
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666C"}),
                &WITH_BYOC_SECRET,
            ))
            .await
            .unwrap();
        let (status, code, _) = refusal(resp).await;
        assert_eq!((status, code.as_str()), (400, "invalid_payload"));
        assert_eq!(session_footprint(&pool, session_id).await, before);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn genome_session_with_character_is_400(pool: PgPool) {
        use crate::routes::companion::testutil::session_footprint;
        let user_id = Uuid::new_v4();
        // A genome instance's session.
        let session_id = byok_session(&pool, user_id).await;
        let before = session_footprint(&pool, session_id).await;
        let (_, key) =
            crate::routes::companion::testutil::seed_byoc_instance_with_key(&pool, user_id).await;

        let mut app = build_router(byoc_state(pool.clone(), "http://127.0.0.1:1"));
        let resp = app
            .call(stream_send(
                session_id,
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666D", "character": marker_card(&key)}),
                &WITH_BYOC_SECRET,
            ))
            .await
            .unwrap();
        let (status, code, _) = refusal(resp).await;
        assert_eq!((status, code.as_str()), (400, "invalid_payload"));
        assert_eq!(session_footprint(&pool, session_id).await, before);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_under_the_wrong_key_is_403(pool: PgPool) {
        use crate::routes::companion::testutil::session_footprint;
        let user_id = Uuid::new_v4();
        let (session_id, _) = byoc_session(&pool, user_id).await;
        let before = session_footprint(&pool, session_id).await;
        let other_key = crate::byoc::mint_key();

        let mut app = build_router(byoc_state(pool.clone(), "http://127.0.0.1:1"));
        let resp = app
            .call(stream_send(
                session_id,
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666E", "character": marker_card(&other_key)}),
                &WITH_BYOC_SECRET,
            ))
            .await
            .unwrap();
        let (status, code, _) = refusal(resp).await;
        assert_eq!((status, code.as_str()), (403, "byoc_card_rejected"));
        assert_eq!(session_footprint(&pool, session_id).await, before);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn character_without_the_secret_is_403(pool: PgPool) {
        use crate::routes::companion::testutil::session_footprint;
        let user_id = Uuid::new_v4();
        let token = mint_jwt(user_id);

        // BYOC on, header missing.
        let (session_id, key) = byoc_session(&pool, user_id).await;
        let before = session_footprint(&pool, session_id).await;
        let mut app = build_router(byoc_state(pool.clone(), "http://127.0.0.1:1"));
        let resp = app
            .call(stream_send(
                session_id,
                &token,
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666F", "character": marker_card(&key)}),
                &[],
            ))
            .await
            .unwrap();
        let (status, code, _) = refusal(resp).await;
        assert_eq!((status, code.as_str()), (403, "byoc_forbidden"));
        assert_eq!(session_footprint(&pool, session_id).await, before);

        // BYOC off on this deployment: a card on a genome session is refused
        // for the missing feature, not for the instance's kind.
        let genome_session = byok_session(&pool, user_id).await;
        let before = session_footprint(&pool, genome_session).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let resp = app
            .call(stream_send(
                genome_session,
                &token,
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666G", "character": marker_card(&key)}),
                &WITH_BYOC_SECRET,
            ))
            .await
            .unwrap();
        let (status, code, _) = refusal(resp).await;
        assert_eq!((status, code.as_str()), (403, "byoc_forbidden"));
        assert_eq!(session_footprint(&pool, genome_session).await, before);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byoc_error_bodies_never_quote_the_card(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let (session_id, key) = byoc_session(&pool, user_id).await;
        let card = crate::byoc::seal(
            &key,
            json!({"spec": "eros-character", "spec_version": "1", "data": {
                "name": "BYOC-NAME-MARKER",
                "system_prompt": "p",
                "BYOC-NAME-MARKER": 1,
            }})
            .to_string()
            .as_bytes(),
        );

        let mut app = build_router(byoc_state(pool.clone(), "http://127.0.0.1:1"));
        let resp = app
            .call(stream_send(
                session_id,
                &mint_jwt(user_id),
                json!({"content": "hi", "client_msg_id": "01J6666666666666666666666H", "character": card}),
                &WITH_BYOC_SECRET,
            ))
            .await
            .unwrap();
        let (status, code, text) = refusal(resp).await;
        assert_eq!((status, code.as_str()), (400, "invalid_payload"));
        assert!(!text.contains("BYOC-NAME-MARKER"), "{text}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byok_and_byoc_combine_on_one_turn(pool: PgPool) {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hi there\"}}],\"id\":\"gen-byoc-byok\",\"model\":\"gpt-x\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/byok/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let (session_id, key) = byoc_session(&pool, user_id).await;
        let mut state = byok_state(pool.clone(), &mock.uri());
        crate::routes::companion::testutil::enable_byoc(&mut state);
        let mut app = build_router(state);
        let resp = app
            .call(stream_send(
                session_id,
                &mint_jwt(user_id),
                json!({
                    "content": "hi",
                    "client_msg_id": "01J6666666666666666666666J",
                    "character": marker_card(&key),
                    "byok": byok_block(&mock.uri()),
                }),
                &[WITH_BYOC_SECRET[0], ("X-Byok-Caller-Secret", BYOK_SECRET)],
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        assert!(std::str::from_utf8(&body).unwrap().contains("hi there"));

        let byok_bodies: Vec<String> = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == "/byok/v1/chat/completions")
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .collect();
        assert_eq!(byok_bodies.len(), 1);
        assert!(
            byok_bodies[0].contains("BYOC-SYSTEM-MARKER"),
            "the BYOK model got the card's prompt: {}",
            byok_bodies[0]
        );
    }

    // ─── the date action, and who may send during a date ───────────

    fn msg_id(n: u32) -> String {
        format!("01JD{n:022}")
    }

    /// A send on the async route: an admitted turn is 202 with nothing generated.
    fn async_send(session_id: Uuid, token: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!("/v2/comp/session/{session_id}/message/async"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap()
    }

    fn chat(n: u32) -> Value {
        json!({"content": "hi", "client_msg_id": msg_id(n)})
    }

    fn b64(s: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(s)
    }

    fn sex_dto(action: Value) -> Result<eros_engine_core::types::UserAction, String> {
        serde_json::from_value::<UserActionDto>(action)
            .map_err(|e| e.to_string())?
            .to_core()
    }

    /// A persona whose `art_metadata` is `art`.
    fn persona_with_art(art: Value) -> CompanionPersona {
        let instance_id = Uuid::new_v4();
        let genome_id = Uuid::new_v4();
        CompanionPersona {
            instance_id,
            genome: eros_engine_core::persona::PersonaGenome {
                id: Some(genome_id),
                name: "TestPersona".into(),
                system_prompt: "You are TestPersona.".into(),
                tip_personality: None,
                art_metadata: art,
                phases: Vec::new(),
            },
            instance: eros_engine_core::persona::PersonaInstance {
                id: instance_id,
                genome_id: Some(genome_id),
                owner_uid: Uuid::new_v4(),
                status: "active".into(),
            },
            items: vec![],
        }
    }

    /// Spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
    /// §5.6.
    #[test]
    fn under_no_contraception_sex_together_is_taken_in_with_protection() {
        use eros_engine_core::types::UserAction;
        let unprotected = || {
            Some(
                serde_json::from_value::<UserActionDto>(
                    json!({"type": "sex_together", "protection": false, "fkk": true}),
                )
                .unwrap(),
            )
        };
        for setting in [
            json!("no_contraception"),
            json!(["fantasy", "no_contraception"]),
        ] {
            let mut action = unprotected();
            take_action_in(&mut action, &persona_with_art(json!({"setting": setting})));
            let a = action.unwrap();
            assert_eq!(a.protection, None, "{setting}");
            assert_eq!(a.fkk, Some(true), "{setting}");
            assert!(matches!(
                a.to_core().unwrap(),
                UserAction::SexTogether {
                    protection: true,
                    ..
                }
            ));
        }
        for setting in [json!("modern"), json!("eros_first"), json!(null)] {
            let mut action = unprotected();
            take_action_in(&mut action, &persona_with_art(json!({"setting": setting})));
            assert_eq!(action.unwrap().protection, Some(false), "{setting}");
        }
        let mut none = None;
        take_action_in(
            &mut none,
            &persona_with_art(json!({"setting": "no_contraception"})),
        );
        assert!(none.is_none());
    }

    /// Spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
    /// §5.6: the stream route stores and queues the ask with protection.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_send_under_no_contraception_stores_no_protection(pool: PgPool) {
        use crate::routes::companion::testutil::send_request;
        let (user_id, _, session_id) = home(&pool).await;
        sqlx::query(
            "UPDATE engine.persona_genomes \
             SET art_metadata = '{\"setting\": \"no_contraception\"}'::jsonb",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);
        let body = json!({"content": "", "client_msg_id": msg_id(60),
                          "action": {"type": "sex_together", "protection": false}});
        let (status, resp) =
            send_request(&mut app, stream_send(session_id, &token, body, &[])).await;
        assert_eq!(status, StatusCode::OK, "{resp}");

        let action: Value = sqlx::query_scalar(
            "SELECT metadata->'action' FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'user'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(action["type"], "sex_together");
        assert!(action.get("protection").is_none(), "{action}");
        let queued: Value = sqlx::query_scalar(
            "SELECT params->'action' FROM engine.chat_turn_queue WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(queued["type"], "sex_together");
        assert!(queued.get("protection").is_none(), "{queued}");
    }

    /// Spec 2026-11-27-passion-group-design.md §5.1: plain or base64, the
    /// same act.
    #[test]
    fn sex_together_accepts_plain_or_base64_names() {
        use eros_engine_core::types::UserAction;
        let plain = sex_dto(json!({"type": "sex_together", "name": " 姿势甲 "})).unwrap();
        let encoded =
            sex_dto(json!({"type": "sex_together", "name_base64": b64("姿势甲".as_bytes())}))
                .unwrap();
        assert_eq!(plain, encoded);
        assert!(matches!(
            plain,
            UserAction::SexTogether { name: Some(ref n), .. } if n == "姿势甲"
        ));
        assert_eq!(
            sex_dto(json!({"type": "sex_together"})).unwrap(),
            UserAction::sex_together()
        );
        let full = sex_dto(json!({
            "type": "sex_together", "active": "persona", "ignore_orientation": true
        }))
        .unwrap();
        assert!(matches!(
            full,
            UserAction::SexTogether {
                active: Some(eros_engine_core::types::Party::Persona),
                ignore_orientation: true,
                ..
            }
        ));
    }

    /// Spec 2026-12-07-sex-together-protection-design.md §5.
    #[test]
    fn sex_together_reads_protection() {
        use eros_engine_core::types::UserAction;
        let off = sex_dto(json!({"type": "sex_together", "protection": false})).unwrap();
        assert!(matches!(
            off,
            UserAction::SexTogether {
                protection: false,
                ..
            }
        ));
        for with in [
            json!({"type": "sex_together"}),
            json!({"type": "sex_together", "protection": true}),
            json!({"type": "sex_together", "protection": null}),
        ] {
            assert_eq!(
                sex_dto(with.clone()).unwrap(),
                UserAction::sex_together(),
                "{with}"
            );
        }
        // On another action the field is ignored, as `ignore_orientation` is.
        assert_eq!(
            sex_dto(json!({"type": "kiss", "protection": false})).unwrap(),
            UserAction::Kiss
        );
        assert!(sex_dto(json!({"type": "sex_together", "protection": "no"})).is_err());
        // The history view returns it as sent, and nothing for a plain row.
        let stored = json!({
            "type": "sex_together", "protection": false, "fkk": true, "response": "refuse"
        });
        let v =
            serde_json::to_value(UserActionView::from_metadata_action(&stored).expect("parses"))
                .unwrap();
        assert_eq!(v["protection"], json!(false), "{v}");
        assert_eq!(v["fkk"], json!(true), "{v}");
        assert_eq!(v["response"], json!("refuse"), "{v}");
        let plain = serde_json::to_value(
            UserActionView::from_metadata_action(&json!({"type": "sex_together"})).expect("parses"),
        )
        .unwrap();
        assert!(plain.get("protection").is_none(), "{plain}");
    }

    #[test]
    fn the_history_view_reads_an_action_that_names_its_source() {
        let stored = serde_json::json!({
            "type": "kiss", "response": "accept", "decided_by": "judge"
        });
        let view = UserActionView::from_metadata_action(&stored).expect("parses");
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            serde_json::json!({"type": "kiss", "response": "accept"})
        );
    }

    /// §5.1: each malformed name is refused.
    #[test]
    fn sex_together_rejects_bad_names() {
        let long = "姿".repeat(MAX_ACTION_TEXT_CHARS + 1);
        for (why, action) in [
            (
                "both fields",
                json!({"type": "sex_together", "name": "姿势甲", "name_base64": b64(b"x")}),
            ),
            (
                "not base64",
                json!({"type": "sex_together", "name_base64": "!!!"}),
            ),
            (
                "not UTF-8",
                json!({"type": "sex_together", "name_base64": b64(&[0xff, 0xfe])}),
            ),
            (
                "too long after decoding",
                json!({"type": "sex_together", "name_base64": b64(long.as_bytes())}),
            ),
            ("blank", json!({"type": "sex_together", "name": "   "})),
        ] {
            assert!(sex_dto(action).is_err(), "{why}");
        }
    }

    /// §5.2: every clothing shape.
    #[test]
    fn sex_together_reads_every_clothing_shape() {
        use eros_engine_core::types::{RemainClothing, SideClothing, UserAction};
        let clothing =
            |rc: Value| match sex_dto(json!({"type": "sex_together", "remain_clothing": rc}))
                .unwrap()
            {
                UserAction::SexTogether {
                    remain_clothing, ..
                } => remain_clothing,
                other => panic!("{other:?}"),
            };
        assert_eq!(clothing(json!(false)), RemainClothing::Flag(false));
        assert_eq!(clothing(json!(true)), RemainClothing::Flag(true));
        assert_eq!(
            clothing(json!({"active": "full_naked", "passive": "half_naked"})),
            RemainClothing::Sides {
                active: Some(SideClothing::FullNaked),
                passive: Some(SideClothing::HalfNaked),
            }
        );
        assert_eq!(
            clothing(json!({"active": {"custom": "只穿袜子"},
                            "passive": {"custom_base64": b64("只穿袜子".as_bytes())}})),
            RemainClothing::Sides {
                active: Some(SideClothing::Custom("只穿袜子".into())),
                passive: Some(SideClothing::Custom("只穿袜子".into())),
            }
        );
        assert_eq!(
            clothing(json!({"passive": "half_naked"})),
            RemainClothing::Sides {
                active: None,
                passive: Some(SideClothing::HalfNaked),
            }
        );
        assert!(sex_dto(json!({"type": "sex_together",
                               "remain_clothing": {"active": {"custom_base64": "!!!"}}}))
        .is_err());
    }

    /// §5.1: a clothing object with an unknown key is malformed, not "both
    /// sides absent".
    #[test]
    fn sex_together_rejects_unknown_clothing_keys() {
        for rc in [
            json!({"actve": "half_naked"}),
            json!({"custom": "只穿袜子"}),
            json!({"active": "half_naked", "extra": true}),
        ] {
            assert!(
                sex_dto(json!({"type": "sex_together", "remain_clothing": rc.clone()})).is_err(),
                "{rc}"
            );
        }
    }

    /// §5.3: a read returns the act and custom clothing as base64 only,
    /// whatever was sent; an old plain row still reads.
    #[test]
    fn the_history_view_returns_the_act_as_base64() {
        let stored = json!({
            "type": "sex_together", "name": "姿势甲",
            "remain_clothing": {"active": {"custom": "只穿袜子"}, "passive": "half_naked"},
            "response": "accept"
        });
        let view = UserActionView::from_metadata_action(&stored).expect("parses");
        let v = serde_json::to_value(&view).unwrap();
        assert_eq!(v["name_base64"], json!(b64("姿势甲".as_bytes())), "{v}");
        assert!(v.get("name").is_none(), "{v}");
        assert_eq!(
            v["remain_clothing"]["active"],
            json!({"custom_base64": b64("只穿袜子".as_bytes())}),
            "{v}"
        );
        assert_eq!(v["remain_clothing"]["passive"], json!("half_naked"), "{v}");
        assert!(!v.to_string().contains("姿势甲"), "{v}");
        let old = UserActionView::from_metadata_action(&json!({"type": "sex_together"}))
            .expect("an old row parses");
        assert_eq!(
            serde_json::to_value(&old).unwrap(),
            json!({"type": "sex_together"})
        );
    }

    fn invite(n: u32, place: &str, content: &str) -> Value {
        json!({
            "content": "",
            "client_msg_id": msg_id(n),
            "action": {"type": "date", "duration": "short", "place": place, "content": content},
        })
    }

    /// A user, its instance and the instance's text session.
    async fn home(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id =
            crate::routes::companion::testutil::seed_session(pool, user_id, instance_id).await;
        (user_id, instance_id, session_id)
    }

    /// Spec 2026-11-27-passion-group-design.md §5.1: a malformed
    /// `sex_together` is a 422 on the send route.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn sex_action_is_validated(pool: PgPool) {
        use crate::routes::companion::testutil::send_request;
        let (user_id, _, session_id) = home(&pool).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);
        for (n, action) in [
            json!({"type": "sex_together", "name": "姿势甲", "name_base64": b64(b"x")}),
            json!({"type": "sex_together", "name_base64": "!!!"}),
            json!({"type": "sex_together", "name_base64": b64(&[0xff, 0xfe])}),
        ]
        .into_iter()
        .enumerate()
        {
            let body =
                json!({"content": "", "client_msg_id": msg_id(40 + n as u32), "action": action});
            let (status, resp) = send_request(&mut app, async_send(session_id, &token, body)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{action}: {resp}");
            assert_eq!(resp["code"], "unprocessable", "{action}: {resp}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn date_action_is_validated(pool: PgPool) {
        use crate::routes::companion::testutil::{send_request, session_footprint};
        let (user_id, _, session_id) = home(&pool).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);

        let bad = [
            ("blank place", invite(1, "   ", "吃饭")),
            ("place of 41 chars", invite(2, &"a".repeat(41), "吃饭")),
            ("content of 121 chars", invite(3, "海边", &"a".repeat(121))),
            (
                "no duration",
                json!({"content": "", "client_msg_id": msg_id(4),
                       "action": {"type": "date", "place": "海边", "content": "吃饭"}}),
            ),
            (
                "an unknown duration",
                json!({"content": "", "client_msg_id": msg_id(5),
                       "action": {"type": "date", "duration": "long", "place": "海边", "content": "吃饭"}}),
            ),
            ("a line break", invite(6, "海边", "吃饭\n喝酒")),
        ];
        for (why, body) in bad {
            let (status, resp) = send_request(&mut app, async_send(session_id, &token, body)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{why}: {resp}");
            // An unknown duration never reaches the validator: the body fails
            // to deserialize, a plain-text 422.
            if why != "an unknown duration" {
                assert_eq!(resp["code"], "unprocessable", "{why}: {resp}");
            }
        }
        assert_eq!(session_footprint(&pool, session_id).await, (0, 0, 0));

        // The limits themselves are accepted, counted in characters.
        for (n, place, content) in [
            (7, "a".repeat(40), "b".repeat(120)),
            (8, "海".repeat(40), "饭".repeat(120)),
        ] {
            let (status, resp) = send_request(
                &mut app,
                async_send(session_id, &token, invite(n, &place, &content)),
            )
            .await;
            assert_eq!(status, StatusCode::ACCEPTED, "{place}: {resp}");
            assert_eq!(resp["status"], "queued");
        }
        let (messages, queued, _) = session_footprint(&pool, session_id).await;
        assert_eq!((messages, queued), (2, 2));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_date_in_a_voice_or_group_session_is_wrong_channel(pool: PgPool) {
        use crate::routes::companion::testutil::{seed_group_session, send_request};
        let (user_id, instance_id, _) = home(&pool).await;
        let voice: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'voice') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let group = seed_group_session(&pool, user_id).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);
        for (n, session_id) in [(1, voice), (2, group)] {
            let (status, resp) = send_request(
                &mut app,
                stream_send(session_id, &token, invite(n, "海边", "吃饭"), &[]),
            )
            .await;
            assert_eq!(status, StatusCode::CONFLICT, "{resp}");
            assert_eq!(resp["code"], "wrong_channel");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_date_on_a_byoc_session_is_refused(pool: PgPool) {
        use crate::routes::companion::testutil::{send_request, session_footprint};
        let user_id = Uuid::new_v4();
        let (session_id, key) = byoc_session(&pool, user_id).await;
        let mut app = build_router(byoc_state(pool.clone(), "http://127.0.0.1:1"));
        let mut body = invite(1, "海边", "吃饭");
        body["character"] = json!(marker_card(&key));
        let (status, resp) = send_request(
            &mut app,
            stream_send(session_id, &mint_jwt(user_id), body, &WITH_BYOC_SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");
        assert_eq!(resp["code"], "byoc_unsupported");
        assert_eq!(session_footprint(&pool, session_id).await, (0, 0, 0));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_date_while_a_choice_waits_is_refused(pool: PgPool) {
        use crate::routes::companion::testutil::{seed_session, send_request, session_footprint};
        let (user_id, instance_id, session_id) = home(&pool).await;
        // The question waits in another session of the instance.
        let other = seed_session(&pool, user_id, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, tier_gap, asked_at) \
             VALUES ($1, 'ask_for_space', 3, now() - interval '1 hour')",
        )
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);

        let (status, resp) = send_request(
            &mut app,
            async_send(session_id, &token, invite(1, "海边", "吃饭")),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["code"], "choice_pending");
        assert_eq!(resp["user_message"], "对方还在等你回答之前的事");
        assert_eq!(session_footprint(&pool, session_id).await, (0, 0, 0));

        // Only the invitation waits: she can still be talked to.
        let (status, resp) = send_request(&mut app, async_send(session_id, &token, chat(2))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{resp}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn main_chat_sends_are_refused_during_a_date(pool: PgPool) {
        use crate::routes::companion::testutil::{
            seed_date, seed_session, send_request, session_footprint,
        };
        let (user_id, instance_id, session_id) = home(&pool).await;
        let second = seed_session(&pool, user_id, instance_id).await;
        let voice: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'voice') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        seed_date(&pool, session_id, user_id, instance_id, chrono::Utc::now()).await;
        let before = (
            session_footprint(&pool, session_id).await,
            session_footprint(&pool, second).await,
        );
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);

        for (n, to) in [(1, session_id), (2, second)] {
            let (status, resp) = send_request(&mut app, async_send(to, &token, chat(n))).await;
            assert_eq!(status, StatusCode::CONFLICT, "{resp}");
            assert_eq!(resp["code"], "activity_in_progress");
            assert_eq!(resp["user_message"], "你们正在约会中");
            let (status, resp) =
                send_request(&mut app, stream_send(to, &token, chat(n + 10), &[])).await;
            assert_eq!(status, StatusCode::CONFLICT, "{resp}");
            assert_eq!(resp["code"], "activity_in_progress");
        }
        assert_eq!(
            before,
            (
                session_footprint(&pool, session_id).await,
                session_footprint(&pool, second).await
            ),
            "a refused send writes nothing"
        );

        // A voice session is not paused: the text route turns it away for its
        // channel, not for the date.
        let (status, resp) = send_request(&mut app, async_send(voice, &token, chat(3))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["code"], "wrong_channel");
    }

    /// The invitation's own retry: the date her accept opened is running, and
    /// the send under the same `client_msg_id` still gets what was stored.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_retry_of_the_invitation_is_replayed_while_the_date_runs(pool: PgPool) {
        use crate::routes::companion::testutil::{
            read_sse, seed_accepted_invitation, send_request, session_footprint,
        };
        let (user_id, instance_id, session_id) = home(&pool).await;
        seed_accepted_invitation(&pool, session_id, user_id, instance_id, &msg_id(1)).await;
        let before = session_footprint(&pool, session_id).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);

        let resp = app
            .call(stream_send(
                session_id,
                &token,
                invite(1, "海边", "散步"),
                &[],
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let frames = read_sse(resp).await;
        assert!(
            frames.iter().any(|f| f.to_string().contains("好呀")),
            "{frames:?}"
        );
        assert_eq!(
            frames.last().map(|f| f["type"].clone()),
            Some(json!("final")),
            "{frames:?}"
        );
        assert_eq!(session_footprint(&pool, session_id).await, before);

        // A message of its own is still turned away.
        let (status, resp) =
            send_request(&mut app, stream_send(session_id, &token, chat(2), &[])).await;
        assert_eq!(status, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["code"], "activity_in_progress");
    }

    /// A retry reads what is stored whatever state the date is in: the clock
    /// ran out, and neither the sub-session's nor the parent's retry is
    /// refused or settles anything.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_retry_is_replayed_after_the_date_ran_out(pool: PgPool) {
        use crate::routes::companion::testutil::{
            seed_answered_turn, seed_date, send_request, session_footprint,
        };
        let (user_id, instance_id, session_id) = home(&pool).await;
        let date = seed_date(
            &pool,
            session_id,
            user_id,
            instance_id,
            chrono::Utc::now() - chrono::Duration::hours(3),
        )
        .await;
        seed_answered_turn(&pool, date.sub_session_id, &msg_id(1), None).await;
        seed_answered_turn(&pool, session_id, &msg_id(2), None).await;
        let before = (
            session_footprint(&pool, date.sub_session_id).await,
            session_footprint(&pool, session_id).await,
        );
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);

        for (id, to) in [(1, date.sub_session_id), (2, session_id)] {
            let (status, resp) = send_request(&mut app, async_send(to, &token, chat(id))).await;
            assert_eq!(status, StatusCode::OK, "{resp}");
            assert_eq!(resp["status"], "already_completed");
        }
        assert_eq!(
            before,
            (
                session_footprint(&pool, date.sub_session_id).await,
                session_footprint(&pool, session_id).await
            )
        );
        let settled: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT settled_at FROM engine.activities WHERE id = $1")
                .bind(date.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(settled, None, "a retry settles nothing");

        // A new message to the sub-session is still refused.
        let (status, resp) =
            send_request(&mut app, async_send(date.sub_session_id, &token, chat(3))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["code"], "activity_ended");
    }

    /// A date turn's replay carries the lingering state the live turn read:
    /// the parent's, here coffee she took in the main chat before the date.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_date_turn_replays_the_parents_effects(pool: PgPool) {
        use crate::routes::companion::testutil::{read_sse, seed_answered_turn, seed_date};
        let (user_id, instance_id, session_id) = home(&pool).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, now() - interval '1 minute')",
        )
        .bind(session_id)
        .bind(json!({"action": {
            "type": "give", "item": "coffee", "quantity": 5, "response": "accept"
        }}))
        .execute(&pool)
        .await
        .unwrap();
        let date = seed_date(&pool, session_id, user_id, instance_id, chrono::Utc::now()).await;
        seed_answered_turn(&pool, date.sub_session_id, &msg_id(1), None).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let token = mint_jwt(user_id);

        let resp = app
            .call(stream_send(date.sub_session_id, &token, chat(1), &[]))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let frames = read_sse(resp).await;
        let body = frames
            .iter()
            .find(|f| f["type"] == "body_state")
            .unwrap_or_else(|| panic!("a body_state frame: {frames:?}"));
        assert_eq!(body["effects"][0]["item"], "coffee", "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_sub_session_accepts_sends_only_while_the_date_runs(pool: PgPool) {
        use crate::routes::companion::testutil::{seed_date, send_request, session_footprint};
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));

        // Running: a plain send is queued; a second invitation is refused.
        let (user_id, instance_id, session_id) = home(&pool).await;
        let token = mint_jwt(user_id);
        let date = seed_date(&pool, session_id, user_id, instance_id, chrono::Utc::now()).await;
        let (status, resp) =
            send_request(&mut app, async_send(date.sub_session_id, &token, chat(1))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{resp}");
        assert_eq!(resp["status"], "queued");
        assert_eq!(
            session_footprint(&pool, date.sub_session_id).await,
            (1, 1, 0)
        );
        let (status, resp) = send_request(
            &mut app,
            async_send(date.sub_session_id, &token, invite(2, "海边", "吃饭")),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["code"], "activity_in_progress");
        assert_eq!(
            session_footprint(&pool, date.sub_session_id).await,
            (1, 1, 0)
        );

        // Over on the clock: nothing is taken, and the send does not settle it.
        let (user_id, instance_id, session_id) = home(&pool).await;
        let token = mint_jwt(user_id);
        let over = seed_date(
            &pool,
            session_id,
            user_id,
            instance_id,
            chrono::Utc::now() - chrono::Duration::hours(3),
        )
        .await;
        let (status, resp) =
            send_request(&mut app, async_send(over.sub_session_id, &token, chat(3))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["code"], "activity_ended");
        assert_eq!(resp["user_message"], "这次约会已经结束");
        assert_eq!(
            session_footprint(&pool, over.sub_session_id).await,
            (0, 0, 0)
        );
        let settled: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT settled_at FROM engine.activities WHERE id = $1")
                .bind(over.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(settled, None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_main_chat_send_after_the_clock_settles_then_runs(pool: PgPool) {
        use crate::pipeline::activity::tests::{
            judge_mock, judged, scene, with_judge, JUDGE_REPLY,
        };
        use crate::routes::companion::testutil::send_request;
        // One judge call: the second send finds the date already settled.
        let mock = judge_mock(judged(JUDGE_REPLY), 1).await;
        let s = scene(
            with_judge(crate::routes::companion::test_state(pool.clone()), &mock),
            2,
        )
        .await;
        // The date ended two hours ago on this clock, whatever it reads now.
        sqlx::query(
            "UPDATE engine.persona_events \
                SET started_at = now() - interval '3 hours', ends_at = now() - interval '2 hours' \
              WHERE id = $1",
        )
        .bind(s.activity.event_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut app = build_router(s.state.clone());
        let token = mint_jwt(s.user_id);

        let (status, resp) =
            send_request(&mut app, async_send(s.session_id, &token, chat(1))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{resp}");
        let turn: Uuid = resp["user_message_id"].as_str().unwrap().parse().unwrap();

        let settled_at: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT settled_at FROM engine.activities WHERE id = $1")
                .bind(s.activity.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(settled_at.is_some(), "the send settled the date");
        // Settled first: the date's affinity row predates the turn's own row.
        let (settled_row, turn_row): (
            chrono::DateTime<chrono::Utc>,
            chrono::DateTime<chrono::Utc>,
        ) = sqlx::query_as(
            "SELECT (SELECT e.created_at FROM engine.companion_affinity_events e \
                           JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                          WHERE a.session_id = $1 AND e.event_type = 'activity'), \
                        (SELECT sent_at FROM engine.chat_messages WHERE id = $2)",
        )
        .bind(s.session_id)
        .bind(turn)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(settled_row < turn_row, "{settled_row} < {turn_row}");

        // Settled once: the next send is an ordinary turn.
        let (status, resp) =
            send_request(&mut app, async_send(s.session_id, &token, chat(2))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{resp}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_send_while_the_ended_date_is_being_settled_is_refused(pool: PgPool) {
        use crate::routes::companion::testutil::{seed_date, send_request, session_footprint};
        let (user_id, instance_id, session_id) = home(&pool).await;
        let date = seed_date(
            &pool,
            session_id,
            user_id,
            instance_id,
            chrono::Utc::now() - chrono::Duration::hours(3),
        )
        .await;
        // Another caller holds the claim.
        sqlx::query("UPDATE engine.activities SET settle_claimed_at = now() WHERE id = $1")
            .bind(date.id)
            .execute(&pool)
            .await
            .unwrap();
        let before = session_footprint(&pool, session_id).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (status, resp) = send_request(
            &mut app,
            async_send(session_id, &mint_jwt(user_id), chat(1)),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["code"], "activity_settling");
        assert_eq!(session_footprint(&pool, session_id).await, before);
    }
}

#[cfg(test)]
mod validate_payload_tests {
    use super::*;
    use eros_engine_core::types::{GivenItem, UserAction};

    fn base() -> StreamSendRequest {
        StreamSendRequest {
            content: "hi".into(),
            client_msg_id: "01J0000000000000000000000A".into(),
            prompt_traits: None,
            audit: None,
            tier: None,
            memory_scope: None,
            affinity_scope: None,
            image_url: None,
            image: None,
            reply_to_message_id: None,
            user_timezone: None,
            user_country: None,
            user_region: None,
            user_language: None,
            user_gender: None,
            action: None,
            byok: None,
            outfit: None,
            character: None,
            web_search: false,
        }
    }

    #[test]
    fn empty_content_ok_with_image() {
        let mut r = base();
        r.content = String::new();
        r.image_url = Some("https://x/y.png".into());
        assert!(validate_payload(&r).is_ok());
    }

    #[test]
    fn empty_content_rejected_without_image_or_action() {
        let mut r = base();
        r.content = String::new();
        assert!(validate_payload(&r).is_err());
    }

    #[test]
    fn bad_image_url_scheme_rejected() {
        let mut r = base();
        r.image_url = Some("ftp://x/y.png".into());
        assert!(validate_payload(&r).is_err());
    }

    #[test]
    fn good_https_image_url_ok() {
        let mut r = base();
        r.image_url = Some("https://x/y.png".into());
        assert!(validate_payload(&r).is_ok());
    }

    #[test]
    fn http_scheme_image_url_ok() {
        let mut r = base();
        r.image_url = Some("http://x/y.png".into());
        assert!(validate_payload(&r).is_ok());
    }

    #[test]
    fn over_length_image_url_rejected() {
        let mut r = base();
        // 2048 is the max; build a URL longer than that.
        let long = format!("https://x/{}", "a".repeat(MAX_IMAGE_URL_LEN));
        assert!(long.len() > MAX_IMAGE_URL_LEN);
        r.image_url = Some(long);
        assert!(validate_payload(&r).is_err());
    }

    #[test]
    fn image_url_no_host_rejected() {
        let mut r = base();
        r.content = String::new();
        r.image_url = Some("https://".into());
        assert!(validate_payload(&r).is_err());
    }

    #[test]
    fn image_url_whitespace_host_rejected() {
        let mut r = base();
        r.image_url = Some("https:// example.com/y.png".into());
        assert!(validate_payload(&r).is_err());
    }

    #[test]
    fn image_url_is_valid_unit() {
        assert!(image_url_is_valid("https://x/y.png"));
        assert!(image_url_is_valid("http://example.com/a.jpg"));
        assert!(!image_url_is_valid("https://"));
        assert!(!image_url_is_valid("http:// "));
        assert!(!image_url_is_valid("ftp://x/y.png"));
        assert!(!image_url_is_valid(""));
        assert!(!image_url_is_valid("https://example.com/a b.png"));
    }

    #[test]
    fn image_url_with_space_in_path_rejected() {
        let mut r = base();
        r.image_url = Some("https://example.com/a b.png".into());
        assert!(validate_payload(&r).is_err());
    }

    fn minimal_req() -> StreamSendRequest {
        StreamSendRequest {
            content: "hi".into(),
            client_msg_id: "01J0000000000000000000000A".into(),
            prompt_traits: None,
            audit: None,
            tier: None,
            memory_scope: None,
            affinity_scope: None,
            image_url: None,
            image: None,
            reply_to_message_id: None,
            user_timezone: None,
            user_country: None,
            user_region: None,
            user_language: None,
            user_gender: None,
            action: None,
            byok: None,
            outfit: None,
            character: None,
            web_search: false,
        }
    }

    #[test]
    fn image_capability_rejects_force_without_composer() {
        let mut req = minimal_req();
        req.image = Some(ImageReplyParams {
            force: true,
            ..Default::default()
        });
        let cfg = eros_engine_llm::model_config::ModelConfig::default();
        assert!(validate_image_capability(&req, &cfg).is_err());
    }

    #[test]
    fn image_capability_allows_force_with_composer() {
        let mut req = minimal_req();
        req.image = Some(ImageReplyParams {
            force: true,
            ..Default::default()
        });
        let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(
            "[tasks.chat_image_prompt_compose]\nmodel = \"composer\"\n",
        )
        .unwrap();
        assert!(validate_image_capability(&req, &cfg).is_ok());
    }

    #[test]
    fn image_capability_ignores_unforced_image_block() {
        let mut req = minimal_req();
        req.image = Some(ImageReplyParams::default());
        let cfg = eros_engine_llm::model_config::ModelConfig::default();
        assert!(validate_image_capability(&req, &cfg).is_ok());
    }

    #[test]
    fn validate_rejects_forced_image_with_empty_content() {
        // spec 2026-08-03 §2.3: the force+image_only empty-content exemption is
        // gone — content follows the ordinary non-empty rule on forced turns.
        let mut req = minimal_req();
        req.content = String::new();
        req.image = Some(ImageReplyParams {
            force: true,
            ..Default::default()
        });
        assert!(validate_payload(&req).is_err());
    }

    #[test]
    fn leftover_mode_key_deserializes_and_is_ignored() {
        // Consumers may still send the deleted `mode` field; no
        // deny_unknown_fields, so it must parse and change nothing (spec §1).
        let p: ImageReplyParams =
            serde_json::from_str(r#"{"force":true,"mode":"image_only"}"#).unwrap();
        assert!(p.force);
    }

    #[test]
    fn validate_rejects_bad_aspect() {
        let mut req = minimal_req();
        req.image = Some(ImageReplyParams {
            aspect_ratio: Some("2:5".into()),
            ..Default::default()
        });
        assert!(validate_payload(&req).is_err());
    }

    /// Spec 2026-12-29-image-style-text-design.md §3.
    #[test]
    fn style_text_is_folded_and_at_most_300_characters() {
        for (text, folded) in [
            (None, None),
            (Some(" \n\t "), None),
            (
                Some("  水彩\n\n[画幅]\t1:1  纸纹 "),
                Some("水彩 [画幅] 1:1 纸纹"),
            ),
        ] {
            assert_eq!(folded_style_text(text).as_deref(), folded, "{text:?}");
        }
        let with = |text: String| {
            let mut req = minimal_req();
            req.image = Some(ImageReplyParams {
                style_text: Some(text),
                ..Default::default()
            });
            validate_payload(&req)
        };
        assert!(with("彩".repeat(300)).is_ok());
        assert!(with(format!("  {}\n", "彩".repeat(300))).is_ok());
        assert!(matches!(
            with("彩".repeat(301)),
            Err(AppError::StreamPre(e)) if e.status == StatusCode::UNPROCESSABLE_ENTITY
        ));
    }

    /// An async turn keeps it with the queued parameters; without it their
    /// JSON is as before.
    #[test]
    fn style_text_survives_the_queue() {
        let params = ImageReplyParams {
            style_text: Some("水彩".into()),
            ..Default::default()
        };
        let stored = serde_json::to_value(&params).unwrap();
        let back: ImageReplyParams = serde_json::from_value(stored).unwrap();
        assert_eq!(back.style_text.as_deref(), Some("水彩"));
        let plain = serde_json::to_value(ImageReplyParams::default()).unwrap();
        assert!(plain.get("style_text").is_none(), "{plain}");
    }

    fn give(name: Option<&str>, quantity: Option<u32>) -> UserActionDto {
        UserActionDto {
            kind: UserActionKind::Give,
            item: Some(GivenItemDto::Alcohol),
            item_kind: None,
            name: name.map(String::from),
            name_base64: None,
            style: None,
            active: None,
            remain_clothing: None,
            ignore_orientation: None,
            protection: None,
            quantity,
            text: None,
            amount_usd: None,
            duration: None,
            place: None,
            content: None,
            fkk: None,
            accessory: None,
        }
    }

    fn bare(kind: UserActionKind) -> UserActionDto {
        UserActionDto {
            kind,
            item: None,
            item_kind: None,
            name: None,
            name_base64: None,
            style: None,
            active: None,
            remain_clothing: None,
            ignore_orientation: None,
            protection: None,
            quantity: None,
            text: None,
            amount_usd: None,
            duration: None,
            place: None,
            content: None,
            fkk: None,
            accessory: None,
        }
    }

    #[test]
    fn empty_content_ok_with_an_action() {
        let mut r = base();
        r.content = String::new();
        r.action = Some(bare(UserActionKind::Kiss));
        assert!(validate_payload(&r).is_ok());
    }

    #[test]
    fn action_with_image_allowed() {
        let mut r = base();
        r.image_url = Some("https://x/y.png".into());
        r.action = Some(bare(UserActionKind::Touch));
        assert!(validate_payload(&r).is_ok());
    }

    #[test]
    fn give_converts_with_default_quantity_and_trimmed_name() {
        let a = give(Some("  威士忌 "), None).to_core().unwrap();
        assert_eq!(
            a,
            UserAction::Give {
                item: GivenItem::Alcohol,
                name: Some("威士忌".into()),
                quantity: 1
            }
        );
    }

    #[test]
    fn give_bounds() {
        assert!(give(None, Some(0)).to_core().is_err());
        assert!(give(None, Some(100)).to_core().is_err());
        assert!(give(None, Some(99)).to_core().is_ok());
        assert!(give(Some("   "), None).to_core().is_err(), "blank name");
        assert!(
            give(Some("酒".repeat(33).as_str()), None)
                .to_core()
                .is_err(),
            "33 chars"
        );
        assert!(
            give(Some("酒".repeat(32).as_str()), None).to_core().is_ok(),
            "32 chars, 96 bytes"
        );
        assert!(give(Some("a\nb"), None).to_core().is_err(), "newline");
        assert!(
            give(Some("a\u{2028}b"), None).to_core().is_err(),
            "line separator"
        );
        let mut no_item = give(None, None);
        no_item.item = None;
        assert!(no_item.to_core().is_err(), "give requires item");
    }

    #[test]
    fn give_accepts_every_category_and_maps_it_one_to_one() {
        for (wire, item) in [
            ("cigarette", GivenItem::Cigarette),
            ("alcohol", GivenItem::Alcohol),
            ("medicine", GivenItem::Medicine),
            ("food", GivenItem::Food),
            ("soft_drink", GivenItem::SoftDrink),
            ("tea", GivenItem::Tea),
            ("coffee", GivenItem::Coffee),
            ("herb", GivenItem::Herb),
            ("watch", GivenItem::Watch),
            ("gem", GivenItem::Gem),
            ("gold", GivenItem::Gold),
            ("camera", GivenItem::Camera),
            ("antique", GivenItem::Antique),
            ("artwork", GivenItem::Artwork),
            ("handmade", GivenItem::Handmade),
            ("credit_card", GivenItem::CreditCard),
            ("flower", GivenItem::Flower),
            ("cuisine", GivenItem::Cuisine),
            ("dessert", GivenItem::Dessert),
            ("soup", GivenItem::Soup),
            ("jewelry", GivenItem::Jewelry),
            ("car", GivenItem::Car),
            ("motorcycle", GivenItem::Motorcycle),
            ("boat", GivenItem::Boat),
            ("horse", GivenItem::Horse),
            ("ice_treat", GivenItem::IceTreat),
            ("milk_tea", GivenItem::MilkTea),
            ("bicycle", GivenItem::Bicycle),
            ("sports_car", GivenItem::SportsCar),
            ("off_road_vehicle", GivenItem::OffRoadVehicle),
            ("truck", GivenItem::Truck),
            ("necklace", GivenItem::Necklace),
            ("handbag", GivenItem::Handbag),
            ("book", GivenItem::Book),
            ("knife", GivenItem::Knife),
            ("gun", GivenItem::Gun),
            ("instrument", GivenItem::Instrument),
            ("cassette", GivenItem::Cassette),
            ("cd", GivenItem::Cd),
            ("vinyl", GivenItem::Vinyl),
            ("shoes", GivenItem::Shoes),
        ] {
            let dto: UserActionDto =
                serde_json::from_value(serde_json::json!({"type": "give", "item": wire}))
                    .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(
                dto.to_core().unwrap(),
                UserAction::Give {
                    item,
                    name: None,
                    quantity: 1
                },
                "{wire}"
            );
            assert_eq!(GivenItemDto::from(item), dto.item.unwrap(), "{wire}");
        }
    }

    /// Cash is a `tip` now: a request is refused before the stream opens,
    /// and a stored give of it still comes back from history (spec
    /// 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
    /// design.md §4.3).
    #[test]
    fn give_refuses_cash_but_history_still_returns_it() {
        let dto: UserActionDto =
            serde_json::from_value(serde_json::json!({"type": "give", "item": "cash"}))
                .expect("the enum still parses cash");
        assert_eq!(
            dto.to_core().unwrap_err(),
            "action.item cash is not accepted; use tip"
        );
        let stored = serde_json::json!({"type": "give", "item": "cash", "quantity": 3, "response": "accept"});
        let view = UserActionView::from_metadata_action(&stored).expect("a stored cash give reads");
        assert_eq!(serde_json::to_value(&view).unwrap(), stored);
        assert_eq!(GivenItemDto::from(GivenItem::Cash), GivenItemDto::Cash);
    }

    #[test]
    fn give_rejects_an_unknown_item() {
        assert!(serde_json::from_value::<UserActionDto>(
            serde_json::json!({"type": "give", "item": "lighter"})
        )
        .is_err());
    }

    #[test]
    fn custom_requires_text_within_bounds() {
        let mut c = bare(UserActionKind::Custom);
        assert!(c.to_core().is_err(), "custom requires text");
        c.text = Some("捏了捏你的脸".into());
        assert_eq!(
            c.to_core().unwrap(),
            UserAction::Custom {
                text: "捏了捏你的脸".into()
            }
        );
        c.text = Some("x".repeat(101));
        assert!(c.to_core().is_err());
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §8.1: `text` is validated as `custom`'s is.
    #[test]
    fn custom_together_requires_text_within_bounds() {
        let mut c = bare(UserActionKind::CustomTogether);
        assert!(c.to_core().is_err(), "custom_together requires text");
        c.text = Some(String::new());
        assert!(c.to_core().is_err(), "empty");
        c.text = Some("   ".into());
        assert!(c.to_core().is_err(), "blank after trim");
        c.text = Some("x".repeat(101));
        assert!(c.to_core().is_err(), "101 chars");
        c.text = Some("去海边\n放烟花".into());
        assert!(c.to_core().is_err(), "a line break");
        c.text = Some("去海边\u{2028}放烟花".into());
        assert!(c.to_core().is_err(), "a line separator");
        c.text = Some("x".repeat(100));
        assert!(c.to_core().is_ok(), "100 chars");
        c.text = Some("  去海边放烟花 ".into());
        assert_eq!(
            c.to_core().unwrap(),
            UserAction::CustomTogether {
                text: "去海边放烟花".into()
            }
        );
        // On the wire, and as history reports it.
        let dto: UserActionDto = serde_json::from_value(
            serde_json::json!({"type": "custom_together", "text": "去海边放烟花"}),
        )
        .unwrap();
        assert_eq!(dto.kind, UserActionKind::CustomTogether);
        let view = UserActionView::from_metadata_action(&serde_json::json!(
            {"type": "custom_together", "text": "去海边放烟花", "response": "accept"}
        ))
        .expect("history parses a stored custom_together");
        assert_eq!(view.response, Some(ActionResponseDto::Accept));
        assert_eq!(view.action.text.as_deref(), Some("去海边放烟花"));
    }

    #[test]
    fn the_five_new_actions_map_one_to_one() {
        for (wire, want) in [
            ("pat", UserAction::Pat),
            ("photo", UserAction::Photo),
            ("bluff", UserAction::Bluff),
            ("threaten", UserAction::Threaten),
            ("trick", UserAction::Trick),
            ("strip", UserAction::Strip),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
        }
        let view = UserActionView::from_metadata_action(
            &serde_json::json!({"type": "threaten", "response": "refuse"}),
        )
        .expect("history parses a stored threaten");
        assert_eq!(view.response, Some(ActionResponseDto::Refuse));
        assert_eq!(view.action.kind, UserActionKind::Threaten);
    }

    /// Spec 2026-11-19-vehicles-actions-species-design.md §4.
    #[test]
    fn the_eye_and_dance_actions_map_one_to_one() {
        for (wire, want) in [
            ("wink", UserAction::Wink),
            ("blink", UserAction::Blink),
            ("ask_dancing", UserAction::ask_dancing()),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
        }
        let view = UserActionView::from_metadata_action(
            &serde_json::json!({"type": "ask_dancing", "response": "accept"}),
        )
        .expect("history parses a stored ask_dancing");
        assert_eq!(view.response, Some(ActionResponseDto::Accept));
        assert_eq!(view.action.kind, UserActionKind::AskDancing);
    }

    /// Spec 2026-11-20-together-actions-state-in-picture-and-genome-routes-
    /// design.md §5.
    /// Spec 2026-11-23-hot-spring-fight-challenge-bet-design.md §4.
    #[test]
    fn hot_spring_fight_challenge_and_bet_map_one_to_one() {
        for (wire, kind, want) in [
            (
                "hot_spring_together",
                UserActionKind::HotSpringTogether,
                UserAction::HotSpringTogether,
            ),
            (
                "fight_together",
                UserActionKind::FightTogether,
                UserAction::FightTogether,
            ),
            (
                "challenge",
                UserActionKind::Challenge,
                UserAction::Challenge,
            ),
            ("bet", UserActionKind::Bet, UserAction::Bet),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({"type": wire, "response": "refuse"}),
            )
            .unwrap_or_else(|| panic!("history parses a stored {wire}"));
            assert_eq!(view.response, Some(ActionResponseDto::Refuse));
            assert_eq!(view.action.kind, kind);
        }
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §4.
    #[test]
    fn six_more_together_actions_map_one_to_one() {
        for (wire, kind, want) in [
            (
                "dance_together",
                UserActionKind::DanceTogether,
                UserAction::dance_together(),
            ),
            (
                "adventure_together",
                UserActionKind::AdventureTogether,
                UserAction::AdventureTogether,
            ),
            (
                "play_with_fire_together",
                UserActionKind::PlayWithFireTogether,
                UserAction::PlayWithFireTogether,
            ),
            (
                "sing_together",
                UserActionKind::SingTogether,
                UserAction::SingTogether,
            ),
            (
                "commit_crime_together",
                UserActionKind::CommitCrimeTogether,
                UserAction::CommitCrimeTogether,
            ),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({"type": wire, "response": "refuse"}),
            )
            .unwrap_or_else(|| panic!("history parses a stored {wire}"));
            assert_eq!(view.response, Some(ActionResponseDto::Refuse));
            assert_eq!(view.action.kind, kind);
        }
    }

    /// Spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-
    /// design.md §6.
    #[test]
    fn workout_swim_cycle_and_hike_map_one_to_one() {
        for (wire, kind, want) in [
            (
                "workout_together",
                UserActionKind::WorkoutTogether,
                UserAction::WorkoutTogether,
            ),
            (
                "swim_together",
                UserActionKind::SwimTogether,
                UserAction::SwimTogether,
            ),
            (
                "cycle_together",
                UserActionKind::CycleTogether,
                UserAction::CycleTogether,
            ),
            (
                "hike_together",
                UserActionKind::HikeTogether,
                UserAction::HikeTogether,
            ),
            // Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §6.
            (
                "fish_together",
                UserActionKind::FishTogether,
                UserAction::FishTogether,
            ),
            (
                "ride_horse_naked_together",
                UserActionKind::RideHorseNakedTogether,
                UserAction::RideHorseNakedTogether,
            ),
            // Spec 2026-11-27-together-action-groups-design.md §6.
            (
                "yoga_naked_together",
                UserActionKind::YogaNakedTogether,
                UserAction::YogaNakedTogether,
            ),
            (
                "hike_naked_together",
                UserActionKind::HikeNakedTogether,
                UserAction::HikeNakedTogether,
            ),
            (
                "hot_spring_naked_together",
                UserActionKind::HotSpringNakedTogether,
                UserAction::HotSpringNakedTogether,
            ),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({"type": wire, "response": "refuse"}),
            )
            .unwrap_or_else(|| panic!("history parses a stored {wire}"));
            assert_eq!(view.response, Some(ActionResponseDto::Refuse));
            assert_eq!(view.action.kind, kind);
        }
    }

    #[test]
    fn the_together_actions_map_one_to_one() {
        for (wire, kind, want) in [
            (
                "shower_together",
                UserActionKind::ShowerTogether,
                UserAction::ShowerTogether,
            ),
            // Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §3.
            (
                "body_wash_together",
                UserActionKind::BodyWashTogether,
                UserAction::BodyWashTogether,
            ),
            (
                "hot_tub_together",
                UserActionKind::HotTubTogether,
                UserAction::HotTubTogether,
            ),
            (
                "bath_together",
                UserActionKind::BathTogether,
                UserAction::BathTogether,
            ),
            (
                "sauna_together",
                UserActionKind::SaunaTogether,
                UserAction::SaunaTogether,
            ),
            // Spec 2026-11-23-twelve-together-actions-and-propose-design.md.
            (
                "toilet_together",
                UserActionKind::ToiletTogether,
                UserAction::ToiletTogether,
            ),
            (
                "smoke_together",
                UserActionKind::SmokeTogether,
                UserAction::SmokeTogether,
            ),
            (
                "fall_asleep_together",
                UserActionKind::FallAsleepTogether,
                UserAction::FallAsleepTogether,
            ),
            (
                "sex_together",
                UserActionKind::SexTogether,
                UserAction::sex_together(),
            ),
            (
                "walk_together",
                UserActionKind::WalkTogether,
                UserAction::WalkTogether,
            ),
            (
                "smoke_weed_together",
                UserActionKind::SmokeWeedTogether,
                UserAction::SmokeWeedTogether,
            ),
            (
                "jog_together",
                UserActionKind::JogTogether,
                UserAction::JogTogether,
            ),
            (
                "yoga_together",
                UserActionKind::YogaTogether,
                UserAction::YogaTogether,
            ),
            (
                "stargaze_together",
                UserActionKind::StargazeTogether,
                UserAction::StargazeTogether,
            ),
            (
                "ride_horse_together",
                UserActionKind::RideHorseTogether,
                UserAction::RideHorseTogether,
            ),
            (
                "streak_together",
                UserActionKind::StreakTogether,
                UserAction::StreakTogether,
            ),
            (
                "drink_together",
                UserActionKind::DrinkTogether,
                UserAction::DrinkTogether,
            ),
            ("propose", UserActionKind::Propose, UserAction::Propose),
            // Spec 2026-11-23-affinity-50-design.md §8.
            ("break_up", UserActionKind::BreakUp, UserAction::BreakUp),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({"type": wire, "response": "accept"}),
            )
            .unwrap_or_else(|| panic!("history parses a stored {wire}"));
            assert_eq!(view.response, Some(ActionResponseDto::Accept));
            assert_eq!(view.action.kind, kind);
        }
    }

    #[test]
    fn invalid_action_rejected_by_validate_payload() {
        let mut r = base();
        r.action = Some(give(None, Some(0)));
        assert!(validate_payload(&r).is_err());
    }

    #[test]
    fn outfit_validates_and_blank_reads_as_absent() {
        assert_eq!(validated_outfit(None).unwrap(), None);
        assert_eq!(validated_outfit(Some("   ")).unwrap(), None);
        assert_eq!(
            validated_outfit(Some("　红色旗袍　")).unwrap().as_deref(),
            Some("红色旗袍")
        );
        assert!(validated_outfit(Some(&"字".repeat(65))).is_err());
        assert!(validated_outfit(Some("红色\n旗袍")).is_err());

        let mut r = base();
        r.outfit = Some("字".repeat(65));
        assert!(validate_payload(&r).is_err());
        r.outfit = Some("红色旗袍".into());
        assert!(validate_payload(&r).is_ok());
    }

    #[test]
    fn user_row_metadata_carries_the_outfit_trimmed() {
        let mut r = base();
        r.outfit = Some(" 红色旗袍 ".into());
        assert_eq!(
            build_user_row_metadata(&r, None).unwrap()["outfit"],
            "红色旗袍"
        );
        r.outfit = Some("  ".into());
        let meta = build_user_row_metadata(&r, None);
        assert!(
            meta.as_ref().is_none_or(|m| m.get("outfit").is_none()),
            "{meta:?}"
        );
    }

    #[test]
    fn user_row_metadata_carries_the_validated_action() {
        let mut r = base();
        r.action = Some(give(Some("威士忌"), Some(2)));
        let meta = build_user_row_metadata(&r, None).unwrap();
        assert_eq!(
            meta["action"],
            serde_json::json!({"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 2})
        );
    }

    fn tip(amount: Option<f64>) -> UserActionDto {
        UserActionDto {
            kind: UserActionKind::Tip,
            item: None,
            item_kind: None,
            name: None,
            name_base64: None,
            style: None,
            active: None,
            remain_clothing: None,
            ignore_orientation: None,
            protection: None,
            quantity: None,
            text: None,
            amount_usd: amount,
            duration: None,
            place: None,
            content: None,
            fkk: None,
            accessory: None,
        }
    }

    #[test]
    fn tip_converts_within_bounds() {
        assert_eq!(
            tip(Some(20.0)).to_core().unwrap(),
            UserAction::Tip { amount_usd: 20.0 }
        );
        assert!(tip(None).to_core().is_err(), "tip requires amount_usd");
        for bad in [0.0, -5.0, 1_000_000_000.01, f64::NAN, f64::INFINITY] {
            assert!(tip(Some(bad)).to_core().is_err(), "{bad}");
        }
        assert!(tip(Some(0.01)).to_core().is_ok());
        assert!(
            tip(Some(1_000_000_000.0)).to_core().is_ok(),
            "the cap itself"
        );
    }

    fn gift(kind: Option<ItemKindDto>, name: Option<&str>) -> UserActionDto {
        UserActionDto {
            kind: UserActionKind::Gift,
            item: None,
            item_kind: kind,
            name: name.map(String::from),
            name_base64: None,
            style: None,
            active: None,
            remain_clothing: None,
            ignore_orientation: None,
            protection: None,
            quantity: None,
            text: None,
            amount_usd: None,
            duration: None,
            place: None,
            content: None,
            fkk: None,
            accessory: None,
        }
    }

    #[test]
    fn gift_converts_and_trims_its_name() {
        use eros_engine_core::types::ItemKind;
        assert_eq!(
            gift(Some(ItemKindDto::Clothing), Some("　红色旗袍　"))
                .to_core()
                .unwrap(),
            UserAction::Gift {
                kind: ItemKind::Clothing,
                name: "红色旗袍".into()
            }
        );
        assert!(
            gift(None, Some("摩托车")).to_core().is_err(),
            "kind required"
        );
        assert!(
            gift(Some(ItemKindDto::Item), None).to_core().is_err(),
            "name required"
        );
        assert!(gift(Some(ItemKindDto::Item), Some("   "))
            .to_core()
            .is_err());
        assert!(gift(Some(ItemKindDto::Item), Some(&"字".repeat(64)))
            .to_core()
            .is_ok());
        assert!(gift(Some(ItemKindDto::Item), Some(&"字".repeat(65)))
            .to_core()
            .is_err());
        assert!(gift(Some(ItemKindDto::Item), Some("摩托\n车"))
            .to_core()
            .is_err());
        assert!(gift(Some(ItemKindDto::Item), Some("摩托\u{2028}车"))
            .to_core()
            .is_err());
    }

    #[test]
    fn a_gift_validates_with_empty_content() {
        let mut r = base();
        r.content = String::new();
        r.action = Some(gift(Some(ItemKindDto::Item), Some("摩托车")));
        assert!(validate_payload(&r).is_ok());
        r.action = Some(gift(None, Some("摩托车")));
        assert!(validate_payload(&r).is_err());
    }

    #[test]
    fn a_gift_parses_from_the_wire_and_from_stored_metadata() {
        let dto: UserActionDto = serde_json::from_value(
            serde_json::json!({"type": "gift", "kind": "clothing", "name": "红色旗袍"}),
        )
        .unwrap();
        assert_eq!(dto.item_kind, Some(ItemKindDto::Clothing));
        let view = UserActionView::from_metadata_action(&serde_json::json!(
            {"type": "gift", "kind": "item", "name": "摩托车", "response": "accept"}
        ))
        .unwrap();
        assert_eq!(view.action.item_kind, Some(ItemKindDto::Item));
        assert_eq!(view.response, Some(ActionResponseDto::Accept));
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({"type": "gift", "kind": "item", "name": "摩托车", "response": "accept"})
        );
    }

    #[test]
    fn user_row_metadata_carries_a_gift() {
        let mut r = base();
        r.action = Some(gift(Some(ItemKindDto::Clothing), Some("红色旗袍")));
        let meta = build_user_row_metadata(&r, None).unwrap();
        assert_eq!(
            meta["action"],
            serde_json::json!({"type": "gift", "kind": "clothing", "name": "红色旗袍"})
        );
    }

    #[test]
    fn a_tip_validates_with_empty_content_and_with_images() {
        let mut r = base();
        r.content = String::new();
        r.action = Some(tip(Some(20.0)));
        assert!(validate_payload(&r).is_ok(), "empty content");
        r.image_url = Some("https://x/y.png".into());
        assert!(validate_payload(&r).is_ok(), "with image_url");
        let mut forced = base();
        forced.action = Some(tip(Some(20.0)));
        forced.image = Some(ImageReplyParams {
            force: true,
            ..Default::default()
        });
        assert!(validate_payload(&forced).is_ok(), "with a forced image");
    }

    #[test]
    fn a_bad_tip_is_a_422() {
        let mut r = base();
        r.action = Some(tip(Some(0.0)));
        match validate_payload(&r) {
            Err(AppError::StreamPre(e)) => assert_eq!(e.status, StatusCode::UNPROCESSABLE_ENTITY),
            other => panic!("expected a 422 pre-stream error, got {other:?}"),
        }
    }

    #[test]
    fn a_tip_body_with_an_integer_amount_parses() {
        let req: StreamSendRequest = serde_json::from_value(serde_json::json!({
            "content": "",
            "client_msg_id": "01J0000000000000000000000A",
            "action": {"type": "tip", "amount_usd": 20}
        }))
        .unwrap();
        assert_eq!(
            req.action.unwrap().to_core().unwrap(),
            UserAction::Tip { amount_usd: 20.0 }
        );
    }

    #[test]
    fn user_row_metadata_carries_a_tip() {
        let mut r = base();
        r.action = Some(tip(Some(20.0)));
        let meta = build_user_row_metadata(&r, None).unwrap();
        assert_eq!(
            meta["action"],
            serde_json::json!({"type": "tip", "amount_usd": 20.0})
        );
    }

    // ─── the date action, and who may send during a date ───────────

    fn date_dto(duration: Option<DateDurationDto>, place: &str, content: &str) -> UserActionDto {
        UserActionDto {
            duration,
            place: Some(place.into()),
            content: Some(content.into()),
            ..bare(UserActionKind::Date)
        }
    }

    #[test]
    fn a_date_converts_with_trimmed_place_and_content() {
        assert_eq!(
            date_dto(
                Some(DateDurationDto::Mid),
                "  海边的餐厅 ",
                " 吃一顿大餐\u{3000}"
            )
            .to_core()
            .unwrap(),
            UserAction::Date {
                duration: eros_engine_core::types::DateDuration::Mid,
                place: "海边的餐厅".into(),
                content: "吃一顿大餐".into(),
            }
        );
        let dto: UserActionDto = serde_json::from_value(serde_json::json!({
            "type": "date", "duration": "short", "place": "公园", "content": "散步"
        }))
        .unwrap();
        assert_eq!(dto.kind, UserActionKind::Date);
        assert_eq!(dto.duration, Some(DateDurationDto::Short));
    }

    #[test]
    fn a_date_needs_its_three_fields_within_bounds() {
        let ok = |place: &str, content: &str| {
            date_dto(Some(DateDurationDto::Short), place, content)
                .to_core()
                .is_ok()
        };
        assert!(ok("p", "c"));
        // Characters, not bytes: 40 and 120 CJK characters are 120 and 360 bytes.
        assert!(ok(&"海".repeat(40), &"饭".repeat(120)));
        assert!(!ok(&"海".repeat(41), "c"), "place over 40 chars");
        assert!(!ok("p", &"饭".repeat(121)), "content over 120 chars");
        assert!(!ok("   ", "c"), "blank place");
        assert!(!ok("p", "\u{3000} "), "blank content");
        assert!(date_dto(None, "p", "c").to_core().is_err(), "no duration");
        let mut no_place = date_dto(Some(DateDurationDto::Short), "p", "c");
        no_place.place = None;
        assert!(no_place.to_core().is_err(), "no place");
        let mut no_content = date_dto(Some(DateDurationDto::Short), "p", "c");
        no_content.content = None;
        assert!(no_content.to_core().is_err(), "no content");
    }

    /// `place` and `content` reach the judge's line, the `[now]` line and the
    /// journal unescaped, so a line break or any control character is refused.
    #[test]
    fn a_date_refuses_control_characters_in_place_and_content() {
        for bad in ["a\nb", "a\r\nb", "a\tb", "a\u{7}b", "a\u{0}b", "a\u{2028}b"] {
            let dur = Some(DateDurationDto::Short);
            assert!(date_dto(dur, bad, "c").to_core().is_err(), "place {bad:?}");
            assert!(
                date_dto(dur, "p", bad).to_core().is_err(),
                "content {bad:?}"
            );
        }
    }

    #[test]
    fn a_date_is_stored_on_the_invitation_row_in_the_engines_shape() {
        let mut r = base();
        r.content = String::new();
        r.action = Some(date_dto(Some(DateDurationDto::Mid), "海边", "散步"));
        let meta = build_user_row_metadata(&r, None).unwrap();
        let want = serde_json::json!({"type": "date", "duration": "mid", "place": "海边", "content": "散步"});
        assert_eq!(meta["action"], want);
        let view =
            UserActionView::from_metadata_action(&meta["action"]).expect("history parses it");
        assert_eq!(view.action.kind, UserActionKind::Date);
        assert_eq!(view.action.duration, Some(DateDurationDto::Mid));
        assert_eq!(view.action.place.as_deref(), Some("海边"));
    }

    // ── Dance, massage and the passion attribute (spec
    // 2026-11-28-dance-massage-and-passion-actions-design.md) ──

    #[test]
    fn ask_for_dance_is_no_longer_accepted() {
        assert!(serde_json::from_value::<UserActionDto>(
            serde_json::json!({"type": "ask_for_dance"})
        )
        .is_err());
    }

    /// A stored `ask_for_dance` reads back as `dance_together` (§4.1).
    #[test]
    fn a_stored_ask_for_dance_reads_back_as_dance_together() {
        let view = UserActionView::from_metadata_action(
            &serde_json::json!({"type": "ask_for_dance", "response": "accept"}),
        )
        .expect("history parses a stored ask_for_dance");
        assert_eq!(view.action.kind, UserActionKind::DanceTogether);
        assert_eq!(view.response, Some(ActionResponseDto::Accept));
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({"type": "dance_together", "response": "accept"})
        );
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §8.
    #[test]
    fn the_removed_naturism_actions_are_no_longer_accepted() {
        for removed in [
            "skinny_dip_together",
            "ski_naked_together",
            "surf_naked_together",
        ] {
            assert!(
                serde_json::from_value::<UserActionDto>(serde_json::json!({ "type": removed }))
                    .is_err(),
                "{removed}"
            );
        }
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §6: it is not taken in, and a stored one is an action this
    /// version does not know.
    #[test]
    fn quarrel_together_is_not_an_action() {
        let raw = serde_json::json!({ "type": "quarrel_together" });
        assert!(serde_json::from_value::<UserActionDto>(raw.clone()).is_err());
        assert!(serde_json::from_value::<UserAction>(raw).is_err());
        let stored = serde_json::json!({ "type": "quarrel_together", "response": "accept" });
        assert!(UserActionView::from_metadata_action(&stored).is_none());
        let meta = serde_json::json!({ "action": stored });
        assert_eq!(crate::prompt::action_from_metadata(Some(&meta)), None);
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §8.
    #[test]
    fn a_stored_removed_naturism_action_reads_back_as_its_clothed_one() {
        for (stored, want) in [
            ("skinny_dip_together", UserActionKind::SwimTogether),
            ("ski_naked_together", UserActionKind::SkiTogether),
            ("surf_naked_together", UserActionKind::SurfTogether),
        ] {
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({ "type": stored, "response": "accept" }),
            )
            .unwrap_or_else(|| panic!("history parses a stored {stored}"));
            assert_eq!(view.action.kind, want, "{stored}");
            assert_eq!(view.response, Some(ActionResponseDto::Accept), "{stored}");
        }
    }

    #[test]
    fn the_four_new_actions_map_one_to_one() {
        for (wire, kind, want) in [
            (
                "ask_massage",
                UserActionKind::AskMassage,
                UserAction::AskMassage,
            ),
            (
                "massage_together",
                UserActionKind::MassageTogether,
                UserAction::MassageTogether,
            ),
            (
                "massage_naked_together",
                UserActionKind::MassageNakedTogether,
                UserAction::MassageNakedTogether,
            ),
            (
                "dance_naked_together",
                UserActionKind::DanceNakedTogether,
                UserAction::dance_naked_together(),
            ),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({"type": wire, "response": "accept"}),
            )
            .unwrap_or_else(|| panic!("history parses a stored {wire}"));
            assert_eq!(view.action.kind, kind);
        }
    }

    /// Spec 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
    /// design.md §2: no payload, and history reads each back.
    #[test]
    fn the_seven_together_actions_of_v2_10_2_map_one_to_one() {
        for (wire, kind, want) in [
            (
                "disco_together",
                UserActionKind::DiscoTogether,
                UserAction::DiscoTogether,
            ),
            (
                "rock_climb_together",
                UserActionKind::RockClimbTogether,
                UserAction::RockClimbTogether,
            ),
            (
                "mushroom_together",
                UserActionKind::MushroomTogether,
                UserAction::MushroomTogether,
            ),
            (
                "sunbathe_together",
                UserActionKind::SunbatheTogether,
                UserAction::SunbatheTogether,
            ),
            (
                "view_house_together",
                UserActionKind::ViewHouseTogether,
                UserAction::ViewHouseTogether,
            ),
            (
                "hotpot_together",
                UserActionKind::HotpotTogether,
                UserAction::HotpotTogether,
            ),
            (
                "high_speed_rail_together",
                UserActionKind::HighSpeedRailTogether,
                UserAction::HighSpeedRailTogether,
            ),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            assert_eq!(
                serde_json::to_value(&want).unwrap(),
                serde_json::json!({"type": wire})
            );
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({"type": wire, "response": "accept"}),
            )
            .unwrap_or_else(|| panic!("history parses a stored {wire}"));
            assert_eq!(view.action.kind, kind);
        }
    }

    /// Spec 2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-
    /// design.md §3.
    #[test]
    fn the_five_together_actions_of_card_v1_6_map_one_to_one() {
        for (wire, kind, want) in [
            (
                "treat_meal",
                UserActionKind::TreatMeal,
                UserAction::TreatMeal,
            ),
            (
                "treat_milk_tea",
                UserActionKind::TreatMilkTea,
                UserAction::TreatMilkTea,
            ),
            (
                "ask_treat_meal",
                UserActionKind::AskTreatMeal,
                UserAction::AskTreatMeal,
            ),
            (
                "ask_treat_milk_tea",
                UserActionKind::AskTreatMilkTea,
                UserAction::AskTreatMilkTea,
            ),
            (
                "cook_together",
                UserActionKind::CookTogether,
                UserAction::CookTogether,
            ),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            assert_eq!(
                serde_json::to_value(&want).unwrap(),
                serde_json::json!({"type": wire})
            );
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({"type": wire, "response": "accept"}),
            )
            .unwrap_or_else(|| panic!("history parses a stored {wire}"));
            assert_eq!(view.action.kind, kind);
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §4.1.
    #[test]
    fn the_five_together_actions_of_this_batch_map_one_to_one() {
        for (wire, kind, want) in [
            (
                "spar_together",
                UserActionKind::SparTogether,
                UserAction::SparTogether,
            ),
            (
                "buy_car_together",
                UserActionKind::BuyCarTogether,
                UserAction::BuyCarTogether,
            ),
            (
                "camp_together",
                UserActionKind::CampTogether,
                UserAction::CampTogether,
            ),
            (
                "bbq_together",
                UserActionKind::BbqTogether,
                UserAction::BbqTogether,
            ),
            (
                "hunt_together",
                UserActionKind::HuntTogether,
                UserAction::HuntTogether,
            ),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            let view = UserActionView::from_metadata_action(
                &serde_json::json!({"type": wire, "response": "accept"}),
            )
            .unwrap_or_else(|| panic!("history parses a stored {wire}"));
            assert_eq!(view.action.kind, kind);
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §4, §5: seven actions, none with a field; `fkk` goes with the four
    /// together actions only.
    #[test]
    fn the_seven_actions_of_v2_11_3_map_one_to_one() {
        let together = [
            (
                "farm_together",
                UserActionKind::FarmTogether,
                UserAction::FarmTogether,
            ),
            (
                "catch_fish_together",
                UserActionKind::CatchFishTogether,
                UserAction::CatchFishTogether,
            ),
            (
                "catch_fish_naked_together",
                UserActionKind::CatchFishNakedTogether,
                UserAction::CatchFishNakedTogether,
            ),
            (
                "seafood_together",
                UserActionKind::SeafoodTogether,
                UserAction::SeafoodTogether,
            ),
            (
                "internet_cafe_together",
                UserActionKind::InternetCafeTogether,
                UserAction::InternetCafeTogether,
            ),
        ];
        let social = [
            (
                "play_mahjong",
                UserActionKind::PlayMahjong,
                UserAction::PlayMahjong,
            ),
            (
                "play_poker",
                UserActionKind::PlayPoker,
                UserAction::PlayPoker,
            ),
            (
                "challenge_cooking",
                UserActionKind::ChallengeCooking,
                UserAction::ChallengeCooking,
            ),
        ];
        for (is_together, (wire, kind, want)) in together
            .into_iter()
            .map(|c| (true, c))
            .chain(social.into_iter().map(|c| (false, c)))
        {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            assert_eq!(
                serde_json::to_value(&dto).unwrap(),
                serde_json::json!({"type": wire})
            );
            for response in ["accept", "refuse"] {
                let view = UserActionView::from_metadata_action(
                    &serde_json::json!({"type": wire, "response": response}),
                )
                .unwrap_or_else(|| panic!("history parses a stored {wire}"));
                assert_eq!(view.action.kind, kind);
            }
            let with_fkk: UserActionDto =
                serde_json::from_value(serde_json::json!({"type": wire, "fkk": true})).unwrap();
            assert_eq!(with_fkk.to_core().is_ok(), is_together, "{wire} with fkk");
            let styled: UserActionDto =
                serde_json::from_value(serde_json::json!({"type": wire, "style": "tango"}))
                    .unwrap();
            assert!(styled.to_core().is_err(), "{wire} takes no style");
        }
    }

    // ── Dance styles (spec 2026-11-28-dance-styles-design.md §5) ──

    fn dance_dto(kind: &str, style: Option<&str>, name: Option<&str>) -> UserActionDto {
        let mut v = serde_json::json!({ "type": kind });
        if let Some(s) = style {
            v["style"] = serde_json::json!(s);
        }
        if let Some(n) = name {
            v["name"] = serde_json::json!(n);
        }
        serde_json::from_value(v).expect("the request shape parses")
    }

    #[test]
    fn a_dance_action_takes_a_style() {
        use eros_engine_core::types::{DanceStyle, UserAction};
        assert_eq!(
            dance_dto("dance_together", Some("tango"), None)
                .to_core()
                .unwrap(),
            UserAction::DanceTogether {
                style: Some(DanceStyle::Tango),
                name: None
            }
        );
        assert_eq!(
            dance_dto("ask_dancing", Some("custom"), Some("  机械舞 "))
                .to_core()
                .unwrap(),
            UserAction::AskDancing {
                style: Some(DanceStyle::Custom),
                name: Some("机械舞".into())
            },
            "the name is trimmed"
        );
        assert_eq!(
            dance_dto("dance_naked_together", None, None)
                .to_core()
                .unwrap(),
            UserAction::dance_naked_together()
        );
        for style in DanceStyle::ALL {
            if style == DanceStyle::Custom {
                continue;
            }
            for kind in ["ask_dancing", "dance_together", "dance_naked_together"] {
                assert!(
                    dance_dto(kind, Some(style.as_str()), None)
                        .to_core()
                        .is_ok(),
                    "{kind} {style:?}"
                );
            }
        }
    }

    #[test]
    fn a_dance_style_is_checked() {
        let long = "舞".repeat(33);
        for (why, dto) in [
            (
                "unknown style",
                dance_dto("dance_together", Some("waltz"), None),
            ),
            (
                "custom without a name",
                dance_dto("dance_together", Some("custom"), None),
            ),
            (
                "a name with another style",
                dance_dto("ask_dancing", Some("tango"), Some("x")),
            ),
            (
                "a name without a style",
                dance_dto("ask_dancing", None, Some("x")),
            ),
            (
                "a style on a gesture",
                dance_dto("kiss", Some("tango"), None),
            ),
            (
                "a style on another together action",
                dance_dto("jog_together", Some("tango"), None),
            ),
            (
                "a name too long",
                dance_dto("dance_together", Some("custom"), Some(&long)),
            ),
            (
                "a name with a line break",
                dance_dto("dance_together", Some("custom"), Some("机\n械")),
            ),
            (
                "a blank name",
                dance_dto("dance_together", Some("custom"), Some("   ")),
            ),
        ] {
            assert!(dto.to_core().is_err(), "{why}");
        }
        assert!(
            dance_dto("dance_together", Some("custom"), Some(&"舞".repeat(32)))
                .to_core()
                .is_ok(),
            "32 characters fit"
        );
    }

    /// The history routes return the style and the name as they were sent.
    #[test]
    fn a_stored_dance_reads_back_with_its_style() {
        let view = UserActionView::from_metadata_action(&serde_json::json!(
            {"type": "dance_together", "style": "custom", "name": "机械舞", "response": "accept"}
        ))
        .expect("parses");
        assert_eq!(view.action.kind, UserActionKind::DanceTogether);
        assert_eq!(view.action.style.as_deref(), Some("custom"));
        assert_eq!(view.action.name.as_deref(), Some("机械舞"));
        let plain = UserActionView::from_metadata_action(&serde_json::json!(
            {"type": "dance_together", "response": "accept"}
        ))
        .expect("parses");
        assert_eq!(plain.action.style, None);
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            serde_json::json!({"type": "dance_together", "response": "accept"}),
            "no style, no key"
        );
    }

    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md.
    #[test]
    fn the_dives_the_ski_and_the_surf_map_one_to_one() {
        use eros_engine_core::types::UserAction;
        for (wire, want) in [
            ("scuba_dive_together", UserAction::ScubaDiveTogether),
            ("free_dive_together", UserAction::FreeDiveTogether),
            ("ski_together", UserAction::SkiTogether),
            ("surf_together", UserAction::SurfTogether),
            ("windsurf_together", UserAction::WindsurfTogether),
        ] {
            let dto: UserActionDto = serde_json::from_value(serde_json::json!({"type": wire}))
                .unwrap_or_else(|e| panic!("{wire}: {e}"));
            assert_eq!(dto.to_core().unwrap(), want, "{wire}");
            assert_eq!(
                serde_json::to_value(&want).unwrap(),
                serde_json::json!({"type": wire}),
                "the stored action is the request's"
            );
        }
    }

    /// Spec 2026-11-28-ask-strip-design.md.
    #[test]
    fn ask_strip_maps_one_to_one_and_takes_no_field() {
        let dto: UserActionDto =
            serde_json::from_value(serde_json::json!({"type": "ask_strip"})).unwrap();
        assert_eq!(
            dto.to_core().unwrap(),
            eros_engine_core::types::UserAction::AskStrip
        );
        let styled: UserActionDto =
            serde_json::from_value(serde_json::json!({"type": "ask_strip", "style": "tango"}))
                .unwrap();
        assert!(styled.to_core().is_err());
    }

    // ── `ask_wear` (spec 2026-12-01-ask-wear-design.md §6) ──

    fn wear_dto(style: Option<&str>, name: Option<&str>) -> UserActionDto {
        let mut v = serde_json::json!({ "type": "ask_wear" });
        if let Some(s) = style {
            v["style"] = serde_json::json!(s);
        }
        if let Some(n) = name {
            v["name"] = serde_json::json!(n);
        }
        serde_json::from_value(v).expect("the request shape parses")
    }

    #[test]
    fn an_ask_wear_takes_a_style() {
        use eros_engine_core::types::{UserAction, WearStyle};
        assert_eq!(
            wear_dto(Some("maid"), None).to_core().unwrap(),
            UserAction::AskWear {
                style: Some(WearStyle::Maid),
                name: None
            }
        );
        assert_eq!(
            wear_dto(Some("custom"), Some("  白衬衫配百褶裙 "))
                .to_core()
                .unwrap(),
            UserAction::AskWear {
                style: Some(WearStyle::Custom),
                name: Some("白衬衫配百褶裙".into())
            },
            "the name is trimmed"
        );
        assert_eq!(
            wear_dto(None, None).to_core().unwrap(),
            UserAction::ask_wear()
        );
        for style in WearStyle::ALL {
            if style == WearStyle::Custom {
                continue;
            }
            assert!(
                wear_dto(Some(style.as_str()), None).to_core().is_ok(),
                "{style:?}"
            );
        }
    }

    #[test]
    fn an_ask_wear_style_is_checked() {
        for (why, dto) in [
            ("a dance style", wear_dto(Some("tango"), None)),
            ("custom without a name", wear_dto(Some("custom"), None)),
            (
                "a name with another style",
                wear_dto(Some("maid"), Some("x")),
            ),
            ("a name without a style", wear_dto(None, Some("x"))),
            (
                "a name too long",
                wear_dto(Some("custom"), Some(&"裙".repeat(33))),
            ),
            (
                "a name with a line break",
                wear_dto(Some("custom"), Some("白衬衫\n百褶裙")),
            ),
            ("a blank name", wear_dto(Some("custom"), Some("   "))),
            (
                "a wear style on a dance",
                dance_dto("dance_together", Some("maid"), None),
            ),
        ] {
            assert!(dto.to_core().is_err(), "{why}");
        }
        assert!(
            wear_dto(Some("custom"), Some(&"裙".repeat(32)))
                .to_core()
                .is_ok(),
            "32 characters fit"
        );
        let on_a_kiss: UserActionDto =
            serde_json::from_value(serde_json::json!({"type": "kiss", "style": "maid"})).unwrap();
        assert!(on_a_kiss.to_core().is_err(), "a style on a gesture");
    }

    /// One of the two dresses her: an `ask_wear` and a named outfit together
    /// are refused, a blank outfit reads as absent (spec
    /// 2026-12-01-ask-wear-design.md §6).
    #[test]
    fn ask_wear_with_an_outfit_is_refused() {
        let mut r = base();
        r.action = Some(wear_dto(Some("maid"), None));
        r.outfit = Some("红色旗袍".into());
        let Err(AppError::StreamPre(e)) = validate_payload(&r) else {
            panic!("an ask_wear with an outfit is refused");
        };
        assert_eq!(e.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(e.message, "action ask_wear takes no outfit");
        assert_eq!(e.user_message, "动作无效");
        r.outfit = Some("  ".into());
        assert!(validate_payload(&r).is_ok(), "a blank outfit is absent");
        r.outfit = None;
        assert!(validate_payload(&r).is_ok());
        let mut kiss = base();
        kiss.action =
            Some(serde_json::from_value(serde_json::json!({"type": "kiss"})).expect("parses"));
        kiss.outfit = Some("红色旗袍".into());
        assert!(validate_payload(&kiss).is_ok(), "any other action keeps it");
    }

    fn dto(action: serde_json::Value) -> UserActionDto {
        serde_json::from_value(action).unwrap()
    }

    // ── `ask_wear_accessory` (spec 2026-12-11-ask-wear-accessory-four-worlds-
    // removed-and-card-v1-7-1-design.md §4.1) ──

    #[test]
    fn an_ask_wear_accessory_takes_an_accessory() {
        use eros_engine_core::types::{Accessory, UserAction};
        for accessory in Accessory::ALL {
            let a = dto(serde_json::json!({
                "type": "ask_wear_accessory",
                "accessory": accessory.as_str(),
            }));
            assert_eq!(
                a.to_core().unwrap(),
                UserAction::AskWearAccessory { accessory }
            );
        }
        let unknown: Result<UserActionDto, _> = serde_json::from_value(
            serde_json::json!({"type": "ask_wear_accessory", "accessory": "scarf"}),
        );
        assert!(unknown.is_err(), "an unknown accessory does not parse");
    }

    #[test]
    fn an_ask_wear_accessory_is_checked() {
        let missing = dto(serde_json::json!({"type": "ask_wear_accessory"}));
        assert_eq!(
            missing.to_core().unwrap_err(),
            "action.accessory is required for ask_wear_accessory"
        );
        for other in [
            serde_json::json!({"type": "kiss", "accessory": "mask"}),
            serde_json::json!({"type": "ask_wear", "accessory": "mask"}),
        ] {
            assert_eq!(
                dto(other).to_core().unwrap_err(),
                "action.accessory is only for ask_wear_accessory"
            );
        }
        for bad in [
            serde_json::json!({"type": "ask_wear_accessory", "accessory": "mask", "style": "maid"}),
            serde_json::json!({"type": "ask_wear_accessory", "accessory": "mask", "name": "x"}),
            serde_json::json!({"type": "ask_wear_accessory", "accessory": "mask", "fkk": true}),
        ] {
            assert!(dto(bad.clone()).to_core().is_err(), "{bad}");
        }
    }

    #[test]
    fn ask_wear_accessory_with_an_outfit_is_refused() {
        let mut r = base();
        r.action = Some(dto(
            serde_json::json!({"type": "ask_wear_accessory", "accessory": "necklace"}),
        ));
        r.outfit = Some("红色旗袍".into());
        let Err(AppError::StreamPre(e)) = validate_payload(&r) else {
            panic!("an ask_wear_accessory with an outfit is refused");
        };
        assert_eq!(e.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(e.message, "action ask_wear_accessory takes no outfit");
        r.outfit = None;
        assert!(validate_payload(&r).is_ok());
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §5.1; spec 2026-12-05-
    /// sauna-ladder-and-ask-wear-fkk-design.md §7.1.
    #[test]
    fn fkk_is_for_together_actions_and_ask_wear() {
        for bad in [
            serde_json::json!({"type": "kiss", "fkk": true}),
            serde_json::json!({"type": "kiss", "fkk": false}),
            serde_json::json!({"type": "ask_strip", "fkk": true}),
            serde_json::json!({"type": "strip", "fkk": true}),
            serde_json::json!({"type": "ask_dancing", "fkk": true}),
        ] {
            let err = dto(bad.clone()).to_core().unwrap_err();
            assert!(err.contains("action.fkk"), "{bad}: {err}");
        }
        for ok in [
            serde_json::json!({"type": "jog_together", "fkk": true}),
            serde_json::json!({"type": "yoga_naked_together", "fkk": false}),
            serde_json::json!({"type": "custom_together", "text": "放风筝", "fkk": true}),
            serde_json::json!({"type": "sex_together", "remain_clothing": true, "fkk": true}),
            serde_json::json!({"type": "ask_wear", "fkk": true}),
            serde_json::json!({"type": "ask_wear", "fkk": false}),
            serde_json::json!({"type": "ask_wear", "style": "maid", "fkk": true}),
            serde_json::json!({"type": "ask_wear", "style": "yukata", "fkk": true}),
            serde_json::json!({"type": "ask_wear", "style": "topless", "fkk": true}),
            serde_json::json!({"type": "ask_wear", "style": "custom", "name": "白衬衫", "fkk": true}),
        ] {
            assert!(dto(ok.clone()).to_core().is_ok(), "{ok}");
        }
    }

    #[test]
    fn fkk_reads_true_only_when_set_true() {
        assert!(dto(serde_json::json!({"type": "jog_together", "fkk": true})).fkk());
        assert!(!dto(serde_json::json!({"type": "jog_together", "fkk": false})).fkk());
        assert!(!dto(serde_json::json!({"type": "jog_together"})).fkk());
    }

    #[test]
    fn the_history_view_returns_fkk() {
        let view = UserActionView::from_metadata_action(
            &serde_json::json!({"type": "jog_together", "fkk": true, "response": "accept"}),
        )
        .unwrap();
        assert_eq!(view.action.fkk, Some(true));
        let plain =
            UserActionView::from_metadata_action(&serde_json::json!({"type": "jog_together"}))
                .unwrap();
        assert_eq!(plain.action.fkk, None);
    }

    #[test]
    fn the_user_row_stores_fkk_beside_the_action() {
        let action_of = |action: serde_json::Value| {
            let mut r = base();
            r.action = Some(dto(action));
            build_user_row_metadata(&r, None).unwrap()["action"].clone()
        };
        assert_eq!(
            action_of(serde_json::json!({"type": "jog_together", "fkk": true})),
            serde_json::json!({"type": "jog_together", "fkk": true})
        );
        assert_eq!(
            action_of(serde_json::json!({"type": "ask_wear", "style": "maid", "fkk": true})),
            serde_json::json!({"type": "ask_wear", "style": "maid", "fkk": true})
        );
        assert_eq!(
            action_of(serde_json::json!({"type": "ask_wear", "style": "maid", "fkk": false})),
            serde_json::json!({"type": "ask_wear", "style": "maid"})
        );
        for plain in [
            serde_json::json!({"type": "jog_together"}),
            serde_json::json!({"type": "jog_together", "fkk": false}),
        ] {
            assert_eq!(
                action_of(plain),
                serde_json::json!({"type": "jog_together"})
            );
        }
        assert_eq!(
            action_of(
                serde_json::json!({"type": "sex_together", "remain_clothing": true, "fkk": true})
            ),
            serde_json::json!({"type": "sex_together", "remain_clothing": true, "fkk": true})
        );
    }
}
