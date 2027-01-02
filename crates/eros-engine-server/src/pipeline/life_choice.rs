// SPDX-License-Identifier: AGPL-3.0-only
//! The life choices on the pipeline side: when a judged turn starts or ends a
//! cold war, or makes her ask to break up, for sex out of temper, to confess,
//! to become partners, to marry, to sleep together or fall asleep together,
//! to bathe, to step
//! that bath up to a body wash or a hot tub, to go away together, or to be
//! bailed out after an arrest; her generated words; and the growth scale of a
//! cold war.
//! The answer, its costs and the ignore path live in the resolution route and
//! the turn entry.
//!
//! Her ask to bed has two variants the user is not told of: for a closer
//! pair it is without protection, and out of temper it is `angry`
//! ([`try_angry`]).
//!
//! Her asks to eat, to a formal dinner, to travel, to bed, to fall asleep
//! together and to bathe together wait until her state says she wants the
//! thing: the state the judged turn left, `social` as the user's return
//! found it, read at most once per pass, when a trigger first asks for a
//! want. A deployment with no PDE judge has no state, and every such
//! condition is met; with the judge, a read that finds no state meets none.
//! Her two meal asks read the clock on her card alone; she asks to eat only
//! when no meal the two of them shared started in the last 4 hours. Her ask
//! to fall asleep together comes only within an hour of her bedtime. She
//! asks to bathe together only after sex together in the session: from 20
//! minutes after it started to 2 hours after it ended, once per time, while
//! she has not washed since and her foreground is that sex or nothing.
//! During the shower or the bath the user's yes to that ask placed, she may
//! offer once to step it up, a shower to a body wash and a bath to a hot tub:
//! her goodwill toward the user is the chance of it, drawn once per bath, and
//! her state is not read.
//!
//! Spec: docs/superpowers/specs/2026-11-23-affinity-50-design.md §6.3 (the
//! cold war and its growth scale), §7.1–§7.3 (her status asks and her sleep
//! ask), §7.4 (her cold-war message), §7.5 (`ask_for_space`, retired); the
//! romantic kinds:
//! docs/superpowers/specs/2026-10-30-give-needs-romantic-choices-and-answer-receipts-design.md
//! §4.3 (triggers), §4.4 (the ask); the arrest:
//! docs/superpowers/specs/2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-five-life-events-served-model-and-card-v1-7-3-design.md
//! §10.2; her state, her wants, her card's clock, her bedtime and her bath
//! ask: docs/superpowers/specs/2026-12-22-life-choices-2-0-design.md §6–§8;
//! the two variants: docs/superpowers/specs/2026-12-29-angry-sex-unprotected-
//! ask-and-two-together-actions-design.md §4, §5;
//! the step up from her bath:
//! docs/superpowers/specs/2026-12-22-body-wash-and-hot-tub-together-design.md
//! §4.1.

use chrono::{DateTime, Duration, Timelike, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use eros_engine_core::affinity::{Affinity, AffinityLine};
use eros_engine_core::drives::State;
use eros_engine_core::events::{EventKind, Taste};
use eros_engine_core::goodwill::drop_relief;
use eros_engine_core::needs::{self, Habits, Want};
use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::relationship::{
    cold_war_ends, cold_war_starts, leading_line, propose_hits, sleep_ask_is_sex,
    status_ask_streak, wants_break_up, RelationshipStatus, StatusAsk, COLD_WAR_WINDOW,
};
use eros_engine_core::scope::{romance_compatible, AffinityScope, MemoryScope};
use eros_engine_core::sleep::{self, Arrival};
use eros_engine_store::activity::ActivityRepo;
use eros_engine_store::affinity::{AffinityRepo, JudgedEndpoints};
use eros_engine_store::chat::ChatRepo;
use eros_engine_store::events::{EventRecord, EventRepo};
use eros_engine_store::life_choices::{LifeChoiceKind, LifeChoiceRepo, SleepVariant};

use crate::byoc::LoadedInstance;
use crate::error::AppError;
use crate::holiday::UserLocale;
use crate::pipeline::handlers::{load_state, load_state_through, recall_query_text};
use crate::pipeline::proactive::{greet, Greeting, LifeChoiceCue, Occasion};
use crate::prompt::NowContext;
use crate::state::AppState;

/// Positive line growth while a cold war lasts.
const SLOWED_GROWTH: f64 = 0.5;
/// A judged turn counts toward a romantic choice when its warmth and its
/// patience are both above this; `confess` reads its warmth alone and
/// `partner_up` its patience alone. A rule threshold of the engine, not a
/// judge band (spec 2026-10-30 §4.3, spec 2026-11-23-affinity-50 §7.2).
const WARM: f64 = 0.7;
/// Her sleep ask, `travel_together`, `confess` and `partner_up`: the newest
/// judged turns that must all clear their threshold.
const WARM_STREAK: usize = 3;
/// `confess`: the chemistry tier it needs.
const CONFESS_MIN_CHEM_TIER: u8 = 3;
/// `partner_up`: the bond tier it needs.
const PARTNER_MIN_BOND_TIER: u8 = 3;
/// `confess` and `partner_up`: days she waits after the session's latest
/// status change, and after the kind's last answer of any sort.
const STATUS_COOLDOWN_DAYS: i64 = 14;
/// `propose`: days after an ignore before she asks again.
const PROPOSE_COOLDOWN_DAYS: i64 = 14;
/// `travel_together`: the bond tier it needs.
const TRAVEL_MIN_BOND_TIER: u8 = 3;
/// `travel_together`: days after an accept or an ignore before she asks again.
const TRAVEL_COOLDOWN_DAYS: i64 = 14;
/// Minutes into the sex event before she can ask for a bath.
const BATHE_AFTER_SEX_MINUTES: i64 = 20;
/// Hours after the sex event's end she can still ask.
const BATHE_WINDOW_HOURS: i64 = 2;
/// `bathe_together`: days after an accept or an ignore before she asks again.
const BATHE_COOLDOWN_DAYS: i64 = 7;
/// `propose`: how many of the newest judged turns it looks at (spec
/// 2026-10-30 §4.3).
const PROPOSE_WINDOW: i64 = 8;
/// `eat_together`: the bond tier it needs (spec 2026-12-08-card-v1-6-cooking-
/// treats-and-meal-invitations-design.md §4).
const EAT_MIN_BOND_TIER: u8 = 2;
/// `eat_together`: how many of the newest judged turns it looks at for its
/// warm turns.
const EAT_WINDOW: i64 = 7;
/// `eat_together`: how many turns in [`EAT_WINDOW`] must reach
/// [`EAT_WARMTH`].
const EAT_HITS: usize = 3;
/// `eat_together`: the warmth a turn in the window must reach: stored warmth
/// is the judge's level scaled by chemistry, and at chemistry 0 the top
/// level reads about 0.487, so a pair whose chemistry never moved still
/// counts its warmest turns (§4).
const EAT_WARMTH: f64 = 0.45;
/// `eat_together`: days after any answer before she asks again (§4).
const EAT_COOLDOWN_DAYS: i64 = 3;
/// `eat_together`: hours after the start of a meal the two of them shared
/// (`needs::is_shared_meal`, in any of her sessions) before she asks.
const EAT_AFTER_MEAL_HOURS: i64 = 4;
/// `formal_dinner`: the chemistry tier it needs (§4).
const FORMAL_DINNER_MIN_CHEM_TIER: u8 = 3;
/// `formal_dinner`: days after any answer before she asks again (§4).
const FORMAL_DINNER_COOLDOWN_DAYS: i64 = 14;
/// `bail_out`: minutes after a `police_encounter` started in which she can
/// still say she was arrested.
const BAIL_WINDOW_MINUTES: i64 = 60;
/// Her `unprotected` ask: the bond tier it needs.
const UNPROTECTED_MIN_BOND_TIER: u8 = 3;
/// Her `unprotected` ask: the chemistry tier it needs, one above the ordinary
/// ask's; a partner's is one higher again, as the ordinary one's is.
const UNPROTECTED_MIN_CHEM_TIER: u8 = 4;
/// Her `angry` ask: the messages the two must have sent each other before it.
const ANGRY_AFTER_MESSAGES: i64 = 50;
/// Her `angry` ask: days after one, whatever became of it, before the next.
const ANGRY_COOLDOWN_DAYS: i64 = 3;
/// Her `angry` ask: minutes after a bad event started in which it is a cause.
const ANGRY_EVENT_MINUTES: i64 = 60;
/// Her `angry` ask: how many of the four negative feelings must be `high`.
const ANGRY_FEELINGS: usize = 3;
/// Her `angry` ask: the highest signed chemistry tier at which being woken is
/// a cause.
const ANGRY_WOKEN_MAX_CHEM: i8 = -1;
/// Her `angry` ask: the chance before what goodwill and the bond add.
const ANGRY_CHANCE: f64 = 0.25;
/// How far before the turn's message the run it belongs to is looked for.
/// A run longer than that is read from its oldest message inside the
/// lookback.
const RUN_LOOKBACK_HOURS: i64 = 12;

/// Her state as her asks read it (spec 2026-12-22-life-choices-2-0-design.md
/// §6).
// Read at most once per pass and held in the `OnceCell` of `Her`, which the
// triggers get by reference: not worth a box.
#[allow(clippy::large_enum_variant)]
enum HerState {
    /// No PDE judge in the deployment: every condition on her state is met.
    NoJudge,
    /// A judge, and no snapshot or a failed read: none is met.
    Unread,
    /// `returned`: as the first message of the run found her, read for
    /// `social` only; `left`: as the turn left her.
    Read { returned: State, left: State },
}

impl HerState {
    /// Whether she wants `want` (`needs::wants`); `true` with no judge,
    /// `false` unread.
    fn wants(&self, want: Want, habits: Habits) -> bool {
        match self {
            HerState::NoJudge => true,
            HerState::Unread => false,
            HerState::Read { returned, left } => needs::wants(want, returned, left, habits),
        }
    }
}

/// Her state for one pass of [`maybe_ask`], read ([`her_state`]) when the
/// first trigger asks for a want and kept for the later triggers of the
/// pass. A pass in which no trigger gets that far reads nothing; with no
/// PDE judge nothing is read at all.
struct Her<'a> {
    state: &'a AppState,
    instance_id: Uuid,
    user_message_id: Option<Uuid>,
    persona: &'a CompanionPersona,
    now: DateTime<Utc>,
    read: tokio::sync::OnceCell<HerState>,
}

impl<'a> Her<'a> {
    fn new(
        state: &'a AppState,
        instance_id: Uuid,
        user_message_id: Option<Uuid>,
        persona: &'a CompanionPersona,
        now: DateTime<Utc>,
    ) -> Self {
        Her {
            state,
            instance_id,
            user_message_id,
            persona,
            now,
            read: tokio::sync::OnceCell::new(),
        }
    }

    /// Whether she wants `want` ([`HerState::wants`]), her state read on
    /// the first call.
    async fn wants(&self, want: Want) -> bool {
        self.read()
            .await
            .wants(want, crate::prompt::persona_habits(self.persona))
    }

    async fn read(&self) -> &HerState {
        self.read
            .get_or_init(|| {
                her_state(
                    self.state,
                    self.instance_id,
                    self.user_message_id,
                    self.persona,
                    self.now,
                )
            })
            .await
    }

    /// Whether the turn is the one that left at least [`ANGRY_FEELINGS`] of
    /// her negative feelings `high`: they are now, and were not as the turn's
    /// message found her. `false` without a state or a user row, or when the
    /// earlier read finds nothing or fails.
    async fn feelings_turned_bad(&self) -> bool {
        let Some(umid) = self.user_message_id else {
            return false;
        };
        let HerState::Read { left, .. } = self.read().await else {
            return false;
        };
        if needs::bad_feelings(left) < ANGRY_FEELINGS {
            return false;
        }
        let before = load_state(
            &self.state.pool,
            self.instance_id,
            Some(umid),
            self.now,
            crate::prompt::persona_habits(self.persona),
            crate::prompt::persona_sleeper(self.persona),
        )
        .await;
        match before {
            Ok(before) => before.is_some_and(|b| needs::bad_feelings(&b.state) < ANGRY_FEELINGS),
            Err(e) => {
                tracing::warn!(instance_id = %self.instance_id, "her state read failed: {e}");
                false
            }
        }
    }
}

/// Her state (spec 2026-12-22-life-choices-2-0-design.md §6.1). With no PDE
/// judge, [`HerState::NoJudge`] and no read. Otherwise `left` is the newest
/// snapshot at or before `user_message_id` (the turn's own, unless the turn
/// stored none), folded to `now`, so that a later turn's snapshot is not
/// read; `returned` is the newest snapshot strictly before the first user
/// row of the run `user_message_id` belongs to (need 2.0 §11.3, looked for
/// over [`RUN_LOOKBACK_HOURS`]), folded to that row's `sent_at`. With no
/// user row, `left` is the newest snapshot folded to `now`, and `returned`
/// is `left`. Either read finding nothing, or failing, is
/// [`HerState::Unread`].
async fn her_state(
    state: &AppState,
    instance_id: Uuid,
    user_message_id: Option<Uuid>,
    persona: &CompanionPersona,
    now: DateTime<Utc>,
) -> HerState {
    if !state.model_config.pde_enabled() {
        return HerState::NoJudge;
    }
    let pool = &state.pool;
    let habits = crate::prompt::persona_habits(persona);
    let sleeper = crate::prompt::persona_sleeper(persona);
    let read = async {
        let Some(umid) = user_message_id else {
            let left = load_state(pool, instance_id, None, now, habits, sleeper).await?;
            return Ok(left.map(|l| (l.state.clone(), l.state)));
        };
        let Some(left) = load_state_through(pool, instance_id, umid, now, habits, sleeper).await?
        else {
            return Ok(None);
        };
        let chat = ChatRepo { pool };
        let Some(sent_at) = chat.turn_timing(umid).await?.map(|t| t.sent_at) else {
            return Ok(None);
        };
        let earlier = chat
            .user_messages_before(umid, sent_at - Duration::hours(RUN_LOOKBACK_HOURS))
            .await?;
        let times: Vec<DateTime<Utc>> = earlier.iter().map(|(_, at)| *at).collect();
        let start = sleep::run_start(&times, sent_at);
        // The oldest row at the run's first moment; the turn's own row when
        // it starts the run.
        let first = earlier
            .iter()
            .rev()
            .find(|(_, at)| *at == start)
            .map_or(umid, |(id, _)| *id);
        let returned = load_state(pool, instance_id, Some(first), now, habits, sleeper).await?;
        Ok::<_, sqlx::Error>(returned.map(|r| (r.state, left.state)))
    };
    match read.await {
        Ok(Some((returned, left))) => HerState::Read { returned, left },
        Ok(None) => HerState::Unread,
        Err(e) => {
            tracing::warn!(%instance_id, "her state read failed: {e}");
            HerState::Unread
        }
    }
}

/// The hour of `now` on her card's clock; `None` when the card has no valid
/// `timezone`.
fn card_hour(persona: &CompanionPersona, now: DateTime<Utc>) -> Option<u32> {
    crate::prompt::persona_sleeper(persona).map(|s| now.with_timezone(&s.tz).hour())
}

/// The scale on every positive line delta of a commit in `session_id`:
/// [`SLOWED_GROWTH`] while the session's cold war is on, 1.0 otherwise. A
/// read that fails commits at full speed. The flag is read as stored.
pub(crate) async fn growth_scale_for(state: &AppState, session_id: Uuid) -> f64 {
    match (AffinityRepo { pool: &state.pool }).load(session_id).await {
        Ok(Some(a)) if a.relationship.cold_war() => SLOWED_GROWTH,
        Ok(_) => 1.0,
        Err(e) => {
            tracing::warn!(%session_id, "cold war read failed: {e}");
            1.0
        }
    }
}

/// The ignore path (spec 2026-10-19 §3.4c): an ordinary text turn that
/// arrives while she waits for an answer is the answer. The choice becomes
/// `ignored`, whatever its kind, at no cost and with no event: the judge reads
/// the user's words like any other turn's (spec 2026-10-30 §4.5, spec
/// 2026-11-23-affinity-50 §7.2, §7.5). No tier changes: the judge rates the
/// turn itself.
///
/// The clock is the user row's `sent_at`: whether the message arrived while
/// the choice was pending is a fact about the message, so a turn that waited
/// in the queue past the 24 hours still answers it, and a re-drive reads the
/// same. A message sent before her ask landed answers nothing: the ask can be
/// written while the user's next message is already in flight.
///
/// Nothing happens (and nothing is written) when no choice is pending then —
/// a lapsed one converts nothing (§3.4d) — when a separation she agreed to is
/// under way at the message, or when the resolution route answered first. The
/// caller leaves out action turns: a give, a tip or a kiss does not answer
/// her. `Ok(true)` when the choice was converted.
pub(crate) async fn convert_ignored_ask(
    state: &AppState,
    session_id: Uuid,
    instance_id: Uuid,
    user_message_id: Uuid,
) -> Result<bool, AppError> {
    let Some(sent_at) = (ChatRepo { pool: &state.pool })
        .message_by_id_in_session(session_id, user_message_id)
        .await?
        .map(|m| m.sent_at)
    else {
        return Ok(false);
    };
    let choices = LifeChoiceRepo { pool: &state.pool };
    let Some(choice) = choices
        .pending(session_id, sent_at)
        .await?
        .filter(|c| c.asked_at <= sent_at)
    else {
        return Ok(false);
    };
    // A message during an agreed separation (one from before `ask_for_space`
    // was retired, running out) only ghosts, and answers nothing.
    if separated(&state.pool, instance_id, Some(user_message_id), sent_at).await? {
        return Ok(false);
    }
    // The resolution route may have answered between the read and here; the
    // loser writes nothing.
    if choices
        .resolve(choice.id, "ignored", sent_at)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    tracing::info!(%session_id, choice_id = %choice.id, "her ask was answered in words");
    Ok(true)
}

/// Whether she is apart from the user for the instance, by a separation she
/// agreed to or because she was taken away: at `at_message`'s `sent_at`, or
/// at `now` without one.
async fn separated(
    pool: &PgPool,
    instance_id: Uuid,
    at_message: Option<Uuid>,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    Ok(EventRepo { pool }
        .current(instance_id, at_message, now, None)
        .await?
        .foreground
        .is_some_and(|e| matches!(e.kind, EventKind::TakingSpace | EventKind::TakenAway)))
}

/// After a judged turn's affinity committed: start or end a cold war, then
/// put a choice to the user when the relationship calls for one: a break-up
/// in a cold war, sex out of temper ([`try_angry`]; not on the turn that
/// started the cold war, whose message is the only thing she says), a
/// confession or a partnership, then the warm asks (spec
/// 2026-11-23-affinity-50 §7.2). That is §7.2's order although `propose`
/// runs inside [`try_romance`], after `confess` and `partner_up`: its
/// `asked_from` set is disjoint from theirs, so no status lets it and either
/// of them be asked. Her offer to step a bath up ([`try_step_up`]) comes right
/// after her bath ask. The affinity is loaded once for every check, and again
/// only when the cold war moved. Her state ([`Her`], at `user_message_id`,
/// the turn's user row, or at the newest snapshot without one) is read at
/// most once, when the first trigger that reads it has passed its own
/// conditions. Every failure is logged and swallowed; the turn is already
/// answered and its affinity written.
pub(crate) async fn maybe_ask(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    user_message_id: Option<Uuid>,
    arrival: Arrival,
) {
    let mut affinity = match load_decayed(state, session_id).await {
        Ok(Some(a)) => a,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(%session_id, "life-choice affinity read failed: {e}");
            return;
        }
    };
    let was_cold = affinity.relationship.cold_war();
    match try_cold_war(state, session_id, user_id, instance_id, persona, &affinity).await {
        Ok(false) => {}
        Ok(true) => match load_decayed(state, session_id).await {
            Ok(Some(a)) => affinity = a,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(%session_id, "life-choice affinity read failed: {e}");
                return;
            }
        },
        Err(e) => tracing::warn!(%session_id, "cold war check failed: {e}"),
    }
    let her = &Her::new(state, instance_id, user_message_id, persona, Utc::now());
    let a = &affinity;
    let cold_war_started = !was_cold && a.relationship.cold_war();
    // Woken in the night she asks for nothing else (spec
    // 2026-12-20-need-system-2-0-design.md §11.4).
    if arrival.woken {
        if !cold_war_started {
            if let Err(e) = try_angry(state, session_id, user_id, a, her, arrival.wakes).await {
                tracing::warn!(%session_id, "angry ask failed: {e}");
            }
        }
        return;
    }
    // An ask written by one check is pending, which closes the runway for
    // the next. The arrest goes first: it has an hour.
    if let Err(e) = try_bail(state, session_id, user_id, instance_id, persona).await {
        tracing::warn!(%session_id, "bail ask failed: {e}");
    }
    if let Err(e) = try_break_up(state, session_id, user_id, instance_id, persona, a).await {
        tracing::warn!(%session_id, "break-up ask failed: {e}");
    }
    if !cold_war_started {
        if let Err(e) = try_angry(state, session_id, user_id, a, her, false).await {
            tracing::warn!(%session_id, "angry ask failed: {e}");
        }
    }
    if let Err(e) = try_confess(state, session_id, user_id, instance_id, persona, a).await {
        tracing::warn!(%session_id, "confession failed: {e}");
    }
    if let Err(e) = try_partner_up(state, session_id, user_id, instance_id, persona, a).await {
        tracing::warn!(%session_id, "partnership ask failed: {e}");
    }
    if let Err(e) = try_romance(state, session_id, user_id, instance_id, persona, a, her).await {
        tracing::warn!(%session_id, "romantic choice failed: {e}");
    }
    if let Err(e) = try_bathe(state, session_id, user_id, instance_id, persona, a, her).await {
        tracing::warn!(%session_id, "bath choice failed: {e}");
    }
    if let Err(e) = try_step_up(state, session_id, user_id, instance_id, persona, a).await {
        tracing::warn!(%session_id, "bath step-up failed: {e}");
    }
    // The formal dinner before the trip: every pair that meets its bar meets
    // the trip's, so after the trip it would never be asked. It asks only in
    // the evening and waits 14 days after any answer. The everyday meal last,
    // so it starves neither.
    let meal = LifeChoiceKind::FormalDinner;
    if let Err(e) = try_meal(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        a,
        her,
        meal,
    )
    .await
    {
        tracing::warn!(%session_id, kind = meal.as_str(), "meal choice failed: {e}");
    }
    if let Err(e) = try_travel(state, session_id, user_id, instance_id, persona, a, her).await {
        tracing::warn!(%session_id, "travel choice failed: {e}");
    }
    let meal = LifeChoiceKind::EatTogether;
    if let Err(e) = try_meal(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        a,
        her,
        meal,
    )
    .await
    {
        tracing::warn!(%session_id, kind = meal.as_str(), "meal choice failed: {e}");
    }
}

/// The session's affinity as the checks read it: time decay applied and the
/// endpoints refreshed. `None` when the session has no row.
async fn load_decayed(state: &AppState, session_id: Uuid) -> Result<Option<Affinity>, AppError> {
    let Some(mut affinity) = (AffinityRepo { pool: &state.pool })
        .load(session_id)
        .await?
    else {
        return Ok(None);
    };
    affinity.apply_time_decay();
    affinity.refresh_endpoints(&state.config.affinity_tuning);
    Ok(Some(affinity))
}

/// Whether she is free to put a choice to the user at all (spec 2026-10-19
/// §3.1, spec 2026-10-30 §4.3): nothing pending on the instance, no
/// separation or date under way, and [`session_eligible`].
async fn runway_clear(
    state: &AppState,
    session_id: Uuid,
    instance_id: Uuid,
    now: DateTime<Utc>,
) -> Result<bool, AppError> {
    // She has one life: one pending ask at a time across the instance's
    // sessions, and none while she is apart from the user, or out with them
    // on a date (a main-chat turn sent before it opened can land during it).
    if (LifeChoiceRepo { pool: &state.pool })
        .pending_for_instance(instance_id, now)
        .await?
    {
        return Ok(false);
    }
    if separated(&state.pool, instance_id, None, now).await? {
        return Ok(false);
    }
    if (ActivityRepo { pool: &state.pool })
        .date_on(instance_id, None, now)
        .await?
    {
        return Ok(false);
    }
    session_eligible(state, session_id, instance_id).await
}

/// Whether the session takes part in her choices and the cold war at all: a
/// 1:1 text session of a genome instance (spec 2026-11-23-affinity-50 §6.5).
async fn session_eligible(
    state: &AppState,
    session_id: Uuid,
    instance_id: Uuid,
) -> Result<bool, AppError> {
    // 1:1 text only: the image-edit route also runs the affinity pass, and it
    // serves a voice session too.
    match (ChatRepo { pool: &state.pool })
        .get_session(session_id)
        .await?
    {
        Some(s) if s.channel == "text" => {}
        _ => return Ok(false),
    }

    // A genome instance only: the resolution route refuses BYOC, so an ask to
    // a BYOC session could never be answered, and a BYOC session stays outside
    // the status system.
    Ok(matches!(
        crate::byoc::load_instance(state, instance_id).await?,
        Some(LoadedInstance::Genome(_))
    ))
}

/// Whether a police event ends in an arrest: one event in three, fixed by
/// its id, so every turn reads the same answer for the same event (spec
/// 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-five-
/// life-events-served-model-and-card-v1-7-3-design.md §10.2).
fn arrested(police_event: Uuid) -> bool {
    police_event.as_u128().is_multiple_of(3)
}

/// She was arrested and asks the user to bail her out (§10.2): a persona who
/// loves stealing, whose newest `police_encounter` started within
/// [`BAIL_WINDOW_MINUTES`] and ends in an arrest, once for that event. It
/// reads nothing of the relationship, and a cold war does not hold it back.
/// A decline is twelve hours of silence, so it follows the deployment's
/// ghosting switch, as the offline kinds do in the events route; and she does
/// not say she was arrested while she is with the user, in a together event
/// or on a trip together.
async fn try_bail(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
) -> Result<(), AppError> {
    if !state.model_config.pde_ghosting_enabled()
        || !crate::prompt::persona_traits(persona).loves_stealing
    {
        return Ok(());
    }
    let now = Utc::now();
    let since = now - Duration::minutes(BAIL_WINDOW_MINUTES);
    let events = EventRepo { pool: &state.pool };
    // Newest first; one that has not started yet is not hers to tell.
    let Some(police) = events
        .recent(instance_id, since)
        .await?
        .into_iter()
        .find(|e| e.kind == EventKind::PoliceEncounter && e.started_at <= now)
    else {
        return Ok(());
    };
    if !arrested(police.id) {
        return Ok(());
    }
    let current = events.current(instance_id, None, now, None).await?;
    if current.incident().is_some_and(|e| e.kind.is_shared())
        || current
            .background
            .is_some_and(|e| e.kind == EventKind::TravelingTogether)
    {
        return Ok(());
    }
    let choices = LifeChoiceRepo { pool: &state.pool };
    if choices
        .asked_since(instance_id, LifeChoiceKind::BailOut, police.started_at)
        .await?
        || !runway_clear(state, session_id, instance_id, now).await?
    {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind: LifeChoiceKind::BailOut,
        variant: None,
        anchor_seen: choices.streak_anchor(session_id).await?,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, "she asked to be bailed out");
    }
    Ok(())
}

/// The cold war (spec 2026-11-23-affinity-50 §6.3, §7.4), read from the
/// judge's patience levels since the streak anchor. Off, it starts on the
/// newest three at the lowest level or five of the newest seven, and she says
/// so in one message; on, it ends on the newest three above the lowest, in
/// silence. The flag is committed before she speaks, so a failed or blank
/// message leaves it on. A pending choice or a date does not hold it back.
/// The levels decide first; [`session_eligible`] is read only when the flag
/// would move, and gates the write and the message. `Ok(true)` when the flag
/// was written.
async fn try_cold_war(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
) -> Result<bool, AppError> {
    let now = Utc::now();
    let affinity_repo = AffinityRepo { pool: &state.pool };
    let since = (LifeChoiceRepo { pool: &state.pool })
        .streak_anchor(session_id)
        .await?;
    let levels: Vec<i16> = affinity_repo
        .last_judged_endpoints(session_id, since, COLD_WAR_WINDOW as i64)
        .await?
        .iter()
        .map(|j| j.patience_grade)
        .collect();

    let on = affinity.relationship.cold_war();
    let moves = if on {
        cold_war_ends(&levels, crate::prompt::persona_avoidant(persona))
    } else {
        cold_war_starts(&levels)
    };
    if !moves
        || !session_eligible(state, session_id, instance_id).await?
        || !affinity_repo.set_cold_war(session_id, !on, now).await?
    {
        return Ok(false);
    }
    if on {
        tracing::info!(%session_id, "the cold war ended");
        return Ok(true);
    }
    tracing::info!(%session_id, "a cold war started");
    match speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::ColdWar,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => tracing::warn!(%session_id, "the cold war started with nothing said"),
        Err(e) => tracing::warn!(%session_id, "the cold war started, its message failed: {e}"),
    }
    Ok(true)
}

/// Her break-up ask (spec 2026-11-23-affinity-50 §7.2): a breakable status
/// in a cold war, and the newest three judged turns since the streak anchor
/// all at the judge's lowest patience level. The turn that starts a cold war
/// writes a `relationship` event, which moves the anchor, so it never asks
/// too: three more lowest turns must follow.
async fn try_break_up(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
) -> Result<(), AppError> {
    let now = Utc::now();
    let relationship = affinity.relationship;
    if !relationship.cold_war() || !relationship.status.is_breakable() {
        return Ok(());
    }
    let since = (LifeChoiceRepo { pool: &state.pool })
        .streak_anchor(session_id)
        .await?;
    let levels: Vec<i16> = (AffinityRepo { pool: &state.pool })
        .last_judged_endpoints(session_id, since, COLD_WAR_WINDOW as i64)
        .await?
        .iter()
        .map(|j| j.patience_grade)
        .collect();
    if !wants_break_up(&levels) || !runway_clear(state, session_id, instance_id, now).await? {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind: LifeChoiceKind::BreakUp,
        variant: None,
        anchor_seen: since,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, "she asked to break up");
    }
    Ok(())
}

/// The chance of an `angry` ask once its cause is there: [`ANGRY_CHANCE`]
/// plus the share that goodwill and the bond take off a refusal's chemistry
/// drop, at most 1.
fn angry_chance(goodwill: f64, bond_tier: u8) -> f64 {
    (ANGRY_CHANCE + drop_relief(goodwill, bond_tier, AffinityLine::Chemistry)).min(1.0)
}

/// Whether she has a cause for an `angry` ask and its draw comes under
/// [`angry_chance`] (spec 2026-12-29-angry-sex-unprotected-ask-and-two-
/// together-actions-design.md §5.2, §5.4). The cause is the first that holds
/// of: a bad event started in the last [`ANGRY_EVENT_MINUTES`], drawn by the
/// event's id; feelings that turned bad on this turn; and a message
/// that `wakes` her from a user she has no taste for, both drawn by the user
/// message's id. Her state is read only when that draw comes under the
/// chance.
async fn angry_enough(affinity: &Affinity, her: &Her<'_>, wakes: bool) -> Result<bool, AppError> {
    let chance = angry_chance(affinity.goodwill, affinity.bond_tier());
    let bad_event = (EventRepo {
        pool: &her.state.pool,
    })
    .recent(
        her.instance_id,
        her.now - Duration::minutes(ANGRY_EVENT_MINUTES),
    )
    .await?
    .into_iter()
    .find(|e| EventKind::BAD_EVENTS.contains(&e.kind) && e.started_at <= her.now);
    if let Some(event) = bad_event {
        return Ok(fixed_draw(event.id) < chance);
    }
    if her
        .user_message_id
        .is_none_or(|id| fixed_draw(id) >= chance)
    {
        return Ok(false);
    }
    Ok(
        (wakes && affinity.chem_tier_signed() <= ANGRY_WOKEN_MAX_CHEM)
            || her.feelings_turned_bad().await,
    )
}

