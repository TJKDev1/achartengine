use super::{Notation, NumberFormat, TickLabels};
use crate::format::testing::{german, iso};
use crate::format::{Grouping, Locale};
use achart_core::{ColumnMeta, Licence, LicenceRule, Precision, Unit};
use alloc::string::String;
use alloc::vec::Vec;

fn with_precision(precision: Precision) -> NumberFormat {
    NumberFormat {
        precision,
        ..NumberFormat::default()
    }
}

fn compact(precision: Precision) -> NumberFormat {
    NumberFormat {
        precision,
        notation: Notation::Compact,
        ..NumberFormat::default()
    }
}

/// The label of a tick at `value` on an axis in steps of 10^`exponent` whose largest tick is
/// `value` itself.
fn axis_label(locale: &Locale, format: &NumberFormat, value: f64, exponent: i32) -> String {
    TickLabels::new(locale, format, value.abs(), exponent).label(value)
}

fn indian() -> Locale {
    Locale {
        grouping: Grouping::Indian,
        ..Locale::default()
    }
}

/// Checks `(locale, value, precision, expected)` cases in standard notation.
fn check(cases: &[(&Locale, f64, Precision, &str)]) {
    for &(locale, value, precision, expected) in cases {
        assert_eq!(
            locale.number(Some(value), &with_precision(precision)),
            expected,
            "{value:e} with {precision:?} as {:?}",
            locale.decimal_separator
        );
    }
}

#[test]
fn separators_follow_the_locale() {
    let (us, de) = (&Locale::default(), &german());
    check(&[
        (us, 1234.5, Precision::Auto, "1,234.5"),
        (de, 1234.5, Precision::Auto, "1.234,5"),
        (us, 1_234_567.891, Precision::Decimals(2), "1,234,567.89"),
        (de, 1_234_567.891, Precision::Decimals(2), "1.234.567,89"),
        (de, 0.5, Precision::Auto, "0,5"),
        (&iso(), 1_234_567.0, Precision::Auto, "1234567"),
    ]);
}

#[test]
fn digits_are_grouped() {
    let (us, india) = (&Locale::default(), &indian());
    check(&[
        (us, 999.0, Precision::Auto, "999"),
        (us, 1000.0, Precision::Auto, "1,000"),
        (us, 123_456.0, Precision::Auto, "123,456"),
        (us, 1_234_567.0, Precision::Auto, "1,234,567"),
        (india, 123.0, Precision::Auto, "123"),
        (india, 12_345.0, Precision::Auto, "12,345"),
        (india, 123_456.0, Precision::Auto, "1,23,456"),
        (india, 1_234_567.0, Precision::Auto, "12,34,567"),
        (india, 1_234_567.5, Precision::Decimals(1), "12,34,567.5"),
    ]);
}

#[test]
fn negatives_take_the_minus_sign_unless_they_round_to_zero() {
    let us = &Locale::default();
    let true_minus = &Locale {
        minus_sign: '\u{2212}',
        ..Locale::default()
    };
    check(&[
        (us, -5.0, Precision::Auto, "-5"),
        (us, -1234.5, Precision::Decimals(2), "-1,234.50"),
        (&german(), -1234.5, Precision::Step(0.25), "-1.234,50"),
        (true_minus, -5.0, Precision::Auto, "\u{2212}5"),
        (us, -0.004, Precision::Decimals(2), "0.00"),
        (us, -0.006, Precision::Decimals(2), "-0.01"),
        (us, -0.0, Precision::Auto, "0"),
        (true_minus, -1.5e-12, Precision::Auto, "\u{2212}1.5e-12"),
        (us, -2e20, Precision::Auto, "-2e20"),
    ]);
}

#[test]
fn exact_halves_round_away_from_zero() {
    let us = &Locale::default();
    check(&[
        (us, 0.125, Precision::Decimals(2), "0.13"),
        (us, -0.125, Precision::Decimals(2), "-0.13"),
        (us, 0.375, Precision::Decimals(2), "0.38"),
        (us, 2.5, Precision::Decimals(0), "3"),
        (us, -2.5, Precision::Decimals(0), "-3"),
        (us, 3.5, Precision::Decimals(0), "4"),
        (us, 0.5, Precision::Decimals(0), "1"),
        (us, 1.0625, Precision::Decimals(3), "1.063"),
        (us, 9.5, Precision::Decimals(0), "10"),
        (us, 99.95, Precision::Decimals(1), "100.0"),
        (us, 999.5, Precision::Decimals(0), "1,000"),
        (us, -0.0625, Precision::Decimals(3), "-0.063"),
        // A tick size of 0.125 puts prices on exact eighths, and two decimals cut the last.
        (us, 100.0625, Precision::Step(0.125), "100.063"),
        (us, 100.125, Precision::Decimals(2), "100.13"),
        // 2^-10 has ten decimals, so nine leave an exact half.
        (us, 0.000_976_562_5, Precision::Auto, "0.000976563"),
    ]);
}

