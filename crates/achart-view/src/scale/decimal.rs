//! Round decimal numbers for tick values, their labels, and the round-number ticks the linear
//! and log scales share.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{Tick, count_as_f64};

/// Ticks at multiples of the smallest round step that splits `min..=max` into at most `target`
/// parts. `min` and `max` must be finite. There are never more than `target + 1`, because
/// `target` parts have `target + 1` ends.
pub(super) fn round_ticks(min: f64, max: f64, target: usize) -> Vec<Tick<f64>> {
    let min_step = (max - min) / count_as_f64(target);
    // Zero ticks were asked for, the domain is empty, or it is so narrow that the step
    // underflows. None of those has a round step to show.
    if !min_step.is_normal() {
        return Vec::new();
    }
    let (mantissa, exponent) = round_step(min_step);
    let mut multiple = libm::ceil(min / decimal(mantissa, exponent));
    let mut ticks: Vec<Tick<f64>> = Vec::new();
    for _ in 0..=target {
        // Rounding the multiple once keeps 0.3 as 0.3 (see `decimal`). Adding zero turns -0.0
        // into 0.0, so a tick at zero has one value whichever side it was reached from.
        let value = decimal(multiple * mantissa, exponent) + 0.0;
        // A domain far from zero, such as 1e17..1e17 + 10, can have steps finer than an f64
        // resolves there. Then the values stop increasing, and there is nothing more to show.
        let stalled = ticks.last().is_some_and(|last| value <= last.value);
        if value > max || stalled {
            break;
        }
        ticks.push(Tick {
            value,
            label: label(value, exponent),
        });
        multiple += 1.0;
    }
    ticks
}

/// `mantissa × 10^exponent`, rounded once.
///
/// `3 × 0.1` is 0.30000000000000004, because 0.1 has no exact `f64`. So a negative exponent
/// divides by the exact power `10^-exponent` instead: `3 / 10` is the `f64` nearest 0.3.
pub(super) fn decimal(mantissa: f64, exponent: i32) -> f64 {
    let exact_power = usize::try_from(exponent.unsigned_abs())
        .ok()
        .and_then(|index| EXACT_POWERS.get(index));
    let Some(&power) = exact_power else {
        // No power of ten past 10^22 is exact, so multiplying by one would round twice. The
        // parser reads the decimal and rounds it once.
        return format!("{mantissa}e{exponent}").parse().unwrap_or(f64::NAN);
    };
    if exponent.is_negative() {
        mantissa / power
    } else {
        mantissa * power
    }
}

// The powers of ten an f64 holds exactly.
const EXACT_POWERS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// The exponent of `x`'s leading digit: `floor(log10(x))`. `x` must be positive and finite.
pub(super) fn leading_exponent(x: f64) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "log10 of a positive finite f64 lies within -324..309"
    )]
    let estimate = libm::floor(libm::log10(x)) as i32;
    // log10 can land a hair off an exact power of ten, so check the estimate against x.
    if decimal(1.0, estimate.saturating_add(1)) <= x {
        estimate.saturating_add(1)
    } else if decimal(1.0, estimate) > x {
        estimate.saturating_sub(1)
    } else {
        estimate
    }
}

/// The smallest step of the form 1, 2 or 5 × 10ⁿ that is at least `min_step`, as its
/// mantissa and exponent. `min_step` must be positive and finite.
fn round_step(min_step: f64) -> (f64, i32) {
    let exponent = leading_exponent(min_step);
    for mantissa in [1.0, 2.0, 5.0] {
        if decimal(mantissa, exponent) >= min_step {
            return (mantissa, exponent);
        }
    }
    (1.0, exponent.saturating_add(1))
}

// Labels with more decimals than this, or values at least this large, switch to `1e-12` form.
const MAX_DECIMALS: usize = 9;
const SCIENTIFIC_FROM: f64 = 1e15;

/// Label for a tick at `value` on an axis whose steps are multiples of 10^`exponent`.
///
/// It shows as many decimals as the step needs, so an axis in steps of 0.5 reads "1.0", "1.5",
/// "2.0". Values that would need more than nine decimals or sixteen digits are shown as `1e-12`.
pub(super) fn label(value: f64, exponent: i32) -> String {
    // Adding zero turns -0.0 into 0.0, so an axis never shows "-0".
    let value = value + 0.0;
    let decimals = usize::try_from(exponent.saturating_neg()).unwrap_or(0);
    if decimals <= MAX_DECIMALS && value.abs() < SCIENTIFIC_FROM {
        format!("{value:.decimals$}")
    } else if value == 0.0 {
        String::from("0")
    } else {
        format!("{value:e}")
    }
}

#[cfg(test)]
mod tests {
    use super::{decimal, label, leading_exponent, round_step, round_ticks};
    use alloc::string::String;
    use alloc::vec::Vec;

    fn tick_labels(min: f64, max: f64, target: usize) -> String {
        let labels: Vec<String> = round_ticks(min, max, target)
            .into_iter()
            .map(|tick| tick.label)
            .collect();
        labels.join(" ")
    }

