// SPDX-License-Identifier: AGPL-3.0-only
//! What a persona's relations read as in a prompt (spec 2026-12-22-persona-
//! relations-frith-and-philia-design.md §8).

use chrono::{DateTime, Utc};
use uuid::Uuid;

use eros_engine_core::group::handle;
use eros_engine_core::philia::Side;
use eros_engine_core::relationship::{Relationship, RelationshipStatus};
use eros_engine_store::relations::{RelationRepo, RelationRow};

use crate::state::AppState;

/// Lines in `[acquaintances]`.
const ACQUAINTANCES_CAP: i64 = 8;

/// The relation as `reader` knows it, without the other's name: the fixed
/// text, how they stand, what the other is to her, and what happened last.
/// What the other feels is not in it. `None` when there is nothing to say.
pub(crate) fn body(row: &RelationRow, reader: Uuid) -> Option<String> {
    let kin = row.frith.as_ref().is_some_and(|f| f.kin);
    let mut s = row
        .frith
        .as_ref()
        .map(|f| sentence(&f.content))
        .unwrap_or_default();
    if let Some(p) = &row.philia {
        let pair = p.philia.read(kin);
        let own = pair.of(if reader == row.a { Side::A } else { Side::B });
        s.push_str(&standing("你们", &pair.relationship));
        if let Some(r) = own.relation(pair.relationship.status) {
            s.push_str(&format!("对你来说，TA是{}。", r.zh));
        }
        if let Some((_, what)) = p.recent.first() {
            s.push_str(&format!("最近：{}", sentence(what)));
        }
    }
    (!s.is_empty()).then_some(s)
}

/// The pair's status and cold war, `who` first; empty when there is neither.
fn standing(who: &str, r: &Relationship) -> String {
    let cold = r.cold_war();
    match r.status {
        RelationshipStatus::None if cold => format!("{who}正在冷战。"),
        RelationshipStatus::None => String::new(),
        s if cold => format!("{who}现在是{}（正在冷战）。", s.zh()),
        s => format!("{who}现在是{}。", s.zh()),
    }
}

/// [`body`] after the other's name.
pub(crate) fn line(row: &RelationRow, reader: Uuid) -> Option<String> {
    Some(format!("{}：{}", row.other(reader).1, body(row, reader)?))
}

/// The row of `x` and `y`, whichever way it is stored.
pub(crate) fn between(rows: &[RelationRow], x: Uuid, y: Uuid) -> Option<&RelationRow> {
    let pair = eros_engine_store::relations::ordered(x, y);
    rows.iter().find(|r| (r.a, r.b) == pair)
}

/// One line per related pair of `members`, by handle, for the group director.
pub(crate) fn director_lines(rows: &[RelationRow], members: &[Uuid]) -> Vec<String> {
    let at = |id| members.iter().position(|m| *m == id);
    let mut lines: Vec<(usize, usize, String)> = rows
        .iter()
        .filter_map(|r| {
            let (x, y) = (at(r.a)?, at(r.b)?);
            Some((x.min(y), x.max(y), sentence(&r.frith.as_ref()?.content)))
        })
        .collect();
    lines.sort();
    lines
        .into_iter()
        .map(|(x, y, text)| format!("- {} 与 {}：{text}", handle(x), handle(y)))
        .collect()
}

/// One pair as the World system's directors read it (spec §6.1): labels, never
/// numbers. A family has no chemistry.
pub(crate) fn entry(row: &RelationRow, now: DateTime<Utc>) -> serde_json::Value {
    let mut v = serde_json::json!({ "a": row.a, "b": row.b });
    let kin = row.frith.as_ref().is_some_and(|f| f.kin);
    if let Some(f) = &row.frith {
        v["frith"] = f.content.as_str().into();
        v["kin"] = f.kin.into();
    }
    if let Some(p) = &row.philia {
        let pair = p.philia.read(kin);
        let status = pair.relationship.status;
        if status != RelationshipStatus::None {
            v["status"] = status.zh().into();
        }
        v["cold_war"] = pair.relationship.cold_war().into();
        for (key, d) in [("a_to_b", &pair.ab), ("b_to_a", &pair.ba)] {
            v[key]["bond"] = d.bond_label().zh().into();
            if !kin {
                v[key]["chemistry"] = d.chemistry_label().zh().into();
            }
            if let Some(r) = d.relation(status) {
                v[key]["relation"] = r.zh.into();
            }
        }
        v["recent"] = p
            .recent
            .iter()
            .map(|(at, text)| {
                let when = format!("{}前", crate::prompt::span_text(now - *at));
                serde_json::json!({ "when": when, "content": text })
            })
            .collect();
    }
    v
}

