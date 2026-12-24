// SPDX-License-Identifier: AGPL-3.0-only
//! Recall-time dedup for companion memories (issue #113): drop recalled items
//! whose normalized form exactly equals an already-kept item. Cross-layer: a
//! fact present in both the profile and relationship layers is kept in the
//! profile and dropped from the relationship layer. Pure, deterministic, no I/O.
//!
//! Also the rules for a recalled raw line, one that holds the user's own words
//! (spec 2026-12-22-memory-recall-cleanup-design.md §3): [`RawLines`].

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use eros_engine_store::memory::MemoryRow;
use uuid::Uuid;

/// A line with fewer letters or digits than this says nothing worth recalling
/// for, or worth recalling. A higher bar would lose lines like 我分手了.
pub(crate) const MIN_LINE_CHARS: usize = 4;

/// The characters of a line that carry content: alphanumerics only.
/// `char::is_alphanumeric` keeps CJK ideographs, kana, letters and digits, and
/// drops every kind of whitespace plus ASCII (`!?.,;:()"'`) *and* CJK
/// (`，。！？～…、；：「」『』（）`) punctuation — the CJK half is the point:
/// counting raw `chars()` would let 嗯嗯，好～ sail past the threshold.
pub(crate) fn line_chars(content: &str) -> usize {
    content.chars().filter(|c| c.is_alphanumeric()).count()
}

/// The user's words of a stored raw row: without the group mark and the
/// speaker label its writer put in front.
fn words_of(row: &str) -> &str {
    let row = row.trim();
    let row = row.strip_prefix("（群聊）").unwrap_or(row);
    row.strip_prefix("用户：").unwrap_or(row)
}

