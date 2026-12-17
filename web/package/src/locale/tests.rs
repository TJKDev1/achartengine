use achart_core::Timestamp;
use achart_web::{Clock, DateOrder, Grouping, Locale, OffsetChange, ZoneOffsets};

use super::{LOCALE_FIELDS, js_number, locale, zone};

const MONTHS: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
    "déc.",
];

/// The fields of a French locale, as `Intl` gives them, with `changed` in place of the field it
/// names by its place.
fn french(changed: &[(usize, &str)]) -> Vec<String> {
    let mut fields: Vec<String> = [
        ",",
        "\u{202f}",
        "thousands",
        "-",
        "\u{a0}%",
        "\u{a0}k",
        "\u{a0}M",
        "\u{a0}Md",
        "\u{a0}Bn",
        "–",
        "dmy",
        "/",
        ":",
        "",
        "",
    ]
    .into_iter()
    .chain(MONTHS)
    .map(String::from)
    .collect();
    for &(place, text) in changed {
        *fields.get_mut(place).unwrap() = text.to_owned();
    }
    fields
}

#[test]
fn a_locale_reads_its_fields_in_order() {
    assert_eq!(french(&[]).len(), LOCALE_FIELDS, "the test's fields");
    let expected = Locale {
        decimal_separator: ',',
        group_separator: '\u{202f}',
        grouping: Grouping::Thousands,
        minus_sign: '-',
        percent_sign: "\u{a0}%".into(),
        compact_suffixes: ["\u{a0}k", "\u{a0}M", "\u{a0}Md", "\u{a0}Bn"].map(String::from),
        missing: "–".into(),
        date_order: DateOrder::DayMonthYear,
        date_separator: '/',
        pad_day_and_month: true,
        time_separator: ':',
        clock: Clock::TwentyFourHour,
        month_names: MONTHS.map(String::from),
    };
    assert_eq!(locale(french(&[]), true), Ok(expected), "French");
}

#[test]
fn choices_and_the_clock() {
    let read = |changed: &[(usize, &str)]| locale(french(changed), false).unwrap();
    let groupings = [
        ("none", Grouping::None),
        ("thousands", Grouping::Thousands),
        ("indian", Grouping::Indian),
    ];
    for (name, expected) in groupings {
        assert_eq!(read(&[(2, name)]).grouping, expected, "{name}");
    }
    let orders = [
        ("ymd", DateOrder::YearMonthDay),
        ("mdy", DateOrder::MonthDayYear),
        ("dmy", DateOrder::DayMonthYear),
    ];
    for (name, expected) in orders {
        assert_eq!(read(&[(10, name)]).date_order, expected, "{name}");
    }
    let twelve = Clock::TwelveHour {
        am: "AM".into(),
        pm: "PM".into(),
    };
    assert_eq!(
        read(&[(13, "AM"), (14, "PM")]).clock,
        twelve,
        "a 12-hour clock"
    );
    let pm_only = Clock::TwelveHour {
        am: String::new(),
        pm: "PM".into(),
    };
    assert_eq!(
        read(&[(14, "PM")]).clock,
        pm_only,
        "one marker is a 12-hour clock"
    );
    assert!(!read(&[]).pad_day_and_month, "no leading zeros");
}

#[test]
fn fields_that_dont_fit_are_refused() {
    let cases = [
        (
            "a field short",
            french(&[]).into_iter().skip(1).collect(),
            "a locale has 27 fields, not 26",
        ),
        (
            "a decimal separator of two characters",
            french(&[(0, "..")]),
            "a locale's decimal separator is one character, not `..`",
        ),
        (
            "an empty group separator",
            french(&[(1, "")]),
            "a locale's group separator is one character, not ``",
        ),
        (
            "a long minus sign",
            french(&[(3, "--")]),
            "a locale's minus sign is one character, not `--`",
        ),
        (
            "an empty date separator",
            french(&[(11, "")]),
            "a locale's date separator is one character, not ``",
        ),
        (
            "an empty time separator",
            french(&[(12, "")]),
            "a locale's time separator is one character, not ``",
        ),
        (
            "another grouping",
            french(&[(2, "lakh")]),
            "a locale's grouping is `none`, `thousands` or `indian`, not `lakh`",
        ),
        (
            "another date order",
            french(&[(10, "dym")]),
            "a locale's date order is `ymd`, `mdy` or `dmy`, not `dym`",
        ),
    ];
    for (case, fields, expected) in cases {
        assert_eq!(locale(fields, false), Err(expected.to_owned()), "{case}");
    }
}

#[test]
fn a_zone_changes_its_offset_at_the_times_given() {
    let expected = ZoneOffsets::new(
        3600,
        vec![OffsetChange {
            at: Timestamp(1_774_746_000_000_000_000),
            offset_seconds: 7200,
        }],
    )
    .unwrap();
    assert_eq!(
        zone(3600.0, &[1_774_746_000_000.0], &[7200.0]),
        Ok(expected),
        "Paris in 2026"
    );
    assert_eq!(
        zone(0.0, &[], &[]),
        Ok(ZoneOffsets::new(0, Vec::new()).unwrap()),
        "UTC"
    );
}

/// A case of [`zone`] refusing: what it is, the initial offset, the times and offsets of the
/// changes, and the message.
type Refusal = (
    &'static str,
    f64,
    &'static [f64],
    &'static [f64],
    &'static str,
);

#[test]
fn offsets_that_dont_fit_are_refused() {
    let cases: [Refusal; 5] = [
        (
            "more offsets than times",
            0.0,
            &[0.0],
            &[0.0, 3600.0],
            "a zone needs an offset for each time of change, not 2 offsets for 1 time",
        ),
        (
            "a time past 2262",
            0.0,
            &[1e16],
            &[3600.0],
            "10000000000000000 isn't a time a zone can change at",
        ),
        (
            "a fraction of a second",
            0.5,
            &[],
            &[],
            "a UTC offset is a whole number of seconds, not 0.5",
        ),
        (
            "an offset past i32",
            0.0,
            &[0.0],
            &[3e9],
            "a UTC offset is a whole number of seconds, not 3000000000",
        ),
        (
            "an offset of a day",
            86_400.0,
            &[],
            &[],
            "a UTC offset must be less than a day",
        ),
    ];
    for (case, initial, times, offsets, expected) in cases {
        assert_eq!(
            zone(initial, times, offsets),
            Err(expected.to_owned()),
            "{case}"
        );
    }
}

#[test]
fn js_number_formats_specials_timestamps_and_tiny_negatives() {
    let cases = [
        (f64::NAN, "NaN", "nan"),
        (f64::INFINITY, "inf", "+inf"),
        (f64::NEG_INFINITY, "-inf", "-inf"),
        (-0.0, "0", "negative zero"),
        (-42.0, "-42", "negative integer"),
        (1000.5, "1000.5", "no thousands grouping"),
        (
            1_770_000_000_000.5,
            "1770000000000.5",
            "fractional 2026 Unix timestamp",
        ),
        (-1e-7, "-0.0000001", "tiny negative doesn't format as -0"),
        (-1e-12, "-1e-12", "scientific tiny negative"),
        (1e16, "10000000000000000", "integer below 1e19"),
        (1e19, "1e19", "integer at 1e19 uses scientific"),
    ];
    for (value, expected, case) in cases {
        assert_eq!(js_number(value), expected, "{case}");
    }
}
