// SPDX-License-Identifier: AGPL-3.0-only
//! Public types for the companion engine.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::affinity::{Affinity, AffinityDeltas, AffinityLine};
use crate::events::{ActionGroup, EventKind, Undress};
use crate::persona::CompanionPersona;
use crate::relationship::StatusAsk;
use crate::scope::{AffinityScope, MemoryScope};

/// A caller-supplied system-prompt fragment. The engine treats `text` as
/// opaque — it is inserted verbatim under the `[additional_guidance]` section of
/// the persona system prompt. `tag` is for logging/observability only and
/// is constrained to `[a-z0-9_]{1,32}` by the HTTP layer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptTrait {
    pub tag: String,
    pub text: String,
}

/// Caller-supplied OpenRouter passthrough for per-request audit /
/// analytics. Engine never inspects these fields; they ride straight to
/// `openrouter.ai/api/v1/chat/completions` as wire-level `user`,
/// `session_id`, `metadata`. The HTTP layer applies size/shape caps;
/// content remains opaque to the engine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct LlmAudit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Events that drive the engine pipeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)] // UserMessage is intentionally large; boxing would add indirection
pub enum Event {
    UserMessage {
        content: String,
        message_id: Uuid,
        /// Optional caller-supplied prompt traits. Empty for clients that
        /// don't send the field — preserves the legacy system-prompt output
        /// byte-for-byte.
        #[serde(default)]
        prompt_traits: Vec<PromptTrait>,
        /// Optional caller-supplied OpenRouter audit passthrough.
        /// `None` for clients that don't send the field. Engine carries it
        /// opaquely from request → handler → ChatRequest; content is never
        /// inspected.
        #[serde(default)]
        audit: Option<LlmAudit>,
        /// Optional caller-supplied tier (downstream-defined, e.g. "free" /
        /// "gold"). `None` for clients that don't send it. Routed opaquely to
        /// `model_config.resolve` to pick the per-tier model + allow_traits.
        #[serde(default)]
        tier: Option<String>,
        /// Optional caller-supplied memory injection scope (#40). Defaults to
        /// `neutral_and_relationship` when absent.
        #[serde(default)]
        memory_scope: MemoryScope,
        /// Optional caller-supplied affinity-axis injection scope (#40).
        /// Defaults to `bond` when absent.
        #[serde(default)]
        affinity_scope: AffinityScope,
        /// The message this turn quotes, resolved from the caller's
        /// `reply_to_message_id`. `None` on ordinary turns and when the id did
        /// not resolve. Never affects which history rows are injected — a
        /// quote points at one line, it does not rewind the conversation.
        #[serde(default)]
        quote: Option<QuotedMessage>,
        /// What the user did this turn besides talking. `None` on ordinary
        /// turns.
        #[serde(default)]
        action: Option<UserAction>,
        /// The outfit the caller named for this turn (spec
        /// 2026-10-12-persona-items-and-gift-design.md §6). `None` ⇒ the judge
        /// picks.
        #[serde(default)]
        outfit: Option<String>,
        /// The user's `fkk` on this turn's together action, as validated
        /// (spec 2026-12-05-fkk-and-thrill-moves-design.md §5). `false` on
        /// every turn without it.
        #[serde(default)]
        fkk: bool,
    },
    ProactiveTrigger,
    AppOpen,
}

/// A message the caller quoted via `reply_to_message_id`, resolved to its text.
/// Rendered as the prompt's `[quote]` block so the model knows which line the
/// user is pointing at — the history window is untouched either way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotedMessage {
    pub message_id: Uuid,
    /// `chat_messages.role` of the quoted row — decides whether the prompt
    /// attributes the line to the user or to the persona.
    pub role: String,
    pub content: String,
    /// When the quoted line was sent. Renders as a relative age ("3 天前") so
    /// the model can tell a callback to an old message from a same-breath one.
    pub sent_at: DateTime<Utc>,
    /// The user line the quoted message answered, when the quote should carry
    /// the exchange that produced it — a quoted picture on an image-edit full
    /// turn arrives with the message that asked for it. Rendered as a `用户：`
    /// line above the quoted one; `None` leaves the block a single line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
}

/// The serde default of a flag that is on unless it says otherwise.
fn default_true() -> bool {
    true
}

/// Whether such a flag is on, so that it is not serialised.
fn is_true(b: &bool) -> bool {
    *b
}

/// What a user's turn does to the persona besides talking (spec
/// 2026-10-05-chat-user-actions-design.md). Stored verbatim as the user row's
/// `metadata.action`, so the serde shape is a persisted contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UserAction {
    Give {
        item: GivenItem,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        quantity: u8,
    },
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
    /// The user asks her to give them a massage: a gesture with the passion
    /// attribute (spec 2026-11-28-dance-massage-and-passion-actions-design.md
    /// §5, §6).
    AskMassage,
    /// The user asks her to dance for them; accepted, the turn shows her
    /// picture (spec 2026-11-19-vehicles-actions-species-design.md §4). The
    /// client may say which dance: a `style`, with a `name` when the style is
    /// `custom` (spec 2026-11-28-dance-styles-design.md §5). Without one it
    /// serialises as `{"type":"ask_dancing"}`.
    AskDancing {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<DanceStyle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// The user takes her picture; accepted, the turn shows it (spec
    /// 2026-11-08-five-actions-two-items-gluttony-card-1-1-design.md §2.3).
    Photo,
    /// The three social actions: the response says whether she falls for it
    /// (spec 2026-11-08 §2.2).
    Bluff,
    Threaten,
    Trick,
    /// The user undresses her; only a romance-compatible pair can have it
    /// accepted (spec 2026-11-08-strip-and-world-setting-design.md §2).
    Strip,
    /// The user asks her to undress herself: `strip`'s passive form, with
    /// every rule of `strip`; accepted, how far she goes is set by the pair's
    /// chemistry tier (spec 2026-11-28-ask-strip-design.md).
    AskStrip,
    /// The user asks her to change into an outfit; accepted, the turn shows
    /// her picture in it (spec 2026-12-01-ask-wear-design.md §6). The client
    /// may say which: a `style`, with a `name` when the style is `custom`.
    /// Without a style she changes into whatever she likes, and it
    /// serialises as `{"type":"ask_wear"}`. It places no event; its group is
    /// its style's (`group`).
    AskWear {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<WearStyle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// The user asks her to put one accessory on over what she wears;
    /// accepted, the turn shows her picture in it, her clothes unchanged
    /// (spec 2026-12-11-ask-wear-accessory-four-worlds-removed-and-card-
    /// v1-7-1-design.md §4). It places no event; its group is general.
    AskWearAccessory {
        accessory: Accessory,
    },
    /// The user asks to shower, take a bath or take a sauna with her (spec
    /// 2026-11-20-together-actions-state-in-picture-and-genome-routes-
    /// design.md §5). Accepted, she is in the event `together_kind` names,
    /// and the turn shows her picture when pictures are available. A shower
    /// and a bath are nude actions (spec 2026-11-27-together-action-groups-
    /// design.md §5.1); the judge decides them for any pair.
    ShowerTogether,
    BathTogether,
    SaunaTogether,
    /// Twelve more things the user asks to do with her (spec
    /// 2026-11-23-twelve-together-actions-and-propose-design.md §4): each
    /// behaves as `sauna_together` does, placing the event `together_kind`
    /// names. `fall_asleep_together` is the literal sleep; `sex_together` is
    /// her `sleep_together` ask the other way round (§6). The three habit
    /// actions count as a give of one (§5).
    ToiletTogether,
    SmokeTogether,
    FallAsleepTogether,
    /// The passion group's one action (spec 2026-11-27-passion-group-
    /// design.md §5): the client may name the act, say who leads and what
    /// each side wears. All default, it is the plain `sex_together` of
    /// before and serialises as `{"type":"sex_together"}`. Gated for an
    /// incompatible pair unless `ignore_orientation`; a named act's refusal
    /// drops bond and chemistry. `protection` says whether it is with
    /// protection: `true` by default, and then not serialised. Asked without
    /// protection (`false`), the taste roll reads the card's `risky` and
    /// `is_virgin` (spec 2026-12-07-sex-together-protection-design.md §5,
    /// §6).
    SexTogether {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active: Option<Party>,
        #[serde(default, skip_serializing_if = "RemainClothing::is_default")]
        remain_clothing: RemainClothing,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ignore_orientation: bool,
        #[serde(default = "default_true", skip_serializing_if = "is_true")]
        protection: bool,
    },
    WalkTogether,
    SmokeWeedTogether,
    JogTogether,
    YogaTogether,
    StargazeTogether,
    RideHorseTogether,
    StreakTogether,
    DrinkTogether,
    /// The user asks her to marry them (spec 2026-11-23 §7): the judge
    /// decides, a refusal drops nothing, and no event is placed. Put only
    /// from `dating`, `fwb` or `situationship`; accepted, the pair is
    /// `engaged` (spec 2026-11-23-affinity-50-design.md §8). On a BYOC
    /// instance it goes to the judge from any status and moves nothing
    /// (§6.5).
    Propose,
    /// The user breaks up with her (spec 2026-11-23-affinity-50-design.md
    /// §8): put only from a breakable status. Accepted, the pair is `ex`;
    /// refused, a cold war starts. A refusal drops nothing, and no event is
    /// placed.
    BreakUp,
    /// The user asks her into a hot spring with them; a together action, as
    /// `sauna_together` (spec 2026-11-23-hot-spring-fight-challenge-bet-
    /// design.md §4).
    HotSpringTogether,
    /// The user asks her to fight beside them; a together action that only a
    /// `fantasy` persona can have (spec 2026-11-23 §4).
    FightTogether,
    /// The user asks her to work out, swim, cycle or hike with them (spec
    /// 2026-11-24-focused-tone-four-together-actions-and-user-gender-
    /// design.md §6): each behaves as `jog_together` does. `cycle_together`
    /// is refused, and costs nothing, to a `fantasy` persona. A refused
    /// `cycle_together` or `hike_together` drops bond, as a refused
    /// `jog_together` or `ride_horse_together` does (spec 2026-11-27-swim-
    /// outfit-ladder-and-fish-together-design.md §7).
    WorkoutTogether,
    SwimTogether,
    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md: behaves as
    /// `swim_together` does.
    ScubaDiveTogether,
    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md: behaves as
    /// `swim_together` does.
    SurfTogether,
    /// The user asks her to windsurf with them (spec 2026-12-13-five-
    /// accessories-shoes-six-card-keys-two-worlds-windsurf-five-life-events-
    /// served-model-and-card-v1-7-3-design.md §8): behaves as `surf_together`
    /// does, with no naked counterpart.
    WindsurfTogether,
    CycleTogether,
    HikeTogether,
    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md: behaves as
    /// `hike_together` does.
    SkiTogether,
    /// The user asks her to dance, go adventuring, play with fire, sing,
    /// skinny-dip or commit a crime with them (spec 2026-11-26-more-together-
    /// actions-bath-outfit-chemistry-drop-and-custom-together-design.md §4).
    /// Adventure, fire and crime are thrill actions and a refusal drops bond;
    /// `skinny_dip_together` is a nude action, answered in the `emotional`
    /// tone; a refused dance, song or skinny dip drops chemistry (spec
    /// 2026-11-27-together-action-groups-design.md §5).
    /// A stored `ask_for_dance`, removed as an action type, reads as this
    /// (spec 2026-11-28 §4.1).
    /// It may say which dance, as `ask_dancing` does.
    #[serde(alias = "ask_for_dance")]
    DanceTogether {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<DanceStyle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    AdventureTogether,
    PlayWithFireTogether,
    SingTogether,
    SkinnyDipTogether,
    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md: behaves as
    /// `skinny_dip_together` does.
    FreeDiveTogether,
    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md: behaves as
    /// `skinny_dip_together` does.
    SurfNakedTogether,
    CommitCrimeTogether,
    /// The user asks her to go fishing with them (spec 2026-11-27-swim-
    /// outfit-ladder-and-fish-together-design.md §6.1): behaves as
    /// `hike_together` does, two to three hours.
    FishTogether,
    /// The user asks her to ride a horse naked with them (spec 2026-11-27-
    /// swim-outfit-ladder-and-fish-together-design.md §6.2): a nude action,
    /// the counterpart of `ride_horse_together`, so a refusal drops bond and
    /// chemistry (spec 2026-11-27-together-action-groups-design.md §5.3).
    RideHorseNakedTogether,
    /// The user asks her to do yoga, hike or take a hot spring naked with
    /// them (spec 2026-11-27-together-action-groups-design.md §6): nude
    /// counterparts of `yoga_together`, `hike_together` and
    /// `hot_spring_together`.
    YogaNakedTogether,
    HikeNakedTogether,
    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md: behaves as
    /// `hike_naked_together` does.
    SkiNakedTogether,
    HotSpringNakedTogether,
    /// Spec 2026-11-28-dance-massage-and-passion-actions-design.md §4.2, §5.
    /// It may say which dance, as `ask_dancing` does.
    DanceNakedTogether {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<DanceStyle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    MassageTogether,
    MassageNakedTogether,
    /// Seven more things the user asks to do with her (spec 2026-12-06-
    /// together-actions-dances-items-habits-and-lucky-color-design.md §2),
    /// each with every rule of the action it mirrors. Disco (as
    /// `adventure_together`, `modern` only), rock climbing (as
    /// `ski_together`) and magic mushrooms (as `adventure_together`) are
    /// thrill actions; sunbathing (as `swim_together`, but dry), viewing a
    /// house (as `walk_together`, `modern` only), hot pot (as
    /// `drink_together`, a habit action on `hotpot`) and a high-speed train
    /// ride (as `walk_together`, two to three hours, `modern` only) are
    /// general.
    DiscoTogether,
    RockClimbTogether,
    MushroomTogether,
    SunbatheTogether,
    ViewHouseTogether,
    HotpotTogether,
    HighSpeedRailTogether,
    /// The user treats her to a meal or a milk tea, asks her to treat them
    /// to one, or asks her to cook with them (spec 2026-12-08-card-v1-6-
    /// cooking-treats-and-meal-invitations-design.md §3): each as
    /// `drink_together`, a general habit action of an hour, cooking as
    /// `hotpot_together` on its own key. She takes one dish, one milk tea, or
    /// eats what they cooked; the two asks to treat read `loves_money` as one
    /// more reason for the habit roll.
    TreatMeal,
    TreatMilkTea,
    AskTreatMeal,
    AskTreatMilkTea,
    CookTogether,
    /// The user asks her to spar, quarrel, buy a car, camp, barbecue or hunt
    /// with them (spec 2026-12-09-world-classes-six-together-actions-leaf-
    /// makeup-thunder-design.md §4). Sparring and hunting are thrill, the
    /// other four general; camping is an outdoor action, the barbecue a
    /// habit action as `treat_meal`, the quarrel an emotional scene whose
    /// refusal costs nothing, and a car is bought only in a world that has
    /// it.
    SparTogether,
    QuarrelTogether,
    BuyCarTogether,
    CampTogether,
    BbqTogether,
    HuntTogether,
    /// The user asks her to farm, catch fish, catch fish naked or eat seafood
    /// with them (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §4), each with every rule of the action it mirrors. Farming is an
    /// outdoor action as `camp_together`, read by no taste key; catching fish
    /// (nets, traps, bare hands; not a water action) is as `hike_together`,
    /// and catching fish naked is its naturism counterpart, as
    /// `hike_naked_together`; seafood is a habit action as `bbq_together`.
    FarmTogether,
    CatchFishTogether,
    CatchFishNakedTogether,
    SeafoodTogether,
    /// The user asks her to an internet café, to go online there together
    /// (spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §1): a general together action, only in the worlds that have
    /// `gaming`, whose taste roll reads the card's `gaming`.
    InternetCafeTogether,
    /// The user asks her to wash each other with their bodies (spec
    /// 2026-12-22-body-wash-and-hot-tub-together-design.md §3): a nude action
    /// that behaves as `shower_together` does, placing `body_washing_together`,
    /// with three differences. A pair that is not romance-compatible is
    /// refused before the judge (a pair at chemistry tier 5 reads as
    /// compatible); a refusal drops chemistry; and a chemistry drop ends the
    /// event while it is under way.
    BodyWashTogether,
    /// The user asks her to soak with them in a tub with water jets (spec
    /// 2026-12-22-body-wash-and-hot-tub-together-design.md §3, §6): as
    /// `BodyWashTogether`, placing `hot_tub_together`, and only in the worlds
    /// a disco fits.
    HotTubTogether,
    /// The user asks her to do something with them, in their own words (spec
    /// 2026-11-26 §8): behaves as `jog_together` does, placing
    /// `custom_together`. A general action: not emotional, and a refusal
    /// drops chemistry as `custom`'s does. The row it places points at the
    /// user's message, which is where the text lives.
    CustomTogether {
        text: String,
    },
    /// The user challenges her, or proposes a bet: social actions whose
    /// answer says whether she takes it up; no winner is decided, and a
    /// refusal drops nothing (spec 2026-11-23 §4).
    Challenge,
    Bet,
    /// The user asks her to play mahjong or poker, or challenges her to a
    /// cook-off: social actions as `challenge` and `bet` are (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §5). Her answer says whether she takes it up; no winner is decided, no
    /// event is placed, and a refusal drops nothing.
    PlayMahjong,
    PlayPoker,
    ChallengeCooking,
    Custom {
        text: String,
    },
    /// Money handed over (spec 2026-10-11-tip-as-action-design.md). The amount
    /// is the caller's; the engine records it and never verifies it.
    Tip {
        amount_usd: f64,
    },
    /// Something the persona keeps (spec
    /// 2026-10-12-persona-items-and-gift-design.md). Accepted, it joins her
    /// items or her wardrobe by `kind`.
    Gift {
        kind: ItemKind,
        name: String,
    },
    /// The user invites her out; accepted, the date runs as an activity (spec
    /// 2026-11-12-activity-sub-session-design.md).
    Date {
        duration: DateDuration,
        place: String,
        content: String,
    },
}

/// Who leads in a passion act (spec 2026-11-27-passion-group-design.md
/// §5.5); the other side is passive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Party {
    User,
    Persona,
}

/// What one side of a passion act wears (spec 2026-11-27 §5.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideClothing {
    FullNaked,
    HalfNaked,
    Custom(String),
}

/// What both sides of a passion act wear (spec 2026-11-27 §5.2): `false`
/// both fully naked, `true` both as they are, or one value per side, a
/// missing side fully naked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RemainClothing {
    Flag(bool),
    Sides {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active: Option<SideClothing>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passive: Option<SideClothing>,
    },
}

impl Default for RemainClothing {
    fn default() -> Self {
        RemainClothing::Flag(false)
    }
}

impl RemainClothing {
    pub fn is_default(&self) -> bool {
        *self == RemainClothing::Flag(false)
    }
}

/// How long a date the user proposes lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateDuration {
    Short,
    Mid,
}

impl DateDuration {
    pub fn hours(self) -> i64 {
        match self {
            DateDuration::Short => 1,
            DateDuration::Mid => 4,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DateDuration::Short => "short",
            DateDuration::Mid => "mid",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "short" => Some(DateDuration::Short),
            "mid" => Some(DateDuration::Mid),
            _ => None,
        }
    }
}

/// The together actions she may turn down only for not caring for the
/// outdoors: a refusal drops bond (spec 2026-11-27-swim-outfit-ladder-and-
/// fish-together-design.md §7). Not the outdoor group's membership: the
/// group changes no refusal line (spec 2026-12-14-outdoor-group-design.md §4).
const BOND_ON_REFUSAL: [UserAction; 9] = [
    UserAction::JogTogether,
    UserAction::HikeTogether,
    UserAction::SkiTogether,
    UserAction::FishTogether,
    UserAction::CycleTogether,
    UserAction::RideHorseTogether,
    UserAction::CampTogether,
    UserAction::FarmTogether,
    UserAction::CatchFishTogether,
];

impl UserAction {
    /// The plain `sex_together`: no act, no leader, both fully naked, gated
    /// (spec 2026-11-27-passion-group-design.md §5).
    pub const fn sex_together() -> Self {
        UserAction::SexTogether {
            name: None,
            active: None,
            remain_clothing: RemainClothing::Flag(false),
            ignore_orientation: false,
            protection: true,
        }
    }

