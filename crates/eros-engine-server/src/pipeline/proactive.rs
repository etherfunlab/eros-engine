// SPDX-License-Identifier: AGPL-3.0-only
//! A persona-initiated assistant message: the holiday and birthday greetings,
//! the caller-named openers, the life events and the ask-for-space choice. The
//! route (`routes::session_open`, `routes::session_events`) or the pipeline
//! (`pipeline::life_choice`) decides whether the persona speaks first; this
//! module generates and persists it. Modelled on
//! the image-edit text half: no PDE, no user row, no post-process. `greet`
//! answers once the message is stored; `greet_stream` sends it as the chat
//! stream's frames while it is generated.
//!
//! A greeting or opener is checked against its `since` cutoff and yields to
//! any message that landed at or after it. An event is written at the moment
//! its message is generated, its `ends_at` counted from that instant, and it
//! does not yield to user messages or openers; only an event under way for the
//! persona that it must wait for (a foreground waits for a foreground, a
//! background for any event), or one with the same key in the session, blocks
//! it. The event is a row of `engine.persona_events`, written with its message.
//!
//! Specs: docs/superpowers/specs/2026-09-26-user-locale-and-holiday-greeting-design.md §6,
//! docs/superpowers/specs/2026-10-03-open-occasions-design.md §5–§6,
//! docs/superpowers/specs/2026-10-15-life-events-v2-design.md §6,
//! docs/superpowers/specs/2026-10-19-life-events-shopping-gatherings-and-ask-for-space-design.md §3.2,
//! docs/superpowers/specs/2026-11-10-proactive-reply-streaming-design.md

use chrono::{DateTime, NaiveDate, Utc};
use eros_engine_core::events::{offline_kinds, EventKind, PersonaTraits, Slot};
use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::scope::{AffinityScope, MemoryScope};
use eros_engine_core::types::{
    ActionPlan, ActionType, DecisionInput, Event, ImageRef, LlmAudit, PromptTrait, ReplyStyle,
};
use eros_engine_llm::failure::AttemptFailure;
use eros_engine_llm::model_config::apply_output_regex;
use eros_engine_llm::openrouter::ChatMessage as WireMessage;
use eros_engine_llm::provider::bare_model_id;
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::chat::{ChatMessage, ChatRepo, ProactiveInsert};
use eros_engine_store::events::EventRecord;
use eros_engine_store::life_choices::{LifeChoiceKind, LifeChoiceRepo, SleepVariant};
use ulid::Ulid;
use uuid::Uuid;

use crate::error::AppError;
use crate::pipeline::event_script::{self, ScriptContext};
use crate::pipeline::handlers::{
    build_emotional_system_request, build_reply_request, load_effects, CHAT_TASK,
};
use crate::pipeline::stream::{
    build_delegated_image_marker, build_delegated_image_prompt_for, build_final_frame,
    build_image_request_frame, error_frame_fields_from_last, foreground_undress, hop_display,
    recent_scene, split_failures, split_failures_typed, state_for_picture, ulid_string,
    DelegatedImagePrompt, FrameActionType, ProtocolFrame, StreamErrorCode,
};
use crate::pipeline::{compute_signals_for_session, record_generation, GenerationRecord};
use crate::prompt::NowContext;
use crate::routes::companion_stream::ImageReplyParams;
use crate::state::AppState;

/// Speaking first is the engine's decision (spec §6.1), delivered as a stage
/// cue after the history. A `user` turn, so the request never ends on an
/// assistant message a provider would continue as prefill. Never persisted.
pub(crate) const OPEN_CUE: &str = "（对方刚打开和你的聊天，还没说话。）";
const FIRST_MEET_CUE: &str = "（你们还没聊过。对方刚打开和你的聊天，还没说话。）";
const RETURNING_SAME_DAY_CUE: &str = "（对方隔了不到一天又打开和你的聊天，还没说话。）";
pub(crate) const CHECK_IN_CUE: &str =
    "（你还记挂着对方上次聊到的事，想关心一下后来怎么样了。对方刚打开和你的聊天，还没说话。）";
const COLD_WAR_CUE: &str =
    "（你对对方的耐心被磨光了。你决定不再给对方好脸色，告诉对方你现在不想好好说话。）";

/// Why the persona speaks first. The holiday and the birthday are the
/// engine's own call; the other occasions are named by the caller and carry
/// its idempotency key.
pub(crate) enum Occasion {
    Holiday {
        local_date: NaiveDate,
        holidays: Vec<String>,
    },
    /// The persona's birthday on the persona clock (spec 2026-10-10 §5).
    Birthday {
        local_date: NaiveDate,
    },
    FirstMeet {
        open_key: String,
    },
    /// `gap_days`: whole days since the session's latest user row.
    Returning {
        open_key: String,
        gap_days: i64,
    },
    JustOpened {
        open_key: String,
    },
    /// She asks after what the user last talked about.
    CheckIn {
        open_key: String,
    },
    /// The next beat of a scripted event under way (spec
    /// 2026-12-29-event-scriptwriter-design.md §9): `text` is beat `beat` of
    /// `event_id`'s script.
    EventBeat {
        open_key: String,
        event_id: Uuid,
        beat: i16,
        text: String,
    },
    /// A life event the persona tells about (spec
    /// 2026-10-15-life-events-v2-design.md §9.1): the caller's key, the kind
    /// and its drawn length.
    Event {
        event_key: String,
        kind: EventKind,
        lasts: chrono::Duration,
        /// The background under way when it was drawn.
        background: Option<EventKind>,
        /// Her period was under way when it was drawn (spec
        /// 2026-11-24-period-cycle-design.md §7).
        on_period: bool,
        /// The message carries her picture, composed with these (spec
        /// 2026-10-26-event-message-image-design.md §3–§4).
        image: Option<ImageReplyParams>,
        /// What she wears (§3a), already validated.
        outfit: Option<String>,
    },
    /// What she says about a life choice (spec
    /// 2026-10-19-life-events-shopping-gatherings-and-ask-for-space-design.md
    /// §3.2; romantic kinds: spec
    /// 2026-10-30-give-needs-romantic-choices-and-answer-receipts-design.md §4.4;
    /// status kinds: spec 2026-11-23-affinity-50-design.md §7.2, §7.3).
    LifeChoice(LifeChoiceCue),
    /// A streak of the judge's lowest patience level just started a cold war
    /// (spec 2026-11-23-affinity-50-design.md §7.4): she tells the user she
    /// does not want to talk nicely now. A plain proactive row, no choice.
    ColdWar,
}

/// One thing she says about a life choice. The ask is written with its choice
/// row; every other cue is a plain proactive row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LifeChoiceCue {
    /// She asks. `variant` is what sets a `sleep_together` ask apart (spec
    /// 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-design.md
    /// §3). `anchor_seen` is the session's streak anchor the trigger judged
    /// by, which the write checks is still current. No kind she still asks
    /// carries a tier gap; only the retired `AskForSpace` stored one.
    Ask {
        kind: LifeChoiceKind,
        variant: Option<SleepVariant>,
        anchor_seen: Option<DateTime<Utc>>,
    },
    /// `travel_together` accepted: they are away together for `hours`.
    TravelAgreed { hours: i64 },
    /// `bathe_together` accepted, and it turned out a shower; a bath is
    /// `Answered`.
    ShowerAgreed,
    /// `body_wash_together` or `hot_tub_together` declined once the shower or
    /// the bath it steps up from is no longer under way; before that it is
    /// `Answered`.
    StepUpDeclinedLate,
    /// Her `unprotected` ask accepted: the user learns here that it is
    /// without protection, or, where her worlds have none
    /// (`no_contraception`), that it is rough (§4).
    UnprotectedAgreed { no_contraception: bool, rough: bool },
    /// Her `angry` ask answered (§5.5).
    AngryAnswered {
        accepted: bool,
        no_contraception: bool,
        rough: bool,
    },
    /// Any other answer: every kind but a retired `ask_for_space`, which is
    /// never answered.
    Answered {
        kind: LifeChoiceKind,
        accepted: bool,
        rough: bool,
    },
}

impl LifeChoiceCue {
    /// Whether she says it out of temper: her `angry` ask, and her reply to
    /// either answer.
    fn is_angry(self) -> bool {
        matches!(
            self,
            Self::Ask {
                variant: Some(SleepVariant::Angry),
                ..
            } | Self::AngryAnswered { .. }
        )
    }

    /// The stage cue: states a fact, carries no instruction.
    fn cue(self) -> String {
        match self {
            Self::Ask {
                kind: LifeChoiceKind::AskForSpace,
                ..
            } => unreachable!("a retired ask_for_space is never asked"),
            Self::Ask {
                variant: Some(SleepVariant::Angry),
                ..
            } => "（你心里憋着一股火，不想讲道理，只想和对方狠狠做一场，把火发泄出来。你直接开口，问对方来不来，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::SleepTogether,
                ..
            } => "（你们最近越来越亲密，你很想和对方更进一步。你决定主动开口，问对方愿不愿意和你上床，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::Propose,
                ..
            } => "（你越来越确定想和对方共度一生。你决定郑重地向对方求婚，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::BatheTogether,
                ..
            } => "（你们最近越来越亲密，你很想和对方一起洗个澡。你决定主动开口，问对方愿不愿意和你一起洗，希望对方给你一个答复。）".into(),
            // Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §6.
            Self::Ask {
                kind: LifeChoiceKind::BodyWashTogether,
                ..
            } => "（你们正一起淋浴。你想更进一步，用自己的身体帮对方打上泡沫、慢慢搓洗。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::HotTubTogether,
                ..
            } => "（你们正一起泡澡。你想换到按摩浴缸里，和对方一起泡在水流里。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::TravelTogether,
                ..
            } => "（你们最近相处得很舒服，你很想和对方一起出去走走。你决定主动开口，提议一起去旅行，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::Confess,
                ..
            } => "（你发现自己喜欢上对方了。你决定郑重地向对方告白，问对方愿不愿意和你在一起，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::PartnerUp,
                ..
            } => "（你越来越觉得对方是值得托付的人。你决定郑重地提出和对方结成伙伴，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::BreakUp,
                ..
            } => "（这段冷战让你心灰意冷。你决定郑重地向对方提出分手，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::FallAsleepTogether,
                ..
            } => "（你们最近越来越亲近，你很想今晚和对方睡在一起，只是躺在一起睡觉。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::EatTogether,
                ..
            } => "（你们最近相处得很舒服，你想和对方一起吃顿饭。你决定主动开口，约对方一起吃饭，希望对方给你一个答复。）".into(),
            Self::Ask {
                kind: LifeChoiceKind::FormalDinner,
                ..
            } => "（你们最近越来越亲密，你很想和对方好好吃一顿正式的大餐。你决定主动开口，约对方一起去，希望对方给你一个答复。）".into(),
            // Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
            // windsurf-five-life-events-served-model-and-card-v1-7-3-design.md
            // §10.2.
            Self::Ask {
                kind: LifeChoiceKind::BailOut,
                ..
            } => "（你刚才被警察拦下问话，结果被抓了。你联系对方，问对方愿不愿意来保释你，希望对方给你一个答复。）".into(),
            Self::TravelAgreed { hours } => format!(
                "（对方答应了和你一起去旅行，你们接下来要一起玩 {}。）",
                crate::prompt::span_text(chrono::Duration::hours(hours))
            ),
            Self::ShowerAgreed => {
                "（对方答应了和你一起洗澡，你们现在一起站在花洒下。）".into()
            }
            Self::StepUpDeclinedLate => "（对方没有答应。）".into(),
            // `rough`: she is ovulating when the answer lands (spec 2027-01-01-
            // her-cycle-period-asks-and-ovulation-day-design.md Part C).
            Self::UnprotectedAgreed {
                no_contraception: false,
                rough: false,
            } => "（对方答应了你的邀请，你们这次不戴套。）".into(),
            Self::UnprotectedAgreed {
                no_contraception: false,
                rough: true,
            } => "（对方答应了你的邀请，你们这次不戴套，想来得粗暴、激烈一点。）".into(),
            Self::UnprotectedAgreed {
                no_contraception: true,
                ..
            } => "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）".into(),
            Self::AngryAnswered {
                accepted: true,
                no_contraception: false,
                rough: false,
            } => "（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）".into(),
            Self::AngryAnswered {
                accepted: true,
                no_contraception: false,
                rough: true,
            } => "（对方答应了。你火气还没消，你们现在就上床，这次不戴套，想来得粗暴、激烈一点。）".into(),
            Self::AngryAnswered {
                accepted: true,
                no_contraception: true,
                rough: false,
            } => "（对方答应了。你火气还没消，你们现在就上床。）".into(),
            Self::AngryAnswered {
                accepted: true,
                no_contraception: true,
                rough: true,
            } => "（对方答应了。你火气还没消，你们现在就上床，想来得粗暴、激烈一点。）".into(),
            Self::AngryAnswered {
                accepted: false, ..
            } => "（对方没有答应，你的火气还没消。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::SleepTogether,
                accepted: true,
                rough: false,
            } => "（对方答应了你的邀请。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::SleepTogether,
                accepted: true,
                rough: true,
            } => "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::SleepTogether,
                accepted: false,
                ..
            } => "（对方拒绝了你的邀请，你有点失落。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::Propose,
                accepted: true,
                ..
            } => "（对方答应了你的求婚。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::Propose,
                accepted: false,
                ..
            } => "（对方拒绝了你的求婚，你心里很难受。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::BatheTogether,
                accepted: true,
                ..
            } => "（对方答应了和你一起洗澡，你们现在一起泡在浴缸里。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::BatheTogether,
                accepted: false,
                ..
            } => "（对方没有答应和你一起洗澡，你有点失落。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::BodyWashTogether,
                accepted: true,
                ..
            } => "（对方答应了，你现在用自己的身体帮对方打泡沫、搓洗。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::BodyWashTogether,
                accepted: false,
                ..
            } => "（对方没有答应，你们继续一起淋浴。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::HotTubTogether,
                accepted: true,
                ..
            } => "（对方答应了，你们现在一起泡在按摩浴缸的水流里。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::HotTubTogether,
                accepted: false,
                ..
            } => "（对方没有答应，你们继续一起泡澡。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::TravelTogether,
                accepted: true,
                ..
            } => unreachable!("an accepted trip is TravelAgreed"),
            Self::Answered {
                kind: LifeChoiceKind::TravelTogether,
                accepted: false,
                ..
            } => "（对方没有答应和你一起去旅行，你有点失落。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::Confess,
                accepted: true,
                ..
            } => "（对方答应了你的告白。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::Confess,
                accepted: false,
                ..
            } => "（对方拒绝了你的告白，你心里很难受。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::PartnerUp,
                accepted: true,
                ..
            } => "（对方答应了和你结成伙伴。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::PartnerUp,
                accepted: false,
                ..
            } => "（对方没有答应和你结成伙伴，你有点失落。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::BreakUp,
                accepted: true,
                ..
            } => "（对方同意了分手。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::BreakUp,
                accepted: false,
                ..
            } => "（对方不同意分手，你们还在冷战。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::FallAsleepTogether,
                accepted: true,
                ..
            } => "（对方答应了，你们现在一起躺下睡觉。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::FallAsleepTogether,
                accepted: false,
                ..
            } => "（对方拒绝了你的邀请，你有点失落。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::EatTogether,
                accepted: true,
                ..
            } => "（对方答应了和你一起吃饭，你们现在坐下来一起吃。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::EatTogether,
                accepted: false,
                ..
            } => "（对方没有答应和你一起吃饭，你有点失落。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::FormalDinner,
                accepted: true,
                ..
            } => "（对方答应了和你一起吃正式大餐，你们现在已经入座。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::FormalDinner,
                accepted: false,
                ..
            } => "（对方没有答应和你一起吃正式大餐，你有点失落。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::BailOut,
                accepted: true,
                ..
            } => "（对方答应保释你，你被放出来了。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::BailOut,
                accepted: false,
                ..
            } => "（对方没有保释你。你被带走了，要关上十二个小时，这段时间你联系不上对方。）".into(),
            Self::Answered {
                kind: LifeChoiceKind::AskForSpace,
                ..
            } => unreachable!("a retired ask_for_space is never answered"),
        }
    }
}

impl Occasion {
    /// Whether this message is one of the `erotic` tone's fixed moments
    /// (spec 2026-11-27-erotic-tone-design.md §4): the `sudden_desire`
    /// message, or her reply to an accepted `sleep_together` that is not
    /// `angry`, `bathe_together` (a bath that turned out a shower included),
    /// `body_wash_together` or `hot_tub_together` ask.
    fn erotic_moment(&self) -> bool {
        match self {
            Self::Event { kind, .. } => *kind == EventKind::SuddenDesire,
            Self::LifeChoice(cue) => match cue {
                LifeChoiceCue::ShowerAgreed | LifeChoiceCue::UnprotectedAgreed { .. } => true,
                LifeChoiceCue::Answered {
                    kind,
                    accepted: true,
                    ..
                } => *kind == LifeChoiceKind::SleepTogether || kind.is_bath(),
                _ => false,
            },
            _ => false,
        }
    }

