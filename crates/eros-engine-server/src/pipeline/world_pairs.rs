// SPDX-License-Identifier: AGPL-3.0-only
//! The pairs of a world director round (spec 2026-12-22-persona-relations-
//! frith-and-philia-design.md §6): what the director reads of her roster's
//! relations, and what a returned meeting does to them. The director judges
//! what happened; every number is `eros_engine_core::philia`'s.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use eros_engine_core::affinity::{AffinityTuning, AxisGrades};
use eros_engine_core::philia::{
    open_asks, settle_meeting, Ask, ChemBound, Context, Grades, Meeting, Side, SideContext, Start,
};
use eros_engine_core::relationship::{RelationshipStatus, StatusAsk};
use eros_engine_store::relations::{ordered, PairInputs, PhiliaWrite, RelationRepo, RelationRow};
use eros_engine_store::world::RosterEntry;

use crate::state::AppState;

/// Event text is one line of at most this many chars.
const MAX_CONTENT_CHARS: usize = 200;

/// Rule 9 for a roster of two or more, and the format of `pairs`.
pub(crate) const WORLD_PAIRS_RULES: &str = "\
9) relationships 里的 frith 是既定事实，不可改写；没有列出的两人互不相识。\
她们怎么来往、会不会动心，由各自的人设决定。\
本轮有来往的每一对，在 pairs 里输出一条：content 写发生了什么，再分别给出两个方向的评分。\
没有来往的不要输出。content 只写两人都知道的事，一方没有说出口的心意写进她自己的 script_fragments。\
告白、结伴、求婚、分手只能取自 open_asks。\
10) pairs 每条的格式：{\"a\":instance_id,\"b\":instance_id,\"content\":\"…\",\
\"a_to_b\":{\"trust\":0,\"intrigue\":0,\"intimacy\":0,\"tension\":0,\"patience\":2},\"b_to_a\":{同上}}。\
a_to_b 是这次来往之后 a 对 b 的感觉变化，b_to_a 反过来：\
trust=敢不敢对对方多袒露一点，intrigue=对方还勾不勾自己的兴趣，intimacy=情感或身体上更近了吗，\
tension=暧昧、推拉或火药味是浓了还是淡了；各给 -4~4 的整数，0=无事发生，1=微小但真实的波动，\
2=明确的推进或伤害，3=罕见的重要时刻，4=里程碑，变差写负数。\
patience=这次对对方有多少耐心：1=冷淡或不耐烦，2=常态，3=明显热络。\
发生了 open_asks 里的一件时加上 \"ask\":{\"from\":instance_id,\"kind\":\"confess\"|\"partner_up\"|\"propose\"|\"break_up\",\
\"accepted\":true|false}。\
needs_start 为 true 的一对，按 frith 加上一次 \
\"start\":{\"status\":\"…\",\"a_to_b\":{\"bond\":1,\"chemistry\":1},\"b_to_a\":{同上}}，本轮没有来往也要给：\
status 取 none、partner（伙伴）、peer（同事）、dating（交往中）、fwb（伙伴也是情人）、\
situationship（同事私下交往）、engaged（已订婚）、ex（前任）；\
bond 是交情，取 -2（交恶）或 1~4；chemistry 是心动，取 1~4，1=没有。kin 为 true 的一对是家人，没有心动。";

/// The response-schema entry of `pairs`.
pub(crate) fn schema() -> serde_json::Value {
    let grades = serde_json::json!({
        "type": "object",
        "properties": {
            "trust": { "type": "integer" },
            "intrigue": { "type": "integer" },
            "intimacy": { "type": "integer" },
            "tension": { "type": "integer" },
            "patience": { "type": "integer" }
        }
    });
    let tiers = serde_json::json!({
        "type": "object",
        "properties": {
            "bond": { "type": "integer" },
            "chemistry": { "type": "integer" }
        }
    });
    serde_json::json!({
        "type": "array",
        "items": {
            "type": "object",
            "required": ["a", "b"],
            "properties": {
                "a": { "type": "string" },
                "b": { "type": "string" },
                "content": { "type": "string" },
                "a_to_b": grades,
                "b_to_a": grades,
                "ask": {
                    "type": "object",
                    "properties": {
                        "from": { "type": "string" },
                        "kind": { "type": "string",
                                  "enum": ["confess", "partner_up", "propose", "break_up"] },
                        "accepted": { "type": "boolean" }
                    }
                },
                "start": {
                    "type": "object",
                    "properties": {
                        "status": { "type": "string" },
                        "a_to_b": tiers,
                        "b_to_a": tiers
                    }
                }
            }
        }
    })
}

