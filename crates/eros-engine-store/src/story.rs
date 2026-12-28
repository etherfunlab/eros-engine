// SPDX-License-Identifier: AGPL-3.0-only
//! World Stories persistence (spec: docs/superpowers/specs/2026-07-23-world-stories-design.md).
//!
//! `persona_story_insights` is both the flat typed life base AND the story
//! sweeper's per-instance scheduling row (world_states claim shape).
//! `persona_story_events` is the append-only progression log;
//! `persona_story_memories` its 1:1 embedded recall mirror.

use chrono::{DateTime, NaiveDate, Utc};
use eros_engine_core::events::{ActionGroup, EventKind};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::Duration;
use uuid::Uuid;

use crate::events::EventRecord;
use crate::life_choices::{LifeChoiceKind, LifeChoiceRecord};

/// The fixed insight column list, DDL order. Single source for the
/// full-column UPDATE and the prompt-schema lockstep test (server side).
pub const STORY_INSIGHT_FIELDS: &[&str] = &[
    "city",
    "location",
    "hometown",
    "nationality",
    "occupation",
    "mbti_guess",
    "love_values",
    "emotional_needs",
    "life_rhythm",
    "education",
    "family",
    "relationship_history",
    "social_pattern",
    "future_plans",
    "finance_status",
    "interests",
    "personality_traits",
    "preferred_gender",
    "age_min",
    "age_max",
    "deal_breakers",
    "work_history",
    "romance_history",
    "family_of_origin",
    "user_relationship",
];

/// The life choices the story director reads: the status asks (hers and the
/// user's answer) and her retired ask for space, still in stored rows.
const STORY_CHOICE_KINDS: [LifeChoiceKind; 5] = [
    LifeChoiceKind::AskForSpace,
    LifeChoiceKind::Confess,
    LifeChoiceKind::PartnerUp,
    LifeChoiceKind::Propose,
    LifeChoiceKind::BreakUp,
];

