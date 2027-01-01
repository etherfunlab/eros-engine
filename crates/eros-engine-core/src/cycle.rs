// SPDX-License-Identifier: AGPL-3.0-only
//! Her 28-day cycle, derived from the event rows an instance already holds
//! (spec 2026-11-24-period-cycle-design.md §5).

use chrono::{DateTime, Duration, Utc};

use crate::events::{EventKind, Health, PastEvent};

/// Days from one due moment to the next.
pub const CYCLE_DAYS: i64 = 28;
/// Days before a due moment in which a `period_scare` can start.
pub const SCARE_WINDOW_DAYS: i64 = 3;
/// The most whole days a `period_scare` ends after the due moment.
pub const SCARE_MAX_LATE_DAYS: i64 = 3;
/// Days from a due moment to the start of that cycle's ovulation day.
pub const OVULATION_DAY: i64 = 14;

const CYCLE_MICROS: i64 = CYCLE_DAYS * 24 * 3600 * 1_000_000;

/// How many days a period lasts for a body of this health.
pub fn period_days(health: Health) -> i64 {
    match health {
        Health::Strong => 1,
        Health::Normal => 3,
        Health::Weak => 5,
    }
}

/// The two rows the derivation reads: the newest `period` row (the anchor)
/// and the newest `period_scare` row, both started at or before the moment
/// being read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CycleRows {
    pub period: Option<PastEvent>,
    pub scare: Option<PastEvent>,
}

/// Whole cycles from the anchor to `at`, rounded down: negative before the
/// anchor.
fn cycles_since(anchor: DateTime<Utc>, at: DateTime<Utc>) -> i64 {
    (at.timestamp_micros() - anchor.timestamp_micros()).div_euclid(CYCLE_MICROS)
}

/// `due(n)`: the anchor plus `n` cycles.
fn due(anchor: DateTime<Utc>, n: i64) -> DateTime<Utc> {
    anchor + Duration::days(CYCLE_DAYS * n)
}

/// The smallest `anchor + n × 28 days` (n ≥ 1) strictly after `at`.
pub fn next_due(anchor_started_at: DateTime<Utc>, at: DateTime<Utc>) -> DateTime<Utc> {
    due(
        anchor_started_at,
        cycles_since(anchor_started_at, at).max(0) + 1,
    )
}

/// When period `n` (n ≥ 1) starts: its due moment, or the end of the scare
/// that started in the window before it, whichever is later.
fn start_of(rows: &CycleRows, anchor: DateTime<Utc>, n: i64) -> DateTime<Utc> {
    let due_n = due(anchor, n);
    let window = Duration::days(SCARE_WINDOW_DAYS);
    match rows.scare {
        Some(s) if s.started_at >= due_n - window && s.started_at < due_n => due_n.max(s.ends_at),
        _ => due_n,
    }
}

/// Period `n` (n ≥ 1) as a span.
fn period_n(rows: &CycleRows, anchor: DateTime<Utc>, health: Health, n: i64) -> PastEvent {
    let started_at = start_of(rows, anchor, n);
    PastEvent {
        kind: EventKind::Period,
        started_at,
        ends_at: started_at + Duration::days(period_days(health)),
    }
}

/// The cycle state at `at` (spec §5): the anchor row under way, a
/// `period_scare` under way, or a derived period under way, as a
/// `Period` or `PeriodScare` with its span. `None` without an anchor.
pub fn state(rows: &CycleRows, health: Health, at: DateTime<Utc>) -> Option<PastEvent> {
    let anchor = rows.period?;
    let under_way = |e: &PastEvent| e.started_at <= at && at < e.ends_at;
    if under_way(&anchor) {
        return Some(anchor);
    }
    if let Some(scare) = rows.scare.filter(under_way) {
        return Some(scare);
    }
    let n = cycles_since(anchor.started_at, at);
    (n >= 1)
        .then(|| period_n(rows, anchor.started_at, health, n))
        .filter(under_way)
}