    /// Whether her reply to this action is written in the `emotional` tone,
    /// accepted or refused, when the deployment has the tone on (spec
    /// 2026-11-12-emotional-action-replies-design.md §2): every naturism and
    /// passion together action (spec 2026-11-27-together-action-groups-
    /// design.md §5.1; spec 2026-11-27-passion-group-design.md §4) and the
    /// gestures and status asks below, and an `ask_wear` of the naturism or
    /// passion group (spec 2026-12-01-ask-wear-design.md §5).
    pub fn speaks_emotionally(&self) -> bool {
        matches!(self.group(), Some(ActionGroup::Nude | ActionGroup::Sex))
            || matches!(
                self,
                UserAction::FrenchKiss
                    | UserAction::Tease
                    | UserAction::HugFromBehind
                    | UserAction::Touch
                    | UserAction::Strip
                    | UserAction::AskStrip
                    | UserAction::Propose
                    | UserAction::BreakUp
                    | UserAction::Threaten
                    | UserAction::Tip { .. }
                    | UserAction::QuarrelTogether
            )
    }

    /// Whether this gesture carries the passion attribute (spec
    /// 2026-11-28-dance-massage-and-passion-actions-design.md §6): it is
    /// refused before the judge for a pair that is not romance-compatible,
    /// and her accepted reply is a fixed moment of the `erotic` tone. A
    /// together action has a group instead, and carries no attribute.
    pub fn is_passion(&self) -> bool {
        matches!(
            self,
            UserAction::FrenchKiss
                | UserAction::Tease
                | UserAction::Lick
                | UserAction::Touch
                | UserAction::AskMassage
        )
    }

    /// The group of the kind this together action places (spec 2026-11-27
    /// §4.1); `None` for every other action, an `ask_wear` included: it places
    /// no kind, so the `erotic` fixed moment, which reads this, takes no
    /// accepted passion-group outfit for one (spec 2026-12-01-ask-wear-design.md
    /// §5).
    /// The rules that read an action's own group read `group`.
    pub fn together_group(&self) -> Option<ActionGroup> {
        self.together_kind().and_then(EventKind::together_group)
    }

    /// The group of this action (spec 2026-12-01-ask-wear-design.md §5): the
    /// together kind's when it places one, an `ask_wear`'s style's (general
    /// without a style); `None` for every other action.
    pub fn group(&self) -> Option<ActionGroup> {
        match self {
            UserAction::AskWear { style, .. } => {
                Some(style.map_or(ActionGroup::General, WearStyle::group))
            }
            UserAction::AskWearAccessory { .. } => Some(ActionGroup::General),
            _ => self.together_group(),
        }
    }

    /// The status ask this action puts to her (spec 2026-11-23-affinity-50-
    /// design.md §8): `propose` and `break_up`. `None` for every other
    /// action.
    pub fn status_ask(&self) -> Option<StatusAsk> {
        match self {
            UserAction::Propose => Some(StatusAsk::Propose),
            UserAction::BreakUp => Some(StatusAsk::BreakUp),
            _ => None,
        }
    }

    /// The event an accepted together action puts her in: `None` for every
    /// other action.
    pub fn together_kind(&self) -> Option<EventKind> {
        match self {
            UserAction::ShowerTogether => Some(EventKind::ShoweringTogether),
            UserAction::BathTogether => Some(EventKind::BathingTogether),
            UserAction::SaunaTogether => Some(EventKind::SaunaTogether),
            UserAction::HotSpringTogether => Some(EventKind::HotSpringTogether),
            UserAction::FightTogether => Some(EventKind::FightingTogether),
            UserAction::ToiletTogether => Some(EventKind::UsingToiletTogether),
            UserAction::SmokeTogether => Some(EventKind::SmokingTogether),
            UserAction::FallAsleepTogether => Some(EventKind::AsleepTogether),
            UserAction::SexTogether { .. } => Some(EventKind::HavingSexTogether),
            UserAction::WalkTogether => Some(EventKind::WalkingTogether),
            UserAction::SmokeWeedTogether => Some(EventKind::SmokingWeedTogether),
            UserAction::JogTogether => Some(EventKind::JoggingTogether),
            UserAction::YogaTogether => Some(EventKind::YogaTogether),
            UserAction::StargazeTogether => Some(EventKind::StargazingTogether),
            UserAction::RideHorseTogether => Some(EventKind::HorseRidingTogether),
            UserAction::StreakTogether => Some(EventKind::StreakingTogether),
            UserAction::DrinkTogether => Some(EventKind::DrinkingTogether),
            UserAction::WorkoutTogether => Some(EventKind::WorkingOutTogether),
            UserAction::SwimTogether => Some(EventKind::SwimmingTogether),
            UserAction::ScubaDiveTogether => Some(EventKind::ScubaDivingTogether),
            UserAction::SurfTogether => Some(EventKind::SurfingTogether),
            UserAction::WindsurfTogether => Some(EventKind::WindsurfingTogether),
            UserAction::CycleTogether => Some(EventKind::CyclingTogether),
            UserAction::HikeTogether => Some(EventKind::HikingTogether),
            UserAction::SkiTogether => Some(EventKind::SkiingTogether),
            UserAction::DanceTogether { .. } => Some(EventKind::DancingTogether),
            UserAction::AdventureTogether => Some(EventKind::AdventuringTogether),
            UserAction::PlayWithFireTogether => Some(EventKind::PlayingWithFireTogether),
            UserAction::SingTogether => Some(EventKind::SingingTogether),
            UserAction::SkinnyDipTogether => Some(EventKind::SkinnyDippingTogether),
            UserAction::FreeDiveTogether => Some(EventKind::FreeDivingTogether),
            UserAction::SurfNakedTogether => Some(EventKind::NakedSurfingTogether),
            UserAction::CommitCrimeTogether => Some(EventKind::CommittingCrimeTogether),
            UserAction::FishTogether => Some(EventKind::FishingTogether),
            UserAction::RideHorseNakedTogether => Some(EventKind::NakedHorseRidingTogether),
            UserAction::YogaNakedTogether => Some(EventKind::NakedYogaTogether),
            UserAction::HikeNakedTogether => Some(EventKind::NakedHikingTogether),
            UserAction::SkiNakedTogether => Some(EventKind::NakedSkiingTogether),
            UserAction::HotSpringNakedTogether => Some(EventKind::NakedHotSpringTogether),
            UserAction::DanceNakedTogether { .. } => Some(EventKind::NakedDancingTogether),
            UserAction::MassageTogether => Some(EventKind::MassagingTogether),
            UserAction::MassageNakedTogether => Some(EventKind::NakedMassagingTogether),
            UserAction::DiscoTogether => Some(EventKind::DiscoTogether),
            UserAction::RockClimbTogether => Some(EventKind::RockClimbingTogether),
            UserAction::MushroomTogether => Some(EventKind::EatingMushroomsTogether),
            UserAction::SunbatheTogether => Some(EventKind::SunbathingTogether),
            UserAction::ViewHouseTogether => Some(EventKind::HouseViewingTogether),
            UserAction::HotpotTogether => Some(EventKind::EatingHotpotTogether),
            UserAction::HighSpeedRailTogether => Some(EventKind::OnHighSpeedRailTogether),
            UserAction::TreatMeal | UserAction::AskTreatMeal => Some(EventKind::EatingTogether),
            UserAction::TreatMilkTea | UserAction::AskTreatMilkTea => {
                Some(EventKind::DrinkingMilkTeaTogether)
            }
            UserAction::CookTogether => Some(EventKind::CookingTogether),
            UserAction::SparTogether => Some(EventKind::SparringTogether),
            UserAction::QuarrelTogether => Some(EventKind::QuarrelingTogether),
            UserAction::BuyCarTogether => Some(EventKind::CarBuyingTogether),
            UserAction::CampTogether => Some(EventKind::CampingTogether),
            UserAction::BbqTogether => Some(EventKind::BarbecuingTogether),
            UserAction::HuntTogether => Some(EventKind::HuntingTogether),
            UserAction::FarmTogether => Some(EventKind::FarmingTogether),
            UserAction::CatchFishTogether => Some(EventKind::CatchingFishTogether),
            UserAction::CatchFishNakedTogether => Some(EventKind::NakedCatchingFishTogether),
            UserAction::SeafoodTogether => Some(EventKind::EatingSeafoodTogether),
            UserAction::InternetCafeTogether => Some(EventKind::AtInternetCafeTogether),
            UserAction::BodyWashTogether => Some(EventKind::BodyWashingTogether),
            UserAction::HotTubTogether => Some(EventKind::HotTubTogether),
            UserAction::CustomTogether { .. } => Some(EventKind::CustomTogether),
            _ => None,
        }
    }

    /// How far the user's `fkk` undresses the pair: for a together action,
    /// the kind it places (spec 2026-12-05-fkk-and-thrill-moves-design.md
    /// §6); for an `ask_wear`, the outfit asked for half undressed, never
    /// naked, when the pair reads as compatible and the style is not
    /// `topless`, which is a way of wearing what she has on (spec 2026-12-05-
    /// sauna-ladder-and-ask-wear-fkk-design.md §7.2), nor `leaf`, which has
    /// nothing to undo (spec 2026-12-09-world-classes-six-together-actions-
    /// leaf-makeup-thunder-design.md §3). `None` for every other
    /// action. `romance_compatible` is the pair as `scope::pair_read` reads
    /// it.
    pub fn fkk_undress(&self, fkk: bool, romance_compatible: bool) -> Option<Undress> {
        if let UserAction::AskWear { style, .. } = self {
            let ignores_fkk = matches!(style, Some(WearStyle::Topless | WearStyle::Leaf));
            return (fkk && romance_compatible && !ignores_fkk).then_some(Undress::Half);
        }
        self.together_kind()?
            .undressed_by_fkk(fkk, romance_compatible)
    }

    /// Whether the action holds words the user typed: the text of a `custom`
    /// or a `custom_together`, a `name` given to a gift, an outfit, a dance or
    /// an act, a `gift`'s name, a `date`'s place and content. An action without
    /// any is one the engine words whole, from the button the user pressed.
    pub fn carries_user_words(&self) -> bool {
        let typed = |s: &str| !s.trim().is_empty();
        match self {
            UserAction::Custom { text } | UserAction::CustomTogether { text } => typed(text),
            UserAction::Give { name, .. }
            | UserAction::AskDancing { name, .. }
            | UserAction::AskWear { name, .. }
            | UserAction::DanceTogether { name, .. }
            | UserAction::DanceNakedTogether { name, .. }
            | UserAction::SexTogether { name, .. } => name.as_deref().is_some_and(typed),
            UserAction::Gift { name, .. } => typed(name),
            UserAction::Date { place, content, .. } => typed(place) || typed(content),
            // Every other action, by name: one added later has to be placed
            // on one side before this compiles.
            UserAction::Kiss
            | UserAction::Hug
            | UserAction::Touch
            | UserAction::Lick
            | UserAction::FrenchKiss
            | UserAction::HugFromBehind
            | UserAction::Tease
            | UserAction::Pat
            | UserAction::Wink
            | UserAction::Blink
            | UserAction::AskMassage
            | UserAction::Photo
            | UserAction::Bluff
            | UserAction::Threaten
            | UserAction::Trick
            | UserAction::Strip
            | UserAction::AskStrip
            | UserAction::ShowerTogether
            | UserAction::BathTogether
            | UserAction::SaunaTogether
            | UserAction::ToiletTogether
            | UserAction::SmokeTogether
            | UserAction::FallAsleepTogether
            | UserAction::WalkTogether
            | UserAction::SmokeWeedTogether
            | UserAction::JogTogether
            | UserAction::YogaTogether
            | UserAction::StargazeTogether
            | UserAction::RideHorseTogether
            | UserAction::StreakTogether
            | UserAction::DrinkTogether
            | UserAction::Propose
            | UserAction::BreakUp
            | UserAction::HotSpringTogether
            | UserAction::FightTogether
            | UserAction::WorkoutTogether
            | UserAction::SwimTogether
            | UserAction::ScubaDiveTogether
            | UserAction::SurfTogether
            | UserAction::WindsurfTogether
            | UserAction::CycleTogether
            | UserAction::HikeTogether
            | UserAction::SkiTogether
            | UserAction::AdventureTogether
            | UserAction::PlayWithFireTogether
            | UserAction::SingTogether
            | UserAction::SkinnyDipTogether
            | UserAction::FreeDiveTogether
            | UserAction::SurfNakedTogether
            | UserAction::CommitCrimeTogether
            | UserAction::FishTogether
            | UserAction::RideHorseNakedTogether
            | UserAction::YogaNakedTogether
            | UserAction::HikeNakedTogether
            | UserAction::SkiNakedTogether
            | UserAction::HotSpringNakedTogether
            | UserAction::MassageTogether
            | UserAction::MassageNakedTogether
            | UserAction::DiscoTogether
            | UserAction::RockClimbTogether
            | UserAction::MushroomTogether
            | UserAction::SunbatheTogether
            | UserAction::ViewHouseTogether
            | UserAction::HotpotTogether
            | UserAction::HighSpeedRailTogether
            | UserAction::TreatMeal
            | UserAction::TreatMilkTea
            | UserAction::AskTreatMeal
            | UserAction::AskTreatMilkTea
            | UserAction::CookTogether
            | UserAction::SparTogether
            | UserAction::QuarrelTogether
            | UserAction::BuyCarTogether
            | UserAction::CampTogether
            | UserAction::BbqTogether
            | UserAction::HuntTogether
            | UserAction::FarmTogether
            | UserAction::CatchFishTogether
            | UserAction::CatchFishNakedTogether
            | UserAction::SeafoodTogether
            | UserAction::BodyWashTogether
            | UserAction::InternetCafeTogether
            | UserAction::HotTubTogether
            | UserAction::Challenge
            | UserAction::Bet
            | UserAction::PlayMahjong
            | UserAction::PlayPoker
            | UserAction::ChallengeCooking
            | UserAction::AskWearAccessory { .. }
            | UserAction::Tip { .. } => false,
        }
    }

    /// The user's own words of a `custom_together`, a `sex_together`'s act
    /// name, or the words of a dance together that names its style: what the
    /// event it places is about. `None` for every other action.
    pub fn together_text(&self) -> Option<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        match self {
            UserAction::CustomTogether { text } => Some(Cow::Borrowed(text)),
            UserAction::SexTogether { name, .. } => name.as_deref().map(Cow::Borrowed),
            UserAction::DanceTogether { .. } | UserAction::DanceNakedTogether { .. } => {
                self.dance_words().map(Cow::Owned)
            }
            _ => None,
        }
    }

    /// The words of the dance a dance action names (spec
    /// 2026-11-28-dance-styles-design.md §6); `None` for a dance action
    /// without a style and for every other action.
    pub fn dance_words(&self) -> Option<String> {
        match self {
            UserAction::AskDancing { style, name }
            | UserAction::DanceTogether { style, name }
            | UserAction::DanceNakedTogether { style, name } => {
                style.map(|s| dance_words(s, name.as_deref()))
            }
            _ => None,
        }
    }

    /// The `ask_wear` without a style.
    pub const fn ask_wear() -> Self {
        UserAction::AskWear {
            style: None,
            name: None,
        }
    }

    /// The style and the name of an `ask_wear` (spec
    /// 2026-12-01-ask-wear-design.md §6); `None` for every other action.
    pub fn wear(&self) -> Option<(Option<WearStyle>, Option<&str>)> {
        match self {
            UserAction::AskWear { style, name } => Some((*style, name.as_deref())),
            _ => None,
        }
    }

    /// The accessory of an `ask_wear_accessory`; `None` for every other
    /// action.
    pub fn accessory(&self) -> Option<Accessory> {
        match self {
            UserAction::AskWearAccessory { accessory } => Some(*accessory),
            _ => None,
        }
    }

    /// The three dance actions without a style: what each was before a style
    /// could be named.
    pub const fn ask_dancing() -> Self {
        UserAction::AskDancing {
            style: None,
            name: None,
        }
    }

    pub const fn dance_together() -> Self {
        UserAction::DanceTogether {
            style: None,
            name: None,
        }
    }

    pub const fn dance_naked_together() -> Self {
        UserAction::DanceNakedTogether {
            style: None,
            name: None,
        }
    }

    /// What this action has her take, and how many: a `give` its item and
    /// quantity, a habit action one cigarette, herb or drink (spec
    /// 2026-11-23-twelve-together-actions-and-propose-design.md §5), a hot
    /// pot one dish (spec 2026-12-06-together-actions-dances-items-habits-
    /// and-lucky-color-design.md §2.2), a meal or cooking together one dish
    /// and a milk tea one milk tea, whoever pays (spec 2026-12-08-card-v1-6-
    /// cooking-treats-and-meal-invitations-design.md §3.1). The need move and
    /// the lingering effect read it, and so does the habit roll, except that
    /// it reads a hot pot and cooking on their own keys
    /// (`Habits::rolls_on_action`). `None` for every other action, magic
    /// mushrooms included.
    pub fn consumed(&self) -> Option<(GivenItem, u8)> {
        match self {
            UserAction::Give { item, quantity, .. } => Some((*item, *quantity)),
            UserAction::SmokeTogether => Some((GivenItem::Cigarette, 1)),
            UserAction::SmokeWeedTogether => Some((GivenItem::Herb, 1)),
            UserAction::DrinkTogether => Some((GivenItem::Alcohol, 1)),
            UserAction::HotpotTogether
            | UserAction::TreatMeal
            | UserAction::AskTreatMeal
            | UserAction::CookTogether
            | UserAction::BbqTogether
            | UserAction::SeafoodTogether => Some((GivenItem::Cuisine, 1)),
            UserAction::TreatMilkTea | UserAction::AskTreatMilkTea => Some((GivenItem::MilkTea, 1)),
            _ => None,
        }
    }

    /// The lines a refusal of this action drops, each one tier (spec
    /// 2026-11-27-together-action-groups-design.md §5.3). Friendship
    /// (`bond`): handing something over, giving something to keep, a thrill
    /// action, a scuba dive, a surf or a windsurf, a shower, a bath, a hot
    /// spring or a sauna together (a general activity with no sexual meaning,
    /// which a body wash and a hot tub together are not), or a jog, a hike, a
    /// fishing trip, a bike ride or a horse ride, which she may turn down only
    /// for not caring for the outdoors. Both lines: the naturism counterpart
    /// of one of those outdoor five (a streak, a naked hike, a naked ride,
    /// catching fish naked), and a `sex_together` that names its act (spec
    /// 2026-11-27-passion-group-design.md §6). An `ask_wear` is turned down
    /// on the line of its group: bond in the thrill group (`topless`),
    /// chemistry otherwise (spec 2026-12-01-ask-wear-design.md §5). Romance
    /// (`chemistry`): every other physical gesture. None: a tip (spec
    /// 2026-10-11 §6), seeing through a bluff, a threat or a trick (spec
    /// 2026-11-08 §2.2), turning down a date, a proposal, a break-up, a
    /// challenge, a bet or a quarrel (spec 2026-12-09-world-classes-six-
    /// together-actions-leaf-makeup-thunder-design.md §4.2), a game of
    /// mahjong or poker or a cooking challenge (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §5).
    pub fn refusal_lines(&self) -> &'static [AffinityLine] {
        use AffinityLine::{Bond, Chemistry};
        match self {
            UserAction::Tip { .. }
            | UserAction::Bluff
            | UserAction::Threaten
            | UserAction::Trick
            | UserAction::Propose
            | UserAction::BreakUp
            | UserAction::Challenge
            | UserAction::Bet
            | UserAction::PlayMahjong
            | UserAction::PlayPoker
            | UserAction::ChallengeCooking
            | UserAction::Date { .. }
            | UserAction::QuarrelTogether => &[],
            UserAction::Give { .. } | UserAction::Gift { .. } => &[Bond],
            // A named passion act (spec 2026-11-27-passion-group-design.md §6).
            UserAction::SexTogether { name: Some(_), .. } => &[Bond, Chemistry],
            // The three sea actions drop bond, as the thrill group they came
            // from does; a swim falls through to chemistry (spec
            // 2026-12-13-water-group-and-goodwill-design.md §2).
            UserAction::ScubaDiveTogether
            | UserAction::SurfTogether
            | UserAction::WindsurfTogether => &[Bond],
            // These four are a general activity with no sexual meaning.
            UserAction::ShowerTogether
            | UserAction::BathTogether
            | UserAction::HotSpringTogether
            | UserAction::SaunaTogether => &[Bond],
            a if a.group() == Some(ActionGroup::Thrill) => &[Bond],
            a if BOND_ON_REFUSAL.contains(a) => &[Bond],
            a => match a.together_kind() {
                Some(k)
                    if k.clothed_counterpart().is_some_and(|c| {
                        BOND_ON_REFUSAL.iter().any(|o| o.together_kind() == Some(c))
                    }) =>
                {
                    &[Bond, Chemistry]
                }
                _ => &[Chemistry],
            },
        }
    }
}

