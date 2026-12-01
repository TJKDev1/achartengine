//! First-party series of AChartEngine (DESIGN §10, T4 and T5).
//!
//! A series turns a dataset into draw commands, given the scales from `achart-view` that place its
//! rows on screen. [`candles()`] draws bars as candlesticks and [`ohlc_bars()`] as OHLC bars.
//! [`line()`] draws one column as a line, [`area()`] fills between that line and a base value,
//! [`baseline()`] fills it in one colour above the base and another under it, and
//! [`histogram()`] draws the column as bars from a base value. Each takes a time-keyed dataset,
//! a [`TimeScale`](achart_view::TimeScale) for x, and a [`ValueScale`] for y, so prices can be
//! on a linear or a log scale. They draw only the rows in the time scale's domain and one row
//! past each end, and a bounded number of marks per pixel column however many rows it holds
//! ([`pixel_columns`](achart_view::pixel_columns)): lines keep each column's extremes, bars
//! merge, and a histogram keeps its tallest bars.
//!
//! [`markers()`] draws an event dataset, such as signals or earnings dates, as triangles above
//! or below the bars of another dataset, with optional labels.
//!
//! [`volume_profile()`] draws a dataset keyed by price instead of time: one bar per row of
//! prices, placed by a [`ValueScale`] for price and a [`LinearScale`] for volume.
//!
//! The series are plain functions because graph ports carry datasets, and a series' output is a
//! draw list.
//!
//! Like `achart-indicators`, they are native code until the plugin SDK can build them as plugins.
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

use achart_view::{LinearScale, LogScale};
use alloc::string::String;
use core::fmt;

mod area;
mod baseline;
mod candles;
mod histogram;
mod line;
mod markers;
mod ohlc;
mod profile;
mod rows;

pub use area::{AreaStyle, area};
pub use baseline::{BaselineStyle, baseline};
pub use candles::{CandleStyle, candles};
pub use histogram::{HistogramColors, HistogramStyle, histogram};
pub use line::line;
pub use markers::{MarkerStyle, markers};
pub use ohlc::{OhlcStyle, ohlc_bars};
pub use profile::{ProfileStyle, volume_profile};

/// A scale that maps a value to a pixel position, such as a price to a y position.
pub trait ValueScale {
    /// The pixel position of `value`.
    fn pixel_of(&self, value: f64) -> f64;
}

// `Self::pixel_of` below calls the scale's own method, not this trait's: Rust picks a type's
// inherent methods over trait methods of the same name.
impl ValueScale for LinearScale {
    fn pixel_of(&self, value: f64) -> f64 {
        Self::pixel_of(self, value)
    }
}

impl ValueScale for LogScale {
    fn pixel_of(&self, value: f64) -> f64 {
        Self::pixel_of(self, value)
    }
}

/// Why a series couldn't draw a dataset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeriesError {
    /// The dataset has no key, or its key isn't a timestamp column.
    NoTimeKey,
    /// The dataset has no `f64` column with this name.
    MissingColumn(String),
    /// The dataset has no string column with this name.
    MissingStrColumn(String),
}

impl fmt::Display for SeriesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTimeKey => write!(f, "the dataset isn't keyed by time"),
            Self::MissingColumn(name) => write!(f, "the dataset has no f64 column `{name}`"),
            Self::MissingStrColumn(name) => write!(f, "the dataset has no string column `{name}`"),
        }
    }
}

impl core::error::Error for SeriesError {}

#[cfg(test)]
mod determinism_tests;
#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests {
    use super::{SeriesError, ValueScale};
    use achart_view::{LinearScale, LogScale, Span};
    use alloc::string::{String, ToString};

    #[test]
    fn errors_explain_themselves() {
        let cases = [
            (SeriesError::NoTimeKey, "the dataset isn't keyed by time"),
            (
                SeriesError::MissingColumn(String::from("close")),
                "the dataset has no f64 column `close`",
            ),
            (
                SeriesError::MissingStrColumn(String::from("text")),
                "the dataset has no string column `text`",
            ),
        ];
        for (error, message) in cases {
            assert_eq!(error.to_string(), message, "message for {error:?}");
        }
    }

    #[test]
    fn value_scales_map_like_their_scales() {
        let linear = LinearScale::new(Span::new(0.0, 10.0), Span::new(100.0, 0.0)).unwrap();
        let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
        assert_eq!(
            ValueScale::pixel_of(&linear, 2.5).to_bits(),
            75.0_f64.to_bits(),
            "linear"
        );
        assert_eq!(
            ValueScale::pixel_of(&log, 10.0).to_bits(),
            log.pixel_of(10.0).to_bits(),
            "log"
        );
        assert!(
            (ValueScale::pixel_of(&log, 10.0) - 50.0).abs() < 1e-9,
            "log puts 10 halfway between 1 and 100"
        );
    }
}
