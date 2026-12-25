// SPDX-License-Identifier: AGPL-3.0-only
//! Views: how the user regards people and things, one sentence each. The
//! vocabulary, the confidence read from a view's evidence, and the checks on a
//! reader's operations.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use uuid::Uuid;

/// What a view is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Values,
    Love,
    Life,
    Friendship,
    World,
    Kink,
    Taste,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Values,
        Category::Love,
        Category::Life,
        Category::Friendship,
        Category::World,
        Category::Kink,
        Category::Taste,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Category::Values => "values",
            Category::Love => "love",
            Category::Life => "life",
            Category::Friendship => "friendship",
            Category::World => "world",
            Category::Kink => "kink",
            Category::Taste => "taste",
        }
    }

    pub fn parse(s: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

/// How firmly a line shows a view, weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Strength {
    /// Carried along by what the persona said.
    Weak,
    /// Raised by the user, kept up, or unchanged after a refusal.
    Strong,
    /// The user says the position outright.
    Stated,
}

impl Strength {
    pub fn as_str(self) -> &'static str {
        match self {
            Strength::Weak => "weak",
            Strength::Strong => "strong",
            Strength::Stated => "stated",
        }
    }

    pub fn parse(s: &str) -> Option<Strength> {
        [Strength::Weak, Strength::Strong, Strength::Stated]
            .into_iter()
            .find(|v| v.as_str() == s)
    }
}

/// Whether a line speaks for a view or against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stance {
    Support,
    Oppose,
}

impl Stance {
    pub fn as_str(self) -> &'static str {
        match self {
            Stance::Support => "support",
            Stance::Oppose => "oppose",
        }
    }

    pub fn parse(s: &str) -> Option<Stance> {
        [Stance::Support, Stance::Oppose]
            .into_iter()
            .find(|v| v.as_str() == s)
    }
}

/// How far a view's evidence carries it, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Past,
    Low,
    Mid,
    High,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Past => "past",
            Level::Low => "low",
            Level::Mid => "mid",
            Level::High => "high",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        [Level::Past, Level::Low, Level::Mid, Level::High]
            .into_iter()
            .find(|v| v.as_str() == s)
    }
}

/// The numbers [`confidence`] reads a level with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    /// The most scenes one persona adds to each side.
    pub scenes_per_persona: u32,
    /// The least net scenes of a mid view.
    pub mid_from: u32,
    /// The least net scenes of a high view.
    pub high_from: u32,
    /// The least share of a high view's supporting scenes that are strong.
    pub high_strong_share: f64,
    /// The least level of a view with a supporting stated scene.
    pub stated_floor: Level,
}

/// One piece of evidence, as far as a level depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evidence {
    pub persona: Uuid,
    pub day: NaiveDate,
    pub strength: Strength,
    pub stance: Stance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Confidence {
    pub level: Level,
    /// Supporting scenes minus opposing scenes.
    pub net: i32,
    /// The supporting scenes.
    pub scenes: u32,
    /// The supporting scenes that are strong or stated.
    pub strong: u32,
}

/// One side of a view's evidence, after the cap per persona.
#[derive(Default)]
struct Side {
    scenes: u32,
    strong: u32,
    stated: bool,
}

/// A scene is one persona on one day, at the strongest of its pieces; each
/// persona keeps its strongest scenes.
fn side(evidence: &[Evidence], stance: Stance, rule: &Rule) -> Side {
    let mut scenes: BTreeMap<(Uuid, NaiveDate), Strength> = BTreeMap::new();
    for piece in evidence.iter().filter(|e| e.stance == stance) {
        let strength = scenes
            .entry((piece.persona, piece.day))
            .or_insert(piece.strength);
        *strength = (*strength).max(piece.strength);
    }
    let mut personas: BTreeMap<Uuid, Vec<Strength>> = BTreeMap::new();
    for ((persona, _), strength) in scenes {
        personas.entry(persona).or_default().push(strength);
    }
    let mut side = Side::default();
    for mut strengths in personas.into_values() {
        strengths.sort_unstable_by(|a, b| b.cmp(a));
        strengths.truncate(rule.scenes_per_persona as usize);
        for strength in strengths {
            side.scenes += 1;
            side.strong += u32::from(strength >= Strength::Strong);
            side.stated |= strength == Strength::Stated;
        }
    }
    side
}

/// The level of a view, read from its evidence.
pub fn confidence(evidence: &[Evidence], rule: &Rule) -> Confidence {
    let support = side(evidence, Stance::Support, rule);
    let oppose = side(evidence, Stance::Oppose, rule);
    let net = support.scenes as i32 - oppose.scenes as i32;
    let level = if net <= 0 {
        Level::Past
    } else {
        let level = if (net as u32) < rule.mid_from {
            Level::Low
        } else if net as u32 >= rule.high_from
            // The tolerance keeps a share met exactly from losing to the
            // product's rounding: 0.14 of 100 is 14.000000000000002.
            && f64::from(support.strong) + 1e-9
                >= rule.high_strong_share * f64::from(support.scenes)
        {
            Level::High
        } else {
            Level::Mid
        };
        if support.stated {
            level.max(rule.stated_floor)
        } else {
            level
        }
    };
    Confidence {
        level,
        net,
        scenes: support.scenes,
        strong: support.strong,
    }
}

/// A message that can be cited: a typed line, or a press behind a habit line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub message: Uuid,
    pub persona: Uuid,
    pub at: DateTime<Utc>,
}

/// A message as a view's evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cited {
    pub line: Line,
    pub strength: Strength,
    pub stance: Stance,
}