#[derive(Debug, Deserialize)]
struct RawPair {
    a: Uuid,
    b: Uuid,
    content: Option<String>,
    #[serde(default)]
    a_to_b: RawGrades,
    #[serde(default)]
    b_to_a: RawGrades,
    ask: Option<serde_json::Value>,
    start: Option<serde_json::Value>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
struct RawGrades {
    trust: Option<i64>,
    intrigue: Option<i64>,
    intimacy: Option<i64>,
    tension: Option<i64>,
    patience: Option<i64>,
}

impl RawGrades {
    fn grades(self) -> Grades {
        let g = |v: Option<i64>| v.unwrap_or(0).clamp(-4, 4) as i8;
        Grades {
            axes: AxisGrades {
                trust: g(self.trust),
                intrigue: g(self.intrigue),
                intimacy: g(self.intimacy),
                tension: g(self.tension),
            },
            patience: self.patience.unwrap_or(2).clamp(1, 3) as i16,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawAsk {
    from: Uuid,
    kind: String,
    accepted: bool,
}

#[derive(Debug, Deserialize)]
struct RawStart {
    status: Option<RelationshipStatus>,
    a_to_b: RawTiers,
    b_to_a: RawTiers,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
struct RawTiers {
    bond: Option<i64>,
    chemistry: Option<i64>,
}

impl RawTiers {
    fn tiers(self) -> (i64, i64) {
        (self.bond.unwrap_or(1), self.chemistry.unwrap_or(1))
    }
}

fn ask_key(ask: StatusAsk) -> &'static str {
    match ask {
        StatusAsk::Confess => "confess",
        StatusAsk::PartnerUp => "partner_up",
        StatusAsk::Propose => "propose",
        StatusAsk::BreakUp => "break_up",
    }
}

fn parse_ask(key: &str) -> Option<StatusAsk> {
    [
        StatusAsk::Confess,
        StatusAsk::PartnerUp,
        StatusAsk::Propose,
        StatusAsk::BreakUp,
    ]
    .into_iter()
    .find(|a| ask_key(*a) == key)
}

/// The relations of one roster, loaded for one round.
pub(crate) struct Pairs {
    rows: Vec<RelationRow>,
    inputs: HashMap<(Uuid, Uuid), PairInputs>,
    /// Each roster member's bound toward other personas and her `avoidant`.
    members: HashMap<Uuid, (ChemBound, Option<bool>)>,
    tuning: AffinityTuning,
}

/// `fresh` is a round that clears the owner's earlier world: it reads no
/// Philia, and every given relation is seated anew.
pub(crate) async fn load(
    state: &AppState,
    owner: Uuid,
    roster: &[RosterEntry],
    fresh: bool,
) -> Result<Pairs, sqlx::Error> {
    let repo = RelationRepo { pool: &state.pool };
    let ids: Vec<Uuid> = roster.iter().map(|r| r.instance_id).collect();
    let rows = repo.among(&ids, !fresh).await?;
    let inputs = if fresh {
        rows.iter()
            .map(|r| {
                let seat = PairInputs {
                    needs_start: true,
                    ..Default::default()
                };
                ((r.a, r.b), seat)
            })
            .collect()
    } else {
        repo.pair_inputs(&ids).await?
    };
    let with_user = repo.statuses_with_user(owner, &ids).await?;
    let members = roster
        .iter()
        .map(|r| {
            let status = with_user.get(&r.instance_id).copied().unwrap_or_default();
            let avoidant = r.art_metadata.get("avoidant").and_then(|v| v.as_bool());
            (r.instance_id, (ChemBound::of(status), avoidant))
        })
        .collect();
    Ok(Pairs {
        rows,
        inputs,
        members,
        tuning: state.config.affinity_tuning.clone(),
    })
}

impl Pairs {
    fn row(&self, a: Uuid, b: Uuid) -> Option<&RelationRow> {
        crate::relations::between(&self.rows, a, b)
    }

    /// `None` when either is not in the roster.
    fn context(&self, a: Uuid, b: Uuid, now: DateTime<Utc>) -> Option<Context<'_>> {
        let inputs = self.inputs.get(&(a, b)).cloned().unwrap_or_default();
        let side = |id: Uuid, patience: Vec<i16>| {
            let (bound, avoidant) = *self.members.get(&id)?;
            Some(SideContext {
                bound,
                avoidant,
                patience,
            })
        };
        Some(Context {
            kin: self
                .row(a, b)
                .and_then(|r| r.frith.as_ref())
                .is_some_and(|f| f.kin),
            a: side(a, inputs.patience_ab)?,
            b: side(b, inputs.patience_ba)?,
            now,
            tuning: &self.tuning,
        })
    }

    /// The payload's `relationships` (§6.1); `None` when no pair has one.
    pub(crate) fn payload(&self, now: DateTime<Utc>) -> Option<serde_json::Value> {
        if self.rows.is_empty() {
            return None;
        }
        Some(
            self.rows
                .iter()
                .map(|r| {
                    let mut v = crate::relations::entry(r, now);
                    let asks: Vec<serde_json::Value> = r
                        .philia
                        .as_ref()
                        .zip(self.context(r.a, r.b, now))
                        .map(|(p, ctx)| open_asks(&p.philia, &ctx))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(side, ask)| {
                            let from = if side == Side::A { r.a } else { r.b };
                            serde_json::json!({ "from": from, "ask": ask_key(ask) })
                        })
                        .collect();
                    v["open_asks"] = asks.into();
                    v["needs_start"] = self
                        .inputs
                        .get(&(r.a, r.b))
                        .is_some_and(|i| i.needs_start)
                        .into();
                    v
                })
                .collect(),
        )
    }

    /// Settle the returned `pairs` (§6.2). An entry that cannot be read, or
    /// that names a persona outside the roster, one persona twice, or a pair
    /// already settled, is dropped alone.
    pub(crate) fn settle(
        &self,
        raw: &[serde_json::Value],
        generation_id: Option<&str>,
        now: DateTime<Utc>,
    ) -> Vec<PhiliaWrite> {
        let mut seen = HashSet::new();
        let mut writes = Vec::new();
        for entry in raw {
            let write = RawPair::deserialize(entry)
                .map_err(|e| format!("{e}"))
                .and_then(|p| self.settle_one(p, generation_id, now, &mut seen));
            match write {
                Ok(w) => writes.push(w),
                Err(why) => tracing::warn!("world: pair dropped: {why}"),
            }
        }
        writes
    }

    fn settle_one(
        &self,
        raw: RawPair,
        generation_id: Option<&str>,
        now: DateTime<Utc>,
        seen: &mut HashSet<(Uuid, Uuid)>,
    ) -> Result<PhiliaWrite, String> {
        if raw.a == raw.b {
            return Err("one persona named twice".into());
        }
        let (a, b) = ordered(raw.a, raw.b);
        let ctx = self
            .context(a, b, now)
            .ok_or_else(|| "an instance outside the roster".to_string())?;
        // The entry's a → b is the stored pair's b → a when its ids came the
        // other way round.
        let (ab, ba) = if raw.a == a {
            (raw.a_to_b, raw.b_to_a)
        } else {
            (raw.b_to_a, raw.a_to_b)
        };
        let content = raw.content.as_deref().and_then(one_line);
        let needs_start = self.inputs.get(&(a, b)).is_some_and(|i| i.needs_start);
        let start = raw
            .start
            .filter(|_| needs_start)
            .and_then(|v| match RawStart::deserialize(v) {
                Ok(s) => Some(s),
                Err(e) => {
                    tracing::warn!("world: pair start dropped: {e}");
                    None
                }
            })
            .map(|s| {
                let (ab, ba) = if raw.a == a {
                    (s.a_to_b, s.b_to_a)
                } else {
                    (s.b_to_a, s.a_to_b)
                };
                Start {
                    status: s.status.unwrap_or_default(),
                    ab: ab.tiers(),
                    ba: ba.tiers(),
                }
            });
        if content.is_none() && start.is_none() {
            return Err("neither content nor a start".into());
        }
        // Without something that happened there is no meeting to grade.
        let grades = content.is_some().then(|| (ab.grades(), ba.grades()));
        let ask = raw.ask.filter(|_| content.is_some()).and_then(|v| {
            let ask = RawAsk::deserialize(v).ok()?;
            let from = match ask.from {
                id if id == a => Side::A,
                id if id == b => Side::B,
                _ => return None,
            };
            Some(Ask {
                from,
                kind: parse_ask(&ask.kind)?,
                accepted: ask.accepted,
            })
        });
        if !seen.insert((a, b)) {
            return Err("the pair is already settled".into());
        }

        let before = self
            .row(a, b)
            .and_then(|r| r.philia.as_ref())
            .map(|p| p.philia);
        let meeting = Meeting { start, grades, ask };
        let settled = settle_meeting(&before.unwrap_or_default(), &meeting, &ctx);
        if ask.is_some() && !settled.ask_taken {
            tracing::warn!("world: a status ask that was not open is dropped");
        }
        Ok(PhiliaWrite {
            a,
            b,
            before,
            after: settled.after,
            content,
            verdict: verdict(&meeting, settled.ask_taken, (a, b)),
            generation_id: generation_id.map(str::to_owned),
        })
    }
}

/// What was accepted of an entry, by stored direction.
fn verdict(m: &Meeting, ask_taken: bool, (a, b): (Uuid, Uuid)) -> serde_json::Value {
    let mut v = serde_json::json!({});
    if let Some(s) = &m.start {
        let tiers = |(bond, chemistry): (i64, i64)| serde_json::json!({"bond": bond, "chemistry": chemistry});
        v["start"] = serde_json::json!({
            "status": s.status, "ab": tiers(s.ab), "ba": tiers(s.ba),
        });
    }
    if let Some((ab, ba)) = &m.grades {
        v["ab"] = serde_json::json!(ab.axes);
        v["ba"] = serde_json::json!(ba.axes);
        v["patience"] = serde_json::json!({"ab": ab.patience, "ba": ba.patience});
    }
    if let Some(ask) = m.ask.filter(|_| ask_taken) {
        v["ask"] = serde_json::json!({
            "from": if ask.from == Side::A { a } else { b },
            "kind": ask_key(ask.kind),
            "accepted": ask.accepted,
        });
    }
    v
}

/// The event text as one prompt line, cut to length; `None` when blank.
fn one_line(text: &str) -> Option<String> {
    let line: String = text
        .trim()
        .chars()
        .map(|c| {
            let breaks = c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
            if breaks {
                ' '
            } else {
                c
            }
        })
        .take(MAX_CONTENT_CHARS)
        .collect();
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eros_engine_core::philia::{Direction, Philia};
    use eros_engine_core::relationship::Relationship;
    use eros_engine_store::relations::{FrithRow, PhiliaRow};
    use serde_json::json;
    use RelationshipStatus as S;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_790_000_000, 0).unwrap()
    }

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn dir(bond: f64, chem: f64) -> Direction {
        Direction {
            trust: bond,
            intrigue: bond,
            intimacy: chem,
            tension: chem,
        }
    }

