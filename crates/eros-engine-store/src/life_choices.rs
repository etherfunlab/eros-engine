// SPDX-License-Identifier: AGPL-3.0-only
//! Choices the persona puts to the user, one row each in
//! `engine.life_choices` (spec 2026-10-19-life-events-shopping-gatherings-and-
//! ask-for-space-design.md §3.6).

use chrono::{DateTime, Duration, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use eros_engine_core::events::EventKind;
use eros_engine_core::relationship::StatusAsk;

use crate::chat::ProactiveInsert;
use crate::events::lock_instance;

/// How long a choice waits for an answer; the only place it is written down.
/// A choice never stores its expiry: it is `asked_at` plus this.
const PENDING_HOURS: i32 = 24;

/// What a choice asks of the user (spec 2026-10-30 §4.2): the stored `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifeChoiceKind {
    /// She asked for a separation; retired (spec 2026-11-23-affinity-50
    /// §7.5), read from stored rows. The only kind that carries a `tier_gap`.
    AskForSpace,
    /// She asks to spend the night together, for sex.
    SleepTogether,
    /// She asks to fall asleep side by side, and no more.
    FallAsleepTogether,
    /// She proposes.
    Propose,
    /// She confesses her feelings and asks to be together.
    Confess,
    /// She offers to partner up.
    PartnerUp,
    /// She asks to break up.
    BreakUp,
    /// She suggests going away together.
    TravelTogether,
    /// She asks the user to take a bath with her.
    BatheTogether,
    /// She offers to wash the user with her own body, during the shower her
    /// `bathe_together` ask started (spec 2026-12-22-body-wash-and-hot-tub-
    /// together-design.md §4).
    BodyWashTogether,
    /// She offers to move to a tub with water jets, during the bath her
    /// `bathe_together` ask started (§4).
    HotTubTogether,
    /// She invites the user to a meal (spec 2026-12-08-card-v1-6-cooking-
    /// treats-and-meal-invitations-design.md §4).
    EatTogether,
    /// She invites the user to a formal dinner (§4).
    FormalDinner,
    /// She has been arrested and asks the user to bail her out (spec
    /// 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-
    /// five-life-events-served-model-and-card-v1-7-3-design.md §10.2). A
    /// decline places `taken_away`.
    BailOut,
}

impl LifeChoiceKind {
    /// The wire string stored in `engine.life_choices.kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AskForSpace => "ask_for_space",
            Self::SleepTogether => "sleep_together",
            Self::FallAsleepTogether => "fall_asleep_together",
            Self::Propose => "propose",
            Self::Confess => "confess",
            Self::PartnerUp => "partner_up",
            Self::BreakUp => "break_up",
            Self::TravelTogether => "travel_together",
            Self::BatheTogether => "bathe_together",
            Self::BodyWashTogether => "body_wash_together",
            Self::HotTubTogether => "hot_tub_together",
            Self::EatTogether => "eat_together",
            Self::FormalDinner => "formal_dinner",
            Self::BailOut => "bail_out",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ask_for_space" => Some(Self::AskForSpace),
            "sleep_together" => Some(Self::SleepTogether),
            "fall_asleep_together" => Some(Self::FallAsleepTogether),
            "propose" => Some(Self::Propose),
            "confess" => Some(Self::Confess),
            "partner_up" => Some(Self::PartnerUp),
            "break_up" => Some(Self::BreakUp),
            "travel_together" => Some(Self::TravelTogether),
            "bathe_together" => Some(Self::BatheTogether),
            "body_wash_together" => Some(Self::BodyWashTogether),
            "hot_tub_together" => Some(Self::HotTubTogether),
            "eat_together" => Some(Self::EatTogether),
            "formal_dinner" => Some(Self::FormalDinner),
            "bail_out" => Some(Self::BailOut),
            _ => None,
        }
    }

    /// The wire `type` of the user's action that asks her the same thing the
    /// other way round (spec 2026-11-23-twelve-together-actions-and-propose-
    /// design.md §6, §7): `sex_together` for `sleep_together`, `propose` for
    /// `propose`, `fall_asleep_together` for `fall_asleep_together`. `None`
    /// for every other kind: `body_wash_together` and `hot_tub_together` name
    /// a user's action too, but one accept settles neither offer of hers,
    /// which each bath can raise again.
    pub fn user_ask(self) -> Option<&'static str> {
        match self {
            Self::SleepTogether => Some("sex_together"),
            Self::FallAsleepTogether => Some("fall_asleep_together"),
            Self::Propose => Some("propose"),
            _ => None,
        }
    }

    /// The status ask an answer to this kind settles (spec
    /// 2026-11-23-affinity-50 §7.2): `confess`, `partner_up`, `propose` and
    /// `break_up`. `None` for the kinds that never move the status.
    pub fn status_ask(self) -> Option<StatusAsk> {
        match self {
            Self::Confess => Some(StatusAsk::Confess),
            Self::PartnerUp => Some(StatusAsk::PartnerUp),
            Self::Propose => Some(StatusAsk::Propose),
            Self::BreakUp => Some(StatusAsk::BreakUp),
            _ => None,
        }
    }

    /// The event an accepted offer to step up her bath starts (spec
    /// 2026-12-22-body-wash-and-hot-tub-together-design.md §4.2):
    /// `body_washing_together` for `body_wash_together`, `hot_tub_together`
    /// for `hot_tub_together`. `None` for every kind that is no such offer.
    pub fn step_up_event(self) -> Option<EventKind> {
        match self {
            Self::BodyWashTogether => Some(EventKind::BodyWashingTogether),
            Self::HotTubTogether => Some(EventKind::HotTubTogether),
            _ => None,
        }
    }

    /// The kinds that ask the user to bathe with her: `bathe_together`,
    /// `body_wash_together` or `hot_tub_together`. Her reply to an accept can
    /// carry her picture and is an `erotic` moment.
    pub fn is_bath(self) -> bool {
        matches!(
            self,
            Self::BatheTogether | Self::BodyWashTogether | Self::HotTubTogether
        )
    }

    /// The kinds put only to a romantically compatible pair:
    /// `sleep_together`, `fall_asleep_together`, `propose`, `confess`,
    /// `bathe_together`, `body_wash_together`, `hot_tub_together` or
    /// `formal_dinner`.
    pub fn is_romantic(self) -> bool {
        matches!(
            self,
            Self::SleepTogether
                | Self::FallAsleepTogether
                | Self::Propose
                | Self::Confess
                | Self::BatheTogether
                | Self::BodyWashTogether
                | Self::HotTubTogether
                | Self::FormalDinner
        )
    }
}

/// What sets a `sleep_together` ask apart from the ordinary one (spec
/// 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-design.md
/// §3): the stored `variant`. Either is sex without protection. No response
/// carries it: the user learns it from what she says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepVariant {
    /// The ordinary ask of a closer pair, one step further.
    Unprotected,
    /// Out of temper.
    Angry,
}

impl SleepVariant {
    /// The string stored in `engine.life_choices.variant`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unprotected => "unprotected",
            Self::Angry => "angry",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "unprotected" => Some(Self::Unprotected),
            "angry" => Some(Self::Angry),
            _ => None,
        }
    }
}

/// A choice's columns, in `LifeChoiceRecord` order.
const COLUMNS: &str = "id, session_id, kind, status, tier_gap, asked_at, resolved_at, \
                       message_id, event_id, variant";

/// One choice. `message_id` is the message that asked it, `event_id` the event
/// an answer placed: an accept's (a separation, a trip, a shower or a bath,
/// sex, falling asleep together, a meal or a formal dinner) or the
/// `taken_away` a declined `bail_out` starts. Either is `None` once its row is
/// gone, and `event_id` on every path but an answer that placed one (an accept
/// of a kind that moves the status places none).
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct LifeChoiceRecord {
    pub id: Uuid,
    pub session_id: Uuid,
    pub kind: String,
    /// `pending`, `accepted`, `declined` or `ignored`.
    pub status: String,
    /// The tier gap at ask time; `ask_for_space` alone carries one (0083).
    pub tier_gap: Option<i16>,
    pub asked_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub message_id: Option<Uuid>,
    pub event_id: Option<Uuid>,
    /// [`SleepVariant`]; `None` for an ordinary ask and every other kind.
    pub variant: Option<String>,
}

impl LifeChoiceRecord {
    /// What sets a `sleep_together` ask apart, if anything does.
    pub fn sleep_variant(&self) -> Option<SleepVariant> {
        self.variant.as_deref().and_then(SleepVariant::parse)
    }

    /// When the choice lapses: derived, never stored.
    pub fn expires_at(&self) -> DateTime<Utc> {
        self.asked_at + Duration::hours(i64::from(PENDING_HOURS))
    }

    /// Unanswered and not yet lapsed at `now`. A lapsed choice keeps status
    /// `pending` in the table and reads as expired everywhere.
    pub fn is_pending(&self, now: DateTime<Utc>) -> bool {
        self.status == "pending" && now < self.expires_at()
    }

    /// How the choice stands at `now` (spec 2026-10-30 §3): the stored
    /// status, except that a lapsed `pending` reads `expired`.
    pub fn status_at(&self, now: DateTime<Utc>) -> &str {
        if self.status == "pending" && now >= self.expires_at() {
            "expired"
        } else {
            &self.status
        }
    }
}

pub struct LifeChoiceRepo<'a> {
    pub pool: &'a PgPool,
}