    /// The row's `metadata.proactive`.
    fn name(&self) -> &'static str {
        match self {
            Self::Holiday { .. } => "holiday",
            Self::Birthday { .. } => "birthday",
            Self::FirstMeet { .. } => "first_meet",
            Self::Returning { .. } => "returning",
            Self::JustOpened { .. } => "just_opened",
            Self::CheckIn { .. } => "check_in",
            Self::EventBeat { .. } => "event_beat",
            Self::Event { .. } => "event",
            Self::LifeChoice(_) => "life_choice",
            Self::ColdWar => "cold_war",
        }
    }

    /// The stage cue: states a fact, carries no instruction. An event's wording
    /// follows the session's intimacy `rung`, the persona's `traits` and her
    /// `tip_personality`.
    fn cue(&self, rung: u8, traits: &PersonaTraits, tip_personality: Option<&str>) -> String {
        match self {
            Self::Holiday { .. } | Self::Birthday { .. } | Self::JustOpened { .. } => {
                OPEN_CUE.into()
            }
            Self::FirstMeet { .. } => FIRST_MEET_CUE.into(),
            Self::CheckIn { .. } => CHECK_IN_CUE.into(),
            Self::EventBeat { text, .. } => format!("（{text}）"),
            Self::Returning { gap_days: 0, .. } => RETURNING_SAME_DAY_CUE.into(),
            Self::Returning { gap_days, .. } => {
                format!("（对方隔了 {gap_days} 天又打开和你的聊天，还没说话。）")
            }
            Self::Event {
                kind,
                lasts,
                background,
                image,
                on_period,
                ..
            } => event_cue(
                *kind,
                *lasts,
                *background,
                rung,
                traits,
                tip_personality,
                image.is_some(),
                *on_period,
            ),
            Self::LifeChoice(cue) => cue.cue(),
            Self::ColdWar => COLD_WAR_CUE.into(),
        }
    }
}

/// The lowest intimacy rung at which she says she wants what she found: below
/// it she only notices it.
const FIND_WANT_MIN_RUNG: u8 = 2;

/// A shopping find's cue (spec 2026-10-19-life-events-shopping-gatherings-and-
/// ask-for-space-design.md §2.2): noticed in passing at rung 1; from rung 2
/// she wants it, and a persona with a `tip_personality` tells it in that
/// voice. `measure` and `noun` name the thing: 一个 / 包.
fn find_cue(measure: &str, noun: &str, rung: u8, tip_personality: Option<&str>) -> String {
    if rung < FIND_WANT_MIN_RUNG {
        return format!("（你在逛街，随手看到{measure}挺好看的{noun}。）");
    }
    let want = format!("你在逛街，看到{measure}特别喜欢的{noun}，很想要。");
    match tip_personality.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => format!("（{want}代入你「{p}」的打赏人格，把这份心动告诉对方。）"),
        None => format!("（{want}）"),
    }
}

/// The stage cue for a life event (spec 2026-10-15-life-events-v2-design.md
/// §3.4): states a fact, carries no instruction. A background's cue carries
/// its length. A kind that is never told (`events::is_told`) has no cue.
/// `picture`: the message carries her picture (spec 2026-10-26-event-message-
/// image-design.md §4), so a selfie's cue says she sent it.
/// What she wears in an event's message: the request's outfit, except on a
/// `strip`, where she has just taken it off (spec 2026-11-08-strip-and-world-
/// setting-design.md §3).
fn event_clothing(kind: EventKind, outfit: Option<&str>) -> Option<String> {
    match kind {
        EventKind::Strip => Some(crate::prompt::undressed_clothing(outfit)),
        _ => outfit.map(String::from),
    }
}

fn kind_cue(
    kind: EventKind,
    lasts: chrono::Duration,
    rung: u8,
    traits: &PersonaTraits,
    tip_personality: Option<&str>,
    picture: bool,
) -> String {
    carsick_cue(
        kind,
        traits,
        plain_kind_cue(kind, lasts, rung, traits, tip_personality, picture),
    )
}

/// `cue` with `你晕车了，有点难受。` before its closing bracket, for a
/// `carsick` persona on a bus, in a taxi or in a carriage (spec
/// 2026-12-09-card-v1-6-1-design.md §5.1); `cue` as it is for anyone else
/// and any other kind.
fn carsick_cue(kind: EventKind, traits: &PersonaTraits, cue: String) -> String {
    let on_wheels = matches!(
        kind,
        EventKind::OnABus | EventKind::OnATaxi | EventKind::OnACarriage
    );
    if !(traits.carsick && on_wheels) {
        return cue;
    }
    format!("{}你晕车了，有点难受。）", cue.trim_end_matches('）'))
}

/// [`kind_cue`] before the carsick sentence.
fn plain_kind_cue(
    kind: EventKind,
    lasts: chrono::Duration,
    rung: u8,
    traits: &PersonaTraits,
    tip_personality: Option<&str>,
    picture: bool,
) -> String {
    use EventKind::*;
    let span = crate::prompt::span_text(lasts);
    match kind {
        PoliceEncounter => "（你刚在外面被警察拦下来问话。）".into(),
        AnimalEncounter => "（你刚在路上遇到了一只小动物。）".into(),
        HitStranger => "（你刚动手打了一个路人。）".into(),
        HitSuperior => "（你刚动手打了上级。）".into(),
        HitClient => "（你刚动手打了一个客户。）".into(),
        SuddenDesire => "（你突然很想要。）".into(),
        Showering => "（你准备去洗澡了。）".into(),
        Bathing => "（你正在泡澡。）".into(),
        OnTheWay => "（你正在赶路。）".into(),
        PeriodScare => "（按日子月经这两天就该来了，身体却一点动静都没有，你心里有点慌。）".into(),
        PregnancyScare => "（你刚验了孕，验出两条杠，整个人都懵了。）".into(),
        GotBumped => "（你刚走在路上，被擦撞了一下。）".into(),
        WantQuarrel => "（你现在心里憋着火，很想跟对方吵一架。）".into(),
        WantQuarrelStranger => "（你刚在外面被一个路人惹到了，很想跟那人吵一架。）".into(),
        WantQuarrelSuperior => "（你现在对上级憋着火，很想跟上级吵一架。）".into(),
        WantQuarrelClient => "（你现在对一个客户憋着火，很想跟那个客户吵一架。）".into(),
        ScoldedByStranger => "（你刚在外面被一个路人骂了一顿。）".into(),
        ScoldedBySuperior => "（你刚被上级骂了一顿。）".into(),
        ScoldedByClient => "（你刚被一个客户骂了一顿。）".into(),
        SawBag => find_cue("一个", "包", rung, tip_personality),
        SawClothes => find_cue("一件", "衣服", rung, tip_personality),
        AdmiringScenery => "（你正在看眼前的风景，看得有点出神。）".into(),
        AdmiringArt => "（你正在看展，眼前有一件作品让你停了下来。）".into(),
        TakingSelfie if picture => "（你刚拍了一张自拍，发给了对方。）".into(),
        Strip if picture => "（你刚脱掉衣服拍了一张，发给了对方。）".into(),
        Strip => "（你刚脱了衣服，想让对方看看。）".into(),
        TakingSelfie => "（你刚拍了一张自拍，想发给对方看看。）".into(),
        OnTheRoad => "（你正在路上，这一趟要走好几个小时。）".into(),
        WatchingShow => "（你正在看一场演出。）".into(),
        BirdEncounter => "（你刚看到一只鸟停在不远处。）".into(),
        ExWantsBack => "（你的前任刚来找你，说想复合。）".into(),
        WantToQuitJob => "（你刚冒出想辞职的念头。）".into(),
        PonderingLife => "（你刚一个人发呆，在想人生的事。）".into(),
        Streaking => "（你刚一时兴起，脱光了跑了一圈。）".into(),
        WantToSeeSea => "（你现在很想去看海。）".into(),
        WantHotSpring => "（你现在很想去泡温泉。）".into(),
        WantSauna => "（你现在很想去洗桑拿。）".into(),
        GotLost => "（你刚迷了路，找不到要去的地方。）".into(),
        Drinking => "（你正在喝酒。）".into(),
        Smoking => "（你正在抽烟。）".into(),
        SmokingWeed => "（你正在抽大麻。）".into(),
        JustHaveSex => "（你刚和人做完爱。）".into(),
        Masturbating => "（你正在自慰。）".into(),
        MissedRide => "（你刚没赶上车。）".into(),
        OnABoat => "（你正在坐船。）".into(),
        OnACruise => "（你正在游轮上。）".into(),
        OnABus => "（你正在坐大巴。）".into(),
        OnATrain => "（你正在坐火车。）".into(),
        OnAPlane => "（你正在飞机上。）".into(),
        Driving => "（你正在开车。）".into(),
        OnATaxi => "（你正在出租车上。）".into(),
        OnACarriage => "（你正在马车上。）".into(),
        UsingToilet => "（你正在上厕所。）".into(),
        Raining => "（外面下雨了。）".into(),
        Thundering => "（外面打雷了。）".into(),
        DoingMakeup => "（你正在化妆。）".into(),
        ChangingClothes => "（你正在换衣服。）".into(),
        FlashOfInspiration => "（你突然灵光一闪，有了个点子。）".into(),
        Creating => "（你正在创作。）".into(),
        WatchingTv => "（你正在看电视。）".into(),
        ListeningToRadio => "（你正在听广播。）".into(),
        ReadingNewspaper => "（你正在看报纸。）".into(),
        WantToPlayWater => "（你现在很想去玩水。）".into(),
        WantToSwim => "（你现在很想去游泳。）".into(),
        Snowing => "（外面下雪了。）".into(),
        WantToGoOut => "（你现在很想出门走走。）".into(),
        WantToGoHome => "（你现在很想回家。）".into(),
        TempWork => "（你刚临时接到一份工作，得马上去处理。）".into(),
        ExMessage => "（你的前任刚给你发来消息。）".into(),
        GotHitByStranger => "（你刚被一个路人打了。）".into(),
        GotHitBySuperior => "（你刚被上级打了。）".into(),
        GotHitByClient => "（你刚被一个客户打了。）".into(),
        Breakup => "（你刚和交往的人分手了。）".into(),
        WorkingOut => "（你正在健身。）".into(),
        Reading => "（你正在看书。）".into(),
        Gaming => "（你正在打游戏。）".into(),
        Unwell => "（你现在有点不舒服。）".into(),
        Irritable => "（你现在心里很烦躁。）".into(),
        Busy => "（你接下来要忙一阵，这段时间顾不上看手机。）".into(),
        InBattle => "（你接下来要去打一场硬仗，一段时间顾不上手机。）".into(),
        // Told only by a persona who goes dark, and only from rung 2
        // (`events::is_told`); anyone else is simply out and keeps replying.
        OutShopping if traits.female => "（你接下来要出门逛街，这段时间顾不上看手机。）".into(),
        OutShopping => "（你正在外面逛街。）".into(),
        AwayFromPhone
        | Napping
        | BrosGathering
        | SisGathering
        | HavingSex
        | TakingSpace
        | FellOut
        | TakenAway
        | TravelingTogether
        | BathingTogether
        | OnADate
        | ShoweringTogether
        | BodyWashingTogether
        | HotTubTogether
        | SaunaTogether
        | UsingToiletTogether
        | SmokingTogether
        | AsleepTogether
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
        | DiscoTogether
        | RockClimbingTogether
        | EatingMushroomsTogether
        | SunbathingTogether
        | HouseViewingTogether
        | EatingHotpotTogether
        | EatingTogether
        | DrinkingMilkTeaTogether
        | CookingTogether
        | FormalDinnerTogether
        | OnHighSpeedRailTogether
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
        | CustomTogether => {
            unreachable!("{kind:?} is never told")
        }
        Sick => format!("（你生病了，大概要 {span}才会好。）"),
        Period => "（你的月经来了。）".into(),
        Hospitalized => format!("（你刚住进医院，大概要住 {span}。）"),
        PostSurgery => format!("（你刚做完一场手术，大概要恢复 {span}。）"),
        BusinessTrip => format!("（你刚出发去外地出差，要待 {span}。）"),
        ShortTrip => format!("（你刚出发去短途旅行，要玩 {span}。）"),
        LongTrip => format!("（你刚出发去长途旅行，要去 {span}。）"),
        HometownVisit => format!("（你刚动身回老家，要待 {span}。）"),
    }
}

/// How a foreground event's cue opens during a background (spec
/// 2026-10-15-life-events-v2-design.md §3.4) or, for `Period`, during her
/// period, or over a middle-ground event that has stepped back behind it
/// (spec 2027-01-02-middle-ground-events-and-four-draw-changes-design.md
/// §5.6); `None` for any other foreground kind.
fn background_state(kind: EventKind) -> Option<&'static str> {
    use EventKind::*;
    Some(match kind {
        Sick => "你正在生病",
        Period => "你正在经期",
        Hospitalized => "你正在住院",
        PostSurgery => "你刚做完手术，还在恢复",
        BusinessTrip => "你正在外地出差",
        ShortTrip => "你正在短途旅行",
        LongTrip => "你正在长途旅行",
        HometownVisit => "你正在老家",
        TempWork => "你临时接到一份工作，正在处理",
        WatchingShow => "你正在看一场演出",
        WantToGoOut => "你正想出门走走",
        WantToGoHome => "你正想回家",
        Breakup => "你刚和交往的人分手了",
        _ => return None,
    })
}

/// What an incident's cue adds after its own sentence (spec 2026-12-12-
/// worlds-into-premises-eight-premises-card-v1-7-2-and-event-cue-absence-
/// design.md §7; #693): that the user was not there and does not know, and,
/// for most, that she picks up her phone to tell them. Without it the model
/// reads the stage direction as a scene the two of them share. `None` for
/// every other kind.
fn absence(kind: EventKind) -> Option<&'static str> {
    use EventKind::*;
    match kind {
        HitStranger | HitSuperior | HitClient | GotHitByStranger | GotHitBySuperior
        | GotHitByClient | ScoldedByStranger | ScoldedBySuperior | ScoldedByClient | GotBumped
        | PoliceEncounter | ExWantsBack | JustHaveSex | AnimalEncounter | BirdEncounter
        | GotLost | MissedRide | TempWork | ExMessage | Breakup | PregnancyScare | PeriodScare
        | Streaking => Some("对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。"),
        WantQuarrelStranger | WantQuarrelSuperior | WantQuarrelClient => {
            Some("对方当时不在场，还不知道这件事。")
        }
        _ => None,
    }
}

/// The kind's cue, with [`absence`] before its closing bracket unless the
/// two travel together, opened with the background's state when one is
/// under way, then with her period when `on_period` (spec 2026-11-24-period-cycle-
/// design.md §7): 「（你正在外地出差。你正在经期。你刚在路上遇到了一只小动物。…）」.
#[allow(clippy::too_many_arguments)]
fn event_cue(
    kind: EventKind,
    lasts: chrono::Duration,
    background: Option<EventKind>,
    rung: u8,
    traits: &PersonaTraits,
    tip_personality: Option<&str>,
    picture: bool,
    on_period: bool,
) -> String {
    if background == Some(EventKind::TravelingTogether) {
        match kind {
            EventKind::GotLost => return "（你们一起出来玩，刚迷了路。）".into(),
            EventKind::MissedRide => return "（你们一起出来玩，刚没赶上车。）".into(),
            EventKind::OnABoat => return "（你们一起出来玩，正在坐船。）".into(),
            EventKind::OnACruise => return "（你们一起出来玩，正在游轮上。）".into(),
            EventKind::OnABus => {
                return carsick_cue(kind, traits, "（你们一起出来玩，正在坐大巴。）".into())
            }
            EventKind::OnATrain => return "（你们一起出来玩，正在坐火车。）".into(),
            EventKind::OnAPlane => return "（你们一起出来玩，正在飞机上。）".into(),
            EventKind::Driving => return "（你们一起出来玩，正开车在路上。）".into(),
            EventKind::OnATaxi => {
                return carsick_cue(kind, traits, "（你们一起出来玩，正在出租车上。）".into())
            }
            EventKind::OnACarriage => {
                return carsick_cue(kind, traits, "（你们一起出来玩，正在马车上。）".into())
            }
            EventKind::Raining => return "（你们一起出来玩，外面下雨了。）".into(),
            EventKind::Snowing => return "（你们一起出来玩，外面下雪了。）".into(),
            EventKind::Thundering => return "（你们一起出来玩，外面打雷了。）".into(),
            EventKind::DoingMakeup => return "（你们一起出来玩，正在化妆。）".into(),
            EventKind::ChangingClothes => return "（你们一起出来玩，正在换衣服。）".into(),
            EventKind::FlashOfInspiration => {
                return "（你们一起出来玩，你突然灵光一闪，有了个点子。）".into()
            }
            EventKind::Creating => return "（你们一起出来玩，你正在创作。）".into(),
            _ => {}
        }
    }
    let mut cue = kind_cue(kind, lasts, rung, traits, tip_personality, picture);
    if let Some(sentences) =
        absence(kind).filter(|_| background != Some(EventKind::TravelingTogether))
    {
        cue = format!("{}{sentences}）", cue.trim_end_matches('）'));
    }
    let opening: Vec<&str> = [
        background.and_then(background_state),
        background_state(EventKind::Period).filter(|_| on_period),
    ]
    .into_iter()
    .flatten()
    .collect();
    if opening.is_empty() {
        return cue;
    }
    format!(
        "（{}。{}）",
        opening.join("。"),
        cue.trim_start_matches('（').trim_end_matches('）')
    )
}

