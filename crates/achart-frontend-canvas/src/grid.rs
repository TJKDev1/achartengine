//! Snapping CSS-pixel positions to the device pixel grid.
//!
//! An edge that falls between two device pixels is drawn by blending both, so a 1-pixel line
//! comes out as a 2-pixel blur and a candle body's sides look soft. Moving edges onto whole
//! device pixels keeps them sharp. Each function works in device pixels and returns CSS pixels.

use libm::round;

/// The device pixel grid of a surface: `ratio` device pixels per CSS pixel, above 0.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grid {
    pub(crate) ratio: f64,
}

/// A span along one axis, such as a rectangle's horizontal extent, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Span {
    pub(crate) start: f64,
    pub(crate) length: f64,
}

impl Grid {
    /// The span from `start` with `length`, which may be negative, moved so both ends lie on
    /// device pixel edges.
    ///
    /// The span keeps at least one device pixel, so a thin candle body doesn't vanish. A span of
    /// length 0 keeps one too, so the caller leaves those out.
    pub(crate) fn span(self, start: f64, length: f64) -> Span {
        let end = start + length;
        let low = round(start.min(end) * self.ratio);
        let high = round(start.max(end) * self.ratio).max(low + 1.0);
        Span {
            start: low / self.ratio,
            length: (high - low) / self.ratio,
        }
    }

    /// The device pixels a line of `width` CSS pixels covers across: a whole number, at least
    /// one.
    pub(crate) fn line_pixels(self, width: f64) -> f64 {
        round(width * self.ratio).max(1.0)
    }

    /// Where a horizontal or vertical line `pixels` device pixels wide (from
    /// [`Grid::line_pixels`]) centred at `centre` goes so that it covers whole device pixels: an
    /// odd number of pixels centres it on a pixel's centre, an even number on an edge between two
    /// pixels.
    pub(crate) fn line_centre(self, centre: f64, pixels: f64) -> f64 {
        let half = pixels / 2.0;
        let first_edge = round(centre * self.ratio - half);
        (first_edge + half) / self.ratio
    }
}