#[test]
fn values_off_a_half_round_to_the_nearer_side() {
    let us = &Locale::default();
    check(&[
        // Stored as 0.11500000000000000499, above the half.
        (us, 0.115, Precision::Decimals(2), "0.12"),
        // Stored as 0.13500000000000000888.
        (us, 0.135, Precision::Decimals(2), "0.14"),
        // Stored as 1.00499999999999989342, below the half.
        (us, 1.005, Precision::Decimals(2), "1.00"),
        (us, -1.005, Precision::Decimals(2), "-1.00"),
        // Stored as 0.14999999999999999445.
        (us, 0.15, Precision::Decimals(1), "0.1"),
        // A 5 one digit further down isn't a half: the digits after it count.
        (us, 0.12451, Precision::Decimals(2), "0.12"),
        (us, 0.124_99, Precision::Decimals(3), "0.125"),
        (us, 0.124_49, Precision::Decimals(3), "0.124"),
        (us, 0.999, Precision::Decimals(2), "1.00"),
        (us, 999.999, Precision::Decimals(2), "1,000.00"),
        (us, 7.0, Precision::Decimals(3), "7.000"),
        (us, 0.0, Precision::Decimals(2), "0.00"),
        (us, 5e-324, Precision::Decimals(2), "0.00"),
    ]);
}

#[test]
fn decimals_past_the_f64s_digits_are_zeros() {
    let us = &Locale::default();
    check(&[
        (us, 0.1, Precision::Decimals(20), "0.10000000000000000000"),
        (
            us,
            0.1 + 0.2,
            Precision::Decimals(17),
            "0.30000000000000004",
        ),
        (us, 2.5, Precision::Decimals(18), "2.500000000000000000"),
    ]);
}

#[test]
fn a_step_gives_its_decimals() {
    let us = &Locale::default();
    check(&[
        (us, 101.5, Precision::Step(0.25), "101.50"),
        (us, 1.25, Precision::Step(0.1), "1.3"),
        (us, 0.000_123_45, Precision::Step(1e-8), "0.00012345"),
        (us, 1235.0, Precision::Step(5.0), "1,235"),
        (us, 1.0, Precision::Step(0.5), "1.0"),
        (us, 1.0, Precision::Step(1e20), "1"),
        // Steps computed with floats are a hair off their decimal.
        (us, 1.0, Precision::Step(0.1 * 3.0), "1.0"),
        (us, 1.0, Precision::Step(0.07 * 3.0), "1.00"),
        (us, 1.0, Precision::Step(1e-9), "1.000000000"),
        // A step with no short decimal gets the most decimals there are.
        (us, 1.0, Precision::Step(1.0 / 3.0), "1.000000000"),
        (us, 1.0, Precision::Step(1e-12), "1.000000000"),
    ]);
}

#[test]
fn auto_shows_seven_significant_digits_and_up_to_nine_decimals() {
    let (us, de) = (&Locale::default(), &german());
    check(&[
        // A computed float, as in a sample source (achart-app#70).
        (us, 119.591_203_469, Precision::Auto, "119.5912"),
        (us, 0.1 + 0.2, Precision::Auto, "0.3"),
        (us, 1.0 / 3.0, Precision::Auto, "0.3333333"),
        (us, 2.0 / 3.0, Precision::Auto, "0.6666667"),
        (us, -1.0 / 3.0, Precision::Auto, "-0.3333333"),
        (us, 43_251.37, Precision::Auto, "43,251.37"),
        (us, 1.086_25, Precision::Auto, "1.08625"),
        (us, 123_456.789, Precision::Auto, "123,456.8"),
        // The whole part keeps every digit.
        (us, 12_345_678.9, Precision::Auto, "12,345,679"),
        // Rounding up carries into a new digit, and the zeros after it go.
        (us, 9.999_999_96, Precision::Auto, "10"),
        // Nine decimals cut small values before seven digits.
        (us, 0.000_123_456_789, Precision::Auto, "0.000123457"),
        (us, 0.012_345_678_9, Precision::Auto, "0.01234568"),
        (us, 0.000_000_001, Precision::Auto, "0.000000001"),
        (us, 0.000_000_000_4, Precision::Auto, "4e-10"),
        (de, 1.5e-12, Precision::Auto, "1,5e-12"),
        (us, 0.0, Precision::Auto, "0"),
        (
            us,
            999_999_999_999_999.0,
            Precision::Auto,
            "999,999,999,999,999",
        ),
        (us, 1.5e15, Precision::Auto, "1.5e15"),
        (us, 1e15, Precision::Decimals(2), "1e15"),
    ]);
}

