// SPDX-License-Identifier: AGPL-3.0-only
//! The relationship's own memory in the chat prompt (spec 2026-10-28
//! memory-2-dreaming-plus §6): the arc, the latest episodes and the journal
//! moments of one persona instance, loaded per 1:1 turn and rendered into
//! `[relationship_memories]`, under what the user told this persona about their
//! situation.

use chrono_tz::Tz;
use eros_engine_store::arc::{ArcRepo, ArcRow};
use eros_engine_store::episode::{EpisodeRepo, EpisodeRow};
use eros_engine_store::journal::{JournalRepo, JournalRow};
use eros_engine_store::memory::MemoryRepo;
use sqlx::PgPool;
use uuid::Uuid;

use crate::state::AppState;

/// Characters the arc, episodes, journal hits and raw rows of
/// `[relationship_memories]` may take (§6.2).
pub(crate) const RELATIONSHIP_MEMORIES_BUDGET_CHARS: usize = 1_200;
/// Characters the situation lines may take, outside the budget above.
pub(crate) const SITUATION_BUDGET_CHARS: usize = 600;
/// Characters the lines of `[limits]` may take.
pub(crate) const LIMITS_BUDGET_CHARS: usize = 400;
/// Rows read for a pinned list: a bullet line and its line break take at least
/// four characters, so 150 lines fill the largest budget.
const PINNED_READ_ROWS: i64 = 150;
/// Episodes rendered per turn, the newest by `ended_at`.
const RECENT_EPISODES: i64 = 3;
/// Journal rows recalled per turn by cosine over the turn's query embedding.
const JOURNAL_RECALL_K: i32 = 2;

/// Everything the relationship layer adds to a 1:1 turn beyond raw recall.
#[derive(Debug, Clone, Default)]
pub(crate) struct RelationshipContext {
    pub arc: Option<ArcRow>,
    /// Oldest first.
    pub episodes: Vec<EpisodeRow>,
    /// Nearest first.
    pub journal_hits: Vec<JournalRow>,
    /// The real-world rows that come back around, for the anniversary line.
    pub recurring: Vec<JournalRow>,
}

/// Load the relationship context of `instance_id`. `None` when the
/// relationship layer is off. Each read degrades on its own: a store error
/// leaves that part empty with a warn, since relationship memory must never
/// block a reply. The journal search reuses the turn's query embedding and is
/// skipped without one.
pub(crate) async fn load_relationship_context(
    state: &AppState,
    instance_id: Uuid,
    query_embedding: Option<&[f32]>,
    relationship_layer_on: bool,
) -> Option<RelationshipContext> {
    if !relationship_layer_on {
        return None;
    }
    let pool = &state.pool;
    let arc = ArcRepo { pool }
        .load(instance_id)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, instance_id = %instance_id, "relationship arc load failed; arc omitted");
            None
        });
    let episodes = EpisodeRepo { pool }
        .recent(instance_id, RECENT_EPISODES)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, instance_id = %instance_id, "relationship episodes load failed; episodes omitted");
            Vec::new()
        });
    let journal = JournalRepo { pool };
    let recurring = journal.recurring(instance_id).await.unwrap_or_else(|e| {
        tracing::warn!(error = %e, instance_id = %instance_id, "recurring journal load failed; anniversaries omitted");
        Vec::new()
    });
    let journal_hits = match query_embedding {
        Some(query) => journal
            .search(instance_id, query, JOURNAL_RECALL_K)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, instance_id = %instance_id, "journal search failed; journal recall omitted");
                Vec::new()
            }),
        None => Vec::new(),
    };
    let ctx = RelationshipContext {
        arc,
        episodes,
        journal_hits,
        recurring,
    };
    tracing::debug!(
        instance_id = %instance_id,
        arc = ctx.arc.is_some(),
        episodes = ctx.episodes.len(),
        journal_hits = ctx.journal_hits.len(),
        recurring = ctx.recurring.len(),
        "relationship context loaded"
    );
    Some(ctx)
}

/// The latest episodes of `instance_id` and nothing else: no arc, no journal
/// (spec 2026-11-12-chat-tone-emotional-design.md §4.3). `None` when the
/// relationship layer is off. A store error reads as no episode, with a warn.
pub(crate) async fn load_recent_episodes(
    state: &AppState,
    instance_id: Uuid,
    relationship_layer_on: bool,
) -> Option<RelationshipContext> {
    if !relationship_layer_on {
        return None;
    }
    let episodes = EpisodeRepo { pool: &state.pool }
        .recent(instance_id, RECENT_EPISODES)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, instance_id = %instance_id, "relationship episodes load failed; episodes omitted");
            Vec::new()
        });
    Some(RelationshipContext {
        episodes,
        ..Default::default()
    })
}