/// The period that started most recently at or before `at`, ended or not:
/// the anchor row before the first due moment, period `n` once it has
/// started; `None` between a due moment and a delayed period.
pub fn latest_period(rows: &CycleRows, health: Health, at: DateTime<Utc>) -> Option<PastEvent> {
    let anchor = rows.period?;
    match cycles_since(anchor.started_at, at) {
        ..0 => None,
        0 => Some(anchor),
        n => Some(period_n(rows, anchor.started_at, health, n)).filter(|p| p.started_at <= at),
    }
}

/// When her next period starts, counting a scare's delay; `None` without an
/// anchor. The first period that begins strictly after `at`.
pub fn next_period_start(rows: &CycleRows, at: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let anchor = rows.period?.started_at;
    let n = cycles_since(anchor, at).max(1);
    let start = start_of(rows, anchor, n);
    Some(if start > at {
        start
    } else {
        start_of(rows, anchor, n + 1)
    })
}

/// The ovulation day of the cycle `at` is in: the 24 hours from
/// `due(n) + OVULATION_DAY` days, as (start, end); `None` without an anchor or
/// before it. It follows the grid, so a scare's delay does not move it (spec
/// 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md Part C).
pub fn ovulation_day(
    rows: &CycleRows,
    at: DateTime<Utc>,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let anchor = rows.period?.started_at;
    let n = cycles_since(anchor, at);
    (n >= 0).then(|| {
        let start = due(anchor, n) + Duration::days(OVULATION_DAY);
        (start, start + Duration::days(1))
    })
}

/// Whether `at` is inside `ovulation_day(rows, at)`.
pub fn ovulating(rows: &CycleRows, at: DateTime<Utc>) -> bool {
    ovulation_day(rows, at).is_some_and(|(start, end)| start <= at && at < end)
}

