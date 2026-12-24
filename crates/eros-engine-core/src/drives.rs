// SPDX-License-Identifier: AGPL-3.0-only AND MIT
//
// The dynamics in this file are ported from Drivesoid v2.0.0
// (https://github.com/A1batr055/Drivesoid, `src/worker.js`), which is under
// the MIT License:
//
// Copyright (c) 2026 A1batr055
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! The persona's own state as ten continuous values, and how they move
//! (spec 2026-12-20-need-system-2-0-design.md §5–§7): the four needs and six
//! feelings, under the dynamics of Drivesoid v2.0.0. Pure: a state and its
//! inputs go in, a state comes out; no clock and no randomness.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::needs::NeedLevel;

/// One dimension of her state. The first four are needs: they rest in the
/// middle and mean something at both ends. The other six are feelings: they
/// rest low and mean something only as they rise, four of them negative and
/// two positive (spec §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dim {
    Social,
    Emotional,
    Outing,
    Indulgence,
    Anxiety,
    Dejection,
    Irritability,
    Fear,
    Elation,
    Play,
}

impl Dim {
    pub const ALL: [Dim; 10] = [
        Dim::Social,
        Dim::Emotional,
        Dim::Outing,
        Dim::Indulgence,
        Dim::Anxiety,
        Dim::Dejection,
        Dim::Irritability,
        Dim::Fear,
        Dim::Elation,
        Dim::Play,
    ];

    /// A feeling rests low and reads by the feelings' thresholds.
    pub fn is_feeling(self) -> bool {
        self.is_negative() || matches!(self, Dim::Elation | Dim::Play)
    }

    /// Drivesoid's `NEG_DIMS`: relief on these stops at the mood.
    pub fn is_negative(self) -> bool {
        matches!(
            self,
            Dim::Anxiety | Dim::Dejection | Dim::Irritability | Dim::Fear
        )
    }

    /// Whether the dimension has a slow `mood` under its `base` (spec §5.2).
    /// The two appetites do not: their mood is their temperament.
    pub fn has_mood_layer(self) -> bool {
        !matches!(self, Dim::Outing | Dim::Indulgence)
    }
}

/// One value in `0..=1` per dimension.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Values {
    pub social: f64,
    pub emotional: f64,
    pub outing: f64,
    pub indulgence: f64,
    pub anxiety: f64,
    pub dejection: f64,
    pub irritability: f64,
    pub fear: f64,
    pub elation: f64,
    pub play: f64,
}

impl Values {
    pub fn get(&self, dim: Dim) -> f64 {
        match dim {
            Dim::Social => self.social,
            Dim::Emotional => self.emotional,
            Dim::Outing => self.outing,
            Dim::Indulgence => self.indulgence,
            Dim::Anxiety => self.anxiety,
            Dim::Dejection => self.dejection,
            Dim::Irritability => self.irritability,
            Dim::Fear => self.fear,
            Dim::Elation => self.elation,
            Dim::Play => self.play,
        }
    }

    pub fn set(&mut self, dim: Dim, value: f64) {
        *match dim {
            Dim::Social => &mut self.social,
            Dim::Emotional => &mut self.emotional,
            Dim::Outing => &mut self.outing,
            Dim::Indulgence => &mut self.indulgence,
            Dim::Anxiety => &mut self.anxiety,
            Dim::Dejection => &mut self.dejection,
            Dim::Irritability => &mut self.irritability,
            Dim::Fear => &mut self.fear,
            Dim::Elation => &mut self.elation,
            Dim::Play => &mut self.play,
        } = value;
    }
}

/// Where a dimension rests, how fast its `base` returns, and the lowest it
/// goes (spec §5.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub temperament: f64,
    pub tau_hours: f64,
    pub floor: f64,
}

/// The parameters of `dim` for a persona with `habits` habit keys set to
/// `true`. The feelings' rows are Drivesoid's `DIMS` and `DIM_FLOOR`; only
/// `indulgence` reads `habits`: with one or more it rests high, and the more
/// there are the sooner it returns.
pub fn params(dim: Dim, habits: usize) -> Params {
    let (temperament, tau_hours, floor) = match dim {
        Dim::Social => (0.50, 6.0, 0.10),
        Dim::Emotional | Dim::Outing => (0.50, 8.0, 0.10),
        Dim::Indulgence => match habits {
            0 => (0.50, 8.0, 0.10),
            1 => (0.70, 12.0, 0.10),
            2 => (0.70, 8.0, 0.10),
            _ => (0.70, 4.0, 0.10),
        },
        Dim::Anxiety => (0.20, 5.0, 0.02),
        Dim::Dejection => (0.15, 8.0, 0.0),
        Dim::Irritability => (0.15, 3.0, 0.0),
        Dim::Fear => (0.0, 7.0, 0.0),
        Dim::Elation => (0.20, 3.0, 0.02),
        Dim::Play => (0.25, 3.0, 0.03),
    };
    Params {
        temperament,
        tau_hours,
        floor,
    }
}

/// The level `value` reads as (spec §5.3). A need is `mid` from 0.35 to
/// 0.65, a feeling from 0.45 to 0.65.
pub fn level(dim: Dim, value: f64) -> NeedLevel {
    let low_under = if dim.is_feeling() { 0.45 } else { 0.35 };
    if value < low_under {
        NeedLevel::Low
    } else if value > 0.65 {
        NeedLevel::High
    } else {
        NeedLevel::Mid
    }
}

/// A nominal change to one dimension; see [`apply_deltas`].
pub type Delta = (Dim, f64);

/// What the judge reads the user's message as (spec §7.1): Drivesoid's
/// classifier labels, without the two that move only dimensions left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Label {
    Affectionate,
    Playful,
    Vulnerable,
    Reassuring,
    Cold,
    Conflict,
    Distant,
    Struggling,
    Hostile,
    FearSeparation,
    FearDeath,
    FearConcern,
    FearGeneral,
    Neutral,
}

impl Label {
    /// What the label does, as nominal deltas (spec §7.1). The negative
    /// feelings' values and `play`'s are Drivesoid's `LABEL_DELTAS`; `social`
    /// takes its `longing` column; `emotional` is the engine's own, and so is
    /// `elation` but for its fall on `fear_death`: playing moves `play`, good
    /// things happening move `elation`, where Drivesoid has one label raise
    /// both alike. No label moves an appetite.
    pub fn deltas(self) -> &'static [Delta] {
        use Dim::*;
        match self {
            Label::Affectionate => &[
                (Anxiety, -0.18),
                (Fear, -0.08),
                (Social, -0.10),
                (Emotional, -0.20),
                (Elation, 0.10),
            ],
            Label::Playful => &[
                (Irritability, -0.10),
                (Emotional, -0.08),
                (Elation, 0.08),
                (Play, 0.20),
            ],
            Label::Vulnerable => &[(Anxiety, 0.12), (Dejection, 0.08)],
            Label::Reassuring => &[(Anxiety, -0.25), (Fear, -0.15), (Emotional, -0.25)],
            Label::Cold => &[
                (Anxiety, 0.15),
                (Dejection, 0.12),
                (Social, 0.10),
                (Emotional, 0.15),
            ],
            Label::Conflict => &[
                (Anxiety, 0.20),
                (Dejection, 0.15),
                (Irritability, 0.15),
                (Emotional, 0.15),
            ],
            Label::Distant => &[
                (Anxiety, 0.12),
                (Dejection, 0.10),
                (Social, 0.12),
                (Emotional, 0.12),
            ],
            Label::Struggling => &[(Anxiety, 0.12), (Dejection, 0.12)],
            Label::Hostile => &[
                (Anxiety, 0.18),
                (Dejection, 0.22),
                (Irritability, 0.12),
                (Emotional, 0.18),
            ],
            Label::FearSeparation => &[
                (Anxiety, 0.15),
                (Dejection, 0.10),
                (Irritability, 0.08),
                (Fear, 0.20),
                (Social, 0.15),
            ],
            Label::FearDeath => &[
                (Anxiety, 0.30),
                (Irritability, 0.20),
                (Fear, 0.35),
                (Elation, -0.10),
                (Play, -0.15),
            ],
            Label::FearConcern => &[(Anxiety, 0.20), (Fear, 0.28), (Social, 0.12)],
            Label::FearGeneral => &[(Anxiety, 0.10), (Fear, 0.20)],
            Label::Neutral => &[(Anxiety, -0.05), (Social, -0.04)],
        }
    }

    fn is_fear(self) -> bool {
        matches!(
            self,
            Label::FearSeparation | Label::FearDeath | Label::FearConcern | Label::FearGeneral
        )
    }

    /// Drivesoid's `NEG_CTX_LABELS`: what makes the recent context negative.
    fn is_negative_context(self) -> bool {
        self.is_fear()
            || matches!(
                self,
                Label::Cold | Label::Conflict | Label::Distant | Label::Hostile | Label::Struggling
            )
    }

    /// Drivesoid's `SOOTHING_LABELS`.
    fn is_soothing(self) -> bool {
        matches!(
            self,
            Label::Affectionate | Label::Playful | Label::Reassuring
        )
    }

    /// A message after which being left unanswered weighs more (spec §7.5).
    /// Drivesoid counts `affectionate` too; where affectionate messages are
    /// the ordinary ones, that has her uneasy after most of them.
    fn is_high_stakes(self) -> bool {
        self == Label::Vulnerable
    }
}

