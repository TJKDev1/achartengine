use super::{Notation, NumberFormat, axis_label};
use crate::format::testing::{german, iso};
use crate::format::{Grouping, Locale};
use achart_core::{ColumnMeta, Licence, LicenceRule, Precision, Unit};
use alloc::string::String;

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
fn decimals_round_to_nearest_and_halves_to_even() {
    let us = &Locale::default();
    check(&[
        (us, 0.125, Precision::Decimals(2), "0.12"),
        (us, 0.375, Precision::Decimals(2), "0.38"),
        (us, 2.5, Precision::Decimals(0), "2"),
        (us, 3.5, Precision::Decimals(0), "4"),
        // 1.005 is stored a hair below.
        (us, 1.005, Precision::Decimals(2), "1.00"),
        (us, 0.999, Precision::Decimals(2), "1.00"),
        (us, 999.999, Precision::Decimals(2), "1,000.00"),
        (us, 7.0, Precision::Decimals(3), "7.000"),
    ]);
}

#[test]
fn a_step_gives_its_decimals() {
    let us = &Locale::default();
    check(&[
        (us, 101.5, Precision::Step(0.25), "101.50"),
        (us, 1.25, Precision::Step(0.1), "1.2"),
        (us, 0.000_123_45, Precision::Step(1e-8), "0.00012345"),
        (us, 1235.0, Precision::Step(5.0), "1,235"),
        (us, 1.0, Precision::Step(0.5), "1.0"),
    ]);
}

#[test]
fn auto_shows_up_to_nine_decimals() {
    let (us, de) = (&Locale::default(), &german());
    check(&[
        (us, 0.1 + 0.2, Precision::Auto, "0.3"),
        (us, 1.0 / 3.0, Precision::Auto, "0.333333333"),
        (us, 2.0 / 3.0, Precision::Auto, "0.666666667"),
        (us, -1.0 / 3.0, Precision::Auto, "-0.333333333"),
        (us, 0.000_000_001, Precision::Auto, "0.000000001"),
        (us, 0.000_000_000_4, Precision::Auto, "4e-10"),
        (de, 1.5e-12, Precision::Auto, "1,5e-12"),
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
fn compact_numbers_switch_suffix_at_each_power() {
    let us = &Locale::default();
    let cases = [
        (999.0, "999"),
        (999.5, "999.5"),
        (1000.0, "1K"),
        (1234.0, "1.2K"),
        (1250.0, "1.2K"),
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
fn units_follow_the_number() {
    let percent = NumberFormat {
        unit: Unit::Percent,
        ..NumberFormat::default()
    };
    let usd = NumberFormat {
        precision: Precision::Decimals(2),
        unit: Unit::Label(String::from("USD")),
        notation: Notation::Standard,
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
        (1000.0, 0, "1.000K"),
        (5e5, 5, "500K"),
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
