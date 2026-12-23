//! The chart a user pans, zooms and reads in AChartEngine (ADR 0068).
//!
//! A [`ChartView`] draws the series the graph places in a chart's panes and turns input into
//! pans, zooms and a crosshair. [`SeriesInstances`] runs those series for a host, native or
//! plugin: it binds them, feeds them the changes of the outputs they read before each frame,
//! and draws them when a chart asks (ADR 0065). The desktop host shows it, and the web host will. The chart depends on neither
//! host's window types: a host passes the [`Size`] of its window or canvas, or the
//! [`achart_view::Area`] of a chart in a layout, and gets a draw list back.
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002). With the
//! `testing` feature, the `testing` module builds the graph and input a host's chart tests
//! need.

#![no_std]

extern crate alloc;

mod chart;
mod series;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use chart::{
    ChartView, DrawingPane, GridLines, Inspected, LastValues, Part, PlotPoint, naming_settings,
};
pub use series::{
    Clock, DRAW_BUDGET_NANOS, DecodeSettings, FRAMES_OVER_BUDGET, LegendTitle, NativeSeries,
    PreparedSeries, Problem, SeriesInstance, SeriesInstances, SeriesKinds, SeriesProblem,
};

use achart_view::{Area, ScaleError, Span};
use core::fmt;

/// The size in pixels of the window or canvas a chart fills.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size {
    /// From the left edge to the right one.
    pub width: u32,
    /// From the top edge to the bottom one.
    pub height: u32,
}

impl Size {
    /// A window or canvas `width` pixels wide and `height` pixels tall.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// The area of the whole window or canvas, from its top-left corner at (0, 0).
    #[must_use]
    pub fn area(self) -> Area {
        Area {
            x: Span::new(0.0, f64::from(self.width)),
            y: Span::new(0.0, f64::from(self.height)),
        }
    }
}

/// Why a chart couldn't act on input or draw. A series that fails doesn't fail its chart:
/// [`SeriesInstances::take_problems`] reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChartError {
    /// A chart's scales couldn't be built for its area.
    Scale(ScaleError),
}

impl fmt::Display for ChartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scale(error) => write!(f, "can't scale the chart: {error}"),
        }
    }
}

impl core::error::Error for ChartError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Scale(error) => Some(error),
        }
    }
}

impl From<ScaleError> for ChartError {
    fn from(error: ScaleError) -> Self {
        Self::Scale(error)
    }
}

#[cfg(test)]
mod tests;