/// A label and the time of the message it was given to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Labelled {
    pub label: Label,
    pub at: DateTime<Utc>,
}

/// How many recent labels are kept (Drivesoid's `RECENT_LABEL_KEEP`).
const LABELS_KEPT: usize = 8;

/// Her state at the moment of one user message. The time itself is the
/// message row's, not stored here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// The fast value of each dimension: what she feels now.
    pub base: Values,
    /// The slow value under it, which `base` returns to.
    pub mood: Values,
    /// The most recent labels, newest first. An entry this version cannot
    /// read (a label added later) is skipped, not an error: the rest of
    /// the state still reads.
    #[serde(default, deserialize_with = "known_labels")]
    pub labels: Vec<Labelled>,
    /// What `fear_*` labels have added to `fear` in the current run of
    /// messages.
    #[serde(default)]
    pub fear_run: f64,
    /// Whether the turn ended with her speaking, so that she is now waiting
    /// on an answer (spec §7.5).
    #[serde(default = "yes")]
    pub replied: bool,
}

fn yes() -> bool {
    true
}

fn known_labels<'de, D>(d: D) -> Result<Vec<Labelled>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let entries = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(entries
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect())
}

impl State {
    /// The state of a persona nothing has happened to: every dimension at
    /// its temperament.
    pub fn at_rest(habits: usize) -> State {
        let mut base = Values {
            social: 0.0,
            emotional: 0.0,
            outing: 0.0,
            indulgence: 0.0,
            anxiety: 0.0,
            dejection: 0.0,
            irritability: 0.0,
            fear: 0.0,
            elation: 0.0,
            play: 0.0,
        };
        for dim in Dim::ALL {
            base.set(dim, params(dim, habits).temperament);
        }
        State {
            base,
            mood: base,
            labels: Vec::new(),
            fear_run: 0.0,
            replied: true,
        }
    }
}

/// `value` in `0..=1`; one that is not a number reads as `fallback`.
fn in_range(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

/// `state` as the functions here read it: every value in range, a value
/// that is not a number at the dimension's temperament (with no habits),
/// and the newest labels, newest first, no more than are kept.
fn sanitized(state: &State) -> State {
    let mut s = state.clone();
    for dim in Dim::ALL {
        let rest = params(dim, 0).temperament;
        s.base.set(dim, in_range(s.base.get(dim), rest));
        s.mood.set(dim, in_range(s.mood.get(dim), rest));
    }
    s.labels.sort_by_key(|l| std::cmp::Reverse(l.at));
    s.labels.truncate(LABELS_KEPT);
    s.fear_run = in_range(s.fear_run, 0.0).min(FEAR_LABEL_CAP);
    s
}

/// Apply nominal `deltas` to `state.base` (Drivesoid's `applyDeltas`). The
/// effect depends on where the value is: a rise scales with the headroom
/// left, a fall with the level, and at 0.5 either equals the nominal delta.
/// A fall on a negative feeling stops at its mood: soothing calms the
/// moment, not what lies under it. Nothing goes under its floor.
pub fn apply_deltas(state: &mut State, deltas: &[Delta]) {
    for &(dim, d) in deltas {
        let x = state.base.get(dim);
        let eff = if d > 0.0 {
            d * 2.0 * (1.0 - x)
        } else {
            d * 2.0 * x
        };
        let mut next = (x + eff).max(params(dim, 0).floor);
        if d < 0.0 && dim.is_negative() {
            next = next.max(x.min(state.mood.get(dim)));
        }
        state.base.set(dim, in_range(next, x));
    }
}

/// How long a label stays recent: the window of habituation, of the context
/// valence, and of one run of messages (Drivesoid's `RECENT_LABEL_WINDOW_MS`
/// and its 15-minute segment).
const RECENT_MINUTES: i64 = 15;
/// Each earlier repeat of a label inside the window scales it by this.
const HABITUATION_FACTOR: f64 = 0.7;
/// The most one label moves one dimension, after habituation.
const LABEL_DELTA_MAX: f64 = 0.25;
/// The most a run of `fear_*` labels adds to `fear`.
const FEAR_LABEL_CAP: f64 = 0.60;

// The structural effect of a message (Drivesoid's `MSG_*`): contact resolves
// absence and always applies; soothing is withheld in a negative context,
// where a message is contact, not comfort.
const MSG_CONTACT: &[Delta] = &[(Dim::Social, -0.06)];
const MSG_SOOTHE: &[Delta] = &[
    (Dim::Dejection, -0.08),
    (Dim::Anxiety, -0.025),
    (Dim::Irritability, -0.020),
];
const MSG_ANXIETY_COMP: f64 = -0.075;
const MSG_IRRITABILITY_COMP: f64 = -0.060;
// Timing signals carry arousal, not direction; they borrow it from the
// recent context and do nothing when there is none.
const MSG_QUICK_REPLY: &[Delta] = &[(Dim::Anxiety, -0.10), (Dim::Elation, 0.10)];
const MSG_QUICK_REPLY_NEG: &[Delta] = &[(Dim::Anxiety, 0.05), (Dim::Irritability, 0.05)];
const MSG_HOT_CONV: &[Delta] = &[
    (Dim::Social, -0.20),
    (Dim::Play, 0.12),
    (Dim::Elation, 0.10),
];
const MSG_HOT_CONV_NEG: &[Delta] = &[(Dim::Anxiety, 0.06), (Dim::Irritability, 0.06)];
/// Being woken (Drivesoid's `sleep_interrupt`).
const WOKEN: &[Delta] = &[(Dim::Irritability, 0.12)];

/// The direction of the recent conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Valence {
    Positive,
    Negative,
    Unknown,
}

/// The labels of `labels` given in the window before `at`.
fn recent_labels(labels: &[Labelled], at: DateTime<Utc>) -> impl Iterator<Item = Label> + '_ {
    labels
        .iter()
        .filter(move |l| {
            let age = at - l.at;
            age >= chrono::Duration::zero() && age < chrono::Duration::minutes(RECENT_MINUTES)
        })
        .map(|l| l.label)
}

/// How the recent labels read at `at` (Drivesoid's `contextValence`):
/// negative when half of them or more are, unknown when there are none.
pub fn valence(labels: &[Labelled], at: DateTime<Utc>) -> Valence {
    let (mut all, mut negative) = (0, 0);
    for label in recent_labels(labels, at) {
        all += 1;
        negative += usize::from(label.is_negative_context());
    }
    if all == 0 {
        Valence::Unknown
    } else if negative * 2 >= all {
        Valence::Negative
    } else {
        Valence::Positive
    }
}

/// Apply what a message itself does. As [`apply_deltas`], but a fall in
/// `social` stops at its temperament: company answers the want for it and
/// does not turn it into wanting to be left alone. (Drivesoid's `longing`
/// has no such end: low longing is only not missing someone.)
fn apply_from_message(state: &mut State, deltas: &[Delta]) {
    for &(dim, d) in deltas {
        let before = state.base.get(dim);
        apply_deltas(state, &[(dim, d)]);
        if dim == Dim::Social && d < 0.0 {
            let stop = before.min(params(dim, 0).temperament);
            state.base.set(dim, state.base.get(dim).max(stop));
        }
    }
}

