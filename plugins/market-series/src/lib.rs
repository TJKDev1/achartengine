//! Market series of AChartEngine (DESIGN §10, T4 and T5, ADR 0030).
//!
//! [`candles()`] and [`ohlc_bars()`] draw a dataset of bars, a time key plus `open`, `high`,
//! `low` and `close` columns, as candlesticks and as OHLC bars. Zoomed out, both merge the bars
//! in each pixel column into one, as resampling would.
//!
//! [`markers()`] draws an event dataset, such as signals or earnings dates, as triangles above
//! or below the bars of another dataset, with optional labels.
//!
//! [`volume_profile()`] draws a dataset keyed by price instead of time: one bar per price row,
//! placed by a [`ValueScale`](achart_series::ValueScale) for price and a
//! [`LinearScale`](achart_view::LinearScale) for volume.
//!
//! All four read their datasets with [`achart_series::rows`], as the series of `achart-series`
//! do. [`Candles`], [`OhlcBars`], [`Markers`] and [`VolumeProfile`] are the four as
//! [`achart_series::Series`], each with a settings schema, which draw on a frame of either x
//! scale (ADR 0065).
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

pub use candles::{CandleColors, CandleStyle, Candles, candles};
pub use markers::{MarkerStyle, Markers, markers};
pub use ohlc::{OhlcBars, OhlcStyle, ohlc_bars};
pub use profile::{ProfileStyle, VolumeProfile, volume_profile};

#[cfg(test)]
mod detail_tests;
#[cfg(test)]
mod determinism_tests;
#[cfg(test)]
mod series_tests;
#[cfg(test)]
mod test_support;