/// Flat typed life base. Serde derives serve the director's structured output
/// (unknown keys are ignored by serde; the server warns on them separately).
#[derive(Debug, Clone, Default, Serialize, Deserialize, sqlx::FromRow)]
pub struct StoryInsight {
    pub city: Option<String>,
    pub location: Option<String>,
    pub hometown: Option<String>,
    pub nationality: Option<String>,
    pub occupation: Option<String>,
    pub mbti_guess: Option<String>,
    pub love_values: Option<String>,
    pub emotional_needs: Option<String>,
    pub life_rhythm: Option<String>,
    pub education: Option<String>,
    pub family: Option<String>,
    pub relationship_history: Option<String>,
    pub social_pattern: Option<String>,
    pub future_plans: Option<String>,
    pub finance_status: Option<String>,
    #[serde(default)]
    pub interests: Vec<String>,
    #[serde(default)]
    pub personality_traits: Vec<String>,
    pub preferred_gender: Option<String>,
    pub age_min: Option<i32>,
    pub age_max: Option<i32>,
    #[serde(default)]
    pub deal_breakers: Vec<String>,
    pub work_history: Option<String>,
    pub romance_history: Option<String>,
    pub family_of_origin: Option<String>,
    pub user_relationship: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StoryPersona {
    pub name: String,
    pub tip_personality: Option<String>,
    pub art_metadata: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct StoryInsightRow {
    pub insight: StoryInsight,
    pub digest: String,
    pub insight_version: i32,
    pub last_run_at: Option<DateTime<Utc>>,
}

/// One event of her story, as a client reads it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StoryEvent {
    pub id: Uuid,
    pub instance_id: Uuid,
    pub category: String,
    pub content: String,
    pub story_date: NaiveDate,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StoryAffinity {
    pub warmth: f64,
    pub trust: f64,
    pub intrigue: f64,
    pub intimacy: f64,
    pub patience: f64,
    pub tension: f64,
    pub bond: f64,
    pub chemistry: f64,
    /// The pair's relationship status wire key (`none`, `dating`, ...).
    pub relationship_status: String,
    /// A cold war is on.
    pub cold_war: bool,
}

#[derive(Debug, Clone)]
pub struct StoryEventInsert {
    pub category: String,
    pub content: String,
    pub embedding: Vec<f32>,
}

/// One life event as the story director reads it (spec
/// 2026-10-23-life-events-world-wiring-design.md §3.1).
#[derive(Debug, Clone, PartialEq)]
pub struct StoryLifeEvent {
    pub event: EventRecord,
    /// The narration; `None` when untold, the message is gone, its session is
    /// archived, or the row points at a user's message.
    pub told: Option<String>,
}

/// One status choice (or her retired ask for space) as the story director reads it (spec §3.3).
#[derive(Debug, Clone, PartialEq)]
pub struct StoryLifeChoice {
    pub choice: LifeChoiceRecord,
    /// The ask's text; `None` when the message is gone.
    pub asked: Option<String>,
    /// The linked `taking_space` row's length in whole hours (rounded); `None` without one;
    /// only an ask for space's wording uses it.
    pub separation_hours: Option<i64>,
}

pub struct StoryRepo<'a> {
    pub pool: &'a PgPool,
}

impl<'a> StoryRepo<'a> {
    /// Backfill a story row for every eligible instance: owner enrolled with
    /// stories_enabled × active, with a genome. No cap: a round is one call
    /// per instance, and the activity gate of [`Self::claim_due`] bounds
    /// them. Returns rows inserted.
    pub async fn ensure_insight_rows(&self) -> Result<u64, sqlx::Error> {
        let res = sqlx::query(
            "INSERT INTO engine.persona_story_insights (instance_id, owner_uid) \
             SELECT pi.id, pi.owner_uid \
             FROM engine.persona_instances pi \
             JOIN engine.world_enrollments we \
               ON we.owner_uid = pi.owner_uid AND we.stories_enabled \
             WHERE pi.status = 'active' AND pi.genome_id IS NOT NULL \
             ON CONFLICT (instance_id) DO NOTHING",
        )
        .execute(self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    /// Claim up to `batch` due instances. Due = past `interval`, not freshly
    /// claimed, not waiting after a failed round, owner still stories-enabled, instance still active, AND the
    /// activity gate: the pair chatted within `active_window`. The owner
    /// needs no worldview row (spec 2026-12-10-card-v1-7-composite-worlds-
    /// world-system-follows-the-card-and-four-keys-design.md §3.3). Returns (instance_id, owner_uid,
    /// claimed_at token) — token semantics identical to `WorldRepo::claim_due`.
    pub async fn claim_due(
        &self,
        interval: Duration,
        stale: Duration,
        active_window: Duration,
        batch: i64,
    ) -> Result<Vec<(Uuid, Uuid, DateTime<Utc>)>, sqlx::Error> {
        let now = Utc::now();
        let due_cutoff = now - chrono::Duration::from_std(interval).unwrap_or_default();
        let stale_cutoff = now - chrono::Duration::from_std(stale).unwrap_or_default();
        let activity_cutoff = now - chrono::Duration::from_std(active_window).unwrap_or_default();
        sqlx::query_as(
            "UPDATE engine.persona_story_insights SET claimed_at = now() \
             WHERE instance_id IN ( \
                 SELECT psi.instance_id FROM engine.persona_story_insights psi \
                 JOIN engine.world_enrollments we \
                   ON we.owner_uid = psi.owner_uid AND we.stories_enabled \
                 JOIN engine.persona_instances pi \
                   ON pi.id = psi.instance_id AND pi.status = 'active' \
                 WHERE (psi.last_run_at IS NULL OR psi.last_run_at < $1) \
                   AND (psi.claimed_at IS NULL OR psi.claimed_at < $2) \
                   AND (psi.retry_after IS NULL OR psi.retry_after <= now()) \
                   AND EXISTS ( \
                       SELECT 1 FROM engine.chat_sessions cs \
                       WHERE cs.user_id = psi.owner_uid \
                         AND cs.instance_id = psi.instance_id \
                         AND NOT cs.archived \
                         AND cs.last_active_at > $3) \
                 ORDER BY psi.last_run_at ASC NULLS FIRST \
                 LIMIT $4 \
                 FOR UPDATE SKIP LOCKED \
             ) \
             RETURNING instance_id, owner_uid, claimed_at",
        )
        .bind(due_cutoff)
        .bind(stale_cutoff)
        .bind(activity_cutoff)
        .bind(batch)
        .fetch_all(self.pool)
        .await
    }

    /// Token-guarded claim release after a failed round, with the same wait —
    /// see `WorldRepo::release_claim`.
    pub async fn release_claim(
        &self,
        instance_id: Uuid,
        claimed_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.persona_story_insights \
             SET claimed_at = NULL, failed_rounds = failed_rounds + 1, \
                 retry_after = now() + least( \
                     interval '15 minutes' * power(2, least(failed_rounds, 10)), \
                     interval '6 hours') \
             WHERE instance_id = $1 AND claimed_at = $2",
        )
        .bind(instance_id)
        .bind(claimed_at)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Token-guarded no-op-round stamp — see `WorldRepo::mark_ran`.
    pub async fn mark_ran(
        &self,
        instance_id: Uuid,
        claimed_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.persona_story_insights \
             SET last_run_at = now(), claimed_at = NULL, updated_at = now(), \
                 failed_rounds = 0, retry_after = NULL \
             WHERE instance_id = $1 AND claimed_at = $2",
        )
        .bind(instance_id)
        .bind(claimed_at)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Genome display data for one instance (story payload header).
    pub async fn instance_persona(
        &self,
        instance_id: Uuid,
    ) -> Result<Option<StoryPersona>, sqlx::Error> {
        sqlx::query_as(
            "SELECT pg.name, pg.tip_personality, pg.art_metadata \
             FROM engine.persona_instances pi \
             JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             WHERE pi.id = $1",
        )
        .bind(instance_id)
        .fetch_optional(self.pool)
        .await
    }

    /// The instance's full story row. `last_run_at IS NULL` ⇒ init branch.
    pub async fn load_insight_row(
        &self,
        instance_id: Uuid,
    ) -> Result<Option<StoryInsightRow>, sqlx::Error> {
        #[allow(clippy::type_complexity)] // sqlx tuple query — type alias would add noise
        let row: Option<(
            sqlx::types::Json<StoryInsight>,
            String,
            i32,
            Option<DateTime<Utc>>,
        )> = sqlx::query_as(
            "SELECT to_jsonb(psi.*) - 'instance_id' - 'owner_uid' - 'digest' \
                        - 'insight_version' - 'last_run_at' - 'claimed_at' - 'updated_at' \
                        - 'failed_rounds' - 'retry_after', \
                        digest, insight_version, last_run_at \
                 FROM engine.persona_story_insights psi WHERE instance_id = $1",
        )
        .bind(instance_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(
            |(insight, digest, insight_version, last_run_at)| StoryInsightRow {
                insight: insight.0,
                digest,
                insight_version,
                last_run_at,
            },
        ))
    }

    /// Latest `limit` events, returned oldest→newest (payload order).
    pub async fn recent_events(
        &self,
        instance_id: Uuid,
        limit: i64,
    ) -> Result<Vec<(String, String)>, sqlx::Error> {
        let mut rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT category, content FROM engine.persona_story_events \
             WHERE instance_id = $1 ORDER BY created_at DESC LIMIT $2",
        )
        .bind(instance_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        rows.reverse();
        Ok(rows)
    }

    /// Cross-session chat evidence for the pair, `window_days` back, capped at
    /// `cap_turns` most-recent complete user→assistant pairs, chronological.
    /// Evidence is gathered across all of the pair's sessions, but pairing
    /// itself is session-scoped: a user turn only pairs with an assistant
    /// reply in the SAME `session_id`, so two overlapping sessions with the
    /// same persona can never produce a fabricated cross-session pair. Same
    /// role/channel/truncation filters as elsewhere in this crate. Pairing
    /// walks chronologically and collapses consecutive user rows to the
    /// latest before pairing with the next assistant reply; a lone assistant
    /// with no preceding user row is dropped. Proactive rows (event and choice
    /// messages, openers, greetings) are not evidence: life events and choices
    /// reach the director through their own reads. Neither are a date's turns
    /// (its `activity` sub-session): dates stay out of World Stories (spec
    /// 2026-11-12-activity-sub-session-design.md §2).
    pub async fn chat_evidence(
        &self,
        owner_uid: Uuid,
        instance_id: Uuid,
        window_days: u32,
        cap_turns: u8,
    ) -> Result<Vec<(String, String)>, sqlx::Error> {
        let fetch_n: i64 = (cap_turns as i64) * 2 + 2;
        let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
            "SELECT cm.session_id, cm.role, cm.content \
             FROM engine.chat_messages cm \
             JOIN engine.chat_sessions cs ON cs.id = cm.session_id AND NOT cs.archived \
             WHERE cs.user_id = $1 AND cs.instance_id = $2 \
               AND cs.channel <> 'activity' \
               AND cm.sent_at > now() - make_interval(days => $3) \
               AND cm.truncated = FALSE \
               AND cm.channel IS NULL \
               AND cm.role IN ('user', 'assistant') \
               AND cm.assistant_action_type IS DISTINCT FROM 'proactive' \
             ORDER BY cm.sent_at DESC \
             LIMIT $4",
        )
        .bind(owner_uid)
        .bind(instance_id)
        .bind(window_days as i32)
        .bind(fetch_n)
        .fetch_all(self.pool)
        .await?;
        let mut chrono_rows = rows;
        chrono_rows.reverse();
        use std::collections::HashMap;
        let mut pending: HashMap<Uuid, String> = HashMap::new(); // session_id -> latest unpaired user content
        let mut pairs: Vec<(String, String)> = Vec::new();
        for (session_id, role, content) in chrono_rows {
            if role == "user" {
                pending.insert(session_id, content); // consecutive users collapse to the latest unpaired one
            } else {
                // role == "assistant"
                if let Some(user_content) = pending.remove(&session_id) {
                    pairs.push((user_content, content));
                }
            }
        }
        let want = cap_turns as usize;
        if pairs.len() > want {
            let drop = pairs.len() - want;
            pairs.drain(..drop);
        }
        Ok(pairs)
    }

    /// The instance's life events for a story round (spec 2026-10-23-life-
    /// events-world-wiring-design.md §3.1), newest first: those started in
    /// `[since, now]` plus any still under way at `now`. The cap keeps the
    /// `cap` newest, and a row under way survives it. Left out: a
    /// `taking_space` / `fell_out` whose session is gone or archived (it
    /// belongs to that relationship), a false alarm still under way (she
    /// does not know yet), and every naturism and passion kind (spec
    /// 2026-11-27-together-action-groups-design.md §5.1; spec 2026-11-27-
    /// passion-group-design.md §4), `using_toilet_together`,
    /// `asleep_together`, `custom_together` and `on_a_date`: a romantic
    /// choice's or action's outcome lives in the conversation only (spec
    /// 2026-10-30 §4.7, 2026-11-23 §4.3), and a date in its own sub-session.
    /// The narration is dropped when its session is archived, or when the
    /// row points at a user's message ([`crate::events::points_at_the_user`]):
    /// that message is not her telling. The event stays, as her own life.
    pub async fn life_events(
        &self,
        instance_id: Uuid,
        since: DateTime<Utc>,
        now: DateTime<Utc>,
        cap: i64,
    ) -> Result<Vec<StoryLifeEvent>, sqlx::Error> {
        let special: Vec<String> = EventKind::SPECIAL
            .iter()
            .map(|k| k.as_str().to_string())
            .collect();
        let scares: Vec<&str> = EventKind::ALL
            .into_iter()
            .filter(|k| k.is_false_alarm())
            .map(EventKind::as_str)
            .collect();
        // A row a user's action places points at the user's message, which
        // is not her telling: its `told` is dropped, the event stays (spec
        // 2026-12-01-ask-wear-design.md §10).
        let user_pointing: Vec<&str> = EventKind::ALL
            .into_iter()
            .chain(EventKind::SPECIAL)
            .filter(|k| crate::events::points_at_the_user(*k))
            .map(EventKind::as_str)
            .collect();
        // Every nude kind and the private together kinds stay in the
        // conversation (spec 2026-11-23-twelve-together-actions-and-propose-
        // design.md §4.3; spec 2026-11-27-together-action-groups-design.md
        // §5.1). So does a
        // `custom_together`: what it holds is unknown, and its `message_id`
        // is the user's message, which the join below would read as her
        // telling (§8.2, §8.3).
        let kept_out: Vec<&str> = EventKind::SPECIAL
            .into_iter()
            .filter(|k| {
                matches!(
                    k.together_group(),
                    Some(ActionGroup::Nude | ActionGroup::Sex)
                )
            })
            .chain([
                EventKind::UsingToiletTogether,
                EventKind::AsleepTogether,
                EventKind::CustomTogether,
                EventKind::OnADate,
            ])
            .map(EventKind::as_str)
            .collect();
        #[allow(clippy::type_complexity)] // sqlx tuple query — type alias would add noise
        let rows: Vec<(
            Uuid,
            String,
            Option<Uuid>,
            DateTime<Utc>,
            DateTime<Utc>,
            Option<Uuid>,
            Option<String>,
        )> = sqlx::query_as(
            "WITH e AS ( \
                 SELECT p.id, p.kind, p.session_id, p.started_at, p.ends_at, p.message_id, \
                        CASE WHEN ms.archived OR p.kind = ANY($8) THEN NULL \
                             ELSE m.content END AS told, \
                        row_number() OVER (ORDER BY p.started_at DESC, p.id DESC) AS rn \
                   FROM engine.persona_events p \
                   LEFT JOIN engine.chat_sessions es ON es.id = p.session_id \
                   LEFT JOIN engine.chat_messages m ON m.id = p.message_id \
                   LEFT JOIN engine.chat_sessions ms ON ms.id = m.session_id \
                  WHERE p.instance_id = $1 \
                    AND p.started_at <= $3 \
                    AND (p.started_at >= $2 OR p.ends_at > $3) \
                    AND NOT (p.kind = ANY($5) AND (es.id IS NULL OR es.archived)) \
                    AND NOT (p.kind = ANY($6) AND p.ends_at > $3) \
                    AND p.kind <> ALL($7) \
             ) \
             SELECT id, kind, session_id, started_at, ends_at, message_id, told \
               FROM e WHERE rn <= $4 OR ends_at > $3 \
              ORDER BY started_at DESC, id DESC",
        )
        .bind(instance_id)
        .bind(since)
        .bind(now)
        .bind(cap)
        .bind(&special)
        .bind(&scares)
        .bind(&kept_out)
        .bind(&user_pointing)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(
                |(id, kind, session_id, started_at, ends_at, message_id, told)| {
                    Some(StoryLifeEvent {
                        event: EventRecord {
                            id,
                            kind: EventKind::parse(&kind)?,
                            session_id,
                            started_at,
                            ends_at,
                            message_id,
                            text: None,
                            fkk: false,
                        },
                        told,
                    })
                },
            )
            .collect())
    }