/// One user message and what the turn knows about it.
#[derive(Debug, Clone, Copy)]
pub struct Turn<'a> {
    /// When the message was sent.
    pub at: DateTime<Utc>,
    /// The judge's label, `None` when it gave none.
    pub label: Option<Label>,
    /// The message came quickly after her last reply.
    pub quick_reply: bool,
    /// The message is one of many in a short while.
    pub hot_conversation: bool,
    /// The message woke her.
    pub wakes: bool,
    /// What an accepted gesture or give does.
    pub accepted: &'a [Delta],
    /// Whether the turn ends with her speaking.
    pub replied: bool,
}

/// `state` after the label of a message sent at `at`: the label's deltas,
/// habituated over its repeats among the recent labels, and the label recorded.
pub fn apply_label(state: &State, label: Label, at: DateTime<Utc>) -> State {
    let mut s = sanitized(state);
    let repeats = recent_labels(&s.labels, at).filter(|l| *l == label).count();
    let habituation = HABITUATION_FACTOR.powi(repeats as i32);
    for &(dim, nominal) in label.deltas() {
        let mut d = (nominal * habituation).clamp(-LABEL_DELTA_MAX, LABEL_DELTA_MAX);
        if dim == Dim::Fear && label.is_fear() {
            d = d.min(FEAR_LABEL_CAP - s.fear_run).max(0.0);
            s.fear_run += d;
        }
        apply_from_message(&mut s, &[(dim, d)]);
    }
    if label.is_soothing() {
        apply_deltas(
            &mut s,
            &[
                (Dim::Anxiety, MSG_ANXIETY_COMP * habituation),
                (Dim::Irritability, MSG_IRRITABILITY_COMP * habituation),
            ],
        );
    }
    s.labels.insert(0, Labelled { label, at });
    s.labels.truncate(LABELS_KEPT);
    s
}

/// `state`, as of the previous message at `since`, after the message of
/// `turn` (spec §8.3). Time between the two is not applied here: fold to
/// `turn.at` with [`advance`] first.
pub fn apply_turn(state: &State, since: DateTime<Utc>, turn: &Turn) -> State {
    let mut s = sanitized(state);
    if turn.at - since > chrono::Duration::minutes(RECENT_MINUTES) {
        s.fear_run = 0.0;
    }
    let context = valence(&s.labels, turn.at);
    if turn.wakes {
        apply_deltas(&mut s, WOKEN);
    }
    apply_from_message(&mut s, MSG_CONTACT);
    if context != Valence::Negative {
        apply_deltas(&mut s, MSG_SOOTHE);
    }
    for (on, positive, negative) in [
        (turn.quick_reply, MSG_QUICK_REPLY, MSG_QUICK_REPLY_NEG),
        (turn.hot_conversation, MSG_HOT_CONV, MSG_HOT_CONV_NEG),
    ] {
        match (on, context) {
            (true, Valence::Positive) => apply_from_message(&mut s, positive),
            (true, Valence::Negative) => apply_from_message(&mut s, negative),
            _ => {}
        }
    }
    if let Some(label) = turn.label {
        s = apply_label(&s, label, turn.at);
    }
    apply_deltas(&mut s, turn.accepted);
    s.replied = turn.replied;
    s
}

// The mood layer (Drivesoid's `MOOD_*`): `base` decays toward `mood`; `mood`
// follows `base` and slowly returns to the temperament; sleep brings it back
// faster. Following is gated by how far apart the two are, so an intense
// episode imprints on the mood faster than an everyday fluctuation.
const MOOD_FOLLOW_TAU_H: f64 = 12.0;
const MOOD_RETURN_TAU_H: f64 = 72.0;
const MOOD_SLEEP_RETURN_MULT: f64 = 3.0;
const MOOD_CONSOLIDATION_GAIN: f64 = 4.0;
const MOOD_CONSOLIDATION_MIN: f64 = 0.25;
const MOOD_CONSOLIDATION_MAX: f64 = 2.5;

/// Run the anchor chain over `hours` that are wholly awake or wholly asleep
/// (Drivesoid's `decayBaseTo`). A dimension without a mood layer holds its
/// mood at the temperament, so its base returns straight there.
fn decay(state: &mut State, hours: f64, asleep: bool, habits: usize) {
    if hours.is_nan() || hours <= 0.0 {
        return;
    }
    let return_tau = if asleep {
        MOOD_RETURN_TAU_H / MOOD_SLEEP_RETURN_MULT
    } else {
        MOOD_RETURN_TAU_H
    };
    let ret = (-hours / return_tau).exp();
    for dim in Dim::ALL {
        let p = params(dim, habits);
        let base = state.base.get(dim);
        let mood = if dim.has_mood_layer() {
            let mood = state.mood.get(dim);
            let gain = (MOOD_CONSOLIDATION_GAIN * (base - mood).abs())
                .clamp(MOOD_CONSOLIDATION_MIN, MOOD_CONSOLIDATION_MAX);
            let follow = 1.0 - (-hours * gain / MOOD_FOLLOW_TAU_H).exp();
            let followed = mood + (base - mood) * follow;
            (p.temperament + (followed - p.temperament) * ret).clamp(p.floor, 1.0)
        } else {
            p.temperament
        };
        state.mood.set(dim, mood);
        state
            .base
            .set(dim, mood + (base - mood) * (-hours / p.tau_hours).exp());
    }
}

/// Something that happened to her at a moment between two messages, as the
/// nominal deltas it carries.
#[derive(Debug, Clone, PartialEq)]
pub struct Timed {
    pub at: DateTime<Utc>,
    pub deltas: Vec<Delta>,
}

/// A stretch of time, here one she slept through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
}

/// `social` over an absence (spec §7.5): so much per awake hour, up to a
/// cap, added once at the read and held until the user is back. This is the
/// engine's own. Drivesoid's time accumulation (`TIME_PER_HOUR`, with
/// `TIME_CAPS` per absence) is not ported: its caps are never reset once a
/// state exists, so in effect each is spent once in a lifetime, and spent
/// per absence they keep an ordinary day's anxiety raised.
const AWAY_SOCIAL: (f64, f64) = (0.017, 0.35);
/// The fold steps by the hour over this many days before the read; a state
/// older than that has come to rest by then however it is stepped.
const STEPPED_DAYS: i64 = 400;

/// What being left unanswered adds, at minutes after her message
/// (Drivesoid's `UNANSWERED`), and the most `anxiety` it adds in all
/// (`ANXIETY_UNANSWERED_CAP`): after an ordinary message, and after one
/// with more at stake.
type Milestones = (&'static [(i64, &'static [Delta])], f64);
const UNANSWERED_NORMAL: Milestones = (
    &[
        (60, &[(Dim::Anxiety, 0.04), (Dim::Irritability, 0.03)]),
        (120, &[(Dim::Anxiety, 0.03)]),
    ],
    0.10,
);
const UNANSWERED_HIGH: Milestones = (
    &[
        (30, &[(Dim::Anxiety, 0.12), (Dim::Irritability, 0.08)]),
        (60, &[(Dim::Anxiety, 0.10)]),
        (120, &[(Dim::Anxiety, 0.08)]),
    ],
    0.28,
);

fn hours_between(from: DateTime<Utc>, to: DateTime<Utc>) -> f64 {
    (to - from).num_milliseconds() as f64 / 3_600_000.0
}

