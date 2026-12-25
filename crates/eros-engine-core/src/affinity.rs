// SPDX-License-Identifier: AGPL-3.0-only
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::relationship::Relationship;
use crate::types::DateDuration;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Affinity {
    pub id: Uuid,
    pub session_id: Uuid,
    pub user_id: Uuid,
    pub instance_id: Uuid,
    pub warmth: f64,   //  0.0 ..= 1.0 (derived cache, 4.0 — see refresh_endpoints)
    pub trust: f64,    //  BOND_FLOOR ..= 1.0
    pub intrigue: f64, //  BOND_FLOOR ..= 1.0
    pub intimacy: f64, //  CHEM_FLOOR ..= 1.0
    pub patience: f64, //  0.0 ..= 1.0 (derived cache, 4.0)
    pub tension: f64,  //  CHEM_FLOOR ..= 1.0
    /// Judge's last absolute warmth level (1..=3). Authoritative; `warmth` is
    /// a materialized cache of `endpoint_value` over it.
    pub warmth_grade: i16,
    /// Judge's last absolute patience level (1..=3).
    pub patience_grade: i16,
    pub ghost_streak: i32,
    pub last_ghost_at: Option<DateTime<Utc>>,
    pub total_ghosts: i32,
    /// LLM-written [feelings] narrative (spec 2026-09-03). One clause per
    /// session, rewritten by the affinity_summary task on movement turns;
    /// `None` = never summarized ⇒ the prompt block is omitted.
    pub feeling_clause: Option<String>,
    pub feeling_clause_at: Option<DateTime<Utc>>,
    /// The pair's settled status and cold-war flag (affinity 5.0). Independent
    /// of the four axes: they move it only through asks, never by threshold.
    #[serde(default)]
    pub relationship: Relationship,
    /// What she makes of the user as a person, −1..=1 (spec 2026-12-13
    /// §3). Moved only by the judge's levels.
    #[serde(default)]
    pub goodwill: f64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AffinityDeltas {
    pub warmth: f64,
    pub trust: f64,
    pub intrigue: f64,
    pub intimacy: f64,
    pub patience: f64,
    pub tension: f64,
}

/// Multiply each positive delta on the four line axes by `scale`. Negative
/// deltas pass in full; `warmth` / `patience` are derived endpoints and are
/// never scaled.
pub fn scale_positive_line_deltas(d: &mut AffinityDeltas, scale: f64) {
    for axis in [
        &mut d.trust,
        &mut d.intrigue,
        &mut d.intimacy,
        &mut d.tension,
    ] {
        if *axis > 0.0 {
            *axis *= scale;
        }
    }
}

impl Affinity {
    /// Apply committed deltas directly, clamping each axis to its range.
    /// Damping lives in `grade_turn`'s tier decay, so a committed delta means
    /// exactly what it says.
    pub fn apply_deltas(&mut self, d: &AffinityDeltas) {
        self.warmth = clamp(self.warmth + d.warmth, 0.0, 1.0);
        self.trust = clamp(self.trust + d.trust, BOND_FLOOR, 1.0);
        self.intrigue = clamp(self.intrigue + d.intrigue, BOND_FLOOR, 1.0);
        self.intimacy = clamp(self.intimacy + d.intimacy, CHEM_FLOOR, 1.0);
        self.patience = clamp(self.patience + d.patience, 0.0, 1.0);
        self.tension = clamp(self.tension + d.tension, CHEM_FLOOR, 1.0);
        self.updated_at = Utc::now();
    }

    /// Per-day drift on the line axes only (intrigue cools, tension softens).
    /// The old patience up-drift is retired: absence handling for the two
    /// endpoints lives in `refresh_endpoints`' multiplicative decay, which
    /// cools rather than heals — an old friend's resilience comes from
    /// B(bond), not from a drift patch. Cooling stops at `0`; an axis below
    /// zero is left as it is, so absence neither deepens nor heals it.
    pub fn apply_time_decay(&mut self) {
        let days = (Utc::now() - self.updated_at).num_minutes() as f64 / (60.0 * 24.0);
        if days <= 0.0 {
            return;
        }
        let cool = |v: f64, by: f64| if v > 0.0 { (v - by).max(0.0) } else { v };
        self.intrigue = cool(self.intrigue, 0.01 * days);
        self.tension = cool(self.tension, 0.005 * days);
    }

    /// Recompute the two derived endpoints from the authoritative facts
    /// (judge levels + line scores + time since last update). Runs wherever
    /// `apply_time_decay` runs: the row-locked persist and the in-memory
    /// read paths. Line scores no longer contain warmth, so there is no
    /// circularity.
    pub fn refresh_endpoints(&mut self, t: &AffinityTuning) {
        let days = (Utc::now() - self.updated_at).num_minutes() as f64 / (60.0 * 24.0);
        let decay = endpoint_time_decay(days, t.time_decay_rate, t.time_decay_floor);
        self.warmth = endpoint_value(
            self.warmth_grade,
            self.chemistry_score(),
            decay,
            t.floor_ratio,
        );
        self.patience =
            endpoint_value(self.patience_grade, self.bond_score(), decay, t.floor_ratio);
    }

    /// A relationship with no stored row, for read-only callers that must not
    /// create one: the values a fresh `companion_affinity` row takes from its
    /// column defaults (empty lines, level-2 endpoints). Every id is nil, so
    /// the value is never to be persisted.
    pub fn unrecorded() -> Self {
        let now = Utc::now();
        let endpoint = endpoint_value(2, 0.0, 1.0, AffinityTuning::default().floor_ratio);
        Self {
            id: Uuid::nil(),
            session_id: Uuid::nil(),
            user_id: Uuid::nil(),
            instance_id: Uuid::nil(),
            warmth: endpoint,
            trust: 0.0,
            intrigue: 0.0,
            intimacy: 0.0,
            patience: endpoint,
            tension: 0.0,
            warmth_grade: 2,
            patience_grade: 2,
            ghost_streak: 0,
            last_ghost_at: None,
            total_ghosts: 0,
            feeling_clause: None,
            feeling_clause_at: None,
            relationship: Relationship::default(),
            goodwill: 0.0,
            created_at: now,
            updated_at: now,
        }
    }
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

// ─── Bond / Chemistry lines (read-layer folds of the 4 line axes) ───
//
// As of 4.0 the two lines share nothing: bond is friendship (trust + continued
// interest), chemistry is romance (closeness + charge). warmth and patience are
// no longer inputs to either line — they are OUTPUTS, derived from the judge's
// absolute levels amplified by the counterpart line (see endpoint derivation
// below).
//
// Mirrored by the `bond`/`chemistry` GENERATED columns in store migration 0097.
// Keep the formula in sync.

/// Tier upper bounds on a line's score from 0 up. Widening by design: easy
/// early, a grind near the top. Tier 1 = [0, T1), 2 = [T1, T2), 3 = [T2, T3),
/// 4 = [T3, T4), 5 = [T4, 1]. Tunable. The tiers below zero are in
/// [`signed_tier`].
const TIER1_HI: f64 = 0.15;
const TIER2_HI: f64 = 0.35;
const TIER3_HI: f64 = 0.62;
const TIER4_HI: f64 = 0.9;

/// Lower bounds of the tiers under tier 1, mirroring the cuts above it:
/// tier −1 = [NEG1_LO, 0), −2 = [NEG2_LO, NEG1_LO), −3 = [BOND_FLOOR, NEG2_LO)
/// (spec 2026-12-08-affinity-51-design.md §4.1).
const NEG1_LO: f64 = -0.15;
const NEG2_LO: f64 = -0.35;

/// The lowest the bond line and its two axes (trust, intrigue) can go: the
/// floor of tier −3.
pub const BOND_FLOOR: f64 = -0.62;
/// The lowest the chemistry line and its two axes (intimacy, tension) can go:
/// the floor of tier −2, which chemistry closes at.
pub const CHEM_FLOOR: f64 = NEG2_LO;

/// Where an accepted break-up lands both chemistry axes: the middle of
/// tier −1 (spec
/// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
/// §2).
pub const BREAK_UP_CHEMISTRY: f64 = NEG1_LO / 2.0;

/// Floor of the top intimacy rung, on `max(bond_score, chemistry_score)`. Sits
/// *inside* tier 4 rather than on the tier-5 edge, deliberately loose: the rung
/// ladder exists to stop a stranger talking their way into a nude, not to make
/// intimacy expensive, and gating the top rung at the apex (`TIER4_HI`) is a
/// wall rather than a gate. The bottom rung still folds `TIER1_HI`, so only this
/// cut is independent — keep it in `(TIER3_HI, TIER4_HI)` so the rungs stay
/// coarser than the tier ladder they sit on. Tunable.
const INTIMACY_RUNG3_LO: f64 = 0.76;

const _: () = assert!(
    TIER3_HI < INTIMACY_RUNG3_LO && INTIMACY_RUNG3_LO < TIER4_HI,
    "the top intimacy rung must open inside tier 4, not at the apex"
);

/// Patience band cut-points: low = [0, LO), mid = [LO, HI), high = [HI, 1].
/// Separate from the tier ladder above on purpose — `patience` is rule-owned
/// and never folded into either composite, so it carries its own cuts. These
/// mirror the three bands the PDE judge prompt already prescribes; the engine
/// owns them so the judge classifies against a stated band instead of
/// comparing floats itself. Tunable.
const PATIENCE_LO: f64 = 0.35;
const PATIENCE_HI: f64 = 0.65;

// ─── Endpoint derivation (affinity 4.0) ─────────────────────────────
//
// warmth and patience are no longer accumulated state: the judge reports a
// coarse absolute level (1 cold / 2 baseline / 3 warm) and the engine folds it
// into a continuous value using the counterpart LINE score — chemistry warms
// warmth, bond funds patience. Amplification, not correlation.
// Design spec: docs/superpowers/specs/2026-08-16-affinity-40-design.md

/// Boost at a counterpart score of 1.0. With base(3) = 2/3, a full judge level
/// times a full counterpart line lands exactly at 1.0 — a structural
/// commitment, so a code constant rather than a knob (the pivot below is
/// `TIER2_HI` for the same reason: the boost turns positive the moment the
/// counterpart line enters tier 3).
pub const ENDPOINT_BOOST_MAX: f64 = 1.5;

/// The judge's absolute endpoint levels for one turn. `None` = the judge
/// omitted the field or the eval was skipped → hold the stored level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EndpointLevelReads {
    pub warmth: Option<i16>,
    pub patience: Option<i16>,
}

/// base(g) = (g−1)/3 ∈ {0, 1/3, 2/3}; out-of-range stored levels clamp.
fn endpoint_base(level: i16) -> f64 {
    f64::from(level.clamp(1, 3) - 1) / 3.0
}

/// B(x) = 1 + λ·(x − TIER2_HI), λ = (B_MAX − 1)/(1 − TIER2_HI) = 10/13.
/// Below the pivot the endpoint is damped under its base; above it, boosted.
pub fn endpoint_boost(counterpart: f64) -> f64 {
    let slope = (ENDPOINT_BOOST_MAX - 1.0) / (1.0 - TIER2_HI);
    1.0 + slope * (counterpart - TIER2_HI)
}

/// Multiplicative absence decay: 1 − rate·days, floored. Linear like the
/// line-axis drift; the floor keeps long absence from zeroing a relationship.
pub fn endpoint_time_decay(days: f64, rate: f64, floor: f64) -> f64 {
    (1.0 - rate * days.max(0.0)).max(floor)
}

/// One endpoint's real value. The φ·x floor only ever acts on level 1
/// (φ·x ≤ φ < 1/3·B(0) for φ ≤ 0.2): a cold verdict decays to a
/// relationship-scaled ember instead of an absolute zero, and it can never
/// overwrite a non-cold verdict. clamp01 is float insurance, not mechanism.
pub fn endpoint_value(level: i16, counterpart: f64, decay: f64, floor_ratio: f64) -> f64 {
    let boosted = endpoint_base(level) * endpoint_boost(counterpart);
    (boosted.max(floor_ratio * counterpart) * decay).clamp(0.0, 1.0)
}

/// The two relationship lines: Bond = trust + intrigue (friendship), Chemistry
/// = intimacy + tension (romance). Names the line a user action touches (spec
/// 2026-10-05-chat-user-actions-design.md §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AffinityLine {
    Bond,
    Chemistry,
}

impl AffinityLine {
    pub fn as_str(self) -> &'static str {
        match self {
            AffinityLine::Bond => "bond",
            AffinityLine::Chemistry => "chemistry",
        }
    }

    /// The lowest score the line and each of its two axes can take.
    pub fn floor(self) -> f64 {
        match self {
            AffinityLine::Bond => BOND_FLOOR,
            AffinityLine::Chemistry => CHEM_FLOOR,
        }
    }

    /// The line's lowest signed tier: −3 for bond, −2 for chemistry.
    pub fn bottom_tier(self) -> i8 {
        match self {
            AffinityLine::Bond => -3,
            AffinityLine::Chemistry => -2,
        }
    }
}

/// The signed tier of a line score: −3, −2, −1, then 1..=5; never 0. The
/// single authority for the tier ladder: the `bond_tier`/`chem_tier` columns
/// are this function's result projected for SQL consumers, and clients read
/// that rather than re-deriving (spec 2026-08-17-affinity-41-design.md §3.1).
/// One ladder serves both lines; chemistry cannot score below `CHEM_FLOOR`,
/// so it never reads −3.
pub fn signed_tier(score: f64) -> i8 {
    if score >= 0.0 {
        tier_above_zero(score) as i8
    } else if score >= NEG1_LO {
        -1
    } else if score >= NEG2_LO {
        -2
    } else {
        -3
    }
}

