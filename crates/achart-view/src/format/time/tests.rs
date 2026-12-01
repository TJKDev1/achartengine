use super::{ClockPrecision, TimeParts};
use crate::format::testing::{german, iso};
use crate::format::{DateOrder, Locale};
use crate::zone::{OffsetChange, ZoneOffsets};
use achart_core::Timestamp;
use achart_core::calendar::{Date, NANOS_PER_DAY, days_from_date};
use alloc::vec;

/// The time `nanos` nanoseconds after `hour:minute` UTC on a date.
fn at(year: i64, month: i64, day: i64, (hour, minute): (i64, i64), nanos: i64) -> Timestamp {
    let days = days_from_date(Date { year, month, day });
    Timestamp(days * NANOS_PER_DAY + (hour * 60 + minute) * 60_000_000_000 + nanos)
}

const MINUTES: TimeParts = TimeParts::Clock(ClockPrecision::Minute);

#[test]
fn dates_follow_the_locales_order_separator_and_padding() {
    let british = Locale {
        date_order: DateOrder::DayMonthYear,
        pad_day_and_month: true,
        ..Locale::default()
    };
    let time = at(2026, 3, 5, (14, 30), 0);
    let cases = [
        (Locale::default(), "3/5/2026"),
        (iso(), "2026-03-05"),
        (german(), "05.03.2026"),
        (british, "05/03/2026"),
    ];
    for (locale, expected) in cases {
        assert_eq!(
            locale.time(time, &ZoneOffsets::UTC, TimeParts::Date),
            expected,
            "{:?}",
            locale.date_order
        );
    }
}

#[test]
fn twelve_hour_clocks_count_from_twelve() {
    let us = Locale::default();
    let cases = [
        ((0, 0), "12:00 AM"),
        ((0, 59), "12:59 AM"),
        ((9, 5), "9:05 AM"),
        ((11, 59), "11:59 AM"),
        ((12, 0), "12:00 PM"),
        ((13, 5), "1:05 PM"),
        ((23, 59), "11:59 PM"),
    ];
    for (clock, expected) in cases {
        let time = at(2026, 3, 15, clock, 0);
        assert_eq!(
            us.time(time, &ZoneOffsets::UTC, MINUTES),
            expected,
            "{clock:?}"
        );
    }
}

#[test]
fn twenty_four_hour_clocks_pad_the_hour() {
    let de = german();
    let cases = [((0, 0), "00:00"), ((9, 5), "09:05"), ((23, 59), "23:59")];
    for (clock, expected) in cases {
        let time = at(2026, 3, 15, clock, 0);
        assert_eq!(
            de.time(time, &ZoneOffsets::UTC, MINUTES),
            expected,
            "{clock:?}"
        );
    }
    let dotted = Locale {
        time_separator: '.',
        ..german()
    };
    assert_eq!(
        dotted.time(at(2026, 3, 15, (14, 30), 0), &ZoneOffsets::UTC, MINUTES),
        "14.30",
        "a dot between hours and minutes"
    );
}

#[test]
fn fractions_of_a_second_use_the_decimal_separator() {
    let time = at(2026, 3, 15, (14, 30), 15_250_125_375);
    let cases = [
        (german(), ClockPrecision::Second, "14:30:15"),
        (german(), ClockPrecision::Millisecond, "14:30:15,250"),
        (german(), ClockPrecision::Microsecond, "14:30:15,250125"),
        (german(), ClockPrecision::Nanosecond, "14:30:15,250125375"),
        (Locale::default(), ClockPrecision::Second, "2:30:15 PM"),
        (
            Locale::default(),
            ClockPrecision::Millisecond,
            "2:30:15.250 PM",
        ),
    ];
    for (locale, precision, expected) in cases {
        assert_eq!(
            locale.time(time, &ZoneOffsets::UTC, TimeParts::Clock(precision)),
            expected,
            "{precision:?}"
        );
    }
}

#[test]
fn years_and_months() {
    let cases = [
        (Locale::default(), 3, TimeParts::Month, "Mar 2026"),
        (Locale::default(), 1, TimeParts::Month, "Jan 2026"),
        (Locale::default(), 12, TimeParts::Month, "Dec 2026"),
        (german(), 3, TimeParts::Month, "März 2026"),
        (german(), 3, TimeParts::Year, "2026"),
        // A year-first locale writes the month as a number.
        (iso(), 3, TimeParts::Month, "2026-03"),
        (iso(), 12, TimeParts::Month, "2026-12"),
        (
            Locale {
                date_separator: '/',
                pad_day_and_month: false,
                ..iso()
            },
            3,
            TimeParts::Month,
            "2026/3",
        ),
    ];
    for (locale, month, parts, expected) in cases {
        let time = at(2026, month, 15, (12, 0), 0);
        assert_eq!(
            locale.time(time, &ZoneOffsets::UTC, parts),
            expected,
            "{parts:?} of month {month}"
        );
    }
}

#[test]
fn dates_and_clocks_together() {
    let time = at(2026, 3, 15, (14, 30), 0);
    let parts = TimeParts::DateAndClock(ClockPrecision::Minute);
    let cases = [
        (Locale::default(), "3/15/2026 2:30 PM"),
        (german(), "15.03.2026 14:30"),
    ];
    for (locale, expected) in cases {
        assert_eq!(
            locale.time(time, &ZoneOffsets::UTC, parts),
            expected,
            "{:?}",
            locale.date_order
        );
    }
}

#[test]
fn times_show_local_time_in_the_zone() {
    // New York in 2026: UTC-5, then UTC-4 from 2026-03-08 07:00 UTC.
    let new_york = ZoneOffsets::new(
        -5 * 3600,
        vec![OffsetChange {
            at: at(2026, 3, 8, (7, 0), 0),
            offset_seconds: -4 * 3600,
        }],
    )
    .unwrap();
    let kathmandu = ZoneOffsets::fixed(5 * 3600 + 45 * 60).unwrap();
    let parts = TimeParts::DateAndClock(ClockPrecision::Minute);
    let cases = [
        (
            Locale::default(),
            &new_york,
            at(2026, 3, 8, (6, 30), 0),
            "3/8/2026 1:30 AM",
        ),
        (
            Locale::default(),
            &new_york,
            at(2026, 3, 8, (7, 30), 0),
            "3/8/2026 3:30 AM",
        ),
        (
            Locale::default(),
            &new_york,
            at(2026, 3, 15, (2, 0), 0),
            "3/14/2026 10:00 PM",
        ),
        (
            german(),
            &kathmandu,
            at(2026, 3, 15, (20, 0), 0),
            "16.03.2026 01:45",
        ),
        (
            german(),
            &ZoneOffsets::UTC,
            at(2026, 3, 15, (20, 0), 0),
            "15.03.2026 20:00",
        ),
    ];
    for (locale, zone, time, expected) in cases {
        assert_eq!(locale.time(time, zone, parts), expected, "{time:?}");
    }
}
