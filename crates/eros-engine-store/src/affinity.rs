// SPDX-License-Identifier: AGPL-3.0-only
//! Affinity row persistence + graded-turn event recording.
//!
//! Domain math (the 3.0 grade pipeline, label inference) lives in
//! `eros_engine_core::affinity`. This module strictly handles I/O.

use chrono::{DateTime, Utc};
use eros_engine_core::affinity::{
    grade_turn, grade_weighted, scale_positive_line_deltas, Affinity, AffinityDeltas, AffinityLine,
    AffinityTuning, AxisGrades, EndpointLevelReads, PendingDeltas, TurnLabelChanges,
};
use eros_engine_core::affinity_window::{grade_windowed, LineTurn};
use eros_engine_core::relationship::{Relationship, RelationshipStatus};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

/// Direct row mapping for `companion_affinity`. Converts to/from the
/// domain `Affinity` via [`AffinityRow::into_domain`].
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AffinityRow {
    pub id: Uuid,
    pub session_id: Uuid,
    pub user_id: Uuid,
    pub instance_id: Uuid,
    pub warmth: f64,
    pub trust: f64,
    pub intrigue: f64,
    pub intimacy: f64,
    pub patience: f64,
    pub tension: f64,
    /// Judge's last absolute endpoint levels (1..=3, migration 0048).
    pub warmth_grade: i16,
    pub patience_grade: i16,
    pub ghost_streak: i32,
    pub last_ghost_at: Option<DateTime<Utc>>,
    pub total_ghosts: i32,
    /// LLM-written [feelings] clause (migration 0062). NULL = never summarized.
    pub feeling_clause: Option<String>,
    pub feeling_clause_at: Option<DateTime<Utc>>,
    // `bond_tier` / `chem_tier` (migration 0049) are deliberately absent: this
    // struct is populated by `SELECT *`, and sqlx's derived FromRow ignores
    // columns it has no field for. Engine code always holds the score and
    // derives the tier through `Affinity::bond_tier_signed`; reading back its own
    // projection would be a round-trip for nothing and would expose it to rows
    // written by an older engine. Those columns exist for SQL consumers that
    // cannot call Rust.
    /// Threshold-gate balance (migration 0043). NULL = all-zero.
    pub pending_deltas: Option<serde_json::Value>,
    /// The pair's relationship status, a wire key of `RelationshipStatus`
    /// (migration 0088).
    pub relationship_status: String,
    /// When the cold war began; NULL = none is on (migration 0088).
    pub cold_war_since: Option<DateTime<Utc>>,
    /// What she makes of the user as a person, -1..=1 (migration 0099).
    pub goodwill: f64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The two stored relationship columns as a [`Relationship`].
fn relationship_of(status: &str, cold_war_since: Option<DateTime<Utc>>) -> Relationship {
    Relationship {
        status: RelationshipStatus::parse(status)
            .expect("companion_affinity_relationship_status_check (0088)"),
        cold_war_since,
    }
}

impl AffinityRow {
    pub fn into_domain(self) -> Affinity {
        Affinity {
            id: self.id,
            session_id: self.session_id,
            user_id: self.user_id,
            instance_id: self.instance_id,
            warmth: self.warmth,
            trust: self.trust,
            intrigue: self.intrigue,
            intimacy: self.intimacy,
            patience: self.patience,
            tension: self.tension,
            warmth_grade: self.warmth_grade,
            patience_grade: self.patience_grade,
            ghost_streak: self.ghost_streak,
            last_ghost_at: self.last_ghost_at,
            total_ghosts: self.total_ghosts,
            feeling_clause: self.feeling_clause,
            feeling_clause_at: self.feeling_clause_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
            relationship: relationship_of(&self.relationship_status, self.cold_war_since),
            goodwill: self.goodwill,
        }
    }
}

pub fn to_domain(row: AffinityRow) -> Affinity {
    row.into_domain()
}

/// `companion_affinity` joined to its instance's genome, as read by
/// [`AffinityRepo::list_for_user`].
#[derive(Debug, sqlx::FromRow)]
struct UserAffinityRow {
    #[sqlx(flatten)]
    affinity: AffinityRow,
    genome_id: Option<Uuid>,
}

/// One entry of a user's affinity list: the relationship plus the genome it is
/// with. `genome_id` is `None` for a BYOC relationship, which a client keys on
/// `affinity.instance_id`.
#[derive(Debug, Clone)]
pub struct UserAffinity {
    pub affinity: Affinity,
    pub genome_id: Option<Uuid>,
}

/// Point-in-time snapshot written to `companion_affinity_events.state_before` /
/// `state_after` (migration 0049). Carries the derived values (`bond`,
/// `chemistry`, both tiers) alongside the axes on purpose: an audit row is
/// immutable and must record what the tier WAS under the thresholds in force at
/// the time, which a later re-derivation cannot reproduce once they move.
///
/// `updated_at` and the ghost counters are in here for the same reason. A ghost
/// moves no axis, so without them its two snapshots would be identical and
/// would read as "nothing happened" — while the operation has in fact reset the
/// decay clock, which silently forgives however much absence had accrued. An
/// audit row that asserts no change across a real change is worse than one that
/// says nothing, so the fields that did move are recorded.
fn state_snapshot(a: &Affinity) -> serde_json::Value {
    serde_json::json!({
        "warmth": a.warmth,
        "trust": a.trust,
        "intrigue": a.intrigue,
        "intimacy": a.intimacy,
        "patience": a.patience,
        "tension": a.tension,
        "bond": a.bond_score(),
        "chemistry": a.chemistry_score(),
        "bond_tier": a.bond_tier_signed(),
        "chem_tier": a.chem_tier_signed(),
        "warmth_grade": a.warmth_grade,
        "patience_grade": a.patience_grade,
        "goodwill": a.goodwill,
        "ghost_streak": a.ghost_streak,
        "total_ghosts": a.total_ghosts,
        "updated_at": a.updated_at,
    })
}

/// One affinity event row joined to its session. `id` is the stable,
/// unique freshness/dedup key (created_at is not unique under same-now() ties).
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AffinityEventRow {
    pub id: Uuid,
    pub event_type: String,
    pub deltas: serde_json::Value,                   // raw, pre-decay
    pub effective_deltas: Option<serde_json::Value>, // committed (NULL pre-0014)
    pub label_changes: Option<serde_json::Value>,    // per-turn tier transition (NULL = none)
    pub effective_line_deltas: Option<serde_json::Value>, // exact {bond,chemistry} per-turn delta (NULL pre-migration)
    /// Post-decay/pre-delta state (migration 0049). NULL on pre-4.1 rows.
    pub state_before: Option<serde_json::Value>,
    /// Post-turn state (migration 0049). NULL on pre-4.1 rows.
    pub state_after: Option<serde_json::Value>,
    /// The user message that drove this turn (migration 0056). NULL on
    /// `proactive` / `time_decay` rows and on rows written before 0056.
    pub user_message_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// The endpoints of one judged turn: the `warmth` and `patience` its
/// affinity evaluation committed (spec 2026-10-30 §4.3), and the judge's own
/// patience level (`patience_grade`, 1..=3, spec 2026-11-23-affinity-50 §6.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JudgedEndpoints {
    pub warmth: f64,
    pub patience: f64,
    /// The level the judge read, not the derived `patience`. A turn written
    /// before the snapshot carried it reads as the middle level, 2.
    pub patience_grade: i16,
}

/// The `message` event a line was last judged on over its window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LastClose {
    pub event_id: Uuid,
    /// When the turn's user message was sent; the event's `created_at` when it
    /// has none.
    pub at: DateTime<Utc>,
}

/// Where each line's window starts; `None` = at the session's start.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LastCloses {
    pub bond: Option<LastClose>,
    pub chemistry: Option<LastClose>,
}

/// One earlier `message` event of the stretch, with the user row it answers.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowEvent {
    /// Dated like [`LastClose::at`].
    pub at: DateTime<Utc>,
    /// The judge's generation came back and the evaluation was not skipped.
    pub judged: bool,
    /// `context.nudged`, empty when absent.
    pub nudged: Vec<String>,
    /// The user row's content and metadata.
    pub user_message: Option<(String, Option<serde_json::Value>)>,
}

/// What moved a relationship, as the `relationship` event records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationshipCause {
    /// Her life choice, answered by the user: its id goes in the event's
    /// `context` as `choice_id`.
    Choice(Uuid),
    /// The user's own ask, judged on this message: the event's
    /// `user_message_id`.
    UserMessage(Uuid),
    /// The judged-turn streak: nothing to point at.
    Streak,
}

/// What [`AffinityRepo::write_relationship_in_tx`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelationshipWrite {
    /// Whether the row and its `relationship` event were written.
    pub wrote: bool,
    /// Whether an accepted break-up carried the felt chemistry tier down
    /// (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §2); `false` on every other write.
    pub chem_fell: bool,
}

/// A date's one verdict, as settlement hands it to
/// [`AffinityRepo::persist_activity_in_tx`] (spec
/// 2026-11-12-activity-sub-session-design.md §6.3–6.4).
#[derive(Debug, Clone)]
pub struct ActivityVerdict<'a> {
    pub activity_id: Uuid,
    /// The judge's grades for the date as a whole.
    pub grades: AxisGrades,
    /// The judge's absolute endpoint reads; a `None` holds the stored level.
    pub levels: EndpointLevelReads,
    /// How many turns the verdict is worth (`AffinityTuning::activity_weight`).
    pub weight: f64,
    /// The date's substantive turns, recorded beside `weight`.
    pub turns: i64,
    /// The judge's `reason`, recorded on the event.
    pub reason: &'a str,
    /// Demo boost on positive grades; 1.0 = none.
    pub boost: f64,
    /// The cold-war scale on positive line deltas; 1.0 = none.
    pub growth_scale: f64,
    pub generation_id: Option<&'a str>,
    pub llm_attempts: Option<serde_json::Value>,
    pub gateway_errors: Option<serde_json::Value>,
    /// Dates the `tier_reached` rows the settlement writes; UTC when `None`.
    pub journal_tz: Option<chrono_tz::Tz>,
}

/// One turn whose lines are judged over several turns, as
/// [`AffinityRepo::persist_windowed_turn`] takes it (spec
/// 2026-12-24-affinity-52-design.md §4–§6). The fields it shares with
/// [`AffinityRepo::persist_with_event`] mean the same there. A turn graded
/// `Alone` has it on both lines: the event's `graded_alone` marks the whole
/// row, so neither line's grades on it read as a close.
#[derive(Debug, Clone)]
pub struct WindowedTurn<'a> {
    /// `None`: no verdict (skipped, failed, malformed). Both lines are then held.
    pub grades: Option<AxisGrades>,
    pub bond: LineTurn,
    pub chemistry: LineTurn,
    /// The closes the caller planned from, checked again under the lock.
    pub closes: LastCloses,
    /// The engine's rule deltas, without those the window has already taken.
    pub nudges: &'a AffinityDeltas,
    pub growth_scale: f64,
    pub levels: EndpointLevelReads,
    pub event_type: &'a str,
    pub context: serde_json::Value,
    pub generation_id: Option<&'a str>,
    pub llm_attempts: Option<serde_json::Value>,
    pub gateway_errors: Option<serde_json::Value>,
    pub user_message_id: Option<Uuid>,
    pub tier_drop: &'a [AffinityLine],
    pub journal_tz: Option<chrono_tz::Tz>,
}

/// One event's exact per-line delta, from the floored before/after scores:
/// the `effective_line_deltas` column.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LineDeltas {
    pub bond: f64,
    pub chemistry: f64,
}

/// What one affinity event committed: its six-axis effective deltas, the
/// exact per-line deltas, and the tiers it moved (`None` when none moved).
#[derive(Debug, Clone, PartialEq)]
pub struct EventDeltas {
    pub effective: AffinityDeltas,
    pub lines: LineDeltas,
    pub label_changes: Option<TurnLabelChanges>,
}

impl EventDeltas {
    /// From an event's `effective_deltas`, `effective_line_deltas` and
    /// `label_changes` columns. `None` when either of the first two is
    /// missing or unreadable; an unreadable `label_changes` reads as no tier
    /// moved.
    pub(crate) fn from_columns(
        effective: Option<serde_json::Value>,
        lines: Option<serde_json::Value>,
        label_changes: Option<serde_json::Value>,
    ) -> Option<Self> {
        Some(Self {
            effective: serde_json::from_value(effective?).ok()?,
            lines: serde_json::from_value(lines?).ok()?,
            label_changes: label_changes.and_then(|v| serde_json::from_value(v).ok()),
        })
    }
}

pub struct AffinityRepo<'a> {
    pub pool: &'a PgPool,
}

/// The one SELECT behind `AffinityRepo::load` and `load_or_create_on`.
async fn load_on<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    session_id: Uuid,
) -> Result<Option<Affinity>, sqlx::Error> {
    let row = sqlx::query_as::<_, AffinityRow>(
        "SELECT * FROM engine.companion_affinity WHERE session_id = $1",
    )
    .bind(session_id)
    .fetch_optional(executor)
    .await?;
    Ok(row.map(AffinityRow::into_domain))
}

/// The query behind [`AffinityRepo::last_closes`], on a connection so a write
/// can repeat it under the row lock. A line's close is its newest `message`
/// event with a grade for the line's axis that was not judged alone.
pub(crate) async fn last_closes_on(
    conn: &mut sqlx::PgConnection,
    session_id: Uuid,
) -> Result<LastCloses, sqlx::Error> {
    let mut closes = [None; 2];
    for (close, axis) in closes.iter_mut().zip(["trust", "intimacy"]) {
        *close = sqlx::query_as::<_, (Uuid, DateTime<Utc>)>(
            "SELECT e.id, COALESCE(u.sent_at, e.created_at) \
               FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity a ON a.id = e.affinity_id \
               LEFT JOIN engine.chat_messages u ON u.id = e.user_message_id \
              WHERE a.session_id = $1 \
                AND e.event_type = 'message' \
                AND e.context->'grades' ? $2 \
                AND NOT e.context ? 'graded_alone' \
              ORDER BY e.created_at DESC, e.id DESC \
              LIMIT 1",
        )
        .bind(session_id)
        .bind(axis)
        .fetch_optional(&mut *conn)
        .await?
        .map(|(event_id, at)| LastClose { event_id, at });
    }
    let [bond, chemistry] = closes;
    Ok(LastCloses { bond, chemistry })
}

/// The load-then-insert behind `AffinityRepo::load_or_create` and
/// `load_or_create_if_live`.
async fn load_or_create_on(
    conn: &mut sqlx::PgConnection,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
) -> Result<Affinity, sqlx::Error> {
    if let Some(existing) = load_on(&mut *conn, session_id).await? {
        return Ok(existing);
    }

    // `session_id` is UNIQUE (migration 0002): a concurrent caller may
    // win the insert between our load above and here, so DO NOTHING
    // on conflict rather than erroring, and fall back to a load for the
    // winner's row.
    let row = sqlx::query_as::<_, AffinityRow>(
        "INSERT INTO engine.companion_affinity (session_id, user_id, instance_id) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (session_id) DO NOTHING \
         RETURNING *",
    )
    .bind(session_id)
    .bind(user_id)
    .bind(instance_id)
    .fetch_optional(&mut *conn)
    .await?;
    match row {
        Some(row) => Ok(row.into_domain()),
        None => load_on(&mut *conn, session_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound),
    }
}

/// How a graded write turns its verdict into line movement.
enum Grading<'a> {
    /// One chat turn: the grades plus the rule nudges at full weight. A
    /// refused action's lines (`tier_drop`) each land up to one tier below
    /// the pre-turn position, less what goodwill and the bond take off.
    Turn {
        rule_deltas: &'a AffinityDeltas,
        boost: f64,
        tier_drop: &'a [AffinityLine],
    },
    /// A date's verdict worth `weight` turns, with no rule nudges; each line
    /// moves at most one tier.
    Activity { weight: f64, boost: f64 },
    /// One chat turn, each line by what the turn does to it. A refused
    /// action's lines land as in `Turn`.
    Windowed {
        bond: LineTurn,
        chemistry: LineTurn,
        nudges: &'a AffinityDeltas,
        tier_drop: &'a [AffinityLine],
    },
}

/// One graded write, as [`AffinityRepo::persist_with_event`],
/// [`AffinityRepo::persist_windowed_turn`] and
/// [`AffinityRepo::persist_activity_in_tx`] hand it to [`write_graded`].
struct GradedWrite<'a> {
    grades: &'a AxisGrades,
    grading: Grading<'a>,
    growth_scale: f64,
    levels: EndpointLevelReads,
    event_type: &'a str,
    context: serde_json::Value,
    generation_id: Option<&'a str>,
    llm_attempts: Option<serde_json::Value>,
    gateway_errors: Option<serde_json::Value>,
    user_message_id: Option<Uuid>,
    journal_tz: Option<chrono_tz::Tz>,
}

/// Set the `context` keys a windowed turn owns, and take out the ones that do
/// not apply to it: `grades` holds only the axes of the lines the turn judged,
/// `window` each line it closed, `graded_alone` marks a verdict outside the
/// windows, and `nudged` names the axes the engine nudged.
fn set_window_keys(
    context: &mut serde_json::Map<String, serde_json::Value>,
    grades: &AxisGrades,
    bond: LineTurn,
    chemistry: LineTurn,
    nudges: &AffinityDeltas,
) {
    let mut judged = serde_json::Map::new();
    let mut window = serde_json::Map::new();
    let mut alone = false;
    for (line, turn, axes) in [
        (
            AffinityLine::Bond,
            bond,
            [("trust", grades.trust), ("intrigue", grades.intrigue)],
        ),
        (
            AffinityLine::Chemistry,
            chemistry,
            [("intimacy", grades.intimacy), ("tension", grades.tension)],
        ),
    ] {
        match turn {
            LineTurn::Held => continue,
            LineTurn::Close { turns, weight } => {
                window.insert(
                    line.as_str().into(),
                    serde_json::json!({ "turns": turns, "weight": weight }),
                );
            }
            LineTurn::Alone { .. } => alone = true,
        }
        judged.extend(axes.map(|(axis, g)| (axis.to_string(), g.into())));
    }
    let nudged: Vec<&str> = [
        ("trust", nudges.trust),
        ("intrigue", nudges.intrigue),
        ("intimacy", nudges.intimacy),
        ("tension", nudges.tension),
    ]
    .into_iter()
    .filter_map(|(axis, nudge)| (nudge != 0.0).then_some(axis))
    .collect();

    for (key, applies, value) in [
        ("grades", !judged.is_empty(), judged.into()),
        ("window", !window.is_empty(), window.into()),
        ("graded_alone", alone, true.into()),
        ("nudged", !nudged.is_empty(), nudged.into()),
    ] {
        if applies {
            context.insert(key.into(), value);
        } else {
            context.remove(key);
        }
    }
}

/// The graded write behind [`AffinityRepo::persist_with_event`],
/// [`AffinityRepo::persist_windowed_turn`] and
/// [`AffinityRepo::persist_activity_in_tx`], on the row the caller locked:
/// time decay, the grade pipeline, the row UPDATE, the event INSERT and the
/// journal's label moves, all on `conn`; nothing here commits. Returns the
/// persisted state, what the event committed, and whether the chemistry tier
/// fell: read against the post-decay snapshot, so a tier that decay alone
/// carried down is no fall.
async fn write_graded(
    conn: &mut sqlx::PgConnection,
    locked: AffinityRow,
    w: GradedWrite<'_>,
    tuning: &AffinityTuning,
) -> Result<(Affinity, EventDeltas, bool), sqlx::Error> {
    let pending: PendingDeltas = locked
        .pending_deltas
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let mut current = locked.into_domain();

    // Decay from the locked row, then snapshot the pre-delta baseline so
    // effective_deltas captures only the delta application, not decay —
    // for the endpoints that means refreshing them (old levels, decayed)
    // BEFORE the snapshot, so their effective delta attributes this turn's
    // judgment and coupling change, never the absence gap.
    let days = (chrono::Utc::now() - current.updated_at).num_minutes() as f64 / (60.0 * 24.0);
    let decay_factor = eros_engine_core::affinity::endpoint_time_decay(
        days,
        tuning.time_decay_rate,
        tuning.time_decay_floor,
    );
    current.apply_time_decay();
    current.refresh_endpoints(tuning);
    let before_affinity = current.clone();
    let before = AffinityDeltas {
        warmth: current.warmth,
        trust: current.trust,
        intrigue: current.intrigue,
        intimacy: current.intimacy,
        patience: current.patience,
        tension: current.tension,
    };

    let outcome = match w.grading {
        Grading::Turn {
            rule_deltas, boost, ..
        } => grade_turn(&current, w.grades, rule_deltas, &pending, boost, tuning),
        Grading::Activity { weight, boost } => {
            grade_weighted(&current, w.grades, &pending, boost, tuning, weight)
        }
        Grading::Windowed {
            bond,
            chemistry,
            nudges,
            ..
        } => grade_windowed(
            &current, w.grades, bond, chemistry, nudges, &pending, tuning,
        ),
    };
    // The damper trims growth that would land, it does not defer it: the
    // cut part is gone, not parked in the gate's balance.
    let mut committed = outcome.committed.clone();
    scale_positive_line_deltas(&mut committed, w.growth_scale);
    current.apply_deltas(&committed);
    let mut pending_after = outcome.pending;
    let mut capped: Vec<&str> = Vec::new();
    let tier_drop = match w.grading {
        // A refused action: its line lands one tier below the pre-turn
        // position, replacing whatever the judge's grades did to it, and
        // keeps nothing buffered on its axes to land later. Pre-turn
        // goodwill, and on the chemistry line the pre-turn bond tier, take a
        // share of that drop off (spec 2026-12-19-goodwill-and-bond-soften-
        // a-refusals-drop-design.md §3).
        Grading::Turn { tier_drop, .. } | Grading::Windowed { tier_drop, .. } => {
            for &line in tier_drop {
                let relief = eros_engine_core::goodwill::drop_relief(
                    before_affinity.goodwill,
                    before_affinity.bond_tier(),
                    line,
                );
                current.drop_line_tier(&before_affinity, line, relief);
                pending_after.clear_line(line);
            }
            tier_drop
        }
        // A date moves each line at most one tier from where it stood. The
        // cap reads the clamped axes `apply_deltas` left, and what it cuts
        // off is discarded, not buffered.
        Grading::Activity { .. } => {
            for line in [AffinityLine::Bond, AffinityLine::Chemistry] {
                if current.cap_line_shift(&before_affinity, line) {
                    pending_after.clear_line(line);
                    capped.push(line.as_str());
                }
            }
            &[]
        }
    };

    // Goodwill reads the judge's levels as they come in, before they replace
    // the stored ones: a level the judge omitted moves nothing (spec
    // 2026-12-13-water-group-and-goodwill-design.md §3).
    current.goodwill = eros_engine_core::goodwill::stepped(current.goodwill, w.levels);

    // Judge-owned absolute levels: a `Some` overwrites the stored level, a
    // `None` (omitted / skipped eval) holds it. The endpoints themselves
    // are then recomputed from the post-turn lines; apply_deltas just
    // bumped updated_at, so this refresh runs at decay ≈ 1.
    if let Some(l) = w.levels.warmth {
        current.warmth_grade = l.clamp(1, 3);
    }
    if let Some(l) = w.levels.patience {
        current.patience_grade = l.clamp(1, 3);
    }
    current.refresh_endpoints(tuning);

    let label_changes = eros_engine_core::affinity::diff_labels(&before_affinity, &current);

    // Exact per-turn line delta from the floored before/after scores
    // (the absolute bond/chemistry formulas use max(warmth,0), so a raw axis
    // fold would misreport when warmth < 0). Always written for delta events.
    let lines = LineDeltas {
        bond: current.bond_score() - before_affinity.bond_score(),
        chemistry: current.chemistry_score() - before_affinity.chemistry_score(),
    };

    // Effective change = after − before (captures gating + clamping).
    let effective = AffinityDeltas {
        warmth: current.warmth - before.warmth,
        trust: current.trust - before.trust,
        intrigue: current.intrigue - before.intrigue,
        intimacy: current.intimacy - before.intimacy,
        patience: current.patience - before.patience,
        tension: current.tension - before.tension,
    };

    // The tier columns are the engine's own result projected for SQL
    // consumers — written here, never read back (see `AffinityRow`).
    let (returned_updated_at,): (chrono::DateTime<Utc>,) = sqlx::query_as(
        "UPDATE engine.companion_affinity \
         SET warmth = $2, trust = $3, intrigue = $4, intimacy = $5, \
             patience = $6, tension = $7, \
             warmth_grade = $8, patience_grade = $9, \
             bond_tier = $10, chem_tier = $11, \
             pending_deltas = $12, goodwill = $13, updated_at = now() \
         WHERE id = $1 \
         RETURNING updated_at",
    )
    .bind(current.id)
    .bind(current.warmth)
    .bind(current.trust)
    .bind(current.intrigue)
    .bind(current.intimacy)
    .bind(current.patience)
    .bind(current.tension)
    .bind(current.warmth_grade)
    .bind(current.patience_grade)
    .bind(i16::from(current.bond_tier_signed()))
    .bind(i16::from(current.chem_tier_signed()))
    .bind(serde_json::to_value(pending_after).ok())
    .bind(current.goodwill)
    .fetch_one(&mut *conn)
    .await?;
    // The row's own `now()`, not `apply_deltas`' Rust-side one: the
    // snapshot's `updated_at` is the decay baseline a replay measures the
    // next gap from, so it has to be the value the table actually holds.
    current.updated_at = returned_updated_at;

    // The audit trail goes next to whatever context the caller supplied: the
    // gate's new balance on every write, and the judge's verdict — all four
    // grades verbatim on a `Turn` or an `Activity`, only the lines the turn
    // judged on a `Windowed` one (`set_window_keys`).
    // The engine owns these keys: one that does not apply is taken out, and a
    // caller that supplied a non-object context (this is a published crate;
    // the caller is not necessarily us) keeps its value under `caller`
    // rather than silently costing the turn its audit trail.
    let mut context = match w.context {
        v @ serde_json::Value::Object(_) => v,
        serde_json::Value::Null => serde_json::json!({}),
        other => serde_json::json!({ "caller": other }),
    };
    if let Some(obj) = context.as_object_mut() {
        if let Grading::Windowed {
            bond,
            chemistry,
            nudges,
            ..
        } = w.grading
        {
            set_window_keys(obj, w.grades, bond, chemistry, nudges);
        } else if let Ok(g) = serde_json::to_value(w.grades) {
            obj.insert("grades".into(), g);
        }
        // The 3.1 ladder is retired: no key may claim a steered grade.
        // Its absence from new events is the retirement's cleanest proof.
        obj.remove("effective_grades");
        if let Ok(p) = serde_json::to_value(pending_after) {
            obj.insert("pending_after".into(), p);
        }
        // Which lines a refused action dropped, so a reader can see why the
        // stored `grades` and those lines' movement disagree: `both` for two
        // (spec 2026-11-27-together-action-groups-design.md §5.3).
        match tier_drop {
            [] => {
                obj.remove("tier_drop");
            }
            [line] => {
                obj.insert("tier_drop".into(), serde_json::json!(line.as_str()));
            }
            _ => {
                obj.insert("tier_drop".into(), serde_json::json!("both"));
            }
        }
        // Which lines a date's one-tier cap held, for the same reason.
        if !capped.is_empty() {
            obj.insert("capped".into(), serde_json::json!(capped));
        }
        // A slowed turn's effective deltas sit below what the gate
        // committed; say why. Absent at full speed.
        if w.growth_scale != 1.0 {
            obj.insert("growth_scale".into(), serde_json::json!(w.growth_scale));
        } else {
            obj.remove("growth_scale");
        }
        // 4.0 endpoint audit: judge levels (only when actually read this
        // turn), the boosts and decay in force, and the per-line units —
        // the derivation is reproducible from these plus the axis values.
        if let Some(l) = w.levels.warmth {
            obj.insert("warmth_grade".into(), serde_json::json!(l));
        }
        if let Some(l) = w.levels.patience {
            obj.insert("patience_grade".into(), serde_json::json!(l));
        }
        obj.insert(
            "boost_warmth".into(),
            serde_json::json!(eros_engine_core::affinity::endpoint_boost(
                current.chemistry_score()
            )),
        );
        obj.insert(
            "boost_patience".into(),
            serde_json::json!(eros_engine_core::affinity::endpoint_boost(
                current.bond_score()
            )),
        );
        obj.insert("decay_factor".into(), serde_json::json!(decay_factor));
        obj.insert(
            "units".into(),
            serde_json::json!({
                "bond": tuning.grade_unit_bond,
                "chem": tuning.grade_unit_chem
            }),
        );
        // The cross-line penalty now scales with the applied grade, so how
        // much a turn was taxed is no longer recoverable from the grades and
        // the stored scores alone. ASSESSED, not applied: on a gated turn it
        // rides in `pending_after` rather than reaching the axis. Written
        // only when non-zero, so it stays absent on the common quiet turn.
        if !outcome.cross_penalty_assessed.is_zero() {
            if let Ok(p) = serde_json::to_value(outcome.cross_penalty_assessed) {
                obj.insert("cross_penalty_assessed".into(), p);
            }
        } else {
            obj.remove("cross_penalty_assessed");
        }
    }

    let deltas_json = serde_json::to_value(&outcome.raw).unwrap_or_default();
    let effective_json = serde_json::to_value(&effective).unwrap_or_default();
    // `before_affinity` is post-decay/pre-delta, so within a row
    // `state_after − state_before == effective_deltas`, and the gap to the
    // PREVIOUS row's `state_after` is the absence effect applied above —
    // which used to appear nowhere in the log (migration 0049).
    let event_id: Uuid = sqlx::query_scalar(
        "INSERT INTO engine.companion_affinity_events \
           (affinity_id, event_type, deltas, effective_deltas, label_changes, effective_line_deltas, context, \
            state_before, state_after, generation_id, \
            llm_attempts, gateway_errors, user_message_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
         RETURNING id",
    )
    .bind(current.id)
    .bind(w.event_type)
    .bind(deltas_json)
    .bind(effective_json)
    .bind(
        label_changes
            .as_ref()
            .and_then(|c| serde_json::to_value(c).ok()),
    )
    .bind(serde_json::to_value(lines).unwrap_or_default())
    .bind(context)
    .bind(state_snapshot(&before_affinity))
    .bind(state_snapshot(&current))
    .bind(w.generation_id)
    .bind(w.llm_attempts)
    .bind(w.gateway_errors)
    .bind(w.user_message_id)
    .fetch_one(&mut *conn)
    .await?;

    // The relationship journal's tier moments ride the same transaction as
    // the event row they point at.
    crate::journal::record_label_moves(
        conn,
        &before_affinity,
        &current,
        event_id,
        crate::journal::local_date(Utc::now(), w.journal_tz),
    )
    .await?;

    // By label: tier 1 and tier −1 share one, so that move is no fall.
    let chem_fell = current.chemistry_label().rank() < before_affinity.chemistry_label().rank();
    Ok((
        current,
        EventDeltas {
            effective,
            lines,
            label_changes,
        },
        chem_fell,
    ))
}