/// `due` plus 1 to 3 whole days, uniform over `roll` in [0, 1); 1.0 lands on 3.
pub fn scare_ends(due: DateTime<Utc>, roll: f64) -> DateTime<Utc> {
    let days = (roll * SCARE_MAX_LATE_DAYS as f64) as i64 + 1;
    due + Duration::days(days.clamp(1, SCARE_MAX_LATE_DAYS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t(m: u32, d: u32, h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, m, d, h, 0, 0).unwrap()
    }

    fn period(a: DateTime<Utc>, b: DateTime<Utc>) -> PastEvent {
        PastEvent {
            kind: EventKind::Period,
            started_at: a,
            ends_at: b,
        }
    }

    fn scare(a: DateTime<Utc>, b: DateTime<Utc>) -> PastEvent {
        PastEvent {
            kind: EventKind::PeriodScare,
            started_at: a,
            ends_at: b,
        }
    }

    /// The anchor row starts 2026-01-01T08:00Z and lasts three days, so
    /// `due(1)` is 2026-01-29T08:00Z and `due(2)` 2026-02-26T08:00Z.
    fn rows(scare: Option<PastEvent>) -> CycleRows {
        CycleRows {
            period: Some(period(t(1, 1, 8), t(1, 4, 8))),
            scare,
        }
    }

    #[test]
    fn period_days_by_health() {
        assert_eq!(period_days(Health::Strong), 1);
        assert_eq!(period_days(Health::Normal), 3);
        assert_eq!(period_days(Health::Weak), 5);
    }

    #[test]
    fn no_anchor_no_cycle() {
        let only_scare = CycleRows {
            period: None,
            scare: Some(scare(t(1, 27, 10), t(1, 31, 8))),
        };
        assert_eq!(state(&only_scare, Health::Normal, t(1, 28, 0)), None);
        assert_eq!(next_period_start(&only_scare, t(1, 28, 0)), None);
        assert_eq!(
            latest_period(&only_scare, Health::Normal, t(1, 28, 0)),
            None
        );
    }

    #[test]
    fn the_anchor_row_keeps_its_own_span() {
        // An old seven-day row, read as `strong`: still the row's span.
        let long = CycleRows {
            period: Some(period(t(1, 1, 8), t(1, 8, 8))),
            scare: None,
        };
        assert_eq!(
            state(&long, Health::Strong, t(1, 5, 0)),
            Some(period(t(1, 1, 8), t(1, 8, 8)))
        );
    }

    #[test]
    fn a_period_comes_on_every_due_moment() {
        let r = rows(None);
        let us = Duration::microseconds(1);
        assert_eq!(state(&r, Health::Normal, t(1, 10, 0)), None);
        assert_eq!(state(&r, Health::Normal, t(1, 29, 8) - us), None);
        assert_eq!(
            state(&r, Health::Normal, t(1, 29, 8)),
            Some(period(t(1, 29, 8), t(2, 1, 8)))
        );
        assert_eq!(
            state(&r, Health::Normal, t(2, 1, 8) - us),
            Some(period(t(1, 29, 8), t(2, 1, 8)))
        );
        assert_eq!(state(&r, Health::Normal, t(2, 1, 8)), None);
        assert_eq!(
            state(&r, Health::Normal, t(2, 26, 8)),
            Some(period(t(2, 26, 8), t(3, 1, 8)))
        );
    }

    #[test]
    fn health_is_read_when_derived() {
        let r = rows(None);
        assert_eq!(
            state(&r, Health::Strong, t(1, 29, 8)).unwrap().ends_at,
            t(1, 30, 8)
        );
        assert_eq!(
            state(&r, Health::Weak, t(1, 29, 8)).unwrap().ends_at,
            t(2, 3, 8)
        );
    }

    #[test]
    fn a_scare_in_the_window_delays_that_period_only() {
        let s = scare(t(1, 27, 10), t(1, 31, 8)); // ends due + 2 days
        let r = rows(Some(s));
        assert_eq!(state(&r, Health::Normal, t(1, 28, 0)), Some(s));
        assert_eq!(state(&r, Health::Normal, t(1, 30, 0)), Some(s));
        assert_eq!(
            state(&r, Health::Normal, t(1, 31, 8)),
            Some(period(t(1, 31, 8), t(2, 3, 8)))
        );
        assert_eq!(state(&r, Health::Normal, t(2, 3, 8)), None);
        // The grid did not move.
        assert_eq!(
            state(&r, Health::Normal, t(2, 26, 8)),
            Some(period(t(2, 26, 8), t(3, 1, 8)))
        );
    }

    /// The window is `[due − 3 days, due)` (spec §5): a scare that starts on
    /// its first instant delays that period; one that starts on the due
    /// moment belongs to no cycle. Under way, either row reads as late, so
    /// the second is read once it has ended.
    #[test]
    fn the_scare_window_holds_its_start_and_not_the_due_moment() {
        let first = scare(t(1, 26, 8), t(1, 30, 8));
        let r = rows(Some(first));
        assert_eq!(state(&r, Health::Normal, t(1, 29, 8)), Some(first));
        assert_eq!(
            state(&r, Health::Normal, t(1, 30, 8)),
            Some(period(t(1, 30, 8), t(2, 2, 8)))
        );
        assert_eq!(next_period_start(&r, t(1, 27, 0)), Some(t(1, 30, 8)));

        let on_due = scare(t(1, 29, 8), t(1, 30, 8));
        let r = rows(Some(on_due));
        assert_eq!(state(&r, Health::Normal, t(1, 29, 12)), Some(on_due));
        assert_eq!(
            state(&r, Health::Normal, t(1, 30, 12)),
            Some(period(t(1, 29, 8), t(2, 1, 8)))
        );
    }

    #[test]
    fn a_scare_that_ends_before_the_due_moment_delays_nothing() {
        // Old one-hour rows.
        for s in [
            scare(t(1, 20, 10), t(1, 20, 11)),
            scare(t(1, 28, 10), t(1, 28, 11)),
        ] {
            assert_eq!(
                state(&rows(Some(s)), Health::Normal, t(1, 29, 8)),
                Some(period(t(1, 29, 8), t(2, 1, 8)))
            );
        }
    }

    #[test]
    fn next_due_is_strictly_after() {
        assert_eq!(next_due(t(1, 1, 8), t(1, 1, 8)), t(1, 29, 8));
        assert_eq!(next_due(t(1, 1, 8), t(1, 29, 8)), t(2, 26, 8));
    }

    #[test]
    fn the_next_period_start() {
        assert_eq!(
            next_period_start(&rows(None), t(1, 10, 0)),
            Some(t(1, 29, 8))
        );
        let late = rows(Some(scare(t(1, 27, 10), t(1, 31, 8))));
        assert_eq!(next_period_start(&late, t(1, 28, 0)), Some(t(1, 31, 8)));
        assert_eq!(
            next_period_start(&rows(None), t(1, 30, 0)),
            Some(t(2, 26, 8))
        );
        // A scare under way in the next cycle's window.
        let next = rows(Some(scare(t(2, 24, 8), t(2, 28, 8))));
        assert_eq!(next_period_start(&next, t(2, 24, 12)), Some(t(2, 28, 8)));
    }

    #[test]
    fn the_latest_period() {
        let r = rows(None);
        // The anchor row.
        assert_eq!(
            latest_period(&r, Health::Normal, t(1, 20, 0)),
            Some(period(t(1, 1, 8), t(1, 4, 8)))
        );
        // Ended a day ago.
        assert_eq!(
            latest_period(&r, Health::Normal, t(2, 2, 8)),
            Some(period(t(1, 29, 8), t(2, 1, 8)))
        );
        // Due has passed, the period has not started.
        let late = rows(Some(scare(t(1, 27, 10), t(1, 31, 8))));
        assert_eq!(latest_period(&late, Health::Normal, t(1, 30, 0)), None);
        // The delayed period, from its first instant.
        assert_eq!(
            latest_period(&late, Health::Normal, t(1, 31, 8)),
            Some(period(t(1, 31, 8), t(2, 3, 8)))
        );
    }

    /// Spec 2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md
    /// Part C: the 24 hours from day 14 of each cycle.
    #[test]
    fn she_ovulates_on_day_fourteen_of_the_grid() {
        let r = rows(None);
        let anchor = t(1, 1, 8);
        let after = |d, h| anchor + Duration::days(d) + Duration::hours(h);
        assert!(!ovulating(&r, after(13, 23)));
        assert!(ovulating(&r, after(14, 0)));
        assert!(ovulating(&r, after(14, 23) + Duration::minutes(59)));
        assert!(!ovulating(&r, after(15, 0)));
        assert!(!ovulating(&r, after(41, 23)));
        assert!(ovulating(&r, after(42, 0)));
        assert_eq!(
            ovulation_day(&r, after(20, 0)),
            Some((after(14, 0), after(15, 0)))
        );
        assert_eq!(
            ovulation_day(&r, after(29, 0)),
            Some((after(42, 0), after(43, 0)))
        );
    }

    #[test]
    fn no_ovulation_without_an_anchor_or_before_it() {
        let only_scare = CycleRows {
            period: None,
            scare: Some(scare(t(1, 27, 10), t(1, 31, 8))),
        };
        assert_eq!(ovulation_day(&only_scare, t(1, 15, 8)), None);
        assert!(!ovulating(&only_scare, t(1, 15, 8)));
        // A whole cycle less 14 days before the anchor: on the grid's day.
        let before = t(1, 1, 8) - Duration::days(14);
        assert_eq!(ovulation_day(&rows(None), before), None);
        assert!(!ovulating(&rows(None), before));
    }

    #[test]
    fn a_scare_does_not_move_the_ovulation_day() {
        // Period 1 is delayed two days.
        let late = rows(Some(scare(t(1, 27, 10), t(1, 31, 8))));
        let day = t(1, 1, 8) + Duration::days(42);
        assert_eq!(
            ovulation_day(&late, t(2, 1, 0)),
            Some((day, day + Duration::days(1)))
        );
    }

    #[test]
    fn a_scare_ends_one_to_three_days_late() {
        // Thirds of the roll: 1/3 and 2/3 open the second and third.
        for (roll, days) in [
            (0.0, 1),
            (1.0 / 3.0, 2),
            (0.5, 2),
            (2.0 / 3.0, 3),
            (0.99, 3),
            (1.0, 3),
        ] {
            assert_eq!(
                scare_ends(t(1, 29, 8), roll),
                t(1, 29, 8) + Duration::days(days)
            );
        }
    }
}
