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

/// `value` moved by `by`, a step up or a step down, rounded to the step's decimals and kept
/// within the limits. It is kept within them after rounding, since rounding can carry a value
/// past a limit that has more decimals than the step.
pub(crate) fn stepped(value: f64, by: f64, (min, max): (f64, f64)) -> f64 {
    within(rounded(value + by, by), min, max)
}

/// The number `text` holds, rounded to the step's decimals and then kept within the limits,
/// or `None` if it holds no finite number.
pub(crate) fn parse(text: &str, step: f64, (min, max): (f64, f64)) -> Option<f64> {
    let value = text
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())?;
    Some(within(rounded(value, step), min, max))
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
}
