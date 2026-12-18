//! Snapping logical-pixel positions to the device pixel grid (ADR 0068).
//!
//! An edge that falls between two device pixels blurs across both, so a 1-pixel line comes out
//! soft and candle sides look uneven. Moving axis-aligned edges onto whole device pixels keeps
//! them sharp, matching `achart-frontend-canvas` on every host.

/// A positive normal scale factor, falling back to `1.0` for non-positive, subnormal or
/// non-finite values so scaling never divides by zero or produces `NaN`.
pub(crate) const fn sanitize_scale(scale_factor: f64) -> f64 {
    if scale_factor.is_normal() && scale_factor.is_sign_positive() {
        scale_factor
    } else {
        1.0
    }
}

/// The device pixel grid of a surface: `scale` device pixels per logical pixel, normal and
/// positive.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grid {
    pub(crate) scale: f64,
}

impl Grid {
    /// A grid with `scale_factor` device pixels per logical pixel, falling back to `1.0` when
    /// `scale_factor` isn't a normal positive number.
    pub(crate) const fn new(scale_factor: f64) -> Self {
        Self {
            scale: sanitize_scale(scale_factor),
        }
    }

    /// The device pixel coordinate for logical position `coord` inside a clip at logical
    /// `origin`.
    pub(crate) fn point(self, origin: f64, coord: f64) -> f64 {
        (origin + coord) * self.scale
    }

    /// The device pixel edges `(low, high)` of the span from `start` with `length` (which may be
    /// negative), keeping at least one device pixel so thin shapes such as candle bodies don't
    /// vanish.
    pub(crate) fn span(self, origin: f64, start: f64, length: f64) -> (f64, f64) {
        let (low, high) = self.edges(origin, start, length);
        (low, high.max(low + 1.0))
    }

    /// The device pixel edges `(low, high)` of a clip span from `start` with `length` (which may
    /// be negative), each on the nearest device pixel edge. Unlike [`Self::span`], it may end up
    /// with `low == high`.
    pub(crate) fn clip_span(self, origin: f64, start: f64, length: f64) -> (f64, f64) {
        self.edges(origin, start, length)
    }

    /// The device pixels a line of `width` logical pixels covers across: a whole number, at least
    /// one.
    pub(crate) fn line_pixels(self, width: f64) -> f64 {
        (width * self.scale).round().max(1.0)
    }

    /// Where a horizontal or vertical line `pixels` device pixels wide (from
    /// [`Self::line_pixels`]) centred at logical `centre` lands in device pixels so that it covers
    /// whole device pixels: an odd number centres it on a pixel's centre, an even number on an
    /// edge between two pixels.
    pub(crate) fn line_centre(self, origin: f64, centre: f64, pixels: f64) -> f64 {
        let half = pixels / 2.0;
        ((origin + centre) * self.scale - half).round() + half
    }

    /// The device pixel edges nearest each end of the span from `start` with `length`, lowest
    /// first.
    fn edges(self, origin: f64, start: f64, length: f64) -> (f64, f64) {
        let (start, end) = (origin + start, origin + start + length);
        (
            (start.min(end) * self.scale).round(),
            (start.max(end) * self.scale).round(),
        )
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::float_cmp, reason = "device pixel positions are exact in f64")]

    use super::{Grid, sanitize_scale};

    #[test]
    fn sanitize_scale_keeps_positive_normal_values_and_falls_back_otherwise() {
        for valid in [0.5, 1.0, 1.25, 1.5, 2.0, 3.0] {
            assert_eq!(sanitize_scale(valid), valid, "valid scale {valid}");
        }
        for invalid in [
            0.0,
            -0.0,
            -1.0,
            -2.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::from_bits(1),
        ] {
            assert_eq!(sanitize_scale(invalid), 1.0, "invalid scale {invalid}");
        }
    }

    #[test]
    fn spans_snap_to_device_pixels_and_keep_at_least_one_pixel() {
        assert_eq!(Grid::new(2.0).point(10.0, 5.0), 30.0, "scaled point");
        assert_eq!(Grid::new(1.0).span(0.0, 10.25, 3.0), (10.0, 13.0));
        assert_eq!(
            Grid::new(1.0).span(0.0, 5.0, 0.125),
            (5.0, 6.0),
            "minimum 1px"
        );
        assert_eq!(Grid::new(1.5).span(0.0, 10.25, 3.0), (15.0, 20.0));
        assert_eq!(Grid::new(2.0).span(0.0, 10.25, 3.0), (21.0, 27.0));
        assert_eq!(
            Grid::new(2.0).span(10.25, 0.0, 3.0),
            (21.0, 27.0),
            "clip origin added before snapping"
        );
        assert_eq!(
            Grid::new(1.0).span(0.0, 20.0, -4.0),
            (16.0, 20.0),
            "negative length"
        );
        assert_eq!(
            Grid::new(1.0).clip_span(0.0, 10.0, 0.2),
            (10.0, 10.0),
            "clip span may collapse to empty"
        );
    }

    #[test]
    fn lines_round_to_whole_device_pixels_and_centre_on_grid() {
        let cases = [
            (1.0, 1.0, 1.0, 10.25, 10.5),
            (1.5, 1.0, 2.0, 10.25, 15.0),
            (2.0, 1.0, 2.0, 10.25, 21.0),
            (1.0, 0.25, 1.0, 10.0, 10.5),
            (2.0, 0.25, 1.0, 10.0, 20.5),
            (2.0, 1.5, 3.0, 10.0, 20.5),
        ];
        for (scale, width, expected_px, coord, expected_centre) in cases {
            let grid = Grid::new(scale);
            let px = grid.line_pixels(width);
            assert_eq!(px, expected_px, "line_pixels({width}) at {scale}");
            assert_eq!(
                grid.line_centre(0.0, coord, px),
                expected_centre,
                "line_centre({coord}, {px}) at {scale}"
            );
        }
        assert_eq!(
            Grid::new(2.0).line_centre(0.25, 1.0, 2.0),
            3.0,
            "origin included before snapping"
        );
    }
}
