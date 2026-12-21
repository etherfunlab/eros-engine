// SPDX-License-Identifier: AGPL-3.0-only AND MIT
//
// The scenarios here are ported from the acceptance scenarios of Drivesoid
// v2.0.0 (https://github.com/A1batr055/Drivesoid, `scripts/simulate.js`),
// which is under the MIT License, Copyright (c) 2026 A1batr055; the full
// notice is in `src/drives.rs`.

//! The need dynamics over whole conversations (spec
//! 2026-12-20-need-system-2-0-design.md §14). Each test replays a script of
//! user messages the way the engine will: fold the stored state to the
//! message, apply the message, keep the result. A check asserts the shape of
//! a curve. Where a bound comes from Drivesoid, its scenario is named; where
//! the port's own run sets it, the comment says why it differs.
//!
//! Not ported: s7 (lust and frustration are not in this state), s10 (a
//! migration of Drivesoid's own state file), and the fatigue check of s2 and
//! the calendar check of s5 (neither is in this state).

use std::collections::VecDeque;

use chrono::{DateTime, Duration, Utc};
use eros_engine_core::drives::{advance, apply_turn, level, params, Dim, Label, Span, State, Turn};
use eros_engine_core::needs::NeedLevel;

const HOUR: f64 = 60.0;
const DAY: f64 = 24.0 * HOUR;
const FEELINGS: [Dim; 4] = [Dim::Anxiety, Dim::Dejection, Dim::Irritability, Dim::Fear];

fn at(minute: f64) -> DateTime<Utc> {
    let t0 = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
    t0 + Duration::milliseconds((minute * 60_000.0).round() as i64)
}

#[derive(Clone, Copy)]
struct Msg {
    minute: f64,
    label: Option<Label>,
    quick: bool,
    hot: bool,
}

fn msg(minute: f64, label: Label) -> Msg {
    Msg {
        minute,
        label: Some(label),
        quick: false,
        hot: false,
    }
}

/// One conversation: the stored state, when it was stored, and the messages
/// still to come.
struct Sim {
    state: State,
    stored: f64,
    script: VecDeque<Msg>,
    sleep: Vec<Span>,
}

impl Sim {
    /// A persona at rest whom nobody has written to yet.
    fn new(mut script: Vec<Msg>) -> Sim {
        script.sort_by(|a, b| a.minute.total_cmp(&b.minute));
        Sim {
            state: State {
                replied: false,
                ..State::at_rest(0)
            },
            stored: 0.0,
            script: script.into(),
            sleep: Vec::new(),
        }
    }

    /// Asleep from 23:30 to 07:00 every night, the conversation starting at
    /// `start_hour` on her clock.
    fn sleeping_nightly(mut self, start_hour: f64, days: usize) -> Sim {
        let first = (23.5 - start_hour) * HOUR;
        self.sleep = (0..days)
            .map(|d| {
                let from = first + d as f64 * DAY;
                Span {
                    from: at(from),
                    to: at(from + 7.5 * HOUR),
                }
            })
            .collect();
        self
    }

    fn fold(&self, minute: f64) -> State {
        advance(
            &self.state,
            at(self.stored),
            at(minute),
            &[],
            &self.sleep,
            0,
        )
    }

    /// Her state at `minute`, after every message sent by then.
    fn at(&mut self, minute: f64) -> State {
        while let Some(m) = self.script.front().copied().filter(|m| m.minute <= minute) {
            self.script.pop_front();
            self.state = apply_turn(
                &self.fold(m.minute),
                at(self.stored),
                &Turn {
                    at: at(m.minute),
                    label: m.label,
                    quick_reply: m.quick,
                    hot_conversation: m.hot,
                    wakes: false,
                    accepted: &[],
                    replied: true,
                },
            );
            self.stored = m.minute;
        }
        self.fold(minute)
    }
}

