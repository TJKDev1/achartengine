//! The linear scale, and the round-number ticks the other numeric scales fall back on.

use alloc::vec::Vec;

use super::decimal::{decimal, label, round_step};
use super::{ScaleError, Span, Tick, check_domain, count_as_f64};

/// Maps numbers to pixels in proportion, as on a price axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearScale {
    // Invariant: both spans are finite and the domain's ends differ, so mapping never divides
    // by zero.
    domain: Span,
    pixels: Span,
}

impl LinearScale {
    /// Creates a scale that maps `domain.start` to `pixels.start` and `domain.end` to
    /// `pixels.end`.
    ///
    /// # Errors
    ///
    /// [`ScaleError::NotFinite`] if an end is NaN or infinite, and [`ScaleError::EmptyDomain`]
    /// if the domain's ends are equal. Equal pixel ends are allowed, for a pane with no height.
    pub fn new(domain: Span, pixels: Span) -> Result<Self, ScaleError> {
        check_domain(domain)?;
        pixels.check_finite()?;
        Ok(Self { domain, pixels })
    }

    /// The values the scale maps.
    #[must_use]
    pub const fn domain(&self) -> Span {
        self.domain
    }

    /// The pixels the domain maps onto.
    #[must_use]
    pub const fn pixels(&self) -> Span {
        self.pixels
    }

    /// The pixel position of `value`. Values outside the domain map outside the pixel span.
    #[must_use]
    pub fn pixel_of(&self, value: f64) -> f64 {
        self.pixels.at_fraction(self.domain.fraction_of(value))
    }

    /// The value at pixel position `pixel`, the inverse of [`pixel_of`](Self::pixel_of).
    #[must_use]
    pub fn value_at(&self, pixel: f64) -> f64 {
        self.domain.at_fraction(self.pixels.fraction_of(pixel))
    }

    /// About `target` ticks at round values (1, 2 or 5 × 10ⁿ apart) inside the domain, in
    /// ascending order. There are never more than `target + 1`.
    #[must_use]
    pub fn ticks(&self, target: usize) -> Vec<Tick<f64>> {
        round_ticks(self.domain.min(), self.domain.max(), target)
    }
}

/// Ticks at multiples of the smallest round step that splits `min..=max` into at most `target`
/// parts. `min` and `max` must be finite.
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
        // Rounding the multiple once keeps 0.3 as 0.3 (see `decimal`).
        let value = decimal(multiple * mantissa, exponent);
        // A domain far from zero, such as 1e17..1e17 + 10, can have steps finer than an f64
        // resolves there. Then the values stop increasing, and there is nothing more to show.
        let increases = ticks.last().is_none_or(|last| value > last.value);
        if value > max || !increases {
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

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests {
    use super::{LinearScale, round_ticks};
    use crate::scale::{ScaleError, Span};
    use alloc::string::String;
    use alloc::vec::Vec;

    #[test]
    fn maps_both_ways() {
        let scale = LinearScale::new(Span::new(100.0, 200.0), Span::new(500.0, 0.0)).unwrap();
        let cases = [
            (100.0, 500.0),
            (200.0, 0.0),
            (150.0, 250.0),
            (300.0, -500.0),
        ];
        for (value, pixel) in cases {
            assert_eq!(scale.pixel_of(value), pixel, "pixel of {value}");
            assert_eq!(scale.value_at(pixel), value, "value at {pixel}");
        }
        assert_eq!(scale.domain(), Span::new(100.0, 200.0), "domain");
        assert_eq!(scale.pixels(), Span::new(500.0, 0.0), "pixels");
    }

    #[test]
    fn a_pane_with_no_height_maps_every_pixel_to_the_domain_start() {
        let scale = LinearScale::new(Span::new(1.0, 2.0), Span::new(40.0, 40.0)).unwrap();
        assert_eq!(
            scale.pixel_of(1.5),
            40.0,
            "every value lands on the one pixel"
        );
        assert_eq!(
            scale.value_at(40.0),
            1.0,
            "the one pixel is the domain start"
        );
    }

    #[test]
    fn rejects_bad_spans() {
        let unit = Span::new(0.0, 1.0);
        let cases = [
            (Span::new(3.0, 3.0), unit, ScaleError::EmptyDomain),
            (Span::new(0.0, f64::NAN), unit, ScaleError::NotFinite),
            (unit, Span::new(0.0, f64::INFINITY), ScaleError::NotFinite),
        ];
        for (domain, pixels, error) in cases {
            assert_eq!(
                LinearScale::new(domain, pixels),
                Err(error),
                "domain {domain:?}, pixels {pixels:?}"
            );
        }
    }

    #[test]
    fn ticks_fall_on_round_values() {
        let cases = [
            (0.0, 1.0, 5, "0.0 0.2 0.4 0.6 0.8 1.0"),
            (-3.7, 12.2, 4, "0 5 10"),
            (-3.7, 12.2, 3, "0 10"),
            (101.25, 102.0, 3, "101.5 102.0"),
            (-0.25, 0.0, 5, "-0.25 -0.20 -0.15 -0.10 -0.05 0.00"),
        ];
        for (min, max, target, labels) in cases {
            let found: Vec<String> = round_ticks(min, max, target)
                .into_iter()
                .map(|tick| tick.label)
                .collect();
            assert_eq!(found.join(" "), labels, "{min}..{max}, target {target}");
        }
    }

    #[test]
    fn tick_values_are_the_nearest_f64_to_their_label() {
        let values: Vec<f64> = round_ticks(0.0, 0.3, 3)
            .iter()
            .map(|tick| tick.value)
            .collect();
        // Adding 0.1 three times would give 0.30000000000000004 at the end.
        assert_eq!(values, [0.0, 0.1, 0.2, 0.3], "values");
    }

    #[test]
    fn ticks_never_exceed_target_plus_one() {
        for target in 1..40 {
            let count = round_ticks(-17.3, 1234.5, target).len();
            assert!(count <= target + 1, "{count} ticks for target {target}");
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
        let ticks = round_ticks(1e17, 1e17 + 16.0, 16);
        let values: Vec<f64> = ticks.iter().map(|tick| tick.value).collect();
        assert_eq!(values, [1e17], "one tick, then the values stop increasing");
    }

    #[test]
    fn ticks_are_ascending_for_a_reversed_domain() {
        let scale = LinearScale::new(Span::new(10.0, 0.0), Span::new(0.0, 100.0)).unwrap();
        let values: Vec<f64> = scale.ticks(2).iter().map(|tick| tick.value).collect();
        assert_eq!(values, [0.0, 5.0, 10.0], "ascending values");
    }
}
