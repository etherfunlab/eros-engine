// SPDX-License-Identifier: AGPL-3.0-only
//! The views group at the head of `[user_profile]` (spec
//! 2026-12-24-insight-3-0-views-design.md §9.1): how the user regards people
//! and things, one line each. The level behind each line is computed when the
//! view is read and is not stored. The group's header tells the model not to
//! recite a view or agree because of one. A deployment may narrow what a
//! persona reads to the views its sources give it, and show each chosen line
//! only by chance (spec
//! 2026-12-26-injection-by-chance-and-view-sources-design.md §5.3, §5.4).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use eros_engine_core::affinity::Affinity;
use eros_engine_core::chance::{shows, CHEM_RUNGS};
use eros_engine_core::scope::{InsightMode, RecallGate};
use eros_engine_core::views::{Category, Level, Rule, Stance};
use eros_engine_store::user_view::{LeveledView, UserViewRepo};
use rand::Rng;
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

/// Who is reading the views: a persona, and the group session it is replying
/// in when it is a seat.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reader {
    pub instance_id: Uuid,
    pub group_session: Option<Uuid>,
}

/// Whether `view` is eligible for `reader` (spec
/// 2026-12-26-injection-by-chance-and-view-sources-design.md §5.3): the reader
/// is one of its supporting sources, or it has at least `min_sources` of them.
pub(crate) fn eligible(view: &LeveledView, reader: Reader, min_sources: u32) -> bool {
    // A scene names an instance or a group session, never both.
    let sources: HashSet<(Option<Uuid>, Option<Uuid>)> = view
        .scenes
        .iter()
        .filter(|s| s.stance == Stance::Support)
        .map(|s| (s.instance_id, s.session_id))
        .collect();
    sources.len() >= min_sources as usize
        || sources.contains(&(Some(reader.instance_id), None))
        || reader
            .group_session
            .is_some_and(|g| sources.contains(&(None, Some(g))))
}

/// The views group of a turn.
#[derive(Debug, Default)]
pub(crate) struct ViewGroup {
    pub lines: Vec<String>,
    /// Lines were chosen before the roll, kept or not.
    pub chosen: bool,
}

/// Rolls each chosen line once; a line that loses is removed. Returns the
/// lines kept.
pub(crate) fn roll_lines<T>(
    mut lines: Vec<T>,
    probability: f64,
    mut roll: impl FnMut() -> f64,
) -> Vec<T> {
    lines.retain(|_| shows(probability, roll()));
    lines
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

/// The text of [`chosen_lines`].
pub(crate) fn gated_lines(
    lines: &[ViewLine],
    mode: InsightMode,
    gate: RecallGate,
    budget: usize,
) -> Vec<String> {
    chosen_lines(lines, mode, gate, budget)
        .into_iter()
        .map(|l| l.line.clone())
        .collect()
}

/// The lines `mode` and `gate` admit, taken by category in turn, within
/// `budget` characters, each counted as `- {line}` and joined by line breaks
/// (spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
/// §5.3). Round n takes the nth line of each category, in the order those
/// lines come in `lines`. The result is in the order taken. A line that does
/// not fit in what is left of the budget is left out.
pub(crate) fn chosen_lines(
    lines: &[ViewLine],
    mode: InsightMode,
    gate: RecallGate,
    budget: usize,
) -> Vec<&ViewLine> {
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
        kept.push(l);
    }
    kept
}

/// [`injectable`] over the user's views, levelled under `rule`; with
/// `sources`, over those eligible for that reader at that `min_sources`. Also
/// returns how many views it read them from.
pub(crate) async fn load_view_lines(
    pool: &PgPool,
    user_id: Uuid,
    rule: &Rule,
    sources: Option<(Reader, u32)>,
) -> Result<(Vec<ViewLine>, usize), sqlx::Error> {
    let mut views = UserViewRepo { pool }.read(user_id, Some(rule)).await?;
    if let Some((reader, min_sources)) = sources {
        views.retain(|v| eligible(v, reader, min_sources));
    }
    Ok((injectable(&views), views.len()))
}