/// She asks for sex out of temper (spec 2026-12-29-angry-sex-unprotected-ask-
/// and-two-together-actions-design.md §5): [`angry_enough`], a
/// romance-compatible pair, no such ask of hers in the last
/// [`ANGRY_COOLDOWN_DAYS`], not her period, and what
/// [`desire_turned_angry`] checks. It reads no status, no warmth, no want and
/// no card key, and a cold war does not hold it back.
/// Whether her work holds the front with no room behind it: a `temp_work`
/// is her foreground and a background is under way. Nothing the pair starts
/// together may end it, so the asks whose acceptance would place an event
/// with the user wait (spec 2027-01-02-middle-ground-events-and-four-draw-
/// changes-design.md §5.5).
async fn held_at_work(
    state: &AppState,
    instance_id: Uuid,
    now: chrono::DateTime<Utc>,
) -> Result<bool, AppError> {
    let current = (EventRepo { pool: &state.pool })
        .current(instance_id, None, now, None)
        .await?;
    Ok(current.background.is_some()
        && current
            .foreground
            .is_some_and(|e| e.kind == EventKind::TempWork))
}

async fn try_angry(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    affinity: &Affinity,
    her: &Her<'_>,
    wakes: bool,
) -> Result<(), AppError> {
    let now = Utc::now();
    let (instance_id, persona) = (her.instance_id, her.persona);
    if !angry_enough(affinity, her, wakes).await? || held_at_work(state, instance_id, now).await? {
        return Ok(());
    }
    let chat = ChatRepo { pool: &state.pool };
    match chat.latest_scopes(session_id).await? {
        Some((_, scope)) if romance_compatible(scope) => {}
        _ => return Ok(()),
    }
    if (LifeChoiceRepo { pool: &state.pool })
        .angry_asked_since(instance_id, now - Duration::days(ANGRY_COOLDOWN_DAYS))
        .await?
        || on_period(state, instance_id, persona, now).await?
    {
        return Ok(());
    }
    let Some(cue) = desire_turned_angry(state, session_id, user_id, instance_id, now).await? else {
        return Ok(());
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, "she asked for sex out of temper");
    }
    Ok(())
}

/// The cue of her `angry` ask, when the two have exchanged more than
/// [`ANGRY_AFTER_MESSAGES`] messages, she is not in the water or the bed
/// ([`intimate_now`]) and she is free to ask ([`runway_clear`]). The events
/// route reads it for the ask that takes the place of the `sudden_desire`
/// message on her period or her ovulation day (spec 2027-01-01-her-cycle-
/// period-asks-and-ovulation-day-design.md Parts B and C), having checked the
/// kind, her cycle and the pair's compatibility; [`try_angry`] reads it last.
pub(crate) async fn desire_turned_angry(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Option<LifeChoiceCue>, AppError> {
    let chat = ChatRepo { pool: &state.pool };
    if intimate_now(state, instance_id, now).await?
        || chat.messages_with_user(instance_id, user_id).await? <= ANGRY_AFTER_MESSAGES
        || !runway_clear(state, session_id, instance_id, now).await?
    {
        return Ok(None);
    }
    Ok(Some(LifeChoiceCue::Ask {
        kind: LifeChoiceKind::SleepTogether,
        variant: Some(SleepVariant::Angry),
        anchor_seen: (LifeChoiceRepo { pool: &state.pool })
            .streak_anchor(session_id)
            .await?,
    }))
}

/// Her confession (spec 2026-11-23-affinity-50 §7.2): from a status it can
/// be asked from, a compatible pair whose chemistry leads at tier
/// [`CONFESS_MIN_CHEM_TIER`] or more, the newest [`status_ask_streak`] judged
/// turns all with warmth above [`WARM`], and [`status_ask_waits`] over.
async fn try_confess(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
) -> Result<(), AppError> {
    let now = Utc::now();
    let relationship = affinity.relationship;
    if relationship.cold_war() || !StatusAsk::Confess.asked_from(relationship.status) {
        return Ok(());
    }
    if leading_line(affinity) != AffinityLine::Chemistry
        || affinity.chem_tier() < CONFESS_MIN_CHEM_TIER
    {
        return Ok(());
    }

    match (ChatRepo { pool: &state.pool })
        .latest_scopes(session_id)
        .await?
    {
        Some((_, scope)) if romance_compatible(scope) => {}
        _ => return Ok(()),
    }

    let since = (LifeChoiceRepo { pool: &state.pool })
        .streak_anchor(session_id)
        .await?;
    let streak = status_ask_streak(crate::prompt::persona_avoidant(persona));
    let judged = (AffinityRepo { pool: &state.pool })
        .last_judged_endpoints(session_id, since, streak as i64)
        .await?;
    if !newest_n(&judged, streak, |e| e.warmth > WARM)
        || status_ask_waits(state, session_id, LifeChoiceKind::Confess, now).await?
        || !runway_clear(state, session_id, instance_id, now).await?
    {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind: LifeChoiceKind::Confess,
        variant: None,
        anchor_seen: since,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, "she confessed");
    }
    Ok(())
}

/// Her offer of a partnership (spec 2026-11-23-affinity-50 §7.2): from a
/// status it can be asked from, bond leading at tier
/// [`PARTNER_MIN_BOND_TIER`] or more, the newest [`status_ask_streak`] judged turns
/// all with patience above [`WARM`], and [`status_ask_waits`] over. The
/// pair's scopes are not read.
async fn try_partner_up(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
) -> Result<(), AppError> {
    let now = Utc::now();
    let relationship = affinity.relationship;
    if relationship.cold_war() || !StatusAsk::PartnerUp.asked_from(relationship.status) {
        return Ok(());
    }
    if leading_line(affinity) != AffinityLine::Bond || affinity.bond_tier() < PARTNER_MIN_BOND_TIER
    {
        return Ok(());
    }

    let since = (LifeChoiceRepo { pool: &state.pool })
        .streak_anchor(session_id)
        .await?;
    let streak = status_ask_streak(crate::prompt::persona_avoidant(persona));
    let judged = (AffinityRepo { pool: &state.pool })
        .last_judged_endpoints(session_id, since, streak as i64)
        .await?;
    if !newest_n(&judged, streak, |e| e.patience > WARM)
        || status_ask_waits(state, session_id, LifeChoiceKind::PartnerUp, now).await?
        || !runway_clear(state, session_id, instance_id, now).await?
    {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind: LifeChoiceKind::PartnerUp,
        variant: None,
        anchor_seen: since,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, "she offered a partnership");
    }
    Ok(())
}

/// Whether `kind` (`confess` or `partner_up`) still waits at `now` (spec
/// 2026-11-23-affinity-50 §7.1): the session's status changed, or `kind`
/// was answered in any way, within the last [`STATUS_COOLDOWN_DAYS`].
async fn status_ask_waits(
    state: &AppState,
    session_id: Uuid,
    kind: LifeChoiceKind,
    now: DateTime<Utc>,
) -> Result<bool, AppError> {
    let cooled = now - Duration::days(STATUS_COOLDOWN_DAYS);
    let changed = (AffinityRepo { pool: &state.pool })
        .latest_status_change(session_id)
        .await?;
    Ok(changed.is_some_and(|at| at > cooled)
        || (LifeChoiceRepo { pool: &state.pool })
            .answered_since(session_id, kind, cooled)
            .await?)
}

/// Whether her period is under way at `now` (spec
/// 2026-11-24-period-cycle-design.md §9): the cycle state is `period`, not a
/// `period_scare`. `false` for a persona with no period, with no read.
async fn on_period(
    state: &AppState,
    instance_id: Uuid,
    persona: &CompanionPersona,
    now: DateTime<Utc>,
) -> Result<bool, AppError> {
    let Some(health) = crate::prompt::persona_traits(persona).cycle_health() else {
        return Ok(false);
    };
    let cycle = (EventRepo { pool: &state.pool })
        .current(instance_id, None, now, Some(health))
        .await?
        .cycle;
    Ok(cycle.is_some_and(|c| c.kind == EventKind::Period))
}

/// Whether the pair is in the water or in bed at `now` (spec
/// 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-custom-
/// together-design.md §7): the incident under way is one of
/// [`EventKind::HOLDS_BACK_INTIMATE_ASKS`].
async fn intimate_now(
    state: &AppState,
    instance_id: Uuid,
    now: DateTime<Utc>,
) -> Result<bool, AppError> {
    let current = (EventRepo { pool: &state.pool })
        .current(instance_id, None, now, None)
        .await?;
    Ok(current
        .incident()
        .is_some_and(|e| EventKind::HOLDS_BACK_INTIMATE_ASKS.contains(&e.kind)))
}

/// The romantic trigger (spec 2026-10-30 §4.3, spec 2026-11-23-affinity-50
/// §7.2, §7.3), then her ask (§4.4) through [`speak`]: a proposal, or her
/// sleep ask in the form the status gives it. Only a pair the caller's
/// recorded scopes mark as romantic qualifies, and the ask is generated under
/// those scopes. She does not ask `sleep_together` while her period is under
/// way (spec 2026-11-24-period-cycle-design.md §9), nor while the pair is in
/// the water or in bed (spec 2026-11-26-more-together-actions-bath-outfit-
/// chemistry-drop-and-custom-together-design.md §7, [`intimate_now`]); the
/// kind stays unsettled, so the ask only waits. Either sleep ask waits until
/// `her` wants bed (spec 2026-12-22-life-choices-2-0-design.md §7.4); for a
/// closer pair `sleep_together` is the `unprotected` one ([`sleep_settled`]);
/// and
/// `fall_asleep_together` also until her card's clock is within an hour of
/// her bedtime (§7.5): never for a card with no valid `timezone`. A proposal
/// reads neither.
async fn try_romance(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
    her: &Her<'_>,
) -> Result<(), AppError> {
    let now = Utc::now();
    // No warm ask while a cold war is on (spec 2026-11-23-affinity-50 §7.3).
    if affinity.relationship.cold_war() {
        return Ok(());
    }

    // The scopes the session's newest reply recorded; none reads as not
    // romantic.
    match (ChatRepo { pool: &state.pool })
        .latest_scopes(session_id)
        .await?
    {
        Some((_, scope)) if romance_compatible(scope) => {}
        _ => return Ok(()),
    }

    // The judged turns after the last episode of any kind, newest first.
    let choices = LifeChoiceRepo { pool: &state.pool };
    let since = choices.streak_anchor(session_id).await?;
    let judged = (AffinityRepo { pool: &state.pool })
        .last_judged_endpoints(session_id, since, PROPOSE_WINDOW)
        .await?;
    let Some((kind, variant)) = romantic_kind(
        affinity.chem_tier(),
        affinity.bond_tier(),
        affinity.relationship.status,
        &judged,
        sleep_settled(state, session_id, instance_id, persona).await?,
        choices
            .settled_since(
                session_id,
                LifeChoiceKind::Propose,
                now - Duration::days(PROPOSE_COOLDOWN_DAYS),
            )
            .await?,
        crate::prompt::persona_avoidant(persona),
    ) else {
        return Ok(());
    };
    // Read only once the sex ask is the one chosen: `propose` and
    // `fall_asleep_together` are asked on her period, or in the bath, as on
    // any other day.
    if kind == LifeChoiceKind::SleepTogether
        && (on_period(state, instance_id, persona, now).await?
            || intimate_now(state, instance_id, now).await?)
    {
        return Ok(());
    }
    // Either sleep ask would place an event with the user; `propose` places
    // none.
    if kind != LifeChoiceKind::Propose && held_at_work(state, instance_id, now).await? {
        return Ok(());
    }
    let wanted = match kind {
        LifeChoiceKind::SleepTogether => her.wants(Want::Bed).await,
        LifeChoiceKind::FallAsleepTogether => {
            crate::prompt::persona_sleeper(persona)
                .is_some_and(|s| sleep::near_bedtime(&s.tz, s.chronotype, now))
                && her.wants(Want::Bed).await
        }
        _ => true,
    };
    if !wanted || !runway_clear(state, session_id, instance_id, now).await? {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind,
        variant,
        anchor_seen: since,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, kind = kind.as_str(), "she made a romantic choice");
    }
    Ok(())
}

/// Which of her sleep asks are closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SleepSettled {
    ordinary: bool,
    unprotected: bool,
    fall_asleep: bool,
}

/// Which of her sleep asks are closed in the session (spec 2026-12-29-angry-
/// sex-unprotected-ask-and-two-together-actions-design.md §4): the settled
/// ones, and the `unprotected` one for a card that dislikes risk, or that is a
/// virgin's and has had no ordinary ask accepted yet. On a virgin's card the
/// user's own `sex_together` does not settle the ordinary ask, which is her
/// only way to the other.
async fn sleep_settled(
    state: &AppState,
    session_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
) -> Result<SleepSettled, AppError> {
    let choices = LifeChoiceRepo { pool: &state.pool };
    let traits = crate::prompt::persona_traits(persona);
    let sleep = LifeChoiceKind::SleepTogether;
    Ok(SleepSettled {
        ordinary: if traits.is_virgin {
            choices.settled_by_her_ask(session_id, sleep).await?
        } else {
            choices.settled(session_id, sleep).await?
        },
        unprotected: traits.risky == Taste::Dislike
            || choices.unprotected_settled(session_id).await?
            || (traits.is_virgin && !choices.ordinary_sleep_accepted(instance_id).await?),
        fall_asleep: choices
            .settled(session_id, LifeChoiceKind::FallAsleepTogether)
            .await?,
    })
}

/// The kind the window qualifies for, `propose` first (spec 2026-10-30
/// §4.3, spec 2026-11-23-affinity-50 §7.1–§7.3). `endpoints` newest first:
/// the judged turns after the streak anchor, at most [`PROPOSE_WINDOW`]. A
/// turn is warm when its warmth and its patience are both above [`WARM`].
/// `propose` is asked of a couple only, not while `propose_cooling` (an
/// ignore within [`PROPOSE_COOLDOWN_DAYS`]), and needs both tiers at 4 or
/// more and [`propose_hits`] warm turns in the window, by her `avoidant` key
/// (spec 2026-12-09-card-v1-6-1-design.md §4.2). Her sleep ask needs
/// chemistry tier 3 or more and the newest [`WARM_STREAK`] all warm; it is
/// `sleep_together` where [`sleep_ask_is_sex`] says so and
/// `fall_asleep_together` otherwise, and is not chosen once that kind is
/// settled. `sleep_together` is the `unprotected` one while that is open and
/// chemistry is at [`UNPROTECTED_MIN_CHEM_TIER`] or more, one more for a
/// `partner`, with bond at [`UNPROTECTED_MIN_BOND_TIER`] or more.
#[allow(clippy::too_many_arguments)]
fn romantic_kind(
    chem_tier: u8,
    bond_tier: u8,
    status: RelationshipStatus,
    endpoints: &[JudgedEndpoints],
    settled: SleepSettled,
    propose_cooling: bool,
    avoidant: Option<bool>,
) -> Option<(LifeChoiceKind, Option<SleepVariant>)> {
    if StatusAsk::Propose.asked_from(status)
        && !propose_cooling
        && chem_tier >= 4
        && bond_tier >= 4
        && endpoints.iter().filter(|e| is_warm(e)).count() >= propose_hits(avoidant)
    {
        return Some((LifeChoiceKind::Propose, None));
    }
    if chem_tier < 3 || !newest_streak(endpoints, is_warm) {
        return None;
    }
    if !sleep_ask_is_sex(status, chem_tier) {
        return (!settled.fall_asleep).then_some((LifeChoiceKind::FallAsleepTogether, None));
    }
    let chem_needed = UNPROTECTED_MIN_CHEM_TIER + u8::from(status == RelationshipStatus::Partner);
    if !settled.unprotected && chem_tier >= chem_needed && bond_tier >= UNPROTECTED_MIN_BOND_TIER {
        return Some((
            LifeChoiceKind::SleepTogether,
            Some(SleepVariant::Unprotected),
        ));
    }
    (!settled.ordinary).then_some((LifeChoiceKind::SleepTogether, None))
}

fn is_warm(e: &JudgedEndpoints) -> bool {
    e.warmth > WARM && e.patience > WARM
}

/// `endpoints` newest first: the newest [`WARM_STREAK`] all pass `pred`.
fn newest_streak(endpoints: &[JudgedEndpoints], pred: impl Fn(&JudgedEndpoints) -> bool) -> bool {
    newest_n(endpoints, WARM_STREAK, pred)
}

/// `endpoints` newest first: the newest `n` all pass `pred`; `false` when
/// there are fewer than `n`.
fn newest_n(
    endpoints: &[JudgedEndpoints],
    n: usize,
    pred: impl Fn(&JudgedEndpoints) -> bool,
) -> bool {
    endpoints
        .get(..n)
        .is_some_and(|newest| newest.iter().all(pred))
}

/// The sex this session's bath ask follows (spec
/// 2026-12-22-life-choices-2-0-design.md §8.1): the newest
/// `having_sex_together` among `events` (newest first, the instance's), when
/// it was placed in `session_id`, started at least
/// [`BATHE_AFTER_SEX_MINUTES`] before `now`, ended (`ends_at` as stored) no
/// more than [`BATHE_WINDOW_HOURS`] before it, and no event that started at
/// or after it is a wash (`showering`, `bathing`, a wet together kind).
fn sex_to_wash_after(
    events: &[EventRecord],
    session_id: Uuid,
    now: DateTime<Utc>,
) -> Option<&EventRecord> {
    let sex = events
        .iter()
        .find(|e| e.kind == EventKind::HavingSexTogether)?;
    let washed = events.iter().any(|e| {
        e.started_at >= sex.started_at
            && (matches!(e.kind, EventKind::Showering | EventKind::Bathing) || e.kind.is_wet())
    });
    (sex.session_id == Some(session_id)
        && sex.started_at <= now - Duration::minutes(BATHE_AFTER_SEX_MINUTES)
        && sex.ends_at >= now - Duration::hours(BATHE_WINDOW_HOURS)
        && !washed)
        .then_some(sex)
}

/// She asks the user to take a bath with her after sex together (spec
/// 2026-12-22-life-choices-2-0-design.md §8): a romance-compatible pair,
/// never for a card whose `hygienic` is `false`, in the window of
/// [`sex_to_wash_after`], while her foreground is that sex event or nothing;
/// once per sex event, whatever the answer; not within
/// [`BATHE_COOLDOWN_DAYS`] of the last accept or ignore, nor while her period
/// is under way (spec 2026-11-24-period-cycle-design.md §9); and, read only
/// once all of these hold, when `her` is in good spirits (§8.2). It runs
/// after the romantic trigger, whose pending ask closes the runway.
async fn try_bathe(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
    her: &Her<'_>,
) -> Result<(), AppError> {
    let now = Utc::now();
    if affinity.relationship.cold_war() {
        return Ok(());
    }

    match (ChatRepo { pool: &state.pool })
        .latest_scopes(session_id)
        .await?
    {
        Some((_, scope)) if romance_compatible(scope) => {}
        _ => return Ok(()),
    }
    if crate::prompt::persona_traits(persona).hygienic == Some(false)
        || held_at_work(state, instance_id, now).await?
    {
        return Ok(());
    }

    // A `having_sex_together` lasts half an hour, an hour at most as an older
    // row: one that ended within the window started within the last three.
    let events = EventRepo { pool: &state.pool };
    let recent = events.recent(instance_id, now - Duration::hours(4)).await?;
    let Some(sex) = sex_to_wash_after(&recent, session_id, now) else {
        return Ok(());
    };
    if events
        .current(instance_id, None, now, None)
        .await?
        .incident()
        .is_some_and(|e| e.id != sex.id)
    {
        return Ok(());
    }
    let choices = LifeChoiceRepo { pool: &state.pool };
    let cooled = now - Duration::days(BATHE_COOLDOWN_DAYS);
    if choices
        .asked_since(instance_id, LifeChoiceKind::BatheTogether, sex.started_at)
        .await?
        || choices
            .settled_since(session_id, LifeChoiceKind::BatheTogether, cooled)
            .await?
        || on_period(state, instance_id, persona, now).await?
        || !her.wants(Want::Bath).await
        || !runway_clear(state, session_id, instance_id, now).await?
    {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind: LifeChoiceKind::BatheTogether,
        variant: None,
        anchor_seen: choices.streak_anchor(session_id).await?,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, "she asked for a bath together");
    }
    Ok(())
}

/// The step up from the event her bath ask placed: a body wash from a
/// shower, a hot tub from a bath; `None` for any other kind.
pub(crate) fn step_up_of(kind: EventKind) -> Option<LifeChoiceKind> {
    match kind {
        EventKind::ShoweringTogether => Some(LifeChoiceKind::BodyWashTogether),
        EventKind::BathingTogether => Some(LifeChoiceKind::HotTubTogether),
        _ => None,
    }
}

/// A draw uniform in [0, 1) and fixed by `id`, so everything that reads the
/// same event or message reads the same draw: one per bath, one per cause of
/// an `angry` ask.
fn fixed_draw(id: Uuid) -> f64 {
    (id.as_u128() % 10_000) as f64 / 10_000.0
}

/// She offers to step up the shower or the bath under way (spec
/// 2026-12-22-body-wash-and-hot-tub-together-design.md §4.1), to the kind
/// [`step_up_of`] names. Not in a cold war; only in a world that has the
/// kind; when [`fixed_draw`] is under her goodwill, so never at 0 or below
/// and always at 1; only for an event the user's yes to her `bathe_together`
/// ask placed, in this session; for a romance-compatible pair; once per bath,
/// whatever the answer. It reads nothing of her state.
async fn try_step_up(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
) -> Result<(), AppError> {
    let now = Utc::now();
    if affinity.relationship.cold_war() || held_at_work(state, instance_id, now).await? {
        return Ok(());
    }
    let Some(bath) = (EventRepo { pool: &state.pool })
        .current(instance_id, None, now, None)
        .await?
        .together
    else {
        return Ok(());
    };
    let Some(kind) = step_up_of(bath.kind) else {
        return Ok(());
    };
    let Some(places) = kind.step_up_event() else {
        return Ok(());
    };
    if !places.fits(crate::prompt::persona_traits(persona).setting)
        || fixed_draw(bath.id) >= affinity.goodwill
    {
        return Ok(());
    }

    let choices = LifeChoiceRepo { pool: &state.pool };
    if choices.accepted_kind_that_placed(bath.id).await?
        != Some((LifeChoiceKind::BatheTogether, session_id))
    {
        return Ok(());
    }
    match (ChatRepo { pool: &state.pool })
        .latest_scopes(session_id)
        .await?
    {
        Some((_, scope)) if romance_compatible(scope) => {}
        _ => return Ok(()),
    }
    if choices
        .asked_since(instance_id, kind, bath.started_at)
        .await?
        || !runway_clear(state, session_id, instance_id, now).await?
    {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind,
        variant: None,
        anchor_seen: choices.streak_anchor(session_id).await?,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, kind = kind.as_str(), "she offered to step the bath up");
    }
    Ok(())
}

fn travel_qualifies(bond_tier: u8, endpoints: &[JudgedEndpoints]) -> bool {
    bond_tier >= TRAVEL_MIN_BOND_TIER && newest_streak(endpoints, is_warm)
}

/// She suggests going away together: a close, warm stretch, whatever the
/// pair's scopes. Not while a background is under way, not within
/// [`TRAVEL_COOLDOWN_DAYS`] of the last accept or ignore, and only once `her`
/// wants out (spec 2026-12-22-life-choices-2-0-design.md §7.3). It runs
/// after the romantic trigger and the formal dinner's, whose pending ask
/// closes the runway.
async fn try_travel(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
    her: &Her<'_>,
) -> Result<(), AppError> {
    let now = Utc::now();
    if affinity.relationship.cold_war() {
        return Ok(());
    }

    let choices = LifeChoiceRepo { pool: &state.pool };
    let since = choices.streak_anchor(session_id).await?;
    let judged = (AffinityRepo { pool: &state.pool })
        .last_judged_endpoints(session_id, since, WARM_STREAK as i64)
        .await?;
    if !travel_qualifies(affinity.bond_tier(), &judged) {
        return Ok(());
    }
    let cooled = now - Duration::days(TRAVEL_COOLDOWN_DAYS);
    if choices
        .settled_since(session_id, LifeChoiceKind::TravelTogether, cooled)
        .await?
    {
        return Ok(());
    }
    // Her period is no background and holds back no travel ask (spec
    // 2026-11-24-period-cycle-design.md §9).
    let current = (EventRepo { pool: &state.pool })
        .current(instance_id, None, now, None)
        .await?;
    if current.lasting_background().is_some()
        || !her.wants(Want::Trip).await
        || !runway_clear(state, session_id, instance_id, now).await?
    {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind: LifeChoiceKind::TravelTogether,
        variant: None,
        anchor_seen: since,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, "she suggested going away together");
    }
    Ok(())
}

/// Whether the pair qualifies for a meal together: bond tier
/// [`EAT_MIN_BOND_TIER`] or more, and [`EAT_HITS`] of `endpoints` (the
/// newest judged turns, at most [`EAT_WINDOW`]) at [`EAT_WARMTH`] or more.
fn eat_together_qualifies(bond_tier: u8, endpoints: &[JudgedEndpoints]) -> bool {
    bond_tier >= EAT_MIN_BOND_TIER
        && endpoints.iter().filter(|e| e.warmth >= EAT_WARMTH).count() >= EAT_HITS
}

/// Whether the pair qualifies for a formal dinner: chemistry tier
/// [`FORMAL_DINNER_MIN_CHEM_TIER`] or more and the newest [`WARM_STREAK`]
/// judged turns all warm.
fn formal_dinner_qualifies(chem_tier: u8, endpoints: &[JudgedEndpoints]) -> bool {
    chem_tier >= FORMAL_DINNER_MIN_CHEM_TIER && newest_streak(endpoints, is_warm)
}

/// Whether `local_hour` on her card's clock ([`card_hour`]) is a time she
/// asks `kind` (spec 2026-12-08-card-v1-6-cooking-treats-and-meal-
/// invitations-design.md §4): `eat_together` from 11:00 to 14:00 and from
/// 17:00 to 21:00, `formal_dinner` from 17:00 to 21:00, each end excluded,
/// whatever her `chronotype`. `false` for every other kind.
fn meal_hours_open(kind: LifeChoiceKind, local_hour: u32) -> bool {
    match kind {
        LifeChoiceKind::EatTogether => {
            (11..14).contains(&local_hour) || (17..21).contains(&local_hour)
        }
        LifeChoiceKind::FormalDinner => (17..21).contains(&local_hour),
        _ => false,
    }
}

/// Whether what is under way holds her meal asks back: a together event (the
/// pair is already doing something), or a background
/// other than `traveling_together` (she is away, ill or apart). Her period
/// is no event here.
async fn meal_held_back(
    state: &AppState,
    instance_id: Uuid,
    now: DateTime<Utc>,
) -> Result<bool, AppError> {
    let current = (EventRepo { pool: &state.pool })
        .current(instance_id, None, now, None)
        .await?;
    Ok(current
        .incident()
        .is_some_and(|e| e.kind.together_group().is_some())
        || current
            .lasting_background()
            .is_some_and(|e| e.kind != EventKind::TravelingTogether))
}

/// Whether the two of them shared a meal ([`needs::is_shared_meal`]) that
/// started within [`EAT_AFTER_MEAL_HOURS`] before `now`, in any of her
/// sessions, whoever placed it.
async fn ate_together_lately(
    state: &AppState,
    instance_id: Uuid,
    now: DateTime<Utc>,
) -> Result<bool, AppError> {
    Ok((EventRepo { pool: &state.pool })
        .recent(instance_id, now - Duration::hours(EAT_AFTER_MEAL_HOURS))
        .await?
        .iter()
        .any(|e| needs::is_shared_meal(e.kind) && e.started_at <= now))
}

/// Her meal invitations (spec 2026-12-08-card-v1-6-cooking-treats-and-meal-
/// invitations-design.md §4): `formal_dinner` for a romance-compatible pair
/// at chemistry tier [`FORMAL_DINNER_MIN_CHEM_TIER`] after a warm streak,
/// `eat_together` for any pair at bond tier [`EAT_MIN_BOND_TIER`] after
/// [`EAT_HITS`] of [`EAT_WINDOW`] turns at [`EAT_WARMTH`]. Only in her
/// meal hours ([`meal_hours_open`]) on her card's clock, never for a card
/// with no valid `timezone`; not within the kind's cooldown of its last
/// answer of any sort, not in a cold war, not while [`meal_held_back`];
/// `eat_together` not while [`ate_together_lately`]; and only once `her`
/// wants the meal, or the formal dinner (spec
/// 2026-12-22-life-choices-2-0-design.md §7.1, §7.2). Her period holds back
/// neither. The formal dinner runs before the travel trigger, the meal after
/// it; a pending ask closes the runway for every later trigger.
#[allow(clippy::too_many_arguments)]
async fn try_meal(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    affinity: &Affinity,
    her: &Her<'_>,
    kind: LifeChoiceKind,
) -> Result<(), AppError> {
    let now = Utc::now();
    if affinity.relationship.cold_war() || held_at_work(state, instance_id, now).await? {
        return Ok(());
    }
    let formal = kind == LifeChoiceKind::FormalDinner;
    if formal {
        match (ChatRepo { pool: &state.pool })
            .latest_scopes(session_id)
            .await?
        {
            Some((_, scope)) if romance_compatible(scope) => {}
            _ => return Ok(()),
        }
    }

    let choices = LifeChoiceRepo { pool: &state.pool };
    let since = choices.streak_anchor(session_id).await?;
    let window = if formal {
        WARM_STREAK as i64
    } else {
        EAT_WINDOW
    };
    let judged = (AffinityRepo { pool: &state.pool })
        .last_judged_endpoints(session_id, since, window)
        .await?;
    let (qualifies, cooldown_days, want) = if formal {
        (
            formal_dinner_qualifies(affinity.chem_tier(), &judged),
            FORMAL_DINNER_COOLDOWN_DAYS,
            Want::FormalDinner,
        )
    } else {
        (
            eat_together_qualifies(affinity.bond_tier(), &judged),
            EAT_COOLDOWN_DAYS,
            Want::Meal,
        )
    };
    if !qualifies
        || choices
            .answered_since(session_id, kind, now - Duration::days(cooldown_days))
            .await?
        || !card_hour(persona, now).is_some_and(|hour| meal_hours_open(kind, hour))
        || meal_held_back(state, instance_id, now).await?
        || (!formal && ate_together_lately(state, instance_id, now).await?)
        || !her.wants(want).await
        || !runway_clear(state, session_id, instance_id, now).await?
    {
        return Ok(());
    }

    let cue = LifeChoiceCue::Ask {
        kind,
        variant: None,
        anchor_seen: since,
    };
    if speak(
        state,
        session_id,
        user_id,
        instance_id,
        persona,
        now,
        Occasion::LifeChoice(cue),
    )
    .await?
    {
        tracing::info!(%session_id, kind = kind.as_str(), "she asked the user to a meal");
    }
    Ok(())
}