/// The `spans` that overlap `from..=to`, sorted, overlapping ones joined and
/// empty ones dropped. A span is kept whole: one that runs past `to`, or
/// starts at it, has her asleep at `to`.
fn merged(spans: &[Span], from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<Span> {
    let mut kept: Vec<Span> = spans
        .iter()
        .copied()
        .filter(|s| s.from < s.to && s.from <= to && s.to > from)
        .collect();
    kept.sort_by_key(|s| s.from);
    let mut out: Vec<Span> = Vec::new();
    for s in kept {
        match out.last_mut() {
            Some(last) if s.from <= last.to => last.to = last.to.max(s.to),
            _ => out.push(s),
        }
    }
    out
}

/// `state`, stored at `from`, as it reads at `to` (spec §8.3): decay, the
/// milestones of being left unanswered, each of `inputs` at its time, sleep
/// over the `asleep` spans, and what the absence adds to `social`.
///
/// Call it once, from a stored state to the moment of the read. It does not
/// compose: folding to a midpoint and on from there is not the same fold,
/// because an absence is measured from the stored state.
pub fn advance(
    state: &State,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    inputs: &[Timed],
    asleep: &[Span],
    habits: usize,
) -> State {
    let mut s = sanitized(state);
    if to <= from {
        return s;
    }
    let mut inputs: Vec<&Timed> = inputs
        .iter()
        .filter(|i| i.at > from && i.at <= to)
        .collect();
    inputs.sort_by_key(|i| i.at);
    let asleep = merged(asleep, from, to);
    let sleeping_at = |t: DateTime<Utc>| asleep.iter().any(|s| s.from <= t && t < s.to);

    // Being left unanswered, when she spoke last. The wait ends when she
    // falls asleep (Drivesoid's `sleep_start` clears the thread): what has
    // not landed by then never does.
    let mut waiting = s.replied;
    let (milestones, anxiety_cap) = if !s.replied {
        (&[][..], 0.0)
    } else if recent_labels(&s.labels, from).any(Label::is_high_stakes) {
        UNANSWERED_HIGH
    } else {
        UNANSWERED_NORMAL
    };
    let mut due: Vec<(DateTime<Utc>, &[Delta])> = milestones
        .iter()
        .map(|&(minutes, deltas)| (from + chrono::Duration::minutes(minutes), deltas))
        .collect();
    let mut milestone_anxiety = 0.0;

    // Every step is wholly awake or wholly asleep and at most an hour long:
    // how fast the mood follows is read at the start of a step.
    let mut bounds: Vec<DateTime<Utc>> = inputs.iter().map(|i| i.at).collect();
    bounds.extend(asleep.iter().flat_map(|s| [s.from, s.to]));
    bounds.extend(due.iter().map(|(at, _)| *at));
    let mut t = from.max(to - chrono::Duration::days(STEPPED_DAYS));
    while t < to {
        bounds.push(t);
        t += chrono::Duration::hours(1);
    }
    bounds.push(to);
    bounds.retain(|b| *b > from && *b <= to);
    bounds.sort();
    bounds.dedup();

    let mut inputs = inputs.into_iter().peekable();
    let mut at = from;
    for next in bounds {
        let slept = sleeping_at(at);
        decay(&mut s, hours_between(at, next), slept, habits);
        at = next;
        while let Some(input) = inputs.next_if(|i| i.at <= at) {
            apply_deltas(&mut s, &input.deltas);
        }
        if slept || !waiting || sleeping_at(at) {
            waiting = false;
            due.clear();
        } else {
            due.retain(|&(when, deltas)| {
                if when > at {
                    return true;
                }
                for &(dim, mut d) in deltas {
                    if dim == Dim::Anxiety {
                        d = d.min(anxiety_cap - milestone_anxiety).max(0.0);
                        milestone_anxiety += d;
                    }
                    apply_deltas(&mut s, &[(dim, d)]);
                }
                false
            });
        }
    }

    let slept_hours: f64 = asleep
        .iter()
        .map(|s| hours_between(s.from.max(from), s.to.min(to)))
        .sum();
    let awake_hours = hours_between(from, to) - slept_hours;
    s.base.social = (s.base.social + (AWAY_SOCIAL.0 * awake_hours).min(AWAY_SOCIAL.1)).min(1.0);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::needs::NeedLevel::{High, Low, Mid};

    #[test]
    fn params_match_the_spec_table() {
        let want = [
            (Dim::Social, 0.50, 6.0, 0.10),
            (Dim::Emotional, 0.50, 8.0, 0.10),
            (Dim::Outing, 0.50, 8.0, 0.10),
            (Dim::Indulgence, 0.50, 8.0, 0.10),
            (Dim::Anxiety, 0.20, 5.0, 0.02),
            (Dim::Dejection, 0.15, 8.0, 0.0),
            (Dim::Irritability, 0.15, 3.0, 0.0),
            (Dim::Fear, 0.0, 7.0, 0.0),
            (Dim::Elation, 0.20, 3.0, 0.02),
            (Dim::Play, 0.25, 3.0, 0.03),
        ];
        for (dim, temperament, tau_hours, floor) in want {
            assert_eq!(
                params(dim, 0),
                Params {
                    temperament,
                    tau_hours,
                    floor
                },
                "{dim:?}"
            );
        }
    }

    #[test]
    fn indulgence_follows_the_habit_count() {
        for (habits, tau_hours) in [(1, 12.0), (2, 8.0), (3, 4.0), (12, 4.0)] {
            let p = params(Dim::Indulgence, habits);
            assert_eq!((p.temperament, p.tau_hours), (0.70, tau_hours), "{habits}");
        }
        for dim in Dim::ALL {
            if dim != Dim::Indulgence {
                assert_eq!(params(dim, 0), params(dim, 3), "{dim:?}");
            }
        }
    }

    #[test]
    fn levels_use_the_two_threshold_sets() {
        for (value, want) in [(0.349, Low), (0.35, Mid), (0.65, Mid), (0.651, High)] {
            assert_eq!(level(Dim::Social, value), want, "need {value}");
        }
        for (value, want) in [(0.449, Low), (0.45, Mid), (0.65, Mid), (0.651, High)] {
            assert_eq!(level(Dim::Anxiety, value), want, "feeling {value}");
            assert_eq!(level(Dim::Play, value), want, "positive feeling {value}");
        }
    }

    #[test]
    fn only_the_two_appetites_lack_a_mood_layer() {
        for dim in Dim::ALL {
            assert_eq!(
                dim.has_mood_layer(),
                !matches!(dim, Dim::Outing | Dim::Indulgence),
                "{dim:?}"
            );
        }
        let feelings: Vec<Dim> = Dim::ALL.into_iter().filter(|d| d.is_feeling()).collect();
        assert_eq!(
            feelings,
            [
                Dim::Anxiety,
                Dim::Dejection,
                Dim::Irritability,
                Dim::Fear,
                Dim::Elation,
                Dim::Play
            ]
        );
        let negative: Vec<Dim> = Dim::ALL.into_iter().filter(|d| d.is_negative()).collect();
        assert_eq!(
            negative,
            [Dim::Anxiety, Dim::Dejection, Dim::Irritability, Dim::Fear]
        );
    }

    #[test]
    fn relief_on_a_positive_feeling_ignores_mood() {
        // Bad news takes the fun out of her, whatever the mood under it.
        close(
            after(with(Dim::Play, 0.60, 0.50), Dim::Play, -0.15),
            0.60 - 0.15 * 2.0 * 0.60,
        );
    }

    fn close(got: f64, want: f64) {
        assert!((got - want).abs() < 1e-9, "got {got}, want {want}");
    }

    /// A state at rest with `dim` at `base` over `mood`.
    fn with(dim: Dim, base: f64, mood: f64) -> State {
        let mut s = State::at_rest(0);
        s.base.set(dim, base);
        s.mood.set(dim, mood);
        s
    }

    fn after(mut s: State, dim: Dim, delta: f64) -> f64 {
        apply_deltas(&mut s, &[(dim, delta)]);
        s.base.get(dim)
    }

    #[test]
    fn a_rise_scales_with_headroom() {
        close(
            after(with(Dim::Emotional, 0.5, 0.5), Dim::Emotional, 0.20),
            0.70,
        );
        close(
            after(with(Dim::Emotional, 0.8, 0.5), Dim::Emotional, 0.20),
            0.88,
        );
    }

    #[test]
    fn a_fall_scales_with_the_level() {
        close(
            after(with(Dim::Emotional, 0.5, 0.5), Dim::Emotional, -0.20),
            0.30,
        );
        close(
            after(with(Dim::Emotional, 0.8, 0.5), Dim::Emotional, -0.20),
            0.48,
        );
    }

    #[test]
    fn relief_on_a_feeling_stops_at_its_mood() {
        close(
            after(with(Dim::Anxiety, 0.60, 0.40), Dim::Anxiety, -0.25),
            0.40,
        );
        // With nothing under it, the relief lands in full.
        close(
            after(with(Dim::Anxiety, 0.60, 0.10), Dim::Anxiety, -0.25),
            0.30,
        );
        // A mood above the moment leaves nothing to soothe.
        close(
            after(with(Dim::Anxiety, 0.60, 0.70), Dim::Anxiety, -0.25),
            0.60,
        );
    }

    #[test]
    fn relief_on_a_need_ignores_mood() {
        close(
            after(with(Dim::Emotional, 0.60, 0.55), Dim::Emotional, -0.25),
            0.30,
        );
    }

    #[test]
    fn nothing_goes_under_its_floor() {
        close(
            after(with(Dim::Social, 0.12, 0.5), Dim::Social, -0.25),
            0.10,
        );
        close(
            after(with(Dim::Anxiety, 0.03, 0.0), Dim::Anxiety, -0.25),
            0.02,
        );
    }

    fn decayed(mut s: State, hours: f64, asleep: bool, habits: usize) -> State {
        decay(&mut s, hours, asleep, habits);
        s
    }

    #[test]
    fn base_returns_toward_mood_by_tau() {
        // Mood follows to 0.395 and returns to 0.382; base keeps e^-1 of its
        // distance to it.
        let s = decayed(with(Dim::Anxiety, 0.60, 0.20), 5.0, false, 0);
        assert!(s.mood.anxiety < s.base.anxiety && s.base.anxiety < 0.60);
        assert!((s.base.anxiety - 0.462).abs() < 0.01, "{}", s.base.anxiety);
    }

    #[test]
    fn an_intense_episode_imprints_on_mood() {
        let intense = decayed(with(Dim::Anxiety, 0.80, 0.20), 2.0, false, 0);
        assert!(intense.mood.anxiety > 0.25, "{}", intense.mood.anxiety);
        let everyday = decayed(with(Dim::Anxiety, 0.25, 0.20), 2.0, false, 0);
        assert!(everyday.mood.anxiety < 0.21, "{}", everyday.mood.anxiety);
    }

    #[test]
    fn mood_returns_to_temperament_over_days() {
        let three_days = decayed(with(Dim::Anxiety, 0.50, 0.50), 72.0, false, 0);
        let want = 0.20 + 0.30 * (-1.0f64).exp();
        assert!((three_days.mood.anxiety - want).abs() < 0.03);
        let ten_days = decayed(with(Dim::Anxiety, 0.50, 0.50), 240.0, false, 0);
        assert!((ten_days.mood.anxiety - 0.20).abs() < 0.02);
    }

    #[test]
    fn sleep_returns_mood_three_times_faster() {
        let start = || with(Dim::Anxiety, 0.50, 0.50);
        let asleep = decayed(start(), 24.0, true, 0).mood.anxiety;
        let awake = decayed(start(), 24.0, false, 0).mood.anxiety;
        let awake_three_times_as_long = decayed(start(), 72.0, false, 0).mood.anxiety;
        assert!(asleep < awake);
        assert!((asleep - awake_three_times_as_long).abs() < 0.02);
    }

    #[test]
    fn an_appetite_has_no_mood() {
        let after_a_give = || {
            let mut s = State::at_rest(1);
            s.base.indulgence = 0.28;
            s.mood.indulgence = 0.30; // whatever was stored
            s
        };
        let later = decayed(after_a_give(), 26.0, false, 1);
        close(later.mood.indulgence, 0.70);
        assert!(later.base.indulgence >= 0.65, "{}", later.base.indulgence);
        let sooner = decayed(after_a_give(), 20.0, false, 1);
        assert!(sooner.base.indulgence < 0.65, "{}", sooner.base.indulgence);
        // Three habits bring it back in a third of the time.
        let hooked = decayed(after_a_give(), 9.0, false, 3);
        assert!(hooked.base.indulgence >= 0.65, "{}", hooked.base.indulgence);
    }

    #[test]
    fn zero_or_negative_hours_change_nothing() {
        let s = with(Dim::Anxiety, 0.60, 0.30);
        assert_eq!(decayed(s.clone(), 0.0, false, 0), s);
        assert_eq!(decayed(s.clone(), -3.0, true, 0), s);
        assert_eq!(decayed(s.clone(), f64::NAN, false, 0), s);
    }

    fn minute(n: i64) -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp(1_800_000_000 + n * 60, 0).unwrap()
    }

    fn turn(at: DateTime<Utc>) -> Turn<'static> {
        Turn {
            at,
            label: None,
            quick_reply: false,
            hot_conversation: false,
            wakes: false,
            accepted: &[],
            replied: true,
        }
    }

    fn labelled(at: DateTime<Utc>, label: Label) -> Turn<'static> {
        Turn {
            label: Some(label),
            ..turn(at)
        }
    }

    /// `s` with `labels` given one minute apart, the last one a minute
    /// before minute 0.
    fn recent(mut s: State, labels: &[Label]) -> State {
        let n = labels.len() as i64;
        s.labels = labels
            .iter()
            .enumerate()
            .map(|(i, &label)| Labelled {
                label,
                at: minute(i as i64 - n),
            })
            .rev()
            .collect();
        s
    }

    #[test]
    fn the_label_table_matches_the_spec() {
        use Dim::*;
        let table: [(Label, &[Delta]); 14] = [
            (
                Label::Affectionate,
                &[
                    (Anxiety, -0.18),
                    (Fear, -0.08),
                    (Social, -0.10),
                    (Emotional, -0.20),
                    (Elation, 0.10),
                ],
            ),
            (
                Label::Playful,
                &[
                    (Irritability, -0.10),
                    (Emotional, -0.08),
                    (Elation, 0.08),
                    (Play, 0.20),
                ],
            ),
            (Label::Vulnerable, &[(Anxiety, 0.12), (Dejection, 0.08)]),
            (
                Label::Reassuring,
                &[(Anxiety, -0.25), (Fear, -0.15), (Emotional, -0.25)],
            ),
            (
                Label::Cold,
                &[
                    (Anxiety, 0.15),
                    (Dejection, 0.12),
                    (Social, 0.10),
                    (Emotional, 0.15),
                ],
            ),
            (
                Label::Conflict,
                &[
                    (Anxiety, 0.20),
                    (Dejection, 0.15),
                    (Irritability, 0.15),
                    (Emotional, 0.15),
                ],
            ),
            (
                Label::Distant,
                &[
                    (Anxiety, 0.12),
                    (Dejection, 0.10),
                    (Social, 0.12),
                    (Emotional, 0.12),
                ],
            ),
            (Label::Struggling, &[(Anxiety, 0.12), (Dejection, 0.12)]),
            (
                Label::Hostile,
                &[
                    (Anxiety, 0.18),
                    (Dejection, 0.22),
                    (Irritability, 0.12),
                    (Emotional, 0.18),
                ],
            ),
            (
                Label::FearSeparation,
                &[
                    (Anxiety, 0.15),
                    (Dejection, 0.10),
                    (Irritability, 0.08),
                    (Fear, 0.20),
                    (Social, 0.15),
                ],
            ),
            (
                Label::FearDeath,
                &[
                    (Anxiety, 0.30),
                    (Irritability, 0.20),
                    (Fear, 0.35),
                    (Elation, -0.10),
                    (Play, -0.15),
                ],
            ),
            (
                Label::FearConcern,
                &[(Anxiety, 0.20), (Fear, 0.28), (Social, 0.12)],
            ),
            (Label::FearGeneral, &[(Anxiety, 0.10), (Fear, 0.20)]),
            (Label::Neutral, &[(Anxiety, -0.05), (Social, -0.04)]),
        ];
        for (label, want) in table {
            let got = label.deltas();
            assert_eq!(got.len(), want.len(), "{label:?}");
            for d in want {
                assert!(got.contains(d), "{label:?} lacks {d:?}");
            }
            assert!(
                !got.iter()
                    .any(|(dim, _)| matches!(dim, Outing | Indulgence)),
                "{label:?} moves an appetite"
            );
        }
    }

    #[test]
    fn valence_reads_the_recent_labels() {
        let labels = |l: &[Label]| recent(State::at_rest(0), l).labels;
        assert_eq!(valence(&[], minute(0)), Valence::Unknown);
        assert_eq!(
            valence(&labels(&[Label::Cold, Label::Affectionate]), minute(0)),
            Valence::Negative,
            "a tie reads as negative"
        );
        assert_eq!(
            valence(
                &labels(&[Label::Affectionate, Label::Affectionate, Label::Cold]),
                minute(0)
            ),
            Valence::Positive
        );
        assert_eq!(
            valence(&labels(&[Label::Cold]), minute(15)),
            Valence::Unknown,
            "a label 16 minutes old is not counted"
        );
    }

    #[test]
    fn company_answers_the_want_for_it_and_goes_no_further() {
        // A long warm chat after an absence: back to rest, never past it.
        let mut s = with(Dim::Social, 0.85, 0.50);
        for n in 0..12 {
            s = apply_turn(
                &s,
                minute(n - 1),
                &Turn {
                    hot_conversation: n >= 6,
                    ..labelled(minute(n), Label::Affectionate)
                },
            );
            assert!(
                s.base.social >= 0.50 - 1e-9,
                "message {n}: {}",
                s.base.social
            );
        }
        close(s.base.social, 0.50);
        // Already wanting to be left alone, a message changes nothing.
        let alone = apply_turn(
            &with(Dim::Social, 0.30, 0.50),
            minute(-60),
            &turn(minute(0)),
        );
        close(alone.base.social, 0.30);
        // What she accepts can still take it lower.
        let given = [(Dim::Social, -0.15)];
        let pushed = apply_turn(
            &with(Dim::Social, 0.50, 0.50),
            minute(-60),
            &Turn {
                accepted: &given,
                ..turn(minute(0))
            },
        );
        close(pushed.base.social, 0.50 - 0.15);
    }

    #[test]
    fn every_message_is_contact() {
        let s = apply_turn(
            &with(Dim::Social, 0.80, 0.50),
            minute(-60),
            &turn(minute(0)),
        );
        close(s.base.social, 0.80 - 0.06 * 2.0 * 0.80);
    }

    #[test]
    fn soothing_is_withheld_in_a_negative_context() {
        let low = with(Dim::Dejection, 0.40, 0.0);
        let mid_fight = recent(low.clone(), &[Label::Conflict]);
        let s = apply_turn(&mid_fight, minute(-1), &turn(minute(0)));
        close(s.base.dejection, 0.40);
        let s = apply_turn(&low, minute(-60), &turn(minute(0)));
        close(s.base.dejection, 0.40 - 0.08 * 2.0 * 0.40);
    }

    #[test]
    fn a_soothing_label_adds_its_compensation() {
        let s = apply_turn(
            &with(Dim::Anxiety, 0.50, 0.0),
            minute(-60),
            &labelled(minute(0), Label::Reassuring),
        );
        let soothed = 0.50 - 0.025 * 2.0 * 0.50;
        let by_label = soothed - 0.25 * 2.0 * soothed;
        close(s.base.anxiety, by_label - 0.075 * 2.0 * by_label);
    }

    #[test]
    fn a_repeated_label_habituates() {
        let mut s = State::at_rest(0);
        let mut drops = Vec::new();
        for n in 0..3 {
            s.base.emotional = 0.80;
            let next = apply_turn(
                &s,
                minute(2 * n - 2),
                &labelled(minute(2 * n), Label::Affectionate),
            );
            drops.push(0.80 - next.base.emotional);
            s = next;
        }
        assert!((drops[1] / drops[0] - 0.7).abs() < 0.01, "{drops:?}");
        assert!((drops[2] / drops[0] - 0.49).abs() < 0.01, "{drops:?}");
    }

    #[test]
    fn a_run_of_fear_labels_is_capped() {
        let mut s = State::at_rest(0);
        let mut fear = Vec::new();
        for n in 0..5 {
            s = apply_turn(
                &s,
                minute(2 * n - 2),
                &labelled(minute(2 * n), Label::FearDeath),
            );
            assert!(s.fear_run <= 0.60 + 1e-9, "turn {n}: {}", s.fear_run);
            fear.push(s.base.fear);
        }
        close(s.fear_run, 0.60);
        assert!(fear[2] > fear[1] && fear[1] > fear[0], "{fear:?}");
        assert!(fear[4] <= fear[3], "the cap is spent: {fear:?}");
        // Twenty minutes of silence end the run.
        let s = apply_turn(&s, minute(8), &labelled(minute(28), Label::FearDeath));
        close(s.fear_run, 0.25);
    }

    #[test]
    fn timing_signals_borrow_their_direction() {
        let both = |at| Turn {
            quick_reply: true,
            hot_conversation: true,
            ..turn(at)
        };
        let start = || {
            let mut s = with(Dim::Anxiety, 0.50, 0.0);
            s.base.social = 0.95;
            s.base.irritability = 0.40;
            s.mood.irritability = 0.0;
            s
        };

        let unknown = start();
        assert_eq!(
            apply_turn(&unknown, minute(-60), &both(minute(0))).base,
            apply_turn(&unknown, minute(-60), &turn(minute(0))).base
        );

        let warm = recent(start(), &[Label::Affectionate]);
        let plain = apply_turn(&warm, minute(-1), &turn(minute(0))).base;
        let quick = apply_turn(
            &warm,
            minute(-1),
            &Turn {
                quick_reply: true,
                ..turn(minute(0))
            },
        )
        .base;
        close(quick.anxiety, plain.anxiety - 0.10 * 2.0 * plain.anxiety);
        close(
            quick.elation,
            plain.elation + 0.10 * 2.0 * (1.0 - plain.elation),
        );
        close(quick.social, plain.social);
        close(quick.play, plain.play);
        let hot = apply_turn(
            &warm,
            minute(-1),
            &Turn {
                hot_conversation: true,
                ..turn(minute(0))
            },
        )
        .base;
        close(hot.social, plain.social - 0.20 * 2.0 * plain.social);
        close(hot.play, plain.play + 0.12 * 2.0 * (1.0 - plain.play));
        close(
            hot.elation,
            plain.elation + 0.10 * 2.0 * (1.0 - plain.elation),
        );
        close(hot.anxiety, plain.anxiety);

        let heated = recent(start(), &[Label::Conflict]);
        let plain = apply_turn(&heated, minute(-1), &turn(minute(0))).base;
        let escalated = apply_turn(&heated, minute(-1), &both(minute(0))).base;
        assert!(escalated.anxiety > plain.anxiety);
        assert!(escalated.irritability > plain.irritability);
        close(escalated.social, plain.social);
    }

    #[test]
    fn waking_costs_irritability() {
        let s = apply_turn(
            &State::at_rest(0),
            minute(-600),
            &Turn {
                wakes: true,
                ..turn(minute(0))
            },
        );
        let woken = 0.15 + 0.12 * 2.0 * 0.85;
        close(s.base.irritability, woken - 0.020 * 2.0 * woken);
    }

    #[test]
    fn accepted_deltas_apply_last() {
        let mut s = State::at_rest(1);
        s.base.anxiety = 0.50;
        s.mood.anxiety = 0.0;
        let given = [(Dim::Indulgence, -0.30), (Dim::Anxiety, 0.10)];
        let with_give = apply_turn(
            &s,
            minute(-60),
            &Turn {
                accepted: &given,
                ..labelled(minute(0), Label::Reassuring)
            },
        );
        let without = apply_turn(&s, minute(-60), &labelled(minute(0), Label::Reassuring));
        close(with_give.base.indulgence, 0.70 - 0.30 * 2.0 * 0.70);
        let a = without.base.anxiety;
        close(with_give.base.anxiety, a + 0.10 * 2.0 * (1.0 - a));
    }

    #[test]
    fn the_turn_records_its_label_and_replied() {
        let s = recent(State::at_rest(0), &[Label::Neutral; 8]);
        let s = apply_turn(
            &s,
            minute(-1),
            &Turn {
                replied: false,
                ..labelled(minute(0), Label::Playful)
            },
        );
        assert_eq!(s.labels.len(), 8);
        assert_eq!(
            s.labels[0],
            Labelled {
                label: Label::Playful,
                at: minute(0)
            }
        );
        assert!(!s.replied);
        // A turn without a label records none.
        let t = apply_turn(&s, minute(0), &turn(minute(1)));
        assert_eq!(t.labels, s.labels);
        assert!(t.replied);
    }

    #[test]
    fn playing_moves_play_and_good_news_moves_elation() {
        let rest = State::at_rest(0);
        let once = apply_turn(&rest, minute(-60), &labelled(minute(0), Label::Playful));
        assert_eq!(level(Dim::Play, once.base.play), Mid, "{}", once.base.play);
        assert_eq!(level(Dim::Elation, once.base.elation), Low);
        let twice = apply_turn(&once, minute(0), &labelled(minute(2), Label::Playful));
        assert_eq!(
            level(Dim::Play, twice.base.play),
            High,
            "{}",
            twice.base.play
        );
        assert_eq!(level(Dim::Elation, twice.base.elation), Low);

        let warm = apply_turn(
            &rest,
            minute(-60),
            &labelled(minute(0), Label::Affectionate),
        );
        assert!(warm.base.elation > rest.base.elation);
        close(warm.base.play, rest.base.play);
    }

    #[test]
    fn an_affectionate_message_left_unanswered_is_an_ordinary_wait() {
        let warm = recent(State::at_rest(0), &[Label::Affectionate]);
        let step = |before: i64, after: i64| {
            read(&warm, after).base.anxiety - read(&warm, before).base.anxiety
        };
        assert!(step(25, 35) < 0.02, "no half-hour milestone");
        assert!(step(55, 65) >= 0.04, "the ordinary one-hour one");
        for minutes in [30, 60, 120, 240] {
            assert_eq!(level(Dim::Anxiety, read(&warm, minutes).base.anxiety), Low);
        }
    }

    /// `s` as of minute 0, read `minutes` later, awake throughout.
    fn read(s: &State, minutes: i64) -> State {
        advance(s, minute(0), minute(minutes), &[], &[], 0)
    }

    fn span(from: i64, to: i64) -> Span {
        Span {
            from: minute(from),
            to: minute(to),
        }
    }

    const HOUR: i64 = 60;
    const DAY: i64 = 24 * HOUR;

    #[test]
    fn no_time_changes_nothing() {
        let s = with(Dim::Anxiety, 0.60, 0.30);
        assert_eq!(read(&s, 0), s);
    }

    #[test]
    fn a_span_that_runs_backwards_changes_nothing() {
        let s = with(Dim::Anxiety, 0.60, 0.30);
        assert_eq!(advance(&s, minute(10), minute(0), &[], &[], 0), s);
    }

    #[test]
    fn time_alone_raises_no_feeling() {
        // Nobody is waiting on anybody: the hours pass and nothing builds.
        let alone = State {
            replied: false,
            ..State::at_rest(0)
        };
        for hours in [1, 2, 4, 8, 12, 24, 48] {
            let s = read(&alone, hours * HOUR);
            for dim in [Dim::Anxiety, Dim::Dejection, Dim::Irritability, Dim::Fear] {
                close(s.base.get(dim), params(dim, 0).temperament);
            }
        }
    }

    #[test]
    fn waiting_on_an_answer_raises_a_little_and_fades() {
        let waiting = State::at_rest(0);
        let at = |hours: i64| read(&waiting, hours * HOUR).base;
        assert!(at(2).anxiety > 0.25, "{}", at(2).anxiety);
        assert!(at(2).irritability > 0.16, "{}", at(2).irritability);
        for hours in [1, 2, 4, 8, 12, 24, 48] {
            for dim in [Dim::Anxiety, Dim::Dejection, Dim::Irritability, Dim::Fear] {
                assert_eq!(level(dim, at(hours).get(dim)), Low, "{dim:?} at {hours} h");
            }
        }
        assert!(at(8).anxiety < at(2).anxiety);
        assert!((at(4 * 24).anxiety - 0.20).abs() < 0.02);
    }

    #[test]
    fn a_ghosted_turn_starts_no_thread() {
        let waiting = State::at_rest(0);
        let ghosted = State {
            replied: false,
            ..State::at_rest(0)
        };
        assert!(read(&ghosted, 3 * HOUR).base.anxiety < read(&waiting, 3 * HOUR).base.anxiety);
        close(read(&ghosted, 3 * HOUR).base.anxiety, 0.20);
    }

    #[test]
    fn milestones_step_by_stakes() {
        let tender = recent(State::at_rest(0), &[Label::Vulnerable]);
        let step = |s: &State, before: i64, after: i64| {
            read(s, after).base.anxiety - read(s, before).base.anxiety
        };
        assert!(step(&tender, 25, 35) >= 0.10);
        let plain = State::at_rest(0);
        assert!(step(&plain, 25, 35) < 0.02);
        assert!(step(&plain, 55, 65) >= 0.04);
        // A ghosted turn has none.
        let ghosted = State {
            replied: false,
            ..tender
        };
        assert!(step(&ghosted, 25, 35) < 0.02);
    }

    #[test]
    fn social_rises_to_its_cap_and_holds() {
        let rest = State::at_rest(0);
        assert_eq!(level(Dim::Social, read(&rest, 8 * HOUR).base.social), Mid);
        assert_eq!(
            level(Dim::Social, read(&rest, 9 * HOUR + 30).base.social),
            High
        );
        for minutes in [21 * HOUR, 7 * DAY, 60 * DAY] {
            let social = read(&rest, minutes).base.social;
            assert!((social - 0.85).abs() < 0.001, "{minutes}: {social}");
        }
    }

    #[test]
    fn sleep_hours_do_not_count_as_away() {
        let rest = State::at_rest(0);
        let slept = advance(
            &rest,
            minute(0),
            minute(9 * HOUR + 30),
            &[],
            &[span(HOUR, 7 * HOUR)],
            0,
        );
        let awake = read(&rest, 9 * HOUR + 30);
        assert_eq!(level(Dim::Social, slept.base.social), Mid);
        close(slept.base.social, 0.50 + 0.017 * 3.5);
        assert!(slept.base.anxiety < awake.base.anxiety);
    }

    #[test]
    fn sleep_speeds_the_mood_back() {
        let s = with(Dim::Anxiety, 0.50, 0.50);
        let slept = advance(
            &s,
            minute(0),
            minute(8 * HOUR),
            &[],
            &[span(HOUR, 7 * HOUR)],
            0,
        );
        assert!(slept.mood.anxiety < read(&s, 8 * HOUR).mood.anxiety);
    }

    fn bad_moment(hour: i64) -> Timed {
        Timed {
            at: minute(hour * HOUR),
            deltas: vec![(Dim::Irritability, 0.20)],
        }
    }

    #[test]
    fn a_timed_input_applies_at_its_time() {
        let rest = State::at_rest(0);
        let at = |hours: i64, inputs: &[Timed]| {
            advance(&rest, minute(0), minute(hours * HOUR), inputs, &[], 0)
                .base
                .irritability
        };
        let event = [bad_moment(1)];
        assert!(at(2, &event) > at(10, &event), "it fades");
        assert!(at(2, &event) > at(2, &[]) + 0.10);
        assert!(at(10, &event) > at(10, &[]));
    }

    #[test]
    fn inputs_out_of_order_or_outside_the_span() {
        let rest = State::at_rest(0);
        let run = |inputs: &[Timed]| advance(&rest, minute(0), minute(5 * HOUR), inputs, &[], 0);
        let sad = Timed {
            at: minute(3 * HOUR),
            deltas: vec![(Dim::Dejection, 0.20)],
        };
        assert_eq!(
            run(&[bad_moment(1), sad.clone()]),
            run(&[sad.clone(), bad_moment(1)])
        );
        assert_eq!(
            run(&[bad_moment(0)]),
            run(&[]),
            "at the stored state's time"
        );
        assert_eq!(run(&[bad_moment(6)]), run(&[]), "after the read");
        assert_ne!(run(&[bad_moment(5)]), run(&[]), "at the read");
    }

    #[test]
    fn sleep_spans_are_merged() {
        let tender = recent(State::at_rest(0), &[Label::Vulnerable]);
        let read_at = |minutes: i64, spans: &[Span]| {
            advance(&tender, minute(0), minute(minutes), &[], spans, 0)
        };
        assert_eq!(
            read_at(300, &[span(30, 50), span(55, 55), span(10, 40)]),
            read_at(300, &[span(10, 50)])
        );
    }

    #[test]
    fn falling_asleep_ends_the_wait_for_an_answer() {
        let tender = recent(State::at_rest(0), &[Label::Vulnerable]);
        let anxiety = |minutes: i64, spans: &[Span]| {
            advance(&tender, minute(0), minute(minutes), &[], spans, 0)
                .base
                .anxiety
        };
        // Awake, the 30- and 60-minute milestones land.
        assert!(anxiety(35, &[]) - anxiety(25, &[]) >= 0.10);
        assert!(anxiety(65, &[]) - anxiety(55, &[]) >= 0.05);
        // The 30-minute one came due while she slept: it is dropped, not
        // kept for when she wakes, and neither do the later ones land.
        let nap = [span(10, 50)];
        assert!(anxiety(51, &nap) - anxiety(49, &nap) < 0.02);
        assert!(anxiety(65, &nap) - anxiety(55, &nap) < 0.02);
        assert!(anxiety(125, &nap) - anxiety(115, &nap) < 0.02);
        // Irritability, which the first milestone also raises, the same.
        let irritability = |spans: &[Span]| {
            advance(&tender, minute(0), minute(2 * HOUR), &[], spans, 0)
                .base
                .irritability
        };
        assert!(irritability(&nap) < irritability(&[]) - 0.02);
    }

    #[test]
    fn a_sleep_that_starts_at_the_read_already_ends_the_wait() {
        // The one-hour milestone is due at the read; so is her sleep.
        let rest = State::at_rest(0);
        let read_at_bedtime = advance(&rest, minute(0), minute(60), &[], &[span(60, 540)], 0);
        let a_minute_into_sleep = advance(&rest, minute(0), minute(60), &[], &[span(59, 540)], 0);
        assert!(
            read_at_bedtime.base.anxiety < 0.21,
            "{}",
            read_at_bedtime.base.anxiety
        );
        assert!((read_at_bedtime.base.anxiety - a_minute_into_sleep.base.anxiety).abs() < 0.001);
        // Awake at the read, it lands.
        assert!(read(&rest, 60).base.anxiety > 0.25);
    }

    #[test]
    fn stored_labels_in_any_order_keep_the_newest() {
        let mut s = State::at_rest(0);
        s.labels = (0..8)
            .map(|n| Labelled {
                label: Label::Neutral,
                at: minute(-200 - n),
            })
            .collect();
        s.labels.push(Labelled {
            label: Label::Vulnerable,
            at: minute(-1),
        });
        s.fear_run = 0.95;
        let clean = sanitized(&s);
        assert_eq!(clean.labels.len(), 8);
        assert_eq!(clean.labels[0].label, Label::Vulnerable);
        close(clean.fear_run, 0.60);
        // So the wait after it is still read as one with more at stake.
        assert!(read(&s, 35).base.anxiety - read(&s, 25).base.anxiety >= 0.10);
    }

    #[test]
    fn a_label_from_a_later_version_is_skipped() {
        let rest = State::at_rest(0);
        let json = serde_json::json!({
            "base": rest.base,
            "mood": rest.mood,
            "labels": [
                { "label": "apologetic", "at": "2026-12-20T03:04:05Z" },
                { "label": "cold", "at": "2026-12-20T03:00:00Z" },
                "not even an object",
            ],
        });
        let s: State = serde_json::from_value(json).unwrap();
        assert_eq!(s.labels.len(), 1);
        assert_eq!(s.labels[0].label, Label::Cold);
    }

    #[test]
    fn a_year_old_state_folds_quickly() {
        let mut s = State::at_rest(0);
        for dim in Dim::ALL {
            s.base.set(dim, 0.9);
        }
        let nights: Vec<Span> = (0..1000)
            .map(|d| span(d * DAY + HOUR, d * DAY + 7 * HOUR))
            .collect();
        let now = advance(&s, minute(0), minute(1000 * DAY), &[], &nights, 0);
        for dim in [Dim::Anxiety, Dim::Dejection, Dim::Irritability, Dim::Fear] {
            let rest = params(dim, 0).temperament;
            assert!((now.base.get(dim) - rest).abs() < 0.02, "{dim:?}");
        }
        assert!((now.base.social - 0.85).abs() < 0.01, "{}", now.base.social);
        assert!((now.base.emotional - 0.50).abs() < 0.01);
    }

    #[test]
    fn the_same_inputs_give_the_same_state() {
        let s = recent(with(Dim::Anxiety, 0.70, 0.30), &[Label::Affectionate]);
        let run = || {
            advance(
                &s,
                minute(0),
                minute(3 * DAY),
                &[bad_moment(5)],
                &[span(HOUR, 7 * HOUR), span(25 * HOUR, 31 * HOUR)],
                2,
            )
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn a_stored_value_out_of_range_is_clamped() {
        let mut s = State::at_rest(0);
        s.base.anxiety = f64::NAN;
        s.base.social = 1.7;
        s.base.fear = -0.2;
        s.mood.dejection = f64::INFINITY;
        s.labels = (0..9)
            .map(|n| Labelled {
                label: Label::Neutral,
                at: minute(-n),
            })
            .collect();
        let s = sanitized(&s);
        close(s.base.anxiety, 0.20);
        close(s.base.social, 1.0);
        close(s.base.fear, 0.0);
        close(s.mood.dejection, 0.15);
        assert_eq!(s.labels.len(), 8);
        assert_eq!(s.labels[0].at, minute(0), "the newest is kept");
        assert_eq!(s.labels[7].at, minute(-7));
    }

    #[test]
    fn state_round_trips_through_json() {
        let mut s = with(Dim::Fear, 0.31, 0.12);
        s.labels.push(Labelled {
            label: Label::FearDeath,
            at: minute(3),
        });
        s.fear_run = 0.2;
        s.replied = false;
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["labels"][0]["label"], "fear_death");
        assert_eq!(json["base"]["fear"], 0.31);
        assert_eq!(serde_json::from_value::<State>(json).unwrap(), s);
    }

    #[test]
    fn a_state_without_the_optional_keys_reads() {
        let rest = State::at_rest(0);
        let json = serde_json::json!({ "base": rest.base, "mood": rest.mood });
        assert_eq!(serde_json::from_value::<State>(json).unwrap(), rest);
        assert!(rest.replied && rest.labels.is_empty() && rest.fear_run == 0.0);
    }

    #[test]
    fn a_labelled_turn_is_the_plain_turn_then_the_label() {
        let at = minute(60);
        let since = minute(57);
        let labelled = |label, ago| Labelled {
            label,
            at: at - chrono::Duration::minutes(ago),
        };
        let mut anxious = with(Dim::Anxiety, 0.7, 0.3);
        anxious.labels = vec![labelled(Label::Conflict, 3), labelled(Label::Conflict, 9)];
        let mut afraid = State::at_rest(0);
        afraid.fear_run = 0.55;
        afraid.labels = vec![labelled(Label::FearDeath, 2)];
        let every = [
            Label::Affectionate,
            Label::Playful,
            Label::Vulnerable,
            Label::Reassuring,
            Label::Cold,
            Label::Conflict,
            Label::Distant,
            Label::Struggling,
            Label::Hostile,
            Label::FearSeparation,
            Label::FearDeath,
            Label::FearConcern,
            Label::FearGeneral,
            Label::Neutral,
        ];
        for s in [State::at_rest(0), anxious, afraid] {
            let plain = Turn {
                quick_reply: true,
                hot_conversation: true,
                accepted: &[],
                ..turn(at)
            };
            for label in every {
                let whole = Turn {
                    label: Some(label),
                    ..plain
                };
                assert_eq!(
                    apply_turn(&s, since, &whole),
                    apply_label(&apply_turn(&s, since, &plain), label, at),
                    "{label:?} on {s:?}"
                );
            }
        }
    }

    #[test]
    fn apply_label_records_the_label_and_habituates() {
        let rest = State::at_rest(0);
        let once = apply_label(&rest, Label::Playful, minute(0));
        assert_eq!(
            once.labels[0],
            Labelled {
                label: Label::Playful,
                at: minute(0)
            }
        );
        // From the same value, so the headroom left is the same and only
        // habituation makes the second rise smaller.
        let mut again = once.clone();
        again.base.play = rest.base.play;
        let twice = apply_label(&again, Label::Playful, minute(2));
        assert!(twice.base.play - rest.base.play < once.base.play - rest.base.play);

        let nine = (0..9).fold(rest, |s, n| apply_label(&s, Label::Neutral, minute(n)));
        assert_eq!(nine.labels.len(), 8);
        assert_eq!(nine.labels[0].at, minute(8));
    }

    #[test]
    fn apply_label_keeps_the_fear_cap_and_leaves_replied_alone() {
        let mut s = State::at_rest(0);
        s.replied = false;
        s.base.anxiety = f64::NAN;
        for n in 0..5 {
            s = apply_label(&s, Label::FearDeath, minute(n));
            assert!(s.fear_run <= 0.60, "{}", s.fear_run);
        }
        assert!(!s.replied);

        let mut bad = State::at_rest(0);
        bad.base.play = f64::NAN;
        assert_eq!(
            apply_label(&bad, Label::Neutral, minute(0)),
            apply_label(&State::at_rest(0), Label::Neutral, minute(0))
        );
    }
}
