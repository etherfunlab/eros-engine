// SPDX-License-Identifier: AGPL-3.0-only
//! The views group at the head of `[user_profile]` (spec
//! 2026-12-24-insight-3-0-views-design.md §9.1): how the user regards people
//! and things, one line each. The level behind each line is computed when the
//! view is read and is not stored. The group's header tells the model not to
//! recite a view or agree because of one.

// Nothing outside the tests calls into this module.
#![cfg_attr(not(test), expect(dead_code))]

use std::cmp::Reverse;

use eros_engine_core::scope::{InsightMode, RecallGate};
use eros_engine_core::views::{Category, Level};
use eros_engine_store::user_view::LeveledView;
use serde::{Deserialize, Serialize};

use crate::prompt::VIEWS_GUESS_MARK;

/// One view that may be injected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ViewLine {
    /// As [`Category::as_str`].
    pub category: String,
    /// The text after the bullet.
    pub line: String,
}

/// The views held at `high` or `mid`, as lines: `high` before `mid`, inside a
/// level the newest evidence first, then the later created, then the larger id.
pub(crate) fn injectable(views: &[LeveledView]) -> Vec<ViewLine> {
    let mut held: Vec<(Level, &LeveledView)> = views
        .iter()
        .filter_map(|v| Some((v.confidence?.level, v)))
        .filter(|(level, _)| *level >= Level::Mid)
        .collect();
    held.sort_by_key(|&(level, v)| Reverse((level, v.newest, v.created_at, v.id)));
    held.into_iter()
        .map(|(level, v)| {
            let statement = v.statement.replace("\r\n", " ").replace(['\n', '\r'], " ");
            let mark = if level == Level::Mid {
                VIEWS_GUESS_MARK
            } else {
                ""
            };
            ViewLine {
                category: v.category.clone(),
                line: format!("{mark}{}", statement.trim()),
            }
        })
        .collect()
}

/// The lines `mode` and `gate` admit, in order, up to the first one that does
/// not fit `budget` characters, each counted as `- {line}` and joined by line
/// breaks.
pub(crate) fn gated_lines(
    lines: &[ViewLine],
    mode: InsightMode,
    gate: RecallGate,
    budget: usize,
) -> Vec<String> {
    let mut used = 0;
    lines
        .iter()
        .filter(|l| Category::parse(&l.category).is_some_and(|c| gate.allows_view(c, mode)))
        .enumerate()
        .take_while(|(i, l)| {
            used += usize::from(*i > 0) + "- ".len() + l.line.chars().count();
            used <= budget
        })
        .map(|(_, l)| l.line.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};
    use eros_engine_core::scope::{InsightMode, RecallGate};
    use eros_engine_core::views::{Confidence, Level};
    use eros_engine_store::user_view::LeveledView;
    use uuid::Uuid;

    use super::*;

    fn at(hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, hour, 0, 0).unwrap()
    }

    fn v(
        category: &str,
        statement: &str,
        level: Level,
        newest_hour: Option<u32>,
        created_hour: u32,
    ) -> LeveledView {
        LeveledView {
            id: Uuid::new_v4(),
            user_id: Uuid::nil(),
            category: category.into(),
            statement: statement.into(),
            created_at: at(created_hour),
            updated_at: at(created_hour),
            confidence: Some(Confidence {
                level,
                net: 1,
                scenes: 1,
                strong: 0,
            }),
            newest: newest_hour.map(at),
            scenes: vec![],
        }
    }

    fn l(category: &str, line: &str) -> ViewLine {
        ViewLine {
            category: category.into(),
            line: line.into(),
        }
    }

    fn gate(bond_tier: u8, chem_tier: u8) -> RecallGate {
        RecallGate {
            bond_tier,
            chem_tier,
        }
    }

    #[test]
    fn high_views_come_first_then_mid_each_newest_first() {
        let mut unread = v("values", "g", Level::High, Some(11), 0);
        unread.confidence = None;
        let views = [
            v("values", "a", Level::High, Some(3), 0),
            v("love", "d", Level::Mid, Some(1), 0),
            v("life", "c", Level::Mid, Some(9), 0),
            v("taste", "b", Level::High, Some(5), 0),
            v("world", "e", Level::Low, Some(10), 0),
            v("kink", "f", Level::Past, None, 0),
            unread,
        ];
        assert_eq!(
            injectable(&views),
            [
                l("taste", "b"),
                l("values", "a"),
                l("life", "似乎：c"),
                l("love", "似乎：d"),
            ]
        );
    }

    #[test]
    fn a_tie_goes_to_the_later_created_then_the_larger_id() {
        let views = [
            v("values", "早", Level::High, Some(3), 1),
            v("values", "晚", Level::High, Some(3), 2),
        ];
        assert_eq!(injectable(&views), [l("values", "晚"), l("values", "早")]);

        let mut small = v("values", "小", Level::High, Some(3), 1);
        small.id = Uuid::from_u128(1);
        let mut large = v("values", "大", Level::High, Some(3), 1);
        large.id = Uuid::from_u128(2);
        assert_eq!(
            injectable(&[small, large]),
            [l("values", "大"), l("values", "小")]
        );
    }

    #[test]
    fn a_statement_renders_on_one_line() {
        let views = [v("values", "  用户\n甲 ", Level::High, Some(3), 0)];
        assert_eq!(injectable(&views), [l("values", "用户 甲")]);
        let views = [v("values", "用户\r\n甲\r乙", Level::High, Some(3), 0)];
        assert_eq!(injectable(&views), [l("values", "用户 甲 乙")]);
    }

    #[test]
    fn the_gate_filters_before_the_budget_counts() {
        let lines = [
            l("kink", "甲甲甲甲甲甲甲甲"),
            l("values", "乙乙乙乙乙乙乙乙"),
        ];
        let kept = |mode, gate| gated_lines(&lines, mode, gate, 10);
        assert_eq!(kept(InsightMode::Full, gate(1, 4)), ["甲甲甲甲甲甲甲甲"]);
        assert_eq!(
            kept(InsightMode::Full, RecallGate::STRANGER),
            ["乙乙乙乙乙乙乙乙"]
        );
        assert_eq!(
            kept(InsightMode::Neutral, RecallGate::OPEN),
            ["乙乙乙乙乙乙乙乙"]
        );
        assert!(kept(InsightMode::Off, RecallGate::OPEN).is_empty());
        assert!(
            gated_lines(&[l("job", "丙")], InsightMode::Full, RecallGate::OPEN, 100).is_empty()
        );
    }

    #[test]
    fn the_list_ends_at_the_first_line_that_does_not_fit() {
        let kept = |lines: &[ViewLine], budget| {
            gated_lines(lines, InsightMode::Neutral, RecallGate::STRANGER, budget)
        };
        let eight = "事".repeat(8);
        let three = vec![l("values", &eight); 3];
        assert_eq!(kept(&three, 21), [eight.as_str(), eight.as_str()]);
        assert_eq!(kept(&three, 20), [eight.as_str()]);
        assert!(kept(&three, 0).is_empty());

        let long = [
            l("values", &eight),
            l("values", &"长".repeat(28)),
            l("values", &eight),
        ];
        assert_eq!(kept(&long, 25), [eight.as_str()]);

        let guess = format!("似乎：{eight}");
        let mid = [l("values", &guess)];
        assert_eq!(kept(&mid, 13), [guess.as_str()]);
        assert!(kept(&mid, 12).is_empty());
    }
}