/// The action as the user row's `metadata.action` stores it: its own JSON,
/// with `"fkk": true` beside the fields when the user set `fkk` (spec
/// 2026-12-05-fkk-and-thrill-moves-design.md §5.2). The key is never written
/// false, and `UserAction` ignores it on parse, so the stored object still
/// reads as the action.
pub fn stored_action(action: &UserAction, fkk: bool) -> serde_json::Value {
    let mut stored = serde_json::to_value(action).expect("UserAction serializes");
    if fkk {
        if let Some(object) = stored.as_object_mut() {
            object.insert("fkk".into(), serde_json::Value::Bool(true));
        }
    }
    stored
}

/// Whether a stored `metadata.action` carries `fkk: true`.
pub fn stored_fkk(raw: &serde_json::Value) -> bool {
    raw.get("fkk") == Some(&serde_json::Value::Bool(true))
}

/// Which dance a dance action names (spec 2026-11-28-dance-styles-design.md
/// §4). Wording only: no rule reads it. `Custom` is a dance in the user's own
/// words, carried in the action's `name`. Stored in the user row's
/// `metadata.action`, so the serde names are a persisted contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DanceStyle {
    Ballroom,
    Courtly,
    Sexy,
    Tiktok,
    House,
    Hiphop,
    Flamenco,
    Oriental,
    Indian,
    Arabic,
    Ballet,
    Jazz,
    Latin,
    Tango,
    Cossack,
    Austronesian,
    Indigenous,
    African,
    Kpop,
    Pole,
    Folk,
    Contemporary,
    Geisha,
    Disco,
    Street,
    Breaking,
    Popping,
    Locking,
    Waacking,
    Voguing,
    Krump,
    Shuffle,
    Hula,
    Turkish,
    Taike,
    Belly,
    Custom,
}

impl DanceStyle {
    /// Every style, `Custom` last.
    pub const ALL: [DanceStyle; 37] = [
        DanceStyle::Ballroom,
        DanceStyle::Courtly,
        DanceStyle::Sexy,
        DanceStyle::Tiktok,
        DanceStyle::House,
        DanceStyle::Hiphop,
        DanceStyle::Flamenco,
        DanceStyle::Oriental,
        DanceStyle::Indian,
        DanceStyle::Arabic,
        DanceStyle::Ballet,
        DanceStyle::Jazz,
        DanceStyle::Latin,
        DanceStyle::Tango,
        DanceStyle::Cossack,
        DanceStyle::Austronesian,
        DanceStyle::Indigenous,
        DanceStyle::African,
        DanceStyle::Kpop,
        DanceStyle::Pole,
        DanceStyle::Folk,
        DanceStyle::Contemporary,
        DanceStyle::Geisha,
        DanceStyle::Disco,
        DanceStyle::Street,
        DanceStyle::Breaking,
        DanceStyle::Popping,
        DanceStyle::Locking,
        DanceStyle::Waacking,
        DanceStyle::Voguing,
        DanceStyle::Krump,
        DanceStyle::Shuffle,
        DanceStyle::Hula,
        DanceStyle::Turkish,
        DanceStyle::Taike,
        DanceStyle::Belly,
        DanceStyle::Custom,
    ];

    /// The stored and wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            DanceStyle::Ballroom => "ballroom",
            DanceStyle::Courtly => "courtly",
            DanceStyle::Sexy => "sexy",
            DanceStyle::Tiktok => "tiktok",
            DanceStyle::House => "house",
            DanceStyle::Hiphop => "hiphop",
            DanceStyle::Flamenco => "flamenco",
            DanceStyle::Oriental => "oriental",
            DanceStyle::Indian => "indian",
            DanceStyle::Arabic => "arabic",
            DanceStyle::Ballet => "ballet",
            DanceStyle::Jazz => "jazz",
            DanceStyle::Latin => "latin",
            DanceStyle::Tango => "tango",
            DanceStyle::Cossack => "cossack",
            DanceStyle::Austronesian => "austronesian",
            DanceStyle::Indigenous => "indigenous",
            DanceStyle::African => "african",
            DanceStyle::Kpop => "kpop",
            DanceStyle::Pole => "pole",
            DanceStyle::Folk => "folk",
            DanceStyle::Contemporary => "contemporary",
            DanceStyle::Geisha => "geisha",
            DanceStyle::Disco => "disco",
            DanceStyle::Street => "street",
            DanceStyle::Breaking => "breaking",
            DanceStyle::Popping => "popping",
            DanceStyle::Locking => "locking",
            DanceStyle::Waacking => "waacking",
            DanceStyle::Voguing => "voguing",
            DanceStyle::Krump => "krump",
            DanceStyle::Shuffle => "shuffle",
            DanceStyle::Hula => "hula",
            DanceStyle::Turkish => "turkish",
            DanceStyle::Taike => "taike",
            DanceStyle::Belly => "belly",
            DanceStyle::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.as_str() == s)
    }

    /// What the prompts call the dance; `None` for `Custom`, which is called
    /// by its name.
    pub fn zh(self) -> Option<&'static str> {
        Some(match self {
            DanceStyle::Ballroom => "交际舞",
            DanceStyle::Courtly => "宫廷舞",
            DanceStyle::Sexy => "性感的舞",
            DanceStyle::Tiktok => "TikTok 舞",
            DanceStyle::House => "House 舞",
            DanceStyle::Hiphop => "嘻哈舞",
            DanceStyle::Flamenco => "弗拉明戈",
            DanceStyle::Oriental => "东方古风舞",
            DanceStyle::Indian => "印度舞",
            DanceStyle::Arabic => "阿拉伯舞",
            DanceStyle::Ballet => "芭蕾",
            DanceStyle::Jazz => "爵士舞",
            DanceStyle::Latin => "拉丁舞",
            DanceStyle::Tango => "探戈",
            DanceStyle::Cossack => "哥萨克舞",
            DanceStyle::Austronesian => "南岛语族的传统舞",
            DanceStyle::Indigenous => "原住民的传统舞",
            DanceStyle::African => "非洲舞",
            DanceStyle::Kpop => "韩舞",
            DanceStyle::Pole => "钢管舞",
            DanceStyle::Folk => "民族舞",
            DanceStyle::Contemporary => "现代舞",
            DanceStyle::Geisha => "日本艺伎舞",
            DanceStyle::Disco => "迪斯科",
            DanceStyle::Street => "街舞",
            DanceStyle::Breaking => "霹雳舞",
            DanceStyle::Popping => "机械舞",
            DanceStyle::Locking => "锁舞",
            DanceStyle::Waacking => "甩手舞",
            DanceStyle::Voguing => "Voguing",
            DanceStyle::Krump => "狂派舞",
            DanceStyle::Shuffle => "曳步舞",
            DanceStyle::Hula => "夏威夷草裙舞",
            DanceStyle::Turkish => "土耳其舞",
            DanceStyle::Taike => "台客舞",
            DanceStyle::Belly => "埃及肚皮舞",
            DanceStyle::Custom => return None,
        })
    }
}

/// The words that stand for 舞 in a dance's phrase (spec
/// 2026-11-28-dance-styles-design.md §6): the style's own, or the user's
/// `name` quoted with 「」 so that it reads as data. A `Custom` without a name
/// reads as a plain dance.
pub fn dance_words(style: DanceStyle, name: Option<&str>) -> String {
    match (style.zh(), name) {
        (Some(words), _) => words.to_string(),
        (None, Some(name)) => format!("「{name}」"),
        (None, None) => "舞".to_string(),
    }
}

/// Which outfit an `ask_wear` names (spec 2026-12-01-ask-wear-design.md §4).
/// The style sets the action's group and, for three of them, whether she keeps
/// it into the water (`kept_in`). `Custom` is an outfit in the user's own
/// words, carried in the action's `name`. Stored in the user row's
/// `metadata.action`, so the serde names are a persisted contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WearStyle {
    Home,
    Casual,
    Sportswear,
    WorkUniform,
    Underwear,
    Lingerie,
    Swimsuit,
    Formal,
    Gown,
    Military,
    Favorite,
    Folk,
    Summer,
    Winter,
    Maid,
    Kimono,
    Qipao,
    Hawaiian,
    Towel,
    Bathrobe,
    Topless,
    Pajamas,
    SexyPajamas,
    Hanfu,
    CourtDress,
    Yuppie,
    Gentleman,
    JkUniform,
    Jersey,
    Yukata,
    /// A few leaves for clothes: a naturism outfit (spec 2026-12-06-together-
    /// actions-dances-items-habits-and-lucky-color-design.md §4.4).
    Leaves,
    /// A few leaves over her and nothing else, not clothes made of leaves
    /// (spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §3).
    Leaf,
    Ninja,
    Samurai,
    /// Spec 2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-
    /// design.md §4.
    Nurse,
    Nun,
    Monk,
    /// An apron and nothing else: a naturism outfit (§4).
    NakedApron,
    Custom,
}

impl WearStyle {
    /// Every style, `Custom` last.
    pub const ALL: [WearStyle; 39] = [
        WearStyle::Home,
        WearStyle::Casual,
        WearStyle::Sportswear,
        WearStyle::WorkUniform,
        WearStyle::Underwear,
        WearStyle::Lingerie,
        WearStyle::Swimsuit,
        WearStyle::Formal,
        WearStyle::Gown,
        WearStyle::Military,
        WearStyle::Favorite,
        WearStyle::Folk,
        WearStyle::Summer,
        WearStyle::Winter,
        WearStyle::Maid,
        WearStyle::Kimono,
        WearStyle::Qipao,
        WearStyle::Hawaiian,
        WearStyle::Towel,
        WearStyle::Bathrobe,
        WearStyle::Topless,
        WearStyle::Pajamas,
        WearStyle::SexyPajamas,
        WearStyle::Hanfu,
        WearStyle::CourtDress,
        WearStyle::Yuppie,
        WearStyle::Gentleman,
        WearStyle::JkUniform,
        WearStyle::Jersey,
        WearStyle::Yukata,
        WearStyle::Leaves,
        WearStyle::Leaf,
        WearStyle::Ninja,
        WearStyle::Samurai,
        WearStyle::Nurse,
        WearStyle::Nun,
        WearStyle::Monk,
        WearStyle::NakedApron,
        WearStyle::Custom,
    ];

    /// The stored and wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            WearStyle::Home => "home",
            WearStyle::Casual => "casual",
            WearStyle::Sportswear => "sportswear",
            WearStyle::WorkUniform => "work_uniform",
            WearStyle::Underwear => "underwear",
            WearStyle::Lingerie => "lingerie",
            WearStyle::Swimsuit => "swimsuit",
            WearStyle::Formal => "formal",
            WearStyle::Gown => "gown",
            WearStyle::Military => "military",
            WearStyle::Favorite => "favorite",
            WearStyle::Folk => "folk",
            WearStyle::Summer => "summer",
            WearStyle::Winter => "winter",
            WearStyle::Maid => "maid",
            WearStyle::Kimono => "kimono",
            WearStyle::Qipao => "qipao",
            WearStyle::Hawaiian => "hawaiian",
            WearStyle::Towel => "towel",
            WearStyle::Bathrobe => "bathrobe",
            WearStyle::Topless => "topless",
            WearStyle::Pajamas => "pajamas",
            WearStyle::SexyPajamas => "sexy_pajamas",
            WearStyle::Hanfu => "hanfu",
            WearStyle::CourtDress => "court_dress",
            WearStyle::Yuppie => "yuppie",
            WearStyle::Gentleman => "gentleman",
            WearStyle::JkUniform => "jk_uniform",
            WearStyle::Jersey => "jersey",
            WearStyle::Yukata => "yukata",
            WearStyle::Leaves => "leaves",
            WearStyle::Leaf => "leaf",
            WearStyle::Ninja => "ninja",
            WearStyle::Samurai => "samurai",
            WearStyle::Nurse => "nurse",
            WearStyle::Nun => "nun",
            WearStyle::Monk => "monk",
            WearStyle::NakedApron => "naked_apron",
            WearStyle::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.as_str() == s)
    }

    /// What the prompts call the outfit; `None` for `Custom`, which is called
    /// by its name.
    pub fn zh(self) -> Option<&'static str> {
        Some(match self {
            WearStyle::Home => "家居服",
            WearStyle::Casual => "休闲服",
            WearStyle::Sportswear => "运动服",
            WearStyle::WorkUniform => "工作制服",
            WearStyle::Underwear => "内衣",
            WearStyle::Lingerie => "性感内衣",
            WearStyle::Swimsuit => "泳衣",
            WearStyle::Formal => "正装",
            WearStyle::Gown => "礼服",
            WearStyle::Military => "军服",
            WearStyle::Favorite => "你最喜欢的那身衣服",
            WearStyle::Folk => "民族服装",
            WearStyle::Summer => "夏装（热裤、短裤这类）",
            WearStyle::Winter => "冬装",
            WearStyle::Maid => "女仆装",
            WearStyle::Kimono => "和服",
            WearStyle::Qipao => "旗袍",
            WearStyle::Hawaiian => "夏威夷衫",
            WearStyle::Towel => "浴巾",
            WearStyle::Bathrobe => "浴袍",
            WearStyle::Topless => "上空",
            WearStyle::Pajamas => "睡衣",
            WearStyle::SexyPajamas => "性感睡衣",
            WearStyle::Hanfu => "汉服",
            WearStyle::CourtDress => "西式宫廷服",
            WearStyle::Yuppie => "雅痞装",
            WearStyle::Gentleman => "绅士服",
            WearStyle::JkUniform => "日式校服（JK 制服）",
            WearStyle::Jersey => "球衣",
            WearStyle::Yukata => "日式浴衣",
            WearStyle::Leaves => "树叶做的衣服",
            WearStyle::Leaf => "几片树叶",
            WearStyle::Ninja => "忍者服",
            WearStyle::Samurai => "日本武士服",
            WearStyle::Nurse => "护士服",
            WearStyle::Nun => "修女服",
            WearStyle::Monk => "和尚服",
            WearStyle::NakedApron => "裸体围裙",
            WearStyle::Custom => return None,
        })
    }

    /// The group of an `ask_wear` of this style (spec
    /// 2026-12-01-ask-wear-design.md §4; spec 2026-12-04-ask-wear-more-styles-
    /// design.md): `underwear`, `towel`, `leaves`, `leaf` and `naked_apron` naturism,
    /// `lingerie` and `sexy_pajamas` passion, `topless` thrill, every other
    /// style, `custom` included, general.
    pub fn group(self) -> ActionGroup {
        match self {
            WearStyle::Underwear
            | WearStyle::Towel
            | WearStyle::Leaves
            | WearStyle::Leaf
            | WearStyle::NakedApron => ActionGroup::Nude,
            WearStyle::Lingerie | WearStyle::SexyPajamas => ActionGroup::Sex,
            WearStyle::Topless => ActionGroup::Thrill,
            _ => ActionGroup::General,
        }
    }

    /// Whether she keeps this outfit into an event of `kind` instead of the
    /// engine dressing her for it (spec 2026-12-01-ask-wear-design.md §10): a
    /// swimsuit or a towel into any of the five clothed wet kinds and into
    /// sunbathing, which is dressed as a swim (spec 2026-12-06-together-
    /// actions-dances-items-habits-and-lucky-color-design.md §2.1), a bathrobe
    /// or a yukata into the hot spring and the sauna (spec 2026-12-05-sauna-
    /// ladder-and-ask-wear-fkk-design.md §6).
    pub fn kept_in(self, kind: EventKind) -> bool {
        use EventKind::{
            HotSpringTogether, SaunaTogether, ScubaDivingTogether, SunbathingTogether,
            SurfingTogether, SwimmingTogether, WindsurfingTogether,
        };
        match self {
            WearStyle::Swimsuit | WearStyle::Towel => matches!(
                kind,
                SwimmingTogether
                    | SunbathingTogether
                    | ScubaDivingTogether
                    | SurfingTogether
                    | WindsurfingTogether
                    | HotSpringTogether
                    | SaunaTogether
            ),
            WearStyle::Bathrobe | WearStyle::Yukata => {
                matches!(kind, HotSpringTogether | SaunaTogether)
            }
            _ => false,
        }
    }
}

/// The words of the outfit an `ask_wear` names (spec
/// 2026-12-01-ask-wear-design.md §7): the style's own, or the user's `name`
/// quoted with 「」 so that it reads as data. A `Custom` without a name names
/// no outfit, and reads as an ask without a style.
pub fn wear_words(style: WearStyle, name: Option<&str>) -> Option<String> {
    match (style.zh(), name) {
        (Some(words), _) => Some(words.to_string()),
        (None, Some(name)) => Some(format!("「{name}」")),
        (None, None) => None,
    }
}

/// What an `ask_wear_accessory` asks her to put on (spec
/// 2026-12-11-ask-wear-accessory-four-worlds-removed-and-card-v1-7-1-design.md
/// §4.1; spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
/// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §4). Stored in the user row's `metadata.action`, so the serde names are a
/// persisted contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accessory {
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

impl Accessory {
    pub const ALL: [Accessory; 9] = [
        Accessory::Mask,
        Accessory::Necklace,
        Accessory::Earrings,
        Accessory::Lipstick,
        Accessory::Shoes,
        Accessory::Socks,
        Accessory::Stockings,
        Accessory::Hat,
        Accessory::TattooSticker,
    ];

    /// The stored and wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Accessory::Mask => "mask",
            Accessory::Necklace => "necklace",
            Accessory::Earrings => "earrings",
            Accessory::Lipstick => "lipstick",
            Accessory::Shoes => "shoes",
            Accessory::Socks => "socks",
            Accessory::Stockings => "stockings",
            Accessory::Hat => "hat",
            Accessory::TattooSticker => "tattoo_sticker",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == s)
    }

    /// What the prompts call it.
    pub fn zh(self) -> &'static str {
        match self {
            Accessory::Mask => "口罩",
            Accessory::Necklace => "项链",
            Accessory::Earrings => "耳环",
            Accessory::Lipstick => "口红",
            Accessory::Shoes => "鞋子",
            Accessory::Socks => "袜子",
            Accessory::Stockings => "丝袜",
            Accessory::Hat => "帽子",
            Accessory::TattooSticker => "纹身贴纸",
        }
    }

    /// The phrase her clothing line ends with once she has it on.
    pub fn worn(self) -> &'static str {
        match self {
            Accessory::Lipstick => "涂着口红",
            Accessory::Mask => "戴着口罩",
            Accessory::Necklace => "戴着项链",
            Accessory::Earrings => "戴着耳环",
            Accessory::Shoes => "穿着鞋子",
            Accessory::Socks => "穿着袜子",
            Accessory::Stockings => "穿着丝袜",
            Accessory::Hat => "戴着帽子",
            Accessory::TattooSticker => "贴着纹身贴纸",
        }
    }

    /// The verb of putting it on.
    pub fn verb(self) -> &'static str {
        match self {
            Accessory::Lipstick => "涂上",
            Accessory::Shoes | Accessory::Socks | Accessory::Stockings => "穿上",
            Accessory::TattooSticker => "贴上",
            Accessory::Mask | Accessory::Necklace | Accessory::Earrings | Accessory::Hat => "戴上",
        }
    }

    /// What a refusal of it is called.
    pub fn refusal(self) -> &'static str {
        match self {
            Accessory::Lipstick => "不涂",
            Accessory::Shoes | Accessory::Socks | Accessory::Stockings => "不穿",
            Accessory::TattooSticker => "不贴",
            Accessory::Mask | Accessory::Necklace | Accessory::Earrings | Accessory::Hat => "不戴",
        }
    }
}

