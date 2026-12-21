// SPDX-License-Identifier: AGPL-3.0-only
//! When a persona sleeps (spec 2026-12-20-need-system-2-0-design.md §11). A
//! persona with a clock has the same six hours of every day as her window;
//! inside it she is asleep once it has been quiet for half an hour and
//! nothing she is in the middle of keeps her up. Everything here is derived
//! from a clock and from times: nothing is stored.

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};

pub use crate::drives::Span;

/// When in the day a persona sleeps: the card's `chronotype`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Chronotype {
    /// 01:00 to 07:00 on her clock.
    #[default]
    Normal,
    /// 04:00 to 10:00 on her clock.
    Nightowl,
}

impl Chronotype {
    /// The chronotype a card's word names; absent or any other word is
    /// `normal`.
    pub fn from_card(word: Option<&str>) -> Chronotype {
        match word.map(str::trim) {
            Some("nightowl") => Chronotype::Nightowl,
            _ => Chronotype::Normal,
        }
    }

    /// The hours of her day the window starts and ends at.
    fn hours(self) -> (u32, u32) {
        match self {
            Chronotype::Normal => (1, 7),
            Chronotype::Nightowl => (4, 10),
        }
    }
}

/// How long it has to be quiet, inside her window, before she is asleep.
pub const QUIET_MINUTES: i64 = 30;

/// `hour`:00 of `day` on the clock of `tz`. On a night the clocks change,
/// an hour that happens twice is its first time, and one that does not
/// exist is the next that does.
fn local_hour<Tz: TimeZone>(tz: &Tz, day: NaiveDate, hour: u32) -> DateTime<Utc> {
    (hour..24)
        .filter_map(|h| day.and_hms_opt(h, 0, 0))
        .find_map(|naive| tz.from_local_datetime(&naive).earliest())
        .map(|t| t.with_timezone(&Utc))
        // No hour of the day exists on this clock: read the day as UTC.
        .unwrap_or_else(|| Utc.from_utc_datetime(&day.and_hms_opt(hour, 0, 0).unwrap_or_default()))
}

/// Her window of `day` on the clock of `tz`.
fn window_of<Tz: TimeZone>(tz: &Tz, chronotype: Chronotype, day: NaiveDate) -> Span {
    let (start, end) = chronotype.hours();
    Span {
        from: local_hour(tz, day, start),
        to: local_hour(tz, day, end),
    }
}

/// Every window of hers that overlaps `from..=to`, whole, oldest first.
pub fn windows<Tz: TimeZone>(
    tz: &Tz,
    chronotype: Chronotype,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Vec<Span> {
    if to < from {
        return Vec::new();
    }
    let first = from.with_timezone(tz).date_naive();
    let last = to.with_timezone(tz).date_naive();
    first
        .pred_opt()
        .unwrap_or(first)
        .iter_days()
        .take_while(|day| *day <= last.succ_opt().unwrap_or(last))
        .map(|day| window_of(tz, chronotype, day))
        .filter(|w| w.to > from && w.from <= to)
        .collect()
}

/// The window `at` falls in: its start is inside, its end is not.
pub fn window_at<Tz: TimeZone>(tz: &Tz, chronotype: Chronotype, at: DateTime<Utc>) -> Option<Span> {
    let w = window_of(tz, chronotype, at.with_timezone(tz).date_naive());
    (w.from <= at && at < w.to).then_some(w)
}

/// When her next window starts, strictly after `after`.
pub fn next_window_start<Tz: TimeZone>(
    tz: &Tz,
    chronotype: Chronotype,
    after: DateTime<Utc>,
) -> DateTime<Utc> {
    let day = after.with_timezone(tz).date_naive();
    let tonight = window_of(tz, chronotype, day).from;
    if tonight > after {
        tonight
    } else {
        window_of(tz, chronotype, day.succ_opt().unwrap_or(day)).from
    }
}

/// Whether `at` is within an hour of the start of one of her sleep
/// windows, before or after: from an hour before it, included, to an hour
/// after it, excluded (spec 2026-12-22-life-choices-2-0-design.md §7.5).
pub fn near_bedtime<Tz: TimeZone>(tz: &Tz, chronotype: Chronotype, at: DateTime<Utc>) -> bool {
    next_window_start(tz, chronotype, at - Duration::hours(1)) <= at + Duration::hours(1)
}

/// The stretches of `windows` she is asleep (spec §11.1): from `quiet_from`
/// on (half an hour after the last message that reached her), less the
/// `incidents` under way. Once an incident ends inside a window she sleeps
/// with no further wait.
pub fn asleep_spans(windows: &[Span], quiet_from: DateTime<Utc>, incidents: &[Span]) -> Vec<Span> {
    let mut busy: Vec<Span> = incidents
        .iter()
        .copied()
        .filter(|i| i.from < i.to)
        .collect();
    busy.sort_by_key(|i| i.from);
    let mut out = Vec::new();
    for w in windows {
        let mut from = w.from.max(quiet_from);
        for i in &busy {
            if i.to <= from || i.from >= w.to {
                continue;
            }
            if i.from > from {
                out.push(Span { from, to: i.from });
            }
            from = from.max(i.to);
        }
        if from < w.to {
            out.push(Span { from, to: w.to });
        }
    }
    out
}

/// The first message of the run the message at `at` belongs to (spec
/// §11.3). `earlier` are the messages before it, newest first; a gap of
/// half an hour or more starts a new run.
pub fn run_start(earlier: &[DateTime<Utc>], at: DateTime<Utc>) -> DateTime<Utc> {
    let mut start = at;
    for &t in earlier {
        if start - t < Duration::minutes(QUIET_MINUTES) {
            start = t;
        } else {
            break;
        }
    }
    start
}

/// What a message finds when it arrives inside her window (spec §11.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Arrival {
    /// It wakes her: she was asleep.
    pub wakes: bool,
    /// The reply is told a message woke her: this one, or the one that
    /// began the run it belongs to.
    pub woken: bool,
    /// Being woken costs her: the first waking of the window.
    pub costs: bool,
}