/// One proactive message to generate. `metadata` arrives holding the caller's
/// audit copy of the request (the raw locale); `greet` adds the rest.
pub(crate) struct Greeting {
    pub session_id: Uuid,
    pub user_id: Uuid,
    pub instance_id: Uuid,
    pub persona: CompanionPersona,
    pub now: NowContext,
    pub occasion: Occasion,
    /// The memory-recall query: the holiday names, `生日` for a birthday, or
    /// the latest user row.
    pub recall_query: String,
    /// The cutoff `greet`'s insert re-checks atomically: no message other
    /// than a dated greeting may have landed at or after it. The local
    /// midnight for a holiday (user clock) or a birthday (persona clock); the
    /// request's start for an opener. An event does not read it: it is
    /// written at the instant its message is generated.
    pub since: DateTime<Utc>,
    pub tier: Option<String>,
    pub prompt_traits: Vec<PromptTrait>,
    pub memory_scope: MemoryScope,
    pub affinity_scope: AffinityScope,
    pub audit: Option<LlmAudit>,
    pub metadata: serde_json::Map<String, serde_json::Value>,
    /// The id a streamed message is stored under, when the caller has
    /// already told the client (`/events`); `greet_stream` mints one
    /// otherwise, and `greet` always does.
    pub message_id: Option<Uuid>,
    /// Her message carries her picture, composed with these, for an occasion
    /// that does not carry one itself.
    pub image: Option<ImageReplyParams>,
    /// The event the answer she speaks about just placed. Its script is
    /// written once her words are stored (spec 2026-12-29-event-scriptwriter-
    /// design.md §6).
    pub placed: Option<EventRecord>,
}

impl Greeting {
    /// The kind of `placed` when it is one of `Slot::Together`, whose stored
    /// row no reader of the foreground sees: her words and her picture count
    /// it as starting (spec 2026-12-28-together-events-as-a-cooldown-
    /// design.md §6).
    fn starts_together(&self) -> Option<EventKind> {
        self.placed
            .as_ref()
            .map(|e| e.kind)
            .filter(|kind| kind.slot() == Slot::Together)
    }
}

/// The request for her message, ready to send.
struct Prepared {
    chat_req: eros_engine_llm::openrouter::ChatRequest,
    plan: ActionPlan,
    injected_tags: Vec<String>,
    /// The message's tone, stored as the row's `metadata.tone`: `Emotional`
    /// on a listed event's message, `Erotic` on a fixed moment that won its
    /// roll, `Default` on one that lost it and has no tone of its own; `None`
    /// when no roll was made.
    tone: Option<eros_engine_core::tone::Tone>,
    /// The pair's chemistry after decay, as the prompt read it: what her
    /// picture's swimsuit follows (spec 2026-11-27-swim-outfit-ladder-and-
    /// fish-together-design.md §4).
    chemistry: f64,
    /// What the scene state holds at the request's moment, as the prompt read
    /// it: what her picture reads too (spec 2026-12-04-turn-facts-and-scene-
    /// state-design.md §6.3).
    before: eros_engine_store::scene_state::SceneBefore,
    /// The place carried from before, as the prompt read it (`刚才所在`): what
    /// her picture's `[刚才所在]` says (spec 2026-12-04-turn-facts-and-scene-
    /// state-design.md §4.6).
    last_scene: Option<String>,
}

/// What `store` wrote. `row` is `None` when the insert yielded: for a
/// greeting or opener, to a message that landed first or a concurrent call
/// for the same local date or `open_key`; for an event, to another event
/// under way for the persona or a concurrent call with the same `event_key`;
/// for the ask, to a pending choice the session already held; for her reply
/// to an answer or the cold-war message, to a message that landed first.
struct Stored {
    row: Option<ChatMessage>,
    /// Her picture's composed prompt and aspect ratio, on a message that
    /// carries one.
    picture: Option<(String, Option<String>)>,
}

/// Prompt assembly, up to the cue.
async fn prepare(state: &AppState, g: &Greeting) -> Result<Prepared, AppError> {
    let mut affinity = AffinityRepo { pool: &state.pool }
        .load_or_create(g.session_id, g.user_id, g.instance_id)
        .await?;
    affinity.apply_time_decay();
    affinity.refresh_endpoints(&state.config.affinity_tuning);
    let rung = affinity.intimacy_rung();
    let chemistry = affinity.chemistry_score();
    let traits = crate::prompt::persona_traits(&g.persona);
    let signals = compute_signals_for_session(&state.pool, g.session_id, &affinity, None).await?;

    // Prompt assembly only. The event's content is the memory-recall query;
    // the nil driving id makes history fall back to newest-N.
    let input = DecisionInput {
        event: Event::UserMessage {
            content: g.recall_query.clone(),
            message_id: Uuid::nil(),
            prompt_traits: g.prompt_traits.clone(),
            audit: g.audit.clone(),
            tier: g.tier.clone(),
            memory_scope: g.memory_scope,
            affinity_scope: g.affinity_scope,
            quote: None,
            action: None,
            outfit: None,
            fkk: false,
        },
        affinity,
        persona: g.persona.clone(),
        signals,
    };
    let plan = ActionPlan {
        action_type: ActionType::ReplyText,
        reply_style: ReplyStyle::Neutral,
        affinity_deltas: Default::default(),
        energy_cost: 0.0,
        context_hints: vec![],
        reply_mode: None,
        nudges: Default::default(),
        // An event's outfit, as a chat turn's named outfit: in the reply
        // prompt and, with a picture, the composer's `[此刻穿着]`.
        clothing: match &g.occasion {
            Occasion::Event { kind, outfit, .. } => event_clothing(*kind, outfit.as_deref()),
            _ => None,
        },
        image_caption: None,
        image_ref: ImageRef::Previous,
        aspect_ratio: None,
        action_response: None,
        refusal_free: false,
    };
    let repo = eros_engine_store::events::EventRepo { pool: &state.pool };
    let current = repo
        .current(g.instance_id, None, g.now.now, traits.cycle_health())
        .await?;
    // Only a stretch that took this persona offline left something unsaid.
    let offline = repo
        .unexplained_offline(
            g.session_id,
            g.instance_id,
            g.now.now,
            &offline_kinds(&traits),
        )
        .await?;
    // A separation this session agreed to is marked at its return whether or
    // not the user wrote during it; it speaks for its event in place of the
    // standard entry.
    let separation = repo
        .unreturned_separation(g.session_id, g.instance_id, g.now.now)
        .await?;
    let scare = repo
        .unresolved_scare(g.session_id, g.instance_id, g.now.now)
        .await?;
    // The date this session is just back from, until her first line after it.
    let date_back = eros_engine_store::activity::ActivityRepo { pool: &state.pool }
        .returned_from(g.session_id, g.now.now)
        .await?;
    // The facts the reply renders (spec 2026-12-04-turn-facts-and-scene-state-
    // design.md §4.6): what the scene state held at the request's moment, the
    // stored events with the together action the answer placed starting (spec
    // 2026-12-28-together-events-as-a-cooldown-design.md §6), not the event
    // the message starts, which only her picture counts, and how far the
    // stored foreground undresses her (spec 2026-12-05-fkk-and-thrill-moves-
    // design.md §6). The picture's own facts are built in `store`.
    let before = crate::pipeline::scene::before(state, g.instance_id, None, g.now.now).await;
    // The pair as what the user starts reads it words and undresses the
    // event under way (spec 2026-12-05-sauna-ladder-and-ask-wear-fkk-
    // design.md §5); the `erotic` gate below reads the scope alone.
    let compatible =
        eros_engine_core::scope::pair_read(g.affinity_scope, input.affinity.chemistry_score())
            .compatible;
    // What the scripts of the events under way have told so far (spec
    // 2026-12-29-event-scriptwriter-design.md §8).
    let scripts = event_script::under_way(state, &current, current.at)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(session_id = %g.session_id, error = %e, "proactive: event scripts read failed");
            Vec::new()
        });
    let mut facts = crate::pipeline::turn::TurnFacts {
        before: before.clone(),
        under_way: crate::prompt::events_reply_text(
            &current,
            g.starts_together().map(|kind| (kind, None, None)),
            compatible,
            crate::prompt::music_taste(&g.persona),
        ),
        scripts: crate::prompt::script_lines(&current, &scripts),
        just_now: crate::prompt::just_now_text(
            offline.as_ref(),
            separation.as_ref(),
            scare.as_ref(),
            date_back.as_ref(),
        ),
        date: None,
        // In a world without clothes her reply says she wears nothing, and
        // no `fkk` undresses her (spec 2026-12-09-unclothed-world-battle-
        // maidens-and-four-wear-styles-design.md §2.2, §2.4).
        engine_clothing: crate::prompt::world_clothing(&g.persona),
        undress: foreground_undress(
            &current,
            compatible,
            crate::prompt::persona_traits(&g.persona).decorum,
        )
        .filter(|_| crate::prompt::world_clothing(&g.persona).is_none()),
        torn: crate::pipeline::turn::torn_in_fight(
            traits.setting,
            current.foreground.as_ref().map(|e| e.kind),
        ),
        ..Default::default()
    };
    // Her own messages neither ask the director nor the secretary: while the
    // director is on they carry the stored place inside the window (spec
    // 2026-12-03-scene-director-and-secretary-design.md §8; spec
    // 2026-12-04-turn-facts-and-scene-state-design.md §6.4).
    if state.model_config.scene_director_enabled() {
        facts.last_scene = facts.carried_place().map(str::to_string);
    }
    // A listed event kind speaks in the `emotional` tone while the
    // deployment has the tone on (spec
    // 2026-11-12-emotional-event-messages-design.md §3): the system prompt
    // alone, and the cue below as the one user message. So do her `angry` ask
    // and her replies to its answer (spec 2026-12-29-angry-sex-unprotected-
    // ask-and-two-together-actions-design.md §5.5).
    let emotional = state.model_config.tone_emotional_probability() > 0.0
        && match &g.occasion {
            Occasion::Event { kind, .. } => kind.speaks_emotionally(),
            Occasion::LifeChoice(cue) => cue.is_angry(),
            _ => false,
        };
    // At a fixed moment one roll against `tones.erotic` comes first (spec
    // 2026-11-27-erotic-tone-design.md §4): won, the message is `erotic`;
    // lost, or a common condition failing, it is what it is today.
    let erotic_p = g
        .occasion
        .erotic_moment()
        .then(|| {
            eros_engine_core::tone::fixed_erotic_probability(&eros_engine_core::tone::EroticGate {
                key: state.model_config.tone_erotic_probability(),
                compatible: eros_engine_core::scope::romance_compatible(g.affinity_scope),
                cold_war: input.affinity.relationship.cold_war(),
                is_virgin: traits.is_virgin,
                chem_tier: input.affinity.chem_tier(),
            })
        })
        .flatten();
    let erotic = erotic_p.is_some_and(|p| eros_engine_core::tone::won(p, rand::random()));
    let (mut chat_req, injected_tags) = if erotic || emotional {
        build_emotional_system_request(
            state,
            &input,
            &plan,
            g.user_id,
            g.instance_id,
            &g.now,
            &facts,
            if erotic {
                eros_engine_core::tone::Tone::Erotic
            } else {
                eros_engine_core::tone::Tone::Emotional
            },
        )
        .await?
    } else {
        build_reply_request(
            state,
            &input,
            &plan,
            g.session_id,
            g.user_id,
            g.instance_id,
            Uuid::nil(),
            &g.now,
            false,
            &facts,
        )
        .await?
    };
    chat_req.messages.push(WireMessage {
        role: "user".into(),
        content: g
            .occasion
            .cue(rung, &traits, g.persona.genome.tip_personality.as_deref()),
    });

    // The final tone of a message for which a roll was made; a lost
    // `erotic` roll on a message with no tone of its own is `default`.
    let tone = if erotic {
        Some(eros_engine_core::tone::Tone::Erotic)
    } else if emotional {
        Some(eros_engine_core::tone::Tone::Emotional)
    } else {
        erotic_p.map(|_| eros_engine_core::tone::Tone::Default)
    };
    // The body rules that name tones read an untoned message as `default`.
    chat_req.tone = Some(tone.unwrap_or_default().as_str().into());

    Ok(Prepared {
        chat_req,
        plan,
        injected_tags,
        tone,
        chemistry,
        before,
        last_scene: facts.last_scene,
    })
}

/// Her picture, composed from what she just said (spec 2026-10-26-event-
/// message-image-design.md §4): the recent scene ends with her message, and
/// no user message asked for it. `starting` is the event her message starts,
/// not stored yet, or the together action the answer placed, which counts as
/// live; the stored events are read at the request's moment. Fail-open, as on
/// a chat turn: a failed composition is the generic portrait, with no
/// `compose_model`.
async fn her_picture(
    state: &AppState,
    g: &Greeting,
    prep: &Prepared,
    content: &str,
    starting: Option<EventKind>,
    image: &ImageReplyParams,
) -> DelegatedImagePrompt {
    let effects = load_effects(&state.pool, g.session_id, None)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(session_id = %g.session_id, "proactive message: lingering effects read failed: {e}");
            Vec::new()
        });
    let body_state = crate::prompt::body_state(&effects);
    let earlier = recent_scene(
        &ChatRepo { pool: &state.pool },
        g.session_id,
        eros_engine_core::scope::pair_read(g.affinity_scope, prep.chemistry).compatible,
    )
    .await;
    let her_line = format!("AI: {content}");
    let scene = if earlier.is_empty() {
        her_line
    } else {
        format!("{earlier}\n{her_line}")
    };
    // The events at the instant the reply prompt read them, with `starting`.
    // What she wears in the water or naked reads the request's scopes and
    // the chemistry her message was written with (spec 2026-11-26-more-
    // together-actions-bath-outfit-chemistry-drop-and-custom-together-
    // design.md §5; spec 2026-11-27-swim-outfit-ladder-and-fish-together-
    // design.md §4).
    let shown = state_for_picture(
        &state.pool,
        g.instance_id,
        None,
        g.now.now,
        starting,
        crate::prompt::persona_traits(&g.persona).cycle_health(),
        crate::prompt::WaterWear::of(
            &g.persona,
            eros_engine_core::scope::pair_read(g.affinity_scope, prep.chemistry),
        ),
    )
    .await;
    // In a world without clothes she wears nothing (spec 2026-12-09-
    // unclothed-world-battle-maidens-and-four-wear-styles-design.md §2.2).
    let shown = match crate::prompt::world_clothing(&g.persona) {
        Some(_) => shown.clothes_free(),
        None => shown,
    };
    build_delegated_image_prompt_for(
        state,
        &g.persona,
        &prep.plan,
        Some(image),
        &scene,
        g.user_id,
        g.session_id,
        None,
        "event",
        // No user message asked for it: the steward counts back from
        // the request's moment (spec 2026-11-28-wardrobe-steward-
        // design.md §5.3). The place her text carries is her picture's
        // `[刚才所在]` (spec 2026-12-04-turn-facts-and-scene-state-
        // design.md §4.6).
        &crate::pipeline::turn::TurnFacts {
            now: g.now.clone(),
            before: prep.before.clone(),
            last_scene: prep.last_scene.clone(),
            starts_together: starting
                .is_some_and(|kind| kind.slot() == eros_engine_core::events::Slot::Together),
            doing: shown.state,
            engine_clothing: shown.clothing_override,
            inherited: shown.wear,
            undress: shown.undress,
            torn: crate::pipeline::turn::torn_in_fight(
                crate::prompt::persona_traits(&g.persona).setting,
                shown.foreground,
            ),
            body_state,
            ..Default::default()
        },
    )
    .await
}

