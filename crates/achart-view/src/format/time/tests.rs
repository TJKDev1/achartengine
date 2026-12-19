use super::{ClockPrecision, TimeParts, offset_text};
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
fn month_names_and_days() {
    let british = Locale {
        date_order: DateOrder::DayMonthYear,
        ..Locale::default()
    };
    let cases = [
        (Locale::default(), TimeParts::MonthName, "Mar"),
        (iso(), TimeParts::MonthName, "Mar"),
        (german(), TimeParts::MonthName, "März"),
        (Locale::default(), TimeParts::MonthAndDay, "Mar 5"),
        (british, TimeParts::MonthAndDay, "5 Mar"),
        (german(), TimeParts::MonthAndDay, "5 März"),
        (iso(), TimeParts::MonthAndDay, "03-05"),
        (
            Locale {
                date_separator: '/',
                pad_day_and_month: false,
                ..iso()
            },
            TimeParts::MonthAndDay,
            "3/5",
        ),
    ];
    for (locale, parts, expected) in cases {
        let time = at(2026, 3, 5, (12, 0), 0);
        assert_eq!(
            locale.time(time, &ZoneOffsets::UTC, parts),
            expected,
            "{parts:?} in {:?}",
            locale.date_order
        );
    }
    let december = at(2026, 12, 18, (0, 0), 0);
    assert_eq!(
        Locale::default().time(december, &ZoneOffsets::UTC, TimeParts::MonthAndDay),
        "Dec 18",
        "two-digit day"
    );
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

/// Berlin in 2026: UTC+1, UTC+2 from 2026-03-29 01:00 UTC, and UTC+1 again from 2026-10-25
/// 01:00 UTC.
fn berlin() -> ZoneOffsets {
    ZoneOffsets::new(
        3600,
        vec![
            OffsetChange {
                at: at(2026, 3, 29, (1, 0), 0),
                offset_seconds: 2 * 3600,
            },
            OffsetChange {
                at: at(2026, 10, 25, (1, 0), 0),
                offset_seconds: 3600,
            },
        ],
    )
    .unwrap()
}

#[test]
fn repeated_local_times_carry_their_offset() {
    let berlin = berlin();
    // Lord Howe Island goes back half an hour, from UTC+11 to UTC+10:30, at 2026-04-04 15:00
    // UTC, so 01:30 to 02:00 local time happen twice.
    let lord_howe = ZoneOffsets::new(
        11 * 3600,
        vec![OffsetChange {
            at: at(2026, 4, 4, (15, 0), 0),
            offset_seconds: 10 * 3600 + 30 * 60,
        }],
    )
    .unwrap();
    let kathmandu = ZoneOffsets::fixed(5 * 3600 + 45 * 60).unwrap();
    let cases = [
        (&berlin, at(2026, 10, 24, (23, 59), 0), "01:59"),
        (&berlin, at(2026, 10, 25, (0, 0), 0), "02:00 +02:00"),
        (&berlin, at(2026, 10, 25, (0, 30), 0), "02:30 +02:00"),
        (&berlin, at(2026, 10, 25, (1, 0), 0), "02:00 +01:00"),
        (&berlin, at(2026, 10, 25, (1, 30), 0), "02:30 +01:00"),
        (&berlin, at(2026, 10, 25, (1, 59), 0), "02:59 +01:00"),
        (&berlin, at(2026, 10, 25, (2, 0), 0), "03:00"),
        // Clocks skip 02:00 to 03:00 in spring, so the times around it are each shown once.
        (&berlin, at(2026, 3, 29, (0, 59), 0), "01:59"),
        (&berlin, at(2026, 3, 29, (1, 0), 0), "03:00"),
        // A half-hour shift repeats half an hour.
        (&lord_howe, at(2026, 4, 4, (14, 29), 0), "01:29"),
        (&lord_howe, at(2026, 4, 4, (14, 45), 0), "01:45 +11:00"),
        (&lord_howe, at(2026, 4, 4, (15, 15), 0), "01:45 +10:30"),
        (&lord_howe, at(2026, 4, 4, (15, 30), 0), "02:00"),
        // A zone that never changes repeats nothing.
        (&kathmandu, at(2026, 10, 25, (0, 30), 0), "06:15"),
    ];
    for (zone, time, expected) in cases {
        assert_eq!(
            iso().unambiguous_time(time, zone, MINUTES),
            expected,
            "{time:?}"
        );
    }
}

#[test]
fn only_labels_with_a_time_of_day_carry_the_offset() {
    let berlin = berlin();
    let first = at(2026, 10, 25, (0, 30), 0);
    let cases = [
        (TimeParts::Year, "2026"),
        (TimeParts::Month, "2026-10"),
        (TimeParts::MonthName, "Oct"),
        (TimeParts::MonthAndDay, "10-25"),
        (TimeParts::Date, "2026-10-25"),
        (TimeParts::Clock(ClockPrecision::Second), "02:30:00 +02:00"),
        (
            TimeParts::DateAndClock(ClockPrecision::Minute),
            "2026-10-25 02:30 +02:00",
        ),
    ];
    for (parts, expected) in cases {
        assert_eq!(
            iso().unambiguous_time(first, &berlin, parts),
            expected,
            "{parts:?}"
        );
    }
}

#[test]
fn offsets_use_the_locales_minus_sign_and_iso_separators() {
    let dotted = Locale {
        minus_sign: '\u{2212}',
        time_separator: '.',
        ..Locale::default()
    };
    let cases = [
        (Locale::default(), 0, "+00:00"),
        (Locale::default(), 5 * 3600 + 45 * 60, "+05:45"),
        (Locale::default(), -5 * 3600, "-05:00"),
        (Locale::default(), -(9 * 3600 + 30 * 60), "-09:30"),
        (Locale::default(), 19 * 60 + 32, "+00:19:32"),
        (Locale::default(), -(3600 + 5), "-01:00:05"),
        (dotted, -5 * 3600, "\u{2212}05:00"),
    ];
    for (locale, offset, expected) in cases {
        assert_eq!(offset_text(&locale, offset), expected, "{offset} s");
    }
}

#[test]
fn push_int_pads_zero_positive_and_negative_values() {
    let format_int = |value: i64, width: usize| {
        let mut out = alloc::string::String::new();
        super::push_int(&mut out, value, width);
        out
    };
    assert_eq!(format_int(0, 4), "0000", "zero padded to width");
    assert_eq!(format_int(-5, 4), "-005", "negative counts its sign");
    assert_eq!(format_int(2026, 4), "2026", "full width positive");
}