/// What a `give` action hands over. Consumables linger on the persona
/// (`effects::curve`); valuables do not (spec
/// 2026-10-13-give-categories-design.md §2). The category is fixed; the
/// optional `name` on the action is free text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GivenItem {
    Cigarette,
    Alcohol,
    Medicine,
    Food,
    SoftDrink,
    Tea,
    Coffee,
    Herb,
    /// A proper dish or meal; `food` is something to eat.
    Cuisine,
    Dessert,
    Soup,
    /// Something frozen and sweet: a cone, shaved ice, a tub, an ice pop.
    IceTreat,
    /// A cup of milk tea: a soft drink to her curve and her needs (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md §3).
    MilkTea,
    Watch,
    Gem,
    Gold,
    Camera,
    /// Handed over as notes. A `give` request no longer takes it (`tip` is
    /// the money action); stored gives of it still read.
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
    /// Something to defend herself with (spec 2026-12-09-card-v1-6-1-design.md
    /// §6): a valuable, as `gun` is.
    Knife,
    Gun,
    /// A musical instrument, and an album on cassette, CD or vinyl (spec
    /// 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-four-
    /// give-items-and-two-life-events-design.md §6): valuables.
    Instrument,
    Cassette,
    Cd,
    Vinyl,
    /// A pair of shoes (spec 2026-12-13-five-accessories-shoes-six-card-keys-
    /// two-worlds-windsurf-five-life-events-served-model-and-card-v1-7-3-
    /// design.md §5): a valuable, as `handbag` is.
    Shoes,
}

/// Which of the persona's lists an item belongs to (spec
/// 2026-10-12-persona-items-and-gift-design.md): `item` for what she owns,
/// `clothing` for her wardrobe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Item,
    Clothing,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Item => "item",
            ItemKind::Clothing => "clothing",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "item" => Some(ItemKind::Item),
            "clothing" => Some(ItemKind::Clothing),
            _ => None,
        }
    }
}

/// Whether the persona accepts a user action. Decided by the PDE judge before
/// the reply; accept whenever the judge did not decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionResponse {
    Accept,
    Refuse,
}

impl ActionResponse {
    pub fn as_str(self) -> &'static str {
        match self {
            ActionResponse::Accept => "accept",
            ActionResponse::Refuse => "refuse",
        }
    }
}

/// Who settled a turn's action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecidedBy {
    Rule,
    HabitRoll,
    PeriodRoll,
    TasteRoll,
    GoodwillRoll,
    Judge,
    /// An acceptance with no judge answer: the judge was off, failed, timed
    /// out, or answered null.
    Default,
}

impl DecidedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            DecidedBy::Rule => "rule",
            DecidedBy::HabitRoll => "habit_roll",
            DecidedBy::PeriodRoll => "period_roll",
            DecidedBy::TasteRoll => "taste_roll",
            DecidedBy::GoodwillRoll => "goodwill_roll",
            DecidedBy::Judge => "judge",
            DecidedBy::Default => "default",
        }
    }
}

/// Which reference image an image turn should build on. `Face` = the static
/// avatar / face reference; `Previous` = the previously generated image
/// (iteration). Defaults to `Face`. Serialized (snake_case) into the delegated
/// `image_request` SSE frame; deserialized from the PDE verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageRef {
    #[default]
    Face,
    Previous,
}

/// Action decision produced by the PDE. NOT serialized to any DB/SSE wire path
/// (the persisted action string and `FrameActionType` are separate) — so the
/// rename is internal-only and the serde derive is intentionally absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionType {
    ReplyText,
    Ghost,
    ReplyImage,     // reserved — degrades to ReplyText until the image executor ships
    ReplyTextImage, // reserved — degrades to ReplyText until the image executor ships
    /// Out-of-character product answer (PDE action `product_qa`): a dedicated
    /// executor replies from operator-authored product docs; the turn is
    /// invisible to the companion brain. Never produced by the rule engine.
    ProductQa,
    Proactive, // KEPT — built by pde::decide for ProactiveTrigger/AppOpen; matched in post_process
}

impl ActionType {
    /// True for actions that produce a text reply downstream. Image variants are
    /// included so they route through the reply path once the executor ships;
    /// today the PDE guardrails degrade them to `ReplyText` first.
    pub fn is_text_reply(self) -> bool {
        matches!(
            self,
            ActionType::ReplyText | ActionType::ReplyImage | ActionType::ReplyTextImage
        )
    }

    /// True for actions that promise a photo this turn. An empty text
    /// completion on these is the expected shape of an image-only reply, not a
    /// silent turn — the stream's ghost-fallback tagging must not fire for
    /// them (the trailing `image_request` is the turn's real payload).
    pub fn promises_image(self) -> bool {
        matches!(self, ActionType::ReplyImage | ActionType::ReplyTextImage)
    }

    /// True for actions whose turn carries a text reply the persona speaks.
    /// Narrower than `is_text_reply`: a bare `ReplyImage` routes through the
    /// reply path but bears no text, so mode/dice/tone-like inputs drop.
    pub fn bears_text(self) -> bool {
        matches!(self, ActionType::ReplyText | ActionType::ReplyTextImage)
    }
}

/// Tone directive for the reply generation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReplyStyle {
    Warm,
    Neutral,
    Cold,
    Tsundere,
    Excited,
}

/// How this turn's reply relates to the user's message — the judge's call
/// (spec 2026-09-13 §3.1). `None` on the wire means the judge is unsure and
/// the engine's dice take over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyMode {
    Listen,
    Follow,
    Ask,
    Judge,
}

impl ReplyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ReplyMode::Listen => "listen",
            ReplyMode::Follow => "follow",
            ReplyMode::Ask => "ask",
            ReplyMode::Judge => "judge",
        }
    }
}

/// Engine-rolled per-turn nudges, rendered as the prompt's `[this_turn]`
/// block (all-false ⇒ block omitted). Rolled at plan finalisation in the
/// stream — never inside `build_prompt` — and serialised into the decision
/// audit payload (spec 2026-09-13 §3.2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TurnNudges {
    pub affirm: bool,
    pub share_slice: bool,
    pub open_question: bool,
}

/// Output of the PDE.
#[derive(Debug, Clone)]
pub struct ActionPlan {
    pub action_type: ActionType,
    pub reply_style: ReplyStyle,
    pub affinity_deltas: AffinityDeltas,
    pub energy_cost: f64,
    pub context_hints: Vec<String>,
    /// Judge-decided reply mode for this turn. `Some` only on LLM-judge,
    /// text-bearing turns (reply_text / reply_text_image); `None` everywhere
    /// else — rule PDE, fail-open, tips, ghost, reply_image — and `None`
    /// means the dice own the turn's cadence.
    pub reply_mode: Option<ReplyMode>,
    /// The dice as rolled at plan finalisation. All-false when a definite
    /// reply_mode suppressed the roll, when the action bears no text, or on
    /// paths that never roll (proactive, edit turns).
    pub nudges: TurnNudges,
    /// What the persona has on this turn: the caller's named outfit when the
    /// event carries one, else the judge's (free text, sanitized by the
    /// server). Carried on every reply plan, a bare image turn included,
    /// since the composer dresses the picture with it; `None` on ghost,
    /// product_qa and proactive plans.
    pub clothing: Option<String>,
    /// What the picture showed, for post-process affinity on image turns.
    /// Written by the stream AFTER the composer resolves — always `None` at
    /// decision time, since the composer has not run yet. `None` also on the
    /// `raw` variant and on a failed compose, where the affinity evaluator
    /// falls back to a generic photo marker.
    pub image_caption: Option<String>,
    /// Which reference image an image turn builds on (avatar vs previous gen).
    /// `Face` for non-image actions.
    pub image_ref: ImageRef,
    /// Aspect ratio chosen by the PDE for an image turn; `None` ⇒ caller falls
    /// back (request → config default). Always `None` for non-image actions.
    pub aspect_ratio: Option<String>,
    /// The response in effect for this turn's user action: `Some` exactly when
    /// the event carries an action and the plan replies; `None` otherwise.
    pub action_response: Option<ActionResponse>,
    /// A refusal ruled before the judge that drops no line: one her period's
    /// roll decided (spec 2026-11-24-period-cycle-design.md §8), which
    /// cannot be recomputed from the event after the turn.
    pub refusal_free: bool,
}

/// Conversation signals computed from chat history.
#[derive(Debug, Clone, Default)]
pub struct ConversationSignals {
    pub message_count: i64,
    pub hours_since_last_message: f64,
    pub ghost_streak: i32,
    pub hours_since_last_ghost: Option<f64>,
}

/// Response from the chat engine — text reply plus opaque OpenRouter
/// wire echoes (`generation_id`, `model`, `usage`). The three echo
/// fields are `None` when no LLM call was made (handler returned None)
/// or when upstream omitted them.
#[derive(Debug, Clone, Default)]
pub struct ChatResponse {
    pub reply: String,
    pub generation_id: Option<String>,
    pub model: Option<String>,
    pub usage: Option<serde_json::Value>,
}

/// Input bundle consumed by the PDE.
#[derive(Clone)]
pub struct DecisionInput {
    pub event: Event,
    pub affinity: Affinity,
    pub persona: CompanionPersona,
    pub signals: ConversationSignals,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_actions_speak_emotionally() {
        let every = [
            UserAction::Give {
                item: GivenItem::Food,
                name: None,
                quantity: 1,
            },
            UserAction::Kiss,
            UserAction::Hug,
            UserAction::Touch,
            UserAction::Lick,
            UserAction::FrenchKiss,
            UserAction::HugFromBehind,
            UserAction::Tease,
            UserAction::Pat,
            UserAction::Wink,
            UserAction::Blink,
            UserAction::AskMassage,
            UserAction::ask_dancing(),
            UserAction::Photo,
            UserAction::Bluff,
            UserAction::Threaten,
            UserAction::Trick,
            UserAction::Strip,
            UserAction::ShowerTogether,
            UserAction::BathTogether,
            UserAction::SaunaTogether,
            UserAction::Custom { text: "x".into() },
            UserAction::Tip { amount_usd: 5.0 },
            UserAction::Gift {
                kind: ItemKind::Item,
                name: "x".into(),
            },
        ];
        let listed: Vec<&UserAction> = every.iter().filter(|a| a.speaks_emotionally()).collect();
        assert_eq!(
            listed,
            [
                &UserAction::Touch,
                &UserAction::FrenchKiss,
                &UserAction::HugFromBehind,
                &UserAction::Tease,
                &UserAction::Threaten,
                &UserAction::Strip,
                &UserAction::ShowerTogether,
                &UserAction::BathTogether,
                &UserAction::Tip { amount_usd: 5.0 },
            ]
        );
    }

    /// Spec 2026-11-20-together-actions-state-in-picture-and-genome-routes-
    /// design.md §5.
    #[test]
    fn the_together_actions_name_their_events() {
        for (a, wire, kind) in [
            (
                UserAction::ShowerTogether,
                "shower_together",
                EventKind::ShoweringTogether,
            ),
            (
                UserAction::BathTogether,
                "bath_together",
                EventKind::BathingTogether,
            ),
            (
                UserAction::SaunaTogether,
                "sauna_together",
                EventKind::SaunaTogether,
            ),
            // Spec 2026-11-23-twelve-together-actions-and-propose-design.md §4.
            (
                UserAction::ToiletTogether,
                "toilet_together",
                EventKind::UsingToiletTogether,
            ),
            (
                UserAction::SmokeTogether,
                "smoke_together",
                EventKind::SmokingTogether,
            ),
            (
                UserAction::FallAsleepTogether,
                "fall_asleep_together",
                EventKind::AsleepTogether,
            ),
            (
                UserAction::sex_together(),
                "sex_together",
                EventKind::HavingSexTogether,
            ),
            (
                UserAction::WalkTogether,
                "walk_together",
                EventKind::WalkingTogether,
            ),
            (
                UserAction::SmokeWeedTogether,
                "smoke_weed_together",
                EventKind::SmokingWeedTogether,
            ),
            (
                UserAction::JogTogether,
                "jog_together",
                EventKind::JoggingTogether,
            ),
            (
                UserAction::YogaTogether,
                "yoga_together",
                EventKind::YogaTogether,
            ),
            (
                UserAction::StargazeTogether,
                "stargaze_together",
                EventKind::StargazingTogether,
            ),
            (
                UserAction::RideHorseTogether,
                "ride_horse_together",
                EventKind::HorseRidingTogether,
            ),
            (
                UserAction::StreakTogether,
                "streak_together",
                EventKind::StreakingTogether,
            ),
            (
                UserAction::DrinkTogether,
                "drink_together",
                EventKind::DrinkingTogether,
            ),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            // Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §7.
            let lines: &[AffinityLine] = match a {
                UserAction::JogTogether | UserAction::RideHorseTogether => &[AffinityLine::Bond],
                // Spec 2026-12-05-fkk-and-thrill-moves-design.md §4: thrill.
                UserAction::ToiletTogether | UserAction::SmokeWeedTogether => &[AffinityLine::Bond],
                // Spec 2026-11-27-together-action-groups-design.md §5.3.
                UserAction::StreakTogether => &[AffinityLine::Bond, AffinityLine::Chemistry],
                // Bathing together carries no sexual meaning.
                UserAction::ShowerTogether
                | UserAction::BathTogether
                | UserAction::SaunaTogether => &[AffinityLine::Bond],
                _ => &[AffinityLine::Chemistry],
            };
            assert_eq!(a.refusal_lines(), lines, "{a:?}");
        }
        for a in [
            UserAction::Kiss,
            UserAction::Strip,
            UserAction::ask_dancing(),
            UserAction::Photo,
            UserAction::Custom { text: "x".into() },
            UserAction::Date {
                duration: DateDuration::Short,
                place: "海边".into(),
                content: "看海".into(),
            },
        ] {
            assert_eq!(a.together_kind(), None, "{a:?}");
        }
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §4.2,
    /// §7: of the thirteen, bed, streaking and a proposal are charged.
    #[test]
    fn sex_streaking_and_a_proposal_speak_emotionally() {
        for a in [
            UserAction::sex_together(),
            UserAction::StreakTogether,
            UserAction::Propose,
        ] {
            assert!(a.speaks_emotionally(), "{a:?}");
        }
        for a in [
            UserAction::ToiletTogether,
            UserAction::SmokeTogether,
            UserAction::FallAsleepTogether,
            UserAction::WalkTogether,
            UserAction::SmokeWeedTogether,
            UserAction::JogTogether,
            UserAction::YogaTogether,
            UserAction::StargazeTogether,
            UserAction::RideHorseTogether,
            UserAction::DrinkTogether,
        ] {
            assert!(!a.speaks_emotionally(), "{a:?}");
        }
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §5.
    #[test]
    fn a_habit_action_has_her_take_one_of_the_item() {
        use GivenItem::*;
        assert_eq!(UserAction::SmokeTogether.consumed(), Some((Cigarette, 1)));
        assert_eq!(UserAction::SmokeWeedTogether.consumed(), Some((Herb, 1)));
        assert_eq!(UserAction::DrinkTogether.consumed(), Some((Alcohol, 1)));
        let give = UserAction::Give {
            item: Coffee,
            name: None,
            quantity: 3,
        };
        assert_eq!(give.consumed(), Some((Coffee, 3)));
        for a in [
            UserAction::WalkTogether,
            UserAction::sex_together(),
            UserAction::Kiss,
            UserAction::Propose,
        ] {
            assert_eq!(a.consumed(), None, "{a:?}");
        }
    }

    /// Spec 2026-11-23-hot-spring-fight-challenge-bet-design.md §4.
    #[test]
    fn hot_spring_and_fight_together_name_their_events() {
        for (a, wire, kind) in [
            (
                UserAction::HotSpringTogether,
                "hot_spring_together",
                EventKind::HotSpringTogether,
            ),
            (
                UserAction::FightTogether,
                "fight_together",
                EventKind::FightingTogether,
            ),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            // A fight is a thrill action (spec 2026-11-27-together-action-groups-design.md §5.3),
            // and bathing together carries no sexual meaning: both drop bond.
            assert_eq!(a.refusal_lines(), [AffinityLine::Bond], "{a:?}");
            assert!(!a.speaks_emotionally(), "{a:?}");
        }
    }

    /// Spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-
    /// design.md §6.
    #[test]
    fn workout_swim_cycle_and_hike_together_name_their_events() {
        for (a, wire, kind) in [
            (
                UserAction::WorkoutTogether,
                "workout_together",
                EventKind::WorkingOutTogether,
            ),
            (
                UserAction::SwimTogether,
                "swim_together",
                EventKind::SwimmingTogether,
            ),
            (
                UserAction::CycleTogether,
                "cycle_together",
                EventKind::CyclingTogether,
            ),
            (
                UserAction::HikeTogether,
                "hike_together",
                EventKind::HikingTogether,
            ),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            // Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §7.
            let line = if matches!(a, UserAction::CycleTogether | UserAction::HikeTogether) {
                AffinityLine::Bond
            } else {
                AffinityLine::Chemistry
            };
            assert_eq!(a.refusal_lines(), [line], "{a:?}");
            assert!(!a.speaks_emotionally(), "{a:?}");
            assert_eq!(a.consumed(), None, "{a:?}");
            assert_eq!(a.status_ask(), None, "{a:?}");
        }
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §4.
    #[test]
    fn six_more_together_actions_name_their_events() {
        use EventKind::*;
        for (a, wire, kind) in [
            (
                UserAction::dance_together(),
                "dance_together",
                DancingTogether,
            ),
            (
                UserAction::AdventureTogether,
                "adventure_together",
                AdventuringTogether,
            ),
            (
                UserAction::PlayWithFireTogether,
                "play_with_fire_together",
                PlayingWithFireTogether,
            ),
            (UserAction::SingTogether, "sing_together", SingingTogether),
            (
                UserAction::SkinnyDipTogether,
                "skinny_dip_together",
                SkinnyDippingTogether,
            ),
            (
                UserAction::CommitCrimeTogether,
                "commit_crime_together",
                CommittingCrimeTogether,
            ),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            assert_eq!(a.consumed(), None, "{a:?}");
            assert_eq!(a.status_ask(), None, "{a:?}");
        }
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §8.1: the one together action with a payload.
    #[test]
    fn custom_together_carries_its_text() {
        let a = UserAction::CustomTogether {
            text: "去海边放烟花".into(),
        };
        let v = serde_json::json!({ "type": "custom_together", "text": "去海边放烟花" });
        assert_eq!(serde_json::to_value(&a).unwrap(), v);
        assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
        assert_eq!(a.together_kind(), Some(EventKind::CustomTogether));
        assert_eq!(a.together_text().as_deref(), Some("去海边放烟花"));
        assert_eq!(a.together_group(), Some(ActionGroup::General));
        assert!(!a.speaks_emotionally());
        assert_eq!(a.refusal_lines(), [AffinityLine::Chemistry]);
        assert_eq!(a.consumed(), None);
        assert_eq!(a.status_ask(), None);
        // No other action carries text for a together event.
        for other in all_actions() {
            if !matches!(other, UserAction::CustomTogether { .. }) {
                assert_eq!(other.together_text(), None, "{other:?}");
            }
        }
    }

    #[test]
    fn only_skinny_dip_of_the_six_speaks_emotionally_and_only_crime_drops_bond() {
        assert!(UserAction::SkinnyDipTogether.speaks_emotionally());
        for a in [
            UserAction::dance_together(),
            UserAction::AdventureTogether,
            UserAction::PlayWithFireTogether,
            UserAction::SingTogether,
            UserAction::CommitCrimeTogether,
        ] {
            assert!(!a.speaks_emotionally(), "{a:?}");
        }
        assert_eq!(
            UserAction::CommitCrimeTogether.refusal_lines(),
            [AffinityLine::Bond]
        );
        assert_eq!(
            UserAction::SkinnyDipTogether.refusal_lines(),
            [AffinityLine::Chemistry]
        );
        assert_eq!(
            UserAction::SingTogether.refusal_lines(),
            [AffinityLine::Chemistry]
        );
    }

    /// Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §7: she
    /// may simply not care for the outdoors.
    #[test]
    fn outdoor_together_refusals_drop_bond() {
        for a in [
            UserAction::JogTogether,
            UserAction::HikeTogether,
            UserAction::FishTogether,
            UserAction::CycleTogether,
            UserAction::RideHorseTogether,
        ] {
            assert_eq!(a.refusal_lines(), [AffinityLine::Bond], "{a:?}");
        }
        for a in [
            UserAction::WalkTogether,
            UserAction::SwimTogether,
            UserAction::WorkoutTogether,
            UserAction::YogaTogether,
            UserAction::StargazeTogether,
            UserAction::dance_together(),
            UserAction::SingTogether,
        ] {
            assert_eq!(a.refusal_lines(), [AffinityLine::Chemistry], "{a:?}");
        }
    }

    /// Spec 2026-11-27-together-action-groups-design.md §5.3: thrill drops
    /// bond, and so do the scuba dive, the surf and the windsurf of the water
    /// group, where a swim drops chemistry, and a shower, a bath, a hot spring
    /// and a sauna together; a nude counterpart of a bond-dropping outdoor
    /// action drops both, and the naked hot spring chemistry alone.
    #[test]
    fn refusal_lines_by_group_and_counterpart() {
        use AffinityLine::{Bond, Chemistry};
        const OUTDOOR: [UserAction; 8] = [
            UserAction::JogTogether,
            UserAction::HikeTogether,
            UserAction::SkiTogether,
            UserAction::FishTogether,
            UserAction::CycleTogether,
            UserAction::RideHorseTogether,
            UserAction::FarmTogether,
            UserAction::CatchFishTogether,
        ];
        const BOTH: [UserAction; 5] = [
            UserAction::StreakTogether,
            UserAction::HikeNakedTogether,
            UserAction::SkiNakedTogether,
            UserAction::RideHorseNakedTogether,
            UserAction::CatchFishNakedTogether,
        ];
        for a in all_actions()
            .into_iter()
            .filter(|a| a.together_kind().is_some())
        {
            let want: &[AffinityLine] = if BOTH.contains(&a) {
                &[Bond, Chemistry]
            } else if OUTDOOR.contains(&a)
                || THRILL_ACTIONS.contains(&a)
                || matches!(
                    a,
                    UserAction::ScubaDiveTogether
                        | UserAction::SurfTogether
                        | UserAction::WindsurfTogether
                        | UserAction::ShowerTogether
                        | UserAction::BathTogether
                        | UserAction::HotSpringTogether
                        | UserAction::SaunaTogether
                )
            {
                &[Bond]
            } else {
                &[Chemistry]
            };
            assert_eq!(a.refusal_lines(), want, "{a:?}");
        }
        for a in [
            UserAction::SkinnyDipTogether,
            UserAction::YogaNakedTogether,
            UserAction::HotSpringNakedTogether,
            UserAction::sex_together(),
        ] {
            assert_eq!(a.refusal_lines(), [Chemistry], "{a:?}");
        }
    }

    #[test]
    fn bathing_together_is_turned_down_on_bond() {
        use AffinityLine::{Bond, Chemistry};
        for a in [
            UserAction::ShowerTogether,
            UserAction::BathTogether,
            UserAction::HotSpringTogether,
            UserAction::SaunaTogether,
        ] {
            assert_eq!(a.refusal_lines(), [Bond], "{a:?}");
        }
        for a in [
            UserAction::HotSpringNakedTogether,
            UserAction::SkinnyDipTogether,
            UserAction::sex_together(),
        ] {
            assert_eq!(a.refusal_lines(), [Chemistry], "{a:?}");
        }
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §4: the five moved
    /// actions (three of them now in the outdoor group) drop bond on a refusal;
    /// the naked ski keeps both.
    #[test]
    fn the_moved_actions_drop_bond_on_refusal() {
        for a in [
            UserAction::ToiletTogether,
            UserAction::SmokeWeedTogether,
            UserAction::ScubaDiveTogether,
            UserAction::SurfTogether,
            UserAction::WindsurfTogether,
            UserAction::SkiTogether,
        ] {
            assert_eq!(a.refusal_lines(), &[AffinityLine::Bond], "{a:?}");
        }
        assert_eq!(
            UserAction::SkiNakedTogether.refusal_lines(),
            &[AffinityLine::Bond, AffinityLine::Chemistry]
        );
    }

    /// Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §6.1.
    #[test]
    fn fish_together_names_its_event() {
        let a = UserAction::FishTogether;
        let v = serde_json::json!({ "type": "fish_together" });
        assert_eq!(serde_json::to_value(&a).unwrap(), v);
        assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
        assert_eq!(a.together_kind(), Some(EventKind::FishingTogether));
        assert_eq!(a.consumed(), None);
        assert_eq!(a.status_ask(), None);
        assert_eq!(a.together_text(), None);
        assert!(!a.speaks_emotionally());
        assert_eq!(a.together_group(), Some(ActionGroup::Outdoor));
    }

    /// Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §6.2.
    #[test]
    fn ride_horse_naked_together_is_nude_and_emotional() {
        let a = UserAction::RideHorseNakedTogether;
        let v = serde_json::json!({ "type": "ride_horse_naked_together" });
        assert_eq!(serde_json::to_value(&a).unwrap(), v);
        assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
        assert_eq!(a.together_kind(), Some(EventKind::NakedHorseRidingTogether));
        assert_eq!(a.together_group(), Some(ActionGroup::Nude));
        assert!(a.speaks_emotionally());
        assert_eq!(
            a.refusal_lines(),
            [AffinityLine::Bond, AffinityLine::Chemistry]
        );
        assert_eq!(a.consumed(), None);
        assert_eq!(a.status_ask(), None);
        assert_eq!(a.together_text(), None);
    }

    /// Spec 2026-11-27-passion-group-design.md §5.1: the all-default form is
    /// today's `{"type":"sex_together"}`, so stored rows keep parsing.
    #[test]
    fn sex_together_round_trips_with_and_without_fields() {
        let plain = UserAction::sex_together();
        let v = serde_json::json!({ "type": "sex_together" });
        assert_eq!(serde_json::to_value(&plain).unwrap(), v);
        assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), plain);
        assert_eq!(
            plain,
            UserAction::SexTogether {
                name: None,
                active: None,
                remain_clothing: RemainClothing::Flag(false),
                ignore_orientation: false,
                protection: true,
            }
        );
        let full = UserAction::SexTogether {
            name: Some("姿势甲".into()),
            active: Some(Party::Persona),
            remain_clothing: RemainClothing::Sides {
                active: Some(SideClothing::HalfNaked),
                passive: Some(SideClothing::Custom("只穿袜子".into())),
            },
            ignore_orientation: true,
            protection: true,
        };
        let v = serde_json::json!({
            "type": "sex_together",
            "name": "姿势甲",
            "active": "persona",
            "remain_clothing": {"active": "half_naked", "passive": {"custom": "只穿袜子"}},
            "ignore_orientation": true
        });
        assert_eq!(serde_json::to_value(&full).unwrap(), v);
        assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), full);
        let dressed = serde_json::json!({ "type": "sex_together", "remain_clothing": true });
        let a = serde_json::from_value::<UserAction>(dressed.clone()).unwrap();
        assert!(matches!(
            a,
            UserAction::SexTogether {
                remain_clothing: RemainClothing::Flag(true),
                ..
            }
        ));
        assert_eq!(serde_json::to_value(&a).unwrap(), dressed);
    }

    /// Spec 2026-12-07-sex-together-protection-design.md §5.
    #[test]
    fn sex_together_protection_is_written_only_when_off() {
        let plain = UserAction::sex_together();
        assert!(matches!(
            plain,
            UserAction::SexTogether {
                protection: true,
                ..
            }
        ));
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            serde_json::json!({ "type": "sex_together" })
        );
        let off = serde_json::json!({ "type": "sex_together", "protection": false });
        let a = serde_json::from_value::<UserAction>(off.clone()).unwrap();
        assert!(matches!(
            a,
            UserAction::SexTogether {
                protection: false,
                ..
            }
        ));
        assert_eq!(serde_json::to_value(&a).unwrap(), off);
        // An explicit `true` is the plain action and is not written back.
        let on = serde_json::json!({ "type": "sex_together", "protection": true });
        assert_eq!(serde_json::from_value::<UserAction>(on).unwrap(), plain);
        // Stored with `fkk` beside it, and read back as the action.
        let stored = stored_action(&a, true);
        assert_eq!(
            stored,
            serde_json::json!({ "type": "sex_together", "protection": false, "fkk": true })
        );
        assert_eq!(serde_json::from_value::<UserAction>(stored).unwrap(), a);
        // What the action is does not move.
        assert_eq!(a.together_kind(), Some(EventKind::HavingSexTogether));
        assert_eq!(a.together_group(), Some(ActionGroup::Sex));
        assert_eq!(a.refusal_lines(), [AffinityLine::Chemistry]);
        assert_eq!(a.together_text(), None);
        let named = UserAction::SexTogether {
            name: Some("姿势甲".into()),
            active: None,
            remain_clothing: RemainClothing::default(),
            ignore_orientation: false,
            protection: false,
        };
        assert_eq!(
            named.refusal_lines(),
            [AffinityLine::Bond, AffinityLine::Chemistry]
        );
    }