/// Persist `content` as her message under `id`, with everything that goes
/// with it: her picture, an event's row, the ask's choice row. An
/// event is stamped with one instant taken here, after generation: its
/// message's `sent_at`, its `started_at` and the start of its `ends_at` span.
/// Once her message is stored, the writer of the script of the event it tells
/// or answers for starts, detached (spec 2026-12-29-event-scriptwriter-
/// design.md §6).
async fn store(
    state: &AppState,
    g: Greeting,
    prep: &Prepared,
    id: Uuid,
    content: &str,
    generation_id: Option<String>,
    failures: &[AttemptFailure],
) -> Result<Stored, AppError> {
    let (llm_attempts, gateway_errors) = split_failures(failures);
    let shot = match (&g.occasion, &g.image) {
        (
            Occasion::Event {
                kind,
                image: Some(image),
                ..
            },
            _,
        ) => Some(her_picture(state, &g, prep, content, Some(*kind), image).await),
        // The together action the answer placed counts as starting; any other
        // event of an answer is read from its row. A failed composition sends
        // her words without a picture (spec 2026-12-22-life-choices-2-0-
        // design.md §10). What the attempt wrote stays: the composer's
        // `chat_images_events` row (`exhausted`, with its failed attempts),
        // which no message points at; the answered calls in `llm_generations`
        // (the composer's unusable replies, and the wardrobe steward's when it
        // was asked); and the outfit the picture would have shown, on her scene
        // state, when it is one to keep (`build_delegated_image_prompt_for`).
        (_, Some(image)) => {
            Some(her_picture(state, &g, prep, content, g.starts_together(), image).await)
                .filter(|img| img.compose_model.is_some())
        }
        _ => None,
    };
    let mut picture = None;
    let mut metadata = g.metadata;
    if let Some(img) = shot {
        metadata.insert(
            "image".into(),
            build_delegated_image_marker(
                &img.subject,
                img.caption.as_deref(),
                img.aspect_ratio.as_deref(),
                img.compose_variant.as_deref(),
                img.compose_model.as_deref(),
                img.compose_generation_id.as_deref(),
                img.compose_event_id,
                ImageRef::Face,
                None,
            ),
        );
        picture = Some((img.composed_prompt, img.aspect_ratio));
    }

    // An event is written when its message is, not when the request began.
    let event_at = Utc::now();
    metadata.insert("proactive".into(), g.occasion.name().into());
    match &g.occasion {
        Occasion::Holiday {
            local_date,
            holidays,
        } => {
            metadata.insert("local_date".into(), local_date.to_string().into());
            metadata.insert("holidays".into(), serde_json::json!(holidays));
        }
        Occasion::Birthday { local_date } => {
            metadata.insert("local_date".into(), local_date.to_string().into());
        }
        Occasion::Returning { open_key, gap_days } => {
            metadata.insert("open_key".into(), open_key.as_str().into());
            metadata.insert("gap_days".into(), (*gap_days).into());
        }
        Occasion::FirstMeet { open_key }
        | Occasion::JustOpened { open_key }
        | Occasion::CheckIn { open_key }
        | Occasion::EventBeat { open_key, .. } => {
            metadata.insert("open_key".into(), open_key.as_str().into());
        }
        Occasion::Event { outfit, .. } => {
            if let Some(o) = outfit {
                metadata.insert("outfit".into(), o.as_str().into());
            }
        }
        Occasion::LifeChoice(_) | Occasion::ColdWar => {}
    }
    metadata.insert(
        "prompt_traits".into(),
        serde_json::json!(prep.injected_tags),
    );
    if let Some(t) = prep.tone {
        metadata.insert("tone".into(), t.as_str().into());
    }
    metadata.insert(
        "memory_scope".into(),
        serde_json::to_value(g.memory_scope).expect("MemoryScope serializes"),
    );
    metadata.insert(
        "affinity_scope".into(),
        serde_json::to_value(g.affinity_scope).expect("AffinityScope serializes"),
    );
    if let Some(t) = g.tier {
        metadata.insert("tier".into(), t.into());
    }

    let chat_repo = ChatRepo { pool: &state.pool };
    let row = ProactiveInsert {
        id,
        content: content.to_string(),
        generation_id,
        metadata: serde_json::Value::Object(metadata),
        llm_attempts,
        gateway_errors,
    };
    let mut started = g.placed;
    let written = match &g.occasion {
        Occasion::Holiday { .. } | Occasion::Birthday { .. } => {
            chat_repo
                .insert_proactive_message(g.session_id, g.since, &row)
                .await?
        }
        Occasion::FirstMeet { .. }
        | Occasion::Returning { .. }
        | Occasion::JustOpened { .. }
        | Occasion::CheckIn { .. } => {
            chat_repo
                .insert_open_message(g.session_id, g.since, &row)
                .await?
        }
        Occasion::EventBeat { event_id, beat, .. } => {
            chat_repo
                .insert_beat_message(g.session_id, g.since, &row, *event_id, *beat)
                .await?
        }
        Occasion::Event {
            event_key,
            kind,
            lasts,
            ..
        } => eros_engine_store::events::EventRepo { pool: &state.pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id: g.instance_id,
                    session_id: g.session_id,
                    event_key,
                    kind: *kind,
                    started_at: event_at,
                    ends_at: event_at + *lasts,
                },
                Some(&row),
            )
            .await?
            .and_then(|i| {
                started = Some(i.event);
                i.message
            }),
        // The ask lands with its choice row, in one transaction; a pending
        // choice already in the instance (a concurrent ask won) or a streak
        // anchor that moved since the trigger read it leaves nothing.
        Occasion::LifeChoice(LifeChoiceCue::Ask {
            kind,
            variant,
            anchor_seen,
        }) => {
            let asked = LifeChoiceRepo { pool: &state.pool }
                .insert_ask_as(g.session_id, *kind, *variant, None, *anchor_seen, &row)
                .await?;
            match asked {
                Some(_) => {
                    chat_repo
                        .message_by_id_in_session(g.session_id, row.id)
                        .await?
                }
                None => None,
            }
        }
        // No key to dedupe on: the row yields only to a message that landed
        // at or after `since`.
        Occasion::LifeChoice(
            LifeChoiceCue::TravelAgreed { .. }
            | LifeChoiceCue::ShowerAgreed
            | LifeChoiceCue::StepUpDeclinedLate
            | LifeChoiceCue::UnprotectedAgreed { .. }
            | LifeChoiceCue::AngryAnswered { .. }
            | LifeChoiceCue::Answered { .. },
        )
        | Occasion::ColdWar => {
            chat_repo
                .insert_open_message(g.session_id, g.since, &row)
                .await?
        }
    };
    if let Some(event) = started.filter(|_| written.is_some()) {
        event_script::start(
            state,
            ScriptContext {
                user_id: g.user_id,
                instance_id: g.instance_id,
                session_id: g.session_id,
                persona: g.persona,
                now: g.now,
                memory_scope: g.memory_scope,
                affinity_scope: g.affinity_scope,
            },
            event,
        );
    }
    Ok(Stored {
        row: written,
        picture,
    })
}