    fn row(a: u128, b: u128, frith: Option<(&str, bool)>, philia: Option<Philia>) -> RelationRow {
        RelationRow {
            a: id(a),
            b: id(b),
            a_name: format!("P{a}"),
            b_name: format!("P{b}"),
            frith: frith.map(|(content, kin)| FrithRow {
                content: content.into(),
                kin,
                created_at: now(),
                updated_at: now(),
            }),
            philia: philia.map(|philia| PhiliaRow {
                philia,
                updated_at: now(),
                recent: vec![(now() - chrono::Duration::days(3), "一起喝茶".into())],
            }),
        }
    }

    /// A roster of four, nobody bounded, nobody avoidant.
    fn pairs(rows: Vec<RelationRow>, needs_start: &[(u128, u128)]) -> Pairs {
        Pairs {
            rows,
            inputs: needs_start
                .iter()
                .map(|(a, b)| {
                    let seat = PairInputs {
                        needs_start: true,
                        ..Default::default()
                    };
                    ((id(*a), id(*b)), seat)
                })
                .collect(),
            members: (1..=4).map(|n| (id(n), (ChemBound::Open, None))).collect(),
            tuning: AffinityTuning::default(),
        }
    }

    fn friends(status: S) -> Philia {
        Philia {
            ab: dir(0.5, 0.0),
            ba: dir(0.2, 0.4),
            relationship: Relationship {
                status,
                cold_war_since: None,
            },
        }
    }