/// `rows`, newest first, as `- {row}` lines, one line each, the lines joined
/// by `\n` staying within `budget` characters. A blank row is skipped, and so
/// is a line that does not fit in what is left of the budget.
pub(crate) fn pinned_lines(rows: Vec<String>, budget: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut used = 0;
    for row in rows {
        let row = row.trim().replace("\r\n", " ").replace(['\n', '\r'], " ");
        if row.is_empty() {
            continue;
        }
        let line = format!("- {row}");
        let cost = line.chars().count() + usize::from(!lines.is_empty());
        if used + cost > budget {
            continue;
        }
        used += cost;
        lines.push(line);
    }
    lines
}

/// What the user told this persona about their situation, as pinned lines.
pub(crate) async fn situation_lines(
    pool: &PgPool,
    user_id: Uuid,
    instance_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    let rows = MemoryRepo { pool }
        .situation(user_id, instance_id, PINNED_READ_ROWS)
        .await?;
    Ok(pinned_lines(rows, SITUATION_BUDGET_CHARS))
}

/// The limits the user stated, to any of their personas, as pinned lines.
pub(crate) async fn limit_lines(pool: &PgPool, user_id: Uuid) -> Result<Vec<String>, sqlx::Error> {
    let rows = MemoryRepo { pool }
        .limits(user_id, PINNED_READ_ROWS)
        .await?;
    Ok(pinned_lines(rows, LIMITS_BUDGET_CHARS))
}

/// Render `[relationship_memories]`: the `situation` lines under their own
/// heading, outside `budget`, then the history of the relationship (§6.2).
///
/// `None` with no situation line and a context that adds nothing of its own:
/// the caller then renders the raw rows as it always has, unbudgeted,
/// placeholder included.
pub(crate) fn render_relationship_memories(
    situation: &[String],
    ctx: Option<&RelationshipContext>,
    raw: &[String],
    date_tz: Tz,
    budget: usize,
) -> Option<String> {
    let history = render_history(ctx, raw, date_tz, budget);
    if situation.is_empty() {
        return history;
    }
    let history = history.or_else(|| {
        let lines: Vec<String> = raw.iter().map(|f| format!("- {f}")).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    });
    let mut text = format!("他告诉过你的事：\n{}", situation.join("\n"));
    if let Some(history) = history {
        text.push('\n');
        text.push_str(&history);
    }
    Some(text)
}

