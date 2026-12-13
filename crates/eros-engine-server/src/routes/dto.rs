// SPDX-License-Identifier: AGPL-3.0-only
//! Shared response DTOs used by more than one routing subtree.
//!
//! Currently holds:
//!   * `AffinitySnapshot` — point-in-time view of the affinity vector,
//!     returned by `GET /bff/v1/comp/affinity/{sid}`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use eros_engine_core::affinity::{Affinity, LabelTransition, TurnLabelChanges};
use eros_engine_core::relationship::relation_name;
use eros_engine_store::activity::ActivityRecord;
use eros_engine_store::affinity::{EventDeltas, LineDeltas};

/// Point-in-time projection of a session's `Affinity`.
///
/// Serialise this only from an `Affinity` that has had `apply_time_decay()`
/// and `refresh_endpoints()` applied: `warmth` and `patience` are derived as
/// of 4.0 and their stored columns are a write-time cache, so a snapshot taken
/// straight off the row reads systematically warm.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct AffinitySnapshot {
    pub warmth: f64,
    /// −0.62..=1, as the bond line it feeds.
    pub trust: f64,
    /// −0.62..=1, as the bond line it feeds.
    pub intrigue: f64,
    /// −0.35..=1, as the chemistry line it feeds.
    pub intimacy: f64,
    pub patience: f64,
    /// −0.35..=1, as the chemistry line it feeds.
    pub tension: f64,
    pub ghost_streak: i32,
    pub total_ghosts: i32,
    pub updated_at: String,
    /// Friendship line score, −0.62..=1 — the real stored composite, no
    /// display curve (affinity 3.0 dropped the `bar()` projection; nonlinearity
    /// now lives in the write-side tier decay, so the raw value already reads
    /// fast-early/slow-late).
    pub bond: f64,
    /// Romance line score, −0.35..=1 — real stored composite, no display curve.
    pub chemistry: f64,
    /// Friendship tier, −3..=5, never 0: −3, −2, −1 below zero, 1..=5 from
    /// zero up. Returned alongside the key so a client needs neither the
    /// thresholds nor an ordered tier array.
    pub bond_tier: i8,
    /// Romance tier, −2..=5, never 0.
    pub chem_tier: i8,
    /// Friendship tier key (`hatred`/`dislike`/`acquaintance`/`friend`/
    /// `close_friend`/`confidant`/`soulmate`). Tier −1 has no name of its own
    /// and keeps `acquaintance`.
    pub bond_label: String,
    /// Romance tier key (`resentment`/`spark`/`flirtation`/`crush`/`lover`/
    /// `beloved`). Tier −1 keeps `spark`.
    pub chemistry_label: String,
    /// The session's relationship status: `none`, `dating`, `partner`,
    /// `peer`, `fwb`, `situationship`, `engaged` or `ex`.
    pub relationship_status: String,
    /// Whether a cold war is on.
    pub cold_war: bool,
    /// Key of what the two real tiers add up to (`best_buddy`,
    /// `more_than_friends`, `arch_enemies`, ...), or `null` at `(1, 1)`; tier
    /// −1 reads as tier 1. While `relationship_status` is `ex` it is one of
    /// the twelve ex relations instead (`parted_ex`, `lingering_ex`,
    /// `amicable_ex`, ...) and never `null`. The pair's compatibility is not
    /// applied here.
    pub composed_relation: Option<String>,
    /// What she makes of the user as a person, −1..=1. Read-only; moves only on
    /// judged turns.
    pub goodwill: f64,
}

impl From<Affinity> for AffinitySnapshot {
    fn from(a: Affinity) -> Self {
        Self {
            warmth: a.warmth,
            trust: a.trust,
            intrigue: a.intrigue,
            intimacy: a.intimacy,
            patience: a.patience,
            tension: a.tension,
            ghost_streak: a.ghost_streak,
            total_ghosts: a.total_ghosts,
            updated_at: a.updated_at.to_rfc3339(),
            bond: a.bond_score(),
            chemistry: a.chemistry_score(),
            bond_tier: a.bond_tier_signed(),
            chem_tier: a.chem_tier_signed(),
            bond_label: a.bond_label().as_key().to_string(),
            chemistry_label: a.chemistry_label().as_key().to_string(),
            relationship_status: a.relationship.status.as_str().to_string(),
            cold_war: a.relationship.cold_war(),
            composed_relation: relation_name(
                a.relationship.status,
                a.bond_tier_signed(),
                a.chem_tier_signed(),
            )
            .map(|c| c.key.to_string()),
            goodwill: a.goodwill,
        }
    }
}

