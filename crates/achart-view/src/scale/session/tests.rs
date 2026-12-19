use super::{OpenStretch, SessionScale, open_stretches};
use crate::format::testing::iso;
use crate::scale::time::TimeStep;
use crate::scale::{ScaleError, Span, TimeScale};
use crate::session::{Session, Sessions};
use crate::zone::ZoneOffsets;
use achart_core::Timestamp;
use achart_core::calendar::{Date, NANOS_PER_DAY, days_from_date};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const HOUR: i64 = 3_600_000_000_000;
const MINUTE: i64 = HOUR / 60;

/// Open 1 to 2 hours after the epoch, 5 to 6, 6 to 8 (straight after) and 10 to 11.
fn hours() -> Sessions {
    let session = |open: i64, close: i64| Session {
        open: Timestamp(open * HOUR),
        close: Timestamp(close * HOUR),
    };
    Sessions::new(vec![
        session(1, 2),
        session(5, 6),
        session(6, 8),
        session(10, 11),
    ])
    .unwrap()
}

/// The time at `hour:minute` UTC on a date.
fn at(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> Timestamp {
    let days = days_from_date(Date { year, month, day });
    Timestamp(days * NANOS_PER_DAY + hour * HOUR + minute * MINUTE)
}

/// Sessions from 09:30 until `close_hour:close_minute` UTC on the weekdays from `first` to
/// `last` (`(year, month, day)`, both included), except `holidays`.
fn weekdays(
    first: (i64, i64, i64),
    last: (i64, i64, i64),
    close: (i64, i64),
    holidays: &[(i64, i64, i64)],
) -> Sessions {
    let day_number =
        |(year, month, day): (i64, i64, i64)| days_from_date(Date { year, month, day });
    let holidays: Vec<i64> = holidays.iter().copied().map(day_number).collect();
    let sessions = (day_number(first)..=day_number(last))
        // Day 4, 1970-01-05, was a Monday.
        .filter(|day| (day - 4).rem_euclid(7) < 5 && !holidays.contains(day))
        .map(|day| Session {
            open: Timestamp(day * NANOS_PER_DAY + 9 * HOUR + 30 * MINUTE),
            close: Timestamp(day * NANOS_PER_DAY + close.0 * HOUR + close.1 * MINUTE),
        })
        .collect();
    Sessions::new(sessions).unwrap()
}

fn labels(scale: &SessionScale, target: usize) -> String {
    let labels: Vec<String> = scale
        .ticks(target, &ZoneOffsets::UTC, &iso())
        .into_iter()
        .map(|tick| tick.label)
        .collect();
    labels.join(" ")
}

fn times(scale: &SessionScale, target: usize) -> Vec<Timestamp> {
    scale
        .ticks(target, &ZoneOffsets::UTC, &iso())
        .into_iter()
        .map(|tick| tick.value)
        .collect()
}

#[test]
fn a_domain_needs_open_time() {
    let sessions = hours();
    let scale = |start: i64, end: i64, pixels: Span| {
        SessionScale::new(
            sessions.clone(),
            Timestamp(start * MINUTE),
            Timestamp(end * MINUTE),
            pixels,
        )
        .map(|scale| (scale.start(), scale.end(), scale.pixels()))
    };
    let pixels = Span::new(0.0, 100.0);
    assert_eq!(
        scale(180, 240, pixels),
        Err(ScaleError::EmptyDomain),
        "both ends in one gap"
    );
    assert_eq!(
        scale(120, 300, pixels),
        Err(ScaleError::EmptyDomain),
        "from a close to the next open"
    );
    assert_eq!(
        scale(180, 330, pixels),
        Ok((Timestamp(180 * MINUTE), Timestamp(330 * MINUTE), pixels)),
        "from a gap into a session"
    );
    assert_eq!(
        scale(0, 60, Span::new(0.0, f64::NAN)),
        Err(ScaleError::NotFinite),
        "a NaN pixel span"
    );
}

#[test]
fn closed_time_takes_no_pixels() {
    let sessions = hours();
    // Seven hours of open time over 700 pixels: 100 pixels an hour.
    let x = SessionScale::new(
        sessions.clone(),
        Timestamp(0),
        Timestamp(12 * HOUR),
        Span::new(0.0, 700.0),
    )
    .unwrap();
    assert_eq!(x.sessions(), &sessions, "the sessions given");
    // (time in minutes, pixel, case)
    let cases = [
        (90, 150.0, "inside the first session"),
        (180, 200.0, "a gap maps to the next open"),
        (300, 200.0, "the next open"),
        (330, 250.0, "inside the second session"),
        (540, 500.0, "the second gap"),
        (720, 700.0, "the end, after the last session"),
        (-60, -100.0, "before the domain"),
    ];
    for (time, pixel, case) in cases {
        assert_eq!(x.pixel_of(Timestamp(time * MINUTE)), pixel, "{case}");
    }
}

#[test]
fn a_domain_can_start_anywhere() {
    let sessions = hours();
    // From 30 minutes into the first session to the end of the last: 270 minutes of open time
    // over 270 pixels.
    let x = SessionScale::new(
        sessions.clone(),
        Timestamp(90 * MINUTE),
        Timestamp(11 * HOUR),
        Span::new(0.0, 270.0),
    )
    .unwrap();
    assert_eq!(
        x.pixel_of(Timestamp(330 * MINUTE)),
        60.0,
        "inside the second session"
    );
    assert_eq!(x.time_at(60.0), Timestamp(330 * MINUTE), "and back");
}

#[test]
fn pixels_map_back_to_open_times() {
    let sessions = hours();
    let x = SessionScale::new(
        sessions.clone(),
        Timestamp(0),
        Timestamp(12 * HOUR),
        Span::new(700.0, 0.0),
    )
    .unwrap();
    // (pixel, time in minutes, case), on a span that runs from 700 down to 0.
    let cases = [
        (550.0, 90, "inside the first session"),
        (500.0, 300, "the pixel a gap shares gives the next open"),
        (450.0, 330, "inside the second session"),
        (0.0, 720, "the end"),
    ];
    for (pixel, time, case) in cases {
        assert_eq!(x.time_at(pixel), Timestamp(time * MINUTE), "{case}");
    }
    assert_eq!(x.time_at(f64::NAN), Timestamp(0), "NaN gives the start");
    assert_eq!(
        [x.time_at(-1e300), x.time_at(1e300)],
        [Timestamp(i64::MAX), Timestamp(i64::MIN)],
        "far outside the span saturates"
    );
}

#[test]
fn pixels_far_outside_saturate_before_1970() {
    let session = |open: i64, close: i64| Session {
        open: Timestamp(open * HOUR),
        close: Timestamp(close * HOUR),
    };
    let sessions = Sessions::new(vec![session(-10, -9), session(-5, -4)]).unwrap();
    let x = SessionScale::new(
        sessions.clone(),
        Timestamp(0),
        Timestamp(HOUR),
        Span::new(0.0, 1.0),
    )
    .unwrap();
    assert_eq!(
        [x.time_at(-1e300), x.time_at(1e300)],
        [Timestamp(i64::MIN), Timestamp(i64::MAX)],
        "sessions before the epoch"
    );
}

#[test]
fn intraday_ticks_mark_each_open_with_its_date() {
    let sessions = weekdays((2026, 3, 16), (2026, 3, 20), (16, 0), &[]);
    let x = SessionScale::new(
        sessions.clone(),
        at(2026, 3, 16, 9, 30),
        at(2026, 3, 17, 16, 0),
        Span::new(0.0, 1000.0),
    )
    .unwrap();
    // 13 hours of open time in 10 parts: 2 hour steps. The 10:00 ticks are too close to the
    // opens, and a close shares its pixel with the next open, so 16:00 gets no tick.
    assert_eq!(
        labels(&x, 10),
        "03-16 12:00 14:00 03-17 12:00 14:00",
        "labels"
    );
    assert_eq!(
        times(&x, 10).get(3),
        Some(&at(2026, 3, 17, 9, 30)),
        "the second open"
    );
}

#[test]
fn an_open_replaces_a_tick_just_before_it() {
    let sessions = weekdays((2026, 3, 16), (2026, 3, 20), (16, 15), &[]);
    let x = SessionScale::new(
        sessions.clone(),
        at(2026, 3, 16, 9, 30),
        at(2026, 3, 17, 16, 15),
        Span::new(0.0, 1000.0),
    )
    .unwrap();
    // 16:00 on the first day is 15 minutes of open time before the next open.
    assert_eq!(
        labels(&x, 10),
        "03-16 12:00 14:00 03-17 12:00 14:00 16:00",
        "labels"
    );
}

/// A time of day as `(hour, minute)`.
type ClockTime = (i64, i64);

/// Sessions from `open` to `close` UTC each day from the 16th to the 18th of March 2026.
fn daily(hours: &[(ClockTime, ClockTime)]) -> Sessions {
    let sessions = (16..=18)
        .flat_map(|day| {
            hours.iter().map(move |&(open, close)| Session {
                open: at(2026, 3, day, open.0, open.1),
                close: at(2026, 3, day, close.0, close.1),
            })
        })
        .collect();
    Sessions::new(sessions).unwrap()
}

#[test]
fn an_open_after_a_lunch_break_shows_its_time() {
    let lunch = daily(&[((9, 0), (11, 30)), ((12, 30), (15, 0))]);
    let x = SessionScale::new(
        lunch,
        at(2026, 3, 16, 9, 0),
        at(2026, 3, 17, 15, 0),
        Span::new(0.0, 1000.0),
    )
    .unwrap();
    // The afternoon opens are on the same day as the morning ones, so they show the time.
    assert_eq!(labels(&x, 5), "03-16 12:30 03-17 12:30", "labels");
}

#[test]
fn each_day_keeps_a_dated_open() {
    let scale = |sessions, end| {
        SessionScale::new(sessions, at(2026, 3, 16, 9, 0), end, Span::new(0.0, 1000.0)).unwrap()
    };
    // A night session closes 30 minutes of open time before the next day's open. The two opens
    // crowd each other, and the next day's wins because it starts a new day.
    let night = daily(&[((9, 0), (15, 0)), ((21, 0), (21, 30))]);
    let x = scale(night.clone(), at(2026, 3, 18, 21, 30));
    for target in 13..=15 {
        assert!(
            times(&x, target).contains(&at(2026, 3, 17, 9, 0)),
            "the 17th's first open with {target} ticks: {}",
            labels(&x, target)
        );
    }
    // Two sessions in one morning, 20 minutes of open time apart: the day's first open stays.
    let morning = daily(&[((9, 0), (9, 20)), ((9, 30), (15, 0))]);
    let x = scale(morning.clone(), at(2026, 3, 18, 15, 0));
    assert_eq!(
        [times(&x, 10).first(), times(&x, 10).get(2)],
        [Some(&at(2026, 3, 16, 9, 0)), Some(&at(2026, 3, 17, 9, 0))],
        "the first open of the first day, and of the next"
    );
    // Two night sessions 10 minutes of open time apart: neither starts the day, so the later
    // one stays.
    let two_nights = daily(&[((9, 0), (15, 0)), ((21, 0), (21, 10)), ((21, 20), (21, 30))]);
    let x = scale(two_nights.clone(), at(2026, 3, 18, 21, 30));
    assert_eq!(
        times(&x, 13).last(),
        Some(&at(2026, 3, 18, 21, 20)),
        "the later night open"
    );
}

#[test]
fn day_ticks_in_closed_time_move_to_the_next_open() {
    let sessions = weekdays((2026, 3, 13), (2026, 3, 31), (16, 0), &[]);
    let x = SessionScale::new(
        sessions.clone(),
        at(2026, 3, 16, 9, 30),
        at(2026, 3, 27, 16, 0),
        Span::new(0.0, 1000.0),
    )
    .unwrap();
    // 65 hours of open time in 4 parts. Daily ticks would be 9, from Tuesday 17th, since
    // Monday 16th's midnight is before the domain. Every other day gives 5, on the 18th, 20th,
    // 22nd, 24th and 26th, and the 22nd is a Sunday, so its tick moves to Monday's open. That
    // is 6.5 hours of open time after Friday's, under half of 65 / 4 hours, so it is dropped.
    assert_eq!(labels(&x, 4), "03-18 03-20 03-24 03-26", "labels");
    assert_eq!(
        times(&x, 4).get(1),
        Some(&at(2026, 3, 20, 9, 30)),
        "Friday's open"
    );
    // With 5 parts the ticks may be 6.5 hours apart, and the weekend's Monday tick stays.
    assert_eq!(
        times(&x, 5).get(2),
        Some(&at(2026, 3, 23, 9, 30)),
        "Monday's open"
    );
}

#[test]
fn month_ticks_skip_holidays_and_weekends() {
    let sessions = weekdays((2025, 12, 29), (2026, 3, 6), (16, 0), &[(2026, 1, 1)]);
    let x = SessionScale::new(
        sessions.clone(),
        at(2025, 12, 29, 9, 30),
        at(2026, 3, 6, 16, 0),
        Span::new(0.0, 1000.0),
    )
    .unwrap();
    // New Year's Day is closed, and February and March start on Sundays.
    assert_eq!(
        times(&x, 2),
        [
            at(2026, 1, 2, 9, 30),
            at(2026, 2, 2, 9, 30),
            at(2026, 3, 2, 9, 30)
        ],
        "times"
    );
    assert_eq!(labels(&x, 2), "2026 Feb Mar", "labels");
}

#[test]
fn time_counts_outside_the_sessions() {
    let sessions = hours();
    let x = SessionScale::new(
        sessions.clone(),
        Timestamp(0),
        Timestamp(12 * HOUR),
        Span::new(0.0, 700.0),
    )
    .unwrap();
    // Hourly steps. Before the first open and after the last session the clock ticks as
    // usual. Every open gets a tick, even one straight after a close.
    let expected = [0, 1, 5, 6, 7, 10, 11, 12].map(|hour| Timestamp(hour * HOUR));
    assert_eq!(times(&x, 7), expected, "times");
    assert_eq!(
        labels(&x, 7),
        "1970 01:00 05:00 06:00 07:00 10:00 11:00 12:00",
        "labels"
    );
}

#[test]
fn the_step_is_never_shorter_than_its_share_of_open_time() {
    let sessions = hours();
    let x = SessionScale::new(
        sessions.clone(),
        Timestamp(0),
        Timestamp(12 * HOUR + 1),
        Span::new(0.0, 700.0),
    )
    .unwrap();
    // 7 hours and 1 ns of open time in 7 parts is just over an hour, so the step is 2 hours.
    let expected = [0, 1, 5, 6, 10, 12].map(|hour| Timestamp(hour * HOUR));
    assert_eq!(times(&x, 7), expected, "times");
}

#[test]
fn steps_know_their_length() {
    let day = i128::from(NANOS_PER_DAY);
    let cases = [
        (i128::from(HOUR), i128::from(HOUR), "an hour"),
        (day, day, "a day"),
        (3 * day, 7 * day, "a week"),
        (30 * day, 2_629_746_000_000_000, "an average month"),
    ];
    for (min_step, nanos, case) in cases {
        assert_eq!(TimeStep::at_least(min_step).nanos(), nanos, "{case}");
    }
}

#[test]
fn the_step_count_covers_every_step() {
    // One more than the count, so a chain that loops shows up as too long.
    let steps = core::iter::successors(Some(TimeStep::at_least(0)), |&step| {
        let longer = TimeStep::at_least(step.nanos() + 1);
        (longer != step).then_some(longer)
    })
    .take(TimeStep::COUNT + 1);
    assert_eq!(steps.count(), TimeStep::COUNT, "from 1 ns to 1000 years");
}

#[test]
fn without_sessions_the_ticks_are_the_time_scales() {
    let sessions = Sessions::new(vec![]).unwrap();
    let (start, end) = (at(2026, 3, 16, 9, 30), at(2026, 3, 20, 16, 0));
    let pixels = Span::new(0.0, 1000.0);
    let x = SessionScale::new(sessions.clone(), start, end, pixels).unwrap();
    let time = TimeScale::new(start, end, pixels).unwrap();
    for target in [1, 5, 10, 40] {
        assert_eq!(
            x.ticks(target, &ZoneOffsets::UTC, &iso()),
            time.ticks(target, &ZoneOffsets::UTC, &iso()),
            "target {target}"
        );
    }
}

#[test]
fn ticks_stay_within_the_target_and_ascend() {
    let sessions = weekdays((2026, 1, 1), (2026, 6, 30), (16, 0), &[]);
    let x = SessionScale::new(
        sessions.clone(),
        at(2026, 6, 30, 16, 0),
        at(2026, 1, 2, 12, 0),
        Span::new(1000.0, 0.0),
    )
    .unwrap();
    assert!(
        x.ticks(0, &ZoneOffsets::UTC, &iso()).is_empty(),
        "no target"
    );
    for target in [1, 2, 3, 5, 8, 13, 50, 200] {
        let ticks = times(&x, target);
        assert!(
            !ticks.is_empty() && ticks.len() <= target + 1,
            "target {target}: {} ticks",
            ticks.len()
        );
        assert!(
            ticks.windows(2).all(|pair| pair[0] < pair[1]),
            "target {target}: ascending"
        );
    }
}

/// `minutes` after the epoch.
fn minute(minutes: i64) -> Timestamp {
    Timestamp(minutes * MINUTE)
}

/// 1 ns before `minutes` after the epoch, where a stretch before a close ends.
fn just_before(minutes: i64) -> Timestamp {
    Timestamp(minutes * MINUTE - 1)
}

/// A stretch from `first` minutes after the epoch to `last`.
fn stretch(first: i64, last: Timestamp, opens: bool, closed_from: Option<i64>) -> OpenStretch {
    OpenStretch {
        first: minute(first),
        last,
        opens,
        closed_from: closed_from.map(minute),
    }
}

#[test]
fn open_stretches_split_the_domain() {
    let sessions = hours();
    let cases = [
        (
            (0, 720),
            vec![
                stretch(0, just_before(60), false, None),
                stretch(60, just_before(120), true, None),
                stretch(300, just_before(360), true, Some(120)),
                stretch(360, just_before(480), true, None),
                stretch(600, minute(720), true, Some(480)),
            ],
            "the whole day",
        ),
        (
            (180, 400),
            vec![
                stretch(300, just_before(360), true, Some(180)),
                stretch(360, minute(400), true, None),
            ],
            "from inside a gap",
        ),
        (
            (690, 700),
            vec![stretch(690, minute(700), false, None)],
            "inside the last session",
        ),
        (
            (800, 900),
            vec![stretch(800, minute(900), false, None)],
            "after the last session",
        ),
        (
            (-60, 30),
            vec![stretch(-60, minute(30), false, None)],
            "before the first session",
        ),
        (
            (60, 100),
            vec![stretch(60, minute(100), true, None)],
            "from the first open",
        ),
        (
            (180, 300),
            vec![stretch(300, minute(300), true, Some(180))],
            "to an open",
        ),
    ];
    for ((min, max), expected, case) in cases {
        assert_eq!(
            open_stretches(&sessions, minute(min), minute(max)),
            expected,
            "{case}"
        );
    }
}

#[test]
fn without_sessions_the_domain_is_one_stretch() {
    let none = Sessions::new(vec![]).unwrap();
    assert_eq!(
        open_stretches(&none, Timestamp(1), Timestamp(2)),
        [OpenStretch {
            first: Timestamp(1),
            last: Timestamp(2),
            opens: false,
            closed_from: None,
        }],
        "no sessions"
    );
}