impl<'a> AffinityRepo<'a> {
    /// Load the affinity row for `session_id`, if one exists.
    pub async fn load(&self, session_id: Uuid) -> Result<Option<Affinity>, sqlx::Error> {
        load_on(self.pool, session_id).await
    }

    /// Load the freshest affinity row for a user × persona-instance pair,
    /// across all sessions. `companion_affinity` is session-keyed
    /// (`session_id UNIQUE`) and rows are created only by the text
    /// pipeline, so a voice-channel session never has one of its own — the
    /// voice path resolves affinity by pair instead, taking whichever
    /// session's row was updated most recently (latest state wins). Never
    /// creates a row. `idx_affinity_user` covers the `user_id` filter;
    /// per-user row counts are small enough that this scan is cheap.
    pub async fn load_latest_for_pair(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
    ) -> Result<Option<Affinity>, sqlx::Error> {
        let row = sqlx::query_as::<_, AffinityRow>(
            "SELECT * FROM engine.companion_affinity \
             WHERE user_id = $1 AND instance_id = $2 \
             ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(AffinityRow::into_domain))
    }

    /// One page of a user's affinity rows, newest-updated first, for a client
    /// refreshing every companion's value in one round trip (issue #274).
    ///
    /// Driven by `companion_affinity`, not by `chat_sessions`: the row IS the
    /// relationship, and a session without one has nothing to report. Only the
    /// text pipeline writes these, so a voice-channel session never appears —
    /// no channel filter needed to keep them out.
    ///
    /// `after` is the keyset position `(updated_at, session_id)` of the last
    /// row the caller already has; rows strictly before it in the sort order
    /// are returned. Rides `idx_affinity_user_updated` (migration 0051).
    ///
    /// The returned values are still write-time — the caller must apply
    /// `apply_time_decay()` + `refresh_endpoints()` before serving them, same
    /// as the single-session read.
    pub async fn list_for_user(
        &self,
        user_id: Uuid,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<UserAffinity>, sqlx::Error> {
        // Two statements, not one with a `$2 IS NULL OR …` guard. Under a
        // generic plan Postgres cannot turn an OR-wrapped row comparison into
        // an index bound: it seeks on `user_id` alone and filters the rest of
        // that user's rows away one by one, which is the offset-scan cost this
        // index exists to avoid. Unconditional, it becomes an index range
        // condition. Verified with EXPLAIN under `force_generic_plan`.
        let rows = match after {
            Some((ts, sid)) => {
                sqlx::query_as::<_, UserAffinityRow>(
                    "SELECT ca.*, pi.genome_id \
                     FROM engine.companion_affinity ca \
                     JOIN engine.persona_instances pi ON pi.id = ca.instance_id \
                     WHERE ca.user_id = $1 \
                       AND (ca.updated_at, ca.session_id) < ($2::timestamptz, $3::uuid) \
                     ORDER BY ca.updated_at DESC, ca.session_id DESC \
                     LIMIT $4",
                )
                .bind(user_id)
                .bind(ts)
                .bind(sid)
                .bind(limit)
                .fetch_all(self.pool)
                .await?
            }
            None => {
                sqlx::query_as::<_, UserAffinityRow>(
                    "SELECT ca.*, pi.genome_id \
                     FROM engine.companion_affinity ca \
                     JOIN engine.persona_instances pi ON pi.id = ca.instance_id \
                     WHERE ca.user_id = $1 \
                     ORDER BY ca.updated_at DESC, ca.session_id DESC \
                     LIMIT $2",
                )
                .bind(user_id)
                .bind(limit)
                .fetch_all(self.pool)
                .await?
            }
        };
        Ok(rows
            .into_iter()
            .map(|r| UserAffinity {
                genome_id: r.genome_id,
                affinity: r.affinity.into_domain(),
            })
            .collect())
    }

    /// Load existing or insert a fresh row with default values. Concurrent
    /// first calls for the same session converge on one row: the loser of
    /// the insert race reads back the winner's row instead of erroring.
    pub async fn load_or_create(
        &self,
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Uuid,
    ) -> Result<Affinity, sqlx::Error> {
        let mut conn = self.pool.acquire().await?;
        load_or_create_on(&mut conn, session_id, user_id, instance_id).await
    }

    /// `load_or_create`, but only while `session_id` is live, checked and
    /// written in one transaction that holds the session row (see
    /// `session_archive::lock_live_session`). `None` = the session is
    /// archived or unknown and no row was created; an existing row comes back
    /// as `load_or_create` would return it. Covers creation only:
    /// `persist_with_event` locks the affinity row itself, so an archive that
    /// deleted it in between fails that write rather than recreating it.
    pub async fn load_or_create_if_live(
        &self,
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Uuid,
    ) -> Result<Option<Affinity>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, session_id).await? {
            return Ok(None);
        }
        let affinity = load_or_create_on(&mut tx, session_id, user_id, instance_id).await?;
        tx.commit().await?;
        Ok(Some(affinity))
    }

    /// Newest-first affinity events for a session, optionally filtered by
    /// event_type. Joins events → affinity by session_id (companion_affinity
    /// .session_id is UNIQUE, so at most one affinity row participates — no
    /// cross-session leakage). Uses idx_affinity_events_affinity_created.
    pub async fn list_events(
        &self,
        session_id: Uuid,
        limit: i64,
        offset: i64,
        event_type: Option<&str>,
    ) -> Result<Vec<AffinityEventRow>, sqlx::Error> {
        sqlx::query_as::<_, AffinityEventRow>(
            "SELECT e.id, e.event_type, e.deltas, e.effective_deltas, e.label_changes, e.effective_line_deltas, e.state_before, e.state_after, e.user_message_id, e.created_at \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1 \
               AND ($4::text IS NULL OR e.event_type = $4) \
             ORDER BY e.created_at DESC, e.id DESC \
             LIMIT $2 OFFSET $3",
        )
        .bind(session_id)
        .bind(limit)
        .bind(offset)
        .bind(event_type)
        .fetch_all(self.pool)
        .await
    }

    /// Most-recent user-turn event (message/gift/proactive/ghost) for a
    /// session, or None if none exists yet. Excludes time_decay (background
    /// drift). Ghost is included so the latest turn is never misreported as a
    /// stale prior turn — a ghost returns all-zero effective_deltas.
    pub async fn latest_turn_event(
        &self,
        session_id: Uuid,
    ) -> Result<Option<AffinityEventRow>, sqlx::Error> {
        sqlx::query_as::<_, AffinityEventRow>(
            "SELECT e.id, e.event_type, e.deltas, e.effective_deltas, e.label_changes, e.effective_line_deltas, e.state_before, e.state_after, e.user_message_id, e.created_at \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1 \
               AND e.event_type IN ('message', 'gift', 'proactive', 'ghost') \
             ORDER BY e.created_at DESC, e.id DESC \
             LIMIT 1",
        )
        .bind(session_id)
        .fetch_optional(self.pool)
        .await
    }