    #[test]
    fn the_payload_of_each_kind_of_pair() {
        let p = pairs(
            vec![
                row(
                    1,
                    2,
                    Some(("P1 是 P2 的\"姐姐\"", true)),
                    Some(friends(S::Ex)),
                ),
                row(1, 3, None, Some(friends(S::Partner))),
                row(2, 3, Some(("同事", false)), None),
            ],
            &[(2, 3)],
        );
        let got = p.payload(now()).unwrap();
        assert_eq!(
            got[0],
            json!({
                "a": id(1), "b": id(2), "frith": "P1 是 P2 的\"姐姐\"", "kin": true,
                "cold_war": false,
                "a_to_b": {"bond": "密友", "relation": "死党"},
                "b_to_a": {"bond": "朋友", "relation": "普通朋友"},
                "recent": [{"when": "3 天前", "content": "一起喝茶"}],
                "open_asks": [{"from": id(1), "ask": "partner_up"}],
                "needs_start": false,
            }),
            "family: no chemistry, and the ex reads as none"
        );
        assert_eq!(got[1]["status"], "伙伴");
        assert_eq!(got[1].get("frith"), None);
        assert_eq!(got[1]["a_to_b"]["chemistry"], "心动");
        assert_eq!(
            got[1]["open_asks"],
            json!([{"from": id(3), "ask": "confess"}])
        );
        assert_eq!(
            got[2],
            json!({"a": id(2), "b": id(3), "frith": "同事", "kin": false,
                   "open_asks": [], "needs_start": true})
        );
        assert!(pairs(vec![], &[]).payload(now()).is_none());
    }