impl LifeChoiceRepo<'_> {
    /// Write the message that asks and the choice it asks, in one
    /// transaction. `None` (nothing written, the message with it) while any
    /// session of the instance holds a pending choice that has not lapsed, or
    /// when the session's streak anchor is no longer `anchor_seen`, the one
    /// the trigger judged by before generation ran: another ask landed or was
    /// answered meanwhile, and the streak it counted is stale. Both are read
    /// under the instance's lock, so asks and event writes of one instance
    /// queue here. `asked_at` is the message's `sent_at`. `tier_gap` is
    /// `Some` for `ask_for_space` and `None` for the romantic kinds (0083).
    pub async fn insert_ask(
        &self,
        session_id: Uuid,
        kind: LifeChoiceKind,
        tier_gap: Option<i16>,
        anchor_seen: Option<DateTime<Utc>>,
        message: &ProactiveInsert,
    ) -> Result<Option<LifeChoiceRecord>, sqlx::Error> {
        self.insert_ask_as(session_id, kind, None, tier_gap, anchor_seen, message)
            .await
    }

    /// [`Self::insert_ask`] of a `variant`, which `sleep_together` alone can
    /// carry (0112).
    pub async fn insert_ask_as(
        &self,
        session_id: Uuid,
        kind: LifeChoiceKind,
        variant: Option<SleepVariant>,
        tier_gap: Option<i16>,
        anchor_seen: Option<DateTime<Utc>>,
        message: &ProactiveInsert,
    ) -> Result<Option<LifeChoiceRecord>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        // The lock's key is the session's instance, a column that never
        // changes, so reading it ahead of the lock is safe.
        let instance_id: Uuid = sqlx::query_scalar(
            "SELECT instance_id FROM engine.chat_sessions \
              WHERE id = $1 AND instance_id IS NOT NULL",
        )
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await?;
        lock_instance(&mut tx, instance_id).await?;
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        if pending_for_instance_on(&mut *tx, instance_id, Utc::now()).await?
            || streak_anchor_on(&mut *tx, session_id).await? != anchor_seen
        {
            // Dropped uncommitted.
            return Ok(None);
        }
        let sent_at: DateTime<Utc> = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
               (id, session_id, role, content, generation_id, assistant_action_type, \
                metadata, llm_attempts, gateway_errors) \
             VALUES ($1, $2, 'assistant', $3, $4, 'proactive', $5, $6, $7) \
             RETURNING sent_at",
        )
        .bind(message.id)
        .bind(session_id)
        .bind(&message.content)
        .bind(&message.generation_id)
        .bind(&message.metadata)
        .bind(&message.llm_attempts)
        .bind(&message.gateway_errors)
        .fetch_one(&mut *tx)
        .await?;
        let choice = sqlx::query_as::<_, LifeChoiceRecord>(&format!(
            "INSERT INTO engine.life_choices \
               (session_id, kind, tier_gap, asked_at, message_id, variant) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             RETURNING {COLUMNS}"
        ))
        .bind(session_id)
        .bind(kind.as_str())
        .bind(tier_gap)
        .bind(sent_at)
        .bind(message.id)
        .bind(variant.map(SleepVariant::as_str))
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(choice))
    }

    /// The choices asked by any of `message_ids`, in no particular order
    /// (spec 2026-10-30 §3): one lookup per history page.
    pub async fn by_message_ids(
        &self,
        message_ids: &[Uuid],
    ) -> Result<Vec<LifeChoiceRecord>, sqlx::Error> {
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }
        sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM engine.life_choices WHERE message_id = ANY($1)"
        ))
        .bind(message_ids)
        .fetch_all(self.pool)
        .await
    }

    /// One choice by id, in whatever state it is in.
    pub async fn get(&self, choice_id: Uuid) -> Result<Option<LifeChoiceRecord>, sqlx::Error> {
        sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM engine.life_choices WHERE id = $1"
        ))
        .bind(choice_id)
        .fetch_optional(self.pool)
        .await
    }

    /// The session's unanswered choice that has not lapsed at `now`.
    pub async fn pending(
        &self,
        session_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<Option<LifeChoiceRecord>, sqlx::Error> {
        sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM engine.life_choices \
              WHERE session_id = $1 AND status = 'pending' \
                AND asked_at > $2 - make_interval(hours => $3) \
              ORDER BY asked_at DESC LIMIT 1"
        ))
        .bind(session_id)
        .bind(now)
        .bind(PENDING_HOURS)
        .fetch_optional(self.pool)
        .await
    }

    /// Whether any session of the instance holds an unanswered choice that
    /// has not lapsed at `now`.
    pub async fn pending_for_instance(
        &self,
        instance_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        pending_for_instance_on(self.pool, instance_id, now).await
    }

    /// Answer the choice: `status` and `now` as its resolution. `None` when
    /// it is no longer pending or has lapsed at `now` — the answer that lost
    /// the race, or came too late. The first one wins. See
    /// [`Self::resolve_in_tx`].
    pub async fn resolve(
        &self,
        choice_id: Uuid,
        status: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<LifeChoiceRecord>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let resolved = Self::resolve_in_tx(&mut tx, choice_id, status, now).await?;
        tx.commit().await?;
        Ok(resolved)
    }

    /// [`Self::resolve`] inside the caller's transaction, so the resolution
    /// commits or rolls back together with what it is paired with (the event
    /// an accept places, the status move, the tier drop); nothing here
    /// commits. A caller that gets `None` has lost and drops the transaction:
    /// nothing of the rest of its work may land. A concurrent resolve of the
    /// same row waits on its lock here and then finds the choice no longer
    /// pending.
    pub async fn resolve_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        choice_id: Uuid,
        status: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<LifeChoiceRecord>, sqlx::Error> {
        sqlx::query_as(&format!(
            "UPDATE engine.life_choices SET status = $2, resolved_at = $3 \
              WHERE id = $1 AND status = 'pending' \
                AND asked_at > $3 - make_interval(hours => $4) \
              RETURNING {COLUMNS}"
        ))
        .bind(choice_id)
        .bind(status)
        .bind(now)
        .bind(PENDING_HOURS)
        .fetch_optional(&mut **tx)
        .await
    }

    /// Where the session's next streak of judged turns starts: the latest of
    /// its newest choice's `asked_at`, its `resolved_at` and, for an accepted
    /// `ask_for_space`, the end of the separation it wrote
    /// (`persona_events.ends_at`, through `event_id`), and of the session's
    /// newest `relationship` event (a status or cold-war change, spec
    /// 2026-11-23-affinity-50 §7.1). An accepted trip anchors at its answer,
    /// so a new streak can build while they are away. Turns up to that
    /// instant belong to the episode, not to the streak. `None` when the
    /// session was never asked and nothing changed; a choice whose separation
    /// row is gone anchors at its answer.
    pub async fn streak_anchor(
        &self,
        session_id: Uuid,
    ) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
        streak_anchor_on(self.pool, session_id).await
    }

    /// Whether `kind` was ever `accepted` or `ignored` in the session: it has
    /// had its answer, and is not asked again (spec 2026-10-30 §4.6). A decline
    /// or a pending ask does not settle it. Nor is it asked once she accepted
    /// the user's own ask of it ([`LifeChoiceKind::user_ask`]), in the session
    /// or in a date's sub-session of it (spec 2026-11-23-twelve-together-
    /// actions-and-propose-design.md §6, §7). An `angry` ask settles nothing
    /// (spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §4).
    pub async fn settled(
        &self,
        session_id: Uuid,
        kind: LifeChoiceKind,
    ) -> Result<bool, sqlx::Error> {
        if self.settled_by_her_ask(session_id, kind).await? {
            return Ok(true);
        }
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.chat_messages m \
                             WHERE m.session_id IN (SELECT $1::uuid UNION ALL \
                                       SELECT d.sub_session_id FROM engine.activities d \
                                        WHERE d.session_id = $1) \
                               AND m.role = 'user' \
                               AND m.metadata -> 'action' ->> 'type' = $2 \
                               AND m.metadata -> 'action' ->> 'response' = 'accept')",
        )
        .bind(session_id)
        .bind(kind.user_ask())
        .fetch_one(self.pool)
        .await
    }

    /// [`Self::settled`] by an ask of hers alone, whatever the user asked.
    pub async fn settled_by_her_ask(
        &self,
        session_id: Uuid,
        kind: LifeChoiceKind,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.life_choices \
                             WHERE session_id = $1 AND kind = $2 \
                               AND variant IS DISTINCT FROM 'angry' \
                               AND status IN ('accepted', 'ignored'))",
        )
        .bind(session_id)
        .bind(kind.as_str())
        .fetch_one(self.pool)
        .await
    }

    /// Whether her `unprotected` ask has had its answer in the session: one
    /// was accepted or ignored, or she accepted the user's `sex_together`
    /// without protection, in the session or in a date's sub-session of it
    /// (spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §4).
    pub async fn unprotected_settled(&self, session_id: Uuid) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.life_choices \
                             WHERE session_id = $1 AND variant = 'unprotected' \
                               AND status IN ('accepted', 'ignored')) \
                 OR EXISTS (SELECT 1 FROM engine.chat_messages m \
                             WHERE m.session_id IN (SELECT $1::uuid UNION ALL \
                                       SELECT d.sub_session_id FROM engine.activities d \
                                        WHERE d.session_id = $1) \
                               AND m.role = 'user' \
                               AND m.metadata -> 'action' ->> 'type' = 'sex_together' \
                               AND m.metadata -> 'action' -> 'protection' = 'false' \
                               AND m.metadata -> 'action' ->> 'response' = 'accept')",
        )
        .bind(session_id)
        .fetch_one(self.pool)
        .await
    }

    /// Whether an ordinary `sleep_together` ask of hers, one with no variant,
    /// was ever accepted, in any session of the instance.
    pub async fn ordinary_sleep_accepted(&self, instance_id: Uuid) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.life_choices c \
                              JOIN engine.chat_sessions s ON s.id = c.session_id \
                             WHERE s.instance_id = $1 AND c.kind = 'sleep_together' \
                               AND c.variant IS NULL AND c.status = 'accepted')",
        )
        .bind(instance_id)
        .fetch_one(self.pool)
        .await
    }

    /// Whether she asked an `angry` ask in any session of the instance at or
    /// after `since`, whatever became of it.
    pub async fn angry_asked_since(
        &self,
        instance_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.life_choices c \
                              JOIN engine.chat_sessions s ON s.id = c.session_id \
                             WHERE s.instance_id = $1 AND c.variant = 'angry' \
                               AND c.asked_at >= $2)",
        )
        .bind(instance_id)
        .bind(since)
        .fetch_one(self.pool)
        .await
    }

    /// Whether `kind` was `accepted` or `ignored` in the session after `since`.
    pub async fn settled_since(
        &self,
        session_id: Uuid,
        kind: LifeChoiceKind,
        since: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.life_choices \
                             WHERE session_id = $1 AND kind = $2 \
                               AND status IN ('accepted', 'ignored') \
                               AND resolved_at > $3)",
        )
        .bind(session_id)
        .bind(kind.as_str())
        .bind(since)
        .fetch_one(self.pool)
        .await
    }

    /// Whether `kind` was asked in any session of the instance at or after
    /// `since`, whatever became of the ask: pending, answered, converted or
    /// lapsed. She has one life, so an ask about an event of hers counts
    /// across her sessions.
    pub async fn asked_since(
        &self,
        instance_id: Uuid,
        kind: LifeChoiceKind,
        since: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.life_choices c \
                              JOIN engine.chat_sessions s ON s.id = c.session_id \
                             WHERE s.instance_id = $1 AND c.kind = $2 AND c.asked_at >= $3)",
        )
        .bind(instance_id)
        .bind(kind.as_str())
        .bind(since)
        .fetch_one(self.pool)
        .await
    }

    /// The kind and the session of the accepted choice whose `event_id` is
    /// `event_id`: the ask of hers that placed the event. `None` for an event
    /// no accepted choice placed.
    pub async fn accepted_kind_that_placed(
        &self,
        event_id: Uuid,
    ) -> Result<Option<(LifeChoiceKind, Uuid)>, sqlx::Error> {
        let row: Option<(String, Uuid)> = sqlx::query_as(
            "SELECT kind, session_id FROM engine.life_choices \
              WHERE event_id = $1 AND status = 'accepted'",
        )
        .bind(event_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.and_then(|(kind, session)| Some((LifeChoiceKind::parse(&kind)?, session))))
    }

    /// Whether `kind` was answered in the session after `since`, with any of
    /// `accepted`, `declined` or `ignored`. A pending ask is not an answer.
    pub async fn answered_since(
        &self,
        session_id: Uuid,
        kind: LifeChoiceKind,
        since: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.life_choices \
                             WHERE session_id = $1 AND kind = $2 \
                               AND status IN ('accepted', 'declined', 'ignored') \
                               AND resolved_at > $3)",
        )
        .bind(session_id)
        .bind(kind.as_str())
        .bind(since)
        .fetch_one(self.pool)
        .await
    }

    /// Record the event an accept placed. See [`Self::set_event_in_tx`].
    pub async fn set_event(&self, choice_id: Uuid, event_id: Uuid) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        Self::set_event_in_tx(&mut tx, choice_id, event_id).await?;
        tx.commit().await?;
        Ok(())
    }

    /// [`Self::set_event`] inside the caller's transaction, so the link
    /// commits or rolls back together with the event it names and the
    /// resolution it belongs to; nothing here commits.
    pub async fn set_event_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        choice_id: Uuid,
        event_id: Uuid,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE engine.life_choices SET event_id = $2 WHERE id = $1")
            .bind(choice_id)
            .bind(event_id)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }
}