/// Generate and persist the message. `Ok(None)`: the model returned a blank
/// reply and nothing was written, or the insert yielded (see [`Stored`]).
/// When a concurrent call for the same local date or `open_key` won the
/// insert, returns that call's row; for an event the caller reads the event
/// by key.
pub(crate) async fn greet(state: &AppState, g: Greeting) -> Result<Option<ChatMessage>, AppError> {
    let prep = prepare(state, &g).await?;
    let model_for_audit = prep.chat_req.model.clone();
    let limit = state.model_config.task_timeout(CHAT_TASK);
    let call = state.openrouter.execute(prep.chat_req.clone());
    let resp = match super::within(limit, call).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            tracing::warn!(
                session_id = %g.session_id,
                occasion = g.occasion.name(),
                "proactive message: companion call failed: {e}"
            );
            let failure = match &e {
                eros_engine_llm::LlmError::Chain { failures } if !failures.is_empty() => {
                    failures.last().cloned().expect("non-empty chain")
                }
                other => AttemptFailure::from_llm_error(CHAT_TASK, &model_for_audit, other),
            };
            return Err(AppError::Upstream(Box::new(failure)));
        }
        Err(limit) => {
            tracing::warn!(
                session_id = %g.session_id,
                occasion = g.occasion.name(),
                "proactive message: companion call timed out after {limit:?}"
            );
            let failure = AttemptFailure::Gateway(eros_engine_llm::failure::GatewayError {
                task: CHAT_TASK.into(),
                model: Some(model_for_audit),
                kind: eros_engine_llm::failure::GatewayKind::TotalTimeout,
                message: format!("companion call timeout after {}s", limit.as_secs()),
            });
            return Err(AppError::Upstream(Box::new(failure)));
        }
    };
    let generation_id = record_generation(
        &state.pool,
        GenerationRecord {
            task: CHAT_TASK,
            session_id: Some(g.session_id),
            generation_id: resp.generation_id.as_deref(),
            model: resp.model.as_deref(),
            served_model: resp.model.as_deref(),
            usage: resp.usage.as_ref(),
            first_token_ms: None,
            duration_ms: Some(resp.duration_ms),
        },
    )
    .await;
    // Layer 0, as on every served stream reply: keyed by the served hop's bare
    // id. A reply the rules empty is blank.
    let stripped = apply_output_regex(
        &state.output_regex,
        &bare_model_id(resp.served_hop.as_deref().unwrap_or_default()),
        &resp.reply,
    );
    let content = stripped.cleaned.trim();
    if content.is_empty() {
        tracing::warn!(
            session_id = %g.session_id,
            occasion = g.occasion.name(),
            "proactive message: blank reply, nothing written"
        );
        return Ok(None);
    }

    // Where a concurrent winner's row is found when the insert yields.
    enum Winner {
        Date(String),
        OpenKey(String),
        Nowhere,
    }
    let winner = match &g.occasion {
        Occasion::Holiday { local_date, .. } | Occasion::Birthday { local_date } => {
            Winner::Date(local_date.to_string())
        }
        Occasion::FirstMeet { open_key }
        | Occasion::Returning { open_key, .. }
        | Occasion::JustOpened { open_key }
        | Occasion::CheckIn { open_key }
        | Occasion::EventBeat { open_key, .. } => Winner::OpenKey(open_key.clone()),
        Occasion::Event { .. } | Occasion::LifeChoice(_) | Occasion::ColdWar => Winner::Nowhere,
    };
    let session_id = g.session_id;
    let stored = store(
        state,
        g,
        &prep,
        Ulid::new().into(),
        content,
        generation_id,
        &resp.failures,
    )
    .await?;
    if stored.row.is_some() {
        return Ok(stored.row);
    }
    let chat_repo = ChatRepo { pool: &state.pool };
    Ok(match winner {
        Winner::Date(date) => chat_repo.proactive_greeting_on(session_id, &date).await?,
        Winner::OpenKey(key) => chat_repo.open_message(session_id, &key).await?,
        Winner::Nowhere => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use eros_engine_core::events::is_told;

    fn female() -> PersonaTraits {
        PersonaTraits {
            female: true,
            ..Default::default()
        }
    }

    const S1: &str = "对方当时不在场，还不知道这件事。";
    const S2: &str = "你拿起手机，想跟对方说说。";

    /// Spec 2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-
    /// event-cue-absence-design.md §7 (#693): an incident's cue says the
    /// user was not there and, for most, that she now tells them; never while
    /// the two travel together, and no other cue changes.
    #[test]
    fn incident_cues_say_the_user_was_not_there() {
        use EventKind::*;
        let h = Duration::hours(1);
        let p = female();
        let cue = |k, bg| event_cue(k, h, bg, 3, &p, None, false, false);
        assert_eq!(
            cue(GotBumped, None),
            "（你刚走在路上，被擦撞了一下。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        assert_eq!(
            cue(WantQuarrelSuperior, None),
            "（你现在对上级憋着火，很想跟上级吵一架。对方当时不在场，还不知道这件事。）"
        );
        assert_eq!(
            cue(MissedRide, Some(BusinessTrip)),
            "（你正在外地出差。你刚没赶上车。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        let both = [
            HitStranger,
            HitSuperior,
            HitClient,
            GotHitByStranger,
            GotHitBySuperior,
            GotHitByClient,
            ScoldedByStranger,
            ScoldedBySuperior,
            ScoldedByClient,
            GotBumped,
            PoliceEncounter,
            ExWantsBack,
            JustHaveSex,
            AnimalEncounter,
            BirdEncounter,
            GotLost,
            MissedRide,
            TempWork,
            ExMessage,
            Breakup,
            PregnancyScare,
            PeriodScare,
            Streaking,
        ];
        let first = [WantQuarrelStranger, WantQuarrelSuperior, WantQuarrelClient];
        for k in both {
            assert!(cue(k, None).ends_with(&format!("{S1}{S2}）")), "{k:?}");
            let together = cue(k, Some(TravelingTogether));
            assert!(!together.contains(S1) && !together.contains(S2), "{k:?}");
        }
        for k in first {
            let c = cue(k, None);
            assert!(c.ends_with(&format!("{S1}）")) && !c.contains(S2), "{k:?}");
            assert!(!cue(k, Some(TravelingTogether)).contains(S1), "{k:?}");
        }
        // Her period opens the cue and the sentences still close it.
        let on_period = event_cue(GotBumped, h, None, 3, &p, None, false, true);
        assert!(on_period.starts_with("（你正在经期。"), "{on_period}");
        assert!(on_period.ends_with(&format!("{S1}{S2}）")), "{on_period}");
        // Every other told kind keeps its cue.
        for k in EventKind::ALL {
            if both.contains(&k) || first.contains(&k) || !is_told(k, 3, &p) {
                continue;
            }
            assert!(!cue(k, None).contains(S1), "{k:?}");
        }
    }

    /// `kind_cue` panics for a kind that is never told; it must not for any
    /// kind `is_told` lets through at any rung.
    #[test]
    fn every_kind_she_tells_has_a_cue() {
        for persona in [PersonaTraits::default(), female()] {
            for k in EventKind::ALL {
                for rung in 1..=3 {
                    if is_told(k, rung, &persona) {
                        let _ =
                            kind_cue(k, Duration::hours(1), rung, &persona, Some("傲娇"), false);
                    }
                }
            }
        }
    }

    #[test]
    fn shopping_find_cue_follows_rung_and_tip_personality() {
        let h = Duration::hours(1);
        for (kind, rung_one, wants, tipped) in [
            (
                EventKind::SawBag,
                "（你在逛街，随手看到一个挺好看的包。）",
                "（你在逛街，看到一个特别喜欢的包，很想要。）",
                "（你在逛街，看到一个特别喜欢的包，很想要。代入你「傲娇」的打赏人格，把这份心动告诉对方。）",
            ),
            (
                EventKind::SawClothes,
                "（你在逛街，随手看到一件挺好看的衣服。）",
                "（你在逛街，看到一件特别喜欢的衣服，很想要。）",
                "（你在逛街，看到一件特别喜欢的衣服，很想要。代入你「傲娇」的打赏人格，把这份心动告诉对方。）",
            ),
        ] {
            let cue = |rung, tip| kind_cue(kind, h, rung, &female(), tip, false);
            assert_eq!(cue(1, None), rung_one, "{kind:?}");
            assert_eq!(
                cue(1, Some("傲娇")),
                rung_one,
                "{kind:?}: below rung 2 she does not say she wants it"
            );
            for rung in [2, 3] {
                assert_eq!(cue(rung, None), wants, "{kind:?} rung {rung}");
                assert_eq!(cue(rung, Some("傲娇")), tipped, "{kind:?} rung {rung}");
                assert_eq!(
                    cue(rung, Some("  ")),
                    wants,
                    "{kind:?} rung {rung}: a blank tip personality is none"
                );
            }
        }
    }

    #[test]
    fn out_shopping_cue_differs_by_gender() {
        let h = Duration::hours(1);
        for rung in [2, 3] {
            assert_eq!(
                kind_cue(EventKind::OutShopping, h, rung, &female(), None, false),
                "（你接下来要出门逛街，这段时间顾不上看手机。）",
                "rung {rung}"
            );
        }
        for rung in 1..=3 {
            assert_eq!(
                kind_cue(
                    EventKind::OutShopping,
                    h,
                    rung,
                    &PersonaTraits::default(),
                    None,
                    false
                ),
                "（你正在外面逛街。）",
                "rung {rung}"
            );
        }
    }

    /// A gathering, `taking_space` and `fell_out` are never told, so none has
    /// a cue; a female persona's `out_shopping` is told from rung 2 only.
    #[test]
    fn gatherings_have_no_cue() {
        for persona in [PersonaTraits::default(), female()] {
            for rung in 1..=3 {
                for k in [
                    EventKind::BrosGathering,
                    EventKind::SisGathering,
                    EventKind::TakingSpace,
                    EventKind::FellOut,
                ] {
                    assert!(!is_told(k, rung, &persona), "{k:?} rung {rung}");
                }
            }
        }
        assert!(!is_told(EventKind::OutShopping, 1, &female()));
        assert!(is_told(EventKind::OutShopping, 2, &female()));
        assert!(is_told(
            EventKind::OutShopping,
            1,
            &PersonaTraits::default()
        ));
    }

    #[test]
    fn every_told_kind_has_its_cue() {
        let h = Duration::hours(1);
        for (kind, cue) in [
            (
                EventKind::PoliceEncounter,
                "（你刚在外面被警察拦下来问话。）",
            ),
            (
                EventKind::AnimalEncounter,
                "（你刚在路上遇到了一只小动物。）",
            ),
            (EventKind::HitStranger, "（你刚动手打了一个路人。）"),
            (EventKind::HitSuperior, "（你刚动手打了上级。）"),
            (EventKind::HitClient, "（你刚动手打了一个客户。）"),
            (EventKind::SuddenDesire, "（你突然很想要。）"),
            (EventKind::Showering, "（你准备去洗澡了。）"),
            (EventKind::Bathing, "（你正在泡澡。）"),
            (EventKind::OnTheWay, "（你正在赶路。）"),
            (
                EventKind::TempWork,
                "（你刚临时接到一份工作，得马上去处理。）",
            ),
            (EventKind::ExMessage, "（你的前任刚给你发来消息。）"),
            (EventKind::GotHitByStranger, "（你刚被一个路人打了。）"),
            (EventKind::GotHitBySuperior, "（你刚被上级打了。）"),
            (EventKind::GotHitByClient, "（你刚被一个客户打了。）"),
            (EventKind::Breakup, "（你刚和交往的人分手了。）"),
            (EventKind::WorkingOut, "（你正在健身。）"),
            (EventKind::Reading, "（你正在看书。）"),
            (EventKind::Gaming, "（你正在打游戏。）"),
            (EventKind::Unwell, "（你现在有点不舒服。）"),
            (EventKind::Irritable, "（你现在心里很烦躁。）"),
            (EventKind::WantToGoOut, "（你现在很想出门走走。）"),
            (EventKind::WantToGoHome, "（你现在很想回家。）"),
            (EventKind::Period, "（你的月经来了。）"),
            (
                EventKind::PeriodScare,
                "（按日子月经这两天就该来了，身体却一点动静都没有，你心里有点慌。）",
            ),
            (
                EventKind::PregnancyScare,
                "（你刚验了孕，验出两条杠，整个人都懵了。）",
            ),
            (EventKind::GotBumped, "（你刚走在路上，被擦撞了一下。）"),
            (
                EventKind::WantQuarrel,
                "（你现在心里憋着火，很想跟对方吵一架。）",
            ),
            (
                EventKind::WantQuarrelStranger,
                "（你刚在外面被一个路人惹到了，很想跟那人吵一架。）",
            ),
            (
                EventKind::WantQuarrelSuperior,
                "（你现在对上级憋着火，很想跟上级吵一架。）",
            ),
            (
                EventKind::WantQuarrelClient,
                "（你现在对一个客户憋着火，很想跟那个客户吵一架。）",
            ),
            (
                EventKind::ScoldedByStranger,
                "（你刚在外面被一个路人骂了一顿。）",
            ),
            (EventKind::ScoldedBySuperior, "（你刚被上级骂了一顿。）"),
            (EventKind::ScoldedByClient, "（你刚被一个客户骂了一顿。）"),
            (
                EventKind::Busy,
                "（你接下来要忙一阵，这段时间顾不上看手机。）",
            ),
            (
                EventKind::InBattle,
                "（你接下来要去打一场硬仗，一段时间顾不上手机。）",
            ),
            (
                EventKind::AdmiringScenery,
                "（你正在看眼前的风景，看得有点出神。）",
            ),
            (
                EventKind::AdmiringArt,
                "（你正在看展，眼前有一件作品让你停了下来。）",
            ),
            (
                EventKind::TakingSelfie,
                "（你刚拍了一张自拍，想发给对方看看。）",
            ),
            (
                EventKind::OnTheRoad,
                "（你正在路上，这一趟要走好几个小时。）",
            ),
            (EventKind::WatchingShow, "（你正在看一场演出。）"),
            (EventKind::BirdEncounter, "（你刚看到一只鸟停在不远处。）"),
            (EventKind::ExWantsBack, "（你的前任刚来找你，说想复合。）"),
            (EventKind::WantToQuitJob, "（你刚冒出想辞职的念头。）"),
            (
                EventKind::PonderingLife,
                "（你刚一个人发呆，在想人生的事。）",
            ),
            (EventKind::Streaking, "（你刚一时兴起，脱光了跑了一圈。）"),
            (EventKind::WantToSeeSea, "（你现在很想去看海。）"),
            (EventKind::WantHotSpring, "（你现在很想去泡温泉。）"),
            (EventKind::WantSauna, "（你现在很想去洗桑拿。）"),
            (EventKind::WatchingTv, "（你正在看电视。）"),
            (EventKind::ListeningToRadio, "（你正在听广播。）"),
            (EventKind::ReadingNewspaper, "（你正在看报纸。）"),
            (EventKind::WantToPlayWater, "（你现在很想去玩水。）"),
            (EventKind::WantToSwim, "（你现在很想去游泳。）"),
            (EventKind::GotLost, "（你刚迷了路，找不到要去的地方。）"),
            (EventKind::Drinking, "（你正在喝酒。）"),
            (EventKind::Smoking, "（你正在抽烟。）"),
            (EventKind::SmokingWeed, "（你正在抽大麻。）"),
            (EventKind::JustHaveSex, "（你刚和人做完爱。）"),
            (EventKind::Masturbating, "（你正在自慰。）"),
            (EventKind::MissedRide, "（你刚没赶上车。）"),
            (EventKind::UsingToilet, "（你正在上厕所。）"),
        ] {
            assert_eq!(
                kind_cue(kind, h, 1, &PersonaTraits::default(), None, false),
                cue,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn she_gets_lost_alone_or_with_the_user() {
        let h = Duration::hours(1);
        let cue = |bg| {
            event_cue(
                EventKind::GotLost,
                h,
                bg,
                1,
                &PersonaTraits::default(),
                None,
                false,
                false,
            )
        };
        assert_eq!(
            cue(Some(EventKind::ShortTrip)),
            "（你正在短途旅行。你刚迷了路，找不到要去的地方。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        assert_eq!(
            cue(Some(EventKind::TravelingTogether)),
            "（你们一起出来玩，刚迷了路。）"
        );
    }

    #[test]
    fn she_misses_a_ride_alone_or_with_the_user() {
        let h = Duration::hours(1);
        let cue = |bg| {
            event_cue(
                EventKind::MissedRide,
                h,
                bg,
                1,
                &PersonaTraits::default(),
                None,
                false,
                false,
            )
        };
        assert_eq!(
            cue(Some(EventKind::ShortTrip)),
            "（你正在短途旅行。你刚没赶上车。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        assert_eq!(
            cue(Some(EventKind::TravelingTogether)),
            "（你们一起出来玩，刚没赶上车。）"
        );
    }

    /// Spec 2026-11-19-vehicles-actions-species-design.md §2.
    #[test]
    fn the_vehicle_cues_alone_and_together() {
        let h = Duration::hours(2);
        let p = PersonaTraits::default();
        for (kind, alone, together) in [
            (
                EventKind::OnABoat,
                "（你正在坐船。）",
                "（你们一起出来玩，正在坐船。）",
            ),
            (
                EventKind::OnACruise,
                "（你正在游轮上。）",
                "（你们一起出来玩，正在游轮上。）",
            ),
            (
                EventKind::OnABus,
                "（你正在坐大巴。）",
                "（你们一起出来玩，正在坐大巴。）",
            ),
            (
                EventKind::OnATrain,
                "（你正在坐火车。）",
                "（你们一起出来玩，正在坐火车。）",
            ),
            (
                EventKind::OnAPlane,
                "（你正在飞机上。）",
                "（你们一起出来玩，正在飞机上。）",
            ),
            (
                EventKind::Driving,
                "（你正在开车。）",
                "（你们一起出来玩，正开车在路上。）",
            ),
        ] {
            assert_eq!(kind_cue(kind, h, 1, &p, None, false), alone, "{kind:?}");
            assert_eq!(
                event_cue(
                    kind,
                    h,
                    Some(EventKind::TravelingTogether),
                    1,
                    &p,
                    None,
                    false,
                    false
                ),
                together,
                "{kind:?}"
            );
        }
        assert_eq!(
            event_cue(
                EventKind::OnATrain,
                h,
                Some(EventKind::ShortTrip),
                1,
                &p,
                None,
                false,
                false
            ),
            "（你正在短途旅行。你正在坐火车。）"
        );
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §4, §5.
    #[test]
    fn the_weather_and_the_two_ride_cues() {
        let h = Duration::hours(1);
        let p = PersonaTraits::default();
        for (kind, alone, on_a_trip, together) in [
            (
                EventKind::Raining,
                "（外面下雨了。）",
                "（你正在短途旅行。外面下雨了。）",
                "（你们一起出来玩，外面下雨了。）",
            ),
            (
                EventKind::Snowing,
                "（外面下雪了。）",
                "（你正在短途旅行。外面下雪了。）",
                "（你们一起出来玩，外面下雪了。）",
            ),
            (
                EventKind::Thundering,
                "（外面打雷了。）",
                "（你正在短途旅行。外面打雷了。）",
                "（你们一起出来玩，外面打雷了。）",
            ),
            (
                EventKind::OnATaxi,
                "（你正在出租车上。）",
                "（你正在短途旅行。你正在出租车上。）",
                "（你们一起出来玩，正在出租车上。）",
            ),
            (
                EventKind::OnACarriage,
                "（你正在马车上。）",
                "（你正在短途旅行。你正在马车上。）",
                "（你们一起出来玩，正在马车上。）",
            ),
        ] {
            assert_eq!(kind_cue(kind, h, 1, &p, None, false), alone, "{kind:?}");
            let during = |bg| event_cue(kind, h, bg, 1, &p, None, false, false);
            assert_eq!(during(None), alone, "{kind:?}");
            assert_eq!(during(Some(EventKind::ShortTrip)), on_a_trip, "{kind:?}");
            assert_eq!(
                during(Some(EventKind::TravelingTogether)),
                together,
                "{kind:?}"
            );
        }
        // Seen from a hospital window too: the state opens it as for any kind.
        assert_eq!(
            event_cue(
                EventKind::Raining,
                h,
                Some(EventKind::Hospitalized),
                1,
                &p,
                None,
                false,
                false
            ),
            "（你正在住院。外面下雨了。）"
        );
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §6.1.
    #[test]
    fn the_makeup_and_changing_cues() {
        let h = Duration::minutes(30);
        let p = PersonaTraits {
            female: true,
            ..Default::default()
        };
        for (kind, alone, on_a_trip, together) in [
            (
                EventKind::DoingMakeup,
                "（你正在化妆。）",
                "（你正在短途旅行。你正在化妆。）",
                "（你们一起出来玩，正在化妆。）",
            ),
            (
                EventKind::ChangingClothes,
                "（你正在换衣服。）",
                "（你正在短途旅行。你正在换衣服。）",
                "（你们一起出来玩，正在换衣服。）",
            ),
        ] {
            assert_eq!(kind_cue(kind, h, 1, &p, None, false), alone, "{kind:?}");
            let during = |bg| event_cue(kind, h, bg, 1, &p, None, false, false);
            assert_eq!(during(None), alone, "{kind:?}");
            assert_eq!(during(Some(EventKind::ShortTrip)), on_a_trip, "{kind:?}");
            assert_eq!(
                during(Some(EventKind::TravelingTogether)),
                together,
                "{kind:?}"
            );
        }
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §7: the cue alone, opened
    /// by her own background, and during a trip together; the same with or
    /// without a picture, at every rung.
    #[test]
    fn the_two_creative_cues() {
        let p = PersonaTraits::default();
        for (kind, lasts, alone, on_a_trip, together) in [
            (
                EventKind::FlashOfInspiration,
                Duration::minutes(30),
                "（你突然灵光一闪，有了个点子。）",
                "（你正在短途旅行。你突然灵光一闪，有了个点子。）",
                "（你们一起出来玩，你突然灵光一闪，有了个点子。）",
            ),
            (
                EventKind::Creating,
                Duration::hours(1),
                "（你正在创作。）",
                "（你正在短途旅行。你正在创作。）",
                "（你们一起出来玩，你正在创作。）",
            ),
        ] {
            for rung in 0..=4 {
                for picture in [false, true] {
                    assert_eq!(
                        kind_cue(kind, lasts, rung, &p, None, picture),
                        alone,
                        "{kind:?} rung {rung}"
                    );
                }
            }
            let during = |bg| event_cue(kind, lasts, bg, 1, &p, None, false, false);
            assert_eq!(during(None), alone, "{kind:?}");
            assert_eq!(during(Some(EventKind::ShortTrip)), on_a_trip, "{kind:?}");
            assert_eq!(
                during(Some(EventKind::TravelingTogether)),
                together,
                "{kind:?}"
            );
        }
        assert_eq!(
            event_cue(
                EventKind::Creating,
                Duration::hours(1),
                Some(EventKind::Hospitalized),
                1,
                &p,
                None,
                false,
                true
            ),
            "（你正在住院。你正在经期。你正在创作。）"
        );
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §5.1.
    #[test]
    fn a_carsick_persona_is_sick_on_a_bus_a_taxi_and_a_carriage() {
        let h = Duration::hours(1);
        let sick = PersonaTraits {
            carsick: true,
            ..Default::default()
        };
        for (kind, alone, on_a_trip, together) in [
            (
                EventKind::OnABus,
                "（你正在坐大巴。你晕车了，有点难受。）",
                "（你正在短途旅行。你正在坐大巴。你晕车了，有点难受。）",
                "（你们一起出来玩，正在坐大巴。你晕车了，有点难受。）",
            ),
            (
                EventKind::OnATaxi,
                "（你正在出租车上。你晕车了，有点难受。）",
                "（你正在短途旅行。你正在出租车上。你晕车了，有点难受。）",
                "（你们一起出来玩，正在出租车上。你晕车了，有点难受。）",
            ),
            (
                EventKind::OnACarriage,
                "（你正在马车上。你晕车了，有点难受。）",
                "（你正在短途旅行。你正在马车上。你晕车了，有点难受。）",
                "（你们一起出来玩，正在马车上。你晕车了，有点难受。）",
            ),
        ] {
            assert_eq!(kind_cue(kind, h, 1, &sick, None, false), alone, "{kind:?}");
            let during = |bg| event_cue(kind, h, bg, 1, &sick, None, false, false);
            assert_eq!(during(None), alone, "{kind:?}");
            assert_eq!(during(Some(EventKind::ShortTrip)), on_a_trip, "{kind:?}");
            assert_eq!(
                during(Some(EventKind::TravelingTogether)),
                together,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn the_other_rides_are_not_read_by_carsick() {
        let h = Duration::hours(1);
        let sick = PersonaTraits {
            carsick: true,
            ..Default::default()
        };
        let well = PersonaTraits::default();
        for kind in [
            EventKind::Driving,
            EventKind::OnATrain,
            EventKind::OnAPlane,
            EventKind::OnABoat,
            EventKind::OnACruise,
            EventKind::OnTheRoad,
            EventKind::MissedRide,
        ] {
            for bg in [
                None,
                Some(EventKind::ShortTrip),
                Some(EventKind::TravelingTogether),
            ] {
                assert_eq!(
                    event_cue(kind, h, bg, 1, &sick, None, false, false),
                    event_cue(kind, h, bg, 1, &well, None, false, false),
                    "{kind:?} {bg:?}"
                );
            }
        }
    }

    /// Spec 2027-01-02-middle-ground-events-and-four-draw-changes-design.md
    /// §5.6: a middle-ground event that has stepped back opens the cue of
    /// what is drawn over it.
    #[test]
    fn an_incident_over_a_middle_ground_event_opens_with_its_state() {
        use EventKind::*;
        for (behind, opening) in [
            (TempWork, "你临时接到一份工作，正在处理"),
            (WatchingShow, "你正在看一场演出"),
            (WantToGoOut, "你正想出门走走"),
            (WantToGoHome, "你正想回家"),
            (Breakup, "你刚和交往的人分手了"),
        ] {
            let cue = event_cue(
                Reading,
                Duration::hours(1),
                Some(behind),
                1,
                &PersonaTraits::default(),
                None,
                false,
                false,
            );
            assert!(cue.starts_with(&format!("（{opening}。")), "{cue}");
        }
    }

    #[test]
    fn an_incident_during_a_background_opens_with_its_state() {
        let h = Duration::hours(1);
        let cue = |kind, bg| {
            event_cue(
                kind,
                h,
                bg,
                1,
                &PersonaTraits::default(),
                None,
                false,
                false,
            )
        };
        assert_eq!(
            cue(EventKind::AnimalEncounter, Some(EventKind::BusinessTrip)),
            "（你正在外地出差。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        assert_eq!(
            cue(EventKind::WantToGoOut, Some(EventKind::Hospitalized)),
            "（你正在住院。你现在很想出门走走。）"
        );
        assert_eq!(
            cue(EventKind::WantToGoHome, Some(EventKind::LongTrip)),
            "（你正在长途旅行。你现在很想回家。）"
        );
        for (bg, state) in [
            (EventKind::Sick, "你正在生病"),
            (EventKind::Period, "你正在经期"),
            (EventKind::Hospitalized, "你正在住院"),
            (EventKind::PostSurgery, "你刚做完手术，还在恢复"),
            (EventKind::BusinessTrip, "你正在外地出差"),
            (EventKind::ShortTrip, "你正在短途旅行"),
            (EventKind::LongTrip, "你正在长途旅行"),
            (EventKind::HometownVisit, "你正在老家"),
        ] {
            assert_eq!(
                cue(EventKind::Reading, Some(bg)),
                format!("（{state}。你正在看书。）")
            );
        }
        assert_eq!(cue(EventKind::Reading, None), "（你正在看书。）");
    }

    /// Spec 2026-11-08-strip-and-world-setting-design.md §3.
    #[test]
    fn a_strip_event_reads_undressed() {
        assert_eq!(
            event_clothing(EventKind::Strip, None).as_deref(),
            Some("刚把衣服脱了")
        );
        assert_eq!(
            event_clothing(EventKind::Strip, Some("红色旗袍")).as_deref(),
            Some("刚把「红色旗袍」脱了")
        );
        assert_eq!(
            event_clothing(EventKind::Reading, Some("睡衣")).as_deref(),
            Some("睡衣")
        );
        assert_eq!(event_clothing(EventKind::Reading, None), None);
        let h = Duration::minutes(30);
        let d = PersonaTraits::default();
        assert_eq!(
            kind_cue(EventKind::Strip, h, 3, &d, None, true),
            "（你刚脱掉衣服拍了一张，发给了对方。）"
        );
        assert_eq!(
            kind_cue(EventKind::Strip, h, 3, &d, None, false),
            "（你刚脱了衣服，想让对方看看。）"
        );
    }

    #[test]
    fn a_selfie_with_its_picture_says_she_sent_it() {
        let h = Duration::hours(1);
        let d = PersonaTraits::default();
        assert_eq!(
            kind_cue(EventKind::TakingSelfie, h, 1, &d, None, true),
            "（你刚拍了一张自拍，发给了对方。）"
        );
        assert_eq!(
            kind_cue(EventKind::TakingSelfie, h, 1, &d, None, false),
            "（你刚拍了一张自拍，想发给对方看看。）"
        );
        // `picture` is read by the selfie only.
        for k in [
            EventKind::Reading,
            EventKind::AdmiringScenery,
            EventKind::SawBag,
        ] {
            assert_eq!(
                kind_cue(k, h, 2, &female(), Some("傲娇"), true),
                kind_cue(k, h, 2, &female(), Some("傲娇"), false),
                "{k:?}"
            );
        }
    }

    #[test]
    fn a_picture_cue_opens_with_the_background() {
        let cue = |bg| {
            event_cue(
                EventKind::TakingSelfie,
                Duration::minutes(30),
                Some(bg),
                1,
                &PersonaTraits::default(),
                None,
                true,
                false,
            )
        };
        assert_eq!(
            cue(EventKind::ShortTrip),
            "（你正在短途旅行。你刚拍了一张自拍，发给了对方。）"
        );
        assert_eq!(
            cue(EventKind::Hospitalized),
            "（你正在住院。你刚拍了一张自拍，发给了对方。）"
        );
    }

    #[test]
    fn a_false_alarm_during_a_trip_opens_with_the_trip() {
        assert_eq!(
            event_cue(
                EventKind::PeriodScare,
                Duration::hours(1),
                Some(EventKind::BusinessTrip),
                1,
                &PersonaTraits::default(),
                None,
                false,
                false
            ),
            "（你正在外地出差。按日子月经这两天就该来了，身体却一点动静都没有，你心里有点慌。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
    }

    /// Spec 2026-11-24-period-cycle-design.md §7: the background's state
    /// first, her period second.
    #[test]
    fn the_cue_opens_with_the_background_then_her_period() {
        let h = Duration::hours(1);
        let p = PersonaTraits::default();
        let cue = |kind, bg, on_period| event_cue(kind, h, bg, 1, &p, None, false, on_period);
        assert_eq!(
            cue(
                EventKind::AnimalEncounter,
                Some(EventKind::BusinessTrip),
                true
            ),
            "（你正在外地出差。你正在经期。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        assert_eq!(
            cue(EventKind::AnimalEncounter, None, true),
            "（你正在经期。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        assert_eq!(
            cue(EventKind::AnimalEncounter, None, false),
            "（你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）"
        );
        // The trip they take together keeps its own cues.
        assert_eq!(
            cue(EventKind::GotLost, Some(EventKind::TravelingTogether), true),
            "（你们一起出来玩，刚迷了路。）"
        );
    }

    /// Spec 2026-11-23-affinity-50 §7.4.
    #[test]
    fn the_cold_war_cue_is_exact() {
        assert_eq!(
            Occasion::ColdWar.cue(1, &PersonaTraits::default(), None),
            "（你对对方的耐心被磨光了。你决定不再给对方好脸色，告诉对方你现在不想好好说话。）"
        );
        assert_eq!(Occasion::ColdWar.name(), "cold_war");
    }

    /// A retired `ask_for_space` is never asked again (spec
    /// 2026-11-23-affinity-50 §7.5).
    #[test]
    #[should_panic(expected = "ask_for_space")]
    fn a_retired_ask_for_space_has_no_cue() {
        Occasion::LifeChoice(LifeChoiceCue::Ask {
            kind: LifeChoiceKind::AskForSpace,
            variant: None,
            anchor_seen: None,
        })
        .cue(1, &PersonaTraits::default(), None);
    }

    #[test]
    fn every_life_choice_cue_is_named_life_choice() {
        for c in [
            LifeChoiceCue::Ask {
                kind: LifeChoiceKind::AskForSpace,
                variant: None,
                anchor_seen: None,
            },
            LifeChoiceCue::Ask {
                kind: LifeChoiceKind::Propose,
                variant: None,
                anchor_seen: None,
            },
            LifeChoiceCue::Answered {
                kind: LifeChoiceKind::SleepTogether,
                accepted: true,
                rough: false,
            },
        ] {
            assert_eq!(Occasion::LifeChoice(c).name(), "life_choice");
        }
    }

    #[test]
    fn the_romantic_life_choice_cues_are_exact() {
        let cue = |c| Occasion::LifeChoice(c).cue(1, &PersonaTraits::default(), None);
        let ask = |kind| LifeChoiceCue::Ask {
            kind,
            variant: None,
            anchor_seen: None,
        };
        let answered = |kind, accepted| LifeChoiceCue::Answered {
            kind,
            accepted,
            rough: false,
        };
        assert_eq!(
            cue(ask(LifeChoiceKind::SleepTogether)),
            "（你们最近越来越亲密，你很想和对方更进一步。你决定主动开口，问对方愿不愿意和你上床，希望对方给你一个答复。）"
        );
        assert_eq!(
            cue(answered(LifeChoiceKind::SleepTogether, true)),
            "（对方答应了你的邀请。）"
        );
        assert_eq!(
            cue(answered(LifeChoiceKind::SleepTogether, false)),
            "（对方拒绝了你的邀请，你有点失落。）"
        );
        assert_eq!(
            cue(ask(LifeChoiceKind::Propose)),
            "（你越来越确定想和对方共度一生。你决定郑重地向对方求婚，希望对方给你一个答复。）"
        );
        assert_eq!(
            cue(ask(LifeChoiceKind::BatheTogether)),
            "（你们最近越来越亲密，你很想和对方一起洗个澡。你决定主动开口，问对方愿不愿意和你一起洗，希望对方给你一个答复。）"
        );
        assert_eq!(
            cue(answered(LifeChoiceKind::BatheTogether, true)),
            "（对方答应了和你一起洗澡，你们现在一起泡在浴缸里。）"
        );
        assert_eq!(
            cue(LifeChoiceCue::ShowerAgreed),
            "（对方答应了和你一起洗澡，你们现在一起站在花洒下。）"
        );
        assert_eq!(
            cue(answered(LifeChoiceKind::BatheTogether, false)),
            "（对方没有答应和你一起洗澡，你有点失落。）"
        );
        assert_eq!(
            cue(answered(LifeChoiceKind::Propose, true)),
            "（对方答应了你的求婚。）"
        );
        assert_eq!(
            cue(answered(LifeChoiceKind::Propose, false)),
            "（对方拒绝了你的求婚，你心里很难受。）"
        );
        // Spec 2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-
        // design.md §4.2.
        assert_eq!(
            cue(ask(LifeChoiceKind::EatTogether)),
            "（你们最近相处得很舒服，你想和对方一起吃顿饭。你决定主动开口，约对方一起吃饭，希望对方给你一个答复。）"
        );
        assert_eq!(
            cue(ask(LifeChoiceKind::FormalDinner)),
            "（你们最近越来越亲密，你很想和对方好好吃一顿正式的大餐。你决定主动开口，约对方一起去，希望对方给你一个答复。）"
        );
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §4, §5.5: the `unprotected` ask reads as the ordinary one,
    /// and only the reply to a yes says what it is.
    #[test]
    fn the_sleep_variant_cues_are_exact() {
        let cue = |c| Occasion::LifeChoice(c).cue(1, &PersonaTraits::default(), None);
        let ask = |variant| LifeChoiceCue::Ask {
            kind: LifeChoiceKind::SleepTogether,
            variant,
            anchor_seen: None,
        };
        assert_eq!(
            cue(ask(Some(SleepVariant::Unprotected))),
            cue(ask(None)),
            "nothing gives it away"
        );
        assert_eq!(
            cue(ask(Some(SleepVariant::Angry))),
            "（你心里憋着一股火，不想讲道理，只想和对方狠狠做一场，把火发泄出来。你直接开口，问对方来不来，希望对方给你一个答复。）"
        );
        // Spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md
        // Part C: `rough` changes the words and nothing else about the cue.
        for (no_contraception, rough, further, angry) in [
            (
                false,
                false,
                "（对方答应了你的邀请，你们这次不戴套。）",
                "（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）",
            ),
            (
                true,
                false,
                "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）",
                "（对方答应了。你火气还没消，你们现在就上床。）",
            ),
            (
                false,
                true,
                "（对方答应了你的邀请，你们这次不戴套，想来得粗暴、激烈一点。）",
                "（对方答应了。你火气还没消，你们现在就上床，这次不戴套，想来得粗暴、激烈一点。）",
            ),
            (
                true,
                true,
                "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）",
                "（对方答应了。你火气还没消，你们现在就上床，想来得粗暴、激烈一点。）",
            ),
        ] {
            let unprotected = LifeChoiceCue::UnprotectedAgreed {
                no_contraception,
                rough,
            };
            let agreed = LifeChoiceCue::AngryAnswered {
                accepted: true,
                no_contraception,
                rough,
            };
            assert_eq!(cue(unprotected), further);
            assert_eq!(cue(agreed), angry);
            assert!(Occasion::LifeChoice(unprotected).erotic_moment());
            assert!(!unprotected.is_angry());
            assert!(!Occasion::LifeChoice(agreed).erotic_moment());
            assert!(agreed.is_angry());
            assert_eq!(
                cue(LifeChoiceCue::AngryAnswered {
                    accepted: false,
                    no_contraception,
                    rough,
                }),
                "（对方没有答应，你的火气还没消。）"
            );
        }
        for (rough, accepted) in [
            (false, "（对方答应了你的邀请。）"),
            (
                true,
                "（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）",
            ),
        ] {
            let answered = |yes| LifeChoiceCue::Answered {
                kind: LifeChoiceKind::SleepTogether,
                accepted: yes,
                rough,
            };
            assert_eq!(cue(answered(true)), accepted);
            assert_eq!(cue(answered(false)), "（对方拒绝了你的邀请，你有点失落。）");
            assert!(Occasion::LifeChoice(answered(true)).erotic_moment());
            assert!(!answered(true).is_angry());
        }
    }

    /// Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §6.
    #[test]
    fn the_step_up_cues_are_exact() {
        let cue = |c| Occasion::LifeChoice(c).cue(1, &PersonaTraits::default(), None);
        for (kind, asked, yes, no) in [
            (
                LifeChoiceKind::BodyWashTogether,
                "（你们正一起淋浴。你想更进一步，用自己的身体帮对方打上泡沫、慢慢搓洗。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）",
                "（对方答应了，你现在用自己的身体帮对方打泡沫、搓洗。）",
                "（对方没有答应，你们继续一起淋浴。）",
            ),
            (
                LifeChoiceKind::HotTubTogether,
                "（你们正一起泡澡。你想换到按摩浴缸里，和对方一起泡在水流里。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）",
                "（对方答应了，你们现在一起泡在按摩浴缸的水流里。）",
                "（对方没有答应，你们继续一起泡澡。）",
            ),
        ] {
            let ask = LifeChoiceCue::Ask {
                kind,
                variant: None,
                anchor_seen: None,
            };
            let answered = |accepted| LifeChoiceCue::Answered {
                kind,
                accepted,
                rough: false,
            };
            assert_eq!(cue(ask), asked, "{kind:?}");
            assert_eq!(cue(answered(true)), yes, "{kind:?}");
            assert_eq!(cue(answered(false)), no, "{kind:?}");
        }
        assert_eq!(cue(LifeChoiceCue::StepUpDeclinedLate), "（对方没有答应。）");
    }

    /// Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §10.2.
    #[test]
    fn the_bail_cues_are_exact() {
        let cue = |c| Occasion::LifeChoice(c).cue(1, &PersonaTraits::default(), None);
        let kind = LifeChoiceKind::BailOut;
        assert_eq!(
            cue(LifeChoiceCue::Ask {
                kind,
                variant: None,
                anchor_seen: None,
            }),
            "（你刚才被警察拦下问话，结果被抓了。你联系对方，问对方愿不愿意来保释你，希望对方给你一个答复。）"
        );
        assert_eq!(
            cue(LifeChoiceCue::Answered {
                kind,
                accepted: true,
                rough: false,
            }),
            "（对方答应保释你，你被放出来了。）"
        );
        assert_eq!(
            cue(LifeChoiceCue::Answered {
                kind,
                accepted: false,
                rough: false,
            }),
            "（对方没有保释你。你被带走了，要关上十二个小时，这段时间你联系不上对方。）"
        );
    }

    /// Spec 2026-11-23-affinity-50 §7.2, §7.3: the four new asks and their
    /// answers state the fact only.
    #[test]
    fn the_status_life_choice_cues_are_exact() {
        let cue = |c| Occasion::LifeChoice(c).cue(1, &PersonaTraits::default(), None);
        let ask = |kind| LifeChoiceCue::Ask {
            kind,
            variant: None,
            anchor_seen: None,
        };
        let answered = |kind, accepted| LifeChoiceCue::Answered {
            kind,
            accepted,
            rough: false,
        };
        for (kind, asked, yes, no) in [
            (
                LifeChoiceKind::Confess,
                "（你发现自己喜欢上对方了。你决定郑重地向对方告白，问对方愿不愿意和你在一起，希望对方给你一个答复。）",
                "（对方答应了你的告白。）",
                "（对方拒绝了你的告白，你心里很难受。）",
            ),
            (
                LifeChoiceKind::PartnerUp,
                "（你越来越觉得对方是值得托付的人。你决定郑重地提出和对方结成伙伴，希望对方给你一个答复。）",
                "（对方答应了和你结成伙伴。）",
                "（对方没有答应和你结成伙伴，你有点失落。）",
            ),
            (
                LifeChoiceKind::BreakUp,
                "（这段冷战让你心灰意冷。你决定郑重地向对方提出分手，希望对方给你一个答复。）",
                "（对方同意了分手。）",
                "（对方不同意分手，你们还在冷战。）",
            ),
            (
                LifeChoiceKind::FallAsleepTogether,
                "（你们最近越来越亲近，你很想今晚和对方睡在一起，只是躺在一起睡觉。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）",
                "（对方答应了，你们现在一起躺下睡觉。）",
                "（对方拒绝了你的邀请，你有点失落。）",
            ),
        ] {
            assert_eq!(cue(ask(kind)), asked, "{kind:?}");
            assert_eq!(cue(answered(kind, true)), yes, "{kind:?}");
            assert_eq!(cue(answered(kind, false)), no, "{kind:?}");
            assert_eq!(Occasion::LifeChoice(ask(kind)).name(), "life_choice");
        }
    }

    #[test]
    fn a_background_cue_carries_its_length() {
        let cue = |k, h| {
            kind_cue(
                k,
                Duration::hours(h),
                1,
                &PersonaTraits::default(),
                None,
                false,
            )
        };
        assert_eq!(
            cue(EventKind::Sick, 30),
            "（你生病了，大概要 30 小时才会好。）"
        );
        assert_eq!(
            cue(EventKind::Hospitalized, 72),
            "（你刚住进医院，大概要住 3 天。）"
        );
        assert_eq!(
            cue(EventKind::PostSurgery, 120),
            "（你刚做完一场手术，大概要恢复 5 天。）"
        );
        assert_eq!(
            cue(EventKind::BusinessTrip, 24),
            "（你刚出发去外地出差，要待 24 小时。）"
        );
        assert_eq!(
            cue(EventKind::ShortTrip, 48),
            "（你刚出发去短途旅行，要玩 2 天。）"
        );
        assert_eq!(
            cue(EventKind::LongTrip, 168),
            "（你刚出发去长途旅行，要去 7 天。）"
        );
        assert_eq!(
            cue(EventKind::HometownVisit, 72),
            "（你刚动身回老家，要待 3 天。）"
        );
    }
}

/// A stored row's id as the frames carry it: the ULID string of the same
/// 128 bits.
pub(crate) fn frame_message_id(id: Uuid) -> String {
    ulid_string(Ulid::from(id))
}

/// The `done` of a stored proactive row.
fn done_frame(
    row: &ChatMessage,
    usage: Option<serde_json::Value>,
    generation_id: Option<String>,
) -> ProtocolFrame {
    ProtocolFrame::ProactiveDone {
        message_id: frame_message_id(row.id),
        truncated: false,
        usage,
        generation_id,
        sent_at: row.sent_at,
        occasion: crate::routes::session_open::GreetingDto::from(row.clone()).occasion,
    }
}

/// The frames for a proactive row that is already stored (a replayed key):
/// `meta`, its whole content as one `delta`, `done`, `image_request` when
/// given, `final`.
pub(crate) fn replay_frames(
    row: &ChatMessage,
    image_request: Option<ProtocolFrame>,
) -> Vec<ProtocolFrame> {
    let message_id = frame_message_id(row.id);
    let meta = row.metadata.as_ref();
    let mut frames = vec![
        ProtocolFrame::Meta {
            message_id: message_id.clone(),
            action_type: FrameActionType::Proactive,
            model: None,
            continues_from: None,
            speaker_session_id: None,
            image_withheld: false,
        },
        ProtocolFrame::Delta {
            message_id,
            content: row.content.clone(),
        },
        done_frame(row, None, row.generation_id.clone()),
    ];
    frames.extend(image_request);
    frames.push(build_final_frame(
        false,
        meta.and_then(|m| m.get("prompt_traits"))
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        meta.and_then(|m| m.get("tier"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        0,
        0,
        Vec::new(),
        Vec::new(),
    ));
    frames
}

/// The `final` of a stream that generated nothing and replays nothing.
pub(crate) fn bare_final(tier: Option<String>) -> ProtocolFrame {
    build_final_frame(false, None, tier, 0, 0, Vec::new(), Vec::new())
}

fn error_frame(
    code: StreamErrorCode,
    retryable: bool,
    message: &str,
    upstream_status: Option<u16>,
    provider_code: Option<String>,
) -> ProtocolFrame {
    ProtocolFrame::Error {
        code,
        retryable,
        message: message.into(),
        user_message: match code {
            StreamErrorCode::Internal => "服务出现问题，请稍后再试",
            StreamErrorCode::Superseded => "已有更新的消息",
            _ => "AI 服务暂时不可用，稍后再试",
        }
        .into(),
        upstream_status,
        provider_code,
    }
}

/// [`greet`] as a stream of frames (spec
/// 2026-11-10-proactive-reply-streaming-design.md §4–§5): `meta` → `delta`…
/// → `done` → `image_request`? → `final`; `final` alone for a blank reply; a
/// terminal `error` when the chain fails or the insert yields. Same prompt,
/// same chain and same inserts as `greet`; the row is stored before `done`,
/// under the id `meta` announced. Nothing here outlives the stream: dropping
/// it drops the generation.
///
/// `fixed_retryable` pins every error's `retryable`, for a caller whose
/// request cannot be made again.
pub(crate) fn greet_stream(
    state: AppState,
    g: Greeting,
    fixed_retryable: Option<bool>,
) -> impl futures_util::Stream<Item = ProtocolFrame> + Send + 'static {
    async_stream::stream! {
        let retryable = |r: bool| fixed_retryable.unwrap_or(r);
        let prep = match prepare(&state, &g).await {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(session_id = %g.session_id, "proactive stream: prepare failed: {e}");
                yield error_frame(StreamErrorCode::Internal, retryable(false), "internal error", None, None);
                return;
            }
        };
        let id: Uuid = g.message_id.unwrap_or_else(|| Ulid::new().into());
        let message_id = frame_message_id(id);
        let display = state.model_config.display_override(CHAT_TASK);
        let chain = crate::byok::reply_chain(&prep.chat_req, None);
        let mut failures: Vec<AttemptFailure> = Vec::new();
        // The hop that served: its index, raw text, usage and generation id.
        let mut served = None;

        for (idx, hop) in chain.iter().enumerate() {
            let bare = bare_model_id(&hop.slug);
            let mut scrubber = eros_engine_llm::stream_scrub::StreamScrubber::new(
                &state.output_regex,
                &bare,
            );
            let mut acc = String::new();
            // Scrubbed text not yet sent: `meta` waits for its first
            // non-whitespace character.
            let mut held = String::new();
            let mut meta_sent = false;
            let mut usage = None;
            let mut generation_id = None;
            // The model this hop's frames named: `served_model` beside the
            // configured entry.
            let mut frame_model: Option<String> = None;
            let mut failed = false;
            let attempt_started = std::time::Instant::now();
            let mut first_token_ms: Option<u64> = None;

            match tokio::time::timeout(
                state.model_config.open_timeout(),
                state.openrouter.execute_stream_as(&prep.chat_req, &hop.slug),
            )
            .await
            {
                Ok(Ok(mut upstream)) => {
                    use futures_util::StreamExt as _;
                    let total_cap = state.model_config.deadline("chat_companion");
                    let deadline = tokio::time::Instant::now() + total_cap;
                    loop {
                        let chunk = match tokio::time::timeout_at(deadline, upstream.next()).await {
                            Ok(Some(Ok(c))) => c,
                            Ok(Some(Err(e))) => {
                                tracing::warn!("proactive stream: upstream chunk err: {e}");
                                failures.push(AttemptFailure::from_llm_error(CHAT_TASK, &hop.audit, &e));
                                failed = true;
                                break;
                            }
                            Ok(None) => break,
                            Err(_) => {
                                failures.push(gateway_timeout(
                                    &hop.audit,
                                    eros_engine_llm::failure::GatewayKind::TotalTimeout,
                                ));
                                failed = true;
                                break;
                            }
                        };
                        // Her reasoning goes out as it comes, ahead of `meta`
                        // when it precedes any visible text.
                        if let Some(content) = chunk.reasoning {
                            yield ProtocolFrame::Reasoning {
                                message_id: Some(message_id.clone()),
                                content,
                            };
                        }
                        if let Some(content) = chunk.content {
                            first_token_ms.get_or_insert_with(|| {
                                crate::pipeline::elapsed_ms(attempt_started)
                            });
                            acc.push_str(&content);
                            held.push_str(&scrubber.push(&content));
                            if !held.trim().is_empty() {
                                if !meta_sent {
                                    meta_sent = true;
                                    yield ProtocolFrame::Meta {
                                        message_id: message_id.clone(),
                                        action_type: FrameActionType::Proactive,
                                        model: hop_display(hop, display.as_ref(), &bare),
                                        continues_from: None,
                                        speaker_session_id: None, image_withheld: false, };
                                }
                                yield ProtocolFrame::Delta {
                                    message_id: message_id.clone(),
                                    content: std::mem::take(&mut held),
                                };
                            } else if meta_sent && !held.is_empty() {
                                yield ProtocolFrame::Delta {
                                    message_id: message_id.clone(),
                                    content: std::mem::take(&mut held),
                                };
                            }
                        }
                        if chunk.usage.is_some() {
                            usage = chunk.usage;
                        }
                        if chunk.generation_id.is_some() {
                            generation_id = chunk.generation_id;
                        }
                        if chunk.model.is_some() {
                            frame_model = chunk.model;
                        }
                    }
                }
                Ok(Err(e)) => {
                    tracing::warn!("proactive stream: upstream open err: {e}");
                    failures.push(AttemptFailure::from_llm_error(CHAT_TASK, &hop.audit, &e));
                    failed = true;
                }
                Err(_) => {
                    failures.push(gateway_timeout(
                        &hop.audit,
                        eros_engine_llm::failure::GatewayKind::OpenTimeout,
                    ));
                    failed = true;
                }
            }
            let duration_ms = crate::pipeline::elapsed_ms(attempt_started);
            // Undecoded byte-level BPE (issue #84) is a failed hop, as in
            // `execute`.
            let garbled = !failed && eros_engine_llm::byte_bpe::looks_byte_garbled(&acc);
            if garbled {
                tracing::error!(model = %hop.audit, "proactive stream: byte-BPE garbled completion");
            }
            if failed || garbled {
                if !meta_sent {
                    continue;
                }
                // Her text has gone out: no other model may take over.
                let (code, r, upstream_status, provider_code) = if garbled {
                    (StreamErrorCode::UpstreamUnavailable, true, None, None)
                } else {
                    error_frame_fields_from_last(&failures)
                };
                yield error_frame(code, retryable(r), "generation failed mid-reply", upstream_status, provider_code);
                return;
            }

            held.push_str(&scrubber.finish());
            if !held.trim().is_empty() && !meta_sent {
                meta_sent = true;
                yield ProtocolFrame::Meta {
                    message_id: message_id.clone(),
                    action_type: FrameActionType::Proactive,
                    model: hop_display(hop, display.as_ref(), &bare),
                    continues_from: None,
                    speaker_session_id: None, image_withheld: false, };
            }
            if meta_sent && !held.is_empty() {
                yield ProtocolFrame::Delta {
                    message_id: message_id.clone(),
                    content: held,
                };
            }
            served = Some((
                idx,
                bare,
                hop.audit.clone(),
                frame_model,
                acc,
                usage,
                generation_id,
                first_token_ms,
                duration_ms,
            ));
            break;
        }

        let Some((idx, bare, model, frame_model, acc, usage, generation_id, first_token_ms, duration_ms)) =
            served
        else {
            tracing::warn!(
                session_id = %g.session_id,
                occasion = g.occasion.name(),
                "proactive stream: companion chain exhausted"
            );
            let (code, r, upstream_status, provider_code) = error_frame_fields_from_last(&failures);
            yield error_frame(code, retryable(r), "all models failed", upstream_status, provider_code);
            return;
        };
        let usage_full = usage.as_ref().and_then(|u| serde_json::to_value(u).ok());
        let generation_id = record_generation(
            &state.pool,
            GenerationRecord {
                task: CHAT_TASK,
                session_id: Some(g.session_id),
                generation_id: generation_id.as_deref(),
                model: Some(model.as_str()),
                served_model: frame_model.as_deref(),
                usage: usage_full.as_ref(),
                first_token_ms,
                duration_ms: Some(duration_ms),
            },
        )
        .await;
        let (llm_attempts, gateway_errors) = split_failures_typed(&failures);
        let final_frame = build_final_frame(
            false,
            Some(prep.injected_tags.clone()),
            g.tier.clone(),
            idx as u32,
            0,
            llm_attempts,
            gateway_errors,
        );
        let stripped = apply_output_regex(&state.output_regex, &bare, &acc);
        let content = stripped.cleaned.trim();
        if content.is_empty() {
            tracing::warn!(
                session_id = %g.session_id,
                occasion = g.occasion.name(),
                "proactive stream: blank reply, nothing written"
            );
            yield final_frame;
            return;
        }

        let session_id = g.session_id;
        let stored = match store(&state, g, &prep, id, content, generation_id.clone(), &failures).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(%session_id, "proactive stream: store failed: {e}");
                yield error_frame(StreamErrorCode::Internal, retryable(false), "internal error", None, None);
                return;
            }
        };
        let Some(row) = stored.row else {
            yield error_frame(
                StreamErrorCode::Superseded,
                false,
                "a newer message landed first",
                None,
                None,
            );
            return;
        };
        let mut wire_usage = usage_full;
        crate::routes::companion::filter_usage_keys(
            &mut wire_usage,
            &state.config.openrouter_usage_hidden_keys,
        );
        yield done_frame(&row, wire_usage, generation_id);
        if let Some((composed_prompt, aspect_ratio)) = stored.picture {
            yield build_image_request_frame(
                message_id,
                &composed_prompt,
                ImageRef::Face,
                aspect_ratio.as_deref(),
            );
        }
        yield final_frame;
    }
}

fn gateway_timeout(model: &str, kind: eros_engine_llm::failure::GatewayKind) -> AttemptFailure {
    AttemptFailure::Gateway(eros_engine_llm::failure::GatewayError {
        task: CHAT_TASK.to_string(),
        model: Some(model.to_string()),
        kind,
        message: "stream timeout".into(),
    })
}

/// `greet_stream` against a streamed upstream (spec
/// 2026-11-10-proactive-reply-streaming-design.md §4–§5).
#[cfg(test)]
mod stream_tests {
    use super::*;
    use futures_util::StreamExt as _;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use std::sync::Arc;
    use wiremock::matchers::{body_partial_json, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::pipeline::stream::ProtocolFrame;
    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{seed_genome, seed_instance, seed_session};
    use crate::routes::companion_stream::resolve_text_turn;

    /// An upstream SSE body: one content chunk per entry, then `[DONE]`.
    fn sse(chunks: &[&str]) -> String {
        let mut body = String::new();
        for c in chunks {
            body.push_str(&format!(
                "data: {}\n\n",
                json!({"id": "gen-s", "model": "served", "choices": [{"delta": {"content": c}}]})
            ));
        }
        body.push_str("data: [DONE]\n\n");
        body
    }

    async fn mount(mock: &MockServer, model: &str, template: ResponseTemplate) {
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": model})))
            .respond_with(template)
            .mount(mock)
            .await;
    }

    fn streamed(body: String) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
    }

    fn state_for(pool: PgPool, mock_uri: &str) -> AppState {
        let mut state = test_state(pool);
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"primary\"\nfallback = [\"backup\"]\n",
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

    /// A `just_opened` greeting for a fresh session, `since` an hour ago.
    async fn greeting(state: &AppState) -> Greeting {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(&state.pool, "Aria").await;
        let instance_id = seed_instance(&state.pool, genome_id, user_id).await;
        let session_id = seed_session(&state.pool, user_id, instance_id).await;
        let (_s, persona, _i) = resolve_text_turn(state, session_id, user_id, "test")
            .await
            .unwrap();
        Greeting {
            session_id,
            user_id,
            instance_id,
            persona,
            now: NowContext::default(),
            occasion: Occasion::JustOpened {
                open_key: "k1".into(),
            },
            recall_query: String::new(),
            since: Utc::now() - chrono::Duration::hours(1),
            tier: None,
            prompt_traits: Vec::new(),
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            audit: None,
            metadata: serde_json::Map::new(),
            message_id: None,
            image: None,
            placed: None,
        }
    }

    async fn run(state: &AppState, g: Greeting, fixed: Option<bool>) -> Vec<Value> {
        greet_stream(state.clone(), g, fixed)
            .map(|f: ProtocolFrame| serde_json::to_value(f).unwrap())
            .collect()
            .await
    }

    fn types(frames: &[Value]) -> Vec<&str> {
        frames.iter().map(|f| f["type"].as_str().unwrap()).collect()
    }

    fn deltas(frames: &[Value]) -> String {
        frames
            .iter()
            .filter(|f| f["type"] == "delta")
            .map(|f| f["content"].as_str().unwrap())
            .collect()
    }

    async fn proactive_rows(pool: &PgPool, session_id: Uuid) -> Vec<(Uuid, String)> {
        sqlx::query_as(
            "SELECT id, content FROM engine.chat_messages \
             WHERE session_id = $1 AND assistant_action_type = 'proactive'",
        )
        .bind(session_id)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_happy_path_orders_frames_and_stores_under_meta_id(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["你来", "啦", "～"]))).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;
        let session_id = g.session_id;

        let frames = run(&state, g, None).await;
        assert_eq!(
            types(&frames),
            ["meta", "delta", "delta", "delta", "done", "final"]
        );
        assert_eq!(frames[0]["action_type"], "proactive");
        let meta_id = frames[0]["message_id"].as_str().unwrap();
        let rows = proactive_rows(&pool, session_id).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].0,
            Uuid::from(Ulid::from_string(meta_id).unwrap()),
            "stored under the id meta announced"
        );
        assert_eq!(rows[0].1, "你来啦～");
        assert_eq!(deltas(&frames).trim(), rows[0].1);
        let done = &frames[4];
        assert_eq!(done["message_id"], meta_id);
        assert_eq!(done["occasion"], "just_opened");
        assert_eq!(done["truncated"], false);
        assert!(done["sent_at"].is_string());
        assert_eq!(frames[5]["retries_chat"], 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_sends_the_messages_tone_rule(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["你来啦"]))).await;
        let mut state = state_for(pool.clone(), &mock.uri());
        state.openrouter = Arc::new((*state.openrouter).clone().with_openrouter_body_rules(vec![
            eros_engine_llm::model_config::BodyRule {
                tasks: None,
                tones: Some(vec!["default".into()]),
                models: None,
                params: json!({"marker": "d"}).as_object().unwrap().clone(),
            },
        ]));
        let g = greeting(&state).await;
        run(&state, g, None).await;
        let body: serde_json::Value =
            serde_json::from_slice(&mock.received_requests().await.unwrap()[0].body).unwrap();
        assert_eq!(
            body["marker"], "d",
            "an untoned message reads as default: {body}"
        );
    }

    /// Her `angry` ask is `emotional` while that tone is on, never `erotic`,
    /// and an ordinary message with it off; the `unprotected` one has no tone
    /// of its own. Its choice row keeps the variant.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_angry_ask_is_emotional(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["来不来"]))).await;
        for (variant, emotional, want) in [
            (SleepVariant::Angry, "1.0", Some("emotional")),
            (SleepVariant::Angry, "0.0", None),
            (SleepVariant::Unprotected, "1.0", None),
        ] {
            let mut state = state_for(pool.clone(), &mock.uri());
            state.model_config = Arc::new(
                eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                    "[tasks.chat_companion]\nmodel = \"primary\"\n\
                     tones = {{ emotional = {emotional}, erotic = 1.0 }}\n"
                ))
                .unwrap(),
            );
            let mut g = greeting(&state).await;
            g.affinity_scope = eros_engine_core::scope::AffinityScope::full();
            g.occasion = Occasion::LifeChoice(LifeChoiceCue::Ask {
                kind: LifeChoiceKind::SleepTogether,
                variant: Some(variant),
                anchor_seen: None,
            });
            let session_id = g.session_id;
            run(&state, g, None).await;
            let (stored, tone): (Option<String>, Option<String>) = sqlx::query_as(
                "SELECT c.variant, m.metadata->>'tone' FROM engine.life_choices c \
                   JOIN engine.chat_messages m ON m.id = c.message_id \
                  WHERE c.session_id = $1",
            )
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(stored.as_deref(), Some(variant.as_str()));
            assert_eq!(tone.as_deref(), want, "{variant:?} at {emotional}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_forwards_reasoning_with_the_message_id(pool: PgPool) {
        let mock = MockServer::start().await;
        let body = format!(
            "data: {}\n\n{}",
            json!({"id": "gen-s", "model": "served", "choices": [{"delta": {"reasoning": "想想"}}]}),
            sse(&["你来啦"])
        );
        mount(&mock, "primary", streamed(body)).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;
        let frames = run(&state, g, None).await;
        assert_eq!(
            types(&frames),
            ["reasoning", "meta", "delta", "done", "final"]
        );
        assert_eq!(frames[0]["content"], "想想");
        assert_eq!(frames[0]["message_id"], frames[1]["message_id"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_whitespace_first_chunk_delays_meta(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["\n", "hi"]))).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;

        let frames = run(&state, g, None).await;
        assert_eq!(types(&frames), ["meta", "delta", "done", "final"]);
        assert_eq!(deltas(&frames), "\nhi");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_blank_reply_is_final_alone(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&[" ", "\n"]))).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;
        let session_id = g.session_id;

        let frames = run(&state, g, None).await;
        assert_eq!(types(&frames), ["final"]);
        assert!(proactive_rows(&pool, session_id).await.is_empty());
        assert_eq!(
            mock.received_requests().await.unwrap().len(),
            1,
            "a blank reply does not try the next model"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_falls_back_before_first_delta(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", ResponseTemplate::new(500)).await;
        mount(&mock, "backup", streamed(sse(&["在呢"]))).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;
        let session_id = g.session_id;

        let frames = run(&state, g, None).await;
        assert_eq!(types(&frames), ["meta", "delta", "done", "final"]);
        let last = frames.last().unwrap();
        assert_eq!(last["retries_chat"], 1);
        assert_eq!(last["llm_attempts"].as_array().unwrap().len(), 1);
        assert_eq!(proactive_rows(&pool, session_id).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_error_after_delta_stores_nothing(pool: PgPool) {
        let mock = MockServer::start().await;
        let body = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": "我刚"}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "error"}],
                   "error": {"code": 502, "message": "upstream died"}}),
        );
        mount(&mock, "primary", streamed(body)).await;
        mount(&mock, "backup", streamed(sse(&["不该用到"]))).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;
        let session_id = g.session_id;

        let frames = run(&state, g, None).await;
        assert_eq!(types(&frames), ["meta", "delta", "error"]);
        assert!(proactive_rows(&pool, session_id).await.is_empty());
        assert_eq!(
            mock.received_requests().await.unwrap().len(),
            1,
            "no fallback once text has gone out"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_chain_exhausted_is_error(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", ResponseTemplate::new(500)).await;
        mount(&mock, "backup", ResponseTemplate::new(503)).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;
        let session_id = g.session_id;

        let frames = run(&state, g, None).await;
        assert_eq!(types(&frames), ["error"]);
        assert_eq!(frames[0]["code"], "upstream_unavailable");
        assert_eq!(frames[0]["upstream_status"], 503);
        assert_eq!(frames[0]["retryable"], true);
        assert!(proactive_rows(&pool, session_id).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_fixed_retryable_pins_error(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", ResponseTemplate::new(500)).await;
        mount(&mock, "backup", ResponseTemplate::new(503)).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;

        let frames = run(&state, g, Some(false)).await;
        assert_eq!(types(&frames), ["error"]);
        assert_eq!(frames[0]["retryable"], false);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_superseded_when_insert_yields(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["你来啦"]))).await;
        let state = state_for(pool.clone(), &mock.uri());
        let g = greeting(&state).await;
        let session_id = g.session_id;
        // A user message landed after the request began.
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '在吗', $2)",
        )
        .bind(session_id)
        .bind(g.since + chrono::Duration::minutes(1))
        .execute(&pool)
        .await
        .unwrap();

        let frames = run(&state, g, None).await;
        assert_eq!(types(&frames), ["meta", "delta", "error"]);
        let err = frames.last().unwrap();
        assert_eq!(err["code"], "superseded");
        assert_eq!(err["retryable"], false);
        assert!(proactive_rows(&pool, session_id).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_uses_the_callers_message_id(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["你来啦"]))).await;
        let state = state_for(pool.clone(), &mock.uri());
        let mut g = greeting(&state).await;
        let id: Uuid = Ulid::new().into();
        g.message_id = Some(id);
        let session_id = g.session_id;

        let frames = run(&state, g, None).await;
        assert_eq!(frames[0]["message_id"], frame_message_id(id));
        assert_eq!(proactive_rows(&pool, session_id).await[0].0, id);
    }

    /// A rule that can only be judged on the whole reply makes the scrubber
    /// hold everything until the stream ends: the text still goes out, after
    /// `meta` and before `done`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn stream_sends_text_the_scrubber_held_to_the_end(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["想", "你了"]))).await;
        let mut state = state_for(pool.clone(), &mock.uri());
        let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(
            r#"
            [tasks.chat_companion]
            model = "primary"

            [[tasks.chat_companion.output_regex]]
            models = ["primary"]
            pattern = '^\s*\[[^\]]*\]\s*$'
            "#,
        )
        .unwrap();
        state.output_regex = Arc::new(cfg.compile_output_regex().unwrap());
        state.model_config = Arc::new(cfg);
        let g = greeting(&state).await;
        let session_id = g.session_id;

        let frames = run(&state, g, None).await;
        let kinds = types(&frames);
        assert_eq!(kinds.first(), Some(&"meta"));
        assert_eq!(&kinds[kinds.len() - 2..], ["done", "final"]);
        assert_eq!(deltas(&frames), "想你了");
        assert_eq!(proactive_rows(&pool, session_id).await[0].1, "想你了");
    }

    /// Spec 2026-11-28-wardrobe-steward-design.md §5.1: the steward dresses
    /// an event's picture that nothing else has dressed; an outfit, or a
    /// strip event, dresses her without it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn steward_dresses_an_event_picture(pool: PgPool) {
        let answer = |content: &str| {
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-x", "model": "served",
                "choices": [{"message": {"content": content}}],
            }))
        };
        for (kind, outfit, steward_calls) in [
            (EventKind::TakingSelfie, None, 1),
            (EventKind::TakingSelfie, Some("红色旗袍"), 0),
            (EventKind::Strip, None, 0),
        ] {
            let mock = MockServer::start().await;
            mount(&mock, "primary", streamed(sse(&["刚拍的，好看吗"]))).await;
            mount(
                &mock,
                "composer",
                answer(r#"{"prompt":"she smiles at the camera","caption":"自拍"}"#),
            )
            .await;
            mount(&mock, "steward", answer("米色开衫")).await;
            let mut state = state_for(pool.clone(), &mock.uri());
            state.model_config = Arc::new(
                eros_engine_llm::model_config::ModelConfig::from_toml_str(
                    "[tasks.chat_companion]\nmodel = \"primary\"\n\
                     [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\n\
                     filter_prompt = \"COMPOSE\"\n\
                     [tasks.pde_wardrobe]\nmodel = \"steward\"\nfilter_prompt = \"DRESS\"\n",
                )
                .unwrap(),
            );
            let g = Greeting {
                occasion: Occasion::Event {
                    event_key: "k1".into(),
                    kind,
                    lasts: chrono::Duration::minutes(30),
                    background: None,
                    on_period: false,
                    image: Some(ImageReplyParams::default()),
                    outfit: outfit.map(String::from),
                },
                ..greeting(&state).await
            };

            let frames = run(&state, g, None).await;
            assert!(
                types(&frames).contains(&"image_request"),
                "{kind:?} {outfit:?}: {frames:?}"
            );
            let bodies: Vec<Value> = mock
                .received_requests()
                .await
                .unwrap()
                .iter()
                .map(|r| serde_json::from_slice(&r.body).unwrap())
                .collect();
            let steward = bodies.iter().filter(|b| b["model"] == "steward").count();
            assert_eq!(steward, steward_calls, "{kind:?} {outfit:?}");
            if steward_calls == 1 {
                let composer = bodies
                    .iter()
                    .find(|b| b["model"] == "composer")
                    .expect("the composer ran");
                let payload = composer["messages"].as_array().unwrap().last().unwrap()["content"]
                    .as_str()
                    .unwrap();
                assert!(payload.contains("[此刻穿着]\n米色开衫\n"), "{payload}");
            }
        }
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §6.2, §6.4: the
    /// picture of an event message writes her outfit, and a reply after it
    /// carries the outfit the steward dressed.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_picture_writes_the_outfit_and_a_reply_carries_it(pool: PgPool) {
        let answer = |content: &str| {
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-x", "model": "served",
                "choices": [{"message": {"content": content}}],
            }))
        };
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["刚拍的，好看吗"]))).await;
        mount(
            &mock,
            "composer",
            answer(r#"{"prompt":"she smiles at the camera","caption":"自拍"}"#),
        )
        .await;
        mount(&mock, "steward", answer("米色开衫")).await;
        let mut state = state_for(pool.clone(), &mock.uri());
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"primary\"\n\
                 [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\n\
                 filter_prompt = \"COMPOSE\"\n\
                 [tasks.pde_wardrobe]\nmodel = \"steward\"\nfilter_prompt = \"DRESS\"\n",
            )
            .unwrap(),
        );
        let g = Greeting {
            occasion: Occasion::Event {
                event_key: "k1".into(),
                kind: EventKind::TakingSelfie,
                lasts: chrono::Duration::minutes(30),
                background: None,
                on_period: false,
                image: Some(ImageReplyParams::default()),
                outfit: None,
            },
            ..greeting(&state).await
        };
        let instance = g.instance_id;

        let frames = run(&state, g, None).await;
        assert!(types(&frames).contains(&"image_request"), "{frames:?}");
        assert_eq!(
            crate::pipeline::scene::test_support::outfit_row(&pool, instance)
                .await
                .unwrap()
                .1
                .as_deref(),
            Some("steward")
        );
        // A 1:1 turn a minute later reads it as the outfit its reply carries.
        let before = crate::pipeline::scene::before(
            &state,
            instance,
            None,
            Utc::now() + chrono::Duration::minutes(1),
        )
        .await;
        let facts = crate::pipeline::turn::TurnFacts {
            before,
            ..Default::default()
        };
        assert_eq!(facts.carried_outfit(true), Some("米色开衫"));
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §7: her
    /// message in the cooldown of an fkk jog shows the outfit she carries as
    /// it is, for a romance-compatible pair too.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_message_in_an_fkk_jogs_cooldown_carries_her_outfit_as_it_is(pool: PgPool) {
        let state = state_for(pool.clone(), "http://127.0.0.1:9");
        let half = crate::prompt::half_undressed("女仆装");
        for compatible in [true, false] {
            let now = Utc::now();
            let g = Greeting {
                now: NowContext {
                    now,
                    ..Default::default()
                },
                affinity_scope: if compatible {
                    AffinityScope::full()
                } else {
                    AffinityScope::default()
                },
                ..greeting(&state).await
            };
            let asked: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
                 VALUES ($1, 'user', '', $2) RETURNING id",
            )
            .bind(g.session_id)
            .bind(json!({"action": {"type": "jog_together", "fkk": true, "response": "accept"}}))
            .fetch_one(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at, message_id) \
                 VALUES ($1, $2, 'k', 'jogging_together', now() - interval '10 minutes', \
                         now() + interval '50 minutes', $3)",
            )
            .bind(g.instance_id)
            .bind(g.session_id)
            .bind(asked)
            .execute(&pool)
            .await
            .unwrap();
            crate::pipeline::scene::test_support::seed_picture(
                &pool,
                g.instance_id,
                "女仆装",
                Some("engine"),
                Some("maid"),
                now - chrono::Duration::minutes(5),
            )
            .await;

            let prep = prepare(&state, &g).await.unwrap();
            let system = prep
                .chat_req
                .messages
                .iter()
                .filter(|m| m.role == "system")
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(system.contains("- 此刻的穿着：女仆装"), "{system}");
            assert!(!system.contains(&half), "{compatible}: {system}");
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-
    /// thunder-design.md §6.2: her own message while she changes clothes
    /// carries her outfit half undone, for any pair; while she does her
    /// makeup only without `decorum: love`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_message_while_she_changes_or_does_her_makeup_is_half_undone(pool: PgPool) {
        let state = state_for(pool.clone(), "http://127.0.0.1:9");
        let half = crate::prompt::half_undressed("女仆装");
        for (kind, compatible, decorum, undone) in [
            ("changing_clothes", true, None, true),
            ("changing_clothes", false, None, true),
            ("changing_clothes", false, Some("love"), true),
            ("doing_makeup", false, None, true),
            ("doing_makeup", false, Some("love"), false),
        ] {
            let now = Utc::now();
            let mut g = Greeting {
                now: NowContext {
                    now,
                    ..Default::default()
                },
                affinity_scope: if compatible {
                    AffinityScope::full()
                } else {
                    AffinityScope::default()
                },
                ..greeting(&state).await
            };
            if let Some(d) = decorum {
                g.persona.genome.art_metadata = json!({ "decorum": d });
            }
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, 'k', $3, now() - interval '10 minutes', \
                         now() + interval '20 minutes')",
            )
            .bind(g.instance_id)
            .bind(g.session_id)
            .bind(kind)
            .execute(&pool)
            .await
            .unwrap();
            crate::pipeline::scene::test_support::seed_picture(
                &pool,
                g.instance_id,
                "女仆装",
                Some("engine"),
                Some("maid"),
                now - chrono::Duration::minutes(5),
            )
            .await;

            let prep = prepare(&state, &g).await.unwrap();
            let system = prep
                .chat_req
                .messages
                .iter()
                .filter(|m| m.role == "system")
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let case = format!("{kind} {compatible} {decorum:?}");
            if undone {
                assert!(
                    system.contains(&format!("- 此刻的穿着：{half}")),
                    "{case}: {system}"
                );
            } else {
                assert!(system.contains("- 此刻的穿着：女仆装"), "{case}: {system}");
                assert!(!system.contains(&half), "{case}: {system}");
            }
        }
    }

    /// An event message for a fresh instance whose scene state holds the
    /// place `在公司加班`, stored `mins` minutes before the message, under
    /// `scene_tasks` beside `chat_companion`: the `primary` system prompt, and
    /// how many requests reached the `director` and the `secretary`.
    async fn event_message_with_place(
        pool: &PgPool,
        scene_tasks: &str,
        mins: i64,
    ) -> (String, usize) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["刚拍的，好看吗"]))).await;
        for model in ["director", "secretary"] {
            mount(
                &mock,
                model,
                ResponseTemplate::new(200).set_body_json(json!({
                    "id": "gen-x", "model": "served",
                    "choices": [{"message": {"content": "在公司加班"}}],
                })),
            )
            .await;
        }
        let mut state = state_for(pool.clone(), &mock.uri());
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_companion]\nmodel = \"primary\"\n{scene_tasks}"
            ))
            .unwrap(),
        );
        let g = Greeting {
            occasion: Occasion::Event {
                event_key: "k1".into(),
                kind: EventKind::TakingSelfie,
                lasts: chrono::Duration::minutes(30),
                background: None,
                on_period: false,
                image: None,
                outfit: None,
            },
            ..greeting(&state).await
        };
        crate::pipeline::scene::test_support::seed_place(
            pool,
            g.instance_id,
            "在公司加班",
            g.now.now - chrono::Duration::minutes(mins),
        )
        .await;

        let frames = run(&state, g, None).await;
        assert!(types(&frames).contains(&"done"), "{frames:?}");
        let bodies: Vec<Value> = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        let system = bodies
            .iter()
            .find(|b| b["model"] == "primary")
            .expect("the reply was asked for")["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "system")
            .map(|m| m["content"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let scene_calls = bodies
            .iter()
            .filter(|b| b["model"] == "director" || b["model"] == "secretary")
            .count();
        (system, scene_calls)
    }

    /// Spec 2026-12-03-scene-director-and-secretary-design.md §8, spec
    /// 2026-12-04-turn-facts-and-scene-state-design.md §6.4: a message she
    /// sends on her own carries the stored place as `刚才所在` while the
    /// director is on and the place is within the window, and asks neither
    /// the director nor the secretary.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_message_carries_the_stored_place(pool: PgPool) {
        const SECRETARY: &str = "[tasks.scene_extraction]\nmodel = \"secretary\"\n\
                                 filter_prompt = \"NOTE\"\n";
        let on = format!(
            "[tasks.pde_scene]\nmodel = \"director\"\nfilter_prompt = \"PLACE\"\n{SECRETARY}"
        );
        for (tasks, mins, carried) in [
            (on.as_str(), 10, true),
            (on.as_str(), 46, false),
            (SECRETARY, 10, false),
        ] {
            let (system, scene_calls) = event_message_with_place(&pool, tasks, mins).await;
            let why = format!(
                "{mins} minutes old, director {}: {system}",
                tasks.contains("pde_scene")
            );
            if carried {
                assert!(system.contains("- 刚才所在：在公司加班"), "{why}");
            } else {
                assert!(!system.contains("刚才所在"), "{why}");
            }
            assert!(!system.contains("此刻所在"), "{why}");
            assert_eq!(scene_calls, 0, "{mins} minutes old");
        }
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §4.6: an event
    /// message's picture carries `[刚才所在]` when its text carries `刚才所在`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_picture_carries_the_place_its_text_carries(pool: PgPool) {
        let mock = MockServer::start().await;
        mount(&mock, "primary", streamed(sse(&["刚拍的，好看吗"]))).await;
        mount(
            &mock,
            "composer",
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-x", "model": "served",
                "choices": [{"message": {
                    "content": r#"{"prompt":"she smiles at the camera","caption":"自拍"}"#
                }}],
            })),
        )
        .await;
        let mut state = state_for(pool.clone(), &mock.uri());
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"primary\"\n\
                 [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\n\
                 filter_prompt = \"COMPOSE\"\n\
                 [tasks.pde_scene]\nmodel = \"director\"\nfilter_prompt = \"PLACE\"\n\
                 [tasks.scene_extraction]\nmodel = \"secretary\"\nfilter_prompt = \"NOTE\"\n",
            )
            .unwrap(),
        );
        let g = Greeting {
            occasion: Occasion::Event {
                event_key: "k1".into(),
                kind: EventKind::TakingSelfie,
                lasts: chrono::Duration::minutes(30),
                background: None,
                on_period: false,
                image: Some(ImageReplyParams::default()),
                outfit: None,
            },
            ..greeting(&state).await
        };
        crate::pipeline::scene::test_support::seed_place(
            &pool,
            g.instance_id,
            "在地铁上",
            g.now.now - chrono::Duration::minutes(10),
        )
        .await;

        let frames = run(&state, g, None).await;
        assert!(types(&frames).contains(&"image_request"), "{frames:?}");
        let bodies: Vec<Value> = mock
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        let messages = |model: &str| {
            bodies
                .iter()
                .find(|b| b["model"] == model)
                .unwrap_or_else(|| panic!("{model} was asked"))["messages"]
                .as_array()
                .unwrap()
                .clone()
        };
        let reply = messages("primary")
            .iter()
            .filter(|m| m["role"] == "system")
            .map(|m| m["content"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let composer = messages("composer").last().unwrap()["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(reply.contains("- 刚才所在：在地铁上"), "{reply}");
        assert!(composer.contains("[刚才所在]\n在地铁上"), "{composer}");
        // The reply's `正在经历` reads the stored events only: the event the
        // message starts is not in it as 「（刚开始）」 (§4.6).
        assert!(!reply.contains("（刚开始）"), "{reply}");
    }

    #[test]
    fn replay_frames_carry_the_stored_row() {
        let id: Uuid = Ulid::new().into();
        let sent_at = Utc::now();
        let row: ChatMessage = serde_json::from_value(json!({
            "id": id,
            "session_id": Uuid::new_v4(),
            "role": "assistant",
            "content": "中秋快乐",
            "sent_at": sent_at,
            "metadata": {"proactive": "holiday", "tier": "plus"},
        }))
        .unwrap();
        let frames: Vec<Value> = replay_frames(&row, None)
            .into_iter()
            .map(|f| serde_json::to_value(f).unwrap())
            .collect();
        assert_eq!(types(&frames), ["meta", "delta", "done", "final"]);
        assert_eq!(frames[0]["message_id"], frame_message_id(id));
        assert_eq!(frames[0]["action_type"], "proactive");
        assert_eq!(frames[1]["content"], "中秋快乐");
        assert_eq!(frames[2]["occasion"], "holiday");
        assert_eq!(frames[3]["tier"], "plus");
    }
}