impl Cited {
    pub fn evidence(&self) -> Evidence {
        Evidence {
            persona: self.line.persona,
            day: self.line.at.date_naive(),
            strength: self.strength,
            stance: self.stance,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredView {
    pub id: Uuid,
    pub category: Category,
    pub statement: String,
    pub evidence: Vec<Cited>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_views: usize,
    pub statement_max_chars: usize,
}

/// A view a write names: a stored one, or one an [`Write::Add`] of the same
/// reply creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewRef {
    Stored(Uuid),
    New(usize),
}

/// A change to the stored views; the changes of a reply apply in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Add {
        new: usize,
        category: Category,
        statement: String,
    },
    /// Applies only while one of `cites`, the messages behind it, can still be
    /// evidence; a [`Write::Merge`] into `view` just before it goes with it.
    Revise {
        view: Uuid,
        statement: String,
        cites: Vec<Uuid>,
    },
    Merge {
        from: Uuid,
        into: Uuid,
    },
    Evict {
        view: Uuid,
    },
    Cite {
        view: ViewRef,
        message: Uuid,
        stance: Stance,
        strength: Strength,
    },
}

/// What [`check`] makes of a reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    pub writes: Vec<Write>,
    /// Operations that passed, by `op`.
    pub applied: BTreeMap<&'static str, u32>,
    /// Operations dropped, by reason.
    pub rejected: BTreeMap<&'static str, u32>,
    pub evicted: u32,
}

/// A view as the reply so far leaves it.
struct Held {
    view: ViewRef,
    category: Category,
    statement: String,
    evidence: Vec<Cited>,
}

impl Held {
    /// Takes the piece: a new one, or one stronger than the view holds for its
    /// message at its stance. `false` when nothing changed.
    fn take(&mut self, piece: Cited) -> bool {
        let held = self
            .evidence
            .iter_mut()
            .find(|e| e.line.message == piece.line.message && e.stance == piece.stance);
        match held {
            Some(held) if held.strength >= piece.strength => false,
            Some(held) => {
                held.strength = piece.strength;
                true
            }
            None => {
                self.evidence.push(piece);
                true
            }
        }
    }
}

struct Draft<'a> {
    stored: &'a [StoredView],
    lines: &'a [Line],
    habits: &'a [Vec<Line>],
    rule: &'a Rule,
    limits: &'a Limits,
    /// The stored views in input order, `None` once merged or evicted, then the
    /// views this reply adds.
    views: Vec<Option<Held>>,
    adds: usize,
    checked: Checked,
}

impl Draft<'_> {
    /// Checks one operation and, if it passes, applies it. Nothing changes on a
    /// rejection.
    fn apply(&mut self, op: &Value) -> Result<&'static str, &'static str> {
        let kind = match op["op"].as_str() {
            Some("add") => "add",
            Some("support") => "support",
            Some("revise") => "revise",
            Some("oppose") => "oppose",
            _ => return Err("unknown_op"),
        };
        let strength = op["strength"]
            .as_str()
            .and_then(Strength::parse)
            .ok_or("strength")?;
        let stance = if kind == "oppose" {
            Stance::Oppose
        } else {
            Stance::Support
        };
        let pieces = self.pieces(&op["lines"], strength, stance).ok_or("lines")?;
        let statement = match kind {
            "add" | "revise" => {
                let statement = one_line(op["statement"].as_str().unwrap_or_default());
                let length = statement.chars().count();
                if length == 0
                    || length > self.limits.statement_max_chars
                    || statement.contains(char::is_control)
                {
                    return Err("statement");
                }
                statement
            }
            _ => String::new(),
        };

        if kind == "add" {
            let category = op["category"]
                .as_str()
                .and_then(Category::parse)
                .ok_or("category")?;
            if self
                .views
                .iter()
                .flatten()
                .any(|held| held.category == category && held.statement == statement)
            {
                return Err("duplicate");
            }
            self.make_room(category)?;
            let new = self.adds;
            self.adds += 1;
            self.checked.writes.push(Write::Add {
                new,
                category,
                statement: statement.clone(),
            });
            self.views.push(Some(Held {
                view: ViewRef::New(new),
                category,
                statement,
                evidence: Vec::new(),
            }));
            self.cite(self.views.len() - 1, pieces);
            return Ok(kind);
        }

        let index = self.stored_view(&op["view"]).ok_or("view")?;
        if kind == "revise" {
            let merged = match &op["merge"] {
                Value::Null => None,
                number => Some(
                    self.stored_view(number)
                        .filter(|&other| other != index)
                        .ok_or("merge")?,
                ),
            };
            let view = self.stored[index].id;
            if let Some(other) = merged {
                let from = self.stored[other].id;
                self.checked.writes.push(Write::Merge { from, into: view });
                let gone = self.views[other].take();
                if let (Some(gone), Some(kept)) = (gone, self.views[index].as_mut()) {
                    for piece in gone.evidence {
                        kept.take(piece);
                    }
                }
            }
            if let Some(held) = self.views[index].as_mut() {
                held.statement.clone_from(&statement);
            }
            let cites = pieces.iter().map(|piece| piece.line.message).collect();
            self.checked.writes.push(Write::Revise {
                view,
                statement,
                cites,
            });
        }
        self.cite(index, pieces);
        Ok(kind)
    }

    /// The evidence behind an operation's cited numbers, or `None` when they do
    /// not all name a line or name no evidence.
    fn pieces(&self, cited: &Value, strength: Strength, stance: Stance) -> Option<Vec<Cited>> {
        let mut seen = HashSet::new();
        let mut pieces = Vec::new();
        for number in cited.as_array()? {
            let index = usize::try_from(number.as_u64()?).ok()?.checked_sub(1)?;
            let presses = match index.checked_sub(self.lines.len()) {
                Some(habit) => Some(self.habits.get(habit)?),
                None => None,
            };
            if !seen.insert(index) {
                continue;
            }
            let Some(presses) = presses else {
                pieces.push(Cited {
                    line: self.lines[index],
                    strength,
                    stance,
                });
                continue;
            };
            // A press says little by itself: one weak piece per scene.
            let mut scenes = HashSet::new();
            for &line in presses {
                if scenes.insert((line.persona, line.at.date_naive())) {
                    pieces.push(Cited {
                        line,
                        strength: Strength::Weak,
                        stance,
                    });
                }
            }
        }
        (!pieces.is_empty()).then_some(pieces)
    }

    /// The place of the stored view a number names, while it is still there.
    fn stored_view(&self, number: &Value) -> Option<usize> {
        let index = usize::try_from(number.as_u64()?).ok()?.checked_sub(1)?;
        (index < self.stored.len() && self.views[index].is_some()).then_some(index)
    }

    fn cite(&mut self, index: usize, pieces: Vec<Cited>) {
        let Some(held) = self.views[index].as_mut() else {
            return;
        };
        for piece in pieces {
            if held.take(piece) {
                self.checked.writes.push(Write::Cite {
                    view: held.view,
                    message: piece.line.message,
                    stance: piece.stance,
                    strength: piece.strength,
                });
            }
        }
    }

    /// Makes room, when the list is full, for an `add` of `category`. The low or
    /// past view whose newest piece is oldest is evicted. With no such view, and
    /// `category` holding at least two views fewer than the largest category,
    /// the largest gives up its view of the lowest level, the one whose newest
    /// piece is oldest among those; tied largest categories are searched
    /// together. Views this reply added count and can be evicted. Otherwise the
    /// `add` is rejected as `full`
    /// (spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md §5.4).
    fn make_room(&mut self, category: Category) -> Result<(), &'static str> {
        if self.views.iter().flatten().count() < self.limits.max_views {
            return Ok(());
        }
        let held: Vec<_> = self
            .views
            .iter()
            .enumerate()
            .filter_map(|(index, held)| Some((index, held.as_ref()?)))
            .map(|(index, held)| {
                let evidence: Vec<_> = held.evidence.iter().map(Cited::evidence).collect();
                let level = confidence(&evidence, self.rule).level;
                let newest = held.evidence.iter().map(|e| e.line.at).max();
                (index, held.category, level, newest)
            })
            .collect();
        // `None`, a view with no piece, orders first; a tie keeps the earlier.
        let stalest_low = held
            .iter()
            .filter(|(_, _, level, _)| *level <= Level::Low)
            .min_by_key(|(_, _, _, newest)| *newest);
        let from_the_largest = || {
            let size = |of: Category| held.iter().filter(|(_, c, _, _)| *c == of).count();
            let largest = Category::ALL.map(size).into_iter().max()?;
            if size(category) + 2 > largest {
                return None;
            }
            held.iter()
                .filter(|(_, c, _, _)| size(*c) == largest)
                .min_by_key(|(_, _, level, newest)| (*level, *newest))
        };
        let &(gone, ..) = stalest_low.or_else(from_the_largest).ok_or("full")?;
        match self.views[gone].take().map(|held| held.view) {
            Some(ViewRef::Stored(view)) => self.checked.writes.push(Write::Evict { view }),
            Some(evicted @ ViewRef::New(added)) => {
                self.checked.writes.retain(|write| match write {
                    Write::Add { new, .. } => *new != added,
                    Write::Cite { view, .. } => *view != evicted,
                    _ => true,
                });
            }
            None => {}
        }
        self.checked.evicted += 1;
        Ok(())
    }
}