/// [`LifeChoiceRepo::pending_for_instance`] on any executor, so the write
/// that must refuse while she waits asks inside its own transaction.
pub(crate) async fn pending_for_instance_on<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    instance_id: Uuid,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM engine.life_choices c \
                          JOIN engine.chat_sessions s ON s.id = c.session_id \
                         WHERE s.instance_id = $1 AND c.status = 'pending' \
                           AND c.asked_at > $2 - make_interval(hours => $3))",
    )
    .bind(instance_id)
    .bind(now)
    .bind(PENDING_HOURS)
    .fetch_one(ex)
    .await
}

/// [`LifeChoiceRepo::streak_anchor`] on any executor.
async fn streak_anchor_on<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    session_id: Uuid,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT GREATEST( \
                  (SELECT GREATEST(c.asked_at, c.resolved_at, e.ends_at) \
                     FROM engine.life_choices c \
                     LEFT JOIN engine.persona_events e \
                            ON e.id = c.event_id AND c.kind = 'ask_for_space' \
                    WHERE c.session_id = $1 \
                    ORDER BY c.asked_at DESC LIMIT 1), \
                  (SELECT max(r.created_at) \
                     FROM engine.companion_affinity_events r \
                     JOIN engine.companion_affinity a ON a.id = r.affinity_id \
                    WHERE a.session_id = $1 AND r.event_type = 'relationship'))",
    )
    .bind(session_id)
    .fetch_one(ex)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatRepo;
    use crate::testutil::seed_persona_instance;
    use serde_json::json;

    /// An instance and one text session of it; returns (owner, instance, session).
    async fn instance_and_session(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(pool, owner).await;
        let s = ChatRepo { pool }
            .create_session(owner, instance)
            .await
            .unwrap();
        (owner, instance, s.id)
    }

    fn ask_message(content: &str) -> ProactiveInsert {
        ProactiveInsert {
            id: Uuid::new_v4(),
            content: content.into(),
            generation_id: None,
            metadata: json!({"proactive": "life_choice"}),
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    async fn message_count(pool: &PgPool, id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    fn record(status: &str, asked_ago: Duration) -> LifeChoiceRecord {
        let asked_at = Utc::now() - asked_ago;
        LifeChoiceRecord {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            kind: "ask_for_space".into(),
            status: status.into(),
            tier_gap: Some(3),
            asked_at,
            resolved_at: (status != "pending").then(|| asked_at + Duration::minutes(1)),
            message_id: None,
            event_id: None,
            variant: None,
        }
    }

    #[test]
    fn status_at_reads_a_lapsed_pending_as_expired() {
        let now = Utc::now();
        assert_eq!(
            record("pending", Duration::hours(25)).status_at(now),
            "expired"
        );
        assert_eq!(
            record("pending", Duration::hours(1)).status_at(now),
            "pending"
        );
        assert_eq!(
            record("accepted", Duration::hours(25)).status_at(now),
            "accepted"
        );
        assert_eq!(
            record("declined", Duration::hours(1)).status_at(now),
            "declined"
        );
        assert_eq!(
            record("ignored", Duration::hours(25)).status_at(now),
            "ignored"
        );
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §6, §7:
    /// the user's action that asks the same thing is named by its wire type.
    #[test]
    fn the_users_ask_mirrors_hers() {
        use eros_engine_core::types::UserAction;
        let wire = |a: UserAction| serde_json::to_value(a).unwrap()["type"].clone();
        assert_eq!(
            LifeChoiceKind::SleepTogether.user_ask(),
            wire(UserAction::sex_together()).as_str()
        );
        assert_eq!(
            LifeChoiceKind::Propose.user_ask(),
            wire(UserAction::Propose).as_str()
        );
        assert_eq!(
            LifeChoiceKind::FallAsleepTogether.user_ask(),
            wire(UserAction::FallAsleepTogether).as_str()
        );
        for k in [
            LifeChoiceKind::AskForSpace,
            LifeChoiceKind::TravelTogether,
            LifeChoiceKind::BatheTogether,
            LifeChoiceKind::BodyWashTogether,
            LifeChoiceKind::HotTubTogether,
            LifeChoiceKind::Confess,
            LifeChoiceKind::PartnerUp,
            LifeChoiceKind::BreakUp,
            LifeChoiceKind::EatTogether,
            LifeChoiceKind::FormalDinner,
            LifeChoiceKind::BailOut,
        ] {
            assert_eq!(k.user_ask(), None, "{k:?}");
        }
    }

    /// Spec 2026-11-23-affinity-50 §7.2: the four kinds whose answer moves the
    /// status, and no other.
    #[test]
    fn status_ask_maps_the_four_status_kinds() {
        for (kind, ask) in [
            (LifeChoiceKind::Confess, Some(StatusAsk::Confess)),
            (LifeChoiceKind::PartnerUp, Some(StatusAsk::PartnerUp)),
            (LifeChoiceKind::Propose, Some(StatusAsk::Propose)),
            (LifeChoiceKind::BreakUp, Some(StatusAsk::BreakUp)),
            (LifeChoiceKind::AskForSpace, None),
            (LifeChoiceKind::SleepTogether, None),
            (LifeChoiceKind::FallAsleepTogether, None),
            (LifeChoiceKind::TravelTogether, None),
            (LifeChoiceKind::BatheTogether, None),
            (LifeChoiceKind::BodyWashTogether, None),
            (LifeChoiceKind::HotTubTogether, None),
            (LifeChoiceKind::EatTogether, None),
            (LifeChoiceKind::FormalDinner, None),
            (LifeChoiceKind::BailOut, None),
        ] {
            assert_eq!(kind.status_ask(), ask, "{kind:?}");
        }
    }

    /// The two offers each name their event; her bath ask is a bath but no
    /// step-up, and no other kind is either.
    #[test]
    fn step_up_event_and_is_bath_cover_the_bathing_kinds() {
        for (kind, event, bath) in [
            (
                LifeChoiceKind::BodyWashTogether,
                Some(EventKind::BodyWashingTogether),
                true,
            ),
            (
                LifeChoiceKind::HotTubTogether,
                Some(EventKind::HotTubTogether),
                true,
            ),
            (LifeChoiceKind::BatheTogether, None, true),
            (LifeChoiceKind::AskForSpace, None, false),
            (LifeChoiceKind::SleepTogether, None, false),
            (LifeChoiceKind::FallAsleepTogether, None, false),
            (LifeChoiceKind::Propose, None, false),
            (LifeChoiceKind::Confess, None, false),
            (LifeChoiceKind::PartnerUp, None, false),
            (LifeChoiceKind::BreakUp, None, false),
            (LifeChoiceKind::TravelTogether, None, false),
            (LifeChoiceKind::EatTogether, None, false),
            (LifeChoiceKind::FormalDinner, None, false),
            (LifeChoiceKind::BailOut, None, false),
        ] {
            assert_eq!(kind.step_up_event(), event, "{kind:?}");
            assert_eq!(kind.is_bath(), bath, "{kind:?}");
        }
    }

    #[test]
    fn kind_round_trips_its_wire_string() {
        for (kind, wire, romantic) in [
            (LifeChoiceKind::AskForSpace, "ask_for_space", false),
            (LifeChoiceKind::SleepTogether, "sleep_together", true),
            (LifeChoiceKind::Propose, "propose", true),
            (LifeChoiceKind::TravelTogether, "travel_together", false),
            (LifeChoiceKind::BatheTogether, "bathe_together", true),
            (LifeChoiceKind::BodyWashTogether, "body_wash_together", true),
            (LifeChoiceKind::HotTubTogether, "hot_tub_together", true),
            (LifeChoiceKind::Confess, "confess", true),
            (LifeChoiceKind::PartnerUp, "partner_up", false),
            (LifeChoiceKind::BreakUp, "break_up", false),
            (
                LifeChoiceKind::FallAsleepTogether,
                "fall_asleep_together",
                true,
            ),
            (LifeChoiceKind::EatTogether, "eat_together", false),
            (LifeChoiceKind::FormalDinner, "formal_dinner", true),
            (LifeChoiceKind::BailOut, "bail_out", false),
        ] {
            assert_eq!(kind.as_str(), wire);
            assert_eq!(LifeChoiceKind::parse(wire), Some(kind));
            assert_eq!(kind.is_romantic(), romantic, "{wire}");
        }
        assert_eq!(LifeChoiceKind::parse("x"), None);
        assert_eq!(LifeChoiceKind::parse(""), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_ask_writes_the_kind_and_no_gap_for_a_romantic_ask(pool: PgPool) {
        let (_, _, romantic_session) = instance_and_session(&pool).await;
        let (_, _, space_session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };

        let row = ask_message("今晚留下来好吗");
        let romantic = repo
            .insert_ask(
                romantic_session,
                LifeChoiceKind::SleepTogether,
                None,
                None,
                &row,
            )
            .await
            .unwrap()
            .expect("written");
        assert_eq!(romantic.kind, "sleep_together");
        assert_eq!(romantic.tier_gap, None);
        assert_eq!(romantic.status, "pending");
        assert_eq!(romantic.message_id, Some(row.id));

        let row = ask_message("我想先分开一阵子");
        let space = repo
            .insert_ask(
                space_session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &row,
            )
            .await
            .unwrap()
            .expect("written");
        assert_eq!(space.kind, "ask_for_space");
        assert_eq!(space.tier_gap, Some(3));
    }

    /// An answered choice of `kind`, resolved at `resolved_at`.
    async fn seed_resolved(
        pool: &PgPool,
        session: Uuid,
        kind: LifeChoiceKind,
        status: &str,
        resolved_at: DateTime<Utc>,
    ) {
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, status, asked_at, resolved_at) \
             VALUES ($1, $2, $3, $4, $4)",
        )
        .bind(session)
        .bind(kind.as_str())
        .bind(status)
        .bind(resolved_at)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn settled_since_counts_accepts_and_ignores_inside_the_window(pool: PgPool) {
        let now: DateTime<Utc> = "2026-11-10T12:00:00Z".parse().unwrap();
        let since = now - Duration::days(14);
        let travel = LifeChoiceKind::TravelTogether;
        for (kind, status, days_ago, want) in [
            (travel, "accepted", 13, true),
            (travel, "ignored", 13, true),
            (travel, "accepted", 15, false),
            (travel, "declined", 1, false),
            (LifeChoiceKind::Propose, "accepted", 1, false),
        ] {
            let (_, _, session) = instance_and_session(&pool).await;
            seed_resolved(&pool, session, kind, status, now - Duration::days(days_ago)).await;
            let got = LifeChoiceRepo { pool: &pool }
                .settled_since(session, travel, since)
                .await
                .unwrap();
            assert_eq!(got, want, "{kind:?} {status} {days_ago}d ago");
        }
    }

    /// Spec 2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-
    /// windsurf-five-life-events-served-model-and-card-v1-7-3-design.md §10.2:
    /// an ask counts from the moment it was asked, whatever became of it, in
    /// any session of the instance.
    #[sqlx::test(migrations = "./migrations")]
    async fn asked_since_counts_every_ask_of_the_kind_from_the_instant(pool: PgPool) {
        let at: DateTime<Utc> = "2026-12-13T12:00:00Z".parse().unwrap();
        let bail = LifeChoiceKind::BailOut;
        for (kind, status, minutes_after, want) in [
            (bail, "pending", 0, true),
            (bail, "declined", 5, true),
            (bail, "ignored", 5, true),
            (bail, "accepted", -1, false),
            (LifeChoiceKind::Propose, "accepted", 5, false),
        ] {
            let (owner, instance, session) = instance_and_session(&pool).await;
            let (_, other, _) = instance_and_session(&pool).await;
            // A sibling session of the same instance: the ask counts there too.
            ChatRepo { pool: &pool }
                .create_session(owner, instance)
                .await
                .unwrap();
            seed_resolved(
                &pool,
                session,
                kind,
                status,
                at + Duration::minutes(minutes_after),
            )
            .await;
            let repo = LifeChoiceRepo { pool: &pool };
            assert_eq!(
                repo.asked_since(instance, bail, at).await.unwrap(),
                want,
                "{kind:?} {status} {minutes_after}m"
            );
            assert!(!repo.asked_since(other, bail, at).await.unwrap());
        }
    }

    /// Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §4.1: an event
    /// names the accepted ask that placed it, and that ask's session.
    #[sqlx::test(migrations = "./migrations")]
    async fn accepted_kind_that_placed_reads_the_accepted_choice_of_an_event(pool: PgPool) {
        let (_, instance, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let bathe = LifeChoiceKind::BatheTogether;
        let shower = |key: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.persona_events \
                         (instance_id, session_id, event_key, kind, started_at, ends_at) \
                     VALUES ($1, $2, $3, 'showering_together', now(), \
                             now() + interval '30 minutes') \
                     RETURNING id",
                )
                .bind(instance)
                .bind(session)
                .bind(key)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };

        for (key, status, want) in [
            ("accepted", "accepted", Some((bathe, session))),
            ("pending", "pending", None),
            ("declined", "declined", None),
        ] {
            let event = shower(key).await;
            seed_choice(&pool, session, bathe, status).await;
            sqlx::query(
                "UPDATE engine.life_choices SET event_id = $3 \
                  WHERE session_id = $1 AND status = $2",
            )
            .bind(session)
            .bind(status)
            .bind(event)
            .execute(&pool)
            .await
            .unwrap();
            assert_eq!(
                repo.accepted_kind_that_placed(event).await.unwrap(),
                want,
                "{status}"
            );
        }
        let unasked = shower("unasked").await;
        assert_eq!(repo.accepted_kind_that_placed(unasked).await.unwrap(), None);
        assert_eq!(
            repo.accepted_kind_that_placed(Uuid::new_v4())
                .await
                .unwrap(),
            None
        );
    }

    /// A trip does not hold the streak back: only a separation owns the time
    /// until its event ends.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_accepted_trip_anchors_at_its_answer(pool: PgPool) {
        let (_, instance, session) = instance_and_session(&pool).await;
        let resolved: DateTime<Utc> = "2026-11-10T12:00:00Z".parse().unwrap();
        let event: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
                 (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'trip', 'traveling_together', $3, $3 + interval '48 hours') \
             RETURNING id",
        )
        .bind(instance)
        .bind(session)
        .bind(resolved)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.life_choices \
                 (session_id, kind, status, asked_at, resolved_at, event_id) \
             VALUES ($1, 'travel_together', 'accepted', $2 - interval '1 hour', $2, $3)",
        )
        .bind(session)
        .bind(resolved)
        .bind(event)
        .execute(&pool)
        .await
        .unwrap();

        let anchor = LifeChoiceRepo { pool: &pool }
            .streak_anchor(session)
            .await
            .unwrap();
        assert_eq!(anchor, Some(resolved));
    }

    /// A choice of `kind` in `status` for `session`, written straight into the table.
    async fn seed_choice(pool: &PgPool, session: Uuid, kind: LifeChoiceKind, status: &str) {
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, status, tier_gap, asked_at) \
             VALUES ($1, $2, $3, $4, now())",
        )
        .bind(session)
        .bind(kind.as_str())
        .bind(status)
        .bind((kind == LifeChoiceKind::AskForSpace).then_some(3_i16))
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn settled_is_true_after_an_accept_or_an_ignore_only(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let (_, _, other) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let settled = |session, kind| repo.settled(session, kind);

        assert!(!settled(session, LifeChoiceKind::SleepTogether)
            .await
            .unwrap());
        seed_choice(&pool, session, LifeChoiceKind::SleepTogether, "declined").await;
        assert!(
            !settled(session, LifeChoiceKind::SleepTogether)
                .await
                .unwrap(),
            "a decline leaves it open"
        );
        seed_choice(&pool, session, LifeChoiceKind::SleepTogether, "pending").await;
        assert!(
            !settled(session, LifeChoiceKind::SleepTogether)
                .await
                .unwrap(),
            "so does a pending ask"
        );
        seed_choice(&pool, session, LifeChoiceKind::SleepTogether, "ignored").await;
        assert!(settled(session, LifeChoiceKind::SleepTogether)
            .await
            .unwrap());
        assert!(
            !settled(session, LifeChoiceKind::Propose).await.unwrap(),
            "an ignored sleep_together does not settle propose"
        );
        assert!(
            !settled(session, LifeChoiceKind::AskForSpace).await.unwrap(),
            "nor ask_for_space"
        );

        seed_choice(&pool, session, LifeChoiceKind::Propose, "accepted").await;
        assert!(settled(session, LifeChoiceKind::Propose).await.unwrap());
        assert!(
            !settled(other, LifeChoiceKind::SleepTogether).await.unwrap(),
            "another session has its own"
        );
        assert!(
            !settled(other, LifeChoiceKind::Propose).await.unwrap(),
            "and its own kinds"
        );
    }

    /// A user row in `session` carrying `action`.
    async fn seed_user_action(pool: &PgPool, session: Uuid, action: serde_json::Value) {
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', '', jsonb_build_object('action', $2::jsonb))",
        )
        .bind(session)
        .bind(action)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §6, §7:
    /// the user's accepted `sex_together` or `propose` settles her own ask;
    /// a refused or unanswered one does not.
    #[sqlx::test(migrations = "./migrations")]
    async fn the_users_accepted_ask_settles_hers(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let (_, _, other) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let sleep = LifeChoiceKind::SleepTogether;
        let propose = LifeChoiceKind::Propose;

        assert!(!repo.settled(session, sleep).await.unwrap());
        seed_user_action(
            &pool,
            session,
            json!({"type": "sex_together", "response": "refuse"}),
        )
        .await;
        seed_user_action(&pool, session, json!({"type": "sex_together"})).await;
        seed_user_action(
            &pool,
            session,
            json!({"type": "propose", "response": "refuse"}),
        )
        .await;
        seed_user_action(
            &pool,
            session,
            json!({"type": "bath_together", "response": "accept"}),
        )
        .await;
        assert!(
            !repo.settled(session, sleep).await.unwrap(),
            "refused or unanswered"
        );
        assert!(!repo.settled(session, propose).await.unwrap(), "refused");
        assert!(
            !repo
                .settled(session, LifeChoiceKind::BatheTogether)
                .await
                .unwrap(),
            "a bath together has no mirror"
        );

        seed_user_action(
            &pool,
            session,
            json!({"type": "sex_together", "response": "accept"}),
        )
        .await;
        assert!(repo.settled(session, sleep).await.unwrap());
        assert!(!repo.settled(session, propose).await.unwrap());
        seed_user_action(
            &pool,
            session,
            json!({"type": "propose", "response": "accept"}),
        )
        .await;
        assert!(repo.settled(session, propose).await.unwrap());
        assert!(
            !repo.settled(other, sleep).await.unwrap(),
            "another session has its own"
        );
    }

    /// Spec 2026-11-23 §6: an accept inside a date's sub-session settles the
    /// parent session's ask.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_accept_inside_a_date_settles_hers(pool: PgPool) {
        let (owner, instance, session) = instance_and_session(&pool).await;
        let sub = ChatRepo { pool: &pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        sqlx::query(
            "INSERT INTO engine.activities (session_id, sub_session_id, duration, place, content) \
             VALUES ($1, $2, 'short', '海边', '看海')",
        )
        .bind(session)
        .bind(sub)
        .execute(&pool)
        .await
        .unwrap();
        let repo = LifeChoiceRepo { pool: &pool };
        seed_user_action(
            &pool,
            sub,
            json!({"type": "sex_together", "response": "accept"}),
        )
        .await;
        assert!(repo
            .settled(session, LifeChoiceKind::SleepTogether)
            .await
            .unwrap());
        assert!(!repo
            .settled(session, LifeChoiceKind::Propose)
            .await
            .unwrap());
    }

    /// A `sleep_together` ask of `variant` in `status`, asked at `asked_at`.
    async fn seed_sleep(
        pool: &PgPool,
        session: Uuid,
        variant: Option<SleepVariant>,
        status: &str,
        asked_at: DateTime<Utc>,
    ) {
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, status, variant, asked_at) \
             VALUES ($1, 'sleep_together', $2, $3, $4)",
        )
        .bind(session)
        .bind(status)
        .bind(variant.map(SleepVariant::as_str))
        .bind(asked_at)
        .execute(pool)
        .await
        .unwrap();
    }

    /// 0112: `variant` is `unprotected` or `angry`, and on `sleep_together`
    /// alone.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_variant_is_one_of_two_and_only_on_sleep_together(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        for (kind, variant, fits) in [
            ("sleep_together", "unprotected", true),
            ("sleep_together", "angry", true),
            ("sleep_together", "gentle", false),
            ("propose", "angry", false),
        ] {
            let put = sqlx::query(
                "INSERT INTO engine.life_choices (session_id, kind, status, variant, asked_at) \
                 VALUES ($1, $2, 'declined', $3, now())",
            )
            .bind(session)
            .bind(kind)
            .bind(variant)
            .execute(&pool)
            .await;
            assert_eq!(put.is_ok(), fits, "{kind} {variant}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_ask_as_stores_the_variant(pool: PgPool) {
        let repo = LifeChoiceRepo { pool: &pool };
        for variant in [
            None,
            Some(SleepVariant::Unprotected),
            Some(SleepVariant::Angry),
        ] {
            let (_, _, session) = instance_and_session(&pool).await;
            let asked = repo
                .insert_ask_as(
                    session,
                    LifeChoiceKind::SleepTogether,
                    variant,
                    None,
                    None,
                    &ask_message("来吗"),
                )
                .await
                .unwrap()
                .expect("asked");
            assert_eq!(asked.sleep_variant(), variant);
        }
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §4: what settles the ordinary ask, what of it is hers alone,
    /// and what settles the `unprotected` one.
    #[sqlx::test(migrations = "./migrations")]
    async fn each_sleep_ask_is_settled_by_its_own(pool: PgPool) {
        let repo = LifeChoiceRepo { pool: &pool };
        let sleep = LifeChoiceKind::SleepTogether;
        let (unprotected, angry) = (Some(SleepVariant::Unprotected), Some(SleepVariant::Angry));
        for (variant, status, ordinary, further) in [
            (None, "accepted", true, false),
            (None, "ignored", true, false),
            (None, "declined", false, false),
            (None, "pending", false, false),
            (unprotected, "accepted", true, true),
            (unprotected, "ignored", true, true),
            (unprotected, "declined", false, false),
            (angry, "accepted", false, false),
            (angry, "ignored", false, false),
        ] {
            let (_, _, session) = instance_and_session(&pool).await;
            seed_sleep(&pool, session, variant, status, Utc::now()).await;
            let case = format!("{variant:?} {status}");
            assert_eq!(
                repo.settled(session, sleep).await.unwrap(),
                ordinary,
                "{case}"
            );
            assert_eq!(
                repo.settled_by_her_ask(session, sleep).await.unwrap(),
                ordinary,
                "{case}"
            );
            assert_eq!(
                repo.unprotected_settled(session).await.unwrap(),
                further,
                "{case}"
            );
        }

        // The user's own, in the session and in a date's sub-session of it.
        for (action, ordinary, further) in [
            (
                json!({"type": "sex_together", "protection": true, "response": "accept"}),
                true,
                false,
            ),
            (
                json!({"type": "sex_together", "response": "accept"}),
                true,
                false,
            ),
            (
                json!({"type": "sex_together", "protection": false, "response": "accept"}),
                true,
                true,
            ),
            (
                json!({"type": "sex_together", "protection": false, "response": "refuse"}),
                false,
                false,
            ),
        ] {
            for on_a_date in [false, true] {
                let (owner, instance, session) = instance_and_session(&pool).await;
                let at = if on_a_date {
                    let sub = ChatRepo { pool: &pool }
                        .create_session(owner, instance)
                        .await
                        .unwrap()
                        .id;
                    sqlx::query(
                        "INSERT INTO engine.activities \
                             (session_id, sub_session_id, duration, place, content) \
                         VALUES ($1, $2, 'short', '海边', '看海')",
                    )
                    .bind(session)
                    .bind(sub)
                    .execute(&pool)
                    .await
                    .unwrap();
                    sub
                } else {
                    session
                };
                seed_user_action(&pool, at, action.clone()).await;
                let case = format!("{action} on a date: {on_a_date}");
                assert_eq!(
                    repo.settled(session, sleep).await.unwrap(),
                    ordinary,
                    "{case}"
                );
                assert!(
                    !repo.settled_by_her_ask(session, sleep).await.unwrap(),
                    "{case}"
                );
                assert_eq!(
                    repo.unprotected_settled(session).await.unwrap(),
                    further,
                    "{case}"
                );
            }
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ordinary_sleep_accepted_reads_every_session_and_no_variant(pool: PgPool) {
        let repo = LifeChoiceRepo { pool: &pool };
        for (variant, status, want) in [
            (None, "accepted", true),
            (None, "ignored", false),
            (None, "declined", false),
            (Some(SleepVariant::Unprotected), "accepted", false),
            (Some(SleepVariant::Angry), "accepted", false),
        ] {
            let (owner, instance, _) = instance_and_session(&pool).await;
            let (_, stranger, _) = instance_and_session(&pool).await;
            let sibling = ChatRepo { pool: &pool }
                .create_session(owner, instance)
                .await
                .unwrap()
                .id;
            seed_sleep(&pool, sibling, variant, status, Utc::now()).await;
            assert_eq!(
                repo.ordinary_sleep_accepted(instance).await.unwrap(),
                want,
                "{variant:?} {status}"
            );
            assert!(!repo.ordinary_sleep_accepted(stranger).await.unwrap());
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn angry_asked_since_counts_any_answer_in_any_session(pool: PgPool) {
        let repo = LifeChoiceRepo { pool: &pool };
        let since: DateTime<Utc> = "2026-12-20T12:00:00Z".parse().unwrap();
        let earlier = since - Duration::seconds(1);
        let angry = Some(SleepVariant::Angry);
        for (variant, status, asked_at, want) in [
            (angry, "declined", since, true),
            (angry, "ignored", since, true),
            (angry, "accepted", since, true),
            (angry, "pending", since, true),
            (angry, "accepted", earlier, false),
            (Some(SleepVariant::Unprotected), "accepted", since, false),
            (None, "accepted", since, false),
        ] {
            let (owner, instance, _) = instance_and_session(&pool).await;
            let sibling = ChatRepo { pool: &pool }
                .create_session(owner, instance)
                .await
                .unwrap()
                .id;
            seed_sleep(&pool, sibling, variant, status, asked_at).await;
            assert_eq!(
                repo.angry_asked_since(instance, since).await.unwrap(),
                want,
                "{variant:?} {status} {asked_at}"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn by_message_ids_returns_only_the_asked_rows(pool: PgPool) {
        let (owner, instance, s1) = instance_and_session(&pool).await;
        let s2 = ChatRepo { pool: &pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        let repo = LifeChoiceRepo { pool: &pool };
        let m1 = ask_message("one");
        let c1 = repo
            .insert_ask(s1, LifeChoiceKind::AskForSpace, Some(3), None, &m1)
            .await
            .unwrap()
            .unwrap();
        repo.resolve(c1.id, "declined", Utc::now()).await.unwrap();
        let m2 = ask_message("two");
        repo.insert_ask(s2, LifeChoiceKind::AskForSpace, Some(3), None, &m2)
            .await
            .unwrap()
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, status, tier_gap, asked_at) \
             VALUES ($1, 'ask_for_space', 'ignored', 3, now())",
        )
        .bind(s1)
        .execute(&pool)
        .await
        .unwrap();

        let got = repo.by_message_ids(&[m1.id, Uuid::new_v4()]).await.unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].id, c1.id);
        assert_eq!(got[0].message_id, Some(m1.id));
        assert!(repo.by_message_ids(&[]).await.unwrap().is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_ask_writes_message_and_choice_atomically(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let m = ask_message("我想先分开一阵子");
        let choice = LifeChoiceRepo { pool: &pool }
            .insert_ask(session, LifeChoiceKind::AskForSpace, Some(3), None, &m)
            .await
            .unwrap()
            .expect("written");
        assert_eq!(choice.session_id, session);
        assert_eq!(choice.kind, "ask_for_space");
        assert_eq!(choice.status, "pending");
        assert_eq!(choice.tier_gap, Some(3));
        assert_eq!(choice.resolved_at, None);
        assert_eq!(choice.message_id, Some(m.id));
        assert_eq!(choice.event_id, None);

        let (role, action, content, proactive, sent_at): (
            String,
            Option<String>,
            String,
            Option<String>,
            DateTime<Utc>,
        ) = sqlx::query_as(
            "SELECT role, assistant_action_type, content, metadata->>'proactive', sent_at \
               FROM engine.chat_messages WHERE id = $1",
        )
        .bind(m.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (role.as_str(), action.as_deref(), content.as_str()),
            ("assistant", Some("proactive"), "我想先分开一阵子")
        );
        assert_eq!(proactive.as_deref(), Some("life_choice"));
        assert_eq!(choice.asked_at, sent_at, "asked when the message was sent");
        assert_eq!(
            choice.expires_at(),
            sent_at + Duration::hours(24),
            "expiry is derived, not stored"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_second_pending_ask_is_refused(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let first = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(2),
                None,
                &ask_message("第一次"),
            )
            .await
            .unwrap()
            .expect("written");
        let second = ask_message("第二次");
        let anchor = repo.streak_anchor(session).await.unwrap();
        assert!(repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(4),
                anchor,
                &second
            )
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            message_count(&pool, second.id).await,
            0,
            "the refused ask leaves no message"
        );
        assert_eq!(
            repo.pending(session, first.asked_at).await.unwrap(),
            Some(first.clone()),
            "the first is untouched"
        );

        // Once the first has lapsed (still 'pending' in the table), a new ask is allowed.
        sqlx::query(
            "UPDATE engine.life_choices SET asked_at = asked_at - interval '25 hours' \
              WHERE id = $1",
        )
        .bind(first.id)
        .execute(&pool)
        .await
        .unwrap();
        let third = ask_message("过了一天再问");
        let anchor = repo.streak_anchor(session).await.unwrap();
        assert!(repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(4),
                anchor,
                &third
            )
            .await
            .unwrap()
            .is_some());
        // Not so once it was answered, either: a resolved choice does not block.
        let latest = repo
            .pending(session, Utc::now())
            .await
            .unwrap()
            .expect("the new ask");
        repo.resolve(latest.id, "declined", latest.asked_at + Duration::hours(1))
            .await
            .unwrap()
            .expect("resolved");
        let anchor = repo.streak_anchor(session).await.unwrap();
        assert!(repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(2),
                anchor,
                &ask_message("再问")
            )
            .await
            .unwrap()
            .is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn resolve_wins_once_and_respects_expiry(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        let at = choice.asked_at + Duration::hours(2);
        let won = repo
            .resolve(choice.id, "accepted", at)
            .await
            .unwrap()
            .expect("first resolve wins");
        assert_eq!(
            (won.status.as_str(), won.resolved_at),
            ("accepted", Some(at))
        );
        assert!(
            repo.resolve(choice.id, "declined", at)
                .await
                .unwrap()
                .is_none(),
            "the loser of the race gets nothing"
        );
        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.life_choices WHERE id = $1")
                .bind(choice.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "accepted");

        // A choice that lapsed cannot be resolved, whatever its status says.
        sqlx::query("DELETE FROM engine.life_choices WHERE id = $1")
            .bind(choice.id)
            .execute(&pool)
            .await
            .unwrap();
        let lapsing = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("再想想"),
            )
            .await
            .unwrap()
            .expect("written");
        let expiry = lapsing.expires_at();
        let micro = Duration::microseconds(1);
        assert!(repo
            .resolve(lapsing.id, "accepted", expiry + micro)
            .await
            .unwrap()
            .is_none());
        assert!(
            repo.resolve(lapsing.id, "accepted", expiry)
                .await
                .unwrap()
                .is_none(),
            "expires_at itself is already too late"
        );
        assert!(repo
            .resolve(lapsing.id, "ignored", expiry - micro)
            .await
            .unwrap()
            .is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn pending_hides_an_expired_choice(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(2),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        let expiry = choice.expires_at();
        let micro = Duration::microseconds(1);
        assert_eq!(
            repo.pending(session, choice.asked_at).await.unwrap(),
            Some(choice.clone())
        );
        assert!(choice.is_pending(expiry - micro));
        assert!(!choice.is_pending(expiry));
        assert_eq!(
            repo.pending(session, expiry - micro).await.unwrap(),
            Some(choice.clone())
        );
        assert_eq!(repo.pending(session, expiry).await.unwrap(), None);
        assert_eq!(repo.pending(session, expiry + micro).await.unwrap(), None);

        // Answered: no longer pending, though inside the window.
        let answered = repo
            .resolve(choice.id, "declined", choice.asked_at + Duration::hours(1))
            .await
            .unwrap()
            .expect("resolved");
        assert!(!answered.is_pending(choice.asked_at + Duration::hours(2)));
        assert_eq!(
            repo.pending(session, choice.asked_at + Duration::hours(2))
                .await
                .unwrap(),
            None
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn pending_for_instance_sees_a_sibling_session(pool: PgPool) {
        let (owner, instance, asked_in) = instance_and_session(&pool).await;
        let sibling = ChatRepo { pool: &pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        let (_, other_instance, _) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let choice = repo
            .insert_ask(
                asked_in,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        let inside = choice.asked_at + Duration::hours(1);
        assert!(repo.pending_for_instance(instance, inside).await.unwrap());
        assert_eq!(repo.pending(sibling, inside).await.unwrap(), None);
        assert!(!repo
            .pending_for_instance(other_instance, inside)
            .await
            .unwrap());
        assert!(!repo
            .pending_for_instance(instance, choice.expires_at())
            .await
            .unwrap());
        repo.resolve(choice.id, "ignored", inside)
            .await
            .unwrap()
            .expect("resolved");
        assert!(!repo.pending_for_instance(instance, inside).await.unwrap());
    }

    /// She has one life: two asks racing from sibling sessions (two detached
    /// post-process tasks, each past its own pre-generation check) land one.
    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_asks_from_sibling_sessions_land_one(pool: PgPool) {
        let (owner, instance, first) = instance_and_session(&pool).await;
        let second = ChatRepo { pool: &pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        let (m1, m2) = (ask_message("想先分开"), ask_message("我想静一静"));
        let ask = |session, message: ProactiveInsert| {
            let pool = pool.clone();
            async move {
                LifeChoiceRepo { pool: &pool }
                    .insert_ask(
                        session,
                        LifeChoiceKind::AskForSpace,
                        Some(3),
                        None,
                        &message,
                    )
                    .await
                    .unwrap()
            }
        };
        let (a, b) = tokio::join!(ask(first, m1.clone()), ask(second, m2.clone()));
        assert_eq!(
            [a.is_some(), b.is_some()].iter().filter(|w| **w).count(),
            1,
            "exactly one ask lands"
        );
        let (winner, loser) = if a.is_some() { (&m1, &m2) } else { (&m2, &m1) };
        assert_eq!(message_count(&pool, winner.id).await, 1);
        assert_eq!(
            message_count(&pool, loser.id).await,
            0,
            "the loser leaves no message"
        );
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.life_choices")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1);
    }

    /// An ask in flight (written, not committed) is invisible to another
    /// ask's check. The second one waits for the instance's lock instead,
    /// then reads the committed ask and lands nothing.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_ask_waits_for_an_ask_in_flight_and_then_yields_to_it(pool: PgPool) {
        let (owner, instance, first) = instance_and_session(&pool).await;
        let second = ChatRepo { pool: &pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        let landing_message = ask_message("想先分开");
        let mut landing = pool.begin().await.unwrap();
        lock_instance(&mut landing, instance).await.unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (id, session_id, role, content, assistant_action_type) \
             VALUES ($1, $2, 'assistant', $3, 'proactive')",
        )
        .bind(landing_message.id)
        .bind(first)
        .bind(&landing_message.content)
        .execute(&mut *landing)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.life_choices (session_id, kind, tier_gap, asked_at, message_id) \
             VALUES ($1, 'ask_for_space', 3, now(), $2)",
        )
        .bind(first)
        .bind(landing_message.id)
        .execute(&mut *landing)
        .await
        .unwrap();

        let waiting_message = ask_message("我想静一静");
        let waiting = tokio::spawn({
            let (pool, message) = (pool.clone(), waiting_message.clone());
            async move {
                LifeChoiceRepo { pool: &pool }
                    .insert_ask(second, LifeChoiceKind::AskForSpace, Some(3), None, &message)
                    .await
                    .unwrap()
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!waiting.is_finished(), "the second ask waits for the lock");
        landing.commit().await.unwrap();

        assert!(
            waiting.await.unwrap().is_none(),
            "and then sees the first one pending"
        );
        assert_eq!(message_count(&pool, landing_message.id).await, 1);
        assert_eq!(message_count(&pool, waiting_message.id).await, 0);
    }

    /// The streak was judged on an anchor the trigger read before generation
    /// ran. An ask that landed and was answered meanwhile moved it: the stale
    /// write is refused, the current one lands.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_ask_on_a_stale_streak_anchor_is_refused(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let seen = repo.streak_anchor(session).await.unwrap();
        assert_eq!(seen, None, "never asked when the trigger read it");

        // Meanwhile another ask landed and was answered.
        let earlier = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                seen,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        repo.resolve(
            earlier.id,
            "declined",
            earlier.asked_at + Duration::hours(1),
        )
        .await
        .unwrap()
        .expect("resolved");
        let moved = repo.streak_anchor(session).await.unwrap();
        assert_ne!(moved, seen);

        let stale = ask_message("又想分开");
        assert!(repo
            .insert_ask(session, LifeChoiceKind::AskForSpace, Some(3), seen, &stale)
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            message_count(&pool, stale.id).await,
            0,
            "the stale ask leaves no message"
        );
        assert!(repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                moved,
                &ask_message("又想分开")
            )
            .await
            .unwrap()
            .is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_event_records_the_separation_the_choice_wrote(pool: PgPool) {
        use crate::events::{EventRepo, NewEvent};
        use eros_engine_core::events::EventKind;

        let (_, instance, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        let started = choice.asked_at + Duration::hours(1);
        let event = EventRepo { pool: &pool }
            .insert_preempting(&NewEvent {
                instance_id: instance,
                session_id: session,
                event_key: "taking_space",
                kind: EventKind::TakingSpace,
                started_at: started,
                ends_at: started + Duration::hours(18),
            })
            .await
            .unwrap();
        repo.set_event(choice.id, event.id).await.unwrap();
        let event_id: Option<Uuid> =
            sqlx::query_scalar("SELECT event_id FROM engine.life_choices WHERE id = $1")
                .bind(choice.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(event_id, Some(event.id));

        // Deleting the event or the message keeps the choice: the thread outlives both.
        sqlx::query("DELETE FROM engine.persona_events WHERE id = $1")
            .bind(event.id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(choice.message_id)
            .execute(&pool)
            .await
            .unwrap();
        let (message_id, event_id): (Option<Uuid>, Option<Uuid>) =
            sqlx::query_as("SELECT message_id, event_id FROM engine.life_choices WHERE id = $1")
                .bind(choice.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((message_id, event_id), (None, None));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn streak_anchor_is_the_latest_of_the_ask_its_answer_and_the_separation_end(
        pool: PgPool,
    ) {
        use crate::events::{EventRepo, NewEvent};
        use eros_engine_core::events::EventKind;

        let (owner, instance, session) = instance_and_session(&pool).await;
        let sibling = ChatRepo { pool: &pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        let repo = LifeChoiceRepo { pool: &pool };
        assert_eq!(
            repo.streak_anchor(session).await.unwrap(),
            None,
            "never asked"
        );

        // Asked and waiting: the ask itself.
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        assert_eq!(
            repo.streak_anchor(session).await.unwrap(),
            Some(choice.asked_at)
        );

        // Answered: the answer, not the ask.
        let answered_at = choice.asked_at + Duration::hours(1);
        repo.resolve(choice.id, "accepted", answered_at)
            .await
            .unwrap()
            .expect("resolved");
        assert_eq!(
            repo.streak_anchor(session).await.unwrap(),
            Some(answered_at)
        );

        // Accepted with a separation: where the separation ends.
        let ends_at = answered_at + Duration::hours(18);
        let event = EventRepo { pool: &pool }
            .insert_preempting(&NewEvent {
                instance_id: instance,
                session_id: session,
                event_key: "taking_space",
                kind: EventKind::TakingSpace,
                started_at: answered_at,
                ends_at,
            })
            .await
            .unwrap();
        repo.set_event(choice.id, event.id).await.unwrap();
        assert_eq!(repo.streak_anchor(session).await.unwrap(), Some(ends_at));

        // The separation row gone: back to the answer.
        sqlx::query("DELETE FROM engine.persona_events WHERE id = $1")
            .bind(event.id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            repo.streak_anchor(session).await.unwrap(),
            Some(answered_at)
        );

        // The newest choice speaks, and a sibling session's episode has no say.
        let anchor = repo.streak_anchor(session).await.unwrap();
        let later = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(2),
                anchor,
                &ask_message("又来了"),
            )
            .await
            .unwrap()
            .expect("written");
        assert_eq!(
            repo.streak_anchor(session).await.unwrap(),
            Some(later.asked_at)
        );
        assert_eq!(repo.streak_anchor(sibling).await.unwrap(), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_streak_anchor_moves_with_a_relationship_event(pool: PgPool) {
        use crate::affinity::AffinityRepo;

        let (owner, instance, session) = instance_and_session(&pool).await;
        let affinity = AffinityRepo { pool: &pool };
        affinity
            .load_or_create(session, owner, instance)
            .await
            .unwrap();
        let repo = LifeChoiceRepo { pool: &pool };
        let newest_relationship_event = || async {
            sqlx::query_scalar::<_, DateTime<Utc>>(
                "SELECT max(e.created_at) FROM engine.companion_affinity_events e \
                   JOIN engine.companion_affinity a ON a.id = e.affinity_id \
                  WHERE a.session_id = $1 AND e.event_type = 'relationship'",
            )
            .bind(session)
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        assert_eq!(
            repo.streak_anchor(session).await.unwrap(),
            None,
            "no choice and no event"
        );

        // A cold war starting is an event, and the anchor follows it.
        assert!(affinity
            .set_cold_war(session, true, Utc::now())
            .await
            .unwrap());
        let entered = newest_relationship_event().await;
        assert_eq!(repo.streak_anchor(session).await.unwrap(), Some(entered));

        // A choice asked after it takes the anchor over; the ask is written
        // against the anchor the trigger saw.
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                Some(entered),
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        assert_eq!(
            repo.streak_anchor(session).await.unwrap(),
            Some(choice.asked_at)
        );

        // A relationship event after the choice moves it again.
        assert!(affinity
            .set_cold_war(session, false, Utc::now())
            .await
            .unwrap());
        let ended = newest_relationship_event().await;
        assert!(ended > choice.asked_at);
        assert_eq!(repo.streak_anchor(session).await.unwrap(), Some(ended));

        // A sibling session of the instance has its own.
        let sibling = ChatRepo { pool: &pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id;
        assert_eq!(repo.streak_anchor(sibling).await.unwrap(), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn answered_since_counts_every_answer(pool: PgPool) {
        let repo = LifeChoiceRepo { pool: &pool };
        let since = Utc::now() - Duration::hours(2);
        // One choice in a session of its own; `resolved_at` is None for a
        // pending one.
        let seed = |kind: LifeChoiceKind, status: &'static str, resolved: Option<Duration>| {
            let pool = &pool;
            async move {
                let (_, _, session) = instance_and_session(pool).await;
                sqlx::query(
                    "INSERT INTO engine.life_choices \
                       (session_id, kind, status, tier_gap, asked_at, resolved_at) \
                     VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(session)
                .bind(kind.as_str())
                .bind(status)
                .bind((kind == LifeChoiceKind::AskForSpace).then_some(3_i16))
                .bind(since - Duration::hours(3))
                .bind(resolved.map(|d| since + d))
                .execute(pool)
                .await
                .unwrap();
                session
            }
        };
        let hour = Duration::hours(1);

        for status in ["accepted", "declined", "ignored"] {
            let session = seed(LifeChoiceKind::Propose, status, Some(hour)).await;
            assert!(
                repo.answered_since(session, LifeChoiceKind::Propose, since)
                    .await
                    .unwrap(),
                "{status} after since"
            );
        }

        let before = seed(LifeChoiceKind::Propose, "declined", Some(-hour)).await;
        assert!(!repo
            .answered_since(before, LifeChoiceKind::Propose, since)
            .await
            .unwrap());
        let at_since = seed(LifeChoiceKind::Propose, "declined", Some(Duration::zero())).await;
        assert!(
            !repo
                .answered_since(at_since, LifeChoiceKind::Propose, since)
                .await
                .unwrap(),
            "since is exclusive"
        );
        let pending = seed(LifeChoiceKind::Propose, "pending", None).await;
        assert!(!repo
            .answered_since(pending, LifeChoiceKind::Propose, since)
            .await
            .unwrap());
        let other_kind = seed(LifeChoiceKind::TravelTogether, "declined", Some(hour)).await;
        assert!(!repo
            .answered_since(other_kind, LifeChoiceKind::Propose, since)
            .await
            .unwrap());
        assert!(repo
            .answered_since(other_kind, LifeChoiceKind::TravelTogether, since)
            .await
            .unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_reads_a_choice_by_id_whatever_its_state(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        assert_eq!(repo.get(Uuid::new_v4()).await.unwrap(), None);
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        assert_eq!(repo.get(choice.id).await.unwrap(), Some(choice.clone()));

        let answered = repo
            .resolve(choice.id, "declined", choice.asked_at + Duration::hours(1))
            .await
            .unwrap()
            .expect("resolved");
        assert_eq!(
            repo.get(choice.id).await.unwrap(),
            Some(answered),
            "an answered choice reads too"
        );
    }

    /// The accept's shape: resolve, the separation, and the link between them
    /// in the caller's one transaction.
    #[sqlx::test(migrations = "./migrations")]
    async fn set_event_in_tx_commits_or_rolls_back_with_the_transaction(pool: PgPool) {
        use crate::events::{EventRepo, NewEvent};
        use eros_engine_core::events::EventKind;

        let (_, instance, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        let at = choice.asked_at + Duration::hours(1);
        let choice_id = choice.id;
        let linked = |commit: bool| {
            let pool = pool.clone();
            async move {
                let mut tx = pool.begin().await.unwrap();
                let event = EventRepo::insert_preempting_in_tx(
                    &mut tx,
                    &NewEvent {
                        instance_id: instance,
                        session_id: session,
                        event_key: "taking_space",
                        kind: EventKind::TakingSpace,
                        started_at: at,
                        ends_at: at + Duration::hours(18),
                    },
                )
                .await
                .unwrap();
                LifeChoiceRepo::set_event_in_tx(&mut tx, choice_id, event.id)
                    .await
                    .unwrap();
                if commit {
                    tx.commit().await.unwrap();
                }
                event.id
            }
        };
        let event_id = |pool: PgPool| async move {
            sqlx::query_scalar::<_, Option<Uuid>>(
                "SELECT event_id FROM engine.life_choices WHERE id = $1",
            )
            .bind(choice_id)
            .fetch_one(&pool)
            .await
            .unwrap()
        };

        linked(false).await;
        assert_eq!(event_id(pool.clone()).await, None, "dropped: no link");
        let written = linked(true).await;
        assert_eq!(event_id(pool.clone()).await, Some(written));
    }

    /// A resolve paired with an event in the caller's one transaction, as the
    /// answer route pairs an accept with the event it places: resolve first,
    /// the event second. `None` when the resolve lost; the transaction is
    /// dropped uncommitted then, as on any error.
    async fn convert_in_tx(
        pool: &PgPool,
        choice: &LifeChoiceRecord,
        instance: Uuid,
        started_at: DateTime<Utc>,
        commit: bool,
    ) -> Result<Option<crate::events::EventRecord>, sqlx::Error> {
        use crate::events::{EventRepo, NewEvent};
        use eros_engine_core::events::EventKind;

        let mut tx = pool.begin().await?;
        let Some(resolved) =
            LifeChoiceRepo::resolve_in_tx(&mut tx, choice.id, "ignored", started_at).await?
        else {
            return Ok(None);
        };
        let key = format!("life_choice:{}:fell_out", resolved.id);
        let event = EventRepo::insert_preempting_in_tx(
            &mut tx,
            &NewEvent {
                instance_id: instance,
                session_id: resolved.session_id,
                event_key: &key,
                kind: EventKind::FellOut,
                started_at,
                ends_at: started_at + Duration::hours(1),
            },
        )
        .await?;
        if commit {
            tx.commit().await?;
        }
        Ok(Some(event))
    }

    async fn status_of(pool: &PgPool, choice: Uuid) -> (String, Option<DateTime<Utc>>) {
        sqlx::query_as("SELECT status, resolved_at FROM engine.life_choices WHERE id = $1")
            .bind(choice)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn event_kinds(pool: &PgPool, instance: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT kind FROM engine.persona_events WHERE instance_id = $1 ORDER BY started_at",
        )
        .bind(instance)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_resolution_and_the_event_commit_in_one_transaction(pool: PgPool) {
        use crate::events::{EventRepo, NewEvent};
        use eros_engine_core::events::EventKind;

        let (_, instance, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        // An incident under way when the conversion lands.
        let at = choice.asked_at + Duration::hours(2);
        let running = EventRepo { pool: &pool }
            .insert_preempting(&NewEvent {
                instance_id: instance,
                session_id: session,
                event_key: "running",
                kind: EventKind::WantQuarrel,
                started_at: at - Duration::minutes(20),
                ends_at: at + Duration::minutes(40),
            })
            .await
            .unwrap();

        let event = convert_in_tx(&pool, &choice, instance, at, true)
            .await
            .unwrap()
            .expect("the resolve won");
        assert_eq!(
            (
                event.kind,
                event.started_at,
                event.ends_at,
                event.message_id
            ),
            (EventKind::FellOut, at, at + Duration::hours(1), None)
        );
        assert_eq!(
            status_of(&pool, choice.id).await,
            ("ignored".into(), Some(at))
        );
        let capped: DateTime<Utc> =
            sqlx::query_scalar("SELECT ends_at FROM engine.persona_events WHERE id = $1")
                .bind(running.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(capped, at, "the incident ends where the falling-out starts");
        assert_eq!(
            event_kinds(&pool, instance).await,
            ["want_quarrel", "fell_out"]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_conversion_that_does_not_commit_leaves_no_trace(pool: PgPool) {
        use crate::events::{EventRepo, NewEvent};
        use eros_engine_core::events::EventKind;

        let (_, instance, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        let at = choice.asked_at + Duration::hours(2);
        let ends = at + Duration::minutes(40);
        let running = EventRepo { pool: &pool }
            .insert_preempting(&NewEvent {
                instance_id: instance,
                session_id: session,
                event_key: "running",
                kind: EventKind::WantQuarrel,
                started_at: at - Duration::minutes(20),
                ends_at: ends,
            })
            .await
            .unwrap();

        // Both statements ran and the transaction was dropped: all or nothing.
        let written = convert_in_tx(&pool, &choice, instance, at, false)
            .await
            .unwrap();
        assert!(written.is_some(), "the statements themselves succeeded");
        assert_eq!(status_of(&pool, choice.id).await, ("pending".into(), None));
        assert_eq!(event_kinds(&pool, instance).await, ["want_quarrel"]);
        let still: DateTime<Utc> =
            sqlx::query_scalar("SELECT ends_at FROM engine.persona_events WHERE id = $1")
                .bind(running.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(still, ends, "the cap is undone with it");
        assert!(repo.pending(session, at).await.unwrap().is_some());

        // The same transaction run to the end after a failure part-way: a
        // repeated key makes the event insert error, and the resolve goes with it.
        convert_in_tx(&pool, &choice, instance, at, true)
            .await
            .unwrap()
            .expect("written");
        sqlx::query("UPDATE engine.life_choices SET status = 'pending', resolved_at = NULL")
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            convert_in_tx(&pool, &choice, instance, at + Duration::minutes(1), true)
                .await
                .is_err(),
            "the key is taken"
        );
        assert_eq!(
            status_of(&pool, choice.id).await,
            ("pending".into(), None),
            "the failed event insert undid the resolve"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_resolve_that_loses_in_a_transaction_returns_none(pool: PgPool) {
        let (_, instance, session) = instance_and_session(&pool).await;
        let repo = LifeChoiceRepo { pool: &pool };
        let choice = repo
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        let at = choice.asked_at + Duration::hours(2);

        // The endpoint answered first.
        repo.resolve(choice.id, "declined", at - Duration::minutes(1))
            .await
            .unwrap()
            .expect("resolved");
        assert!(convert_in_tx(&pool, &choice, instance, at, true)
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            status_of(&pool, choice.id).await,
            ("declined".into(), Some(at - Duration::minutes(1)))
        );
        assert!(event_kinds(&pool, instance).await.is_empty());

        // A choice that lapsed cannot be resolved either; it stays pending.
        let lapsing = {
            sqlx::query("DELETE FROM engine.life_choices WHERE id = $1")
                .bind(choice.id)
                .execute(&pool)
                .await
                .unwrap();
            repo.insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("再想想"),
            )
            .await
            .unwrap()
            .expect("written")
        };
        assert!(
            convert_in_tx(&pool, &lapsing, instance, lapsing.expires_at(), true)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(status_of(&pool, lapsing.id).await, ("pending".into(), None));
        assert!(event_kinds(&pool, instance).await.is_empty());
    }

    /// Two transactions racing for one choice: the second waits on the first's
    /// row lock and, once it commits, finds the choice answered.
    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_resolves_in_transactions_first_writer_wins(pool: PgPool) {
        let (_, _, session) = instance_and_session(&pool).await;
        let choice = LifeChoiceRepo { pool: &pool }
            .insert_ask(
                session,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &ask_message("想先分开"),
            )
            .await
            .unwrap()
            .expect("written");
        let at = choice.asked_at + Duration::hours(2);

        let mut first = pool.begin().await.unwrap();
        LifeChoiceRepo::resolve_in_tx(&mut first, choice.id, "declined", at)
            .await
            .unwrap()
            .expect("the first wins");
        let second = tokio::spawn({
            let pool = pool.clone();
            async move {
                let mut tx = pool.begin().await.unwrap();
                let lost = LifeChoiceRepo::resolve_in_tx(&mut tx, choice.id, "ignored", at)
                    .await
                    .unwrap();
                tx.commit().await.unwrap();
                lost
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(!second.is_finished(), "the second waits for the first");
        first.commit().await.unwrap();
        assert!(
            second.await.unwrap().is_none(),
            "and then finds it answered"
        );
        assert_eq!(
            status_of(&pool, choice.id).await,
            ("declined".into(), Some(at))
        );
    }
}