/// The views group of a chat turn. Empty, with no query, when views are off or
/// `mode` is `Off`; a failed read is empty too. With
/// `[tasks.view_extraction.injection]`, the lines come from the views eligible
/// for `reader`, and each is rolled by the chemistry tier and goodwill of
/// `affinity` (spec 2026-12-26-injection-by-chance-and-view-sources-design.md
/// §5.3, §5.4).
pub(crate) async fn chat_view_lines(
    state: &AppState,
    user_id: Uuid,
    mode: InsightMode,
    gate: RecallGate,
    reader: Reader,
    affinity: &Affinity,
) -> ViewGroup {
    let Some(settings) = state.model_config.view_settings() else {
        return ViewGroup::default();
    };
    if mode == InsightMode::Off {
        return ViewGroup::default();
    }
    let injection = settings.injection;
    let sources = injection.map(|i| (reader, i.min_sources));
    let (loaded, eligible) = load_view_lines(&state.pool, user_id, &settings.rule, sources)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, user_id = %user_id, "views load failed; views omitted");
            (Vec::new(), 0)
        });
    let mut lines = gated_lines(&loaded, mode, gate, settings.prompt_chars as usize);
    let chosen = lines.len();
    let probability = injection.map(|i| {
        i.chance
            .at(&CHEM_RUNGS, affinity.chem_tier_signed(), affinity.goodwill)
    });
    if let Some(probability) = probability {
        lines = roll_lines(lines, probability, || rand::thread_rng().gen::<f64>());
    }
    // `eligible` counts every view that passes the source rule, whatever its
    // level, and `loaded` the injectable lines among them, so `eligible` can
    // exceed `loaded`.
    match probability {
        Some(probability) => tracing::info!(
            loaded = loaded.len(),
            eligible,
            chosen,
            kept = lines.len(),
            probability,
            "views read"
        ),
        None => tracing::debug!(loaded = loaded.len(), kept = lines.len(), "views read"),
    }
    ViewGroup {
        lines,
        chosen: chosen > 0,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use chrono::{DateTime, TimeZone, Utc};
    use eros_engine_core::affinity::Affinity;
    use eros_engine_core::scope::{InsightMode, RecallGate};
    use eros_engine_core::views::{Confidence, Level, Stance, Strength};
    use eros_engine_store::user_view::{LeveledView, Scene};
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
    /// its newest piece at `newest`, supported by personas of its own.
    pub(crate) async fn seed_view(
        pool: &PgPool,
        user: Uuid,
        category: &str,
        statement: &str,
        level: Level,
        newest: DateTime<Utc>,
    ) -> Uuid {
        let view = insert_view(pool, user, category, statement, newest).await;
        let earlier = newest - chrono::Duration::days(1);
        let (personas, times, strength) = match level {
            Level::High => (2, vec![earlier, newest], "strong"),
            Level::Mid => (1, vec![newest], "stated"),
            Level::Low => (1, vec![newest], "weak"),
            Level::Past => (0, vec![], "weak"),
        };
        for _ in 0..personas {
            let instance = seed_persona_instance(pool, user).await;
            let session = seed_session_of(pool, user, instance).await;
            support(pool, view, session, &times, strength).await;
        }
        view
    }

    async fn insert_view(
        pool: &PgPool,
        user: Uuid,
        category: &str,
        statement: &str,
        at: DateTime<Utc>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.user_views (user_id, category, statement, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $4) RETURNING id",
        )
        .bind(user)
        .bind(category)
        .bind(statement)
        .bind(at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn seed_session_of(pool: &PgPool, user: Uuid, instance: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user)
        .bind(instance)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Supporting evidence for `view` from `session`, one piece at each of
    /// `times`.
    pub(crate) async fn support(
        pool: &PgPool,
        view: Uuid,
        session: Uuid,
        times: &[DateTime<Utc>],
        strength: &str,
    ) {
        for sent_at in times {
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
            load_view_lines(&pool, user, &rule, None).await.unwrap().0,
            [
                l("values", "用户看重说到做到"),
                l("life", "似乎：用户觉得工作只是谋生"),
            ]
        );
    }

    /// A reader of its own and an affinity at chemistry tier 1.
    async fn read_chat(
        state: &AppState,
        user: Uuid,
        mode: InsightMode,
        gate: RecallGate,
    ) -> ViewGroup {
        let reader = Reader {
            instance_id: Uuid::new_v4(),
            group_session: None,
        };
        chat_view_lines(state, user, mode, gate, reader, &Affinity::unrecorded()).await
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
            read_chat(&without, user, InsightMode::Neutral, RecallGate::STRANGER)
                .await
                .lines
                .is_empty()
        );
        let with = views_state(pool);
        assert!(read_chat(&with, user, InsightMode::Off, RecallGate::OPEN)
            .await
            .lines
            .is_empty());
        assert_eq!(
            read_chat(&with, user, InsightMode::Neutral, RecallGate::STRANGER)
                .await
                .lines,
            ["用户看重说到做到"]
        );
    }

    /// `views_state` where two scenes read `high`, so one persona can hold a
    /// view there, with `[tasks.view_extraction.injection]` as `injection`'s
    /// `base_max`, `min_sources` 3.
    fn sources_state(pool: PgPool, injection: Option<f64>) -> AppState {
        let table = injection.map_or_else(String::new, |base_max| {
            format!(
                "[tasks.view_extraction.injection]\n\
                 base_max = {base_max:?}\nlift_max = 0.0\nmin_sources = 3\n"
            )
        });
        let toml = views_toml(&table).replace("high_from = 4", "high_from = 2");
        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&toml).unwrap(),
        );
        state
    }

    /// Spec 2026-12-26-injection-by-chance-and-view-sources-design.md §5.3,
    /// §5.4.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn chat_reads_a_view_by_its_sources_and_by_chance(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = seed_persona_instance(&pool, user).await;
        let b = seed_persona_instance(&pool, user).await;
        let view = insert_view(&pool, user, "values", "用户看重说到做到", on(5)).await;
        let session = seed_session_of(&pool, user, a).await;
        support(&pool, view, session, &[on(4), on(5)], "strong").await;

        let mut affinity = Affinity::unrecorded();
        affinity.intimacy = 1.0;
        affinity.tension = 1.0;
        assert_eq!(affinity.chem_tier_signed(), 5);

        let line = vec!["用户看重说到做到".to_string()];
        let none: Vec<String> = Vec::new();
        for (injection, instance_id, lines, chosen) in [
            (Some(1.0), a, &line, true),
            (Some(1.0), b, &none, false),
            (Some(0.0), a, &none, true),
            (None, a, &line, true),
            (None, b, &line, true),
        ] {
            let reader = Reader {
                instance_id,
                group_session: None,
            };
            let got = chat_view_lines(
                &sources_state(pool.clone(), injection),
                user,
                InsightMode::Neutral,
                RecallGate::STRANGER,
                reader,
                &affinity,
            )
            .await;
            let case = format!("{injection:?} a={}", instance_id == a);
            assert_eq!(&got.lines, lines, "{case}");
            assert_eq!(got.chosen, chosen, "{case}");
        }
    }

    fn scene(instance: Option<Uuid>, session: Option<Uuid>, day: u32, stance: Stance) -> Scene {
        Scene {
            instance_id: instance,
            session_id: session,
            day: on(day).date_naive(),
            stance,
            strength: Strength::Strong,
        }
    }

    /// Spec 2026-12-26-injection-by-chance-and-view-sources-design.md §5.3.
    #[test]
    fn a_view_is_eligible_by_its_sources() {
        let [a, b, c, d, g] = [1, 2, 3, 4, 5].map(Uuid::from_u128);
        let one = |id| scene(Some(id), None, 1, Stance::Support);
        let group = scene(None, Some(g), 1, Stance::Support);
        let seen = |scenes: Vec<Scene>, instance_id, group_session, min| {
            let mut view = v("values", "甲", Level::High, Some(1), 0);
            view.scenes = scenes;
            let reader = Reader {
                instance_id,
                group_session,
            };
            eligible(&view, reader, min)
        };

        // Support from A only.
        assert!(seen(vec![one(a)], a, None, 3));
        assert!(!seen(vec![one(a)], b, None, 3));
        assert!(seen(vec![one(a)], b, None, 1));
        // Support from A, B and C.
        let three = vec![one(a), one(b), one(c)];
        assert!(seen(three.clone(), d, None, 3));
        assert!(!seen(three, d, None, 4));
        // Three days of A are one source.
        let days = [1, 2, 3].map(|day| scene(Some(a), None, day, Stance::Support));
        assert!(!seen(days.to_vec(), b, None, 3));
        assert!(!seen(days.to_vec(), b, None, 2));
        // The opposing side is no source.
        let split = vec![one(a), scene(Some(b), None, 1, Stance::Oppose)];
        assert!(!seen(split.clone(), b, None, 3));
        assert!(!seen(split, c, None, 2));
        // A group session is a source a seat of it was among.
        assert!(seen(vec![group.clone()], a, Some(g), 3));
        assert!(!seen(vec![group.clone()], a, None, 3));
        assert!(!seen(vec![group.clone()], a, Some(d), 3));
        // And counts as one source.
        assert!(seen(vec![group, one(b), one(c)], d, None, 3));
    }

    #[test]
    fn roll_lines_keeps_the_winners_in_order() {
        let lines = || vec!["甲".to_string(), "乙".into(), "丙".into()];
        let mut rolls = [0.9, 0.1, 0.2].into_iter();
        assert_eq!(
            roll_lines(lines(), 0.5, || rolls.next().unwrap()),
            ["乙", "丙"]
        );
        assert!(roll_lines(lines(), 0.0, || 0.0).is_empty());
        assert_eq!(roll_lines(lines(), 1.0, || 0.999), lines());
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
        let chosen = chosen_lines(&lines, InsightMode::Full, gate(5, 5), 1000);
        assert_eq!(
            chosen.iter().map(|l| l.line.as_str()).collect::<Vec<_>>(),
            all
        );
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