/// What two lines are compared by: letters and digits, case folded.
fn line_key(line: &str) -> String {
    line.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Why a recalled raw line adds nothing to the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skip {
    /// Its message is in the history the prompt carries.
    InWindow,
    /// Fewer than `MIN_LINE_CHARS` letters or digits.
    Short,
    /// The same line as the query, or as a raw line already taken.
    SameLine,
}

/// Decides, nearest first, which of one turn's recalled raw lines are worth a
/// place. One value serves both layers, so a line taken from one is not taken
/// again from the other.
pub(crate) struct RawLines {
    window: HashMap<Uuid, DateTime<Utc>>,
    seen: HashSet<String>,
}

impl RawLines {
    /// `query` is the line recalled for. `window` holds, per session, when the
    /// oldest user message of the injected history was sent
    /// (`history_window::injected_since`).
    pub(crate) fn new(query: &str, window: HashMap<Uuid, DateTime<Utc>>) -> Self {
        Self {
            window,
            seen: HashSet::from([line_key(query)]),
        }
    }

    /// Why `row` adds nothing, `None` when it does. A raw row
    /// carries no message id, so *in the window* reads its session and time:
    /// its writer runs after the reply, hence after its message was sent. A row
    /// written late can be skipped by mistake.
    pub(crate) fn skips(&self, row: &MemoryRow) -> Option<Skip> {
        if self
            .window
            .get(&row.session_id)
            .is_some_and(|since| row.created_at >= *since)
        {
            return Some(Skip::InWindow);
        }
        let words = words_of(&row.content);
        if line_chars(words) < MIN_LINE_CHARS {
            return Some(Skip::Short);
        }
        self.seen
            .contains(&line_key(words))
            .then_some(Skip::SameLine)
    }

    /// Remember a row the prompt takes.
    pub(crate) fn take(&mut self, row: &MemoryRow) {
        self.seen.insert(line_key(words_of(&row.content)));
    }
}

/// Normalize a memory/turn line for comparison: strip a leading speaker label
/// (`用户：` / `AI：`), collapse internal whitespace to single spaces, trim,
/// and lowercase ASCII (CJK is unaffected). Char-boundary safe.
fn normalize(s: &str) -> String {
    let s = s.trim();
    let s = s
        .strip_prefix("用户：")
        .or_else(|| s.strip_prefix("AI："))
        .unwrap_or(s);
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_ws && !out.is_empty() {
                out.push(' ');
            }
            prev_ws = true;
        } else {
            out.extend(ch.to_lowercase());
            prev_ws = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Decide whether to keep `raw`; on keep, record its normalized form in `kept`.
/// Drops items whose normalized form exactly equals an already-kept item.
fn keep_item(raw: &str, kept: &mut Vec<String>) -> bool {
    let n = normalize(raw);
    if n.is_empty() {
        return false;
    }
    if kept.iter().any(|k| k == &n) {
        return false;
    }
    kept.push(n);
    true
}

/// Dedup recalled memories before they enter the prompt. Profile groups are
/// processed first (they inject before `[relationship_memories]` in `build_prompt`),
/// so a fact present in both layers is kept in the profile and dropped from
/// the relationship layer. Order-preserving. Pure; no I/O.
pub fn prune_recalled(
    mut profile_groups: Vec<(String, Vec<String>)>,
    relationship_facts: Vec<String>,
) -> (Vec<(String, Vec<String>)>, Vec<String>) {
    let mut kept_norm: Vec<String> = Vec::new();

    for (_label, items) in profile_groups.iter_mut() {
        items.retain(|raw| keep_item(raw, &mut kept_norm));
    }

    let pruned_rel: Vec<String> = relationship_facts
        .into_iter()
        .filter(|raw| keep_item(raw, &mut kept_norm))
        .collect();

    (profile_groups, pruned_rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_row(session_id: Uuid, content: &str, at: i64) -> MemoryRow {
        MemoryRow {
            id: Uuid::new_v4(),
            session_id,
            user_id: Uuid::nil(),
            instance_id: None,
            content: content.into(),
            category: None,
            metadata: None,
            created_at: DateTime::from_timestamp(at, 0).unwrap(),
            similarity: 1.0,
        }
    }

    #[test]
    fn a_row_of_the_window_is_skipped_by_its_own_session() {
        let (a, b, other) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let since = |t| DateTime::from_timestamp(t, 0).unwrap();
        let lines = RawLines::new("", HashMap::from([(a, since(100)), (b, since(500))]));
        let skip = |s, content, at| lines.skips(&raw_row(s, content, at));
        assert_eq!(skip(a, "用户：第一句话", 100), Some(Skip::InWindow));
        assert_eq!(skip(a, "用户：第二句话", 99), None);
        assert_eq!(skip(b, "用户：第三句话", 499), None);
        assert_eq!(skip(b, "用户：第四句话", 501), Some(Skip::InWindow));
        assert_eq!(skip(other, "用户：第五句话", 900), None);
    }

    #[test]
    fn short_counts_letters_and_digits_of_the_users_words() {
        let lines = RawLines::new("", HashMap::new());
        let skip = |content| lines.skips(&raw_row(Uuid::nil(), content, 0));
        for short in [
            "用户：好呀～",
            "（群聊）用户：嗯嗯，好！",
            "哈 哈 哈",
            "用户：😊😊😊😊",
            "",
        ] {
            assert_eq!(skip(short), Some(Skip::Short), "{short}");
        }
        for kept in ["用户：我分手了", "（群聊）用户：我升职了", "a1b2"] {
            assert_eq!(skip(kept), None, "{kept}");
        }
    }

    #[test]
    fn the_same_line_reads_letters_and_digits_with_case_folded() {
        let mut lines = RawLines::new("今天好累啊……", HashMap::new());
        let row = |content| raw_row(Uuid::nil(), content, 0);
        assert_eq!(
            lines.skips(&row("用户：今天，好累啊！")),
            Some(Skip::SameLine)
        );
        assert_eq!(lines.skips(&row("用户：今天好累")), None);
        let again = row("（群聊）用户：lets go 2!");
        assert_eq!(lines.skips(&again), None);
        lines.take(&row("Let's Go 2"));
        assert_eq!(lines.skips(&again), Some(Skip::SameLine));
    }

    #[test]
    fn dedups_exact_duplicate_relationship_facts() {
        let (_p, rel) = prune_recalled(
            vec![],
            vec![
                "用户：今天好累".into(),
                "用户：今天好累".into(),
                "你还好吗".into(),
            ],
        );
        assert_eq!(
            rel,
            vec!["用户：今天好累".to_string(), "你还好吗".to_string()]
        );
    }

    #[test]
    fn dedups_cross_layer_user_turn() {
        // Same turn recalled both as a profile fact and a relationship row;
        // normalize strips the 用户： label so the two are equal → dedup.
        let (profile, rel) = prune_recalled(
            vec![("fact".into(), vec!["住在上海".into()])],
            vec!["用户：住在上海".into()],
        );
        assert_eq!(
            profile,
            vec![("fact".to_string(), vec!["住在上海".to_string()])]
        );
        assert!(
            rel.is_empty(),
            "relationship dup of a profile fact is dropped"
        );
    }

    #[test]
    fn keeps_substring_distinct_items() {
        // "公园" is a substring of the longer item but they are not equal after
        // normalization — both must be kept.
        let (_p, rel) = prune_recalled(vec![], vec!["我今天去了公园散步".into(), "公园".into()]);
        assert_eq!(
            rel,
            vec!["我今天去了公园散步".to_string(), "公园".to_string()]
        );
    }

    #[test]
    fn preserves_order_and_unrelated_items() {
        let (_p, rel) = prune_recalled(
            vec![],
            vec![
                "甲乙丙丁戊己".into(),
                "庚辛壬癸子丑".into(),
                "寅卯辰巳午未".into(),
            ],
        );
        assert_eq!(
            rel,
            vec![
                "甲乙丙丁戊己".to_string(),
                "庚辛壬癸子丑".to_string(),
                "寅卯辰巳午未".to_string()
            ]
        );
    }

    #[test]
    fn empty_inputs_return_empty() {
        let (p, rel) = prune_recalled(vec![], vec![]);
        assert!(p.is_empty());
        assert!(rel.is_empty());
    }

    #[test]
    fn keeps_richer_memory_that_contains_a_shorter_profile_fact() {
        // A profile fact contained in a longer relationship memory must NOT drop
        // the richer memory — they are not duplicates (codex [P2]).
        let (profile, rel) = prune_recalled(
            vec![("preference".into(), vec!["喜欢吃意大利面".into()])],
            vec!["用户：喜欢吃意大利面，但是对海鲜过敏".into()],
        );
        assert_eq!(
            profile,
            vec![("preference".to_string(), vec!["喜欢吃意大利面".to_string()])]
        );
        assert_eq!(
            rel,
            vec!["用户：喜欢吃意大利面，但是对海鲜过敏".to_string()],
            "richer memory must not be dropped"
        );
    }
}
