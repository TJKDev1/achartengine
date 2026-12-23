//! Scales map data values to pixel positions and back, and choose the ticks an axis shows.
//!
//! Every scale maps a domain of values onto a [`Span`] of pixels, and inverts the mapping for
//! hit-testing. Its `ticks` method picks round values inside the domain, with a label for each.
//! Time ticks fall on round local times in a display zone, [`ZoneOffsets`](crate::ZoneOffsets),
//! and their labels show local time.

use alloc::string::String;
use core::fmt;

mod band;
mod decimal;
mod linear;
mod log;
mod session;
mod time;

pub use band::BandScale;
pub(crate) use decimal::leading_exponent;
pub use linear::LinearScale;
pub use log::LogScale;
pub use session::SessionScale;
pub use time::TimeScale;

/// An interval from `start` to `end`.
///
/// `start` may be the larger end. Pixel y grows downward, so a price axis usually maps its
/// lowest price to its bottom pixel, the larger number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    /// Where the interval starts.
    pub start: f64,
    /// Where the interval ends.
    pub end: f64,
}

impl Span {
    /// Creates a span from `start` to `end`.
    #[must_use]
    pub const fn new(start: f64, end: f64) -> Self {
        Self { start, end }
    }

    /// The smaller end.
    #[must_use]
    pub const fn min(self) -> f64 {
        self.start.min(self.end)
    }

    /// The larger end.
    #[must_use]
    pub const fn max(self) -> f64 {
        self.start.max(self.end)
    }

    /// This span from a lower to a higher value, widened by 1% of their absolute value each way (or
    /// by 1 around zero) if they are equal, because a scale needs a range with some width.
    #[must_use]
    pub fn widened(self) -> Self {
        if self.start < self.end {
            return self;
        }
        let margin = if self.start == 0.0 {
            1.0
        } else {
            self.start.abs() / 100.0
        };
        Self::new(self.start - margin, self.end + margin)
    }

    /// The point a `fraction` of the way from `start` to `end`. An empty span gives `start`
    /// for any fraction, even an infinite one, which would otherwise make NaN.
    fn at_fraction(self, fraction: f64) -> f64 {
        let length = self.end - self.start;
        if length == 0.0 {
            self.start
        } else {
            self.start + fraction * length
        }
    }

    /// How far `x` is from `start` towards `end`: 0 at `start` and 1 at `end`. An empty span
    /// gives 0, so a pane collapsed to zero pixels maps every pixel to the domain's start.
    fn fraction_of(self, x: f64) -> f64 {
        let length = self.end - self.start;
        if length == 0.0 {
            0.0
        } else {
            (x - self.start) / length
        }
    }

    /// Fails if an end is NaN or infinite, or the distance between the ends overflows.
    fn check_finite(self) -> Result<(), ScaleError> {
        if (self.end - self.start).is_finite() {
            Ok(())
        } else {
            Err(ScaleError::NotFinite)
        }
    }
}

/// A value an axis marks, with its label.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick<T> {
    /// Where the tick goes, in the scale's domain.
    pub value: T,
    /// The text to show next to it.
    pub label: String,
}

/// Why a scale couldn't be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleError {
    /// An end of the domain or the pixel span is NaN or infinite, or the distance between the
    /// ends overflows.
    NotFinite,
    /// The domain starts and ends at the same value, so it has no width to map from.
    EmptyDomain,
    /// A log scale's domain reaches zero or below, where there is no logarithm.
    NotPositive,
    /// A band scale's padding is outside `0.0..1.0`.
    PaddingOutOfRange,
}

impl fmt::Display for ScaleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => write!(f, "the scale's ends must be finite numbers"),
            Self::EmptyDomain => write!(f, "the domain starts and ends at the same value"),
            Self::NotPositive => write!(f, "a log scale's domain must be above zero"),
            Self::PaddingOutOfRange => write!(f, "band padding must be at least 0 and below 1"),
        }
    }
}

impl core::error::Error for ScaleError {}

/// Checks a domain the way every numeric scale needs it: finite, with distinct ends.
fn check_domain(domain: Span) -> Result<(), ScaleError> {
    domain.check_finite()?;
    // Finite ends are equal exactly when the distance between them is zero.
    if domain.end - domain.start == 0.0 {
        return Err(ScaleError::EmptyDomain);
    }
    Ok(())
}

#[expect(
    clippy::cast_precision_loss,
    reason = "counts of ticks and bands are far below 2^52, where f64 stops being exact"
)]
const fn count_as_f64(count: usize) -> f64 {
    count as f64
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests {
    use super::{ScaleError, Span, check_domain};
    use alloc::string::ToString;

    #[test]
    fn span_fractions() {
        let pixels = Span::new(100.0, 0.0);
        assert_eq!(
            [pixels.at_fraction(0.25), pixels.fraction_of(75.0)],
            [75.0, 0.25],
            "a span that runs downward"
        );
        assert_eq!(
            Span::new(5.0, 5.0).fraction_of(7.0).to_bits(),
            0.0_f64.to_bits(),
            "an empty span gives 0"
        );
        assert_eq!(
            Span::new(5.0, 5.0).at_fraction(f64::NEG_INFINITY),
            5.0,
            "an empty span is one point"
        );
        assert_eq!([pixels.min(), pixels.max()], [0.0, 100.0], "min and max");
    }

    #[test]
    fn errors_explain_themselves() {
        let cases = [
            (
                ScaleError::NotFinite,
                "the scale's ends must be finite numbers",
            ),
            (
                ScaleError::EmptyDomain,
                "the domain starts and ends at the same value",
            ),
            (
                ScaleError::NotPositive,
                "a log scale's domain must be above zero",
            ),
            (
                ScaleError::PaddingOutOfRange,
                "band padding must be at least 0 and below 1",
            ),
        ];
        for (error, message) in cases {
            assert_eq!(error.to_string(), message, "message for {error:?}");
        }
    }

    #[test]
    fn domains_are_checked() {
        let cases = [
            (Span::new(0.0, 1.0), Ok(())),
            (Span::new(1.0, -1.0), Ok(())),
            (Span::new(2.0, 2.0), Err(ScaleError::EmptyDomain)),
            (Span::new(f64::NAN, 1.0), Err(ScaleError::NotFinite)),
            (Span::new(0.0, f64::INFINITY), Err(ScaleError::NotFinite)),
            (Span::new(-f64::MAX, f64::MAX), Err(ScaleError::NotFinite)),
        ];
        for (domain, expected) in cases {
            assert_eq!(check_domain(domain), expected, "domain {domain:?}");
        }
    }
}
