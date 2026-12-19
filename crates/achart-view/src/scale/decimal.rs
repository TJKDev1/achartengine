//! Round decimal numbers for tick values, and the round-number ticks the linear and log scales
//! share.

use alloc::vec::Vec;

use super::{Tick, count_as_f64};
use crate::decimal::scale_pow10;
use crate::format::{Locale, NumberFormat, TickLabels, tick_decimals};

/// Ticks at multiples of the smallest round step that splits `min..=max` into at most `target`
/// parts. `min` and `max` must be finite. There are never more than `target + 1`, because
/// `target` parts have `target + 1` ends. Their labels are written in `locale` as `format` says.
pub(super) fn round_ticks(
    min: f64,
    max: f64,
    target: usize,
    locale: &Locale,
    format: &NumberFormat,
) -> Vec<Tick<f64>> {
    let Some((values, exponent)) = round_tick_values(min, max, target) else {
        return Vec::new();
    };
    let labels = TickLabels::new(locale, format, largest_magnitude(&values), exponent);
    let mut ticks = Vec::with_capacity(values.len());
    for value in values {
        ticks.push(Tick {
            value,
            label: labels.label(value),
        });
    }
    ticks
}

/// The decimals of the labels [`round_ticks`] gives, or 0 if it gives none: see
/// [`LinearScale::tick_decimals`](super::LinearScale::tick_decimals).
pub(super) fn round_tick_decimals(min: f64, max: f64, target: usize, format: &NumberFormat) -> u8 {
    round_tick_values(min, max, target).map_or(0, |(values, exponent)| {
        tick_decimals(format, largest_magnitude(&values), exponent)
    })
}

/// The values of [`round_ticks`] and the exponent of their step, or `None` if there is no
/// round step to show.
fn round_tick_values(min: f64, max: f64, target: usize) -> Option<(Vec<f64>, i32)> {
    let min_step = (max - min) / count_as_f64(target);
    // Zero ticks were asked for, the domain is empty, or it is so narrow that the step
    // underflows. None of those has a round step to show.
    if !min_step.is_normal() {
        return None;
    }
    let (mantissa, exponent) = round_step(min_step);
    let mut multiple = libm::ceil(min / decimal(mantissa, exponent));
    let mut values: Vec<f64> = Vec::new();
    for _ in 0..=target {
        // Rounding the multiple once keeps 0.3 as 0.3 (see `decimal`). Adding zero turns -0.0
        // into 0.0, so a tick at zero has one value whichever side it was reached from.
        let value = decimal(multiple * mantissa, exponent) + 0.0;
        // A domain far from zero, such as 1e17..1e17 + 10, can have steps finer than an f64
        // resolves there. Then the values stop increasing, and there is nothing more to show.
        let stalled = values.last().is_some_and(|&last| value <= last);
        if value > max || stalled {
            break;
        }
        values.push(value);
        multiple += 1.0;
    }
    Some((values, exponent))
}

/// The largest magnitude among `values`, or 0 if there are none.
fn largest_magnitude(values: &[f64]) -> f64 {
    let mut largest = 0.0_f64;
    for &value in values {
        largest = largest.max(value.abs());
    }
    largest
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
        // No power of ten past 10^22 is exact, so multiplying by one would round twice. Exact
        // scaling rounds the product once without pulling `dec2flt` into the lite `.wasm` (#527).
        return scale_pow10(mantissa, exponent);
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
pub(crate) fn leading_exponent(x: f64) -> i32 {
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

#[cfg(test)]
mod tests {
    use super::{decimal, leading_exponent, round_step, round_ticks};
    use crate::format::NumberFormat;
    use crate::format::testing::iso;
    use alloc::string::String;
    use alloc::vec::Vec;

    fn tick_labels(min: f64, max: f64, target: usize) -> String {
        let labels: Vec<String> = round_ticks(min, max, target, &iso(), &NumberFormat::default())
            .into_iter()
            .map(|tick| tick.label)
            .collect();
        labels.join(" ")
    }

    fn tick_values(min: f64, max: f64, target: usize) -> Vec<f64> {
        round_ticks(min, max, target, &iso(), &NumberFormat::default())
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
            let count = round_ticks(-17.3, 1234.5, target, &iso(), &NumberFormat::default()).len();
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
        assert_eq!(
            round_ticks(0.0, 1.0, 0, &iso(), &NumberFormat::default()),
            [],
            "target 0"
        );
        assert_eq!(
            round_ticks(1.0, 1.0, 5, &iso(), &NumberFormat::default()),
            [],
            "empty domain"
        );
        assert_eq!(
            round_ticks(0.0, 1e-310, 5, &iso(), &NumberFormat::default()),
            [],
            "step underflows"
        );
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
}