/// What the message at `at`, inside `window`, finds. `run` is
/// [`run_start`] for it, `incident` whether something she is in the middle
/// of was under way when it arrived, and `woke_at` when her stored state
/// has her last woken. `stored` is false when there is no stored state to
/// say: a later message of a run is then told by where the run began.
pub fn arrival(
    window: Span,
    at: DateTime<Utc>,
    run: DateTime<Utc>,
    incident: bool,
    woke_at: Option<DateTime<Utc>>,
    stored: bool,
) -> Arrival {
    let wakes = run == at && !incident;
    let follows =
        run < at && run >= window.from && (!stored || woke_at.is_some_and(|woke| woke >= run));
    Arrival {
        wakes,
        woken: wakes || follows,
        costs: wakes && !woke_at.is_some_and(|woke| window.from <= woke && woke < window.to),
    }
}

/// Whether she is asleep, and until when that holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub asleep: bool,
    /// Asleep: when she wakes. Awake: when she next falls asleep, with
    /// nothing new happening.
    pub until: DateTime<Utc>,
}

/// Her sleep at `now` (spec §10). `quiet_from` is half an hour after the
/// last message that reached her; `incidents` are those under way.
pub fn status<Tz: TimeZone>(
    tz: &Tz,
    chronotype: Chronotype,
    now: DateTime<Utc>,
    quiet_from: DateTime<Utc>,
    incidents: &[Span],
) -> Status {
    let ahead = windows(tz, chronotype, now, now + Duration::days(2));
    match asleep_spans(&ahead, quiet_from, incidents)
        .into_iter()
        .find(|s| s.to > now)
    {
        Some(s) if s.from <= now => Status {
            asleep: true,
            until: s.to,
        },
        Some(s) => Status {
            asleep: false,
            until: s.from,
        },
        None => Status {
            asleep: false,
            until: next_window_start(tz, chronotype, now),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::America::New_York;
    use chrono_tz::Asia::Taipei;
    use chrono_tz::Europe::London;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn span(from: &str, to: &str) -> Span {
        Span {
            from: utc(from),
            to: utc(to),
        }
    }

    #[test]
    fn the_card_word_picks_the_chronotype() {
        assert_eq!(Chronotype::from_card(None), Chronotype::Normal);
        assert_eq!(Chronotype::from_card(Some("normal")), Chronotype::Normal);
        assert_eq!(
            Chronotype::from_card(Some(" nightowl ")),
            Chronotype::Nightowl
        );
        assert_eq!(Chronotype::from_card(Some("lark")), Chronotype::Normal);
    }

    /// Taipei is UTC+8 all year: 01:00–07:00 there is 17:00–23:00 UTC the
    /// day before; a night owl's 04:00–10:00 is 20:00–02:00.
    #[test]
    fn the_window_is_six_hours_on_her_clock() {
        let noon = utc("2026-12-21T04:00:00Z"); // 12:00 in Taipei
        assert_eq!(window_at(&Taipei, Chronotype::Normal, noon), None);
        let night = utc("2026-12-20T18:30:00Z"); // 02:30 on the 21st
        assert_eq!(
            window_at(&Taipei, Chronotype::Normal, night),
            Some(span("2026-12-20T17:00:00Z", "2026-12-20T23:00:00Z"))
        );
        assert_eq!(window_at(&Taipei, Chronotype::Nightowl, night), None);
        let late = utc("2026-12-20T21:00:00Z"); // 05:00
        assert_eq!(
            window_at(&Taipei, Chronotype::Nightowl, late),
            Some(span("2026-12-20T20:00:00Z", "2026-12-21T02:00:00Z"))
        );
        // The start is inside, the end is not.
        assert!(window_at(&Taipei, Chronotype::Normal, utc("2026-12-20T17:00:00Z")).is_some());
        assert!(window_at(&Taipei, Chronotype::Normal, utc("2026-12-20T23:00:00Z")).is_none());
    }

    #[test]
    fn windows_lists_every_night_it_touches() {
        let got = windows(
            &Taipei,
            Chronotype::Normal,
            utc("2026-12-20T18:00:00Z"), // inside the night of the 21st
            utc("2026-12-22T18:00:00Z"), // inside the night of the 23rd
        );
        assert_eq!(
            got,
            [
                span("2026-12-20T17:00:00Z", "2026-12-20T23:00:00Z"),
                span("2026-12-21T17:00:00Z", "2026-12-21T23:00:00Z"),
                span("2026-12-22T17:00:00Z", "2026-12-22T23:00:00Z"),
            ],
            "whole windows, oldest first"
        );
        assert!(windows(
            &Taipei,
            Chronotype::Normal,
            utc("2026-12-21T00:00:00Z"),
            utc("2026-12-21T10:00:00Z")
        )
        .is_empty());
        assert!(windows(
            &Taipei,
            Chronotype::Normal,
            utc("2026-12-21T10:00:00Z"),
            utc("2026-12-21T00:00:00Z")
        )
        .is_empty());
    }

    /// New York springs forward on 2026-03-08 (02:00 → 03:00) and falls back
    /// on 2026-11-01 (02:00 → 01:00): the window is still her 01:00 to her
    /// 07:00, five hours long one night and seven another.
    #[test]
    fn a_night_the_clocks_change_keeps_its_edges() {
        let spring = window_at(&New_York, Chronotype::Normal, utc("2026-03-08T08:00:00Z")).unwrap();
        assert_eq!(spring, span("2026-03-08T06:00:00Z", "2026-03-08T11:00:00Z"));
        let fall = window_at(&New_York, Chronotype::Normal, utc("2026-11-01T08:00:00Z")).unwrap();
        assert_eq!(fall, span("2026-11-01T05:00:00Z", "2026-11-01T12:00:00Z"));
    }

    /// London's clocks jump from 01:00 to 02:00 on 2026-03-29: her 01:00
    /// does not exist that night, and the window starts at the first hour
    /// that does.
    #[test]
    fn a_bedtime_that_does_not_exist_is_the_next_hour() {
        let w = window_at(&London, Chronotype::Normal, utc("2026-03-29T03:00:00Z")).unwrap();
        assert_eq!(w, span("2026-03-29T01:00:00Z", "2026-03-29T06:00:00Z"));
    }

    #[test]
    fn the_next_window_starts_tonight_or_tomorrow() {
        assert_eq!(
            next_window_start(&Taipei, Chronotype::Normal, utc("2026-12-21T04:00:00Z")),
            utc("2026-12-21T17:00:00Z")
        );
        // Inside tonight's: the next one is tomorrow's.
        assert_eq!(
            next_window_start(&Taipei, Chronotype::Normal, utc("2026-12-20T18:00:00Z")),
            utc("2026-12-21T17:00:00Z")
        );
        assert_eq!(
            next_window_start(&Taipei, Chronotype::Normal, utc("2026-12-20T17:00:00Z")),
            utc("2026-12-21T17:00:00Z"),
            "at its very start it has begun"
        );
    }

    #[test]
    fn near_bedtime_is_an_hour_either_side_of_the_window_start() {
        let tz = chrono_tz::Etc::GMT;
        let near = |c: Chronotype, at: &str| near_bedtime(&tz, c, utc(at));
        // normal: bedtime 01:00
        assert!(!near(Chronotype::Normal, "2026-10-01T23:59:00Z"));
        assert!(near(Chronotype::Normal, "2026-10-02T00:00:00Z"));
        assert!(near(Chronotype::Normal, "2026-10-02T00:01:00Z"));
        assert!(near(Chronotype::Normal, "2026-10-02T01:59:00Z"));
        assert!(!near(Chronotype::Normal, "2026-10-02T02:00:00Z"));
        assert!(!near(Chronotype::Normal, "2026-10-02T02:01:00Z"));
        // nightowl: bedtime 04:00
        assert!(!near(Chronotype::Nightowl, "2026-10-02T02:59:00Z"));
        assert!(near(Chronotype::Nightowl, "2026-10-02T03:01:00Z"));
        assert!(near(Chronotype::Nightowl, "2026-10-02T04:59:00Z"));
        assert!(!near(Chronotype::Nightowl, "2026-10-02T05:01:00Z"));
    }

    #[test]
    fn she_is_asleep_once_it_has_been_quiet() {
        let night = [span("2026-12-20T17:00:00Z", "2026-12-20T23:00:00Z")];
        // Quiet since the afternoon: the whole window.
        assert_eq!(
            asleep_spans(&night, utc("2026-12-20T09:00:00Z"), &[]),
            night
        );
        // A chat that ran past bedtime: asleep from half an hour after it.
        assert_eq!(
            asleep_spans(&night, utc("2026-12-20T18:10:00Z"), &[]),
            [span("2026-12-20T18:10:00Z", "2026-12-20T23:00:00Z")]
        );
        // Still chatting at the end: not asleep at all.
        assert!(asleep_spans(&night, utc("2026-12-20T23:00:00Z"), &[]).is_empty());
        assert!(asleep_spans(&night, utc("2026-12-21T03:00:00Z"), &[]).is_empty());
        assert!(asleep_spans(&[], utc("2026-12-20T09:00:00Z"), &[]).is_empty());
    }

    #[test]
    fn something_under_way_keeps_her_up() {
        let night = [span("2026-12-20T17:00:00Z", "2026-12-20T23:00:00Z")];
        let quiet = utc("2026-12-20T09:00:00Z");
        // A date that runs an hour into the night.
        assert_eq!(
            asleep_spans(
                &night,
                quiet,
                &[span("2026-12-20T15:00:00Z", "2026-12-20T18:00:00Z")]
            ),
            [span("2026-12-20T18:00:00Z", "2026-12-20T23:00:00Z")]
        );
        // Something in the middle of it splits it.
        assert_eq!(
            asleep_spans(
                &night,
                quiet,
                &[span("2026-12-20T19:00:00Z", "2026-12-20T20:00:00Z")]
            ),
            [
                span("2026-12-20T17:00:00Z", "2026-12-20T19:00:00Z"),
                span("2026-12-20T20:00:00Z", "2026-12-20T23:00:00Z"),
            ]
        );
        // Something over all of it leaves nothing; overlapping incidents and
        // one that touches nothing change nothing more.
        assert!(asleep_spans(
            &night,
            quiet,
            &[span("2026-12-20T16:00:00Z", "2026-12-21T01:00:00Z")]
        )
        .is_empty());
        assert_eq!(
            asleep_spans(
                &night,
                quiet,
                &[
                    span("2026-12-20T19:30:00Z", "2026-12-20T20:00:00Z"),
                    span("2026-12-20T19:00:00Z", "2026-12-20T19:45:00Z"),
                    span("2026-12-21T05:00:00Z", "2026-12-21T06:00:00Z"),
                ]
            ),
            [
                span("2026-12-20T17:00:00Z", "2026-12-20T19:00:00Z"),
                span("2026-12-20T20:00:00Z", "2026-12-20T23:00:00Z"),
            ]
        );
    }

    #[test]
    fn a_run_of_messages_breaks_on_half_an_hour() {
        let at = utc("2026-12-20T18:00:00Z");
        assert_eq!(run_start(&[], at), at);
        // 29 minutes back joins the run; 30 does not.
        assert_eq!(
            run_start(&[utc("2026-12-20T17:31:00Z")], at),
            utc("2026-12-20T17:31:00Z")
        );
        assert_eq!(run_start(&[utc("2026-12-20T17:30:00Z")], at), at);
        // A long run is followed back to its first message.
        let earlier = [
            utc("2026-12-20T17:45:00Z"),
            utc("2026-12-20T17:20:00Z"),
            utc("2026-12-20T16:55:00Z"),
            utc("2026-12-20T16:00:00Z"),
        ];
        assert_eq!(run_start(&earlier, at), utc("2026-12-20T16:55:00Z"));
    }

    /// The night of the 21st in Taipei, 01:00 to 07:00 there.
    fn night() -> Span {
        span("2026-12-20T17:00:00Z", "2026-12-20T23:00:00Z")
    }

    /// `hh:mm` on her clock that night.
    fn local(hm: &str) -> DateTime<Utc> {
        let (h, m) = hm.split_once(':').unwrap();
        let (h, m): (i64, i64) = (h.parse().unwrap(), m.parse().unwrap());
        // 00:00 on the 21st in Taipei.
        utc("2026-12-20T16:00:00Z") + Duration::minutes(h * 60 + m)
    }

    /// Spec §11.3: a chat that crosses bedtime keeps her up; a message after
    /// fifty quiet minutes wakes her, at a cost; the next one is told too
    /// and costs nothing.
    #[test]
    fn a_chat_past_bedtime_then_a_message_that_wakes_her() {
        // 01:05 and 01:20, in a run that began at 00:50.
        for at in ["01:05", "01:20"] {
            let a = arrival(night(), local(at), local("00:50"), false, None, true);
            assert_eq!(a, Arrival::default(), "{at}");
        }
        // 02:10, its own run.
        let a = arrival(night(), local("02:10"), local("02:10"), false, None, true);
        assert_eq!(
            a,
            Arrival {
                wakes: true,
                woken: true,
                costs: true
            }
        );
        // 02:20, the same run; the state has her woken at 02:10.
        let woke = Some(local("02:10"));
        let a = arrival(night(), local("02:20"), local("02:10"), false, woke, true);
        assert_eq!(
            a,
            Arrival {
                wakes: false,
                woken: true,
                costs: false
            }
        );
        // 04:00, after she fell asleep again: woken, at no second cost.
        let a = arrival(night(), local("04:00"), local("04:00"), false, woke, true);
        assert_eq!(
            a,
            Arrival {
                wakes: true,
                woken: true,
                costs: false
            }
        );
        // The next night it costs again.
        let next = Span {
            from: night().from + Duration::days(1),
            to: night().to + Duration::days(1),
        };
        let at = local("02:10") + Duration::days(1);
        assert!(arrival(next, at, at, false, woke, true).costs);
    }

    /// Spec §11.1, §11.3: in the middle of something she is up, and a run
    /// that began then carries no line.
    #[test]
    fn a_message_in_the_middle_of_something_does_not_wake_her() {
        let a = arrival(night(), local("01:30"), local("01:30"), true, None, true);
        assert_eq!(a, Arrival::default());
        // The run that began at 01:30 goes on after the incident ended.
        let a = arrival(night(), local("01:50"), local("01:30"), false, None, true);
        assert_eq!(a, Arrival::default());
        // A waking earlier in the night does not make this run a woken one.
        let earlier = Some(local("01:10"));
        let a = arrival(
            night(),
            local("03:20"),
            local("03:00"),
            false,
            earlier,
            true,
        );
        assert_eq!(a, Arrival::default());
    }

    /// With no stored state the run alone decides whether the reply is told.
    #[test]
    fn without_a_stored_state_the_run_decides() {
        let a = arrival(night(), local("02:20"), local("02:10"), false, None, false);
        assert!(a.woken && !a.wakes);
        let a = arrival(night(), local("01:20"), local("00:50"), false, None, false);
        assert!(!a.woken);
        let a = arrival(night(), local("02:10"), local("02:10"), true, None, false);
        assert!(!a.woken, "her own run, in the middle of something");
    }

    /// Spec §10: asleep now and until the window ends; awake in the window
    /// until the quiet half hour is up or the incident ends; awake by day
    /// until tonight.
    #[test]
    fn asleep_now_and_until_when() {
        let at = |now: &str, quiet: &str, incidents: &[Span]| {
            status(
                &Taipei,
                Chronotype::Normal,
                local(now),
                local(quiet),
                incidents,
            )
        };
        assert_eq!(
            at("03:00", "00:30", &[]),
            Status {
                asleep: true,
                until: local("07:00")
            }
        );
        // A message at 02:50: asleep from 03:20.
        assert_eq!(
            at("03:00", "03:20", &[]),
            Status {
                asleep: false,
                until: local("03:20")
            }
        );
        // Something under way until 04:00.
        let busy = [Span {
            from: local("00:30"),
            to: local("04:00"),
        }];
        assert_eq!(
            at("03:00", "00:30", &busy),
            Status {
                asleep: false,
                until: local("04:00")
            }
        );
        // A message at 06:50: no sleep left tonight.
        assert_eq!(
            at("06:55", "07:20", &[]),
            Status {
                asleep: false,
                until: local("25:00")
            }
        );
        // By day: tonight's bedtime; the last message is long past.
        assert_eq!(
            at("12:00", "09:00", &[]),
            Status {
                asleep: false,
                until: local("25:00")
            }
        );
        // The window's end is not inside it.
        assert!(!at("07:00", "00:30", &[]).asleep);
        assert!(at("01:00", "00:30", &[]).asleep);
    }
}