/// The history of the relationship: the arc
/// paragraph (`{opening}\n{arc}`), then one `- {date}：{summary}` line per
/// episode (oldest first, dated by `started_at` in `date_tz`), then the
/// journal hits (`（扮演）` marks a roleplay row), then the raw recalled rows
/// as `- {raw}`, all joined by `\n`.
///
/// Over `budget` (characters of the joined text) lines go in this order:
/// episodes oldest first, then raw rows last first, then journal rows last
/// first. The arc paragraph always stays.
///
/// `None` when the context adds nothing of its own (no context, or one with
/// no arc row, episode or journal hit).
fn render_history(
    ctx: Option<&RelationshipContext>,
    raw: &[String],
    date_tz: Tz,
    budget: usize,
) -> Option<String> {
    let ctx =
        ctx.filter(|c| c.arc.is_some() || !c.episodes.is_empty() || !c.journal_hits.is_empty())?;
    let arc: Option<String> = ctx.arc.as_ref().and_then(|a| {
        let parts: Vec<&str> = [a.opening.as_str(), a.arc.as_str()]
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    });
    let mut episodes: Vec<String> = ctx
        .episodes
        .iter()
        .map(|e| {
            let day = e.started_at.with_timezone(&date_tz).format("%Y-%m-%d");
            format!("- {day}：{}", e.summary)
        })
        .collect();
    let mut journal: Vec<String> = ctx
        .journal_hits
        .iter()
        .map(|j| {
            let mark = if j.realm == "roleplay" {
                "（扮演）"
            } else {
                ""
            };
            format!("- {}{mark}：{}", j.occurred_on, j.summary)
        })
        .collect();
    let mut raw: Vec<String> = raw.iter().map(|f| format!("- {f}")).collect();

    loop {
        let text = arc
            .iter()
            .chain(&episodes)
            .chain(&journal)
            .chain(&raw)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        if text.chars().count() <= budget {
            return (!text.is_empty()).then_some(text);
        }
        if !episodes.is_empty() {
            episodes.remove(0);
        } else if !raw.is_empty() {
            raw.pop();
        } else if !journal.is_empty() {
            journal.pop();
        } else {
            // Only the arc is left.
            return Some(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, NaiveDate, TimeZone, Utc};

    fn arc_row(opening: &str, arc: &str) -> ArcRow {
        ArcRow {
            instance_id: Uuid::nil(),
            opening: opening.into(),
            arc: arc.into(),
            previous_arc: None,
            folded_through: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn episode(started_at: DateTime<Utc>, summary: &str) -> EpisodeRow {
        EpisodeRow {
            id: Uuid::new_v4(),
            instance_id: Uuid::nil(),
            summary: summary.into(),
            started_at,
            ended_at: started_at,
            first_message_id: None,
            last_message_id: None,
            folded: false,
            generation_id: None,
            created_at: started_at,
        }
    }

    fn journal(occurred_on: NaiveDate, realm: &str, summary: &str) -> JournalRow {
        JournalRow {
            id: Uuid::new_v4(),
            instance_id: Uuid::nil(),
            occurred_on,
            kind: "moment".into(),
            realm: realm.into(),
            summary: summary.into(),
            source: "llm".into(),
            message_id: None,
            affinity_event_id: None,
            dedup_key: None,
            due_on: None,
            recurrence: "none".into(),
            created_at: Utc::now(),
        }
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn render_orders_arc_episodes_journal_raw() {
        let ctx = RelationshipContext {
            arc: Some(arc_row("在咖啡店认识", "后来常常聊到深夜")),
            episodes: vec![
                // 20:00 UTC is already the next day in Taipei.
                episode(
                    Utc.with_ymd_and_hms(2026, 10, 11, 20, 0, 0).unwrap(),
                    "一起挑了猫粮",
                ),
                episode(
                    Utc.with_ymd_and_hms(2026, 10, 20, 3, 0, 0).unwrap(),
                    "吵了一架又和好",
                ),
            ],
            journal_hits: vec![journal(day(2026, 8, 15), "real", "第一次送花")],
            recurring: vec![],
        };
        let raw = vec!["用户：今天好累".to_string(), "一起看过电影".to_string()];
        let text = render_relationship_memories(
            &[],
            Some(&ctx),
            &raw,
            chrono_tz::Asia::Taipei,
            RELATIONSHIP_MEMORIES_BUDGET_CHARS,
        );
        assert_eq!(
            text.as_deref(),
            Some(
                "在咖啡店认识\n后来常常聊到深夜\n\
                 - 2026-10-12：一起挑了猫粮\n\
                 - 2026-10-20：吵了一架又和好\n\
                 - 2026-08-15：第一次送花\n\
                 - 用户：今天好累\n\
                 - 一起看过电影"
            )
        );

        // A blank opening leaves the arc alone on its paragraph.
        let ctx = RelationshipContext {
            arc: Some(arc_row("  ", "后来常常聊到深夜")),
            ..Default::default()
        };
        assert_eq!(
            render_relationship_memories(&[], Some(&ctx), &[], chrono_tz::UTC, 1_200).as_deref(),
            Some("后来常常聊到深夜")
        );
    }

    #[test]
    fn render_marks_roleplay_journal() {
        let ctx = RelationshipContext {
            journal_hits: vec![
                journal(day(2026, 8, 15), "roleplay", "在城堡里求婚"),
                journal(day(2026, 9, 1), "real", "说好一起去海边"),
            ],
            ..Default::default()
        };
        assert_eq!(
            render_relationship_memories(&[], Some(&ctx), &[], chrono_tz::UTC, 1_200).as_deref(),
            Some("- 2026-08-15（扮演）：在城堡里求婚\n- 2026-09-01：说好一起去海边")
        );
    }

    #[test]
    fn render_budget_drops_episodes_then_raw_then_journal_never_arc() {
        // Paragraph 99 + 1 + 800 = 900 chars; episode lines 213, journal
        // lines 73, raw lines 102.
        let opening = "o".repeat(99);
        let arc = "a".repeat(800);
        let ctx = RelationshipContext {
            arc: Some(arc_row(&opening, &arc)),
            episodes: (1..=3)
                .map(|d| {
                    episode(
                        Utc.with_ymd_and_hms(2026, 10, d, 12, 0, 0).unwrap(),
                        &d.to_string().repeat(200),
                    )
                })
                .collect(),
            journal_hits: vec![
                journal(day(2026, 8, 1), "real", &"j".repeat(60)),
                journal(day(2026, 8, 2), "real", &"k".repeat(60)),
            ],
            recurring: vec![],
        };
        let raw: Vec<String> = ["x", "y", "z"].iter().map(|c| c.repeat(100)).collect();
        let paragraph = format!("{opening}\n{arc}");
        let j1 = format!("- 2026-08-01：{}", "j".repeat(60));
        let j2 = format!("- 2026-08-02：{}", "k".repeat(60));
        let r1 = format!("- {}", "x".repeat(100));
        let r2 = format!("- {}", "y".repeat(100));
        let r3 = format!("- {}", "z".repeat(100));
        let render =
            |budget| render_relationship_memories(&[], Some(&ctx), &raw, chrono_tz::UTC, budget);

        // 1,999 chars in all. The two oldest episodes go first; the newest
        // stays.
        let ep3 = format!("- 2026-10-03：{}", "3".repeat(200));
        assert_eq!(
            render(1_600).as_deref(),
            Some(
                [paragraph.as_str(), &ep3, &j1, &j2, &r1, &r2, &r3]
                    .join("\n")
                    .as_str()
            )
        );

        // Every episode goes, then the last two raw rows.
        let survivors = [paragraph.as_str(), &j1, &j2, &r1].join("\n");
        assert_eq!(survivors.chars().count(), 1_151);
        assert_eq!(
            render(RELATIONSHIP_MEMORIES_BUDGET_CHARS).as_deref(),
            Some(survivors.as_str())
        );

        // Tighter: the raw rows run out, then the journal goes last first.
        assert_eq!(
            render(1_100).as_deref(),
            Some([paragraph.as_str(), &j1, &j2].join("\n").as_str())
        );
        assert_eq!(
            render(1_000).as_deref(),
            Some([paragraph.as_str(), &j1].join("\n").as_str())
        );

        // The arc stays even over budget.
        assert_eq!(render(10).as_deref(), Some(paragraph.as_str()));
    }

    #[test]
    fn render_none_when_empty() {
        assert_eq!(
            render_relationship_memories(&[], None, &[], chrono_tz::UTC, 1_200),
            None
        );
        let empty = RelationshipContext::default();
        assert_eq!(
            render_relationship_memories(&[], Some(&empty), &[], chrono_tz::UTC, 1_200),
            None
        );

        // Raw rows with nothing from the context are left to the caller's
        // plain rendering, whatever their length; recurring rows add nothing
        // to this block.
        let raw = vec!["x".repeat(2_000)];
        let recurring_only = RelationshipContext {
            recurring: vec![journal(day(2026, 8, 1), "real", "第一次见面")],
            ..Default::default()
        };
        for ctx in [None, Some(&empty), Some(&recurring_only)] {
            assert_eq!(
                render_relationship_memories(&[], ctx, &raw, chrono_tz::UTC, 1_200),
                None
            );
        }
    }

    #[test]
    fn pinned_lines_keep_the_newest_that_fit() {
        let rows = |n: usize| vec!["事".repeat(10); n];
        let line = format!("- {}", "事".repeat(10));
        assert_eq!(pinned_lines(rows(3), 25), vec![line.clone(); 2]);
        assert_eq!(pinned_lines(rows(3), 24), vec![line.clone()]);
        let lines = pinned_lines(rows(60), 600);
        assert_eq!(lines.len(), 46);
        assert_eq!(lines.join("\n").chars().count(), 597);

        // A line that does not fit is left out.
        assert_eq!(
            pinned_lines(vec!["x".repeat(700), "y".into()], 600),
            ["- y"]
        );
        // A line break becomes a space; a blank row is skipped.
        assert_eq!(
            pinned_lines(vec!["  多\n行  ".into(), " \n ".into(), "后".into()], 600),
            ["- 多 行", "- 后"]
        );
    }

    #[test]
    fn a_line_over_the_budget_is_skipped_and_older_lines_still_render() {
        for (budget, newest) in [(LIMITS_BUDGET_CHARS, 500), (SITUATION_BUDGET_CHARS, 700)] {
            let rows = vec!["长".repeat(newest), "较早".into(), "更早".into()];
            assert_eq!(
                pinned_lines(rows, budget),
                ["- 较早", "- 更早"],
                "budget {budget}"
            );
        }
    }

    fn situation() -> Vec<String> {
        vec!["- 在医院上夜班".into(), "- 妈妈住院了".into()]
    }

    #[test]
    fn the_situation_group_leads_the_block() {
        let ctx = RelationshipContext {
            arc: Some(arc_row("在咖啡店认识", "后来常常聊到深夜")),
            episodes: vec![
                episode(
                    Utc.with_ymd_and_hms(2026, 10, 11, 20, 0, 0).unwrap(),
                    "一起挑了猫粮",
                ),
                episode(
                    Utc.with_ymd_and_hms(2026, 10, 20, 3, 0, 0).unwrap(),
                    "吵了一架又和好",
                ),
            ],
            journal_hits: vec![journal(day(2026, 8, 15), "real", "第一次送花")],
            recurring: vec![],
        };
        let raw = vec!["用户：今天好累".to_string(), "一起看过电影".to_string()];
        assert_eq!(
            render_relationship_memories(
                &situation(),
                Some(&ctx),
                &raw,
                chrono_tz::Asia::Taipei,
                RELATIONSHIP_MEMORIES_BUDGET_CHARS,
            )
            .as_deref(),
            Some(
                "他告诉过你的事：\n- 在医院上夜班\n- 妈妈住院了\n\
                 在咖啡店认识\n后来常常聊到深夜\n\
                 - 2026-10-12：一起挑了猫粮\n\
                 - 2026-10-20：吵了一架又和好\n\
                 - 2026-08-15：第一次送花\n\
                 - 用户：今天好累\n\
                 - 一起看过电影"
            )
        );
    }

    #[test]
    fn the_situation_group_is_outside_the_blocks_budget() {
        let opening = "o".repeat(99);
        let arc = "a".repeat(800);
        let ctx = RelationshipContext {
            arc: Some(arc_row(&opening, &arc)),
            episodes: (1..=3)
                .map(|d| {
                    episode(
                        Utc.with_ymd_and_hms(2026, 10, d, 12, 0, 0).unwrap(),
                        &d.to_string().repeat(200),
                    )
                })
                .collect(),
            journal_hits: vec![
                journal(day(2026, 8, 1), "real", &"j".repeat(60)),
                journal(day(2026, 8, 2), "real", &"k".repeat(60)),
            ],
            recurring: vec![],
        };
        let raw: Vec<String> = ["x", "y", "z"].iter().map(|c| c.repeat(100)).collect();
        let situation = vec![format!("- {}", "事".repeat(58)); 9];
        let survivors = [
            format!("{opening}\n{arc}"),
            format!("- 2026-08-01：{}", "j".repeat(60)),
            format!("- 2026-08-02：{}", "k".repeat(60)),
            format!("- {}", "x".repeat(100)),
        ]
        .join("\n");
        assert_eq!(survivors.chars().count(), 1_151);
        assert_eq!(
            render_relationship_memories(&situation, Some(&ctx), &raw, chrono_tz::UTC, 1_200),
            Some(format!(
                "他告诉过你的事：\n{}\n{survivors}",
                situation.join("\n")
            ))
        );
    }

    #[test]
    fn the_situation_group_renders_without_a_context() {
        let one = vec!["- 在医院上夜班".to_string()];
        let render = |situation: &[String], ctx, raw: &[String]| {
            render_relationship_memories(situation, ctx, raw, chrono_tz::UTC, 1_200)
        };
        assert_eq!(
            render(&one, None, &[]).as_deref(),
            Some("他告诉过你的事：\n- 在医院上夜班")
        );
        let raw = vec!["x".repeat(2_000)];
        assert_eq!(
            render(&one, None, &raw),
            Some(format!("他告诉过你的事：\n- 在医院上夜班\n- {}", raw[0]))
        );

        let empty = RelationshipContext::default();
        assert_eq!(render(&[], None, &[]), None);
        assert_eq!(render(&[], Some(&empty), &[]), None);
        assert_eq!(render(&[], Some(&empty), &raw), None);
    }
}
