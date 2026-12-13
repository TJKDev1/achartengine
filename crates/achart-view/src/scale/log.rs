//! The base-10 logarithmic scale.

use alloc::vec::Vec;

use super::decimal::{decimal, leading_exponent, round_ticks};
use super::{ScaleError, Span, Tick, check_domain};
use crate::format::{Locale, NumberFormat, TickLabels};

/// Maps positive numbers to pixels by their logarithm, so equal ratios get equal distances.
///
/// A price chart over years uses one: a move from 10 to 20 takes as much room as one from 100
/// to 200.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogScale {
    // Invariant: the domain is finite and positive with distinct ends, so `log_domain` is
    // finite with distinct ends too. The pixel span is finite.
    domain: Span,
    log_domain: Span,
    pixels: Span,
}

impl LogScale {
    /// Creates a scale that maps `domain.start` to `pixels.start` and `domain.end` to
    /// `pixels.end`.
    ///
    /// # Errors
    ///
    /// [`ScaleError::NotPositive`] if an end of the domain is zero or below, otherwise the
    /// errors of [`LinearScale::new`](super::LinearScale::new).
    pub fn new(domain: Span, pixels: Span) -> Result<Self, ScaleError> {
        check_domain(domain)?;
        pixels.check_finite()?;
        if domain.min() <= 0.0 {
            return Err(ScaleError::NotPositive);
        }
        let log_domain = Span::new(libm::log10(domain.start), libm::log10(domain.end));
        // Distinct subnormal ends can share a logarithm.
        check_domain(log_domain)?;
        Ok(Self {
            domain,
            log_domain,
            pixels,
        })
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

    /// The pixel position of `value`, or NaN if `value` is zero or below, since it has no
    /// logarithm. Code that draws skips NaN as it skips a missing value, so such a value draws
    /// nothing.
    #[must_use]
    pub fn pixel_of(&self, value: f64) -> f64 {
        // Checked here because log10(0) is -inf, which maps to an infinite pixel, and on an
        // empty pixel span every logarithm maps to its one pixel.
        if value > 0.0 {
            self.pixels
                .at_fraction(self.log_domain.fraction_of(libm::log10(value)))
        } else {
            f64::NAN
        }
    }

    /// The value at pixel position `pixel`, the inverse of [`pixel_of`](Self::pixel_of).
    #[must_use]
    pub fn value_at(&self, pixel: f64) -> f64 {
        libm::pow(
            10.0,
            self.log_domain.at_fraction(self.pixels.fraction_of(pixel)),
        )
    }

    /// About `target` ticks inside the domain, in ascending order, never more than `target`.
    ///
    /// It tries three sets in turn and returns the first with at most `target` ticks: 1, 2 and
    /// 5 × 10ⁿ; every power of ten; every k-th power of ten. A domain that covers less than a
    /// factor of ten, such as 20 to 80, gets [`LinearScale`](super::LinearScale) ticks
    /// instead, which may number `target + 1`. Labels are written in `locale` as `format`
    /// says, as on [`LinearScale::ticks`](super::LinearScale::ticks), except that in compact
    /// notation each power of ten takes its own suffix, since one suffix can't fit them all:
    /// `100K`, `1M`, `10M`.
    #[must_use]
    pub fn ticks(&self, target: usize, locale: &Locale, format: &NumberFormat) -> Vec<Tick<f64>> {
        if target == 0 {
            return Vec::new();
        }
        let (min, max) = (self.domain.min(), self.domain.max());
        if max < min * 10.0 {
            return round_ticks(min, max, target, locale, format);
        }
        let fine = self.decade_ticks(&[1.0, 2.0, 5.0], 1, locale, format);
        if fine.len() <= target {
            return fine;
        }
        let powers = self.decade_ticks(&[1.0], 1, locale, format);
        if powers.len() <= target {
            return powers;
        }
        // A domain spans at most about 630 powers of ten, so the count fits in an `i32` and
        // the fallback is only there for the lint.
        let every = i32::try_from(powers.len().div_ceil(target)).unwrap_or(i32::MAX);
        self.decade_ticks(&[1.0], every, locale, format)
    }

    /// Ticks at each `mantissa × 10ⁿ` inside the domain, for every n divisible by `every`.
    fn decade_ticks(
        &self,
        mantissas: &[f64],
        every: i32,
        locale: &Locale,
        format: &NumberFormat,
    ) -> Vec<Tick<f64>> {
        let (min, max) = (self.domain.min(), self.domain.max());
        let mut ticks = Vec::new();
        for exponent in leading_exponent(min)..=leading_exponent(max) {
            if exponent.rem_euclid(every) != 0 {
                continue;
            }
            for &mantissa in mantissas {
                let value = decimal(mantissa, exponent);
                if (min..=max).contains(&value) {
                    ticks.push(Tick {
                        value,
                        label: TickLabels::new(locale, format, value, exponent).label(value),
                    });
                }
            }
        }
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::LogScale;
    use crate::format::{Locale, NumberFormat};
    use crate::scale::{ScaleError, Span};
    use alloc::vec::Vec;

    fn tick_values(domain: Span, target: usize) -> Vec<f64> {
        let scale = LogScale::new(domain, Span::new(0.0, 100.0)).unwrap();
        scale
            .ticks(target, &Locale::default(), &NumberFormat::default())
            .iter()
            .map(|tick| tick.value)
            .collect()
    }

    #[test]
    fn equal_ratios_get_equal_distances() {
        let scale = LogScale::new(Span::new(1.0, 1000.0), Span::new(300.0, 0.0)).unwrap();
        let cases = [(1.0, 300.0), (10.0, 200.0), (100.0, 100.0), (1000.0, 0.0)];
        for (value, pixel) in cases {
            let found = scale.pixel_of(value);
            assert!((found - pixel).abs() < 1e-9, "pixel of {value} is {found}");
            let back = scale.value_at(pixel);
            assert!(
                (back - value).abs() < 1e-9 * value,
                "value at {pixel} is {back}"
            );
        }
        assert_eq!(scale.domain(), Span::new(1.0, 1000.0), "domain");
        assert_eq!(scale.pixels(), Span::new(300.0, 0.0), "pixels");
    }

    #[test]
    fn rejects_domains_without_a_logarithm() {
        let pixels = Span::new(0.0, 1.0);
        let cases = [
            (Span::new(0.0, 10.0), ScaleError::NotPositive),
            (Span::new(10.0, -1.0), ScaleError::NotPositive),
            (Span::new(5.0, 5.0), ScaleError::EmptyDomain),
            (Span::new(1.0, f64::INFINITY), ScaleError::NotFinite),
        ];
        for (domain, error) in cases {
            assert_eq!(
                LogScale::new(domain, pixels),
                Err(error),
                "domain {domain:?}"
            );
        }
    }

    #[test]
    fn ticks_thin_out_as_the_domain_grows() {
        let cases: [(Span, usize, &[f64]); 7] = [
            (
                Span::new(1.0, 100.0),
                10,
                &[1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0],
            ),
            (Span::new(1.0, 100.0), 6, &[1.0, 10.0, 100.0]),
            // Exactly a factor of ten still gets log ticks.
            (Span::new(1.0, 10.0), 5, &[1.0, 2.0, 5.0, 10.0]),
            (
                Span::new(0.003, 0.2),
                6,
                &[0.005, 0.01, 0.02, 0.05, 0.1, 0.2],
            ),
            (Span::new(1e12, 1.0), 5, &[1.0, 1e3, 1e6, 1e9, 1e12]),
            (
                Span::new(1.0, 1e12),
                13,
                &[
                    1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12,
                ],
            ),
            (Span::new(20.0, 80.0), 5, &[20.0, 40.0, 60.0, 80.0]),
        ];
        for (domain, target, values) in cases {
            assert_eq!(
                tick_values(domain, target),
                values,
                "{domain:?}, target {target}"
            );
        }
        assert_eq!(tick_values(Span::new(1.0, 100.0), 0), [], "target 0");
    }

    #[test]
    fn subnormal_domains_keep_every_decade() {
        let values = tick_values(Span::new(1e-320, 1e-300), 40);
        assert_eq!(values.first(), Some(&1e-320), "first tick");
        assert_eq!(values.len(), 21, "one tick per power of ten");
    }

    #[test]
    fn values_at_or_below_zero_have_no_pixel() {
        let pixel_spans = [Span::new(300.0, 0.0), Span::new(5.0, 5.0)];
        for pixels in pixel_spans {
            let scale = LogScale::new(Span::new(1.0, 10.0), pixels).unwrap();
            for value in [0.0, -0.0, -5.0, f64::NEG_INFINITY] {
                assert!(
                    scale.pixel_of(value).is_nan(),
                    "{value} on {pixels:?} maps to {}",
                    scale.pixel_of(value)
                );
            }
            assert!(
                scale.pixel_of(f64::MIN_POSITIVE).is_finite(),
                "the smallest normal positive value has a pixel on {pixels:?}"
            );
        }
        let empty = LogScale::new(Span::new(1.0, 10.0), Span::new(5.0, 5.0)).unwrap();
        assert_eq!(
            empty.pixel_of(1000.0).to_bits(),
            5.0_f64.to_bits(),
            "an empty pixel span maps a positive value to its one pixel"
        );
    }

    #[test]
    fn labels_show_the_decimals_each_value_needs() {
        let scale = LogScale::new(Span::new(0.01, 10.0), Span::new(0.0, 1.0)).unwrap();
        let labels: Vec<_> = scale
            .ticks(4, &Locale::default(), &NumberFormat::default())
            .into_iter()
            .map(|tick| tick.label)
            .collect();
        assert_eq!(labels, ["0.01", "0.1", "1", "10"], "labels");
    }
}