/// One turn's exact per-turn bond/chemistry line delta, computed at persist time
/// from the floored before/after scores and read from the stored event column.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BondChemistryDeltas {
    pub bond: f64,
    pub chemistry: f64,
}

impl From<LineDeltas> for BondChemistryDeltas {
    fn from(d: LineDeltas) -> Self {
        Self {
            bond: d.bond,
            chemistry: d.chemistry,
        }
    }
}

/// One line's tier transition (serialised keys). Read-side mirror of
/// `eros_engine_core::affinity::LabelTransition`.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct LabelTransitionDto {
    pub from: String,
    pub to: String,
}

/// Per-turn tier transition across the two lines, read from the stored
/// `companion_affinity_events.label_changes` JSONB.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TurnLabelChangesDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bond: Option<LabelTransitionDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chemistry: Option<LabelTransitionDto>,
}

impl From<TurnLabelChanges> for TurnLabelChangesDto {
    fn from(c: TurnLabelChanges) -> Self {
        let dto = |t: LabelTransition| LabelTransitionDto {
            from: t.from,
            to: t.to,
        };
        Self {
            bond: c.bond.map(dto),
            chemistry: c.chemistry.map(dto),
        }
    }
}

/// A date (spec 2026-11-12-activity-sub-session-design.md §4.6, §10): the
/// sub-session it is played in and its span, `null` once its event row is gone.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ActivityView {
    pub id: Uuid,
    pub sub_session_id: Uuid,
    /// `short` (1 hour) | `mid` (4 hours).
    pub duration: String,
    pub place: String,
    pub content: String,
    /// `ongoing` | `ended` | `settled`, as of the response.
    pub status: String,
    pub started_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    /// Each line's delta, once the date is settled and its settlement wrote
    /// an event, as the per-turn delta route reports a turn. Omitted
    /// otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_deltas_computed: Option<BondChemistryDeltas>,
    /// The tiers the date moved; omitted when none moved or before that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_changes: Option<TurnLabelChangesDto>,
}

impl ActivityView {
    pub fn from_record(r: &ActivityRecord, now: DateTime<Utc>) -> Self {
        Self {
            id: r.id,
            sub_session_id: r.sub_session_id,
            duration: r.duration.clone(),
            place: r.place.clone(),
            content: r.content.clone(),
            status: r.status_at(now).as_str().to_string(),
            started_at: r.started_at,
            ends_at: r.ends_at,
            effective_deltas_computed: None,
            label_changes: None,
        }
    }