/// The tier as the readers that branch on it act on it: 1..=5, every tier
/// below 1 reading as 1 (spec 2026-12-08-affinity-51-design.md §5.6). Gates,
/// wear ladders, tone lines, recall and the grade pipeline's damping all read
/// this; what is stored and served reads [`signed_tier`].
pub fn tier_index(score: f64) -> u8 {
    tier_above_zero(score)
}

/// Tiers 1..=5; a score below zero reads tier 1.
fn tier_above_zero(score: f64) -> u8 {
    if score < TIER1_HI {
        1
    } else if score < TIER2_HI {
        2
    } else if score < TIER3_HI {
        3
    } else if score < TIER4_HI {
        4
    } else {
        5
    }
}

/// Lower and upper bound of each signed tier, index 0 = tier −3 through
/// index 7 = tier 5 ([`tier_slot`]) — the same cuts as [`signed_tier`], with
/// tier 5 closed at 1.0.
const TIER_BOUNDS: [(f64, f64); 8] = [
    (BOND_FLOOR, NEG2_LO),
    (NEG2_LO, NEG1_LO),
    (NEG1_LO, 0.0),
    (0.0, TIER1_HI),
    (TIER1_HI, TIER2_HI),
    (TIER2_HI, TIER3_HI),
    (TIER3_HI, TIER4_HI),
    (TIER4_HI, 1.0),
];

/// `TIER_BOUNDS` index of a signed tier: −3 is 0, −1 is 2, 1 is 3, 5 is 7.
fn tier_slot(tier: i8) -> usize {
    let t = tier.clamp(-3, 5);
    if t < 0 {
        (t + 3) as usize
    } else {
        (t + 2) as usize
    }
}

/// The lowest score of `tier` (1..=5, clamped).
pub fn tier_floor(tier: u8) -> f64 {
    TIER_BOUNDS[tier_slot(tier.clamp(1, 5) as i8)].0
}

/// The middle of a signed tier.
pub fn tier_mid(tier: i8) -> f64 {
    let (lo, hi) = TIER_BOUNDS[tier_slot(tier)];
    (lo + hi) / 2.0
}

/// Keeps a dropped line strictly inside the tier below, clear of float error
/// at its edges: a target exactly on a lower bound can scale back to a hair
/// under it and cost a second tier.
const TIER_DROP_EPS: f64 = 1e-6;

/// The same relative position as `score` holds in `from`'s bounds, inside
/// `to`'s, kept `TIER_DROP_EPS` clear of both of `to`'s edges.
fn same_position(score: f64, from: (f64, f64), to: (f64, f64)) -> f64 {
    let pos = ((score - from.0) / (from.1 - from.0)).clamp(0.0, 1.0);
    (to.0 + pos * (to.1 - to.0)).clamp(to.0 + TIER_DROP_EPS, to.1 - TIER_DROP_EPS)
}

/// Where a refused action leaves `line` scored `score`: one signed tier down
/// (tier 1 to tier −1), at the same relative position inside the tier; the
/// line's bottom tier goes to the line's floor (spec
/// 2026-10-05-chat-user-actions-design.md §6.2,
/// 2026-12-08-affinity-51-design.md §5.2).
pub fn tier_drop_target(line: AffinityLine, score: f64) -> f64 {
    let k = signed_tier(score);
    if k <= line.bottom_tier() {
        return line.floor();
    }
    let i = tier_slot(k);
    same_position(score, TIER_BOUNDS[i], TIER_BOUNDS[i - 1])
}

/// Where a line scored `score` stands after rising one signed tier: the same
/// relative position inside the tier above (tier −1 rises into tier 1). Tier 5
/// has nothing above it and goes to 1.0, so the axis clamp alone bounds it.
/// The mirror of `tier_drop_target`.
pub fn tier_raise_target(score: f64) -> f64 {
    let k = signed_tier(score);
    if k == 5 {
        return 1.0;
    }
    let i = tier_slot(k);
    same_position(score, TIER_BOUNDS[i], TIER_BOUNDS[i + 1])
}

/// Friendship-line tier (pure function of `bond_score`). Serialised snake_case
/// key is the frontend's lookup; Chinese display lives in the frontend.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BondLabel {
    Hatred,
    Dislike,
    Acquaintance,
    Friend,
    CloseFriend,
    Confidant,
    Soulmate,
}

impl BondLabel {
    pub fn as_key(self) -> &'static str {
        match self {
            BondLabel::Hatred => "hatred",
            BondLabel::Dislike => "dislike",
            BondLabel::Acquaintance => "acquaintance",
            BondLabel::Friend => "friend",
            BondLabel::CloseFriend => "close_friend",
            BondLabel::Confidant => "confidant",
            BondLabel::Soulmate => "soulmate",
        }
    }

    /// Chinese display name, as the relationship journal words a tier moment.
    pub fn zh(self) -> &'static str {
        match self {
            BondLabel::Hatred => "恨",
            BondLabel::Dislike => "讨厌",
            BondLabel::Acquaintance => "刚认识",
            BondLabel::Friend => "朋友",
            BondLabel::CloseFriend => "密友",
            BondLabel::Confidant => "知己",
            BondLabel::Soulmate => "灵魂伴侣",
        }
    }

    /// Position on the ladder: −2 (hatred) ..= 4 (soulmate), with
    /// acquaintance at 0.
    pub fn rank(self) -> i8 {
        match self {
            BondLabel::Hatred => -2,
            BondLabel::Dislike => -1,
            BondLabel::Acquaintance => 0,
            BondLabel::Friend => 1,
            BondLabel::CloseFriend => 2,
            BondLabel::Confidant => 3,
            BondLabel::Soulmate => 4,
        }
    }

    /// Name a signed tier ([`signed_tier`]); tier −1 is nameless and reads as
    /// tier 1. Out-of-range clamps rather than panicking: the input can come
    /// from a stored column written by a NEWER engine, one whose ladder has
    /// more rungs than this build knows about.
    pub fn from_tier(tier: i8) -> Self {
        match tier {
            ..=-3 => BondLabel::Hatred,
            -2 => BondLabel::Dislike,
            -1..=1 => BondLabel::Acquaintance,
            2 => BondLabel::Friend,
            3 => BondLabel::CloseFriend,
            4 => BondLabel::Confidant,
            _ => BondLabel::Soulmate,
        }
    }

    /// Name the tier a raw bond score falls in — for callers holding a
    /// score without an `Affinity` (e.g. a projection row).
    pub fn from_score(score: f64) -> Self {
        Self::from_tier(signed_tier(score))
    }
}

/// Romance-line tier (pure function of `chemistry_score`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChemistryLabel {
    Resentment,
    Spark,
    Flirtation,
    Crush,
    Lover,
    Beloved,
}

impl ChemistryLabel {
    pub fn as_key(self) -> &'static str {
        match self {
            ChemistryLabel::Resentment => "resentment",
            ChemistryLabel::Spark => "spark",
            ChemistryLabel::Flirtation => "flirtation",
            ChemistryLabel::Crush => "crush",
            ChemistryLabel::Lover => "lover",
            ChemistryLabel::Beloved => "beloved",
        }
    }

    /// Chinese display name; see [`BondLabel::zh`].
    pub fn zh(self) -> &'static str {
        match self {
            ChemistryLabel::Resentment => "怨",
            ChemistryLabel::Spark => "心动",
            ChemistryLabel::Flirtation => "暧昧",
            ChemistryLabel::Crush => "迷恋",
            ChemistryLabel::Lover => "恋人",
            ChemistryLabel::Beloved => "挚爱",
        }
    }

    /// Position on the ladder: −1 (resentment) ..= 4 (beloved), with spark
    /// at 0.
    pub fn rank(self) -> i8 {
        match self {
            ChemistryLabel::Resentment => -1,
            ChemistryLabel::Spark => 0,
            ChemistryLabel::Flirtation => 1,
            ChemistryLabel::Crush => 2,
            ChemistryLabel::Lover => 3,
            ChemistryLabel::Beloved => 4,
        }
    }

    /// Name a signed tier; see [`BondLabel::from_tier`].
    pub fn from_tier(tier: i8) -> Self {
        match tier {
            ..=-2 => ChemistryLabel::Resentment,
            -1..=1 => ChemistryLabel::Spark,
            2 => ChemistryLabel::Flirtation,
            3 => ChemistryLabel::Crush,
            4 => ChemistryLabel::Lover,
            _ => ChemistryLabel::Beloved,
        }
    }

    /// Name the tier a raw chemistry score falls in.
    pub fn from_score(score: f64) -> Self {
        Self::from_tier(signed_tier(score))
    }
}

/// Patience band for the PDE judge. Three bands, not five: the judge prompt
/// prescribes one interaction register per band (how curt the tone runs,
/// whether irritation shows), and the engine states which band applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatienceBand {
    Low,
    Mid,
    High,
}

/// One line's tier transition this turn, as serialised keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelTransition {
    pub from: String,
    pub to: String,
}

/// Per-turn tier transition across the two lines. Serde skips `None` fields, so
/// a JSON object only carries the line(s) that actually moved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnLabelChanges {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bond: Option<LabelTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chemistry: Option<LabelTransition>,
}

impl TurnLabelChanges {
    pub fn is_empty(&self) -> bool {
        self.bond.is_none() && self.chemistry.is_none()
    }
}

/// Tier transition over a delta-only span (before = post-decay/pre-delta,
/// after = post-delta). `None` when neither line crossed a tier.
pub fn diff_labels(before: &Affinity, after: &Affinity) -> Option<TurnLabelChanges> {
    let bond = (before.bond_label() != after.bond_label()).then(|| LabelTransition {
        from: before.bond_label().as_key().to_string(),
        to: after.bond_label().as_key().to_string(),
    });
    let chemistry =
        (before.chemistry_label() != after.chemistry_label()).then(|| LabelTransition {
            from: before.chemistry_label().as_key().to_string(),
            to: after.chemistry_label().as_key().to_string(),
        });
    let changes = TurnLabelChanges { bond, chemistry };
    (!changes.is_empty()).then_some(changes)
}

impl Affinity {
    /// `BOND_FLOOR..=1` friendship composite. Mirrors the `bond` generated
    /// column in migration 0097.
    pub fn bond_score(&self) -> f64 {
        clamp((self.trust + self.intrigue) / 2.0, BOND_FLOOR, 1.0)
    }

    /// `CHEM_FLOOR..=1` romance composite. Mirrors the `chemistry` generated
    /// column in migration 0097.
    pub fn chemistry_score(&self) -> f64 {
        clamp((self.intimacy + self.tension) / 2.0, CHEM_FLOOR, 1.0)
    }

    /// 1..=5 friendship-line tier as readers act on it ([`tier_index`]).
    pub fn bond_tier(&self) -> u8 {
        tier_index(self.bond_score())
    }

    /// 1..=5 romance-line tier as readers act on it ([`tier_index`]).
    pub fn chem_tier(&self) -> u8 {
        tier_index(self.chemistry_score())
    }

    /// Signed friendship-line tier ([`signed_tier`]). Persisted to
    /// `companion_affinity.bond_tier` so SQL consumers get the engine's own
    /// result instead of re-deriving it.
    pub fn bond_tier_signed(&self) -> i8 {
        signed_tier(self.bond_score())
    }

    /// Signed romance-line tier; persisted to `companion_affinity.chem_tier`.
    pub fn chem_tier_signed(&self) -> i8 {
        signed_tier(self.chemistry_score())
    }

    /// Friendship-line tier label.
    pub fn bond_label(&self) -> BondLabel {
        BondLabel::from_tier(self.bond_tier_signed())
    }

    /// Romance-line tier label.
    pub fn chemistry_label(&self) -> ChemistryLabel {
        ChemistryLabel::from_tier(self.chem_tier_signed())
    }

    /// Set `line`'s two axes from `before` so the line sits one signed tier
    /// below where `before` had it (spec 2026-10-05 §6.2–6.3,
    /// 2026-12-08-affinity-51-design.md §5.2). A drop that stays at or above
    /// zero scales both axes by one factor; one that ends below zero moves
    /// both by one amount, and an axis that would pass the line's floor stops
    /// there with the rest taken off the other. Reads only `before`: whatever
    /// this turn already did to the line is replaced, not stacked.
    ///
    /// `relief` is the share of that drop taken off (spec
    /// 2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md §3):
    /// at `0.0` the line lands one tier down, at `0.5` half way there.
    pub fn drop_line_tier(&mut self, before: &Affinity, line: AffinityLine, relief: f64) {
        let (score, a, b) = match line {
            AffinityLine::Bond => (before.bond_score(), before.trust, before.intrigue),
            AffinityLine::Chemistry => (before.chemistry_score(), before.intimacy, before.tension),
        };
        let full = tier_drop_target(line, score);
        let target = full + relief * (score - full);
        let floor = line.floor();
        let (a, b) = if score > 0.0 && target >= 0.0 {
            let factor = target / score;
            (a * factor, b * factor)
        } else {
            let d = target - score;
            let (mut x, mut y) = (a + d, b + d);
            if x < floor {
                y -= floor - x;
                x = floor;
            }
            if y < floor {
                x -= floor - y;
                y = floor;
            }
            (x, y)
        };
        let (a, b) = (clamp(a, floor, 1.0), clamp(b, floor, 1.0));
        match line {
            AffinityLine::Bond => {
                self.trust = a;
                self.intrigue = b;
            }
            AffinityLine::Chemistry => {
                self.intimacy = a;
                self.tension = b;
            }
        }
    }

