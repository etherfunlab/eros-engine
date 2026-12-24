// SPDX-License-Identifier: AGPL-3.0-only
//! What the user keeps asking for with action buttons, counted (spec
//! 2026-12-23-action-press-counts-design.md).
//!
//! One scan window shows most repeated actions once, so a model asked to find
//! a habit there guesses from a single press. The presses are stored on the
//! user's messages and counted here into lines of numbers, worded by a
//! template. The reader of views takes them, and may cite a line and so the
//! presses behind it. The window is the last 60 days, or the time since the
//! owner last deleted a view, whichever is shorter. Nothing is stored here.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use uuid::Uuid;

use eros_engine_core::types::{ActionResponse, UserAction, WearStyle};
use eros_engine_store::chat::StoredPress;

use crate::prompt::{action_from_metadata, action_response_from_metadata};

/// How far back presses count.
const WINDOW_DAYS: i64 = 60;
/// A habit is at least this many presses,
const MIN_PRESSES: usize = 5;
/// on at least this many different UTC days.
const MIN_DAYS: usize = 2;

/// The instant presses count from: the start of the window, or `floor`, the
/// owner's last view delete, when that is later.
pub(crate) fn since(now: DateTime<Utc>, floor: Option<DateTime<Utc>>) -> DateTime<Utc> {
    let window = now - Duration::days(WINDOW_DAYS);
    floor.map_or(window, |floor| floor.max(window))
}

/// How a counted action is worded, `None` for one that is not counted (§4.1).
/// Counted are the actions that need a romance-compatible pair; each label is
/// one count.
fn label(action: &UserAction) -> Option<&'static str> {
    Some(match action {
        UserAction::Touch => "摸 AI",
        UserAction::Lick => "舔 AI",
        UserAction::FrenchKiss => "和 AI 舌吻",
        UserAction::Tease => "挑逗 AI",
        UserAction::AskMassage => "让 AI 按摩",
        UserAction::Strip => "脱 AI 的衣服",
        UserAction::AskStrip => "让 AI 自己把衣服脱了",
        UserAction::AskWear {
            style: Some(WearStyle::Lingerie),
            ..
        } => "让 AI 换上性感内衣",
        UserAction::AskWear {
            style: Some(WearStyle::SexyPajamas),
            ..
        } => "让 AI 换上性感睡衣",
        UserAction::SexTogether { .. } => "和 AI 上床",
        UserAction::BodyWashTogether => "和 AI 一起洗泡泡浴",
        UserAction::HotTubTogether => "和 AI 一起泡按摩浴缸",
        _ => return None,
    })
}

struct Count {
    label: &'static str,
    presses: usize,
    days: HashSet<NaiveDate>,
    accepted: usize,
    refused: usize,
    /// Refused presses followed, in the same session, by a later press of the
    /// same action.
    asked_again: usize,
    /// `sex_together` asked without protection.
    unprotected: usize,
    last: DateTime<Utc>,
    /// The positions of the counted presses.
    at: Vec<usize>,
}

/// A habit and the presses counted under it.
pub(crate) struct Habit {
    /// The habit's line, without its bullet.
    pub(crate) text: String,
    /// Positions in the slice given to [`habits`], oldest first.
    pub(crate) presses: Vec<usize>,
}

