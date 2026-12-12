//! The chart a user pans, zooms and reads in AChartEngine (ADR 0068).
//!
//! A [`ChartView`] draws lines of datasets in the graph and turns input into pans, zooms and a
//! crosshair. The desktop host shows it, and the web host will. The chart depends on neither
//! host's window types: a host passes the [`Size`] of its window or canvas, or the
//! [`achart_view::Area`] of a chart in a layout, and gets a draw list back.
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002). With the
//! `testing` feature, the `testing` module builds the graph and input a host's chart tests
//! need.

#![no_std]

extern crate alloc;

mod chart;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use chart::{ChartView, Plot};

use achart_series::SeriesError;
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

/// Why a chart couldn't act on input or draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChartError {
    /// A dataset a chart plots lacks its time key or the column the chart draws.
    Series(SeriesError),
    /// A chart's scales couldn't be built for its area.
    Scale(ScaleError),
}

impl fmt::Display for ChartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Series(error) => write!(f, "can't plot: {error}"),
            Self::Scale(error) => write!(f, "can't scale the chart: {error}"),
        }
    }
}

impl core::error::Error for ChartError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Series(error) => Some(error),
            Self::Scale(error) => Some(error),
        }
    }
}

impl From<SeriesError> for ChartError {
    fn from(error: SeriesError) -> Self {
        Self::Series(error)
    }
}

impl From<ScaleError> for ChartError {
    fn from(error: ScaleError) -> Self {
        Self::Scale(error)
    }
}

#[cfg(test)]
mod tests;