/// A caller's text, closed as a sentence.
pub(crate) fn sentence(text: &str) -> String {
    const ENDS: &[char] = &['。', '！', '？', '…', '.', '!', '?'];
    if text.ends_with(ENDS) {
        text.to_owned()
    } else {
        format!("{text}。")
    }
}

/// The personas she knows, one line each; with what grew between them when
/// `philia`. A failed read leaves them out.
pub(crate) async fn acquaintances(
    state: &AppState,
    instance_id: Uuid,
    philia: bool,
) -> Vec<String> {
    match (RelationRepo { pool: &state.pool })
        .of(instance_id, philia, ACQUAINTANCES_CAP)
        .await
    {
        Ok(rows) => rows.iter().filter_map(|r| line(r, instance_id)).collect(),
        Err(e) => {
            tracing::warn!("relations read failed, [acquaintances] omitted: {e}");
            Vec::new()
        }
    }
}

/// The relations among a group's members. A failed read leaves them out.
pub(crate) async fn among(state: &AppState, ids: &[Uuid]) -> Vec<RelationRow> {
    RelationRepo { pool: &state.pool }
        .among(ids, false)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("relations read failed, the group reads none: {e}");
            Vec::new()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eros_engine_core::philia::{Direction, Philia};
    use eros_engine_store::relations::{FrithRow, PhiliaRow};

    fn row(frith: Option<(&str, bool)>, status: RelationshipStatus, cold: bool) -> RelationRow {
        let now = Utc::now();
        let dir = |bond: f64, chem: f64| Direction {
            trust: bond,
            intrigue: bond,
            intimacy: chem,
            tension: chem,
        };
        RelationRow {
            a: Uuid::from_u128(1),
            b: Uuid::from_u128(2),
            a_name: "云".into(),
            b_name: "岚".into(),
            frith: frith.map(|(content, kin)| FrithRow {
                content: content.into(),
                kin,
                created_at: now,
                updated_at: now,
            }),
            philia: Some(PhiliaRow {
                philia: Philia {
                    ab: dir(0.5, 0.0),
                    ba: dir(0.0, 0.5),
                    relationship: Relationship {
                        status,
                        cold_war_since: cold.then_some(now),
                    },
                },
                updated_at: now,
                recent: vec![(now, "一起喝茶".into()), (now, "更早的事".into())],
            }),
        }
    }

    #[test]
    fn the_line_and_each_part_missing() {
        use RelationshipStatus as S;
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let full = row(Some(("岚是云的上司", false)), S::Partner, true);
        assert_eq!(
            line(&full, a).unwrap(),
            "岚：岚是云的上司。你们现在是伙伴（正在冷战）。对你来说，TA是死党。最近：一起喝茶。"
        );
        // Her own side only: what b feels is another line.
        assert_eq!(
            line(&full, b).unwrap(),
            "云：岚是云的上司。你们现在是伙伴（正在冷战）。对你来说，TA是让你上头的陌生人。最近：一起喝茶。"
        );
        let grown = |status, cold| body(&row(None, status, cold), a).unwrap();
        assert_eq!(
            grown(S::Peer, false),
            "你们现在是同事。对你来说，TA是死党。最近：一起喝茶。"
        );
        assert_eq!(
            grown(S::None, true),
            "你们正在冷战。对你来说，TA是死党。最近：一起喝茶。"
        );
        assert_eq!(
            grown(S::None, false),
            "对你来说，TA是死党。最近：一起喝茶。"
        );
        // Family: b's chemistry is not hers to read, nor is the romance.
        let kin = row(Some(("姐妹！", true)), S::Dating, false);
        assert_eq!(body(&kin, b).unwrap(), "姐妹！最近：一起喝茶。");
        let mut strangers = row(None, S::None, false);
        strangers.philia = None;
        assert_eq!(line(&strangers, a), None);
    }
}