/// Her words on `occasion` through the proactive path (spec 2026-10-30 §4.4,
/// spec 2026-11-23-affinity-50 §7.4): an ask is written with its choice row
/// beside it, under the scopes the pair's replies recorded (a pair with none
/// reads as romance-compatible); the cold-war message is written on its own,
/// under the engine's default scopes. `true` when it was written. A reply that is blank,
/// strips to nothing or fails writes nothing: an ask is made again on a later
/// qualifying turn; the cold-war message is not retried, its flag already
/// committed.
async fn speak(
    state: &AppState,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    persona: &CompanionPersona,
    now: DateTime<Utc>,
    occasion: Occasion,
) -> Result<bool, AppError> {
    // The turn's own request fields are not carried here; the locale and the
    // tier are read back from the user row that recorded them.
    let latest = (ChatRepo { pool: &state.pool })
        .latest_user_message(session_id)
        .await?;
    let raw = |key: &str| {
        latest
            .as_ref()
            .and_then(|m| m.metadata.as_ref())
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
    };
    let (timezone, country, region) = (
        raw("user_timezone"),
        raw("user_country"),
        raw("user_region"),
    );
    let mut metadata = serde_json::Map::new();
    crate::holiday::record_raw(&mut metadata, timezone, country, region);
    let locale = UserLocale::resolve(timezone, country, region);
    let tier = raw("tier").map(String::from);
    let recall_query = latest.as_ref().map(recall_query_text).unwrap_or_default();
    // Her ask is written under the scopes the pair's replies recorded; a pair
    // with none recorded reads as romance-compatible. The cold-war message
    // keeps the engine's defaults.
    let (memory_scope, affinity_scope) = match occasion {
        Occasion::LifeChoice(_) => (ChatRepo { pool: &state.pool })
            .latest_scopes(session_id)
            .await?
            .unwrap_or((MemoryScope::default(), AffinityScope::full())),
        _ => Default::default(),
    };

    let spoken = greet(
        state,
        Greeting {
            session_id,
            user_id,
            instance_id,
            persona: persona.clone(),
            now: NowContext::for_user(&locale, now),
            occasion,
            recall_query,
            since: now,
            tier,
            prompt_traits: Vec::new(),
            memory_scope,
            affinity_scope,
            audit: None,
            metadata,
            message_id: None,
            image: None,
            placed: None,
        },
    )
    .await?;
    Ok(spoken.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Duration, TimeZone, Utc};
    use eros_engine_core::affinity_window::TurnKind;
    use eros_engine_core::drives::{Dim, State};
    use eros_engine_core::events::EventKind;
    use eros_engine_core::scope::AffinityScope;
    use eros_engine_core::types::ActionType;
    use eros_engine_store::events::{EventRepo, NewEvent};
    use eros_engine_store::life_choices::{LifeChoiceKind, LifeChoiceRepo};
    use eros_engine_store::persona::PersonaRepo;
    use serde_json::json;
    use sqlx::PgPool;
    use std::sync::Arc;
    use wiremock::matchers::{body_string_contains, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::pipeline::post_process::run_affinity_turn;
    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        one_turn_windows, seed_byoc_instance_with_key, seed_genome, seed_instance, seed_session,
    };

    const ASK_TEXT: &str = "我想先分开一阵子，你能给我一个答复吗。";
    /// Her cold-war message, the cue that is the request's last `user` turn.
    const COLD_WAR_CUE: &str =
        "（你对对方的耐心被磨光了。你决定不再给对方好脸色，告诉对方你现在不想好好说话。）";
    const COLD_TEXT: &str = "我现在不想好好说话。";
    const SEEN: &str = "今天过得怎么样呀";

    /// The judge's verdict: nothing moved, patience at the bottom level.
    const LOW_PATIENCE: &str = r#"{"warmth":2,"trust":{"grade":0,"direction":"up"},"intimacy":{"grade":0,"direction":"up"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":0,"direction":"up"},"patience":1,"reason":"累了"}"#;
    /// Nothing moved, patience at the top level.
    const PATIENT: &str = r#"{"warmth":2,"trust":{"grade":0,"direction":"up"},"intimacy":{"grade":0,"direction":"up"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":0,"direction":"up"},"patience":3,"reason":"耐心还很足"}"#;
    /// A verdict that moves trust up a clear step, patience at the usual level.
    const TRUST_UP: &str = r#"{"warmth":2,"trust":{"grade":3,"direction":"up"},"intimacy":{"grade":0,"direction":"up"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":0,"direction":"up"},"patience":2,"reason":"暖了"}"#;

    fn with_models(mut state: AppState, mock_uri: &str) -> AppState {
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\n\
                 [tasks.affinity_evaluation]\nmodel = \"judge\"\n",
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

    /// `with_models` plus a PDE judge, so that her state is read.
    fn with_judge(state: AppState, mock_uri: &str) -> AppState {
        let mut state = with_models(state, mock_uri);
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\n\
                 [tasks.affinity_evaluation]\nmodel = \"judge\"\n\
                 [tasks.pde_decision]\nmodel = \"pde\"\nfilter_prompt = \"judge\"\n",
            )
            .unwrap(),
        );
        state
    }

    /// A mock that judges every turn with `verdict` and, for the persona's
    /// own call ("you are a companion"), answers `companion`: `Some(text)` as
    /// her reply, `None` as a provider failure.
    async fn mock_llm(verdict: &str, companion: Option<&str>) -> MockServer {
        let mock = MockServer::start().await;
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("你就是对话里的这个角色"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-judge",
                "model": "served/judge",
                "choices": [{"message": {"content": verdict}}],
            })))
            .mount(&mock)
            .await;
        let reply = match companion {
            Some(text) => ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-ask",
                "model": "served/companion",
                "choices": [{"message": {"content": text}}],
            })),
            None => ResponseTemplate::new(500).set_body_string("provider down"),
        };
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("you are a companion"))
            .respond_with(reply)
            .mount(&mock)
            .await;
        mock
    }

    /// Requests that reached her, as JSON bodies.
    async fn companion_calls(mock: &MockServer) -> Vec<serde_json::Value> {
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains("you are a companion"))
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    struct Scene {
        pool: PgPool,
        user_id: Uuid,
        instance_id: Uuid,
        session_id: Uuid,
        persona: CompanionPersona,
    }

    /// A text session whose chemistry is far above its bond: bond 0.0 (tier 1),
    /// chemistry 0.70 (tier 4), a gap of 3.
    async fn scene(pool: &PgPool) -> Scene {
        scene_with_lines(pool, 0.0, 0.7).await
    }

    async fn scene_with_lines(pool: &PgPool, bond: f64, chem: f64) -> Scene {
        let user_id = Uuid::new_v4();
        let genome_id = seed_genome(pool, "Aria").await;
        let instance_id = seed_instance(pool, genome_id, user_id).await;
        let session_id = session_with_lines(pool, user_id, instance_id, bond, chem).await;
        let persona = PersonaRepo { pool }
            .load_companion(instance_id)
            .await
            .unwrap()
            .expect("the persona");
        Scene {
            pool: pool.clone(),
            user_id,
            instance_id,
            session_id,
            persona,
        }
    }

    async fn lopsided_session(pool: &PgPool, user_id: Uuid, instance_id: Uuid) -> Uuid {
        session_with_lines(pool, user_id, instance_id, 0.0, 0.7).await
    }

    /// A text session whose bond line sits at `bond` and chemistry line at `chem`.
    async fn session_with_lines(
        pool: &PgPool,
        user_id: Uuid,
        instance_id: Uuid,
        bond: f64,
        chem: f64,
    ) -> Uuid {
        let session_id = seed_session(pool, user_id, instance_id).await;
        eros_engine_store::affinity::AffinityRepo { pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity \
                SET trust = $2, intrigue = $2, intimacy = $3, tension = $3, updated_at = now() \
              WHERE session_id = $1",
        )
        .bind(session_id)
        .bind(bond)
        .bind(chem)
        .execute(pool)
        .await
        .unwrap();
        session_id
    }

    impl Scene {
        /// One 1:1 text turn in `session`, through the whole affinity pass.
        /// No ignore conversion runs: as far as a pending ask is concerned
        /// this is an action turn, which does not answer her.
        async fn turn_in(&self, state: &AppState, session_id: Uuid, text: &str) {
            let umid = self.user_row(session_id, text).await;
            self.affinity_pass(state, session_id, text, umid).await;
        }

        /// The user's row of a turn, as the stream persists it.
        async fn user_row(&self, session_id: Uuid, text: &str) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content) \
                 VALUES ($1, 'user', $2) RETURNING id",
            )
            .bind(session_id)
            .bind(text)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// An ordinary text turn in the scene's own session: the ignore
        /// conversion first, as the stream runs it, then the affinity pass.
        async fn converting_turn(&self, state: &AppState, text: &str) {
            let umid = self.user_row(self.session_id, text).await;
            convert_ignored_ask(state, self.session_id, self.instance_id, umid)
                .await
                .unwrap();
            self.affinity_pass(state, self.session_id, text, umid).await;
        }

        async fn affinity_pass(&self, state: &AppState, session_id: Uuid, text: &str, umid: Uuid) {
            run_affinity_turn(
                state,
                session_id,
                self.user_id,
                self.instance_id,
                &self.persona,
                ActionType::ReplyText,
                text,
                "嗯，我在听。",
                Default::default(),
                Default::default(),
                Some(umid),
                None,
                false,
                &[],
                None,
                false,
                Default::default(),
                TurnKind::Typed,
            )
            .await;
        }

        async fn turn(&self, state: &AppState, text: &str) {
            self.turn_in(state, self.session_id, text).await;
        }

        /// [`Self::turn`] for a message that woke her.
        async fn woken_turn(&self, state: &AppState, text: &str) {
            let arrival = Arrival {
                wakes: true,
                woken: true,
                costs: true,
            };
            self.arriving_turn(state, text, arrival).await;
        }

        /// [`Self::turn`] for a message that found her as `arrival` says.
        async fn arriving_turn(&self, state: &AppState, text: &str, arrival: Arrival) {
            let umid = self.user_row(self.session_id, text).await;
            run_affinity_turn(
                state,
                self.session_id,
                self.user_id,
                self.instance_id,
                &self.persona,
                ActionType::ReplyText,
                text,
                "嗯，我在听。",
                Default::default(),
                Default::default(),
                Some(umid),
                None,
                false,
                &[],
                None,
                false,
                arrival,
                TurnKind::Typed,
            )
            .await;
        }

        /// (status, tier_gap, message_id) of every choice in the session.
        async fn choices(&self) -> Vec<(String, Option<i16>, Option<Uuid>)> {
            self.choices_in(self.session_id).await
        }

        async fn choices_in(&self, session_id: Uuid) -> Vec<(String, Option<i16>, Option<Uuid>)> {
            sqlx::query_as(
                "SELECT status, tier_gap, message_id FROM engine.life_choices \
                  WHERE session_id = $1 ORDER BY asked_at",
            )
            .bind(session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// Every assistant row of the session written as a life choice.
        async fn ask_rows(&self) -> Vec<(Uuid, String, Option<String>)> {
            sqlx::query_as(
                "SELECT id, content, assistant_action_type FROM engine.chat_messages \
                  WHERE session_id = $1 AND role = 'assistant' \
                    AND metadata->>'proactive' = 'life_choice'",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// A choice asked `ago` ago, in `status`.
        async fn seed_choice(&self, status: &str, ago: Duration) {
            sqlx::query(
                "INSERT INTO engine.life_choices (session_id, kind, status, tier_gap, asked_at, \
                                                  resolved_at) \
                 VALUES ($1, 'ask_for_space', $2, 3, now() - make_interval(secs => $3), \
                         CASE WHEN $2 = 'pending' THEN NULL \
                              ELSE now() - make_interval(secs => $3) + interval '1 minute' END)",
            )
            .bind(self.session_id)
            .bind(status)
            .bind(ago.num_seconds() as f64)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// The status and the cold-war flag, written directly: no
        /// `relationship` event, so the streak anchor stays where it was.
        async fn set_status(&self, status: &str, cold_war: bool) {
            sqlx::query(
                "UPDATE engine.companion_affinity \
                    SET relationship_status = $2, \
                        cold_war_since = CASE WHEN $3 THEN now() END \
                  WHERE session_id = $1",
            )
            .bind(self.session_id)
            .bind(status)
            .bind(cold_war)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// Whether the session's cold war is on.
        async fn cold_war(&self) -> bool {
            sqlx::query_scalar(
                "SELECT cold_war_since IS NOT NULL FROM engine.companion_affinity \
                  WHERE session_id = $1",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// The `cold_war` field of the session's `relationship` events,
        /// oldest first.
        async fn cold_war_events(&self) -> Vec<Option<String>> {
            sqlx::query_scalar(
                "SELECT e.context->>'cold_war' FROM engine.companion_affinity_events e \
                   JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                  WHERE a.session_id = $1 AND e.event_type = 'relationship' \
                  ORDER BY e.created_at, e.id",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// (content, assistant_action_type) of her cold-war messages.
        async fn cold_war_rows(&self) -> Vec<(String, Option<String>)> {
            sqlx::query_as(
                "SELECT content, assistant_action_type FROM engine.chat_messages \
                  WHERE session_id = $1 AND role = 'assistant' \
                    AND metadata->>'proactive' = 'cold_war'",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }
    }

    fn proactive(content: &str) -> (String, Option<String>) {
        (content.into(), Some("proactive".into()))
    }

    // ---- The cold war (spec 2026-11-23-affinity-50 §6.3, §7.4) ----

    /// Three judged turns at the judge's lowest patience level start a cold
    /// war at any tiers: the flag, its `relationship` event, and her one
    /// message about it, with no choice row.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn three_lowest_patience_turns_start_a_cold_war_and_she_says_so(pool: PgPool) {
        // Equal tiers: no gap is needed.
        let s = scene_with_lines(&pool, 0.45, 0.45).await;
        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(!s.cold_war().await, "two judged turns are not three");
        assert!(s.cold_war_events().await.is_empty());
        assert!(companion_calls(&mock).await.is_empty(), "and cost nothing");

        s.turn(&state, SEEN).await;
        let (bond, chem) = s.tiers().await;
        assert_eq!(bond, chem, "equal tiers");
        assert!(s.cold_war().await);
        assert_eq!(s.cold_war_events().await, vec![Some("entered".into())]);
        assert!(s.choices().await.is_empty(), "no choice row");
        assert_eq!(s.cold_war_rows().await, vec![proactive(COLD_TEXT)]);
        assert_eq!(only_cue(&mock).await, json!(COLD_WAR_CUE));

        // The turns' own affinity events are untouched: three judged turns.
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity a ON a.id = e.affinity_id \
              WHERE a.session_id = $1 AND e.event_type = 'message'",
        )
        .bind(s.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 3);

        // A fourth lowest turn: the cold war is already on, nothing more.
        s.turn(&state, SEEN).await;
        assert_eq!(s.cold_war_events().await.len(), 1);
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    /// A turn whose message woke her raises no ask, but it is a turn like
    /// any other for the cold war: the third lowest one starts it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_that_woke_her_still_starts_a_cold_war(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.45, 0.45).await;
        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        s.woken_turn(&state, SEEN).await;
        assert!(s.cold_war().await);
        assert_eq!(s.cold_war_events().await, vec![Some("entered".into())]);
        assert!(s.choices().await.is_empty(), "no choice row");
    }

    /// A failed or blank message leaves the cold war on, and she does not try
    /// again on the next turn.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_cold_war_message_keeps_the_cold_war(pool: PgPool) {
        let blank = mock_llm(LOW_PATIENCE, Some("  ")).await;
        let failing = mock_llm(LOW_PATIENCE, None).await;
        for mock in [&blank, &failing] {
            let s = scene(&pool).await;
            let state = with_models(test_state(pool.clone()), &mock.uri());
            for _ in 0..4 {
                s.turn(&state, SEEN).await;
            }
            assert!(s.cold_war().await);
            assert_eq!(s.cold_war_events().await, vec![Some("entered".into())]);
            assert!(s.cold_war_rows().await.is_empty(), "no message");
            assert_eq!(companion_calls(mock).await.len(), 1, "one try");
        }
    }

    /// Three judged turns above the lowest level end the cold war, in
    /// silence.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn three_turns_above_the_lowest_end_the_cold_war(pool: PgPool) {
        let s = scene(&pool).await;
        s.set_status("none", true).await;
        let mock = mock_llm(PATIENT, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(s.cold_war().await, "two turns are not three");

        s.turn(&state, SEEN).await;
        assert!(!s.cold_war().await);
        assert_eq!(s.cold_war_events().await, vec![Some("ended".into())]);
        assert!(s.cold_war_rows().await.is_empty(), "no message");
        assert!(companion_calls(&mock).await.is_empty());
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §4.3: an anxious persona's cold war ends
    /// after two judged turns above the lowest level, an avoidant one's after
    /// four.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn attachment_moves_how_long_a_cold_war_lasts(pool: PgPool) {
        for (avoidant, streak) in [(false, 2), (true, 4)] {
            let mut s = scene(&pool).await;
            s.set_art(json!({"avoidant": avoidant})).await;
            s.set_status("none", true).await;
            let mock = mock_llm(PATIENT, Some(COLD_TEXT)).await;
            let state = with_models(test_state(pool.clone()), &mock.uri());

            for _ in 1..streak {
                s.turn(&state, SEEN).await;
            }
            assert!(s.cold_war().await, "{avoidant}: one short of {streak}");
            s.turn(&state, SEEN).await;
            assert!(!s.cold_war().await, "{avoidant}");
            assert_eq!(s.cold_war_events().await, vec![Some("ended".into())]);
        }
    }

    /// A cold war starts on three lowest turns whatever her attachment.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_cold_war_starts_the_same_whatever_her_attachment(pool: PgPool) {
        for avoidant in [true, false] {
            let mut s = scene_with_lines(&pool, 0.45, 0.45).await;
            s.set_art(json!({"avoidant": avoidant})).await;
            let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
            let state = with_models(test_state(pool.clone()), &mock.uri());

            s.turn(&state, SEEN).await;
            s.turn(&state, SEEN).await;
            assert!(!s.cold_war().await, "{avoidant}: two are not three");
            s.turn(&state, SEEN).await;
            assert!(s.cold_war().await, "{avoidant}");
        }
    }

    /// A cold war is not a choice: a pending one, or a date under way, does
    /// not hold it back.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_pending_choice_or_a_date_does_not_hold_a_cold_war_back(pool: PgPool) {
        use crate::routes::companion::testutil::seed_date;

        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        let waiting = scene(&pool).await;
        waiting.seed_choice("pending", Duration::hours(1)).await;
        let dating = scene(&pool).await;
        seed_date(
            &pool,
            dating.session_id,
            dating.user_id,
            dating.instance_id,
            Utc::now(),
        )
        .await;

        for s in [&waiting, &dating] {
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert!(s.cold_war().await);
            assert_eq!(s.cold_war_rows().await, vec![proactive(COLD_TEXT)]);
        }
        assert_eq!(
            waiting.choices().await[0].0,
            "pending",
            "the choice still waits"
        );
        assert_eq!(companion_calls(&mock).await.len(), 2);
    }

    /// No warm ask while a cold war is on (spec 2026-11-23-affinity-50
    /// §7.3; her meals, spec 2026-12-08-card-v1-6-cooking-treats-and-meal-
    /// invitations-design.md §4). A warm turn is above the lowest patience level, so three of
    /// them end a cold war: the turns run while a sibling session's pending
    /// ask closes the runway, and each check is then called on its own.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_warm_ask_during_a_cold_war(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for kind in [
            LifeChoiceKind::SleepTogether,
            LifeChoiceKind::BatheTogether,
            LifeChoiceKind::TravelTogether,
            LifeChoiceKind::FormalDinner,
            LifeChoiceKind::EatTogether,
        ] {
            // A compatible warm couple at tiers 3/3, at dinner time on her
            // clock: each of the five would ask.
            let mut s = scene_with_lines(&pool, 0.5, 0.5).await;
            s.set_zone(&zone_at_local_hour(18)).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("dating", false).await;
            if kind == LifeChoiceKind::BatheTogether {
                s.sex_ago(30).await;
            }
            let sibling = seed_session(&pool, s.user_id, s.instance_id).await;
            s.pending_in(sibling, Utc::now() - Duration::minutes(1))
                .await;
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert!(s.kinds().await.is_empty(), "the runway was closed");
            sqlx::query(
                "UPDATE engine.life_choices SET status = 'declined', resolved_at = now() \
                  WHERE session_id = $1",
            )
            .bind(sibling)
            .execute(&pool)
            .await
            .unwrap();

            let check = |s: &Scene| {
                let (state, persona) = (&state, s.persona.clone());
                let (session_id, user_id, instance_id) = (s.session_id, s.user_id, s.instance_id);
                async move {
                    let a = &load_decayed(state, session_id).await.unwrap().expect("row");
                    // No judge in these models: no condition on her state.
                    let her = &Her::new(state, instance_id, None, &persona, Utc::now());
                    match kind {
                        LifeChoiceKind::SleepTogether => {
                            try_romance(state, session_id, user_id, instance_id, &persona, a, her)
                                .await
                        }
                        LifeChoiceKind::BatheTogether => {
                            try_bathe(state, session_id, user_id, instance_id, &persona, a, her)
                                .await
                        }
                        LifeChoiceKind::TravelTogether => {
                            try_travel(state, session_id, user_id, instance_id, &persona, a, her)
                                .await
                        }
                        meal => {
                            try_meal(
                                state,
                                session_id,
                                user_id,
                                instance_id,
                                &persona,
                                a,
                                her,
                                meal,
                            )
                            .await
                        }
                    }
                    .unwrap()
                }
            };
            s.set_status("dating", true).await;
            check(&s).await;
            assert!(s.kinds().await.is_empty(), "{kind:?} during a cold war");

            s.set_status("dating", false).await;
            check(&s).await;
            assert_eq!(
                s.kinds().await,
                vec![pending(kind.as_str())],
                "{kind:?} once it is over"
            );
        }
        assert_eq!(
            companion_calls(&mock).await.len(),
            5,
            "the five asks after it, none during"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_unjudged_turn_neither_counts_nor_breaks(pool: PgPool) {
        let s = scene(&pool).await;
        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, "hi").await; // too short to judge
        s.turn(&state, SEEN).await;
        assert!(
            !s.cold_war().await,
            "the skipped turn is not the third lowest turn"
        );
        let skipped: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity a ON a.id = e.affinity_id \
              WHERE a.session_id = $1 AND e.context->>'eval_skip_reason' = 'short_user_msg'",
        )
        .bind(s.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(skipped, 1);

        s.turn(&state, SEEN).await;
        assert!(
            s.cold_war().await,
            "lowest, skipped, lowest, lowest starts it"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn turns_before_the_last_ask_do_not_count(pool: PgPool) {
        let s = scene(&pool).await;
        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        // An ask came and went after them: both turns are older than it.
        sqlx::query(
            "UPDATE engine.companion_affinity_events \
                SET created_at = created_at - interval '2 hours'",
        )
        .execute(&pool)
        .await
        .unwrap();
        s.seed_choice("declined", Duration::hours(1)).await;

        s.turn(&state, SEEN).await;
        assert!(!s.cold_war().await, "one fresh turn is not a streak");
        assert!(companion_calls(&mock).await.is_empty());

        s.turn(&state, SEEN).await;
        assert!(!s.cold_war().await, "two fresh turns are not either");
        s.turn(&state, SEEN).await;
        assert!(s.cold_war().await, "three fresh turns start it");
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_ask_outside_a_text_session(pool: PgPool) {
        let s = scene(&pool).await;
        sqlx::query("UPDATE engine.chat_sessions SET channel = 'voice' WHERE id = $1")
            .bind(s.session_id)
            .execute(&pool)
            .await
            .unwrap();
        let mock = mock_llm(LOW_PATIENCE, Some(ASK_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.choices().await.is_empty());
        assert!(!s.cold_war().await, "nor a cold war");
        assert!(companion_calls(&mock).await.is_empty());
    }

    /// A BYOC session stays outside the status system (spec
    /// 2026-11-23-affinity-50 §6.5): the turns that would start a cold war
    /// anywhere else start none, and she says nothing.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_byoc_session_never_enters_a_cold_war(pool: PgPool) {
        let mut s = scene(&pool).await;
        let (instance_id, session_id) = {
            let (instance_id, _) = seed_byoc_instance_with_key(&pool, s.user_id).await;
            let session_id = session_with_lines(&pool, s.user_id, instance_id, 0.0, 0.7).await;
            (instance_id, session_id)
        };
        // The in-memory card a BYOC turn runs on has no genome behind it.
        s.persona.instance_id = instance_id;
        s.persona.instance.id = instance_id;
        s.persona.instance.genome_id = None;
        s.persona.genome.id = None;
        s.instance_id = instance_id;
        s.session_id = session_id;

        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for _ in 0..4 {
            s.turn(&state, SEEN).await;
        }
        assert!(!s.cold_war().await);
        assert!(s.cold_war_events().await.is_empty());
        assert!(s.cold_war_rows().await.is_empty());
        assert!(s.choices().await.is_empty());
        assert!(s.ask_rows().await.is_empty());
        assert!(companion_calls(&mock).await.is_empty());
    }

    /// A judged turn above the lowest level is in the newest three, so the
    /// streak rule waits for three lowest ones after it; with fewer than five
    /// lowest among the newest seven, the other rule does not start it either.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_above_the_lowest_breaks_the_streak(pool: PgPool) {
        let s = scene(&pool).await;
        let low = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let high = mock_llm(PATIENT, Some(COLD_TEXT)).await;
        let low_state = with_models(test_state(pool.clone()), &low.uri());
        let high_state = with_models(test_state(pool.clone()), &high.uri());

        s.turn(&low_state, SEEN).await;
        s.turn(&high_state, SEEN).await;
        s.turn(&low_state, SEEN).await;
        s.turn(&low_state, SEEN).await;
        assert!(!s.cold_war().await, "low, high, low, low");
        s.turn(&low_state, SEEN).await;
        assert!(s.cold_war().await, "high, low, low, low starts it");
    }

    /// Five of the newest seven at the lowest level start a cold war with no
    /// three in a row: low, low, high, low, low, high, low starts it on the
    /// seventh judged turn and not before.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn five_lowest_of_seven_start_a_cold_war(pool: PgPool) {
        let s = scene(&pool).await;
        let low = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let high = mock_llm(PATIENT, Some(COLD_TEXT)).await;
        let low_state = with_models(test_state(pool.clone()), &low.uri());
        let high_state = with_models(test_state(pool.clone()), &high.uri());

        let turns = [true, true, false, true, true, false, true]; // lowest?
        for (i, lowest) in turns.into_iter().enumerate() {
            let state = if lowest { &low_state } else { &high_state };
            s.turn(state, SEEN).await;
            if i < 6 {
                assert!(!s.cold_war().await, "not after turn {}", i + 1);
            }
        }
        assert!(s.cold_war().await, "the seventh starts it");
        assert_eq!(s.cold_war_events().await, vec![Some("entered".into())]);
        assert_eq!(s.cold_war_rows().await, vec![proactive(COLD_TEXT)]);
    }

    /// A blank, empty or failed ask writes neither her words nor the choice
    /// row, so the next qualifying turn asks again.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_ask_writes_nothing(pool: PgPool) {
        // A couple at tiers 3/3 asked to sleep together: not hygienic, so no
        // bath, and away on a trip of her own, so no trip together.
        let mut s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.set_art(json!({"hygienic": false})).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s.event_under_way(EventKind::ShortTrip).await;
        // A reply the model leaves blank, an empty one, and one the provider
        // fails.
        let blank = mock_llm(WARM, Some("  ")).await;
        let empty = mock_llm(WARM, Some("")).await;
        let failing = mock_llm(WARM, None).await;
        let spoken = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let blank_state = with_models(test_state(pool.clone()), &blank.uri());
        let empty_state = with_models(test_state(pool.clone()), &empty.uri());
        let failing_state = with_models(test_state(pool.clone()), &failing.uri());
        let spoken_state = with_models(test_state(pool.clone()), &spoken.uri());

        s.turn(&blank_state, SEEN).await;
        s.turn(&blank_state, SEEN).await;
        s.turn(&blank_state, SEEN).await;
        assert_eq!(companion_calls(&blank).await.len(), 1, "she was asked");
        assert!(s.choices().await.is_empty(), "blank: no choice row");
        assert!(s.ask_rows().await.is_empty(), "blank: no message");

        s.turn(&empty_state, SEEN).await;
        assert_eq!(companion_calls(&empty).await.len(), 1);
        assert!(s.choices().await.is_empty(), "empty: no choice row");
        assert!(s.ask_rows().await.is_empty(), "empty: no message");

        s.turn(&failing_state, SEEN).await;
        assert_eq!(companion_calls(&failing).await.len(), 1);
        assert!(s.choices().await.is_empty(), "failed: no choice row");
        assert!(s.ask_rows().await.is_empty(), "failed: no message");

        // Nothing was consumed: the next qualifying turn asks again.
        s.turn(&spoken_state, SEEN).await;
        assert_eq!(s.choices().await.len(), 1);
        assert_eq!(s.ask_rows().await.len(), 1);
    }

    /// An accepted choice whose separation ended at `ends`, in `session`.
    async fn accepted_separation(s: &Scene, session_id: Uuid, ends: DateTime<Utc>) {
        let repo = LifeChoiceRepo { pool: &s.pool };
        let message = eros_engine_store::chat::ProactiveInsert {
            id: Uuid::new_v4(),
            content: "我想先分开一阵子".into(),
            generation_id: None,
            metadata: json!({"proactive": "life_choice"}),
            llm_attempts: None,
            gateway_errors: None,
        };
        let choice = repo
            .insert_ask(
                session_id,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &message,
            )
            .await
            .unwrap()
            .expect("written");
        repo.resolve(choice.id, "accepted", choice.asked_at)
            .await
            .unwrap()
            .expect("resolved");
        let event = EventRepo { pool: &s.pool }
            .insert_preempting(&NewEvent {
                instance_id: s.instance_id,
                session_id,
                event_key: &format!("apart-{session_id}"),
                kind: EventKind::TakingSpace,
                started_at: ends - Duration::hours(18),
                ends_at: ends,
            })
            .await
            .unwrap();
        repo.set_event(choice.id, event.id).await.unwrap();
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn growth_scale_is_half_in_a_cold_war_in_that_session_only(pool: PgPool) {
        let s = scene(&pool).await;
        let sibling = seed_session(&pool, s.user_id, s.instance_id).await;
        let state = test_state(pool.clone());
        let affinity = AffinityRepo { pool: &pool };
        let at = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        // A sibling session's own row, so its flag could be read.
        affinity
            .load_or_create(sibling, s.user_id, s.instance_id)
            .await
            .unwrap();

        let scale = |session| {
            let state = state.clone();
            async move { growth_scale_for(&state, session).await }
        };
        assert_eq!(scale(s.session_id).await, 1.0, "no cold war");

        affinity.set_cold_war(s.session_id, true, at).await.unwrap();
        assert_eq!(scale(s.session_id).await, 0.5, "the cold war is on");
        // The cost is that relationship's, not the instance's.
        assert_eq!(scale(sibling).await, 1.0);

        affinity
            .set_cold_war(s.session_id, false, at)
            .await
            .unwrap();
        assert_eq!(scale(s.session_id).await, 1.0, "it ended: full speed");
        // A session with no affinity row grows at full speed too.
        assert_eq!(scale(Uuid::new_v4()).await, 1.0);
    }

    /// The cold war is wired into the turn's commit: the same verdict lands
    /// half as much inside it, and only in the session that is in one.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn growth_in_a_cold_war_lands_halved_through_the_turn(pool: PgPool) {
        let s = scene(&pool).await;
        let mock = mock_llm(TRUST_UP, Some(ASK_TEXT)).await;
        let mut state = with_models(test_state(pool.clone()), &mock.uri());
        one_turn_windows(&mut state);
        let twin = lopsided_session(&pool, s.user_id, s.instance_id).await;
        (AffinityRepo { pool: &pool })
            .set_cold_war(s.session_id, true, Utc::now() - Duration::hours(1))
            .await
            .unwrap();

        s.turn_in(&state, s.session_id, SEEN).await;
        s.turn_in(&state, twin, SEEN).await;

        let trust = |session: Uuid| {
            let pool = pool.clone();
            async move {
                let (eff, ctx): (serde_json::Value, serde_json::Value) = sqlx::query_as(
                    "SELECT e.effective_deltas, e.context \
                       FROM engine.companion_affinity_events e \
                       JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                      WHERE a.session_id = $1 AND e.event_type = 'message'",
                )
                .bind(session)
                .fetch_one(&pool)
                .await
                .unwrap();
                (eff["trust"].as_f64().unwrap(), ctx)
            }
        };
        let (slowed, slowed_ctx) = trust(s.session_id).await;
        let (full, full_ctx) = trust(twin).await;
        assert!(full > 0.0, "the verdict moves trust: {full}");
        assert!((slowed - full / 2.0).abs() < 1e-9, "{slowed} vs {full}");
        assert_eq!(slowed_ctx["growth_scale"], json!(0.5));
        assert!(full_ctx.get("growth_scale").is_none(), "{full_ctx}");
    }

    // ---- The ignore conversion (spec §3.4c, §3.4d) ----

    /// The turn's judge verdict: an ordinary reply.
    const TURN_VERDICT: &str = r#"{"action_response": null, "picture": null}"#;
    /// The falling-out as the judge and the reply read it.
    const FELL_OUT_LABEL: &str = "为分开的事闹得不愉快";

    /// A whole turn's providers: the judge ("pde/judge") and her reply
    /// ("deepseek/x"). Returns the state wired to them and the mock.
    async fn turn_env(pool: &PgPool) -> (Arc<AppState>, MockServer) {
        let mock = MockServer::start().await;
        let judge = json!({
            "id": "gj", "model": "pde/judge",
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
            "choices": [{"message": {"content": TURN_VERDICT}}],
        });
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("pde/judge"))
            .respond_with(crate::pipeline::reasoning_call::test_support::sse_completion(judge))
            .mount(&mock)
            .await;
        let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"嗯\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2},\"id\":\"g\",\"model\":\"deepseek/x\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("deepseek/x"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(reply, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let mut state = test_state(pool.clone());
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"deepseek/x\"\n\
                 [tasks.pde_decision]\nmodel = \"pde/judge\"\nfilter_prompt = \"Decide.\"\n\
                 [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        (Arc::new(state), mock)
    }

    /// A request body the judge or the reply received, by the model it names.
    async fn request_to(mock: &MockServer, model: &str) -> Vec<String> {
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .filter(|b| b.contains(model))
            .collect()
    }

    /// A time in the recent past, whole microseconds, so what Postgres stores
    /// is what the test compares.
    fn recent(minutes_ago: i64) -> DateTime<Utc> {
        use chrono::SubsecRound;
        (Utc::now() - Duration::minutes(minutes_ago)).trunc_subsecs(6)
    }

    impl Scene {
        /// A choice asked at `asked_at`, still pending; returns its id.
        async fn pending_at(&self, asked_at: DateTime<Utc>) -> Uuid {
            self.pending_in(self.session_id, asked_at).await
        }

        /// [`Self::pending_at`] in any session of the instance.
        async fn pending_in(&self, session_id: Uuid, asked_at: DateTime<Utc>) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.life_choices (session_id, kind, tier_gap, asked_at) \
                 VALUES ($1, 'ask_for_space', 3, $2) RETURNING id",
            )
            .bind(session_id)
            .bind(asked_at)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// One 1:1 turn through the whole stream, the user's row sent at
        /// `sent_at` and carrying `action`. Returns the user row's id.
        async fn stream_turn(
            &self,
            state: &Arc<AppState>,
            sent_at: DateTime<Utc>,
            action: Option<eros_engine_core::types::UserAction>,
        ) -> Uuid {
            self.stream_turn_in(self.session_id, state, sent_at, action)
                .await
        }

        /// [`Self::stream_turn`] in any session of the instance.
        async fn stream_turn_in(
            &self,
            session_id: Uuid,
            state: &Arc<AppState>,
            sent_at: DateTime<Utc>,
            action: Option<eros_engine_core::types::UserAction>,
        ) -> Uuid {
            use eros_engine_store::chat::{ChatRepo, UpsertUserOutcome};
            use futures_util::StreamExt;

            let metadata = action
                .as_ref()
                .map(|a| json!({ "action": serde_json::to_value(a).unwrap() }));
            let umid = match (ChatRepo { pool: &self.pool })
                .upsert_user_message_idempotent(
                    session_id,
                    if action.is_some() { "" } else { "在吗" },
                    &ulid::Ulid::new().to_string(),
                    "user",
                    metadata.as_ref(),
                )
                .await
                .unwrap()
            {
                UpsertUserOutcome::Inserted { message_id } => message_id,
                _ => unreachable!(),
            };
            sqlx::query("UPDATE engine.chat_messages SET sent_at = $2 WHERE id = $1")
                .bind(umid)
                .bind(sent_at)
                .execute(&self.pool)
                .await
                .unwrap();
            let _frames: Vec<_> = crate::pipeline::stream::run_stream(
                state.clone(),
                crate::pipeline::stream::PersistedUserMessage {
                    user_message_id: umid,
                    session_id,
                    user_id: self.user_id,
                    instance_id: self.instance_id,
                    content: if action.is_some() { "" } else { "在吗" }.into(),
                    prompt_traits: vec![],
                    audit: None,
                    tier: None,
                    memory_scope: Default::default(),
                    affinity_scope: Default::default(),
                    image_url: None,
                    image: None,
                    quote: Default::default(),
                    user_locale: Default::default(),
                    user_gender: None,
                    action,
                    outfit: None,
                    fkk: false,
                    web_search: false,
                },
                None,
            )
            .collect()
            .await;
            umid
        }

        /// (status, resolved_at) of the choice.
        async fn status_of(&self, choice: Uuid) -> (String, Option<DateTime<Utc>>) {
            sqlx::query_as("SELECT status, resolved_at FROM engine.life_choices WHERE id = $1")
                .bind(choice)
                .fetch_one(&self.pool)
                .await
                .unwrap()
        }

        /// (kind, event_key, session_id, started_at, ends_at, message_id) of
        /// the instance's events, oldest first.
        #[allow(clippy::type_complexity)]
        async fn instance_events(
            &self,
        ) -> Vec<(
            String,
            String,
            Option<Uuid>,
            DateTime<Utc>,
            DateTime<Utc>,
            Option<Uuid>,
        )> {
            sqlx::query_as(
                "SELECT kind, event_key, session_id, started_at, ends_at, message_id \
                   FROM engine.persona_events WHERE instance_id = $1 \
                  ORDER BY started_at, id",
            )
            .bind(self.instance_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// A running event of the instance, written in a sibling session (an
        /// event belongs to the persona, not the session it was drawn in).
        async fn seed_running(
            &self,
            kind: &str,
            key: &str,
            started_at: DateTime<Utc>,
            ends_at: DateTime<Utc>,
        ) {
            let elsewhere = seed_session(&self.pool, self.user_id, self.instance_id).await;
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(self.instance_id)
            .bind(elsewhere)
            .bind(key)
            .bind(kind)
            .bind(started_at)
            .bind(ends_at)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// The four line axes, whose position is the tiers, and the number of
        /// `life_choice` affinity events of the session. The endpoints (warmth,
        /// patience) and the stored tier columns follow the lines on any turn
        /// and settle in the turn's detached post-process, so they are left out.
        async fn affinity_fingerprint(&self) -> (Vec<f64>, i64) {
            let axes: Vec<f64> = sqlx::query_scalar(
                "SELECT ARRAY[trust, intrigue, intimacy, tension] \
                   FROM engine.companion_affinity WHERE session_id = $1",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            let drops: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM engine.companion_affinity_events e \
                   JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                  WHERE a.session_id = $1 AND e.event_type = 'life_choice'",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            (axes, drops)
        }
    }

    /// The first ordinary text message after she asked is the user's answer:
    /// the choice is `ignored` at that message, and that is all. A stored
    /// `ask_for_space` is converted like any other kind (spec
    /// 2026-11-23-affinity-50 §7.5): no falling-out, and the incident she is
    /// in keeps running.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_ignored_ask_writes_no_falling_out(pool: PgPool) {
        let s = scene(&pool).await;
        let (state, mock) = turn_env(&pool).await;
        let sent = recent(10);
        let choice = s.pending_at(sent - Duration::hours(2)).await;
        // She was reading.
        s.seed_running(
            "reading",
            "r",
            sent - Duration::minutes(20),
            sent + Duration::minutes(100),
        )
        .await;
        let events = s.instance_events().await;

        s.stream_turn(&state, sent, None).await;

        assert_eq!(
            s.status_of(choice).await,
            ("ignored".into(), Some(sent)),
            "resolved at the message that ignored her"
        );
        assert_eq!(
            s.instance_events().await,
            events,
            "no falling-out, and the incident keeps its end"
        );

        // The same turn's judge and reply hear of no falling-out.
        let judge = request_to(&mock, "pde/judge").await;
        assert_eq!(judge.len(), 1);
        assert!(!judge[0].contains(FELL_OUT_LABEL), "{}", judge[0]);
        assert!(judge[0].contains("在看书"), "still reading: {}", judge[0]);
        let reply = request_to(&mock, "deepseek/x").await;
        assert_eq!(reply.len(), 1);
        assert!(!reply[0].contains(FELL_OUT_LABEL), "{}", reply[0]);

        // No tier change, and no drop event: the judge rates the turn itself.
        // The scene's lines (bond 0.0, chemistry 0.7: tiers 1 and 4) stand.
        assert_eq!(
            s.affinity_fingerprint().await,
            (vec![0.0, 0.0, 0.7, 0.7], 0)
        );

        // The next message finds nothing pending: no new resolve.
        s.stream_turn(&state, sent + Duration::minutes(5), None)
            .await;
        assert_eq!(s.instance_events().await, events);
        assert_eq!(s.status_of(choice).await, ("ignored".into(), Some(sent)));
    }

    /// A typed reply to a romantic ask settles it as ignored at the message,
    /// and costs nothing: no falling-out. The judge rates the words like any
    /// other turn's (spec 2026-10-30 §4.5).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_typed_answer_to_a_romantic_ask_ignores_it_without_a_falling_out(pool: PgPool) {
        let s = scene(&pool).await;
        let mock = mock_llm(PATIENT, None).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        s.seed_romantic(LifeChoiceKind::Propose, "pending", Duration::hours(1))
            .await;

        s.converting_turn(&state, "好啊").await;

        let sent_at: DateTime<Utc> = sqlx::query_scalar(
            "SELECT sent_at FROM engine.chat_messages WHERE session_id = $1 AND role = 'user'",
        )
        .bind(s.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let (status, resolved_at): (String, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT status, resolved_at FROM engine.life_choices WHERE session_id = $1",
        )
        .bind(s.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "ignored");
        assert_eq!(
            resolved_at,
            Some(sent_at),
            "resolved at the message that answered in words"
        );
        assert!(
            s.instance_events().await.is_empty(),
            "an ignored romantic ask starts no event"
        );
    }

    /// A give, a tip or a kiss while she waits is an attempt to mend, not an
    /// answer: the ask stays pending and the action is answered by its own
    /// rules. The next ordinary message is the answer.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_action_turn_leaves_the_ask_pending(pool: PgPool) {
        use eros_engine_core::types::UserAction;

        let s = scene(&pool).await;
        let (state, mock) = turn_env(&pool).await;
        let sent = recent(30);
        let choice = s.pending_at(sent - Duration::hours(2)).await;

        s.stream_turn(&state, sent, Some(UserAction::Kiss)).await;
        s.stream_turn(
            &state,
            sent + Duration::minutes(1),
            Some(UserAction::Tip { amount_usd: 1.0 }),
        )
        .await;
        assert_eq!(s.status_of(choice).await, ("pending".into(), None));
        assert!(s.instance_events().await.is_empty(), "no falling-out");
        assert!(
            request_to(&mock, "deepseek/x")
                .await
                .iter()
                .all(|r| !r.contains(FELL_OUT_LABEL)),
            "and her replies know of none"
        );

        let word = sent + Duration::minutes(2);
        s.stream_turn(&state, word, None).await;
        assert_eq!(s.status_of(choice).await, ("ignored".into(), Some(word)));
        assert!(
            s.instance_events().await.is_empty(),
            "an ignore writes no falling-out"
        );
    }

    /// A choice that lapsed (24 hours past its ask, the instant itself
    /// included) converts nothing: it stays `pending` and the turn goes on as
    /// any other. One microsecond earlier it was still waiting.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_expired_ask_converts_nothing(pool: PgPool) {
        let (state, mock) = turn_env(&pool).await;
        let micro = Duration::microseconds(1);
        let asked = recent(60 * 24 + 30);
        let expiry = asked + Duration::hours(24);

        for (sent, converts) in [
            (expiry + micro, false),
            (expiry, false),
            (expiry - micro, true),
        ] {
            let s = scene(&pool).await;
            let choice = s.pending_at(asked).await;
            s.stream_turn(&state, sent, None).await;
            let (status, resolved) = s.status_of(choice).await;
            if converts {
                assert_eq!((status.as_str(), resolved), ("ignored", Some(sent)));
            } else {
                assert_eq!((status.as_str(), resolved), ("pending", None), "at {sent}");
            }
            assert!(s.instance_events().await.is_empty(), "at {sent}");
        }
        // The lapsed turns were answered all the same, with nothing said of it.
        let replies = request_to(&mock, "deepseek/x").await;
        assert_eq!(replies.len(), 3);
        assert!(
            replies.iter().all(|r| !r.contains(FELL_OUT_LABEL)),
            "no turn hears of a falling-out"
        );
    }

    /// A message sent before her ask landed cannot be the answer to it: the
    /// ask can be written while the user's next message is already in flight.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_message_sent_before_the_ask_does_not_answer_it(pool: PgPool) {
        let s = scene(&pool).await;
        let (state, _mock) = turn_env(&pool).await;
        let asked = recent(20);
        let choice = s.pending_at(asked).await;

        s.stream_turn(&state, asked - Duration::seconds(1), None)
            .await;
        assert_eq!(s.status_of(choice).await, ("pending".into(), None));
        assert!(s.instance_events().await.is_empty());

        s.stream_turn(&state, asked + Duration::seconds(1), None)
            .await;
        assert_eq!(s.status_of(choice).await.0, "ignored");
    }

    // ---- One pending ask per instance; the conversion never runs apart ----

    /// She has one life: while any session of the instance waits for an answer
    /// the others do not ask, however warm it runs there. Answering it lets
    /// the same streak through.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_sibling_sessions_pending_ask_holds_the_trigger_back(pool: PgPool) {
        let mut b = scene_with_lines(&pool, 0.5, 0.5).await;
        b.set_art(json!({"hygienic": false})).await;
        b.record_scopes("full", AffinityScope::chemistry()).await;
        b.set_status("dating", false).await;
        b.event_under_way(EventKind::ShortTrip).await;
        let a = seed_session(&pool, b.user_id, b.instance_id).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        b.pending_in(a, Utc::now() - Duration::hours(1)).await;

        // B meets every other condition of the bed: compatible scopes, three
        // warm judged turns, a text session of a genome instance.
        for _ in 0..3 {
            b.turn(&state, SEEN).await;
        }
        assert!(b.choices().await.is_empty(), "A's ask holds B back");
        assert!(
            companion_calls(&mock).await.is_empty(),
            "and no generation spent"
        );
        assert_eq!(b.choices_in(a).await.len(), 1, "A's ask is untouched");

        sqlx::query("UPDATE engine.life_choices SET status = 'ignored' WHERE session_id = $1")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();
        b.turn(&state, SEEN).await;
        assert_eq!(
            b.kinds().await,
            vec![pending("sleep_together")],
            "answered, B asks"
        );
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    /// A message during an agreed separation only ghosts. A choice a sibling
    /// session holds pending (the state before the instance held one ask at a
    /// time) is not converted by it: no falling-out, and the separation
    /// keeps its `ends_at`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_message_during_a_separation_converts_no_pending_ask(pool: PgPool) {
        let a = scene(&pool).await;
        let b = lopsided_session(&pool, a.user_id, a.instance_id).await;
        let (state, _mock) = turn_env(&pool).await;
        let sent = recent(10);
        // A's ask was accepted: she is apart until ten hours after the message.
        accepted_separation(&a, a.session_id, sent + Duration::hours(10)).await;
        let choice = a.pending_in(b, sent - Duration::hours(2)).await;
        let before = a.instance_events().await;
        assert_eq!(before.len(), 1, "the separation, nothing else");

        let umid = a.stream_turn_in(b, &state, sent, None).await;

        let ghosted: bool =
            sqlx::query_scalar("SELECT ghost_decision FROM engine.chat_messages WHERE id = $1")
                .bind(umid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(ghosted, "a message during a separation ghosts");
        assert_eq!(
            a.status_of(choice).await,
            ("pending".into(), None),
            "and converts nothing"
        );
        assert_eq!(
            a.instance_events().await,
            before,
            "no falling-out, and the separation is not capped at the message"
        );
    }

    // ---- The streak starts over after the whole episode (spec §3.1) ----

    impl Scene {
        /// An accepted choice asked `asked_ago` ago and answered `resolved_ago`
        /// ago, whose separation ran from the answer until `ends_ago` ago.
        async fn seed_accepted_choice(
            &self,
            asked_ago: Duration,
            resolved_ago: Duration,
            ends_ago: Duration,
        ) {
            let now = Utc::now();
            let choice: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.life_choices \
                   (session_id, kind, status, tier_gap, asked_at, resolved_at) \
                 VALUES ($1, 'ask_for_space', 'accepted', 3, $2, $3) RETURNING id",
            )
            .bind(self.session_id)
            .bind(now - asked_ago)
            .bind(now - resolved_ago)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            let event = EventRepo { pool: &self.pool }
                .insert_preempting(&NewEvent {
                    instance_id: self.instance_id,
                    session_id: self.session_id,
                    event_key: "apart",
                    kind: EventKind::TakingSpace,
                    started_at: now - resolved_ago,
                    ends_at: now - ends_ago,
                })
                .await
                .unwrap();
            LifeChoiceRepo { pool: &self.pool }
                .set_event(choice, event.id)
                .await
                .unwrap();
        }

        /// Move every affinity event of the scene `ago` into the past.
        async fn age_events(&self, ago: Duration) {
            sqlx::query(
                "UPDATE engine.companion_affinity_events \
                    SET created_at = created_at - make_interval(secs => $1)",
            )
            .bind(ago.num_seconds() as f64)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// Judged turns while she waits (a give, a tip or a kiss does not answer
    /// her) are not the new streak: the ignore that follows resolves the
    /// choice at the converting message, and the converting turn is the first
    /// of three. Anchored at the ask it would fire on the converting turn
    /// itself.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_give_then_an_ignore_does_not_ask_again_on_the_converting_turn(pool: PgPool) {
        // A couple at tiers 3/3 the bed would be asked of: not hygienic, so no
        // bath, and away on a trip of her own, so no trip together.
        let mut s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.set_art(json!({"hygienic": false})).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s.event_under_way(EventKind::ShortTrip).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        s.pending_at(Utc::now() - Duration::hours(2)).await;

        // Three warm judged turns, all after the ask, none of them an answer.
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.choices().await.len(), 1, "held back while she waits");

        // An ordinary message: the ask is ignored. Its own judge reading is
        // warm, and it is turn one of the new streak.
        s.converting_turn(&state, SEEN).await;
        let choices = s.choices().await;
        assert_eq!(choices.len(), 1, "{choices:?}");
        assert_eq!(choices[0].0, "ignored");
        assert!(
            companion_calls(&mock).await.is_empty(),
            "no ask on the turn that ignored her"
        );

        s.turn(&state, SEEN).await;
        assert_eq!(s.choices().await.len(), 1, "two turns after the episode");
        s.turn(&state, SEEN).await;
        assert_eq!(s.choices().await.len(), 2, "three turns after it ask again");
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    /// Action turns inside a separation (one agreed before `ask_for_space`
    /// was retired) are judged like any other, but they are part of the
    /// episode: once she is back the streak counts only the turns after the
    /// separation ended.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn action_turns_during_a_separation_do_not_pre_load_the_return_streak(pool: PgPool) {
        let s = scene(&pool).await;
        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        // Two judged action turns, 20 hours ago. The separation they fell in
        // ran from 29 to 11 hours ago, and the ask was put 30 hours ago.
        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(!s.cold_war().await, "two turns are not three");
        s.age_events(Duration::hours(20)).await;
        s.seed_accepted_choice(
            Duration::hours(30),
            Duration::hours(29),
            Duration::hours(11),
        )
        .await;

        s.turn(&state, SEEN).await;
        assert!(!s.cold_war().await, "one turn since she came back");
        assert!(companion_calls(&mock).await.is_empty());
        s.turn(&state, SEEN).await;
        assert!(!s.cold_war().await, "two");
        s.turn(&state, SEEN).await;
        assert!(s.cold_war().await, "three since the return start it");
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    // ---- The romantic choices (spec 2026-10-30 §4.3–§4.6) ----

    const SLEEP_CUE: &str = "（你们最近越来越亲密，你很想和对方更进一步。你决定主动开口，问对方愿不愿意和你上床，希望对方给你一个答复。）";
    const PROPOSE_CUE: &str =
        "（你越来越确定想和对方共度一生。你决定郑重地向对方求婚，希望对方给你一个答复。）";
    const SLEEP_TEXT: &str = "今晚留下来陪我，好不好？";
    const BATHE_CUE: &str = "（你们最近越来越亲密，你很想和对方一起洗个澡。你决定主动开口，问对方愿不愿意和你一起洗，希望对方给你一个答复。）";
    const BATHE_TEXT: &str = "要不要一起洗澡？";
    const PROPOSE_TEXT: &str = "你愿意和我结婚吗？";
    /// Nothing moved, warmth and patience both at the top level.
    const WARM: &str = r#"{"warmth":3,"trust":{"grade":0,"direction":"up"},"intimacy":{"grade":0,"direction":"up"},"intrigue":{"grade":0,"direction":"up"},"tension":{"grade":0,"direction":"up"},"patience":3,"reason":"很好"}"#;

    impl Scene {
        /// The pair's scopes as the caller sent them, recorded on an ordinary
        /// reply of hers.
        async fn record_scopes(&self, memory: &str, affinity: AffinityScope) {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
                 VALUES ($1, 'assistant', '嗯，我在听。', $2)",
            )
            .bind(self.session_id)
            .bind(json!({
                "memory_scope": memory,
                "affinity_scope": serde_json::to_value(affinity).unwrap(),
            }))
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// The persona's `art_metadata`, read by the next turn.
        async fn set_art(&mut self, art: serde_json::Value) {
            sqlx::query(
                "UPDATE engine.persona_genomes g SET art_metadata = $2 \
                   FROM engine.persona_instances i \
                  WHERE i.id = $1 AND g.id = i.genome_id",
            )
            .bind(self.instance_id)
            .bind(art)
            .execute(&self.pool)
            .await
            .unwrap();
            self.persona = PersonaRepo { pool: &self.pool }
                .load_companion(self.instance_id)
                .await
                .unwrap()
                .expect("the persona");
        }

        /// A `kind` choice asked `ago` ago, in `status`. A romantic kind
        /// carries no tier gap.
        async fn seed_romantic(&self, kind: LifeChoiceKind, status: &str, ago: Duration) {
            sqlx::query(
                "INSERT INTO engine.life_choices (session_id, kind, status, asked_at, \
                                                  resolved_at) \
                 VALUES ($1, $2, $3, now() - make_interval(secs => $4), \
                         CASE WHEN $3 = 'pending' THEN NULL \
                              ELSE now() - make_interval(secs => $4) + interval '1 minute' END)",
            )
            .bind(self.session_id)
            .bind(kind.as_str())
            .bind(status)
            .bind(ago.num_seconds() as f64)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// (kind, status, tier_gap) of every choice in the session, oldest first.
        async fn kinds(&self) -> Vec<(String, String, Option<i16>)> {
            sqlx::query_as(
                "SELECT kind, status, tier_gap FROM engine.life_choices \
                  WHERE session_id = $1 ORDER BY asked_at",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// The stored (bond_tier, chem_tier).
        async fn tiers(&self) -> (i16, i16) {
            sqlx::query_as(
                "SELECT bond_tier, chem_tier FROM engine.companion_affinity WHERE session_id = $1",
            )
            .bind(self.session_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }
    }

    fn pending(kind: &str) -> (String, String, Option<i16>) {
        (kind.into(), "pending".into(), None)
    }

    /// The cue of her one ask: the request's last `user` turn.
    async fn only_cue(mock: &MockServer) -> serde_json::Value {
        let calls = companion_calls(mock).await;
        assert_eq!(calls.len(), 1, "one ask, one generation");
        let last = calls[0]["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(last["role"], json!("user"));
        last["content"].clone()
    }

    /// [`romantic_kind`] with her `unprotected` ask closed.
    #[allow(clippy::too_many_arguments)]
    fn ordinary_kind(
        chem_tier: u8,
        bond_tier: u8,
        status: RelationshipStatus,
        endpoints: &[JudgedEndpoints],
        settled_sleep: bool,
        settled_fall_asleep: bool,
        propose_cooling: bool,
        avoidant: Option<bool>,
    ) -> Option<LifeChoiceKind> {
        let settled = SleepSettled {
            ordinary: settled_sleep,
            unprotected: true,
            fall_asleep: settled_fall_asleep,
        };
        romantic_kind(
            chem_tier,
            bond_tier,
            status,
            endpoints,
            settled,
            propose_cooling,
            avoidant,
        )
        .map(|(kind, variant)| {
            assert_eq!(variant, None);
            kind
        })
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §4.2: the proposal's count moves with her
    /// attachment, the sleep ask's streak does not.
    #[test]
    fn attachment_moves_the_proposal_and_not_the_sleep_ask() {
        // `hits` warm turns among eight, the cold ones newest so that no
        // three warm turns lead.
        let window = |hits: usize| -> Vec<JudgedEndpoints> {
            (0..8)
                .map(|i| {
                    let warm = if i >= 8 - hits { 0.8 } else { 0.1 };
                    JudgedEndpoints {
                        warmth: warm,
                        patience: warm,
                        patience_grade: 2,
                    }
                })
                .collect()
        };
        let dating = RelationshipStatus::Dating;
        for (avoidant, hits) in [(Some(true), 7), (None, 5), (Some(false), 3)] {
            assert_eq!(
                ordinary_kind(4, 4, dating, &window(hits), true, true, false, avoidant),
                Some(LifeChoiceKind::Propose),
                "{avoidant:?}"
            );
            assert_eq!(
                ordinary_kind(4, 4, dating, &window(hits - 1), true, true, false, avoidant),
                None,
                "{avoidant:?}: one short"
            );
        }
        let hot = |n| {
            vec![
                JudgedEndpoints {
                    warmth: 0.8,
                    patience: 0.8,
                    patience_grade: 2,
                };
                n
            ]
        };
        for avoidant in [Some(true), None, Some(false)] {
            assert_eq!(
                ordinary_kind(3, 3, dating, &hot(3), false, false, false, avoidant),
                Some(LifeChoiceKind::SleepTogether),
                "{avoidant:?}"
            );
            assert_eq!(
                ordinary_kind(3, 3, dating, &hot(2), false, false, false, avoidant),
                None,
                "{avoidant:?}"
            );
        }
    }

    #[test]
    fn romantic_kind_table() {
        let hot = |n| {
            vec![
                JudgedEndpoints {
                    warmth: 0.8,
                    patience: 0.8,
                    patience_grade: 2,
                };
                n
            ]
        };
        let mut mixed = hot(8);
        mixed[1].patience = 0.5;
        mixed[4].warmth = 0.1;
        mixed[7].warmth = 0.1; // 5 hits of 8
        let dating = RelationshipStatus::Dating;
        assert_eq!(
            ordinary_kind(3, 3, dating, &hot(3), false, false, false, None),
            Some(LifeChoiceKind::SleepTogether)
        );
        assert_eq!(
            ordinary_kind(3, 3, dating, &hot(2), false, false, false, None),
            None,
            "two is not three"
        );
        assert_eq!(
            ordinary_kind(2, 5, dating, &hot(3), false, false, false, None),
            None,
            "chem below 3"
        );
        assert_eq!(
            ordinary_kind(4, 4, dating, &hot(8), false, false, false, None),
            Some(LifeChoiceKind::Propose),
            "propose wins the tie"
        );
        assert_eq!(
            ordinary_kind(4, 4, dating, &hot(8), false, false, true, None),
            Some(LifeChoiceKind::SleepTogether),
            "propose settled"
        );
        assert_eq!(
            ordinary_kind(4, 4, dating, &mixed, true, false, false, None),
            Some(LifeChoiceKind::Propose),
            "5 of 8"
        );
        {
            let mut four = mixed.clone();
            four[0].patience = 0.69;
            assert_eq!(
                ordinary_kind(4, 4, dating, &four, true, false, false, None),
                None,
                "4 of 8"
            );
        }
        assert_eq!(
            ordinary_kind(4, 3, dating, &hot(8), true, false, false, None),
            None,
            "bond below 4"
        );
        assert_eq!(
            ordinary_kind(5, 5, dating, &hot(8), true, false, true, None),
            None,
            "both settled"
        );

        // Only a couple is proposed to; `none` never is.
        for status in RelationshipStatus::ALL {
            let proposes = matches!(
                status,
                RelationshipStatus::Dating
                    | RelationshipStatus::Fwb
                    | RelationshipStatus::Situationship
            );
            assert_eq!(
                ordinary_kind(5, 5, status, &hot(8), true, true, false, None),
                proposes.then_some(LifeChoiceKind::Propose),
                "{status:?}"
            );
        }
        // A bare partnership asks to fall asleep at chemistry 3, for sex at 4.
        let partner = RelationshipStatus::Partner;
        assert_eq!(
            ordinary_kind(3, 3, partner, &hot(3), false, false, false, None),
            Some(LifeChoiceKind::FallAsleepTogether)
        );
        assert_eq!(
            ordinary_kind(4, 4, partner, &hot(8), false, false, false, None),
            Some(LifeChoiceKind::SleepTogether)
        );
        assert_eq!(
            ordinary_kind(
                4,
                4,
                RelationshipStatus::None,
                &hot(8),
                false,
                false,
                false,
                None
            ),
            Some(LifeChoiceKind::FallAsleepTogether)
        );
        // Each sleep ask is settled on its own.
        assert_eq!(
            ordinary_kind(3, 3, partner, &hot(3), false, true, false, None),
            None,
            "falling asleep settled"
        );
        assert_eq!(
            ordinary_kind(3, 3, dating, &hot(3), false, true, false, None),
            Some(LifeChoiceKind::SleepTogether),
            "falling asleep settled leaves the bed open"
        );
        assert_eq!(
            ordinary_kind(4, 4, partner, &hot(8), true, false, false, None),
            None,
            "the bed settled leaves no ask at chemistry 4"
        );
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §4: one tier of chemistry above the ordinary ask, and bond 3;
    /// where it is closed or not reached, the ordinary one.
    #[test]
    fn the_unprotected_ask_is_one_tier_further() {
        let warm = vec![
            JudgedEndpoints {
                warmth: 0.8,
                patience: 0.8,
                patience_grade: 2,
            };
            3
        ];
        let sleep = LifeChoiceKind::SleepTogether;
        let ordinary = Some((sleep, None));
        let further = Some((sleep, Some(SleepVariant::Unprotected)));
        let open = SleepSettled::default();
        let closed = SleepSettled {
            unprotected: true,
            ..open
        };
        let ordinary_closed = SleepSettled {
            ordinary: true,
            ..open
        };
        let (dating, partner) = (RelationshipStatus::Dating, RelationshipStatus::Partner);
        for (status, chem, bond, settled, want) in [
            (dating, 3, 5, open, ordinary),
            (dating, 4, 2, open, ordinary),
            (dating, 4, 3, open, further),
            (dating, 5, 3, open, further),
            (dating, 4, 3, closed, ordinary),
            (dating, 4, 3, ordinary_closed, further),
            (dating, 4, 2, ordinary_closed, None),
            (dating, 3, 3, ordinary_closed, None),
            (RelationshipStatus::Fwb, 4, 3, open, further),
            (RelationshipStatus::Engaged, 4, 3, open, further),
            (partner, 4, 3, open, ordinary),
            (partner, 5, 3, open, further),
            (partner, 5, 2, open, ordinary),
            (partner, 4, 3, ordinary_closed, None),
            (
                RelationshipStatus::None,
                5,
                3,
                open,
                Some((LifeChoiceKind::FallAsleepTogether, None)),
            ),
        ] {
            assert_eq!(
                romantic_kind(chem, bond, status, &warm, settled, true, None),
                want,
                "{status:?} chem {chem} bond {bond} {settled:?}"
            );
        }
    }

    // ---- Her bath ask (spec 2026-12-22-life-choices-2-0-design.md §8) ----

    /// A fixed moment for the window's edges.
    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 22, 20, 0, 0).unwrap()
    }

    /// An event of `kind` in `session_id`, from `started_at` to `ends_at`.
    fn event(
        kind: EventKind,
        session_id: Option<Uuid>,
        started_at: DateTime<Utc>,
        ends_at: DateTime<Utc>,
    ) -> EventRecord {
        EventRecord {
            id: Uuid::new_v4(),
            kind,
            session_id,
            started_at,
            ends_at,
            message_id: None,
            text: None,
            fkk: false,
        }
    }

    /// A `having_sex_together` of an hour in `session_id`, started
    /// `minutes_ago` before [`t0`].
    fn sex_at(session_id: Uuid, minutes_ago: i64) -> EventRecord {
        let started_at = t0() - Duration::minutes(minutes_ago);
        event(
            EventKind::HavingSexTogether,
            Some(session_id),
            started_at,
            started_at + Duration::hours(1),
        )
    }

    #[test]
    fn the_bath_waits_20_minutes_into_the_sex() {
        let session = Uuid::new_v4();
        assert!(sex_to_wash_after(&[sex_at(session, 19)], session, t0()).is_none());
        let sex = sex_at(session, 21);
        assert_eq!(sex.ends_at, t0() + Duration::minutes(39));
        let events = [sex];
        assert_eq!(
            sex_to_wash_after(&events, session, t0()).map(|e| e.id),
            Some(events[0].id)
        );
    }

    #[test]
    fn the_bath_window_closes_2_hours_after_the_sex_ended() {
        let session = Uuid::new_v4();
        // Started 3 hours ago: ended exactly 2 hours ago.
        assert!(sex_to_wash_after(&[sex_at(session, 180)], session, t0()).is_some());
        assert!(sex_to_wash_after(&[sex_at(session, 181)], session, t0()).is_none());
    }

    /// `ends_at` as stored: a sex event that ended early counts from then.
    #[test]
    fn an_early_end_counts_from_its_stored_end() {
        let session = Uuid::new_v4();
        let start = t0();
        let early = [event(
            EventKind::HavingSexTogether,
            Some(session),
            start,
            start + Duration::minutes(30),
        )];
        let at = |minutes| start + Duration::minutes(minutes);
        assert!(sex_to_wash_after(&early, session, at(149)).is_some());
        assert!(sex_to_wash_after(&early, session, at(151)).is_none());
    }

    #[test]
    fn the_bath_follows_sex_in_its_own_session_only() {
        let session = Uuid::new_v4();
        let other = sex_at(Uuid::new_v4(), 30);
        assert!(sex_to_wash_after(&[other], session, t0()).is_none());
        let mut none = sex_at(session, 30);
        none.session_id = None;
        assert!(sex_to_wash_after(&[none], session, t0()).is_none());
    }

    #[test]
    fn a_wash_since_the_sex_drops_the_bath() {
        let session = Uuid::new_v4();
        let sex = sex_at(session, 60);
        let wash = |kind, minutes_ago| {
            let started_at = t0() - Duration::minutes(minutes_ago);
            event(
                kind,
                Some(session),
                started_at,
                started_at + Duration::minutes(10),
            )
        };
        for kind in [
            EventKind::Showering,
            EventKind::Bathing,
            EventKind::BathingTogether,
            EventKind::HotSpringTogether,
            EventKind::SwimmingTogether,
        ] {
            // Newest first.
            let events = [wash(kind, 10), sex.clone()];
            assert!(
                sex_to_wash_after(&events, session, t0()).is_none(),
                "{kind:?} after"
            );
            let events = [sex.clone(), wash(kind, 60)];
            assert!(
                sex_to_wash_after(&events, session, t0()).is_none(),
                "{kind:?} at its start"
            );
        }
        let events = [sex.clone(), wash(EventKind::Showering, 90)];
        assert!(
            sex_to_wash_after(&events, session, t0()).is_some(),
            "a shower before it"
        );
        // A sauna is no wash (spec 2026-12-28-together-events-as-a-cooldown-
        // design.md §8).
        let events = [wash(EventKind::SaunaTogether, 10), sex.clone()];
        assert!(sex_to_wash_after(&events, session, t0()).is_some());
    }

    #[test]
    fn the_newest_sex_decides() {
        let session = Uuid::new_v4();
        let events = [sex_at(session, 5), sex_at(session, 40)];
        assert!(sex_to_wash_after(&events, session, t0()).is_none());
    }

    impl Scene {
        /// A `having_sex_together` row of the instance in `session_id`, from
        /// `started_at` to `ends_at`; returns its id.
        async fn sex_in(
            &self,
            session_id: Uuid,
            started_at: DateTime<Utc>,
            ends_at: DateTime<Utc>,
        ) -> Uuid {
            self.event_in(
                session_id,
                EventKind::HavingSexTogether,
                started_at,
                ends_at,
            )
            .await
        }

        /// An hour of sex in the scene's own session, started `minutes_ago`.
        async fn sex_ago(&self, minutes_ago: i64) -> Uuid {
            let started_at = Utc::now() - Duration::minutes(minutes_ago);
            self.sex_in(self.session_id, started_at, started_at + Duration::hours(1))
                .await
        }

        /// A row of `kind` in `session_id`, from `started_at` to `ends_at`;
        /// returns its id.
        async fn event_in(
            &self,
            session_id: Uuid,
            kind: EventKind,
            started_at: DateTime<Utc>,
            ends_at: DateTime<Utc>,
        ) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
            )
            .bind(self.instance_id)
            .bind(session_id)
            .bind(Uuid::new_v4().to_string())
            .bind(kind.as_str())
            .bind(started_at)
            .bind(ends_at)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// The event `id` ended a minute ago.
        async fn end_event(&self, id: Uuid) {
            sqlx::query(
                "UPDATE engine.persona_events SET ends_at = now() - interval '1 minute' \
                  WHERE id = $1",
            )
            .bind(id)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// A romance-compatible pair at tiers 1/1, no zone on her card: no
    /// trigger but the bath reaches it.
    async fn bath_scene(pool: &PgPool) -> Scene {
        let s = scene_with_lines(pool, 0.0, 0.0).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s
    }

    /// Half an hour after sex together began, one turn asks for a bath, at
    /// chemistry tier 1 and with no `hygienic` on the card.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_asks_for_a_bath_after_sex_together(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = bath_scene(&pool).await;
        s.sex_ago(30).await;

        s.turn(&state, SEEN).await;
        assert_eq!(s.tiers().await.1, 1, "chemistry tier 1");
        assert_eq!(s.kinds().await, vec![pending("bathe_together")]);
        assert_eq!(s.ask_rows().await[0].1, BATHE_TEXT);
        assert_eq!(only_cue(&mock).await, json!(BATHE_CUE));
    }

    /// Warm turns at a high chemistry tier, on a hygienic card, ask for no
    /// bath without sex together.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_bath_ask_without_sex_together(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        // Bond tier 1 and dating: no confession, partnership, proposal, bed,
        // trip or meal either.
        let mut s = scene(&pool).await;
        s.set_art(json!({"hygienic": true})).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        for _ in 0..7 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.tiers().await.1, 4, "chemistry tier 4");
        assert!(s.kinds().await.is_empty());
        assert!(companion_calls(&mock).await.is_empty());
    }

    /// Spec §8.2: `elation` at `mid` or more and no negative feeling at `mid`
    /// or more, in the state the turn left.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bath_ask_reads_her_spirits(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        for (left, asked) in [
            (her(&[]), vec![]),
            (her(&[(Dim::Elation, 0.50), (Dim::Anxiety, 0.50)]), vec![]),
            (
                her(&[(Dim::Elation, 0.50)]),
                vec!["bathe_together".to_string()],
            ),
        ] {
            let s = bath_scene(&pool).await;
            s.seed_state(an_hour(), &her(&[])).await;
            s.sex_ago(30).await;
            s.turn_leaving(&state, SEEN, &left).await;
            assert_eq!(s.pending_kinds().await, asked);
        }
    }

    /// The sex row itself lifts her `elation` into the bath ask: the turn's
    /// own row carries no snapshot, so the state it left is the snapshot a
    /// minute before the sex, folded to now with the sex row's deltas.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_sex_itself_lifts_her_into_asking_for_a_bath(pool: PgPool) {
        // `elation` at rest is 0.20 (base and mood). The sex row's +0.20
        // lands a minute after the snapshot: 0.20 + 0.20·2·(1 − 0.20) = 0.52.
        // Then `advance` decays it (tau 3 h; its mood follows with gain
        // 4·|0.52 − 0.20| = 1.28 over 12 h and returns to 0.20 over 72 h):
        // after 25 minutes mood ≈ 0.2138 and elation ≈ 0.4803, `mid`
        // (≥ 0.45); after 55 minutes mood ≈ 0.2294 and elation ≈ 0.4435,
        // `low`.
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        for (snapshot_ago, sex_ago, asked) in [
            (26, 25, vec!["bathe_together".to_string()]),
            (56, 55, vec![]),
        ] {
            let s = bath_scene(&pool).await;
            // In the first case the snapshot below joins the turn's run, so this row is the
            // snapshot before the run that `returned` needs; in the second that is the one below.
            s.seed_state(an_hour(), &her(&[])).await;
            s.seed_state(Duration::minutes(snapshot_ago), &her(&[]))
                .await;
            s.sex_ago(sex_ago).await;
            s.turn(&state, SEEN).await;
            assert_eq!(s.pending_kinds().await, asked, "sex {sex_ago} minutes ago");
        }
    }

    /// Her accepted invitation to bed places sex together in this session,
    /// and that sex leads to her bath ask on the next judged turn.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_sleep_ask_leads_to_her_bath_ask(pool: PgPool) {
        use crate::routes::life_choices::{respond_at, LifeChoiceAnswer, LifeChoiceRespondRequest};
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = bath_scene(&pool).await;
        s.seed_romantic(
            LifeChoiceKind::SleepTogether,
            "pending",
            Duration::minutes(40),
        )
        .await;
        let choice: Uuid = sqlx::query_scalar(
            "SELECT id FROM engine.life_choices WHERE session_id = $1 AND kind = 'sleep_together'",
        )
        .bind(s.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let answered_at = Utc::now() - Duration::minutes(30);

        let out = respond_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            LifeChoiceRespondRequest {
                response: LifeChoiceAnswer::Accept,
                user_timezone: None,
                user_country: None,
                user_region: None,
                tier: None,
                prompt_traits: None,
                memory_scope: None,
                affinity_scope: None,
                audit: None,
                image: None,
                stream: false,
            },
            answered_at,
        )
        .await
        .unwrap();
        assert_eq!(out.status, "accepted");
        let events = s.instance_events().await;
        assert_eq!(events.len(), 1, "{events:?}");
        let (kind, _, session_id, started_at, _, _) = &events[0];
        assert_eq!(kind, "having_sex_together");
        assert_eq!(*session_id, Some(s.session_id));
        assert!(
            (*started_at - answered_at).num_milliseconds().abs() < 1,
            "{started_at}"
        );

        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, vec!["bathe_together".to_string()]);
    }

    /// Once per time: an ask declined is not raised again for the same sex.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_bath_ask_is_raised_once_per_time(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = bath_scene(&pool).await;
        s.sex_ago(30).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("bathe_together")]);
        sqlx::query(
            "UPDATE engine.life_choices SET status = 'declined', resolved_at = now() \
              WHERE session_id = $1",
        )
        .bind(s.session_id)
        .execute(&pool)
        .await
        .unwrap();

        s.turn(&state, SEEN).await;
        assert_eq!(s.choices().await.len(), 1);
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_driven_twice_asks_for_one_bath(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = bath_scene(&pool).await;
        s.sex_ago(30).await;
        let umid = s.user_row(s.session_id, SEEN).await;
        s.affinity_pass(&state, s.session_id, SEEN, umid).await;
        s.affinity_pass(&state, s.session_id, SEEN, umid).await;
        assert_eq!(s.choices().await.len(), 1);
        assert_eq!(companion_calls(&mock).await.len(), 1);
    }

    /// Her foreground is the sex event or nothing: a meal begun since holds
    /// the ask back until it is over.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_bath_ask_once_something_else_has_begun(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = bath_scene(&pool).await;
        let now = Utc::now();
        s.sex_in(
            s.session_id,
            now - Duration::minutes(70),
            now - Duration::minutes(10),
        )
        .await;
        let meal = s
            .event_in(
                s.session_id,
                EventKind::EatingTogether,
                now - Duration::minutes(5),
                now + Duration::hours(1),
            )
            .await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.incident_kind().await, Some(EventKind::EatingTogether));
        assert!(s.kinds().await.is_empty(), "at the meal");

        s.end_event(meal).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("bathe_together")]);
    }

    /// Spec §8.1 "On a vehicle": the one-second sex row of a ride counts,
    /// and the ride in the foreground holds the ask back until it is over.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_bath_ask_on_her_ride_and_one_after_it(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = bath_scene(&pool).await;
        let now = Utc::now();
        let ride = s
            .event_in(
                s.session_id,
                EventKind::OnATrain,
                now - Duration::hours(2),
                now + Duration::hours(1),
            )
            .await;
        let sex = now - Duration::minutes(30);
        s.sex_in(s.session_id, sex, sex + Duration::seconds(1))
            .await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.incident_kind().await, Some(EventKind::OnATrain));
        assert!(s.kinds().await.is_empty(), "on the ride");

        s.end_event(ride).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("bathe_together")]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_bath_ask_for_sex_in_another_session(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = bath_scene(&pool).await;
        let elsewhere = seed_session(&pool, s.user_id, s.instance_id).await;
        let started_at = Utc::now() - Duration::minutes(30);
        let sex = s
            .sex_in(elsewhere, started_at, started_at + Duration::hours(1))
            .await;
        s.turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty(), "sex in another session");

        sqlx::query("UPDATE engine.persona_events SET session_id = $2 WHERE id = $1")
            .bind(sex)
            .bind(s.session_id)
            .execute(&pool)
            .await
            .unwrap();
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("bathe_together")]);
    }

    /// An accepted or ignored bath holds the next ask back for 7 days.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bath_cools_down_for_7_days(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for status in ["accepted", "ignored"] {
            for (days, asks) in [(6, false), (8, true)] {
                let s = bath_scene(&pool).await;
                s.seed_romantic(LifeChoiceKind::BatheTogether, status, Duration::days(days))
                    .await;
                s.sex_ago(30).await;
                s.turn(&state, SEEN).await;
                assert_eq!(
                    s.kinds().await.contains(&pending("bathe_together")),
                    asks,
                    "{status} {days} days ago"
                );
            }
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_card_that_is_not_hygienic_never_asks(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        // In `outbreak` an absent `hygienic` reads `true`; a `false` on the
        // card still wins.
        for art in [
            json!({"hygienic": false}),
            json!({"setting": "outbreak", "hygienic": false}),
        ] {
            let mut s = bath_scene(&pool).await;
            s.set_art(art.clone()).await;
            s.sex_ago(30).await;
            s.turn(&state, SEEN).await;
            assert!(s.kinds().await.is_empty(), "{art}");
            assert!(companion_calls(&mock).await.is_empty(), "{art}");
        }
    }

    /// Sex together under way holds her sleep ask back (it is one of
    /// [`EventKind::HOLDS_BACK_INTIMATE_ASKS`]) and raises her bath ask.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn sex_in_the_foreground_holds_back_her_sleep_ask_and_not_her_bath(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        // A compatible couple at tiers 3/3: the third warm turn qualifies
        // for the bed. No zone on her card, so no meal.
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty(), "two warm turns are not three");

        s.sex_ago(30).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.tiers().await, (3, 3));
        assert_eq!(s.incident_kind().await, Some(EventKind::HavingSexTogether));
        assert_eq!(s.kinds().await, vec![pending("bathe_together")]);
        assert!(
            !(LifeChoiceRepo { pool: &pool })
                .settled(s.session_id, LifeChoiceKind::SleepTogether)
                .await
                .unwrap(),
            "the sleep ask waits; nothing is settled"
        );
    }

    // ---- Her offer to step the bath up (spec 2026-12-22-body-wash-and-hot-
    // tub-together-design.md §4.1) ----

    const BODY_WASH_CUE: &str = "（你们正一起淋浴。你想更进一步，用自己的身体帮对方打上泡沫、慢慢搓洗。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）";
    const HOT_TUB_CUE: &str = "（你们正一起泡澡。你想换到按摩浴缸里，和对方一起泡在水流里。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）";
    const STEP_UP_TEXT: &str = "要不要换个洗法？";
    /// The id of a bath whose draw is 0.25.
    const QUARTER: u128 = 2_500;

    #[test]
    fn the_step_up_from_a_shower_is_a_body_wash_and_from_a_bath_a_hot_tub() {
        assert_eq!(
            step_up_of(EventKind::ShoweringTogether),
            Some(LifeChoiceKind::BodyWashTogether)
        );
        assert_eq!(
            step_up_of(EventKind::BathingTogether),
            Some(LifeChoiceKind::HotTubTogether)
        );
        assert_eq!(step_up_of(EventKind::HotSpringTogether), None);
        assert_eq!(step_up_of(EventKind::HavingSexTogether), None);
    }

    #[test]
    fn the_draw_is_fixed_by_the_bath_and_lies_in_the_unit_interval() {
        for n in [0u128, 1, 9_999, 10_000, 123_456_789, u128::MAX] {
            let id = Uuid::from_u128(n);
            let d = fixed_draw(id);
            assert!((0.0..1.0).contains(&d), "{n}");
            assert_eq!(d, fixed_draw(id));
        }
        assert_eq!(fixed_draw(Uuid::from_u128(QUARTER)), 0.25);
    }

    impl Scene {
        /// Her goodwill toward the user, written directly. The turns here are
        /// judged [`PATIENT`], which moves it by nothing.
        async fn set_goodwill(&self, goodwill: f64) {
            sqlx::query("UPDATE engine.companion_affinity SET goodwill = $2 WHERE session_id = $1")
                .bind(self.session_id)
                .bind(goodwill)
                .execute(&self.pool)
                .await
                .unwrap();
        }

        /// A `kind` with `id` under way in the scene's session: begun 10
        /// minutes ago, 20 to go. No choice placed it.
        async fn bath_under_way(&self, kind: EventKind, id: u128) {
            sqlx::query(
                "INSERT INTO engine.persona_events \
                     (id, instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, $5, now() - interval '10 minutes', \
                         now() + interval '20 minutes')",
            )
            .bind(Uuid::from_u128(id))
            .bind(self.instance_id)
            .bind(self.session_id)
            .bind(format!("bath-{id}"))
            .bind(kind.as_str())
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// Change the kind of the accepted ask that placed the event `id`.
        async fn placed_by(&self, id: u128, kind: &str) {
            sqlx::query("UPDATE engine.life_choices SET kind = $2 WHERE event_id = $1")
                .bind(Uuid::from_u128(id))
                .bind(kind)
                .execute(&self.pool)
                .await
                .unwrap();
        }

        /// Her `bathe_together` ask in `session_id`, accepted when the event
        /// `id` began, which it placed.
        async fn her_ask_placed(&self, session_id: Uuid, id: u128) {
            sqlx::query(
                "INSERT INTO engine.life_choices \
                     (session_id, kind, status, asked_at, resolved_at, event_id) \
                 VALUES ($1, 'bathe_together', 'accepted', now() - interval '12 minutes', \
                         now() - interval '10 minutes', $2)",
            )
            .bind(session_id)
            .bind(Uuid::from_u128(id))
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// A compatible pair ([`bath_scene`]) in the shower or the bath (`kind`,
    /// with `id`) the user's yes to her ask placed, at `goodwill`.
    async fn her_bath_scene(pool: &PgPool, kind: EventKind, id: u128, goodwill: f64) -> Scene {
        let s = bath_scene(pool).await;
        s.set_goodwill(goodwill).await;
        s.bath_under_way(kind, id).await;
        s.her_ask_placed(s.session_id, id).await;
        s
    }

    async fn offer_env(pool: &PgPool) -> (AppState, MockServer) {
        let mock = mock_llm(PATIENT, Some(STEP_UP_TEXT)).await;
        (with_models(test_state(pool.clone()), &mock.uri()), mock)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_offers_a_body_wash_during_the_shower_her_ask_started(pool: PgPool) {
        let (state, mock) = offer_env(&pool).await;
        let s = her_bath_scene(&pool, EventKind::ShoweringTogether, QUARTER, 0.30).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
        assert_eq!(s.ask_rows().await[0].1, STEP_UP_TEXT);
        assert_eq!(only_cue(&mock).await, json!(BODY_WASH_CUE));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_offers_a_hot_tub_during_the_bath_her_ask_started(pool: PgPool) {
        let (state, mock) = offer_env(&pool).await;
        let s = her_bath_scene(&pool, EventKind::BathingTogether, QUARTER, 0.30).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["hot_tub_together"]);
        assert_eq!(s.ask_rows().await[0].1, STEP_UP_TEXT);
        assert_eq!(only_cue(&mock).await, json!(HOT_TUB_CUE));
    }

    /// The draw must be under her goodwill, and is the same on every turn of
    /// the bath.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_offer_when_the_draw_is_not_under_her_goodwill(pool: PgPool) {
        let (state, _mock) = offer_env(&pool).await;
        let s = her_bath_scene(&pool, EventKind::ShoweringTogether, QUARTER, 0.25).await;
        s.turn(&state, SEEN).await;
        assert!(s.pending_kinds().await.is_empty(), "goodwill 0.25");
        s.set_goodwill(0.20).await;
        s.turn(&state, SEEN).await;
        assert!(s.pending_kinds().await.is_empty(), "goodwill 0.20");

        s.set_goodwill(0.30).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn goodwill_at_zero_or_below_never_offers_and_at_one_always(pool: PgPool) {
        let (state, _mock) = offer_env(&pool).await;
        // The lowest draw and the highest.
        for (id, draw) in [(10_000, 0.0), (9_999, 0.9999)] {
            assert_eq!(fixed_draw(Uuid::from_u128(id)), draw);
            let s = her_bath_scene(&pool, EventKind::ShoweringTogether, id, 0.0).await;
            s.turn(&state, SEEN).await;
            assert!(s.pending_kinds().await.is_empty(), "draw {draw} at 0");
            s.set_goodwill(-0.5).await;
            s.turn(&state, SEEN).await;
            assert!(s.pending_kinds().await.is_empty(), "draw {draw} at -0.5");
            s.set_goodwill(1.0).await;
            s.turn(&state, SEEN).await;
            assert_eq!(s.pending_kinds().await, ["body_wash_together"], "{draw}");
        }
    }

    /// The same shower offers once an accepted ask of hers is what placed it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_offer_for_a_shower_the_users_own_action_started(pool: PgPool) {
        let (state, _mock) = offer_env(&pool).await;
        let s = bath_scene(&pool).await;
        s.set_goodwill(1.0).await;
        s.bath_under_way(EventKind::ShoweringTogether, QUARTER)
            .await;
        s.turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty());

        s.her_ask_placed(s.session_id, QUARTER).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
    }

    /// A shower an accepted ask of another kind placed offers nothing; the
    /// same row as a `bathe_together` does.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_offer_for_a_shower_another_kind_of_ask_placed(pool: PgPool) {
        let (state, _mock) = offer_env(&pool).await;
        let s = her_bath_scene(&pool, EventKind::ShoweringTogether, QUARTER, 1.0).await;
        s.placed_by(QUARTER, "sleep_together").await;
        s.turn(&state, SEEN).await;
        assert!(s.pending_kinds().await.is_empty(), "sleep_together's");

        s.placed_by(QUARTER, "bathe_together").await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
    }

    /// Her accepted ask and its shower belong to a second session of the
    /// instance: a turn in the first offers nothing until both are its own.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_offer_in_another_session(pool: PgPool) {
        let (state, _mock) = offer_env(&pool).await;
        let s = her_bath_scene(&pool, EventKind::ShoweringTogether, QUARTER, 1.0).await;
        let move_to = |session: Uuid| {
            let pool = pool.clone();
            async move {
                for sql in [
                    "UPDATE engine.persona_events SET session_id = $2 WHERE id = $1",
                    "UPDATE engine.life_choices SET session_id = $2 WHERE event_id = $1",
                ] {
                    sqlx::query(sql)
                        .bind(Uuid::from_u128(QUARTER))
                        .bind(session)
                        .execute(&pool)
                        .await
                        .unwrap();
                }
            }
        };
        move_to(seed_session(&pool, s.user_id, s.instance_id).await).await;
        s.turn(&state, SEEN).await;
        assert!(s.pending_kinds().await.is_empty(), "another session's");

        move_to(s.session_id).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
    }

    /// An offer declined is not raised again in the same bath; one raised
    /// before the bath began does not count.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_offer_is_raised_once_per_bath(pool: PgPool) {
        let (state, mock) = offer_env(&pool).await;
        let s = her_bath_scene(&pool, EventKind::ShoweringTogether, QUARTER, 1.0).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
        sqlx::query(
            "UPDATE engine.life_choices SET status = 'declined', resolved_at = now() \
              WHERE session_id = $1 AND kind = 'body_wash_together'",
        )
        .bind(s.session_id)
        .execute(&pool)
        .await
        .unwrap();
        s.turn(&state, SEEN).await;
        assert!(s.pending_kinds().await.is_empty());
        assert_eq!(s.kinds().await.len(), 2, "her bath ask and one offer");
        assert_eq!(companion_calls(&mock).await.len(), 1);

        sqlx::query(
            "UPDATE engine.life_choices SET asked_at = now() - interval '1 hour' \
              WHERE session_id = $1 AND kind = 'body_wash_together'",
        )
        .bind(s.session_id)
        .execute(&pool)
        .await
        .unwrap();
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
    }

    /// Each scene is asked once the cold war, or the scope, is out of the way.
    /// One turn above the lowest patience does not end a cold war.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_offer_in_a_cold_war_or_for_a_pair_that_is_not_compatible(pool: PgPool) {
        let (state, _mock) = offer_env(&pool).await;
        let s = her_bath_scene(&pool, EventKind::ShoweringTogether, QUARTER, 1.0).await;
        s.set_status("dating", true).await;
        s.turn(&state, SEEN).await;
        assert!(s.cold_war().await);
        assert!(s.pending_kinds().await.is_empty(), "in a cold war");
        s.set_status("dating", false).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);

        let id = QUARTER + 10_000;
        let s = her_bath_scene(&pool, EventKind::ShoweringTogether, id, 1.0).await;
        s.record_bond_only().await;
        s.turn(&state, SEEN).await;
        assert!(s.pending_kinds().await.is_empty(), "not compatible");
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
    }

    /// A fantasy world has no hot tub, and has a body wash.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_does_not_offer_a_hot_tub_outside_a_modern_world(pool: PgPool) {
        let (state, _mock) = offer_env(&pool).await;
        let mut s = her_bath_scene(&pool, EventKind::BathingTogether, QUARTER, 1.0).await;
        s.set_art(json!({"setting": "fantasy"})).await;
        s.turn(&state, SEEN).await;
        assert!(s.pending_kinds().await.is_empty(), "a bath, fantasy");
        s.set_art(json!({"setting": "modern"})).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["hot_tub_together"]);

        let id = QUARTER + 10_000;
        let mut s = her_bath_scene(&pool, EventKind::ShoweringTogether, id, 1.0).await;
        s.set_art(json!({"setting": "fantasy"})).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
    }

    /// An ask pending in another session of the instance closes the runway.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_pending_ask_holds_the_offer_back(pool: PgPool) {
        let (state, mock) = offer_env(&pool).await;
        let s = her_bath_scene(&pool, EventKind::ShoweringTogether, QUARTER, 1.0).await;
        let sibling = seed_session(&pool, s.user_id, s.instance_id).await;
        let waiting = s.pending_in(sibling, recent(5)).await;
        s.turn(&state, SEEN).await;
        assert!(s.pending_kinds().await.is_empty());
        assert!(companion_calls(&mock).await.is_empty());

        sqlx::query(
            "UPDATE engine.life_choices SET status = 'declined', resolved_at = now() \
              WHERE id = $1",
        )
        .bind(waiting)
        .execute(&pool)
        .await
        .unwrap();
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_kinds().await, ["body_wash_together"]);
    }

    /// Lines at 0.5 (tiers 3/3), where a level-3 verdict reads about 0.74 on
    /// both endpoints: on a compatible pair the third warm judged turn asks.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn three_warm_turns_on_a_compatible_pair_ask_to_sleep_together(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty(), "two warm turns are not three");
        assert!(companion_calls(&mock).await.is_empty(), "and cost nothing");

        s.turn(&state, SEEN).await;
        assert_eq!(s.tiers().await, (3, 3));
        assert_eq!(s.kinds().await, vec![pending("sleep_together")]);

        // Her words: an ordinary assistant row, proactive, written as the
        // choice's message.
        let rows = s.ask_rows().await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(s.choices().await[0].2, Some(rows[0].0));
        assert_eq!(rows[0].1, SLEEP_TEXT);
        assert_eq!(rows[0].2.as_deref(), Some("proactive"));
        assert_eq!(only_cue(&mock).await, json!(SLEEP_CUE));
    }

    /// No recorded scopes, or scopes without a chemistry axis, read as an
    /// incompatible pair: the same warm streak asks nothing until the caller's
    /// scopes allow it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn without_compatible_scopes_nothing_fires(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.set_status("dating", false).await;
        // A background keeps the trip ask, which needs no scopes, out of it.
        s.event_under_way(EventKind::ShortTrip).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty(), "no scopes recorded");

        s.record_scopes("neutral_and_relationship", AffinityScope::bond())
            .await;
        s.turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty(), "bond axes only");
        assert!(companion_calls(&mock).await.is_empty());

        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("sleep_together")]);
    }

    /// Lines at 0.7 (tiers 4/4): five warm judged turns among the newest
    /// eight propose, four do not. The cold turns (warmth level 2) keep any
    /// three in a row from asking to sleep together first.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn five_of_eight_warm_turns_at_tier_four_propose(pool: PgPool) {
        let warm = mock_llm(WARM, Some(PROPOSE_TEXT)).await;
        let cold = mock_llm(PATIENT, Some(PROPOSE_TEXT)).await;
        let warm_state = with_models(test_state(pool.clone()), &warm.uri());
        let cold_state = with_models(test_state(pool.clone()), &cold.uri());
        let state = |is_warm: bool| if is_warm { &warm_state } else { &cold_state };

        // Not hygienic: no bath ask. Out of her meal hours: no meal ask
        // either.
        let mut s = scene_with_lines(&pool, 0.7, 0.7).await;
        s.set_art(json!({"hygienic": false})).await;
        s.set_zone(&zone_at_local_hour(3)).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        for (i, is_warm) in [false, true, true, false, true, true, false, true]
            .into_iter()
            .enumerate()
        {
            assert!(s.kinds().await.is_empty(), "nothing before turn {}", i + 1);
            s.turn(state(is_warm), SEEN).await;
        }
        assert_eq!(s.tiers().await, (4, 4));
        assert_eq!(s.kinds().await, vec![pending("propose")]);
        assert_eq!(only_cue(&warm).await, json!(PROPOSE_CUE));
        assert!(companion_calls(&cold).await.is_empty());

        let mut four = scene_with_lines(&pool, 0.7, 0.7).await;
        four.set_art(json!({"hygienic": false})).await;
        four.set_zone(&zone_at_local_hour(3)).await;
        four.record_scopes("full", AffinityScope::chemistry()).await;
        four.set_status("dating", false).await;
        for is_warm in [true, false, true, true, false, true, false, false] {
            four.turn(state(is_warm), SEEN).await;
        }
        assert!(four.kinds().await.is_empty(), "four of eight");
        assert_eq!(companion_calls(&warm).await.len(), 1, "the first ask only");
    }

    /// When both kinds qualify on one turn, she proposes. The warm turns run
    /// while the pair is not yet compatible, so the turn the scopes allow is
    /// the first where either could fire, and both do.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn propose_wins_when_both_qualify(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.7, 0.7).await;
        s.set_status("dating", false).await;
        // A background keeps the trip ask, which needs no scopes, out of it.
        s.event_under_way(EventKind::ShortTrip).await;
        let mock = mock_llm(WARM, Some(PROPOSE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..7 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty());
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("propose")]);
        assert_eq!(only_cue(&mock).await, json!(PROPOSE_CUE));
    }

    /// A kind once ignored (or accepted) has had its answer: however warm the
    /// turns, it is not asked again in the session.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_ignored_kind_is_settled(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for status in ["ignored", "accepted"] {
            let s = scene_with_lines(&pool, 0.5, 0.5).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("dating", false).await;
            // A background keeps the trip ask out of it.
            s.event_under_way(EventKind::ShortTrip).await;
            // A bath taken yesterday keeps the bath ask out of it.
            s.seed_romantic(LifeChoiceKind::BatheTogether, "accepted", Duration::days(1))
                .await;
            s.seed_romantic(LifeChoiceKind::SleepTogether, status, Duration::hours(1))
                .await;
            for _ in 0..4 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(s.kinds().await.len(), 2, "{status}");
        }
        assert!(companion_calls(&mock).await.is_empty());
    }

    /// One pending ask at a time: an `ask_for_space` waiting for its answer
    /// holds the romantic ask back; once answered, the same streak asks.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_pending_ask_for_space_blocks_a_romantic_ask(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        s.seed_choice("pending", Duration::minutes(1)).await;

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(
            s.kinds().await,
            vec![("ask_for_space".into(), "pending".into(), Some(3))]
        );
        assert!(companion_calls(&mock).await.is_empty());

        sqlx::query(
            "UPDATE engine.life_choices \
                SET status = 'declined', resolved_at = asked_at + interval '1 second' \
              WHERE session_id = $1",
        )
        .bind(s.session_id)
        .execute(&pool)
        .await
        .unwrap();
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await[1], pending("sleep_together"));
    }

    /// A decline settles nothing: the kind re-arms once a fresh streak has
    /// run after the answer. Warm turns from before it belong to the episode.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_declined_kind_re_arms_after_a_fresh_streak(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        s.age_events(Duration::hours(2)).await;
        s.seed_romantic(
            LifeChoiceKind::SleepTogether,
            "declined",
            Duration::hours(1),
        )
        .await;

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await.len(), 1, "two fresh turns are not three");
        assert!(companion_calls(&mock).await.is_empty());
        s.turn(&state, SEEN).await;
        assert_eq!(
            s.kinds().await,
            vec![
                ("sleep_together".into(), "declined".into(), None),
                pending("sleep_together"),
            ]
        );
    }

    // ---- The arrest ----

    const BAIL_TEXT: &str = "我被抓了，你能来保释我吗？";
    /// Event ids whose arrest roll hits and misses.
    const ARREST: u128 = 3;
    const NO_ARREST: u128 = 4;

    impl Scene {
        /// A `police_encounter` of the instance with `id`, started
        /// `minutes_ago` and lasting half an hour.
        async fn police_encounter(&self, id: u128, minutes_ago: i64) {
            sqlx::query(
                "INSERT INTO engine.persona_events \
                     (id, instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, 'police_encounter', \
                         now() - make_interval(mins => $5), \
                         now() - make_interval(mins => $5) + interval '30 minutes')",
            )
            .bind(Uuid::from_u128(id))
            .bind(self.instance_id)
            .bind(self.session_id)
            .bind(format!("police-{id}"))
            .bind(minutes_ago as i32)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    #[test]
    fn one_police_event_in_three_ends_in_an_arrest() {
        assert!(arrested(Uuid::from_u128(ARREST)));
        assert!(!arrested(Uuid::from_u128(NO_ARREST)));
        let hits = (0..300u128)
            .filter(|i| arrested(Uuid::from_u128(*i)))
            .count();
        assert_eq!(hits, 100);
    }

    /// Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §10.2:
    /// a thief whose police event of the last hour ends in an arrest asks for
    /// bail on the user's next judged turn, once for that event.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_arrested_thief_asks_for_bail_once(pool: PgPool) {
        let mut s = scene_with_lines(&pool, 0.0, 0.0).await;
        s.set_art(json!({"loves_stealing": true})).await;
        s.police_encounter(ARREST, 40).await;
        let mock = mock_llm(PATIENT, Some(BAIL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("bail_out")]);
        let rows = s.ask_rows().await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].1, BAIL_TEXT);
        assert_eq!(
            only_cue(&mock).await,
            json!("（你刚才被警察拦下问话，结果被抓了。你联系对方，问对方愿不愿意来保释你，希望对方给你一个答复。）")
        );

        // Answered in words, it is not asked again for the same event.
        s.converting_turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        let kinds = s.kinds().await;
        assert_eq!(kinds.len(), 1, "{kinds:?}");
        assert_eq!(kinds[0].1, "ignored");
        // And nothing took her away: the police event has run out.
        let current = EventRepo { pool: &pool }
            .current(s.instance_id, None, Utc::now(), None)
            .await
            .unwrap();
        assert!(current.foreground.is_none(), "{:?}", current.foreground);
    }

    /// §10.2: not for a persona who does not love stealing, not for an event
    /// whose roll misses, and not after the hour. In `crime_city` an unset
    /// key reads as a thief's.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bail_is_for_a_thief_an_arrest_and_the_hour(pool: PgPool) {
        let mock = mock_llm(PATIENT, Some(BAIL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (n, (art, id, minutes_ago, asked)) in [
            (json!({}), ARREST, 10, false),
            (json!({"loves_stealing": false}), ARREST, 10, false),
            (json!({"loves_stealing": true}), NO_ARREST, 10, false),
            (json!({"loves_stealing": true}), ARREST, 61, false),
            (json!({"loves_stealing": true}), ARREST, 59, true),
            (json!({"setting": "crime_city"}), ARREST, 10, true),
            (
                json!({"setting": "crime_city", "loves_stealing": false}),
                ARREST,
                10,
                false,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut s = scene_with_lines(&pool, 0.0, 0.0).await;
            s.set_art(art.clone()).await;
            // The id is the row's key: one per scene, the roll kept.
            s.police_encounter(id + 3 * (n as u128 + 1), minutes_ago)
                .await;
            s.turn(&state, SEEN).await;
            let want = if asked {
                vec![pending("bail_out")]
            } else {
                vec![]
            };
            assert_eq!(s.kinds().await, want, "{art} {minutes_ago}m");
        }
    }

    /// §10.2: she does not say she was arrested while she is with the user
    /// (a together event under way, or a trip together), where ghosting is
    /// switched off (a decline would be twelve hours of silence), or for a
    /// police event that has not started.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bail_is_not_asked_with_the_user_without_ghosting_or_ahead_of_time(pool: PgPool) {
        let mock = mock_llm(PATIENT, Some(BAIL_TEXT)).await;
        let on = with_models(test_state(pool.clone()), &mock.uri());
        let mut off = with_models(test_state(pool.clone()), &mock.uri());
        off.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.chat_companion]\nmodel = \"companion\"\n\
                 [tasks.affinity_evaluation]\nmodel = \"judge\"\n\
                 [tasks.pde_decision]\nmodel = \"judge\"\nghosting = false\n",
            )
            .unwrap(),
        );
        let thief = json!({"loves_stealing": true});

        // With the user in a together event: the police event has run out.
        let mut s = scene_with_lines(&pool, 0.0, 0.0).await;
        s.set_art(thief.clone()).await;
        s.police_encounter(ARREST + 300, 40).await;
        s.event_under_way(EventKind::EatingTogether).await;
        s.turn(&on, SEEN).await;
        assert!(s.kinds().await.is_empty(), "eating together");

        // On a trip together.
        let mut s = scene_with_lines(&pool, 0.0, 0.0).await;
        s.set_art(thief.clone()).await;
        s.police_encounter(ARREST + 303, 40).await;
        s.event_under_way(EventKind::TravelingTogether).await;
        s.turn(&on, SEEN).await;
        assert!(s.kinds().await.is_empty(), "traveling together");

        // Ghosting off.
        let mut s = scene_with_lines(&pool, 0.0, 0.0).await;
        s.set_art(thief.clone()).await;
        s.police_encounter(ARREST + 306, 10).await;
        s.turn(&off, SEEN).await;
        assert!(s.kinds().await.is_empty(), "ghosting off");
        // The same scene with ghosting on is asked: the switch alone held it.
        s.turn(&on, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("bail_out")]);

        // A police event that has not started.
        let mut s = scene_with_lines(&pool, 0.0, 0.0).await;
        s.set_art(thief).await;
        s.police_encounter(ARREST + 309, -5).await;
        s.turn(&on, SEEN).await;
        assert!(s.kinds().await.is_empty(), "not started");
    }

    /// §10.3: taken away, she puts no choice to the user, as during a
    /// separation.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_asks_nothing_while_taken_away(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_bond_only().await;
        s.set_status("partner", false).await;
        s.event_under_way(EventKind::TakenAway).await;
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty());
    }

    /// §10.2: a cold war does not hold the bail ask back, and it goes before
    /// the break-up a cold war brings.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bail_is_asked_in_a_cold_war(pool: PgPool) {
        let mut s = scene_with_lines(&pool, 0.0, 0.0).await;
        s.set_art(json!({"loves_stealing": true})).await;
        s.set_status("dating", true).await;
        s.police_encounter(ARREST, 5).await;
        let mock = mock_llm(LOW_PATIENCE, Some(BAIL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("bail_out")]);
    }

    // ---- Traveling together ----

    const TRAVEL_TEXT: &str = "这周末我们一起出去玩吧？";

    impl Scene {
        /// An event of `kind` under way on the instance for the next day.
        async fn event_under_way(&self, kind: EventKind) {
            self.event_under_way_as(kind, "under-way").await;
        }

        /// [`Self::event_under_way`] under `event_key`, for a second row in
        /// the session (the key is unique in it).
        async fn event_under_way_as(&self, kind: EventKind, event_key: &str) {
            let now = Utc::now();
            EventRepo { pool: &self.pool }
                .insert_preempting(&NewEvent {
                    instance_id: self.instance_id,
                    session_id: self.session_id,
                    event_key,
                    kind,
                    started_at: now - Duration::hours(1),
                    ends_at: now + Duration::hours(24),
                })
                .await
                .unwrap();
        }

        /// The scopes of a pair with no chemistry axis, so no romantic ask
        /// gets in first.
        async fn record_bond_only(&self) {
            self.record_scopes("neutral_and_relationship", AffinityScope::bond())
                .await;
        }
    }

    #[test]
    fn travel_qualifies_table() {
        let hot = |n| {
            vec![
                JudgedEndpoints {
                    warmth: 0.8,
                    patience: 0.8,
                    patience_grade: 2,
                };
                n
            ]
        };
        assert!(travel_qualifies(3, &hot(3)));
        assert!(travel_qualifies(5, &hot(3)));
        assert!(!travel_qualifies(2, &hot(3)), "bond below 3");
        assert!(!travel_qualifies(3, &hot(2)), "two is not three");
        let mut cool = hot(3);
        cool[2].patience = 0.7;
        assert!(!travel_qualifies(3, &cool), "0.7 is not above 0.7");
    }

    /// The trip needs no chemistry axis in scope: a pair the romantic kinds
    /// never reach is asked on its third warm turn.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn three_warm_turns_ask_a_bond_only_pair_to_travel(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_bond_only().await;
        s.set_status("partner", false).await;
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty(), "two warm turns are not three");

        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("travel_together")]);
        let rows = s.ask_rows().await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].1, TRAVEL_TEXT);
    }

    /// Everything the one generation was sent, as one string.
    async fn only_prompt(mock: &MockServer) -> String {
        let calls = companion_calls(mock).await;
        assert_eq!(calls.len(), 1, "one generation");
        calls[0]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["content"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Her ask is written under the scopes the pair's replies recorded, so a
    /// compatible pair at (3, 3) reads its own composed name.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_ask_reads_the_pairs_recorded_scopes(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("sleep_together")]);
        let prompt = only_prompt(&mock).await;
        assert!(prompt.contains("论感情，你们现在是恋人未满"), "{prompt}");
        // The recorded scope itself, not a wider one: it has no warmth axis,
        // so the warm pair's pet-name line stays out.
        assert!(!prompt.contains("可以用一些亲昵的称呼"), "{prompt}");
    }

    /// Recorded scopes without a chemistry axis keep the chemistry-1 name in
    /// her ask; a pair with no scopes recorded reads as compatible.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_trip_ask_follows_recorded_scopes_and_defaults_to_compatible(pool: PgPool) {
        let bond_only = scene_with_lines(&pool, 0.5, 0.5).await;
        bond_only.record_bond_only().await;
        bond_only.set_status("partner", false).await;
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for _ in 0..3 {
            bond_only.turn(&state, SEEN).await;
        }
        assert_eq!(bond_only.kinds().await, vec![pending("travel_together")]);
        let prompt = only_prompt(&mock).await;
        assert!(prompt.contains("论感情，你们现在是死党"), "{prompt}");

        let unrecorded = scene_with_lines(&pool, 0.5, 0.5).await;
        unrecorded.set_status("partner", false).await;
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for _ in 0..3 {
            unrecorded.turn(&state, SEEN).await;
        }
        assert_eq!(unrecorded.kinds().await, vec![pending("travel_together")]);
        let prompt = only_prompt(&mock).await;
        assert!(prompt.contains("论感情，你们现在是恋人未满"), "{prompt}");
        // Every axis is in scope, warmth included.
        assert!(prompt.contains("可以用一些亲昵的称呼"), "{prompt}");
    }

    /// The cold-war message keeps the engine's default scopes, whatever the
    /// pair recorded.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_cold_war_message_keeps_the_default_scopes(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.45, 0.45).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.cold_war().await);
        let prompt = only_prompt(&mock).await;
        assert!(prompt.contains("你是用户的死党"), "{prompt}");
        assert!(!prompt.contains("恋人未满"), "{prompt}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_romantic_ask_goes_before_a_trip(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("sleep_together")]);
    }

    /// Accepted or ignored holds the next ask back fourteen days; a decline
    /// holds it only until a fresh streak.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_answered_trip_waits_fourteen_days(pool: PgPool) {
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (status, days, asks) in [
            ("accepted", 13, false),
            ("ignored", 13, false),
            ("accepted", 15, true),
            ("declined", 1, true),
        ] {
            let s = scene_with_lines(&pool, 0.5, 0.5).await;
            s.record_bond_only().await;
            s.set_status("partner", false).await;
            s.seed_romantic(LifeChoiceKind::TravelTogether, status, Duration::days(days))
                .await;
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(
                s.kinds().await.contains(&pending("travel_together")),
                asks,
                "{status} {days} days ago"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_does_not_ask_to_travel_during_a_background(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_bond_only().await;
        s.set_status("partner", false).await;
        s.event_under_way(EventKind::ShortTrip).await;
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty());
    }

    /// The trip keeps her romantic asks open.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_trip_together_leaves_a_romantic_ask_open(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s.event_under_way(EventKind::TravelingTogether).await;
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("sleep_together")]);
    }

    // ---- Her status asks (spec 2026-11-23-affinity-50 §7.1–§7.3) ----

    const CONFESS_CUE: &str = "（你发现自己喜欢上对方了。你决定郑重地向对方告白，问对方愿不愿意和你在一起，希望对方给你一个答复。）";
    const PARTNER_CUE: &str =
        "（你越来越觉得对方是值得托付的人。你决定郑重地提出和对方结成伙伴，希望对方给你一个答复。）";
    const BREAK_UP_CUE: &str =
        "（这段冷战让你心灰意冷。你决定郑重地向对方提出分手，希望对方给你一个答复。）";
    const CONFESS_TEXT: &str = "我好像喜欢上你了，你愿意和我在一起吗？";
    const PARTNER_TEXT: &str = "我们结成伙伴吧，好吗？";
    const BREAK_UP_TEXT: &str = "我们分手吧。";
    /// The newest judged turns of a proposal scene: five warm among eight,
    /// never three warm in a row.
    const FIVE_OF_EIGHT: [bool; 8] = [false, true, true, false, true, true, false, true];

    impl Scene {
        /// A status change `ago` ago: the `relationship` event it wrote, from
        /// `from` to `to`. The row's own status is [`Self::set_status`]'s.
        async fn seed_status_change(&self, from: &str, to: &str, ago: Duration) {
            sqlx::query(
                "INSERT INTO engine.companion_affinity_events \
                   (affinity_id, event_type, context, created_at) \
                 SELECT id, 'relationship', \
                        jsonb_build_object('from', $2::text, 'to', $3::text), \
                        now() - make_interval(secs => $4) \
                   FROM engine.companion_affinity WHERE session_id = $1",
            )
            .bind(self.session_id)
            .bind(from)
            .bind(to)
            .bind(ago.num_seconds() as f64)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// A compatible pair in `status` whose chemistry leads: bond 0.2 (tier
    /// 2), chemistry 0.5 (tier 3). A level-3 verdict reads warmth about 0.74
    /// and patience about 0.59, so no turn is warm enough for the bed. Not
    /// hygienic, so no bath.
    async fn chemistry_led(pool: &PgPool, status: &str) -> Scene {
        let mut s = scene_with_lines(pool, 0.2, 0.5).await;
        s.set_art(json!({"hygienic": false})).await;
        s.set_zone(&zone_at_local_hour(3)).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status(status, false).await;
        s
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_compatible_chemistry_led_warm_pair_is_confessed_to(pool: PgPool) {
        let s = chemistry_led(&pool, "none").await;
        let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty(), "two warm turns are not three");

        s.turn(&state, SEEN).await;
        assert_eq!(s.tiers().await, (2, 3));
        assert_eq!(s.kinds().await, vec![pending("confess")]);
        assert_eq!(s.ask_rows().await[0].1, CONFESS_TEXT);
        assert_eq!(only_cue(&mock).await, json!(CONFESS_CUE));
    }

    /// Spec 2026-12-20-need-system-2-0-design.md §11.4: on a turn whose
    /// message woke her she raises no ask; the next ordinary turn does.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn woken_in_the_night_she_asks_for_nothing(pool: PgPool) {
        let s = chemistry_led(&pool, "none").await;
        let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        s.woken_turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty(), "the third warm turn woke her");

        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("confess")]);
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §4.2: an avoidant persona confesses on the
    /// newest five warm turns, an anxious one on two, and a value that is not
    /// a boolean reads as secure.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn attachment_moves_how_soon_she_confesses(pool: PgPool) {
        for (avoidant, streak) in [(json!(true), 5), (json!(false), 2), (json!("true"), 3)] {
            let mut s = chemistry_led(&pool, "none").await;
            s.set_art(json!({"hygienic": false, "avoidant": avoidant}))
                .await;
            // The card above replaces the one that pinned her clock: pin it
            // again, out of the meal hours, so no meal invitation comes first.
            s.set_zone(&zone_at_local_hour(3)).await;
            let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
            let state = with_models(test_state(pool.clone()), &mock.uri());

            for _ in 1..streak {
                s.turn(&state, SEEN).await;
            }
            assert!(
                s.kinds().await.is_empty(),
                "{avoidant}: one short of {streak}"
            );
            s.turn(&state, SEEN).await;
            assert_eq!(s.kinds().await, vec![pending("confess")], "{avoidant}");
            assert_eq!(only_cue(&mock).await, json!(CONFESS_CUE), "{avoidant}");
        }
    }

    /// The same counts for her offer of a partnership.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn attachment_moves_how_soon_she_offers_a_partnership(pool: PgPool) {
        for (avoidant, streak) in [(true, 5), (false, 2)] {
            let mut s = scene_with_lines(&pool, 0.5, 0.2).await;
            s.set_art(json!({"avoidant": avoidant})).await;
            s.record_bond_only().await;
            let mock = mock_llm(PATIENT, Some(PARTNER_TEXT)).await;
            let state = with_models(test_state(pool.clone()), &mock.uri());

            for _ in 1..streak {
                s.turn(&state, SEEN).await;
            }
            assert!(
                s.kinds().await.is_empty(),
                "{avoidant}: one short of {streak}"
            );
            s.turn(&state, SEEN).await;
            assert_eq!(s.kinds().await, vec![pending("partner_up")], "{avoidant}");
        }
    }

    /// The same lines on bond-only scopes: not compatible, so no confession;
    /// bond neither leads nor reaches tier 3, so no partnership or trip.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_incompatible_chemistry_led_pair_is_asked_nothing(pool: PgPool) {
        let mut s = scene_with_lines(&pool, 0.2, 0.5).await;
        s.set_zone(&zone_at_local_hour(3)).await;
        s.record_bond_only().await;
        let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..4 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.tiers().await, (2, 3));
        assert!(s.kinds().await.is_empty());
        assert!(companion_calls(&mock).await.is_empty());
    }

    /// Bond leads at tier 3 (0.5 over chemistry 0.2) and three judged turns
    /// have the top patience level, which reads about 0.74: she offers a
    /// partnership, whatever the scopes. Their warmth stays low, so no trip.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bond_led_patient_pair_is_offered_a_partnership(pool: PgPool) {
        let s = scene_with_lines(&pool, 0.5, 0.2).await;
        s.record_bond_only().await;
        let mock = mock_llm(PATIENT, Some(PARTNER_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(
            s.kinds().await.is_empty(),
            "two patient turns are not three"
        );

        s.turn(&state, SEEN).await;
        assert_eq!(s.tiers().await, (3, 2));
        assert_eq!(s.kinds().await, vec![pending("partner_up")]);
        assert_eq!(only_cue(&mock).await, json!(PARTNER_CUE));
    }

    /// A bare partnership: her sleep ask is to fall asleep side by side at
    /// chemistry tier 3, and for sex at tier 4. Bond leads, so she does not
    /// confess.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_partner_is_asked_to_fall_asleep_at_chemistry_three_and_for_sex_at_four(
        pool: PgPool,
    ) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (bond, chem, tiers, kind) in [
            (0.55, 0.5, (3, 3), "fall_asleep_together"),
            (0.75, 0.7, (4, 4), "sleep_together"),
        ] {
            let mut s = scene_with_lines(&pool, bond, chem).await;
            // Near her bedtime: she asks to fall asleep only then.
            s.set_zone(&zone_at_local_hour(0)).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("partner", false).await;
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(s.tiers().await, tiers);
            assert_eq!(s.kinds().await, vec![pending(kind)], "{tiers:?}");
        }
        assert_eq!(companion_calls(&mock).await.len(), 2);
    }

    /// Her confession waits fourteen days after its last answer of any sort,
    /// a decline included, and fourteen days after the status last changed.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_confession_waits_fourteen_days(pool: PgPool) {
        let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (days, asks) in [(1, false), (15, true)] {
            let s = chemistry_led(&pool, "none").await;
            s.seed_romantic(LifeChoiceKind::Confess, "declined", Duration::days(days))
                .await;
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            let mut kinds = vec![("confess".into(), "declined".into(), None)];
            if asks {
                kinds.push(pending("confess"));
            }
            assert_eq!(s.kinds().await, kinds, "declined {days} days ago");
        }

        // They broke up a day ago.
        let s = chemistry_led(&pool, "ex").await;
        s.seed_status_change("dating", "ex", Duration::days(1))
            .await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty(), "the status changed a day ago");
        assert_eq!(companion_calls(&mock).await.len(), 1, "fifteen days only");
    }

    /// A second lap: she was accepted once, they broke up, and both lie
    /// twenty days back. The once-only rule does not hold a confession; only
    /// its waits do, and they are over.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_second_lap_after_a_break_up(pool: PgPool) {
        let s = chemistry_led(&pool, "ex").await;
        s.seed_romantic(LifeChoiceKind::Confess, "accepted", Duration::days(20))
            .await;
        s.seed_status_change("dating", "ex", Duration::days(20))
            .await;
        let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(
            s.kinds().await,
            vec![
                ("confess".into(), "accepted".into(), None),
                pending("confess"),
            ]
        );
    }

    /// In a cold war over a breakable status, three judged turns at the
    /// judge's lowest patience level make her ask to break up. Over `none`
    /// there is nothing to end.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_asks_to_break_up_after_three_more_lowest_turns(pool: PgPool) {
        let mock = mock_llm(LOW_PATIENCE, Some(BREAK_UP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (status, asks) in [("dating", true), ("none", false)] {
            let s = scene(&pool).await;
            s.set_status(status, true).await;

            s.turn(&state, SEEN).await;
            s.turn(&state, SEEN).await;
            assert!(s.kinds().await.is_empty(), "{status}: two are not three");

            s.turn(&state, SEEN).await;
            let kinds = if asks {
                vec![pending("break_up")]
            } else {
                vec![]
            };
            assert_eq!(s.kinds().await, kinds, "{status}");
            assert!(s.cold_war().await, "{status}: the cold war goes on");
        }
        assert_eq!(only_cue(&mock).await, json!(BREAK_UP_CUE));
    }

    /// The turn that starts a cold war writes a `relationship` event, which
    /// moves the streak anchor: the turns that started it do not also make
    /// her ask to break up. Three more at the lowest level do.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_turn_that_starts_a_cold_war_does_not_ask_to_break_up(pool: PgPool) {
        let s = scene(&pool).await;
        s.set_status("dating", false).await;
        let mock = mock_llm(LOW_PATIENCE, Some(COLD_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.cold_war().await);
        assert_eq!(s.cold_war_rows().await, vec![proactive(COLD_TEXT)]);
        assert!(s.choices().await.is_empty(), "no choice row");

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(s.choices().await.is_empty(), "two turns since it started");
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("break_up")]);
        assert_eq!(companion_calls(&mock).await.len(), 2);
    }

    /// Only a couple is proposed to: the turns that propose at `dating`
    /// (`five_of_eight_warm_turns_at_tier_four_propose`) ask nothing of a
    /// partner, and once three warm turns run in a row she asks for the bed.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_proposal_needs_a_couple(pool: PgPool) {
        let warm = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let cold = mock_llm(PATIENT, Some(SLEEP_TEXT)).await;
        let warm_state = with_models(test_state(pool.clone()), &warm.uri());
        let cold_state = with_models(test_state(pool.clone()), &cold.uri());

        let mut s = scene_with_lines(&pool, 0.7, 0.7).await;
        s.set_art(json!({"hygienic": false})).await;
        s.set_zone(&zone_at_local_hour(3)).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("partner", false).await;
        for is_warm in FIVE_OF_EIGHT {
            s.turn(if is_warm { &warm_state } else { &cold_state }, SEEN)
                .await;
        }
        assert_eq!(s.tiers().await, (4, 4));
        assert!(s.kinds().await.is_empty(), "no proposal");

        s.turn(&warm_state, SEEN).await;
        s.turn(&warm_state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("sleep_together")]);
    }

    /// An ignored proposal waits fourteen days; it is not settled for good.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_ignored_proposal_waits_fourteen_days(pool: PgPool) {
        let warm = mock_llm(WARM, Some(PROPOSE_TEXT)).await;
        let cold = mock_llm(PATIENT, Some(PROPOSE_TEXT)).await;
        let warm_state = with_models(test_state(pool.clone()), &warm.uri());
        let cold_state = with_models(test_state(pool.clone()), &cold.uri());

        for (days, asks) in [(1, false), (15, true)] {
            let mut s = scene_with_lines(&pool, 0.7, 0.7).await;
            s.set_art(json!({"hygienic": false})).await;
            s.set_zone(&zone_at_local_hour(3)).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("dating", false).await;
            s.seed_romantic(LifeChoiceKind::Propose, "ignored", Duration::days(days))
                .await;
            for is_warm in FIVE_OF_EIGHT {
                s.turn(if is_warm { &warm_state } else { &cold_state }, SEEN)
                    .await;
            }
            let mut kinds = vec![("propose".into(), "ignored".into(), None)];
            if asks {
                kinds.push(pending("propose"));
            }
            assert_eq!(s.kinds().await, kinds, "ignored {days} days ago");
        }
    }

    /// Neither status ask is made while a cold war is on (spec
    /// 2026-11-23-affinity-50 §7.3). As in `no_warm_ask_during_a_cold_war`,
    /// the turns run while a sibling session's pending ask closes the runway,
    /// and the check is then called on its own.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_confession_or_partnership_during_a_cold_war(pool: PgPool) {
        for (kind, bond, chem, verdict) in [
            (LifeChoiceKind::Confess, 0.2, 0.5, WARM),
            (LifeChoiceKind::PartnerUp, 0.5, 0.2, PATIENT),
        ] {
            let mock = mock_llm(verdict, Some(CONFESS_TEXT)).await;
            let state = with_models(test_state(pool.clone()), &mock.uri());
            let s = scene_with_lines(&pool, bond, chem).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            let sibling = seed_session(&pool, s.user_id, s.instance_id).await;
            s.pending_in(sibling, Utc::now() - Duration::minutes(1))
                .await;
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert!(s.kinds().await.is_empty(), "the runway was closed");
            sqlx::query(
                "UPDATE engine.life_choices SET status = 'declined', resolved_at = now() \
                  WHERE session_id = $1",
            )
            .bind(sibling)
            .execute(&pool)
            .await
            .unwrap();

            let check = || async {
                let (persona, session_id) = (&s.persona, s.session_id);
                let a = &load_decayed(&state, session_id)
                    .await
                    .unwrap()
                    .expect("row");
                match kind {
                    LifeChoiceKind::Confess => {
                        try_confess(&state, session_id, s.user_id, s.instance_id, persona, a).await
                    }
                    _ => {
                        try_partner_up(&state, session_id, s.user_id, s.instance_id, persona, a)
                            .await
                    }
                }
                .unwrap()
            };
            s.set_status("none", true).await;
            check().await;
            assert!(s.kinds().await.is_empty(), "{kind:?} during a cold war");

            s.set_status("none", false).await;
            check().await;
            assert_eq!(
                s.kinds().await,
                vec![pending(kind.as_str())],
                "{kind:?} once it is over"
            );
            assert_eq!(companion_calls(&mock).await.len(), 1, "{kind:?}");
        }
    }

    // ---- Her ask without protection, and out of temper (spec 2026-12-29-
    // angry-sex-unprotected-ask-and-two-together-actions-design.md §4, §5) ----

    const ANGRY_TEXT: &str = "我现在一肚子火，你来不来？";
    const ANGRY_CUE: &str = "（你心里憋着一股火，不想讲道理，只想和对方狠狠做一场，把火发泄出来。你直接开口，问对方来不来，希望对方给你一个答复。）";
    /// Event ids whose draw is just under the base chance, and on it.
    const UNDER: u128 = 2_499;
    const NOT_UNDER: u128 = 2_500;

    /// (kind, variant) of an ask.
    fn asked(variant: Option<&str>) -> (String, Option<String>) {
        ("sleep_together".into(), variant.map(Into::into))
    }

    impl Scene {
        /// `n` messages of the user's, earlier today.
        async fn talk(&self, n: i32) {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 SELECT $1, 'user', '嗯', now() - interval '20 hours' + make_interval(secs => i) \
                   FROM generate_series(1, $2) i",
            )
            .bind(self.session_id)
            .bind(n)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// A `kind` of half an hour with `id`, started `minutes_ago`.
        async fn event_ago(&self, id: u128, kind: EventKind, minutes_ago: i32) {
            sqlx::query(
                "INSERT INTO engine.persona_events \
                     (id, instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, $5, now() - make_interval(mins => $6), \
                         now() - make_interval(mins => $6) + interval '30 minutes')",
            )
            .bind(Uuid::from_u128(id))
            .bind(self.instance_id)
            .bind(self.session_id)
            .bind(format!("event-{id}"))
            .bind(kind.as_str())
            .bind(minutes_ago)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// A `sleep_together` ask of `variant` in `status`, asked `ago` ago in
        /// `session_id`.
        async fn sleep_asked(
            &self,
            session_id: Uuid,
            variant: Option<&str>,
            status: &str,
            ago: Duration,
        ) {
            sqlx::query(
                "INSERT INTO engine.life_choices \
                     (session_id, kind, status, variant, asked_at, resolved_at) \
                 VALUES ($1, 'sleep_together', $2, $3, now() - make_interval(secs => $4), \
                         now() - make_interval(secs => $4))",
            )
            .bind(session_id)
            .bind(status)
            .bind(variant)
            .bind(ago.num_seconds() as f64)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// Her pending ask answered with a yes that placed nothing.
        async fn accept_pending(&self) {
            sqlx::query(
                "UPDATE engine.life_choices SET status = 'accepted', resolved_at = now() \
                  WHERE session_id = $1 AND status = 'pending'",
            )
            .bind(self.session_id)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        /// (kind, variant) of the pending choices.
        async fn pending_variants(&self) -> Vec<(String, Option<String>)> {
            sqlx::query_as(
                "SELECT kind, variant FROM engine.life_choices \
                  WHERE session_id = $1 AND status = 'pending'",
            )
            .bind(self.session_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        /// The user's `sex_together`, accepted.
        async fn users_sex(&self, protection: bool) {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
                 VALUES ($1, 'user', '', $2)",
            )
            .bind(self.session_id)
            .bind(json!({"action": {
                "type": "sex_together", "protection": protection, "response": "accept",
            }}))
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// A compatible couple at bond 3 and chemistry 4 whose card is `art`, with
    /// a background under way so that no trip is asked when the bed is not.
    async fn close_scene(pool: &PgPool, mut art: serde_json::Value) -> Scene {
        let mut s = scene_with_lines(pool, 0.5, 0.7).await;
        art["hygienic"] = json!(false);
        s.set_art(art).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s.event_under_way(EventKind::ShortTrip).await;
        s
    }

    async fn three_warm(s: &Scene, state: &AppState) -> Vec<(String, Option<String>)> {
        for _ in 0..3 {
            s.turn(state, SEEN).await;
        }
        s.pending_variants().await
    }

    /// The ask gives nothing away: its cue is the ordinary one.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_closer_pair_is_asked_without_protection_in_the_same_words(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = close_scene(&pool, json!({})).await;
        assert_eq!(
            three_warm(&s, &state).await,
            vec![asked(Some("unprotected"))]
        );
        assert_eq!(s.tiers().await, (3, 4));
        assert_eq!(only_cue(&mock).await, json!(SLEEP_CUE));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_card_that_dislikes_risk_is_asked_as_before(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (risky, variant) in [("dislike", None), ("like", Some("unprotected"))] {
            let s = close_scene(&pool, json!({"risky": risky})).await;
            assert_eq!(
                three_warm(&s, &state).await,
                vec![asked(variant)],
                "{risky}"
            );
        }
    }

    /// A virgin's card takes the step only after an ordinary ask of hers was
    /// accepted; an `angry` one and the user's own do not count, and the
    /// user's own does not close the ordinary one either.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_virgin_takes_the_step_after_an_ordinary_yes(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = close_scene(&pool, json!({"is_virgin": true})).await;
        s.users_sex(true).await;
        s.sleep_asked(s.session_id, Some("angry"), "accepted", Duration::days(9))
            .await;
        assert_eq!(three_warm(&s, &state).await, vec![asked(None)]);
        s.accept_pending().await;
        assert_eq!(
            three_warm(&s, &state).await,
            vec![asked(Some("unprotected"))]
        );
        s.accept_pending().await;
        assert!(three_warm(&s, &state).await.is_empty(), "both settled");
    }

    /// The user's own sex without protection leaves her nothing to ask; with
    /// protection it leaves the step.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_users_own_sex_settles_what_it_was(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (protection, want) in [(true, vec![asked(Some("unprotected"))]), (false, vec![])] {
            let s = close_scene(&pool, json!({})).await;
            s.users_sex(protection).await;
            assert_eq!(
                three_warm(&s, &state).await,
                want,
                "protection {protection}"
            );
        }
    }

    #[test]
    fn goodwill_and_the_bond_raise_the_chance_of_an_angry_ask() {
        for (goodwill, bond, want) in [
            (0.0, 1, 0.25),
            (0.0, 2, 0.25),
            (0.0, 3, 0.35),
            (-1.0, 1, 0.25),
            (0.5, 4, 0.70),
            (1.0, 5, 1.0),
        ] {
            let got = angry_chance(goodwill, bond);
            assert!((got - want).abs() < 1e-9, "{goodwill} {bond}: {got}");
        }
    }

    /// A compatible pair of no status, bond 5 and goodwill 1, so that every
    /// draw is won, and 50 messages: the turn's own is the 51st.
    async fn sure_scene(pool: &PgPool, chem: f64) -> Scene {
        let mut s = scene_with_lines(pool, 0.95, chem).await;
        s.set_art(json!({"hygienic": false})).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_goodwill(1.0).await;
        s.talk(49).await;
        s
    }

    /// [`sure_scene`] with a bad event five minutes ago.
    async fn upset_scene(pool: &PgPool) -> Scene {
        let s = sure_scene(pool, 0.5).await;
        s.event_ago(Uuid::new_v4().as_u128(), EventKind::ScoldedByStranger, 5)
            .await;
        s
    }

    /// A bad event in the last hour, at the base chance: the newest one's
    /// draw decides, once.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bad_event_can_make_her_ask_out_of_temper(pool: PgPool) {
        let mock = mock_llm(PATIENT, Some(ANGRY_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        use EventKind::{PoliceEncounter, Reading, WantQuarrel};
        // Ids are the table's key: each case has its own ten thousands.
        for (n, (events, asks)) in [
            (vec![(UNDER, WantQuarrel, 5)], true),
            (vec![(UNDER, WantQuarrel, 59)], true),
            (vec![(UNDER, WantQuarrel, 61)], false),
            (vec![(NOT_UNDER, WantQuarrel, 5)], false),
            (vec![(UNDER, Reading, 5)], false),
            // The newest bad event is the one drawn, and a later one that is
            // not bad does not hide it.
            (
                vec![(UNDER, WantQuarrel, 30), (NOT_UNDER, PoliceEncounter, 5)],
                false,
            ),
            (
                vec![(UNDER, WantQuarrel, 30), (NOT_UNDER, Reading, 5)],
                true,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut s = scene_with_lines(&pool, 0.2, 0.2).await;
            s.set_art(json!({"hygienic": false})).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.talk(49).await;
            for &(id, kind, ago) in &events {
                s.event_ago(id + 10_000 * n as u128, kind, ago).await;
            }
            for _ in 0..2 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(
                s.pending_variants().await,
                if asks {
                    vec![asked(Some("angry"))]
                } else {
                    vec![]
                },
                "{events:?}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_angry_ask_says_so(pool: PgPool) {
        let mock = mock_llm(PATIENT, Some(ANGRY_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = upset_scene(&pool).await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_variants().await, vec![asked(Some("angry"))]);
        assert_eq!(only_cue(&mock).await, json!(ANGRY_CUE));
        assert_eq!(s.ask_rows().await[0].1, ANGRY_TEXT);
    }

    /// Everything else in place, one condition at a time keeps her from it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn what_holds_an_angry_ask_back(pool: PgPool) {
        let mock = mock_llm(PATIENT, Some(ANGRY_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let none: Vec<(String, Option<String>)> = vec![];
        let angry = vec![asked(Some("angry"))];

        // 50 messages are not more than 50.
        let s = upset_scene(&pool).await;
        sqlx::query(
            "DELETE FROM engine.chat_messages WHERE id = \
                 (SELECT id FROM engine.chat_messages \
                   WHERE session_id = $1 AND role = 'user' LIMIT 1)",
        )
        .bind(s.session_id)
        .execute(&pool)
        .await
        .unwrap();
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_variants().await, none, "50 messages");
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_variants().await, angry, "51 messages");

        // Three days since the last, in any session of hers, whatever the answer.
        for (variant, status, ago, want) in [
            ("angry", "declined", Duration::hours(71), &none),
            ("angry", "ignored", Duration::hours(71), &none),
            ("angry", "accepted", Duration::hours(73), &angry),
            ("unprotected", "accepted", Duration::hours(1), &angry),
        ] {
            let s = upset_scene(&pool).await;
            let sibling = seed_session(&pool, s.user_id, s.instance_id).await;
            s.sleep_asked(sibling, Some(variant), status, ago).await;
            s.turn(&state, SEEN).await;
            assert_eq!(
                &s.pending_variants().await,
                want,
                "{variant} {status} {ago}"
            );
        }

        // The pair's newest scopes have no chemistry axis.
        let s = upset_scene(&pool).await;
        s.record_bond_only().await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_variants().await, none, "not compatible");

        // Her period.
        for (ago, want) in [(on_her_period_ago(), &none), (off_her_period_ago(), &angry)] {
            let mut s = upset_scene(&pool).await;
            s.set_art(json!({"gender": "female", "hygienic": false}))
                .await;
            s.period_row(ago).await;
            s.turn(&state, SEEN).await;
            assert_eq!(&s.pending_variants().await, want, "period {ago}");
        }

        // The pair is in bed already.
        let s = upset_scene(&pool).await;
        s.event_ago(Uuid::new_v4().as_u128(), EventKind::HavingSexTogether, 1)
            .await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.pending_variants().await, none, "in bed");

        // Another ask is pending.
        let s = upset_scene(&pool).await;
        s.seed_romantic(LifeChoiceKind::EatTogether, "pending", Duration::minutes(1))
            .await;
        s.turn(&state, SEEN).await;
        assert_eq!(
            s.pending_variants().await,
            vec![("eat_together".to_string(), None)]
        );
    }

    /// What the events route asks before a `sudden_desire` becomes her ask:
    /// 51 messages, no ask that waits, and not in the water or the bed. No
    /// cause, and the last one is not looked at.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn when_a_sudden_desire_can_turn_angry(pool: PgPool) {
        let state = test_state(pool.clone());
        let turned = |s: &Scene| {
            let (state, ids) = (state.clone(), (s.session_id, s.user_id, s.instance_id));
            async move {
                desire_turned_angry(&state, ids.0, ids.1, ids.2, Utc::now())
                    .await
                    .unwrap()
            }
        };
        // `sure_scene` has her recorded reply beside the 49.
        let s = sure_scene(&pool, 0.5).await;
        assert_eq!(turned(&s).await, None, "50 messages");
        s.talk(1).await;
        assert_eq!(
            turned(&s).await,
            Some(LifeChoiceCue::Ask {
                kind: LifeChoiceKind::SleepTogether,
                variant: Some(SleepVariant::Angry),
                anchor_seen: None,
            }),
            "51 messages"
        );

        // One an hour ago does not hold it back, and moves the anchor.
        s.sleep_asked(s.session_id, Some("angry"), "declined", Duration::hours(1))
            .await;
        assert!(matches!(
            turned(&s).await,
            Some(LifeChoiceCue::Ask {
                anchor_seen: Some(_),
                ..
            })
        ));

        for kind in [EventKind::HavingSexTogether, EventKind::BathingTogether] {
            let s = sure_scene(&pool, 0.5).await;
            s.talk(1).await;
            s.event_ago(Uuid::new_v4().as_u128(), kind, 1).await;
            assert_eq!(turned(&s).await, None, "{kind:?}");
        }

        let s = sure_scene(&pool, 0.5).await;
        s.talk(1).await;
        s.seed_romantic(LifeChoiceKind::EatTogether, "pending", Duration::minutes(1))
            .await;
        assert_eq!(turned(&s).await, None, "an ask waits");
    }

    /// Being woken is a cause at chemistry −1 or below, and only when woken.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn woken_by_someone_she_has_no_taste_for(pool: PgPool) {
        let mock = mock_llm(PATIENT, Some(ANGRY_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (chem, woken, asks) in [
            (-0.1, true, true),
            (-0.3, true, true),
            (0.05, true, false),
            (-0.1, false, false),
        ] {
            let s = sure_scene(&pool, chem).await;
            if woken {
                s.woken_turn(&state, SEEN).await;
            } else {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(
                s.pending_variants().await,
                if asks {
                    vec![asked(Some("angry"))]
                } else {
                    vec![]
                },
                "chemistry {chem}, woken {woken}"
            );
        }
    }

    /// The later messages of the run that woke her are no cause of their own:
    /// only the one that woke her is.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_later_message_of_the_waking_run_is_no_cause(pool: PgPool) {
        let mock = mock_llm(PATIENT, Some(ANGRY_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = sure_scene(&pool, -0.1).await;
        let follows = Arrival {
            woken: true,
            ..Default::default()
        };
        s.arriving_turn(&state, SEEN, follows).await;
        assert!(s.kinds().await.is_empty());
        s.woken_turn(&state, SEEN).await;
        assert_eq!(s.pending_variants().await, vec![asked(Some("angry"))]);
    }

    /// Three of the four negative feelings high, on the turn that made them
    /// so, read from her state alone.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn feelings_that_turned_bad_make_her_ask(pool: PgPool) {
        use Dim::{Anxiety, Dejection, Fear, Irritability, Social};
        let mock = mock_llm(PATIENT, Some(ANGRY_TEXT)).await;
        let judge = with_judge(test_state(pool.clone()), &mock.uri());
        let no_judge = with_models(test_state(pool.clone()), &mock.uri());
        let bad = her(&[(Anxiety, 0.9), (Dejection, 0.9), (Irritability, 0.9)]);
        let two = her(&[(Anxiety, 0.9), (Fear, 0.9), (Social, 0.9)]);
        for (state, before, left, asks) in [
            (&judge, &two, &bad, true),
            (&judge, &two, &two, false),
            (&judge, &bad, &bad, false),
            (&no_judge, &two, &bad, false),
        ] {
            let s = sure_scene(&pool, 0.5).await;
            // The run's earlier message, and what she was like before the run.
            s.seed_state(an_hour(), &her(&[])).await;
            s.seed_state(Duration::minutes(2), before).await;
            s.turn_leaving(state, SEEN, left).await;
            assert_eq!(
                s.pending_variants().await,
                if asks {
                    vec![asked(Some("angry"))]
                } else {
                    vec![]
                },
                "before {before:?}, left {left:?}"
            );
        }
    }

    /// The same turn run again does not ask again, answered or not.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_run_twice_asks_once(pool: PgPool) {
        let mock = mock_llm(PATIENT, Some(ANGRY_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = upset_scene(&pool).await;
        let umid = s.user_row(s.session_id, SEEN).await;
        s.affinity_pass(&state, s.session_id, SEEN, umid).await;
        s.affinity_pass(&state, s.session_id, SEEN, umid).await;
        s.accept_pending().await;
        s.affinity_pass(&state, s.session_id, SEEN, umid).await;
        assert_eq!(s.kinds().await.len(), 1);
    }

    /// A cold war does not hold it back, but on the turn that starts one she
    /// says only that.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_cold_war_holds_the_angry_ask_back_on_its_first_turn_only(pool: PgPool) {
        let mock = mock_llm(LOW_PATIENCE, Some(ANGRY_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        // The lowest patience wears her goodwill down, so the event's own draw
        // is the lowest there is.
        for (id, woken) in [(10_000, false), (20_000, true)] {
            let s = sure_scene(&pool, -0.1).await;
            for _ in 0..2 {
                s.turn(&state, SEEN).await;
            }
            s.event_ago(id, EventKind::WantQuarrel, 5).await;
            if woken {
                s.woken_turn(&state, SEEN).await;
            } else {
                s.turn(&state, SEEN).await;
            }
            assert!(s.cold_war().await);
            assert!(s.pending_variants().await.is_empty(), "woken {woken}");
            // The next turn's reply, which records the caller's scopes.
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.turn(&state, SEEN).await;
            assert_eq!(s.pending_variants().await, vec![asked(Some("angry"))]);
            assert!(s.cold_war().await, "still on");
        }
    }

    /// Her break-up ask goes before it and her confession after it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_angry_ask_goes_after_a_break_up_and_before_a_confession(pool: PgPool) {
        let mock = mock_llm(LOW_PATIENCE, Some(BREAK_UP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = sure_scene(&pool, 0.5).await;
        s.set_status("dating", true).await;
        for _ in 0..2 {
            s.turn(&state, SEEN).await;
        }
        s.event_ago(Uuid::new_v4().as_u128(), EventKind::WantQuarrel, 5)
            .await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("break_up")]);

        let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for upset in [false, true] {
            let s = chemistry_led(&pool, "none").await;
            s.talk(49).await;
            for _ in 0..2 {
                s.turn(&state, SEEN).await;
            }
            if upset {
                s.event_ago(UNDER, EventKind::WantQuarrel, 5).await;
            }
            s.turn(&state, SEEN).await;
            assert_eq!(
                s.kinds().await,
                vec![pending(if upset { "sleep_together" } else { "confess" })]
            );
        }
    }

    // ---- Her period (spec 2026-11-24-period-cycle-design.md §9) ----

    impl Scene {
        /// The row her cycle is derived from: a three-day `period` that began
        /// `ago` ago. At 28 days and an hour the period derived from it began
        /// an hour ago and is under way; at 10 days it is not.
        async fn period_row(&self, ago: Duration) {
            let started_at = Utc::now() - ago;
            EventRepo { pool: &self.pool }
                .insert_preempting(&NewEvent {
                    instance_id: self.instance_id,
                    session_id: self.session_id,
                    event_key: "period",
                    kind: EventKind::Period,
                    started_at,
                    ends_at: started_at + Duration::days(3),
                })
                .await
                .unwrap();
        }

        /// Whether the cycle state now is her period, read as the store gives
        /// it for this persona.
        async fn on_her_period(&self) -> bool {
            EventRepo { pool: &self.pool }
                .current(
                    self.instance_id,
                    None,
                    Utc::now(),
                    crate::prompt::persona_traits(&self.persona).cycle_health(),
                )
                .await
                .unwrap()
                .cycle
                .is_some_and(|c| c.kind == EventKind::Period)
        }
    }

    /// Her period began an hour ago.
    fn on_her_period_ago() -> Duration {
        Duration::days(28) + Duration::hours(1)
    }

    /// Her next period is 18 days away.
    fn off_her_period_ago() -> Duration {
        Duration::days(10)
    }

    /// `sleep_together` is held back while her period is under way and asked
    /// on the same pair once it is not.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_period_holds_back_her_sleep_ask(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (ago, on_period) in [(on_her_period_ago(), true), (off_her_period_ago(), false)] {
            let mut s = scene_with_lines(&pool, 0.5, 0.5).await;
            // Not hygienic, so no bath is asked; a background, so no trip:
            // the bed is the one ask in play.
            s.set_art(json!({"gender": "female", "hygienic": false}))
                .await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("dating", false).await;
            s.event_under_way(EventKind::ShortTrip).await;
            s.period_row(ago).await;
            assert_eq!(s.on_her_period().await, on_period);

            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(
                s.kinds().await,
                if on_period {
                    vec![]
                } else {
                    vec![pending("sleep_together")]
                },
                "period under way: {on_period}"
            );
            assert_eq!(
                companion_calls(&mock).await.len(),
                usize::from(!on_period),
                "period under way: {on_period}"
            );
        }
    }

    /// `bathe_together` is held back the same way.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_period_holds_back_her_bath_ask(pool: PgPool) {
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (ago, on_period) in [(on_her_period_ago(), true), (off_her_period_ago(), false)] {
            let mut s = scene_with_lines(&pool, 0.5, 0.25).await;
            s.set_art(json!({"gender": "female", "hygienic": true}))
                .await;
            s.set_zone(&zone_at_local_hour(3)).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("dating", false).await;
            s.period_row(ago).await;
            s.sex_ago(30).await;
            assert_eq!(s.on_her_period().await, on_period);

            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(
                s.kinds().await,
                if on_period {
                    vec![]
                } else {
                    vec![pending("bathe_together")]
                },
                "period under way: {on_period}"
            );
            assert_eq!(
                companion_calls(&mock).await.len(),
                usize::from(!on_period),
                "period under way: {on_period}"
            );
        }
    }

    /// Her period holds back no other ask: falling asleep side by side and a
    /// trip are asked as on any other day.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_period_holds_back_no_other_ask(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        // A bare partner at chemistry tier 3: her sleep ask is not for sex.
        let mut s = scene_with_lines(&pool, 0.55, 0.5).await;
        s.set_art(json!({"gender": "female", "hygienic": false}))
            .await;
        // Near her bedtime: she asks to fall asleep only then.
        s.set_zone(&zone_at_local_hour(0)).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("partner", false).await;
        s.period_row(on_her_period_ago()).await;
        assert!(s.on_her_period().await);
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("fall_asleep_together")]);

        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let mut s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.set_art(json!({"gender": "female"})).await;
        s.record_bond_only().await;
        s.set_status("partner", false).await;
        s.period_row(on_her_period_ago()).await;
        assert!(s.on_her_period().await);
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("travel_together")]);
    }

    // ---- Held back in the water or in bed (spec 2026-11-26 §7) ----

    impl Scene {
        /// The kind of the incident under way now, if any.
        async fn incident_kind(&self) -> Option<EventKind> {
            EventRepo { pool: &self.pool }
                .current(self.instance_id, None, Utc::now(), None)
                .await
                .unwrap()
                .incident()
                .map(|e| e.kind)
        }

        /// Every row of the instance ended a minute ago.
        async fn end_events(&self) {
            sqlx::query(
                "UPDATE engine.persona_events SET ends_at = now() - interval '1 minute' \
                  WHERE instance_id = $1",
            )
            .bind(self.instance_id)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// While the pair is in the bath she does not ask them to bed, and the
    /// kind stays unsettled so the ask only waits; a proposal is asked as on
    /// any other day.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_sleep_ask_during_bathing_together_but_propose_still_asks(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let mut s = scene_with_lines(&pool, 0.5, 0.5).await;
        // Not hygienic, so no bath is asked; a background, so no trip: the
        // bed is the one ask in play.
        s.set_art(json!({"hygienic": false})).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s.event_under_way_as(EventKind::ShortTrip, "trip").await;
        s.event_under_way(EventKind::BathingTogether).await;

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.incident_kind().await, Some(EventKind::BathingTogether));
        assert!(s.kinds().await.is_empty(), "in the bath");
        assert!(companion_calls(&mock).await.is_empty());
        assert!(
            !(LifeChoiceRepo { pool: &pool })
                .settled(s.session_id, LifeChoiceKind::SleepTogether)
                .await
                .unwrap(),
            "the ask waits; nothing is settled"
        );
        s.end_events().await;
        s.turn(&state, SEEN).await;
        assert_eq!(s.kinds().await, vec![pending("sleep_together")]);

        let warm = mock_llm(WARM, Some(PROPOSE_TEXT)).await;
        let cold = mock_llm(PATIENT, Some(PROPOSE_TEXT)).await;
        let warm_state = with_models(test_state(pool.clone()), &warm.uri());
        let cold_state = with_models(test_state(pool.clone()), &cold.uri());
        let mut s = scene_with_lines(&pool, 0.7, 0.7).await;
        s.set_art(json!({"hygienic": false})).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s.event_under_way(EventKind::BathingTogether).await;
        for is_warm in FIVE_OF_EIGHT {
            s.turn(if is_warm { &warm_state } else { &cold_state }, SEEN)
                .await;
        }
        assert_eq!(s.incident_kind().await, Some(EventKind::BathingTogether));
        assert_eq!(s.kinds().await, vec![pending("propose")]);
    }

    /// An event outside [`EventKind::HOLDS_BACK_INTIMATE_ASKS`] holds nothing
    /// back: a walk together does not stop her sleep ask.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_walk_holds_back_nothing(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = scene_with_lines(&pool, 0.5, 0.5).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s.event_under_way(EventKind::WalkingTogether).await;

        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.incident_kind().await, Some(EventKind::WalkingTogether));
        assert_eq!(s.kinds().await, vec![pending("sleep_together")]);
    }

    // ---- Her meal invitations (spec 2026-12-08-card-v1-6-cooking-treats-
    // and-meal-invitations-design.md §4) ----

    /// Judged turns with these warmths, newest first, patience above
    /// [`WARM`].
    fn warmths(ws: &[f64]) -> Vec<JudgedEndpoints> {
        ws.iter()
            .map(|&warmth| JudgedEndpoints {
                warmth,
                patience: 0.8,
                patience_grade: 2,
            })
            .collect()
    }

    #[test]
    fn eat_together_qualifies_table() {
        assert!(eat_together_qualifies(2, &warmths(&[0.45, 0.45, 0.45])));
        assert!(eat_together_qualifies(5, &warmths(&[0.45, 0.45, 0.45])));
        assert!(
            !eat_together_qualifies(2, &warmths(&[0.45, 0.45])),
            "two is not three"
        );
        assert!(
            !eat_together_qualifies(2, &warmths(&[0.44, 0.44, 0.44])),
            "below 0.45"
        );
        assert!(
            !eat_together_qualifies(1, &warmths(&[0.5, 0.5, 0.5])),
            "bond below 2"
        );
        assert!(
            eat_together_qualifies(2, &warmths(&[0.5, 0.1, 0.5, 0.1, 0.5])),
            "three of the window, not three in a row"
        );
    }

    #[test]
    fn formal_dinner_qualifies_table() {
        let hot = |n| warmths(&vec![0.8; n]);
        assert!(formal_dinner_qualifies(3, &hot(3)));
        assert!(formal_dinner_qualifies(5, &hot(3)));
        assert!(!formal_dinner_qualifies(2, &hot(3)), "chemistry below 3");
        assert!(!formal_dinner_qualifies(3, &hot(2)), "two is not three");
        let mut cool = hot(3);
        cool[2].patience = 0.7;
        assert!(!formal_dinner_qualifies(3, &cool), "0.7 is not above 0.7");
    }

    /// The windows are half-open: [11:00, 14:00) and [17:00, 21:00).
    #[test]
    fn meal_hours_are_half_open() {
        for (hour, open) in [
            (10, false),
            (11, true),
            (13, true),
            (14, false),
            (16, false),
            (17, true),
            (20, true),
            (21, false),
        ] {
            assert_eq!(
                meal_hours_open(LifeChoiceKind::EatTogether, hour),
                open,
                "{hour}"
            );
        }
        for (hour, open) in [
            (12, false),
            (13, false),
            (16, false),
            (17, true),
            (20, true),
            (21, false),
        ] {
            assert_eq!(
                meal_hours_open(LifeChoiceKind::FormalDinner, hour),
                open,
                "{hour}"
            );
        }
        for hour in 0..24 {
            assert!(!meal_hours_open(LifeChoiceKind::TravelTogether, hour));
        }
    }

    /// Her meal clock: her card's zone alone; none without a valid one.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_meal_clock_reads_her_card_alone(pool: PgPool) {
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 17, 30, 0).unwrap();
        let mut s = scene(&pool).await;
        assert_eq!(card_hour(&s.persona, now), None, "no zone");
        s.set_zone("America/New_York").await;
        assert_eq!(card_hour(&s.persona, now), Some(12));
        s.set_zone("Europe/London").await;
        assert_eq!(card_hour(&s.persona, now), Some(17));
        s.set_zone("Mars/Base").await;
        assert_eq!(card_hour(&s.persona, now), None, "not a zone");
    }

    const EAT_CUE: &str = "（你们最近相处得很舒服，你想和对方一起吃顿饭。你决定主动开口，约对方一起吃饭，希望对方给你一个答复。）";
    const EAT_TEXT: &str = "一起去吃饭吧？";
    const DINNER_CUE: &str = "（你们最近越来越亲密，你很想和对方好好吃一顿正式的大餐。你决定主动开口，约对方一起去，希望对方给你一个答复。）";
    const DINNER_TEXT: &str = "今晚去吃顿正式的？";

    /// The `Etc/GMT±N` zone in which it is now `hour` o'clock. `Etc/GMT-8` is
    /// UTC+8. Tests pick hours mid-window, so a minute boundary crossed
    /// during the test keeps the answer.
    fn zone_at_local_hour(hour: u32) -> String {
        let utc = Utc::now().hour() as i32;
        let offset = (-12..=14)
            .find(|o| (utc + o).rem_euclid(24) == hour as i32)
            .expect("every hour has a zone");
        match offset {
            0 => "Etc/GMT".into(),
            o => format!("Etc/GMT{:+}", -o),
        }
    }

    impl Scene {
        /// Her own `timezone`, merged into the card the next turn reads.
        async fn set_zone(&mut self, tz: &str) {
            sqlx::query(
                "UPDATE engine.persona_genomes g \
                    SET art_metadata = g.art_metadata || jsonb_build_object('timezone', $2::text) \
                   FROM engine.persona_instances i \
                  WHERE i.id = $1 AND g.id = i.genome_id",
            )
            .bind(self.instance_id)
            .bind(tz)
            .execute(&self.pool)
            .await
            .unwrap();
            self.persona = PersonaRepo { pool: &self.pool }
                .load_companion(self.instance_id)
                .await
                .unwrap()
                .expect("the persona");
        }
    }

    /// A bond-only pair at bond tier 2 and chemistry 0, at `hour` on her
    /// clock: no earlier trigger reaches it.
    async fn eat_scene(pool: &PgPool, hour: u32) -> Scene {
        let mut s = scene_with_lines(pool, 0.25, 0.0).await;
        s.record_bond_only().await;
        s.set_zone(&zone_at_local_hour(hour)).await;
        s
    }

    /// A dating pair at tiers 3/3, at `hour` on her clock, whose earlier
    /// triggers are all quiet: no bath for a persona who is not hygienic,
    /// both sleep asks settled, a trip accepted a day ago. A warm streak needs
    /// patience above 0.7, which bond tier 2 cannot reach, so the pair also
    /// meets the trip's bar.
    async fn dinner_scene(pool: &PgPool, compatible: bool, hour: u32) -> Scene {
        let mut s = scene_with_lines(pool, 0.5, 0.5).await;
        s.set_art(json!({"hygienic": false})).await;
        s.set_zone(&zone_at_local_hour(hour)).await;
        if compatible {
            s.record_scopes("full", AffinityScope::chemistry()).await;
        } else {
            s.record_bond_only().await;
        }
        s.set_status("dating", false).await;
        for kind in [
            LifeChoiceKind::SleepTogether,
            LifeChoiceKind::FallAsleepTogether,
        ] {
            s.seed_romantic(kind, "accepted", Duration::days(30)).await;
        }
        s.seed_romantic(
            LifeChoiceKind::TravelTogether,
            "accepted",
            Duration::days(1),
        )
        .await;
        s
    }

    /// A bond-only pair whose chemistry starts at 0 is asked to eat on its
    /// third turn the judge read at the top warmth level: the first of them
    /// is stored at about 0.487, under 0.5.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_bond_2_pair_without_chemistry_is_asked_to_eat(pool: PgPool) {
        let s = eat_scene(&pool, 12).await;
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());

        s.turn(&state, SEEN).await;
        s.turn(&state, SEEN).await;
        assert!(s.kinds().await.is_empty(), "two turns are not three");

        s.turn(&state, SEEN).await;
        assert_eq!(s.tiers().await.0, 2);
        assert_eq!(s.kinds().await, vec![pending("eat_together")]);
        assert_eq!(s.ask_rows().await[0].1, EAT_TEXT);
        assert_eq!(only_cue(&mock).await, json!(EAT_CUE));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_meal_ask_outside_her_meal_hours(pool: PgPool) {
        let s = eat_scene(&pool, 3).await;
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty());
        assert!(companion_calls(&mock).await.is_empty());
    }

    /// A compatible pair is asked to a formal dinner in the evening, before
    /// the meal it also qualifies for; a bond-only pair with the same lines
    /// is asked to eat instead.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_compatible_chem_3_pair_is_asked_to_a_formal_dinner(pool: PgPool) {
        let mock = mock_llm(WARM, Some(DINNER_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = dinner_scene(&pool, true, 18).await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.tiers().await, (3, 3));
        let asked: Vec<_> = s
            .kinds()
            .await
            .into_iter()
            .filter(|k| k.1 == "pending")
            .collect();
        assert_eq!(asked, vec![pending("formal_dinner")]);
        assert_eq!(only_cue(&mock).await, json!(DINNER_CUE));

        let s = dinner_scene(&pool, false, 18).await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        let asked: Vec<_> = s
            .kinds()
            .await
            .into_iter()
            .filter(|k| k.1 == "pending")
            .collect();
        assert_eq!(asked, vec![pending("eat_together")]);
    }

    /// A couple that qualifies for both a trip and a formal dinner is asked
    /// to the dinner in the evening and on the trip at lunch: the formal
    /// dinner's trigger runs first, and only in its hours.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_formal_dinner_goes_before_a_trip(pool: PgPool) {
        let mock = mock_llm(WARM, Some(DINNER_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (hour, asked) in [(18, "formal_dinner"), (12, "travel_together")] {
            let mut s = scene_with_lines(&pool, 0.5, 0.5).await;
            s.set_art(json!({"hygienic": false})).await;
            s.set_zone(&zone_at_local_hour(hour)).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("dating", false).await;
            for kind in [
                LifeChoiceKind::SleepTogether,
                LifeChoiceKind::FallAsleepTogether,
            ] {
                s.seed_romantic(kind, "accepted", Duration::days(30)).await;
            }
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            let asks: Vec<_> = s
                .kinds()
                .await
                .into_iter()
                .filter(|k| k.1 == "pending")
                .collect();
            assert_eq!(asks, vec![pending(asked)], "at {hour}:00");
        }
    }

    /// At lunch the same couple is asked to eat, not to a formal dinner.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_formal_dinner_at_lunch(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = dinner_scene(&pool, true, 12).await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        let kinds = s.kinds().await;
        assert!(kinds.contains(&pending("eat_together")), "{kinds:?}");
        assert!(!kinds.contains(&pending("formal_dinner")), "{kinds:?}");
    }

    /// Any answer, a decline included, holds the next ask back: three days
    /// for a meal, fourteen for a formal dinner. A lapsed ask is no answer.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn meals_cool_down_after_any_answer(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for status in ["accepted", "declined", "ignored"] {
            for (days, asks) in [(2, false), (4, true)] {
                let s = eat_scene(&pool, 12).await;
                s.seed_romantic(LifeChoiceKind::EatTogether, status, Duration::days(days))
                    .await;
                for _ in 0..3 {
                    s.turn(&state, SEEN).await;
                }
                assert_eq!(
                    s.kinds().await.contains(&pending("eat_together")),
                    asks,
                    "{status} {days} days ago"
                );
            }
            for (days, asks) in [(13, false), (15, true)] {
                let s = dinner_scene(&pool, true, 18).await;
                s.seed_romantic(LifeChoiceKind::FormalDinner, status, Duration::days(days))
                    .await;
                for _ in 0..3 {
                    s.turn(&state, SEEN).await;
                }
                assert_eq!(
                    s.kinds().await.contains(&pending("formal_dinner")),
                    asks,
                    "formal dinner {status} {days} days ago"
                );
            }
        }
        let s = eat_scene(&pool, 12).await;
        s.seed_romantic(LifeChoiceKind::EatTogether, "pending", Duration::hours(25))
            .await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(
            s.kinds().await,
            vec![pending("eat_together"), pending("eat_together")],
            "the lapsed ask and a new one"
        );
    }

    /// Held back while they already do something together, while she is
    /// away, and while another ask waits; asked on a trip together and on
    /// her period.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn meals_are_held_back(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (kind, asks) in [
            (EventKind::EatingHotpotTogether, false),
            (EventKind::ShortTrip, false),
            (EventKind::TravelingTogether, true),
        ] {
            let s = eat_scene(&pool, 12).await;
            s.event_under_way(kind).await;
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(
                s.kinds().await.contains(&pending("eat_together")),
                asks,
                "{kind:?}"
            );
        }

        let s = eat_scene(&pool, 12).await;
        let sibling = seed_session(&pool, s.user_id, s.instance_id).await;
        s.pending_in(sibling, Utc::now() - Duration::minutes(1))
            .await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty(), "another ask waits");

        let mut s = scene_with_lines(&pool, 0.25, 0.0).await;
        s.set_art(json!({"gender": "female"})).await;
        s.set_zone(&zone_at_local_hour(12)).await;
        s.record_bond_only().await;
        s.period_row(on_her_period_ago()).await;
        assert!(s.on_her_period().await);
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("eat_together")], "her period");
    }

    impl Scene {
        /// An hour of `kind` in `session_id`, started `minutes_ago`.
        async fn hour_of_ago(&self, session_id: Uuid, kind: EventKind, minutes_ago: i64) {
            let started_at = Utc::now() - Duration::minutes(minutes_ago);
            self.event_in(
                session_id,
                kind,
                started_at,
                started_at + Duration::hours(1),
            )
            .await;
        }
    }

    /// A meal the two of them shared that started within the last 4 hours,
    /// and has ended, holds her meal ask back; one 5 hours ago does not.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_meal_ask_soon_after_eating_together(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (kind, minutes_ago, asks) in [
            (EventKind::EatingTogether, 120, false),
            (EventKind::EatingTogether, 300, true),
            (EventKind::FormalDinnerTogether, 120, false),
            (EventKind::EatingHotpotTogether, 120, false),
        ] {
            let s = eat_scene(&pool, 12).await;
            s.hour_of_ago(s.session_id, kind, minutes_ago).await;
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            let expected = if asks {
                vec![pending("eat_together")]
            } else {
                vec![]
            };
            assert_eq!(s.kinds().await, expected, "{kind:?} {minutes_ago} min ago");
        }
    }

    /// She has one life: a meal in another of her sessions counts.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_meal_in_another_session_also_counts(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = eat_scene(&pool, 12).await;
        let sibling = seed_session(&pool, s.user_id, s.instance_id).await;
        s.hour_of_ago(sibling, EventKind::EatingTogether, 120).await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_shared_drink_does_not_hold_the_meal_ask_back(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = eat_scene(&pool, 12).await;
        s.hour_of_ago(s.session_id, EventKind::DrinkingMilkTeaTogether, 120)
            .await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("eat_together")]);
    }

    /// A meal shared 2 hours ago holds back no formal dinner.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_formal_dinner_is_asked_soon_after_eating_together(pool: PgPool) {
        let mock = mock_llm(WARM, Some(DINNER_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = dinner_scene(&pool, true, 18).await;
        s.hour_of_ago(s.session_id, EventKind::EatingTogether, 120)
            .await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.pending_kinds().await, vec!["formal_dinner".to_string()]);
    }

    // ---- Her state, her wants and her bedtime (spec 2026-12-22-life-
    // choices-2-0-design.md §6, §7) ----

    /// `State::at_rest(0)` with these bases.
    fn her(dims: &[(Dim, f64)]) -> State {
        let mut state = State::at_rest(0);
        for &(dim, value) in dims {
            state.base.set(dim, value);
        }
        state
    }

    fn snapshot(state: &State) -> serde_json::Value {
        eros_engine_core::needs::snapshot_json(state, &eros_engine_core::needs::Marks::default())
    }

    impl Scene {
        /// A user row `ago` before now carrying `needs` as its
        /// `metadata.needs`, with no affinity pass.
        async fn seed_needs(&self, ago: Duration, needs: &serde_json::Value) -> Uuid {
            let umid: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', '在吗', now() - make_interval(secs => $2)) RETURNING id",
            )
            .bind(self.session_id)
            .bind(ago.num_seconds() as f64)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            ChatRepo { pool: &self.pool }
                .set_needs(umid, needs)
                .await
                .unwrap();
            umid
        }

        /// A user row `ago` before now carrying `snapshot` as its
        /// `metadata.needs`.
        async fn seed_state(&self, ago: Duration, state: &State) -> Uuid {
            self.seed_needs(ago, &snapshot(state)).await
        }

        /// One turn whose own row carries `needs`: `user_row`, `set_needs`,
        /// `affinity_pass`.
        async fn turn_carrying(&self, state: &AppState, text: &str, needs: &serde_json::Value) {
            let umid = self.user_row(self.session_id, text).await;
            ChatRepo { pool: &self.pool }
                .set_needs(umid, needs)
                .await
                .unwrap();
            self.affinity_pass(state, self.session_id, text, umid).await;
        }

        /// One turn whose own row carries `left` as its snapshot.
        async fn turn_leaving(&self, state: &AppState, text: &str, left: &State) {
            self.turn_carrying(state, text, &snapshot(left)).await;
        }

        /// The kinds of the pending choices.
        async fn pending_kinds(&self) -> Vec<String> {
            self.kinds()
                .await
                .into_iter()
                .filter(|k| k.1 == "pending")
                .map(|k| k.0)
                .collect()
        }
    }

    /// The scene of [`three_warm_turns_ask_a_bond_only_pair_to_travel`]: a
    /// bond-only pair of partners at tiers 3/3, no zone on her card.
    async fn trip_scene(pool: &PgPool) -> Scene {
        let s = scene_with_lines(pool, 0.5, 0.5).await;
        s.record_bond_only().await;
        s.set_status("partner", false).await;
        s
    }

    /// The scene of [`three_warm_turns_on_a_compatible_pair_ask_to_sleep_together`],
    /// not hygienic so that no bath is asked when the bed is not.
    async fn sleep_scene(pool: &PgPool) -> Scene {
        let mut s = scene_with_lines(pool, 0.5, 0.5).await;
        s.set_art(json!({"hygienic": false})).await;
        s.record_scopes("full", AffinityScope::chemistry()).await;
        s.set_status("dating", false).await;
        s
    }

    /// An hour before the turns, outside their run: what she was like when
    /// the user came back.
    fn an_hour() -> Duration {
        Duration::hours(1)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_meal_ask_waits_for_her_to_want_it(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        // No earlier snapshot; then one at rest, so that her state is read.
        for earlier in [false, true] {
            let s = eat_scene(&pool, 12).await;
            if earlier {
                s.seed_state(an_hour(), &her(&[])).await;
            }
            for _ in 0..3 {
                s.turn_leaving(&state, SEEN, &her(&[])).await;
            }
            assert!(s.kinds().await.is_empty(), "earlier snapshot: {earlier}");
        }
        assert!(companion_calls(&mock).await.is_empty());
    }

    /// `social` is read as the user's return found it: high after more than
    /// half an hour alone, though each turn leaves it in the middle.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_meal_ask_follows_a_return_after_time_alone(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        let s = eat_scene(&pool, 12).await;
        s.seed_state(Duration::minutes(31), &her(&[(Dim::Social, 0.80)]))
            .await;
        for _ in 0..3 {
            s.turn_leaving(&state, SEEN, &her(&[(Dim::Social, 0.5)]))
                .await;
        }
        assert_eq!(s.kinds().await, vec![pending("eat_together")]);
        assert_eq!(only_cue(&mock).await, json!(EAT_CUE));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn social_at_the_turns_end_does_not_raise_a_meal_ask(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        let s = eat_scene(&pool, 12).await;
        s.seed_state(Duration::minutes(31), &her(&[])).await;
        for _ in 0..3 {
            s.turn_leaving(&state, SEEN, &her(&[(Dim::Social, 0.9)]))
                .await;
        }
        assert!(s.kinds().await.is_empty());
    }

    /// A return that opens with a message the affinity pass skips: the run
    /// starts at that message, and `social` is read from before it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_return_that_opens_with_a_short_message_still_raises_the_meal_ask(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        let s = eat_scene(&pool, 12).await;
        s.seed_state(Duration::minutes(40), &her(&[(Dim::Social, 0.80)]))
            .await;
        s.seed_state(Duration::minutes(1), &her(&[(Dim::Social, 0.5)]))
            .await;
        for _ in 0..3 {
            s.turn_leaving(&state, SEEN, &her(&[(Dim::Social, 0.5)]))
                .await;
        }
        assert_eq!(s.kinds().await, vec![pending("eat_together")]);
    }

    /// A food habit (`gluttony` or `cooking`) asks on her craving; a taste
    /// for sweet things does not.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_food_habit_asks_to_eat_on_her_craving(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        for (card, asks) in [
            (json!({"gluttony": true}), true),
            (json!({"sugar": true}), false),
        ] {
            let mut s = eat_scene(&pool, 12).await;
            s.set_art(card.clone()).await;
            // The card above replaces the one that pinned her clock.
            s.set_zone(&zone_at_local_hour(12)).await;
            s.seed_state(an_hour(), &her(&[])).await;
            for _ in 0..3 {
                s.turn_leaving(&state, SEEN, &her(&[(Dim::Indulgence, 0.70)]))
                    .await;
            }
            assert_eq!(
                s.kinds().await.contains(&pending("eat_together")),
                asks,
                "{card}"
            );
        }
    }

    /// Her meal hours are read on her card's clock alone: the user's zone at
    /// noon does not stand in for a card with no zone or an invalid one.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_meal_ask_without_a_zone_on_the_card(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for zone in [None, Some("Mars/Olympus")] {
            let mut s = scene_with_lines(&pool, 0.25, 0.0).await;
            s.record_bond_only().await;
            if let Some(zone) = zone {
                s.set_zone(zone).await;
            }
            for _ in 0..3 {
                let umid = s.user_row(s.session_id, SEEN).await;
                sqlx::query(
                    "UPDATE engine.chat_messages \
                        SET metadata = jsonb_build_object('user_timezone', $2::text) \
                      WHERE id = $1",
                )
                .bind(umid)
                .bind(zone_at_local_hour(12))
                .execute(&pool)
                .await
                .unwrap();
                s.affinity_pass(&state, s.session_id, SEEN, umid).await;
            }
            assert!(s.kinds().await.is_empty(), "{zone:?}");
        }
        assert!(companion_calls(&mock).await.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_formal_dinner_waits_for_high_spirits(pool: PgPool) {
        let mock = mock_llm(WARM, Some(DINNER_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        for (left, asked) in [
            (her(&[]), vec![]),
            (
                her(&[(Dim::Elation, 0.70)]),
                vec!["formal_dinner".to_string()],
            ),
        ] {
            let s = dinner_scene(&pool, true, 18).await;
            s.seed_state(an_hour(), &her(&[])).await;
            for _ in 0..3 {
                s.turn_leaving(&state, SEEN, &left).await;
            }
            assert_eq!(s.pending_kinds().await, asked);
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_trip_ask_waits_for_her_to_want_out(pool: PgPool) {
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        for (left, asked) in [
            (her(&[]), vec![]),
            (
                her(&[(Dim::Outing, 0.70)]),
                vec![pending("travel_together")],
            ),
        ] {
            let s = trip_scene(&pool).await;
            s.seed_state(an_hour(), &her(&[])).await;
            for _ in 0..3 {
                s.turn_leaving(&state, SEEN, &left).await;
            }
            assert_eq!(s.kinds().await, asked);
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_sleep_ask_waits_for_play_or_high_spirits(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        for (left, asked) in [
            (her(&[]), vec![]),
            (her(&[(Dim::Play, 0.70)]), vec![pending("sleep_together")]),
            (
                her(&[(Dim::Elation, 0.70)]),
                vec![pending("sleep_together")],
            ),
        ] {
            let s = sleep_scene(&pool).await;
            s.seed_state(an_hour(), &her(&[])).await;
            for _ in 0..3 {
                s.turn_leaving(&state, SEEN, &left).await;
            }
            assert_eq!(s.tiers().await, (3, 3));
            assert_eq!(s.kinds().await, asked);
        }
    }

    /// Spec §6.3: a negative feeling at `high` holds back what she wants.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_negative_feeling_at_high_holds_her_asks_back(pool: PgPool) {
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        let s = trip_scene(&pool).await;
        s.seed_state(an_hour(), &her(&[])).await;
        let left = her(&[(Dim::Outing, 0.70), (Dim::Irritability, 0.70)]);
        for _ in 0..3 {
            s.turn_leaving(&state, SEEN, &left).await;
        }
        assert!(s.kinds().await.is_empty());
    }

    /// Spec §7.5: from an hour before the start of her sleep window to an
    /// hour after it, on her card's clock; never with no zone on the card.
    /// Each hour keeps its answer if the clock crosses into the next one
    /// during the test; the window's exact edges are pinned in core.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_asks_to_fall_asleep_only_near_her_bedtime(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for (chronotype, hour, asks) in [
            (None, Some(22), false),
            (None, None, false),
            (None, Some(0), true),
            (Some("nightowl"), Some(1), false),
            (Some("nightowl"), Some(3), true),
        ] {
            // A bare partner at chemistry tier 3: her sleep ask is not for
            // sex.
            let mut s = scene_with_lines(&pool, 0.55, 0.5).await;
            if let Some(chronotype) = chronotype {
                s.set_art(json!({"chronotype": chronotype})).await;
            }
            if let Some(hour) = hour {
                s.set_zone(&zone_at_local_hour(hour)).await;
            }
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("partner", false).await;
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(s.tiers().await, (3, 3));
            assert_eq!(
                s.kinds().await.contains(&pending("fall_asleep_together")),
                asks,
                "{chronotype:?} at {hour:?}"
            );
        }
    }

    /// Spec §7.5 with §6: near her bedtime she asks to fall asleep together
    /// only once the state the turn left wants bed.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn falling_asleep_together_waits_for_play_or_high_spirits(pool: PgPool) {
        let mock = mock_llm(WARM, Some(SLEEP_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        for (left, asked) in [
            (her(&[]), vec![]),
            (
                her(&[(Dim::Play, 0.70)]),
                vec![pending("fall_asleep_together")],
            ),
        ] {
            // The pair of `she_asks_to_fall_asleep_only_near_her_bedtime`,
            // inside her bedtime window.
            let mut s = scene_with_lines(&pool, 0.55, 0.5).await;
            s.set_zone(&zone_at_local_hour(0)).await;
            s.record_scopes("full", AffinityScope::chemistry()).await;
            s.set_status("partner", false).await;
            s.seed_state(an_hour(), &her(&[])).await;
            for _ in 0..3 {
                s.turn_leaving(&state, SEEN, &left).await;
            }
            assert_eq!(s.tiers().await, (3, 3));
            assert_eq!(s.kinds().await, asked);
        }
    }

    /// `left` is the state her own turn left: a later user row of the
    /// session that already carries a snapshot when the pass runs is not
    /// read.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_asks_read_the_state_their_own_turn_left(pool: PgPool) {
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        let chat = ChatRepo { pool: &pool };
        for (own, later, asked) in [
            (
                her(&[(Dim::Outing, 0.70)]),
                her(&[]),
                vec![pending("travel_together")],
            ),
            (her(&[]), her(&[(Dim::Outing, 0.70)]), vec![]),
        ] {
            let s = trip_scene(&pool).await;
            s.seed_state(an_hour(), &her(&[])).await;
            s.turn_leaving(&state, SEEN, &her(&[])).await;
            s.turn_leaving(&state, SEEN, &her(&[])).await;
            let umid = s.user_row(s.session_id, SEEN).await;
            chat.set_needs(umid, &snapshot(&own)).await.unwrap();
            // The next turn's row, sent after this one and already stored
            // with its snapshot when this turn's pass runs.
            let next = s.user_row(s.session_id, SEEN).await;
            sqlx::query(
                "UPDATE engine.chat_messages \
                    SET sent_at = (SELECT sent_at FROM engine.chat_messages WHERE id = $2) \
                                  + interval '1 second' \
                  WHERE id = $1",
            )
            .bind(next)
            .bind(umid)
            .execute(&pool)
            .await
            .unwrap();
            chat.set_needs(next, &snapshot(&later)).await.unwrap();
            s.affinity_pass(&state, s.session_id, SEEN, umid).await;
            assert_eq!(s.kinds().await, asked);
        }
    }

    /// Spec §6.2: with no PDE judge there is no state, and every condition
    /// on it is met.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn without_a_judge_the_asks_read_no_state(pool: PgPool) {
        let mock = mock_llm(WARM, Some(EAT_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = eat_scene(&pool, 12).await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("eat_together")]);
    }

    /// Spec §6.2: with the judge and no snapshot, none of the six is asked;
    /// the kinds that read no state are asked as before.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn with_a_judge_and_no_snapshot_the_six_wait_and_a_confession_does_not(pool: PgPool) {
        let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        let s = trip_scene(&pool).await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert!(s.kinds().await.is_empty());

        let s = chemistry_led(&pool, "none").await;
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("confess")]);
    }

    /// A stored rating of four levels with no `v` seeds her state: here
    /// `outing` at `high`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_older_rating_seeds_her_state(pool: PgPool) {
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        let rating =
            json!({"social": "high", "emotional": "mid", "outing": "high", "indulgence": "mid"});
        let s = trip_scene(&pool).await;
        s.seed_needs(an_hour(), &rating).await;
        for _ in 0..3 {
            s.turn_carrying(&state, SEEN, &rating).await;
        }
        assert_eq!(s.kinds().await, vec![pending("travel_together")]);
    }

    /// With no user row, both states are the newest snapshot folded to now.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_pass_with_no_user_row_reads_the_newest_state_for_both(pool: PgPool) {
        let mock = mock_llm(WARM, Some(TRAVEL_TEXT)).await;
        let state = with_judge(test_state(pool.clone()), &mock.uri());
        let s = trip_scene(&pool).await;
        for _ in 0..3 {
            s.turn_leaving(&state, SEEN, &her(&[(Dim::Outing, 0.70)]))
                .await;
        }
        assert!(
            s.kinds().await.is_empty(),
            "no snapshot before the run's first row"
        );
        maybe_ask(
            &state,
            s.session_id,
            s.user_id,
            s.instance_id,
            &s.persona,
            None,
            Default::default(),
        )
        .await;
        assert_eq!(s.kinds().await, vec![pending("travel_together")]);
    }

    // ── Her work with no room behind it (spec 2027-01-02-middle-ground-
    //    events-and-four-draw-changes-design.md §5.5) ────────────────────

    /// On a business trip her work holds the front and nothing the pair
    /// starts together may end it: the asks that would place an event with
    /// the user wait. Her work alone gives way, so they are raised.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_asks_with_the_user_wait_while_her_work_has_no_room_behind(pool: PgPool) {
        for (trip, eat) in [(true, false), (false, false), (true, true), (false, true)] {
            let (s, text, kind) = if eat {
                (eat_scene(&pool, 12).await, EAT_TEXT, "eat_together")
            } else {
                let s = scene_with_lines(&pool, 0.5, 0.5).await;
                s.record_scopes("full", AffinityScope::chemistry()).await;
                s.set_status("dating", false).await;
                (s, SLEEP_TEXT, "sleep_together")
            };
            if trip {
                s.event_under_way_as(EventKind::BusinessTrip, "trip").await;
            }
            s.event_under_way_as(EventKind::TempWork, "work").await;
            let mock = mock_llm(WARM, Some(text)).await;
            let state = with_models(test_state(pool.clone()), &mock.uri());
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            let want = if trip { vec![] } else { vec![pending(kind)] };
            assert_eq!(s.kinds().await, want, "{kind}, on a trip: {trip}");
        }
    }

    /// An ask that places nothing is raised over her guarded work as over
    /// anything else.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_confession_is_raised_over_her_guarded_work(pool: PgPool) {
        let s = chemistry_led(&pool, "none").await;
        s.event_under_way_as(EventKind::BusinessTrip, "trip").await;
        s.event_under_way_as(EventKind::TempWork, "work").await;
        let mock = mock_llm(WARM, Some(CONFESS_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        for _ in 0..3 {
            s.turn(&state, SEEN).await;
        }
        assert_eq!(s.kinds().await, vec![pending("confess")]);
    }

    /// §5.4: the event her accepted ask places takes the front and her
    /// work, alone, goes on behind it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_accepted_sleep_ask_leaves_her_work_running_behind_it(pool: PgPool) {
        use crate::routes::life_choices::{respond_at, LifeChoiceAnswer, LifeChoiceRespondRequest};
        let mock = mock_llm(WARM, Some(BATHE_TEXT)).await;
        let state = with_models(test_state(pool.clone()), &mock.uri());
        let s = bath_scene(&pool).await;
        s.event_under_way_as(EventKind::TempWork, "work").await;
        s.seed_romantic(
            LifeChoiceKind::SleepTogether,
            "pending",
            Duration::minutes(40),
        )
        .await;
        let choice: Uuid = sqlx::query_scalar(
            "SELECT id FROM engine.life_choices WHERE session_id = $1 AND kind = 'sleep_together'",
        )
        .bind(s.session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let answered_at = Utc::now() - Duration::minutes(5);
        let out = respond_at(
            &state,
            s.session_id,
            choice,
            s.user_id,
            LifeChoiceRespondRequest {
                response: LifeChoiceAnswer::Accept,
                user_timezone: None,
                user_country: None,
                user_region: None,
                tier: None,
                prompt_traits: None,
                memory_scope: None,
                affinity_scope: None,
                audit: None,
                image: None,
                stream: false,
            },
            answered_at,
        )
        .await
        .unwrap();
        assert_eq!(out.status, "accepted");
        let now = EventRepo { pool: &pool }
            .current(s.instance_id, None, Utc::now(), None)
            .await
            .unwrap();
        assert_eq!(
            now.foreground.map(|e| e.kind),
            Some(EventKind::HavingSexTogether)
        );
        let work = now.background.expect("her work, behind it");
        assert_eq!(work.kind, EventKind::TempWork);
        assert!(work.ends_at > Utc::now() + Duration::hours(23), "{work:?}");
    }

    /// Spec 2027-01-02-middle-ground-events-and-four-draw-changes-design.md
    /// §5.5: her trip ask and her meal asks wait for a background that
    /// lasts (she is away, ill or apart), not for her work gone on behind
    /// an incident.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_work_behind_an_incident_holds_back_neither_a_trip_nor_a_meal(pool: PgPool) {
        for meal in [false, true] {
            let (s, text, kind) = if meal {
                (eat_scene(&pool, 12).await, EAT_TEXT, "eat_together")
            } else {
                let s = scene_with_lines(&pool, 0.5, 0.5).await;
                s.record_bond_only().await;
                s.set_status("partner", false).await;
                (s, TRAVEL_TEXT, "travel_together")
            };
            s.event_under_way_as(EventKind::TempWork, "work").await;
            s.event_under_way_as(EventKind::Reading, "read").await;
            let now = EventRepo { pool: &pool }
                .current(s.instance_id, None, Utc::now(), None)
                .await
                .unwrap();
            assert_eq!(now.background.map(|e| e.kind), Some(EventKind::TempWork));
            let mock = mock_llm(WARM, Some(text)).await;
            let state = with_models(test_state(pool.clone()), &mock.uri());
            for _ in 0..3 {
                s.turn(&state, SEEN).await;
            }
            assert_eq!(s.kinds().await, vec![pending(kind)], "{kind}");
        }
    }
}
