use super::{
    HOUR, SECOND, TimeScale, TimeStep, clock_ticks, fixed_ticks, month_of, month_start, month_ticks,
};
use crate::format::testing::iso;
use crate::format::{ClockPrecision, Locale, TimeParts};
use crate::scale::{ScaleError, Span, Tick};
use crate::zone::{OffsetChange, ZoneOffsets};
use achart_core::Timestamp;
use achart_core::calendar::{Date, NANOS_PER_DAY, days_from_date};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[test]
#[expect(
    clippy::cast_precision_loss,
    reason = "compare rounding with the wide conversion"
)]
fn nanoseconds_round_once_even_across_the_i64_limits() {
    for center in [1_i128 << 53, 1_i128 << 63, i128::from(u64::MAX)] {
        for offset in -3..=3 {
            for nanos in [center + offset, -center + offset] {
                assert_eq!(
                    super::nanos_as_f64(nanos).to_bits(),
                    (nanos as f64).to_bits(),
                    "{nanos}"
                );
            }
        }
    }
}

/// The time at `hour:minute` UTC on a date.
fn at(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> Timestamp {
    let days = days_from_date(Date { year, month, day });
    Timestamp(days * NANOS_PER_DAY + (hour * 60 + minute) * 60_000_000_000)
}

fn zoned_ticks(
    start: Timestamp,
    end: Timestamp,
    target: usize,
    zone: &ZoneOffsets,
) -> Vec<Tick<Timestamp>> {
    let scale = TimeScale::new(start, end, Span::new(0.0, 1000.0)).unwrap();
    scale.ticks(target, zone, &iso())
}

/// The times of the ticks from `start` to `end`.
fn tick_times(start: Timestamp, end: Timestamp, target: usize) -> Vec<Timestamp> {
    zoned_times(start, end, target, &ZoneOffsets::UTC)
}

fn zoned_times(
    start: Timestamp,
    end: Timestamp,
    target: usize,
    zone: &ZoneOffsets,
) -> Vec<Timestamp> {
    zoned_ticks(start, end, target, zone)
        .into_iter()
        .map(|tick| tick.value)
        .collect()
}

/// The labels of the ticks from `start` to `end`, joined by spaces.
fn tick_labels(start: Timestamp, end: Timestamp, target: usize) -> String {
    zoned_labels(start, end, target, &ZoneOffsets::UTC)
}

fn zoned_labels(start: Timestamp, end: Timestamp, target: usize, zone: &ZoneOffsets) -> String {
    let labels: Vec<String> = zoned_ticks(start, end, target, zone)
        .into_iter()
        .map(|tick| tick.label)
        .collect();
    labels.join(" ")
}

/// The length of the step for `min_step`, or `None` for months and years.
fn step_nanos(min_step: i128) -> Option<i64> {
    match TimeStep::at_least(min_step) {
        TimeStep::Clock { nanos, .. } => Some(nanos),
        TimeStep::Days(days) => Some(days.every * NANOS_PER_DAY),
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
        "03-15 06:00 12:00 18:00 03-16",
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

/// The labels of the ticks from `start` to `end` in UTC, in US English.
fn us_labels(start: Timestamp, end: Timestamp, target: usize) -> String {
    let scale = TimeScale::new(start, end, Span::new(0.0, 1000.0)).unwrap();
    let labels: Vec<String> = scale
        .ticks(target, &ZoneOffsets::UTC, &Locale::default())
        .into_iter()
        .map(|tick| tick.label)
        .collect();
    labels.join(" ")
}

#[test]
fn ticks_that_start_a_day_show_their_date() {
    let cases = [
        // 48 hours in 4 parts: 12 hour steps, as on an hourly chart over several days.
        (
            at(2026, 12, 17, 12, 0),
            at(2026, 12, 19, 12, 0),
            4,
            "12:00 PM Dec 18 12:00 PM Dec 19 12:00 PM",
            "midnight shows the month and day",
        ),
        (
            at(2026, 11, 30, 12, 0),
            at(2026, 12, 2, 12, 0),
            4,
            "12:00 PM Dec 12:00 PM Dec 2 12:00 PM",
            "the first of a month shows the month's name",
        ),
        (
            at(2026, 12, 31, 12, 0),
            at(2027, 1, 2, 12, 0),
            4,
            "12:00 PM 2027 12:00 PM Jan 2 12:00 PM",
            "January 1 shows the year",
        ),
        (
            at(2026, 12, 18, 9, 0),
            at(2026, 12, 18, 17, 0),
            4,
            "10:00 AM 12:00 PM 2:00 PM 4:00 PM",
            "within a day",
        ),
        (
            at(2026, 12, 18, 0, 0),
            at(2026, 12, 18, 12, 0),
            2,
            "Dec 18 6:00 AM 12:00 PM",
            "first tick on a day",
        ),
        (
            at(2026, 12, 1, 0, 0),
            at(2026, 12, 1, 12, 0),
            2,
            "Dec 6:00 AM 12:00 PM",
            "first tick on a month",
        ),
        (
            at(2027, 1, 1, 0, 0),
            at(2027, 1, 1, 12, 0),
            2,
            "2027 6:00 AM 12:00 PM",
            "first tick on a year",
        ),
    ];
    for (start, end, target, expected, case) in cases {
        assert_eq!(us_labels(start, end, target), expected, "{case}");
    }
}

#[test]
fn day_ticks_show_a_new_month_or_year() {
    let cases = [
        (
            at(2026, 11, 28, 0, 0),
            at(2026, 12, 3, 0, 0),
            5,
            "Nov 28 Nov 29 Nov 30 Dec Dec 2 Dec 3",
            "days across a month",
        ),
        (
            at(2026, 12, 30, 0, 0),
            at(2027, 1, 3, 0, 0),
            4,
            "Dec 30 Dec 31 2027 Jan 2 Jan 3",
            "days across a year",
        ),
    ];
    for (start, end, target, expected, case) in cases {
        assert_eq!(us_labels(start, end, target), expected, "{case}");
    }
}

#[test]
fn a_week_tick_after_the_first_shows_its_day() {
    // Mondays. The 7th is the first tick in December, but the month started on the 1st.
    assert_eq!(
        tick_labels(at(2026, 11, 30, 0, 0), at(2026, 12, 21, 0, 0), 3),
        "11-30 12-07 12-14 12-21",
        "labels"
    );
}

#[test]
fn week_ticks_fall_on_mondays() {
    // 2026-11-01 is a Sunday.
    assert_eq!(
        tick_labels(at(2026, 11, 1, 0, 0), at(2026, 11, 30, 0, 0), 5),
        "11-02 11-09 11-16 11-23 11-30",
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
            "2026 Apr Jul Oct",
            at(2026, 1, 1, 0, 0),
        ),
        (
            at(2025, 11, 20, 0, 0),
            // A tick on the last time counts.
            at(2026, 2, 1, 0, 0),
            3,
            "Dec 2026 Feb",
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
    assert_eq!(tick_labels(start, end, 2), "12-31 12:00 1970", "labels");
    assert_eq!(
        tick_times(start, end, 2),
        [start, Timestamp(-NANOS_PER_DAY / 2), end],
        "times"
    );
}

#[test]
fn short_steps_show_the_digits_they_change() {
    let cases = [
        (60 * SECOND, 4, "1970 00:00:15 00:00:30 00:00:45 00:01:00"),
        (SECOND, 2, "1970 00:00:00.500 00:00:01.000"),
        (1_000_000, 2, "1970 00:00:00.000500 00:00:00.001000"),
        (100, 2, "1970 00:00:00.000000050 00:00:00.000000100"),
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
            step_nanos(i128::from(step)),
            Some(step),
            "exactly {step} ns"
        );
        assert_eq!(
            step_nanos(i128::from(step) + 1),
            Some(next),
            "just over {step} ns"
        );
    }
    assert_eq!(
        step_nanos(i128::from(604_800 * SECOND) + 1),
        None,
        "past a week come months"
    );
}

#[test]
fn labels_change_at_the_microsecond_millisecond_and_second() {
    let cases = [
        (500, TimeParts::Clock(ClockPrecision::Nanosecond)),
        (1_000, TimeParts::Clock(ClockPrecision::Microsecond)),
        (500_000, TimeParts::Clock(ClockPrecision::Microsecond)),
        (1_000_000, TimeParts::Clock(ClockPrecision::Millisecond)),
        (1_000_000_001, TimeParts::Clock(ClockPrecision::Second)),
    ];
    for (nanos, label) in cases {
        assert_eq!(
            TimeStep::at_least(nanos).clock_parts(),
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
        month_ticks(min, max, &ZoneOffsets::UTC, 1, 2),
        [at(2026, 1, 1, 0, 0), at(2026, 2, 1, 0, 0)],
        "months"
    );
}
/// A zone at `initial` seconds from UTC that changes to `offset_seconds` at `at`.
fn zone_changing(initial: i32, at: Timestamp, offset_seconds: i32) -> ZoneOffsets {
    ZoneOffsets::new(initial, vec![OffsetChange { at, offset_seconds }]).unwrap()
}

/// New York in 2026: UTC-5, UTC-4 from 8 March, and UTC-5 again from 1 November.
fn new_york_2026() -> ZoneOffsets {
    let changes = vec![
        OffsetChange {
            at: at(2026, 3, 8, 7, 0),
            offset_seconds: -4 * 3600,
        },
        OffsetChange {
            at: at(2026, 11, 1, 6, 0),
            offset_seconds: -5 * 3600,
        },
    ];
    ZoneOffsets::new(-5 * 3600, changes).unwrap()
}

/// The same time a day earlier, for dates whose midnight is before the first `Timestamp`.
fn day_before(time: Timestamp) -> Timestamp {
    Timestamp(time.0 - NANOS_PER_DAY)
}

#[test]
fn hour_ticks_skip_the_hour_clocks_skip_and_repeat_the_hour_they_repeat() {
    let zone = new_york_2026();
    let (start, end) = (at(2026, 3, 8, 5, 0), at(2026, 3, 8, 9, 0));
    assert_eq!(
        zoned_labels(start, end, 4, &zone),
        "03-08 01:00 03:00 04:00 05:00",
        "spring forward"
    );
    assert_eq!(
        zoned_times(start, end, 4, &zone),
        [5, 6, 7, 8, 9].map(|hour| at(2026, 3, 8, hour, 0)),
        "spring forward, hourly in UTC"
    );
    let (start, end) = (at(2026, 11, 1, 4, 0), at(2026, 11, 1, 8, 0));
    assert_eq!(
        zoned_labels(start, end, 4, &zone),
        "Nov 01:00 01:00 02:00 03:00",
        "fall back"
    );
    assert_eq!(
        zoned_times(start, end, 4, &zone),
        [4, 5, 6, 7, 8].map(|hour| at(2026, 11, 1, hour, 0)),
        "fall back, hourly in UTC"
    );
}

#[test]
fn day_ticks_fall_on_local_midnights_across_daylight_saving() {
    let zone = new_york_2026();
    let (start, end) = (at(2026, 3, 5, 5, 0), at(2026, 3, 11, 4, 0));
    assert_eq!(
        zoned_labels(start, end, 6, &zone),
        "03-05 03-06 03-07 03-08 03-09 03-10 03-11",
        "spring forward labels"
    );
    assert_eq!(
        zoned_times(start, end, 6, &zone),
        [
            at(2026, 3, 5, 5, 0),
            at(2026, 3, 6, 5, 0),
            at(2026, 3, 7, 5, 0),
            at(2026, 3, 8, 5, 0),
            // The 8th is 23 hours long.
            at(2026, 3, 9, 4, 0),
            at(2026, 3, 10, 4, 0),
            at(2026, 3, 11, 4, 0),
        ],
        "spring forward"
    );
    assert_eq!(
        zoned_times(at(2026, 10, 30, 4, 0), at(2026, 11, 3, 5, 0), 5, &zone),
        [
            at(2026, 10, 30, 4, 0),
            at(2026, 10, 31, 4, 0),
            at(2026, 11, 1, 4, 0),
            // The 1st is 25 hours long.
            at(2026, 11, 2, 5, 0),
            at(2026, 11, 3, 5, 0),
        ],
        "fall back"
    );
}

#[test]
fn month_ticks_fall_on_local_firsts_across_several_changes() {
    let zone = new_york_2026();
    let (start, end) = (at(2026, 1, 1, 5, 0), at(2026, 12, 31, 5, 0));
    assert_eq!(
        zoned_labels(start, end, 4, &zone),
        "2026 Apr Jul Oct",
        "labels"
    );
    assert_eq!(
        zoned_times(start, end, 4, &zone),
        [
            at(2026, 1, 1, 5, 0),
            at(2026, 4, 1, 4, 0),
            at(2026, 7, 1, 4, 0),
            at(2026, 10, 1, 4, 0),
        ],
        "times"
    );
    let tokyo = ZoneOffsets::fixed(9 * 3600).unwrap();
    assert_eq!(
        zoned_times(at(2000, 6, 1, 0, 0), at(2026, 6, 1, 0, 0), 6, &tokyo).first(),
        Some(&at(2004, 12, 31, 15, 0)),
        "years start at local midnight"
    );
}

#[test]
fn a_skipped_midnight_ticks_where_the_day_starts() {
    // Clocks jump from 2026-09-05 24:00 to 2026-09-06 01:00, as Chile's do in September.
    let zone = zone_changing(-4 * 3600, at(2026, 9, 6, 4, 0), -3 * 3600);
    let (start, end) = (at(2026, 9, 4, 4, 0), at(2026, 9, 8, 3, 0));
    assert_eq!(
        zoned_labels(start, end, 4, &zone),
        "09-04 09-05 09-06 09-07 09-08",
        "labels"
    );
    assert_eq!(
        zoned_times(start, end, 4, &zone),
        [
            at(2026, 9, 4, 4, 0),
            at(2026, 9, 5, 4, 0),
            // 01:00 local, the first instant of the 6th.
            at(2026, 9, 6, 4, 0),
            at(2026, 9, 7, 3, 0),
            at(2026, 9, 8, 3, 0),
        ],
        "times"
    );
}

#[test]
fn a_repeated_midnight_ticks_the_first_time() {
    // Clocks go back from 01:00 to 00:00 on 2026-04-05, so midnight happens twice.
    let zone = zone_changing(-3 * 3600, at(2026, 4, 5, 4, 0), -4 * 3600);
    assert_eq!(
        zoned_times(at(2026, 4, 4, 3, 0), at(2026, 4, 6, 4, 0), 3, &zone),
        [
            at(2026, 4, 4, 3, 0),
            at(2026, 4, 5, 3, 0),
            at(2026, 4, 6, 4, 0)
        ],
        "times"
    );
}

#[test]
fn a_day_that_clocks_skip_shares_the_next_days_tick() {
    // Samoa moved from UTC-10 to UTC+14 after 2011-12-29, so its clocks never showed the 30th.
    let zone = zone_changing(-10 * 3600, at(2011, 12, 30, 10, 0), 14 * 3600);
    let (start, end) = (at(2011, 12, 28, 10, 0), at(2011, 12, 31, 10, 0));
    assert_eq!(
        zoned_labels(start, end, 3, &zone),
        "12-28 12-29 12-31 2012",
        "labels"
    );
    assert_eq!(
        zoned_times(start, end, 3, &zone),
        [28, 29, 30, 31].map(|day| at(2011, 12, day, 10, 0)),
        "times"
    );
}

#[test]
fn offsets_that_are_not_whole_hours() {
    let kathmandu = ZoneOffsets::fixed(5 * 3600 + 45 * 60).unwrap();
    let (start, end) = (at(2026, 3, 15, 0, 0), at(2026, 3, 15, 4, 0));
    assert_eq!(
        zoned_labels(start, end, 4, &kathmandu),
        "06:00 07:00 08:00 09:00",
        "UTC+05:45 hours"
    );
    assert_eq!(
        zoned_times(start, end, 4, &kathmandu),
        [0, 1, 2, 3].map(|hour| at(2026, 3, 15, hour, 15)),
        "UTC+05:45 hours in UTC"
    );
    let newfoundland = ZoneOffsets::fixed(-(3 * 3600 + 30 * 60)).unwrap();
    let (start, end) = (at(2026, 3, 1, 0, 0), at(2026, 3, 5, 0, 0));
    assert_eq!(
        zoned_labels(start, end, 4, &newfoundland),
        "Mar 03-02 03-03 03-04",
        "UTC-03:30 days"
    );
    assert_eq!(
        zoned_times(start, end, 4, &newfoundland),
        [1, 2, 3, 4].map(|day| at(2026, 3, day, 3, 30)),
        "UTC-03:30 days in UTC"
    );
    // 2026-11-01 is a Sunday. The 30th starts at 03:30 UTC, after the end.
    let (start, end) = (at(2026, 11, 1, 0, 0), at(2026, 11, 30, 0, 0));
    assert_eq!(
        zoned_labels(start, end, 5, &newfoundland),
        "11-02 11-09 11-16 11-23",
        "UTC-03:30 weeks"
    );
    assert_eq!(
        zoned_times(start, end, 5, &newfoundland).first(),
        Some(&at(2026, 11, 2, 3, 30)),
        "UTC-03:30 Monday in UTC"
    );
}

#[test]
fn zoned_ticks_reach_the_ends_of_the_timestamp_range() {
    let east = ZoneOffsets::fixed(14 * 3600).unwrap();
    let west = ZoneOffsets::fixed(-12 * 3600).unwrap();
    let (first, last) = (Timestamp(i64::MIN), Timestamp(i64::MAX));
    assert_eq!(
        zoned_labels(first, last, 5, &east),
        "1800 2000 2200",
        "every 200 years"
    );
    assert_eq!(
        zoned_times(first, last, 5, &east).first(),
        Some(&at(1799, 12, 31, 10, 0)),
        "first year in UTC+14"
    );
    // The first timestamp is 1677-09-21 00:12 UTC, 14:12 in UTC+14.
    let three_days = Timestamp(i64::MIN + 3 * NANOS_PER_DAY);
    assert_eq!(
        zoned_labels(first, three_days, 3, &east),
        "09-22 09-23 09-24",
        "days after the first timestamp"
    );
    assert_eq!(
        zoned_times(first, three_days, 3, &east),
        [
            day_before(at(1677, 9, 22, 10, 0)),
            at(1677, 9, 22, 10, 0),
            at(1677, 9, 23, 10, 0)
        ],
        "days after the first timestamp in UTC"
    );
    // The last timestamp is 2262-04-11 23:47 UTC, 11:47 in UTC-12.
    let three_days_before = Timestamp(i64::MAX - 3 * NANOS_PER_DAY);
    assert_eq!(
        zoned_times(three_days_before, last, 3, &west),
        [9, 10, 11].map(|day| at(2262, 4, day, 12, 0)),
        "days before the last timestamp"
    );
    let newfoundland = ZoneOffsets::fixed(-(3 * 3600 + 30 * 60)).unwrap();
    let three_hours = Timestamp(i64::MIN + 3 * HOUR);
    assert_eq!(
        zoned_labels(first, three_hours, 3, &newfoundland),
        "21:00 22:00 23:00",
        "hours after the first timestamp"
    );
    assert_eq!(
        zoned_times(first, three_hours, 3, &newfoundland).first(),
        Some(&day_before(at(1677, 9, 22, 0, 30))),
        "first hour in UTC"
    );
    assert_eq!(
        zoned_times(Timestamp(i64::MAX - 10), last, 1, &east),
        [Timestamp(9_223_372_036_854_775_800)],
        "the next 10 ns step is past the last timestamp"
    );
}

#[test]
fn clock_ticks_stop_at_the_limit_across_offset_changes() {
    let zone = new_york_2026();
    let (min, max) = (at(2026, 3, 8, 5, 0), at(2026, 3, 8, 9, 0));
    assert_eq!(
        clock_ticks(min, max, HOUR, &zone, 3),
        [5, 6, 7].map(|hour| at(2026, 3, 8, hour, 0)),
        "two ticks before the change and one after"
    );
}

/// `time` plus `seconds`.
fn plus_seconds(time: Timestamp, seconds: i64) -> Timestamp {
    Timestamp(time.0 + seconds * SECOND)
}

#[test]
fn a_tick_less_than_half_a_step_after_the_one_before_is_dropped() {
    // Clocks go back 6 min 32 s at 09:55 UTC, from UTC+01:06:32 to UTC+01:00, so hour ticks
    // move from 53:28 past each UTC hour to on it. 11:00 local comes twice, 6 min 32 s apart.
    let zone = zone_changing(3600 + 392, at(2026, 3, 15, 9, 55), 3600);
    let (min, max) = (at(2026, 3, 15, 8, 0), at(2026, 3, 15, 12, 0));
    let expected = [
        plus_seconds(at(2026, 3, 15, 8, 53), 28),
        plus_seconds(at(2026, 3, 15, 9, 53), 28),
        at(2026, 3, 15, 11, 0),
        at(2026, 3, 15, 12, 0),
    ];
    assert_eq!(
        clock_ticks(min, max, HOUR, &zone, 10),
        expected,
        "the 10:00 UTC tick is dropped"
    );
    assert_eq!(
        clock_ticks(min, max, HOUR, &zone, 4),
        expected,
        "the dropped tick leaves room for the last"
    );
    assert_eq!(
        zoned_labels(min, max, 4, &zone),
        "10:00 11:00 12:00 13:00",
        "labels"
    );
}

#[test]
fn a_tick_half_a_step_after_the_one_before_is_kept() {
    // Clocks go back from 03:00 to 02:00 at 01:00 UTC, as Europe's do in October.
    let zone = zone_changing(2 * 3600, at(2026, 10, 25, 1, 0), 3600);
    let (min, max) = (at(2026, 10, 24, 22, 0), at(2026, 10, 25, 3, 0));
    assert_eq!(
        clock_ticks(min, max, 2 * HOUR, &zone, 10),
        [
            at(2026, 10, 24, 22, 0),
            at(2026, 10, 25, 0, 0),
            at(2026, 10, 25, 1, 0),
            at(2026, 10, 25, 3, 0),
        ],
        "02:00 local twice, an hour apart"
    );
}

#[test]
fn six_and_twelve_hour_ticks_skip_a_skipped_midnight() {
    // Clocks jump from 2026-09-05 24:00 to 2026-09-06 01:00, as Chile's do in September.
    let zone = zone_changing(-4 * 3600, at(2026, 9, 6, 4, 0), -3 * 3600);
    let (start, end) = (at(2026, 9, 5, 16, 0), at(2026, 9, 6, 21, 0));
    assert_eq!(
        zoned_labels(start, end, 5, &zone),
        "12:00 18:00 06:00 12:00 18:00",
        "6 hours"
    );
    assert_eq!(
        zoned_times(start, end, 5, &zone),
        [
            at(2026, 9, 5, 16, 0),
            at(2026, 9, 5, 22, 0),
            at(2026, 9, 6, 9, 0),
            at(2026, 9, 6, 15, 0),
            at(2026, 9, 6, 21, 0),
        ],
        "6 hours in UTC"
    );
    assert_eq!(
        zoned_times(start, end, 3, &zone),
        [at(2026, 9, 5, 16, 0), at(2026, 9, 6, 15, 0)],
        "12 hours"
    );
}

#[test]
fn six_and_twelve_hour_ticks_mark_a_repeated_midnight_once() {
    // Clocks go back from 01:00 to 00:00 on 2026-04-05, so midnight happens twice.
    let zone = zone_changing(-3 * 3600, at(2026, 4, 5, 4, 0), -4 * 3600);
    let (start, end) = (at(2026, 4, 4, 15, 0), at(2026, 4, 5, 16, 0));
    assert_eq!(
        zoned_labels(start, end, 5, &zone),
        "12:00 18:00 04-05 06:00 12:00",
        "6 hours"
    );
    assert_eq!(
        zoned_times(start, end, 3, &zone),
        [
            at(2026, 4, 4, 15, 0),
            at(2026, 4, 5, 3, 0),
            at(2026, 4, 5, 16, 0)
        ],
        "12 hours, at the first midnight"
    );
}

#[test]
fn months_count_from_january_of_year_0() {
    let cases = [
        (0, 1, 0),
        (0, 12, 11),
        (1, 1, 12),
        (2026, 3, 24_314),
        (-1, 12, -1),
    ];
    for (year, month, number) in cases {
        let date = Date {
            year,
            month,
            day: 1,
        };
        assert_eq!(month_of(date), number, "number of {year}-{month}");
        assert_eq!(
            month_start(number),
            days_from_date(date),
            "start of month {number}"
        );
    }
}

#[test]
fn the_last_day_can_start_on_the_utc_day_before() {
    // In UTC+14 each local day starts at 10:00 UTC the day before.
    let east = ZoneOffsets::fixed(14 * 3600).unwrap();
    assert_eq!(
        zoned_times(at(2026, 3, 1, 10, 0), at(2026, 3, 3, 10, 0), 2, &east),
        [1, 2, 3].map(|day| at(2026, 3, day, 10, 0)),
        "the 4th starts on the 3rd in UTC"
    );
}
