// SPDX-License-Identifier: AGPL-3.0-only
//! The views group at the head of `[user_profile]` (spec
//! 2026-12-24-insight-3-0-views-design.md §9.1): how the user regards people
//! and things, one line each. The level behind each line is computed when the
//! view is read and is not stored. The group's header tells the model not to
//! recite a view or agree because of one.

use std::cmp::Reverse;
use std::collections::HashMap;

use eros_engine_core::scope::{InsightMode, RecallGate};
use eros_engine_core::views::{Category, Level, Rule};
use eros_engine_store::user_view::{LeveledView, UserViewRepo};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::prompt::VIEWS_GUESS_MARK;
use crate::state::AppState;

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

/// The lines `mode` and `gate` admit, taken by category in turn, within
/// `budget` characters, each counted as `- {line}` and joined by line breaks
/// (spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
/// §5.3). Round n takes the nth line of each category, in the order those
/// lines come in `lines`. The result is in the order taken. A line that does
/// not fit in what is left of the budget is left out.
pub(crate) fn gated_lines(
    lines: &[ViewLine],
    mode: InsightMode,
    gate: RecallGate,
    budget: usize,
) -> Vec<String> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut turns: Vec<(usize, &ViewLine)> = lines
        .iter()
        .filter(|l| Category::parse(&l.category).is_some_and(|c| gate.allows_view(c, mode)))
        .map(|l| {
            let taken = seen.entry(&l.category).or_default();
            *taken += 1;
            (*taken, l)
        })
        .collect();
    // Stable: a round keeps the input order.
    turns.sort_by_key(|&(round, _)| round);

    let mut kept = Vec::new();
    let mut used = 0;
    for (_, l) in turns {
        let cost = usize::from(!kept.is_empty()) + "- ".len() + l.line.chars().count();
        if used + cost > budget {
            continue;
        }
        used += cost;
        kept.push(l.line.clone());
    }
    kept
}

/// [`injectable`] over the user's views, levelled under `rule`.
pub(crate) async fn load_view_lines(
    pool: &PgPool,
    user_id: Uuid,
    rule: &Rule,
) -> Result<Vec<ViewLine>, sqlx::Error> {
    let views = UserViewRepo { pool }.read(user_id, Some(rule)).await?;
    Ok(injectable(&views))
}

/// The views group of a chat turn. Empty, with no query, when views are off or
/// `mode` is `Off`; a failed read is empty too.
pub(crate) async fn chat_view_lines(
    state: &AppState,
    user_id: Uuid,
    mode: InsightMode,
    gate: RecallGate,
) -> Vec<String> {
    let Some(settings) = state.model_config.view_settings() else {
        return Vec::new();
    };
    if mode == InsightMode::Off {
        return Vec::new();
    }
    let loaded = load_view_lines(&state.pool, user_id, &settings.rule)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, user_id = %user_id, "views load failed; views omitted");
            Vec::new()
        });
    let kept = gated_lines(&loaded, mode, gate, settings.prompt_chars as usize);
    tracing::debug!(loaded = loaded.len(), kept = kept.len(), "views read");
    kept
}

#[cfg(test)]
pub(crate) mod tests {
    use chrono::{DateTime, TimeZone, Utc};
    use eros_engine_core::scope::{InsightMode, RecallGate};
    use eros_engine_core::views::{Confidence, Level};
    use eros_engine_store::user_view::LeveledView;
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::*;
    use crate::pipeline::view_extraction::tests::views_toml;
    use crate::routes::companion::testutil::seed_persona_instance;
    use crate::state::AppState;

