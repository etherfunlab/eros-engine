// SPDX-License-Identifier: AGPL-3.0-only
//! Phases: what a card's author adds to her reply prompt while the
//! relationship stands somewhere (spec
//! 2026-12-30-phases-and-card-2-0-design.md).
//!
//! A phase is a flat condition ([`When`]) and one or more beats; a beat names
//! a position in the reply prompt and carries the text placed there. [`parse`]
//! reads a card's `data.phases`, [`Standing::read`] takes the values a
//! condition reads off a turn, and [`matched`] gives the texts of every phase
//! whose condition holds. The engine never reads the texts.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::affinity::Affinity;
use crate::relationship::RelationshipStatus;
use crate::scope::{romance_compatible, AffinityScope};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Phase {
    pub when: When,
    pub beats: Vec<Beat>,
}

/// A phase's condition: every `Some` must hold, bounds included. Serialized
/// without the `None`s, so a stored phase reads as its author wrote it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct When {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bond_min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bond_max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chem_min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chem_max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bond_tier_min: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bond_tier_max: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chem_tier_min: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chem_tier_max: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goodwill_min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goodwill_max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fame_min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fame_max: Option<f64>,
    /// The relationship status is one of these.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Vec<RelationshipStatus>>,
}

/// Where in the reply prompt a beat's text goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeatAt {
    /// A line at the end of `[backstory]`.
    Backstory,
    /// A bullet under `[additional_guidance]`.
    Guidance,
    /// A line after `[output]`, in place of the `[reply_length]` block.
    Length,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Beat {
    pub at: BeatAt,
    pub text: String,
}

/// A number bound of `when`, or the message that refuses it.
fn number(when: &Map<String, Value>, i: usize, key: &str) -> Result<Option<f64>, String> {
    match when.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_f64()
            .map(Some)
            .ok_or_else(|| format!("data.phases[{i}].when.{key} must be a number")),
    }
}

/// A tier bound of `when`, or the message that refuses it.
fn integer(when: &Map<String, Value>, i: usize, key: &str) -> Result<Option<i64>, String> {
    match when.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("data.phases[{i}].when.{key} must be an integer")),
    }
}

fn ordered<T: PartialOrd>(
    (min, max): (Option<T>, Option<T>),
    i: usize,
    stem: &str,
) -> Result<(Option<T>, Option<T>), String> {
    match (&min, &max) {
        (Some(lo), Some(hi)) if lo > hi => Err(format!(
            "data.phases[{i}].when.{stem}_min is above {stem}_max"
        )),
        _ => Ok((min, max)),
    }
}

fn parse_when(when: &Value, i: usize) -> Result<When, String> {
    const KEYS: [&str; 13] = [
        "bond_min",
        "bond_max",
        "chem_min",
        "chem_max",
        "bond_tier_min",
        "bond_tier_max",
        "chem_tier_min",
        "chem_tier_max",
        "goodwill_min",
        "goodwill_max",
        "fame_min",
        "fame_max",
        "status",
    ];
    let when = when.as_object().filter(|w| !w.is_empty()).ok_or_else(|| {
        format!("data.phases[{i}].when must be an object with at least one condition")
    })?;
    if when.keys().any(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!("data.phases[{i}].when has an unknown key"));
    }
    let numbers = |stem: &str| {
        let pair = (
            number(when, i, &format!("{stem}_min"))?,
            number(when, i, &format!("{stem}_max"))?,
        );
        ordered(pair, i, stem)
    };
    let integers = |stem: &str| {
        let pair = (
            integer(when, i, &format!("{stem}_min"))?,
            integer(when, i, &format!("{stem}_max"))?,
        );
        ordered(pair, i, stem)
    };
    let (bond_min, bond_max) = numbers("bond")?;
    let (chem_min, chem_max) = numbers("chem")?;
    let (bond_tier_min, bond_tier_max) = integers("bond_tier")?;
    let (chem_tier_min, chem_tier_max) = integers("chem_tier")?;
    let (goodwill_min, goodwill_max) = numbers("goodwill")?;
    let (fame_min, fame_max) = numbers("fame")?;
    let status = match when.get("status") {
        None => None,
        Some(v) => Some(
            v.as_array()
                .filter(|names| !names.is_empty())
                .and_then(|names| {
                    names
                        .iter()
                        .map(|n| n.as_str().and_then(RelationshipStatus::parse))
                        .collect::<Option<Vec<_>>>()
                })
                .ok_or_else(|| {
                    format!(
                        "data.phases[{i}].when.status must be a non-empty array of relationship statuses"
                    )
                })?,
        ),
    };
    Ok(When {
        bond_min,
        bond_max,
        chem_min,
        chem_max,
        bond_tier_min,
        bond_tier_max,
        chem_tier_min,
        chem_tier_max,
        goodwill_min,
        goodwill_max,
        fame_min,
        fame_max,
        status,
    })
}

