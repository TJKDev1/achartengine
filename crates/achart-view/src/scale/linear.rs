//! The linear scale.

use alloc::vec::Vec;

use super::decimal::{round_tick_decimals, round_ticks};
use super::{ScaleError, Span, Tick, check_domain};
use crate::format::{Locale, NumberFormat};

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
    /// ascending order. There are never more than `target + 1`, because `target` parts have
    /// `target + 1` ends.
    ///
    /// Labels are written in `locale` as `format` says, with as many decimals as the step
    /// needs or the precision gives, whichever is more.
    #[must_use]
    pub fn ticks(&self, target: usize, locale: &Locale, format: &NumberFormat) -> Vec<Tick<f64>> {
        round_ticks(self.domain.min(), self.domain.max(), target, locale, format)
    }

    /// The decimals of the labels [`ticks`](Self::ticks) gives for the same `target` and
    /// `format`: 2 for an axis in steps of 0.25. A value read out next to the axis should show
    /// at least as many, with [`NumberFormat::min_decimals`].
    ///
    /// It is 0 when there are no ticks, and for labels in compact notation or written as
    /// `1e-12`, whose decimals aren't the value's.
    #[must_use]
    pub fn tick_decimals(&self, target: usize, format: &NumberFormat) -> u8 {
        round_tick_decimals(self.domain.min(), self.domain.max(), target, format)
    }
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests {
    use super::LinearScale;
    use crate::format::{Locale, Notation, NumberFormat};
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
    fn compact_ticks_keep_one_suffix_across_a_million() {
        let compact = NumberFormat {
            notation: Notation::Compact,
            ..NumberFormat::default()
        };
        let cases = [
            (
                999_000.0,
                1_001_000.0,
                "999.0K 999.5K 1,000.0K 1,000.5K 1,001.0K",
            ),
            (0.0, 2_500_000.0, "0.0M 0.5M 1.0M 1.5M 2.0M 2.5M"),
            (
                1000.0,
                1001.0,
                "1,000.0 1,000.2 1,000.4 1,000.6 1,000.8 1,001.0",
            ),
        ];
        for (start, end, expected) in cases {
            let scale = LinearScale::new(Span::new(start, end), Span::new(0.0, 100.0)).unwrap();
            let labels: Vec<String> = scale
                .ticks(5, &Locale::default(), &compact)
                .into_iter()
                .map(|tick| tick.label)
                .collect();
            assert_eq!(labels.join(" "), expected, "{start}..{end}");
        }
    }

    #[test]
    fn tick_decimals_are_the_labels_decimals() {
        let standard = NumberFormat::default();
        let compact = NumberFormat {
            notation: Notation::Compact,
            ..NumberFormat::default()
        };
        let two = NumberFormat {
            precision: achart_core::Precision::Decimals(2),
            ..NumberFormat::default()
        };
        // (domain, target, format, decimals, labels)
        let cases = [
            ((0.0, 10.0), 5, &standard, 0, "0 2 4 6 8 10"),
            (
                (100.0, 101.0),
                5,
                &standard,
                1,
                "100.0 100.2 100.4 100.6 100.8 101.0",
            ),
            ((0.0, 0.1), 5, &standard, 2, "0.00 0.02 0.04 0.06 0.08 0.10"),
            ((0.0, 1.0), 2, &two, 2, "0.00 0.50 1.00"),
            (
                (0.0, 2_500_000.0),
                5,
                &compact,
                0,
                "0.0M 0.5M 1.0M 1.5M 2.0M 2.5M",
            ),
            ((0.0, 4e-12), 2, &standard, 0, "0 2e-12 4e-12"),
            ((0.0, 1.0), 0, &standard, 0, ""),
        ];
        for ((start, end), target, format, decimals, labels) in cases {
            let scale = LinearScale::new(Span::new(start, end), Span::new(0.0, 100.0)).unwrap();
            let written: Vec<String> = scale
                .ticks(target, &Locale::default(), format)
                .into_iter()
                .map(|tick| tick.label)
                .collect();
            assert_eq!(written.join(" "), labels, "{start}..{end} labels");
            assert_eq!(
                scale.tick_decimals(target, format),
                decimals,
                "{start}..{end} decimals"
            );
        }
    }

    #[test]
    fn ticks_are_ascending_for_a_reversed_domain() {
        let scale = LinearScale::new(Span::new(10.0, 0.0), Span::new(0.0, 100.0)).unwrap();
        let values: Vec<f64> = scale
            .ticks(2, &Locale::default(), &NumberFormat::default())
            .iter()
            .map(|tick| tick.value)
            .collect();
        assert_eq!(values, [0.0, 5.0, 10.0], "ascending values");
    }
}