#[test]
fn min_decimals_raise_every_precision() {
    let us = &Locale::default();
    let cases = [
        (Precision::Auto, 2, 1.5, "1.50"),
        (Precision::Auto, 2, 1.25, "1.25"),
        (Precision::Auto, 2, 100.0, "100.00"),
        (Precision::Auto, 1, 100.0, "100.0"),
        (Precision::Auto, 2, 0.0, "0.00"),
        (Precision::Auto, 2, 119.591_203_469, "119.5912"),
        (Precision::Auto, 1, 12_345_678.94, "12,345,678.9"),
        (Precision::Auto, 2, -1e-12, "-1e-12"),
        (Precision::Decimals(1), 3, 1.234_56, "1.235"),
        (Precision::Decimals(3), 1, 1.234_56, "1.235"),
        (Precision::Step(0.25), 3, 101.5, "101.500"),
    ];
    for (precision, min_decimals, value, expected) in cases {
        let format = NumberFormat {
            precision,
            min_decimals,
            ..NumberFormat::default()
        };
        assert_eq!(
            us.number(Some(value), &format),
            expected,
            "{value} with {precision:?} and at least {min_decimals}"
        );
    }
    let compact = NumberFormat {
        min_decimals: 2,
        ..compact(Precision::Auto)
    };
    assert_eq!(us.number(Some(5.0), &compact), "5.00", "small compact");
    assert_eq!(us.number(Some(1.5e6), &compact), "1.5M", "large compact");
}

#[test]
fn compact_numbers_switch_suffix_at_each_power() {
    let us = &Locale::default();
    let cases = [
        (999.0, "999"),
        (999.5, "999.5"),
        (1000.0, "1K"),
        (1234.0, "1.2K"),
        (1250.0, "1.3K"),
        (1150.0, "1.2K"),
        (-1150.0, "-1.2K"),
        (999_949.0, "999.9K"),
        (999_960.0, "1M"),
        (1_000_000.0, "1M"),
        (1_234_567.0, "1.2M"),
        (-1_234_567.0, "-1.2M"),
        (2.5e9, "2.5B"),
        (999.96e9, "1T"),
        (1e12, "1T"),
        (5e15, "5,000T"),
        (999.96e12, "1,000T"),
    ];
    for (value, expected) in cases {
        assert_eq!(
            us.number(Some(value), &compact(Precision::Auto)),
            expected,
            "{value:e}"
        );
    }
}

#[test]
fn compact_numbers_ignore_the_precision_from_a_thousand_up() {
    let us = &Locale::default();
    let cases = [
        (1_234_567.0, Precision::Decimals(4), "1.2M"),
        (1_500_000.0, Precision::Decimals(0), "1.5M"),
        (12.3456, Precision::Decimals(2), "12.35"),
        (-0.004, Precision::Decimals(2), "0.00"),
        (1.5e-12, Precision::Auto, "1.5e-12"),
        // The switch tests the value as the precision rounds it.
        (999.4, Precision::Decimals(0), "999"),
        (999.6, Precision::Decimals(0), "1K"),
        (-999.6, Precision::Decimals(0), "-1K"),
        (999.96, Precision::Decimals(1), "1K"),
        (999.94, Precision::Decimals(1), "999.9"),
        (999.999_999_999_9, Precision::Auto, "1K"),
    ];
    for (value, precision, expected) in cases {
        assert_eq!(
            us.number(Some(value), &compact(precision)),
            expected,
            "{value:e} with {precision:?}"
        );
    }
    assert_eq!(
        german().number(Some(1_234_567.0), &compact(Precision::Auto)),
        "1,2\u{a0}Mio.",
        "German"
    );
}

