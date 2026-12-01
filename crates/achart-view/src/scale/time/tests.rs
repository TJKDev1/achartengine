use super::{SECOND, TimeLabel, TimeScale, TimeStep, fixed_ticks, month_ticks};
use crate::scale::{ScaleError, Span, Tick};
use achart_core::Timestamp;
use achart_core::calendar::{Date, NANOS_PER_DAY, days_from_date};
use alloc::string::String;
use alloc::vec::Vec;

/// The time at `hour:minute` UTC on a date.
fn at(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> Timestamp {
    let days = days_from_date(Date { year, month, day });
    Timestamp(days * NANOS_PER_DAY + (hour * 60 + minute) * 60_000_000_000)
}

fn ticks(start: Timestamp, end: Timestamp, target: usize) -> Vec<Tick<Timestamp>> {
    let scale = TimeScale::new(start, end, Span::new(0.0, 1000.0)).unwrap();
    scale.ticks(target)
}

/// The times of the ticks from `start` to `end`.
fn tick_times(start: Timestamp, end: Timestamp, target: usize) -> Vec<Timestamp> {
    ticks(start, end, target)
        .into_iter()
        .map(|tick| tick.value)
        .collect()
}

/// The labels of the ticks from `start` to `end`, joined by spaces.
fn tick_labels(start: Timestamp, end: Timestamp, target: usize) -> String {
    let labels: Vec<String> = ticks(start, end, target)
        .into_iter()
        .map(|tick| tick.label)
        .collect();
    labels.join(" ")
}

fn fixed_nanos(min_step: i128) -> Option<i64> {
    match TimeStep::at_least(min_step) {
        TimeStep::Fixed { nanos, .. } => Some(nanos),
        TimeStep::Months { .. } => None,
    }
}

#[test]
fn maps_both_ways() {
    let scale = TimeScale::new(Timestamp(1000), Timestamp(0), Span::new(0.0, 100.0)).unwrap();
    let cases = [(1000, 0.0), (0, 100.0), (250, 75.0), (2000, -100.0)];
    for (nanos, pixel) in cases {
        assert_eq!(scale.pixel_of(Timestamp(nanos)), pixel, "pixel of {nanos}");
        assert_eq!(scale.time_at(pixel), Timestamp(nanos), "time at {pixel}");
    }
    assert_eq!(
        [scale.start(), scale.end()],
        [Timestamp(1000), Timestamp(0)],
        "ends"
    );
    assert_eq!(scale.pixels(), Span::new(0.0, 100.0), "pixels");
}

#[test]
fn time_at_rounds_and_saturates() {
    let scale = TimeScale::new(Timestamp(0), Timestamp(10), Span::new(0.0, 4.0)).unwrap();
    let cases = [
        (1.0, Timestamp(3)),
        (1.4, Timestamp(4)),
        (1e30, Timestamp(i64::MAX)),
        (-1e30, Timestamp(i64::MIN)),
        (f64::NAN, Timestamp(0)),
    ];
    for (pixel, time) in cases {
        assert_eq!(scale.time_at(pixel), time, "time at {pixel}");
    }
}

#[test]
fn infinite_pixels_saturate_too() {
    // The offset saturates to the ends of an i128, so the sum with `start` would overflow.
    let cases = [
        (5, f64::INFINITY, Timestamp(i64::MAX)),
        (-5, f64::NEG_INFINITY, Timestamp(i64::MIN)),
    ];
    for (start, pixel, time) in cases {
        let scale = TimeScale::new(Timestamp(start), Timestamp(15), Span::new(0.0, 100.0)).unwrap();
        assert_eq!(scale.time_at(pixel), time, "time at {pixel} from {start}");
    }
}

#[test]
fn rejects_bad_domains() {
    let unit = Span::new(0.0, 1.0);
    assert_eq!(
        TimeScale::new(Timestamp(5), Timestamp(5), unit),
        Err(ScaleError::EmptyDomain),
        "equal ends"
    );
    assert_eq!(
        TimeScale::new(Timestamp(0), Timestamp(5), Span::new(f64::NAN, 1.0)),
        Err(ScaleError::NotFinite),
        "NaN pixels"
    );
}

#[test]
fn hour_ticks_fall_on_whole_hours() {
    let (start, end) = (at(2026, 3, 15, 0, 0), at(2026, 3, 16, 0, 0));
    assert_eq!(
        tick_labels(start, end, 4),
        "00:00 06:00 12:00 18:00 00:00",
        "every 6 hours"
    );
    let times = tick_times(start, end, 4);
    assert_eq!(
        [times.first(), times.last()],
        [Some(&start), Some(&end)],
        "both ends are ticks"
    );
    assert_eq!(
        tick_labels(at(2026, 3, 15, 1, 30), at(2026, 3, 15, 5, 30), 4),
        "02:00 03:00 04:00 05:00",
        "an unaligned start skips to the next hour"
    );
}

#[test]
fn week_ticks_fall_on_mondays() {
    // 2026-11-01 is a Sunday.
    assert_eq!(
        tick_labels(at(2026, 11, 1, 0, 0), at(2026, 11, 30, 0, 0), 5),
        "2026-11-02 2026-11-09 2026-11-16 2026-11-23 2026-11-30",
        "weeks"
    );
}

#[test]
fn month_ticks_fall_on_the_first() {
    let cases = [
        (
            at(2026, 1, 1, 0, 0),
            at(2026, 12, 31, 0, 0),
            4,
            "2026-01 2026-04 2026-07 2026-10",
            at(2026, 1, 1, 0, 0),
        ),
        (
            at(2025, 11, 20, 0, 0),
            // A tick on the last time counts.
            at(2026, 2, 1, 0, 0),
            3,
            "2025-12 2026-01 2026-02",
            at(2025, 12, 1, 0, 0),
        ),
    ];
    for (start, end, target, labels, first) in cases {
        assert_eq!(
            tick_labels(start, end, target),
            labels,
            "{start:?}..{end:?}"
        );
        assert_eq!(
            tick_times(start, end, target).first(),
            Some(&first),
            "first month from {start:?}"
        );
    }
}

#[test]
fn year_ticks_fall_on_round_years() {
    let (start, end) = (at(2000, 6, 1, 0, 0), at(2026, 6, 1, 0, 0));
    assert_eq!(
        tick_labels(start, end, 6),
        "2005 2010 2015 2020 2025",
        "every 5 years"
    );
    assert_eq!(
        tick_times(start, end, 6).first(),
        Some(&at(2005, 1, 1, 0, 0)),
        "first year"
    );
}

#[test]
fn ticks_before_the_epoch() {
    let (start, end) = (Timestamp(-NANOS_PER_DAY), Timestamp(0));
    assert_eq!(tick_labels(start, end, 2), "00:00 12:00 00:00", "labels");
    assert_eq!(
        tick_times(start, end, 2),
        [start, Timestamp(-NANOS_PER_DAY / 2), end],
        "times"
    );
}

#[test]
fn short_steps_show_the_digits_they_change() {
    let cases = [
        (
            60 * SECOND,
            4,
            "00:00:00 00:00:15 00:00:30 00:00:45 00:01:00",
        ),
        (SECOND, 2, "00:00:00.000 00:00:00.500 00:00:01.000"),
        (
            1_000_000,
            2,
            "00:00:00.000000 00:00:00.000500 00:00:00.001000",
        ),
        (
            100,
            2,
            "00:00:00.000000000 00:00:00.000000050 00:00:00.000000100",
        ),
    ];
    for (end, target, expected) in cases {
        assert_eq!(
            tick_labels(Timestamp(0), Timestamp(end), target),
            expected,
            "0..{end} ns"
        );
    }
}

#[test]
fn ticks_reach_the_ends_of_the_timestamp_range() {
    let (start, end) = (Timestamp(i64::MIN), Timestamp(i64::MAX));
    assert_eq!(
        tick_labels(start, end, 5),
        "1800 2000 2200",
        "every 200 years"
    );
    assert_eq!(
        tick_times(start, end, 5).first(),
        Some(&at(1800, 1, 1, 0, 0)),
        "first tick"
    );
    assert_eq!(
        tick_times(Timestamp(i64::MAX - 10), end, 1),
        [Timestamp(9_223_372_036_854_775_800)],
        "the next 10 ns step is past the last timestamp"
    );
}

#[test]
fn reversed_domains_tick_upward_and_target_zero_gives_none() {
    assert_eq!(
        tick_times(Timestamp(100), Timestamp(0), 2),
        [Timestamp(0), Timestamp(50), Timestamp(100)],
        "ascending"
    );
    assert_eq!(tick_times(Timestamp(0), Timestamp(100), 0), [], "target 0");
}

#[test]
fn the_step_is_at_least_the_domain_over_the_target() {
    // 1001 ns in 2 parts needs steps of 500.5 ns, so 500 is too short.
    assert_eq!(
        tick_times(Timestamp(0), Timestamp(1001), 2),
        [Timestamp(0), Timestamp(1000)],
        "steps of 1000 ns"
    );
}

#[test]
fn fixed_steps_grow_through_the_table() {
    let sub_second = [
        1,
        2,
        5,
        10,
        20,
        50,
        100,
        200,
        500,
        1_000,
        2_000,
        5_000,
        10_000,
        20_000,
        50_000,
        100_000,
        200_000,
        500_000,
        1_000_000,
        2_000_000,
        5_000_000,
        10_000_000,
        20_000_000,
        50_000_000,
        100_000_000,
        200_000_000,
        500_000_000,
    ];
    let seconds = [
        1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1_800, 3_600, 7_200, 10_800, 21_600, 43_200,
        86_400, 172_800, 604_800,
    ];
    let steps: Vec<i64> = sub_second
        .into_iter()
        .chain(seconds.into_iter().map(|s| s * SECOND))
        .collect();
    for pair in steps.windows(2) {
        let [step, next] = [pair[0], pair[1]];
        assert_eq!(
            fixed_nanos(i128::from(step)),
            Some(step),
            "exactly {step} ns"
        );
        assert_eq!(
            fixed_nanos(i128::from(step) + 1),
            Some(next),
            "just over {step} ns"
        );
    }
    assert_eq!(
        fixed_nanos(i128::from(604_800 * SECOND) + 1),
        None,
        "past a week come months"
    );
}

#[test]
fn labels_change_at_the_microsecond_millisecond_and_second() {
    let cases = [
        (500, TimeLabel::Nanosecond),
        (1_000, TimeLabel::Microsecond),
        (500_000, TimeLabel::Microsecond),
        (1_000_000, TimeLabel::Millisecond),
        (1_000_000_001, TimeLabel::Second),
    ];
    for (nanos, label) in cases {
        assert_eq!(
            TimeStep::at_least(nanos).label(),
            label,
            "label for {nanos} ns"
        );
    }
}

#[test]
fn tick_lists_stop_at_the_limit() {
    // `ticks` picks a step that never reaches the limit. It is there so that a wrong step can't
    // fill memory with ticks.
    let (min, max) = (Timestamp(0), Timestamp(100));
    assert_eq!(
        fixed_ticks(min, max, 10, 0, 3),
        [Timestamp(0), Timestamp(10), Timestamp(20)],
        "fixed steps"
    );
    let (min, max) = (at(2026, 1, 1, 0, 0), at(2026, 12, 1, 0, 0));
    assert_eq!(
        month_ticks(min, max, 1, 2),
        [at(2026, 1, 1, 0, 0), at(2026, 2, 1, 0, 0)],
        "months"
    );
}