    /// What an accepted break-up costs (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §2): a chemistry score at `0` or above lands on [`BREAK_UP_CHEMISTRY`]
    /// with both axes equal, and `true` is returned; a score already below
    /// `0` is left as it is, as a break-up never raises it. Bond and the two
    /// judge levels are not touched.
    pub fn break_up_chemistry(&mut self) -> bool {
        if self.chemistry_score() < 0.0 {
            return false;
        }
        self.intimacy = BREAK_UP_CHEMISTRY;
        self.tension = BREAK_UP_CHEMISTRY;
        true
    }

    /// Hold `line` to a one-tier shift from `before`. When `self` has the line
    /// above `tier_raise_target` or below `tier_drop_target` of its `before`
    /// score, both its axes are pulled back along their own deltas by one ratio
    /// so the line lands on that cap, and the result is `true`; a shift inside
    /// the band changes nothing and is `false` (spec
    /// 2026-11-12-activity-sub-session-design.md §6.3).
    pub fn cap_line_shift(&mut self, before: &Affinity, line: AffinityLine) -> bool {
        let (s0, s1) = match line {
            AffinityLine::Bond => (before.bond_score(), self.bond_score()),
            AffinityLine::Chemistry => (before.chemistry_score(), self.chemistry_score()),
        };
        let (up, down) = (tier_raise_target(s0), tier_drop_target(line, s0));
        let target = if s1 > up {
            up
        } else if s1 < down {
            down
        } else {
            return false;
        };
        // `s1` lies strictly past a cap that sits on the far side of `s0`, so
        // the divisor is never zero.
        let k = (target - s0) / (s1 - s0);
        let floor = line.floor();
        let scale = |from: f64, now: f64| clamp(from + (now - from) * k, floor, 1.0);
        match line {
            AffinityLine::Bond => {
                self.trust = scale(before.trust, self.trust);
                self.intrigue = scale(before.intrigue, self.intrigue);
            }
            AffinityLine::Chemistry => {
                self.intimacy = scale(before.intimacy, self.intimacy);
                self.tension = scale(before.tension, self.tension);
            }
        }
        true
    }

    /// Coarse 1..=3 intimacy rung for the PDE image gate, taken over whichever
    /// line is further along. Rung 1 = both lines still tier 1; rung 3 = at or
    /// above `INTIMACY_RUNG3_LO`; rung 2 = everything between. `max` rather than
    /// a sum so a purely romantic track and a purely companionable one can each
    /// unlock on their own.
    ///
    /// The bottom cut folds `TIER1_HI` and so cannot drift away from the
    /// `Acquaintance` / `Spark` labels the rest of the system shows. The top cut
    /// is deliberately its own constant, set below the tier-5 apex — see
    /// `INTIMACY_RUNG3_LO`.
    pub fn intimacy_rung(&self) -> u8 {
        let s = self.bond_score().max(self.chemistry_score());
        if tier_index(s) == 1 {
            1
        } else if s < INTIMACY_RUNG3_LO {
            2
        } else {
            3
        }
    }

    /// Patience band. Reads the raw axis, not a composite — `patience` is
    /// rule-owned and stays outside both folds.
    pub fn patience_band(&self) -> PatienceBand {
        if self.patience < PATIENCE_LO {
            PatienceBand::Low
        } else if self.patience < PATIENCE_HI {
            PatienceBand::Mid
        } else {
            PatienceBand::High
        }
    }
}

// ─── Affinity write-side pipeline (grades → raw → decay → penalty → gate) ───
//
// The judge reports per-axis *grades* (0..=4 magnitude + direction, folded to a
// signed integer at parse time) for the FOUR line axes; the engine owns every
// number. A grade converts to a raw delta at its line's unit, positive raw is
// damped by the line's tier, every axis pays a cross-line penalty while the
// counterpart line is high, and the resulting real delta passes a threshold
// accumulator before it commits. The two endpoints (warmth/patience) never
// enter this pipeline — they are derived, see `refresh_endpoints`. 3.1's
// scope steering is retired: `AffinityScope` is read-side only again.
// Design specs: docs/superpowers/specs/2026-08-13-affinity-30-grade-pipeline-design.md
//               docs/superpowers/specs/2026-08-14-cross-penalty-by-grade-design.md
//               docs/superpowers/specs/2026-08-16-affinity-40-design.md

/// Tuning knobs for the 4.0 pipeline, env-driven server-side.
#[derive(Debug, Clone, PartialEq)]
pub struct AffinityTuning {
    /// Raw score per grade step on the bond axes (`AFFINITY_GRADE_UNIT_BOND`).
    /// The 2.96× spread between the two units is the judge's measured grading
    /// asymmetry (tension reaches grade ≥2 on ~half of turns, trust is graded
    /// 0 on ~80%), written down where it can be argued with.
    pub grade_unit_bond: f64,
    /// Raw score per grade step on the chemistry axes (`AFFINITY_GRADE_UNIT_CHEM`).
    pub grade_unit_chem: f64,
    /// Extra multiplier on negative raw scores (`AFFINITY_NEG_FACTOR`) —
    /// keeps 2.0's "slow up, fast down" asymmetry.
    pub neg_factor: f64,
    /// Positive-delta damping per tier 1..=5 (`AFFINITY_TIER_DECAY`).
    pub tier_decay: [f64; 5],
    /// Cross-line penalty ceiling as a multiple of the line's unit
    /// (`AFFINITY_CROSS_PENALTY_RATIO`): κ_line = ratio · u_line. Tying κ to
    /// the unit makes the double-high break-even independent of the unit —
    /// per-line units would otherwise silently move the wall.
    pub cross_penalty_ratio: f64,
    /// Counterpart line score where the penalty starts (`AFFINITY_CROSS_PENALTY_START`).
    pub cross_penalty_start: f64,
    /// Commit threshold θ (`AFFINITY_DELTA_THRESHOLD`); 0 commits every turn.
    pub delta_threshold: f64,
    /// Multiplier on the judge's positive raw component for demo sessions
    /// (`AFFINITY_DEMO_BOOST`); rule nudges are unaffected.
    pub demo_boost: f64,
    /// Endpoint floor ratio φ (`AFFINITY_FLOOR_RATIO`): a level-1 verdict
    /// reads φ·counterpart instead of 0. Must stay ≤ 0.24 so the floor can
    /// never touch a level-2 verdict (1/3·B(0) ≈ 0.2436).
    pub floor_ratio: f64,
    /// Endpoint absence decay per day (`AFFINITY_TIME_DECAY_RATE`).
    pub time_decay_rate: f64,
    /// Endpoint absence decay floor (`AFFINITY_TIME_DECAY_FLOOR`).
    pub time_decay_floor: f64,
    /// Weight of one substantive turn of a date's verdict
    /// (`AFFINITY_ACTIVITY_TURN_SHARE`); see `activity_weight`.
    pub activity_turn_share: f64,
    /// Turns that count toward a `short` date (`AFFINITY_ACTIVITY_TURN_CAP_SHORT`).
    pub activity_turn_cap_short: u32,
    /// Turns that count toward a `mid` date (`AFFINITY_ACTIVITY_TURN_CAP_MID`).
    pub activity_turn_cap_mid: u32,
    /// Counted turns in chemistry's window (`AFFINITY_CHEM_WINDOW_TURNS`).
    pub chem_window_turns: u32,
    /// Counted turns in bond's window (`AFFINITY_BOND_WINDOW_TURNS`).
    pub bond_window_turns: u32,
    /// Turns a chemistry close is worth (`AFFINITY_CHEM_WINDOW_WEIGHT`).
    pub chem_window_weight: f64,
    /// Turns a bond close is worth (`AFFINITY_BOND_WINDOW_WEIGHT`).
    pub bond_window_weight: f64,
}

impl AffinityTuning {
    /// How many per-turn verdicts a date's single verdict is worth:
    /// `min(turns, cap) × share`, the cap set by the date's duration.
    pub fn activity_weight(&self, turns: u32, duration: DateDuration) -> f64 {
        let cap = match duration {
            DateDuration::Short => self.activity_turn_cap_short,
            DateDuration::Mid => self.activity_turn_cap_mid,
        };
        f64::from(turns.min(cap)) * self.activity_turn_share
    }
}

impl Default for AffinityTuning {
    fn default() -> Self {
        Self {
            // Derived to reproduce the shipped 3.1 pace (tier 5 in ~99/98
            // turns) after the shared warmth term and the chemistry ladder are
            // both gone; re-derive on a full week of 4.0 data.
            grade_unit_bond: 0.0786,
            grade_unit_chem: 0.0266,
            neg_factor: 1.5,
            tier_decay: [1.0, 0.70, 0.45, 0.25, 0.10],
            // 5/6 = the 3.x κ/u ratio (0.05/0.06) made definitional.
            cross_penalty_ratio: 5.0 / 6.0,
            cross_penalty_start: 0.35,
            delta_threshold: 0.0,
            demo_boost: 1.4,
            floor_ratio: 0.2,
            time_decay_rate: 0.02,
            time_decay_floor: 0.5,
            activity_turn_share: 0.25,
            activity_turn_cap_short: 12,
            activity_turn_cap_mid: 32,
            chem_window_turns: 3,
            bond_window_turns: 5,
            chem_window_weight: 2.0,
            bond_window_weight: 1.0,
        }
    }
}

/// Signed judge grades, one per line axis, −4..=4 (out-of-range input is
/// clamped). 0 = nothing happened, the overwhelmingly common verdict.
/// `warmth` and `patience` are absent by construction: they are absolute
/// levels on the derived channel (`EndpointLevelReads`), not graded deltas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AxisGrades {
    pub trust: i8,
    pub intrigue: i8,
    pub intimacy: i8,
    pub tension: i8,
}

/// Per-axis balance the threshold gate is still holding back. Persisted as
/// JSONB on the affinity row; absent column reads as all-zero. A stale
/// `"warmth"` key from pre-4.0 rows is ignored by serde and drains naturally.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PendingDeltas {
    #[serde(default)]
    pub trust: f64,
    #[serde(default)]
    pub intrigue: f64,
    #[serde(default)]
    pub intimacy: f64,
    #[serde(default)]
    pub tension: f64,
}

impl PendingDeltas {
    pub fn is_zero(&self) -> bool {
        self.trust == 0.0 && self.intrigue == 0.0 && self.intimacy == 0.0 && self.tension == 0.0
    }

    /// Zero `line`'s two axes: a dropped line keeps nothing buffered that
    /// could land on a later turn.
    pub fn clear_line(&mut self, line: AffinityLine) {
        match line {
            AffinityLine::Bond => {
                self.trust = 0.0;
                self.intrigue = 0.0;
            }
            AffinityLine::Chemistry => {
                self.intimacy = 0.0;
                self.tension = 0.0;
            }
        }
    }
}

/// One turn through the 4.0 pipeline.
/// `raw` = grade conversion + rule deltas, pre-decay — what the event row
/// records as `deltas`. `committed` = what actually applies to the axes this
/// turn (zero while the gate holds). `pending` = the gate's new balance.
/// The `warmth`/`patience` fields of `raw` and `committed` are always 0.0:
/// the endpoints left the graded pipeline (see `refresh_endpoints`).
#[derive(Debug, Clone, Default)]
pub struct GradeTurnOutcome {
    pub raw: AffinityDeltas,
    pub committed: AffinityDeltas,
    pub pending: PendingDeltas,
    /// Cross-line penalty *assessed* this turn, per axis.
    ///
    /// Assessed, not applied. It is subtracted inside `ρ` before the threshold
    /// gate, so on a turn the gate buffers, nothing has reached the axis yet —
    /// the amount rides along in `pending` rather than being lost (the gate
    /// re-times commits, it never rescales them), and the caller's axis clamp
    /// can swallow part of a commit besides. The penalty scales with the
    /// applied grade, so it is not derivable from the grades alone and is
    /// recorded rather than reconstructed.
    pub cross_penalty_assessed: CrossPenaltyAssessed,
}

/// Per-axis cross-line penalty assessed in one turn (always ≥ 0).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct CrossPenaltyAssessed {
    pub trust: f64,
    pub intrigue: f64,
    pub intimacy: f64,
    pub tension: f64,
}

impl CrossPenaltyAssessed {
    pub fn is_zero(&self) -> bool {
        self.trust == 0.0 && self.intrigue == 0.0 && self.intimacy == 0.0 && self.tension == 0.0
    }
}

/// Run one judge verdict through conversion, tier decay, cross-line penalty
/// and the threshold gate. Pure: reads the *pre-turn* affinity snapshot (all
/// axes use the same tier lookup, so ordering inside a turn cannot matter)
/// and returns what to apply; the caller owns clamping and persistence.
pub fn grade_turn(
    a: &Affinity,
    grades: &AxisGrades,
    rule: &AffinityDeltas,
    pending: &PendingDeltas,
    boost: f64,
    t: &AffinityTuning,
) -> GradeTurnOutcome {
    grade_scaled(a, grades, rule, pending, boost, t, 1.0)
}