    /// Spec 2026-11-27-passion-group-design.md §4, §6.
    #[test]
    fn sex_together_is_the_passion_group() {
        let plain = UserAction::sex_together();
        assert_eq!(plain.together_group(), Some(ActionGroup::Sex));
        assert_eq!(plain.together_kind(), Some(EventKind::HavingSexTogether));
        assert!(plain.speaks_emotionally());
        assert_eq!(plain.refusal_lines(), [AffinityLine::Chemistry]);
        assert_eq!(plain.together_text(), None);
        let named = UserAction::SexTogether {
            name: Some("姿势甲".into()),
            active: None,
            remain_clothing: RemainClothing::default(),
            ignore_orientation: false,
            protection: true,
        };
        assert_eq!(
            named.refusal_lines(),
            [AffinityLine::Bond, AffinityLine::Chemistry]
        );
        assert_eq!(named.together_text().as_deref(), Some("姿势甲"));
    }

    /// Spec 2026-11-27-together-action-groups-design.md §6.
    #[test]
    fn three_nude_actions_name_their_events() {
        use EventKind::*;
        for (a, wire, kind) in [
            (
                UserAction::YogaNakedTogether,
                "yoga_naked_together",
                NakedYogaTogether,
            ),
            (
                UserAction::HikeNakedTogether,
                "hike_naked_together",
                NakedHikingTogether,
            ),
            (
                UserAction::HotSpringNakedTogether,
                "hot_spring_naked_together",
                NakedHotSpringTogether,
            ),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            assert_eq!(a.consumed(), None, "{a:?}");
            assert_eq!(a.status_ask(), None, "{a:?}");
            assert_eq!(a.together_text(), None, "{a:?}");
        }
    }

    /// An action carries the user's words exactly when one of its free-text
    /// fields (`name`, `text`, `place`, `content`) holds more than blanks. Read
    /// off the stored shape, so an action added with such a field is caught.
    #[test]
    fn a_typed_name_or_text_is_the_users_words() {
        let by_shape = |a: &UserAction| {
            let v = serde_json::to_value(a).unwrap();
            ["name", "text", "place", "content"].iter().any(|k| {
                v.get(k)
                    .and_then(|x| x.as_str())
                    .is_some_and(|s| !s.trim().is_empty())
            })
        };
        for a in all_actions() {
            assert_eq!(a.carries_user_words(), by_shape(&a), "{a:?}");
        }
        assert!(!UserAction::Hug.carries_user_words());
        let custom = |text: &str| UserAction::Custom { text: text.into() };
        assert!(custom("摸头").carries_user_words());
        assert!(!custom("  ").carries_user_words());
        assert!(UserAction::CustomTogether {
            text: "看电影".into()
        }
        .carries_user_words());
        // Every action with an optional name: none, blanks, a name.
        for name in [None, Some("  "), Some("x")] {
            let n = name.map(str::to_owned);
            let named = [
                UserAction::Give {
                    item: GivenItem::Food,
                    name: n.clone(),
                    quantity: 1,
                },
                serde_json::from_value(serde_json::json!({"type": "ask_wear", "name": n})).unwrap(),
                serde_json::from_value(serde_json::json!({"type": "ask_dancing", "name": n}))
                    .unwrap(),
                serde_json::from_value(serde_json::json!({"type": "dance_together", "name": n}))
                    .unwrap(),
                serde_json::from_value(
                    serde_json::json!({"type": "dance_naked_together", "name": n}),
                )
                .unwrap(),
                serde_json::from_value(serde_json::json!({"type": "sex_together", "name": n}))
                    .unwrap(),
            ];
            for a in named {
                assert_eq!(a.carries_user_words(), name == Some("x"), "{a:?}");
            }
        }
    }

    /// One of every action: each unit variant and one of each payload variant.
    fn all_actions() -> Vec<UserAction> {
        use UserAction::*;
        vec![
            Give {
                item: GivenItem::Food,
                name: None,
                quantity: 1,
            },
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
            UserAction::ask_dancing(),
            Photo,
            Bluff,
            Threaten,
            Trick,
            Strip,
            AskStrip,
            UserAction::ask_wear(),
            AskWearAccessory {
                accessory: Accessory::Necklace,
            },
            ShowerTogether,
            BathTogether,
            SaunaTogether,
            ToiletTogether,
            SmokeTogether,
            FallAsleepTogether,
            UserAction::sex_together(),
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
            CycleTogether,
            HikeTogether,
            UserAction::dance_together(),
            AdventureTogether,
            PlayWithFireTogether,
            SingTogether,
            SkinnyDipTogether,
            CommitCrimeTogether,
            FishTogether,
            RideHorseNakedTogether,
            YogaNakedTogether,
            HikeNakedTogether,
            ScubaDiveTogether,
            FreeDiveTogether,
            SkiTogether,
            SkiNakedTogether,
            SurfTogether,
            WindsurfTogether,
            SurfNakedTogether,
            HotSpringNakedTogether,
            UserAction::dance_naked_together(),
            MassageTogether,
            MassageNakedTogether,
            FarmTogether,
            CatchFishTogether,
            CatchFishNakedTogether,
            SeafoodTogether,
            BodyWashTogether,
            HotTubTogether,
            CustomTogether { text: "x".into() },
            Challenge,
            Bet,
            PlayMahjong,
            PlayPoker,
            ChallengeCooking,
            Custom { text: "x".into() },
            Tip { amount_usd: 5.0 },
            Gift {
                kind: ItemKind::Item,
                name: "x".into(),
            },
            Date {
                duration: DateDuration::Short,
                place: "海边".into(),
                content: "看海".into(),
            },
        ]
    }

    /// The kinds a chemistry drop ends are exactly the kinds the nude
    /// actions other than a shower and a bath place (spec
    /// 2026-11-27-together-action-groups-design.md §5.1).
    #[test]
    fn nude_actions_place_the_kinds_a_chemistry_drop_ends() {
        let sorted = |mut kinds: Vec<EventKind>| {
            kinds.sort_by_key(|k| k.as_str());
            kinds
        };
        let nude: Vec<EventKind> = all_actions()
            .iter()
            .filter(|a| {
                matches!(
                    a.together_group(),
                    Some(ActionGroup::Nude | ActionGroup::Sex)
                ) && !matches!(a, UserAction::ShowerTogether | UserAction::BathTogether)
            })
            .filter_map(|a| a.together_kind())
            .collect();
        assert_eq!(
            sorted(nude),
            sorted(EventKind::ENDS_ON_CHEMISTRY_DROP.to_vec())
        );
    }

    const NUDE_ACTIONS: [UserAction; 16] = [
        UserAction::BodyWashTogether,
        UserAction::HotTubTogether,
        UserAction::CatchFishNakedTogether,
        UserAction::FreeDiveTogether,
        UserAction::SurfNakedTogether,
        UserAction::SkiNakedTogether,
        UserAction::dance_naked_together(),
        UserAction::MassageNakedTogether,
        UserAction::ShowerTogether,
        UserAction::BathTogether,
        UserAction::StreakTogether,
        UserAction::SkinnyDipTogether,
        UserAction::RideHorseNakedTogether,
        UserAction::YogaNakedTogether,
        UserAction::HikeNakedTogether,
        UserAction::HotSpringNakedTogether,
    ];

    const THRILL_ACTIONS: [UserAction; 7] = [
        UserAction::AdventureTogether,
        UserAction::CommitCrimeTogether,
        UserAction::PlayWithFireTogether,
        UserAction::FightTogether,
        UserAction::ToiletTogether,
        UserAction::SmokeWeedTogether,
        UserAction::SkiTogether,
    ];

    /// Spec 2026-12-14-outdoor-group-design.md §2.
    const OUTDOOR_ACTIONS: [UserAction; 18] = [
        UserAction::SwimTogether,
        UserAction::ScubaDiveTogether,
        UserAction::SurfTogether,
        UserAction::WindsurfTogether,
        UserAction::WalkTogether,
        UserAction::JogTogether,
        UserAction::WorkoutTogether,
        UserAction::YogaTogether,
        UserAction::CycleTogether,
        UserAction::HikeTogether,
        UserAction::RideHorseTogether,
        UserAction::FishTogether,
        UserAction::CatchFishTogether,
        UserAction::CampTogether,
        UserAction::FarmTogether,
        UserAction::StargazeTogether,
        UserAction::SunbatheTogether,
        UserAction::BbqTogether,
    ];

    /// Spec 2026-12-14-outdoor-group-design.md §4: the outdoor group changes
    /// no refusal line.
    #[test]
    fn the_outdoor_group_keeps_each_refusal_line() {
        use AffinityLine::{Bond, Chemistry};
        const BOND: [UserAction; 11] = [
            UserAction::JogTogether,
            UserAction::HikeTogether,
            UserAction::FishTogether,
            UserAction::CycleTogether,
            UserAction::RideHorseTogether,
            UserAction::CampTogether,
            UserAction::FarmTogether,
            UserAction::CatchFishTogether,
            UserAction::ScubaDiveTogether,
            UserAction::SurfTogether,
            UserAction::WindsurfTogether,
        ];
        for a in OUTDOOR_ACTIONS {
            let want: &[AffinityLine] = if BOND.contains(&a) {
                &[Bond]
            } else {
                &[Chemistry]
            };
            assert_eq!(a.refusal_lines(), want, "{a:?}");
        }
        for a in [
            UserAction::SwimTogether,
            UserAction::WalkTogether,
            UserAction::StargazeTogether,
            UserAction::SunbatheTogether,
            UserAction::BbqTogether,
            UserAction::WorkoutTogether,
            UserAction::YogaTogether,
        ] {
            assert_eq!(a.refusal_lines(), &[Chemistry], "{a:?}");
        }
    }

    /// Spec 2026-11-27-together-action-groups-design.md §4.1.
    #[test]
    fn every_together_action_has_its_group() {
        for a in all_actions() {
            let want = if NUDE_ACTIONS.contains(&a) {
                Some(ActionGroup::Nude)
            } else if matches!(a, UserAction::SexTogether { .. }) {
                // Spec 2026-11-27-passion-group-design.md §4.
                Some(ActionGroup::Sex)
            } else if THRILL_ACTIONS.contains(&a) {
                Some(ActionGroup::Thrill)
            } else if OUTDOOR_ACTIONS.contains(&a) {
                Some(ActionGroup::Outdoor)
            } else if a.together_kind().is_some() {
                Some(ActionGroup::General)
            } else {
                None
            };
            assert_eq!(a.together_group(), want, "{a:?}");
        }
        assert_eq!(
            UserAction::SwimTogether.together_group(),
            Some(ActionGroup::Outdoor)
        );
        for a in [
            UserAction::FallAsleepTogether,
            UserAction::HotSpringTogether,
        ] {
            assert_eq!(a.together_group(), Some(ActionGroup::General), "{a:?}");
        }
    }

