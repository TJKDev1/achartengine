//! Round decimal numbers for tick values, and their labels.

use alloc::format;
use alloc::string::String;

/// `mantissa × 10^exponent`, rounded once.
///
/// `3 × 0.1` is 0.30000000000000004, because 0.1 has no exact `f64`. So a negative exponent
/// divides by the exact power `10^-exponent` instead: `3 / 10` is the `f64` nearest 0.3.
pub(super) fn decimal(mantissa: f64, exponent: i32) -> f64 {
    let power = power_of_ten(exponent.unsigned_abs());
    if exponent.is_negative() {
        mantissa / power
    } else {
        mantissa * power
    }
}

/// The exponent of `x`'s leading digit: `floor(log10(x))`. `x` must be a positive normal
/// `f64` (at least `f64::MIN_POSITIVE`): below that, the power of ten to compare with underflows.
pub(super) fn exponent(x: f64) -> i32 {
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
/// mantissa and exponent. `min_step` must be a positive normal `f64`.
pub(super) fn round_step(min_step: f64) -> (f64, i32) {
    let exponent = exponent(min_step);
    for mantissa in [1.0, 2.0, 5.0] {
        if decimal(mantissa, exponent) >= min_step {
            return (mantissa, exponent);
        }
    }
    (1.0, exponent.saturating_add(1))
}

/// Label for a tick at `value` on an axis whose steps are multiples of 10^`exponent`.
///
/// It shows as many decimals as the step needs, so an axis in steps of 0.5 reads "1.0", "1.5",
/// "2.0". Values that would need more than nine decimals or sixteen digits are shown as `1e-12`.
pub(super) fn label(value: f64, exponent: i32) -> String {
    // Adding zero turns -0.0 into 0.0, so an axis never shows "-0".
    let value = value + 0.0;
    let decimals = usize::try_from(exponent.saturating_neg()).unwrap_or(0);
    if decimals > 9 || value.abs() >= 1e15 {
        format!("{value:e}")
    } else {
        format!("{value:.decimals$}")
    }
}

// The powers of ten an f64 holds exactly. `libm::pow` may round larger ones.
const EXACT_POWERS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

fn power_of_ten(exponent: u32) -> f64 {
    usize::try_from(exponent)
        .ok()
        .and_then(|index| EXACT_POWERS.get(index))
        .copied()
        .unwrap_or_else(|| libm::pow(10.0, f64::from(exponent)))
}

#[cfg(test)]
mod tests {
    use super::{decimal, exponent, label, round_step};

    #[test]
    fn decimals_round_once() {
        assert_eq!(decimal(3.0, -1).to_bits(), 0.3_f64.to_bits(), "3 × 10^-1");
        assert_eq!(decimal(7.0, -3).to_bits(), 0.007_f64.to_bits(), "7 × 10^-3");
        assert_eq!(
            decimal(25.0, 2).to_bits(),
            2500.0_f64.to_bits(),
            "25 × 10^2"
        );
        assert_eq!(
            decimal(1.0, 30).to_bits(),
            1e30_f64.to_bits(),
            "past the exact powers"
        );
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
        ];
        for (x, expected) in cases {
            assert_eq!(exponent(x), expected, "exponent of {x:e}");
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
            (2e20, 20, "2e20"),
        ];
        for (value, exponent, expected) in cases {
            assert_eq!(label(value, exponent), expected, "label of {value:e}");
        }
    }
}