#[test]
fn values_that_round_to_a_quadrillion_switch_to_scientific() {
    let us = &Locale::default();
    check(&[
        (
            us,
            999_999_999_999_999.0,
            Precision::Decimals(0),
            "999,999,999,999,999",
        ),
        (
            us,
            999_999_999_999_999.9,
            Precision::Decimals(0),
            "9.999999999999999e14",
        ),
        (
            us,
            -999_999_999_999_999.9,
            Precision::Decimals(0),
            "-9.999999999999999e14",
        ),
    ]);
}

#[test]
fn units_follow_the_number() {
    let percent = NumberFormat {
        unit: Unit::Percent,
        ..NumberFormat::default()
    };
    let usd = NumberFormat {
        precision: Precision::Decimals(2),
        unit: Unit::Label(String::from("USD")),
        notation: Notation::Standard,
        min_decimals: 0,
    };
    let btc = NumberFormat {
        unit: Unit::Label(String::from("BTC")),
        notation: Notation::Compact,
        ..NumberFormat::default()
    };
    let us = Locale::default();
    let cases = [
        (&us, 50.0, &percent, "50%"),
        (&german(), 50.0, &percent, "50\u{a0}%"),
        (&us, 1234.5, &usd, "1,234.50 USD"),
        (&us, 1.5e6, &btc, "1.5M BTC"),
    ];
    for (locale, value, format, expected) in cases {
        assert_eq!(locale.number(Some(value), format), expected, "{format:?}");
    }
}

#[test]
fn missing_values_show_the_locales_placeholder() {
    let percent = NumberFormat {
        unit: Unit::Percent,
        ..NumberFormat::default()
    };
    let us = Locale::default();
    for value in [
        None,
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(f64::NEG_INFINITY),
    ] {
        assert_eq!(us.number(value, &percent), "—", "{value:?}");
    }
    assert_eq!(
        german().number(None, &NumberFormat::default()),
        "k. A.",
        "German"
    );
}

#[test]
fn a_columns_format_takes_its_precision_and_unit() {
    let meta = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: Licence {
            export: LicenceRule::Forbidden,
            redistribute: LicenceRule::Forbidden,
        },
    };
    assert_eq!(
        NumberFormat::of(&meta),
        NumberFormat {
            precision: Precision::Step(0.25),
            unit: Unit::Label(String::from("USD")),
            notation: Notation::Standard,
            min_decimals: 0,
        },
    );
}

#[test]
fn axis_labels_show_the_decimals_the_step_needs() {
    let (us, de) = (&Locale::default(), &german());
    let auto = &NumberFormat::default();
    let cases = [
        (us, 1.5, -1, "1.5"),
        (us, 2.0, -1, "2.0"),
        (us, -0.0, 0, "0"),
        (us, -0.25, -2, "-0.25"),
        (us, 2500.0, 2, "2,500"),
        (de, 1500.5, -1, "1.500,5"),
        (us, 0.000_001_5, -7, "0.0000015"),
        (us, 1e-9, -9, "0.000000001"),
        (us, 1e-12, -12, "1e-12"),
        (us, 0.0, -12, "0"),
        (us, 999_999_999_999_999.0, 0, "999,999,999,999,999"),
        (us, 1e15, 15, "1e15"),
        (de, 2.5e20, 20, "2,5e20"),
    ];
    for (locale, value, exponent, expected) in cases {
        assert_eq!(
            axis_label(locale, auto, value, exponent),
            expected,
            "{value:e} in steps of 10^{exponent}"
        );
    }
}

#[test]
fn axis_labels_take_more_decimals_from_the_precision() {
    let us = &Locale::default();
    let cases = [
        (Precision::Decimals(2), 100.0, 1, "100.00"),
        (Precision::Decimals(1), 0.25, -2, "0.25"),
        (Precision::Step(0.25), 101.5, -1, "101.50"),
        (Precision::Step(0.25), 101.5, -3, "101.500"),
        (Precision::Step(5.0), 100.0, 1, "100"),
    ];
    for (precision, value, exponent, expected) in cases {
        assert_eq!(
            axis_label(us, &with_precision(precision), value, exponent),
            expected,
            "{value} with {precision:?}"
        );
    }
}