/// s1: a heated fight, then making up.
#[test]
fn a_fight_then_making_up_leaves_a_residue() {
    use Label::{Affectionate, Conflict, Hostile, Playful, Reassuring};
    let fight = [
        Conflict, Conflict, Hostile, Conflict, Conflict, Hostile, Conflict, Conflict, Hostile,
        Conflict,
    ];
    let making_up = [
        Affectionate,
        Reassuring,
        Affectionate,
        Reassuring,
        Affectionate,
    ];
    let mut script = Vec::new();
    for (i, label) in fight.into_iter().enumerate() {
        script.push(Msg {
            quick: i > 0,
            hot: matches!(i, 3 | 6 | 9),
            ..msg(i as f64 * 2.0, label)
        });
    }
    for (i, label) in making_up.into_iter().enumerate() {
        script.push(Msg {
            quick: i % 2 == 0,
            ..msg(25.0 + i as f64 * 5.0, label)
        });
    }
    script.push(msg(52.0, Playful));
    let mut sim = Sim::new(script);

    let anxiety = |sim: &mut Sim, minute: f64| sim.at(minute).base.anxiety;
    let (at_2, at_10, at_20) = (
        anxiety(&mut sim, 2.0),
        anxiety(&mut sim, 10.0),
        anxiety(&mut sim, 20.0),
    );
    assert!(at_20 - 0.20 >= 0.25, "the fight raises anxiety: {at_20}");
    assert!(
        at_10 >= at_2 - 0.02 && at_20 >= at_10 - 0.02,
        "{at_2} {at_10} {at_20}"
    );
    let at_55 = anxiety(&mut sim, 55.0);
    assert!(at_55 < at_20 - 0.03, "making up helps: {at_20} -> {at_55}");
    let later = sim.at(120.0);
    assert!(
        later.base.anxiety >= 0.22,
        "a residue: {}",
        later.base.anxiety
    );
    assert!(
        later.mood.anxiety >= 0.23,
        "and in the mood: {}",
        later.mood.anxiety
    );
}

/// s2: fear late at night, then sleep.
#[test]
fn a_fear_raised_at_night_fades_faster_asleep() {
    let script = || {
        vec![
            msg(0.0, Label::FearDeath),
            msg(6.0, Label::FearDeath),
            msg(15.0, Label::Reassuring),
            msg(20.0, Label::Affectionate),
        ]
    };
    let mut awake = Sim::new(script());
    assert!(awake.at(10.0).base.fear >= 0.30);
    assert!(awake.at(58.0).base.fear >= 0.12);
    let mut asleep = Sim::new(script());
    asleep.sleep = vec![Span {
        from: at(60.0),
        to: at(540.0),
    }];
    let morning = asleep.at(545.0).base.fear;
    assert!(morning > 0.0, "it leaves a trace");
    assert!(
        morning < awake.at(545.0).base.fear,
        "and less of one after sleep"
    );
}

/// s3: the same warm message over and over.
#[test]
fn repeated_affection_saturates() {
    let script = (0..8).map(|i| msg(3.0 + i as f64 * 3.0, Label::Affectionate));
    let mut sim = Sim::new(script.collect());
    sim.state.base.emotional = 0.80;
    sim.state.base.anxiety = 0.60;
    sim.state.mood.anxiety = 0.30;

    let mut emotional = vec![0.80];
    for i in 0..8 {
        let s = sim.at(3.0 + i as f64 * 3.0);
        emotional.push(s.base.emotional);
        assert!(s.base.emotional >= params(Dim::Emotional, 0).floor);
        assert!(
            s.base.anxiety >= s.mood.anxiety - 1e-9,
            "soothing stops at the mood: {} under {}",
            s.base.anxiety,
            s.mood.anxiety
        );
    }
    let drop = |n: usize| emotional[n - 1] - emotional[n];
    assert!(drop(2) <= 0.75 * drop(1), "{emotional:?}");
    assert!(drop(3) <= 0.60 * drop(1), "{emotional:?}");
}

/// s4: three rounds of warmth, two days of nothing between them.
#[test]
fn three_neglect_cycles_do_not_ratchet() {
    use Label::{Affectionate, Playful, Reassuring};
    let warm = [
        Affectionate,
        Playful,
        Affectionate,
        Playful,
        Affectionate,
        Reassuring,
    ];
    let mut script = Vec::new();
    for round in 0..3 {
        for (i, label) in warm.into_iter().enumerate() {
            script.push(msg(round as f64 * 48.0 * HOUR + i as f64 * 10.0, label));
        }
    }
    let mut sim = Sim::new(script).sleeping_nightly(10.0, 6);

    let mut before = Vec::new();
    for round in 1..3 {
        let start = round as f64 * 48.0 * HOUR;
        let s = sim.at(start - 12.0);
        assert_eq!(level(Dim::Social, s.base.social), NeedLevel::High);
        before.push((s.base.anxiety, s.base.social));
        let s = sim.at(start + 30.0);
        assert_eq!(
            level(Dim::Social, s.base.social),
            NeedLevel::Mid,
            "four messages in: {}",
            s.base.social
        );
    }
    let ((anxiety_2, social_2), (anxiety_3, social_3)) = (before[0], before[1]);
    assert!(anxiety_3 <= 0.35, "{before:?}");
    assert!(anxiety_3 <= anxiety_2 + 0.05, "no ratchet: {before:?}");
    // Drivesoid bounds its `longing` peak; here `social` holds at its cap,
    // so the check is that the third wait reads as the second did.
    assert!(
        (social_3 - social_2).abs() <= 0.03,
        "no ratchet: {before:?}"
    );
}