    #[test]
    fn a_bad_entry_is_dropped_alone() {
        let p = pairs(vec![], &[]);
        let good = json!({"a": id(1), "b": id(2), "content": " 一起\n喝\u{2028}茶 ",
                          "a_to_b": {"trust": 9, "patience": 7}, "b_to_a": {"trust": -9}});
        let writes = p.settle(
            &[
                json!("x"),
                json!({"a": id(1), "b": id(3), "content": "x", "a_to_b": {"trust": "高"}}),
                json!({"a": id(1), "b": id(1), "content": "x"}),
                json!({"a": id(1), "b": id(9), "content": "x"}),
                json!({"a": id(1), "b": id(4), "content": "  "}),
                json!({"a": id(1), "b": id(4), "start": {"status": "partner"}}),
                good,
                json!({"a": id(2), "b": id(1), "content": "again"}),
            ],
            Some("gen"),
            now(),
        );
        assert_eq!(writes.len(), 1, "{writes:#?}");
        let w = &writes[0];
        assert_eq!((w.a, w.b, w.before), (id(1), id(2), None));
        assert_eq!(w.content.as_deref(), Some("一起 喝 茶"));
        assert_eq!(w.generation_id.as_deref(), Some("gen"));
        assert_eq!(w.verdict["ab"]["trust"], 4, "clamped");
        assert_eq!(w.verdict["ba"]["trust"], -4);
        assert_eq!(w.verdict["patience"], json!({"ab": 3, "ba": 2}));
        assert!(w.after.ab.trust > 0.0 && w.after.ba.trust < 0.0);
        let long = json!({"a": id(3), "b": id(4), "content": "字".repeat(300)});
        let w = &p.settle(&[long], None, now())[0];
        assert_eq!(w.content.as_ref().unwrap().chars().count(), 200);
    }