/// A date's one verdict through the same pipeline as a turn, worth `weight`
/// turns (`AffinityTuning::activity_weight`): no rule nudges, and `raw`, the
/// real score and the assessed cross penalty all scale by `weight` before the
/// threshold gate, so `committed` is `grade_turn`'s times `weight` whenever the
/// gate is open. Pure; the caller owns the one-tier cap and persistence.
pub fn grade_weighted(
    a: &Affinity,
    grades: &AxisGrades,
    pending: &PendingDeltas,
    boost: f64,
    t: &AffinityTuning,
    weight: f64,
) -> GradeTurnOutcome {
    grade_scaled(
        a,
        grades,
        &AffinityDeltas::default(),
        pending,
        boost,
        t,
        weight,
    )
}

/// What one line's two axes are graded against, read off the pre-turn
/// affinity.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LineRead {
    /// The line's tier decay, on every positive raw score.
    pub(crate) decay: f64,
    /// The other line's score, which the cross penalty ramps on.
    counterpart: f64,
    /// Raw score per grade step on this line's axes.
    unit: f64,
}

/// The bond and chemistry reads of `a`, in that order. Every axis of a turn
/// reads the same tiers and counterparts.
pub(crate) fn line_reads(a: &Affinity, t: &AffinityTuning) -> (LineRead, LineRead) {
    let bond = a.bond_score();
    let chem = a.chemistry_score();
    let decay = |score: f64| t.tier_decay[tier_index(score) as usize - 1];
    (
        LineRead {
            decay: decay(bond),
            counterpart: chem,
            unit: t.grade_unit_bond,
        },
        LineRead {
            decay: decay(chem),
            counterpart: bond,
            unit: t.grade_unit_chem,
        },
    )
}

impl LineRead {
    /// Grade → raw at the line's unit: positive grades earn unit × boost,
    /// negative grades cost unit × neg_factor.
    pub(crate) fn judge_raw(&self, g: i8, boost: f64, t: &AffinityTuning) -> f64 {
        let g = f64::from(g.clamp(-4, 4));
        if g >= 0.0 {
            g * self.unit * boost
        } else {
            g * self.unit * t.neg_factor
        }
    }

    /// The cross penalty grade `g` assesses on this line.
    pub(crate) fn penalty(&self, g: i8, t: &AffinityTuning) -> f64 {
        // κ_line = ratio · u_line, so the break-even below is unit-independent.
        let kappa = t.cross_penalty_ratio * self.unit;
        let start = t.cross_penalty_start;
        let ramp = ((self.counterpart - start).max(0.0) / (1.0 - start)).powi(2);
        kappa * ramp * f64::from(g.saturating_abs().min(4)) / 4.0
    }

    /// The real score ρ of raw score `r` under the assessed penalty `p`.
    ///
    /// ρ = D·max(r,0) + min(r,0) − P: positive part damped, negative part full
    /// price, and the cross penalty assessed in PROPORTION to the grade
    /// actually applied — P = κ·φ(y)·(|g|/4), κ = ratio·u.
    ///
    /// Ignoring rule nudges, ρ factorises:
    ///     g > 0:  ρ = g·u · (D_k − ratio·φ(y)/4)
    ///     g < 0:  ρ = g·u · (λ⁻ + ratio·φ(y)/4)      (no decay on the negative part)
    /// Neither bracket contains g OR u, so the outcome cannot change sign
    /// between grades at a fixed position, and the break-even position
    /// φ(y*) = 4·D_k/ratio is the SAME for both lines regardless of their
    /// units — see `break_even_position_is_unit_invariant`. The negative
    /// bracket is always positive, so a negative verdict always lowers the
    /// axis.
    ///
    /// It does NOT make every positive verdict a gain: past y* every grade
    /// nets negative, uniformly — see
    /// `tier_five_against_a_high_counterpart_still_loses_at_every_grade`.
    ///
    /// Rule nudges sit outside this: they join `r` before decay but are not
    /// part of `g`, so a large enough opposing nudge can invert the sign. The
    /// only rule deltas reaching a graded axis are intrigue +0.02 and tension
    /// +0.03, both positive and both smaller than what a grade of −1 costs at
    /// the default weights. A window weight set low enough shrinks that cost and
    /// not the nudge, which then outweighs it.
    ///
    /// Magnitude, not sign: a negative grade already moves the axis away from
    /// the double-high position the penalty exists to discourage, so it pays
    /// in proportion too rather than at a flat rate.
    pub(crate) fn real(&self, r: f64, p: f64) -> f64 {
        self.decay * r.max(0.0) + r.min(0.0) - p
    }
}

/// Threshold gate: signed accumulation, everything commits once |acc| ≥ θ.
/// Returns what commits and what stays pending.
pub(crate) fn gate(rho: f64, pend: f64, t: &AffinityTuning) -> (f64, f64) {
    let acc = pend + rho;
    if acc.abs() >= t.delta_threshold {
        (acc, 0.0)
    } else {
        (0.0, acc)
    }
}

/// The pipeline behind `grade_turn` (`weight` 1.0) and `grade_weighted`.
/// `weight` scales each axis's raw score, real score ρ and assessed penalty
/// ahead of the threshold gate; the grades themselves stay in −4..=4.
fn grade_scaled(
    a: &Affinity,
    grades: &AxisGrades,
    rule: &AffinityDeltas,
    pending: &PendingDeltas,
    boost: f64,
    t: &AffinityTuning,
    weight: f64,
) -> GradeTurnOutcome {
    let (bond, chem) = line_reads(a, t);

    // Rule nudges join the raw score pre-decay.
    let axis = |line: &LineRead, g: i8, rule_d: f64, pend: f64| {
        let r = line.judge_raw(g, boost, t) + rule_d;
        let p = line.penalty(g, t);
        let (rho, charged) = (line.real(r, p) * weight, p * weight);
        let (committed, pend) = gate(rho, pend, t);
        (r * weight, committed, pend, charged)
    };

    GradeTurnOutcome::from_axes(
        axis(&bond, grades.trust, rule.trust, pending.trust),
        axis(&bond, grades.intrigue, rule.intrigue, pending.intrigue),
        axis(&chem, grades.intimacy, rule.intimacy, pending.intimacy),
        axis(&chem, grades.tension, rule.tension, pending.tension),
    )
}

/// One axis through a turn: raw, committed, pending, assessed penalty.
pub(crate) type AxisTurn = (f64, f64, f64, f64);