fn parse_beat(beat: &Value, i: usize, j: usize) -> Result<Beat, String> {
    let fields = beat
        .as_object()
        .filter(|b| b.len() == 2)
        .and_then(|b| Some((b.get("at")?, b.get("text")?)));
    let Some((at, text)) = fields else {
        return Err(format!(
            "data.phases[{i}].beats[{j}] must be an object of at and text"
        ));
    };
    let at = match at.as_str() {
        Some("backstory") => BeatAt::Backstory,
        Some("guidance") => BeatAt::Guidance,
        Some("length") => BeatAt::Length,
        _ => {
            return Err(format!(
                "data.phases[{i}].beats[{j}].at must be backstory, guidance or length"
            ))
        }
    };
    let text = text
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("data.phases[{i}].beats[{j}].text must be a non-blank string"))?;
    Ok(Beat {
        at,
        text: text.to_string(),
    })
}

/// A card's `data.phases`. `Null` is no phases. Every `Err` is a fixed
/// message built from indexes and the names of known keys: it holds nothing
/// the card wrote.
pub fn parse(phases: &Value) -> Result<Vec<Phase>, String> {
    let phases = match phases {
        Value::Null => return Ok(Vec::new()),
        Value::Array(phases) => phases,
        _ => return Err("data.phases must be an array".into()),
    };
    phases
        .iter()
        .enumerate()
        .map(|(i, phase)| {
            let fields = phase
                .as_object()
                .filter(|p| p.len() == 2)
                .and_then(|p| Some((p.get("when")?, p.get("beats")?)));
            let Some((when, beats)) = fields else {
                return Err(format!(
                    "data.phases[{i}] must be an object of when and beats"
                ));
            };
            let when = parse_when(when, i)?;
            let beats = beats
                .as_array()
                .filter(|b| !b.is_empty())
                .ok_or_else(|| format!("data.phases[{i}].beats must be a non-empty array"))?
                .iter()
                .enumerate()
                .map(|(j, beat)| parse_beat(beat, i, j))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Phase { when, beats })
        })
        .collect()
}

/// Whether any phase names the user's fame, the one value a condition reads
/// that a turn does not already hold.
pub fn names_fame(phases: &[Phase]) -> bool {
    phases
        .iter()
        .any(|p| p.when.fame_min.is_some() || p.when.fame_max.is_some())
}

/// Where the relationship stands, as a condition reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Standing {
    pub bond: f64,
    pub chem: f64,
    pub bond_tier: i8,
    pub chem_tier: i8,
    pub status: RelationshipStatus,
    pub goodwill: f64,
    pub fame: f64,
}

impl Standing {
    /// The standing of `affinity` under `scope`. A pair that is not romance
    /// compatible reads chemistry score 0 and chemistry tier 1 whatever the
    /// stored line says, as the reply prompt's `[relationship]` block does.
    pub fn read(affinity: &Affinity, scope: AffinityScope, fame: f64) -> Self {
        let (chem, chem_tier) = if romance_compatible(scope) {
            (affinity.chemistry_score(), affinity.chem_tier_signed())
        } else {
            (0.0, 1)
        };
        Self {
            bond: affinity.bond_score(),
            chem,
            bond_tier: affinity.bond_tier_signed(),
            chem_tier,
            status: affinity.relationship.status,
            goodwill: affinity.goodwill,
            fame,
        }
    }
}