/// s5: a week of ordinary days.
#[test]
fn a_quiet_week_does_not_drift() {
    let mut script = Vec::new();
    for day in 0..7 {
        for hour in [9.5, 13.0, 19.0, 22.0] {
            script.push(msg(day as f64 * DAY + (hour - 8.0) * HOUR, Label::Neutral));
        }
    }
    let mut sim = Sim::new(script).sleeping_nightly(8.0, 7);

    // Every hour of the last day, then the evening Drivesoid samples.
    for hour in 0..24 {
        let s = sim.at(6.0 * DAY + hour as f64 * HOUR);
        for dim in FEELINGS {
            let off = (s.base.get(dim) - params(dim, 0).temperament).abs();
            assert!(off <= 0.20, "{dim:?} at hour {hour}: {off}");
            assert_eq!(level(dim, s.base.get(dim)), NeedLevel::Low, "{dim:?}");
        }
    }
    let s = sim.at(6.5 * DAY + 4.0 * HOUR);
    for dim in FEELINGS {
        let off = (s.base.get(dim) - params(dim, 0).temperament).abs();
        assert!(off <= 0.15, "{dim:?}: {off}");
    }
}

/// s6: coldness, then one kind word.
#[test]
fn a_kind_word_after_coldness_helps_and_does_not_erase() {
    use Label::{Affectionate, Cold, Distant};
    let mut script: Vec<Msg> = [Cold, Cold, Cold, Distant, Distant]
        .into_iter()
        .enumerate()
        .map(|(i, label)| msg(i as f64 * 3.0, label))
        .collect();
    script.push(msg(20.0, Affectionate));
    let mut sim = Sim::new(script);

    let cold = sim.at(19.0).base.anxiety;
    let soothed = sim.at(25.0).base.anxiety;
    assert!(cold >= 0.45, "{cold}");
    assert!(soothed < cold, "{cold} -> {soothed}");
    assert!(soothed >= 0.5 * cold, "{cold} -> {soothed}");
}

/// s8: a tender message that gets no answer.
#[test]
fn a_tender_message_left_unanswered() {
    let mut sim = Sim::new(vec![msg(0.0, Label::Vulnerable)]);
    let anxiety = |sim: &mut Sim, minute: f64| sim.at(minute).base.anxiety;
    assert!(anxiety(&mut sim, 180.0) - anxiety(&mut sim, 5.0) >= 0.10);
    // Drivesoid samples minute 120 a minute before its two-hour milestone,
    // which counts from her reply; here the wait counts from the message,
    // so the same sample is minute 119. Its bound of 0.03 leans on the time
    // accumulation of a fresh state's first hours, which is not ported
    // (see `AWAY_SOCIAL` in `drives.rs`); without it the port's run loses
    // 0.04 over these two hours.
    assert!(anxiety(&mut sim, 240.0) >= anxiety(&mut sim, 119.0) - 0.05);
    let peak = (0..=60)
        .map(|i| anxiety(&mut sim, i as f64 * 5.0))
        .fold(0.0, f64::max);
    assert!(peak <= 0.65, "{peak}");
}

/// s9: a timing signal with nothing to take its direction from.
#[test]
fn a_timing_signal_without_context_does_nothing() {
    let plain = Msg {
        minute: 5.0,
        label: None,
        quick: false,
        hot: false,
    };
    let signalled = Msg {
        quick: true,
        hot: true,
        ..plain
    };
    let (a, b) = (
        Sim::new(vec![plain]).at(10.0),
        Sim::new(vec![signalled]).at(10.0),
    );
    for dim in Dim::ALL {
        let moved = (a.base.get(dim) - b.base.get(dim)).abs();
        assert!(moved <= 0.005, "{dim:?} moved by {moved}");
    }
}

/// The engine's own: banter lifts her into a playful mood, and it passes.
#[test]
fn banter_lifts_play_and_fades() {
    let mut sim = Sim::new(vec![msg(0.0, Label::Playful), msg(2.0, Label::Playful)]);
    let play = |sim: &mut Sim, minute: f64| {
        let s = sim.at(minute);
        level(Dim::Play, s.base.play)
    };
    assert_eq!(play(&mut sim, 3.0), NeedLevel::High);
    assert_ne!(play(&mut sim, 3.0 * HOUR), NeedLevel::High);
    assert_eq!(play(&mut sim, 9.0 * HOUR), NeedLevel::Low);
    // Elation did not ride along: playing is not good news.
    let mut sim = Sim::new(vec![msg(0.0, Label::Playful), msg(2.0, Label::Playful)]);
    let s = sim.at(3.0);
    assert_eq!(level(Dim::Elation, s.base.elation), NeedLevel::Low);
}
