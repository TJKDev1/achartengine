#![expect(clippy::float_cmp, reason = "the values are rounded to exact decimals")]

use alloc::string::String;
use alloc::vec::Vec;

use super::{
    MAX_DECIMALS, POWERS_OF_TEN, decimals, fixed, format, parse, read, rounded_to, stepped,
};

#[test]
fn a_value_shows_as_many_decimals_as_its_step() {
    let cases = [
        (14.0, 1.0, "14", "whole numbers"),
        (0.25, 0.05, "0.25", "two decimals"),
        (2.0, 0.5, "2.0", "one decimal"),
        (1.0, 1e-12, "1.0000000000", "at most ten"),
        (-3.0, 1.0, "-3", "negative"),
    ];
    for (value, step, shown, case) in cases {
        assert_eq!(format(value, step), shown, "{case}");
    }
}

#[test]
fn steps_stay_within_the_limits_and_round_to_the_step() {
    let limits = (0.0, 1.0);
    assert_eq!(stepped(0.2, 0.1, limits), 0.3, "rounded");
    assert_eq!(stepped(0.95, 0.1, limits), 1.0, "the top");
    assert_eq!(stepped(0.05, -0.1, limits), 0.0, "the bottom");
    assert_eq!(stepped(0.75, -0.1, limits), 0.7, "rounded down too");
    assert_eq!(stepped(14.0, -1.0, (1.0, 500.0)), 13.0, "down one");
    assert_eq!(stepped(5.0, 1.0, (10.0, 1.0)), 1.0, "limits swapped");
}

#[test]
fn rounding_never_carries_a_value_past_a_limit() {
    // The limits have more decimals than the step, so rounding 0.04 to 0.0 or 0.96 to
    // 1.0 would leave them.
    let limits = (0.04, 0.96);
    assert_eq!(
        stepped(0.14, -0.1, limits),
        0.04,
        "a step down to the bottom"
    );
    assert_eq!(stepped(0.04, -0.1, limits), 0.04, "and past it");
    assert_eq!(stepped(0.9, 0.1, limits), 0.96, "a step up to the top");
    assert_eq!(
        parse("0.01", 0.1, limits),
        Some(0.04),
        "typed below the bottom"
    );
    assert_eq!(
        parse("0.99", 0.1, limits),
        Some(0.96),
        "typed above the top"
    );
    assert_eq!(parse("0.5", 0.1, limits), Some(0.5), "typed inside");
}

#[test]
fn no_step_or_typed_value_leaves_the_limits() {
    let steps = [1.0, 0.5, 0.1, 0.05, 0.01, 0.25, 3.0];
    let limits = [
        (0.04, 1.0),
        (0.04, 0.96),
        (1.0, 500.0),
        (-2.37, 2.37),
        (0.123, 0.124),
        (-10.5, -0.05),
    ];
    for step in steps {
        for limits in limits {
            steps_stay_within(step, limits);
            typed_values_stay_within(step, limits);
        }
    }
}

/// Steps up and down by `step` and by seven steps, past both limits, from the bottom.
fn steps_stay_within(step: f64, (min, max): (f64, f64)) {
    let mut value = min;
    let walk = [step, step, -step, step, -step, -step, -step];
    for by in walk.into_iter().cycle().take(80) {
        for by in [by * 7.0, by] {
            value = stepped(value, by, (min, max));
            assert!(
                (min..=max).contains(&value),
                "{value} past {min}..{max} stepping by {by}"
            );
        }
    }
}

/// Reads every hundredth from -12 to 12 as typed text.
fn typed_values_stay_within(step: f64, (min, max): (f64, f64)) {
    for hundredth in -1200_i32..=1200 {
        let text = format(f64::from(hundredth) / 100.0, 0.001);
        let read = parse(&text, step, (min, max));
        assert!(
            read.is_some_and(|read| (min..=max).contains(&read)),
            "{text} read as {read:?}, past {min}..{max}"
        );
    }
}

#[test]
fn decimals_come_from_the_step_up_to_ten() {
    let cases = [
        (1.0, 0, "a whole step"),
        (0.5, 1, "a half"),
        (0.05, 2, "a twentieth"),
        (0.25, 2, "a quarter"),
        (0.001, 3, "a thousandth"),
        (1e-10, 10, "ten decimals"),
        (1e-12, 10, "more than ten"),
        (0.1 + 0.2, 10, "a step with float noise"),
        (-0.05, 2, "a negative step"),
        (0.0, 0, "no step"),
        (1e20, 0, "a large step"),
        (f64::NAN, 0, "not a number"),
        (f64::INFINITY, 0, "infinite"),
    ];
    for (step, shown, case) in cases {
        assert_eq!(decimals(step), shown, "{case}");
    }
}