#[test]
fn axis_labels_show_percent_but_not_a_label() {
    let us = &Locale::default();
    let percent = NumberFormat {
        unit: Unit::Percent,
        ..NumberFormat::default()
    };
    let usd = NumberFormat {
        unit: Unit::Label(String::from("USD")),
        ..NumberFormat::default()
    };
    assert_eq!(axis_label(us, &percent, 50.0, 1), "50%", "percent");
    assert_eq!(axis_label(us, &usd, 100.0, 2), "100", "label");
}

#[test]
fn compact_axis_labels_show_the_decimals_the_step_needs() {
    let us = &Locale::default();
    let format = &compact(Precision::Auto);
    let cases = [
        (0.0, 5, "0"),
        (999.0, 0, "999"),
        (1000.0, 0, "1,000"),
        (1000.0, 2, "1.0K"),
        (5e5, 5, "500K"),
        (5e5, 2, "500.0K"),
        (1e6, 5, "1.0M"),
        (1.5e6, 5, "1.5M"),
        (-2e6, 6, "-2M"),
        (3e9, 9, "3B"),
        (2e12, 11, "2.0T"),
    ];
    for (value, exponent, expected) in cases {
        assert_eq!(
            axis_label(us, format, value, exponent),
            expected,
            "{value:e} in steps of 10^{exponent}"
        );
    }
}

#[test]
fn axis_precision_adds_at_most_nine_decimals() {
    let us = &Locale::default();
    let cases = [
        (Precision::Decimals(20), 1.5, -1, "1.500000000"),
        (Precision::Step(0.1 * 3.0), 1.0, 0, "1.0"),
        (Precision::Decimals(0), 0.5, -10, "5e-1"),
    ];
    for (precision, value, exponent, expected) in cases {
        assert_eq!(
            axis_label(us, &with_precision(precision), value, exponent),
            expected,
            "{value} with {precision:?}"
        );
    }
}

#[test]
fn compact_axis_ticks_share_one_suffix() {
    let us = &Locale::default();
    let format = &compact(Precision::Auto);
    // (largest tick, exponent of the step, ticks, labels)
    let cases: [(f64, i32, &[f64], &str); 5] = [
        (
            1_001_000.0,
            2,
            &[999_000.0, 999_500.0, 1_000_000.0, 1_000_500.0, 1_001_000.0],
            "999.0K 999.5K 1,000.0K 1,000.5K 1,001.0K",
        ),
        (
            2_000_000.0,
            5,
            &[0.0, 500_000.0, 1_000_000.0, 1_500_000.0, 2_000_000.0],
            "0.0M 0.5M 1.0M 1.5M 2.0M",
        ),
        (3e9, 9, &[-1e9, 0.0, 1e9, 3e9], "-1B 0B 1B 3B"),
        // Steps of 0.2 would need four decimals in thousands.
        (1001.0, -1, &[1000.0, 1000.2], "1,000.0 1,000.2"),
        (999.0, 2, &[0.0, 500.0], "0 500"),
    ];
    for (largest, exponent, values, expected) in cases {
        let labels = TickLabels::new(us, format, largest, exponent);
        let written: Vec<String> = values.iter().map(|&value| labels.label(value)).collect();
        assert_eq!(
            written.join(" "),
            expected,
            "up to {largest:e} in steps of 10^{exponent}"
        );
    }
}

#[test]
fn plain_numbers_show_up_to_nine_decimals() {
    let (us, de) = (&Locale::default(), &german());
    let cases = [
        (us, 1_770_000_000_000.5, "1,770,000,000,000.5"),
        (us, 119.591_203_469, "119.591203469"),
        (us, 1.0 / 3.0, "0.333333333"),
        (us, -2.5, "-2.5"),
        (us, 7.0, "7"),
        (us, 0.0, "0"),
        (us, -0.000_000_000_4, "-4e-10"),
        (us, 999_999_999_999_999.0, "999,999,999,999,999"),
        (de, 1.5e15, "1,5e15"),
    ];
    for (locale, value, expected) in cases {
        assert_eq!(locale.plain_number(Some(value)), expected, "{value:e}");
    }
    assert_eq!(Locale::default().plain_number(None), "—", "missing");
    assert_eq!(
        Locale::default().plain_number(Some(f64::NAN)),
        "—",
        "not a number"
    );
}
