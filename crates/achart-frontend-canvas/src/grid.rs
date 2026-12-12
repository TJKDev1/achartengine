//! Snapping CSS-pixel positions to the device pixel grid.
//!
//! An edge that falls between two device pixels is drawn by blending both, so a 1-pixel line
//! comes out as a 2-pixel blur and a candle body's sides look soft. Moving edges onto whole
//! device pixels keeps them sharp. Each function works in device pixels and returns CSS pixels.
//!
//! Inside a clip the canvas is translated, so a position `p` lands at `origin + p` on the
//! surface, `origin` being the sum of the clips' offsets along that axis. Each function takes
//! that origin, snaps where the position lands, and returns it in the translated pixels.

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
    pub(crate) fn span(self, origin: f64, start: f64, length: f64) -> Span {
        let (low, high) = self.edges(origin, start, length);
        self.css_span(origin, low, high.max(low + 1.0))
    }

    /// The span from `start` with `length`, which may be negative, with each end on the nearest
    /// device pixel edge. Unlike [`Grid::span`], it may end up with a length of 0.
    pub(crate) fn clip_span(self, origin: f64, start: f64, length: f64) -> Span {
        let (low, high) = self.edges(origin, start, length);
        self.css_span(origin, low, high)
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
    pub(crate) fn line_centre(self, origin: f64, centre: f64, pixels: f64) -> f64 {
        let half = pixels / 2.0;
        let first_edge = round((origin + centre) * self.ratio - half);
        (first_edge + half) / self.ratio - origin
    }

    /// The device pixel edges nearest each end of the span from `start` with `length`, lowest
    /// first.
    fn edges(self, origin: f64, start: f64, length: f64) -> (f64, f64) {
        let (start, end) = (origin + start, origin + start + length);
        (
            round(start.min(end) * self.ratio),
            round(start.max(end) * self.ratio),
        )
    }

    /// The span between the device pixel edges `low` and `high`, in CSS pixels from `origin`.
    fn css_span(self, origin: f64, low: f64, high: f64) -> Span {
        Span {
            start: low / self.ratio - origin,
            length: (high - low) / self.ratio,
        }
    }
}