    /// The view with what the date's settlement event committed, if any.
    pub fn with_deltas(self, deltas: Option<&EventDeltas>) -> Self {
        Self {
            effective_deltas_computed: deltas.map(|d| d.lines.into()),
            label_changes: deltas.and_then(|d| d.label_changes.clone().map(Into::into)),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eros_engine_core::affinity::Affinity;
    use uuid::Uuid;

    fn affinity(warmth: f64, trust: f64, intrigue: f64, intimacy: f64, tension: f64) -> Affinity {
        let now = chrono::Utc::now();
        Affinity {
            id: Uuid::nil(),
            session_id: Uuid::nil(),
            user_id: Uuid::nil(),
            instance_id: Uuid::nil(),
            warmth,
            trust,
            intrigue,
            intimacy,
            patience: 0.5,
            tension,
            warmth_grade: 2,
            patience_grade: 2,
            ghost_streak: 0,
            last_ghost_at: None,
            total_ghosts: 0,
            feeling_clause: None,
            feeling_clause_at: None,
            created_at: now,
            updated_at: now,
            relationship: Default::default(),
            goodwill: 0.0,
        }
    }

    #[test]
    fn snapshot_exposes_raw_line_scores_and_labels() {
        // bond = (0.6+0.6)/2 = 0.6 → tier3 close_friend ; chemistry = 0 → spark
        let snap = AffinitySnapshot::from(affinity(0.0, 0.6, 0.6, 0.0, 0.0));
        assert_eq!(snap.bond_label, "close_friend");
        assert_eq!(snap.chemistry_label, "spark");
        // The real composite, not a projection.
        assert!((snap.bond - 0.6).abs() < 1e-9);
        assert!((snap.chemistry).abs() < 1e-9);
    }

    #[test]
    fn snapshot_tier_number_and_key_agree() {
        // Both are emitted so a client needs no threshold table; they must never
        // disagree — same `tier_index` behind each.
        let snap = AffinitySnapshot::from(affinity(0.0, 0.6, 0.6, 0.0, 0.0));
        assert_eq!(snap.bond_tier, 3);
        assert_eq!(snap.bond_label, "close_friend");
        assert_eq!(snap.chem_tier, 1);
        assert_eq!(snap.chemistry_label, "spark");
    }

    #[test]
    fn snapshot_carries_the_status_cold_war_and_composed_relation() {
        use eros_engine_core::relationship::RelationshipStatus;
        // (3, 2): bond 0.40 -> tier 3, chemistry 0.20 -> tier 2.
        let mut a = affinity(0.0, 0.40, 0.40, 0.20, 0.20);
        a.relationship.status = RelationshipStatus::Peer;
        a.relationship.cold_war_since = Some(chrono::Utc::now());
        let json = serde_json::to_value(AffinitySnapshot::from(a)).unwrap();
        assert_eq!(json["relationship_status"], "peer");
        assert_eq!(json["cold_war"], true);
        assert_eq!(json["composed_relation"], "more_than_friends");
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md §3.1.
    #[test]
    fn snapshot_of_an_ex_carries_the_ex_relation_key() {
        use eros_engine_core::relationship::RelationshipStatus;
        // (3, 2) as stored: the ex table's bond 3..=5 row, chemistry 2–3 column.
        let mut a = affinity(0.0, 0.40, 0.40, 0.20, 0.20);
        a.relationship.status = RelationshipStatus::Ex;
        let json = serde_json::to_value(AffinitySnapshot::from(a)).unwrap();
        assert_eq!(json["relationship_status"], "ex");
        assert_eq!(json["composed_relation"], "tender_ex");
        // The bottom pair has a name while `ex`, and tier −1 reads as tier 1.
        for chem in [0.0, -0.075] {
            let mut a = affinity(0.0, 0.0, 0.0, chem, chem);
            a.relationship.status = RelationshipStatus::Ex;
            let json = serde_json::to_value(AffinitySnapshot::from(a)).unwrap();
            assert_eq!(json["composed_relation"], "parted_ex", "chemistry {chem}");
        }
        // Every other status reads the composed table.
        for status in RelationshipStatus::ALL {
            if status == RelationshipStatus::Ex {
                continue;
            }
            let mut a = affinity(0.0, 0.40, 0.40, 0.20, 0.20);
            a.relationship.status = status;
            let json = serde_json::to_value(AffinitySnapshot::from(a)).unwrap();
            assert_eq!(json["composed_relation"], "more_than_friends", "{status:?}");
        }
    }

    #[test]
    fn snapshot_composed_relation_is_null_at_the_bottom_pair() {
        let json = serde_json::to_value(AffinitySnapshot::from(affinity(0.0, 0.0, 0.0, 0.0, 0.0)))
            .unwrap();
        assert_eq!(json["relationship_status"], "none");
        assert_eq!(json["cold_war"], false);
        assert!(json["composed_relation"].is_null());
        assert!(json.as_object().unwrap().contains_key("composed_relation"));
    }

    #[test]
    fn snapshot_of_fresh_row_is_bottom_tier() {
        let snap = AffinitySnapshot::from(affinity(0.1, 0.0, 0.0, 0.0, 0.0));
        assert_eq!(snap.bond_tier, 1);
        assert_eq!(snap.chem_tier, 1);
        assert_eq!(snap.bond_label, "acquaintance");
        assert_eq!(snap.chemistry_label, "spark");
    }

    #[test]
    fn snapshot_below_zero_serves_signed_tiers_and_new_keys() {
        // bond −0.5 → tier −3 hatred; chemistry −0.3 → tier −2 resentment.
        let json = serde_json::to_value(AffinitySnapshot::from(affinity(
            0.0, -0.5, -0.5, -0.3, -0.3,
        )))
        .unwrap();
        assert_eq!(json["bond_tier"], -3);
        assert_eq!(json["chem_tier"], -2);
        assert_eq!(json["bond_label"], "hatred");
        assert_eq!(json["chemistry_label"], "resentment");
        assert_eq!(json["composed_relation"], "estranged_couple");
        assert!((json["bond"].as_f64().unwrap() + 0.5).abs() < 1e-9);
        // Tier −1 is served as −1 and keeps tier 1's key.
        let snap = AffinitySnapshot::from(affinity(0.0, -0.05, -0.05, 0.0, 0.0));
        assert_eq!(
            (snap.bond_tier, snap.bond_label.as_str()),
            (-1, "acquaintance")
        );
    }
}

/// Frames as an SSE response, the way the chat stream sends them: one
/// `data:` line of JSON per frame, a `ping` comment every 15 seconds.
pub(crate) fn sse_response(
    frames: impl futures_util::Stream<Item = crate::pipeline::stream::ProtocolFrame> + Send + 'static,
) -> axum::response::Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use axum::response::IntoResponse as _;
    use futures_util::StreamExt as _;
    Sse::new(frames.map(|frame| {
        let json =
            serde_json::to_string(&frame).expect("ProtocolFrame serialization is infallible");
        Ok::<_, std::convert::Infallible>(Event::default().data(json))
    }))
    .keep_alive(
        KeepAlive::new()
            .interval(std::time::Duration::from_secs(15))
            .text("ping"),
    )
    .into_response()
}

/// Whether a request asks for the SSE response of a route that can answer
/// either way: `stream: true` in its body, or `text/event-stream` in
/// `Accept`. A range with `q=0` and `*/*` do not ask for it.
pub(crate) fn wants_stream(headers: &axum::http::HeaderMap, body_flag: bool) -> bool {
    body_flag
        || headers
            .get_all(axum::http::header::ACCEPT)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|range| {
                let mut parts = range.split(';').map(str::trim);
                let is_sse = parts
                    .next()
                    .is_some_and(|t| t.eq_ignore_ascii_case("text/event-stream"));
                let refused = parts.any(|p| {
                    p.split_once('=').is_some_and(|(k, v)| {
                        k.trim().eq_ignore_ascii_case("q")
                            && v.trim().parse::<f32>().is_ok_and(|q| q == 0.0)
                    })
                });
                is_sse && !refused
            })
}

#[cfg(test)]
mod stream_negotiation_tests {
    use super::wants_stream;
    use axum::http::{header::ACCEPT, HeaderMap, HeaderValue};

    fn accept(values: &[&'static str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for v in values {
            h.append(ACCEPT, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn wants_stream_reads_body_flag_or_accept() {
        assert!(!wants_stream(&HeaderMap::new(), false));
        assert!(wants_stream(&HeaderMap::new(), true));
        assert!(wants_stream(&accept(&["text/event-stream"]), false));
        assert!(wants_stream(&accept(&["TEXT/Event-Stream"]), false));
        assert!(wants_stream(
            &accept(&["application/json, text/event-stream;q=0.9"]),
            false
        ));
        assert!(wants_stream(
            &accept(&["application/json", "text/event-stream"]),
            false
        ));
        assert!(!wants_stream(&accept(&["text/event-stream;q=0"]), false));
        assert!(!wants_stream(&accept(&["text/event-stream; q=0.0"]), false));
        assert!(!wants_stream(&accept(&["*/*"]), false));
        assert!(!wants_stream(&accept(&["application/json"]), false));
        // The two are OR-ed: a body `false` does not veto the header.
        assert!(wants_stream(&accept(&["text/event-stream"]), false));
    }
}
