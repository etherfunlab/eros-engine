// SPDX-License-Identifier: AGPL-3.0-only
//! Life events, one row each in `engine.persona_events` (spec
//! 2026-10-15-life-events-v2-design.md §6).

use chrono::{DateTime, Utc};
use eros_engine_core::cycle::{self, CycleRows};
use eros_engine_core::events::{self, EventKind, Health, PastEvent, Slot};
use sqlx::PgPool;
use uuid::Uuid;

use crate::chat::{ChatMessage, ProactiveInsert};
use crate::life_choices::pending_for_instance_on;

/// One event. `session_id` is where it was drawn and told, `message_id` the
/// message that told it; either is `None` once its row is gone, and
/// `message_id` is `None` for an event that is never told. On a together
/// kind a user's action placed, `message_id` is the user's message that
/// asked ([`points_at_the_user`]): the text of a `custom_together`, the act of
/// a `having_sex_together`, a dance's style and the user's `fkk` are read
/// from it, and a wet together event's pictures read the last picture before
/// it (spec 2026-12-01-ask-wear-design.md §10; spec 2026-12-05-fkk-and-thrill-
/// moves-design.md §5.3).
#[derive(Debug, Clone, PartialEq)]
pub struct EventRecord {
    pub id: Uuid,
    pub kind: EventKind,
    pub session_id: Option<Uuid>,
    pub started_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub message_id: Option<Uuid>,
    /// The user's words of a `custom_together`, or the words of a dance's
    /// style, read from that message's `metadata.action` by [`EventRepo::current`] and
    /// [`EventRepo::by_key`]; `None` once the message is gone, for every
    /// other kind, and from every other read.
    pub text: Option<String>,
    /// The user's `fkk` on the message `message_id` names, while that
    /// message's action is the one that places this row's kind, read by
    /// [`EventRepo::current`] and [`EventRepo::by_key`] with `text`; `false`
    /// once the message is gone, for a row no user's action placed, and from
    /// every other read.
    pub fkk: bool,
}

impl EventRecord {
    pub fn past(&self) -> PastEvent {
        PastEvent {
            kind: self.kind,
            started_at: self.started_at,
            ends_at: self.ends_at,
        }
    }
}

/// Her period or a late-period scare under way (spec 2026-11-24-period-cycle-
/// design.md §7). A derived period has no row, so no `message_id`.
#[derive(Debug, Clone, PartialEq)]
pub struct CycleEvent {
    pub kind: EventKind,
    pub started_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub message_id: Option<Uuid>,
}

/// The events under way at a moment, and that moment: one per slot.
#[derive(Debug, Clone, PartialEq)]
pub struct CurrentEvents {
    pub foreground: Option<EventRecord>,
    /// The together event whose cooldown is running (spec 2026-12-28-together-
    /// events-as-a-cooldown-design.md §5): what the pair started doing in the
    /// last half hour, or longer ago for a row written when these kinds lasted
    /// hours. No foreground is drawn while it runs; only a vehicle can be under
    /// way beside it.
    pub together: Option<EventRecord>,
    pub background: Option<EventRecord>,
    pub cycle: Option<CycleEvent>,
    /// The rows `cycle` was derived from: for the draw and for
    /// `next_period_start`.
    pub cycle_rows: CycleRows,
    pub at: DateTime<Utc>,
}

impl CurrentEvents {
    /// Nothing under way at `at`.
    pub fn none(at: DateTime<Utc>) -> Self {
        Self {
            foreground: None,
            together: None,
            background: None,
            cycle: None,
            cycle_rows: CycleRows::default(),
            at,
        }
    }

    /// The background that lasts: a row of a background kind (she is away,
    /// ill or apart), not a middle-ground event gone on behind an incident
    /// (spec 2027-01-02-middle-ground-events-and-four-draw-changes-design.md
    /// §5.5).
    pub fn lasting_background(&self) -> Option<&EventRecord> {
        self.background
            .as_ref()
            .filter(|e| e.kind.slot() == Slot::Background)
    }

    /// Whether the foreground goes on behind `starting`, an event that begins
    /// this moment: `starting` is an incident and the foreground is a
    /// middle-ground event with room behind it.
    pub fn gives_way_to(&self, starting: EventKind) -> bool {
        starting.slot().is_incident()
            && self
                .foreground
                .as_ref()
                .is_some_and(|f| f.kind.has_room_behind(self.background.is_some()))
    }

    /// These events with `starting`, an event that begins this moment, laid
    /// over them: a middle-ground foreground with room behind it is the
    /// background to an incident that is starting (spec 2027-01-02-middle-
    /// ground-events-and-four-draw-changes-design.md §5.2). The starting
    /// event itself is the caller's to place in its slot.
    pub fn under(&self, starting: EventKind) -> std::borrow::Cow<'_, CurrentEvents> {
        if !self.gives_way_to(starting) {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut laid = self.clone();
        laid.background = laid.foreground.take();
        std::borrow::Cow::Owned(laid)
    }

    /// Something she is in the middle of: her foreground, else the together
    /// event in its cooldown.
    pub fn incident(&self) -> Option<&EventRecord> {
        self.foreground.as_ref().or(self.together.as_ref())
    }
}

/// The kinds of the slots `Slot::is_incident` names, as the strings a query
/// binds.
fn incident_strs() -> Vec<&'static str> {
    [Slot::Foreground, Slot::Together]
        .into_iter()
        .flat_map(kind_strs)
        .collect()
}

/// The kinds of `slot`, as the strings a query binds.
fn kind_strs(slot: Slot) -> Vec<&'static str> {
    events::kinds_in(slot)
        .into_iter()
        .map(EventKind::as_str)
        .collect()
}

/// An event to write.
pub struct NewEvent<'a> {
    pub instance_id: Uuid,
    pub session_id: Uuid,
    pub event_key: &'a str,
    pub kind: EventKind,
    pub started_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
}

/// What `insert` wrote.
#[derive(Debug, Clone)]
pub struct Inserted {
    pub event: EventRecord,
    pub message: Option<ChatMessage>,
}

/// An event row's columns: id, kind, session_id, started_at, ends_at,
/// message_id.
type EventColumns = (
    Uuid,
    String,
    Option<Uuid>,
    DateTime<Utc>,
    DateTime<Utc>,
    Option<Uuid>,
);

/// The row as an event; `None` for a kind this build does not know.
fn record(
    (id, kind, session_id, started_at, ends_at, message_id): EventColumns,
) -> Option<EventRecord> {
    Some(EventRecord {
        id,
        kind: EventKind::parse(&kind)?,
        session_id,
        started_at,
        ends_at,
        message_id,
        text: None,
        fkk: false,
    })
}

fn lookback_hours() -> i32 {
    events::lookback().num_hours() as i32
}

/// Serialize the writers of one instance's incidents and asks: a
/// transaction-scoped advisory lock keyed on the instance, released with the
/// transaction. Every writer takes it as its first statement; under READ
/// COMMITTED each later statement then sees all that the previous holder
/// committed, so a guard or a recheck reads the real state, not a snapshot
/// that misses a transaction still in flight.
pub(crate) async fn lock_instance(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    instance_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(instance_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub struct EventRepo<'a> {
    pub pool: &'a PgPool,
}

/// How long a together row written beside a guarded event (a vehicle, or a
/// `temp_work` with no room behind it) lasts: an instant, as the table takes
/// no row that ends when it starts.
pub const BESIDE_A_GUARDED_EVENT: chrono::Duration = chrono::Duration::seconds(1);

/// The middle-ground kinds that give way when no background is under way
/// (`EventKind::has_room_behind`), as the strings a query binds.
fn give_way_strs() -> Vec<&'static str> {
    give_way_to(None)
}

/// [`give_way_strs`], or with a background that is starting, those of them
/// it may start over (`events::background_fits_over`).
fn give_way_to(background: Option<EventKind>) -> Vec<&'static str> {
    EventKind::MIDDLE
        .into_iter()
        .filter(|k| k.has_room_behind(false))
        .filter(|k| background.is_none_or(|b| events::background_fits_over(b, *k)))
        .map(EventKind::as_str)
        .collect()
}

/// The kinds guarded in front (`EventKind::guards_front`) whatever is under
/// way, or, with `only_without_room`, only while a background is.
fn guarded_strs(only_without_room: bool) -> Vec<&'static str> {
    EventKind::MIDDLE
        .into_iter()
        .filter(|k| k.guards_front(true) && k.guards_front(false) != only_without_room)
        .map(EventKind::as_str)
        .collect()
}

/// Whether a row of `kind` that a user's action places points at the user's
/// message that asked, not at hers: every kind a together action places
/// does. A `custom_together`'s text, a `sex_together`'s act, a dance's style
/// and the user's `fkk` ride on that message (spec 2026-11-26-more-together-
/// actions-bath-outfit-chemistry-drop-and-custom-together-design.md §8.3;
/// spec 2026-11-27-passion-group-design.md §5.3; spec 2026-11-28-dance-styles-
/// design.md §6; spec 2026-12-05-fkk-and-thrill-moves-design.md §5.3), and a
/// wet together kind is dressed from the picture before it (spec
/// 2026-12-01-ask-wear-design.md §10). Every other row points at no message.
pub fn points_at_the_user(kind: EventKind) -> bool {
    kind.together_group().is_some()
}

/// The action a user row's `metadata.action` holds, when it is one that places
/// `kind`.
fn action_placing(
    mut raw: serde_json::Value,
    kind: EventKind,
) -> Option<eros_engine_core::types::UserAction> {
    // The stored object also holds the decided `response` and `decided_by`,
    // which are not part of the action.
    if let Some(object) = raw.as_object_mut() {
        object.remove("response");
    }
    serde_json::from_value::<eros_engine_core::types::UserAction>(raw)
        .ok()
        .filter(|a| a.together_kind() == Some(kind))
}