    /// The pair's status choices for a story round (spec §3.3): her
    /// ask-for-space, confession, partnership offer, proposal and break-up,
    /// newest first, asked at or after `since`, from the pair's unarchived
    /// sessions: a choice belongs to one relationship. Each carries the ask's
    /// text and, for an accepted ask-for-space, the length of the separation
    /// it wrote.
    pub async fn life_choices(
        &self,
        owner_uid: Uuid,
        instance_id: Uuid,
        since: DateTime<Utc>,
        cap: i64,
    ) -> Result<Vec<StoryLifeChoice>, sqlx::Error> {
        #[allow(clippy::type_complexity)] // sqlx tuple query — type alias would add noise
        let rows: Vec<(
            Uuid,
            Uuid,
            String,
            String,
            Option<i16>,
            DateTime<Utc>,
            Option<DateTime<Utc>>,
            Option<Uuid>,
            Option<Uuid>,
            Option<String>,
            Option<i64>,
        )> = sqlx::query_as(
            "SELECT lc.id, lc.session_id, lc.kind, lc.status, lc.tier_gap, lc.asked_at, \
                    lc.resolved_at, lc.message_id, lc.event_id, m.content, \
                    round(extract(epoch FROM e.ends_at - e.started_at) / 3600)::bigint \
               FROM engine.life_choices lc \
               JOIN engine.chat_sessions cs ON cs.id = lc.session_id AND NOT cs.archived \
               LEFT JOIN engine.chat_messages m ON m.id = lc.message_id \
               LEFT JOIN engine.persona_events e ON e.id = lc.event_id \
              WHERE cs.user_id = $1 AND cs.instance_id = $2 \
                AND lc.kind = ANY($3) AND lc.asked_at >= $4 \
              ORDER BY lc.asked_at DESC, lc.id DESC \
              LIMIT $5",
        )
        .bind(owner_uid)
        .bind(instance_id)
        .bind(STORY_CHOICE_KINDS.map(LifeChoiceKind::as_str).to_vec())
        .bind(since)
        .bind(cap)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(
                    id,
                    session_id,
                    kind,
                    status,
                    tier_gap,
                    asked_at,
                    resolved_at,
                    message_id,
                    event_id,
                    asked,
                    separation_hours,
                )| StoryLifeChoice {
                    choice: LifeChoiceRecord {
                        id,
                        session_id,
                        kind,
                        status,
                        tier_gap,
                        asked_at,
                        resolved_at,
                        message_id,
                        event_id,
                        // No kind she tells of here has one.
                        variant: None,
                    },
                    asked,
                    separation_hours,
                },
            )
            .collect())
    }

    /// Current affinity for the pair via its latest-active session. Advisory
    /// input only (spec rule 2: chat records are the relationship ground truth).
    pub async fn affinity_snapshot(
        &self,
        owner_uid: Uuid,
        instance_id: Uuid,
    ) -> Result<Option<StoryAffinity>, sqlx::Error> {
        sqlx::query_as(
            "SELECT ca.warmth, ca.trust, ca.intrigue, ca.intimacy, ca.patience, ca.tension, \
                    ca.bond, ca.chemistry, ca.relationship_status, \
                    ca.cold_war_since IS NOT NULL AS cold_war \
             FROM engine.companion_affinity ca \
             JOIN engine.chat_sessions cs ON cs.id = ca.session_id AND NOT cs.archived \
             WHERE ca.user_id = $1 AND ca.instance_id = $2 \
             ORDER BY cs.last_active_at DESC LIMIT 1",
        )
        .bind(owner_uid)
        .bind(instance_id)
        .fetch_optional(self.pool)
        .await
    }

    /// The session whose affinity [`Self::affinity_snapshot`] reads: the
    /// owner's most recently active one with her that has any.
    pub async fn relationship_session(
        &self,
        owner_uid: Uuid,
        instance_id: Uuid,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT cs.id FROM engine.companion_affinity ca \
             JOIN engine.chat_sessions cs ON cs.id = ca.session_id AND NOT cs.archived \
             WHERE ca.user_id = $1 AND ca.instance_id = $2 \
             ORDER BY cs.last_active_at DESC LIMIT 1",
        )
        .bind(owner_uid)
        .bind(instance_id)
        .fetch_optional(self.pool)
        .await
    }

    /// Persist one story round in a single transaction: retention prune on
    /// BOTH tables + event inserts + 1:1 memory inserts (event_id linked) +
    /// token-guarded full-column insight/digest update. Any failure rolls
    /// back completely — semantics copied from `WorldRepo::persist_round`.
    #[allow(clippy::too_many_arguments)]
    pub async fn persist_round(
        &self,
        instance_id: Uuid,
        owner_uid: Uuid,
        insight: &StoryInsight,
        digest: &str,
        events: &[StoryEventInsert],
        story_date: NaiveDate,
        retention_days: u32,
        claimed_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let cutoff = story_date - chrono::Days::new(u64::from(retention_days));
        sqlx::query(
            "DELETE FROM engine.persona_story_memories WHERE instance_id = $1 AND story_date < $2",
        )
        .bind(instance_id)
        .bind(cutoff)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM engine.persona_story_events WHERE instance_id = $1 AND story_date < $2",
        )
        .bind(instance_id)
        .bind(cutoff)
        .execute(&mut *tx)
        .await?;
        for ev in events {
            let event_id: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.persona_story_events \
                     (owner_uid, instance_id, category, content, story_date) \
                 VALUES ($1, $2, $3, $4, $5) RETURNING id",
            )
            .bind(owner_uid)
            .bind(instance_id)
            .bind(&ev.category)
            .bind(&ev.content)
            .bind(story_date)
            .fetch_one(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO engine.persona_story_memories \
                     (owner_uid, instance_id, event_id, content, embedding, story_date) \
                 VALUES ($1, $2, $3, $4, $5::vector, $6)",
            )
            .bind(owner_uid)
            .bind(instance_id)
            .bind(event_id)
            .bind(&ev.content)
            .bind(crate::memory::format_vector(&ev.embedding))
            .bind(story_date)
            .execute(&mut *tx)
            .await?;
        }
        let res = sqlx::query(
            "UPDATE engine.persona_story_insights SET \
                 city = $2, location = $3, hometown = $4, nationality = $5, \
                 occupation = $6, mbti_guess = $7, love_values = $8, \
                 emotional_needs = $9, life_rhythm = $10, education = $11, \
                 family = $12, relationship_history = $13, social_pattern = $14, \
                 future_plans = $15, finance_status = $16, interests = $17, \
                 personality_traits = $18, preferred_gender = $19, age_min = $20, \
                 age_max = $21, deal_breakers = $22, work_history = $23, \
                 romance_history = $24, family_of_origin = $25, user_relationship = $26, \
                 digest = $27, insight_version = insight_version + 1, \
                 last_run_at = now(), claimed_at = NULL, updated_at = now(), \
                 failed_rounds = 0, retry_after = NULL \
             WHERE instance_id = $1 AND claimed_at = $28",
        )
        .bind(instance_id)
        .bind(&insight.city)
        .bind(&insight.location)
        .bind(&insight.hometown)
        .bind(&insight.nationality)
        .bind(&insight.occupation)
        .bind(&insight.mbti_guess)
        .bind(&insight.love_values)
        .bind(&insight.emotional_needs)
        .bind(&insight.life_rhythm)
        .bind(&insight.education)
        .bind(&insight.family)
        .bind(&insight.relationship_history)
        .bind(&insight.social_pattern)
        .bind(&insight.future_plans)
        .bind(&insight.finance_status)
        .bind(&insight.interests)
        .bind(&insight.personality_traits)
        .bind(&insight.preferred_gender)
        .bind(insight.age_min)
        .bind(insight.age_max)
        .bind(&insight.deal_breakers)
        .bind(&insight.work_history)
        .bind(&insight.romance_history)
        .bind(&insight.family_of_origin)
        .bind(&insight.user_relationship)
        .bind(digest)
        .bind(claimed_at)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            // Lost the claim mid-round — drop tx so everything rolls back.
            return Err(sqlx::Error::RowNotFound);
        }
        tx.commit().await
    }

    /// The story digest of each of the owner's personas that has one.
    pub async fn digests(&self, owner_uid: Uuid) -> Result<HashMap<Uuid, String>, sqlx::Error> {
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT instance_id, digest FROM engine.persona_story_insights \
             WHERE owner_uid = $1",
        )
        .bind(owner_uid)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter(|(_, digest)| !digest.trim().is_empty())
            .collect())
    }

    /// One keyset page of the story events of the owner's active personas, or
    /// of `only` one of them, newest first.
    pub async fn events_page(
        &self,
        owner_uid: Uuid,
        only: Option<Uuid>,
        limit: i64,
        cursor: Option<(DateTime<Utc>, Uuid)>,
    ) -> Result<Vec<StoryEvent>, sqlx::Error> {
        let (cur_ts, cur_id) = cursor.unzip();
        sqlx::query_as(
            "SELECT e.id, e.instance_id, e.category, e.content, e.story_date, e.created_at \
             FROM engine.persona_instances pi \
             JOIN engine.persona_story_events e ON e.instance_id = pi.id \
             WHERE pi.owner_uid = $1 AND pi.status = 'active' \
               AND ($2::uuid IS NULL OR pi.id = $2) \
               AND ($3::timestamptz IS NULL OR (e.created_at, e.id) < ($3, $4)) \
             ORDER BY e.created_at DESC, e.id DESC LIMIT $5",
        )
        .bind(owner_uid)
        .bind(only)
        .bind(cur_ts)
        .bind(cur_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// Chat-time resident digest; single query that also performs the
    /// enrollment + stories_enabled check. Blank digest ⇒ None.
    pub async fn fetch_story_digest(
        &self,
        owner_uid: Uuid,
        instance_id: Uuid,
    ) -> Result<Option<String>, sqlx::Error> {
        let row: Option<String> = sqlx::query_scalar(
            "SELECT psi.digest FROM engine.persona_story_insights psi \
             JOIN engine.world_enrollments we \
               ON we.owner_uid = psi.owner_uid AND we.stories_enabled \
             WHERE psi.owner_uid = $1 AND psi.instance_id = $2",
        )
        .bind(owner_uid)
        .bind(instance_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.filter(|d| !d.trim().is_empty()))
    }

    /// Cosine top-k story memories for one instance.
    pub async fn search_story_memories(
        &self,
        owner_uid: Uuid,
        instance_id: Uuid,
        query_embedding: &[f32],
        k: i32,
    ) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT content FROM engine.persona_story_memories \
             WHERE owner_uid = $1 AND instance_id = $2 \
             ORDER BY embedding <=> $3::vector \
             LIMIT $4",
        )
        .bind(owner_uid)
        .bind(instance_id)
        .bind(crate::memory::format_vector(query_embedding))
        .bind(k as i64)
        .fetch_all(self.pool)
        .await
    }

    /// Recent-life feed for the WM director: per-instance events since
    /// `since`, capped at `cap_per_instance` newest per instance,
    /// chronological within each instance.
    pub async fn events_since(
        &self,
        owner_uid: Uuid,
        since: DateTime<Utc>,
        cap_per_instance: usize,
    ) -> Result<std::collections::HashMap<Uuid, Vec<(String, String)>>, sqlx::Error> {
        let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
            "SELECT instance_id, category, content FROM engine.persona_story_events \
             WHERE owner_uid = $1 AND created_at > $2 \
             ORDER BY created_at ASC",
        )
        .bind(owner_uid)
        .bind(since)
        .fetch_all(self.pool)
        .await?;
        let mut map: std::collections::HashMap<Uuid, Vec<(String, String)>> =
            std::collections::HashMap::new();
        for (inst, category, content) in rows {
            map.entry(inst).or_default().push((category, content));
        }
        for v in map.values_mut() {
            if v.len() > cap_per_instance {
                let drop = v.len() - cap_per_instance;
                v.drain(..drop);
            }
        }
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_insight_fields_count_and_serde_roundtrip() {
        assert_eq!(STORY_INSIGHT_FIELDS.len(), 25);
        let v = serde_json::json!({
            "occupation": "咖啡店店主",
            "interests": ["手冲咖啡"],
            "age_min": 25, "age_max": 35,
            "user_relationship": "刚确认恋爱关系",
            "totally_unknown_key": "ignored"
        });
        let ins: StoryInsight = serde_json::from_value(v).expect("unknown keys ignored");
        assert_eq!(ins.occupation.as_deref(), Some("咖啡店店主"));
        assert_eq!(ins.interests, vec!["手冲咖啡"]);
        assert_eq!(ins.age_min, Some(25));
        // Serialize side: every field key present for payload rendering.
        let out = serde_json::to_value(&ins).unwrap();
        for f in STORY_INSIGHT_FIELDS {
            assert!(out.get(*f).is_some(), "missing {f} in serialized insight");
        }
    }

    async fn enroll_stories(pool: &PgPool, owner: Uuid) {
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn seed_instance(pool: &PgPool, owner: Uuid, name: &str, status: &str) -> Uuid {
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ($1, 'sp', '{\"backstory\":\"bs\"}'::jsonb) RETURNING id",
        )
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid, status) \
             VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .bind(status)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Stamp chat activity for the (owner, instance) pair so the claim gate opens.
    async fn touch_activity(pool: &PgPool, owner: Uuid, instance: Uuid, ago: &str) {
        sqlx::query(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, last_active_at) \
             VALUES ($1, $2, now() - $3::interval)",
        )
        .bind(owner)
        .bind(instance)
        .bind(ago)
        .execute(pool)
        .await
        .unwrap();
    }

    const EIGHT_H: Duration = Duration::from_secs(8 * 3600);
    const STALE: Duration = Duration::from_secs(1800);
    const WINDOW: Duration = Duration::from_secs(72 * 3600);

    #[sqlx::test(migrations = "./migrations")]
    async fn ensure_insight_rows_honors_flag_and_status(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let stories_owner = Uuid::new_v4();
        enroll_stories(&pool, stories_owner).await;
        let a = seed_instance(&pool, stories_owner, "A", "active").await;
        let _archived = seed_instance(&pool, stories_owner, "Z", "archived").await;
        // Enrolled WITHOUT stories flag ⇒ no rows.
        let plain_owner = Uuid::new_v4();
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(plain_owner)
            .execute(&pool)
            .await
            .unwrap();
        let _plain = seed_instance(&pool, plain_owner, "P", "active").await;

        assert_eq!(repo.ensure_insight_rows().await.unwrap(), 1);
        assert_eq!(repo.ensure_insight_rows().await.unwrap(), 0, "idempotent");
        let ids: Vec<Uuid> =
            sqlx::query_scalar("SELECT instance_id FROM engine.persona_story_insights")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(ids, vec![a]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn stories_backfill_and_persona_skip_byoc_instances(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        let byoc = crate::testutil::seed_byoc_instance(&pool, owner).await;
        let genome_instance = seed_instance(&pool, owner, "Nova", "active").await;

        assert_eq!(repo.ensure_insight_rows().await.unwrap(), 1);
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT instance_id FROM engine.persona_story_insights WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(ids, vec![genome_instance]);
        assert!(repo.instance_persona(byoc).await.unwrap().is_none());
    }

    /// The activity gate of `claim_due` bounds the cost, so every eligible
    /// instance has a row, however many the owner has.
    #[sqlx::test(migrations = "./migrations")]
    async fn story_rows_have_no_rank(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        for i in 0..10 {
            seed_instance(&pool, owner, &format!("P{i}"), "active").await;
        }
        assert_eq!(repo.ensure_insight_rows().await.unwrap(), 10);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_requires_activity_flag_and_status(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        let inst = seed_instance(&pool, owner, "A", "active").await;
        repo.ensure_insight_rows().await.unwrap();

        // No chat activity ⇒ never claimed.
        assert!(repo
            .claim_due(EIGHT_H, STALE, WINDOW, 8)
            .await
            .unwrap()
            .is_empty());

        // Stale activity (beyond 72h window) ⇒ still not claimed.
        touch_activity(&pool, owner, inst, "100 hours").await;
        assert!(repo
            .claim_due(EIGHT_H, STALE, WINDOW, 8)
            .await
            .unwrap()
            .is_empty());

        // Fresh activity ⇒ claimed once; fresh claim blocks re-claim.
        touch_activity(&pool, owner, inst, "1 hour").await;
        let claimed = repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].0, inst);
        assert_eq!(claimed[0].1, owner);
        assert!(repo
            .claim_due(EIGHT_H, STALE, WINDOW, 8)
            .await
            .unwrap()
            .is_empty());
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.3: a story round needs no worldview
    /// row, and a blank one changes nothing.
    #[sqlx::test(migrations = "./migrations")]
    async fn claim_due_claims_an_owner_without_a_worldview(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        // Raw enrollment: `enroll_stories` also writes a worldview.
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        touch_activity(&pool, owner, inst, "1 hour").await;
        repo.ensure_insight_rows().await.unwrap();

        let claimed = repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap();
        assert_eq!(
            claimed.iter().map(|(i, o, _)| (*i, *o)).collect::<Vec<_>>(),
            vec![(inst, owner)],
            "no worldview row ⇒ still claimed"
        );
        let (_, _, token) = claimed[0];
        repo.release_claim(inst, token).await.unwrap();
        end_wait(&pool, inst).await;

        sqlx::query("INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, ' ')")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        let claimed = repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap();
        assert_eq!(
            claimed.iter().map(|(i, o, _)| (*i, *o)).collect::<Vec<_>>(),
            vec![(inst, owner)],
            "blank worldview ⇒ still claimed"
        );
    }

    /// `failed_rounds`, minutes until `retry_after`, and whether the instance
    /// has ever run.
    async fn wait_state(pool: &PgPool, inst: Uuid) -> (i32, Option<i32>, bool) {
        sqlx::query_as(
            "SELECT failed_rounds, \
                    round(extract(epoch FROM retry_after - now()) / 60)::int, \
                    last_run_at IS NOT NULL \
             FROM engine.persona_story_insights WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn end_wait(pool: &PgPool, inst: Uuid) {
        sqlx::query(
            "UPDATE engine.persona_story_insights \
             SET retry_after = now() - interval '1 second' WHERE instance_id = $1",
        )
        .bind(inst)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_failed_story_round_waits_and_a_success_clears_it(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        let inst = seed_instance(&pool, owner, "A", "active").await;
        touch_activity(&pool, owner, inst, "1 hour").await;
        repo.ensure_insight_rows().await.unwrap();
        let claim = || async { repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap() };

        for (n, minutes) in [15, 30, 60, 120, 240, 360, 360].into_iter().enumerate() {
            repo.release_claim(inst, claim().await[0].2).await.unwrap();
            assert_eq!(
                wait_state(&pool, inst).await,
                (n as i32 + 1, Some(minutes), false),
                "a failed first round leaves the next one a first round"
            );
            assert!(claim().await.is_empty());
            end_wait(&pool, inst).await;
        }
        let row = repo.load_insight_row(inst).await.unwrap().expect("row");
        assert!(row.last_run_at.is_none());

        repo.mark_ran(inst, claim().await[0].2).await.unwrap();
        assert_eq!(wait_state(&pool, inst).await, (0, None, true), "mark_ran");

        sqlx::query(
            "UPDATE engine.persona_story_insights \
             SET last_run_at = NULL, failed_rounds = 3 WHERE instance_id = $1",
        )
        .bind(inst)
        .execute(&pool)
        .await
        .unwrap();
        repo.persist_round(
            inst,
            owner,
            &StoryInsight::default(),
            "d",
            &[],
            Utc::now().date_naive(),
            30,
            claim().await[0].2,
        )
        .await
        .unwrap();
        assert_eq!(
            wait_state(&pool, inst).await,
            (0, None, true),
            "persist_round"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn claim_release_and_token_guard(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        let inst = seed_instance(&pool, owner, "A", "active").await;
        touch_activity(&pool, owner, inst, "1 hour").await;
        repo.ensure_insight_rows().await.unwrap();

        let claimed = repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap();
        let (_i, _o, token) = claimed[0];
        repo.release_claim(inst, token).await.unwrap();
        end_wait(&pool, inst).await;
        // NOTE: `claim_due` both reads AND claims (mutates `claimed_at`), so
        // this call is the re-claim itself — its result supplies `token2`
        // below rather than a fresh, separate `claim_due` call (which would
        // find nothing due, since this call already claimed the row).
        let claimed = repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap();
        assert_eq!(claimed.len(), 1, "re-claimable once the wait is over");

        // mark_ran advances last_run_at ⇒ no longer due.
        let (_i, _o, token2) = claimed[0];
        repo.mark_ran(inst, token2).await.unwrap();
        assert!(repo
            .claim_due(EIGHT_H, STALE, WINDOW, 8)
            .await
            .unwrap()
            .is_empty());

        // Stale-token release must not clear a newer claim.
        sqlx::query("UPDATE engine.persona_story_insights SET last_run_at = NULL, claimed_at = now() + interval '1 second' WHERE instance_id = $1")
            .bind(inst)
            .execute(&pool)
            .await
            .unwrap();
        repo.release_claim(inst, token2).await.unwrap();
        let still: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT claimed_at FROM engine.persona_story_insights WHERE instance_id = $1",
        )
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(still.is_some(), "old token must not clear newer claim");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_insight_row_roundtrips_columns(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        let inst = seed_instance(&pool, owner, "A", "active").await;
        repo.ensure_insight_rows().await.unwrap();
        sqlx::query(
            "UPDATE engine.persona_story_insights \
             SET occupation = '咖啡店店主', interests = ARRAY['手冲咖啡'], age_min = 25, \
                 digest = '正在筹备开店', last_run_at = now() \
             WHERE instance_id = $1",
        )
        .bind(inst)
        .execute(&pool)
        .await
        .unwrap();
        let row = repo.load_insight_row(inst).await.unwrap().expect("row");
        assert_eq!(row.insight.occupation.as_deref(), Some("咖啡店店主"));
        assert_eq!(row.insight.interests, vec!["手冲咖啡"]);
        assert_eq!(row.insight.age_min, Some(25));
        assert_eq!(row.digest, "正在筹备开店");
        assert!(row.last_run_at.is_some());
        assert!(repo
            .load_insight_row(Uuid::new_v4())
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn instance_persona_joins_genome(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "Aria", "active").await;
        let p = repo.instance_persona(inst).await.unwrap().expect("persona");
        assert_eq!(p.name, "Aria");
        assert_eq!(p.art_metadata["backstory"], "bs");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recent_events_chronological_and_limited(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        for (i, c) in ["e1", "e2", "e3"].iter().enumerate() {
            sqlx::query(
                "INSERT INTO engine.persona_story_events \
                 (owner_uid, instance_id, category, content, story_date, created_at) \
                 VALUES ($1, $2, 'life', $3, current_date, now() - make_interval(mins => $4))",
            )
            .bind(owner)
            .bind(inst)
            .bind(c)
            .bind((3 - i as i32) * 10)
            .execute(&pool)
            .await
            .unwrap();
        }
        let ev = repo.recent_events(inst, 2).await.unwrap();
        assert_eq!(
            ev.iter().map(|(_, c)| c.as_str()).collect::<Vec<_>>(),
            vec!["e2", "e3"],
            "latest 2, oldest→newest"
        );
        assert_eq!(ev[0].0, "life");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn chat_evidence_windows_pairs_and_scopes(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let other = seed_instance(&pool, owner, "B", "active").await;
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(other)
        .fetch_one(&pool)
        .await
        .unwrap();
        // In-window pair + out-of-window pair + other-instance pair.
        for (s, u, a, ago_days) in [
            (session, "你今天忙吗", "在准备开店的事", 1),
            (session, "老掉牙", "旧回复", 10),
            (other_session, "别的角色", "别的回复", 1),
        ] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() - make_interval(days => $4, mins => 1)), \
                        ($1, 'assistant', $3, now() - make_interval(days => $4))",
            )
            .bind(s)
            .bind(u)
            .bind(a)
            .bind(ago_days)
            .execute(&pool)
            .await
            .unwrap();
        }
        let pairs = repo.chat_evidence(owner, inst, 7, 60).await.unwrap();
        assert_eq!(
            pairs,
            vec![("你今天忙吗".to_string(), "在准备开店的事".to_string())]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn chat_evidence_never_pairs_across_sessions(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s1: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        let s2: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        // Global time order (decreasing "mins ago"): t0 S2-user, t1 S1-user,
        // t2 S2-assistant, t3 S1-assistant. A naive global walk pairs
        // S1-user↔S2-assistant at (t1,t2) — the bug. A session-scoped walk
        // must instead produce S1-user↔S1-assistant and S2-user↔S2-assistant.
        for (session, role, content, mins_ago) in [
            (s2, "user", "S2问题", 40),
            (s1, "user", "S1问题", 30),
            (s2, "assistant", "S2回答", 20),
            (s1, "assistant", "S1回答", 10),
        ] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, $2, $3, now() - make_interval(mins => $4))",
            )
            .bind(session)
            .bind(role)
            .bind(content)
            .bind(mins_ago)
            .execute(&pool)
            .await
            .unwrap();
        }
        let pairs = repo.chat_evidence(owner, inst, 7, 60).await.unwrap();
        assert!(
            pairs.contains(&("S1问题".to_string(), "S1回答".to_string())),
            "same-session S1 pair must survive"
        );
        assert!(
            pairs.contains(&("S2问题".to_string(), "S2回答".to_string())),
            "same-session S2 pair must survive"
        );
        assert!(
            !pairs.iter().any(|(u, a)| u == "S1问题" && a == "S2回答"),
            "must not pair across sessions"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn chat_evidence_leaves_out_a_dates_turns(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let mut sessions = Vec::new();
        for channel in ["text", "activity"] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
                 VALUES ($1, $2, $3) RETURNING id",
            )
            .bind(owner)
            .bind(inst)
            .bind(channel)
            .fetch_one(&pool)
            .await
            .unwrap();
            sessions.push(id);
        }
        for (session, u, a) in [
            (sessions[0], "周末去哪", "想去海边"),
            (sessions[1], "海风好大", "抓紧我"),
        ] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() - interval '2 minutes'), \
                        ($1, 'assistant', $3, now() - interval '1 minute')",
            )
            .bind(session)
            .bind(u)
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();
        }
        let pairs = repo.chat_evidence(owner, inst, 7, 60).await.unwrap();
        assert_eq!(
            pairs,
            vec![("周末去哪".to_string(), "想去海边".to_string())]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn chat_evidence_skips_proactive_rows(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        // A ghosted user row, then an event message she sent on her own: the
        // event must not read as her answer to it. A greeting is no evidence
        // either.
        for (role, content, action, metadata, mins_ago) in [
            ("user", "在吗", None, "{}", 50),
            (
                "assistant",
                "我刚在路上遇到一只猫",
                Some("proactive"),
                r#"{"proactive":"event"}"#,
                40,
            ),
            ("user", "什么猫？", None, "{}", 30),
            ("assistant", "一只橘猫", None, "{}", 20),
            (
                "assistant",
                "今天是你的节日",
                Some("proactive"),
                r#"{"proactive":"holiday"}"#,
                10,
            ),
        ] {
            sqlx::query(
                "INSERT INTO engine.chat_messages \
                     (session_id, role, content, assistant_action_type, metadata, sent_at) \
                 VALUES ($1, $2, $3, $4, $5::jsonb, now() - make_interval(mins => $6))",
            )
            .bind(session)
            .bind(role)
            .bind(content)
            .bind(action)
            .bind(metadata)
            .bind(mins_ago)
            .execute(&pool)
            .await
            .unwrap();
        }
        let pairs = repo.chat_evidence(owner, inst, 7, 60).await.unwrap();
        assert_eq!(
            pairs,
            vec![("什么猫？".to_string(), "一只橘猫".to_string())]
        );
    }

    async fn seed_session(pool: &PgPool, owner: Uuid, inst: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// A proactive assistant row, as an event or an ask is told.
    async fn seed_told(pool: &PgPool, session: Uuid, content: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, assistant_action_type, metadata) \
             VALUES ($1, 'assistant', $2, 'proactive', '{\"proactive\":\"event\"}') \
             RETURNING id",
        )
        .bind(session)
        .bind(content)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[allow(clippy::too_many_arguments)] // one column per argument
    async fn seed_event(
        pool: &PgPool,
        inst: Uuid,
        session: Option<Uuid>,
        key: &str,
        kind: &str,
        started_at: DateTime<Utc>,
        ends_at: DateTime<Utc>,
        message: Option<Uuid>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
                 (instance_id, session_id, event_key, kind, started_at, ends_at, message_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
        )
        .bind(inst)
        .bind(session)
        .bind(key)
        .bind(kind)
        .bind(started_at)
        .bind(ends_at)
        .bind(message)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_window_cap_and_under_way(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let d = chrono::Duration::days;
        let h = chrono::Duration::hours;
        // A long background that started before the window and is still under
        // way, an event wholly before the window, and three ended in it.
        seed_event(
            &pool,
            inst,
            Some(s),
            "k1",
            "long_trip",
            now - d(8),
            now + h(1),
            None,
        )
        .await;
        seed_event(
            &pool,
            inst,
            Some(s),
            "k2",
            "reading",
            now - d(9),
            now - d(9) + h(2),
            None,
        )
        .await;
        for (key, kind, ago) in [
            ("k3", "gaming", 3),
            ("k4", "napping", 2),
            ("k5", "want_quarrel", 1),
        ] {
            seed_event(
                &pool,
                inst,
                Some(s),
                key,
                kind,
                now - d(ago),
                now - d(ago) + h(1),
                None,
            )
            .await;
        }
        let got = repo.life_events(inst, now - d(7), now, 2).await.unwrap();
        let kinds: Vec<_> = got.iter().map(|e| e.event.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec!["want_quarrel", "napping", "long_trip"],
            "the cap keeps the newest; a row under way survives it"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_narration_archive_and_unknown_kinds(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let a = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let h = chrono::Duration::hours;
        let ended = |ago: i64| (now - h(ago), now - h(ago) + h(1));

        let cat = seed_told(&pool, s, "我遇到一只猫").await;
        let (st, en) = ended(10);
        seed_event(
            &pool,
            inst,
            Some(s),
            "k1",
            "animal_encounter",
            st,
            en,
            Some(cat),
        )
        .await;
        let (st, en) = ended(20);
        seed_event(&pool, inst, Some(s), "k2", "napping", st, en, None).await;
        let ex = seed_told(&pool, a, "前任找我了").await;
        let (st, en) = ended(30);
        seed_event(&pool, inst, Some(a), "k3", "ex_message", st, en, Some(ex)).await;
        let gone = seed_told(&pool, s, "烦死了").await;
        let (st, en) = ended(40);
        seed_event(&pool, inst, Some(s), "k4", "irritable", st, en, Some(gone)).await;
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(gone)
            .execute(&pool)
            .await
            .unwrap();
        let (st, en) = ended(50);
        seed_event(&pool, inst, Some(a), "k5", "taking_space", st, en, None).await;
        let (st, en) = ended(60);
        seed_event(&pool, inst, None, "k6", "fell_out", st, en, None).await;
        let (st, en) = ended(70);
        seed_event(&pool, inst, Some(s), "k7", "bogus_kind", st, en, None).await;
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();

        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let told: Vec<_> = got
            .iter()
            .map(|e| (e.event.kind.as_str(), e.told.as_deref()))
            .collect();
        assert_eq!(
            told,
            vec![
                ("animal_encounter", Some("我遇到一只猫")),
                ("napping", None),
                ("ex_message", None),
                ("irritable", None),
            ]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_hide_every_false_alarm_under_way(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let now = Utc::now();
        let m = chrono::Duration::minutes;
        for (i, kind) in EventKind::ALL
            .into_iter()
            .filter(|k| k.is_false_alarm())
            .enumerate()
        {
            // One session each: two incidents never overlap in one life, but
            // the read does not care, and the point is every kind.
            let s = seed_session(&pool, owner, inst).await;
            let key = format!("k{i}");
            seed_event(
                &pool,
                inst,
                Some(s),
                &key,
                kind.as_str(),
                now - m(10),
                now + m(50),
                None,
            )
            .await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        assert!(got.is_empty(), "no false alarm under way reaches the story");
    }

    /// A bath or a shower together is a romantic choice's or action's
    /// outcome: it lives in the conversation only, never in her story (spec
    /// 2026-10-30 §4.7). A sauna together is not romantic and reaches it.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_leave_out_a_bath_together(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let m = chrono::Duration::minutes;
        for (key, kind, from, to) in [
            ("over", "bathing_together", now - m(90), now - m(60)),
            ("now", "bathing_together", now - m(10), now + m(20)),
            ("shower", "showering_together", now - m(150), now - m(120)),
            ("sauna", "sauna_together", now - m(260), now - m(200)),
            ("read", "reading", now - m(200), now - m(100)),
        ] {
            seed_event(&pool, inst, Some(s), key, kind, from, to, None).await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let kinds: Vec<EventKind> = got.iter().map(|e| e.event.kind).collect();
        assert_eq!(kinds, vec![EventKind::Reading, EventKind::SaunaTogether]);
    }

    /// Spec 2026-11-23-twelve-together-actions-and-propose-design.md §4.3:
    /// bed, the toilet and sleeping together stay out of her story; the other
    /// nine together kinds reach it.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_take_nine_of_the_twelve_together_kinds(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let kinds = [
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
        ];
        for (i, k) in kinds.iter().enumerate() {
            let from = now - chrono::Duration::hours(2 * (i as i64 + 1));
            seed_event(
                &pool,
                inst,
                Some(s),
                k.as_str(),
                k.as_str(),
                from,
                from + chrono::Duration::minutes(30),
                None,
            )
            .await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let mut got: Vec<&str> = got.iter().map(|e| e.event.kind.as_str()).collect();
        got.sort_unstable();
        assert_eq!(
            got,
            vec![
                "drinking_together",
                "horse_riding_together",
                "jogging_together",
                "smoking_together",
                "smoking_weed_together",
                "stargazing_together",
                "streaking_together",
                "walking_together",
                "yoga_together",
            ]
        );
    }

    /// Spec 2026-11-24-focused-tone-four-together-actions-and-user-gender-
    /// design.md §6: working out, swimming, cycling and hiking together reach
    /// her story as jogging together does.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_take_working_out_swimming_cycling_and_hiking_together(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let kinds = [
            EventKind::WorkingOutTogether,
            EventKind::SwimmingTogether,
            EventKind::CyclingTogether,
            EventKind::HikingTogether,
        ];
        for (i, k) in kinds.iter().enumerate() {
            let from = now - chrono::Duration::hours(2 * (i as i64 + 1));
            seed_event(
                &pool,
                inst,
                Some(s),
                k.as_str(),
                k.as_str(),
                from,
                from + chrono::Duration::hours(1),
                None,
            )
            .await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let mut got: Vec<&str> = got.iter().map(|e| e.event.kind.as_str()).collect();
        got.sort_unstable();
        assert_eq!(
            got,
            vec![
                "cycling_together",
                "hiking_together",
                "swimming_together",
                "working_out_together",
            ]
        );
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §4: a naked free dive stays in the
    /// conversation as streaking does; the other five reach her story.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_keep_a_free_dive_out_and_take_the_other_five(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let kinds = [
            EventKind::DancingTogether,
            EventKind::AdventuringTogether,
            EventKind::PlayingWithFireTogether,
            EventKind::SingingTogether,
            EventKind::FreeDivingTogether,
            EventKind::CommittingCrimeTogether,
        ];
        for (i, k) in kinds.iter().enumerate() {
            let from = now - chrono::Duration::hours(2 * (i as i64 + 1));
            seed_event(
                &pool,
                inst,
                Some(s),
                k.as_str(),
                k.as_str(),
                from,
                from + chrono::Duration::hours(1),
                None,
            )
            .await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let mut got: Vec<&str> = got.iter().map(|e| e.event.kind.as_str()).collect();
        got.sort_unstable();
        assert_eq!(
            got,
            vec![
                "adventuring_together",
                "committing_crime_together",
                "dancing_together",
                "playing_with_fire_together",
                "singing_together",
            ]
        );
    }

    /// Spec 2026-11-27-together-action-groups-design.md §5.1: every nude kind
    /// stays in the conversation; a general outing reaches her story.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_keep_every_nude_kind_out(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let kinds = [
            EventKind::ShoweringTogether,
            EventKind::BathingTogether,
            EventKind::HavingSexTogether,
            EventKind::FreeDivingTogether,
            EventKind::NakedHorseRidingTogether,
            EventKind::NakedYogaTogether,
            EventKind::NakedHikingTogether,
            EventKind::NakedHotSpringTogether,
            EventKind::FishingTogether,
        ];
        for (i, k) in kinds.iter().enumerate() {
            let from = now - chrono::Duration::hours(2 * (i as i64 + 1));
            seed_event(
                &pool,
                inst,
                Some(s),
                k.as_str(),
                k.as_str(),
                from,
                from + chrono::Duration::hours(1),
                None,
            )
            .await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let got: Vec<&str> = got.iter().map(|e| e.event.kind.as_str()).collect();
        assert_eq!(got, vec!["fishing_together"]);
    }

    /// Spec 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §6:
    /// fishing reaches her story; a naked ride stays in the conversation as
    /// a free dive does.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_take_fishing_and_keep_the_naked_ride_out(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let kinds = [
            EventKind::FishingTogether,
            EventKind::NakedHorseRidingTogether,
        ];
        for (i, k) in kinds.iter().enumerate() {
            let from = now - chrono::Duration::hours(3 * (i as i64 + 1));
            seed_event(
                &pool,
                inst,
                Some(s),
                k.as_str(),
                k.as_str(),
                from,
                from + chrono::Duration::hours(1),
                None,
            )
            .await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let got: Vec<&str> = got.iter().map(|e| e.event.kind.as_str()).collect();
        assert_eq!(got, vec!["fishing_together"]);
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §8.2: what a `custom_together` holds is
    /// unknown, and its `message_id` names the user's message, which the
    /// story would read as her telling.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_keep_custom_together_out(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let user_row: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', '', \
                     '{\"action\":{\"type\":\"custom_together\",\"text\":\"去海边放烟花\"}}') \
             RETURNING id",
        )
        .bind(s)
        .fetch_one(&pool)
        .await
        .unwrap();
        seed_event(
            &pool,
            inst,
            Some(s),
            "custom",
            EventKind::CustomTogether.as_str(),
            now - chrono::Duration::minutes(30),
            now + chrono::Duration::minutes(30),
            Some(user_row),
        )
        .await;
        seed_event(
            &pool,
            inst,
            Some(s),
            "sing",
            EventKind::SingingTogether.as_str(),
            now - chrono::Duration::hours(3),
            now - chrono::Duration::hours(2),
            None,
        )
        .await;
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let kinds: Vec<EventKind> = got.iter().map(|e| e.event.kind).collect();
        assert_eq!(kinds, vec![EventKind::SingingTogether]);
    }

    /// Spec 2026-12-01-ask-wear-design.md §10: a row that points at the
    /// user's message (every kind a user's together action places, a dance or
    /// a swim among them) stays in her story, but that message is not her
    /// telling; a row she told keeps hers.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_do_not_read_a_users_message_as_her_telling(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let kinds = [
            EventKind::SwimmingTogether,
            EventKind::SaunaTogether,
            EventKind::DancingTogether,
            EventKind::WalkingTogether,
            EventKind::Gaming,
        ];
        for (i, k) in kinds.iter().enumerate() {
            // A user's message for the rows a user's action places; the
            // other row is one she told. One message places at most one row.
            let message = if crate::events::points_at_the_user(*k) {
                sqlx::query_scalar(
                    "INSERT INTO engine.chat_messages (session_id, role, content) \
                     VALUES ($1, 'user', '我们一起去吧') RETURNING id",
                )
                .bind(s)
                .fetch_one(&pool)
                .await
                .unwrap()
            } else {
                seed_told(&pool, s, "我遇到一只猫").await
            };
            let from = now - chrono::Duration::hours(2 * (i as i64 + 1));
            seed_event(
                &pool,
                inst,
                Some(s),
                k.as_str(),
                k.as_str(),
                from,
                from + chrono::Duration::hours(1),
                Some(message),
            )
            .await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let got: Vec<(&str, bool, Option<&str>)> = got
            .iter()
            .map(|e| {
                (
                    e.event.kind.as_str(),
                    e.event.message_id.is_some(),
                    e.told.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("swimming_together", true, None),
                ("sauna_together", true, None),
                ("dancing_together", true, None),
                ("walking_together", true, None),
                ("gaming", true, Some("我遇到一只猫")),
            ]
        );
    }

    /// A date is its own sub-session's affair: it never reaches her story,
    /// whether over or under way.
    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_leave_out_a_date(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let m = chrono::Duration::minutes;
        for (key, kind, from, to) in [
            ("over", "on_a_date", now - m(300), now - m(60)),
            ("now", "on_a_date", now - m(10), now + m(50)),
            ("read", "reading", now - m(200), now - m(100)),
        ] {
            seed_event(&pool, inst, Some(s), key, kind, from, to, None).await;
        }
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let kinds: Vec<EventKind> = got.iter().map(|e| e.event.kind).collect();
        assert_eq!(kinds, vec![EventKind::Reading]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn life_events_hide_a_scare_under_way(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let m = chrono::Duration::minutes;
        let h = chrono::Duration::hours;
        seed_event(
            &pool,
            inst,
            Some(s),
            "k1",
            "period_scare",
            now - m(10),
            now + m(50),
            None,
        )
        .await;
        seed_event(
            &pool,
            inst,
            Some(s),
            "k2",
            "pregnancy_scare",
            now - h(3),
            now - h(2),
            None,
        )
        .await;
        let got = repo
            .life_events(inst, now - chrono::Duration::days(7), now, 30)
            .await
            .unwrap();
        let kinds: Vec<_> = got.iter().map(|e| e.event.kind.as_str()).collect();
        assert_eq!(kinds, vec!["pregnancy_scare"]);
    }

    #[allow(clippy::too_many_arguments)] // one column per argument
    async fn seed_choice(
        pool: &PgPool,
        session: Uuid,
        kind: &str,
        status: &str,
        asked_at: DateTime<Utc>,
        message: Option<Uuid>,
        event: Option<Uuid>,
    ) {
        sqlx::query(
            "INSERT INTO engine.life_choices \
                 (session_id, kind, status, tier_gap, asked_at, resolved_at, message_id, event_id) \
             VALUES ($1, $2, $3, CASE WHEN $2 = 'ask_for_space' THEN 2 END, $4, \
                     CASE WHEN $3 = 'pending' THEN NULL ELSE $4 + interval '1 hour' END, $5, $6)",
        )
        .bind(session)
        .bind(kind)
        .bind(status)
        .bind(asked_at)
        .bind(message)
        .bind(event)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn life_choices_scope_window_and_fields(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let other = seed_instance(&pool, owner, "B", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let a = seed_session(&pool, owner, inst).await;
        let x = seed_session(&pool, owner, other).await;
        let now = Utc::now();
        let d = chrono::Duration::days;
        let h = chrono::Duration::hours;

        let ask = seed_told(&pool, s, "我们先分开一阵子好吗").await;
        let sep_start = now - d(1) + h(1);
        let sep = seed_event(
            &pool,
            inst,
            Some(s),
            "k1",
            "taking_space",
            sep_start,
            sep_start + h(12),
            None,
        )
        .await;
        seed_choice(
            &pool,
            s,
            "ask_for_space",
            "accepted",
            now - d(1),
            Some(ask),
            Some(sep),
        )
        .await;
        let gone = seed_told(&pool, s, "我想静一静").await;
        seed_choice(
            &pool,
            s,
            "ask_for_space",
            "declined",
            now - d(2),
            Some(gone),
            None,
        )
        .await;
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(gone)
            .execute(&pool)
            .await
            .unwrap();
        seed_choice(&pool, s, "ask_for_space", "ignored", now - d(8), None, None).await;
        seed_choice(
            &pool,
            s,
            "sleep_together",
            "declined",
            now - d(3),
            None,
            None,
        )
        .await;
        seed_choice(&pool, a, "ask_for_space", "pending", now - h(1), None, None).await;
        seed_choice(&pool, x, "ask_for_space", "pending", now - h(1), None, None).await;
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();

        let got = repo
            .life_choices(owner, inst, now - d(7), 10)
            .await
            .unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].choice.status, "accepted");
        assert_eq!(got[0].asked.as_deref(), Some("我们先分开一阵子好吗"));
        assert_eq!(got[0].separation_hours, Some(12));
        assert_eq!(got[1].choice.status, "declined");
        assert_eq!(got[1].asked, None);
        assert_eq!(got[1].separation_hours, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn life_choices_read_the_status_kinds_and_nothing_else(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        let now = Utc::now();
        let h = chrono::Duration::hours;
        for (kind, ago) in [
            ("ask_for_space", 5),
            ("confess", 4),
            ("partner_up", 3),
            ("propose", 2),
            ("break_up", 1),
            ("sleep_together", 6),
            ("fall_asleep_together", 7),
        ] {
            seed_choice(&pool, s, kind, "declined", now - h(ago), None, None).await;
        }
        let got = repo
            .life_choices(owner, inst, now - chrono::Duration::days(7), 10)
            .await
            .unwrap();
        let kinds: Vec<_> = got.iter().map(|c| c.choice.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec![
                "break_up",
                "propose",
                "partner_up",
                "confess",
                "ask_for_space"
            ]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn affinity_snapshot_reads_status_and_cold_war(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        let s = seed_session(&pool, owner, inst).await;
        sqlx::query(
            "INSERT INTO engine.companion_affinity (session_id, user_id, instance_id) \
             VALUES ($1, $2, $3)",
        )
        .bind(s)
        .bind(owner)
        .bind(inst)
        .execute(&pool)
        .await
        .unwrap();
        let snap = repo
            .affinity_snapshot(owner, inst)
            .await
            .unwrap()
            .expect("snapshot");
        assert_eq!(snap.relationship_status, "none");
        assert!(!snap.cold_war);

        sqlx::query(
            "UPDATE engine.companion_affinity \
                SET relationship_status = 'dating', cold_war_since = now() \
              WHERE session_id = $1",
        )
        .bind(s)
        .execute(&pool)
        .await
        .unwrap();
        let snap = repo
            .affinity_snapshot(owner, inst)
            .await
            .unwrap()
            .expect("snapshot");
        assert_eq!(snap.relationship_status, "dating");
        assert!(snap.cold_war);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn affinity_snapshot_uses_latest_active_session(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        assert!(repo.affinity_snapshot(owner, inst).await.unwrap().is_none());
        // `trust` is the discriminator (it feeds bond) now that the legacy
        // relationship_label column is gone: the newer session's value is the
        // one the snapshot must return.
        for (trust, ago) in [(0.1_f64, "10 days"), (0.8_f64, "1 hour")] {
            let s: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_sessions (user_id, instance_id, last_active_at) \
                 VALUES ($1, $2, now() - $3::interval) RETURNING id",
            )
            .bind(owner)
            .bind(inst)
            .bind(ago)
            .fetch_one(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO engine.companion_affinity \
                 (session_id, user_id, instance_id, trust) VALUES ($1, $2, $3, $4)",
            )
            .bind(s)
            .bind(owner)
            .bind(inst)
            .bind(trust)
            .execute(&pool)
            .await
            .unwrap();
        }
        let snap = repo
            .affinity_snapshot(owner, inst)
            .await
            .unwrap()
            .expect("snapshot");
        assert!(
            (snap.trust - 0.8).abs() < 1e-9,
            "latest-active session wins"
        );
        assert!((snap.bond - 0.4).abs() < 1e-9); // (0.8 + 0) / 2
        assert!(snap.chemistry >= 0.0);
    }

    fn unit_embedding(seed: usize) -> Vec<f32> {
        let mut v = vec![0.0_f32; 512];
        v[seed % 512] = 1.0;
        v
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_writes_events_memories_and_insight(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        let inst = seed_instance(&pool, owner, "A", "active").await;
        touch_activity(&pool, owner, inst, "1 hour").await;
        repo.ensure_insight_rows().await.unwrap();
        let (_i, _o, token) = repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap()[0];
        let today = Utc::now().date_naive();

        // Pre-existing OLD event+memory (41d, retention 30) → both pruned.
        let old_event: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_story_events \
             (owner_uid, instance_id, category, content, story_date) \
             VALUES ($1, $2, 'life', 'ancient', $3) RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .bind(today - chrono::Days::new(41))
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.persona_story_memories \
             (owner_uid, instance_id, event_id, content, embedding, story_date) \
             VALUES ($1, $2, $3, 'ancient', $4::vector, $5)",
        )
        .bind(owner)
        .bind(inst)
        .bind(old_event)
        .bind(crate::memory::format_vector(&unit_embedding(9)))
        .bind(today - chrono::Days::new(41))
        .execute(&pool)
        .await
        .unwrap();

        let insight = StoryInsight {
            occupation: Some("咖啡店店主".into()),
            user_relationship: Some("刚确认恋爱关系".into()),
            ..Default::default()
        };
        let events = vec![StoryEventInsert {
            category: "work".into(),
            content: "试营业当天把咖啡机弄坏了".into(),
            embedding: unit_embedding(7),
        }];
        repo.persist_round(
            inst,
            owner,
            &insight,
            "开店进入倒计时",
            &events,
            today,
            30,
            token,
        )
        .await
        .unwrap();

        let (occ, digest, version, claimed): (Option<String>, String, i32, Option<DateTime<Utc>>) =
            sqlx::query_as(
                "SELECT occupation, digest, insight_version, claimed_at \
                 FROM engine.persona_story_insights WHERE instance_id = $1",
            )
            .bind(inst)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(occ.as_deref(), Some("咖啡店店主"));
        assert_eq!(digest, "开店进入倒计时");
        assert_eq!(version, 2);
        assert!(claimed.is_none());

        let events_left: Vec<String> = sqlx::query_scalar(
            "SELECT content FROM engine.persona_story_events WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            events_left,
            vec!["试营业当天把咖啡机弄坏了"],
            "old pruned, new inserted"
        );

        let (mem_content, linked): (String, Uuid) = sqlx::query_as(
            "SELECT m.content, m.event_id FROM engine.persona_story_memories m \
             WHERE m.owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(mem_content, "试营业当天把咖啡机弄坏了", "1:1 mirror");
        let linked_ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM engine.persona_story_events WHERE id = $1 AND content = $2)",
        )
        .bind(linked)
        .bind("试营业当天把咖啡机弄坏了")
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(linked_ok, "event_id links the mirror row");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persist_round_aborts_when_claim_lost(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        let inst = seed_instance(&pool, owner, "A", "active").await;
        touch_activity(&pool, owner, inst, "1 hour").await;
        repo.ensure_insight_rows().await.unwrap();
        let (_i, _o, token) = repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap()[0];
        sqlx::query(
            "UPDATE engine.persona_story_insights SET claimed_at = now() + interval '1 second' \
             WHERE instance_id = $1",
        )
        .bind(inst)
        .execute(&pool)
        .await
        .unwrap();

        let events = vec![StoryEventInsert {
            category: "life".into(),
            content: "late".into(),
            embedding: unit_embedding(3),
        }];
        let res = repo
            .persist_round(
                inst,
                owner,
                &StoryInsight::default(),
                "d",
                &events,
                Utc::now().date_naive(),
                30,
                token,
            )
            .await;
        assert!(res.is_err(), "stale token must abort");
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.persona_story_events WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "event insert must roll back");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn fetch_story_digest_requires_flag_and_nonblank(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let inst = seed_instance(&pool, owner, "A", "active").await;
        // Enrolled but stories_enabled=false ⇒ None even with a digest present.
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.persona_story_insights (instance_id, owner_uid, digest) \
             VALUES ($1, $2, '近况')",
        )
        .bind(inst)
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert!(repo
            .fetch_story_digest(owner, inst)
            .await
            .unwrap()
            .is_none());
        sqlx::query(
            "UPDATE engine.world_enrollments SET stories_enabled = true WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            repo.fetch_story_digest(owner, inst)
                .await
                .unwrap()
                .as_deref(),
            Some("近况")
        );
        sqlx::query(
            "UPDATE engine.persona_story_insights SET digest = '  ' WHERE instance_id = $1",
        )
        .bind(inst)
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            repo.fetch_story_digest(owner, inst)
                .await
                .unwrap()
                .is_none(),
            "blank ⇒ None"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_story_memories_scopes_and_orders(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        enroll_stories(&pool, owner).await;
        let a = seed_instance(&pool, owner, "A", "active").await;
        let b = seed_instance(&pool, owner, "B", "active").await;
        touch_activity(&pool, owner, a, "1 hour").await;
        touch_activity(&pool, owner, b, "1 hour").await;
        repo.ensure_insight_rows().await.unwrap();
        let claimed = repo.claim_due(EIGHT_H, STALE, WINDOW, 8).await.unwrap();
        for (inst, token) in claimed.iter().map(|(i, _o, t)| (*i, *t)) {
            let (near, far) = if inst == a {
                ("near-a", "far-a")
            } else {
                ("near-b", "far-b")
            };
            let events = vec![
                StoryEventInsert {
                    category: "life".into(),
                    content: near.into(),
                    embedding: unit_embedding(42),
                },
                StoryEventInsert {
                    category: "life".into(),
                    content: far.into(),
                    embedding: unit_embedding(400),
                },
            ];
            repo.persist_round(
                inst,
                owner,
                &StoryInsight::default(),
                "d",
                &events,
                Utc::now().date_naive(),
                30,
                token,
            )
            .await
            .unwrap();
        }
        let hits = repo
            .search_story_memories(owner, a, &unit_embedding(42), 3)
            .await
            .unwrap();
        assert_eq!(hits.len(), 2, "only A's memories");
        assert_eq!(hits[0], "near-a", "cosine order");
        assert!(!hits.contains(&"near-b".to_string()));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn events_since_windows_and_caps_per_instance(pool: PgPool) {
        let repo = StoryRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let a = seed_instance(&pool, owner, "A", "active").await;
        let b = seed_instance(&pool, owner, "B", "active").await;
        for (inst, content, mins_ago) in [
            (a, "a-old", 2000_i32),
            (a, "a-1", 30),
            (a, "a-2", 20),
            (b, "b-1", 10),
        ] {
            sqlx::query(
                "INSERT INTO engine.persona_story_events \
                 (owner_uid, instance_id, category, content, story_date, created_at) \
                 VALUES ($1, $2, 'life', $3, current_date, now() - make_interval(mins => $4))",
            )
            .bind(owner)
            .bind(inst)
            .bind(content)
            .bind(mins_ago)
            .execute(&pool)
            .await
            .unwrap();
        }
        let since = Utc::now() - chrono::Duration::hours(24);
        let map = repo.events_since(owner, since, 1).await.unwrap();
        assert_eq!(
            map[&a].iter().map(|(_, c)| c.as_str()).collect::<Vec<_>>(),
            vec!["a-2"],
            "cap keeps the newest, window drops a-old"
        );
        assert_eq!(map[&b].len(), 1);
    }
}