    fn tick_values(min: f64, max: f64, target: usize) -> Vec<f64> {
        round_ticks(min, max, target)
            .iter()
            .map(|tick| tick.value)
            .collect()
    }

    #[test]
    fn ticks_fall_on_round_values() {
        let cases = [
            (0.0, 1.0, 5, "0.0 0.2 0.4 0.6 0.8 1.0"),
            (-3.7, 12.2, 4, "0 5 10"),
            (-3.7, 12.2, 3, "0 10"),
            (101.25, 102.0, 3, "101.5 102.0"),
            (-0.25, 0.0, 5, "-0.25 -0.20 -0.15 -0.10 -0.05 0.00"),
            (0.0, 3e-30, 3, "0 1e-30 2e-30 3e-30"),
        ];
        for (min, max, target, labels) in cases {
            assert_eq!(
                tick_labels(min, max, target),
                labels,
                "{min}..{max}, target {target}"
            );
        }
    }

    #[test]
    fn tick_values_are_the_nearest_f64_to_their_label() {
        // Adding 0.1 three times would give 0.30000000000000004 at the end.
        assert_eq!(tick_values(0.0, 0.3, 3), [0.0, 0.1, 0.2, 0.3], "tenths");
        // Past 10^22, no power of ten is exact to divide by.
        assert_eq!(
            tick_values(0.0, 3e-30, 3),
            [0.0, 1e-30, 2e-30, 3e-30],
            "tiny steps"
        );
    }

    #[test]
    fn a_tick_at_zero_is_positive_zero() {
        let values = tick_values(-3.7, 12.2, 4);
        assert_eq!(
            values.first().map(|value| value.to_bits()),
            Some(0.0_f64.to_bits()),
            "not -0.0"
        );
    }

    #[test]
    fn ticks_never_exceed_target_plus_one() {
        for target in 1..40 {
            let count = round_ticks(-17.3, 1234.5, target).len();
            assert!(count <= target + 1, "{count} ticks for target {target}");
            // Rounding the step up to 1, 2 or 5 × 10ⁿ can at most multiply it by 2.5, which
            // leaves at least a third of the target.
            assert!(
                count * 3 >= target,
                "{count} ticks is too few for target {target}"
            );
        }
    }

    #[test]
    fn no_ticks_without_a_target_or_a_width() {
        assert_eq!(round_ticks(0.0, 1.0, 0), [], "target 0");
        assert_eq!(round_ticks(1.0, 1.0, 5), [], "empty domain");
        assert_eq!(round_ticks(0.0, 1e-310, 5), [], "step underflows");
    }

    #[test]
    fn precision_loss_far_from_zero_stops_the_ticks() {
        // f64s near 1e17 are 16 apart, so 1e17 + 16 is the next one, and steps of 1 between
        // them all round back to 1e17.
        assert_eq!(
            tick_values(1e17, 1e17 + 16.0, 16),
            [1e17],
            "one tick, then the values stop increasing"
        );
    }

    #[test]
    fn decimals_round_once() {
        let cases = [
            (3.0, -1, 0.3_f64),
            (7.0, -3, 0.007),
            (25.0, 2, 2500.0),
            (1.0, 30, 1e30),
            (3.0, -30, 3e-30),
            (1.0, -320, 1e-320),
        ];
        for (mantissa, exponent, expected) in cases {
            assert_eq!(
                decimal(mantissa, exponent).to_bits(),
                expected.to_bits(),
                "{mantissa} × 10^{exponent}"
            );
        }
    }

    #[test]
    fn exponents() {
        let cases = [
            (1.0, 0),
            (9.99, 0),
            (10.0, 1),
            (1000.0, 3),
            (999.999, 2),
            (0.001, -3),
            (0.0011, -3),
            (0.000_999, -4),
            (1e300, 300),
            (2.3e-308, -308),
            (1e-320, -320),
            (2e-320, -320),
        ];
        for (x, expected) in cases {
            assert_eq!(leading_exponent(x), expected, "exponent of {x:e}");
        }
    }

    #[test]
    fn round_steps() {
        let cases = [
            (1.0, (1.0, 0)),
            (1.1, (2.0, 0)),
            (2.0, (2.0, 0)),
            (2.1, (5.0, 0)),
            (5.1, (1.0, 1)),
            (0.03, (5.0, -2)),
            (120.0, (2.0, 2)),
        ];
        for (min_step, expected) in cases {
            assert_eq!(round_step(min_step), expected, "step for {min_step}");
        }
    }

    #[test]
    fn labels() {
        let cases = [
            (1.5, -1, "1.5"),
            (2.0, -1, "2.0"),
            (-0.0, 0, "0"),
            (2500.0, 2, "2500"),
            (0.000_001_5, -7, "0.0000015"),
            (1e-9, -9, "0.000000001"),
            (1e-12, -12, "1e-12"),
            (0.0, -12, "0"),
            (999_999_999_999_999.0, 0, "999999999999999"),
            (1e15, 15, "1e15"),
            (2e20, 20, "2e20"),
        ];
        for (value, exponent, expected) in cases {
            assert_eq!(label(value, exponent), expected, "label of {value:e}");
        }
    }
}
