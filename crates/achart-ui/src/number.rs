//! A number field's text: shown with as many decimals as its step, and read back.

use alloc::format;
use alloc::string::String;

/// The most decimals a number field shows.
const MAX_DECIMALS: usize = 10;

/// `value` with as many decimals as `step` has: `14` for a step of 1, `0.25` for a step of
/// 0.05.
pub(crate) fn format(value: f64, step: f64) -> String {
    format!("{value:.*}", decimals(step))
}

/// `value` moved by `by`, a step up or a step down, kept within the limits and rounded to the
/// step's decimals.
pub(crate) fn stepped(value: f64, by: f64, (min, max): (f64, f64)) -> f64 {
    rounded(within(value + by, min, max), by)
}

/// The number `text` holds, kept within the limits and rounded to the step's decimals, or
/// `None` if it holds no finite number.
pub(crate) fn parse(text: &str, step: f64, (min, max): (f64, f64)) -> Option<f64> {
    let value = text
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())?;
    Some(rounded(within(value, min, max), step))
}

/// `value` kept from `min` to `max`. Unlike `f64::clamp` it doesn't panic when the limits are
/// the wrong way round; `max` then wins.
fn within(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

/// `value` rounded to the step's decimals, so steps of 0.1 give 0.3 rather than
/// 0.30000000000000004. Formatting and parsing round the same on every machine.
fn rounded(value: f64, step: f64) -> f64 {
    format(value, step).parse().unwrap_or(value)
}

/// How many decimals `step` has as Rust writes it, at most [`MAX_DECIMALS`].
fn decimals(step: f64) -> usize {
    let written = format!("{step}");
    written
        .split_once('.')
        .map_or(0, |(_, decimals)| decimals.len())
        .min(MAX_DECIMALS)
}

#[cfg(test)]
mod tests {
    #![expect(clippy::float_cmp, reason = "the values are rounded to exact decimals")]

    use super::{format, parse, stepped};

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
    fn typed_text_reads_as_a_number_within_the_limits() {
        let limits = (1.0, 500.0);
        let cases = [
            (" 21 ", Some(21.0), "spaces around it"),
            ("21.6", Some(22.0), "rounded to the step"),
            ("9000", Some(500.0), "above the top"),
            ("-4", Some(1.0), "below the bottom"),
            ("abc", None, "not a number"),
            ("", None, "empty"),
            ("inf", None, "infinite"),
            ("NaN", None, "not a number either"),
        ];
        for (text, value, case) in cases {
            assert_eq!(parse(text, 1.0, limits), value, "{case}");
        }
    }
}