    #[test]
    fn reversed_ids_swap_the_directions() {
        let entry = |x: u128, y: u128, xy: i64, yx: i64| {
            json!({"a": id(x), "b": id(y), "content": "x",
                   "a_to_b": {"trust": xy}, "b_to_a": {"trust": yx},
                   "ask": {"from": id(1), "kind": "partner_up", "accepted": true},
                   "start": {"status": "none", "a_to_b": {"bond": xy.max(1), "chemistry": 1},
                             "b_to_a": {"bond": yx.max(1), "chemistry": 1}}})
        };
        let p = pairs(vec![row(1, 2, Some(("朋友", false)), None)], &[(1, 2)]);
        let one = p.settle(&[entry(1, 2, 4, -1)], None, now());
        let other = p.settle(&[entry(2, 1, -1, 4)], None, now());
        assert_eq!(one, other);
        assert_eq!(one[0].after.relationship.status, S::Partner);
        assert!(one[0].after.ab.trust > one[0].after.ba.trust);
        assert_eq!(one[0].verdict["ask"]["from"], json!(id(1)));
    }

    #[test]
    fn a_start_counts_only_where_it_is_needed() {
        let start = json!({"status": "partner", "a_to_b": {"bond": 3, "chemistry": 1},
                           "b_to_a": {"bond": 3, "chemistry": 1}});
        let entry = json!({"a": id(1), "b": id(2), "start": start});
        let met = json!({"a": id(1), "b": id(2), "start": start, "content": "x"});
        let rows = || vec![row(1, 2, Some(("姐妹", false)), None)];

        let w = &pairs(rows(), &[(1, 2)]).settle(std::slice::from_ref(&entry), None, now())[0];
        assert_eq!(w.after.relationship.status, S::Partner);
        assert_eq!(
            (w.content.as_ref(), w.verdict.get("patience")),
            (None, None)
        );
        assert_eq!(w.verdict["start"]["ab"], json!({"bond": 3, "chemistry": 1}));

        assert!(pairs(rows(), &[]).settle(&[entry], None, now()).is_empty());
        let w = &pairs(rows(), &[]).settle(&[met], None, now())[0];
        assert_eq!(w.after.relationship.status, S::None);
        assert_eq!(w.verdict.get("start"), None);

        // A start that cannot be read is asked for again; the meeting stands.
        for start in [
            json!("sisters"),
            json!({}),
            json!({"status": "partner"}),
            json!({"status": "sisters", "a_to_b": {"bond": 3}}),
        ] {
            let bad = json!({"a": id(1), "b": id(2), "start": start, "content": "x"});
            let w = &pairs(rows(), &[(1, 2)]).settle(&[bad], None, now())[0];
            assert_eq!(w.verdict.get("start"), None, "{start}");
            assert!(w.content.is_some());
        }
    }

    #[test]
    fn an_ask_that_is_not_open_leaves_the_meeting() {
        let p = pairs(vec![row(1, 2, None, Some(friends(S::None)))], &[]);
        for ask in [
            json!({"from": id(1), "kind": "confess", "accepted": true}),
            json!({"from": id(1), "kind": "elope", "accepted": true}),
            json!({"from": id(3), "kind": "confess", "accepted": true}),
            json!("confess"),
        ] {
            let e = json!({"a": id(1), "b": id(2), "content": "x", "ask": ask,
                           "a_to_b": {"trust": 1}});
            let w = &p.settle(&[e], None, now())[0];
            assert_eq!(w.after.relationship.status, S::None, "{ask}");
            assert_eq!(w.verdict.get("ask"), None);
            assert!(w.after.ab.trust > 0.5);
        }
    }
}