#[test]
fn values_round_half_to_even() {
    let cases = [
        (0.25, 1, "0.2", "a tie rounds down to even"),
        (0.75, 1, "0.8", "a tie rounds up to even"),
        (2.5, 0, "2", "a whole tie"),
        (3.5, 0, "4", "a whole tie up"),
        (0.35, 1, "0.3", "0.35 is a little below the tie"),
        (1.005, 2, "1.00", "1.005 is a little below the tie"),
        (0.45, 1, "0.5", "0.45 is a little above the tie"),
        (9.96, 1, "10.0", "a carry into the whole part"),
        (0.000_4, 3, "0.000", "too small to show"),
    ];
    for (value, decimals, shown, case) in cases {
        assert_eq!(fixed(value, decimals), shown, "{case}");
    }
}

#[test]
fn negatives_keep_their_sign() {
    let cases = [
        (-1.25, 1, "-1.2", "a negative tie"),
        (-0.001, 2, "-0.00", "one that rounds to zero"),
        (-0.0, 0, "-0", "negative zero"),
        (-0.0, 2, "-0.00", "negative zero with decimals"),
        (-12.5, 0, "-12", "a whole negative tie"),
    ];
    for (value, decimals, shown, case) in cases {
        assert_eq!(fixed(value, decimals), shown, "{case}");
    }
}

#[test]
fn values_too_large_for_the_fast_path_show_every_digit() {
    let cases = [
        (1e30, 0),
        (1e30, 2),
        (2e93, 1),
        (1e300, 0),
        (-1.797_693_134_862_315_7e308, 10),
        (123_456_789_012_345_680_000_000_000.0, 3),
    ];
    for (value, decimals) in cases {
        assert_eq!(
            fixed(value, decimals),
            format!("{value:.decimals$}"),
            "{value:e} with {decimals} decimals"
        );
    }
}

#[test]
fn values_that_are_not_numbers_show_as_rust_names_them() {
    assert_eq!(fixed(f64::NAN, 2), "NaN", "not a number");
    assert_eq!(fixed(f64::INFINITY, 2), "inf", "infinity");
    assert_eq!(fixed(f64::NEG_INFINITY, 0), "-inf", "negative infinity");
}

#[test]
fn every_value_shows_as_rust_formats_it() {
    for value in sample_values() {
        for decimals in 0..=MAX_DECIMALS {
            assert_eq!(
                fixed(value, decimals),
                format!("{value:.decimals$}"),
                "{value:e} ({:#x}) with {decimals} decimals",
                value.to_bits()
            );
        }
    }
}

#[test]
fn every_step_has_the_decimals_rust_writes() {
    for step in sample_values() {
        let written = format!("{step}");
        let expected = written
            .split_once('.')
            .map_or(0, |(_, decimals)| decimals.len())
            .min(MAX_DECIMALS);
        assert_eq!(decimals(step), expected, "{written}");
    }
}

#[test]
fn every_rounded_value_reads_back_as_its_text() {
    for value in sample_values() {
        for decimals in 0..=MAX_DECIMALS {
            let text = format!("{value:.decimals$}");
            let read: f64 = text.parse().unwrap_or(f64::NAN);
            let rounded = rounded_to(value, decimals);
            assert!(
                rounded.to_bits() == read.to_bits() || (rounded.is_nan() && read.is_nan()),
                "{text}: {rounded:e}, not {read:e}"
            );
        }
    }
}

#[test]
fn typed_text_reads_as_rust_parses_it() {
    let texts = [
        "0",
        "-0",
        "+7",
        "42",
        "3.25",
        "-1.5",
        ".5",
        "-.5",
        "5.",
        "1e3",
        "1E3",
        "2.5e-3",
        "-4e+2",
        "0.1",
        "0.30000000000000004",
        "9007199254740992",
        "1e22",
        "1e-22",
        "00012.5000",
        "123456.789012",
        "0e400",
        "90.50000000000001",
        "91.49999999999999",
        // Zeros past the 19th digit change nothing, so this still reads exactly.
        "43559672.9623337430000",
        "1e-27",
        "9.999999999999999999e27",
    ];
    let mut all: Vec<String> = texts.iter().map(|text| String::from(*text)).collect();
    all.extend(sample_texts());
    for text in all {
        let expected = text.parse::<f64>().ok().map(f64::to_bits);
        assert_eq!(read(&text).map(f64::to_bits), expected, "{text}");
    }
}

#[test]
fn digits_past_the_19th_still_decide_a_tie() {
    // 1 + 2^-53 lies halfway between 1 and the next f64, and its first 19 digits,
    // 1.000000000000000111, fall below it. The digits after them put the text above the tie,
    // so it reads as the next f64, as Rust reads it.
    let text = "1.000000000000000111022302462515654042363166809082031251";
    let expected = text.parse::<f64>().ok().map(f64::to_bits);
    assert_eq!(read(text).map(f64::to_bits), expected, "{text}");
    assert!(read(text).is_some_and(|value| value > 1.0), "above the tie");
}

#[test]
fn text_past_19_digits_or_far_out_reads_within_four_units_of_the_last_place() {
    let texts = [
        "3.14159265358979323846264338327950288",
        "123456789012345678901234567890",
        "0.000000000000000000000000000123456789",
        "1.7976931348623157e308",
        "1e-28",
        "2.2250738585072014e-308",
        "98765432109876543210e-30",
        "1e100",
    ];
    for text in texts {
        let expected: f64 = text.parse().unwrap_or(f64::NAN);
        let read = read(text).unwrap_or(f64::NAN);
        let apart = read.to_bits().abs_diff(expected.to_bits());
        assert!(
            apart <= 4,
            "{text} read as {read:e}, {apart} units from {expected:e}"
        );
    }
}