fn within<T: PartialOrd + Copy>(value: T, min: Option<T>, max: Option<T>) -> bool {
    min.is_none_or(|lo| value >= lo) && max.is_none_or(|hi| value <= hi)
}

impl When {
    fn holds(&self, at: &Standing) -> bool {
        within(at.bond, self.bond_min, self.bond_max)
            && within(at.chem, self.chem_min, self.chem_max)
            && within(
                i64::from(at.bond_tier),
                self.bond_tier_min,
                self.bond_tier_max,
            )
            && within(
                i64::from(at.chem_tier),
                self.chem_tier_min,
                self.chem_tier_max,
            )
            && within(at.goodwill, self.goodwill_min, self.goodwill_max)
            && within(at.fame, self.fame_min, self.fame_max)
            && self
                .status
                .as_ref()
                .is_none_or(|any| any.contains(&at.status))
    }
}

/// The texts of every matching phase, by position, in array order.
#[derive(Debug, Default, PartialEq)]
pub struct Matched<'a> {
    pub backstory: Vec<&'a str>,
    pub guidance: Vec<&'a str>,
    /// The last matched `length` beat: length instructions exclude one
    /// another, so a later one replaces an earlier one.
    pub length: Option<&'a str>,
}

/// What the phases whose condition holds at `at` add to the reply prompt.
pub fn matched<'a>(phases: &'a [Phase], at: &Standing) -> Matched<'a> {
    let mut out = Matched::default();
    for beat in phases
        .iter()
        .filter(|p| p.when.holds(at))
        .flat_map(|p| &p.beats)
    {
        match beat.at {
            BeatAt::Backstory => out.backstory.push(&beat.text),
            BeatAt::Guidance => out.guidance.push(&beat.text),
            BeatAt::Length => out.length = Some(&beat.text),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::affinity::Affinity;
    use crate::relationship::RelationshipStatus::{self, Dating, Engaged, Ex};
    use crate::scope::AffinityScope;
    use chrono::Utc;
    use serde_json::{json, Value};
    use uuid::Uuid;

    fn spec_example() -> Value {
        json!([
            {
                "when": { "bond_tier_max": 2 },
                "beats": [
                    { "at": "guidance", "text": "你对他还有戒心，不主动聊自己的事。" }
                ]
            },
            {
                "when": { "bond_tier_min": 4, "status": ["dating", "engaged"], "goodwill_min": 0.2 },
                "beats": [
                    { "at": "backstory", "text": "你已经把家里的备用钥匙给了他。" },
                    { "at": "guidance",  "text": "你会主动撒娇，也会吃醋。" },
                    { "at": "length",    "text": "想说多少说多少，可以写成一小段。" }
                ]
            }
        ])
    }

    /// One phase with `when` and one `guidance` beat.
    fn one(when: Value) -> Value {
        json!([{ "when": when, "beats": [{ "at": "guidance", "text": "g" }] }])
    }

    fn standing() -> Standing {
        Standing {
            bond: 0.5,
            chem: 0.0,
            bond_tier: 3,
            chem_tier: 1,
            status: RelationshipStatus::None,
            goodwill: 0.2,
            fame: 0.0,
        }
    }

    fn matches(when: Value, at: &Standing) -> bool {
        let phases = parse(&one(when)).unwrap();
        !matched(&phases, at).guidance.is_empty()
    }

    fn affinity() -> Affinity {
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
    fn parse_reads_the_spec_example() {
        let phases = parse(&spec_example()).unwrap();
        assert_eq!(phases.len(), 2);
        assert_eq!(phases[0].when.bond_tier_max, Some(2));
        let close = &phases[1];
        assert_eq!(close.when.bond_tier_min, Some(4));
        assert_eq!(close.when.status, Some(vec![Dating, Engaged]));
        assert_eq!(close.when.goodwill_min, Some(0.2));
        assert_eq!(
            close.beats.iter().map(|b| b.at).collect::<Vec<_>>(),
            [BeatAt::Backstory, BeatAt::Guidance, BeatAt::Length]
        );
        assert_eq!(close.beats[2].text, "想说多少说多少，可以写成一小段。");
    }

    #[test]
    fn parse_reads_null_and_empty_as_none() {
        assert_eq!(parse(&json!(null)), Ok(vec![]));
        assert_eq!(parse(&json!([])), Ok(vec![]));
    }

    #[test]
    fn parse_trims_text() {
        let phases = parse(&json!([{
            "when": { "bond_min": 0 },
            "beats": [{ "at": "length", "text": "  甲  " }]
        }]))
        .unwrap();
        assert_eq!(phases[0].beats[0].text, "甲");
    }

    #[test]
    fn parse_refuses_each_malformed_shape() {
        let beats = json!([{ "at": "guidance", "text": "g" }]);
        let when = json!({ "bond_min": 0 });
        let cases: Vec<(Value, &str)> = vec![
            (json!({}), "data.phases must be an array"),
            (json!("x"), "data.phases must be an array"),
            (
                json!(["x"]),
                "data.phases[0] must be an object of when and beats",
            ),
            (
                json!([{ "when": when, "beats": beats, "name": "x" }]),
                "data.phases[0] must be an object of when and beats",
            ),
            (
                json!([{ "when": when }]),
                "data.phases[0] must be an object of when and beats",
            ),
            (
                json!([{ "beats": beats }]),
                "data.phases[0] must be an object of when and beats",
            ),
            (
                json!([{ "when": when, "beats": beats }, { "when": {}, "beats": beats }]),
                "data.phases[1].when must be an object with at least one condition",
            ),
            (
                one(json!([])),
                "data.phases[0].when must be an object with at least one condition",
            ),
            (
                one(json!({ "cold_war": true })),
                "data.phases[0].when has an unknown key",
            ),
            (
                one(json!({ "bond_min": "0.2" })),
                "data.phases[0].when.bond_min must be a number",
            ),
            (
                one(json!({ "fame_max": null })),
                "data.phases[0].when.fame_max must be a number",
            ),
            (
                one(json!({ "bond_tier_min": 3.0 })),
                "data.phases[0].when.bond_tier_min must be an integer",
            ),
            (
                one(json!({ "chem_tier_max": "3" })),
                "data.phases[0].when.chem_tier_max must be an integer",
            ),
            (
                one(json!({ "status": "dating" })),
                "data.phases[0].when.status must be a non-empty array of relationship statuses",
            ),
            (
                one(json!({ "status": [] })),
                "data.phases[0].when.status must be a non-empty array of relationship statuses",
            ),
            (
                one(json!({ "status": ["married"] })),
                "data.phases[0].when.status must be a non-empty array of relationship statuses",
            ),
            (
                one(json!({ "fame_min": 0.5, "fame_max": 0.1 })),
                "data.phases[0].when.fame_min is above fame_max",
            ),
            (
                one(json!({ "bond_tier_min": 4, "bond_tier_max": 3 })),
                "data.phases[0].when.bond_tier_min is above bond_tier_max",
            ),
            (
                json!([{ "when": when, "beats": [] }]),
                "data.phases[0].beats must be a non-empty array",
            ),
            (
                json!([{ "when": when, "beats": {} }]),
                "data.phases[0].beats must be a non-empty array",
            ),
            (
                json!([{ "when": when, "beats": ["x"] }]),
                "data.phases[0].beats[0] must be an object of at and text",
            ),
            (
                json!([{ "when": when, "beats": [{ "at": "guidance", "text": "g", "x": 1 }] }]),
                "data.phases[0].beats[0] must be an object of at and text",
            ),
            (
                json!([{ "when": when, "beats": [{ "at": "guidance" }] }]),
                "data.phases[0].beats[0] must be an object of at and text",
            ),
            (
                json!([{ "when": when, "beats": [{ "at": "guidance", "text": "g" }, { "at": "mood", "text": "g" }] }]),
                "data.phases[0].beats[1].at must be backstory, guidance or length",
            ),
            (
                json!([{ "when": when, "beats": [{ "at": "length", "text": "  " }] }]),
                "data.phases[0].beats[0].text must be a non-blank string",
            ),
            (
                json!([{ "when": when, "beats": [{ "at": "length", "text": 3 }] }]),
                "data.phases[0].beats[0].text must be a non-blank string",
            ),
        ];
        for (doc, message) in cases {
            assert_eq!(parse(&doc), Err(message.to_string()), "{doc}");
        }
    }

    #[test]
    fn a_number_bound_takes_an_integer() {
        let phases = parse(&one(json!({ "bond_min": 1, "goodwill_max": -1 }))).unwrap();
        assert_eq!(phases[0].when.bond_min, Some(1.0));
        assert_eq!(phases[0].when.goodwill_max, Some(-1.0));
    }

    #[test]
    fn a_refusal_never_quotes_the_card() {
        const MARKER: &str = "SECRET-MARKER";
        let docs = [
            one(json!({ MARKER: 1 })),
            one(json!({ "status": [MARKER] })),
            one(json!({ "bond_min": MARKER })),
            json!([{ "when": { "bond_min": 0 }, "beats": [{ "at": MARKER, "text": MARKER }] }]),
            json!([{ "when": { "bond_min": 0 }, "beats": [{ "at": "length", "text": MARKER, MARKER: 1 }] }]),
            json!([{ "when": { "bond_min": 0 }, "beats": [], MARKER: MARKER }]),
            json!(MARKER),
        ];
        for doc in docs {
            let err = parse(&doc).unwrap_err();
            assert!(!err.contains(MARKER), "{err}");
        }
    }

    #[test]
    fn a_bound_outside_the_range_is_accepted() {
        assert!(parse(&one(json!({ "bond_tier_min": 9 }))).is_ok());
        assert!(parse(&one(json!({ "goodwill_max": -5 }))).is_ok());
    }

    #[test]
    fn bounds_are_inclusive() {
        let at = standing();
        for (when, holds) in [
            (json!({ "bond_tier_min": 3 }), true),
            (json!({ "bond_tier_max": 3 }), true),
            (json!({ "bond_tier_min": 3, "bond_tier_max": 3 }), true),
            (json!({ "bond_tier_min": 4 }), false),
            (json!({ "bond_tier_max": 2 }), false),
            (json!({ "chem_tier_min": 1 }), true),
            (json!({ "chem_tier_min": 2 }), false),
            (json!({ "chem_tier_max": 0 }), false),
            (json!({ "bond_min": 0.5 }), true),
            (json!({ "bond_max": 0.5 }), true),
            (json!({ "bond_min": 0.51 }), false),
            (json!({ "bond_max": 0.49 }), false),
            (json!({ "chem_min": 0.0 }), true),
            (json!({ "chem_max": -0.01 }), false),
            (json!({ "goodwill_min": 0.2 }), true),
            (json!({ "goodwill_max": 0.19 }), false),
            (json!({ "fame_max": 0.0 }), true),
            (json!({ "fame_min": 0.01 }), false),
        ] {
            assert_eq!(matches(when.clone(), &at), holds, "{when}");
        }
    }

    #[test]
    fn every_key_must_hold() {
        let when = json!({ "bond_tier_min": 3, "status": ["dating"] });
        let mut at = standing();
        assert!(!matches(when.clone(), &at));
        at.status = Dating;
        assert!(matches(when.clone(), &at));
        at.bond_tier = 2;
        assert!(!matches(when, &at));
    }

    #[test]
    fn status_is_any_of() {
        let when = json!({ "status": ["dating", "engaged"] });
        let mut at = standing();
        at.status = Engaged;
        assert!(matches(when.clone(), &at));
        at.status = Ex;
        assert!(!matches(when.clone(), &at));
        at.status = RelationshipStatus::None;
        assert!(!matches(when, &at));
        assert!(matches(json!({ "status": ["none"] }), &at));
    }

    fn three(n: u8, when: Value) -> Value {
        json!({ "when": when, "beats": [
            { "at": "backstory", "text": format!("a{n}") },
            { "at": "guidance", "text": format!("g{n}") },
            { "at": "length", "text": format!("l{n}") },
        ]})
    }

    #[test]
    fn matches_are_placed_in_array_order_and_the_last_length_wins() {
        let phases = parse(&json!([
            three(1, json!({ "bond_tier_min": 1 })),
            three(2, json!({ "bond_tier_min": 4 })),
            three(3, json!({ "bond_tier_max": 3 })),
        ]))
        .unwrap();
        let mut at = standing();
        let m = matched(&phases, &at);
        assert_eq!(m.backstory, ["a1", "a3"]);
        assert_eq!(m.guidance, ["g1", "g3"]);
        assert_eq!(m.length, Some("l3"));

        at.bond_tier = 4;
        let m = matched(&phases, &at);
        assert_eq!(m.backstory, ["a1", "a2"]);
        assert_eq!(m.length, Some("l2"));

        let only_first = parse(&json!([
            three(1, json!({ "bond_tier_min": 1 })),
            three(2, json!({ "bond_tier_min": 5 })),
        ]))
        .unwrap();
        assert_eq!(matched(&only_first, &at).length, Some("l1"));
    }

    #[test]
    fn several_beats_of_one_phase_keep_their_order() {
        let phases = parse(&json!([{ "when": { "bond_tier_min": 1 }, "beats": [
            { "at": "guidance", "text": "first" },
            { "at": "length", "text": "l-first" },
            { "at": "guidance", "text": "second" },
            { "at": "length", "text": "l-second" },
        ]}]))
        .unwrap();
        let m = matched(&phases, &standing());
        assert_eq!(m.guidance, ["first", "second"]);
        assert_eq!(m.length, Some("l-second"));
        assert!(m.backstory.is_empty());
    }

    #[test]
    fn no_phase_matches_nothing() {
        assert_eq!(matched(&[], &standing()), Matched::default());
        let phases = parse(&one(json!({ "bond_tier_min": 5 }))).unwrap();
        assert_eq!(matched(&phases, &standing()), Matched::default());
    }

    #[test]
    fn an_incompatible_pair_reads_no_chemistry() {
        let mut a = affinity();
        a.intimacy = 0.9;
        a.tension = 0.9;
        let apart = Standing::read(&a, AffinityScope::bond(), 0.0);
        assert_eq!((apart.chem, apart.chem_tier), (0.0, 1));
        let together = Standing::read(&a, AffinityScope::full(), 0.0);
        assert_eq!(together.chem_tier, 5);
        assert_eq!(together.chem, a.chemistry_score());
    }

    #[test]
    fn standing_reads_the_signed_tiers_and_the_rest() {
        let mut a = affinity();
        a.trust = -0.5;
        a.intrigue = -0.5;
        a.goodwill = -0.4;
        a.relationship.status = Ex;
        let at = Standing::read(&a, AffinityScope::full(), 0.3);
        assert_eq!(at.bond_tier, -3);
        assert_eq!(at.bond, a.bond_score());
        assert_eq!(at.chem_tier, a.chem_tier_signed());
        assert_eq!((at.status, at.goodwill, at.fame), (Ex, -0.4, 0.3));
    }

    #[test]
    fn names_fame_only_when_a_fame_bound_is_written() {
        assert!(!names_fame(&[]));
        assert!(!names_fame(&parse(&spec_example()).unwrap()));
        assert!(names_fame(
            &parse(&one(json!({ "fame_min": 0.1 }))).unwrap()
        ));
        let later = json!([
            { "when": { "bond_min": 0 }, "beats": [{ "at": "guidance", "text": "g" }] },
            { "when": { "fame_max": 0 }, "beats": [{ "at": "guidance", "text": "g" }] },
        ]);
        assert!(names_fame(&parse(&later).unwrap()));
    }

    #[test]
    fn phases_round_trip_through_json() {
        let phases = parse(&spec_example()).unwrap();
        let stored = serde_json::to_value(&phases).unwrap();
        assert_eq!(parse(&stored), Ok(phases.clone()));
        assert_eq!(
            serde_json::from_value::<Vec<Phase>>(stored.clone()).unwrap(),
            phases
        );
        assert_eq!(stored[0]["when"], json!({ "bond_tier_max": 2 }));
    }
}