/// The habits, most presses first; empty when there is none. `presses` are the
/// user's, oldest first, none older than [`since`].
pub(crate) fn habits(presses: &[StoredPress]) -> Vec<Habit> {
    let mut counts: HashMap<&'static str, Count> = HashMap::new();
    let mut pressed_later: HashSet<(Uuid, &'static str)> = HashSet::new();
    for (position, press) in presses.iter().enumerate().rev() {
        let meta = Some(&press.metadata);
        let Some(action) = action_from_metadata(meta) else {
            continue;
        };
        let Some(label) = label(&action) else {
            continue;
        };
        // Newest first, so the first press met is the last one made.
        let count = counts.entry(label).or_insert_with(|| Count {
            label,
            presses: 0,
            days: HashSet::new(),
            accepted: 0,
            refused: 0,
            asked_again: 0,
            unprotected: 0,
            last: press.sent_at,
            at: Vec::new(),
        });
        count.presses += 1;
        count.at.push(position);
        count.days.insert(press.sent_at.date_naive());
        let again = !pressed_later.insert((press.session_id, label));
        match action_response_from_metadata(meta) {
            Some(ActionResponse::Accept) => count.accepted += 1,
            Some(ActionResponse::Refuse) => {
                count.refused += 1;
                count.asked_again += usize::from(again);
            }
            None => {}
        }
        let unprotected = matches!(
            action,
            UserAction::SexTogether {
                protection: false,
                ..
            }
        );
        count.unprotected += usize::from(unprotected);
    }
    let mut habits: Vec<Count> = counts
        .into_values()
        .filter(|c| c.presses >= MIN_PRESSES && c.days.len() >= MIN_DAYS)
        .collect();
    habits.sort_by_key(|c| (Reverse(c.presses), Reverse(c.last), c.label));
    habits
        .into_iter()
        .map(|mut count| {
            count.at.reverse();
            Habit {
                text: line(&count),
                presses: count.at,
            }
        })
        .collect()
}

/// A count as the prompt reads it; a part that is zero is left out.
fn line(c: &Count) -> String {
    let part = |n: usize, text: String| if n > 0 { text } else { String::new() };
    let answers = [
        part(c.accepted, format!("AI 答应 {} 次", c.accepted)),
        part(
            c.refused,
            format!(
                "{}没答应 {} 次",
                if c.accepted > 0 { "" } else { "AI " },
                c.refused
            ),
        ),
    ]
    .into_iter()
    .filter(|a| !a.is_empty())
    .collect::<Vec<_>>()
    .join("，");
    [
        format!("{}：提出 {} 次，分 {} 天", c.label, c.presses, c.days.len()),
        answers,
        part(
            c.asked_again,
            format!("没答应后在同一会话里又提出 {} 次", c.asked_again),
        ),
        part(c.unprotected, format!("其中不戴套 {} 次", c.unprotected)),
        format!("最近 {}", c.last.format("%Y-%m-%d")),
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
    .collect::<Vec<_>>()
    .join("；")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A press of `action` in `session`, on day `day` of December 2026.
    fn press(session: Uuid, day: u32, action: serde_json::Value) -> StoredPress {
        StoredPress {
            id: Uuid::new_v4(),
            session_id: session,
            persona: session,
            archived: false,
            sent_at: format!("2026-12-{day:02}T10:00:00Z").parse().unwrap(),
            metadata: serde_json::json!({ "action": action }),
        }
    }

    /// One bullet per habit, most presses first; empty when there is none.
    fn habit_lines(presses: &[StoredPress]) -> String {
        habits(presses)
            .iter()
            .map(|habit| format!("- {}", habit.text))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn kind(kind: &str, response: &str) -> serde_json::Value {
        serde_json::json!({ "type": kind, "response": response })
    }

    #[test]
    fn the_window_starts_at_the_floor_when_it_is_later() {
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        let now = at("2026-12-20T00:00:00Z");
        let window = now - Duration::days(60);
        assert_eq!(since(now, None), window);
        assert_eq!(since(now, Some(now - Duration::days(90))), window);
        for floor in ["2026-12-10T08:00:00Z", "2026-12-21T00:00:00Z"] {
            assert_eq!(since(now, Some(at(floor))), at(floor), "{floor}");
        }
    }

    #[test]
    fn a_habit_is_five_presses_on_two_days() {
        let s = Uuid::new_v4();
        let on = |days: &[u32]| -> String {
            let presses: Vec<_> = days
                .iter()
                .map(|d| press(s, *d, kind("french_kiss", "accept")))
                .collect();
            habit_lines(&presses)
        };
        assert_eq!(on(&[1, 2, 3, 4]), "", "four presses");
        assert_eq!(on(&[1, 1, 1, 1, 1, 1]), "", "one day");
        assert_eq!(
            on(&[1, 1, 1, 1, 2]),
            "- 和 AI 舌吻：提出 5 次，分 2 天；AI 答应 5 次；最近 2026-12-02"
        );
        assert_eq!(on(&[]), "");
    }

    #[test]
    fn a_line_keeps_requests_and_answers_apart() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let presses = [
            press(a, 1, kind("strip", "refuse")), // again, on the 2nd
            press(a, 1, kind("lick", "refuse")),
            press(a, 2, kind("strip", "refuse")), // again, on the 3rd
            press(a, 3, kind("strip", "accept")),
            press(a, 4, kind("strip", "refuse")), // only another session follows
            press(b, 5, kind("strip", "refuse")),
        ];
        assert_eq!(
            habit_lines(&presses),
            "- 脱 AI 的衣服：提出 5 次，分 5 天；AI 答应 1 次，没答应 4 次；\
             没答应后在同一会话里又提出 2 次；最近 2026-12-05"
        );
        let refused: Vec<_> = (1..=5)
            .map(|d| press(Uuid::new_v4(), d, kind("touch", "refuse")))
            .collect();
        assert_eq!(
            habit_lines(&refused),
            "- 摸 AI：提出 5 次，分 5 天；AI 没答应 5 次；最近 2026-12-05"
        );
        // A press whose answer was never stored still counts as a request.
        let undecided: Vec<_> = (1..=5)
            .map(|d| press(a, d, serde_json::json!({ "type": "touch" })))
            .collect();
        assert_eq!(
            habit_lines(&undecided),
            "- 摸 AI：提出 5 次，分 5 天；最近 2026-12-05"
        );
    }

    #[test]
    fn sex_together_is_one_count_that_says_how_often_without_protection() {
        let s = Uuid::new_v4();
        let ask = |extra: serde_json::Value| {
            let mut a = kind("sex_together", "accept");
            a.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            a
        };
        let presses = [
            press(s, 1, ask(serde_json::json!({}))),
            press(s, 1, ask(serde_json::json!({ "protection": false }))),
            press(s, 2, ask(serde_json::json!({ "protection": false }))),
            press(s, 2, ask(serde_json::json!({ "name": "姿势甲" }))),
            press(s, 3, ask(serde_json::json!({ "active": "user" }))),
        ];
        assert_eq!(
            habit_lines(&presses),
            "- 和 AI 上床：提出 5 次，分 3 天；AI 答应 5 次；其中不戴套 2 次；最近 2026-12-03"
        );
    }

    #[test]
    fn most_presses_come_first_then_the_most_recent() {
        let s = Uuid::new_v4();
        let mut presses = Vec::new();
        for (k, days) in [
            ("tease", vec![1, 2, 3, 4, 5]),
            ("ask_strip", vec![1, 2, 3, 4, 5, 6]),
            ("lick", vec![1, 2, 3, 4, 7]),
        ] {
            presses.extend(days.into_iter().map(|d| press(s, d, kind(k, "accept"))));
        }
        presses.sort_by_key(|p| p.sent_at);
        let lines = habit_lines(&presses);
        let labels: Vec<&str> = lines
            .lines()
            .map(|l| l.split('：').next().unwrap())
            .collect();
        assert_eq!(labels, ["- 让 AI 自己把衣服脱了", "- 舔 AI", "- 挑逗 AI"]);
    }

    #[test]
    fn a_habit_knows_the_presses_behind_it() {
        let s = Uuid::new_v4();
        let mut presses = Vec::new();
        for day in [1, 1, 1, 2, 2] {
            presses.push(press(s, day, kind("french_kiss", "accept")));
            presses.push(press(s, day, kind("tease", "accept")));
            if presses.len() == 2 || presses.len() == 9 {
                presses.push(press(s, day, kind("hug", "accept")));
            }
        }
        let positions = |action: &str| -> Vec<usize> {
            (0..presses.len())
                .filter(|&i| presses[i].metadata["action"]["type"] == action)
                .collect()
        };
        assert_eq!(positions("hug").len(), 2);

        let mut found: Vec<Vec<usize>> = habits(&presses).into_iter().map(|h| h.presses).collect();
        found.sort();
        assert_eq!(found, [positions("french_kiss"), positions("tease")]);
    }

    #[test]
    fn habit_lines_are_the_habits_as_bullets() {
        let s = Uuid::new_v4();
        let mut presses = Vec::new();
        for (k, days) in [
            ("tease", vec![1, 2, 3, 4, 5]),
            ("ask_strip", vec![1, 2, 3, 4, 5, 6]),
            ("lick", vec![1, 2, 3, 4, 7]),
        ] {
            presses.extend(days.into_iter().map(|d| press(s, d, kind(k, "accept"))));
        }
        presses.sort_by_key(|p| p.sent_at);
        assert_eq!(
            habit_lines(&presses),
            "- 让 AI 自己把衣服脱了：提出 6 次，分 6 天；AI 答应 6 次；最近 2026-12-06\n\
             - 舔 AI：提出 5 次，分 5 天；AI 答应 5 次；最近 2026-12-07\n\
             - 挑逗 AI：提出 5 次，分 5 天；AI 答应 5 次；最近 2026-12-05"
        );
    }

    /// The counted actions, and a sample of what stays out: everyday ones,
    /// the naturism group, an outfit of another group, free text.
    #[test]
    fn only_the_actions_of_the_design_are_counted() {
        let counted = |a: serde_json::Value| {
            let s = Uuid::new_v4();
            let presses: Vec<_> = (1..=5).map(|d| press(s, d, a.clone())).collect();
            !habit_lines(&presses).is_empty()
        };
        for k in [
            "touch",
            "lick",
            "french_kiss",
            "tease",
            "ask_massage",
            "strip",
            "ask_strip",
            "sex_together",
            "body_wash_together",
            "hot_tub_together",
        ] {
            assert!(counted(kind(k, "accept")), "{k}");
        }
        for style in ["lingerie", "sexy_pajamas"] {
            assert!(counted(
                serde_json::json!({ "type": "ask_wear", "style": style })
            ));
        }
        for k in [
            "kiss",
            "hug",
            "shower_together",
            "yoga_naked_together",
            "fish_together",
            "ask_wear",
        ] {
            assert!(!counted(kind(k, "accept")), "{k}");
        }
        for a in [
            serde_json::json!({ "type": "ask_wear", "style": "maid" }),
            serde_json::json!({ "type": "custom", "text": "戳你" }),
            serde_json::json!({ "type": "no_such_action" }),
        ] {
            assert!(!counted(a.clone()), "{a}");
        }
    }
}