#[test]
fn text_that_is_not_a_number_is_none() {
    let texts = [
        "",
        "-",
        "+",
        ".",
        "-.",
        "e5",
        "1e",
        "1e+",
        "1.2.3",
        "1,5",
        "1 000",
        "1_000",
        "0x10",
        "--1",
        "+-1",
        "١٢",
        "inf",
        "-infinity",
        "NaN",
        "five",
        "1e5x",
    ];
    for text in texts {
        assert_eq!(read(text), None, "{text:?}");
        assert_eq!(
            parse(text, 1.0, (-10.0, 10.0)),
            None,
            "{text:?} as a field's text"
        );
    }
}

#[test]
fn a_fields_text_reads_rounded_to_the_step_whatever_the_locale() {
    let limits = (-100.0, 100.0);
    assert_eq!(parse("  2.5 ", 0.1, limits), Some(2.5), "spaces around it");
    assert_eq!(parse("2,5", 0.1, limits), None, "a decimal comma");
    assert_eq!(parse("-3.25", 0.25, limits), Some(-3.25), "negative");
    let zero = parse("-0.04", 0.1, limits).unwrap_or(f64::NAN);
    assert!(
        zero == 0.0 && zero.is_sign_negative(),
        "a negative rounding to zero keeps its sign, as -0.0 reads"
    );
    assert_eq!(
        parse("0.35", 0.1, limits),
        Some(0.3),
        "rounded as the f64 0.35 is"
    );
    assert_eq!(parse("1e1", 1.0, limits), Some(10.0), "an exponent");
}

#[test]
fn numbers_too_large_for_an_f64_are_none() {
    let limits = (f64::MIN, f64::MAX);
    assert_eq!(parse("1e400", 1.0, limits), None, "too large");
    assert_eq!(parse("-1e400", 1.0, limits), None, "too large and negative");
    assert_eq!(parse("1e99999999999", 1.0, limits), None, "a huge exponent");
    assert_eq!(parse("1e-400", 1.0, limits), Some(0.0), "too small is zero");
    // Past the exact range, read within a few units in the last place.
    assert!(
        parse("1e308", 1.0, limits).is_some_and(|value| (0.99e308..1.01e308).contains(&value)),
        "large but finite"
    );
}

/// Values a field could hold or a test could find edges in: whole and decimal values, ties,
/// values around 2^53 and 2^93 where the paths change, subnormals, and pseudo-random bit
/// patterns.
fn sample_values() -> Vec<f64> {
    let mut values = Vec::from([
        0.0,
        -0.0,
        1.0,
        0.1,
        0.05,
        0.25,
        0.125,
        0.375,
        2.5,
        1.005,
        9.995,
        123.456,
        1e-7,
        5e-324,
        2.225_073_858_507_201_4e-308,
        4_503_599_627_370_496.5,
        9_007_199_254_740_992.0,
        9_007_199_254_740_994.0,
        1e15,
        1e16,
        1e22,
        1e23,
        2e27,
        1e28,
        2e93,
        1e300,
        f64::MAX,
        f64::MIN,
        f64::NAN,
        f64::INFINITY,
    ]);
    let mut random = SplitMix64(0x0732);
    for _ in 0..2000 {
        values.push(f64::from_bits(random.next()));
    }
    for _ in 0..2000 {
        // A decimal a person types: up to twelve digits, with up to six of them after the point.
        let units = random.next() % 1_000_000_000_000;
        let places = random.below(7);
        #[expect(clippy::cast_precision_loss, reason = "below 10^12, exact")]
        let value = units as f64 / POWERS_OF_TEN[places];
        values.push(if random.next().is_multiple_of(2) {
            value
        } else {
            -value
        });
    }
    values
}

/// Text with up to 19 significant digits, the point anywhere among them, and an exponent within
/// ±7, which reads exactly. 16 to 19 digits is what a program writes for an `f64`.
fn sample_texts() -> Vec<String> {
    let mut random = SplitMix64(0x0076);
    (0..20_000)
        .map(|_| {
            let length = u32::try_from(random.below(19)).unwrap_or(0) + 1;
            let digits = random.next() % 10_u64.pow(length);
            let point = random.below(20);
            let mut text = format!("{digits}");
            if point < text.len() {
                text.insert(text.len() - point, '.');
            }
            if random.below(3) == 0 {
                let exponent = random.below(15);
                text = format!("{text}e{}", exponent.cast_signed() - 7);
            }
            if random.below(2) == 0 {
                text.insert(0, '-');
            }
            text
        })
        .collect()
}

/// A small, fixed pseudo-random sequence, so the samples are the same on every run.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number below `limit`, which is at most 64.
    fn below(&mut self, limit: u64) -> usize {
        usize::try_from(self.next() % limit).unwrap_or(0)
    }
}