impl GradeTurnOutcome {
    pub(crate) fn from_axes(
        trust: AxisTurn,
        intrigue: AxisTurn,
        intimacy: AxisTurn,
        tension: AxisTurn,
    ) -> Self {
        GradeTurnOutcome {
            raw: AffinityDeltas {
                warmth: 0.0, // endpoints are derived, never graded — see refresh_endpoints
                trust: trust.0,
                intrigue: intrigue.0,
                intimacy: intimacy.0,
                tension: tension.0,
                patience: 0.0,
            },
            committed: AffinityDeltas {
                warmth: 0.0,
                trust: trust.1,
                intrigue: intrigue.1,
                intimacy: intimacy.1,
                tension: tension.1,
                patience: 0.0,
            },
            pending: PendingDeltas {
                trust: trust.2,
                intrigue: intrigue.2,
                intimacy: intimacy.2,
                tension: tension.2,
            },
            cross_penalty_assessed: CrossPenaltyAssessed {
                trust: trust.3,
                intrigue: intrigue.3,
                intimacy: intimacy.3,
                tension: tension.3,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Affinity {
        let now = Utc::now();
        Affinity {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            instance_id: Uuid::new_v4(),
            warmth: 0.3,
            trust: 0.2,
            intrigue: 0.5,
            intimacy: 0.0,
            patience: 0.5,
            tension: 0.1,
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
    fn an_unrecorded_affinity_has_the_default_relationship() {
        assert_eq!(Affinity::unrecorded().relationship, Relationship::default());
    }

    #[test]
    fn an_affinity_json_without_a_relationship_deserializes_to_the_default() {
        let mut json = serde_json::to_value(fresh()).unwrap();
        json.as_object_mut().unwrap().remove("relationship");
        let a: Affinity = serde_json::from_value(json).unwrap();
        assert_eq!(a.relationship, Relationship::default());
    }

    #[test]
    fn apply_deltas_clamps_to_valid_ranges() {
        let mut a = fresh();
        a.apply_deltas(&AffinityDeltas {
            warmth: 5.0, // would push past 1.0
            trust: -2.0, // would push below 0.0
            intrigue: 0.1,
            intimacy: 0.0,
            patience: 0.0,
            tension: 0.0,
        });
        assert_eq!(a.warmth, 1.0, "warmth clamps to 1.0 (max)");
        assert_eq!(a.trust, BOND_FLOOR, "trust clamps to the bond floor (min)");
        assert!((a.intrigue - 0.6).abs() < 1e-9);
    }

    #[test]
    fn warmth_floors_at_zero_like_every_axis() {
        // 4.0: warmth is 0..1 like everything else — no negative band.
        let mut a = fresh();
        a.apply_deltas(&AffinityDeltas {
            warmth: -2.0,
            trust: 0.0,
            intrigue: 0.0,
            intimacy: 0.0,
            patience: 0.0,
            tension: 0.0,
        });
        assert_eq!(a.warmth, 0.0);
    }

    #[test]
    fn apply_deltas_is_direct_no_smoothing() {
        // A committed delta from grade_turn applies verbatim: 0.3 + 0.15 = 0.45.
        let mut a = fresh(); // warmth 0.3
        a.apply_deltas(&AffinityDeltas {
            warmth: 0.15,
            ..Default::default()
        });
        assert!((a.warmth - 0.45).abs() < 1e-9);
    }

    #[test]
    fn time_decay_reduces_intrigue_softens_tension_leaves_the_rest() {
        let mut a = fresh();
        a.intrigue = 0.5;
        a.patience = 0.5;
        a.tension = 0.5;
        a.warmth = 0.7;
        a.trust = 0.6;
        a.intimacy = 0.4;
        a.updated_at = Utc::now() - chrono::Duration::days(10);

        a.apply_time_decay();

        // 10 days * -0.01/day = -0.1
        assert!((a.intrigue - 0.4).abs() < 1e-9);
        // 10 days * -0.005/day = -0.05
        assert!((a.tension - 0.45).abs() < 1e-9);
        // unchanged — the endpoints' absence handling lives in refresh_endpoints
        assert_eq!(a.patience, 0.5);
        assert_eq!(a.warmth, 0.7);
        assert_eq!(a.trust, 0.6);
        assert_eq!(a.intimacy, 0.4);
    }

    #[test]
    fn time_decay_clamps_at_floors() {
        let mut a = fresh();
        a.intrigue = 0.05;
        a.tension = 0.02;
        a.updated_at = Utc::now() - chrono::Duration::days(100);

        a.apply_time_decay();

        assert_eq!(a.intrigue, 0.0);
        assert_eq!(a.tension, 0.0);
    }

    #[test]
    fn tier_index_boundaries() {
        assert_eq!(tier_index(0.0), 1);
        assert_eq!(tier_index(0.149), 1);
        assert_eq!(tier_index(0.15), 2);
        assert_eq!(tier_index(0.349), 2);
        assert_eq!(tier_index(0.35), 3);
        assert_eq!(tier_index(0.619), 3);
        assert_eq!(tier_index(0.62), 4);
        assert_eq!(tier_index(0.899), 4);
        assert_eq!(tier_index(0.9), 5);
        assert_eq!(tier_index(1.0), 5);
    }

    /// Rung 1 stays welded to the bottom tier labels, so it cannot drift away
    /// from what the rest of the system displays. The top rung has a floor of
    /// its own, deliberately inside tier 4 — a tier-4 relationship already
    /// clears it, well short of the apex. (That the two ladders cannot cross is
    /// a compile-time assertion beside the constant. Exact cut values are not
    /// reachable through the `/3` composites in f64, hence values either side
    /// rather than on them.)
    #[test]
    fn intimacy_rung_cuts_against_the_tier_ladder() {
        let mut a = fresh();

        // Both lines at the bottom label → rung 1.
        a.warmth = 0.1;
        a.trust = 0.0;
        a.intrigue = 0.0;
        a.intimacy = 0.0;
        a.tension = 0.0;
        assert_eq!(a.bond_label(), BondLabel::Acquaintance);
        assert_eq!(a.chemistry_label(), ChemistryLabel::Spark);
        assert_eq!(a.intimacy_rung(), 1);

        // Clear of tier 1, short of the top floor → rung 2.
        a.warmth = 0.7;
        a.trust = 0.7;
        a.intrigue = 0.7;
        assert_eq!(a.intimacy_rung(), 2);

        // Past the floor while still tier 4 → rung 3 without reaching the apex.
        a.warmth = 0.8;
        a.trust = 0.8;
        a.intrigue = 0.8;
        assert_eq!(a.bond_label(), BondLabel::Confidant);
        assert_eq!(a.intimacy_rung(), 3);
    }

    /// `max` over the two lines: either track alone can unlock.
    #[test]
    fn intimacy_rung_takes_the_further_line() {
        let mut a = fresh();
        // chemistry = (warmth + intimacy + tension)/3 = 0.95, bond = 0.1
        a.warmth = 0.95;
        a.trust = 0.0;
        a.intrigue = 0.3;
        a.intimacy = 0.95;
        a.tension = 0.95;
        assert!(a.bond_score() < a.chemistry_score());
        assert_eq!(a.intimacy_rung(), 3);
        // Mirror image: bond ahead, chemistry flat.
        a.trust = 0.95;
        a.intrigue = 0.95;
        a.intimacy = 0.0;
        a.tension = 0.0;
        assert!(a.chemistry_score() < a.bond_score());
        assert_eq!(a.intimacy_rung(), 3);
    }

    /// A brand-new session (migration-0029 seed) is rung 1, not an absent value.
    #[test]
    fn intimacy_rung_of_a_seeded_session_is_one() {
        let mut a = fresh();
        a.warmth = 0.1;
        a.trust = 0.0;
        a.intrigue = 0.0;
        a.intimacy = 0.0;
        a.tension = 0.0;
        assert!(a.bond_score().max(a.chemistry_score()) < TIER1_HI);
        assert_eq!(a.intimacy_rung(), 1);
    }

    #[test]
    fn patience_band_boundaries() {
        let mut a = fresh();
        let mut at = |p: f64| {
            a.patience = p;
            a.patience_band()
        };
        assert_eq!(at(0.0), PatienceBand::Low);
        assert_eq!(at(0.349), PatienceBand::Low);
        assert_eq!(at(0.35), PatienceBand::Mid); // low → mid, inclusive
        assert_eq!(at(0.649), PatienceBand::Mid);
        assert_eq!(at(0.65), PatienceBand::High); // mid → high, inclusive
        assert_eq!(at(1.0), PatienceBand::High);
    }

    /// The band reads the raw axis: moving the composites must not move it.
    #[test]
    fn patience_band_is_independent_of_the_composites() {
        let mut a = fresh();
        a.patience = 0.2;
        a.warmth = 1.0;
        a.trust = 1.0;
        a.intrigue = 1.0;
        a.intimacy = 1.0;
        a.tension = 1.0;
        assert_eq!(a.intimacy_rung(), 3);
        assert_eq!(a.patience_band(), PatienceBand::Low);
    }

    #[test]
    fn labels_map_from_scores() {
        let mut a = fresh();
        a.warmth = 0.0;
        a.trust = 0.0;
        a.intrigue = 0.0;
        assert_eq!(a.bond_label(), BondLabel::Acquaintance); // bond 0
        a.trust = 0.6;
        a.intrigue = 0.6; // bond = 0.6 → tier 3
        assert_eq!(a.bond_label(), BondLabel::CloseFriend);
        a.warmth = 0.0;
        a.intimacy = 0.0;
        a.tension = 0.0;
        assert_eq!(a.chemistry_label(), ChemistryLabel::Spark); // chem 0
        a.intimacy = 0.8;
        a.tension = 0.6; // chem = 0.7 → tier 4
        assert_eq!(a.chemistry_label(), ChemistryLabel::Lover);
        // tier 5 apex
        a.warmth = 1.0;
        a.trust = 1.0;
        a.intrigue = 1.0; // bond = 1.0 → tier 5
        assert_eq!(a.bond_label(), BondLabel::Soulmate);
        a.intimacy = 1.0;
        a.tension = 1.0; // chem = 1.0 → tier 5
        assert_eq!(a.chemistry_label(), ChemistryLabel::Beloved);
        assert_eq!(BondLabel::Soulmate.as_key(), "soulmate");
        assert_eq!(ChemistryLabel::Beloved.as_key(), "beloved");
    }

    #[test]
    fn label_rank_follows_tier_and_zh_names_each_rung() {
        for tier in 1..=5i8 {
            assert_eq!(BondLabel::from_tier(tier).rank(), tier - 1);
            assert_eq!(ChemistryLabel::from_tier(tier).rank(), tier - 1);
        }
        let bond: Vec<&str> = (1..=5).map(|t| BondLabel::from_tier(t).zh()).collect();
        assert_eq!(bond, ["刚认识", "朋友", "密友", "知己", "灵魂伴侣"]);
        let chem: Vec<&str> = (1..=5).map(|t| ChemistryLabel::from_tier(t).zh()).collect();
        assert_eq!(chem, ["心动", "暧昧", "迷恋", "恋人", "挚爱"]);
    }

    #[test]
    fn negative_tiers_name_their_labels_and_tier_minus_one_borrows_tier_one() {
        assert_eq!(BondLabel::from_tier(-1), BondLabel::Acquaintance);
        assert_eq!(BondLabel::from_tier(-2), BondLabel::Dislike);
        assert_eq!(BondLabel::from_tier(-3), BondLabel::Hatred);
        assert_eq!(ChemistryLabel::from_tier(-1), ChemistryLabel::Spark);
        assert_eq!(ChemistryLabel::from_tier(-2), ChemistryLabel::Resentment);
        assert_eq!(
            [
                BondLabel::Dislike.as_key(),
                BondLabel::Hatred.as_key(),
                ChemistryLabel::Resentment.as_key()
            ],
            ["dislike", "hatred", "resentment"]
        );
        assert_eq!(
            [
                BondLabel::Dislike.zh(),
                BondLabel::Hatred.zh(),
                ChemistryLabel::Resentment.zh()
            ],
            ["讨厌", "恨", "怨"]
        );
        assert!(BondLabel::Hatred.rank() < BondLabel::Dislike.rank());
        assert!(BondLabel::Dislike.rank() < BondLabel::Acquaintance.rank());
        assert!(ChemistryLabel::Resentment.rank() < ChemistryLabel::Spark.rank());
        assert_eq!(BondLabel::from_score(-0.5), BondLabel::Hatred);
        assert_eq!(ChemistryLabel::from_score(-0.3), ChemistryLabel::Resentment);
        // Out of range clamps to the ends of each ladder.
        assert_eq!(BondLabel::from_tier(-9), BondLabel::Hatred);
        assert_eq!(ChemistryLabel::from_tier(-9), ChemistryLabel::Resentment);
        assert_eq!(ChemistryLabel::from_tier(-3), ChemistryLabel::Resentment);
        assert_eq!(BondLabel::from_tier(9), BondLabel::Soulmate);
    }

    #[test]
    fn a_line_below_zero_names_its_label() {
        let a = line_affinity(-0.5, -0.5, -0.3, -0.3);
        assert_eq!(a.bond_label(), BondLabel::Hatred);
        assert_eq!(a.chemistry_label(), ChemistryLabel::Resentment);
        let a = line_affinity(-0.2, -0.2, -0.05, -0.05);
        assert_eq!(a.bond_label(), BondLabel::Dislike);
        assert_eq!(a.chemistry_label(), ChemistryLabel::Spark);
    }

    #[test]
    fn a_move_between_tier_one_and_minus_one_is_no_label_change() {
        let before = line_affinity(0.05, 0.05, 0.05, 0.05);
        let after = line_affinity(-0.05, -0.05, -0.05, -0.05);
        assert!(diff_labels(&before, &after).is_none());
        let deeper = line_affinity(-0.2, -0.2, -0.05, -0.05);
        let moved = diff_labels(&after, &deeper).expect("bond fell into dislike");
        assert_eq!(moved.bond.unwrap().to, "dislike");
        assert!(moved.chemistry.is_none());
    }

    #[test]
    fn diff_labels_none_when_no_tier_change() {
        let a = fresh();
        let b = a.clone();
        assert!(diff_labels(&a, &b).is_none());
    }

    #[test]
    fn diff_labels_reports_single_line_change() {
        let mut before = fresh();
        before.warmth = 0.0;
        before.trust = 0.0;
        before.intrigue = 0.0;
        before.intimacy = 0.0;
        before.tension = 0.0; // bond + chem both tier 1
        let mut after = before.clone();
        after.trust = 0.6;
        after.intrigue = 0.6; // bond = 0.6 → tier 3 (close_friend)
        let d = diff_labels(&before, &after).unwrap();
        let bond = d.bond.unwrap();
        assert_eq!(bond.from, "acquaintance");
        assert_eq!(bond.to, "close_friend");
        assert!(d.chemistry.is_none());
    }

    // ─── grade pipeline (4.0) ───

    fn zeroed() -> Affinity {
        let mut a = fresh();
        a.warmth = 0.0;
        a.trust = 0.0;
        a.intrigue = 0.0;
        a.intimacy = 0.0;
        a.tension = 0.0;
        a
    }

    fn turn(
        a: &Affinity,
        grades: AxisGrades,
        rule: AffinityDeltas,
        pending: PendingDeltas,
        boost: f64,
        t: &AffinityTuning,
    ) -> GradeTurnOutcome {
        grade_turn(a, &grades, &rule, &pending, boost, t)
    }

    /// Positive raw is damped by the OWN line's tier; a counterpart line inside
    /// the grace zone charges no penalty, past it the quadratic ramp starts.
    #[test]
    fn positive_decays_by_own_tier_and_pays_counterpart_ramp() {
        let t = AffinityTuning::default();
        let mut a = zeroed();
        a.trust = 0.75;
        a.intrigue = 0.75; // bond = 0.75 → tier 4; chemistry = 0 → tier 1
        let o = turn(
            &a,
            AxisGrades {
                trust: 2,
                intimacy: 2,
                ..Default::default()
            },
            AffinityDeltas::default(),
            PendingDeltas::default(),
            1.0,
            &t,
        );
        // trust: own tier 4 → ×0.25 at the bond unit, counterpart chem 0 → no penalty
        assert!((o.committed.trust - 2.0 * t.grade_unit_bond * 0.25).abs() < 1e-9);
        // intimacy: own tier 1 → ×1.0 at the chem unit, counterpart bond 0.75 →
        // κ_chem·((0.40/0.65)²), charged at 2/4 because the judge graded this
        // axis a 2 (proportional to the applied grade, not a flat toll).
        let p = t.cross_penalty_ratio * t.grade_unit_chem * (0.40f64 / 0.65).powi(2) * 2.0 / 4.0;
        assert!((o.committed.intimacy - (2.0 * t.grade_unit_chem - p)).abs() < 1e-9);
        assert!((o.cross_penalty_assessed.intimacy - p).abs() < 1e-9);
        assert_eq!(o.cross_penalty_assessed.trust, 0.0, "counterpart below y₀");
    }

    /// **Changed with proportional charging.** Under the old flat toll this
    /// case asserted a g1 push netting −0.015 against a maxed counterpart while
    /// a g2 netted +0.02 — the sign flipped between grades, which is what made
    /// "the judge said up and the meter went down" possible.
    ///
    /// Charging in proportion makes `ρ = g · (D_k·u − κ·φ(y)/4)`: the bracket no
    /// longer depends on the grade, so **the outcome's sign always matches the
    /// verdict's** at this position. The grade sets the size, not the direction.
    #[test]
    fn penalty_scales_with_the_grade_so_the_outcome_cannot_flip_between_grades() {
        let mut a = zeroed();
        a.intimacy = 1.0;
        a.tension = 1.0; // chemistry = 1.0 — the counterpart; bond = 0 → own tier 1
        let t = AffinityTuning::default();
        let at = |g: i8| {
            turn(
                &a,
                AxisGrades {
                    trust: g,
                    ..Default::default()
                },
                AffinityDeltas::default(),
                PendingDeltas::default(),
                1.0,
                &t,
            )
        };
        // ρ = g·u_bond·(D₁ − ratio·φ(1)/4) = g·u_bond·(1 − 5/24): the bracket
        // has no g in it, so honest effort lands and g2 is exactly double g1.
        let unit_net = t.grade_unit_bond * (1.0 - t.cross_penalty_ratio / 4.0);
        assert!((at(1).committed.trust - unit_net).abs() < 1e-9);
        assert!((at(2).committed.trust - 2.0 * unit_net).abs() < 1e-9);
        assert!((at(4).committed.trust - 4.0 * unit_net).abs() < 1e-9);
        for g in 1..=4 {
            assert!(
                at(g).committed.trust > 0.0,
                "a positive verdict must not lower the score here (g{g})"
            );
        }
    }

    /// The double-high lock survives where it is meant to. At own tier 5 the
    /// bracket `D₅·u − κ·φ(y)/4` is genuinely negative once the counterpart
    /// passes ≈0.800, so every grade nets negative — uniformly, not just the
    /// cheap ones. "You cannot be both" still holds at the apex; it just stopped
    /// firing on ordinary mid-relationship turns.
    #[test]
    fn tier_five_against_a_high_counterpart_still_loses_at_every_grade() {
        let t = AffinityTuning::default();
        let mut a = zeroed();
        a.trust = 1.0;
        a.intrigue = 1.0; // bond = 1.0 — the counterpart
        a.intimacy = 1.0;
        a.tension = 1.0; // chemistry = 1.0 → own tier 5
                         // ρ = g·u_chem·(D₅ − ratio·φ(1)/4) = g·u_chem·(0.10 − 5/24) < 0.
        let unit_net = t.grade_unit_chem * (0.10 - t.cross_penalty_ratio / 4.0);
        assert!(unit_net < 0.0);
        for g in 1..=4 {
            let o = turn(
                &a,
                AxisGrades {
                    intimacy: g,
                    ..Default::default()
                },
                AffinityDeltas::default(),
                PendingDeltas::default(),
                1.0,
                &t,
            );
            assert!(
                (o.committed.intimacy - f64::from(g) * unit_net).abs() < 1e-9,
                "g{g}"
            );
            assert!(o.committed.intimacy < 0.0, "g{g}");
        }
    }

    /// Negative raw is never damped by tier, and the penalty still stacks on
    /// top — now at the grade's share rather than the full toll.
    #[test]
    fn negative_skips_decay_and_pays_extra() {
        let t = AffinityTuning::default();
        let mut a = zeroed();
        a.intimacy = 1.0;
        a.tension = 1.0; // chemistry = 1.0
        a.trust = 0.9;
        a.intrigue = 0.9; // bond = 0.9 → tier 5 (own tier must not soften the loss)
        let o = turn(
            &a,
            AxisGrades {
                trust: -2,
                ..Default::default()
            },
            AffinityDeltas::default(),
            PendingDeltas::default(),
            1.0,
            &t,
        );
        // −2·u_bond·1.5, minus κ_bond·φ(1.0)·2/4 on top — the penalty reads the
        // grade's MAGNITUDE, so a loss is taxed by how big it is.
        let p = t.cross_penalty_ratio * t.grade_unit_bond * 2.0 / 4.0;
        let expect = -2.0 * t.grade_unit_bond * t.neg_factor - p;
        assert!((o.committed.trust - expect).abs() < 1e-9);
        assert!((o.cross_penalty_assessed.trust - p).abs() < 1e-9);
    }

    /// P6: the pipeline charges events, not rent — an all-zero verdict moves
    /// nothing no matter how high the lines sit, and pending survives intact.
    #[test]
    fn zero_verdict_charges_nothing() {
        let mut a = zeroed();
        a.warmth = 1.0;
        a.trust = 1.0;
        a.intrigue = 1.0;
        a.intimacy = 1.0;
        a.tension = 1.0;
        let pending = PendingDeltas {
            trust: 0.02,
            ..Default::default()
        };
        let t = AffinityTuning {
            delta_threshold: 0.5,
            ..Default::default()
        };
        let o = turn(
            &a,
            AxisGrades::default(),
            AffinityDeltas::default(),
            pending,
            1.0,
            &t,
        );
        assert_eq!(o.committed.trust, 0.0);
        assert_eq!(o.committed.warmth, 0.0);
        assert!((o.pending.trust - 0.02).abs() < 1e-9);
    }

    /// Rule nudges ride the same decay but never trigger the penalty (only a
    /// judge-touched axis pays it).
    #[test]
    fn rule_only_delta_decays_but_pays_no_penalty() {
        let mut a = zeroed();
        a.trust = 0.2;
        a.intrigue = 0.3; // bond = 0.25 → own tier 2 (decay 0.70)
        a.intimacy = 1.0;
        a.tension = 1.0; // chem 1.0 — the counterpart, maximally expensive
        let o = turn(
            &a,
            AxisGrades::default(),
            AffinityDeltas {
                intrigue: 0.02,
                ..Default::default()
            },
            PendingDeltas::default(),
            1.0,
            &AffinityTuning::default(),
        );
        assert!((o.committed.intrigue - 0.7 * 0.02).abs() < 1e-9);
    }

    /// The decision-doc threshold example, verbatim: θ=0.5, real scores
    /// 0.1 / 0.2 / 0.3 per turn → committed deltas 0 / 0 / 0.6.
    #[test]
    fn threshold_accumulates_until_it_clears() {
        let a = zeroed(); // trust stays 0 (nothing commits), so tier stays 1 and D=1
        let t = AffinityTuning {
            delta_threshold: 0.5,
            ..Default::default()
        };
        let mut pending = PendingDeltas::default();
        let mut committed = Vec::new();
        for r in [0.1, 0.2, 0.3] {
            let o = turn(
                &a,
                AxisGrades::default(),
                AffinityDeltas {
                    trust: r,
                    ..Default::default()
                },
                pending,
                1.0,
                &t,
            );
            committed.push(o.committed.trust);
            pending = o.pending;
        }
        assert_eq!(committed[0], 0.0);
        assert_eq!(committed[1], 0.0);
        assert!((committed[2] - 0.6).abs() < 1e-9);
        assert!(pending.is_zero());
    }

    /// Signed accumulation: opposite-sign real scores cancel inside the gate,
    /// and a cancelled balance neither commits nor lingers.
    #[test]
    fn threshold_gate_cancels_opposite_signs() {
        let a = zeroed();
        let t = AffinityTuning {
            delta_threshold: 0.5,
            ..Default::default()
        };
        let o = turn(
            &a,
            AxisGrades::default(),
            AffinityDeltas {
                trust: -0.1,
                ..Default::default()
            },
            PendingDeltas {
                trust: 0.1,
                ..Default::default()
            },
            1.0,
            &t,
        );
        assert_eq!(o.committed.trust, 0.0);
        assert_eq!(o.pending.trust, 0.0, "+0.1 pending − 0.1 real cancels out");
    }

    /// Demo boost multiplies positive raw only; losses stay full price.
    #[test]
    fn demo_boost_is_positive_only() {
        let t = AffinityTuning::default();
        let a = zeroed();
        let o = turn(
            &a,
            AxisGrades {
                trust: 1,
                intimacy: -1,
                ..Default::default()
            },
            AffinityDeltas::default(),
            PendingDeltas::default(),
            1.4,
            &t,
        );
        assert!((o.committed.trust - 1.4 * t.grade_unit_bond).abs() < 1e-9);
        assert!((o.committed.intimacy - (-t.grade_unit_chem * t.neg_factor)).abs() < 1e-9);
    }

    /// The endpoints left the pipeline: a rule patience delta (there are none
    /// in production any more) is discarded, and raw/committed report 0.0 on
    /// both endpoint fields — deriving them is `refresh_endpoints`' job.
    #[test]
    fn endpoint_fields_are_inert_in_the_pipeline() {
        let a = zeroed();
        let o = turn(
            &a,
            AxisGrades::default(),
            AffinityDeltas {
                warmth: 0.5,
                patience: -0.02,
                ..Default::default()
            },
            PendingDeltas::default(),
            1.0,
            &AffinityTuning::default(),
        );
        assert_eq!(o.raw.warmth, 0.0);
        assert_eq!(o.committed.warmth, 0.0);
        assert_eq!(o.raw.patience, 0.0);
        assert_eq!(o.committed.patience, 0.0);
    }

    /// Out-of-range grades clamp instead of scaling: the judge cannot mint
    /// more than a ±4 verdict no matter what it emits.
    #[test]
    fn grades_clamp_to_plus_minus_four() {
        let t = AffinityTuning::default();
        let a = zeroed();
        let o = turn(
            &a,
            AxisGrades {
                trust: 9,
                intimacy: -9,
                ..Default::default()
            },
            AffinityDeltas::default(),
            PendingDeltas::default(),
            1.0,
            &t,
        );
        assert!((o.committed.trust - 4.0 * t.grade_unit_bond).abs() < 1e-9);
        assert!((o.committed.intimacy - (-4.0 * t.grade_unit_chem * t.neg_factor)).abs() < 1e-9);
    }

    #[test]
    fn diff_labels_reports_both_lines() {
        let mut before = fresh();
        before.warmth = 0.0;
        before.trust = 0.0;
        before.intrigue = 0.0;
        before.intimacy = 0.0;
        before.tension = 0.0;
        let mut after = before.clone();
        after.trust = 0.6;
        after.intrigue = 0.6; // bond = 0.6 → tier 3 (close_friend)
        after.intimacy = 0.5;
        after.tension = 0.5; // chem = 0.5 → tier 3 (crush)
        let d = diff_labels(&before, &after).unwrap();
        assert_eq!(d.bond.unwrap().to, "close_friend");
        assert_eq!(d.chemistry.unwrap().to, "crush");
    }

    // ─── Endpoint derivation (4.0) ──────────────────────────────────

    #[test]
    fn endpoint_boost_anchors() {
        // B(PIVOT)=1 exactly; B(1)=B_MAX; B(0)=1−0.35·10/13.
        assert!((endpoint_boost(0.35) - 1.0).abs() < 1e-12);
        assert!((endpoint_boost(1.0) - 1.5).abs() < 1e-12);
        assert!((endpoint_boost(0.0) - (1.0 - 0.35 * 10.0 / 13.0)).abs() < 1e-12);
    }

    #[test]
    fn endpoint_value_exact_ceiling_and_ranges() {
        // Level 3 × counterpart 1 × decay 1 = exactly 1.0 (no clamp doing work).
        assert!((endpoint_value(3, 1.0, 1.0, 0.2) - 1.0).abs() < 1e-9);
        // Level ranges at decay=1: L2 ∈ [0.2436, 0.5], L3 ∈ [0.4872, 1.0].
        assert!(
            (endpoint_value(2, 0.0, 1.0, 0.2) - (1.0 / 3.0) * (1.0 - 0.35 * 10.0 / 13.0)).abs()
                < 1e-9
        );
        assert!((endpoint_value(2, 1.0, 1.0, 0.2) - 0.5).abs() < 1e-9);
        assert!(
            (endpoint_value(3, 0.0, 1.0, 0.2) - (2.0 / 3.0) * (1.0 - 0.35 * 10.0 / 13.0)).abs()
                < 1e-9
        );
    }

    #[test]
    fn endpoint_floor_only_acts_on_level_one() {
        // Level 1: value = φ·x (base 0, floor carries it).
        assert!((endpoint_value(1, 0.9, 1.0, 0.2) - 0.18).abs() < 1e-9);
        assert!((endpoint_value(1, 0.0, 1.0, 0.2) - 0.0).abs() < 1e-9);
        // Level 2 at ANY counterpart beats the floor: φ·x ≤ 0.2 < 0.2436 ≤ base·B.
        for x in [0.0, 0.35, 0.7, 1.0] {
            let with_floor = endpoint_value(2, x, 1.0, 0.2);
            let without = endpoint_value(2, x, 1.0, 0.0);
            assert!(
                (with_floor - without).abs() < 1e-12,
                "floor must not touch level 2 at x={x}"
            );
        }
    }

    #[test]
    fn endpoint_level_out_of_range_clamps() {
        // Defensive: a stored 0 or 7 behaves as the nearest valid level.
        assert_eq!(
            endpoint_value(0, 0.5, 1.0, 0.2),
            endpoint_value(1, 0.5, 1.0, 0.2)
        );
        assert_eq!(
            endpoint_value(7, 0.5, 1.0, 0.2),
            endpoint_value(3, 0.5, 1.0, 0.2)
        );
    }

    #[test]
    fn composites_are_two_axis_means() {
        let mut a = fresh();
        a.warmth = 1.0; // must NOT leak into either line any more
        a.trust = 0.4;
        a.intrigue = 0.6;
        a.intimacy = 0.3;
        a.tension = 0.2;
        assert!((a.bond_score() - 0.5).abs() < 1e-9);
        assert!((a.chemistry_score() - 0.25).abs() < 1e-9);
    }

    #[test]
    fn refresh_endpoints_tsundere_quadrant() {
        // Low bond × high chem ⇒ low patience × high warmth, from one verdict pair.
        let t = AffinityTuning::default();
        let mut a = fresh();
        a.trust = 0.1;
        a.intrigue = 0.1; // bond = 0.1
        a.intimacy = 0.9;
        a.tension = 0.9; // chem = 0.9
        a.warmth_grade = 3;
        a.patience_grade = 3;
        a.updated_at = Utc::now(); // decay ≈ 1
        a.refresh_endpoints(&t);
        // warmth = 2/3 · B(0.9) = 2/3 · 1.4231 ≈ 0.949
        assert!((a.warmth - (2.0 / 3.0) * (1.0 + (10.0 / 13.0) * 0.55)).abs() < 1e-6);
        // patience = 2/3 · B(0.1) = 2/3 · 0.8077 ≈ 0.538
        assert!((a.patience - (2.0 / 3.0) * (1.0 - (10.0 / 13.0) * 0.25)).abs() < 1e-6);
        assert!(a.warmth > a.patience, "tsundere: warm but impatient");
    }

    #[test]
    fn time_decay_no_longer_drifts_patience_up() {
        let mut a = fresh();
        a.patience = 0.4;
        a.updated_at = Utc::now() - chrono::Duration::days(10);
        a.apply_time_decay();
        assert!(
            (a.patience - 0.4).abs() < 1e-12,
            "patience drift retired; endpoint decay owns absence now"
        );
    }

    #[test]
    fn per_line_units_and_ratio_kappa() {
        // A +2 trust grade at tier 1, no counterpart pressure, no gate:
        // committed = 2 · u_bond · decay(tier1)=1.0. Same grade on intimacy → 2·u_chem.
        let t = AffinityTuning::default();
        let mut a = fresh();
        a.warmth = 0.0;
        a.trust = 0.0;
        a.intrigue = 0.0;
        a.intimacy = 0.0;
        a.tension = 0.0;
        let g = AxisGrades {
            trust: 2,
            intrigue: 0,
            intimacy: 2,
            tension: 0,
        };
        let out = grade_turn(
            &a,
            &g,
            &AffinityDeltas::default(),
            &PendingDeltas::default(),
            1.0,
            &t,
        );
        assert!((out.committed.trust - 2.0 * t.grade_unit_bond).abs() < 1e-9);
        assert!((out.committed.intimacy - 2.0 * t.grade_unit_chem).abs() < 1e-9);
        assert_eq!(out.committed.warmth, 0.0);
        assert_eq!(out.committed.patience, 0.0);
    }

    #[test]
    fn break_even_position_is_unit_invariant() {
        // κ = ratio·u ⇒ φ(y*) = 4·D_k/ratio — the double-high wall cannot move
        // with the unit. Verify by scanning for the sign flip of a +1 intimacy
        // grade at chem tier 5, under two very different chem units.
        let mut t1 = AffinityTuning::default();
        let mut t2 = AffinityTuning::default();
        t1.grade_unit_chem = 0.0266;
        t2.grade_unit_chem = 0.10;
        let y_star = |t: &AffinityTuning| {
            let mut a = fresh();
            a.warmth = 0.0;
            a.intimacy = 1.0;
            a.tension = 0.9; // own line (chem) tier 5
            (0..=1000).map(|i| f64::from(i) / 1000.0).find(|&y| {
                let mut b = a.clone();
                b.trust = y;
                b.intrigue = y; // counterpart bond = y
                let g = AxisGrades {
                    trust: 0,
                    intrigue: 0,
                    intimacy: 1,
                    tension: 0,
                };
                let out = grade_turn(
                    &b,
                    &g,
                    &AffinityDeltas::default(),
                    &PendingDeltas::default(),
                    1.0,
                    t,
                );
                out.committed.intimacy < 0.0
            })
        };
        let y1 = y_star(&t1);
        assert!(y1.is_some(), "a break-even must exist at tier 5");
        assert_eq!(
            y1,
            y_star(&t2),
            "κ tied to unit ⇒ wall does not move with the unit"
        );
    }

    fn line_affinity(trust: f64, intrigue: f64, intimacy: f64, tension: f64) -> Affinity {
        let now = chrono::Utc::now();
        Affinity {
            id: uuid::Uuid::nil(),
            session_id: uuid::Uuid::nil(),
            user_id: uuid::Uuid::nil(),
            instance_id: uuid::Uuid::nil(),
            warmth: 0.3,
            trust,
            intrigue,
            intimacy,
            patience: 0.3,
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
    fn tier_drop_target_lands_exactly_one_tier_down_at_every_edge() {
        for score in [
            0.15, 0.349999, 0.35, 0.619999, 0.62, 0.899999, 0.9, 0.95, 1.0,
        ] {
            let t = tier_drop_target(AffinityLine::Chemistry, score);
            assert_eq!(
                tier_index(t),
                tier_index(score) - 1,
                "score {score} → target {t}"
            );
        }
    }

    #[test]
    fn tier_drop_target_keeps_the_relative_position() {
        // 0.80 sits at 0.18/0.28 of tier 4; the same fraction of tier 3.
        let expect = 0.35 + (0.18 / 0.28) * 0.27;
        assert!((tier_drop_target(AffinityLine::Chemistry, 0.80) - expect).abs() < 1e-9);
    }

    #[test]
    fn drop_line_tier_scales_both_axes_of_the_line_and_keeps_their_ratio() {
        let before = line_affinity(0.5, 0.4, 0.9, 0.7); // chemistry 0.80, tier 4
        let mut after = before.clone();
        after.drop_line_tier(&before, AffinityLine::Chemistry, 0.0);
        assert!(
            (after.chemistry_score() - tier_drop_target(AffinityLine::Chemistry, 0.80)).abs()
                < 1e-9
        );
        assert!((after.intimacy / after.tension - 0.9 / 0.7).abs() < 1e-9);
        assert_eq!(after.chem_tier(), 3);
        assert_eq!((after.trust, after.intrigue), (0.5, 0.4), "bond untouched");
    }

    /// Spec 2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md §3.3.
    #[test]
    fn drop_line_tier_takes_the_relief_off_the_drop() {
        let before = line_affinity(0.5, 0.4, 0.9, 0.7); // chemistry 0.80, tier 4
        let full = tier_drop_target(AffinityLine::Chemistry, 0.80);
        for (relief, tier) in [(0.0, 3), (0.25, 3), (0.5, 4), (0.3, 3), (0.8, 4)] {
            let mut after = before.clone();
            after.drop_line_tier(&before, AffinityLine::Chemistry, relief);
            let want = full + relief * (0.80 - full);
            assert!((after.chemistry_score() - want).abs() < 1e-9, "{relief}");
            assert_eq!(after.chem_tier(), tier, "{relief}");
            // The ratio of the axes is kept, and the other line is untouched.
            assert!((after.intimacy / after.tension - 0.9 / 0.7).abs() < 1e-9);
            assert_eq!((after.trust, after.intrigue), (0.5, 0.4));
        }
    }

    /// §3: a softened drop that would have crossed zero, and one from the
    /// line's bottom tier.
    #[test]
    fn a_softened_drop_across_zero_and_from_the_bottom_tier() {
        // Tier 1 at 0.10 lands at -0.05 in full; at relief 0.5 it stays above
        // zero, at 0.025, the axes scaled.
        let before = line_affinity(0.5, 0.4, 0.15, 0.05);
        let mut after = before.clone();
        after.drop_line_tier(&before, AffinityLine::Chemistry, 0.5);
        assert!((after.chemistry_score() - 0.025).abs() < 1e-9);
        assert!((after.intimacy / after.tension - 3.0).abs() < 1e-9);
        // The bottom tier goes to the floor in full; softened, half way there.
        let floor = AffinityLine::Chemistry.floor();
        let score = floor + 0.04;
        let before = line_affinity(0.5, 0.4, score, score);
        let mut after = before.clone();
        after.drop_line_tier(&before, AffinityLine::Chemistry, 0.5);
        assert!((after.chemistry_score() - (floor + 0.02)).abs() < 1e-9);
        assert!(after.intimacy >= floor && after.tension >= floor);
    }

    #[test]
    fn drop_line_tier_reads_the_before_snapshot_not_self() {
        let before = line_affinity(0.5, 0.4, 0.9, 0.7);
        let mut after = before.clone();
        // This turn's grades already pushed the line up; the drop replaces it.
        after.intimacy = 1.0;
        after.tension = 1.0;
        after.drop_line_tier(&before, AffinityLine::Chemistry, 0.0);
        assert!(
            (after.chemistry_score() - tier_drop_target(AffinityLine::Chemistry, 0.80)).abs()
                < 1e-9
        );
    }

    #[test]
    fn drop_line_tier_lands_one_tier_down_across_the_range() {
        // Uneven axis splits, every hundredth of the line from tier 2 up.
        let mut s: f64 = 0.16;
        while s <= 1.0 {
            let a: f64 = (s * 1.3).min(1.0);
            let b: f64 = (2.0 * s - a).max(0.0);
            let before = line_affinity(0.0, 0.0, a, b);
            let mut after = before.clone();
            after.drop_line_tier(&before, AffinityLine::Chemistry, 0.0);
            assert_eq!(
                after.chem_tier(),
                before.chem_tier() - 1,
                "line {} → {}",
                before.chemistry_score(),
                after.chemistry_score()
            );
            s += 0.01;
        }
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md §2.
    #[test]
    fn a_break_up_lands_chemistry_in_the_middle_of_tier_minus_one() {
        assert_eq!(BREAK_UP_CHEMISTRY, -0.075);
        // Tiers 5, 3 and 1, uneven splits, and a line at exactly zero.
        for (intimacy, tension) in [(1.0, 0.9), (0.6, 0.3), (0.14, 0.02), (0.1, -0.1)] {
            let before = line_affinity(0.5, 0.3, intimacy, tension);
            let mut after = before.clone();
            assert!(after.break_up_chemistry(), "from {intimacy}, {tension}");
            assert_eq!((after.intimacy, after.tension), (-0.075, -0.075));
            assert_eq!(after.chem_tier_signed(), -1);
            assert_eq!(after.chem_tier(), 1, "tier −1 reads as tier 1");
            assert_eq!((after.trust, after.intrigue), (0.5, 0.3), "bond stays");
            assert_eq!(
                (after.warmth_grade, after.patience_grade),
                (before.warmth_grade, before.patience_grade)
            );
        }
    }

    #[test]
    fn a_break_up_leaves_a_chemistry_score_below_zero_alone() {
        // Tier −1 above and below the landing point, tier −2, the floor.
        for (intimacy, tension) in [(-0.01, -0.03), (-0.2, 0.0), (-0.3, -0.2), (-0.35, -0.35)] {
            let before = line_affinity(0.5, 0.3, intimacy, tension);
            let mut after = before.clone();
            assert!(!after.break_up_chemistry(), "from {intimacy}, {tension}");
            assert_eq!(after, before);
        }
    }

    #[test]
    fn tier_raise_target_mirrors_the_drop() {
        // tier 2 = [0.15, 0.35): 25% in → 25% into tier 3 = [0.35, 0.62)
        assert!((tier_raise_target(0.20) - (0.35 + 0.25 * 0.27)).abs() < 1e-9);
        assert_eq!(tier_index(tier_raise_target(0.0)), 2);
        assert_eq!(tier_raise_target(0.95), 1.0); // tier 5 is bounded by the clamp only
    }

    #[test]
    fn tier_raise_target_lands_exactly_one_tier_up_at_every_edge() {
        for score in [
            0.0, 0.149999, 0.15, 0.349999, 0.35, 0.619999, 0.62, 0.899999,
        ] {
            let t = tier_raise_target(score);
            assert_eq!(
                tier_index(t),
                tier_index(score) + 1,
                "score {score} → target {t}"
            );
        }
    }

    #[test]
    fn cap_line_shift_holds_a_rise_to_one_tier() {
        let before = line_affinity(0.2, 0.2, 0.3, 0.1); // bond 0.20, tier 2
        let mut after = before.clone();
        // trust +0.8, intrigue +0.4: bond 0.80, tier 4.
        after.trust = 1.0;
        after.intrigue = 0.6;
        assert_eq!(after.bond_tier(), 4);

        assert!(after.cap_line_shift(&before, AffinityLine::Bond));

        let target = tier_raise_target(0.20);
        assert!((after.bond_score() - target).abs() < 1e-9);
        assert_eq!(after.bond_tier(), 3);
        // Both axes moved by one ratio of their own deltas: the 2:1 split holds.
        let (dt, di) = (after.trust - 0.2, after.intrigue - 0.2);
        assert!((dt / di - 2.0).abs() < 1e-9, "dt {dt}, di {di}");
        assert!((dt - 0.8 * (target - 0.2) / 0.6).abs() < 1e-9);
        assert_eq!(
            (after.intimacy, after.tension),
            (0.3, 0.1),
            "the other line is not this call's business"
        );
    }

    #[test]
    fn cap_line_shift_holds_a_fall_to_one_tier() {
        let before = line_affinity(0.2, 0.2, 0.0, 0.0); // bond 0.20, tier 2
        let mut after = before.clone();
        after.trust = 0.0;
        after.intrigue = 0.0;

        // Falling to 0.0 is further than one tier: it stops at the drop target.
        assert!(after.cap_line_shift(&before, AffinityLine::Bond));
        assert!((after.bond_score() - tier_drop_target(AffinityLine::Bond, 0.20)).abs() < 1e-9);
        assert_eq!(after.bond_tier(), 1);
        assert!((after.trust - after.intrigue).abs() < 1e-12);
    }

    #[test]
    fn cap_line_shift_leaves_a_shift_inside_the_band_alone() {
        let before = line_affinity(0.2, 0.2, 0.2, 0.2);
        // Up within the tier above, down within the tier below, and no change.
        for (trust, intrigue) in [(0.4, 0.4), (0.1, 0.1), (0.2, 0.2), (0.5, 0.3)] {
            let mut after = before.clone();
            after.trust = trust;
            after.intrigue = intrigue;
            let snapshot = after.clone();
            assert!(
                !after.cap_line_shift(&before, AffinityLine::Bond),
                "bond {} is inside [{}, {}]",
                snapshot.bond_score(),
                tier_drop_target(AffinityLine::Bond, 0.20),
                tier_raise_target(0.20)
            );
            assert_eq!(after, snapshot, "nothing changes");
        }
    }

    #[test]
    fn cap_line_shift_works_the_chemistry_line_and_edge_tiers() {
        // Chemistry, tier 5: bounded by the clamp, never above the raise target.
        let before = line_affinity(0.0, 0.0, 0.92, 0.92);
        let mut after = before.clone();
        after.intimacy = 1.0;
        after.tension = 1.0;
        assert!(!after.cap_line_shift(&before, AffinityLine::Chemistry));
        // A fall from tier 5 stops one tier down.
        after.intimacy = 0.0;
        after.tension = 0.0;
        assert!(after.cap_line_shift(&before, AffinityLine::Chemistry));
        assert_eq!(after.chem_tier(), 4);
        assert!(
            (after.chemistry_score() - tier_drop_target(AffinityLine::Chemistry, 0.92)).abs()
                < 1e-9
        );
        assert_eq!((after.trust, after.intrigue), (0.0, 0.0));
        // A tier-1 line rises into tier 2 and no further.
        let low = line_affinity(0.0, 0.0, 0.05, 0.05);
        let mut up = low.clone();
        up.intimacy = 0.9;
        up.tension = 0.9;
        assert!(up.cap_line_shift(&low, AffinityLine::Chemistry));
        assert_eq!(up.chem_tier(), 2);
    }

    fn line_deltas(d: &AffinityDeltas) -> [f64; 4] {
        [d.trust, d.intrigue, d.intimacy, d.tension]
    }

    fn mixed_grades() -> AxisGrades {
        AxisGrades {
            trust: 2,
            intrigue: -1,
            intimacy: 3,
            tension: -2,
        }
    }

    #[test]
    fn grade_weighted_is_grade_turn_times_weight() {
        // Bond tier 4 against chemistry tier 5: the cross penalty is live.
        let a = line_affinity(0.8, 0.8, 0.95, 0.95);
        let t = AffinityTuning::default();
        let pending = PendingDeltas::default();
        let base = grade_turn(
            &a,
            &mixed_grades(),
            &AffinityDeltas::default(),
            &pending,
            1.0,
            &t,
        );
        let one = grade_weighted(&a, &mixed_grades(), &pending, 1.0, &t, 1.0);
        let three = grade_weighted(&a, &mixed_grades(), &pending, 1.0, &t, 3.0);

        let axes = |o: &GradeTurnOutcome| line_deltas(&o.committed);
        let pens = |o: &GradeTurnOutcome| {
            let p = o.cross_penalty_assessed;
            [p.trust, p.intrigue, p.intimacy, p.tension]
        };
        assert_eq!(axes(&one), axes(&base));
        assert_eq!(pens(&one), pens(&base));
        assert!(axes(&base).iter().all(|c| *c != 0.0), "{:?}", axes(&base));
        assert!(pens(&base).iter().any(|p| *p > 0.0), "penalty is live");
        for i in 0..4 {
            assert!((axes(&three)[i] - 3.0 * axes(&base)[i]).abs() < 1e-12);
            assert!((pens(&three)[i] - 3.0 * pens(&base)[i]).abs() < 1e-12);
        }
        assert_eq!(line_deltas(&one.raw), line_deltas(&base.raw));
        for i in 0..4 {
            let (r1, r3) = (line_deltas(&base.raw)[i], line_deltas(&three.raw)[i]);
            assert!((r3 - 3.0 * r1).abs() < 1e-12, "raw is the weighted raw");
        }
    }

    #[test]
    fn grade_weighted_scales_before_the_threshold_gate() {
        let a = zeroed();
        let t = AffinityTuning {
            delta_threshold: 0.1,
            ..Default::default()
        };
        let grades = AxisGrades {
            trust: 1,
            ..Default::default()
        };
        let pending = PendingDeltas::default();
        // One grade step is 0.0786: under the gate on a turn, over it at ×3.
        let held = grade_weighted(&a, &grades, &pending, 1.0, &t, 1.0);
        assert_eq!(held.committed.trust, 0.0);
        assert!(held.pending.trust > 0.0);
        let through = grade_weighted(&a, &grades, &pending, 1.0, &t, 3.0);
        assert!((through.committed.trust - 3.0 * 0.0786).abs() < 1e-9);
        assert_eq!(through.pending.trust, 0.0);
    }

    #[test]
    fn grade_weighted_of_zero_weight_commits_nothing() {
        let a = line_affinity(0.8, 0.8, 0.95, 0.95);
        let t = AffinityTuning::default();
        let o = grade_weighted(&a, &mixed_grades(), &PendingDeltas::default(), 1.0, &t, 0.0);
        assert_eq!(line_deltas(&o.committed), [0.0; 4]);
        assert!(o.cross_penalty_assessed.is_zero());
    }

    #[test]
    fn activity_weight_caps_turns_per_duration() {
        let t = AffinityTuning::default();
        assert_eq!(t.activity_weight(1, DateDuration::Short), 0.25);
        assert_eq!(t.activity_weight(40, DateDuration::Short), 3.0);
        assert_eq!(t.activity_weight(40, DateDuration::Mid), 8.0);
        assert_eq!(t.activity_weight(0, DateDuration::Mid), 0.0);
    }

    #[test]
    fn pending_clear_line_zeroes_only_that_line() {
        let mut p = PendingDeltas {
            trust: 0.1,
            intrigue: 0.2,
            intimacy: 0.3,
            tension: 0.4,
        };
        p.clear_line(AffinityLine::Chemistry);
        assert_eq!((p.intimacy, p.tension), (0.0, 0.0));
        assert_eq!((p.trust, p.intrigue), (0.1, 0.2));
    }

    #[test]
    fn endpoint_time_decay_linear_with_floor() {
        assert!((endpoint_time_decay(0.0, 0.02, 0.5) - 1.0).abs() < 1e-12);
        assert!((endpoint_time_decay(7.0, 0.02, 0.5) - 0.86).abs() < 1e-12);
        assert!((endpoint_time_decay(25.0, 0.02, 0.5) - 0.5).abs() < 1e-12);
        assert!((endpoint_time_decay(60.0, 0.02, 0.5) - 0.5).abs() < 1e-12);
        assert!((endpoint_time_decay(-3.0, 0.02, 0.5) - 1.0).abs() < 1e-12); // clock skew → no decay
    }

    // ─── negative tiers (5.1) ───

    #[test]
    fn signed_tier_boundaries_below_zero() {
        for (score, tier) in [
            (0.0, 1),
            (-1e-9, -1),
            (-0.15, -1),
            (-0.150001, -2),
            (-0.35, -2),
            (-0.350001, -3),
            (-0.62, -3),
        ] {
            assert_eq!(signed_tier(score), tier, "score {score}");
        }
        for s in [0.0, 0.149999, 0.15, 0.35, 0.62, 0.9, 1.0] {
            assert_eq!(signed_tier(s), tier_index(s) as i8, "score {s}");
        }
    }

    #[test]
    fn tier_index_reads_every_negative_tier_as_one() {
        for s in [-1e-9, -0.2, -0.5, -0.62] {
            assert_eq!(tier_index(s), 1, "score {s}");
        }
    }

    #[test]
    fn axes_and_lines_clamp_to_their_line_floor() {
        let mut a = fresh();
        a.apply_deltas(&AffinityDeltas {
            warmth: -5.0,
            trust: -5.0,
            intrigue: -5.0,
            intimacy: -5.0,
            patience: -5.0,
            tension: -5.0,
        });
        assert_eq!((a.trust, a.intrigue), (BOND_FLOOR, BOND_FLOOR));
        assert_eq!((a.intimacy, a.tension), (CHEM_FLOOR, CHEM_FLOOR));
        assert_eq!((a.warmth, a.patience), (0.0, 0.0));
        assert_eq!(a.bond_score(), BOND_FLOOR);
        assert_eq!(a.chemistry_score(), CHEM_FLOOR);
        assert_eq!((a.bond_tier_signed(), a.chem_tier_signed()), (-3, -2));
        assert_eq!((a.bond_tier(), a.chem_tier()), (1, 1));
    }

    #[test]
    fn a_negative_grade_on_an_axis_at_zero_lowers_its_line() {
        let mut a = line_affinity(0.0, 0.4, 0.0, 0.0);
        a.apply_deltas(&AffinityDeltas {
            trust: -0.1,
            ..Default::default()
        });
        assert!((a.trust + 0.1).abs() < 1e-12);
        assert!((a.bond_score() - 0.15).abs() < 1e-12);
    }

    #[test]
    fn time_decay_cools_positive_axes_to_zero_and_leaves_negative_ones() {
        let mut a = line_affinity(-0.3, -0.2, -0.1, -0.25);
        a.updated_at = Utc::now() - chrono::Duration::days(10);
        a.apply_time_decay();
        assert_eq!(
            (a.trust, a.intrigue, a.intimacy, a.tension),
            (-0.3, -0.2, -0.1, -0.25)
        );
    }

    #[test]
    fn both_lines_negative_is_rung_one() {
        assert_eq!(line_affinity(-0.5, -0.5, -0.3, -0.3).intimacy_rung(), 1);
    }

    #[test]
    fn a_negative_counterpart_charges_no_cross_penalty_and_growth_below_zero_is_tier_one() {
        let a = line_affinity(-0.5, -0.5, -0.3, -0.3);
        let t = AffinityTuning::default();
        let g = AxisGrades {
            trust: 2,
            intrigue: 0,
            intimacy: 2,
            tension: 0,
        };
        let out = grade_turn(
            &a,
            &g,
            &AffinityDeltas::default(),
            &PendingDeltas::default(),
            1.0,
            &t,
        );
        assert!(out.cross_penalty_assessed.is_zero());
        assert!((out.committed.trust - 2.0 * t.grade_unit_bond * t.tier_decay[0]).abs() < 1e-12);
        assert!((out.committed.intimacy - 2.0 * t.grade_unit_chem * t.tier_decay[0]).abs() < 1e-12);
    }

    #[test]
    fn endpoints_over_a_negative_counterpart_match_the_spec_table() {
        // spec §5.5: boost, level-2 and level-3 reads at the two floors
        for (x, boost, l2, l3) in [(-0.35, 0.462, 0.154, 0.308), (-0.62, 0.254, 0.085, 0.169)] {
            assert!((endpoint_boost(x) - boost).abs() < 1e-3, "boost at {x}");
            assert!(
                (endpoint_value(2, x, 1.0, 0.2) - l2).abs() < 1e-3,
                "l2 at {x}"
            );
            assert!(
                (endpoint_value(3, x, 1.0, 0.2) - l3).abs() < 1e-3,
                "l3 at {x}"
            );
            assert_eq!(endpoint_value(1, x, 1.0, 0.2), 0.0, "l1 at {x}");
        }
    }

    #[test]
    fn tier_drop_target_from_tier_one_lands_in_tier_minus_one_at_the_same_position() {
        // 0.10 sits at 2/3 of [0, 0.15); 2/3 of [-0.15, 0) is -0.05
        assert!((tier_drop_target(AffinityLine::Bond, 0.10) + 0.05).abs() < 1e-9);
        assert_eq!(signed_tier(tier_drop_target(AffinityLine::Bond, 0.0)), -1);
    }

    #[test]
    fn tier_drop_target_at_the_bottom_tier_is_the_line_floor() {
        assert_eq!(tier_drop_target(AffinityLine::Bond, -0.5), BOND_FLOOR);
        assert_eq!(tier_drop_target(AffinityLine::Chemistry, -0.2), CHEM_FLOOR);
    }

    #[test]
    fn refusals_from_zero_reach_each_floor_in_spec_counts() {
        // spec §4.3: three refusals take bond to its floor, two take chemistry
        let mut a = line_affinity(0.0, 0.0, 0.0, 0.0);
        let mut bonds = vec![];
        let mut chems = vec![];
        for _ in 0..3 {
            let before = a.clone();
            a.drop_line_tier(&before, AffinityLine::Bond, 0.0);
            a.drop_line_tier(&before, AffinityLine::Chemistry, 0.0);
            bonds.push(a.bond_tier_signed());
            chems.push(a.chem_tier_signed());
        }
        assert_eq!(bonds, [-1, -2, -3]);
        assert_eq!(chems, [-1, -2, -2]);
        assert_eq!(a.chemistry_score(), CHEM_FLOOR);
    }

    #[test]
    fn drop_line_tier_lands_one_signed_tier_down_across_the_whole_range() {
        for line in [AffinityLine::Bond, AffinityLine::Chemistry] {
            let (lo, hi) = (line.floor(), 1.0f64);
            let mut s = lo;
            while s <= 1.0 {
                for split in [0.0, 0.3, 0.9] {
                    // uneven axes with mean s, each inside [floor, 1]
                    let a = (s + split * (hi - s).min(s - lo)).clamp(lo, hi);
                    let b = (2.0 * s - a).clamp(lo, hi);
                    let before = match line {
                        AffinityLine::Bond => line_affinity(a, b, 0.0, 0.0),
                        AffinityLine::Chemistry => line_affinity(0.0, 0.0, a, b),
                    };
                    let mut after = before.clone();
                    after.drop_line_tier(&before, line, 0.0);
                    let (t0, t1, axes) = match line {
                        AffinityLine::Bond => (
                            before.bond_tier_signed(),
                            after.bond_tier_signed(),
                            (after.trust, after.intrigue),
                        ),
                        AffinityLine::Chemistry => (
                            before.chem_tier_signed(),
                            after.chem_tier_signed(),
                            (after.intimacy, after.tension),
                        ),
                    };
                    let want = if t0 == line.bottom_tier() {
                        t0
                    } else if t0 == 1 {
                        -1
                    } else {
                        t0 - 1
                    };
                    assert_eq!(t1, want, "{line:?} line {s} split {split}");
                    for v in [axes.0, axes.1] {
                        assert!((lo..=1.0).contains(&v), "{line:?} axis {v}");
                    }
                }
                s += 0.01;
            }
        }
    }

    #[test]
    fn a_drop_that_stays_above_zero_keeps_scaling_both_axes() {
        // today's result, unchanged: chemistry 0.80 → tier 3, axis ratio kept
        let before = line_affinity(0.5, 0.4, 0.9, 0.7);
        let mut after = before.clone();
        after.drop_line_tier(&before, AffinityLine::Chemistry, 0.0);
        assert!(
            (after.chemistry_score() - tier_drop_target(AffinityLine::Chemistry, 0.80)).abs()
                < 1e-9
        );
        assert!((after.intimacy / after.tension - 0.9 / 0.7).abs() < 1e-9);
    }

    #[test]
    fn tier_raise_target_from_tier_minus_one_lands_in_tier_one() {
        // -0.05 sits at 2/3 of [-0.15, 0); 2/3 of [0, 0.15) is 0.10
        assert!((tier_raise_target(-0.05) - 0.10).abs() < 1e-9);
        assert_eq!(signed_tier(tier_raise_target(-0.5)), -2);
    }

    #[test]
    fn cap_line_shift_holds_one_tier_across_zero_and_rests_at_the_floor() {
        let before = line_affinity(0.05, 0.05, 0.0, 0.0); // bond 0.05, tier 1
        let mut after = line_affinity(-0.6, -0.6, 0.0, 0.0);
        assert!(after.cap_line_shift(&before, AffinityLine::Bond));
        assert_eq!(after.bond_tier_signed(), -1);
        assert!((after.bond_score() - tier_drop_target(AffinityLine::Bond, 0.05)).abs() < 1e-9);

        let floor = line_affinity(BOND_FLOOR, BOND_FLOOR, 0.0, 0.0);
        let mut same = floor.clone();
        assert!(!same.cap_line_shift(&floor, AffinityLine::Bond));
        assert_eq!(same.bond_score(), BOND_FLOOR);
    }
}