/// `text` with every run of whitespace, newlines included, as one space.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Checks each operation of a reader's reply on its own and returns the writes
/// of those that pass. View number `n` is `views[n - 1]`. Line numbers count the
/// typed `lines` from 1, then the `habits`, each the presses behind one habit
/// line, oldest first.
pub fn check(
    views: &[StoredView],
    lines: &[Line],
    habits: &[Vec<Line>],
    reply: &Value,
    rule: &Rule,
    limits: &Limits,
) -> Checked {
    let mut draft = Draft {
        stored: views,
        lines,
        habits,
        rule,
        limits,
        views: views
            .iter()
            .map(|v| {
                Some(Held {
                    view: ViewRef::Stored(v.id),
                    category: v.category,
                    statement: v.statement.clone(),
                    evidence: v.evidence.clone(),
                })
            })
            .collect(),
        adds: 0,
        checked: Checked::default(),
    };
    for op in reply["ops"].as_array().into_iter().flatten() {
        match draft.apply(op) {
            Ok(kind) => *draft.checked.applied.entry(kind).or_default() += 1,
            Err(reason) => *draft.checked.rejected.entry(reason).or_default() += 1,
        }
    }
    draft.checked
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::{json, Value};

    const R: Rule = Rule {
        scenes_per_persona: 2,
        mid_from: 2,
        high_from: 4,
        high_strong_share: 0.5,
        stated_floor: Level::Mid,
    };
    const L: Limits = Limits {
        max_views: 60,
        statement_max_chars: 60,
    };

    use Stance::{Oppose, Support};
    use Strength::{Stated, Strong, Weak};

    fn persona(letter: char) -> Uuid {
        Uuid::from_u128(letter as u128)
    }

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    fn ev(who: char, day: u32, strength: Strength, stance: Stance) -> Evidence {
        Evidence {
            persona: persona(who),
            day: date(day),
            strength,
            stance,
        }
    }

    fn message(n: u128) -> Uuid {
        Uuid::from_u128(1000 + n)
    }

    fn at(n: u128, who: char, day: u32, hour: u32) -> Line {
        Line {
            message: message(n),
            persona: persona(who),
            at: Utc.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap(),
        }
    }

    fn line(n: u128, who: char, day: u32) -> Line {
        at(n, who, day, 12)
    }

    fn cited(line: Line, strength: Strength, stance: Stance) -> Cited {
        Cited {
            line,
            strength,
            stance,
        }
    }

    fn view_id(n: u128) -> Uuid {
        Uuid::from_u128(2000 + n)
    }

    fn view(n: u128, evidence: Vec<Cited>) -> StoredView {
        StoredView {
            id: view_id(n),
            category: Category::Love,
            statement: format!("stored {n}"),
            evidence,
        }
    }

    fn ops(json: Value) -> Value {
        json!({ "ops": json })
    }

    fn cite(view: ViewRef, n: u128, stance: Stance, strength: Strength) -> Write {
        Write::Cite {
            view,
            message: message(n),
            stance,
            strength,
        }
    }

    fn stored(n: u128) -> ViewRef {
        ViewRef::Stored(view_id(n))
    }

    fn add(statement: &str, lines: Value) -> Value {
        json!({"op": "add", "category": "love", "statement": statement, "strength": "weak", "lines": lines})
    }

    fn added(new: usize, statement: &str) -> Write {
        Write::Add {
            new,
            category: Category::Love,
            statement: statement.to_string(),
        }
    }

    fn counts(pairs: &[(&'static str, u32)]) -> BTreeMap<&'static str, u32> {
        pairs.iter().copied().collect()
    }

    fn read(evidence: &[Evidence], rule: &Rule) -> (Level, i32, u32, u32) {
        let c = confidence(evidence, rule);
        (c.level, c.net, c.scenes, c.strong)
    }

    #[test]
    fn the_vocabulary_has_its_names() {
        assert_eq!(
            Category::ALL.map(Category::as_str),
            [
                "values",
                "love",
                "life",
                "friendship",
                "world",
                "kink",
                "taste"
            ]
        );
        for category in Category::ALL {
            assert_eq!(Category::parse(category.as_str()), Some(category));
        }
        for other in ["Love", " love", "job"] {
            assert_eq!(Category::parse(other), None, "{other}");
        }

        assert!(Weak < Strong && Strong < Stated);
        for (strength, name) in [(Weak, "weak"), (Strong, "strong"), (Stated, "stated")] {
            assert_eq!(strength.as_str(), name);
            assert_eq!(Strength::parse(name), Some(strength));
        }
        for (stance, name) in [(Support, "support"), (Oppose, "oppose")] {
            assert_eq!(stance.as_str(), name);
            assert_eq!(Stance::parse(name), Some(stance));
        }
        assert!(Level::Past < Level::Low && Level::Low < Level::Mid && Level::Mid < Level::High);
        for (level, name) in [
            (Level::Past, "past"),
            (Level::Low, "low"),
            (Level::Mid, "mid"),
            (Level::High, "high"),
        ] {
            assert_eq!(level.as_str(), name);
            assert_eq!(Level::parse(name), Some(level));
        }
        assert_eq!(Strength::parse("Weak"), None);
        assert_eq!(Stance::parse("support "), None);
        assert_eq!(Level::parse("MID"), None);
    }

    #[test]
    fn a_stronger_piece_on_a_held_message_raises_it() {
        let (typed, pressed) = (line(1, 'a', 1), line(2, 'b', 1));
        let held = [view(1, vec![cited(typed, Weak, Support)])];
        let support = |strength: &str, lines: Value| json!({"op": "support", "view": 1, "strength": strength, "lines": lines});

        let reply = ops(json!([
            support("strong", json!([1])),
            support("stated", json!([1])),
            support("weak", json!([1])),
            support("stated", json!([1])),
        ]));
        let checked = check(&held, &[typed], &[], &reply, &R, &L);
        assert_eq!(
            checked.writes,
            [
                cite(stored(1), 1, Support, Strong),
                cite(stored(1), 1, Support, Stated),
            ]
        );

        // Line 1 is also the press behind the habit, number 3.
        let lines = [typed, pressed];
        let habits = [vec![typed]];
        for order in [json!([3, 1]), json!([1, 3])] {
            let reply = ops(
                json!([{"op": "add", "category": "love", "statement": "用户甲",
                                    "strength": "stated", "lines": order}]),
            );
            let checked = check(&[], &lines, &habits, &reply, &R, &L);
            let strongest = checked
                .writes
                .iter()
                .filter_map(|write| match write {
                    Write::Cite { strength, .. } => Some(*strength),
                    _ => None,
                })
                .max();
            assert_eq!(strongest, Some(Stated), "{order}");
        }
    }

    #[test]
    fn the_level_table_row_by_row() {
        assert_eq!(read(&[], &R), (Level::Past, 0, 0, 0));

        let a1 = ev('a', 1, Weak, Support);
        let b1 = ev('b', 1, Weak, Support);
        assert_eq!(read(&[a1], &R), (Level::Low, 1, 1, 0));
        assert_eq!(read(&[a1, b1], &R), (Level::Mid, 2, 2, 0));
        assert_eq!(
            read(&[a1, ev('b', 1, Weak, Oppose)], &R),
            (Level::Past, 0, 1, 0)
        );

        let mut four = [a1, ev('a', 2, Weak, Support), b1, ev('b', 2, Weak, Support)];
        assert_eq!(read(&four, &R), (Level::Mid, 4, 4, 0));
        four[0].strength = Strong;
        assert_eq!(read(&four, &R), (Level::Mid, 4, 4, 1));
        four[2].strength = Strong;
        assert_eq!(read(&four, &R), (Level::High, 4, 4, 2));

        let one = Rule { mid_from: 1, ..R };
        assert_eq!(confidence(&[a1], &one).level, Level::Mid);
        let no_share = Rule {
            high_strong_share: 0.0,
            ..R
        };
        four[0].strength = Weak;
        four[2].strength = Weak;
        assert_eq!(confidence(&four, &no_share).level, Level::High);
    }

    #[test]
    fn a_share_met_exactly_is_met() {
        let scenes = |total: u32, strong: u32| -> Vec<Evidence> {
            (0..total)
                .map(|i| Evidence {
                    persona: Uuid::from_u128(u128::from(i)),
                    day: date(1),
                    strength: if i < strong { Strong } else { Weak },
                    stance: Support,
                })
                .collect()
        };
        for (total, strong, share) in [(100, 14, 0.14), (25, 7, 0.28)] {
            let rule = Rule {
                high_strong_share: share,
                ..R
            };
            let level = |n| confidence(&scenes(total, n), &rule).level;
            assert_eq!(level(strong), Level::High, "{share}");
            assert_eq!(level(strong - 1), Level::Mid, "{share}");
        }
    }

    #[test]
    fn a_statement_is_one_clean_line() {
        let lines = [line(1, 'a', 1)];
        let run = |statement: &str| {
            check(
                &[],
                &lines,
                &[],
                &ops(json!([add(statement, json!([1]))])),
                &R,
                &L,
            )
        };
        let spaced = run("  先\n\n说\t出口  ");
        assert_eq!(spaced.writes[0], added(0, "先 说 出口"));
        // The length is that of the collapsed statement.
        let long = format!("{}{}{}", "长".repeat(30), " \n".repeat(20), "长".repeat(29));
        assert_eq!(run(&long).applied, counts(&[("add", 1)]));
        for bad in ["甲\u{0}乙", "甲\u{1b}乙", "甲\u{7f}"] {
            assert_eq!(run(bad).rejected, counts(&[("statement", 1)]), "{bad:?}");
        }
    }

    #[test]
    fn a_duplicate_add_is_rejected() {
        let lines = [line(1, 'a', 1)];
        let twice = ops(json!([add("甲", json!([1])), add(" 甲\n", json!([1]))]));
        let checked = check(&[], &lines, &[], &twice, &R, &L);
        assert_eq!(
            checked.writes,
            [added(0, "甲"), cite(ViewRef::New(0), 1, Support, Weak)]
        );
        assert_eq!(checked.applied, counts(&[("add", 1)]));
        assert_eq!(checked.rejected, counts(&[("duplicate", 1)]));

        let views = [view(1, vec![])];
        let again = ops(json!([add("stored 1", json!([1]))]));
        let checked = check(&views, &lines, &[], &again, &R, &L);
        assert!(checked.writes.is_empty());
        assert_eq!(checked.rejected, counts(&[("duplicate", 1)]));

        // The same words under another category are another view.
        let other = ops(json!([{
            "op": "add", "category": "life", "statement": "stored 1",
            "strength": "weak", "lines": [1],
        }]));
        let checked = check(&views, &lines, &[], &other, &R, &L);
        assert_eq!(checked.applied, counts(&[("add", 1)]));
    }

    #[test]
    fn ten_lines_of_a_scene_count_once_at_the_strongest() {
        let mut lines = vec![ev('a', 1, Weak, Support); 9];
        lines.push(ev('a', 1, Strong, Support));
        assert_eq!(read(&lines, &R), (Level::Low, 1, 1, 1));

        let scene = [
            ev('a', 1, Weak, Support),
            ev('a', 1, Strong, Support),
            ev('a', 1, Stated, Support),
        ];
        // Only a stated scene reaches the floor.
        let floor = Rule {
            stated_floor: Level::High,
            ..R
        };
        assert_eq!(read(&scene, &floor), (Level::High, 1, 1, 1));
    }

    #[test]
    fn a_persona_adds_at_most_its_cap_to_each_side() {
        let five: Vec<_> = (1..=5).map(|d| ev('a', d, Strong, Support)).collect();
        assert_eq!(read(&five, &R), (Level::Mid, 2, 2, 2));
        let wide = Rule {
            scenes_per_persona: 9,
            ..R
        };
        assert_eq!(read(&five, &wide), (Level::High, 5, 5, 5));

        let strongest = [
            ev('a', 1, Weak, Support),
            ev('a', 2, Weak, Support),
            ev('a', 3, Strong, Support),
        ];
        assert_eq!(read(&strongest, &R), (Level::Mid, 2, 2, 1));

        let mut both: Vec<_> = ['a', 'b', 'c'].map(|p| ev(p, 1, Weak, Support)).to_vec();
        both.extend((1..=5).map(|d| ev('z', d, Weak, Oppose)));
        assert_eq!(read(&both, &R), (Level::Low, 1, 3, 0));
    }

    #[test]
    fn a_stated_scene_counts_as_strong_and_lifts_to_the_floor() {
        let stated = ev('a', 1, Stated, Support);
        assert_eq!(read(&[stated], &R), (Level::Mid, 1, 1, 1));
        for floor in [Level::Low, Level::High] {
            let rule = Rule {
                stated_floor: floor,
                ..R
            };
            assert_eq!(confidence(&[stated], &rule).level, floor);
        }

        assert_eq!(
            confidence(&[stated, ev('b', 1, Weak, Oppose)], &R).level,
            Level::Past
        );
        let opposed = [
            ev('a', 1, Weak, Support),
            ev('b', 1, Weak, Support),
            ev('c', 1, Stated, Oppose),
        ];
        assert_eq!(confidence(&opposed, &R).level, Level::Low);

        let high = [
            stated,
            ev('b', 1, Stated, Support),
            ev('a', 2, Weak, Support),
            ev('b', 2, Weak, Support),
        ];
        assert_eq!(confidence(&high, &R).level, Level::High);
    }

    #[test]
    fn opposing_scenes_subtract() {
        let two_to_one = [
            ev('a', 1, Strong, Support),
            ev('b', 1, Strong, Support),
            ev('c', 1, Weak, Oppose),
        ];
        assert_eq!(confidence(&two_to_one, &R).level, Level::Low);
        let even = [ev('a', 1, Weak, Support), ev('b', 1, Strong, Oppose)];
        assert_eq!(confidence(&even, &R).level, Level::Past);
    }

    #[test]
    fn each_rejection_has_its_reason() {
        let views = [view(1, vec![]), view(2, vec![])];
        let lines = [line(1, 'a', 1), line(2, 'a', 1)];
        let support = |fields: Value| {
            let mut op = json!({"op": "support", "view": 1, "strength": "weak", "lines": [1]});
            for (key, value) in fields.as_object().unwrap() {
                op[key] = value.clone();
            }
            op
        };
        let revise = |fields: Value| {
            let mut op = json!({"op": "revise", "view": 1, "statement": "新", "strength": "weak", "lines": [1]});
            for (key, value) in fields.as_object().unwrap() {
                op[key] = value.clone();
            }
            op
        };
        let reply = ops(json!([
            {"op": "drop"},
            {"op": "support", "view": 1, "lines": [1]},
            support(json!({"strength": "certain"})),
            support(json!({"lines": []})),
            support(json!({"lines": [9]})),
            support(json!({"lines": ["1"]})),
            support(json!({"lines": [1.5]})),
            {"op": "add", "category": "love", "strength": "weak", "lines": [1]},
            add(&"长".repeat(61), json!([1])),
            revise(json!({"statement": "  "})),
            {"op": "add", "category": "job", "statement": "甲", "strength": "weak", "lines": [1]},
            support(json!({"view": 7})),
            support(json!({"view": "1"})),
            revise(json!({"merge": 1})),
            revise(json!({"merge": 9})),
        ]));
        let checked = check(&views, &lines, &[], &reply, &R, &L);
        assert_eq!(
            checked.rejected,
            counts(&[
                ("unknown_op", 1),
                ("strength", 2),
                ("lines", 4),
                ("statement", 3),
                ("category", 1),
                ("view", 2),
                ("merge", 2),
            ])
        );
        assert!(checked.applied.is_empty());
        assert!(checked.writes.is_empty());
    }

    #[test]
    fn good_operations_apply_beside_bad_ones() {
        let views = [view(1, vec![])];
        let lines = [line(1, 'a', 1), line(2, 'a', 1)];
        let reply = ops(json!([
            {"op": "add", "category": "love", "statement": "  感情里坦白比体面重要  ", "strength": "strong", "lines": [1]},
            {"op": "add", "category": "job", "statement": "甲", "strength": "weak", "lines": [1]},
            {"op": "support", "view": 1, "strength": "weak", "lines": [2, 2]},
        ]));
        let checked = check(&views, &lines, &[], &reply, &R, &L);
        assert_eq!(checked.applied, counts(&[("add", 1), ("support", 1)]));
        assert_eq!(checked.rejected, counts(&[("category", 1)]));
        assert_eq!(
            checked.writes,
            [
                added(0, "感情里坦白比体面重要"),
                cite(ViewRef::New(0), 1, Support, Strong),
                cite(stored(1), 2, Support, Weak),
            ]
        );
    }

    #[test]
    fn a_statement_is_measured_in_characters() {
        let lines = [line(1, 'a', 1)];
        let run = |reply: Value| check(&[], &lines, &[], &reply, &R, &L);
        let fits = run(ops(json!([add(&"长".repeat(60), json!([1]))])));
        assert_eq!(fits.applied, counts(&[("add", 1)]));
        let over = run(ops(json!([add(&"长".repeat(61), json!([1]))])));
        assert_eq!(over.rejected, counts(&[("statement", 1)]));
        for reply in [json!({"ops": 3}), json!({})] {
            assert_eq!(run(reply), Checked::default());
        }
    }

    #[test]
    fn oppose_cites_against_and_revise_rewrites() {
        let views = [view(1, vec![])];
        let lines = [line(1, 'a', 1), line(2, 'a', 1)];
        let reply = ops(json!([
            {"op": "oppose", "view": 1, "strength": "weak", "lines": [1]},
        ]));
        let checked = check(&views, &lines, &[], &reply, &R, &L);
        assert_eq!(checked.writes, [cite(stored(1), 1, Oppose, Weak)]);
        assert_eq!(checked.applied, counts(&[("oppose", 1)]));

        let reply = ops(json!([
            {"op": "revise", "view": 1, "merge": null, "statement": "新", "strength": "strong", "lines": [2]},
        ]));
        let checked = check(&views, &lines, &[], &reply, &R, &L);
        assert_eq!(
            checked.writes,
            [
                Write::Revise {
                    view: view_id(1),
                    statement: "新".to_string(),
                    cites: vec![message(2)],
                },
                cite(stored(1), 2, Support, Strong),
            ]
        );
        assert_eq!(checked.applied, counts(&[("revise", 1)]));
    }

    #[test]
    fn a_line_a_view_already_holds_is_not_cited_twice() {
        let lines = [line(1, 'a', 1)];
        let views = [view(1, vec![cited(lines[0], Weak, Support)])];
        let reply = ops(json!([{"op": "support", "view": 1, "strength": "weak", "lines": [1]}]));
        let checked = check(&views, &lines, &[], &reply, &R, &L);
        assert_eq!(checked.applied, counts(&[("support", 1)]));
        assert!(checked.writes.is_empty());

        let reply = ops(json!([{"op": "oppose", "view": 1, "strength": "weak", "lines": [1]}]));
        let checked = check(&views, &lines, &[], &reply, &R, &L);
        assert_eq!(checked.writes, [cite(stored(1), 1, Oppose, Weak)]);
    }

    #[test]
    fn merge_moves_the_evidence_once_and_the_merged_view_is_gone() {
        let lines = [line(1, 'a', 1), line(2, 'a', 1), line(3, 'a', 1)];
        let views = [
            view(1, vec![cited(lines[0], Weak, Support)]),
            view(
                2,
                vec![
                    cited(lines[0], Weak, Support),
                    cited(lines[1], Weak, Support),
                ],
            ),
        ];
        let reply = ops(json!([
            {"op": "revise", "view": 1, "merge": 2, "statement": "甲乙", "strength": "weak", "lines": [3]},
            {"op": "support", "view": 2, "strength": "weak", "lines": [3]},
        ]));
        let checked = check(&views, &lines, &[], &reply, &R, &L);
        assert_eq!(
            checked.writes,
            [
                Write::Merge {
                    from: view_id(2),
                    into: view_id(1)
                },
                Write::Revise {
                    view: view_id(1),
                    statement: "甲乙".to_string(),
                    cites: vec![message(3)],
                },
                cite(stored(1), 3, Support, Weak),
            ]
        );
        assert_eq!(checked.applied, counts(&[("revise", 1)]));
        assert_eq!(checked.rejected, counts(&[("view", 1)]));

        // The kept view holds what came over from the merged one.
        let reply = ops(json!([
            {"op": "revise", "view": 1, "merge": 2, "statement": "甲乙", "strength": "weak", "lines": [2]},
        ]));
        let checked = check(&views, &lines, &[], &reply, &R, &L);
        assert_eq!(checked.writes.len(), 2);
    }

    #[test]
    fn at_the_cap_an_add_evicts_the_stalest_low_view() {
        let low = |n: u128, who: char, day: u32| {
            view(n, vec![cited(line(100 + n, who, day), Weak, Support)])
        };
        let mid = |n: u128| {
            view(
                n,
                vec![
                    cited(line(200 + n, 'a', 1), Weak, Support),
                    cited(line(300 + n, 'b', 1), Weak, Support),
                ],
            )
        };
        let lines = [line(1, 'a', 5)];
        let reply = ops(json!([add("甲", json!([1]))]));
        let after_eviction = |n: u128| {
            vec![
                Write::Evict { view: view_id(n) },
                added(0, "甲"),
                cite(ViewRef::New(0), 1, Support, Weak),
            ]
        };

        let three = Limits { max_views: 3, ..L };
        let views = [low(1, 'a', 3), low(2, 'b', 1), mid(3)];
        let checked = check(&views, &lines, &[], &reply, &R, &three);
        assert_eq!(checked.writes, after_eviction(2));
        assert_eq!(checked.evicted, 1);

        let four = Limits { max_views: 4, ..L };
        let views = [low(1, 'a', 3), low(2, 'b', 1), mid(3), view(4, vec![])];
        let checked = check(&views, &lines, &[], &reply, &R, &four);
        assert_eq!(checked.writes, after_eviction(4));

        let views = [mid(1), mid(2), mid(3)];
        let checked = check(&views, &lines, &[], &reply, &R, &three);
        assert_eq!(checked.rejected, counts(&[("full", 1)]));
        assert!(checked.writes.is_empty());
        assert_eq!(checked.evicted, 0);
    }

    /// A stored view of `category` at `level` (low, mid or high) whose newest
    /// piece is on `day`.
    fn standing(n: u128, category: Category, level: Level, day: u32) -> StoredView {
        let weak = |k: u128, who: char| cited(line(100 * n + k, who, day), Weak, Support);
        let strong =
            |k: u128, who: char, day: u32| cited(line(100 * n + k, who, day), Strong, Support);
        let evidence = match level {
            Level::Past => vec![],
            Level::Low => vec![weak(1, 'a')],
            Level::Mid => vec![weak(1, 'a'), weak(2, 'b')],
            Level::High => vec![
                strong(1, 'a', day - 1),
                strong(2, 'a', day),
                strong(3, 'b', day - 1),
                strong(4, 'b', day),
            ],
        };
        let stored = StoredView {
            category,
            ..view(n, evidence)
        };
        let evidence: Vec<_> = stored.evidence.iter().map(Cited::evidence).collect();
        assert_eq!(confidence(&evidence, &R).level, level);
        stored
    }

    fn add_in(category: Category, statement: &str, strength: Strength, number: u32) -> Value {
        json!({
            "op": "add", "category": category.as_str(), "statement": statement,
            "strength": strength.as_str(), "lines": [number],
        })
    }

    /// The writes of a reply whose one `add` took the place of stored view `n`.
    fn took_the_place_of(n: u128, category: Category) -> Vec<Write> {
        vec![
            Write::Evict { view: view_id(n) },
            Write::Add {
                new: 0,
                category,
                statement: "甲".to_string(),
            },
            cite(ViewRef::New(0), 1, Support, Weak),
        ]
    }

    /// Spec 2026-12-26 §5.4.
    #[test]
    fn at_the_cap_a_small_category_takes_a_place_from_the_largest() {
        use Category::{Kink, Life, Love};
        let views = [
            standing(1, Kink, Level::Mid, 11),
            standing(2, Kink, Level::Mid, 12),
            standing(3, Kink, Level::High, 10),
            standing(4, Love, Level::Mid, 13),
        ];
        let lines = [line(1, 'a', 20)];
        let four = Limits { max_views: 4, ..L };
        for category in [Life, Love] {
            let reply = ops(json!([add_in(category, "甲", Weak, 1)]));
            let checked = check(&views, &lines, &[], &reply, &R, &four);
            assert_eq!(checked.writes, took_the_place_of(1, category));
            assert_eq!(checked.evicted, 1);
            assert!(checked.rejected.is_empty());
        }
    }

    #[test]
    fn a_category_one_short_of_the_largest_is_still_full() {
        use Category::{Kink, Love};
        let views = [
            standing(1, Kink, Level::Mid, 1),
            standing(2, Kink, Level::Mid, 2),
            standing(3, Kink, Level::Mid, 3),
            standing(4, Love, Level::Mid, 4),
            standing(5, Love, Level::Mid, 5),
        ];
        let lines = [line(1, 'a', 20)];
        let five = Limits { max_views: 5, ..L };
        for category in [Love, Kink] {
            let reply = ops(json!([add_in(category, "甲", Weak, 1)]));
            let checked = check(&views, &lines, &[], &reply, &R, &five);
            assert_eq!(checked.rejected, counts(&[("full", 1)]));
            assert!(checked.writes.is_empty());
            assert_eq!(checked.evicted, 0);
        }
    }

    #[test]
    fn a_low_view_goes_first_whatever_its_category() {
        use Category::{Kink, Life, Love};
        let views = [
            standing(1, Kink, Level::Mid, 1),
            standing(2, Kink, Level::Mid, 2),
            standing(3, Kink, Level::Mid, 3),
            standing(4, Love, Level::Low, 15),
        ];
        let lines = [line(1, 'a', 20)];
        let reply = ops(json!([add_in(Life, "甲", Weak, 1)]));
        let four = Limits { max_views: 4, ..L };
        let checked = check(&views, &lines, &[], &reply, &R, &four);
        assert_eq!(checked.writes, took_the_place_of(4, Life));
        assert_eq!(checked.evicted, 1);
    }

    #[test]
    fn the_largest_categorys_view_of_the_same_reply_can_be_the_one_evicted() {
        use Category::{Kink, Life};
        let views = [
            standing(1, Kink, Level::High, 11),
            standing(2, Kink, Level::High, 12),
        ];
        let lines = [line(1, 'a', 20), line(2, 'a', 20)];
        let reply = ops(json!([
            add_in(Kink, "甲", Stated, 1),
            add_in(Life, "乙", Weak, 2),
        ]));
        let three = Limits { max_views: 3, ..L };
        let checked = check(&views, &lines, &[], &reply, &R, &three);
        assert_eq!(
            checked.writes,
            [
                Write::Add {
                    new: 1,
                    category: Life,
                    statement: "乙".to_string(),
                },
                cite(ViewRef::New(1), 2, Support, Weak),
            ]
        );
        assert_eq!(checked.applied, counts(&[("add", 2)]));
        assert_eq!(checked.evicted, 1);
    }

    #[test]
    fn several_largest_categories_are_searched_together() {
        use Category::{Kink, Life, Love};
        let views = [
            standing(1, Kink, Level::High, 11),
            standing(2, Kink, Level::High, 12),
            standing(3, Love, Level::Mid, 15),
            standing(4, Love, Level::High, 10),
        ];
        let lines = [line(1, 'a', 20)];
        let reply = ops(json!([add_in(Life, "甲", Weak, 1)]));
        let four = Limits { max_views: 4, ..L };
        let checked = check(&views, &lines, &[], &reply, &R, &four);
        assert_eq!(checked.writes, took_the_place_of(3, Life));
        assert_eq!(checked.evicted, 1);
    }

    #[test]
    fn the_place_is_taken_from_the_largest_category_even_when_a_smaller_one_holds_a_lower_level() {
        use Category::{Kink, Love};
        let views = [
            standing(1, Kink, Level::High, 13),
            standing(2, Kink, Level::High, 11),
            standing(3, Kink, Level::High, 14),
            standing(4, Kink, Level::High, 12),
            standing(5, Love, Level::Mid, 1),
            standing(6, Love, Level::Mid, 2),
        ];
        let lines = [line(1, 'a', 20)];
        let reply = ops(json!([add_in(Love, "甲", Weak, 1)]));
        let six = Limits { max_views: 6, ..L };
        let checked = check(&views, &lines, &[], &reply, &R, &six);
        assert_eq!(checked.writes, took_the_place_of(2, Love));
        assert_eq!(checked.evicted, 1);
        assert!(checked.rejected.is_empty());
    }

    #[test]
    fn an_add_evicted_by_a_later_add_of_the_same_reply_leaves_no_write() {
        let lines = [line(1, 'a', 1), line(2, 'a', 1)];
        let reply = ops(json!([add("甲", json!([1])), add("乙", json!([2]))]));
        let one = Limits { max_views: 1, ..L };
        let checked = check(&[], &lines, &[], &reply, &R, &one);
        assert_eq!(
            checked.writes,
            [added(1, "乙"), cite(ViewRef::New(1), 2, Support, Weak)]
        );
        assert_eq!(checked.applied, counts(&[("add", 2)]));
        assert_eq!(checked.evicted, 1);
    }

    #[test]
    fn a_cited_habit_line_gives_one_weak_piece_per_persona_and_day() {
        let lines = [line(1, 'a', 1), line(2, 'a', 1)];
        let habits = [vec![
            at(11, 'a', 1, 10),
            at(12, 'a', 1, 11),
            at(13, 'b', 1, 12),
            at(14, 'a', 2, 10),
        ]];
        let reply = ops(json!([
            {"op": "add", "category": "kink", "statement": "甲", "strength": "strong", "lines": [1, 3]},
        ]));
        let checked = check(&[], &lines, &habits, &reply, &R, &L);
        assert_eq!(
            checked.writes[1..],
            [
                cite(ViewRef::New(0), 1, Support, Strong),
                cite(ViewRef::New(0), 11, Support, Weak),
                cite(ViewRef::New(0), 13, Support, Weak),
                cite(ViewRef::New(0), 14, Support, Weak),
            ]
        );

        let past_the_end = ops(json!([add("甲", json!([4]))]));
        let checked = check(&[], &lines, &habits, &past_the_end, &R, &L);
        assert_eq!(checked.rejected, counts(&[("lines", 1)]));
        let no_press = ops(json!([add("甲", json!([3]))]));
        let checked = check(&[], &lines, &[vec![]], &no_press, &R, &L);
        assert_eq!(checked.rejected, counts(&[("lines", 1)]));
    }

    #[test]
    fn presses_alone_never_make_a_view_high() {
        let habits = [vec![
            at(11, 'a', 1, 10),
            at(12, 'b', 1, 11),
            at(13, 'a', 2, 10),
            at(14, 'b', 2, 11),
        ]];
        let reply = ops(json!([
            {"op": "add", "category": "kink", "statement": "甲", "strength": "stated", "lines": [1]},
        ]));
        let checked = check(&[], &[], &habits, &reply, &R, &L);
        let evidence: Vec<_> = checked
            .writes
            .iter()
            .filter_map(|write| match write {
                Write::Cite {
                    message,
                    stance,
                    strength,
                    ..
                } => {
                    let press = *habits[0].iter().find(|l| l.message == *message)?;
                    Some(cited(press, *strength, *stance).evidence())
                }
                _ => None,
            })
            .collect();
        assert_eq!(read(&evidence, &R), (Level::Mid, 4, 4, 0));
    }
}