    /// The post-turn `warmth`, `patience` and patience level of the session's
    /// judged turns, newest first (spec 2026-10-19 §3.1, spec 2026-10-30 §4.3,
    /// spec 2026-11-23-affinity-50 §6.3). A judged turn is a `message` event
    /// whose eval committed: no `eval_skip_reason`, and the judge's generation
    /// came back (a failed call leaves none). Every other row — skipped or
    /// failed evals, gifts, ghosts, proactive, `time_decay`, `life_choice`,
    /// `relationship`, a pre-4.1 row with no `state_after`, a row whose
    /// `state_after` lacks either endpoint — is not one, so it neither counts
    /// nor sits between two that do. `since` keeps only turns written strictly
    /// after it.
    pub async fn last_judged_endpoints(
        &self,
        session_id: Uuid,
        since: Option<DateTime<Utc>>,
        limit: i64,
    ) -> Result<Vec<JudgedEndpoints>, sqlx::Error> {
        let rows: Vec<(f64, f64, i16)> = sqlx::query_as(
            "SELECT (e.state_after->>'warmth')::float8, \
                    (e.state_after->>'patience')::float8, \
                    COALESCE((e.state_after->>'patience_grade')::int2, 2::int2) \
               FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity a ON a.id = e.affinity_id \
              WHERE a.session_id = $1 \
                AND e.event_type = 'message' \
                AND e.generation_id IS NOT NULL \
                AND e.context->>'eval_skip_reason' IS NULL \
                AND e.state_after->>'warmth' IS NOT NULL \
                AND e.state_after->>'patience' IS NOT NULL \
                AND ($2::timestamptz IS NULL OR e.created_at > $2) \
              ORDER BY e.created_at DESC, e.id DESC \
              LIMIT $3",
        )
        .bind(session_id)
        .bind(since)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(warmth, patience, patience_grade)| JudgedEndpoints {
                warmth,
                patience,
                patience_grade,
            })
            .collect())
    }

    /// Where each line's window starts.
    pub async fn last_closes(&self, session_id: Uuid) -> Result<LastCloses, sqlx::Error> {
        let mut conn = self.pool.acquire().await?;
        last_closes_on(&mut conn, session_id).await
    }

    /// The session's `message` events dated strictly after `since` (`None` =
    /// from its start) and strictly before the user message `before` was sent
    /// (`None` = all), oldest first.
    pub async fn window_events(
        &self,
        session_id: Uuid,
        since: Option<DateTime<Utc>>,
        before: Option<Uuid>,
    ) -> Result<Vec<WindowEvent>, sqlx::Error> {
        type Row = (
            DateTime<Utc>,
            bool,
            sqlx::types::Json<Vec<String>>,
            Option<String>,
            Option<serde_json::Value>,
        );
        // The indexed bound on `created_at` drops nothing the one on `at` keeps:
        // an event is written after the message it answers.
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT COALESCE(u.sent_at, e.created_at) AS at, \
                    e.generation_id IS NOT NULL \
                        AND e.context->>'eval_skip_reason' IS NULL, \
                    COALESCE(e.context->'nudged', '[]'::jsonb), \
                    u.content, u.metadata \
               FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity a ON a.id = e.affinity_id \
               LEFT JOIN engine.chat_messages u ON u.id = e.user_message_id \
              WHERE a.session_id = $1 \
                AND e.event_type = 'message' \
                AND ($2::timestamptz IS NULL OR e.created_at > $2) \
                AND ($2::timestamptz IS NULL OR COALESCE(u.sent_at, e.created_at) > $2) \
                AND ($3::uuid IS NULL OR COALESCE(u.sent_at, e.created_at) < \
                        (SELECT sent_at FROM engine.chat_messages \
                          WHERE id = $3 AND session_id = $1)) \
              ORDER BY at, e.created_at, e.id",
        )
        .bind(session_id)
        .bind(since)
        .bind(before)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(at, judged, nudged, content, metadata)| WindowEvent {
                at,
                judged,
                nudged: nudged.0,
                user_message: content.map(|c| (c, metadata)),
            })
            .collect())
    }

    /// When the session's status last changed: the newest `relationship`
    /// event whose `from` and `to` differ. A cold war starting or ending
    /// leaves the status where it was and is not one. `None` when the status
    /// has never moved.
    pub async fn latest_status_change(
        &self,
        session_id: Uuid,
    ) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT max(e.created_at) \
               FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity a ON a.id = e.affinity_id \
              WHERE a.session_id = $1 \
                AND e.event_type = 'relationship' \
                AND e.context->>'from' <> e.context->>'to'",
        )
        .bind(session_id)
        .fetch_one(self.pool)
        .await
    }

    /// Most-recent `affinity_reason` strings (newest-first) from `message` /
    /// `gift` events for this session, strictly before the current turn's user
    /// row (`before_message_id`), skipping rows whose `context` has no non-empty
    /// `affinity_reason`. The `e.created_at < (sent_at of before_message_id)`
    /// cutoff is resolved via subquery — same race-safety pattern as
    /// `ChatRepo::recent_product_qa_pairs`: under concurrent
    /// same-session streams, a later turn's affinity event (written after
    /// this message arrived) cannot leak into this turn's prompt as a
    /// "future" reason.
    /// Session-scoped via the same affinity join as `list_events`
    /// (companion_affinity.session_id is UNIQUE — no cross-session leakage).
    /// A nonexistent `before_message_id` → NULL cutoff → empty Vec. Used to
    /// inject the `[emotional_context]` block.
    pub async fn recent_emotional_reasons(
        &self,
        session_id: Uuid,
        before_message_id: Uuid,
        limit: i64,
    ) -> Result<Vec<String>, sqlx::Error> {
        let rows: Vec<(Option<String>,)> = sqlx::query_as(
            "SELECT e.context->>'affinity_reason' \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1 \
               AND e.created_at < (SELECT sent_at FROM engine.chat_messages WHERE id = $2) \
               AND e.event_type IN ('message', 'gift') \
               AND e.context->>'affinity_reason' IS NOT NULL \
               AND length(trim(e.context->>'affinity_reason')) > 0 \
             ORDER BY e.created_at DESC, e.id DESC \
             LIMIT $3",
        )
        .bind(session_id)
        .bind(before_message_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().filter_map(|(r,)| r).collect())
    }

    /// Overwrite the session's feeling clause (spec 2026-09-03 §3). One
    /// authoritative clause per session; the summarizer calls this after a
    /// successful parse, so a failed run leaves the old clause standing.
    ///
    /// `as_of` is the `updated_at` of the affinity state the clause was
    /// derived from (the summarizer's post-persist read), stored as
    /// `feeling_clause_at`. The guard makes the write monotonic in state
    /// time: two overlapping summaries can finish in either order, and the
    /// one derived from the newer state wins regardless — a stale writer
    /// hits 0 rows, which is benign, same as a session archived mid-flight.
    pub async fn set_feeling_clause(
        &self,
        session_id: Uuid,
        clause: &str,
        as_of: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.companion_affinity \
             SET feeling_clause = $2, feeling_clause_at = $3 \
             WHERE session_id = $1 \
               AND (feeling_clause_at IS NULL OR feeling_clause_at <= $3)",
        )
        .bind(session_id)
        .bind(clause)
        .bind(as_of)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Most-recent `affinity_reason` strings (newest-first) for the feeling
    /// summarizer. Same filtering as `recent_emotional_reasons` but WITHOUT
    /// the before-message cutoff: the summarizer runs post-persist and wants
    /// the current turn's reason — the movement that triggered the rewrite —
    /// included. Session-scoped via the same affinity join (session_id is
    /// UNIQUE on companion_affinity — no cross-session leakage).
    pub async fn recent_reasons(
        &self,
        session_id: Uuid,
        limit: i64,
    ) -> Result<Vec<String>, sqlx::Error> {
        let rows: Vec<(Option<String>,)> = sqlx::query_as(
            "SELECT e.context->>'affinity_reason' \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1 \
               AND e.event_type IN ('message', 'gift') \
               AND e.context->>'affinity_reason' IS NOT NULL \
               AND length(trim(e.context->>'affinity_reason')) > 0 \
             ORDER BY e.created_at DESC, e.id DESC \
             LIMIT $2",
        )
        .bind(session_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().filter_map(|(r,)| r).collect())
    }

    /// Run one judge verdict through the 4.0 pipeline in core, persist the
    /// updated row, log the event — all in a single transaction. The current
    /// vector AND the threshold-gate balance are re-read **inside** the tx
    /// under `SELECT ... FOR UPDATE`, so overlapping same-session writes
    /// serialize instead of clobbering each other (the lost-update bug the
    /// six-axis activation makes real — design spec §6.2), and the tier lookup
    /// the decay/penalty terms depend on always reads committed state. Time
    /// decay is computed from the locked row, not a pre-read snapshot.
    /// Mutates `affinity` in place to reflect the persisted state.
    ///
    /// Event row semantics: `deltas` = the turn's raw scores (grade conversion
    /// plus rule nudges, pre-decay); `effective_deltas` = the applied change,
    /// i.e. after − before, zero on a gated turn (for the two derived
    /// endpoints this IS the per-turn delta output, measured against the
    /// post-decay snapshot); `context` additionally carries the judge's
    /// `grades` verbatim, the endpoint levels/boosts/decay in force, the
    /// per-line units, and the gate's `pending_after` balance.
    ///
    /// `levels`: the judge's absolute endpoint reads. A `Some` overwrites the
    /// stored level; a `None` (omitted field / skipped eval) holds it. The
    /// endpoint values themselves are recomputed either way.
    ///
    /// `user_message_id`: the user message that drove the turn; `None` for
    /// proactive / time-decay writes.
    ///
    /// `journal_tz`: the relationship journal takes this write's label moves
    /// in the same transaction. A label first reached becomes a `tier_reached`
    /// row dated in this timezone (UTC when `None`); a line that falls takes
    /// back the rows of the labels it fell below, if they are under 24 hours
    /// old.
    ///
    /// Returns `true` when the write left the chemistry tier below where the
    /// post-decay snapshot had it: a fall this turn made, never one decay
    /// alone made.
    #[allow(clippy::too_many_arguments)] // each arg is a distinct persist concern
    pub async fn persist_with_event(
        &self,
        affinity: &mut Affinity,
        grades: &AxisGrades,
        rule_deltas: &AffinityDeltas,
        boost: f64,
        tuning: &AffinityTuning,
        event_type: &str,
        context: serde_json::Value,
        // `record_generation`'s return value for the eval call behind this
        // event, or None when no call was made (a gift event, a gated turn) or
        // the parent write failed. The model and usage live in
        // engine.llm_generations, reached by joining on it.
        generation_id: Option<&str>,
        levels: EndpointLevelReads,
        llm_attempts: Option<serde_json::Value>,
        gateway_errors: Option<serde_json::Value>,
        user_message_id: Option<Uuid>,
        // A refused user action's lines (spec 2026-10-05-chat-user-actions-
        // design.md §6.3; spec 2026-11-27-together-action-groups-design.md
        // §5.3); empty on every other turn.
        tier_drop: &[eros_engine_core::affinity::AffinityLine],
        // Multiplier on every POSITIVE committed delta of the four line axes
        // (the cold war's halving, spec 2026-11-23-affinity-50 §6.3); 1.0 = none.
        // Negatives and the two derived endpoints are never scaled.
        growth_scale: f64,
        // The user's timezone, for dating the tier moments the relationship
        // journal takes from this write; UTC when absent.
        journal_tz: Option<chrono_tz::Tz>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        // Lock the row and read the freshest committed values inside the tx.
        let locked = sqlx::query_as::<_, AffinityRow>(
            "SELECT * FROM engine.companion_affinity WHERE id = $1 FOR UPDATE",
        )
        .bind(affinity.id)
        .fetch_one(&mut *tx)
        .await?;
        let (current, _, chem_fell) = write_graded(
            &mut tx,
            locked,
            GradedWrite {
                grades,
                grading: Grading::Turn {
                    rule_deltas,
                    boost,
                    tier_drop,
                },
                growth_scale,
                levels,
                event_type,
                context,
                generation_id,
                llm_attempts,
                gateway_errors,
                user_message_id,
                journal_tz,
            },
            tuning,
        )
        .await?;
        tx.commit().await?;

        // Reflect the persisted state back to the caller.
        *affinity = current;
        Ok(chem_fell)
    }

    /// Commit one turn whose lines are judged over several turns: the write of
    /// [`Self::persist_with_event`], under the same row lock, with each line
    /// moved by what `turn` does to it and the nudges of a line that is not
    /// closing held in `pending_deltas`.
    ///
    /// A turn with no verdict holds both lines. A line planned as a close is
    /// held too when its last close is no longer the one in `turn.closes`:
    /// another turn closed that window first, and this one's grades for the
    /// line are discarded. The levels and a refusal's `tier_drop` land in
    /// either case; a held line's nudges go to `pending_deltas`.
    ///
    /// In `context`, `grades` holds only the axes of the lines that were judged
    /// and is absent when none was, which is what [`Self::last_closes`] reads a
    /// close by; `window`, `graded_alone` and `nudged` are written where they
    /// apply.
    ///
    /// Same return as [`Self::persist_with_event`]: whether the chemistry tier
    /// fell.
    pub async fn persist_windowed_turn(
        &self,
        affinity: &mut Affinity,
        turn: WindowedTurn<'_>,
        tuning: &AffinityTuning,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        // Lock the row and read the freshest committed values inside the tx.
        let locked = sqlx::query_as::<_, AffinityRow>(
            "SELECT * FROM engine.companion_affinity WHERE id = $1 FOR UPDATE",
        )
        .bind(affinity.id)
        .fetch_one(&mut *tx)
        .await?;

        let (mut bond, mut chemistry) = match turn.grades {
            Some(_) => (turn.bond, turn.chemistry),
            None => (LineTurn::Held, LineTurn::Held),
        };
        let closing = |line: LineTurn| matches!(line, LineTurn::Close { .. });
        if closing(bond) || closing(chemistry) {
            let now = last_closes_on(&mut tx, locked.session_id).await?;
            for (line, planned, now) in [
                (&mut bond, turn.closes.bond, now.bond),
                (&mut chemistry, turn.closes.chemistry, now.chemistry),
            ] {
                if closing(*line) && planned.map(|c| c.event_id) != now.map(|c| c.event_id) {
                    *line = LineTurn::Held;
                }
            }
        }

        let (current, _, chem_fell) = write_graded(
            &mut tx,
            locked,
            GradedWrite {
                grades: &turn.grades.unwrap_or_default(),
                grading: Grading::Windowed {
                    bond,
                    chemistry,
                    nudges: turn.nudges,
                    tier_drop: turn.tier_drop,
                },
                growth_scale: turn.growth_scale,
                levels: turn.levels,
                event_type: turn.event_type,
                context: turn.context,
                generation_id: turn.generation_id,
                llm_attempts: turn.llm_attempts,
                gateway_errors: turn.gateway_errors,
                user_message_id: turn.user_message_id,
                journal_tz: turn.journal_tz,
            },
            tuning,
        )
        .await?;
        tx.commit().await?;

        // Reflect the persisted state back to the caller.
        *affinity = current;
        Ok(chem_fell)
    }

    /// Increment ghost counters and stamp `last_ghost_at`. No deltas applied.
    ///
    /// Row-locked like [`Self::persist_with_event`], and for the same two
    /// reasons. First, the counters are read-modify-write: incrementing from
    /// the caller's possibly-stale in-memory value loses one of two concurrent
    /// ghosts, so the increment happens in SQL against the locked row. Second,
    /// callers hand us an `Affinity` they have already decayed and refreshed
    /// IN MEMORY (the stream path does exactly that at turn start) without
    /// writing those axes back — snapshotting that copy would put values in the
    /// audit row that never existed in the table, and the next turn, reading
    /// the row under lock, would show the relationship jumping back up with no
    /// event to explain it. Both snapshots come off the row.
    ///
    /// `cause`, when given, is the event's `context.cause`: why she let the
    /// turn go (`"goodwill"`, spec 2026-12-13-water-group-and-goodwill-design.md
    /// §4); `None` leaves the context empty. Goodwill itself is never touched.
    pub async fn record_ghost(
        &self,
        affinity: &mut Affinity,
        user_message_id: Option<Uuid>,
        cause: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        let before = sqlx::query_as::<_, AffinityRow>(
            "SELECT * FROM engine.companion_affinity WHERE id = $1 FOR UPDATE",
        )
        .bind(affinity.id)
        .fetch_one(&mut *tx)
        .await?
        .into_domain();

        let after = sqlx::query_as::<_, AffinityRow>(
            "UPDATE engine.companion_affinity \
             SET ghost_streak = ghost_streak + 1, total_ghosts = total_ghosts + 1, \
                 last_ghost_at = now(), updated_at = now() \
             WHERE id = $1 \
             RETURNING *",
        )
        .bind(affinity.id)
        .fetch_one(&mut *tx)
        .await?
        .into_domain();

        let zero = serde_json::to_value(AffinityDeltas::default()).unwrap_or_default();
        let zero_line = serde_json::json!({ "bond": 0.0, "chemistry": 0.0 });
        // No axis moves, so the two snapshots agree on every axis — they differ
        // on the counters and on `updated_at`, which is the point: the reset
        // decay clock is the one thing a ghost actually changes about future
        // state, and it must not be invisible in the log.
        sqlx::query(
            "INSERT INTO engine.companion_affinity_events \
               (affinity_id, event_type, deltas, effective_deltas, effective_line_deltas, context, \
                state_before, state_after, user_message_id) \
             VALUES ($1, 'ghost', '{}'::jsonb, $2, $3, $4, $5, $6, $7)",
        )
        .bind(affinity.id)
        .bind(zero)
        .bind(zero_line)
        .bind(match cause {
            Some(cause) => serde_json::json!({ "cause": cause }),
            None => serde_json::json!({}),
        })
        .bind(state_snapshot(&before))
        .bind(state_snapshot(&after))
        .bind(user_message_id)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        // Reflect the persisted state back to the caller, same contract as
        // `persist_with_event`. Leaving the caller holding decayed axes and a
        // stale `updated_at` while the row holds neither is how a later
        // `persist_with_event` on the same struct would double-count decay.
        *affinity = after;
        Ok(())
    }

    /// The tier drop a life choice costs (spec 2026-10-19 §3.5), in its own
    /// transaction. See [`Self::persist_life_choice_drop_in_tx`].
    pub async fn persist_life_choice_drop(
        &self,
        session_id: Uuid,
        choice_id: Uuid,
        resolution: &str,
        lines: &[AffinityLine],
        tuning: &AffinityTuning,
    ) -> Result<(Affinity, bool), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let dropped = Self::persist_life_choice_drop_in_tx(
            &mut tx, session_id, choice_id, resolution, lines, tuning,
        )
        .await?;
        tx.commit().await?;
        Ok(dropped)
    }

    /// Each of `lines` drops one tier, by the rejected-action landing rule,
    /// and its threshold-gate balance is cleared; a line not named keeps its
    /// axes and its balance. Runs inside the caller's transaction so the drop
    /// commits or rolls back together with the choice's resolution; nothing
    /// here commits.
    ///
    /// Row-locked by `session_id`; time decay and the endpoint refresh run
    /// before the `state_before` snapshot, exactly as in
    /// [`Self::persist_with_event`], so `effective_deltas` is the drop alone.
    /// The event is the non-turn type `life_choice` — never a turn, so
    /// `latest_turn_event` does not return it. `resolution` (`accept` /
    /// `decline`) and `choice_id` go in its `context`. The `tier_reached`
    /// journal rows of labels the drop fell below go too when under 24 hours
    /// old, as on a falling turn. Returns the post-drop state and whether the
    /// chemistry tier fell from where the post-decay snapshot had it.
    pub async fn persist_life_choice_drop_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        session_id: Uuid,
        choice_id: Uuid,
        resolution: &str,
        lines: &[AffinityLine],
        tuning: &AffinityTuning,
    ) -> Result<(Affinity, bool), sqlx::Error> {
        let locked = sqlx::query_as::<_, AffinityRow>(
            "SELECT * FROM engine.companion_affinity WHERE session_id = $1 FOR UPDATE",
        )
        .bind(session_id)
        .fetch_one(&mut **tx)
        .await?;
        let mut pending_after: PendingDeltas = locked
            .pending_deltas
            .as_ref()
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let mut current = locked.into_domain();

        current.apply_time_decay();
        current.refresh_endpoints(tuning);
        let before = current.clone();

        for line in lines {
            // A declined life choice is not softened (spec 2026-12-19-goodwill-
            // and-bond-soften-a-refusals-drop-design.md §3.1).
            current.drop_line_tier(&before, *line, 0.0);
            pending_after.clear_line(*line);
        }
        // The endpoints follow the dropped lines at decay ≈ 1: the absence gap
        // is already in `before`, the same as after `apply_deltas` on a turn.
        current.updated_at = Utc::now();
        current.refresh_endpoints(tuning);

        let label_changes = eros_engine_core::affinity::diff_labels(&before, &current)
            .and_then(|c| serde_json::to_value(&c).ok());
        let effective_line_deltas = serde_json::json!({
            "bond": current.bond_score() - before.bond_score(),
            "chemistry": current.chemistry_score() - before.chemistry_score(),
        });
        let effective = AffinityDeltas {
            warmth: current.warmth - before.warmth,
            trust: current.trust - before.trust,
            intrigue: current.intrigue - before.intrigue,
            intimacy: current.intimacy - before.intimacy,
            patience: current.patience - before.patience,
            tension: current.tension - before.tension,
        };

        let (returned_updated_at,): (DateTime<Utc>,) = sqlx::query_as(
            "UPDATE engine.companion_affinity \
             SET warmth = $2, trust = $3, intrigue = $4, intimacy = $5, \
                 patience = $6, tension = $7, \
                 warmth_grade = $8, patience_grade = $9, \
                 bond_tier = $10, chem_tier = $11, \
                 pending_deltas = $12, updated_at = now() \
             WHERE id = $1 \
             RETURNING updated_at",
        )
        .bind(current.id)
        .bind(current.warmth)
        .bind(current.trust)
        .bind(current.intrigue)
        .bind(current.intimacy)
        .bind(current.patience)
        .bind(current.tension)
        .bind(current.warmth_grade)
        .bind(current.patience_grade)
        .bind(i16::from(current.bond_tier_signed()))
        .bind(i16::from(current.chem_tier_signed()))
        .bind(serde_json::to_value(pending_after).ok())
        .fetch_one(&mut **tx)
        .await?;
        // As in `persist_with_event`: the snapshot's `updated_at` is the value
        // the table holds.
        current.updated_at = returned_updated_at;

        // No judge ran: the drop is the whole raw change, so `deltas` carries
        // the same figures as `effective_deltas`.
        let effective_json = serde_json::to_value(&effective).unwrap_or_default();
        let event_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.companion_affinity_events \
               (affinity_id, event_type, deltas, effective_deltas, label_changes, \
                effective_line_deltas, context, state_before, state_after) \
             VALUES ($1, 'life_choice', $2, $2, $3, $4, $5, $6, $7) \
             RETURNING id",
        )
        .bind(current.id)
        .bind(effective_json)
        .bind(label_changes)
        .bind(effective_line_deltas)
        .bind(serde_json::json!({ "life_choice": resolution, "choice_id": choice_id }))
        .bind(state_snapshot(&before))
        .bind(state_snapshot(&current))
        .fetch_one(&mut **tx)
        .await?;

        // A drop takes back tier moments under 24 hours old, as a falling turn
        // does. It only deletes, so the date (which dates new rows) is moot.
        crate::journal::record_label_moves(
            tx,
            &before,
            &current,
            event_id,
            Utc::now().date_naive(),
        )
        .await?;

        let chem_fell = current.chemistry_label().rank() < before.chemistry_label().rank();
        Ok((current, chem_fell))
    }

    /// The session's status and cold war, row-locked until the caller's
    /// transaction ends, so what it decides from is what it writes over.
    /// `None` when the session has no affinity row.
    pub async fn relationship_for_update_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        session_id: Uuid,
    ) -> Result<Option<Relationship>, sqlx::Error> {
        let row: Option<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT relationship_status, cold_war_since \
               FROM engine.companion_affinity WHERE session_id = $1 FOR UPDATE",
        )
        .bind(session_id)
        .fetch_optional(&mut **tx)
        .await?;
        Ok(row.map(|(status, cold_war_since)| relationship_of(&status, cold_war_since)))
    }

    /// Move the session's relationship from `from` to `to` and write the
    /// `relationship` event that records it, inside the caller's transaction
    /// (which holds the row lock, [`Self::relationship_for_update_in_tx`]);
    /// nothing here commits. Nothing is written when the two are equal or the
    /// session has no row.
    ///
    /// The event's `context` is `from` and `to` (status keys), plus
    /// `cold_war` as `entered` or `ended` when the flag switched, plus
    /// `choice_id` for [`RelationshipCause::Choice`]; a
    /// [`RelationshipCause::UserMessage`] fills `user_message_id` instead.
    /// `deltas` keeps its default and no state snapshot is taken: it is no
    /// turn, so `latest_turn_event` and `last_judged_endpoints` skip it. The
    /// row's `updated_at` is left alone, as that is the time-decay clock.
    ///
    /// A move from a breakable status to `ex` is an accepted break-up, which
    /// costs chemistry in the same write (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §2): see [`Self::write_break_up_in_tx`].
    pub async fn write_relationship_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        session_id: Uuid,
        from: Relationship,
        to: Relationship,
        cause: RelationshipCause,
        tuning: &AffinityTuning,
    ) -> Result<RelationshipWrite, sqlx::Error> {
        if from == to {
            return Ok(RelationshipWrite::default());
        }
        let mut context = serde_json::json!({
            "from": from.status.as_str(),
            "to": to.status.as_str(),
        });
        if from.cold_war() != to.cold_war() {
            context["cold_war"] = if to.cold_war() { "entered" } else { "ended" }.into();
        }
        let user_message_id = match cause {
            RelationshipCause::Choice(choice_id) => {
                context["choice_id"] = serde_json::json!(choice_id);
                None
            }
            RelationshipCause::UserMessage(message_id) => Some(message_id),
            RelationshipCause::Streak => None,
        };
        if from.status.is_breakable() && to.status == RelationshipStatus::Ex {
            return Self::write_break_up_in_tx(
                tx,
                session_id,
                to,
                context,
                user_message_id,
                tuning,
            )
            .await;
        }
        let Some(affinity_id) = sqlx::query_scalar::<_, Uuid>(
            "UPDATE engine.companion_affinity \
                SET relationship_status = $2, cold_war_since = $3 \
              WHERE session_id = $1 \
              RETURNING id",
        )
        .bind(session_id)
        .bind(to.status.as_str())
        .bind(to.cold_war_since)
        .fetch_optional(&mut **tx)
        .await?
        else {
            return Ok(RelationshipWrite::default());
        };
        sqlx::query(
            "INSERT INTO engine.companion_affinity_events \
               (affinity_id, event_type, context, user_message_id) \
             VALUES ($1, 'relationship', $2, $3)",
        )
        .bind(affinity_id)
        .bind(context)
        .bind(user_message_id)
        .execute(&mut **tx)
        .await?;
        Ok(RelationshipWrite {
            wrote: true,
            chem_fell: false,
        })
    }

    /// The write of an accepted break-up (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §2): the move to `to` and what it costs, on the one `relationship`
    /// event. A chemistry score at `0` or above lands in the middle of
    /// tier −1 ([`Affinity::break_up_chemistry`]); one below `0` stays. Bond
    /// and the two judge levels are not touched, and chemistry's
    /// threshold-gate balance is cleared.
    ///
    /// Time decay and the endpoint refresh run before the `state_before`
    /// snapshot, exactly as in [`Self::persist_life_choice_drop_in_tx`], so
    /// `effective_deltas` is the break-up alone; no judge ran, so `deltas`
    /// carries the same figures. The row's `updated_at` moves, as the decay
    /// it restarts was just applied. The `tier_reached` journal rows of
    /// labels the fall went below go too when under 24 hours old.
    /// `chem_fell` is whether the felt chemistry tier fell from where the
    /// post-decay snapshot had it.
    async fn write_break_up_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        session_id: Uuid,
        to: Relationship,
        context: serde_json::Value,
        user_message_id: Option<Uuid>,
        tuning: &AffinityTuning,
    ) -> Result<RelationshipWrite, sqlx::Error> {
        let Some(locked) = sqlx::query_as::<_, AffinityRow>(
            "SELECT * FROM engine.companion_affinity WHERE session_id = $1 FOR UPDATE",
        )
        .bind(session_id)
        .fetch_optional(&mut **tx)
        .await?
        else {
            return Ok(RelationshipWrite::default());
        };
        let mut pending_after: PendingDeltas = locked
            .pending_deltas
            .as_ref()
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let mut current = locked.into_domain();

        current.apply_time_decay();
        current.refresh_endpoints(tuning);
        let before = current.clone();

        current.break_up_chemistry();
        pending_after.clear_line(AffinityLine::Chemistry);
        current.relationship = to;
        // The endpoints follow the line at decay ≈ 1: the absence gap is
        // already in `before`.
        current.updated_at = Utc::now();
        current.refresh_endpoints(tuning);

        let label_changes = eros_engine_core::affinity::diff_labels(&before, &current)
            .and_then(|c| serde_json::to_value(&c).ok());
        let effective_line_deltas = serde_json::json!({
            "bond": current.bond_score() - before.bond_score(),
            "chemistry": current.chemistry_score() - before.chemistry_score(),
        });
        let effective = AffinityDeltas {
            warmth: current.warmth - before.warmth,
            trust: current.trust - before.trust,
            intrigue: current.intrigue - before.intrigue,
            intimacy: current.intimacy - before.intimacy,
            patience: current.patience - before.patience,
            tension: current.tension - before.tension,
        };

        let (returned_updated_at,): (DateTime<Utc>,) = sqlx::query_as(
            "UPDATE engine.companion_affinity \
             SET warmth = $2, trust = $3, intrigue = $4, intimacy = $5, \
                 patience = $6, tension = $7, \
                 bond_tier = $8, chem_tier = $9, \
                 pending_deltas = $10, \
                 relationship_status = $11, cold_war_since = $12, updated_at = now() \
             WHERE id = $1 \
             RETURNING updated_at",
        )
        .bind(current.id)
        .bind(current.warmth)
        .bind(current.trust)
        .bind(current.intrigue)
        .bind(current.intimacy)
        .bind(current.patience)
        .bind(current.tension)
        .bind(i16::from(current.bond_tier_signed()))
        .bind(i16::from(current.chem_tier_signed()))
        .bind(serde_json::to_value(pending_after).ok())
        .bind(to.status.as_str())
        .bind(to.cold_war_since)
        .fetch_one(&mut **tx)
        .await?;
        current.updated_at = returned_updated_at;

        let effective_json = serde_json::to_value(&effective).unwrap_or_default();
        let event_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.companion_affinity_events \
               (affinity_id, event_type, deltas, effective_deltas, label_changes, \
                effective_line_deltas, context, state_before, state_after, user_message_id) \
             VALUES ($1, 'relationship', $2, $2, $3, $4, $5, $6, $7, $8) \
             RETURNING id",
        )
        .bind(current.id)
        .bind(effective_json)
        .bind(label_changes)
        .bind(effective_line_deltas)
        .bind(context)
        .bind(state_snapshot(&before))
        .bind(state_snapshot(&current))
        .bind(user_message_id)
        .fetch_one(&mut **tx)
        .await?;

        // The fall takes back tier moments under 24 hours old, as a falling
        // turn does. It only deletes, so the date (which dates new rows) is
        // moot.
        crate::journal::record_label_moves(
            tx,
            &before,
            &current,
            event_id,
            Utc::now().date_naive(),
        )
        .await?;

        Ok(RelationshipWrite {
            wrote: true,
            chem_fell: current.chemistry_label().rank() < before.chemistry_label().rank(),
        })
    }

    /// Start (`on`) or end the session's cold war in its own transaction: the
    /// row is locked and written only when the flag differs, so a repeat is a
    /// no-op and the cold war keeps the instant it began. Starts at `now`;
    /// the status stays. `true` when it wrote; `false` when the flag already
    /// matched or the session has no row.
    pub async fn set_cold_war(
        &self,
        session_id: Uuid,
        on: bool,
        now: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let Some(from) = Self::relationship_for_update_in_tx(&mut tx, session_id).await? else {
            return Ok(false);
        };
        if from.cold_war() == on {
            return Ok(false);
        }
        let to = Relationship {
            status: from.status,
            cold_war_since: on.then_some(now),
        };
        // The status stays, so this is no break-up and the tuning is not read.
        let write = Self::write_relationship_in_tx(
            &mut tx,
            session_id,
            from,
            to,
            RelationshipCause::Streak,
            &AffinityTuning::default(),
        )
        .await?;
        tx.commit().await?;
        Ok(write.wrote)
    }

    /// Fold a date's one verdict into the parent session's affinity (spec
    /// 2026-11-12-activity-sub-session-design.md §6.3–6.4), inside the
    /// caller's transaction; nothing here commits. `None` when the session has
    /// no affinity row.
    ///
    /// Row-locked by `session_id` and run through the same write as
    /// [`Self::persist_with_event`]: time decay first, so the verdict starts
    /// from the stored state and a tier a refused action dropped during the
    /// date stays dropped; then the grades at `weight` turns with no rule
    /// nudges, the cold-war scale and the clamp. Each line is then
    /// held to a one-tier shift from where it stood, and a capped line keeps
    /// nothing buffered. The endpoint levels overwrite as on a turn.
    ///
    /// One `activity` event records it, with no `user_message_id`: never a
    /// turn, so `latest_turn_event` and `last_judged_endpoints` skip it, and
    /// its `reason` never reaches `[emotional_context]`. Its `context` carries
    /// `activity_id`, `turns`, `weight`, `reason`, and `capped` naming the
    /// lines the cap held (absent when none). A label first reached above the
    /// line's start becomes a `tier_reached` journal row in the same
    /// transaction. Returns the state
    /// after and what the event committed.
    pub async fn persist_activity_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        session_id: Uuid,
        v: &ActivityVerdict<'_>,
        tuning: &AffinityTuning,
    ) -> Result<Option<(Affinity, EventDeltas)>, sqlx::Error> {
        let Some(locked) = sqlx::query_as::<_, AffinityRow>(
            "SELECT * FROM engine.companion_affinity WHERE session_id = $1 FOR UPDATE",
        )
        .bind(session_id)
        .fetch_optional(&mut **tx)
        .await?
        else {
            return Ok(None);
        };
        let context = serde_json::json!({
            "activity_id": v.activity_id,
            "turns": v.turns,
            "weight": v.weight,
            "reason": v.reason,
        });
        write_graded(
            tx,
            locked,
            GradedWrite {
                grades: &v.grades,
                grading: Grading::Activity {
                    weight: v.weight,
                    boost: v.boost,
                },
                growth_scale: v.growth_scale,
                levels: v.levels,
                event_type: "activity",
                context,
                generation_id: v.generation_id,
                llm_attempts: v.llm_attempts.clone(),
                gateway_errors: v.gateway_errors.clone(),
                user_message_id: None,
                journal_tz: v.journal_tz,
            },
            tuning,
        )
        .await
        // A date's settlement ends no event, so its fall is not read.
        .map(|(after, deltas, _)| Some((after, deltas)))
    }

    /// What a settled date's event committed: the session's `activity` event
    /// for `activity_id`. `None` when there is no such event.
    pub async fn activity_event_deltas(
        &self,
        session_id: Uuid,
        activity_id: Uuid,
    ) -> Result<Option<EventDeltas>, sqlx::Error> {
        type Columns = (
            Option<serde_json::Value>,
            Option<serde_json::Value>,
            Option<serde_json::Value>,
        );
        let row: Option<Columns> = sqlx::query_as(
            "SELECT e.effective_deltas, e.effective_line_deltas, e.label_changes \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1 \
               AND e.event_type = 'activity' \
               AND e.context->>'activity_id' = $2::uuid::text \
             LIMIT 1",
        )
        .bind(session_id)
        .bind(activity_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.and_then(|(effective, lines, labels)| {
            EventDeltas::from_columns(effective, lines, labels)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{seed_persona_instance, seed_session};

    /// Persist a rule-deltas-only "message" turn with default tuning: at a
    /// fresh seed every line sits in tier 1 (decay ×1.0) and an ungraded axis
    /// pays no penalty, so the rule values land 1:1 — which keeps the numeric
    /// expectations below identical to the direct-apply era.
    async fn persist_rule(repo: &AffinityRepo<'_>, a: &mut Affinity, rule: AffinityDeltas) {
        persist_rule_in(repo, a, rule, None).await
    }

    /// [`persist_rule`], journaling in `journal_tz`.
    async fn persist_rule_in(
        repo: &AffinityRepo<'_>,
        a: &mut Affinity,
        rule: AffinityDeltas,
        journal_tz: Option<chrono_tz::Tz>,
    ) {
        repo.persist_with_event(
            a,
            &AxisGrades::default(),
            &rule,
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            journal_tz,
        )
        .await
        .unwrap();
    }

    async fn make_session(pool: &PgPool, user_id: Uuid, instance_id: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_or_create_idempotent(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;

        let a1 = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let a2 = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        assert_eq!(a1.id, a2.id);
        // Stranger start (migration 0048): level-2 defaults over empty lines.
        let expect = (1.0 / 3.0) * (1.0 - 0.35 * 10.0 / 13.0);
        assert!((a1.warmth - expect).abs() < 1e-9);
        assert!((a1.patience - expect).abs() < 1e-9);
        assert!((a1.intrigue).abs() < 1e-9);
    }

    /// `Affinity::unrecorded()` stands in for a row that does not exist yet, so
    /// it must hold what the column defaults would write.
    #[sqlx::test(migrations = "./migrations")]
    async fn unrecorded_affinity_matches_a_fresh_row(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let row = AffinityRepo { pool: &pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let d = Affinity::unrecorded();
        let axes = |a: &Affinity| {
            [
                a.warmth, a.trust, a.intrigue, a.intimacy, a.patience, a.tension,
            ]
        };
        for (got, want) in axes(&d).into_iter().zip(axes(&row)) {
            assert!(
                (got - want).abs() < 1e-9,
                "{:?} vs {:?}",
                axes(&d),
                axes(&row)
            );
        }
        assert_eq!(
            (
                d.warmth_grade,
                d.patience_grade,
                d.ghost_streak,
                d.total_ghosts
            ),
            (
                row.warmth_grade,
                row.patience_grade,
                row.ghost_streak,
                row.total_ghosts
            )
        );
        assert_eq!(d.last_ghost_at, row.last_ghost_at);
        assert_eq!(d.feeling_clause, row.feeling_clause);
    }

    /// Two concurrent first calls on a session with no prior affinity row
    /// converge on one row: the `ON CONFLICT (session_id) DO NOTHING` +
    /// re-`load` fallback means the losing insert reads back the winner's
    /// row instead of surfacing a unique-violation.
    #[sqlx::test(migrations = "./migrations")]
    async fn load_or_create_converges_under_concurrent_first_calls(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;

        let (a, b) = tokio::join!(
            repo.load_or_create(session_id, user_id, instance_id),
            repo.load_or_create(session_id, user_id, instance_id),
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!(a.id, b.id);

        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_or_create_if_live_creates_nothing_for_an_archived_session(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, true).await;

        let affinity = repo
            .load_or_create_if_live(session_id, user_id, instance_id)
            .await
            .unwrap();
        assert!(affinity.is_none(), "an archived session is skipped");

        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            rows, 0,
            "no affinity row is created for an archived session"
        );
    }

    /// Same row as `load_or_create`: created on the first call, and the
    /// existing one returned on the next.
    #[sqlx::test(migrations = "./migrations")]
    async fn load_or_create_if_live_loads_or_creates_on_a_live_session(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, false).await;

        let created = repo
            .load_or_create_if_live(session_id, user_id, instance_id)
            .await
            .unwrap()
            .expect("a live session gets a row");
        let existing = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let again = repo
            .load_or_create_if_live(session_id, user_id, instance_id)
            .await
            .unwrap()
            .expect("a live session returns its row");
        assert_eq!(
            (created.id, again.id, created.session_id),
            (existing.id, existing.id, session_id)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_latest_for_pair_returns_freshest_row(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;

        // Two sessions for the same user × instance pair (e.g. a text
        // session and a later voice session) each get their own affinity
        // row — companion_affinity.session_id is UNIQUE.
        let older_session = make_session(&pool, user_id, instance_id).await;
        let newer_session = make_session(&pool, user_id, instance_id).await;
        let older = repo
            .load_or_create(older_session, user_id, instance_id)
            .await
            .unwrap();
        let newer = repo
            .load_or_create(newer_session, user_id, instance_id)
            .await
            .unwrap();

        // Force a deterministic updated_at ordering instead of relying on
        // real-time gaps between the two load_or_create calls above.
        sqlx::query("UPDATE engine.companion_affinity SET updated_at = now() - interval '1 hour' WHERE id = $1")
            .bind(older.id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE engine.companion_affinity SET updated_at = now() WHERE id = $1")
            .bind(newer.id)
            .execute(&pool)
            .await
            .unwrap();

        let latest = repo
            .load_latest_for_pair(user_id, instance_id)
            .await
            .unwrap()
            .expect("a row exists for this pair");
        assert_eq!(
            latest.id, newer.id,
            "the most recently updated session's row wins, not the oldest"
        );

        // A different pair (different user) must not leak in.
        let other_user = Uuid::new_v4();
        let other_instance = seed_persona_instance(&pool, other_user).await;
        let other_session = make_session(&pool, other_user, other_instance).await;
        repo.load_or_create(other_session, other_user, other_instance)
            .await
            .unwrap();
        let scoped = repo
            .load_latest_for_pair(user_id, instance_id)
            .await
            .unwrap()
            .expect("still the original pair's row");
        assert_eq!(scoped.id, newer.id);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_latest_for_pair_none_when_pair_has_none(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        // A brand-new user × instance pair with zero sessions and zero
        // affinity rows — the state of every voice-channel session before
        // any text session for the same pair has ever run.
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        assert!(repo
            .load_latest_for_pair(user_id, instance_id)
            .await
            .unwrap()
            .is_none());
    }

    /// With the penalty scaling by grade, "what did this turn pay" is no longer
    /// derivable from the grades and the stored scores, so the event row carries
    /// it. Two grades at the same position must differ by exactly their ratio.
    #[sqlx::test(migrations = "./migrations")]
    async fn event_context_records_the_cross_penalty_assessed(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;

        // Push bond high so the chemistry-exclusive axes face a real tax.
        async fn charged(
            pool: &PgPool,
            user_id: Uuid,
            instance_id: Uuid,
            g: i8,
        ) -> serde_json::Value {
            let repo = AffinityRepo { pool };
            let session = make_session(pool, user_id, instance_id).await;
            let mut a = repo
                .load_or_create(session, user_id, instance_id)
                .await
                .unwrap();
            a.warmth = 1.0;
            a.trust = 1.0;
            a.intrigue = 1.0; // bond = 1.0
            sqlx::query(
                "UPDATE engine.companion_affinity SET warmth=1, trust=1, intrigue=1 WHERE id=$1",
            )
            .bind(a.id)
            .execute(pool)
            .await
            .unwrap();
            repo.persist_with_event(
                &mut a,
                &AxisGrades {
                    intimacy: g,
                    ..Default::default()
                },
                &AffinityDeltas::default(),
                1.0,
                &AffinityTuning::default(),
                "message",
                serde_json::json!({}),
                None,
                EndpointLevelReads::default(),
                None,
                None,
                None,
                &[],
                1.0,
                None,
            )
            .await
            .unwrap();
            sqlx::query_scalar::<_, serde_json::Value>(
                "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1 \
                 ORDER BY created_at DESC, id DESC LIMIT 1",
            )
            .bind(a.id)
            .fetch_one(pool)
            .await
            .unwrap()
        }
        // (Each call opens its own session, so `affinity_id` already selects a
        // single event — the ORDER BY is belt-and-braces against a future edit
        // that reuses one.)

        let g1 = charged(&pool, user_id, instance_id, 1).await;
        let g4 = charged(&pool, user_id, instance_id, 4).await;
        let p1 = g1["cross_penalty_assessed"]["intimacy"].as_f64().unwrap();
        let p4 = g4["cross_penalty_assessed"]["intimacy"].as_f64().unwrap();
        assert!(p1 > 0.0, "a maxed counterpart must charge something");
        assert!(
            (p4 - p1 * 4.0).abs() < 1e-9,
            "g4 pays exactly 4× g1: {p1} vs {p4}"
        );
        // Penalty-exempt warmth never appears with a charge.
        assert_eq!(g4["cross_penalty_assessed"].get("warmth"), None);
    }

    /// The 3.1 ladder is retired: no event may ever carry `effective_grades`
    /// again — its absence from new rows is the retirement's cleanest proof.
    #[sqlx::test(migrations = "./migrations")]
    async fn event_context_never_carries_effective_grades(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        repo.persist_with_event(
            &mut a,
            &AxisGrades {
                intimacy: 1,
                ..Default::default()
            },
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();

        let ctx: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();

        assert!(ctx.get("effective_grades").is_none());
        assert!((a.intimacy - AffinityTuning::default().grade_unit_chem).abs() < 1e-9);
    }

    /// This is a published crate, so the caller is not necessarily us. A
    /// non-object context must not cost the turn its audit trail, and a
    /// caller-supplied `effective_grades` must never survive to make an
    /// unsteered turn look corrected.
    #[sqlx::test(migrations = "./migrations")]
    async fn engine_owned_audit_keys_survive_hostile_caller_context(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;

        async fn write(
            pool: &PgPool,
            user_id: Uuid,
            instance_id: Uuid,
            ctx: serde_json::Value,
        ) -> serde_json::Value {
            let repo = AffinityRepo { pool };
            let session = make_session(pool, user_id, instance_id).await;
            let mut a = repo
                .load_or_create(session, user_id, instance_id)
                .await
                .unwrap();
            repo.persist_with_event(
                &mut a,
                &AxisGrades {
                    trust: 1,
                    ..Default::default()
                },
                &AffinityDeltas::default(),
                1.0,
                &AffinityTuning::default(),
                "message",
                ctx,
                None,
                EndpointLevelReads::default(),
                None,
                None,
                None,
                &[],
                1.0,
                None,
            )
            .await
            .unwrap();
            sqlx::query_scalar::<_, serde_json::Value>(
                "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1",
            )
            .bind(a.id)
            .fetch_one(pool)
            .await
            .unwrap()
        }

        // A null context still gets the engine's keys.
        let ctx = write(&pool, user_id, instance_id, serde_json::Value::Null).await;
        assert!(ctx["grades"].is_object());

        // A non-object context is preserved rather than dropped, and does not
        // block the audit keys.
        let ctx = write(
            &pool,
            user_id,
            instance_id,
            serde_json::json!("a bare string"),
        )
        .await;
        assert!(ctx["grades"].is_object());
        assert_eq!(ctx["caller"], "a bare string");

        // A spoofed key is cleared: this turn was NOT steered.
        let ctx = write(
            &pool,
            user_id,
            instance_id,
            serde_json::json!({ "effective_grades": { "tension": 9 } }),
        )
        .await;
        assert!(ctx["grades"].is_object());
        assert!(
            ctx.get("effective_grades").is_none(),
            "a caller must not be able to claim the retired ladder fired"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_with_event_updates_vector_and_logs(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;

        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let before_trust = a.trust;

        // Graded verdict: trust +2 / intrigue +2 at a fresh seed (tier 1, no
        // penalty) → +2·u_bond each.
        repo.persist_with_event(
            &mut a,
            &AxisGrades {
                trust: 2,
                intrigue: 2,
                ..Default::default()
            },
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({ "source": "test" }),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();

        // In-memory mutated.
        assert!(a.trust > before_trust);

        // DB reflects updated row.
        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        assert!((reloaded.trust - a.trust).abs() < 1e-9);
        assert!((reloaded.patience - a.patience).abs() < 1e-9);

        // One event row was logged.
        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn record_ghost_increments_counters(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;

        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        assert_eq!(a.ghost_streak, 0);
        assert_eq!(a.total_ghosts, 0);

        repo.record_ghost(&mut a, None, None).await.unwrap();
        repo.record_ghost(&mut a, None, None).await.unwrap();

        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        assert_eq!(reloaded.ghost_streak, 2);
        assert_eq!(reloaded.total_ghosts, 2);
        assert!(reloaded.last_ghost_at.is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_with_event_records_raw_and_effective(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        // Grade +4 trust at a fresh seed: raw = 4 × u_bond, and with tier-1
        // decay ×1.0 and no gate it applies verbatim.
        repo.persist_with_event(
            &mut a,
            &AxisGrades {
                trust: 4,
                ..Default::default()
            },
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();

        let row: (serde_json::Value, Option<serde_json::Value>) = sqlx::query_as(
            "SELECT deltas, effective_deltas FROM engine.companion_affinity_events \
             WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // deltas column = the turn's raw score (4 × u_bond).
        let expect = 4.0 * AffinityTuning::default().grade_unit_bond;
        assert!((row.0["trust"].as_f64().unwrap() - expect).abs() < 1e-9);
        // effective = applied change: same value, i.e. committed 1:1.
        let eff = row.1.expect("effective_deltas present");
        assert!(
            (eff["trust"].as_f64().unwrap() - expect).abs() < 1e-9,
            "effective trust should be the direct raw, got {eff}"
        );
    }

    /// The threshold gate: real scores below θ buffer in `pending_deltas`
    /// (axes untouched, effective zero), and the next turn that lifts the
    /// balance past θ commits the whole accumulated amount.
    #[sqlx::test(migrations = "./migrations")]
    async fn threshold_gate_buffers_then_flushes(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let tuning = AffinityTuning {
            delta_threshold: 0.5,
            ..Default::default()
        };

        repo.persist_with_event(
            &mut a,
            &AxisGrades::default(),
            &AffinityDeltas {
                trust: 0.1,
                ..Default::default()
            },
            1.0,
            &tuning,
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();
        assert_eq!(a.trust, 0.0, "gated turn moves nothing");
        let pending: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT pending_deltas FROM engine.companion_affinity WHERE id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            (pending.unwrap()["trust"].as_f64().unwrap() - 0.1).abs() < 1e-9,
            "the balance persists on the row"
        );

        repo.persist_with_event(
            &mut a,
            &AxisGrades::default(),
            &AffinityDeltas {
                trust: 0.5,
                ..Default::default()
            },
            1.0,
            &tuning,
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();
        assert!(
            (a.trust - 0.6).abs() < 1e-9,
            "0.1 + 0.5 clears θ=0.5 and commits in full, got {}",
            a.trust
        );
        let pending: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT pending_deltas FROM engine.companion_affinity WHERE id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            pending.unwrap()["trust"].as_f64().unwrap(),
            0.0,
            "flush resets the balance"
        );
    }

    /// Two CONCURRENT sub-threshold turns: the pending balance is re-read
    /// under the same `FOR UPDATE` lock as the axes, so both buffered amounts
    /// must survive — a lost pending update would silently eat earned score.
    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_subthreshold_turns_accumulate_pending(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let base = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        let mut handles = Vec::new();
        for _ in 0..2 {
            let p = pool.clone();
            handles.push(tokio::spawn(async move {
                let repo = AffinityRepo { pool: &p };
                let mut a = repo.load(session_id).await.unwrap().unwrap();
                repo.persist_with_event(
                    &mut a,
                    &AxisGrades::default(),
                    &AffinityDeltas {
                        trust: 0.1,
                        ..Default::default()
                    },
                    1.0,
                    &AffinityTuning {
                        delta_threshold: 0.5,
                        ..Default::default()
                    },
                    "message",
                    serde_json::json!({}),
                    None,
                    EndpointLevelReads::default(),
                    None,
                    None,
                    None,
                    &[],
                    1.0,
                    None,
                )
                .await
                .unwrap();
            }));
        }
        for h in handles {
            h.await.unwrap();
        }

        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        assert_eq!(reloaded.trust, 0.0, "both turns gated — axis untouched");
        let pending: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT pending_deltas FROM engine.companion_affinity WHERE id = $1",
        )
        .bind(base.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            (pending.unwrap()["trust"].as_f64().unwrap() - 0.2).abs() < 1e-9,
            "both buffered amounts must land — no lost pending update"
        );
    }

    /// A flush that overshoots the axis ceiling: the committed amount is the
    /// full accumulator, the axis clamps, `effective_deltas` reports the
    /// APPLIED change (after − before), and the balance still resets.
    #[sqlx::test(migrations = "./migrations")]
    async fn gate_flush_clamps_and_reports_applied_change(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let tuning = AffinityTuning {
            delta_threshold: 1.5,
            ..Default::default()
        };
        for _ in 0..2 {
            repo.persist_with_event(
                &mut a,
                &AxisGrades::default(),
                &AffinityDeltas {
                    trust: 0.9,
                    ..Default::default()
                },
                1.0,
                &tuning,
                "message",
                serde_json::json!({}),
                None,
                EndpointLevelReads::default(),
                None,
                None,
                None,
                &[],
                1.0,
                None,
            )
            .await
            .unwrap();
        }
        // Turn 1 buffers 0.9; turn 2 accumulates 1.8 ≥ 1.5 → commits 1.8,
        // trust clamps 0.0 → 1.0.
        assert_eq!(a.trust, 1.0, "clamped at the ceiling");
        let (pending, eff): (Option<serde_json::Value>, Option<serde_json::Value>) =
            sqlx::query_as(
                "SELECT a.pending_deltas, e.effective_deltas \
                 FROM engine.companion_affinity a \
                 JOIN engine.companion_affinity_events e ON e.affinity_id = a.id \
                 WHERE a.id = $1 ORDER BY e.created_at DESC, e.id DESC LIMIT 1",
            )
            .bind(a.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            pending.unwrap()["trust"].as_f64().unwrap(),
            0.0,
            "flush resets the balance even when the axis clamped"
        );
        assert!(
            (eff.unwrap()["trust"].as_f64().unwrap() - 1.0).abs() < 1e-9,
            "effective_deltas reports the applied 1.0, not the flushed 1.8"
        );
    }

    /// The event context carries the judge's verdict and the gate balance next
    /// to whatever the caller supplied.
    #[sqlx::test(migrations = "./migrations")]
    async fn event_context_carries_grades_and_pending(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        repo.persist_with_event(
            &mut a,
            &AxisGrades {
                intimacy: 2,
                trust: -1,
                ..Default::default()
            },
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({ "affinity_reason": "他坦白了" }),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();

        let ctx: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(ctx["affinity_reason"].as_str(), Some("他坦白了"));
        assert_eq!(ctx["grades"]["intimacy"].as_i64(), Some(2));
        assert_eq!(ctx["grades"]["trust"].as_i64(), Some(-1));
        assert!(ctx["pending_after"].is_object());
        // 4.0 audit keys are always present…
        assert!(ctx["boost_warmth"].is_f64());
        assert!(ctx["boost_patience"].is_f64());
        assert!(ctx["decay_factor"].is_f64());
        assert!(ctx["units"]["bond"].is_f64());
        // …the level keys only when the judge actually read them, and the
        // ladder's key never again.
        assert!(ctx.get("warmth_grade").is_none());
        assert!(ctx.get("effective_grades").is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_with_event_effective_reflects_clamping(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        // trust starts at 0.0 (lowered seed from migration 0029); push it past
        // the [0,1] ceiling via an oversized rule delta.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 5.0,
                ..Default::default()
            },
        )
        .await;

        let eff: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT effective_deltas FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        // Effective is the CLAMPED change (1.0 − 0.0 = 1.0), not the raw 5.0.
        assert!((eff.unwrap()["trust"].as_f64().unwrap() - 1.0).abs() < 1e-9);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn record_ghost_writes_zero_effective_deltas(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        repo.record_ghost(&mut a, None, None).await.unwrap();

        let eff: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT effective_deltas FROM engine.companion_affinity_events \
             WHERE affinity_id = $1 AND event_type = 'ghost'",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let eff = eff.expect("ghost effective_deltas present (all-zero, not NULL)");
        for axis in [
            "warmth", "trust", "intrigue", "intimacy", "patience", "tension",
        ] {
            assert_eq!(eff[axis].as_f64().unwrap(), 0.0, "axis {axis} must be 0");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_persist_with_event_does_not_lose_updates(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let base = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let start_trust = base.trust; // seed 0.0

        // Two overlapping writers, each a trust +2 verdict (+2·u_bond at
        // tier 1). Without row locking the second UPDATE clobbers the first
        // and one increment is lost; with FOR UPDATE both land.
        let p1 = pool.clone();
        let p2 = pool.clone();
        let h1 = tokio::spawn(async move {
            let repo = AffinityRepo { pool: &p1 };
            let mut a = repo.load(session_id).await.unwrap().unwrap();
            repo.persist_with_event(
                &mut a,
                &AxisGrades {
                    trust: 2,
                    ..Default::default()
                },
                &AffinityDeltas::default(),
                1.0,
                &AffinityTuning::default(),
                "message",
                serde_json::json!({}),
                None,
                EndpointLevelReads::default(),
                None,
                None,
                None,
                &[],
                1.0,
                None,
            )
            .await
            .unwrap();
        });
        let h2 = tokio::spawn(async move {
            let repo = AffinityRepo { pool: &p2 };
            let mut a = repo.load(session_id).await.unwrap().unwrap();
            repo.persist_with_event(
                &mut a,
                &AxisGrades {
                    trust: 2,
                    ..Default::default()
                },
                &AffinityDeltas::default(),
                1.0,
                &AffinityTuning::default(),
                "message",
                serde_json::json!({}),
                None,
                EndpointLevelReads::default(),
                None,
                None,
                None,
                &[],
                1.0,
                None,
            )
            .await
            .unwrap();
        });
        h1.await.unwrap();
        h2.await.unwrap();

        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        let expect = start_trust + 2.0 * (2.0 * AffinityTuning::default().grade_unit_bond);
        assert!(
            (reloaded.trust - expect).abs() < 1e-9,
            "both increments must land: expected {}, got {}",
            expect,
            reloaded.trust
        );
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(base.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 2, "each turn writes exactly one event row");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_with_event_moves_tier_when_axes_cross_thresholds(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        // Push chemistry ahead of bond and past tier 3 via rule deltas (fresh
        // seed → tier 1, so they land 1:1) — confirms the live axes drive labels.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                warmth: 0.5,   // 0.1 -> 0.6
                intimacy: 0.5, // 0.0 -> 0.5
                tension: 0.3,  // 0.0 -> 0.3
                ..Default::default()
            },
        )
        .await;
        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        // chemistry = (0.5 + 0.3) / 2 = 0.4 → tier 3.
        assert_eq!(reloaded.chem_tier(), 3);
        assert_eq!(stored_tiers(&pool, session_id).await, (1, 3));
    }

    async fn seed_event(
        pool: &PgPool,
        affinity_id: Uuid,
        event_type: &str,
        eff_warmth: f64,
        secs_ago: i64,
    ) {
        sqlx::query(
            "INSERT INTO engine.companion_affinity_events \
               (affinity_id, event_type, deltas, effective_deltas, created_at) \
             VALUES ($1, $2, '{}'::jsonb, $3, now() - make_interval(secs => $4))",
        )
        .bind(affinity_id)
        .bind(event_type)
        .bind(serde_json::json!({ "warmth": eff_warmth }))
        .bind(secs_ago as f64)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn list_events_newest_first_with_filter(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        seed_event(&pool, a.id, "message", 0.1, 30).await; // oldest
        seed_event(&pool, a.id, "gift", 0.2, 20).await;
        seed_event(&pool, a.id, "time_decay", -0.05, 10).await; // newest

        let all = repo.list_events(session_id, 50, 0, None).await.unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].event_type, "time_decay"); // newest first
        assert_eq!(all[2].event_type, "message");

        let only_gift = repo
            .list_events(session_id, 50, 0, Some("gift"))
            .await
            .unwrap();
        assert_eq!(only_gift.len(), 1);
        assert_eq!(only_gift[0].event_type, "gift");

        let page = repo.list_events(session_id, 1, 1, None).await.unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].event_type, "gift"); // offset 1 of newest-first
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_turn_event_includes_ghost_skips_time_decay(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        seed_event(&pool, a.id, "message", 0.3, 30).await;
        seed_event(&pool, a.id, "ghost", 0.0, 20).await; // newer user turn
        seed_event(&pool, a.id, "time_decay", -0.05, 10).await; // newest but background

        // latest user-turn event = the ghost (NOT the older message, NOT time_decay).
        let latest = repo
            .latest_turn_event(session_id)
            .await
            .unwrap()
            .expect("some");
        assert_eq!(latest.event_type, "ghost");
        assert_eq!(
            latest.effective_deltas.unwrap()["warmth"].as_f64().unwrap(),
            0.0
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_turn_event_none_when_only_time_decay(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        seed_event(&pool, a.id, "time_decay", -0.05, 10).await;

        assert!(repo.latest_turn_event(session_id).await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_turn_event_none_for_session_without_events(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        repo.load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        assert!(repo.latest_turn_event(session_id).await.unwrap().is_none());
    }

    async fn seed_event_ctx(
        pool: &PgPool,
        affinity_id: Uuid,
        event_type: &str,
        context: serde_json::Value,
        secs_ago: i64,
    ) {
        sqlx::query(
            "INSERT INTO engine.companion_affinity_events \
               (affinity_id, event_type, deltas, effective_deltas, context, created_at) \
             VALUES ($1, $2, '{}'::jsonb, '{}'::jsonb, $3, now() - make_interval(secs => $4))",
        )
        .bind(affinity_id)
        .bind(event_type)
        .bind(context)
        .bind(secs_ago as f64)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Insert a chat row (sent_at = now()) to serve as the turn boundary for
    /// the `recent_emotional_reasons` cutoff, and return its id.
    async fn insert_cutoff_msg(pool: &PgPool, session_id: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', 'cutoff') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recent_emotional_reasons_newest_first_skips_empty_and_scoped(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        // oldest → newest. One message with a reason, one gift with a reason,
        // one message with an EMPTY context (no reason → skipped), and a
        // time_decay row (wrong type → skipped).
        seed_event_ctx(
            &pool,
            a.id,
            "message",
            serde_json::json!({ "affinity_reason": "他主动分享了心事" }),
            40,
        )
        .await;
        seed_event_ctx(&pool, a.id, "message", serde_json::json!({}), 30).await; // no reason → skip
        seed_event_ctx(
            &pool,
            a.id,
            "gift",
            serde_json::json!({ "affinity_reason": "送了礼物很开心" }),
            20,
        )
        .await;
        seed_event_ctx(
            &pool,
            a.id,
            "time_decay",
            serde_json::json!({ "affinity_reason": "应被忽略" }),
            10,
        )
        .await; // wrong type → skip

        // Another session must not leak in.
        let other_user = Uuid::new_v4();
        let other_instance = seed_persona_instance(&pool, other_user).await;
        let other_session = make_session(&pool, other_user, other_instance).await;
        let b = repo
            .load_or_create(other_session, other_user, other_instance)
            .await
            .unwrap();
        seed_event_ctx(
            &pool,
            b.id,
            "message",
            serde_json::json!({ "affinity_reason": "别的会话" }),
            5,
        )
        .await;

        // Cutoff = a chat row sent now(); all seeded events above are in the
        // past, so they are all before it.
        let before = insert_cutoff_msg(&pool, session_id).await;
        let got = repo
            .recent_emotional_reasons(session_id, before, 5)
            .await
            .unwrap();
        assert_eq!(
            got,
            vec!["送了礼物很开心".to_string(), "他主动分享了心事".to_string()],
            "newest-first, empty + wrong-type + other-session rows excluded"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recent_emotional_reasons_excludes_events_after_cutoff(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        // A prior turn (before the cutoff) and a concurrent later turn whose
        // affinity event landed AFTER this message (negative secs_ago → a
        // future created_at). The cutoff must exclude the future one so a
        // racing concurrent stream cannot leak its reason into this prompt.
        seed_event_ctx(
            &pool,
            a.id,
            "message",
            serde_json::json!({ "affinity_reason": "上一轮" }),
            30,
        )
        .await;
        seed_event_ctx(
            &pool,
            a.id,
            "message",
            serde_json::json!({ "affinity_reason": "未来并发轮" }),
            -60,
        )
        .await;

        let before = insert_cutoff_msg(&pool, session_id).await;
        let got = repo
            .recent_emotional_reasons(session_id, before, 5)
            .await
            .unwrap();
        assert_eq!(
            got,
            vec!["上一轮".to_string()],
            "an affinity event created after the cutoff message must be excluded"
        );
    }

    /// Read back the tier columns the engine wrote (they are write-only from
    /// the engine's side, so nothing else surfaces them).
    async fn stored_tiers(pool: &PgPool, session_id: Uuid) -> (i16, i16) {
        sqlx::query_as::<_, (i16, i16)>(
            "SELECT bond_tier, chem_tier FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// The persisted tier is taken from the POST-delta state, at every boundary
    /// and on both sides of it, and survives the i16 round-trip to the column.
    ///
    /// It does NOT prove the ladder is single-sourced — both sides of the assert
    /// run the same `tier_index` at the same commit, so moving a threshold moves
    /// them together. That property is structural (one implementation exists),
    /// not test-enforced. The genuine two-implementation risk is the migration's
    /// inlined backfill `CASE`, which
    /// `migration_backfill_case_matches_tier_index` covers.
    ///
    /// The two lines are given DIFFERENT scores so a bond/chem mix-up in the
    /// UPDATE's bind order cannot pass.
    #[sqlx::test(migrations = "./migrations")]
    async fn stored_tier_matches_core_at_every_boundary(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        for score in [
            0.0, 0.149999, 0.15, 0.349999, 0.35, 0.619999, 0.62, 0.899999, 0.90, 1.0,
        ] {
            let user_id = Uuid::new_v4();
            let instance_id = seed_persona_instance(&pool, user_id).await;
            let session_id = make_session(&pool, user_id, instance_id).await;
            let mut a = repo
                .load_or_create(session_id, user_id, instance_id)
                .await
                .unwrap();
            // bond = (trust + intrigue) / 2, so both axes at `score` put the
            // bond line exactly on `score`. Chemistry is deliberately parked one
            // tier away (0.0 unless bond is already at the bottom) so the two
            // columns are distinguishable.
            let chem = if score < 0.15 { 0.95 } else { 0.0 };
            persist_rule(
                &repo,
                &mut a,
                AffinityDeltas {
                    trust: score,
                    intrigue: score,
                    intimacy: chem,
                    tension: chem,
                    ..Default::default()
                },
            )
            .await;

            let reloaded = repo.load(session_id).await.unwrap().unwrap();
            let (bond_tier, chem_tier) = stored_tiers(&pool, session_id).await;
            assert_eq!(
                bond_tier,
                i16::from(reloaded.bond_tier()),
                "bond_tier column disagrees with tier_index at score {score}"
            );
            assert_eq!(
                chem_tier,
                i16::from(reloaded.chem_tier()),
                "chem_tier column disagrees with tier_index at score {score}"
            );
        }
    }

    /// The one place the tier thresholds genuinely exist twice: `tier_index` in
    /// Rust, and the inlined `CASE` in migration 0049's backfill. Run the
    /// migration's own expression against the boundary set and demand it agree.
    /// Moving a threshold in Rust without touching the backfill fails here.
    #[sqlx::test(migrations = "./migrations")]
    async fn migration_backfill_case_matches_tier_index(pool: PgPool) {
        let backfill = "SELECT CASE WHEN $1 < 0.15 THEN 1 WHEN $1 < 0.35 THEN 2 \
                               WHEN $1 < 0.62 THEN 3 WHEN $1 < 0.90 THEN 4 \
                               ELSE 5 END";
        for score in [
            0.0, 0.149999, 0.15, 0.349999, 0.35, 0.619999, 0.62, 0.899999, 0.90, 1.0,
        ] {
            let from_sql: i32 = sqlx::query_scalar(backfill)
                .bind(score)
                .fetch_one(&pool)
                .await
                .unwrap();
            let from_rust = i32::from(eros_engine_core::affinity::tier_index(score));
            assert_eq!(
                from_sql, from_rust,
                "migration backfill disagrees with tier_index at {score}"
            );
        }
    }

    /// The replay chain across a real absence gap — the case that makes
    /// `state_before` worth storing at all.
    ///
    /// Also the regression guard for ghost snapshots: `record_ghost` must
    /// record the ROW, never the caller's in-memory copy. Stream callers decay
    /// and refresh their `Affinity` in memory at turn start without writing it
    /// back, so snapshotting that copy would write an audit row that contradicts
    /// the table and make the relationship appear to rebound on the next turn.
    #[sqlx::test(migrations = "./migrations")]
    async fn absence_gap_and_ghost_snapshots_stay_on_the_row(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 0.5,
                intrigue: 0.5,
                ..Default::default()
            },
        )
        .await;

        // Backdate the row, then hand `record_ghost` a copy decayed in memory
        // exactly the way the stream path does it.
        sqlx::query(
            "UPDATE engine.companion_affinity \
             SET updated_at = now() - interval '30 days' WHERE id = $1",
        )
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();

        let mut in_memory = repo.load(session_id).await.unwrap().unwrap();
        in_memory.apply_time_decay();
        in_memory.refresh_endpoints(&AffinityTuning::default());
        let decayed_intrigue = in_memory.intrigue;
        let row_intrigue: f64 =
            sqlx::query_scalar("SELECT intrigue FROM engine.companion_affinity WHERE id = $1")
                .bind(a.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            decayed_intrigue < row_intrigue,
            "precondition: 30 days must cool the in-memory copy below the row"
        );

        repo.record_ghost(&mut in_memory, None, None).await.unwrap();

        let (before, after): (serde_json::Value, serde_json::Value) = sqlx::query_as(
            "SELECT state_before, state_after FROM engine.companion_affinity_events \
             WHERE affinity_id = $1 AND event_type = 'ghost'",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let axis = |v: &serde_json::Value, k: &str| v.get(k).unwrap().as_f64().unwrap();
        for k in [
            "warmth", "trust", "intrigue", "intimacy", "patience", "tension",
        ] {
            assert_eq!(
                axis(&before, k),
                axis(&after, k),
                "a ghost moves no axis ({k})"
            );
        }
        // …but it DOES reset the decay clock, and that must not be invisible:
        // two identical snapshots would assert "nothing happened" across the
        // one thing a ghost actually changes about future state.
        assert_ne!(
            before.get("updated_at"),
            after.get("updated_at"),
            "the reset decay clock must be visible in the log"
        );
        assert_eq!(
            before.get("ghost_streak").unwrap().as_i64().unwrap() + 1,
            after.get("ghost_streak").unwrap().as_i64().unwrap()
        );
        let snap_intrigue = axis(&after, "intrigue");
        assert!(
            (snap_intrigue - row_intrigue).abs() < 1e-9,
            "ghost snapshot must record the row ({row_intrigue}), \
             not the caller's decayed copy ({decayed_intrigue}); got {snap_intrigue}"
        );
    }

    /// A row that has never been through `persist_with_event` still reads as
    /// tier 1 — the column DEFAULT is derived from an all-zero fresh row, not
    /// picked.
    #[sqlx::test(migrations = "./migrations")]
    async fn fresh_row_defaults_to_bottom_tier(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        assert_eq!(stored_tiers(&pool, session_id).await, (1, 1));
        assert_eq!(a.bond_tier(), 1);
        assert_eq!(a.chem_tier(), 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn generated_bond_chemistry_match_core(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                warmth: 0.5,
                trust: 0.4,
                intrigue: 0.6,
                intimacy: 0.3,
                patience: 0.0,
                tension: 0.2,
            },
        )
        .await;
        let (bond, chemistry): (f64, f64) =
            sqlx::query_as("SELECT bond, chemistry FROM engine.companion_affinity WHERE id = $1")
                .bind(a.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!((bond - a.bond_score()).abs() < 1e-9);
        assert!((chemistry - a.chemistry_score()).abs() < 1e-9);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_writes_tier_columns(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        // Push chemistry high → romantic.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                intimacy: 0.9,
                tension: 0.9,
                ..Default::default()
            },
        )
        .await;
        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        // chemistry = (0.9 + 0.9) / 2 = 0.9 → tier 5.
        assert_eq!(reloaded.chem_tier(), 5);
        // The columns are a projection of exactly that, never re-derived in SQL.
        assert_eq!(stored_tiers(&pool, session_id).await, (1, 5));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn migration_0048_levels_and_composites(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        assert_eq!(a.warmth_grade, 2);
        assert_eq!(a.patience_grade, 2);
        // Fresh row: lines 0 ⇒ endpoints at the level-2 damped base — the DB
        // default is the exact derivation expression, so parity is tight.
        let expect = (1.0 / 3.0) * (1.0 - 0.35 * 10.0 / 13.0);
        assert!((a.warmth - expect).abs() < 1e-9);
        assert!((a.patience - expect).abs() < 1e-9);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_levels_and_derives_endpoints(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let t = AffinityTuning::default();
        let grades = AxisGrades {
            intimacy: 4,
            tension: 4,
            ..Default::default()
        };
        let levels = EndpointLevelReads {
            warmth: Some(3),
            patience: Some(1),
        };
        repo.persist_with_event(
            &mut a,
            &grades,
            &AffinityDeltas::default(),
            1.0,
            &t,
            "message",
            serde_json::json!({}),
            None,
            levels,
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();

        assert_eq!(a.warmth_grade, 3);
        assert_eq!(a.patience_grade, 1);
        // warmth = 2/3 · B(chem) at decay ≈ 1 (fresh turn re-anchors the clock).
        let chem = a.chemistry_score();
        assert!(chem > 0.0);
        assert!(
            (a.warmth - (2.0 / 3.0) * eros_engine_core::affinity::endpoint_boost(chem)).abs()
                < 1e-6
        );
        // patience level 1 with bond 0 ⇒ floor φ·0 = 0.
        assert!(a.patience.abs() < 1e-9);
        // DB row mirrors the derivation and the levels.
        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        assert_eq!(reloaded.warmth_grade, 3);
        assert!((reloaded.warmth - a.warmth).abs() < 1e-9);
        // Event context carries the endpoint audit keys.
        let ctx: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1 \
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(ctx["warmth_grade"], serde_json::json!(3));
        assert_eq!(ctx["patience_grade"], serde_json::json!(1));
        assert!(ctx["units"]["chem"].is_f64());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_none_levels_hold_and_rule_patience_is_discarded(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        // Skipped-eval shape: no levels, a (hypothetical) rule patience nudge.
        // The stored level holds at its default 2 and the nudge is discarded —
        // patience stays exactly the level-2 derivation over bond 0.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                patience: 0.4,
                ..Default::default()
            },
        )
        .await;

        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        assert_eq!(reloaded.warmth_grade, 2);
        assert_eq!(reloaded.patience_grade, 2);
        let expect = (1.0 / 3.0) * eros_engine_core::affinity::endpoint_boost(0.0);
        assert!(
            (reloaded.patience - expect).abs() < 1e-6,
            "rule patience must be discarded; got {}",
            reloaded.patience
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn label_changes_recorded_on_tier_crossing_and_null_otherwise(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        // Big positive turn crosses bond tier 1 → 4.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 0.9,
                intrigue: 0.9,
                ..Default::default()
            },
        )
        .await;
        // Flat turn crosses nothing.
        persist_rule(&repo, &mut a, AffinityDeltas::default()).await;
        let rows: Vec<Option<serde_json::Value>> = sqlx::query_scalar(
            "SELECT label_changes FROM engine.companion_affinity_events \
             WHERE affinity_id = $1 ORDER BY created_at ASC, id ASC",
        )
        .bind(a.id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);
        let first = rows[0].as_ref().expect("first turn records a label change");
        assert!(
            first.get("bond").is_some(),
            "bond transition recorded: {first}"
        );
        assert!(rows[1].is_none(), "flat turn records NULL label_changes");
    }

    /// The `tier_reached` journal rows of a relationship: (dedup key, summary,
    /// affinity event, row id), by key.
    async fn tier_rows(
        pool: &PgPool,
        instance_id: Uuid,
    ) -> Vec<(String, String, Option<Uuid>, Uuid)> {
        sqlx::query_as(
            "SELECT dedup_key, summary, affinity_event_id, id \
             FROM engine.relationship_journal \
             WHERE instance_id = $1 AND kind = 'tier_reached' ORDER BY dedup_key",
        )
        .bind(instance_id)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn tier_up_writes_first_reach_only_and_down_within_24h_undoes_it(pool: PgPool) {
        use crate::journal::local_date;
        use chrono_tz::Asia::Tokyo;
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let up = || AffinityDeltas {
            trust: 0.2,
            intrigue: 0.2,
            ..Default::default()
        };
        let down = || AffinityDeltas {
            trust: -0.2,
            intrigue: -0.2,
            ..Default::default()
        };

        // acquaintance → friend: the first reach is journaled, pointing at the
        // event row, dated in the user's timezone.
        let day_before = local_date(Utc::now(), Some(Tokyo));
        persist_rule_in(&repo, &mut a, up(), Some(Tokyo)).await;
        let day_after = local_date(Utc::now(), Some(Tokyo));
        assert_eq!(
            a.bond_label(),
            eros_engine_core::affinity::BondLabel::Friend
        );
        let event_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let rows = tier_rows(&pool, instance_id).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].0.as_str(), rows[0].1.as_str(), rows[0].2),
            ("bond:friend", "你们的关系到了「朋友」", Some(event_id))
        );
        let (on, source, realm, recurrence): (chrono::NaiveDate, String, String, String) =
            sqlx::query_as(
                "SELECT occurred_on, source, realm, recurrence \
                 FROM engine.relationship_journal WHERE id = $1",
            )
            .bind(rows[0].3)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!((day_before..=day_after).contains(&on), "dated {on}");
        assert_eq!(
            (source.as_str(), realm.as_str(), recurrence.as_str()),
            ("engine", "real", "none")
        );

        // Back down within 24 hours: the moment is undone.
        persist_rule(&repo, &mut a, down()).await;
        assert_eq!(
            a.bond_label(),
            eros_engine_core::affinity::BondLabel::Acquaintance
        );
        assert!(tier_rows(&pool, instance_id).await.is_empty());

        // Reached again: the undone moment is celebrated afresh.
        persist_rule(&repo, &mut a, up()).await;
        let rows = tier_rows(&pool, instance_id).await;
        assert_eq!(rows.len(), 1);
        let kept_id = rows[0].3;

        // A moment older than 24 hours survives a drop, and reaching the tier
        // again writes no second row.
        sqlx::query(
            "UPDATE engine.relationship_journal SET created_at = now() - interval '25 hours' \
             WHERE id = $1",
        )
        .bind(kept_id)
        .execute(&pool)
        .await
        .unwrap();
        persist_rule(&repo, &mut a, down()).await;
        assert_eq!(
            a.bond_label(),
            eros_engine_core::affinity::BondLabel::Acquaintance
        );
        assert_eq!(tier_rows(&pool, instance_id).await[0].3, kept_id);
        persist_rule(&repo, &mut a, up()).await;
        let rows = tier_rows(&pool, instance_id).await;
        assert_eq!(rows.len(), 1, "first reach only");
        assert_eq!(rows[0].3, kept_id);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_fall_undoes_only_labels_above_it_on_its_own_line(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        // bond: friend, then confidant; chemistry: crush.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 0.2,
                intrigue: 0.2,
                ..Default::default()
            },
        )
        .await;
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 0.6,
                intrigue: 0.6,
                intimacy: 0.5,
                tension: 0.5,
                ..Default::default()
            },
        )
        .await;
        let keys = |rows: Vec<(String, String, Option<Uuid>, Uuid)>| -> Vec<String> {
            rows.into_iter().map(|r| r.0).collect()
        };
        assert_eq!(
            keys(tier_rows(&pool, instance_id).await),
            ["bond:confidant", "bond:friend", "chemistry:crush"]
        );

        // bond falls to close_friend: confidant goes; friend (below) and the
        // other line's moment stay.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: -0.2,
                intrigue: -0.2,
                ..Default::default()
            },
        )
        .await;
        assert_eq!(
            a.bond_label(),
            eros_engine_core::affinity::BondLabel::CloseFriend
        );
        assert_eq!(
            keys(tier_rows(&pool, instance_id).await),
            ["bond:friend", "chemistry:crush"]
        );

        // chemistry falls to flirtation: crush goes, the bond line is untouched.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                intimacy: -0.3,
                tension: -0.3,
                ..Default::default()
            },
        )
        .await;
        assert_eq!(
            a.chemistry_label(),
            eros_engine_core::affinity::ChemistryLabel::Flirtation
        );
        assert_eq!(keys(tier_rows(&pool, instance_id).await), ["bond:friend"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn negative_labels_and_climbing_back_write_no_journal_rows(pool: PgPool) {
        use eros_engine_core::affinity::{BondLabel, ChemistryLabel};
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        let lines = |bond: f64, chem: f64| AffinityDeltas {
            trust: bond,
            intrigue: bond,
            intimacy: chem,
            tension: chem,
            ..Default::default()
        };

        // Both lines from 0 down through dislike / hatred and resentment, back
        // up through dislike to acquaintance / spark, then to friend /
        // flirtation.
        for (bond_d, chem_d, bond, chem) in [
            (0.05, 0.05, BondLabel::Acquaintance, ChemistryLabel::Spark),
            (-0.25, -0.25, BondLabel::Dislike, ChemistryLabel::Resentment),
            (-0.3, 0.0, BondLabel::Hatred, ChemistryLabel::Resentment),
            (0.25, 0.0, BondLabel::Dislike, ChemistryLabel::Resentment),
            (0.3, 0.25, BondLabel::Acquaintance, ChemistryLabel::Spark),
            (0.15, 0.15, BondLabel::Friend, ChemistryLabel::Flirtation),
        ] {
            persist_rule(&repo, &mut a, lines(bond_d, chem_d)).await;
            assert_eq!((a.bond_label(), a.chemistry_label()), (bond, chem));
        }
        let keys: Vec<String> = tier_rows(&pool, instance_id)
            .await
            .into_iter()
            .map(|r| r.0)
            .collect();
        assert_eq!(keys, ["bond:friend", "chemistry:flirtation"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn effective_line_deltas_are_exact(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        // A trust rule delta at a fresh seed lands 1:1 (tier 1, no penalty):
        // before bond = 0, after bond = (0.9 + 0)/2 = 0.45 — the event must
        // carry the exact before/after line delta, not a folded axis delta.
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 0.9,
                ..Default::default()
            },
        )
        .await;
        let line: serde_json::Value = sqlx::query_scalar(
            "SELECT effective_line_deltas FROM engine.companion_affinity_events \
             WHERE affinity_id = $1 ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let bond = line["bond"].as_f64().unwrap();
        assert!((bond - 0.45).abs() < 1e-9, "exact bond delta, got {bond}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_with_event_stores_openrouter_audit_trio(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        // FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen-aff").await;

        repo.persist_with_event(
            &mut a,
            &AxisGrades {
                trust: 2,
                ..Default::default()
            },
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({}),
            Some("gen-aff"),
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();

        // Since B1 the event row keeps ONE audit column: the join key. Model
        // and usage live in engine.llm_generations, keyed on it.
        let (generation_id, model, usage): (
            Option<String>,
            Option<String>,
            Option<serde_json::Value>,
        ) = sqlx::query_as(
            "SELECT e.generation_id, g.model, g.usage \
               FROM engine.companion_affinity_events e \
               LEFT JOIN engine.llm_generations g ON g.generation_id = e.generation_id \
              WHERE e.affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(generation_id.as_deref(), Some("gen-aff"));
        // Through the join, not off the row: these are what `seed_generation`
        // put in the PARENT. Break the join and both come back NULL.
        assert_eq!(model.as_deref(), Some(crate::testutil::SEEDED_MODEL));
        assert_eq!(usage, Some(crate::testutil::seeded_usage()));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn event_state_snapshots_close_the_replay_chain(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        for trust in [0.4_f64, 0.3_f64] {
            persist_rule(
                &repo,
                &mut a,
                AffinityDeltas {
                    trust,
                    ..Default::default()
                },
            )
            .await;
        }

        let rows: Vec<(serde_json::Value, serde_json::Value, serde_json::Value)> = sqlx::query_as(
            "SELECT state_before, state_after, effective_deltas \
             FROM engine.companion_affinity_events \
             WHERE affinity_id = $1 ORDER BY created_at ASC, id ASC",
        )
        .bind(a.id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);

        let axis = |v: &serde_json::Value, k: &str| v.get(k).unwrap().as_f64().unwrap();

        for (before, after, effective) in &rows {
            // Within a row the snapshots bracket exactly the delta application.
            for k in [
                "warmth", "trust", "intrigue", "intimacy", "patience", "tension",
            ] {
                assert!(
                    (axis(after, k) - axis(before, k) - axis(effective, k)).abs() < 1e-9,
                    "state_after - state_before must equal effective_deltas on {k}"
                );
            }
            // The snapshot records the derived values as they stood, so a
            // replay never has to re-derive them under later thresholds.
            assert!(
                (axis(after, "bond") - (axis(after, "trust") + axis(after, "intrigue")) / 2.0)
                    .abs()
                    < 1e-9
            );
            assert!(after.get("bond_tier").is_some());
            assert!(after.get("chem_tier").is_some());
            assert!(after.get("warmth_grade").is_some());
        }

        // Consecutive turns with no elapsed gap chain exactly: the second
        // turn's baseline IS the first turn's result. Where a gap exists this
        // difference is the absence effect, which previously appeared nowhere.
        for k in ["trust", "intrigue", "intimacy", "tension"] {
            assert!(
                (axis(&rows[0].1, k) - axis(&rows[1].0, k)).abs() < 1e-9,
                "previous state_after must be the next state_before on {k}"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ghost_event_writes_equal_state_snapshots(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        repo.record_ghost(&mut a, None, None).await.unwrap();

        let (before, after): (Option<serde_json::Value>, Option<serde_json::Value>) =
            sqlx::query_as(
                "SELECT state_before, state_after FROM engine.companion_affinity_events \
                 WHERE affinity_id = $1 AND event_type = 'ghost'",
            )
            .bind(a.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        // No axis moves, but both are written — a NULL here would put a hole
        // back in the chain.
        let (before, after) = (before.expect("state_before"), after.expect("state_after"));
        for k in [
            "warmth", "trust", "intrigue", "intimacy", "patience", "tension",
        ] {
            assert_eq!(before.get(k), after.get(k), "a ghost moves no axis ({k})");
        }
        assert_ne!(before.get("total_ghosts"), after.get("total_ghosts"));
    }

    /// Read the newest event's `user_message_id` for a session straight from
    /// the table, so these tests don't depend on the row struct being right.
    async fn newest_event_user_message_id(pool: &PgPool, session_id: Uuid) -> Option<Uuid> {
        sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT e.user_message_id \
             FROM engine.companion_affinity_events e \
             JOIN engine.companion_affinity a ON a.id = e.affinity_id \
             WHERE a.session_id = $1 \
             ORDER BY e.created_at DESC, e.id DESC LIMIT 1",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_with_event_stores_user_message_id(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let umid = insert_cutoff_msg(&pool, session_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        repo.persist_with_event(
            &mut a,
            &AxisGrades::default(),
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            Some(umid),
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            newest_event_user_message_id(&pool, session_id).await,
            Some(umid)
        );
        // The row struct carries it too, on both readers.
        let latest = repo.latest_turn_event(session_id).await.unwrap().unwrap();
        assert_eq!(latest.user_message_id, Some(umid));
        let listed = repo.list_events(session_id, 10, 0, None).await.unwrap();
        assert_eq!(listed[0].user_message_id, Some(umid));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_with_event_none_reads_back_null(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        persist_rule(&repo, &mut a, AffinityDeltas::default()).await;

        assert_eq!(newest_event_user_message_id(&pool, session_id).await, None);
        let latest = repo.latest_turn_event(session_id).await.unwrap().unwrap();
        assert_eq!(latest.user_message_id, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn record_ghost_stores_user_message_id(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let umid = insert_cutoff_msg(&pool, session_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        repo.record_ghost(&mut a, Some(umid), None).await.unwrap();

        assert_eq!(
            newest_event_user_message_id(&pool, session_id).await,
            Some(umid)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn user_message_id_is_a_real_foreign_key(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        // An id that is not a chat_messages row must be rejected by the DB,
        // not silently stored — proves the FK exists, not just the column.
        let err = repo
            .record_ghost(&mut a, Some(Uuid::new_v4()), None)
            .await
            .expect_err("unknown message id must violate the FK");
        let db_err = err.as_database_error().expect("a database error");
        assert!(
            db_err.is_foreign_key_violation(),
            "expected a foreign-key violation, got {db_err:?}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deleting_the_message_nulls_the_pointer_and_keeps_the_event(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let umid = insert_cutoff_msg(&pool, session_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        repo.record_ghost(&mut a, Some(umid), None).await.unwrap();

        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(umid)
            .execute(&pool)
            .await
            .unwrap();

        // SET NULL, not CASCADE: the event survives, the pointer is blanked.
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "event row must survive the message delete");
        assert_eq!(newest_event_user_message_id(&pool, session_id).await, None);
    }

    /// persist_rule with a caller-chosen context payload, for reason-history
    /// tests. Same rule-only shape as `persist_rule`.
    async fn persist_with_context(
        repo: &AffinityRepo<'_>,
        a: &mut Affinity,
        context: serde_json::Value,
    ) {
        repo.persist_with_event(
            a,
            &AxisGrades::default(),
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            context,
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn feeling_clause_roundtrip(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;

        let a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        assert_eq!(a.feeling_clause, None);
        assert_eq!(a.feeling_clause_at, None);

        // Fixed, microsecond-aligned instants: TIMESTAMPTZ stores micros, so
        // a nanosecond-bearing Utc::now() round-trips truncated on platforms
        // whose clock has nanosecond resolution (CI Linux; macOS happens to
        // tick in micros and hides it).
        let t1 = DateTime::from_timestamp(1_756_000_000, 0).unwrap();
        repo.set_feeling_clause(session_id, "他最近有点让我心软。", t1)
            .await
            .unwrap();
        let b = repo.load(session_id).await.unwrap().unwrap();
        assert_eq!(b.feeling_clause.as_deref(), Some("他最近有点让我心软。"));
        assert_eq!(b.feeling_clause_at, Some(t1));

        // Newer-state overwrite wins — one authoritative clause per session.
        let t2 = t1 + chrono::Duration::seconds(5);
        repo.set_feeling_clause(session_id, "现在只觉得他烦。", t2)
            .await
            .unwrap();
        let c = repo.load(session_id).await.unwrap().unwrap();
        assert_eq!(c.feeling_clause.as_deref(), Some("现在只觉得他烦。"));

        // A summary derived from OLDER state loses the race: the as-of guard
        // drops the write instead of regressing the clause.
        let t0 = t1 - chrono::Duration::seconds(5);
        repo.set_feeling_clause(session_id, "过期的旧总结。", t0)
            .await
            .unwrap();
        let d = repo.load(session_id).await.unwrap().unwrap();
        assert_eq!(d.feeling_clause.as_deref(), Some("现在只觉得他烦。"));
        assert_eq!(d.feeling_clause_at, Some(t2));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recent_reasons_newest_first_skips_reasonless(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();

        persist_with_context(
            &repo,
            &mut a,
            serde_json::json!({"affinity_reason": "第一条"}),
        )
        .await;
        // Reason-less event (skip-reason-only row) must be passed over.
        persist_with_context(
            &repo,
            &mut a,
            serde_json::json!({"eval_skip_reason": "short_user_msg"}),
        )
        .await;
        persist_with_context(
            &repo,
            &mut a,
            serde_json::json!({"affinity_reason": "第二条"}),
        )
        .await;

        // Deterministic ordering: created_at ties are possible under same-now();
        // the query orders by (created_at DESC, id DESC), so spread them out.
        sqlx::query(
            "UPDATE engine.companion_affinity_events e SET created_at = created_at - interval '1 minute' \
             WHERE e.context->>'affinity_reason' = '第一条'",
        )
        .execute(&pool)
        .await
        .unwrap();

        let rs = repo.recent_reasons(session_id, 5).await.unwrap();
        assert_eq!(rs, vec!["第二条".to_string(), "第一条".to_string()]);

        let capped = repo.recent_reasons(session_id, 1).await.unwrap();
        assert_eq!(capped, vec!["第二条".to_string()]);
    }

    /// Spec 2026-11-27-together-action-groups-design.md §5.3: a two-line
    /// refusal drops each line by its own rule; bond at tier 1 lands in tier
    /// −1 (affinity 5.1 §5.2), chemistry one tier down, and the audit says
    /// `both`.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_two_line_refusal_drops_both_lines(pool: PgPool) {
        use eros_engine_core::affinity::{tier_drop_target, AffinityLine};
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        // Bond 0.10 (tier 1), chemistry 0.80 (tier 4).
        sqlx::query(
            "UPDATE engine.companion_affinity SET trust=0.1, intrigue=0.1, intimacy=0.9, tension=0.7 \
             WHERE id=$1",
        )
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();
        repo.persist_with_event(
            &mut a,
            &AxisGrades::default(),
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[AffinityLine::Bond, AffinityLine::Chemistry],
            1.0,
            None,
        )
        .await
        .unwrap();
        let (trust, intrigue, intimacy, tension): (f64, f64, f64, f64) = sqlx::query_as(
            "SELECT trust, intrigue, intimacy, tension FROM engine.companion_affinity WHERE id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let bond = (trust + intrigue) / 2.0;
        assert!(
            (bond - tier_drop_target(AffinityLine::Bond, 0.10)).abs() < 1e-9,
            "bond {bond} at tier 1 lands in tier −1"
        );
        let chem = (intimacy + tension) / 2.0;
        assert!(
            (chem - tier_drop_target(AffinityLine::Chemistry, 0.80)).abs() < 1e-3,
            "chemistry {chem} lands one tier down"
        );
        let context: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(context["tier_drop"], "both", "{context}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn refused_action_drops_its_line_one_tier_from_the_pre_turn_snapshot(pool: PgPool) {
        use eros_engine_core::affinity::{tier_drop_target, AffinityLine};
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        // Chemistry 0.80 (tier 4), bond 0.45 (tier 3), something buffered on both lines.
        sqlx::query(
            "UPDATE engine.companion_affinity SET trust=0.5, intrigue=0.4, intimacy=0.9, tension=0.7, \
             pending_deltas='{\"trust\":0.01,\"intrigue\":0.01,\"intimacy\":0.02,\"tension\":0.02}'::jsonb \
             WHERE id=$1",
        )
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();

        repo.persist_with_event(
            &mut a,
            // The judge graded the refused line UP and the other line up too.
            &AxisGrades {
                intimacy: 3,
                trust: 1,
                ..Default::default()
            },
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[AffinityLine::Chemistry],
            1.0,
            None,
        )
        .await
        .unwrap();

        let (intimacy, tension, trust, chem_tier, pending): (
            f64,
            f64,
            f64,
            i16,
            serde_json::Value,
        ) = sqlx::query_as(
            "SELECT intimacy, tension, trust, chem_tier, pending_deltas \
                 FROM engine.companion_affinity WHERE id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        // tension decays lazily by the minutes since seeding — negligible here.
        let line = (intimacy + tension) / 2.0;
        // Bond tier 3 takes a tenth off the chemistry drop (spec 2026-12-19-
        // goodwill-and-bond-soften-a-refusals-drop-design.md §3).
        let full = tier_drop_target(AffinityLine::Chemistry, 0.80);
        assert!(
            (line - (full + 0.1 * (0.80 - full))).abs() < 1e-3,
            "line {line} must land at the drop target, the judge's +3 discarded"
        );
        assert_eq!(chem_tier, 3);
        assert!(
            trust > 0.5,
            "the other line still follows the judge: trust {trust}"
        );
        assert_eq!(pending["intimacy"].as_f64(), Some(0.0));
        assert_eq!(pending["tension"].as_f64(), Some(0.0));

        let context: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(context["tier_drop"], "chemistry");
        assert_eq!(context["pending_after"]["intimacy"].as_f64(), Some(0.0));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn no_tier_drop_leaves_no_context_key(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        repo.persist_with_event(
            &mut a,
            &AxisGrades::default(),
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning::default(),
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();
        let context: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(context.get("tier_drop").is_none(), "{context}");
    }

    /// A fresh relationship with its four line axes as given, last written
    /// `days_ago` days ago, its tier columns as stored at that time.
    async fn relationship_at(
        pool: &PgPool,
        (trust, intrigue, intimacy, tension): (f64, f64, f64, f64),
        days_ago: i32,
    ) -> Affinity {
        let repo = AffinityRepo { pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session = make_session(pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity \
                SET trust = $2, intrigue = $3, intimacy = $4, tension = $5, \
                    bond_tier = $6, chem_tier = $7, \
                    updated_at = now() - make_interval(days => $8) \
              WHERE id = $1",
        )
        .bind(a.id)
        .bind(trust)
        .bind(intrigue)
        .bind(intimacy)
        .bind(tension)
        .bind(i16::from(eros_engine_core::affinity::signed_tier(
            (trust + intrigue) / 2.0,
        )))
        .bind(i16::from(eros_engine_core::affinity::signed_tier(
            (intimacy + tension) / 2.0,
        )))
        .bind(days_ago)
        .execute(pool)
        .await
        .unwrap();
        repo.load(session).await.unwrap().expect("row")
    }

    /// One turn with neutral grades and `tier_drop`; whether chemistry fell.
    async fn neutral_turn(pool: &PgPool, a: &mut Affinity, tier_drop: &[AffinityLine]) -> bool {
        AffinityRepo { pool }
            .persist_with_event(
                a,
                &AxisGrades::default(),
                &AffinityDeltas::default(),
                1.0,
                &AffinityTuning::default(),
                "message",
                serde_json::json!({}),
                None,
                EndpointLevelReads::default(),
                None,
                None,
                None,
                tier_drop,
                1.0,
                None,
            )
            .await
            .unwrap()
    }

    /// The fall is read inside the write, against the post-decay snapshot: a
    /// refused action's chemistry drop is one, a bond drop is not, and a tier
    /// that decay alone carried down is not either.
    #[sqlx::test(migrations = "./migrations")]
    async fn persist_with_event_reports_a_chemistry_tier_fall(pool: PgPool) {
        // Both lines at 0.45, tier 3.
        let mut a = relationship_at(&pool, (0.45, 0.45, 0.45, 0.45), 0).await;
        assert!(neutral_turn(&pool, &mut a, &[AffinityLine::Chemistry]).await);
        assert_eq!(a.chem_tier(), 2);

        let mut a = relationship_at(&pool, (0.45, 0.45, 0.45, 0.45), 0).await;
        assert!(!neutral_turn(&pool, &mut a, &[AffinityLine::Bond]).await);
        assert_eq!((a.bond_tier(), a.chem_tier()), (2, 3));

        // Chemistry 0.355, stored at tier 3; four days of tension decay
        // (−0.02) carry it to 0.345, tier 2, before the turn grades.
        let mut a = relationship_at(&pool, (0.0, 0.0, 0.35, 0.36), 4).await;
        let stored: i16 =
            sqlx::query_scalar("SELECT chem_tier FROM engine.companion_affinity WHERE id = $1")
                .bind(a.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored, 3);
        assert!(!neutral_turn(&pool, &mut a, &[]).await);
        assert_eq!(a.chem_tier(), 2);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn refused_action_clears_only_its_lines_pending_when_the_gate_buffers(pool: PgPool) {
        use eros_engine_core::affinity::{tier_drop_target, AffinityLine};
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity SET trust=0.5, intrigue=0.4, intimacy=0.9, tension=0.7, \
             pending_deltas='{\"trust\":0.01,\"intrigue\":0.01,\"intimacy\":0.02,\"tension\":0.02}'::jsonb \
             WHERE id=$1",
        )
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();

        // A high delta threshold keeps this turn's movement buffered, so the
        // clear of the refused line's axes is the only thing zeroing them.
        repo.persist_with_event(
            &mut a,
            &AxisGrades {
                intimacy: 3,
                trust: 1,
                ..Default::default()
            },
            &AffinityDeltas::default(),
            1.0,
            &AffinityTuning {
                delta_threshold: 0.5,
                ..Default::default()
            },
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[AffinityLine::Chemistry],
            1.0,
            None,
        )
        .await
        .unwrap();

        let (intimacy, tension, chem_tier, pending): (f64, f64, i16, serde_json::Value) =
            sqlx::query_as(
                "SELECT intimacy, tension, chem_tier, pending_deltas \
                 FROM engine.companion_affinity WHERE id = $1",
            )
            .bind(a.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let context: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let line = (intimacy + tension) / 2.0;
        // Bond tier 3 takes a tenth off the chemistry drop (spec 2026-12-19-
        // goodwill-and-bond-soften-a-refusals-drop-design.md §3).
        let full = tier_drop_target(AffinityLine::Chemistry, 0.80);
        assert!(
            (line - (full + 0.1 * (0.80 - full))).abs() < 1e-3,
            "line {line}"
        );
        assert_eq!(chem_tier, 3);
        for (where_, p) in [("row", &pending), ("event", &context["pending_after"])] {
            assert_eq!(p["intimacy"].as_f64(), Some(0.0), "{where_}: {p}");
            assert_eq!(p["tension"].as_f64(), Some(0.0), "{where_}: {p}");
            assert!(
                p["trust"].as_f64().is_some_and(|v| v != 0.0),
                "{where_}: the other line's buffer must survive: {p}"
            );
        }
    }

    /// One turn event with an explicit `created_at`, a `state_after` carrying
    /// the given `warmth` and `patience` (a `None` leaves its key out; both
    /// `None` leaves `state_after` NULL, as on a pre-4.1 row), an optional
    /// audit generation and an optional skip marker.
    #[allow(clippy::too_many_arguments)]
    async fn seed_patience_event(
        pool: &PgPool,
        affinity_id: Uuid,
        event_type: &str,
        warmth: Option<f64>,
        patience: Option<f64>,
        generation: Option<&str>,
        skip: Option<&str>,
        at: DateTime<Utc>,
    ) {
        if let Some(g) = generation {
            sqlx::query(
                "INSERT INTO engine.llm_generations (generation_id, task) \
                 VALUES ($1, 'affinity_evaluation') ON CONFLICT DO NOTHING",
            )
            .bind(g)
            .execute(pool)
            .await
            .unwrap();
        }
        let context = match skip {
            Some(s) => serde_json::json!({ "eval_skip_reason": s }),
            None => serde_json::json!({}),
        };
        let mut endpoints = serde_json::Map::new();
        if let Some(w) = warmth {
            endpoints.insert("warmth".into(), w.into());
        }
        if let Some(p) = patience {
            endpoints.insert("patience".into(), p.into());
        }
        let state_after = (!endpoints.is_empty()).then_some(serde_json::Value::Object(endpoints));
        sqlx::query(
            "INSERT INTO engine.companion_affinity_events \
               (affinity_id, event_type, deltas, effective_deltas, context, \
                state_after, generation_id, created_at) \
             VALUES ($1, $2, '{}'::jsonb, '{}'::jsonb, $3, $4, $5, $6)",
        )
        .bind(affinity_id)
        .bind(event_type)
        .bind(context)
        .bind(state_after)
        .bind(generation)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn last_judged_endpoints_reads_judged_message_turns_newest_first(pool: PgPool) {
        use chrono::TimeZone;
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session = make_session(&pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        let at = |mins: i64| t0 + chrono::Duration::minutes(mins);
        let ends = |warmth: f64, patience: f64| JudgedEndpoints {
            warmth,
            patience,
            patience_grade: 2,
        };

        // Judged turns: (warmth, patience) 0.60/0.10 (t+1), 0.70/0.20 (t+3),
        // 0.80/0.30 (t+6), 0.90/0.40 (t+8).
        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.60),
            Some(0.10),
            Some("g1"),
            None,
            at(1),
        )
        .await;
        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.70),
            Some(0.20),
            Some("g2"),
            None,
            at(3),
        )
        .await;
        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.80),
            Some(0.30),
            Some("g3"),
            None,
            at(6),
        )
        .await;
        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.90),
            Some(0.40),
            Some("g4"),
            None,
            at(8),
        )
        .await;
        // Not judged: the eval was skipped.
        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.51),
            Some(0.91),
            None,
            Some("short_user_msg"),
            at(4),
        )
        .await;
        // Not judged: the eval failed, so no generation came back and no skip
        // was stamped.
        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.52),
            Some(0.92),
            None,
            None,
            at(5),
        )
        .await;
        // Not turns of this kind, whatever they carry.
        for (i, kind) in ["gift", "ghost", "proactive", "time_decay", "life_choice"]
            .into_iter()
            .enumerate()
        {
            let g = format!("other-{i}");
            seed_patience_event(
                &pool,
                a.id,
                kind,
                Some(0.53),
                Some(0.93),
                Some(&g),
                None,
                at(7),
            )
            .await;
        }
        // A pre-4.1 row carries no state to read.
        seed_patience_event(
            &pool,
            a.id,
            "message",
            None,
            None,
            Some("g-old"),
            None,
            at(9),
        )
        .await;
        // A judged row whose state has no warmth is no endpoint pair.
        seed_patience_event(
            &pool,
            a.id,
            "message",
            None,
            Some(0.15),
            Some("g-no-warmth"),
            None,
            at(2),
        )
        .await;
        // Another session's judged turn never leaks in.
        let other = make_session(&pool, user_id, instance_id).await;
        let b = repo
            .load_or_create(other, user_id, instance_id)
            .await
            .unwrap();
        seed_patience_event(
            &pool,
            b.id,
            "message",
            Some(0.54),
            Some(0.94),
            Some("g-b"),
            None,
            at(10),
        )
        .await;

        assert_eq!(
            repo.last_judged_endpoints(session, None, 10).await.unwrap(),
            vec![
                ends(0.90, 0.40),
                ends(0.80, 0.30),
                ends(0.70, 0.20),
                ends(0.60, 0.10)
            ]
        );
        assert_eq!(
            repo.last_judged_endpoints(session, None, 3).await.unwrap(),
            vec![ends(0.90, 0.40), ends(0.80, 0.30), ends(0.70, 0.20)],
            "newest first, limited"
        );
        // `since` is exclusive: a turn written at the ask's own instant is
        // before it.
        assert_eq!(
            repo.last_judged_endpoints(session, Some(at(3)), 10)
                .await
                .unwrap(),
            vec![ends(0.90, 0.40), ends(0.80, 0.30)]
        );
        assert_eq!(
            repo.last_judged_endpoints(session, Some(at(8)), 10)
                .await
                .unwrap(),
            Vec::<JudgedEndpoints>::new()
        );
    }

    /// A fresh session and its affinity row.
    async fn fresh_affinity(pool: &PgPool) -> (Uuid, Affinity) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session = make_session(pool, user_id, instance_id).await;
        let a = AffinityRepo { pool }
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        (session, a)
    }

    /// The session's `relationship` events, oldest first: their `context`,
    /// `user_message_id` and `created_at`.
    async fn relationship_events(
        pool: &PgPool,
        session: Uuid,
    ) -> Vec<(serde_json::Value, Option<Uuid>, DateTime<Utc>)> {
        sqlx::query_as(
            "SELECT e.context, e.user_message_id, e.created_at \
               FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity a ON a.id = e.affinity_id \
              WHERE a.session_id = $1 AND e.event_type = 'relationship' \
              ORDER BY e.created_at, e.id",
        )
        .bind(session)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// Move the session's status in one transaction, as a status caller does.
    async fn move_status(
        pool: &PgPool,
        session: Uuid,
        status: RelationshipStatus,
        cause: RelationshipCause,
    ) -> bool {
        let mut tx = pool.begin().await.unwrap();
        let from = AffinityRepo::relationship_for_update_in_tx(&mut tx, session)
            .await
            .unwrap()
            .expect("row");
        let to = Relationship {
            status,
            cold_war_since: from.cold_war_since,
        };
        let write = AffinityRepo::write_relationship_in_tx(
            &mut tx,
            session,
            from,
            to,
            cause,
            &AffinityTuning::default(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        write.wrote
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_new_row_reads_none_without_a_cold_war(pool: PgPool) {
        let (session, a) = fresh_affinity(&pool).await;
        assert_eq!(a.relationship, Relationship::default());
        assert!(!a.relationship.cold_war());
        let loaded = AffinityRepo { pool: &pool }.load(session).await.unwrap();
        assert_eq!(loaded.unwrap().relationship, Relationship::default());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn write_relationship_writes_the_row_and_one_event(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session, a) = fresh_affinity(&pool).await;
        let choice_id = Uuid::new_v4();

        let mut tx = pool.begin().await.unwrap();
        let from = AffinityRepo::relationship_for_update_in_tx(&mut tx, session)
            .await
            .unwrap()
            .expect("the session has a row");
        assert_eq!(from, Relationship::default());
        let dating = Relationship {
            status: RelationshipStatus::Dating,
            cold_war_since: None,
        };
        let wrote = AffinityRepo::write_relationship_in_tx(
            &mut tx,
            session,
            from,
            dating,
            RelationshipCause::Choice(choice_id),
            &AffinityTuning::default(),
        )
        .await
        .unwrap();
        assert!(wrote.wrote);
        // The same relationship again: nothing to write.
        let again = AffinityRepo::write_relationship_in_tx(
            &mut tx,
            session,
            dating,
            dating,
            RelationshipCause::Choice(choice_id),
            &AffinityTuning::default(),
        )
        .await
        .unwrap();
        assert!(!again.wrote);
        tx.commit().await.unwrap();

        let after = repo.load(session).await.unwrap().unwrap();
        assert_eq!(after.relationship, dating);
        assert_eq!(
            after.updated_at, a.updated_at,
            "a status change is not a turn: the decay clock stays put"
        );
        let events = relationship_events(&pool, session).await;
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(
            events[0].0,
            serde_json::json!({ "from": "none", "to": "dating", "choice_id": choice_id })
        );
        assert_eq!(events[0].1, None);
        let deltas: serde_json::Value = sqlx::query_scalar(
            "SELECT deltas FROM engine.companion_affinity_events \
              WHERE affinity_id = $1 AND event_type = 'relationship'",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(deltas, serde_json::json!({}));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_user_message_cause_fills_user_message_id(pool: PgPool) {
        let (session, _) = fresh_affinity(&pool).await;
        let message = insert_cutoff_msg(&pool, session).await;

        assert!(
            move_status(
                &pool,
                session,
                RelationshipStatus::Engaged,
                RelationshipCause::UserMessage(message),
            )
            .await
        );

        let events = relationship_events(&pool, session).await;
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].1, Some(message));
        assert_eq!(
            events[0].0,
            serde_json::json!({ "from": "none", "to": "engaged" }),
            "no choice_id for a user message"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_cold_war_is_idempotent(pool: PgPool) {
        use chrono::TimeZone;
        let repo = AffinityRepo { pool: &pool };
        let (session, _) = fresh_affinity(&pool).await;
        let t = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        let (t2, t3) = (
            t + chrono::Duration::hours(1),
            t + chrono::Duration::hours(2),
        );

        assert!(repo.set_cold_war(session, true, t).await.unwrap());
        let on = repo.load(session).await.unwrap().unwrap().relationship;
        assert_eq!(on.cold_war_since, Some(t));
        assert_eq!(on.status, RelationshipStatus::None);
        let events = relationship_events(&pool, session).await;
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(
            events[0].0,
            serde_json::json!({ "from": "none", "to": "none", "cold_war": "entered" })
        );
        assert_eq!(events[0].1, None);

        // Already on: nothing written, and the start stays the first one.
        assert!(!repo.set_cold_war(session, true, t2).await.unwrap());
        let still = repo.load(session).await.unwrap().unwrap().relationship;
        assert_eq!(still.cold_war_since, Some(t));
        assert_eq!(relationship_events(&pool, session).await.len(), 1);

        assert!(repo.set_cold_war(session, false, t3).await.unwrap());
        let off = repo.load(session).await.unwrap().unwrap().relationship;
        assert_eq!(off, Relationship::default());
        let events = relationship_events(&pool, session).await;
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(
            events[1].0,
            serde_json::json!({ "from": "none", "to": "none", "cold_war": "ended" })
        );

        // Already off.
        assert!(!repo.set_cold_war(session, false, t3).await.unwrap());
        assert_eq!(relationship_events(&pool, session).await.len(), 2);
        // No row, nothing to write.
        assert!(!repo.set_cold_war(Uuid::new_v4(), true, t).await.unwrap());
    }

    /// The spec the break-up tests below follow.
    const BREAK_UP_SPEC: &str =
        "2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md §2";

    /// A relationship at `status` with the four line axes given, bond's and
    /// chemistry's balances both holding something, last written `days_ago`.
    async fn relationship_at_status(
        pool: &PgPool,
        status: RelationshipStatus,
        cold_war_since: Option<DateTime<Utc>>,
        axes: (f64, f64, f64, f64),
        days_ago: i32,
    ) -> Affinity {
        let a = relationship_at(pool, axes, days_ago).await;
        sqlx::query(
            "UPDATE engine.companion_affinity \
                SET relationship_status = $2, cold_war_since = $3, \
                    pending_deltas = '{\"trust\":0.01,\"intrigue\":0.01,\"intimacy\":0.02,\"tension\":0.02}'::jsonb \
              WHERE id = $1",
        )
        .bind(a.id)
        .bind(status.as_str())
        .bind(cold_war_since)
        .execute(pool)
        .await
        .unwrap();
        AffinityRepo { pool }
            .load(a.session_id)
            .await
            .unwrap()
            .expect("row")
    }

    /// Answer a break-up in one transaction, as its two callers do.
    async fn answer_break_up(
        pool: &PgPool,
        session: Uuid,
        accepted: bool,
        cause: RelationshipCause,
    ) -> RelationshipWrite {
        use eros_engine_core::relationship::{settle, StatusAsk};
        let mut tx = pool.begin().await.unwrap();
        let from = AffinityRepo::relationship_for_update_in_tx(&mut tx, session)
            .await
            .unwrap()
            .expect("row");
        let to = settle(StatusAsk::BreakUp, from, accepted, Utc::now()).expect("breakable");
        let write = AffinityRepo::write_relationship_in_tx(
            &mut tx,
            session,
            from,
            to,
            cause,
            &AffinityTuning::default(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        write
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_break_up_lands_chemistry_in_tier_minus_one_from_every_breakable_status(
        pool: PgPool,
    ) {
        let repo = AffinityRepo { pool: &pool };
        let breakable = RelationshipStatus::ALL
            .into_iter()
            .filter(|s| s.is_breakable());
        for status in breakable {
            // Chemistry at tier 5, tier 3 and tier 1.
            for (intimacy, tension, tier) in [(1.0, 0.9, 5), (0.6, 0.3, 3), (0.14, 0.02, 1)] {
                let a =
                    relationship_at_status(&pool, status, None, (0.5, 0.3, intimacy, tension), 0)
                        .await;
                assert_eq!(a.chem_tier_signed(), tier);

                let write =
                    answer_break_up(&pool, a.session_id, true, RelationshipCause::Streak).await;
                assert!(write.wrote, "{BREAK_UP_SPEC}");
                assert_eq!(
                    write.chem_fell,
                    tier > 1,
                    "{status:?} from tier {tier}: tier 1 to tier −1 is no felt fall"
                );

                let after = repo.load(a.session_id).await.unwrap().unwrap();
                assert_eq!(after.relationship.status, RelationshipStatus::Ex);
                assert_eq!(
                    (after.intimacy, after.tension),
                    (-0.075, -0.075),
                    "{status:?} from tier {tier}"
                );
                assert_eq!((after.trust, after.intrigue), (0.5, 0.3), "bond stays");
                assert_eq!(
                    (after.warmth_grade, after.patience_grade),
                    (a.warmth_grade, a.patience_grade)
                );
                assert_eq!(stored_tiers(&pool, a.session_id).await, (3, -1));
                let pending = stored_pending(&pool, a.session_id).await;
                for axis in ["trust", "intrigue"] {
                    assert_eq!(pending[axis].as_f64(), Some(0.01), "{axis}: {pending}");
                }
                for axis in ["intimacy", "tension"] {
                    assert_eq!(pending[axis].as_f64(), Some(0.0), "{axis}: {pending}");
                }
            }
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_break_up_is_recorded_on_its_relationship_event(pool: PgPool) {
        use chrono::TimeZone;
        let repo = AffinityRepo { pool: &pool };
        let cold_war = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        // Chemistry 0.80 (tier 4), bond 0.40 (tier 3), a cold war on.
        let a = relationship_at_status(
            &pool,
            RelationshipStatus::Dating,
            Some(cold_war),
            (0.5, 0.3, 0.9, 0.7),
            0,
        )
        .await;
        let message = insert_cutoff_msg(&pool, a.session_id).await;

        let write = answer_break_up(
            &pool,
            a.session_id,
            true,
            RelationshipCause::UserMessage(message),
        )
        .await;
        assert!(write.wrote && write.chem_fell, "{BREAK_UP_SPEC}");
        let after = repo.load(a.session_id).await.unwrap().unwrap();
        assert_eq!(
            after.relationship,
            Relationship {
                status: RelationshipStatus::Ex,
                cold_war_since: None
            }
        );
        assert!(after.warmth < a.warmth, "warmth follows chemistry");

        // One event, the `relationship` one: no second row carries the drop.
        let events = repo.list_events(a.session_id, 10, 0, None).await.unwrap();
        assert_eq!(events.len(), 1, "{events:?}");
        let e = &events[0];
        assert_eq!(e.event_type, "relationship");
        assert_eq!(e.user_message_id, Some(message));
        assert_eq!(
            relationship_events(&pool, a.session_id).await[0].0,
            serde_json::json!({ "from": "dating", "to": "ex", "cold_war": "ended" })
        );
        let (before, state_after) = (
            e.state_before.as_ref().expect("state_before"),
            e.state_after.as_ref().expect("state_after"),
        );
        let effective = e.effective_deltas.as_ref().expect("effective_deltas");
        assert_eq!(&e.deltas, effective, "no judge ran: the same figures");
        for axis in [
            "warmth", "trust", "intrigue", "intimacy", "patience", "tension",
        ] {
            let diff = state_after[axis].as_f64().unwrap() - before[axis].as_f64().unwrap();
            assert!(
                (effective[axis].as_f64().unwrap() - diff).abs() < 1e-12,
                "{axis}: effective {effective} vs after − before {diff}"
            );
        }
        assert_eq!(effective["trust"].as_f64(), Some(0.0));
        assert_eq!(effective["intrigue"].as_f64(), Some(0.0));
        assert!((effective["intimacy"].as_f64().unwrap() - (-0.075 - 0.9)).abs() < 1e-12);
        assert!((effective["tension"].as_f64().unwrap() - (-0.075 - 0.7)).abs() < 1e-12);
        assert_eq!(
            (&before["chem_tier"], &before["bond_tier"]),
            (&4.into(), &3.into())
        );
        assert_eq!(state_after["chem_tier"], -1);
        assert_eq!(state_after["bond_tier"], 3);
        assert!((state_after["chemistry"].as_f64().unwrap() + 0.075).abs() < 1e-12);
        let lines = e.effective_line_deltas.as_ref().expect("line deltas");
        assert_eq!(lines["bond"].as_f64(), Some(0.0));
        assert!((lines["chemistry"].as_f64().unwrap() - (-0.075 - 0.80)).abs() < 1e-9);
        assert_eq!(
            e.label_changes,
            Some(serde_json::json!({ "chemistry": { "from": "lover", "to": "spark" } }))
        );

        // No turn: the turn readers skip it.
        assert!(repo
            .latest_turn_event(a.session_id)
            .await
            .unwrap()
            .is_none());
        assert!(repo
            .last_judged_endpoints(a.session_id, None, 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_break_up_leaves_a_chemistry_score_below_zero_where_it_is(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        // Tier −1 above the landing point, tier −1 below it, tier −2.
        for (intimacy, tension, tier) in [(-0.01, -0.03, -1), (-0.2, -0.06, -1), (-0.3, -0.2, -2)] {
            let a = relationship_at_status(
                &pool,
                RelationshipStatus::Engaged,
                None,
                (0.5, 0.3, intimacy, tension),
                0,
            )
            .await;
            let write = answer_break_up(&pool, a.session_id, true, RelationshipCause::Streak).await;
            assert_eq!(
                write,
                RelationshipWrite {
                    wrote: true,
                    chem_fell: false
                },
                "{BREAK_UP_SPEC}"
            );
            let after = repo.load(a.session_id).await.unwrap().unwrap();
            assert_eq!(after.relationship.status, RelationshipStatus::Ex);
            assert_eq!((after.intimacy, after.tension), (intimacy, tension));
            assert_eq!((after.trust, after.intrigue), (0.5, 0.3));
            assert_eq!(stored_tiers(&pool, a.session_id).await, (3, tier));
            // The balance goes all the same: nothing buffered lands later.
            let pending = stored_pending(&pool, a.session_id).await;
            assert_eq!(pending["intimacy"].as_f64(), Some(0.0), "{pending}");
            assert_eq!(pending["tension"].as_f64(), Some(0.0), "{pending}");
            let events = repo
                .list_events(a.session_id, 10, 0, Some("relationship"))
                .await
                .unwrap();
            assert_eq!(events.len(), 1);
            let lines = events[0].effective_line_deltas.as_ref().expect("lines");
            assert_eq!(lines["chemistry"].as_f64(), Some(0.0));
            assert_eq!(events[0].label_changes, None);
        }
    }

    /// Time decay runs before the `state_before` snapshot, so the event's
    /// deltas are the break-up alone and bond's are zero.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_break_up_decays_before_its_snapshot(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let a = relationship_at_status(
            &pool,
            RelationshipStatus::Dating,
            None,
            (0.5, 0.3, 0.9, 0.7),
            10,
        )
        .await;
        answer_break_up(&pool, a.session_id, true, RelationshipCause::Streak).await;

        let after = repo.load(a.session_id).await.unwrap().unwrap();
        assert!(
            (after.intrigue - 0.2).abs() < 1e-3,
            "ten days cool intrigue by 0.1: {}",
            after.intrigue
        );
        assert_eq!(after.trust, 0.5);
        assert!(after.updated_at > a.updated_at, "the decay clock restarts");
        let events = repo
            .list_events(a.session_id, 10, 0, Some("relationship"))
            .await
            .unwrap();
        let e = &events[0];
        let before = e.state_before.as_ref().expect("state_before");
        assert!((before["intrigue"].as_f64().unwrap() - 0.2).abs() < 1e-3);
        assert!((before["tension"].as_f64().unwrap() - 0.65).abs() < 1e-3);
        let effective = e.effective_deltas.as_ref().expect("effective_deltas");
        assert_eq!(effective["intrigue"].as_f64(), Some(0.0));
        assert_eq!(effective["trust"].as_f64(), Some(0.0));
    }

    /// A refused break-up and every status change that is no break-up move no
    /// axis, clear no balance and leave the decay clock alone.
    #[sqlx::test(migrations = "./migrations")]
    async fn only_an_accepted_break_up_costs_chemistry(pool: PgPool) {
        use RelationshipStatus as S;
        let repo = AffinityRepo { pool: &pool };
        let unmoved = |before: &Affinity, after: &Affinity, what: &str| {
            assert_eq!(
                (after.trust, after.intrigue, after.intimacy, after.tension),
                (
                    before.trust,
                    before.intrigue,
                    before.intimacy,
                    before.tension
                ),
                "{what}"
            );
            assert_eq!(after.updated_at, before.updated_at, "{what}");
        };
        // Every status change the machine makes that is no break-up.
        for (from, to) in [
            (S::None, S::Dating),
            (S::None, S::Partner),
            (S::None, S::Peer),
            (S::Partner, S::Fwb),
            (S::Peer, S::Situationship),
            (S::Peer, S::Partner),
            (S::Dating, S::Engaged),
            (S::Fwb, S::Engaged),
            (S::Situationship, S::Engaged),
            (S::Ex, S::Dating),
            (S::Ex, S::Partner),
            (S::Ex, S::Peer),
        ] {
            let a = relationship_at_status(&pool, from, None, (0.5, 0.3, 0.9, 0.7), 0).await;
            assert!(move_status(&pool, a.session_id, to, RelationshipCause::Streak).await);
            let after = repo.load(a.session_id).await.unwrap().unwrap();
            assert_eq!(after.relationship.status, to);
            unmoved(&a, &after, &format!("{from:?} to {to:?}"));
            assert_eq!(
                stored_pending(&pool, a.session_id).await["intimacy"].as_f64(),
                Some(0.02)
            );
            let events = repo
                .list_events(a.session_id, 10, 0, Some("relationship"))
                .await
                .unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].deltas, serde_json::json!({}));
            assert!(events[0].state_before.is_none() && events[0].state_after.is_none());
        }
        // A refused break-up starts a cold war and costs nothing.
        for from in RelationshipStatus::ALL
            .into_iter()
            .filter(|s| s.is_breakable())
        {
            let a = relationship_at_status(&pool, from, None, (0.5, 0.3, 0.9, 0.7), 0).await;
            let write =
                answer_break_up(&pool, a.session_id, false, RelationshipCause::Streak).await;
            assert_eq!(
                write,
                RelationshipWrite {
                    wrote: true,
                    chem_fell: false
                }
            );
            let after = repo.load(a.session_id).await.unwrap().unwrap();
            assert_eq!(after.relationship.status, from);
            assert!(after.relationship.cold_war());
            unmoved(&a, &after, &format!("{from:?} refused"));
            assert_eq!(
                stored_pending(&pool, a.session_id).await["intimacy"].as_f64(),
                Some(0.02)
            );
        }
        // A cold war starting and ending on an ex.
        let a = relationship_at_status(&pool, S::Ex, None, (0.5, 0.3, 0.9, 0.7), 0).await;
        assert!(repo
            .set_cold_war(a.session_id, true, Utc::now())
            .await
            .unwrap());
        assert!(repo
            .set_cold_war(a.session_id, false, Utc::now())
            .await
            .unwrap());
        let after = repo.load(a.session_id).await.unwrap().unwrap();
        unmoved(&a, &after, "a cold war on an ex");
    }

    /// The caller owns the transaction: a rollback takes the status and the
    /// drop together.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_break_up_rolls_back_with_the_caller(pool: PgPool) {
        use eros_engine_core::relationship::{settle, StatusAsk};
        let repo = AffinityRepo { pool: &pool };
        let a = relationship_at_status(
            &pool,
            RelationshipStatus::Dating,
            None,
            (0.5, 0.3, 0.9, 0.7),
            0,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let from = AffinityRepo::relationship_for_update_in_tx(&mut tx, a.session_id)
            .await
            .unwrap()
            .expect("row");
        let to = settle(StatusAsk::BreakUp, from, true, Utc::now()).unwrap();
        AffinityRepo::write_relationship_in_tx(
            &mut tx,
            a.session_id,
            from,
            to,
            RelationshipCause::Streak,
            &AffinityTuning::default(),
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();

        let stored = repo.load(a.session_id).await.unwrap().unwrap();
        assert_eq!(stored.relationship.status, RelationshipStatus::Dating);
        assert_eq!((stored.intimacy, stored.tension), (0.9, 0.7));
        assert_eq!(
            stored_pending(&pool, a.session_id).await["intimacy"].as_f64(),
            Some(0.02)
        );
        assert!(relationship_events(&pool, a.session_id).await.is_empty());
    }

    /// A chemistry tier reached within the last 24 hours and lost to a
    /// break-up is no moment, the same as one lost to a falling turn.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_break_up_undoes_a_fresh_chemistry_tier_moment(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session, mut a) = fresh_affinity(&pool).await;
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                intimacy: 0.2,
                tension: 0.2,
                ..Default::default()
            },
        )
        .await;
        assert_eq!(
            tier_rows(&pool, a.instance_id)
                .await
                .into_iter()
                .map(|r| r.0)
                .collect::<Vec<_>>(),
            ["chemistry:flirtation"]
        );
        assert!(
            move_status(
                &pool,
                session,
                RelationshipStatus::Dating,
                RelationshipCause::Streak
            )
            .await
        );

        let write = answer_break_up(&pool, session, true, RelationshipCause::Streak).await;
        assert!(write.chem_fell, "{BREAK_UP_SPEC}");
        assert!(
            tier_rows(&pool, a.instance_id).await.is_empty(),
            "the fresh moment is taken back"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_status_change_keeps_the_cold_war_running(pool: PgPool) {
        use chrono::TimeZone;
        let repo = AffinityRepo { pool: &pool };
        let (session, _) = fresh_affinity(&pool).await;
        let t = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        repo.set_cold_war(session, true, t).await.unwrap();

        assert!(
            move_status(
                &pool,
                session,
                RelationshipStatus::Dating,
                RelationshipCause::Streak,
            )
            .await
        );

        let r = repo.load(session).await.unwrap().unwrap().relationship;
        assert_eq!(r.status, RelationshipStatus::Dating);
        assert_eq!(r.cold_war_since, Some(t));
        let events = relationship_events(&pool, session).await;
        assert_eq!(
            events[1].0,
            serde_json::json!({ "from": "none", "to": "dating" }),
            "the flag did not change, so the event does not name it"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_status_change_skips_cold_war_only_events(pool: PgPool) {
        use chrono::TimeZone;
        let repo = AffinityRepo { pool: &pool };
        let (session, _) = fresh_affinity(&pool).await;
        let t = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        assert_eq!(repo.latest_status_change(session).await.unwrap(), None);

        repo.set_cold_war(session, true, t).await.unwrap();
        assert_eq!(
            repo.latest_status_change(session).await.unwrap(),
            None,
            "a cold war alone is not a status change"
        );

        move_status(
            &pool,
            session,
            RelationshipStatus::Dating,
            RelationshipCause::Choice(Uuid::new_v4()),
        )
        .await;
        let events = relationship_events(&pool, session).await;
        assert_eq!(
            repo.latest_status_change(session).await.unwrap(),
            Some(events[1].2)
        );

        // The cold war ending afterwards does not move it.
        repo.set_cold_war(session, false, t).await.unwrap();
        assert_eq!(
            repo.latest_status_change(session).await.unwrap(),
            Some(events[1].2)
        );
        // Another session has its own.
        let (other, _) = fresh_affinity(&pool).await;
        assert_eq!(repo.latest_status_change(other).await.unwrap(), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn judged_endpoints_carry_the_patience_level(pool: PgPool) {
        use chrono::TimeZone;
        let repo = AffinityRepo { pool: &pool };
        let (session, a) = fresh_affinity(&pool).await;
        let t0 = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        let at = |mins: i64| t0 + chrono::Duration::minutes(mins);

        // t+1 carries no level (a row older than the field); t+2 carries 1.
        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.6),
            Some(0.2),
            Some("g1"),
            None,
            at(1),
        )
        .await;
        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.7),
            Some(0.1),
            Some("g2"),
            None,
            at(2),
        )
        .await;
        sqlx::query(
            "UPDATE engine.companion_affinity_events \
                SET state_after = state_after || jsonb_build_object('patience_grade', 1) \
              WHERE affinity_id = $1 AND created_at = $2",
        )
        .bind(a.id)
        .bind(at(2))
        .execute(&pool)
        .await
        .unwrap();

        let got = repo.last_judged_endpoints(session, None, 10).await.unwrap();
        assert_eq!(
            got,
            vec![
                JudgedEndpoints {
                    warmth: 0.7,
                    patience: 0.1,
                    patience_grade: 1
                },
                JudgedEndpoints {
                    warmth: 0.6,
                    patience: 0.2,
                    patience_grade: 2
                },
            ],
            "the judge's own level, and 2 where the row has none"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_relationship_event_is_not_a_judged_turn(pool: PgPool) {
        use chrono::TimeZone;
        let repo = AffinityRepo { pool: &pool };
        let (session, a) = fresh_affinity(&pool).await;
        let t0 = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();

        seed_patience_event(
            &pool,
            a.id,
            "message",
            Some(0.6),
            Some(0.2),
            Some("g1"),
            None,
            t0,
        )
        .await;
        // Even dressed as a judged turn, a relationship event is not one.
        seed_patience_event(
            &pool,
            a.id,
            "relationship",
            Some(0.9),
            Some(0.9),
            Some("g-rel"),
            None,
            t0 + chrono::Duration::minutes(1),
        )
        .await;
        repo.set_cold_war(session, true, t0).await.unwrap();

        let got = repo.last_judged_endpoints(session, None, 10).await.unwrap();
        assert_eq!(
            got,
            vec![JudgedEndpoints {
                warmth: 0.6,
                patience: 0.2,
                patience_grade: 2
            }]
        );
    }

    /// Affinity 5.1: every axis driven past its line's floor stops there, and
    /// the generated `bond` / `chemistry` columns floor where the engine does.
    #[sqlx::test(migrations = "./migrations")]
    async fn negative_axes_round_trip_and_generated_columns_floor(pool: PgPool) {
        use eros_engine_core::affinity::{BOND_FLOOR, CHEM_FLOOR};
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: -1.0,
                intrigue: -1.0,
                intimacy: -1.0,
                tension: -1.0,
                ..Default::default()
            },
        )
        .await;
        let reloaded = repo.load(session_id).await.unwrap().unwrap();
        assert_eq!(
            (
                reloaded.trust,
                reloaded.intrigue,
                reloaded.intimacy,
                reloaded.tension
            ),
            (BOND_FLOOR, BOND_FLOOR, CHEM_FLOOR, CHEM_FLOOR)
        );
        let lines: (f64, f64) = sqlx::query_as(
            "SELECT bond, chemistry FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(lines, (-0.62, -0.35));
        assert_eq!(stored_tiers(&pool, session_id).await, (-3, -2));
    }

    /// The stored signed tier, and the generated line column, agree with the
    /// engine at every negative boundary and on both sides of it.
    #[sqlx::test(migrations = "./migrations")]
    async fn stored_tier_matches_core_below_zero(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        for score in [-1e-6, -0.15, -0.150001, -0.35, -0.350001, -0.62] {
            let user_id = Uuid::new_v4();
            let instance_id = seed_persona_instance(&pool, user_id).await;
            let session_id = make_session(&pool, user_id, instance_id).await;
            let mut a = repo
                .load_or_create(session_id, user_id, instance_id)
                .await
                .unwrap();
            // Chemistry parked at 0.5 (tier 3) so a bind mix-up cannot pass.
            persist_rule(
                &repo,
                &mut a,
                AffinityDeltas {
                    trust: score,
                    intrigue: score,
                    intimacy: 0.5,
                    tension: 0.5,
                    ..Default::default()
                },
            )
            .await;
            let reloaded = repo.load(session_id).await.unwrap().unwrap();
            let (bond_tier, chem_tier) = stored_tiers(&pool, session_id).await;
            assert_eq!(
                bond_tier,
                i16::from(reloaded.bond_tier_signed()),
                "bond_tier column at score {score}"
            );
            assert_eq!(chem_tier, 3);
            let bond: f64 = sqlx::query_scalar(
                "SELECT bond FROM engine.companion_affinity WHERE session_id = $1",
            )
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(
                (bond - reloaded.bond_score()).abs() < 1e-12,
                "bond column {bond} vs engine {} at score {score}",
                reloaded.bond_score()
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_refusal_at_tier_one_lands_in_tier_minus_one(pool: PgPool) {
        use eros_engine_core::affinity::tier_drop_target;
        let mut a = relationship_at(&pool, (0.1, 0.1, 0.1, 0.1), 0).await;
        neutral_turn(&pool, &mut a, &[AffinityLine::Bond]).await;
        assert_eq!(a.bond_tier_signed(), -1);
        assert!((a.bond_score() - tier_drop_target(AffinityLine::Bond, 0.1)).abs() < 1e-9);
        assert_eq!(stored_tiers(&pool, a.session_id).await, (-1, 1));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn state_after_carries_signed_tiers(pool: PgPool) {
        let mut a = relationship_at(&pool, (0.1, 0.1, 0.1, 0.1), 0).await;
        neutral_turn(&pool, &mut a, &[AffinityLine::Bond]).await;
        let (before, after): (String, String) = sqlx::query_as(
            "SELECT state_before->>'bond_tier', state_after->>'bond_tier' \
               FROM engine.companion_affinity_events WHERE affinity_id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((before.as_str(), after.as_str()), ("1", "-1"));
    }

    /// Spec §5.2: tier 1 and tier −1 share a label, so a chemistry refusal
    /// from tier 1 is no fall; one from tier −1 into tier −2 is.
    #[sqlx::test(migrations = "./migrations")]
    async fn chemistry_from_one_to_minus_one_is_no_fall_and_into_minus_two_is(pool: PgPool) {
        let mut a = relationship_at(&pool, (0.0, 0.0, 0.1, 0.1), 0).await;
        assert!(!neutral_turn(&pool, &mut a, &[AffinityLine::Chemistry]).await);
        assert_eq!(a.chem_tier_signed(), -1);
        let mut a = relationship_at(&pool, (0.0, 0.0, -0.1, -0.1), 0).await;
        assert!(neutral_turn(&pool, &mut a, &[AffinityLine::Chemistry]).await);
        assert_eq!(a.chem_tier_signed(), -2);
    }

    /// The same two checks through a life choice's drop.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_life_choice_drop_from_tier_one_is_no_chemistry_fall_and_into_minus_two_is(
        pool: PgPool,
    ) {
        let repo = AffinityRepo { pool: &pool };
        for (chem, fell, tier) in [(0.1, false, -1), (-0.1, true, -2)] {
            let a = relationship_at(&pool, (0.0, 0.0, chem, chem), 0).await;
            let (after, chem_fell) = repo
                .persist_life_choice_drop(
                    a.session_id,
                    Uuid::new_v4(),
                    "decline",
                    &[AffinityLine::Chemistry],
                    &AffinityTuning::default(),
                )
                .await
                .unwrap();
            assert_eq!(
                (chem_fell, after.chem_tier_signed()),
                (fell, tier),
                "from {chem}"
            );
        }
    }

    const DROP_RELIEF_SPEC: &str =
        "spec 2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md §3";

    async fn set_goodwill(pool: &PgPool, affinity_id: Uuid, goodwill: f64) {
        sqlx::query("UPDATE engine.companion_affinity SET goodwill = $2 WHERE id = $1")
            .bind(affinity_id)
            .bind(goodwill)
            .execute(pool)
            .await
            .unwrap();
    }

    /// Goodwill takes half off both lines' drops at 1, and the bond tier takes
    /// its part off the chemistry line alone. A drop that stays in its tier
    /// is no chemistry fall.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_refusal_drops_less_at_high_goodwill_and_bond(pool: PgPool) {
        use eros_engine_core::affinity::tier_drop_target;
        // Bond 0.95 (tier 5), chemistry 0.80 (tier 4), goodwill 1.
        let mut a = relationship_at(&pool, (0.95, 0.95, 0.80, 0.80), 0).await;
        set_goodwill(&pool, a.id, 1.0).await;
        let both = [AffinityLine::Bond, AffinityLine::Chemistry];
        let chem_fell = neutral_turn(&pool, &mut a, &both).await;
        let chem_full = tier_drop_target(AffinityLine::Chemistry, 0.80);
        let bond_full = tier_drop_target(AffinityLine::Bond, 0.95);
        // Chemistry: relief 0.5 + 0.3. Bond: relief 0.5 alone.
        let chem_want = chem_full + 0.8 * (0.80 - chem_full);
        let bond_want = bond_full + 0.5 * (0.95 - bond_full);
        assert!(
            (a.chemistry_score() - chem_want).abs() < 1e-6,
            "{DROP_RELIEF_SPEC}: {} vs {chem_want}",
            a.chemistry_score()
        );
        assert!(
            (a.bond_score() - bond_want).abs() < 1e-6,
            "{DROP_RELIEF_SPEC}: {} vs {bond_want}",
            a.bond_score()
        );
        assert_eq!(a.chem_tier(), 4, "{DROP_RELIEF_SPEC}");
        assert!(!chem_fell, "{DROP_RELIEF_SPEC}");
    }

    /// At goodwill 0 and bond tier 2 the drop is the full tier, and negative
    /// goodwill takes nothing off.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_refusal_drops_a_full_tier_without_goodwill_or_bond(pool: PgPool) {
        use eros_engine_core::affinity::tier_drop_target;
        let full = tier_drop_target(AffinityLine::Chemistry, 0.80);
        for goodwill in [0.0, -1.0] {
            let mut a = relationship_at(&pool, (0.20, 0.20, 0.80, 0.80), 0).await;
            set_goodwill(&pool, a.id, goodwill).await;
            assert!(neutral_turn(&pool, &mut a, &[AffinityLine::Chemistry]).await);
            assert!(
                (a.chemistry_score() - full).abs() < 1e-6,
                "{DROP_RELIEF_SPEC}: goodwill {goodwill}"
            );
        }
    }

    /// A declined life choice is the user turning her down: its drop stays a
    /// full tier whatever the goodwill and the bond.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_life_choice_drop_is_not_softened(pool: PgPool) {
        use eros_engine_core::affinity::tier_drop_target;
        let a = relationship_at(&pool, (0.95, 0.95, 0.80, 0.80), 0).await;
        set_goodwill(&pool, a.id, 1.0).await;
        let (after, chem_fell) = AffinityRepo { pool: &pool }
            .persist_life_choice_drop(
                a.session_id,
                Uuid::new_v4(),
                "decline",
                &[AffinityLine::Chemistry],
                &AffinityTuning::default(),
            )
            .await
            .unwrap();
        let full = tier_drop_target(AffinityLine::Chemistry, 0.80);
        assert!(
            (after.chemistry_score() - full).abs() < 1e-6,
            "{DROP_RELIEF_SPEC} §3.1"
        );
        assert!(chem_fell);
    }

    /// Seed a relationship whose chemistry sits at 0.80 (tier 4) and whose bond
    /// sits at 0.10 (tier 1), with something buffered on all four line axes.
    async fn seed_drop_relationship(pool: &PgPool) -> (Uuid, Affinity) {
        let repo = AffinityRepo { pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session = make_session(pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity SET trust=0.10, intrigue=0.10, intimacy=0.9, tension=0.7, \
             pending_deltas='{\"trust\":0.01,\"intrigue\":0.01,\"intimacy\":0.02,\"tension\":0.02}'::jsonb \
             WHERE id=$1",
        )
        .bind(a.id)
        .execute(pool)
        .await
        .unwrap();
        (session, a)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn life_choice_drop_lowers_both_lines_one_tier(pool: PgPool) {
        use eros_engine_core::affinity::tier_drop_target;
        let repo = AffinityRepo { pool: &pool };
        let (session, a) = seed_drop_relationship(&pool).await;
        let choice_id = Uuid::new_v4();

        let (after, _) = repo
            .persist_life_choice_drop(
                session,
                choice_id,
                "accept",
                &[AffinityLine::Bond, AffinityLine::Chemistry],
                &AffinityTuning::default(),
            )
            .await
            .unwrap();

        // Returned: chemistry one tier down at the same relative position,
        // the tier-1 bond line in tier −1 at the same relative position.
        assert!(
            (after.chemistry_score() - tier_drop_target(AffinityLine::Chemistry, 0.80)).abs()
                < 1e-3,
            "chemistry {}",
            after.chemistry_score()
        );
        assert_eq!(after.chem_tier(), 3);
        let bond_target = tier_drop_target(AffinityLine::Bond, 0.10);
        assert!((after.bond_score() - bond_target).abs() < 1e-9);
        assert_eq!(after.bond_tier_signed(), -1);

        // Stored: the same, with both lines' buffers cleared.
        let (trust, intrigue, bond_tier, chem_tier, pending): (
            f64,
            f64,
            i16,
            i16,
            serde_json::Value,
        ) = sqlx::query_as(
            "SELECT trust, intrigue, bond_tier, chem_tier, pending_deltas \
                 FROM engine.companion_affinity WHERE id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!((trust - bond_target).abs() < 1e-9 && (intrigue - bond_target).abs() < 1e-9);
        assert_eq!((bond_tier, chem_tier), (-1, 3));
        for axis in ["trust", "intrigue", "intimacy", "tension"] {
            assert_eq!(pending[axis].as_f64(), Some(0.0), "{axis}: {pending}");
        }

        // One audit row of the non-turn type, replayable from its snapshots.
        let events = repo
            .list_events(session, 10, 0, Some("life_choice"))
            .await
            .unwrap();
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.user_message_id, None);
        let (before, state_after) = (
            e.state_before.as_ref().expect("state_before"),
            e.state_after.as_ref().expect("state_after"),
        );
        let effective = e.effective_deltas.as_ref().expect("effective_deltas");
        for axis in [
            "warmth", "trust", "intrigue", "intimacy", "patience", "tension",
        ] {
            let diff = state_after[axis].as_f64().unwrap() - before[axis].as_f64().unwrap();
            assert!(
                (effective[axis].as_f64().unwrap() - diff).abs() < 1e-12,
                "{axis}: effective {effective} vs after − before {diff}"
            );
        }
        assert!((before["chemistry"].as_f64().unwrap() - 0.80).abs() < 1e-3);
        assert_eq!(before["chem_tier"], 4);
        assert_eq!(state_after["chem_tier"], 3);
        assert!((state_after["bond"].as_f64().unwrap() - bond_target).abs() < 1e-9);
        assert_eq!(state_after["bond_tier"], -1);
        let lines = e.effective_line_deltas.as_ref().expect("line deltas");
        assert!((lines["bond"].as_f64().unwrap() - (bond_target - 0.10)).abs() < 1e-9);
        assert!(lines["chemistry"].as_f64().unwrap() < 0.0);

        let context: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE id = $1",
        )
        .bind(e.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(context["life_choice"], "accept");
        assert_eq!(context["choice_id"], choice_id.to_string());
    }

    /// A caller can name just one line: the other keeps its axes and its
    /// buffer, and the drop is still the one `life_choice` event.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_choice_drop_can_lower_chemistry_alone(pool: PgPool) {
        use eros_engine_core::affinity::tier_drop_target;
        let repo = AffinityRepo { pool: &pool };
        let (session, a) = seed_drop_relationship(&pool).await;
        let choice_id = Uuid::new_v4();

        let (after, _) = repo
            .persist_life_choice_drop(
                session,
                choice_id,
                "decline",
                &[AffinityLine::Chemistry],
                &AffinityTuning::default(),
            )
            .await
            .unwrap();

        // Chemistry one tier down; the tier-1 bond line is exactly as seeded.
        assert!(
            (after.chemistry_score() - tier_drop_target(AffinityLine::Chemistry, 0.80)).abs()
                < 1e-3
        );
        assert_eq!(after.chem_tier(), 3);
        assert_eq!((after.trust, after.intrigue), (0.10, 0.10));
        assert_eq!(after.bond_tier(), 1);

        // Stored: the same, and only chemistry's buffer is cleared.
        let (trust, intrigue, bond_tier, chem_tier, pending): (
            f64,
            f64,
            i16,
            i16,
            serde_json::Value,
        ) = sqlx::query_as(
            "SELECT trust, intrigue, bond_tier, chem_tier, pending_deltas \
                 FROM engine.companion_affinity WHERE id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((trust, intrigue), (0.10, 0.10));
        assert_eq!((bond_tier, chem_tier), (1, 3));
        for axis in ["trust", "intrigue"] {
            assert_eq!(pending[axis].as_f64(), Some(0.01), "{axis}: {pending}");
        }
        for axis in ["intimacy", "tension"] {
            assert_eq!(pending[axis].as_f64(), Some(0.0), "{axis}: {pending}");
        }

        let events = repo
            .list_events(session, 10, 0, Some("life_choice"))
            .await
            .unwrap();
        assert_eq!(events.len(), 1);
        let e = &events[0];
        let lines = e.effective_line_deltas.as_ref().expect("line deltas");
        assert_eq!(
            lines["bond"].as_f64(),
            Some(0.0),
            "the bond line did not move"
        );
        assert!(lines["chemistry"].as_f64().unwrap() < 0.0);
        let context: serde_json::Value = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events WHERE id = $1",
        )
        .bind(e.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(context["life_choice"], "decline");
        assert_eq!(context["choice_id"], choice_id.to_string());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn life_choice_drop_is_not_a_turn_event(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session, mut a) = seed_drop_relationship(&pool).await;
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 0.04,
                ..Default::default()
            },
        )
        .await;
        let turn = repo
            .latest_turn_event(session)
            .await
            .unwrap()
            .expect("the message turn");

        repo.persist_life_choice_drop(
            session,
            Uuid::new_v4(),
            "decline",
            &[AffinityLine::Bond, AffinityLine::Chemistry],
            &AffinityTuning::default(),
        )
        .await
        .unwrap();

        let latest = repo
            .latest_turn_event(session)
            .await
            .unwrap()
            .expect("still a turn event");
        assert_eq!(latest.id, turn.id);
        assert_eq!(latest.event_type, "message");
        assert_eq!(
            repo.list_events(session, 10, 0, Some("life_choice"))
                .await
                .unwrap()
                .len(),
            1,
            "the drop is on the log, just not as a turn"
        );
    }

    /// The caller owns the transaction, so a rollback takes the whole drop with
    /// it: the row keeps its lines and buffers, and no event is written.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_choice_drop_in_tx_rolls_back_with_the_caller(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session, a) = seed_drop_relationship(&pool).await;

        let mut tx = pool.begin().await.unwrap();
        AffinityRepo::persist_life_choice_drop_in_tx(
            &mut tx,
            session,
            Uuid::new_v4(),
            "accept",
            &[AffinityLine::Bond, AffinityLine::Chemistry],
            &AffinityTuning::default(),
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();

        let stored = repo.load(session).await.unwrap().expect("row");
        assert_eq!((stored.trust, stored.intimacy), (0.10, 0.9));
        let pending: serde_json::Value = sqlx::query_scalar(
            "SELECT pending_deltas FROM engine.companion_affinity WHERE id = $1",
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(pending["intimacy"].as_f64(), Some(0.02));
        assert!(repo
            .list_events(session, 10, 0, Some("life_choice"))
            .await
            .unwrap()
            .is_empty());
    }

    /// A tier reached within the last 24 hours and lost to a life choice is no
    /// moment, the same as one lost to a falling turn.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_choice_drop_undoes_a_fresh_tier_moment(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session = make_session(&pool, user_id, instance_id).await;
        let mut a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 0.2,
                intrigue: 0.2,
                ..Default::default()
            },
        )
        .await;
        assert_eq!(
            tier_rows(&pool, instance_id)
                .await
                .into_iter()
                .map(|r| r.0)
                .collect::<Vec<_>>(),
            ["bond:friend"]
        );

        let (after, _) = repo
            .persist_life_choice_drop(
                session,
                Uuid::new_v4(),
                "accept",
                &[AffinityLine::Bond, AffinityLine::Chemistry],
                &AffinityTuning::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            after.bond_label(),
            eros_engine_core::affinity::BondLabel::Acquaintance
        );
        assert!(
            tier_rows(&pool, instance_id).await.is_empty(),
            "the fresh moment is taken back"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn growth_scale_halves_positive_line_deltas_only(pool: PgPool) {
        /// One rule-only turn on a fresh tier-1 relationship (no tier decay, no
        /// cross penalty, so rule values land 1:1): trust +0.04, tension −0.02.
        async fn turn(pool: &PgPool, growth_scale: f64) -> (Affinity, AffinityEventRow) {
            let repo = AffinityRepo { pool };
            let user_id = Uuid::new_v4();
            let instance_id = seed_persona_instance(pool, user_id).await;
            let session = make_session(pool, user_id, instance_id).await;
            let mut a = repo
                .load_or_create(session, user_id, instance_id)
                .await
                .unwrap();
            sqlx::query("UPDATE engine.companion_affinity SET trust=0.05, tension=0.2 WHERE id=$1")
                .bind(a.id)
                .execute(pool)
                .await
                .unwrap();
            repo.persist_with_event(
                &mut a,
                &AxisGrades::default(),
                &AffinityDeltas {
                    trust: 0.04,
                    tension: -0.02,
                    ..Default::default()
                },
                1.0,
                &AffinityTuning::default(),
                "message",
                serde_json::json!({}),
                None,
                EndpointLevelReads::default(),
                None,
                None,
                None,
                &[],
                growth_scale,
                None,
            )
            .await
            .unwrap();
            let event = repo.latest_turn_event(session).await.unwrap().unwrap();
            (a, event)
        }

        let (full, full_event) = turn(&pool, 1.0).await;
        let (damped, damped_event) = turn(&pool, 0.5).await;
        let eff = |e: &AffinityEventRow, axis: &str| {
            e.effective_deltas.as_ref().unwrap()[axis].as_f64().unwrap()
        };

        // Positive: halved, and the stored axis moved by the halved amount.
        assert!((eff(&full_event, "trust") - 0.04).abs() < 1e-9);
        assert!((eff(&damped_event, "trust") - 0.02).abs() < 1e-9);
        assert!((damped.trust - 0.07).abs() < 1e-9, "trust {}", damped.trust);
        // The raw audit keeps what the turn earned before the damper.
        assert!((damped_event.deltas["trust"].as_f64().unwrap() - 0.04).abs() < 1e-9);
        // Negative: in full.
        assert!((eff(&damped_event, "tension") + 0.02).abs() < 1e-9);
        assert!(
            (damped.tension - 0.18).abs() < 1e-9,
            "tension {}",
            damped.tension
        );
        // Nothing else moved.
        assert!(eff(&damped_event, "intrigue").abs() < 1e-12);
        assert!(eff(&damped_event, "intimacy").abs() < 1e-12);

        // The audit says why effective sits under what was earned; a turn at
        // full speed carries no such key.
        let context_of = |id: Uuid| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, serde_json::Value>(
                    "SELECT context FROM engine.companion_affinity_events WHERE id = $1",
                )
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        assert_eq!(context_of(damped_event.id).await["growth_scale"], 0.5);
        assert!(context_of(full_event.id)
            .await
            .get("growth_scale")
            .is_none());

        // Endpoints are derived, never scaled: warmth reads the same chemistry
        // in both runs, and patience is exactly what the post-turn bond derives.
        assert!((eff(&damped_event, "warmth") - eff(&full_event, "warmth")).abs() < 1e-12);
        assert!((damped.warmth - full.warmth).abs() < 1e-12);
        let mut rederived = damped.clone();
        rederived.refresh_endpoints(&AffinityTuning::default());
        assert!((rederived.warmth - damped.warmth).abs() < 1e-9);
        assert!((rederived.patience - damped.patience).abs() < 1e-9);
    }

    /// A relationship whose four line axes hold the given values, with nothing
    /// buffered: its session and its row.
    async fn seed_axes(
        pool: &PgPool,
        trust: f64,
        intrigue: f64,
        intimacy: f64,
        tension: f64,
    ) -> (Uuid, Affinity) {
        let repo = AffinityRepo { pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session = make_session(pool, user_id, instance_id).await;
        let a = repo
            .load_or_create(session, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity \
             SET trust = $2, intrigue = $3, intimacy = $4, tension = $5 WHERE id = $1",
        )
        .bind(a.id)
        .bind(trust)
        .bind(intrigue)
        .bind(intimacy)
        .bind(tension)
        .execute(pool)
        .await
        .unwrap();
        let a = repo.load(session).await.unwrap().unwrap();
        (session, a)
    }

    /// A date's verdict with `grades` at `weight`, nothing else set.
    fn verdict(grades: AxisGrades, weight: f64) -> ActivityVerdict<'static> {
        ActivityVerdict {
            activity_id: Uuid::new_v4(),
            grades,
            levels: EndpointLevelReads::default(),
            weight,
            turns: 4,
            reason: "约会很愉快",
            boost: 1.0,
            growth_scale: 1.0,
            generation_id: None,
            llm_attempts: None,
            gateway_errors: None,
            journal_tz: None,
        }
    }

    /// Settle `v` on `session` in a transaction of its own.
    async fn settle(
        pool: &PgPool,
        session: Uuid,
        v: &ActivityVerdict<'_>,
        tuning: &AffinityTuning,
    ) -> Option<(Affinity, EventDeltas)> {
        let mut tx = pool.begin().await.unwrap();
        let out = AffinityRepo::persist_activity_in_tx(&mut tx, session, v, tuning)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        out
    }

    /// The session's one `activity` event.
    async fn activity_event(pool: &PgPool, session: Uuid) -> AffinityEventRow {
        let events = AffinityRepo { pool }
            .list_events(session, 10, 0, Some("activity"))
            .await
            .unwrap();
        assert_eq!(events.len(), 1, "one activity event");
        events.into_iter().next().unwrap()
    }

    async fn event_context(pool: &PgPool, id: Uuid) -> serde_json::Value {
        sqlx::query_scalar("SELECT context FROM engine.companion_affinity_events WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn stored_pending(pool: &PgPool, session: Uuid) -> serde_json::Value {
        sqlx::query_scalar(
            "SELECT pending_deltas FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn activity_verdict_writes_one_activity_row(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let tuning = AffinityTuning::default();

        // A session with no affinity row settles nothing.
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let bare = make_session(&pool, user_id, instance_id).await;
        assert!(
            settle(&pool, bare, &verdict(AxisGrades::default(), 1.0), &tuning)
                .await
                .is_none()
        );
        assert!(repo.load(bare).await.unwrap().is_none());

        let (session, mut a) = seed_axes(&pool, 0.2, 0.2, 0.1, 0.1).await;
        persist_rule(
            &repo,
            &mut a,
            AffinityDeltas {
                trust: 0.01,
                ..Default::default()
            },
        )
        .await;
        let turn = repo.latest_turn_event(session).await.unwrap().unwrap();

        crate::testutil::seed_generation(&pool, "gen-date").await;
        let v = ActivityVerdict {
            turns: 6,
            generation_id: Some("gen-date"),
            ..verdict(
                AxisGrades {
                    trust: 1,
                    intimacy: 1,
                    ..Default::default()
                },
                1.5,
            )
        };
        let (after, out) = settle(&pool, session, &v, &tuning)
            .await
            .expect("a row to settle");
        let effective = out.effective.clone();

        // jsonb keeps numbers as `numeric`, so the last bit of an f64 may not
        // survive the round trip.
        let same = |stored: &serde_json::Value| {
            let effective = serde_json::to_value(&effective).unwrap();
            for axis in [
                "warmth", "trust", "intrigue", "intimacy", "patience", "tension",
            ] {
                let (s, e) = (
                    stored[axis].as_f64().unwrap(),
                    effective[axis].as_f64().unwrap(),
                );
                assert!((s - e).abs() < 1e-12, "{axis}: stored {s} vs returned {e}");
            }
        };

        let e = activity_event(&pool, session).await;
        assert_eq!(e.user_message_id, None);
        same(e.effective_deltas.as_ref().unwrap());
        assert!(effective.trust > 0.0 && effective.intimacy > 0.0);
        let stored = repo.load(session).await.unwrap().unwrap();
        assert_eq!(
            (stored.trust, stored.intimacy, stored.warmth),
            (after.trust, after.intimacy, after.warmth)
        );

        let context = event_context(&pool, e.id).await;
        assert_eq!(context["activity_id"], v.activity_id.to_string());
        assert_eq!(context["turns"], 6);
        assert_eq!(context["weight"], 1.5);
        assert_eq!(context["reason"], "约会很愉快");
        assert_eq!(context["grades"]["trust"], 1);
        assert!(context.get("capped").is_none(), "no line reached its cap");

        // The line deltas and tier changes returned are the ones stored.
        let lines = e.effective_line_deltas.as_ref().expect("line deltas");
        assert!((lines["bond"].as_f64().unwrap() - out.lines.bond).abs() < 1e-12);
        assert!((lines["chemistry"].as_f64().unwrap() - out.lines.chemistry).abs() < 1e-12);
        assert!(out.lines.bond > 0.0, "{:?}", out.lines);
        let stored_labels = e
            .label_changes
            .clone()
            .map(|v| serde_json::from_value::<TurnLabelChanges>(v).unwrap());
        assert_eq!(stored_labels, out.label_changes);

        // The stored deltas are found by the activity; another one has none.
        let found = repo
            .activity_event_deltas(session, v.activity_id)
            .await
            .unwrap()
            .expect("the activity's deltas");
        same(&serde_json::to_value(&found.effective).unwrap());
        assert!((found.lines.bond - out.lines.bond).abs() < 1e-12);
        assert!((found.lines.chemistry - out.lines.chemistry).abs() < 1e-12);
        assert_eq!(found.label_changes, out.label_changes);
        assert!(repo
            .activity_event_deltas(session, Uuid::new_v4())
            .await
            .unwrap()
            .is_none());

        // Not a turn: the delta route and the judged-turn streak skip it, even
        // with a generation and no skip marker.
        assert_eq!(
            repo.latest_turn_event(session).await.unwrap().unwrap().id,
            turn.id
        );
        assert!(repo
            .last_judged_endpoints(session, None, 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn activity_verdict_caps_each_line_at_one_tier(pool: PgPool) {
        use eros_engine_core::affinity::tier_raise_target;
        let (session, before) = seed_axes(&pool, 0.25, 0.25, 0.0, 0.0).await;
        assert_eq!(before.bond_tier(), 2);

        let (after, out) = settle(
            &pool,
            session,
            &verdict(
                AxisGrades {
                    trust: 2,
                    intrigue: 2,
                    ..Default::default()
                },
                8.0,
            ),
            &AffinityTuning::default(),
        )
        .await
        .unwrap();
        let changes = out.label_changes.expect("bond crossed a tier");
        assert_eq!(
            changes.bond.expect("bond moved").to,
            after.bond_label().as_key()
        );
        assert!(changes.chemistry.is_none());

        let target = tier_raise_target(before.bond_score());
        assert!(
            (after.bond_score() - target).abs() < 1e-9,
            "bond {} vs {target}",
            after.bond_score()
        );
        assert_eq!(after.bond_tier(), 3);
        assert_eq!(after.chemistry_score(), 0.0);

        let e = activity_event(&pool, session).await;
        let context = event_context(&pool, e.id).await;
        assert_eq!(context["capped"], serde_json::json!(["bond"]));
        let pending = stored_pending(&pool, session).await;
        for (where_, p) in [("row", &pending), ("event", &context["pending_after"])] {
            assert_eq!(p["trust"].as_f64(), Some(0.0), "{where_}: {p}");
            assert_eq!(p["intrigue"].as_f64(), Some(0.0), "{where_}: {p}");
        }
    }

    /// What the cap cuts off is not kept: a capped line's buffered axis is
    /// cleared, while the other line keeps its buffer.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_capped_line_keeps_nothing_buffered(pool: PgPool) {
        let (session, _) = seed_axes(&pool, 0.25, 0.25, 0.2, 0.2).await;
        sqlx::query(
            "UPDATE engine.companion_affinity \
             SET pending_deltas = '{\"trust\":0,\"intrigue\":0.02,\"intimacy\":0.02,\"tension\":0}'::jsonb \
             WHERE session_id = $1",
        )
        .bind(session)
        .execute(&pool)
        .await
        .unwrap();
        let tuning = AffinityTuning {
            delta_threshold: 0.05,
            ..AffinityTuning::default()
        };

        let (after, _) = settle(
            &pool,
            session,
            &verdict(
                AxisGrades {
                    trust: 4,
                    ..Default::default()
                },
                8.0,
            ),
            &tuning,
        )
        .await
        .unwrap();

        assert_eq!(after.bond_tier(), 3);
        let context = event_context(&pool, activity_event(&pool, session).await.id).await;
        assert_eq!(context["capped"], serde_json::json!(["bond"]));
        let pending = stored_pending(&pool, session).await;
        assert_eq!(pending["intrigue"].as_f64(), Some(0.0), "{pending}");
        assert_eq!(pending["intimacy"].as_f64(), Some(0.02), "{pending}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn activity_verdict_weight_one_matches_a_turn(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let tuning = AffinityTuning::default();
        let grades = AxisGrades {
            trust: 1,
            intrigue: -1,
            intimacy: 2,
            tension: 1,
        };
        let levels = EndpointLevelReads {
            warmth: Some(3),
            patience: Some(1),
        };

        let (turn_session, mut turned) = seed_axes(&pool, 0.3, 0.2, 0.2, 0.3).await;
        repo.persist_with_event(
            &mut turned,
            &grades,
            &AffinityDeltas::default(),
            1.0,
            &tuning,
            "message",
            serde_json::json!({}),
            None,
            levels,
            None,
            None,
            None,
            &[],
            1.0,
            None,
        )
        .await
        .unwrap();

        let (date_session, before) = seed_axes(&pool, 0.3, 0.2, 0.2, 0.3).await;
        let (settled, _) = settle(
            &pool,
            date_session,
            &ActivityVerdict {
                levels,
                ..verdict(grades, 1.0)
            },
            &tuning,
        )
        .await
        .unwrap();

        assert!(
            settled.bond_score() != before.bond_score()
                && settled.chemistry_score() != before.chemistry_score()
        );
        let (turned, settled) = (
            repo.load(turn_session).await.unwrap().unwrap(),
            repo.load(date_session).await.unwrap().unwrap(),
        );
        for (axis, t, d) in [
            ("trust", turned.trust, settled.trust),
            ("intrigue", turned.intrigue, settled.intrigue),
            ("intimacy", turned.intimacy, settled.intimacy),
            ("tension", turned.tension, settled.tension),
            ("warmth", turned.warmth, settled.warmth),
            ("patience", turned.patience, settled.patience),
        ] {
            assert!((t - d).abs() < 1e-12, "{axis}: turn {t} vs date {d}");
        }
        assert_eq!(
            (settled.warmth_grade, settled.patience_grade),
            (turned.warmth_grade, turned.patience_grade)
        );
        assert!(
            event_context(&pool, activity_event(&pool, date_session).await.id)
                .await
                .get("capped")
                .is_none()
        );
    }

    /// A tier a refused action dropped during the date stays dropped: the
    /// verdict lifts the line one tier from where the drop left it.
    #[sqlx::test(migrations = "./migrations")]
    async fn settlement_starts_from_the_state_a_drop_left(pool: PgPool) {
        use eros_engine_core::affinity::tier_raise_target;
        let repo = AffinityRepo { pool: &pool };
        let tuning = AffinityTuning::default();
        let (session, mut a) = seed_axes(&pool, 0.5, 0.5, 0.0, 0.0).await;
        let original = a.bond_score();
        assert_eq!(a.bond_tier(), 3);

        repo.persist_with_event(
            &mut a,
            &AxisGrades::default(),
            &AffinityDeltas::default(),
            1.0,
            &tuning,
            "message",
            serde_json::json!({}),
            None,
            EndpointLevelReads::default(),
            None,
            None,
            None,
            &[AffinityLine::Bond],
            1.0,
            None,
        )
        .await
        .unwrap();
        let dropped = a.bond_score();
        assert_eq!(a.bond_tier(), 2);

        let (after, _) = settle(
            &pool,
            session,
            &verdict(
                AxisGrades {
                    trust: 4,
                    intrigue: 4,
                    ..Default::default()
                },
                8.0,
            ),
            &tuning,
        )
        .await
        .unwrap();

        assert!(
            (after.bond_score() - tier_raise_target(dropped)).abs() < 1e-9,
            "bond {} vs {}",
            after.bond_score(),
            tier_raise_target(dropped)
        );
        assert_eq!(after.bond_tier(), 3);
        assert!(after.bond_score() < tier_raise_target(original) - 0.1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_rejected_verdict_moves_nothing_but_records_the_attempt(pool: PgPool) {
        let (session, _) = seed_axes(&pool, 0.3, 0.3, 0.2, 0.2).await;
        sqlx::query(
            "UPDATE engine.companion_affinity SET updated_at = now() - interval '2 days' \
             WHERE session_id = $1",
        )
        .bind(session)
        .execute(&pool)
        .await
        .unwrap();
        let attempts = serde_json::json!([{ "model": "m", "error": "parse" }]);

        let (after, out) = settle(
            &pool,
            session,
            &ActivityVerdict {
                llm_attempts: Some(attempts.clone()),
                ..verdict(AxisGrades::default(), 2.0)
            },
            &AffinityTuning::default(),
        )
        .await
        .unwrap();
        let effective = out.effective;

        // Trust and intimacy do not decay; intrigue and tension only decay.
        assert_eq!((after.trust, after.intimacy), (0.3, 0.2));
        let e = activity_event(&pool, session).await;
        let state_before = e.state_before.as_ref().unwrap();
        for (axis, v) in [("intrigue", after.intrigue), ("tension", after.tension)] {
            assert_eq!(state_before[axis].as_f64(), Some(v), "{axis}");
        }
        assert!(after.intrigue < 0.3 && after.tension < 0.2);
        for d in [
            effective.trust,
            effective.intrigue,
            effective.intimacy,
            effective.tension,
        ] {
            assert_eq!(d, 0.0);
        }
        assert_eq!((after.warmth_grade, after.patience_grade), (2, 2));

        let stored: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT llm_attempts FROM engine.companion_affinity_events WHERE id = $1",
        )
        .bind(e.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored, Some(attempts));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_first_label_reached_by_a_date_is_journaled(pool: PgPool) {
        let (session, a) = seed_axes(&pool, 0.1, 0.1, 0.0, 0.0).await;

        let (after, _) = settle(
            &pool,
            session,
            &verdict(
                AxisGrades {
                    trust: 2,
                    intrigue: 2,
                    ..Default::default()
                },
                2.0,
            ),
            &AffinityTuning::default(),
        )
        .await
        .unwrap();

        assert_eq!(
            after.bond_label(),
            eros_engine_core::affinity::BondLabel::Friend
        );
        let e = activity_event(&pool, session).await;
        let rows = tier_rows(&pool, a.instance_id).await;
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].0.as_str(), rows[0].2), ("bond:friend", Some(e.id)));
    }

    // --- goodwill (spec 2026-12-13-water-group-and-goodwill-design.md §3, §4, §6) ---

    /// Persist one `message` turn on `a` that read `levels`, graded flat.
    async fn judged_turn(pool: &PgPool, a: &mut Affinity, levels: EndpointLevelReads) {
        AffinityRepo { pool }
            .persist_with_event(
                a,
                &AxisGrades::default(),
                &AffinityDeltas::default(),
                1.0,
                &AffinityTuning::default(),
                "message",
                serde_json::json!({}),
                None,
                levels,
                None,
                None,
                None,
                &[],
                1.0,
                None,
            )
            .await
            .unwrap();
    }

    /// A fresh session whose stored goodwill is `goodwill`.
    async fn seed_goodwill(pool: &PgPool, goodwill: f64) -> (Uuid, Affinity) {
        let (session, a) = fresh_affinity(pool).await;
        sqlx::query("UPDATE engine.companion_affinity SET goodwill = $2 WHERE id = $1")
            .bind(a.id)
            .bind(goodwill)
            .execute(pool)
            .await
            .unwrap();
        let a = AffinityRepo { pool }.load(session).await.unwrap().unwrap();
        (session, a)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_warm_turn_raises_goodwill(pool: PgPool) {
        let (session, mut a) = fresh_affinity(&pool).await;
        assert_eq!(a.goodwill, 0.0);

        judged_turn(
            &pool,
            &mut a,
            EndpointLevelReads {
                warmth: Some(3),
                patience: Some(2),
            },
        )
        .await;

        assert!((a.goodwill - 0.01).abs() < 1e-12, "{}", a.goodwill);
        let reloaded = AffinityRepo { pool: &pool }
            .load(session)
            .await
            .unwrap()
            .unwrap();
        assert!((reloaded.goodwill - 0.01).abs() < 1e-12);

        let e = AffinityRepo { pool: &pool }
            .list_events(session, 10, 0, Some("message"))
            .await
            .unwrap()
            .into_iter()
            .next()
            .expect("the turn's event");
        let before = e.state_before.expect("state_before");
        let after = e.state_after.expect("state_after");
        assert_eq!(before["goodwill"].as_f64(), Some(0.0));
        assert!((after["goodwill"].as_f64().unwrap() - 0.01).abs() < 1e-12);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_impatient_turn_lowers_goodwill(pool: PgPool) {
        let (session, mut a) = fresh_affinity(&pool).await;

        judged_turn(
            &pool,
            &mut a,
            EndpointLevelReads {
                warmth: None,
                patience: Some(1),
            },
        )
        .await;

        let reloaded = AffinityRepo { pool: &pool }
            .load(session)
            .await
            .unwrap()
            .unwrap();
        assert!(
            (reloaded.goodwill + 0.05).abs() < 1e-12,
            "{}",
            reloaded.goodwill
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_turn_without_levels_keeps_goodwill(pool: PgPool) {
        let (session, mut a) = seed_goodwill(&pool, 0.4).await;

        judged_turn(&pool, &mut a, EndpointLevelReads::default()).await;

        let reloaded = AffinityRepo { pool: &pool }
            .load(session)
            .await
            .unwrap()
            .unwrap();
        assert!(
            (reloaded.goodwill - 0.4).abs() < 1e-12,
            "{}",
            reloaded.goodwill
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_date_settlement_moves_goodwill(pool: PgPool) {
        let (session, _) = fresh_affinity(&pool).await;

        let (after, _) = settle(
            &pool,
            session,
            &ActivityVerdict {
                levels: EndpointLevelReads {
                    warmth: Some(3),
                    patience: None,
                },
                ..verdict(AxisGrades::default(), 1.0)
            },
            &AffinityTuning::default(),
        )
        .await
        .unwrap();

        assert!((after.goodwill - 0.01).abs() < 1e-12, "{}", after.goodwill);
        let stored: f64 = sqlx::query_scalar(
            "SELECT goodwill FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!((stored - 0.01).abs() < 1e-12);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn drop_and_ghost_keep_goodwill(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session, mut a) = seed_goodwill(&pool, 0.4).await;

        let (dropped, _) = repo
            .persist_life_choice_drop(
                session,
                Uuid::new_v4(),
                "decline",
                &[AffinityLine::Chemistry],
                &AffinityTuning::default(),
            )
            .await
            .unwrap();
        assert!(
            (dropped.goodwill - 0.4).abs() < 1e-12,
            "{}",
            dropped.goodwill
        );

        repo.record_ghost(&mut a, None, None).await.unwrap();
        assert!((a.goodwill - 0.4).abs() < 1e-12, "{}", a.goodwill);

        let stored: f64 = sqlx::query_scalar(
            "SELECT goodwill FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(session)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!((stored - 0.4).abs() < 1e-12);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_goodwill_ghost_says_so(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session, mut a) = fresh_affinity(&pool).await;

        repo.record_ghost(&mut a, None, None).await.unwrap();
        repo.record_ghost(&mut a, None, Some("goodwill"))
            .await
            .unwrap();

        let causes: Vec<Option<String>> = sqlx::query_scalar(
            "SELECT e.context->>'cause' FROM engine.companion_affinity_events e \
               JOIN engine.companion_affinity c ON c.id = e.affinity_id \
              WHERE c.session_id = $1 AND e.event_type = 'ghost' \
              ORDER BY e.created_at DESC, e.id DESC",
        )
        .bind(session)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(causes, vec![Some("goodwill".to_string()), None]);
    }

    /// 2026-10-12T00:00:00Z plus `secs`.
    fn stamp(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_791_763_200 + secs, 0).unwrap()
    }

    async fn window_session(pool: &PgPool) -> (Uuid, Affinity) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id = make_session(pool, user_id, instance_id).await;
        let a = AffinityRepo { pool }
            .load_or_create(session_id, user_id, instance_id)
            .await
            .unwrap();
        (session_id, a)
    }

    async fn user_row(pool: &PgPool, session_id: Uuid, content: &str, secs: i64) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', $2, $3) RETURNING id",
        )
        .bind(session_id)
        .bind(content)
        .bind(stamp(secs))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// A judged event of `event_type` written at `secs`.
    async fn event_at(
        pool: &PgPool,
        affinity_id: Uuid,
        event_type: &str,
        context: serde_json::Value,
        user_message_id: Option<Uuid>,
        secs: i64,
    ) -> Uuid {
        crate::testutil::seed_generation(pool, "gen").await;
        sqlx::query_scalar(
            "INSERT INTO engine.companion_affinity_events \
               (affinity_id, event_type, context, generation_id, user_message_id, created_at) \
             VALUES ($1, $2, $3, 'gen', $4, $5) RETURNING id",
        )
        .bind(affinity_id)
        .bind(event_type)
        .bind(context)
        .bind(user_message_id)
        .bind(stamp(secs))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    fn graded(axes: &[&str]) -> serde_json::Value {
        let grades: serde_json::Map<_, _> = axes
            .iter()
            .map(|a| (a.to_string(), serde_json::json!(0)))
            .collect();
        serde_json::json!({ "grades": grades })
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn last_closes_reads_each_line_by_its_own_grades(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session_id, a) = window_session(&pool).await;
        assert_eq!(
            repo.last_closes(session_id).await.unwrap(),
            LastCloses::default()
        );
        event_at(&pool, a.id, "message", graded(&["trust"]), None, 0).await;
        let t1 = event_at(
            &pool,
            a.id,
            "message",
            graded(&["trust", "intrigue"]),
            None,
            1,
        )
        .await;
        let t2 = event_at(
            &pool,
            a.id,
            "message",
            graded(&["intimacy", "tension"]),
            None,
            2,
        )
        .await;
        event_at(&pool, a.id, "message", serde_json::json!({}), None, 3).await;
        event_at(&pool, a.id, "gift", graded(&["trust", "intimacy"]), None, 4).await;

        assert_eq!(
            repo.last_closes(session_id).await.unwrap(),
            LastCloses {
                bond: Some(LastClose {
                    event_id: t1,
                    at: stamp(1)
                }),
                chemistry: Some(LastClose {
                    event_id: t2,
                    at: stamp(2)
                }),
            }
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_row_from_before_windows_closes_both(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session_id, a) = window_session(&pool).await;
        let all = graded(&["trust", "intrigue", "intimacy", "tension"]);
        let id = event_at(&pool, a.id, "message", all, None, 0).await;

        let close = Some(LastClose {
            event_id: id,
            at: stamp(0),
        });
        assert_eq!(
            repo.last_closes(session_id).await.unwrap(),
            LastCloses {
                bond: close,
                chemistry: close
            }
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_row_graded_alone_closes_nothing(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session_id, a) = window_session(&pool).await;
        let mut context = graded(&["trust", "intrigue", "intimacy", "tension"]);
        context["graded_alone"] = serde_json::json!(true);
        event_at(&pool, a.id, "message", context, None, 0).await;

        assert_eq!(
            repo.last_closes(session_id).await.unwrap(),
            LastCloses::default()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_close_whose_message_is_gone_is_dated_by_its_event(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session_id, a) = window_session(&pool).await;
        let msg = user_row(&pool, session_id, "hello", 0).await;
        event_at(&pool, a.id, "message", graded(&["trust"]), Some(msg), 90).await;
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(msg)
            .execute(&pool)
            .await
            .unwrap();

        let closes = repo.last_closes(session_id).await.unwrap();
        assert_eq!(closes.bond.unwrap().at, stamp(90));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_close_is_dated_by_its_user_message(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session_id, a) = window_session(&pool).await;
        let msg = user_row(&pool, session_id, "hello", 0).await;
        event_at(&pool, a.id, "message", graded(&["trust"]), Some(msg), 90).await;

        let closes = repo.last_closes(session_id).await.unwrap();
        assert_eq!(closes.bond.unwrap().at, stamp(0));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn window_events_are_the_ones_strictly_between(pool: PgPool) {
        let repo = AffinityRepo { pool: &pool };
        let (session_id, a) = window_session(&pool).await;
        let closing = user_row(&pool, session_id, "closing", 0).await;
        let skipped = user_row(&pool, session_id, "ok", 10).await;
        let nudged = user_row(&pool, session_id, "a long one", 20).await;
        let current = user_row(&pool, session_id, "now", 30).await;
        let none = serde_json::json!({});
        event_at(
            &pool,
            a.id,
            "message",
            graded(&["trust"]),
            Some(closing),
            90,
        )
        .await;
        // Written out of turn order: `at` is the message's, not the event's.
        event_at(
            &pool,
            a.id,
            "message",
            serde_json::json!({ "nudged": ["intrigue"] }),
            Some(nudged),
            91,
        )
        .await;
        event_at(
            &pool,
            a.id,
            "message",
            serde_json::json!({ "eval_skip_reason": "short_message" }),
            Some(skipped),
            92,
        )
        .await;
        event_at(&pool, a.id, "gift", none.clone(), None, 25).await;
        event_at(&pool, a.id, "message", none, Some(current), 93).await;

        let expected = vec![
            WindowEvent {
                at: stamp(10),
                judged: false,
                nudged: vec![],
                user_message: Some(("ok".into(), None)),
            },
            WindowEvent {
                at: stamp(20),
                judged: true,
                nudged: vec!["intrigue".into()],
                user_message: Some(("a long one".into(), None)),
            },
        ];
        let got = repo
            .window_events(session_id, Some(stamp(0)), Some(current))
            .await
            .unwrap();
        assert_eq!(got, expected);

        let all = repo.window_events(session_id, None, None).await.unwrap();
        let ats: Vec<_> = all.iter().map(|e| e.at).collect();
        assert_eq!(ats, [stamp(0), stamp(10), stamp(20), stamp(30)]);
    }

    // --- windowed turns (spec 2026-12-24-affinity-52-design.md §4–§6) ---

    static NO_NUDGES: AffinityDeltas = AffinityDeltas {
        warmth: 0.0,
        trust: 0.0,
        intrigue: 0.0,
        intimacy: 0.0,
        patience: 0.0,
        tension: 0.0,
    };

    const CHEM_CLOSE: LineTurn = LineTurn::Close {
        turns: 3,
        weight: 2.0,
    };

    /// A `message` turn with both lines held, nothing else set.
    fn windowed(grades: Option<AxisGrades>, closes: LastCloses) -> WindowedTurn<'static> {
        WindowedTurn {
            grades,
            bond: LineTurn::Held,
            chemistry: LineTurn::Held,
            closes,
            nudges: &NO_NUDGES,
            growth_scale: 1.0,
            levels: EndpointLevelReads::default(),
            event_type: "message",
            context: serde_json::json!({}),
            generation_id: None,
            llm_attempts: None,
            gateway_errors: None,
            user_message_id: None,
            tier_drop: &[],
            journal_tz: None,
        }
    }

    /// Persist `turn` with the default tuning; returns its event and the
    /// event's `context`.
    async fn persist_windowed(
        pool: &PgPool,
        a: &mut Affinity,
        turn: WindowedTurn<'_>,
    ) -> (AffinityEventRow, serde_json::Value) {
        let repo = AffinityRepo { pool };
        repo.persist_windowed_turn(a, turn, &AffinityTuning::default())
            .await
            .unwrap();
        let event = repo.latest_turn_event(a.session_id).await.unwrap().unwrap();
        let context = event_context(pool, event.id).await;
        (event, context)
    }

    /// The four line axes the row holds: trust, intrigue, intimacy, tension.
    async fn stored_axes(pool: &PgPool, session: Uuid) -> [f64; 4] {
        let a = AffinityRepo { pool }.load(session).await.unwrap().unwrap();
        [a.trust, a.intrigue, a.intimacy, a.tension]
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_turn_that_asks_nothing_moves_no_line(pool: PgPool) {
        let (session, mut a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;
        let nudges = AffinityDeltas {
            intrigue: 0.02,
            ..Default::default()
        };

        let (event, context) = persist_windowed(
            &pool,
            &mut a,
            WindowedTurn {
                nudges: &nudges,
                levels: EndpointLevelReads {
                    warmth: Some(3),
                    patience: Some(3),
                },
                ..windowed(Some(AxisGrades::default()), LastCloses::default())
            },
        )
        .await;

        assert_eq!(stored_axes(&pool, session).await, [0.05; 4]);
        assert_eq!(a.warmth_grade, 3);
        assert!((a.goodwill - 0.01).abs() < 1e-12, "{}", a.goodwill);
        assert_eq!(event.label_changes, None);
        assert_eq!(
            event.effective_line_deltas,
            Some(serde_json::json!({ "bond": 0.0, "chemistry": 0.0 }))
        );
        for key in ["grades", "window", "graded_alone"] {
            assert!(context.get(key).is_none(), "{key}: {context}");
        }
        assert_eq!(context["nudged"], serde_json::json!(["intrigue"]));
        assert_eq!(context["pending_after"]["intrigue"], 0.02);
        assert_eq!(stored_pending(&pool, session).await["intrigue"], 0.02);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_close_writes_only_its_own_axes(pool: PgPool) {
        let (session, mut a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;

        let (event, context) = persist_windowed(
            &pool,
            &mut a,
            WindowedTurn {
                chemistry: CHEM_CLOSE,
                ..windowed(
                    Some(AxisGrades {
                        tension: 2,
                        ..Default::default()
                    }),
                    LastCloses::default(),
                )
            },
        )
        .await;

        assert_eq!(
            context["grades"],
            serde_json::json!({ "intimacy": 0, "tension": 2 })
        );
        assert_eq!(
            context["window"],
            serde_json::json!({ "chemistry": { "turns": 3, "weight": 2.0 } })
        );
        for key in ["graded_alone", "nudged"] {
            assert!(context.get(key).is_none(), "{key}: {context}");
        }
        // Tier 1, no counterpart to tax it: weight × grade × unit.
        let gained = 2.0 * 2.0 * AffinityTuning::default().grade_unit_chem;
        assert!((a.tension - (0.05 + gained)).abs() < 1e-9, "{}", a.tension);
        assert_eq!([a.trust, a.intrigue, a.intimacy], [0.05; 3]);

        let closes = AffinityRepo { pool: &pool }
            .last_closes(session)
            .await
            .unwrap();
        assert_eq!(closes.chemistry.map(|c| c.event_id), Some(event.id));
        assert_eq!(closes.bond, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn grades_for_a_line_not_asked_are_dropped(pool: PgPool) {
        let (_, mut a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;

        let (_, context) = persist_windowed(
            &pool,
            &mut a,
            WindowedTurn {
                chemistry: CHEM_CLOSE,
                ..windowed(
                    Some(AxisGrades {
                        trust: 4,
                        intimacy: 1,
                        ..Default::default()
                    }),
                    LastCloses::default(),
                )
            },
        )
        .await;

        assert_eq!(a.trust, 0.05);
        assert!(a.intimacy > 0.05, "{}", a.intimacy);
        assert_eq!(
            context["grades"],
            serde_json::json!({ "intimacy": 1, "tension": 0 })
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn no_verdict_closes_nothing(pool: PgPool) {
        let (session, mut a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;
        event_at(&pool, a.id, "message", graded(&["intimacy"]), None, 0).await;
        let repo = AffinityRepo { pool: &pool };
        let closes = repo.last_closes(session).await.unwrap();

        let (_, context) = persist_windowed(
            &pool,
            &mut a,
            WindowedTurn {
                chemistry: CHEM_CLOSE,
                ..windowed(None, closes)
            },
        )
        .await;

        assert_eq!(stored_axes(&pool, session).await, [0.05; 4]);
        for key in ["grades", "window"] {
            assert!(context.get(key).is_none(), "{key}: {context}");
        }
        assert_eq!(repo.last_closes(session).await.unwrap(), closes);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_explicit_zero_closes(pool: PgPool) {
        let (session, mut a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;

        let (event, context) = persist_windowed(
            &pool,
            &mut a,
            WindowedTurn {
                chemistry: CHEM_CLOSE,
                ..windowed(Some(AxisGrades::default()), LastCloses::default())
            },
        )
        .await;

        assert_eq!(context["grades"]["intimacy"], 0);
        let closes = AffinityRepo { pool: &pool }
            .last_closes(session)
            .await
            .unwrap();
        assert_eq!(closes.chemistry.map(|c| c.event_id), Some(event.id));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn two_turns_reading_one_window_close_it_once(pool: PgPool) {
        let (session, mut a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;
        let mut other = a.clone();
        let closes = AffinityRepo { pool: &pool }
            .last_closes(session)
            .await
            .unwrap();
        let turn = |warmth: i16| WindowedTurn {
            chemistry: CHEM_CLOSE,
            levels: EndpointLevelReads {
                warmth: Some(warmth),
                patience: Some(1),
            },
            ..windowed(
                Some(AxisGrades {
                    tension: 1,
                    ..Default::default()
                }),
                closes,
            )
        };

        let (first, _) = persist_windowed(&pool, &mut a, turn(2)).await;
        let (second, context) = persist_windowed(&pool, &mut other, turn(3)).await;

        assert_ne!(first.id, second.id);
        let once = 2.0 * AffinityTuning::default().grade_unit_chem;
        let [_, _, _, tension] = stored_axes(&pool, session).await;
        assert!((tension - (0.05 + once)).abs() < 1e-9, "{tension}");
        for key in ["grades", "window"] {
            assert!(context.get(key).is_none(), "{key}: {context}");
        }
        assert_eq!((other.warmth_grade, other.patience_grade), (3, 1));
        assert_eq!(context["warmth_grade"], 3);
        assert_eq!(
            AffinityRepo { pool: &pool }
                .last_closes(session)
                .await
                .unwrap()
                .chemistry
                .map(|c| c.event_id),
            Some(first.id)
        );
    }

    /// Two writers planned from one read of the closes, both waiting for the
    /// row before either may write.
    #[sqlx::test(migrations = "./migrations")]
    async fn two_concurrent_turns_close_one_window_once(pool: PgPool) {
        let (session, a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;
        let closes = AffinityRepo { pool: &pool }
            .last_closes(session)
            .await
            .unwrap();
        let mut held = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM engine.companion_affinity WHERE id = $1 FOR UPDATE")
            .bind(a.id)
            .execute(&mut *held)
            .await
            .unwrap();

        let writers = [2, 3].map(|warmth| {
            let (pool, mut a) = (pool.clone(), a.clone());
            tokio::spawn(async move {
                let turn = WindowedTurn {
                    chemistry: CHEM_CLOSE,
                    levels: EndpointLevelReads {
                        warmth: Some(warmth),
                        patience: Some(1),
                    },
                    ..windowed(
                        Some(AxisGrades {
                            tension: 1,
                            ..Default::default()
                        }),
                        closes,
                    )
                };
                AffinityRepo { pool: &pool }
                    .persist_windowed_turn(&mut a, turn, &AffinityTuning::default())
                    .await
                    .unwrap();
            })
        });
        crate::testutil::wait_for_lock_waits(&pool, 2).await;
        held.rollback().await.unwrap();
        for writer in writers {
            writer.await.unwrap();
        }

        let once = 2.0 * AffinityTuning::default().grade_unit_chem;
        let [_, _, _, tension] = stored_axes(&pool, session).await;
        assert!((tension - (0.05 + once)).abs() < 1e-9, "{tension}");
        let contexts: Vec<serde_json::Value> = sqlx::query_scalar(
            "SELECT context FROM engine.companion_affinity_events \
              WHERE affinity_id = $1 ORDER BY context->'warmth_grade'",
        )
        .bind(a.id)
        .fetch_all(&pool)
        .await
        .unwrap();
        let levels: Vec<_> = contexts
            .iter()
            .map(|c| (c["warmth_grade"].as_i64(), c["patience_grade"].as_i64()))
            .collect();
        assert_eq!(levels, [(Some(2), Some(1)), (Some(3), Some(1))]);
        let closed = contexts.iter().filter(|c| c.get("grades").is_some());
        assert_eq!(closed.count(), 1, "{contexts:?}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_line_closed_meanwhile_is_held_while_the_other_closes(pool: PgPool) {
        let (session, mut a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;
        let grades = Some(AxisGrades {
            trust: 1,
            tension: 1,
            ..Default::default()
        });
        let chem_only = WindowedTurn {
            chemistry: CHEM_CLOSE,
            ..windowed(grades, LastCloses::default())
        };
        let both = WindowedTurn {
            bond: LineTurn::Close {
                turns: 5,
                weight: 1.0,
            },
            ..chem_only.clone()
        };
        persist_windowed(&pool, &mut a, chem_only).await;
        let tension = a.tension;

        let (event, context) = persist_windowed(&pool, &mut a, both).await;

        assert_eq!(a.tension, tension);
        assert!(a.trust > 0.05, "{}", a.trust);
        assert_eq!(
            context["grades"],
            serde_json::json!({ "trust": 1, "intrigue": 0 })
        );
        assert_eq!(
            context["window"],
            serde_json::json!({ "bond": { "turns": 5, "weight": 1.0 } })
        );
        let closes = AffinityRepo { pool: &pool }
            .last_closes(session)
            .await
            .unwrap();
        assert_eq!(closes.bond.map(|c| c.event_id), Some(event.id));
    }

    /// Both lines at tier 3 with a balance held on each, after one close of
    /// both at `stamp(0)`.
    async fn seed_refusal(pool: &PgPool) -> (Affinity, LastCloses) {
        let (session, a) = seed_axes(pool, 0.5, 0.4, 0.5, 0.4).await;
        sqlx::query(
            "UPDATE engine.companion_affinity SET \
             pending_deltas='{\"trust\":0.01,\"intrigue\":0.01,\"intimacy\":0.02,\"tension\":0.02}'::jsonb \
             WHERE id=$1",
        )
        .bind(a.id)
        .execute(pool)
        .await
        .unwrap();
        let both = graded(&["trust", "intrigue", "intimacy", "tension"]);
        event_at(pool, a.id, "message", both, None, 0).await;
        assert_eq!((a.bond_tier(), a.chem_tier()), (3, 3));
        let closes = AffinityRepo { pool }.last_closes(session).await.unwrap();
        (a, closes)
    }

    /// `before` with its chemistry dropped as a refusal drops it.
    fn chemistry_dropped(before: &Affinity) -> Affinity {
        let mut after = before.clone();
        let relief = eros_engine_core::goodwill::drop_relief(
            before.goodwill,
            before.bond_tier(),
            AffinityLine::Chemistry,
        );
        after.drop_line_tier(before, AffinityLine::Chemistry, relief);
        after
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_refusal_is_graded_alone_and_lands_its_drop(pool: PgPool) {
        let (mut a, closes) = seed_refusal(&pool).await;
        let landed = chemistry_dropped(&a);

        let (_, context) = persist_windowed(
            &pool,
            &mut a,
            WindowedTurn {
                bond: LineTurn::Alone { gains: true },
                chemistry: LineTurn::Alone { gains: true },
                tier_drop: &[AffinityLine::Chemistry],
                ..windowed(
                    Some(AxisGrades {
                        trust: 1,
                        ..Default::default()
                    }),
                    closes,
                )
            },
        )
        .await;

        assert!((a.intimacy - landed.intimacy).abs() < 1e-9);
        assert!((a.tension - landed.tension).abs() < 1e-9);
        assert!(a.trust > 0.5, "{}", a.trust);
        assert_eq!(context["graded_alone"], true);
        assert_eq!(context["tier_drop"], "chemistry");
        assert_eq!(
            context["grades"],
            serde_json::json!({ "trust": 1, "intrigue": 0, "intimacy": 0, "tension": 0 })
        );
        assert!(context.get("window").is_none(), "{context}");
        assert_eq!(
            stored_pending(&pool, a.session_id).await,
            serde_json::json!({ "trust": 0.01, "intrigue": 0.01, "intimacy": 0.0, "tension": 0.0 })
        );
        assert_eq!(
            AffinityRepo { pool: &pool }
                .last_closes(a.session_id)
                .await
                .unwrap(),
            closes
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_refusal_without_a_verdict_lands_its_drop_and_owns_its_keys(pool: PgPool) {
        let (mut a, closes) = seed_refusal(&pool).await;
        let landed = chemistry_dropped(&a);

        let (_, context) = persist_windowed(
            &pool,
            &mut a,
            WindowedTurn {
                bond: LineTurn::Alone { gains: true },
                chemistry: LineTurn::Alone { gains: true },
                tier_drop: &[AffinityLine::Chemistry],
                context: serde_json::json!({
                    "grades": { "trust": 4 },
                    "window": { "bond": {} },
                    "graded_alone": true,
                    "nudged": null,
                    "reason": "kept",
                }),
                ..windowed(None, closes)
            },
        )
        .await;

        assert!((a.intimacy - landed.intimacy).abs() < 1e-9);
        assert!((a.tension - landed.tension).abs() < 1e-9);
        assert_eq!((a.trust, a.intrigue), (0.5, 0.4));
        assert_eq!(context["tier_drop"], "chemistry");
        for key in ["grades", "window", "graded_alone", "nudged"] {
            assert!(context.get(key).is_none(), "{key}: {context}");
        }
        assert_eq!(context["reason"], "kept");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_refused_press_commits_no_gain(pool: PgPool) {
        let (_, mut a) = seed_axes(&pool, 0.2, 0.2, 0.2, 0.2).await;

        let (_, context) = persist_windowed(
            &pool,
            &mut a,
            WindowedTurn {
                bond: LineTurn::Alone { gains: false },
                chemistry: LineTurn::Alone { gains: false },
                ..windowed(
                    Some(AxisGrades {
                        trust: 2,
                        intrigue: -1,
                        ..Default::default()
                    }),
                    LastCloses::default(),
                )
            },
        )
        .await;

        assert_eq!(a.trust, 0.2);
        assert!(a.intrigue < 0.2, "{}", a.intrigue);
        assert_eq!(context["grades"]["trust"], 2);
        assert!(context.get("tier_drop").is_none(), "{context}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn cold_war_halves_a_close(pool: PgPool) {
        let mut gained = [0.0; 2];
        for (gain, growth_scale) in gained.iter_mut().zip([1.0, 0.5]) {
            let (_, mut a) = seed_axes(&pool, 0.05, 0.05, 0.05, 0.05).await;
            let (event, context) = persist_windowed(
                &pool,
                &mut a,
                WindowedTurn {
                    chemistry: CHEM_CLOSE,
                    growth_scale,
                    ..windowed(
                        Some(AxisGrades {
                            tension: 2,
                            ..Default::default()
                        }),
                        LastCloses::default(),
                    )
                },
            )
            .await;
            *gain = event.effective_deltas.unwrap()["tension"].as_f64().unwrap();
            assert_eq!(
                context.get("growth_scale").and_then(|v| v.as_f64()),
                (growth_scale != 1.0).then_some(growth_scale)
            );
        }
        let [full, halved] = gained;
        assert!(full > 0.0);
        assert!((halved - full / 2.0).abs() < 1e-9, "{full} {halved}");
    }
}
