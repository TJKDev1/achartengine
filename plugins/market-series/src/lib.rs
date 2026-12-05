//! Market series of AChartEngine (DESIGN §10, T4 and T5, ADR 0029).
//!
//! These series draw bars, datasets with a time key and `open`, `high`, `low` and `close`
//! columns. [`candles()`] draws them as candlesticks and [`ohlc_bars()`] as OHLC bars. Zoomed
//! out, both merge the bars in each pixel column into one, as resampling would.
//!
//! [`markers()`] draws an event dataset, such as signals or earnings dates, as triangles above
//! or below the bars of another dataset, with optional labels.
//!
//! [`volume_profile()`] draws a dataset keyed by price instead of time: one bar per row of
//! prices, placed by a [`ValueScale`](achart_series::ValueScale) for price and a
//! [`LinearScale`](achart_view::LinearScale) for volume.
//!
//! They build on `achart-series`, which has the generic series and reads datasets for them, so
//! these read missing values and place bars the same way as a line or a histogram.
//!
//! Like `achart-indicators`, they are native code until the plugin SDK can build them as
//! plugins. The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod bars;
mod candles;
mod markers;
mod ohlc;
mod profile;

pub use candles::{CandleStyle, candles};
pub use markers::{MarkerStyle, markers};
pub use ohlc::{OhlcStyle, ohlc_bars};
pub use profile::{ProfileStyle, volume_profile};

#[cfg(test)]
mod determinism_tests;
#[cfg(test)]
mod test_support;