impl EventRepo<'_> {
    /// Write an event and, when it has one, the message that tells it, in one
    /// transaction (spec §6.4). Nothing is written — `None` — while the
    /// instance has a foreground or a together event under way at `started_at`,
    /// or, for a background, any event; a `period_scare` under way counts as
    /// neither (spec 2026-11-24-period-cycle-design.md §6). A middle-ground
    /// event with room behind it (`EventKind::has_room_behind`) stops neither
    /// a background nor an incident of another kind, only a second
    /// middle-ground one (spec 2027-01-02-middle-ground-events-and-four-
    /// draw-changes-design.md §5.4). Nor while any
    /// session of the instance waits for an answer to an ask; nor on a repeated
    /// `event_key` in the session. The guards are read under the instance's
    /// lock, so a writer in flight (an accept, a conversion, an ask) is waited
    /// for, not missed. The message's `sent_at` is the event's `started_at`.
    pub async fn insert(
        &self,
        e: &NewEvent<'_>,
        message: Option<&ProactiveInsert>,
    ) -> Result<Option<Inserted>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        lock_instance(&mut tx, e.instance_id).await?;
        if pending_for_instance_on(&mut *tx, e.instance_id, Utc::now()).await? {
            // Dropped uncommitted.
            return Ok(None);
        }
        let written = match message {
            Some(m) => Some(
                sqlx::query_as::<_, ChatMessage>(
                    "INSERT INTO engine.chat_messages \
                       (id, session_id, role, content, generation_id, assistant_action_type, \
                        metadata, llm_attempts, gateway_errors, sent_at) \
                     VALUES ($1, $2, 'assistant', $3, $4, 'proactive', $5, $6, $7, $8) \
                     RETURNING *",
                )
                .bind(m.id)
                .bind(e.session_id)
                .bind(&m.content)
                .bind(&m.generation_id)
                .bind(&m.metadata)
                .bind(&m.llm_attempts)
                .bind(&m.gateway_errors)
                .bind(e.started_at)
                .fetch_one(&mut *tx)
                .await?,
            ),
            None => None,
        };
        let background: Vec<String> = events::background_kinds()
            .into_iter()
            .map(|k| k.as_str().to_string())
            .collect();
        // The kinds whose row under way blocks a write. A row of a kind this
        // build does not know reads as no event (see `record`), so it does not
        // block one either; nor does a `period_scare`, which occupies no
        // foreground (spec 2026-11-24-period-cycle-design.md §6).
        let blocking: Vec<String> = EventKind::ALL
            .into_iter()
            .chain(EventKind::SPECIAL)
            .filter(|&k| k != EventKind::PeriodScare)
            .map(|k| k.as_str().to_string())
            .collect();
        let row: Option<EventColumns> = sqlx::query_as(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at, message_id) \
             SELECT $1, $2, $3, $4, $5, $6, $7 \
             WHERE NOT EXISTS ( \
                 SELECT 1 FROM engine.persona_events p \
                  WHERE p.instance_id = $1 \
                    AND p.started_at > $5 - make_interval(hours => $8) \
                    AND p.ends_at > $5 \
                    AND p.kind = ANY($11) \
                    AND CASE WHEN $9 THEN NOT (p.kind = ANY($12)) \
                             ELSE NOT (p.kind = ANY($10)) \
                                  AND ($13 OR NOT (p.kind = ANY($12)) OR EXISTS ( \
                                      SELECT 1 FROM engine.persona_events b \
                                       WHERE b.instance_id = $1 \
                                         AND b.started_at > $5 - make_interval(hours => $8) \
                                         AND b.ends_at > $5 \
                                         AND b.kind = ANY($14))) \
                        END \
             ) \
             ON CONFLICT (session_id, event_key) DO NOTHING \
             RETURNING id, kind, session_id, started_at, ends_at, message_id",
        )
        .bind(e.instance_id)
        .bind(e.session_id)
        .bind(e.event_key)
        .bind(e.kind.as_str())
        .bind(e.started_at)
        .bind(e.ends_at)
        .bind(written.as_ref().map(|m| m.id))
        .bind(lookback_hours())
        .bind(e.kind.is_background())
        .bind(&background)
        .bind(&blocking)
        // A background starts over a middle-ground event only when it would
        // not have ruled it out; the draw's own filter can have read the
        // table before her work was written.
        .bind(give_way_to(e.kind.is_background().then_some(e.kind)))
        .bind(e.kind.is_middle())
        .bind(kind_strs(Slot::Background))
        .fetch_optional(&mut *tx)
        .await?;
        let Some(event) = row.and_then(record) else {
            // Dropped uncommitted: the message goes with it.
            return Ok(None);
        };
        if written.is_some() {
            sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
                .bind(e.session_id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(Some(Inserted {
            event,
            message: written,
        }))
    }

    /// Write an event that displaces what she is doing: every foreground
    /// under way at `started_at` ends there, a background keeps running, and
    /// the event lands whether or not one was. A middle-ground row with room
    /// behind it is not ended: it goes on behind the event. No message, and no draw guard:
    /// the caller has decided. One transaction; a repeated `event_key` in the
    /// session is an error and undoes the cap. See [`Self::insert_preempting_in_tx`].
    pub async fn insert_preempting(&self, e: &NewEvent<'_>) -> Result<EventRecord, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let event = Self::insert_preempting_in_tx(&mut tx, e).await?;
        tx.commit().await?;
        Ok(event)
    }

    /// End every incident of the instance under way at `at` there, a foreground
    /// and a together row alike; a background or a cycle row (spec
    /// 2026-11-24-period-cycle-design.md §7) keeps running. Takes the instance
    /// lock, held to the caller's commit; nothing here commits.
    ///
    /// A middle-ground row with room behind it keeps running, and so does a
    /// `temp_work` with none: nothing that only ends what she is doing ends
    /// her work (spec 2027-01-02-middle-ground-events-and-four-draw-changes-
    /// design.md §5.4).
    pub async fn end_foreground_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        instance_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        Self::end_incidents_in_tx(tx, instance_id, at, true).await
    }

    /// End every incident of the instance under way at `at` there, but a
    /// middle-ground row with room behind it and, with `spare_work`, a
    /// `temp_work` row wherever it sits. Takes the instance lock.
    async fn end_incidents_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        instance_id: Uuid,
        at: DateTime<Utc>,
        spare_work: bool,
    ) -> Result<(), sqlx::Error> {
        lock_instance(tx, instance_id).await?;
        // `started_at < $2`: a row starting at the moment itself is not capped
        // (its `ends_at` would equal its `started_at`, which the table forbids).
        sqlx::query(
            "UPDATE engine.persona_events SET ends_at = $2 \
              WHERE instance_id = $1 AND started_at < $2 AND ends_at > $2 \
                AND kind = ANY($3) \
                AND NOT ($6 AND kind = $7) \
                AND NOT (kind = ANY($4) AND NOT EXISTS ( \
                    SELECT 1 FROM engine.persona_events b \
                     WHERE b.instance_id = $1 AND b.started_at <= $2 AND b.ends_at > $2 \
                       AND b.started_at > $2 - make_interval(hours => $8) \
                       AND b.kind = ANY($5)))",
        )
        .bind(instance_id)
        .bind(at)
        .bind(incident_strs())
        .bind(give_way_strs())
        .bind(kind_strs(Slot::Background))
        .bind(spare_work)
        .bind(EventKind::TempWork.as_str())
        .bind(lookback_hours())
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// [`Self::insert_preempting`] inside the caller's transaction, so the
    /// event commits or rolls back together with whatever else the caller
    /// writes; nothing here commits. An error leaves the transaction unusable:
    /// drop it, and the cap goes with it.
    pub async fn insert_preempting_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        e: &NewEvent<'_>,
    ) -> Result<EventRecord, sqlx::Error> {
        Self::insert_preempting_pointing_in_tx(tx, e, None).await
    }

    /// [`Self::insert_preempting_in_tx`] with the row's `message_id` set to
    /// `message_id`: the message the event is about. At most one row points at
    /// a message (`persona_events_message_uidx`).
    async fn insert_preempting_pointing_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        e: &NewEvent<'_>,
        message_id: Option<Uuid>,
    ) -> Result<EventRecord, sqlx::Error> {
        // The cap and the insert are two statements: no other writer of the
        // instance may land between them. The lock is held to the caller's
        // commit.
        Self::end_incidents_in_tx(tx, e.instance_id, e.started_at, false).await?;
        Self::insert_pointing_in_tx(tx, e, e.ends_at, message_id).await
    }

    /// Insert `e`, ending at `ends_at` and pointing at `message_id`, and
    /// nothing else: no foreground is ended. The caller holds the instance's
    /// lock.
    async fn insert_pointing_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        e: &NewEvent<'_>,
        ends_at: DateTime<Utc>,
        message_id: Option<Uuid>,
    ) -> Result<EventRecord, sqlx::Error> {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at, message_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             RETURNING id",
        )
        .bind(e.instance_id)
        .bind(e.session_id)
        .bind(e.event_key)
        .bind(e.kind.as_str())
        .bind(e.started_at)
        .bind(ends_at)
        .bind(message_id)
        .fetch_one(&mut **tx)
        .await?;
        Ok(EventRecord {
            id,
            kind: e.kind,
            session_id: Some(e.session_id),
            started_at: e.started_at,
            ends_at,
            message_id,
            text: None,
            fkk: false,
        })
    }

    /// [`Self::insert_preempting_in_tx`] for the event an accepted together
    /// action puts her in (spec 2026-11-20-together-actions-state-in-picture-
    /// and-genome-routes-design.md §5), unless `event_key` is already written
    /// in the session, as by an earlier drive of the same turn, or a date of
    /// the instance has not ended at `started_at`, whose `on_a_date` stays as
    /// it is. Takes the instance's lock first, so a second driver of the turn,
    /// or a date being opened, is waited for and then seen. Nothing here
    /// commits.
    ///
    /// `user_message_id` is the user's message that asked. A row of a kind
    /// [`points_at_the_user`] names points at it (`message_id`), so the
    /// action's text, act, style and `fkk` can be read back from it, and a
    /// wet together row's pictures can read the one before that message (spec
    /// 2026-12-01-ask-wear-design.md §10); a row of any other kind points at
    /// no message. One message places at most one row, so
    /// `persona_events_message_uidx` holds.
    ///
    /// While a guarded event of the instance (`EventKind::guards_front`: a
    /// vehicle, or a `temp_work` with a background under way) is under way at
    /// `started_at` the row never replaces it (spec 2026-12-21-together-
    /// actions-on-a-vehicle-design.md §4; spec 2027-01-02-middle-ground-
    /// events-and-four-draw-changes-design.md §5.4): a `having_sex_together` or a
    /// `custom_together` is written beside it, ending no foreground and
    /// lasting [`BESIDE_A_GUARDED_EVENT`], so she stays on the vehicle while her
    /// history holds the act; a row of any other kind is not written.
    ///
    /// Returns the row this call wrote; `None` when it wrote none.
    pub async fn place_together_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        e: &NewEvent<'_>,
        user_message_id: Uuid,
    ) -> Result<Option<EventRecord>, sqlx::Error> {
        lock_instance(tx, e.instance_id).await?;
        let written: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.persona_events \
                             WHERE session_id = $1 AND event_key = $2)",
        )
        .bind(e.session_id)
        .bind(e.event_key)
        .fetch_one(&mut **tx)
        .await?;
        if written || crate::activity::date_on(&mut **tx, e.instance_id, None, e.started_at).await?
        {
            return Ok(None);
        }
        let message_id = points_at_the_user(e.kind).then_some(user_message_id);
        // A guarded event in front: a vehicle, or a `temp_work` with a
        // background under way.
        let guarded: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.persona_events p \
                             WHERE p.instance_id = $1 AND p.started_at <= $2 AND p.ends_at > $2 \
                               AND (p.kind = ANY($3) OR (p.kind = ANY($4) AND EXISTS ( \
                                   SELECT 1 FROM engine.persona_events b \
                                    WHERE b.instance_id = $1 AND b.started_at <= $2 \
                                      AND b.ends_at > $2 \
                                      AND b.started_at > $2 - make_interval(hours => $6) \
                                      AND b.kind = ANY($5)))))",
        )
        .bind(e.instance_id)
        .bind(e.started_at)
        .bind(guarded_strs(false))
        .bind(guarded_strs(true))
        .bind(kind_strs(Slot::Background))
        .bind(lookback_hours())
        .fetch_one(&mut **tx)
        .await?;
        let row = if !guarded {
            Self::insert_preempting_pointing_in_tx(tx, e, message_id).await?
        } else if matches!(
            e.kind,
            EventKind::HavingSexTogether | EventKind::CustomTogether
        ) {
            Self::insert_pointing_in_tx(tx, e, e.started_at + BESIDE_A_GUARDED_EVENT, message_id)
                .await?
        } else {
            return Ok(None);
        };
        Ok(Some(row))
    }

    /// A chemistry drop caused by the user message `message_id` (spec
    /// 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §6): every event of the instance of a kind in
    /// [`EventKind::ENDS_ON_CHEMISTRY_DROP`] that started before the message
    /// was sent and is under way at `at` ends at `at`; a background or a cycle
    /// row keeps running. A message that is not there ends nothing. Returns
    /// the rows ended.
    ///
    /// Its own transaction, the instance's lock first: never call it while an
    /// affinity row is locked, as every writer takes the instance's lock
    /// before the affinity row's.
    pub async fn end_intimate_after_message(
        &self,
        instance_id: Uuid,
        message_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<u64, sqlx::Error> {
        self.end_intimate(instance_id, Some(message_id), None, at)
            .await
    }

    /// [`Self::end_intimate_after_message`] for a drop caused at `after`
    /// rather than by a message: what started before `after` ends.
    pub async fn end_intimate_after(
        &self,
        instance_id: Uuid,
        after: DateTime<Utc>,
        at: DateTime<Utc>,
    ) -> Result<u64, sqlx::Error> {
        self.end_intimate(instance_id, None, Some(after), at).await
    }

    /// The cause is `after`, else the `sent_at` of `message_id`; neither
    /// (`NULL`) ends nothing.
    async fn end_intimate(
        &self,
        instance_id: Uuid,
        message_id: Option<Uuid>,
        after: Option<DateTime<Utc>>,
        at: DateTime<Utc>,
    ) -> Result<u64, sqlx::Error> {
        let kinds: Vec<&str> = EventKind::ENDS_ON_CHEMISTRY_DROP
            .into_iter()
            .map(EventKind::as_str)
            .collect();
        let mut tx = self.pool.begin().await?;
        lock_instance(&mut tx, instance_id).await?;
        // `started_at < $4`: a row starting at the moment itself is not capped
        // (its `ends_at` would equal its `started_at`, which the table forbids).
        let ended = sqlx::query(
            "UPDATE engine.persona_events SET ends_at = $4 \
              WHERE instance_id = $1 AND kind = ANY($5) \
                AND started_at < COALESCE($3, \
                      (SELECT m.sent_at FROM engine.chat_messages m WHERE m.id = $2)) \
                AND started_at < $4 AND ends_at > $4",
        )
        .bind(instance_id)
        .bind(message_id)
        .bind(after)
        .bind(at)
        .bind(kinds)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(ended)
    }

    /// The event written in this session under `event_key`, with its text and
    /// `fkk`.
    pub async fn by_key(
        &self,
        session_id: Uuid,
        event_key: &str,
    ) -> Result<Option<EventRecord>, sqlx::Error> {
        let row: Option<EventColumns> = sqlx::query_as(
            "SELECT id, kind, session_id, started_at, ends_at, message_id \
               FROM engine.persona_events WHERE session_id = $1 AND event_key = $2",
        )
        .bind(session_id)
        .bind(event_key)
        .fetch_optional(self.pool)
        .await?;
        let mut e = row.and_then(record);
        if let Some(e) = e.as_mut() {
            self.read_action(e).await?;
        }
        Ok(e)
    }

    /// The `metadata.action` of the message `message_id`, if it has one: the
    /// action a passion row reads its act and clothing from (spec
    /// 2026-11-27-passion-group-design.md §5.3).
    pub async fn action_of(
        &self,
        message_id: Uuid,
    ) -> Result<Option<serde_json::Value>, sqlx::Error> {
        Ok(sqlx::query_scalar::<_, Option<serde_json::Value>>(
            "SELECT metadata->'action' FROM engine.chat_messages WHERE id = $1",
        )
        .bind(message_id)
        .fetch_optional(self.pool)
        .await?
        .flatten())
    }

    /// Read the action on the row `message_id` names, once, into `e`, for a
    /// kind [`points_at_the_user`]: `fkk` for any such kind, and `text` for a
    /// `custom_together` or a dance, the user's words (spec 2026-11-26-more-
    /// together-actions-bath-outfit-chemistry-drop-and-custom-together-
    /// design.md §8.3) or the words of the dance's style (spec 2026-11-28-
    /// dance-styles-design.md §6; none for a dance without a style). The
    /// message's action counts only while it places this row's kind: an
    /// action that does not parse, or places another kind (the message was
    /// edited since), is not the one that placed this row, so its words and
    /// its `fkk` are not this event's (spec 2026-12-05-fkk-and-thrill-moves-
    /// design.md §5.2). Reads nothing for any other kind.
    async fn read_action(&self, e: &mut EventRecord) -> Result<(), sqlx::Error> {
        let Some(message_id) = e.message_id.filter(|_| points_at_the_user(e.kind)) else {
            return Ok(());
        };
        let Some(raw) = self.action_of(message_id).await? else {
            return Ok(());
        };
        let kind = e.kind;
        let fkk = eros_engine_core::types::stored_fkk(&raw);
        let action = action_placing(raw, kind);
        e.fkk = fkk && action.is_some();
        if matches!(
            kind,
            EventKind::CustomTogether
                | EventKind::DancingTogether
                | EventKind::NakedDancingTogether
        ) {
            e.text = action.and_then(|a| a.together_text().map(|t| t.into_owned()));
        }
        Ok(())
    }

    /// The instance's events started at or after `since`, across its
    /// sessions, newest first.
    pub async fn recent(
        &self,
        instance_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<Vec<EventRecord>, sqlx::Error> {
        let rows: Vec<EventColumns> = sqlx::query_as(
            "SELECT id, kind, session_id, started_at, ends_at, message_id \
               FROM engine.persona_events \
              WHERE instance_id = $1 AND started_at >= $2 \
              ORDER BY started_at DESC, id DESC",
        )
        .bind(instance_id)
        .bind(since)
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().filter_map(record).collect())
    }

    /// Whether the instance has a together event the user asked for with
    /// `fkk`, under way or ended after `since` (spec 2026-12-27-internet-cafe-
    /// weak-health-two-keys-avoidant-focus-design.md §2). `fkk` counts as
    /// [`EventRecord::fkk`] does, and never on a kind it undresses nobody for
    /// (`EventKind::undressed_by_fkk`).
    pub async fn undressed_since(
        &self,
        instance_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        let rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
            "SELECT e.kind, m.metadata->'action' \
               FROM engine.persona_events e \
               JOIN engine.chat_messages m ON m.id = e.message_id \
              WHERE e.instance_id = $1 AND e.ends_at > $2 \
                AND m.role = 'user' AND m.metadata->'action'->'fkk' = 'true'",
        )
        .bind(instance_id)
        .bind(since)
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().any(|(kind, raw)| {
            EventKind::parse(&kind).is_some_and(|kind| {
                kind.undressed_by_fkk(true, true).is_some() && action_placing(raw, kind).is_some()
            })
        }))
    }

    /// The kinds and start times of the instance's events started after
    /// `after` and no later than `until`, across its sessions, oldest first:
    /// what a fold of her state from `after` to `until` takes in (spec
    /// 2026-12-20-need-system-2-0-design.md §8.3). The last field says that an
    /// ask of hers to bed without protection placed the event, whichever its
    /// variant (spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-
    /// actions-design.md §5.6). A row whose kind this version does not know is
    /// skipped.
    pub async fn started_between(
        &self,
        instance_id: Uuid,
        after: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<(EventKind, DateTime<Utc>, bool)>, sqlx::Error> {
        let rows: Vec<(String, DateTime<Utc>, bool)> = sqlx::query_as(
            "SELECT e.kind, e.started_at, \
                    EXISTS (SELECT 1 FROM engine.life_choices c \
                             WHERE c.event_id = e.id AND c.status = 'accepted' \
                               AND c.variant IS NOT NULL) \
               FROM engine.persona_events e \
              WHERE e.instance_id = $1 AND e.started_at > $2 AND e.started_at <= $3 \
              ORDER BY e.started_at, e.id",
        )
        .bind(instance_id)
        .bind(after)
        .bind(until)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(kind, at, unprotected)| Some((EventKind::parse(&kind)?, at, unprotected)))
            .collect())
    }

    /// Start and end of every incident of the instance (a foreground event or a
    /// together row, across its sessions) that overlaps `from..to`, oldest
    /// first: what keeps her up inside her sleep window (spec 2026-12-20-need-
    /// system-2-0-design.md §11.1).
    pub async fn incidents_between(
        &self,
        instance_id: Uuid,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, DateTime<Utc>)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT started_at, ends_at \
               FROM engine.persona_events \
              WHERE instance_id = $1 AND started_at < $3 AND ends_at > $2 \
                AND kind = ANY($4) \
              ORDER BY started_at, id",
        )
        .bind(instance_id)
        .bind(from)
        .bind(to)
        .bind(incident_strs())
        .fetch_all(self.pool)
        .await
    }

    /// Whether the instance has ever had an event of any of `kinds`, however
    /// long ago: not bounded by `lookback()`.
    pub async fn ever(&self, instance_id: Uuid, kinds: &[EventKind]) -> Result<bool, sqlx::Error> {
        let kinds: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.persona_events \
                             WHERE instance_id = $1 AND kind = ANY($2))",
        )
        .bind(instance_id)
        .bind(kinds)
        .fetch_one(self.pool)
        .await
    }

    /// The events under way at `at_message`'s `sent_at`, or at `now` without
    /// one: the foreground, the together row in its cooldown (spec
    /// 2026-12-28-together-events-as-a-cooldown-design.md §5) and the
    /// background, started at or before that moment and ending after it, and,
    /// for a persona with a period (`period` is `PersonaTraits::cycle_health`),
    /// the cycle state there (spec 2026-11-24-period-cycle-design.md §5, §7).
    /// The cycle reads the newest `period` and the newest `period_scare` row
    /// started by the moment, however old; a row of either kind under way lands
    /// in no other slot. A guarded event under way is the foreground even while
    /// a row written beside it runs its instant, and a middle-ground event with
    /// room behind it reads as the background to what came after it
    /// (`events::arrange`). With `period` `None` the cycle rows
    /// are not read. One statement, and one more for the action of an incident
    /// that points at a user's message (its text and `fkk`).
    pub async fn current(
        &self,
        instance_id: Uuid,
        at_message: Option<Uuid>,
        now: DateTime<Utc>,
        period: Option<Health>,
    ) -> Result<CurrentEvents, sqlx::Error> {
        // The moment, whether the row is a cycle row (rather than one under
        // way), then the event's columns.
        type Row = (
            DateTime<Utc>,
            Option<bool>,
            Option<Uuid>,
            Option<String>,
            Option<Uuid>,
            Option<DateTime<Utc>>,
            Option<DateTime<Utc>>,
            Option<Uuid>,
        );
        // The LEFT JOIN keeps the moment's row when nothing is read. The two
        // cycle kinds are literals so `persona_events_cycle_idx` serves their
        // reads under a generic plan.
        let rows: Vec<Row> = sqlx::query_as(
            "WITH t AS (SELECT COALESCE( \
                     (SELECT a.sent_at FROM engine.chat_messages a WHERE a.id = $2), $3) AS at) \
             SELECT t.at, p.cycle, p.id, p.kind, p.session_id, p.started_at, p.ends_at, \
                    p.message_id \
               FROM t LEFT JOIN LATERAL ( \
                    SELECT false AS cycle, u.id, u.kind, u.session_id, u.started_at, \
                           u.ends_at, u.message_id \
                      FROM engine.persona_events u \
                     WHERE u.instance_id = $1 AND u.started_at <= t.at AND u.ends_at > t.at \
                       AND u.started_at > t.at - make_interval(hours => $4) \
                    UNION ALL \
                    (SELECT true, c.id, c.kind, c.session_id, c.started_at, c.ends_at, \
                            c.message_id \
                       FROM engine.persona_events c \
                      WHERE $5 AND c.instance_id = $1 AND c.kind = 'period' \
                        AND c.started_at <= t.at \
                      ORDER BY c.started_at DESC, c.id DESC LIMIT 1) \
                    UNION ALL \
                    (SELECT true, c.id, c.kind, c.session_id, c.started_at, c.ends_at, \
                            c.message_id \
                       FROM engine.persona_events c \
                      WHERE $5 AND c.instance_id = $1 AND c.kind = 'period_scare' \
                        AND c.started_at <= t.at \
                      ORDER BY c.started_at DESC, c.id DESC LIMIT 1) \
               ) p ON true \
              ORDER BY p.started_at DESC, p.id DESC",
        )
        .bind(instance_id)
        .bind(at_message)
        .bind(now)
        .bind(lookback_hours())
        .bind(period.is_some())
        .fetch_all(self.pool)
        .await?;
        let mut out = CurrentEvents::none(rows.first().map(|r| r.0).unwrap_or(now));
        let (mut anchor, mut scare) = (None, None);
        // The foreground-slot rows under way, newest first.
        let mut in_front: Vec<EventRecord> = Vec::new();
        for (_, cycle_row, id, kind, session_id, started_at, ends_at, message_id) in rows {
            let (Some(id), Some(kind), Some(started_at), Some(ends_at)) =
                (id, kind, started_at, ends_at)
            else {
                continue;
            };
            let Some(e) = record((id, kind, session_id, started_at, ends_at, message_id)) else {
                continue;
            };
            if cycle_row == Some(true) {
                match e.kind {
                    EventKind::Period => anchor = Some(e),
                    EventKind::PeriodScare => scare = Some(e),
                    _ => {}
                }
                continue;
            }
            match e.kind.slot() {
                Slot::Foreground => in_front.push(e),
                Slot::Together if out.together.is_none() => out.together = Some(e),
                Slot::Background if out.background.is_none() => out.background = Some(e),
                Slot::Together | Slot::Background | Slot::Cycle => {}
            }
        }
        // Where the foreground-slot rows sit: a guarded event stays in front
        // of a row written beside it, and a middle-ground event with room
        // behind it is the background to whatever came after it (spec
        // 2027-01-02-middle-ground-events-and-four-draw-changes-design.md
        // §5.2).
        let kinds: Vec<EventKind> = in_front.iter().map(|e| e.kind).collect();
        let grounds = events::arrange(&kinds, out.together.is_some(), out.background.is_some());
        if let Some(behind) = grounds.behind {
            out.background = Some(in_front[behind].clone());
        }
        out.foreground = grounds.front.map(|front| in_front.swap_remove(front));
        for e in [out.foreground.as_mut(), out.together.as_mut()]
            .into_iter()
            .flatten()
        {
            self.read_action(e).await?;
        }
        if let Some(health) = period {
            out.cycle_rows = CycleRows {
                period: anchor.as_ref().map(EventRecord::past),
                scare: scare.as_ref().map(EventRecord::past),
            };
            out.cycle = cycle::state(&out.cycle_rows, health, out.at).map(|s| CycleEvent {
                kind: s.kind,
                started_at: s.started_at,
                ends_at: s.ends_at,
                // The row's when the state is the anchor or the scare.
                message_id: [&anchor, &scare]
                    .into_iter()
                    .flatten()
                    .find(|r| r.kind == s.kind && r.started_at == s.started_at)
                    .and_then(|r| r.message_id),
            });
        }
        Ok(out)
    }

    /// For each of `instance_ids`, the background under way at `at`
    /// (`started_at <= at < ends_at`, within `lookback()`), newest start
    /// first. Instances with none are absent. One query (spec 2026-10-23-
    /// life-events-world-wiring-design.md §4). A `period` row is no
    /// background here (spec 2026-11-24-period-cycle-design.md §7, "Not the
    /// world system").
    pub async fn backgrounds_at(
        &self,
        instance_ids: &[Uuid],
        at: DateTime<Utc>,
    ) -> Result<std::collections::HashMap<Uuid, EventRecord>, sqlx::Error> {
        let background = kind_strs(Slot::Background);
        // instance_id, then the event's columns.
        type Row = (
            Uuid,
            Uuid,
            String,
            Option<Uuid>,
            DateTime<Utc>,
            DateTime<Utc>,
            Option<Uuid>,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT DISTINCT ON (instance_id) \
                        instance_id, id, kind, session_id, started_at, ends_at, message_id \
                   FROM engine.persona_events \
                  WHERE instance_id = ANY($1) AND kind = ANY($2) \
                    AND started_at <= $3 AND ends_at > $3 \
                    AND started_at > $3 - make_interval(hours => $4) \
                  ORDER BY instance_id, started_at DESC, id DESC",
        )
        .bind(instance_ids)
        .bind(&background)
        .bind(at)
        .bind(lookback_hours())
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(
                |(instance_id, id, kind, session_id, started_at, ends_at, message_id)| {
                    record((id, kind, session_id, started_at, ends_at, message_id))
                        .map(|e| (instance_id, e))
                },
            )
            .collect())
    }

    /// The instance's newest event among `offline` that ended by `at`, when
    /// this session holds a user row ghosted inside it and no assistant row
    /// with text written after it ended (spec 2026-10-16-life-events-offline-
    /// and-scares-design.md §4.2). `offline` is what took this persona offline
    /// (`events::offline_kinds`): a stretch of any other kind is not in the
    /// query, so it cannot hide an older one that was.
    pub async fn unexplained_offline(
        &self,
        session_id: Uuid,
        instance_id: Uuid,
        at: DateTime<Utc>,
        offline: &[EventKind],
    ) -> Result<Option<EventRecord>, sqlx::Error> {
        let offline: Vec<&str> = offline.iter().map(|k| k.as_str()).collect();
        let row: Option<EventColumns> = sqlx::query_as(
            "WITH off AS ( \
                 SELECT id, kind, session_id, started_at, ends_at, message_id \
                   FROM engine.persona_events \
                  WHERE instance_id = $2 AND kind = ANY($4) \
                    AND ends_at <= $3 AND started_at > $3 - make_interval(hours => $5) \
                  ORDER BY started_at DESC, id DESC \
                  LIMIT 1 \
             ) \
             SELECT off.id, off.kind, off.session_id, off.started_at, off.ends_at, off.message_id \
               FROM off \
              WHERE EXISTS (SELECT 1 FROM engine.chat_messages m \
                             WHERE m.session_id = $1 AND m.role = 'user' AND m.ghost_decision \
                               AND m.sent_at >= off.started_at AND m.sent_at < off.ends_at) \
                AND NOT EXISTS (SELECT 1 FROM engine.chat_messages m \
                                 WHERE m.session_id = $1 AND m.role = 'assistant' \
                                   AND m.content <> '' \
                                   AND m.sent_at > off.ends_at AND m.sent_at <= $3)",
        )
        .bind(session_id)
        .bind(instance_id)
        .bind(at)
        .bind(&offline)
        .bind(lookback_hours())
        .fetch_optional(self.pool)
        .await?;
        Ok(row.and_then(record))
    }

    /// Whether she just woke beside the user in `session_id` at `at` (spec
    /// 2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-design.md
    /// §7.1): the newest event this session placed among
    /// `EventKind::WAKES_FROM` has ended by `at`, no more than
    /// `tone::WOKE_WITHIN_HOURS` before it, and the session holds no
    /// assistant row with text written after it ended. A row stamped after
    /// `at` is not yet said. An event cut short counts as one that ended.
    pub async fn just_woke(
        &self,
        session_id: Uuid,
        instance_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        let kinds: Vec<&str> = EventKind::WAKES_FROM.iter().map(|k| k.as_str()).collect();
        sqlx::query_scalar(
            "WITH woke AS ( \
                 SELECT ends_at FROM engine.persona_events \
                  WHERE instance_id = $2 AND session_id = $1 AND kind = ANY($4) \
                    AND started_at <= $3 \
                  ORDER BY started_at DESC, id DESC \
                  LIMIT 1 \
             ) \
             SELECT EXISTS ( \
                 SELECT 1 FROM woke \
                  WHERE woke.ends_at <= $3 \
                    AND woke.ends_at >= $3 - make_interval(hours => $5) \
                    AND NOT EXISTS (SELECT 1 FROM engine.chat_messages m \
                                     WHERE m.session_id = $1 AND m.role = 'assistant' \
                                       AND btrim(m.content) <> '' \
                                       AND m.sent_at > woke.ends_at AND m.sent_at <= $3))",
        )
        .bind(session_id)
        .bind(instance_id)
        .bind(at)
        .bind(&kinds)
        .bind(eros_engine_core::tone::WOKE_WITHIN_HOURS as i32)
        .fetch_one(self.pool)
        .await
    }

    /// The separation this session agreed to (spec 2026-10-19-life-events-
    /// shopping-gatherings-and-ask-for-space-design.md §3.5, "The return is
    /// acknowledged either way"): the newest `taking_space` row an accepted
    /// choice of this session points at (`life_choices.event_id`) that ended
    /// by `at`, while the session holds no assistant row with text written
    /// after it ended. The flag says whether a user row ghosted inside it
    /// exists: `true` when they wrote into the silence, `false` when they
    /// honoured it. The standard rule of [`Self::unexplained_offline`] needs
    /// that row; this one does not, so the return is marked either way.
    pub async fn unreturned_separation(
        &self,
        session_id: Uuid,
        instance_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<Option<(EventRecord, bool)>, sqlx::Error> {
        type Row = (
            Uuid,
            String,
            Option<Uuid>,
            DateTime<Utc>,
            DateTime<Utc>,
            Option<Uuid>,
            bool,
        );
        let row: Option<Row> = sqlx::query_as(
            "WITH sep AS ( \
                 SELECT e.id, e.kind, e.session_id, e.started_at, e.ends_at, e.message_id \
                   FROM engine.life_choices c \
                   JOIN engine.persona_events e ON e.id = c.event_id \
                  WHERE c.session_id = $1 AND c.status = 'accepted' \
                    AND e.instance_id = $2 AND e.kind = $4 \
                    AND e.ends_at <= $3 AND e.started_at > $3 - make_interval(hours => $5) \
                  ORDER BY e.started_at DESC, e.id DESC \
                  LIMIT 1 \
             ) \
             SELECT sep.id, sep.kind, sep.session_id, sep.started_at, sep.ends_at, \
                    sep.message_id, \
                    EXISTS (SELECT 1 FROM engine.chat_messages m \
                             WHERE m.session_id = $1 AND m.role = 'user' AND m.ghost_decision \
                               AND m.sent_at >= sep.started_at AND m.sent_at < sep.ends_at) \
               FROM sep \
              WHERE NOT EXISTS (SELECT 1 FROM engine.chat_messages m \
                                 WHERE m.session_id = $1 AND m.role = 'assistant' \
                                   AND m.content <> '' \
                                   AND m.sent_at > sep.ends_at AND m.sent_at <= $3)",
        )
        .bind(session_id)
        .bind(instance_id)
        .bind(at)
        .bind(EventKind::TakingSpace.as_str())
        .bind(lookback_hours())
        .fetch_optional(self.pool)
        .await?;
        Ok(row.and_then(
            |(id, kind, session_id, started_at, ends_at, message_id, wrote)| {
                record((id, kind, session_id, started_at, ends_at, message_id)).map(|e| (e, wrote))
            },
        ))
    }

    /// The false alarm told in this session that ended last by `at`, while
    /// the session holds no assistant row with text written after it ended
    /// (spec 2026-10-16-life-events-offline-and-scares-design.md §5.2). Last
    /// to end, not last to start: a late period lasts days and a
    /// `pregnancy_scare` can start and end inside it (spec
    /// 2026-11-24-period-cycle-design.md §6).
    pub async fn unresolved_scare(
        &self,
        session_id: Uuid,
        instance_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<Option<EventRecord>, sqlx::Error> {
        let scares: Vec<&str> = EventKind::ALL
            .into_iter()
            .filter(|k| k.is_false_alarm())
            .map(EventKind::as_str)
            .collect();
        let row: Option<EventColumns> = sqlx::query_as(
            "WITH scare AS ( \
                 SELECT id, kind, session_id, started_at, ends_at, message_id \
                   FROM engine.persona_events \
                  WHERE instance_id = $2 AND session_id = $1 AND kind = ANY($4) \
                    AND ends_at <= $3 AND started_at > $3 - make_interval(hours => $5) \
                  ORDER BY ends_at DESC, id DESC \
                  LIMIT 1 \
             ) \
             SELECT scare.id, scare.kind, scare.session_id, scare.started_at, scare.ends_at, \
                    scare.message_id \
               FROM scare \
              WHERE NOT EXISTS (SELECT 1 FROM engine.chat_messages m \
                                 WHERE m.session_id = $1 AND m.role = 'assistant' \
                                   AND m.content <> '' \
                                   AND m.sent_at > scare.ends_at AND m.sent_at <= $3)",
        )
        .bind(session_id)
        .bind(instance_id)
        .bind(at)
        .bind(&scares)
        .bind(lookback_hours())
        .fetch_optional(self.pool)
        .await?;
        Ok(row.and_then(record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatRepo;
    use crate::testutil::seed_persona_instance;
    use eros_engine_core::events::EventKind::*;
    use eros_engine_core::events::PersonaTraits;
    use serde_json::json;

    fn t(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    /// The kinds that take a non-female persona offline.
    fn kinds() -> Vec<EventKind> {
        events::offline_kinds(&PersonaTraits::default())
    }

    fn female_kinds() -> Vec<EventKind> {
        events::offline_kinds(&PersonaTraits {
            female: true,
            ..PersonaTraits::default()
        })
    }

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

    async fn another_session(pool: &PgPool, owner: Uuid, instance: Uuid) -> Uuid {
        ChatRepo { pool }
            .create_session(owner, instance)
            .await
            .unwrap()
            .id
    }

    fn ev<'a>(
        instance_id: Uuid,
        session_id: Uuid,
        key: &'a str,
        kind: EventKind,
        from: &str,
        to: &str,
    ) -> NewEvent<'a> {
        NewEvent {
            instance_id,
            session_id,
            event_key: key,
            kind,
            started_at: t(from),
            ends_at: t(to),
        }
    }

    fn message(content: &str) -> ProactiveInsert {
        ProactiveInsert {
            id: Uuid::new_v4(),
            content: content.into(),
            generation_id: None,
            metadata: json!({"proactive": "event"}),
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    /// A row with text when it is the persona's, empty when it is the user's.
    async fn row(pool: &PgPool, session_id: Uuid, role: &str, at: &str, ghosted: bool) -> Uuid {
        let content = if role == "assistant" { "…" } else { "" };
        row_with(pool, session_id, role, content, at, ghosted).await
    }

    async fn row_with(
        pool: &PgPool,
        session_id: Uuid,
        role: &str,
        content: &str,
        at: &str,
        ghosted: bool,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, ghost_decision, sent_at) \
             VALUES ($1, $2, $3, $4, $5::timestamptz) RETURNING id",
        )
        .bind(session_id)
        .bind(role)
        .bind(content)
        .bind(ghosted)
        .bind(at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn incidents_between_are_the_foreground_events_overlapping_the_span(pool: PgPool) {
        let (_, instance, session) = instance_and_session(&pool).await;
        let (_, other_instance, other_session) = instance_and_session(&pool).await;
        for (key, kind, i, s, from, to) in [
            // Ends as the span begins: no overlap.
            ("a", "reading", instance, session, "00:00", "01:00"),
            ("b", "on_a_date", instance, session, "00:30", "02:00"),
            ("c", "gaming", instance, session, "03:00", "04:00"),
            // Starts as the span ends: no overlap.
            ("d", "busy", instance, session, "07:00", "08:00"),
            // A background and the cycle are not incidents.
            ("e", "long_trip", instance, session, "00:00", "09:00"),
            ("f", "period", instance, session, "00:00", "09:00"),
            ("g", "no_such_kind", instance, session, "02:00", "03:00"),
            (
                "h",
                "reading",
                other_instance,
                other_session,
                "02:00",
                "03:00",
            ),
        ] {
            sqlx::query(
                "INSERT INTO engine.persona_events (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, $5::timestamptz, $6::timestamptz)",
            )
            .bind(i)
            .bind(s)
            .bind(key)
            .bind(kind)
            .bind(format!("2026-10-01T{from}:00Z"))
            .bind(format!("2026-10-01T{to}:00Z"))
            .execute(&pool)
            .await
            .unwrap();
        }
        let at = |s: &str| {
            format!("2026-10-01T{s}:00Z")
                .parse::<DateTime<Utc>>()
                .unwrap()
        };
        let got = EventRepo { pool: &pool }
            .incidents_between(instance, at("01:00"), at("07:00"))
            .await
            .unwrap();
        assert_eq!(
            got,
            [(at("00:30"), at("02:00")), (at("03:00"), at("04:00"))],
            "oldest first"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn started_between_is_open_below_and_closed_above(pool: PgPool) {
        let (_, instance, session) = instance_and_session(&pool).await;
        let (_, other_instance, other_session) = instance_and_session(&pool).await;
        for (key, kind, i, s, started) in [
            ("a", "reading", instance, session, "2026-10-01T09:00:00Z"),
            ("b", "ex_message", instance, session, "2026-10-01T09:30:00Z"),
            ("c", "got_lost", instance, session, "2026-10-01T10:00:00Z"),
            ("d", "sick", instance, session, "2026-10-01T10:00:01Z"),
            (
                "e",
                "no_such_kind",
                instance,
                session,
                "2026-10-01T09:40:00Z",
            ),
            (
                "f",
                "unwell",
                other_instance,
                other_session,
                "2026-10-01T09:30:00Z",
            ),
        ] {
            sqlx::query(
                "INSERT INTO engine.persona_events (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, $5::timestamptz, $5::timestamptz + interval '1 hour')",
            )
            .bind(i)
            .bind(s)
            .bind(key)
            .bind(kind)
            .bind(started)
            .execute(&pool)
            .await
            .unwrap();
        }
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        let got = EventRepo { pool: &pool }
            .started_between(
                instance,
                at("2026-10-01T09:00:00Z"),
                at("2026-10-01T10:00:00Z"),
            )
            .await
            .unwrap();
        assert_eq!(
            got,
            [
                (EventKind::ExMessage, at("2026-10-01T09:30:00Z"), false),
                (EventKind::GotLost, at("2026-10-01T10:00:00Z"), false),
            ],
            "after the first instant, up to and including the last, oldest first"
        );
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §5.6: only an accepted ask with a variant flags its event.
    #[sqlx::test(migrations = "./migrations")]
    async fn started_between_flags_sex_asked_for_without_protection(pool: PgPool) {
        let started = t("2026-10-01T10:00:00Z");
        for (variant, status, flagged) in [
            (Some("unprotected"), "accepted", true),
            (Some("angry"), "accepted", true),
            (None, "accepted", false),
            (Some("angry"), "ignored", false),
        ] {
            let (_, instance, session) = instance_and_session(&pool).await;
            sqlx::query(
                "WITH placed AS (INSERT INTO engine.persona_events \
                     (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, 'k', 'having_sex_together', $3, $3 + interval '30 minutes') \
                 RETURNING id) \
                 INSERT INTO engine.life_choices \
                     (session_id, kind, status, variant, asked_at, event_id) \
                 SELECT $2, 'sleep_together', $4, $5, $3, id FROM placed",
            )
            .bind(instance)
            .bind(session)
            .bind(started)
            .bind(status)
            .bind(variant)
            .execute(&pool)
            .await
            .unwrap();
            let got = EventRepo { pool: &pool }
                .started_between(instance, started - chrono::Duration::minutes(1), started)
                .await
                .unwrap();
            assert_eq!(
                got,
                [(EventKind::HavingSexTogether, started, flagged)],
                "{variant:?} {status}"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_writes_the_event_and_its_message(pool: PgPool) {
        let (_, instance, session) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let m = message("刚被叫去加班");
        let got = repo
            .insert(
                &ev(
                    instance,
                    session,
                    "k1",
                    TempWork,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T14:00:00Z",
                ),
                Some(&m),
            )
            .await
            .unwrap()
            .expect("written");
        assert_eq!(got.event.kind, TempWork);
        assert_eq!(got.event.session_id, Some(session));
        assert_eq!(got.event.message_id, Some(m.id));
        let msg = got.message.expect("the message");
        assert_eq!((msg.id, msg.sent_at), (m.id, t("2026-10-01T10:00:00Z")));
        assert_eq!(
            repo.by_key(session, "k1").await.unwrap(),
            Some(got.event.clone())
        );
        assert_eq!(repo.by_key(session, "other").await.unwrap(), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_event_without_a_message_writes_none(pool: PgPool) {
        let (_, instance, session) = instance_and_session(&pool).await;
        let got = EventRepo { pool: &pool }
            .insert(
                &ev(
                    instance,
                    session,
                    "a1",
                    AwayFromPhone,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T12:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .expect("written");
        assert!(got.message.is_none());
        assert_eq!(got.event.message_id, None);
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE session_id = $1")
                .bind(session)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_foreground_waits_for_a_foreground_not_a_background(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let wrote = |e: Option<Inserted>| e.is_some();
        assert!(wrote(
            repo.insert(
                &ev(
                    i,
                    s,
                    "trip",
                    BusinessTrip,
                    "2026-10-01T10:00:00Z",
                    "2026-10-02T10:00:00Z"
                ),
                None
            )
            .await
            .unwrap()
        ));
        assert!(
            wrote(
                repo.insert(
                    &ev(
                        i,
                        s,
                        "work",
                        TempWork,
                        "2026-10-01T11:00:00Z",
                        "2026-10-01T15:00:00Z"
                    ),
                    None
                )
                .await
                .unwrap()
            ),
            "an incident lands during a trip"
        );
        assert!(
            !wrote(
                repo.insert(
                    &ev(
                        i,
                        s,
                        "rain",
                        TempWork,
                        "2026-10-01T12:00:00Z",
                        "2026-10-01T16:00:00Z"
                    ),
                    None
                )
                .await
                .unwrap()
            ),
            "a second incident waits for the first"
        );
        assert!(wrote(
            repo.insert(
                &ev(
                    i,
                    s,
                    "rain2",
                    TempWork,
                    "2026-10-01T15:00:00Z",
                    "2026-10-01T19:00:00Z"
                ),
                None
            )
            .await
            .unwrap()
        ));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_background_waits_for_any_event_under_way(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let wrote = |e: Option<Inserted>| e.is_some();
        assert!(wrote(
            repo.insert(
                &ev(
                    i,
                    s,
                    "work",
                    Reading,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T14:00:00Z"
                ),
                None
            )
            .await
            .unwrap()
        ));
        assert!(!wrote(
            repo.insert(
                &ev(
                    i,
                    s,
                    "trip",
                    BusinessTrip,
                    "2026-10-01T11:00:00Z",
                    "2026-10-02T11:00:00Z"
                ),
                None
            )
            .await
            .unwrap()
        ));
        assert!(
            wrote(
                repo.insert(
                    &ev(
                        i,
                        s,
                        "trip2",
                        BusinessTrip,
                        "2026-10-01T14:00:00Z",
                        "2026-10-02T14:00:00Z"
                    ),
                    None
                )
                .await
                .unwrap()
            ),
            "ends_at is exclusive"
        );
        assert!(!wrote(
            repo.insert(
                &ev(
                    i,
                    s,
                    "sick",
                    Sick,
                    "2026-10-01T15:00:00Z",
                    "2026-10-02T15:00:00Z"
                ),
                None
            )
            .await
            .unwrap()
        ));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_event_key_is_unique_per_session(pool: PgPool) {
        let (owner, i, s1) = instance_and_session(&pool).await;
        let s2 = another_session(&pool, owner, i).await;
        let repo = EventRepo { pool: &pool };
        assert!(repo
            .insert(
                &ev(
                    i,
                    s1,
                    "same",
                    Reading,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z"
                ),
                None
            )
            .await
            .unwrap()
            .is_some());
        assert!(repo
            .insert(
                &ev(
                    i,
                    s1,
                    "same",
                    Gaming,
                    "2026-10-01T12:00:00Z",
                    "2026-10-01T13:00:00Z"
                ),
                None
            )
            .await
            .unwrap()
            .is_none());
        assert!(repo
            .insert(
                &ev(
                    i,
                    s2,
                    "same",
                    Gaming,
                    "2026-10-01T12:00:00Z",
                    "2026-10-01T13:00:00Z"
                ),
                None
            )
            .await
            .unwrap()
            .is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_lost_insert_leaves_no_message(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        repo.insert(
            &ev(
                i,
                s,
                "work",
                TempWork,
                "2026-10-01T10:00:00Z",
                "2026-10-01T14:00:00Z",
            ),
            None,
        )
        .await
        .unwrap()
        .expect("written");
        let m = message("又下雨了");
        assert!(repo
            .insert(
                &ev(
                    i,
                    s,
                    "rain",
                    TempWork,
                    "2026-10-01T11:00:00Z",
                    "2026-10-01T15:00:00Z"
                ),
                Some(&m)
            )
            .await
            .unwrap()
            .is_none());
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE id = $1")
            .bind(m.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn current_reads_the_foreground_and_the_background_at_the_anchor(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let trip = repo
            .insert(
                &ev(
                    i,
                    s,
                    "trip",
                    BusinessTrip,
                    "2026-10-01T09:00:00Z",
                    "2026-10-02T09:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        let work = repo
            .insert(
                &ev(
                    i,
                    s,
                    "work",
                    TempWork,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T14:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        let before = row(&pool, s, "user", "2026-10-01T09:59:00Z", false).await;
        let during = row(&pool, s, "user", "2026-10-01T11:00:00Z", false).await;
        let after = row(&pool, s, "user", "2026-10-01T14:00:00Z", false).await;
        let at = |anchor| repo.current(i, Some(anchor), Utc::now(), None);

        let c = at(before).await.unwrap();
        assert_eq!(
            (c.foreground, c.background.clone(), c.at),
            (None, Some(trip.clone()), t("2026-10-01T09:59:00Z"))
        );
        let c = at(during).await.unwrap();
        assert_eq!(
            (c.foreground, c.background),
            (Some(work.clone()), Some(trip.clone()))
        );
        let c = at(after).await.unwrap();
        assert_eq!(
            (c.foreground, c.background),
            (None, Some(trip.clone())),
            "ends_at is exclusive"
        );
        // Without an anchor, `now` is the moment.
        let c = repo
            .current(i, None, t("2026-10-01T12:00:00Z"), None)
            .await
            .unwrap();
        assert_eq!(
            (c.foreground, c.background, c.at),
            (Some(work), Some(trip), t("2026-10-01T12:00:00Z"))
        );
        let c = repo
            .current(i, None, t("2026-10-02T09:00:00Z"), None)
            .await
            .unwrap();
        assert_eq!((c.foreground, c.background), (None, None));
    }

    /// The call that writes the row returns it; one that finds the key there
    /// returns nothing.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_placed_row_is_returned_to_the_call_that_wrote_it(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let asked: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '', '2026-10-01T10:00:00Z') RETURNING id",
        )
        .bind(s)
        .fetch_one(&pool)
        .await
        .unwrap();
        let e = ev(
            i,
            s,
            "asked",
            HavingSexTogether,
            "2026-10-01T10:00:00Z",
            "2026-10-01T11:00:00Z",
        );
        let mut returned = Vec::new();
        for _ in 0..2 {
            let mut tx = pool.begin().await.unwrap();
            returned.push(
                EventRepo::place_together_in_tx(&mut tx, &e, asked)
                    .await
                    .unwrap(),
            );
            tx.commit().await.unwrap();
        }
        let stored = EventRepo { pool: &pool }.by_key(s, "asked").await.unwrap();
        assert!(stored.is_some());
        assert_eq!(returned, [stored, None]);
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §8.3: a `custom_together` reads the user's
    /// words from the message that asked, for as long as that message is
    /// there.
    #[sqlx::test(migrations = "./migrations")]
    async fn current_reads_the_custom_text_from_the_user_row(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let asked: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, '2026-10-01T10:00:00Z') RETURNING id",
        )
        .bind(s)
        .bind(json!({"action": {
            "type": "custom_together", "text": "去海边放烟花", "response": "accept",
        }}))
        .fetch_one(&pool)
        .await
        .unwrap();
        let key = format!("action:{asked}:custom_together");
        let mut tx = pool.begin().await.unwrap();
        EventRepo::place_together_in_tx(
            &mut tx,
            &ev(
                i,
                s,
                &key,
                CustomTogether,
                "2026-10-01T10:00:00Z",
                "2026-10-01T11:00:00Z",
            ),
            asked,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let at = t("2026-10-01T10:30:00Z");

        let e = repo.current(i, None, at, None).await.unwrap().together;
        let e = e.expect("under way");
        assert_eq!((e.kind, e.message_id), (CustomTogether, Some(asked)));
        assert_eq!(e.text.as_deref(), Some("去海边放烟花"));
        let by_key = repo.by_key(s, &key).await.unwrap().expect("written");
        assert_eq!(by_key.text.as_deref(), Some("去海边放烟花"));

        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(asked)
            .execute(&pool)
            .await
            .unwrap();
        let e = repo.current(i, None, at, None).await.unwrap().together;
        let e = e.expect("still under way");
        assert_eq!((e.message_id, e.text), (None, None));
        let by_key = repo.by_key(s, &key).await.unwrap().expect("written");
        assert_eq!(by_key.text, None);
    }

    /// Spec 2026-11-28-dance-styles-design.md §6: a dance event reads its
    /// style's words from the action on the message that asked, for as long
    /// as that message is there; a dance without a style reads none.
    #[sqlx::test(migrations = "./migrations")]
    async fn current_reads_the_dance_style_from_the_user_row(pool: PgPool) {
        for (n, action, kind, want) in [
            (
                1,
                json!({"type": "dance_together", "style": "tango", "response": "accept"}),
                DancingTogether,
                Some("探戈"),
            ),
            (
                2,
                json!({"type": "dance_naked_together", "style": "custom", "name": "机械舞",
                       "response": "accept"}),
                NakedDancingTogether,
                Some("「机械舞」"),
            ),
            (
                3,
                json!({"type": "dance_together", "response": "accept"}),
                DancingTogether,
                None,
            ),
            // A stored action that no longer parses reads as no style.
            (
                4,
                json!({"type": "dance_together", "style": "waltz", "response": "accept"}),
                DancingTogether,
                None,
            ),
            // The message's action is no longer the one that placed the row
            // (an edited message): its words are not this event's.
            (
                5,
                json!({"type": "custom_together", "text": "去海边", "response": "accept"}),
                DancingTogether,
                None,
            ),
        ] {
            let (_, i, s) = instance_and_session(&pool).await;
            let repo = EventRepo { pool: &pool };
            let asked: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
                 VALUES ($1, 'user', '', $2, '2026-10-01T10:00:00Z') RETURNING id",
            )
            .bind(s)
            .bind(json!({ "action": action }))
            .fetch_one(&pool)
            .await
            .unwrap();
            let key = format!("action:{asked}:{}", kind.as_str());
            let mut tx = pool.begin().await.unwrap();
            EventRepo::place_together_in_tx(
                &mut tx,
                &ev(
                    i,
                    s,
                    &key,
                    kind,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z",
                ),
                asked,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            let at = t("2026-10-01T10:30:00Z");

            let e = repo.current(i, None, at, None).await.unwrap().together;
            let e = e.expect("under way");
            assert_eq!((e.kind, e.message_id), (kind, Some(asked)), "case {n}");
            assert_eq!(e.text.as_deref(), want, "case {n}");
            let by_key = repo.by_key(s, &key).await.unwrap().expect("written");
            assert_eq!(by_key.text.as_deref(), want, "case {n}");

            sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
                .bind(asked)
                .execute(&pool)
                .await
                .unwrap();
            let e = repo.current(i, None, at, None).await.unwrap().together;
            assert_eq!(e.expect("still under way").text, None, "case {n}");
        }
    }

    /// Spec 2026-11-27-passion-group-design.md §5.3: the row a user's
    /// `sex_together` places points at the message that asked, and the
    /// action is read back from it; no act text goes on the event.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_users_sex_row_points_at_the_message(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let action = json!({"type": "sex_together", "name": "姿势甲", "response": "accept"});
        let asked: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, '2026-10-01T10:00:00Z') RETURNING id",
        )
        .bind(s)
        .bind(json!({ "action": action }))
        .fetch_one(&pool)
        .await
        .unwrap();
        let key = format!("action:{asked}:sex_together");
        let mut tx = pool.begin().await.unwrap();
        EventRepo::place_together_in_tx(
            &mut tx,
            &ev(
                i,
                s,
                &key,
                HavingSexTogether,
                "2026-10-01T10:00:00Z",
                "2026-10-01T11:00:00Z",
            ),
            asked,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let e = repo
            .current(i, None, t("2026-10-01T10:30:00Z"), None)
            .await
            .unwrap()
            .foreground
            .expect("under way");
        assert_eq!((e.kind, e.message_id), (HavingSexTogether, Some(asked)));
        assert_eq!(e.text, None);
        assert_eq!(repo.action_of(asked).await.unwrap(), Some(action));
        let plain: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', 'hi', '{}'::jsonb, '2026-10-01T09:00:00Z') RETURNING id",
        )
        .bind(s)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(repo.action_of(plain).await.unwrap(), None);
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §5.3: every together
    /// kind a user's action places points at the user's message that asked;
    /// a kind no together action places points at none.
    #[test]
    fn every_together_kind_points_at_the_user() {
        for k in EventKind::ALL.into_iter().chain(EventKind::SPECIAL) {
            assert_eq!(points_at_the_user(k), k.together_group().is_some(), "{k:?}");
        }
        assert!(points_at_the_user(JoggingTogether));
        assert!(points_at_the_user(ScubaDivingTogether));
        assert!(points_at_the_user(FreeDivingTogether));
        assert!(!points_at_the_user(Reading));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_users_together_row_points_at_the_message(pool: PgPool) {
        for (kind, want_pointing) in [
            (SwimmingTogether, true),
            (ScubaDivingTogether, true),
            (SurfingTogether, true),
            (WindsurfingTogether, true),
            (HotSpringTogether, true),
            (SaunaTogether, true),
            (FreeDivingTogether, true),
            (NakedHotSpringTogether, true),
            (JoggingTogether, true),
            (Reading, false),
        ] {
            let (_, i, s) = instance_and_session(&pool).await;
            let asked: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
                 VALUES ($1, 'user', '', '{}'::jsonb, '2026-10-01T10:00:00Z') RETURNING id",
            )
            .bind(s)
            .fetch_one(&pool)
            .await
            .unwrap();
            let key = format!("action:{asked}:{}", kind.as_str());
            let mut tx = pool.begin().await.unwrap();
            EventRepo::place_together_in_tx(
                &mut tx,
                &ev(
                    i,
                    s,
                    &key,
                    kind,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z",
                ),
                asked,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            let e = EventRepo { pool: &pool }
                .current(i, None, t("2026-10-01T10:30:00Z"), None)
                .await
                .unwrap()
                .incident()
                .cloned()
                .expect("under way");
            assert_eq!(e.kind, kind);
            assert_eq!(e.message_id, want_pointing.then_some(asked), "{kind:?}");
        }
    }

    // ── A together row while she is on a vehicle (spec 2026-12-21-together-
    //    actions-on-a-vehicle-design.md §4) ───────────────────────────────

    /// Her foreground `kind` from 09:00 to 13:00, then the user's message at
    /// 10:00 placing `placed` for an hour. Returns the instance and what the
    /// event table holds for it after: (kind, started_at, ends_at), oldest
    /// first.
    async fn placed_during(
        pool: &PgPool,
        kind: EventKind,
        placed: EventKind,
    ) -> (Uuid, Vec<(String, DateTime<Utc>, DateTime<Utc>)>) {
        let (_, i, s) = instance_and_session(pool).await;
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'draw:1', $3, '2026-10-01T09:00:00Z', '2026-10-01T13:00:00Z')",
        )
        .bind(i)
        .bind(s)
        .bind(kind.as_str())
        .execute(pool)
        .await
        .unwrap();
        let asked: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', '{}'::jsonb, '2026-10-01T10:00:00Z') RETURNING id",
        )
        .bind(s)
        .fetch_one(pool)
        .await
        .unwrap();
        let key = format!("action:{asked}:{}", placed.as_str());
        let mut tx = pool.begin().await.unwrap();
        EventRepo::place_together_in_tx(
            &mut tx,
            &ev(
                i,
                s,
                &key,
                placed,
                "2026-10-01T10:00:00Z",
                "2026-10-01T11:00:00Z",
            ),
            asked,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let rows = sqlx::query_as(
            "SELECT kind, started_at, ends_at FROM engine.persona_events \
              WHERE instance_id = $1 ORDER BY started_at, id",
        )
        .bind(i)
        .fetch_all(pool)
        .await
        .unwrap();
        (i, rows)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn sex_or_a_custom_together_on_a_vehicle_is_recorded_beside_it(pool: PgPool) {
        for placed in [HavingSexTogether, CustomTogether] {
            for vehicle in EventKind::VEHICLES {
                let (i, rows) = placed_during(&pool, vehicle, placed).await;
                assert_eq!(
                    rows,
                    vec![
                        (
                            vehicle.as_str().to_string(),
                            t("2026-10-01T09:00:00Z"),
                            t("2026-10-01T13:00:00Z")
                        ),
                        (
                            placed.as_str().to_string(),
                            t("2026-10-01T10:00:00Z"),
                            t("2026-10-01T10:00:01Z")
                        ),
                    ],
                    "{placed:?} on {vehicle:?}: the ride runs on, the act lasts an instant"
                );
                // Within the act's own second as well as after it.
                for at in ["2026-10-01T10:00:00.500Z", "2026-10-01T10:30:00Z"] {
                    let now = EventRepo { pool: &pool }
                        .current(i, None, t(at), None)
                        .await
                        .unwrap();
                    let ride = now.foreground.expect("under way");
                    assert_eq!(ride.kind, vehicle, "she is still on it at {at}");
                    assert_eq!(
                        now.together.map(|e| e.kind),
                        (placed == CustomTogether && at.contains(".500")).then_some(placed),
                        "{at}"
                    );
                }
            }
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn any_other_together_row_is_not_written_on_a_vehicle(pool: PgPool) {
        for placed in [HouseViewingTogether, JoggingTogether, ShoweringTogether] {
            let (_, rows) = placed_during(&pool, OnAPlane, placed).await;
            assert_eq!(
                rows,
                vec![(
                    "on_a_plane".to_string(),
                    t("2026-10-01T09:00:00Z"),
                    t("2026-10-01T13:00:00Z")
                )],
                "{placed:?}"
            );
        }
    }

    // ── The together slot (spec 2026-12-28-together-events-as-a-cooldown-
    //    design.md §5) ───────────────────────────────────────────────────

    /// Place `kind` for the user's message at `at`, whose stored action is
    /// `action`, until `ends`.
    async fn place(
        pool: &PgPool,
        (i, s): (Uuid, Uuid),
        action: serde_json::Value,
        kind: EventKind,
        at: &str,
        ends: &str,
    ) -> Uuid {
        let asked: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, $3) RETURNING id",
        )
        .bind(s)
        .bind(json!({ "action": action }))
        .bind(t(at))
        .fetch_one(pool)
        .await
        .unwrap();
        let key = format!("action:{asked}:{}", kind.as_str());
        let mut tx = pool.begin().await.unwrap();
        EventRepo::place_together_in_tx(&mut tx, &ev(i, s, &key, kind, at, ends), asked)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        asked
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_together_row_sits_in_its_own_slot(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let makeup = repo
            .insert_preempting(&ev(
                i,
                s,
                "draw:1",
                DoingMakeup,
                "2026-10-01T09:50:00Z",
                "2026-10-01T10:20:00Z",
            ))
            .await
            .unwrap();
        let asked = place(
            &pool,
            (i, s),
            json!({"type": "hike_together", "fkk": true, "response": "accept"}),
            HikingTogether,
            "2026-10-01T10:00:00Z",
            "2026-10-01T10:30:00Z",
        )
        .await;
        assert_eq!(ends_of(&pool, makeup.id).await, t("2026-10-01T10:00:00Z"));
        let now = repo
            .current(i, None, t("2026-10-01T10:29:00Z"), None)
            .await
            .unwrap();
        assert_eq!(now.foreground, None);
        let hike = now.together.clone().expect("in the cooldown");
        assert_eq!((hike.kind, hike.message_id), (HikingTogether, Some(asked)));
        assert!(hike.fkk);
        assert_eq!(now.incident(), Some(&hike));
        let after = repo
            .current(i, None, t("2026-10-01T10:30:00Z"), None)
            .await
            .unwrap();
        assert_eq!((after.foreground, after.together), (None, None));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_together_row_reads_its_text(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        place(
            &pool,
            (i, s),
            json!({"type": "custom_together", "text": "去海边放烟花", "response": "accept"}),
            CustomTogether,
            "2026-10-01T10:00:00Z",
            "2026-10-01T10:30:00Z",
        )
        .await;
        let now = EventRepo { pool: &pool }
            .current(i, None, t("2026-10-01T10:10:00Z"), None)
            .await
            .unwrap();
        assert_eq!(
            now.together.and_then(|e| e.text).as_deref(),
            Some("去海边放烟花")
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn what_starts_ends_the_together_row_under_way(pool: PgPool) {
        for (wire, next) in [
            ("swim_together", SwimmingTogether),
            ("sex_together", HavingSexTogether),
            ("fall_asleep_together", AsleepTogether),
        ] {
            let (_, i, s) = instance_and_session(&pool).await;
            place(
                &pool,
                (i, s),
                json!({"type": "hike_together", "response": "accept"}),
                HikingTogether,
                "2026-10-01T10:00:00Z",
                "2026-10-01T10:30:00Z",
            )
            .await;
            place(
                &pool,
                (i, s),
                json!({"type": wire, "response": "accept"}),
                next,
                "2026-10-01T10:10:00Z",
                "2026-10-01T10:40:00Z",
            )
            .await;
            let ends: DateTime<Utc> = sqlx::query_scalar(
                "SELECT ends_at FROM engine.persona_events \
                  WHERE instance_id = $1 AND kind = 'hiking_together'",
            )
            .bind(i)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(ends, t("2026-10-01T10:10:00Z"), "{next:?}");
            let now = EventRepo { pool: &pool }
                .current(i, None, t("2026-10-01T10:20:00Z"), None)
                .await
                .unwrap();
            assert_eq!(now.incident().map(|e| e.kind), Some(next));
            assert_eq!(
                now.foreground.is_some(),
                next.slot() == Slot::Foreground,
                "{next:?}"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn nothing_drawn_lands_in_the_cooldown(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        place(
            &pool,
            (i, s),
            json!({"type": "eat_together", "response": "accept"}),
            EatingTogether,
            "2026-10-01T10:00:00Z",
            "2026-10-01T10:30:00Z",
        )
        .await;
        for (key, kind, at, lands) in [
            ("a", Reading, "2026-10-01T10:29:00Z", false),
            ("b", Sick, "2026-10-01T10:29:00Z", false),
            ("c", Reading, "2026-10-01T10:31:00Z", true),
        ] {
            let wrote = repo
                .insert(&ev(i, s, key, kind, at, "2026-10-01T12:00:00Z"), None)
                .await
                .unwrap();
            assert_eq!(wrote.is_some(), lands, "{kind:?} at {at}");
        }
        assert_eq!(
            repo.incidents_between(i, t("2026-10-01T10:05:00Z"), t("2026-10-01T10:25:00Z"))
                .await
                .unwrap(),
            [(t("2026-10-01T10:00:00Z"), t("2026-10-01T10:30:00Z"))]
        );
    }

    /// §10: a row written before the release keeps its length.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_three_hour_hike_is_a_three_hour_cooldown(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        place(
            &pool,
            (i, s),
            json!({"type": "hike_together", "response": "accept"}),
            HikingTogether,
            "2026-10-01T10:00:00Z",
            "2026-10-01T13:00:00Z",
        )
        .await;
        let now = EventRepo { pool: &pool }
            .current(i, None, t("2026-10-01T12:00:00Z"), None)
            .await
            .unwrap();
        assert_eq!(now.together.map(|e| e.kind), Some(HikingTogether));
        assert_eq!(now.foreground, None);
    }

    /// Off a vehicle nothing changes: the together row ends her foreground.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_together_row_still_ends_any_other_foreground(pool: PgPool) {
        for kind in [Reading, OnTheWay] {
            let (_, rows) = placed_during(&pool, kind, HavingSexTogether).await;
            assert_eq!(
                rows,
                vec![
                    (
                        kind.as_str().to_string(),
                        t("2026-10-01T09:00:00Z"),
                        t("2026-10-01T10:00:00Z")
                    ),
                    (
                        "having_sex_together".to_string(),
                        t("2026-10-01T10:00:00Z"),
                        t("2026-10-01T11:00:00Z")
                    ),
                ],
                "{kind:?}"
            );
        }
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §5.2: the row reads the
    /// user's `fkk` back from the action on the message it points at, while
    /// that action is the one that places the row's kind.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_fkk_together_row_reads_fkk_back(pool: PgPool) {
        for (n, action, kind, want_fkk, want_text) in [
            (
                1,
                json!({"type": "jog_together", "fkk": true, "response": "accept"}),
                JoggingTogether,
                true,
                None,
            ),
            (
                2,
                json!({"type": "jog_together", "response": "accept"}),
                JoggingTogether,
                false,
                None,
            ),
            // The key is read as `true` only.
            (
                3,
                json!({"type": "jog_together", "fkk": false, "response": "accept"}),
                JoggingTogether,
                false,
                None,
            ),
            (
                4,
                json!({"type": "jog_together", "fkk": "yes", "response": "accept"}),
                JoggingTogether,
                false,
                None,
            ),
            // The message's action is no longer the one that placed the row
            // (an edited message): its `fkk` is not this event's.
            (
                5,
                json!({"type": "walk_together", "fkk": true, "response": "accept"}),
                JoggingTogether,
                false,
                None,
            ),
            // A stored action that no longer parses places nothing.
            (
                6,
                json!({"type": "dance_together", "style": "waltz", "fkk": true,
                       "response": "accept"}),
                DancingTogether,
                false,
                None,
            ),
            // The words and the flag come from the one action.
            (
                7,
                json!({"type": "dance_together", "style": "tango", "fkk": true,
                       "response": "accept"}),
                DancingTogether,
                true,
                Some("探戈"),
            ),
            (
                8,
                json!({"type": "custom_together", "text": "去海边", "fkk": true,
                       "response": "accept"}),
                CustomTogether,
                true,
                Some("去海边"),
            ),
            // A passion row reads no text, but its `fkk`.
            (
                9,
                json!({"type": "sex_together", "name": "姿势甲", "fkk": true,
                       "response": "accept"}),
                HavingSexTogether,
                true,
                None,
            ),
            (
                10,
                json!({"type": "scuba_dive_together", "fkk": true, "response": "accept"}),
                ScubaDivingTogether,
                true,
                None,
            ),
            (
                11,
                json!({"type": "free_dive_together", "fkk": true, "response": "accept"}),
                FreeDivingTogether,
                true,
                None,
            ),
            (
                12,
                json!({"type": "streak_together", "fkk": true, "response": "accept"}),
                StreakingTogether,
                true,
                None,
            ),
        ] {
            let (_, i, s) = instance_and_session(&pool).await;
            let repo = EventRepo { pool: &pool };
            let asked: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
                 VALUES ($1, 'user', '', $2, '2026-10-01T10:00:00Z') RETURNING id",
            )
            .bind(s)
            .bind(json!({ "action": action }))
            .fetch_one(&pool)
            .await
            .unwrap();
            let key = format!("action:{asked}:{}", kind.as_str());
            let mut tx = pool.begin().await.unwrap();
            EventRepo::place_together_in_tx(
                &mut tx,
                &ev(
                    i,
                    s,
                    &key,
                    kind,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z",
                ),
                asked,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            let at = t("2026-10-01T10:30:00Z");

            let e = repo
                .current(i, None, at, None)
                .await
                .unwrap()
                .incident()
                .cloned();
            let e = e.expect("under way");
            assert_eq!((e.kind, e.message_id), (kind, Some(asked)), "case {n}");
            assert_eq!(e.fkk, want_fkk, "case {n}");
            assert_eq!(e.text.as_deref(), want_text, "case {n}");
            let by_key = repo.by_key(s, &key).await.unwrap().expect("written");
            assert_eq!(by_key.fkk, want_fkk, "case {n}");
            assert_eq!(by_key.text.as_deref(), want_text, "case {n}");
            // A passion or a naturism row never counts, nor a streak, whatever
            // it carries (spec 2026-12-27-internet-cafe-weak-health-two-keys-
            // avoidant-focus-design.md §2), and one that ended by `since` is past.
            let undressed = repo.undressed_since(i, t("2026-10-01T10:59:59Z")).await;
            assert_eq!(
                undressed.unwrap(),
                want_fkk
                    && !matches!(
                        kind,
                        HavingSexTogether | FreeDivingTogether | StreakingTogether
                    ),
                "case {n}"
            );
            let past = repo.undressed_since(i, t("2026-10-01T11:00:00Z")).await;
            assert!(!past.unwrap(), "case {n}");
            // Every other read leaves it false.
            let recent = repo.recent(i, t("2026-10-01T00:00:00Z")).await.unwrap();
            assert_eq!(recent.len(), 1, "case {n}");
            assert!(!recent[0].fkk, "case {n}");

            sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
                .bind(asked)
                .execute(&pool)
                .await
                .unwrap();
            let e = repo
                .current(i, None, at, None)
                .await
                .unwrap()
                .incident()
                .cloned();
            assert!(!e.expect("still under way").fkk, "case {n}");
        }
    }

    /// Spec 2026-12-01-ask-wear-design.md §10: every kind some outfit is kept
    /// into points at the user's message, so the inheritance always has the
    /// message that placed the event to read from.
    #[test]
    fn every_kind_an_outfit_is_kept_into_points_at_the_user() {
        use eros_engine_core::types::WearStyle;
        let kept_into: Vec<EventKind> = EventKind::ALL
            .into_iter()
            .chain(EventKind::SPECIAL)
            .filter(|&kind| WearStyle::ALL.into_iter().any(|s| s.kept_in(kind)))
            .collect();
        assert!(!kept_into.is_empty());
        for kind in kept_into {
            assert!(points_at_the_user(kind), "{kind:?}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recent_reads_the_instances_events_since_and_skips_unknown_kinds(pool: PgPool) {
        let (owner, i, s1) = instance_and_session(&pool).await;
        let s2 = another_session(&pool, owner, i).await;
        let (_, other_i, other_s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let e1 = repo
            .insert(
                &ev(
                    i,
                    s1,
                    "e1",
                    Reading,
                    "2026-10-01T08:00:00Z",
                    "2026-10-01T09:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        let e2 = repo
            .insert(
                &ev(
                    i,
                    s2,
                    "e2",
                    Gaming,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        repo.insert(
            &ev(
                other_i,
                other_s,
                "e3",
                Reading,
                "2026-10-01T10:00:00Z",
                "2026-10-01T11:00:00Z",
            ),
            None,
        )
        .await
        .unwrap()
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.persona_events (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'd', 'dragon', '2026-10-01T12:00:00Z', '2026-10-01T13:00:00Z')",
        )
        .bind(i)
        .bind(s1)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            repo.recent(i, t("2026-10-01T09:30:00Z")).await.unwrap(),
            vec![e2.clone()]
        );
        assert_eq!(
            repo.recent(i, t("2026-10-01T00:00:00Z")).await.unwrap(),
            vec![e2, e1]
        );
    }

    /// Spec 2026-11-16-prune-life-events-design.md §4.1: a row of a deleted
    /// kind under way at the upgrade reads as no event.
    #[sqlx::test(migrations = "./migrations")]
    async fn current_skips_a_row_of_a_deleted_kind(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        sqlx::query(
            "INSERT INTO engine.persona_events (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'w', 'weather_change', '2026-10-01T08:00:00Z', '2026-10-01T12:00:00Z')",
        )
        .bind(i)
        .bind(s)
        .execute(&pool)
        .await
        .unwrap();
        let now = EventRepo { pool: &pool }
            .current(i, None, t("2026-10-01T09:00:00Z"), None)
            .await
            .unwrap();
        assert!(now.foreground.is_none() && now.background.is_none());
    }

    /// The draw does not see a row of a deleted kind, so the write's guard
    /// must not count it either: the drawn event lands.
    #[sqlx::test(migrations = "./migrations")]
    async fn insert_ignores_a_row_of_a_deleted_kind_under_way(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        sqlx::query(
            "INSERT INTO engine.persona_events (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'w', 'weather_change', '2026-10-01T08:00:00Z', '2026-10-01T12:00:00Z')",
        )
        .bind(i)
        .bind(s)
        .execute(&pool)
        .await
        .unwrap();
        let written = EventRepo { pool: &pool }
            .insert(
                &ev(
                    i,
                    s,
                    "r",
                    Reading,
                    "2026-10-01T09:00:00Z",
                    "2026-10-01T10:00:00Z",
                ),
                Some(&message("在看书")),
            )
            .await
            .unwrap();
        assert!(written.is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deleting_a_message_or_a_session_keeps_the_event(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let m = message("出发啦");
        repo.insert(
            &ev(
                i,
                s,
                "trip",
                ShortTrip,
                "2026-10-01T10:00:00Z",
                "2026-10-03T10:00:00Z",
            ),
            Some(&m),
        )
        .await
        .unwrap()
        .unwrap();
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(m.id)
            .execute(&pool)
            .await
            .unwrap();
        let e = repo.by_key(s, "trip").await.unwrap().expect("still there");
        assert_eq!(e.message_id, None);
        sqlx::query("DELETE FROM engine.chat_sessions WHERE id = $1")
            .bind(s)
            .execute(&pool)
            .await
            .unwrap();
        let left = repo.recent(i, t("2026-10-01T00:00:00Z")).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].session_id, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unexplained_away_wants_a_ghosted_row_and_no_reply_since(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let away = repo
            .insert(
                &ev(
                    i,
                    s,
                    "away",
                    AwayFromPhone,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T12:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        // A user row before the window, not ghosted inside it: nothing to explain.
        row(&pool, s, "user", "2026-10-01T09:00:00Z", true).await;
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T13:00:00Z"), &kinds())
                .await
                .unwrap(),
            None
        );
        // Ghosted inside the window.
        row(&pool, s, "user", "2026-10-01T11:00:00Z", true).await;
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T13:00:00Z"), &kinds())
                .await
                .unwrap(),
            Some(away.clone())
        );
        // Not before the stretch ended.
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T11:30:00Z"), &kinds())
                .await
                .unwrap(),
            None
        );
        // A reply after the end explains it — from the reply's moment on.
        row(&pool, s, "assistant", "2026-10-01T12:30:00Z", false).await;
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T12:15:00Z"), &kinds())
                .await
                .unwrap(),
            Some(away)
        );
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T13:00:00Z"), &kinds())
                .await
                .unwrap(),
            None
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unexplained_away_is_per_session(pool: PgPool) {
        let (owner, i, s1) = instance_and_session(&pool).await;
        let s2 = another_session(&pool, owner, i).await;
        let repo = EventRepo { pool: &pool };
        repo.insert(
            &ev(
                i,
                s1,
                "away",
                AwayFromPhone,
                "2026-10-01T10:00:00Z",
                "2026-10-01T12:00:00Z",
            ),
            None,
        )
        .await
        .unwrap()
        .unwrap();
        row(&pool, s2, "user", "2026-10-01T11:00:00Z", true).await;
        assert!(repo
            .unexplained_offline(s2, i, t("2026-10-01T13:00:00Z"), &kinds())
            .await
            .unwrap()
            .is_some());
        assert!(repo
            .unexplained_offline(s1, i, t("2026-10-01T13:00:00Z"), &kinds())
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_reply_inside_the_window_does_not_end_the_unexplained_state(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let away = repo
            .insert(
                &ev(
                    i,
                    s,
                    "away",
                    AwayFromPhone,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T12:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        row(&pool, s, "user", "2026-10-01T10:30:00Z", true).await;
        // An action turn answered mid-stretch.
        row(&pool, s, "assistant", "2026-10-01T11:00:00Z", false).await;
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T13:00:00Z"), &kinds())
                .await
                .unwrap(),
            Some(away)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn every_offline_kind_is_explained_afterwards(pool: PgPool) {
        for kind in [
            AwayFromPhone,
            Busy,
            InBattle,
            Napping,
            BrosGathering,
            SisGathering,
            TakingSpace,
        ] {
            let (_, i, s) = instance_and_session(&pool).await;
            let repo = EventRepo { pool: &pool };
            repo.insert(
                &ev(
                    i,
                    s,
                    "off",
                    kind,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T12:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap();
            row(&pool, s, "user", "2026-10-01T10:30:00Z", true).await;
            let got = repo
                .unexplained_offline(s, i, t("2026-10-01T13:00:00Z"), &kinds())
                .await
                .unwrap();
            assert_eq!(got.map(|e| e.kind), Some(kind), "{kind:?}");
        }
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        repo.insert(
            &ev(
                i,
                s,
                "r",
                Reading,
                "2026-10-01T10:00:00Z",
                "2026-10-01T12:00:00Z",
            ),
            None,
        )
        .await
        .unwrap()
        .unwrap();
        row(&pool, s, "user", "2026-10-01T10:30:00Z", true).await;
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T13:00:00Z"), &kinds())
                .await
                .unwrap(),
            None,
            "reading is not offline"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_taking_space_row_is_found_by_unexplained_offline(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let space = repo
            .insert_preempting(&ev(
                i,
                s,
                "space",
                TakingSpace,
                "2026-10-01T10:00:00Z",
                "2026-10-01T16:00:00Z",
            ))
            .await
            .unwrap();
        // The user honoured the break: nothing ghosted inside it, nothing to explain
        // under the standard rule.
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T17:00:00Z"), &kinds())
                .await
                .unwrap(),
            None
        );
        // A message ghosted inside the window, no reply since.
        row(&pool, s, "user", "2026-10-01T11:00:00Z", true).await;
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T17:00:00Z"), &kinds())
                .await
                .unwrap(),
            Some(space)
        );
        // A reply after the end explains it.
        row(&pool, s, "assistant", "2026-10-01T16:30:00Z", false).await;
        assert_eq!(
            repo.unexplained_offline(s, i, t("2026-10-01T17:00:00Z"), &kinds())
                .await
                .unwrap(),
            None
        );
    }

    /// An accepted choice of `session_id` whose separation is `event_id`.
    async fn accepted_choice(pool: &PgPool, session_id: Uuid, event_id: Uuid) {
        choice_with(pool, session_id, event_id, "accepted").await;
    }

    async fn choice_with(pool: &PgPool, session_id: Uuid, event_id: Uuid, status: &str) {
        sqlx::query(
            "INSERT INTO engine.life_choices \
               (session_id, kind, status, tier_gap, asked_at, resolved_at, event_id) \
             VALUES ($1, 'ask_for_space', $3, 3, '2026-10-01T09:00:00Z', \
                     '2026-10-01T09:00:00Z', $2)",
        )
        .bind(session_id)
        .bind(event_id)
        .bind(status)
        .execute(pool)
        .await
        .unwrap();
    }

    /// A separation of the persona written in `session_id` between `from` and `to`.
    async fn separation(
        repo: &EventRepo<'_>,
        instance: Uuid,
        session_id: Uuid,
        key: &str,
        from: &str,
        to: &str,
    ) -> EventRecord {
        repo.insert_preempting(&ev(instance, session_id, key, TakingSpace, from, to))
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unreturned_separation_stands_from_its_end_until_the_first_reply_with_text(
        pool: PgPool,
    ) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let space = separation(
            &repo,
            i,
            s,
            "space",
            "2026-10-01T10:00:00Z",
            "2026-10-01T16:00:00Z",
        )
        .await;
        accepted_choice(&pool, s, space.id).await;
        let read = |at: &str| {
            let repo = EventRepo { pool: &pool };
            let at = t(at);
            async move { repo.unreturned_separation(s, i, at).await.unwrap() }
        };

        // Under way: nothing to mark yet.
        assert_eq!(read("2026-10-01T15:59:59.999999Z").await, None);
        // Back, and nobody wrote: still the one to mark.
        assert_eq!(
            read("2026-10-01T16:00:00Z").await,
            Some((space.clone(), false))
        );
        // A reply inside the window, one exactly at its end, and one with no
        // text (an image alone) do not mark it.
        row(&pool, s, "assistant", "2026-10-01T12:00:00Z", false).await;
        row(&pool, s, "assistant", "2026-10-01T16:00:00Z", false).await;
        row_with(&pool, s, "assistant", "", "2026-10-01T16:30:00Z", false).await;
        assert_eq!(
            read("2026-10-01T17:00:00Z").await,
            Some((space.clone(), false))
        );
        // The first reply with text after it ended closes it, from its moment on.
        row(&pool, s, "assistant", "2026-10-01T18:00:00Z", false).await;
        assert_eq!(
            read("2026-10-01T17:59:59.999999Z").await,
            Some((space.clone(), false))
        );
        assert_eq!(read("2026-10-01T18:00:00Z").await, None);
        assert_eq!(read("2026-10-02T09:00:00Z").await, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unreturned_separation_flags_only_a_ghosted_row_inside_the_window(pool: PgPool) {
        let (owner, i, s) = instance_and_session(&pool).await;
        let sibling = another_session(&pool, owner, i).await;
        let repo = EventRepo { pool: &pool };
        let space = separation(
            &repo,
            i,
            s,
            "space",
            "2026-10-01T10:00:00Z",
            "2026-10-01T16:00:00Z",
        )
        .await;
        accepted_choice(&pool, s, space.id).await;
        let at = t("2026-10-01T17:00:00Z");
        let flag = || async {
            repo.unreturned_separation(s, i, at)
                .await
                .unwrap()
                .unwrap()
                .1
        };

        // A message that was answered, one before it began, one at its end,
        // one after it, and another session's ghosted row: none is the user
        // writing into the silence.
        row(&pool, s, "user", "2026-10-01T11:00:00Z", false).await;
        row(&pool, s, "user", "2026-10-01T09:59:59.999999Z", true).await;
        row(&pool, s, "user", "2026-10-01T16:00:00Z", true).await;
        row(&pool, s, "user", "2026-10-01T16:30:00Z", true).await;
        row(&pool, sibling, "user", "2026-10-01T11:00:00Z", true).await;
        assert!(!flag().await);
        // A ghosted row in the window is.
        row(&pool, s, "user", "2026-10-01T10:00:00Z", true).await;
        assert!(flag().await);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unreturned_separation_is_reached_only_through_this_sessions_accepted_choice(
        pool: PgPool,
    ) {
        let (owner, i, s) = instance_and_session(&pool).await;
        let sibling = another_session(&pool, owner, i).await;
        let repo = EventRepo { pool: &pool };
        let at = t("2026-10-01T17:00:00Z");
        let space = separation(
            &repo,
            i,
            s,
            "space",
            "2026-10-01T10:00:00Z",
            "2026-10-01T16:00:00Z",
        )
        .await;
        // The separation is the instance's, but only the choice's session
        // owes the return.
        accepted_choice(&pool, s, space.id).await;
        assert!(repo
            .unreturned_separation(s, i, at)
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            repo.unreturned_separation(sibling, i, at).await.unwrap(),
            None
        );

        // A separation no choice points at, and one a choice that did not
        // end in an accept points at, are not reached.
        let (owner, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let loose = separation(
            &repo,
            i,
            s,
            "loose",
            "2026-10-01T10:00:00Z",
            "2026-10-01T16:00:00Z",
        )
        .await;
        assert_eq!(repo.unreturned_separation(s, i, at).await.unwrap(), None);
        choice_with(&pool, s, loose.id, "declined").await;
        assert_eq!(repo.unreturned_separation(s, i, at).await.unwrap(), None);

        // Only a separation: another kind a choice points at is not one.
        let s2 = another_session(&pool, owner, i).await;
        let away = repo
            .insert(
                &ev(
                    i,
                    s2,
                    "away",
                    AwayFromPhone,
                    "2026-10-01T16:30:00Z",
                    "2026-10-01T16:45:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        accepted_choice(&pool, s2, away.id).await;
        assert_eq!(repo.unreturned_separation(s2, i, at).await.unwrap(), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unreturned_separation_reads_the_newest_inside_the_lookback(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let older = separation(
            &repo,
            i,
            s,
            "older",
            "2026-10-01T10:00:00Z",
            "2026-10-01T16:00:00Z",
        )
        .await;
        accepted_choice(&pool, s, older.id).await;
        // 90 days of lookback, counted from the start.
        assert_eq!(
            repo.unreturned_separation(s, i, t("2026-12-30T09:59:59Z"))
                .await
                .unwrap(),
            Some((older.clone(), false))
        );
        assert_eq!(
            repo.unreturned_separation(s, i, t("2026-12-30T10:00:00Z"))
                .await
                .unwrap(),
            None
        );

        let newer = separation(
            &repo,
            i,
            s,
            "newer",
            "2026-10-05T10:00:00Z",
            "2026-10-05T16:00:00Z",
        )
        .await;
        accepted_choice(&pool, s, newer.id).await;
        assert_eq!(
            repo.unreturned_separation(s, i, t("2026-10-06T00:00:00Z"))
                .await
                .unwrap(),
            Some((newer, false))
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_non_offline_kind_for_this_persona_is_invisible_to_the_query(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let asleep = repo
            .insert(
                &ev(
                    i,
                    s,
                    "napping",
                    Napping,
                    "2026-10-01T02:00:00Z",
                    "2026-10-01T08:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        let shopping = repo
            .insert(
                &ev(
                    i,
                    s,
                    "shopping",
                    OutShopping,
                    "2026-10-01T14:00:00Z",
                    "2026-10-01T16:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        row(&pool, s, "user", "2026-10-01T05:00:00Z", true).await;
        row(&pool, s, "user", "2026-10-01T15:00:00Z", true).await;
        let at = t("2026-10-01T17:00:00Z");
        // For a persona who stayed reachable while shopping, the newest row is not
        // in the query at all, so the older genuine stretch is found.
        assert_eq!(
            repo.unexplained_offline(s, i, at, &kinds()).await.unwrap(),
            Some(asleep)
        );
        // For a female persona the shopping trip is the newest offline stretch.
        assert_eq!(
            repo.unexplained_offline(s, i, at, &female_kinds())
                .await
                .unwrap(),
            Some(shopping)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_preempting_caps_the_running_incident(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let (_, other_i, other_s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let wrote = |e: Option<Inserted>| e.expect("written").event;
        let trip = wrote(
            repo.insert(
                &ev(
                    i,
                    s,
                    "trip",
                    BusinessTrip,
                    "2026-10-01T09:00:00Z",
                    "2026-10-02T09:00:00Z",
                ),
                None,
            )
            .await
            .unwrap(),
        );
        let earlier = wrote(
            repo.insert(
                &ev(
                    i,
                    s,
                    "gaming",
                    Gaming,
                    "2026-10-01T09:30:00Z",
                    "2026-10-01T09:50:00Z",
                ),
                None,
            )
            .await
            .unwrap(),
        );
        wrote(
            repo.insert(
                &ev(
                    i,
                    s,
                    "reading",
                    Reading,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T14:00:00Z",
                ),
                None,
            )
            .await
            .unwrap(),
        );
        let elsewhere = wrote(
            repo.insert(
                &ev(
                    other_i,
                    other_s,
                    "reading",
                    Reading,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T14:00:00Z",
                ),
                None,
            )
            .await
            .unwrap(),
        );

        let space = repo
            .insert_preempting(&ev(
                i,
                s,
                "space",
                TakingSpace,
                "2026-10-01T11:00:00Z",
                "2026-10-01T17:00:00Z",
            ))
            .await
            .unwrap();
        assert_eq!(
            (
                space.kind,
                space.session_id,
                space.started_at,
                space.ends_at,
                space.message_id
            ),
            (
                TakingSpace,
                Some(s),
                t("2026-10-01T11:00:00Z"),
                t("2026-10-01T17:00:00Z"),
                None
            )
        );
        let ends = |k: &str| {
            let k = k.to_string();
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, DateTime<Utc>>(
                    "SELECT ends_at FROM engine.persona_events WHERE session_id = $1 AND event_key = $2",
                )
                .bind(s)
                .bind(k)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        assert_eq!(
            ends("reading").await,
            t("2026-10-01T11:00:00Z"),
            "the running incident is capped at the new one's start"
        );
        assert_eq!(
            ends("trip").await,
            trip.ends_at,
            "a background keeps running"
        );
        assert_eq!(
            ends("gaming").await,
            earlier.ends_at,
            "a finished one is left"
        );
        let other: DateTime<Utc> =
            sqlx::query_scalar("SELECT ends_at FROM engine.persona_events WHERE id = $1")
                .bind(elsewhere.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(other, elsewhere.ends_at, "another instance is untouched");

        let c = repo
            .current(i, None, t("2026-10-01T12:00:00Z"), None)
            .await
            .unwrap();
        assert_eq!(
            (c.foreground.map(|e| e.kind), c.background.map(|e| e.id)),
            (Some(TakingSpace), Some(trip.id)),
            "one incident at a time, the trip underneath"
        );
    }

    /// When the event `id` ends, as stored.
    async fn ends_of(pool: &PgPool, id: Uuid) -> DateTime<Utc> {
        sqlx::query_scalar("SELECT ends_at FROM engine.persona_events WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn end_intimate_after_message_ends_only_what_started_before_the_message(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let sex = repo
            .insert_preempting(&ev(
                i,
                s,
                "sex",
                HavingSexTogether,
                "2026-10-01T10:00:00Z",
                "2026-10-01T11:00:00Z",
            ))
            .await
            .unwrap();
        let at = t("2026-10-01T10:30:00Z");

        let before = row(&pool, s, "user", "2026-10-01T09:59:00Z", false).await;
        assert_eq!(
            repo.end_intimate_after_message(i, before, at)
                .await
                .unwrap(),
            0,
            "a message sent before it started ends nothing"
        );
        assert_eq!(
            repo.end_intimate_after_message(i, Uuid::new_v4(), at)
                .await
                .unwrap(),
            0,
            "nor does a message that is not there"
        );
        assert_eq!(ends_of(&pool, sex.id).await, t("2026-10-01T11:00:00Z"));

        let after = row(&pool, s, "user", "2026-10-01T10:01:00Z", false).await;
        assert_eq!(
            repo.end_intimate_after_message(i, after, at).await.unwrap(),
            1
        );
        assert_eq!(ends_of(&pool, sex.id).await, at);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_chemistry_end_leaves_other_kinds_and_the_background(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let trip = repo
            .insert(
                &ev(
                    i,
                    s,
                    "trip",
                    ShortTrip,
                    "2026-10-01T09:00:00Z",
                    "2026-10-02T09:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .expect("written")
            .event;
        let walk = repo
            .insert_preempting(&ev(
                i,
                s,
                "walk",
                WalkingTogether,
                "2026-10-01T10:00:00Z",
                "2026-10-01T11:00:00Z",
            ))
            .await
            .unwrap();
        let at = t("2026-10-01T10:30:00Z");

        assert_eq!(
            repo.end_intimate_after(i, t("2026-10-01T10:20:00Z"), at)
                .await
                .unwrap(),
            0
        );
        let message = row(&pool, s, "user", "2026-10-01T10:20:00Z", false).await;
        assert_eq!(
            repo.end_intimate_after_message(i, message, at)
                .await
                .unwrap(),
            0
        );
        assert_eq!(ends_of(&pool, walk.id).await, walk.ends_at);
        assert_eq!(ends_of(&pool, trip.id).await, trip.ends_at);
    }

    /// A shower together carries no sexual meaning: a chemistry drop ends a
    /// free dive under way beside it and leaves the shower running.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_chemistry_end_leaves_a_shower_together(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let mut ids = Vec::new();
        for (key, kind) in [("shower", ShoweringTogether), ("dive", FreeDivingTogether)] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
            )
            .bind(i)
            .bind(s)
            .bind(key)
            .bind(kind.as_str())
            .bind(t("2026-10-01T10:00:00Z"))
            .bind(t("2026-10-01T11:00:00Z"))
            .fetch_one(&pool)
            .await
            .unwrap();
            ids.push(id);
        }
        let at = t("2026-10-01T10:30:00Z");

        assert_eq!(
            EventRepo { pool: &pool }
                .end_intimate_after(i, t("2026-10-01T10:20:00Z"), at)
                .await
                .unwrap(),
            1
        );
        assert_eq!(ends_of(&pool, ids[0]).await, t("2026-10-01T11:00:00Z"));
        assert_eq!(ends_of(&pool, ids[1]).await, at);
    }

    /// Spec 2026-12-22-body-wash-and-hot-tub-together-design.md §3: a
    /// chemistry drop ends a body wash and a hot tub under way, and leaves a
    /// shower and a bath running.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_chemistry_drop_ends_a_body_wash_and_not_a_shower(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let ends = t("2026-10-01T10:30:00Z");
        let mut rows = Vec::new();
        for (kind, ended) in [
            (BodyWashingTogether, true),
            (HotTubTogether, true),
            (ShoweringTogether, false),
            (BathingTogether, false),
        ] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $3, $4, $5) RETURNING id",
            )
            .bind(i)
            .bind(s)
            .bind(kind.as_str())
            .bind(t("2026-10-01T10:00:00Z"))
            .bind(ends)
            .fetch_one(&pool)
            .await
            .unwrap();
            rows.push((kind, id, ended));
        }
        let at = t("2026-10-01T10:20:00Z");
        assert_eq!(
            EventRepo { pool: &pool }
                .end_intimate_after(i, t("2026-10-01T10:10:00Z"), at)
                .await
                .unwrap(),
            2
        );
        for (kind, id, ended) in rows {
            let want = if ended { at } else { ends };
            assert_eq!(ends_of(&pool, id).await, want, "{kind:?}");
        }
    }

    /// (events of the instance, rows of the message id).
    async fn counts(pool: &PgPool, instance: Uuid, message_id: Uuid) -> (i64, i64) {
        let events =
            sqlx::query_scalar("SELECT count(*) FROM engine.persona_events WHERE instance_id = $1")
                .bind(instance)
                .fetch_one(pool)
                .await
                .unwrap();
        let messages =
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE id = $1")
                .bind(message_id)
                .fetch_one(pool)
                .await
                .unwrap();
        (events, messages)
    }

    /// While she waits for an answer to an ask, in any session of the
    /// instance, a draw writes nothing: not the event, not its message. The
    /// route's own check only sees an ask that landed before it ran; this is
    /// the one that closes the gap.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_draw_is_refused_while_an_ask_is_pending_in_a_sibling_session(pool: PgPool) {
        use crate::life_choices::{LifeChoiceKind, LifeChoiceRepo};

        let (owner, i, s) = instance_and_session(&pool).await;
        let sibling = another_session(&pool, owner, i).await;
        let (_, other_i, other_s) = instance_and_session(&pool).await;
        let asks = LifeChoiceRepo { pool: &pool };
        let ask = asks
            .insert_ask(
                sibling,
                LifeChoiceKind::AskForSpace,
                Some(3),
                None,
                &message("想先分开"),
            )
            .await
            .unwrap()
            .expect("asked");
        let repo = EventRepo { pool: &pool };
        let now = Utc::now();
        let draw = |instance, session, key| NewEvent {
            instance_id: instance,
            session_id: session,
            event_key: key,
            kind: TempWork,
            started_at: now,
            ends_at: now + chrono::Duration::hours(4),
        };

        let told = message("刚被叫去加班");
        assert!(repo
            .insert(&draw(i, s, "work"), Some(&told))
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            counts(&pool, i, told.id).await,
            (0, 0),
            "no event and no message"
        );
        assert!(
            repo.insert(&draw(other_i, other_s, "work"), None)
                .await
                .unwrap()
                .is_some(),
            "another instance's ask has no say"
        );

        // Answered, or lapsed: the draw goes through again.
        asks.resolve(ask.id, "declined", now)
            .await
            .unwrap()
            .expect("resolved");
        assert!(repo
            .insert(&draw(i, s, "work"), Some(&told))
            .await
            .unwrap()
            .is_some());
        assert_eq!(counts(&pool, i, told.id).await, (1, 1));
        sqlx::query("DELETE FROM engine.persona_events WHERE instance_id = $1")
            .bind(i)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.life_choices SET status = 'pending', resolved_at = NULL, \
                    asked_at = $2 WHERE id = $1",
        )
        .bind(ask.id)
        .bind(now - chrono::Duration::hours(25))
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            repo.insert(&draw(i, s, "work2"), None)
                .await
                .unwrap()
                .is_some(),
            "a lapsed ask does not hold a draw"
        );
    }

    /// An accept in flight (its cap run, its separation written, nothing
    /// committed) is invisible to a draw's guard snapshot. The draw waits for
    /// the instance's lock instead, then reads the committed separation and
    /// lands nothing: one foreground at a time.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_draw_waits_for_an_accept_in_flight_and_then_yields_to_it(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let mut accepting = pool.begin().await.unwrap();
        let space = EventRepo::insert_preempting_in_tx(
            &mut accepting,
            &ev(
                i,
                s,
                "space",
                TakingSpace,
                "2026-10-01T10:00:00Z",
                "2026-10-01T22:00:00Z",
            ),
        )
        .await
        .unwrap();

        let told = message("刚被叫去加班");
        let drawing = tokio::spawn({
            let (pool, told) = (pool.clone(), told.clone());
            async move {
                EventRepo { pool: &pool }
                    .insert(
                        &ev(
                            i,
                            s,
                            "work",
                            TempWork,
                            "2026-10-01T11:00:00Z",
                            "2026-10-01T15:00:00Z",
                        ),
                        Some(&told),
                    )
                    .await
                    .unwrap()
                    .map(|w| w.event.id)
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(
            !drawing.is_finished(),
            "the draw waits for the accept's lock"
        );
        accepting.commit().await.unwrap();

        assert!(
            drawing.await.unwrap().is_none(),
            "and then sees the separation under way"
        );
        assert_eq!(
            counts(&pool, i, told.id).await,
            (1, 0),
            "only the separation; the draw's message went with it"
        );
        let c = EventRepo { pool: &pool }
            .current(i, None, t("2026-10-01T11:00:00Z"), None)
            .await
            .unwrap();
        assert_eq!(c.foreground.map(|e| e.id), Some(space.id));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_scare_is_resolved_where_it_was_told(pool: PgPool) {
        let (owner, i, s) = instance_and_session(&pool).await;
        let elsewhere = another_session(&pool, owner, i).await;
        let repo = EventRepo { pool: &pool };
        let scare = repo
            .insert(
                &ev(
                    i,
                    s,
                    "scare",
                    PeriodScare,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z",
                ),
                Some(&message("月经推迟了好几天")),
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        // Not yet over.
        assert_eq!(
            repo.unresolved_scare(s, i, t("2026-10-01T10:30:00Z"))
                .await
                .unwrap(),
            None
        );
        // Over, in the session that told it; never in another.
        assert_eq!(
            repo.unresolved_scare(s, i, t("2026-10-01T12:00:00Z"))
                .await
                .unwrap(),
            Some(scare.clone())
        );
        assert_eq!(
            repo.unresolved_scare(elsewhere, i, t("2026-10-01T12:00:00Z"))
                .await
                .unwrap(),
            None
        );
        // A reply inside the scare does not resolve it.
        row(&pool, s, "assistant", "2026-10-01T10:40:00Z", false).await;
        assert_eq!(
            repo.unresolved_scare(s, i, t("2026-10-01T12:00:00Z"))
                .await
                .unwrap(),
            Some(scare)
        );
        // The first one after it does.
        row(&pool, s, "assistant", "2026-10-01T11:30:00Z", false).await;
        assert_eq!(
            repo.unresolved_scare(s, i, t("2026-10-01T12:00:00Z"))
                .await
                .unwrap(),
            None
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_image_only_reply_does_not_explain_or_resolve(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        let away = repo
            .insert(
                &ev(
                    i,
                    s,
                    "away",
                    AwayFromPhone,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T12:00:00Z",
                ),
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        let scare = repo
            .insert(
                &ev(
                    i,
                    s,
                    "scare",
                    PeriodScare,
                    "2026-10-01T12:00:00Z",
                    "2026-10-01T13:00:00Z",
                ),
                Some(&message("月经推迟了好几天")),
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        row(&pool, s, "user", "2026-10-01T11:00:00Z", true).await;
        let at = t("2026-10-01T15:00:00Z");
        // An image-only reply after both ends carries no `刚才` line.
        row_with(&pool, s, "assistant", "", "2026-10-01T14:00:00Z", false).await;
        assert_eq!(
            repo.unexplained_offline(s, i, at, &kinds()).await.unwrap(),
            Some(away)
        );
        assert_eq!(repo.unresolved_scare(s, i, at).await.unwrap(), Some(scare));
        // One with text does.
        row_with(&pool, s, "assistant", "刚醒", "2026-10-01T14:30:00Z", false).await;
        assert_eq!(
            repo.unexplained_offline(s, i, at, &kinds()).await.unwrap(),
            None
        );
        assert_eq!(repo.unresolved_scare(s, i, at).await.unwrap(), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_newer_scare_elsewhere_does_not_hide_this_one(pool: PgPool) {
        let (owner, i, s) = instance_and_session(&pool).await;
        let elsewhere = another_session(&pool, owner, i).await;
        let repo = EventRepo { pool: &pool };
        let here = repo
            .insert(
                &ev(
                    i,
                    s,
                    "here",
                    PeriodScare,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z",
                ),
                Some(&message("月经推迟了好几天")),
            )
            .await
            .unwrap()
            .unwrap()
            .event;
        repo.insert(
            &ev(
                i,
                elsewhere,
                "there",
                PregnancyScare,
                "2026-10-01T12:00:00Z",
                "2026-10-01T13:00:00Z",
            ),
            Some(&message("验出两条杠")),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            repo.unresolved_scare(s, i, t("2026-10-01T14:00:00Z"))
                .await
                .unwrap(),
            Some(here)
        );
    }

    /// A `pregnancy_scare` that started and ended inside a late period does
    /// not stand for it: her reply after the first is no reply after the
    /// second (spec 2026-11-24-period-cycle-design.md §6).
    #[sqlx::test(migrations = "./migrations")]
    async fn the_scare_that_ended_last_is_the_one_resolved(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let (late_from, late_to) = (t("2026-03-01T12:00:00Z"), t("2026-03-05T08:00:00Z"));
        let told_late = row(&pool, s, "assistant", "2026-03-01T12:00:00Z", false).await;
        seed(
            &pool,
            span(i, s, "late", PeriodScare, late_from, late_to),
            Some(told_late),
        )
        .await;
        let told_pregnancy = row(&pool, s, "assistant", "2026-03-02T10:00:00Z", false).await;
        seed(
            &pool,
            span(
                i,
                s,
                "pregnancy",
                PregnancyScare,
                t("2026-03-02T10:00:00Z"),
                t("2026-03-02T11:00:00Z"),
            ),
            Some(told_pregnancy),
        )
        .await;
        // After the pregnancy scare ended, before the late period did.
        row(&pool, s, "assistant", "2026-03-03T12:00:00Z", false).await;
        let got = EventRepo { pool: &pool }
            .unresolved_scare(s, i, t("2026-03-05T12:00:00Z"))
            .await
            .unwrap()
            .expect("the late period is unresolved");
        assert_eq!(
            (got.kind, got.started_at, got.ends_at),
            (PeriodScare, late_from, late_to)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn only_false_alarms_are_resolved(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let repo = EventRepo { pool: &pool };
        repo.insert(
            &ev(
                i,
                s,
                "w",
                TempWork,
                "2026-10-01T10:00:00Z",
                "2026-10-01T11:00:00Z",
            ),
            Some(&message("下雨了")),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            repo.unresolved_scare(s, i, t("2026-10-01T12:00:00Z"))
                .await
                .unwrap(),
            None
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ever_sees_rows_older_than_lookback(pool: PgPool) {
        let repo = EventRepo { pool: &pool };
        let (_, a, sa) = instance_and_session(&pool).await;
        let (_, b, _) = instance_and_session(&pool).await;
        let long_ago = Utc::now() - chrono::Duration::days(200);
        repo.insert_preempting(&NewEvent {
            instance_id: a,
            session_id: sa,
            event_key: "k1",
            kind: HavingSex,
            started_at: long_ago,
            ends_at: long_ago + chrono::Duration::hours(1),
        })
        .await
        .unwrap();
        assert!(repo.ever(a, &[HavingSex]).await.unwrap());
        assert!(!repo.ever(a, &[Reading]).await.unwrap());
        assert!(!repo.ever(b, &[HavingSex]).await.unwrap());
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §6.
    #[sqlx::test(migrations = "./migrations")]
    async fn ever_reads_any_of_the_kinds(pool: PgPool) {
        let repo = EventRepo { pool: &pool };
        let (_, a, sa) = instance_and_session(&pool).await;
        let (_, b, _) = instance_and_session(&pool).await;
        assert!(!repo.ever(a, &EventKind::SEX).await.unwrap());
        let then = Utc::now() - chrono::Duration::days(3);
        repo.insert_preempting(&NewEvent {
            instance_id: a,
            session_id: sa,
            event_key: "bed",
            kind: HavingSexTogether,
            started_at: then,
            ends_at: then + chrono::Duration::hours(1),
        })
        .await
        .unwrap();
        assert!(repo.ever(a, &EventKind::SEX).await.unwrap());
        assert!(!repo.ever(a, &[HavingSex, JustHaveSex]).await.unwrap());
        assert!(!repo.ever(b, &EventKind::SEX).await.unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn backgrounds_at_maps_each_instance(pool: PgPool) {
        let repo = EventRepo { pool: &pool };
        let (_, a, sa) = instance_and_session(&pool).await;
        let (_, b, sb) = instance_and_session(&pool).await;
        let (_, c, sc) = instance_and_session(&pool).await;
        let (_, d, sd) = instance_and_session(&pool).await;
        let now = t("2026-10-23T08:00:00Z");
        for e in [
            ev(
                a,
                sa,
                "k1",
                Hospitalized,
                "2026-10-22T08:00:00Z",
                "2026-10-25T08:00:00Z",
            ),
            ev(
                a,
                sa,
                "k2",
                Reading,
                "2026-10-23T07:50:00Z",
                "2026-10-23T09:00:00Z",
            ),
            ev(
                b,
                sb,
                "k3",
                BusinessTrip,
                "2026-10-21T08:00:00Z",
                "2026-10-22T08:00:00Z",
            ),
            ev(
                c,
                sc,
                "k4",
                Sick,
                "2026-10-22T08:00:00Z",
                "2026-10-24T08:00:00Z",
            ),
            ev(
                d,
                sd,
                "k5",
                Busy,
                "2026-10-23T07:00:00Z",
                "2026-10-23T10:00:00Z",
            ),
        ] {
            repo.insert_preempting(&e).await.unwrap();
        }
        let got = repo.backgrounds_at(&[a, b, d], now).await.unwrap();
        assert_eq!(
            got.len(),
            1,
            "only a has a background under way among a, b, d"
        );
        assert_eq!(got[&a].kind, Hospitalized);
    }

    /// The moment the cycle tests read at.
    fn cycle_at() -> DateTime<Utc> {
        t("2026-03-01T12:00:00Z")
    }

    fn hours(n: i64) -> chrono::Duration {
        chrono::Duration::hours(n)
    }

    fn days(n: i64) -> chrono::Duration {
        chrono::Duration::days(n)
    }

    fn span<'a>(
        instance_id: Uuid,
        session_id: Uuid,
        key: &'a str,
        kind: EventKind,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> NewEvent<'a> {
        NewEvent {
            instance_id,
            session_id,
            event_key: key,
            kind,
            started_at: from,
            ends_at: to,
        }
    }

    /// A row written directly, past every guard; `message_id` is the message
    /// that told it.
    async fn seed(pool: &PgPool, e: NewEvent<'_>, message_id: Option<Uuid>) {
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at, message_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(e.instance_id)
        .bind(e.session_id)
        .bind(e.event_key)
        .bind(e.kind.as_str())
        .bind(e.started_at)
        .bind(e.ends_at)
        .bind(message_id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// A three-day `period` row 28 days and an hour before `cycle_at()`, so
    /// its first due moment is an hour before it.
    fn old_anchor(instance_id: Uuid, session_id: Uuid) -> NewEvent<'static> {
        let at = cycle_at();
        span(
            instance_id,
            session_id,
            "anchor",
            Period,
            at - days(28) - hours(1),
            at - days(25) - hours(1),
        )
    }

    /// Spec 2026-11-24-period-cycle-design.md §5, §7.
    #[sqlx::test(migrations = "./migrations")]
    async fn current_reads_the_cycle(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let at = cycle_at();
        seed(&pool, old_anchor(i, s), None).await;
        let repo = EventRepo { pool: &pool };

        let c = repo
            .current(i, None, at, Some(Health::Normal))
            .await
            .unwrap();
        assert_eq!(
            c.cycle,
            Some(CycleEvent {
                kind: Period,
                started_at: at - hours(1),
                ends_at: at - hours(1) + days(3),
                message_id: None,
            })
        );
        assert_eq!(c.background, None);
        assert_eq!(
            c.cycle_rows.period,
            Some(PastEvent {
                kind: Period,
                started_at: at - days(28) - hours(1),
                ends_at: at - days(25) - hours(1),
            })
        );

        let c = repo.current(i, None, at, None).await.unwrap();
        assert_eq!(c.cycle, None);
        assert_eq!(c.cycle_rows, CycleRows::default());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_anchor_row_under_way_is_the_cycle_event(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let at = cycle_at();
        let told = row(&pool, s, "assistant", "2026-03-01T11:00:00Z", false).await;
        seed(
            &pool,
            span(i, s, "period", Period, at - hours(1), at + hours(71)),
            Some(told),
        )
        .await;
        let c = EventRepo { pool: &pool }
            .current(i, None, at, Some(Health::Normal))
            .await
            .unwrap();
        assert_eq!(
            c.cycle,
            Some(CycleEvent {
                kind: Period,
                started_at: at - hours(1),
                ends_at: at + hours(71),
                message_id: Some(told),
            })
        );
        assert_eq!(c.background, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_period_shows_beside_a_trip(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let at = cycle_at();
        seed(&pool, old_anchor(i, s), None).await;
        seed(
            &pool,
            span(i, s, "trip", LongTrip, at - days(1), at + days(5)),
            None,
        )
        .await;
        let c = EventRepo { pool: &pool }
            .current(i, None, at, Some(Health::Normal))
            .await
            .unwrap();
        assert_eq!(c.background.map(|e| e.kind), Some(LongTrip));
        assert_eq!(c.cycle.map(|e| e.kind), Some(Period));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_scare_under_way_is_the_cycle_event(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let at = cycle_at();
        let told = row(&pool, s, "assistant", "2026-02-28T12:00:00Z", false).await;
        seed(
            &pool,
            span(i, s, "anchor", Period, at - days(27), at - days(24)),
            None,
        )
        .await;
        seed(
            &pool,
            span(i, s, "scare", PeriodScare, at - days(1), at + days(3)),
            Some(told),
        )
        .await;
        let repo = EventRepo { pool: &pool };
        let c = repo
            .current(i, None, at, Some(Health::Normal))
            .await
            .unwrap();
        assert_eq!(
            c.cycle,
            Some(CycleEvent {
                kind: PeriodScare,
                started_at: at - days(1),
                ends_at: at + days(3),
                message_id: Some(told),
            })
        );
        assert_eq!(c.foreground, None);
        // Read for a persona with no cycle, the scare lands in no slot.
        let c = repo.current(i, None, at, None).await.unwrap();
        assert_eq!((c.foreground, c.background, c.cycle), (None, None, None));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn current_reads_the_cycle_at_the_message(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let at = cycle_at();
        seed(&pool, old_anchor(i, s), None).await;
        // A newer anchor, started after the message's moment.
        seed(
            &pool,
            span(i, s, "newer", Period, at - hours(1), at + hours(71)),
            None,
        )
        .await;
        let then = row(&pool, s, "user", "2026-02-19T12:00:00Z", false).await;
        let c = EventRepo { pool: &pool }
            .current(i, Some(then), at, Some(Health::Normal))
            .await
            .unwrap();
        assert_eq!(c.cycle, None);
        assert_eq!(c.at, at - days(10));
        assert_eq!(
            c.cycle_rows.period.map(|p| p.started_at),
            Some(at - days(28) - hours(1)),
            "the anchor is the newest row started by the moment"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_scare_under_way_blocks_no_write(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let at = cycle_at();
        seed(
            &pool,
            span(i, s, "scare", PeriodScare, at - days(1), at + days(3)),
            None,
        )
        .await;
        let repo = EventRepo { pool: &pool };
        let sick = repo
            .insert(&span(i, s, "sick", Sick, at, at + days(2)), None)
            .await
            .unwrap();
        assert!(sick.is_some(), "a background lands during a scare");
        let reading = repo
            .insert(
                &span(i, s, "reading", Reading, at + hours(1), at + hours(2)),
                None,
            )
            .await
            .unwrap();
        assert!(reading.is_some(), "an incident lands during a scare");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_preempting_write_leaves_a_scare_running(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let at = cycle_at();
        seed(
            &pool,
            span(i, s, "scare", PeriodScare, at - days(1), at + days(3)),
            None,
        )
        .await;
        seed(
            &pool,
            span(
                i,
                s,
                "reading",
                Reading,
                at - chrono::Duration::minutes(30),
                at + chrono::Duration::minutes(30),
            ),
            None,
        )
        .await;
        let mut tx = pool.begin().await.unwrap();
        EventRepo::end_foreground_in_tx(&mut tx, i, at)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let ends = |key: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, DateTime<Utc>>(
                    "SELECT ends_at FROM engine.persona_events WHERE session_id = $1 AND event_key = $2",
                )
                .bind(s)
                .bind(key)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        assert_eq!(ends("reading").await, at);
        assert_eq!(ends("scare").await, at + days(3));
    }

    /// Spec 2026-11-24-period-cycle-design.md §7, "Not the world system".
    #[sqlx::test(migrations = "./migrations")]
    async fn backgrounds_at_leaves_period_out(pool: PgPool) {
        let (_, a, sa) = instance_and_session(&pool).await;
        let (_, b, sb) = instance_and_session(&pool).await;
        let at = cycle_at();
        seed(
            &pool,
            span(a, sa, "period", Period, at - hours(1), at + hours(71)),
            None,
        )
        .await;
        seed(
            &pool,
            span(b, sb, "sick", Sick, at - days(1), at + days(1)),
            None,
        )
        .await;
        let got = EventRepo { pool: &pool }
            .backgrounds_at(&[a, b], at)
            .await
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[&b].kind, Sick);
    }

    // ---- "Just woke" (spec 2026-11-28-dessert-soup-taste-habits-mean-and-
    // drowsy-tones-design.md §7.1) ----

    const WOKE_AT: &str = "2026-11-28T12:00:00Z";

    async fn woke(pool: &PgPool, s: Uuid, i: Uuid) -> bool {
        EventRepo { pool }
            .just_woke(s, i, t(WOKE_AT))
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn she_just_woke_until_her_first_line(pool: PgPool) {
        for kind in [AsleepTogether, HavingSexTogether] {
            let (_, i, s) = instance_and_session(&pool).await;
            let e = ev(
                i,
                s,
                "k",
                kind,
                "2026-11-28T08:00:00Z",
                "2026-11-28T11:00:00Z",
            );
            seed(&pool, e, None).await;
            assert!(woke(&pool, s, i).await, "{kind:?}");
            row(&pool, s, "assistant", "2026-11-28T11:30:00Z", false).await;
            assert!(!woke(&pool, s, i).await, "{kind:?}: her line used it up");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_blank_line_a_user_row_or_a_line_before_the_end_does_not_count(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "k",
            AsleepTogether,
            "2026-11-28T08:00:00Z",
            "2026-11-28T11:00:00Z",
        );
        seed(&pool, e, None).await;
        row_with(&pool, s, "assistant", "  ", "2026-11-28T11:10:00Z", false).await;
        row_with(&pool, s, "user", "醒了吗", "2026-11-28T11:20:00Z", false).await;
        row(&pool, s, "assistant", "2026-11-28T10:59:59Z", false).await;
        row(&pool, s, "assistant", "2026-11-28T11:00:00Z", false).await;
        assert!(woke(&pool, s, i).await);
    }

    /// The read has an upper bound: a row stamped after the turn's own moment
    /// is not yet said.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_row_after_the_turn_s_moment_does_not_count(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "k",
            AsleepTogether,
            "2026-11-28T08:00:00Z",
            "2026-11-28T11:00:00Z",
        );
        seed(&pool, e, None).await;
        row(&pool, s, "assistant", "2026-11-28T12:00:01Z", false).await;
        assert!(woke(&pool, s, i).await);
        row(&pool, s, "assistant", "2026-11-28T12:00:00Z", false).await;
        assert!(
            !woke(&pool, s, i).await,
            "a row at the moment itself is said"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn still_asleep_is_not_awake(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "k",
            AsleepTogether,
            "2026-11-28T11:00:00Z",
            "2026-11-28T13:00:00Z",
        );
        seed(&pool, e, None).await;
        assert!(!woke(&pool, s, i).await);
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "k",
            AsleepTogether,
            "2026-11-28T12:30:00Z",
            "2026-11-28T13:00:00Z",
        );
        seed(&pool, e, None).await;
        assert!(!woke(&pool, s, i).await, "one that has not started yet");
    }

    /// An event that starts after the turn's own moment is not the newest
    /// one for that turn: it does not hide the one she just woke from.
    #[sqlx::test(migrations = "./migrations")]
    async fn one_that_starts_after_the_turn_s_moment_hides_nothing(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "a",
            AsleepTogether,
            "2026-11-28T08:00:00Z",
            "2026-11-28T11:00:00Z",
        );
        seed(&pool, e, None).await;
        let e = ev(
            i,
            s,
            "b",
            HavingSexTogether,
            "2026-11-28T12:00:01Z",
            "2026-11-28T13:00:00Z",
        );
        seed(&pool, e, None).await;
        assert!(woke(&pool, s, i).await);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn twelve_hours_is_the_bound(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "k",
            AsleepTogether,
            "2026-11-27T22:00:00Z",
            "2026-11-28T00:00:00Z",
        );
        seed(&pool, e, None).await;
        assert!(woke(&pool, s, i).await, "exactly twelve hours");
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "k",
            AsleepTogether,
            "2026-11-27T22:00:00Z",
            "2026-11-27T23:59:59Z",
        );
        seed(&pool, e, None).await;
        assert!(!woke(&pool, s, i).await, "a second more");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_newest_one_decides(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "a",
            AsleepTogether,
            "2026-11-28T08:00:00Z",
            "2026-11-28T10:00:00Z",
        );
        seed(&pool, e, None).await;
        let e = ev(
            i,
            s,
            "b",
            HavingSexTogether,
            "2026-11-28T11:30:00Z",
            "2026-11-28T12:30:00Z",
        );
        seed(&pool, e, None).await;
        assert!(!woke(&pool, s, i).await, "the newer one is still under way");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn another_kind_or_another_session_is_not_hers(pool: PgPool) {
        let (owner, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "a",
            Napping,
            "2026-11-28T08:00:00Z",
            "2026-11-28T11:00:00Z",
        );
        seed(&pool, e, None).await;
        assert!(!woke(&pool, s, i).await, "asleep alone");
        let sibling = another_session(&pool, owner, i).await;
        let e = ev(
            i,
            sibling,
            "b",
            AsleepTogether,
            "2026-11-28T08:00:00Z",
            "2026-11-28T11:00:00Z",
        );
        seed(&pool, e, None).await;
        assert!(!woke(&pool, s, i).await, "the sibling session's");
        assert!(woke(&pool, sibling, i).await);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn one_cut_short_counts(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        let e = ev(
            i,
            s,
            "k",
            AsleepTogether,
            "2026-11-28T11:00:00Z",
            "2026-11-28T15:00:00Z",
        );
        seed(&pool, e, None).await;
        sqlx::query("UPDATE engine.persona_events SET ends_at = $2 WHERE session_id = $1")
            .bind(s)
            .bind(t("2026-11-28T11:50:00Z"))
            .execute(&pool)
            .await
            .unwrap();
        assert!(woke(&pool, s, i).await);
    }

    // ── The middle ground (spec 2027-01-02-middle-ground-events-and-four-
    //    draw-changes-design.md §5) ──────────────────────────────────────

    /// A row of `kind` written straight into the table, keyed by its kind.
    async fn laid(pool: &PgPool, (i, s): (Uuid, Uuid), kind: EventKind, from: &str, to: &str) {
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, $3, $3, $4, $5)",
        )
        .bind(i)
        .bind(s)
        .bind(kind.as_str())
        .bind(t(from))
        .bind(t(to))
        .execute(pool)
        .await
        .unwrap();
    }

    /// The instance's rows, oldest first: (kind, ends_at).
    async fn ends_by_kind(pool: &PgPool, i: Uuid) -> Vec<(String, DateTime<Utc>)> {
        sqlx::query_as(
            "SELECT kind, ends_at FROM engine.persona_events \
              WHERE instance_id = $1 ORDER BY started_at, id",
        )
        .bind(i)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    const TRIP: (&str, &str) = ("2026-10-01T08:00:00Z", "2026-10-02T08:00:00Z");
    const MORNING: (&str, &str) = ("2026-10-01T09:00:00Z", "2026-10-01T13:00:00Z");

    #[sqlx::test(migrations = "./migrations")]
    async fn a_together_row_over_a_lone_middle_ground_event_leaves_it_running(pool: PgPool) {
        for middle in [TempWork, WatchingShow, WantToGoOut, WantToGoHome, Breakup] {
            let (_, i, s) = instance_and_session(&pool).await;
            laid(&pool, (i, s), middle, MORNING.0, MORNING.1).await;
            place(
                &pool,
                (i, s),
                json!({"type": "hike_together", "response": "accept"}),
                HikingTogether,
                "2026-10-01T10:00:00Z",
                "2026-10-01T10:30:00Z",
            )
            .await;
            assert_eq!(
                ends_by_kind(&pool, i).await,
                vec![
                    (middle.as_str().to_string(), t(MORNING.1)),
                    ("hiking_together".to_string(), t("2026-10-01T10:30:00Z")),
                ],
                "{middle:?}"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_temp_work_during_a_trip_is_guarded_like_a_vehicle(pool: PgPool) {
        for (placed, action) in [
            (HavingSexTogether, "sex_together"),
            (CustomTogether, "custom_together"),
        ] {
            let (_, i, s) = instance_and_session(&pool).await;
            laid(&pool, (i, s), BusinessTrip, TRIP.0, TRIP.1).await;
            laid(&pool, (i, s), TempWork, MORNING.0, MORNING.1).await;
            place(
                &pool,
                (i, s),
                json!({"type": action, "response": "accept"}),
                placed,
                "2026-10-01T10:00:00Z",
                "2026-10-01T10:30:00Z",
            )
            .await;
            assert_eq!(
                ends_by_kind(&pool, i).await,
                vec![
                    ("business_trip".to_string(), t(TRIP.1)),
                    ("temp_work".to_string(), t(MORNING.1)),
                    (
                        placed.as_str().to_string(),
                        t("2026-10-01T10:00:00Z") + BESIDE_A_GUARDED_EVENT
                    ),
                ],
                "{placed:?}"
            );
            let now = EventRepo { pool: &pool }
                .current(i, None, t("2026-10-01T10:00:00.500Z"), None)
                .await
                .unwrap();
            assert_eq!(now.foreground.map(|e| e.kind), Some(TempWork), "{placed:?}");
            assert_eq!(now.background.map(|e| e.kind), Some(BusinessTrip));
        }
        let (_, i, s) = instance_and_session(&pool).await;
        laid(&pool, (i, s), BusinessTrip, TRIP.0, TRIP.1).await;
        laid(&pool, (i, s), TempWork, MORNING.0, MORNING.1).await;
        place(
            &pool,
            (i, s),
            json!({"type": "jog_together", "response": "accept"}),
            JoggingTogether,
            "2026-10-01T10:00:00Z",
            "2026-10-01T10:30:00Z",
        )
        .await;
        assert_eq!(
            ends_by_kind(&pool, i).await,
            vec![
                ("business_trip".to_string(), t(TRIP.1)),
                ("temp_work".to_string(), t(MORNING.1)),
            ]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_watching_show_during_a_trip_is_ended_by_a_together_row(pool: PgPool) {
        let (_, i, s) = instance_and_session(&pool).await;
        laid(&pool, (i, s), ShortTrip, TRIP.0, TRIP.1).await;
        laid(&pool, (i, s), WatchingShow, MORNING.0, MORNING.1).await;
        place(
            &pool,
            (i, s),
            json!({"type": "jog_together", "response": "accept"}),
            JoggingTogether,
            "2026-10-01T10:00:00Z",
            "2026-10-01T10:30:00Z",
        )
        .await;
        assert_eq!(
            ends_by_kind(&pool, i).await,
            vec![
                ("short_trip".to_string(), t(TRIP.1)),
                ("watching_show".to_string(), t("2026-10-01T10:00:00Z")),
                ("jogging_together".to_string(), t("2026-10-01T10:30:00Z")),
            ]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ending_what_she_is_doing_spares_a_temp_work(pool: PgPool) {
        let at = "2026-10-01T10:00:00Z";
        // (the incident, whether a trip is under way, whether it is ended)
        for (kind, trip, ended) in [
            (TempWork, false, false),
            (TempWork, true, false),
            (WatchingShow, false, false),
            (WatchingShow, true, true),
            (Reading, false, true),
        ] {
            let (_, i, s) = instance_and_session(&pool).await;
            if trip {
                laid(&pool, (i, s), BusinessTrip, TRIP.0, TRIP.1).await;
            }
            laid(&pool, (i, s), kind, MORNING.0, MORNING.1).await;
            let mut tx = pool.begin().await.unwrap();
            EventRepo::end_foreground_in_tx(&mut tx, i, t(at))
                .await
                .unwrap();
            tx.commit().await.unwrap();
            let rows = ends_by_kind(&pool, i).await;
            let row = rows.iter().find(|r| r.0 == kind.as_str()).unwrap();
            let want = if ended { t(at) } else { t(MORNING.1) };
            assert_eq!(row.1, want, "{kind:?} trip {trip}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn taken_away_ends_a_temp_work_only_during_a_background(pool: PgPool) {
        for trip in [true, false] {
            let (_, i, s) = instance_and_session(&pool).await;
            if trip {
                laid(&pool, (i, s), BusinessTrip, TRIP.0, TRIP.1).await;
            }
            laid(&pool, (i, s), TempWork, MORNING.0, MORNING.1).await;
            EventRepo { pool: &pool }
                .insert_preempting(&ev(
                    i,
                    s,
                    "away",
                    TakenAway,
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T22:00:00Z",
                ))
                .await
                .unwrap();
            let rows = ends_by_kind(&pool, i).await;
            let work = rows.iter().find(|r| r.0 == "temp_work").unwrap();
            let want = if trip {
                t("2026-10-01T10:00:00Z")
            } else {
                t(MORNING.1)
            };
            assert_eq!(work.1, want, "trip {trip}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_drawn_event_lands_over_a_middle_ground_event_with_room_behind(pool: PgPool) {
        // (what is under way, what is drawn, whether it is written)
        let cases: [(&[EventKind], EventKind, bool); 9] = [
            (&[TempWork], Reading, true),
            (&[BusinessTrip, TempWork], Reading, false),
            (&[OnAPlane], Reading, false),
            (&[TempWork], BusinessTrip, true),
            (&[TempWork, Gaming], BusinessTrip, false),
            (&[TempWork], WatchingShow, false),
            (&[OnAPlane], BusinessTrip, false),
            // A background that would have ruled her work out does not start
            // over it, whatever a draw read before her work was written.
            (&[TempWork], Hospitalized, false),
            (&[WantToGoOut], Hospitalized, true),
        ];
        for (under_way, drawn, written) in cases {
            let (_, i, s) = instance_and_session(&pool).await;
            for kind in under_way {
                let (from, to) = if kind.is_background() { TRIP } else { MORNING };
                laid(&pool, (i, s), *kind, from, to).await;
            }
            let got = EventRepo { pool: &pool }
                .insert(
                    &ev(
                        i,
                        s,
                        "draw:1",
                        drawn,
                        "2026-10-01T10:00:00Z",
                        "2026-10-01T11:00:00Z",
                    ),
                    None,
                )
                .await
                .unwrap();
            assert_eq!(got.is_some(), written, "{drawn:?} over {under_way:?}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn current_reads_the_middle_ground(pool: PgPool) {
        let at = |pool: &PgPool, i: Uuid, when: &str| {
            let pool = pool.clone();
            let when = t(when);
            async move {
                let c = EventRepo { pool: &pool }
                    .current(i, None, when, None)
                    .await
                    .unwrap();
                (
                    c.foreground.map(|e| e.kind),
                    c.together.map(|e| e.kind),
                    c.background.map(|e| e.kind),
                )
            }
        };
        // An offline incident over her work: she is napping.
        let (_, i, s) = instance_and_session(&pool).await;
        laid(&pool, (i, s), TempWork, MORNING.0, MORNING.1).await;
        laid(
            &pool,
            (i, s),
            Napping,
            "2026-10-01T10:00:00Z",
            "2026-10-01T11:00:00Z",
        )
        .await;
        assert_eq!(
            at(&pool, i, "2026-10-01T09:30:00Z").await,
            (Some(TempWork), None, None),
            "before the nap"
        );
        assert_eq!(
            at(&pool, i, "2026-10-01T10:30:00Z").await,
            (Some(Napping), None, Some(TempWork))
        );
        assert_eq!(
            at(&pool, i, "2026-10-01T11:30:00Z").await,
            (Some(TempWork), None, None),
            "the nap over"
        );
        // The incident outlives the work behind it.
        let (_, i, s) = instance_and_session(&pool).await;
        laid(
            &pool,
            (i, s),
            TempWork,
            "2026-10-01T09:00:00Z",
            "2026-10-01T10:30:00Z",
        )
        .await;
        laid(
            &pool,
            (i, s),
            Reading,
            "2026-10-01T10:00:00Z",
            "2026-10-01T12:00:00Z",
        )
        .await;
        assert_eq!(
            at(&pool, i, "2026-10-01T11:00:00Z").await,
            (Some(Reading), None, None)
        );
        // A together row in its cooldown.
        let (_, i, s) = instance_and_session(&pool).await;
        laid(&pool, (i, s), TempWork, MORNING.0, MORNING.1).await;
        laid(
            &pool,
            (i, s),
            HikingTogether,
            "2026-10-01T10:00:00Z",
            "2026-10-01T10:30:00Z",
        )
        .await;
        assert_eq!(
            at(&pool, i, "2026-10-01T10:10:00Z").await,
            (None, Some(HikingTogether), Some(TempWork))
        );
        assert_eq!(
            at(&pool, i, "2026-10-01T10:40:00Z").await,
            (Some(TempWork), None, None)
        );
        // A background that came after it brings it to the front.
        let (_, i, s) = instance_and_session(&pool).await;
        laid(&pool, (i, s), TempWork, MORNING.0, MORNING.1).await;
        laid(
            &pool,
            (i, s),
            BusinessTrip,
            "2026-10-01T09:30:00Z",
            "2026-10-02T09:30:00Z",
        )
        .await;
        assert_eq!(
            at(&pool, i, "2026-10-01T10:00:00Z").await,
            (Some(TempWork), None, Some(BusinessTrip))
        );
    }
}