    /// Spec 2026-12-13-water-group-and-goodwill-design.md §2: a swim is turned
    /// down on chemistry as before, the other three on bond as the thrill
    /// group did.
    #[test]
    fn water_actions_keep_their_refusal_lines() {
        use crate::affinity::AffinityLine::{Bond, Chemistry};
        assert_eq!(UserAction::SwimTogether.refusal_lines(), &[Chemistry]);
        for a in [
            UserAction::ScubaDiveTogether,
            UserAction::SurfTogether,
            UserAction::WindsurfTogether,
        ] {
            assert_eq!(a.refusal_lines(), &[Bond], "{a:?}");
        }
    }

    /// Spec 2026-11-27-together-action-groups-design.md §5.1: every nude
    /// action speaks emotionally; no general, thrill or water one does.
    #[test]
    fn nude_actions_speak_emotionally() {
        for a in all_actions()
            .into_iter()
            .filter(|a| a.together_kind().is_some())
        {
            assert_eq!(
                a.speaks_emotionally(),
                matches!(
                    a.together_group(),
                    Some(ActionGroup::Nude | ActionGroup::Sex)
                ),
                "{a:?}"
            );
        }
    }

    /// Spec 2026-11-23-hot-spring-fight-challenge-bet-design.md §4: social
    /// actions that place nothing and cost nothing when turned down.
    #[test]
    fn a_challenge_and_a_bet_are_social_actions() {
        for (a, wire) in [
            (UserAction::Challenge, "challenge"),
            (UserAction::Bet, "bet"),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.together_kind(), None, "{a:?}");
            assert_eq!(a.refusal_lines(), [] as [AffinityLine; 0], "{a:?}");
            assert!(!a.speaks_emotionally(), "{a:?}");
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §5: social actions of the `challenge` / `bet` family, with no field.
    #[test]
    fn mahjong_poker_and_a_cooking_challenge_are_social_actions() {
        for (a, wire) in [
            (UserAction::PlayMahjong, "play_mahjong"),
            (UserAction::PlayPoker, "play_poker"),
            (UserAction::ChallengeCooking, "challenge_cooking"),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.together_kind(), None, "{a:?}");
            assert_eq!(a.group(), None, "{a:?}");
            assert_eq!(a.refusal_lines(), [] as [AffinityLine; 0], "{a:?}");
            assert!(!a.speaks_emotionally(), "{a:?}");
            assert!(!a.is_passion(), "{a:?}");
            assert_eq!(a.consumed(), None, "{a:?}");
            assert_eq!(a.status_ask(), None, "{a:?}");
            for compatible in [true, false] {
                assert_eq!(a.fkk_undress(true, compatible), None, "{a:?}");
            }
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §4: wire names, kinds, refusal costs, `fkk` and the seafood give.
    #[test]
    fn the_four_together_actions_of_v2_11_3() {
        use crate::events::{EventKind, Undress};
        use AffinityLine::{Bond, Chemistry};
        let cases: [(UserAction, &str, EventKind, &[AffinityLine], UserAction); 4] = [
            (
                UserAction::FarmTogether,
                "farm_together",
                EventKind::FarmingTogether,
                &[Bond],
                UserAction::CampTogether,
            ),
            (
                UserAction::CatchFishTogether,
                "catch_fish_together",
                EventKind::CatchingFishTogether,
                &[Bond],
                UserAction::HikeTogether,
            ),
            (
                UserAction::CatchFishNakedTogether,
                "catch_fish_naked_together",
                EventKind::NakedCatchingFishTogether,
                &[Bond, Chemistry],
                UserAction::HikeNakedTogether,
            ),
            (
                UserAction::SeafoodTogether,
                "seafood_together",
                EventKind::EatingSeafoodTogether,
                &[Chemistry],
                UserAction::BbqTogether,
            ),
        ];
        for (a, wire, kind, lines, mirror) in cases {
            assert_eq!(
                serde_json::to_value(&a).unwrap(),
                serde_json::json!({ "type": wire })
            );
            assert_eq!(
                serde_json::from_value::<UserAction>(serde_json::json!({ "type": wire })).unwrap(),
                a
            );
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            assert_eq!(a.refusal_lines(), lines, "{a:?}");
            assert_eq!(a.refusal_lines(), mirror.refusal_lines(), "{a:?}");
            // Seafood stays general; the barbecue it mirrors is in the outdoor
            // group (spec 2026-12-14-outdoor-group-design.md §2).
            let group = if a == UserAction::SeafoodTogether {
                Some(ActionGroup::General)
            } else {
                mirror.group()
            };
            assert_eq!(a.group(), group, "{a:?}");
            assert_eq!(a.consumed(), mirror.consumed(), "{a:?}");
            assert_eq!(a.speaks_emotionally(), mirror.speaks_emotionally(), "{a:?}");
            for compatible in [true, false] {
                assert_eq!(
                    a.fkk_undress(true, compatible),
                    mirror.fkk_undress(true, compatible),
                    "{a:?} {compatible}"
                );
                assert_eq!(a.fkk_undress(false, compatible), None, "{a:?}");
            }
            assert_eq!(a.together_text(), None, "{a:?}");
            assert_eq!(a.status_ask(), None, "{a:?}");
            assert!(!a.is_passion(), "{a:?}");
        }
        // The naturism counterpart alone is answered in the `emotional` tone.
        assert!(UserAction::CatchFishNakedTogether.speaks_emotionally());
        // `fkk` on catching fish reads as it does on a hike: half undressed
        // for a compatible pair, clothed otherwise; the naked one ignores it.
        assert_eq!(
            UserAction::CatchFishTogether.fkk_undress(true, true),
            Some(Undress::Half)
        );
        assert_eq!(UserAction::CatchFishTogether.fkk_undress(true, false), None);
        assert_eq!(
            UserAction::CatchFishNakedTogether.fkk_undress(true, true),
            None
        );
        assert_eq!(
            UserAction::FarmTogether.fkk_undress(true, false),
            Some(Undress::Naked)
        );
        // Seafood is one dish she takes; the other three hand her nothing.
        assert_eq!(
            UserAction::SeafoodTogether.consumed(),
            Some((GivenItem::Cuisine, 1))
        );
        for a in [
            UserAction::FarmTogether,
            UserAction::CatchFishTogether,
            UserAction::CatchFishNakedTogether,
        ] {
            assert_eq!(a.consumed(), None, "{a:?}");
        }
    }

    /// Spec 2026-11-23 §7: turning a proposal down costs nothing.
    #[test]
    fn a_refused_proposal_drops_no_line() {
        assert_eq!(UserAction::Propose.refusal_lines(), [] as [AffinityLine; 0]);
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §7.
    #[test]
    fn propose_is_a_plain_action() {
        let v = serde_json::json!({ "type": "propose" });
        assert_eq!(serde_json::to_value(UserAction::Propose).unwrap(), v);
        assert_eq!(
            serde_json::from_value::<UserAction>(v).unwrap(),
            UserAction::Propose
        );
        assert_eq!(UserAction::Propose.together_kind(), None);
    }

    /// Spec 2026-11-23-affinity-50-design.md §8: a break-up is answered in
    /// the `emotional` tone, places no event and drops nothing when refused.
    #[test]
    fn break_up_is_a_plain_charged_action() {
        let v = serde_json::json!({ "type": "break_up" });
        assert_eq!(serde_json::to_value(UserAction::BreakUp).unwrap(), v);
        assert_eq!(
            serde_json::from_value::<UserAction>(v).unwrap(),
            UserAction::BreakUp
        );
        assert!(UserAction::BreakUp.speaks_emotionally());
        assert_eq!(UserAction::BreakUp.refusal_lines(), [] as [AffinityLine; 0]);
        assert_eq!(UserAction::BreakUp.together_kind(), None);
        assert_eq!(UserAction::BreakUp.consumed(), None);
    }

    /// Spec 2026-11-23-affinity-50-design.md §8: the two user actions whose
    /// answer can move the status.
    #[test]
    fn propose_and_break_up_are_the_status_asks() {
        assert_eq!(UserAction::Propose.status_ask(), Some(StatusAsk::Propose));
        assert_eq!(UserAction::BreakUp.status_ask(), Some(StatusAsk::BreakUp));
        for a in [
            UserAction::Kiss,
            UserAction::sex_together(),
            UserAction::FallAsleepTogether,
            UserAction::Challenge,
            UserAction::Custom { text: "x".into() },
            UserAction::Date {
                duration: DateDuration::Short,
                place: "海边".into(),
                content: "看海".into(),
            },
        ] {
            assert_eq!(a.status_ask(), None, "{a:?}");
        }
    }

    #[test]
    fn date_action_round_trips_and_drops_no_line() {
        let a: UserAction = serde_json::from_value(serde_json::json!({
            "type": "date", "duration": "mid", "place": "海边", "content": "看海"
        }))
        .unwrap();
        assert_eq!(
            a,
            UserAction::Date {
                duration: DateDuration::Mid,
                place: "海边".into(),
                content: "看海".into()
            }
        );
        assert_eq!(serde_json::to_value(&a).unwrap()["duration"], "mid");
        assert_eq!(a.refusal_lines(), [] as [AffinityLine; 0]);
        assert!(!a.speaks_emotionally());
        assert_eq!(DateDuration::Short.hours(), 1);
        assert_eq!(DateDuration::Mid.hours(), 4);
        for d in [DateDuration::Short, DateDuration::Mid] {
            assert_eq!(DateDuration::parse(d.as_str()), Some(d));
        }
        assert_eq!(DateDuration::parse("long"), None);
    }

    #[test]
    fn event_user_message_defaults_prompt_traits_to_empty_vec() {
        let raw = r#"{"UserMessage":{"content":"hi","message_id":"00000000-0000-0000-0000-000000000001"}}"#;
        let ev: Event = serde_json::from_str(raw).expect("legacy body deserialises");
        match ev {
            Event::UserMessage { prompt_traits, .. } => {
                assert!(prompt_traits.is_empty(), "missing field must default to []");
            }
            _ => panic!("expected UserMessage"),
        }
    }

    #[test]
    fn prompt_trait_round_trips_through_serde() {
        let t = PromptTrait {
            tag: "nsfw_boost".into(),
            text: "be more daring".into(),
        };
        let json = serde_json::to_string(&t).unwrap();
        let back: PromptTrait = serde_json::from_str(&json).unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn llm_audit_serde_roundtrip_full() {
        let mut metadata = serde_json::Map::new();
        metadata.insert("plan".into(), serde_json::Value::String("pro".into()));
        let a = LlmAudit {
            user: Some("u_abc".into()),
            session_id: Some("conv_xyz".into()),
            metadata: Some(metadata),
        };
        let json = serde_json::to_string(&a).unwrap();
        let back: LlmAudit = serde_json::from_str(&json).unwrap();
        assert_eq!(back, a);
    }

    #[test]
    fn llm_audit_serde_roundtrip_empty_yields_all_none() {
        let a: LlmAudit = serde_json::from_str("{}").unwrap();
        assert!(a.user.is_none());
        assert!(a.session_id.is_none());
        assert!(a.metadata.is_none());
    }

    #[test]
    fn event_user_message_defaults_audit_to_none() {
        let raw = r#"{"UserMessage":{"content":"hi","message_id":"00000000-0000-0000-0000-000000000001"}}"#;
        let ev: Event = serde_json::from_str(raw).expect("legacy body deserialises");
        match ev {
            Event::UserMessage { audit, .. } => {
                assert!(audit.is_none(), "missing audit field must default to None");
            }
            _ => panic!("expected UserMessage"),
        }
    }

    #[test]
    fn image_ref_serializes_snake_case() {
        use crate::types::ImageRef;
        assert_eq!(serde_json::to_value(ImageRef::Face).unwrap(), "face");
        assert_eq!(
            serde_json::to_value(ImageRef::Previous).unwrap(),
            "previous"
        );
    }

    #[test]
    fn event_user_message_defaults_tier_to_none() {
        let raw = r#"{"UserMessage":{"content":"hi","message_id":"00000000-0000-0000-0000-000000000001"}}"#;
        let ev: Event = serde_json::from_str(raw).expect("legacy body deserialises");
        match ev {
            Event::UserMessage { tier, .. } => {
                assert!(tier.is_none(), "missing tier must default to None")
            }
            _ => panic!("expected UserMessage"),
        }
    }

    #[test]
    fn user_message_defaults_scopes_when_absent() {
        let raw = r#"{"UserMessage":{"content":"hi","message_id":"00000000-0000-0000-0000-000000000001"}}"#;
        let ev: Event = serde_json::from_str(raw).unwrap();
        match ev {
            Event::UserMessage {
                memory_scope,
                affinity_scope,
                ..
            } => {
                assert_eq!(
                    memory_scope,
                    crate::scope::MemoryScope::NeutralAndRelationship
                );
                assert_eq!(affinity_scope, crate::scope::AffinityScope::bond());
            }
            _ => panic!("expected UserMessage"),
        }
    }

    #[test]
    fn chat_response_defaults_audit_fields_to_none() {
        let r = ChatResponse {
            reply: "hi".into(),
            ..Default::default()
        };
        assert!(r.usage.is_none());
        assert!(r.generation_id.is_none());
        assert!(r.model.is_none());
    }

    #[test]
    fn is_text_reply_truth_table() {
        assert!(ActionType::ReplyText.is_text_reply());
        assert!(ActionType::ReplyImage.is_text_reply());
        assert!(ActionType::ReplyTextImage.is_text_reply());
        assert!(!ActionType::Ghost.is_text_reply());
        assert!(!ActionType::Proactive.is_text_reply());
    }

    #[test]
    fn quote_defaults_to_none_and_event_omits_it() {
        // An event JSON without `quote` still parses, defaulting to None.
        let raw = r#"{"UserMessage":{"content":"hi","message_id":"00000000-0000-0000-0000-000000000001"}}"#;
        let ev: Event = serde_json::from_str(raw).unwrap();
        match ev {
            Event::UserMessage { quote, .. } => assert_eq!(quote, None),
            _ => panic!("expected UserMessage"),
        }

        // A resolved quote round-trips through serde — the queue path
        // serializes the whole event.
        let q = QuotedMessage {
            message_id: uuid::Uuid::nil(),
            role: "assistant".into(),
            content: "那我们礼拜六去看展".into(),
            sent_at: chrono::DateTime::<chrono::Utc>::from_timestamp(0, 0).unwrap(),
            trigger: None,
        };
        let s = serde_json::to_string(&q).unwrap();
        // `trigger: None` serializes without the key, so this also proves a
        // pre-`trigger` payload (the queue may hold old events) still parses.
        assert!(!s.contains("trigger"), "got {s}");
        assert_eq!(serde_json::from_str::<QuotedMessage>(&s).unwrap(), q);
    }

    #[test]
    fn user_action_serializes_flat_with_type_tag() {
        let give = UserAction::Give {
            item: GivenItem::Alcohol,
            name: Some("威士忌".into()),
            quantity: 2,
        };
        assert_eq!(
            serde_json::to_value(&give).unwrap(),
            serde_json::json!({"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 2})
        );
        let nameless = UserAction::Give {
            item: GivenItem::Cigarette,
            name: None,
            quantity: 1,
        };
        assert_eq!(
            serde_json::to_value(&nameless).unwrap(),
            serde_json::json!({"type": "give", "item": "cigarette", "quantity": 1})
        );
        assert_eq!(
            serde_json::to_value(&UserAction::Kiss).unwrap(),
            serde_json::json!({"type": "kiss"})
        );
        assert_eq!(
            serde_json::to_value(&UserAction::Custom {
                text: "捏了捏你的脸".into()
            })
            .unwrap(),
            serde_json::json!({"type": "custom", "text": "捏了捏你的脸"})
        );
        let back: UserAction = serde_json::from_value(serde_json::json!({"type": "lick"})).unwrap();
        assert_eq!(back, UserAction::Lick);
        for (a, wire) in [
            (UserAction::FrenchKiss, "french_kiss"),
            (UserAction::HugFromBehind, "hug_from_behind"),
            (UserAction::Tease, "tease"),
            (UserAction::Pat, "pat"),
            (UserAction::Wink, "wink"),
            (UserAction::Blink, "blink"),
            (UserAction::AskMassage, "ask_massage"),
            (UserAction::ask_dancing(), "ask_dancing"),
            (UserAction::Photo, "photo"),
            (UserAction::Bluff, "bluff"),
            (UserAction::Threaten, "threaten"),
            (UserAction::Trick, "trick"),
            (UserAction::Strip, "strip"),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
        }
    }

    #[test]
    fn user_action_line_maps_give_to_bond_and_the_rest_to_chemistry() {
        use crate::affinity::AffinityLine;
        let give = UserAction::Give {
            item: GivenItem::Medicine,
            name: None,
            quantity: 1,
        };
        assert_eq!(give.refusal_lines(), [AffinityLine::Bond]);
        for a in [
            UserAction::Kiss,
            UserAction::Hug,
            UserAction::Touch,
            UserAction::Lick,
            UserAction::FrenchKiss,
            UserAction::HugFromBehind,
            UserAction::Tease,
            UserAction::Pat,
            UserAction::Wink,
            UserAction::Blink,
            UserAction::AskMassage,
            UserAction::ask_dancing(),
            UserAction::Photo,
            UserAction::Strip,
            UserAction::Custom { text: "x".into() },
        ] {
            assert_eq!(a.refusal_lines(), [AffinityLine::Chemistry], "{a:?}");
        }
    }

    #[test]
    fn gift_action_serde_shape() {
        let gift = UserAction::Gift {
            kind: ItemKind::Clothing,
            name: "红色旗袍".into(),
        };
        assert_eq!(
            serde_json::to_value(&gift).unwrap(),
            serde_json::json!({"type": "gift", "kind": "clothing", "name": "红色旗袍"})
        );
        let back: UserAction = serde_json::from_value(
            serde_json::json!({"type": "gift", "kind": "item", "name": "摩托车"}),
        )
        .unwrap();
        assert_eq!(
            back,
            UserAction::Gift {
                kind: ItemKind::Item,
                name: "摩托车".into()
            }
        );
    }

    #[test]
    fn a_refused_gift_drops_bond_like_give() {
        use crate::affinity::AffinityLine;
        let gift = UserAction::Gift {
            kind: ItemKind::Item,
            name: "摩托车".into(),
        };
        assert_eq!(gift.refusal_lines(), [AffinityLine::Bond]);
    }

    #[test]
    fn item_kind_round_trips_its_wire_value() {
        for k in [ItemKind::Item, ItemKind::Clothing] {
            assert_eq!(ItemKind::parse(k.as_str()), Some(k));
            assert_eq!(
                serde_json::to_value(k).unwrap(),
                serde_json::json!(k.as_str())
            );
        }
        assert_eq!(ItemKind::parse("shoes"), None);
    }

    #[test]
    fn given_item_keeps_its_wire_values() {
        assert_eq!(serde_json::to_value(GivenItem::Dessert).unwrap(), "dessert");
        assert_eq!(serde_json::to_value(GivenItem::Soup).unwrap(), "soup");
        assert_eq!(
            serde_json::to_value(GivenItem::Cigarette).unwrap(),
            "cigarette"
        );
        assert_eq!(serde_json::to_value(GivenItem::Alcohol).unwrap(), "alcohol");
        assert_eq!(
            serde_json::to_value(GivenItem::Medicine).unwrap(),
            "medicine"
        );
    }

    #[test]
    fn new_given_items_wire_values() {
        for (item, wire) in [
            (GivenItem::Food, "food"),
            (GivenItem::SoftDrink, "soft_drink"),
            (GivenItem::Tea, "tea"),
            (GivenItem::Coffee, "coffee"),
            (GivenItem::Herb, "herb"),
            (GivenItem::Watch, "watch"),
            (GivenItem::Gem, "gem"),
            (GivenItem::Gold, "gold"),
            (GivenItem::Camera, "camera"),
            (GivenItem::Cash, "cash"),
            (GivenItem::Antique, "antique"),
            (GivenItem::Artwork, "artwork"),
            (GivenItem::Handmade, "handmade"),
            (GivenItem::CreditCard, "credit_card"),
            (GivenItem::Flower, "flower"),
            (GivenItem::Cuisine, "cuisine"),
            (GivenItem::Jewelry, "jewelry"),
            (GivenItem::Car, "car"),
            (GivenItem::Motorcycle, "motorcycle"),
            (GivenItem::Boat, "boat"),
            (GivenItem::Horse, "horse"),
            (GivenItem::IceTreat, "ice_treat"),
            (GivenItem::MilkTea, "milk_tea"),
            (GivenItem::Bicycle, "bicycle"),
            (GivenItem::SportsCar, "sports_car"),
            (GivenItem::OffRoadVehicle, "off_road_vehicle"),
            (GivenItem::Truck, "truck"),
            (GivenItem::Necklace, "necklace"),
            (GivenItem::Handbag, "handbag"),
            (GivenItem::Book, "book"),
            (GivenItem::Knife, "knife"),
            (GivenItem::Gun, "gun"),
            (GivenItem::Instrument, "instrument"),
            (GivenItem::Cassette, "cassette"),
            (GivenItem::Cd, "cd"),
            (GivenItem::Vinyl, "vinyl"),
            (GivenItem::Shoes, "shoes"),
        ] {
            assert_eq!(serde_json::to_value(item).unwrap(), wire);
            assert_eq!(
                serde_json::from_value::<GivenItem>(serde_json::json!(wire)).unwrap(),
                item
            );
        }
        let give = UserAction::Give {
            item: GivenItem::CreditCard,
            name: None,
            quantity: 1,
        };
        assert_eq!(
            serde_json::to_value(&give).unwrap(),
            serde_json::json!({"type": "give", "item": "credit_card", "quantity": 1})
        );
    }

    #[test]
    fn tip_action_serde_shape() {
        let tip = UserAction::Tip { amount_usd: 20.0 };
        assert_eq!(
            serde_json::to_value(&tip).unwrap(),
            serde_json::json!({"type": "tip", "amount_usd": 20.0})
        );
        let back: UserAction =
            serde_json::from_value(serde_json::json!({"type": "tip", "amount_usd": 9.99})).unwrap();
        assert_eq!(back, UserAction::Tip { amount_usd: 9.99 });
    }

    #[test]
    fn a_refused_social_action_drops_no_line() {
        for a in [UserAction::Bluff, UserAction::Threaten, UserAction::Trick] {
            assert_eq!(a.refusal_lines(), [] as [AffinityLine; 0], "{a:?}");
        }
    }

    #[test]
    fn a_refused_tip_drops_no_line() {
        assert_eq!(
            UserAction::Tip { amount_usd: 20.0 }.refusal_lines(),
            [] as [AffinityLine; 0]
        );
    }

    #[test]
    fn action_response_wire_strings() {
        assert_eq!(ActionResponse::Accept.as_str(), "accept");
        assert_eq!(ActionResponse::Refuse.as_str(), "refuse");
        assert_eq!(
            serde_json::to_value(ActionResponse::Refuse).unwrap(),
            "refuse"
        );
        assert_eq!(
            serde_json::from_str::<ActionResponse>("\"accept\"").unwrap(),
            ActionResponse::Accept
        );
    }

    #[test]
    fn event_user_message_defaults_action_to_none() {
        let raw = r#"{"UserMessage":{"content":"hi","message_id":"00000000-0000-0000-0000-000000000001"}}"#;
        let ev: Event = serde_json::from_str(raw).expect("legacy body deserialises");
        match ev {
            Event::UserMessage { action, .. } => assert!(action.is_none()),
            _ => panic!("expected UserMessage"),
        }
    }

    // ── Dancing and massage together, and the passion attribute (spec
    // 2026-11-28-dance-massage-and-passion-actions-design.md) ──

    #[test]
    fn is_passion_is_exactly_the_five() {
        let passion: Vec<UserAction> = all_actions()
            .into_iter()
            .filter(|a| a.is_passion())
            .collect();
        assert_eq!(
            passion,
            [
                UserAction::Touch,
                UserAction::Lick,
                UserAction::FrenchKiss,
                UserAction::Tease,
                UserAction::AskMassage,
            ]
        );
    }

    #[test]
    fn a_stored_ask_for_dance_reads_as_dance_together() {
        let read: UserAction =
            serde_json::from_value(serde_json::json!({"type": "ask_for_dance"})).unwrap();
        assert_eq!(read, UserAction::dance_together());
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            serde_json::json!({"type": "dance_together"})
        );
    }

    #[test]
    fn ask_massage_is_a_gesture() {
        let a = UserAction::AskMassage;
        assert_eq!(a.together_kind(), None);
        assert_eq!(a.refusal_lines(), [AffinityLine::Chemistry]);
        assert!(!a.speaks_emotionally());
        assert!(a.is_passion());
    }

    #[test]
    fn the_three_together_actions() {
        use EventKind::*;
        for (a, wire, kind, group, emotional) in [
            (
                UserAction::dance_naked_together(),
                "dance_naked_together",
                NakedDancingTogether,
                ActionGroup::Nude,
                true,
            ),
            (
                UserAction::MassageTogether,
                "massage_together",
                MassagingTogether,
                ActionGroup::General,
                false,
            ),
            (
                UserAction::MassageNakedTogether,
                "massage_naked_together",
                NakedMassagingTogether,
                ActionGroup::Nude,
                true,
            ),
        ] {
            let v = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            assert_eq!(a.together_group(), Some(group), "{a:?}");
            assert_eq!(a.refusal_lines(), [AffinityLine::Chemistry], "{a:?}");
            assert_eq!(a.speaks_emotionally(), emotional, "{a:?}");
            assert!(!a.is_passion(), "{a:?}");
        }
        assert_eq!(
            NakedDancingTogether.clothed_counterpart(),
            Some(DancingTogether)
        );
        assert_eq!(
            NakedMassagingTogether.clothed_counterpart(),
            Some(MassagingTogether)
        );
    }

    // ── Dance styles (spec 2026-11-28-dance-styles-design.md §4–§6) ──

    const DANCE_WORDS: [(DanceStyle, &str, &str); 36] = [
        (DanceStyle::Ballroom, "ballroom", "交际舞"),
        (DanceStyle::Courtly, "courtly", "宫廷舞"),
        (DanceStyle::Sexy, "sexy", "性感的舞"),
        (DanceStyle::Tiktok, "tiktok", "TikTok 舞"),
        (DanceStyle::House, "house", "House 舞"),
        (DanceStyle::Hiphop, "hiphop", "嘻哈舞"),
        (DanceStyle::Flamenco, "flamenco", "弗拉明戈"),
        (DanceStyle::Oriental, "oriental", "东方古风舞"),
        (DanceStyle::Indian, "indian", "印度舞"),
        (DanceStyle::Arabic, "arabic", "阿拉伯舞"),
        (DanceStyle::Ballet, "ballet", "芭蕾"),
        (DanceStyle::Jazz, "jazz", "爵士舞"),
        (DanceStyle::Latin, "latin", "拉丁舞"),
        (DanceStyle::Tango, "tango", "探戈"),
        (DanceStyle::Cossack, "cossack", "哥萨克舞"),
        (DanceStyle::Austronesian, "austronesian", "南岛语族的传统舞"),
        (DanceStyle::Indigenous, "indigenous", "原住民的传统舞"),
        (DanceStyle::African, "african", "非洲舞"),
        (DanceStyle::Kpop, "kpop", "韩舞"),
        (DanceStyle::Pole, "pole", "钢管舞"),
        (DanceStyle::Folk, "folk", "民族舞"),
        (DanceStyle::Contemporary, "contemporary", "现代舞"),
        (DanceStyle::Geisha, "geisha", "日本艺伎舞"),
        (DanceStyle::Disco, "disco", "迪斯科"),
        (DanceStyle::Street, "street", "街舞"),
        (DanceStyle::Breaking, "breaking", "霹雳舞"),
        (DanceStyle::Popping, "popping", "机械舞"),
        (DanceStyle::Locking, "locking", "锁舞"),
        (DanceStyle::Waacking, "waacking", "甩手舞"),
        (DanceStyle::Voguing, "voguing", "Voguing"),
        (DanceStyle::Krump, "krump", "狂派舞"),
        (DanceStyle::Shuffle, "shuffle", "曳步舞"),
        (DanceStyle::Hula, "hula", "夏威夷草裙舞"),
        (DanceStyle::Turkish, "turkish", "土耳其舞"),
        (DanceStyle::Taike, "taike", "台客舞"),
        (DanceStyle::Belly, "belly", "埃及肚皮舞"),
    ];

    #[test]
    fn every_dance_style_has_its_wire_name_and_its_words() {
        for (style, wire, words) in DANCE_WORDS {
            assert_eq!(style.as_str(), wire);
            assert_eq!(DanceStyle::parse(wire), Some(style));
            assert_eq!(serde_json::to_value(style).unwrap(), wire);
            assert_eq!(style.zh(), Some(words));
            assert_eq!(dance_words(style, None), words);
        }
        assert_eq!(DanceStyle::Custom.as_str(), "custom");
        assert_eq!(DanceStyle::parse("custom"), Some(DanceStyle::Custom));
        assert_eq!(DanceStyle::Custom.zh(), None);
        assert_eq!(
            dance_words(DanceStyle::Custom, Some("机械舞")),
            "「机械舞」"
        );
        assert_eq!(DanceStyle::parse("waltz"), None);
        assert_eq!(DanceStyle::ALL.len(), 37);
        let mut names: Vec<&str> = DanceStyle::ALL.iter().map(|s| s.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 37, "no style twice");
        for (i, (style, _, _)) in DANCE_WORDS.iter().enumerate() {
            assert_eq!(DanceStyle::ALL[i], *style, "the spec's order");
        }
        assert_eq!(DanceStyle::ALL[36], DanceStyle::Custom);
    }

    fn styled(style: DanceStyle, name: Option<&str>) -> [UserAction; 3] {
        let name = name.map(str::to_owned);
        [
            UserAction::AskDancing {
                style: Some(style),
                name: name.clone(),
            },
            UserAction::DanceTogether {
                style: Some(style),
                name: name.clone(),
            },
            UserAction::DanceNakedTogether {
                style: Some(style),
                name,
            },
        ]
    }

    #[test]
    fn a_dance_action_serialises_with_and_without_a_style() {
        let [ask, together, naked] = styled(DanceStyle::Tango, None);
        assert_eq!(
            serde_json::to_value(&together).unwrap(),
            serde_json::json!({"type": "dance_together", "style": "tango"})
        );
        assert_eq!(
            serde_json::to_value(&ask).unwrap(),
            serde_json::json!({"type": "ask_dancing", "style": "tango"})
        );
        assert_eq!(
            serde_json::to_value(&naked).unwrap(),
            serde_json::json!({"type": "dance_naked_together", "style": "tango"})
        );
        let [custom, _, _] = styled(DanceStyle::Custom, Some("机械舞"));
        let wire = serde_json::json!({"type": "ask_dancing", "style": "custom", "name": "机械舞"});
        assert_eq!(serde_json::to_value(&custom).unwrap(), wire);
        assert_eq!(serde_json::from_value::<UserAction>(wire).unwrap(), custom);
        for (plain, wire) in [
            (UserAction::ask_dancing(), "ask_dancing"),
            (UserAction::dance_together(), "dance_together"),
            (UserAction::dance_naked_together(), "dance_naked_together"),
        ] {
            assert_eq!(
                serde_json::to_value(&plain).unwrap(),
                serde_json::json!({"type": wire}),
                "no style, no key"
            );
            assert_eq!(
                serde_json::from_value::<UserAction>(serde_json::json!({"type": wire})).unwrap(),
                plain
            );
        }
        // A stored `ask_for_dance` still reads as a dance without a style.
        assert_eq!(
            serde_json::from_value::<UserAction>(serde_json::json!({"type": "ask_for_dance"}))
                .unwrap(),
            UserAction::dance_together()
        );
    }

    #[test]
    fn a_style_changes_no_property_of_a_dance_action() {
        let plain = [
            UserAction::ask_dancing(),
            UserAction::dance_together(),
            UserAction::dance_naked_together(),
        ];
        for with in [
            styled(DanceStyle::Pole, None),
            styled(DanceStyle::Custom, Some("机械舞")),
        ] {
            for (a, b) in plain.iter().zip(with.iter()) {
                assert_eq!(a.together_kind(), b.together_kind(), "{b:?}");
                assert_eq!(a.together_group(), b.together_group(), "{b:?}");
                assert_eq!(a.refusal_lines(), b.refusal_lines(), "{b:?}");
                assert_eq!(a.speaks_emotionally(), b.speaks_emotionally(), "{b:?}");
                assert_eq!(a.is_passion(), b.is_passion(), "{b:?}");
                assert_eq!(a.consumed(), b.consumed(), "{b:?}");
            }
        }
    }

    #[test]
    fn the_words_of_a_dance_action() {
        let [ask, together, naked] = styled(DanceStyle::Tango, None);
        for a in [&ask, &together, &naked] {
            assert_eq!(a.dance_words().as_deref(), Some("探戈"), "{a:?}");
        }
        let [_, custom, _] = styled(DanceStyle::Custom, Some("机械舞"));
        assert_eq!(custom.dance_words().as_deref(), Some("「机械舞」"));
        for a in [
            UserAction::ask_dancing(),
            UserAction::dance_together(),
            UserAction::dance_naked_together(),
            UserAction::Kiss,
        ] {
            assert_eq!(a.dance_words(), None, "{a:?}");
        }
        // What the event it places is about: the two that place one.
        assert_eq!(together.together_text().as_deref(), Some("探戈"));
        assert_eq!(naked.together_text().as_deref(), Some("探戈"));
        assert_eq!(ask.together_text(), None, "ask_dancing places no event");
        assert_eq!(UserAction::dance_together().together_text(), None);
        assert_eq!(
            UserAction::CustomTogether {
                text: "去海边".into()
            }
            .together_text()
            .as_deref(),
            Some("去海边")
        );
    }

    /// Spec 2026-11-28-dives-ski-and-surf-together-design.md: six together
    /// actions, each with the properties of the one it mirrors, but for the
    /// group and refusal line of the three clothed ones (outdoor, spec
    /// 2026-12-14-outdoor-group-design.md §2; the ski stays thrill,
    /// spec 2026-12-05-fkk-and-thrill-moves-design.md §4).
    #[test]
    fn the_dives_the_ski_and_the_surf_are_together_actions() {
        use crate::events::EventKind::*;
        for (a, wire, kind, model) in [
            (
                UserAction::ScubaDiveTogether,
                "scuba_dive_together",
                ScubaDivingTogether,
                UserAction::SwimTogether,
            ),
            (
                UserAction::SurfTogether,
                "surf_together",
                SurfingTogether,
                UserAction::SwimTogether,
            ),
            // Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
            // windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §8.
            (
                UserAction::WindsurfTogether,
                "windsurf_together",
                WindsurfingTogether,
                UserAction::SwimTogether,
            ),
            (
                UserAction::SkiTogether,
                "ski_together",
                SkiingTogether,
                UserAction::HikeTogether,
            ),
            (
                UserAction::FreeDiveTogether,
                "free_dive_together",
                FreeDivingTogether,
                UserAction::SkinnyDipTogether,
            ),
            (
                UserAction::SurfNakedTogether,
                "surf_naked_together",
                NakedSurfingTogether,
                UserAction::SkinnyDipTogether,
            ),
            (
                UserAction::SkiNakedTogether,
                "ski_naked_together",
                NakedSkiingTogether,
                UserAction::HikeNakedTogether,
            ),
        ] {
            assert_eq!(
                serde_json::to_value(&a).unwrap(),
                serde_json::json!({"type": wire})
            );
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            let (group, lines): (_, &[AffinityLine]) = if matches!(
                a,
                UserAction::ScubaDiveTogether
                    | UserAction::SurfTogether
                    | UserAction::WindsurfTogether
            ) {
                (Some(ActionGroup::Outdoor), &[AffinityLine::Bond])
            } else if a == UserAction::SkiTogether {
                (Some(ActionGroup::Thrill), &[AffinityLine::Bond])
            } else {
                (model.together_group(), model.refusal_lines())
            };
            assert_eq!(a.together_group(), group, "{a:?}");
            assert_eq!(a.refusal_lines(), lines, "{a:?}");
            assert_eq!(a.speaks_emotionally(), model.speaks_emotionally(), "{a:?}");
            assert_eq!(a.is_passion(), model.is_passion(), "{a:?}");
            assert_eq!(a.consumed(), None, "{a:?}");
        }
    }

    /// Spec 2026-11-28-ask-strip-design.md §4: `ask_strip` is `strip` in
    /// every property.
    #[test]
    fn ask_strip_shares_the_properties_of_strip() {
        let (ask, strip) = (UserAction::AskStrip, UserAction::Strip);
        assert_eq!(
            serde_json::to_value(&ask).unwrap(),
            serde_json::json!({"type": "ask_strip"})
        );
        assert_eq!(
            serde_json::from_value::<UserAction>(serde_json::json!({"type": "ask_strip"})).unwrap(),
            ask
        );
        assert_eq!(ask.together_kind(), None);
        assert_eq!(ask.together_group(), None);
        assert_eq!(ask.refusal_lines(), strip.refusal_lines());
        assert_eq!(ask.speaks_emotionally(), strip.speaks_emotionally());
        assert!(ask.speaks_emotionally());
        assert_eq!(ask.is_passion(), strip.is_passion());
        assert!(!ask.is_passion());
        assert_eq!(ask.consumed(), None);
    }

    /// Spec 2026-12-01-ask-wear-design.md §4.
    #[test]
    fn wear_styles_have_their_wire_names_words_and_groups() {
        use crate::events::ActionGroup::{General, Nude, Sex, Thrill};
        let table = [
            (WearStyle::Home, "home", Some("家居服"), General),
            (WearStyle::Casual, "casual", Some("休闲服"), General),
            (WearStyle::Sportswear, "sportswear", Some("运动服"), General),
            (
                WearStyle::WorkUniform,
                "work_uniform",
                Some("工作制服"),
                General,
            ),
            (WearStyle::Underwear, "underwear", Some("内衣"), Nude),
            (WearStyle::Lingerie, "lingerie", Some("性感内衣"), Sex),
            (WearStyle::Swimsuit, "swimsuit", Some("泳衣"), General),
            (WearStyle::Formal, "formal", Some("正装"), General),
            (WearStyle::Gown, "gown", Some("礼服"), General),
            (WearStyle::Military, "military", Some("军服"), General),
            (
                WearStyle::Favorite,
                "favorite",
                Some("你最喜欢的那身衣服"),
                General,
            ),
            (WearStyle::Folk, "folk", Some("民族服装"), General),
            (
                WearStyle::Summer,
                "summer",
                Some("夏装（热裤、短裤这类）"),
                General,
            ),
            (WearStyle::Winter, "winter", Some("冬装"), General),
            (WearStyle::Maid, "maid", Some("女仆装"), General),
            (WearStyle::Kimono, "kimono", Some("和服"), General),
            (WearStyle::Qipao, "qipao", Some("旗袍"), General),
            (WearStyle::Hawaiian, "hawaiian", Some("夏威夷衫"), General),
            (WearStyle::Towel, "towel", Some("浴巾"), Nude),
            (WearStyle::Bathrobe, "bathrobe", Some("浴袍"), General),
            (WearStyle::Topless, "topless", Some("上空"), Thrill),
            (WearStyle::Pajamas, "pajamas", Some("睡衣"), General),
            (
                WearStyle::SexyPajamas,
                "sexy_pajamas",
                Some("性感睡衣"),
                Sex,
            ),
            (WearStyle::Hanfu, "hanfu", Some("汉服"), General),
            (
                WearStyle::CourtDress,
                "court_dress",
                Some("西式宫廷服"),
                General,
            ),
            (WearStyle::Yuppie, "yuppie", Some("雅痞装"), General),
            (WearStyle::Gentleman, "gentleman", Some("绅士服"), General),
            (
                WearStyle::JkUniform,
                "jk_uniform",
                Some("日式校服（JK 制服）"),
                General,
            ),
            (WearStyle::Jersey, "jersey", Some("球衣"), General),
            (WearStyle::Yukata, "yukata", Some("日式浴衣"), General),
            (WearStyle::Leaves, "leaves", Some("树叶做的衣服"), Nude),
            (WearStyle::Leaf, "leaf", Some("几片树叶"), Nude),
            (WearStyle::Ninja, "ninja", Some("忍者服"), General),
            (WearStyle::Samurai, "samurai", Some("日本武士服"), General),
            (WearStyle::Nurse, "nurse", Some("护士服"), General),
            (WearStyle::Nun, "nun", Some("修女服"), General),
            (WearStyle::Monk, "monk", Some("和尚服"), General),
            (WearStyle::NakedApron, "naked_apron", Some("裸体围裙"), Nude),
            (WearStyle::Custom, "custom", None, General),
        ];
        assert_eq!(
            WearStyle::ALL.to_vec(),
            table.iter().map(|r| r.0).collect::<Vec<_>>()
        );
        for (style, wire, zh, group) in table {
            assert_eq!(style.as_str(), wire);
            assert_eq!(WearStyle::parse(wire), Some(style));
            assert_eq!(
                serde_json::to_value(style).unwrap(),
                serde_json::json!(wire)
            );
            assert_eq!(style.zh(), zh, "{style:?}");
            assert_eq!(style.group(), group, "{style:?}");
        }
        assert_eq!(WearStyle::parse("tango"), None);
    }

    #[test]
    fn ask_wear_serialises_with_and_without_a_style() {
        for (action, json) in [
            (
                UserAction::ask_wear(),
                serde_json::json!({"type": "ask_wear"}),
            ),
            (
                UserAction::AskWear {
                    style: Some(WearStyle::Maid),
                    name: None,
                },
                serde_json::json!({"type": "ask_wear", "style": "maid"}),
            ),
            (
                UserAction::AskWear {
                    style: Some(WearStyle::Custom),
                    name: Some("白衬衫配百褶裙".into()),
                },
                serde_json::json!({
                    "type": "ask_wear", "style": "custom", "name": "白衬衫配百褶裙"
                }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&action).unwrap(), json, "{action:?}");
            assert_eq!(
                serde_json::from_value::<UserAction>(json).unwrap(),
                action,
                "{action:?}"
            );
        }
    }

    /// Spec 2026-12-01-ask-wear-design.md §5: an action's group is its
    /// together kind's, or an `ask_wear`'s style's; `together_group` stays the
    /// kind's alone.
    #[test]
    fn the_group_of_an_action_is_its_kinds_or_its_wear_styles() {
        for a in all_actions() {
            if a.together_kind().is_some() {
                assert_eq!(a.group(), a.together_group(), "{a:?}");
            }
        }
        assert_eq!(UserAction::ask_wear().group(), Some(ActionGroup::General));
        for s in WearStyle::ALL {
            let a = UserAction::AskWear {
                style: Some(s),
                name: None,
            };
            assert_eq!(a.group(), Some(s.group()), "{a:?}");
            assert_eq!(a.together_group(), None, "{a:?}");
        }
        for a in [UserAction::Kiss, UserAction::AskStrip, UserAction::Bet] {
            assert_eq!(a.group(), None, "{a:?}");
        }
    }

    /// Spec 2026-12-11-ask-wear-accessory-four-worlds-removed-and-card-v1-7-1-
    /// design.md §4.1, §4.2: the action round-trips, is general, places no
    /// event and costs what a general `ask_wear` costs.
    #[test]
    fn ask_wear_accessory_round_trips_and_is_general() {
        use AffinityLine::Chemistry;
        #[rustfmt::skip]
        let words = [
            (Accessory::Mask, "mask", "口罩", "戴着口罩", "戴上", "不戴"),
            (Accessory::Necklace, "necklace", "项链", "戴着项链", "戴上", "不戴"),
            (Accessory::Earrings, "earrings", "耳环", "戴着耳环", "戴上", "不戴"),
            (Accessory::Lipstick, "lipstick", "口红", "涂着口红", "涂上", "不涂"),
            // Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
            // windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §4.
            (Accessory::Shoes, "shoes", "鞋子", "穿着鞋子", "穿上", "不穿"),
            (Accessory::Socks, "socks", "袜子", "穿着袜子", "穿上", "不穿"),
            (Accessory::Stockings, "stockings", "丝袜", "穿着丝袜", "穿上", "不穿"),
            (Accessory::Hat, "hat", "帽子", "戴着帽子", "戴上", "不戴"),
            (Accessory::TattooSticker, "tattoo_sticker", "纹身贴纸", "贴着纹身贴纸", "贴上", "不贴"),
        ];
        assert_eq!(Accessory::ALL.len(), words.len());
        for (accessory, wire, zh, worn, verb, refusal) in words {
            assert_eq!(accessory.as_str(), wire);
            assert_eq!(Accessory::parse(wire), Some(accessory));
            assert_eq!(
                (
                    accessory.zh(),
                    accessory.worn(),
                    accessory.verb(),
                    accessory.refusal()
                ),
                (zh, worn, verb, refusal)
            );
            let a = UserAction::AskWearAccessory { accessory };
            let v = serde_json::json!({ "type": "ask_wear_accessory", "accessory": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), v);
            assert_eq!(serde_json::from_value::<UserAction>(v).unwrap(), a);
            assert_eq!(a.group(), Some(ActionGroup::General), "{a:?}");
            assert_eq!(a.refusal_lines(), [Chemistry], "{a:?}");
            assert_eq!(a.together_kind(), None, "{a:?}");
            assert_eq!(a.wear(), None, "{a:?}");
            assert_eq!(a.accessory(), Some(accessory), "{a:?}");
            assert_eq!(a.fkk_undress(true, true), None, "{a:?}");
            assert!(!a.speaks_emotionally(), "{a:?}");
            assert!(!a.is_passion(), "{a:?}");
        }
        assert_eq!(Accessory::parse("scarf"), None);
        assert_eq!(UserAction::ask_wear().accessory(), None);
    }

    /// Spec 2026-12-01-ask-wear-design.md §5: an `ask_wear` follows its
    /// group, and is nothing else.
    #[test]
    fn ask_wear_follows_its_group() {
        use AffinityLine::{Bond, Chemistry};
        let ask = |style| UserAction::AskWear { style, name: None };
        for s in [WearStyle::Underwear, WearStyle::Towel, WearStyle::Lingerie] {
            assert!(ask(Some(s)).speaks_emotionally(), "{s:?}");
        }
        for style in [Some(WearStyle::Topless), Some(WearStyle::Maid), None] {
            assert!(!ask(style).speaks_emotionally(), "{style:?}");
        }
        for s in WearStyle::ALL {
            let want: &[AffinityLine] = if s == WearStyle::Topless {
                &[Bond]
            } else {
                &[Chemistry]
            };
            assert_eq!(ask(Some(s)).refusal_lines(), want, "{s:?}");
        }
        assert_eq!(UserAction::ask_wear().refusal_lines(), [Chemistry]);
        assert_eq!(UserAction::ask_wear().wear(), Some((None, None)));
        assert_eq!(
            UserAction::AskWear {
                style: Some(WearStyle::Custom),
                name: Some("x".into()),
            }
            .wear(),
            Some((Some(WearStyle::Custom), Some("x")))
        );
        assert_eq!(UserAction::AskStrip.wear(), None);
        for s in WearStyle::ALL {
            let a = ask(Some(s));
            assert!(!a.is_passion(), "{a:?}");
            assert_eq!(a.together_kind(), None, "{a:?}");
            assert_eq!(a.consumed(), None, "{a:?}");
        }
    }

    /// Spec 2026-12-01-ask-wear-design.md §10: the three garments kept into
    /// the water, and into which events.
    #[test]
    fn wear_styles_kept_in_the_water() {
        use EventKind::*;
        let wet5 = [
            SwimmingTogether,
            ScubaDivingTogether,
            SurfingTogether,
            WindsurfingTogether,
            HotSpringTogether,
            SaunaTogether,
        ];
        let kinds = [
            SwimmingTogether,
            ScubaDivingTogether,
            SurfingTogether,
            WindsurfingTogether,
            HotSpringTogether,
            SaunaTogether,
            SkinnyDippingTogether,
            NakedHotSpringTogether,
            JoggingTogether,
        ];
        for s in WearStyle::ALL {
            for k in kinds {
                let want = match s {
                    WearStyle::Swimsuit | WearStyle::Towel => wet5.contains(&k),
                    WearStyle::Bathrobe | WearStyle::Yukata => {
                        matches!(k, HotSpringTogether | SaunaTogether)
                    }
                    _ => false,
                };
                assert_eq!(s.kept_in(k), want, "{s:?} in {k:?}");
            }
        }
    }

    #[test]
    fn wear_words_quotes_a_custom_name() {
        assert_eq!(
            wear_words(WearStyle::Custom, Some("x")).as_deref(),
            Some("「x」")
        );
        assert_eq!(wear_words(WearStyle::Custom, None), None);
        assert_eq!(
            wear_words(WearStyle::Maid, Some("x")).as_deref(),
            Some("女仆装")
        );
    }

    #[test]
    fn a_stored_fkk_action_parses_without_the_key() {
        assert_eq!(
            serde_json::from_value::<UserAction>(
                serde_json::json!({"type":"jog_together","fkk":true})
            )
            .unwrap(),
            UserAction::JogTogether
        );
        assert!(matches!(
            serde_json::from_value::<UserAction>(
                serde_json::json!({"type":"sex_together","remain_clothing":true,"fkk":true})
            )
            .unwrap(),
            UserAction::SexTogether {
                remain_clothing: RemainClothing::Flag(true),
                ..
            }
        ));
        assert!(serde_json::from_value::<UserAction>(
            serde_json::json!({"type":"dance_together","style":"tango","fkk":true})
        )
        .is_ok());
    }

    #[test]
    fn stored_action_puts_fkk_beside_the_fields() {
        use serde_json::json;
        assert_eq!(
            stored_action(&UserAction::JogTogether, true),
            json!({"type":"jog_together","fkk":true})
        );
        assert_eq!(
            stored_action(&UserAction::JogTogether, false),
            json!({"type":"jog_together"})
        );
        assert!(stored_fkk(
            &json!({"type":"jog_together","fkk":true,"response":"accept"})
        ));
        assert!(!stored_fkk(&json!({"type":"jog_together"})));
    }

    #[test]
    fn a_user_message_without_fkk_reads_false() {
        let raw = r#"{"UserMessage":{"content":"hi","message_id":"00000000-0000-0000-0000-000000000001"}}"#;
        let ev: Event = serde_json::from_str(raw).expect("legacy body deserialises");
        match ev {
            Event::UserMessage { fkk, .. } => assert!(!fkk, "missing field must default to false"),
            _ => panic!("expected UserMessage"),
        }
    }

    #[test]
    fn fkk_undress_reads_the_kind_the_action_places() {
        use crate::events::Undress;
        assert_eq!(
            UserAction::JogTogether.fkk_undress(true, true),
            Some(Undress::Half)
        );
        assert_eq!(UserAction::JogTogether.fkk_undress(true, false), None);
        assert_eq!(
            UserAction::WalkTogether.fkk_undress(true, false),
            Some(Undress::Naked)
        );
        assert_eq!(UserAction::WalkTogether.fkk_undress(false, true), None);
        assert_eq!(UserAction::Kiss.fkk_undress(true, true), None);
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §4.
    #[test]
    fn the_six_together_actions_of_this_batch() {
        use crate::events::{EventKind, Undress};
        for (a, wire, kind) in [
            (
                UserAction::SparTogether,
                "spar_together",
                EventKind::SparringTogether,
            ),
            (
                UserAction::QuarrelTogether,
                "quarrel_together",
                EventKind::QuarrelingTogether,
            ),
            (
                UserAction::BuyCarTogether,
                "buy_car_together",
                EventKind::CarBuyingTogether,
            ),
            (
                UserAction::CampTogether,
                "camp_together",
                EventKind::CampingTogether,
            ),
            (
                UserAction::BbqTogether,
                "bbq_together",
                EventKind::BarbecuingTogether,
            ),
            (
                UserAction::HuntTogether,
                "hunt_together",
                EventKind::HuntingTogether,
            ),
        ] {
            assert_eq!(
                serde_json::to_value(&a).unwrap(),
                serde_json::json!({ "type": wire })
            );
            assert_eq!(
                serde_json::from_value::<UserAction>(serde_json::json!({ "type": wire })).unwrap(),
                a
            );
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            for compatible in [true, false] {
                assert_eq!(
                    a.fkk_undress(true, compatible),
                    Some(Undress::Naked),
                    "{a:?}"
                );
            }
            assert_eq!(
                a.speaks_emotionally(),
                a == UserAction::QuarrelTogether,
                "{a:?}"
            );
            let consumed = (a == UserAction::BbqTogether).then_some((GivenItem::Cuisine, 1));
            assert_eq!(a.consumed(), consumed, "{a:?}");
        }
        for a in [
            UserAction::SparTogether,
            UserAction::HuntTogether,
            UserAction::CampTogether,
        ] {
            assert_eq!(a.refusal_lines(), &[AffinityLine::Bond], "{a:?}");
        }
        for a in [UserAction::BuyCarTogether, UserAction::BbqTogether] {
            assert_eq!(a.refusal_lines(), &[AffinityLine::Chemistry], "{a:?}");
        }
        assert_eq!(UserAction::QuarrelTogether.refusal_lines(), &[]);
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §3: `fkk` is ignored on `leaf`, as on `topless`, and
    /// a refusal drops chemistry.
    #[test]
    fn leaf_ignores_fkk() {
        let leaf = UserAction::AskWear {
            style: Some(WearStyle::Leaf),
            name: None,
        };
        assert_eq!(leaf.fkk_undress(true, true), None);
        assert_eq!(leaf.refusal_lines(), &[AffinityLine::Chemistry]);
        assert_eq!(leaf.group(), Some(ActionGroup::Nude));
        assert_eq!(WearStyle::parse("leaf"), Some(WearStyle::Leaf));
    }

    /// Spec 2026-12-05-sauna-ladder-and-ask-wear-fkk-design.md §7.2: `fkk` on
    /// an `ask_wear` is the outfit half undressed for a pair that reads as
    /// compatible, never naked, and nothing on `topless`.
    #[test]
    fn fkk_on_ask_wear_is_half_undressed() {
        use crate::events::Undress;
        let ask = |style| UserAction::AskWear { style, name: None };
        for style in WearStyle::ALL {
            let named = UserAction::AskWear {
                style: Some(style),
                name: (style == WearStyle::Custom).then(|| "白衬衫".to_string()),
            };
            let want =
                (!matches!(style, WearStyle::Topless | WearStyle::Leaf)).then_some(Undress::Half);
            assert_eq!(named.fkk_undress(true, true), want, "{style:?}");
            assert_eq!(named.fkk_undress(true, false), None, "{style:?}");
            assert_eq!(named.fkk_undress(false, true), None, "{style:?}");
        }
        assert_eq!(ask(None).fkk_undress(true, true), Some(Undress::Half));
        assert_eq!(ask(None).fkk_undress(true, false), None);
        assert_eq!(UserAction::AskStrip.fkk_undress(true, true), None);
    }

    /// Spec 2026-12-06-together-actions-dances-items-habits-and-lucky-color-
    /// design.md §2: the wire names, and a swimsuit or a towel she was asked
    /// into is kept into sunbathing as into a swim.
    #[test]
    fn the_seven_together_actions_of_v2_10_2_have_their_wire_names() {
        for (action, wire) in [
            (UserAction::DiscoTogether, "disco_together"),
            (UserAction::RockClimbTogether, "rock_climb_together"),
            (UserAction::MushroomTogether, "mushroom_together"),
            (UserAction::SunbatheTogether, "sunbathe_together"),
            (UserAction::ViewHouseTogether, "view_house_together"),
            (UserAction::HotpotTogether, "hotpot_together"),
            (
                UserAction::HighSpeedRailTogether,
                "high_speed_rail_together",
            ),
        ] {
            let json = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&action).unwrap(), json);
            assert_eq!(serde_json::from_value::<UserAction>(json).unwrap(), action);
        }
        for style in [WearStyle::Swimsuit, WearStyle::Towel] {
            assert!(style.kept_in(EventKind::SunbathingTogether), "{style:?}");
        }
        assert!(!WearStyle::Bathrobe.kept_in(EventKind::SunbathingTogether));
    }

    /// Spec 2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-
    /// design.md §3: the wire names, the event each places, and what she
    /// takes.
    #[test]
    fn the_five_together_actions_of_card_v1_6_have_their_wire_names() {
        for (action, wire, kind, took) in [
            (
                UserAction::TreatMeal,
                "treat_meal",
                EventKind::EatingTogether,
                GivenItem::Cuisine,
            ),
            (
                UserAction::TreatMilkTea,
                "treat_milk_tea",
                EventKind::DrinkingMilkTeaTogether,
                GivenItem::MilkTea,
            ),
            (
                UserAction::AskTreatMeal,
                "ask_treat_meal",
                EventKind::EatingTogether,
                GivenItem::Cuisine,
            ),
            (
                UserAction::AskTreatMilkTea,
                "ask_treat_milk_tea",
                EventKind::DrinkingMilkTeaTogether,
                GivenItem::MilkTea,
            ),
            (
                UserAction::CookTogether,
                "cook_together",
                EventKind::CookingTogether,
                GivenItem::Cuisine,
            ),
        ] {
            let json = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&action).unwrap(), json);
            assert_eq!(serde_json::from_value::<UserAction>(json).unwrap(), action);
            assert_eq!(action.together_kind(), Some(kind), "{action:?}");
            assert_eq!(action.consumed(), Some((took, 1)), "{action:?}");
        }
    }

    /// Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §3: the four
    /// bathing actions drop bond, these two chemistry.
    #[test]
    fn body_wash_and_hot_tub_are_turned_down_on_chemistry() {
        use AffinityLine::{Bond, Chemistry};
        for (a, wire, kind) in [
            (
                UserAction::BodyWashTogether,
                "body_wash_together",
                EventKind::BodyWashingTogether,
            ),
            (
                UserAction::HotTubTogether,
                "hot_tub_together",
                EventKind::HotTubTogether,
            ),
        ] {
            assert_eq!(a.refusal_lines(), [Chemistry], "{a:?}");
            assert_eq!(a.group(), Some(ActionGroup::Nude), "{a:?}");
            assert_eq!(a.together_kind(), Some(kind), "{a:?}");
            let json = serde_json::json!({ "type": wire });
            assert_eq!(serde_json::to_value(&a).unwrap(), json);
            assert_eq!(serde_json::from_value::<UserAction>(json).unwrap(), a);
        }
        for a in [
            UserAction::ShowerTogether,
            UserAction::BathTogether,
            UserAction::HotSpringTogether,
            UserAction::SaunaTogether,
        ] {
            assert_eq!(a.refusal_lines(), [Bond], "{a:?}");
        }
    }

    /// Spec 2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-
    /// design.md §1.
    #[test]
    fn an_internet_cafe_is_a_general_action_turned_down_on_chemistry() {
        let a = UserAction::InternetCafeTogether;
        assert_eq!(a.refusal_lines(), [AffinityLine::Chemistry]);
        assert_eq!(a.group(), Some(ActionGroup::General));
        assert_eq!(a.together_kind(), Some(EventKind::AtInternetCafeTogether));
        assert_eq!(a.consumed(), None);
        let json = serde_json::json!({ "type": "internet_cafe_together" });
        assert_eq!(serde_json::to_value(&a).unwrap(), json);
        assert_eq!(serde_json::from_value::<UserAction>(json).unwrap(), a);
    }

    #[test]
    fn the_seven_sources_have_their_stored_names() {
        let all = [
            DecidedBy::Rule,
            DecidedBy::HabitRoll,
            DecidedBy::PeriodRoll,
            DecidedBy::TasteRoll,
            DecidedBy::GoodwillRoll,
            DecidedBy::Judge,
            DecidedBy::Default,
        ];
        assert_eq!(
            all.map(DecidedBy::as_str),
            [
                "rule",
                "habit_roll",
                "period_roll",
                "taste_roll",
                "goodwill_roll",
                "judge",
                "default"
            ]
        );
        let json = serde_json::to_value(DecidedBy::HabitRoll).unwrap();
        assert_eq!(json, "habit_roll");
        assert_eq!(
            serde_json::from_value::<DecidedBy>(json).unwrap(),
            DecidedBy::HabitRoll
        );
    }
}
