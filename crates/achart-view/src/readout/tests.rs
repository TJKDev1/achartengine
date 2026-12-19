use achart_core::Precision;
use alloc::string::String;

use super::{ChangeDirection, ChangeSince, Readout};
use crate::{Locale, NumberFormat};

fn two_decimals() -> NumberFormat {
    NumberFormat {
        precision: Precision::Decimals(2),
        ..NumberFormat::default()
    }
}

/// The readout of `value` after `previous`, as `(value, amount, percent, direction)`, with
/// `None` for the parts a missing change leaves out.
fn parts(
    value: Option<f64>,
    previous: Option<f64>,
) -> (
    String,
    Option<String>,
    Option<String>,
    Option<ChangeDirection>,
) {
    let readout = Readout::new(
        &Locale::default(),
        (value, previous),
        ChangeSince::Bar,
        &two_decimals(),
    );
    let change = readout.change;
    (
        readout.value,
        change.as_ref().map(|change| change.amount.clone()),
        change.as_ref().and_then(|change| change.percent.clone()),
        change.map(|change| change.direction),
    )
}

#[test]
fn a_readout_writes_the_value_and_its_change() {
    use ChangeDirection::{Down, Flat, Up};
    let some = |text: &str| Some(String::from(text));
    for (value, previous, expected, case) in [
        (
            Some(102.0),
            Some(100.0),
            ("102.00", some("+2.00"), some("+2.00%"), Some(Up)),
            "a rise",
        ),
        (
            Some(97.5),
            Some(100.0),
            ("97.50", some("-2.50"), some("-2.50%"), Some(Down)),
            "a fall, with the locale's minus",
        ),
        (
            Some(100.0),
            Some(100.0),
            ("100.00", some("0.00"), some("0.00%"), Some(Flat)),
            "no move",
        ),
        (
            Some(100.001),
            Some(100.0),
            ("100.00", some("+0.00"), some("+0.00%"), Some(Up)),
            "a rise below the decimals still goes up",
        ),
        (
            Some(-1.0),
            Some(-2.0),
            ("-1.00", some("+1.00"), some("+50.00%"), Some(Up)),
            "a rise from a negative value is a positive percent",
        ),
        (
            Some(3.0),
            Some(0.0),
            ("3.00", some("+3.00"), None, Some(Up)),
            "no percent of 0",
        ),
    ] {
        let (value_text, amount, percent, direction) = expected;
        assert_eq!(
            parts(value, previous),
            (String::from(value_text), amount, percent, direction),
            "{case}"
        );
    }
}

#[test]
fn a_readout_without_both_values_has_no_change() {
    for (value, previous, expected, case) in [
        (
            None,
            Some(100.0),
            ("—", None, None, None),
            "no value, no change",
        ),
        (
            Some(100.0),
            None,
            ("100.00", None, None, None),
            "no row before",
        ),
        (
            Some(100.0),
            Some(f64::NAN),
            ("100.00", None, None, None),
            "a value before that isn't finite",
        ),
    ] {
        let (value_text, amount, percent, direction): (&str, Option<String>, Option<String>, _) =
            expected;
        assert_eq!(
            parts(value, previous),
            (String::from(value_text), amount, percent, direction),
            "{case}"
        );
    }
}

#[test]
fn a_fall_too_small_for_the_decimals_still_goes_down() {
    let (_, amount, _, direction) = parts(Some(99.999), Some(100.0));
    assert_eq!(
        (amount.as_deref(), direction),
        (Some("0.00"), Some(ChangeDirection::Down))
    );
}

#[test]
fn a_fall_and_an_offset_west_of_utc_take_the_locales_minus() {
    let locale = Locale {
        minus_sign: '−',
        ..Locale::default()
    };
    let readout = Readout::new(
        &locale,
        (Some(97.5), Some(100.0)),
        ChangeSince::Day,
        &two_decimals(),
    );
    let change = readout.change.unwrap();
    assert_eq!(
        (change.amount.as_str(), change.percent.as_deref()),
        ("−2.50", Some("−2.50%"))
    );
    assert_eq!(locale.utc_offset(-5 * 3600), "UTC−05:00");
}

#[test]
fn a_change_keeps_the_reference_it_was_measured_from() {
    for since in [
        ChangeSince::Bar,
        ChangeSince::SessionClose,
        ChangeSince::Day,
    ] {
        let readout = Readout::new(
            &Locale::default(),
            (Some(2.0), Some(1.0)),
            since,
            &two_decimals(),
        );
        assert_eq!(readout.change.map(|change| change.since), Some(since));
    }
}