    /// `test_state` with the `[tasks.view_extraction]` of `views_toml`.
    pub(crate) fn views_state(pool: PgPool) -> AppState {
        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&views_toml("")).unwrap(),
        );
        state
    }

    /// A view of `user` that reads at `level` under the rule of `views_toml`,
    /// its newest piece at `newest`.
    pub(crate) async fn seed_view(
        pool: &PgPool,
        user: Uuid,
        category: &str,
        statement: &str,
        level: Level,
        newest: DateTime<Utc>,
    ) -> Uuid {
        let view: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.user_views (user_id, category, statement, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $4) RETURNING id",
        )
        .bind(user)
        .bind(category)
        .bind(statement)
        .bind(newest)
        .fetch_one(pool)
        .await
        .unwrap();
        let earlier = newest - chrono::Duration::days(1);
        let (personas, times, strength) = match level {
            Level::High => (2, vec![earlier, newest], "strong"),
            Level::Mid => (1, vec![newest], "stated"),
            Level::Low => (1, vec![newest], "weak"),
            Level::Past => (0, vec![], "weak"),
        };
        for _ in 0..personas {
            let instance = seed_persona_instance(pool, user).await;
            let session: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_sessions (user_id, instance_id) \
                 VALUES ($1, $2) RETURNING id",
            )
            .bind(user)
            .bind(instance)
            .fetch_one(pool)
            .await
            .unwrap();
            for sent_at in &times {
                let message: Uuid = sqlx::query_scalar(
                    "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                     VALUES ($1, 'user', '话', $2) RETURNING id",
                )
                .bind(session)
                .bind(sent_at)
                .fetch_one(pool)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO engine.user_view_evidence (view_id, message_id, stance, strength) \
                     VALUES ($1, $2, 'support', $3)",
                )
                .bind(view)
                .bind(message)
                .bind(strength)
                .execute(pool)
                .await
                .unwrap();
            }
        }
        view
    }

    fn on(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_loader_reads_levels_from_the_evidence(pool: PgPool) {
        let user = Uuid::new_v4();
        for (category, statement, level, day) in [
            ("values", "用户看重说到做到", Level::High, 5),
            ("life", "用户觉得工作只是谋生", Level::Mid, 6),
            ("taste", "用户喜欢冷色调", Level::Low, 7),
            ("world", "用户不信命", Level::Past, 8),
        ] {
            seed_view(&pool, user, category, statement, level, on(day)).await;
        }
        let rule = views_state(pool.clone())
            .model_config
            .view_settings()
            .unwrap()
            .rule;
        assert_eq!(
            load_view_lines(&pool, user, &rule).await.unwrap(),
            [
                l("values", "用户看重说到做到"),
                l("life", "似乎：用户觉得工作只是谋生"),
            ]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn chat_reads_no_view_without_the_section_or_with_the_scope_off(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_view(
            &pool,
            user,
            "values",
            "用户看重说到做到",
            Level::High,
            on(5),
        )
        .await;

        let without = crate::routes::companion::test_state(pool.clone());
        assert!(
            chat_view_lines(&without, user, InsightMode::Neutral, RecallGate::STRANGER)
                .await
                .is_empty()
        );
        let with = views_state(pool);
        assert!(
            chat_view_lines(&with, user, InsightMode::Off, RecallGate::OPEN)
                .await
                .is_empty()
        );
        assert_eq!(
            chat_view_lines(&with, user, InsightMode::Neutral, RecallGate::STRANGER).await,
            ["用户看重说到做到"]
        );
    }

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
    fn a_line_that_does_not_fit_is_left_out() {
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
        assert_eq!(kept(&long, 25), [eight.as_str(), eight.as_str()]);
        assert_eq!(kept(&long, 20), [eight.as_str()]);
        // A first line that does not fit costs the next no separator.
        assert_eq!(kept(&long[1..], 10), [eight.as_str()]);

        let guess = format!("似乎：{eight}");
        let mid = [l("values", &guess)];
        assert_eq!(kept(&mid, 13), [guess.as_str()]);
        assert!(kept(&mid, 12).is_empty());
    }

    /// Spec 2026-12-26 §5.3.
    #[test]
    fn lines_are_taken_by_category_in_turn() {
        // input order (what `injectable` gives): kink 甲, kink 乙, love 丙, kink 丁, life 戊, love 己
        let lines = [
            l("kink", "甲"),
            l("kink", "乙"),
            l("love", "丙"),
            l("kink", "丁"),
            l("life", "戊"),
            l("love", "己"),
        ];
        let all = gated_lines(&lines, InsightMode::Full, gate(5, 5), 1000);
        // round 1: 甲 丙 戊 (each category's first, in input order); round 2: 乙 己; round 3: 丁
        assert_eq!(all, ["甲", "丙", "戊", "乙", "己", "丁"]);
        // each line costs 3 ("- " + 1) and 1 for the break after the first: 3 lines fit in 11
        assert_eq!(
            gated_lines(&lines, InsightMode::Full, gate(5, 5), 11),
            ["甲", "丙", "戊"]
        );
        // one category keeps the input order
        assert_eq!(
            gated_lines(&lines[..2], InsightMode::Full, gate(5, 5), 1000),
            ["甲", "乙"]
        );
        assert!(gated_lines(&[], InsightMode::Full, gate(5, 5), 1000).is_empty());
    }

    #[test]
    fn a_line_that_does_not_fit_gives_way_to_a_later_round() {
        let lines = [l("kink", "甲甲甲甲甲甲"), l("kink", "乙"), l("love", "丙")];
        // budget 7: 甲×6 costs 8 and is skipped, 丙 costs 3, 乙 costs 4
        assert_eq!(
            gated_lines(&lines, InsightMode::Full, gate(5, 5), 7),
            ["丙", "乙"]
        );
    }

    #[test]
    fn a_gated_category_takes_no_turn() {
        let lines = [l("kink", "甲"), l("kink", "乙"), l("life", "丙")];
        // chemistry 3: no kink
        assert_eq!(
            gated_lines(&lines, InsightMode::Full, gate(5, 3), 1000),
            ["丙"]
        );
    }
}
