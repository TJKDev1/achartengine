//! The generic series of AChartEngine (DESIGN §10, T4).
//!
//! A series turns a dataset into draw commands, given the scales from `achart-view` that place its
//! rows on screen. [`line()`] draws one column as a line, [`area()`] fills between that line and a
//! base value, [`baseline()`] fills it in one colour above the base and another under it, and
//! [`histogram()`] draws the column as bars from a base value. Each takes a time-keyed dataset,
//! an [`XScale`](achart_view::XScale) for x, a time or a session-time scale, and a
//! [`ValueScale`] for y, so values can be on a linear or a log scale. They draw only the rows in
//! the x scale's domain and one row
//! past each end, and a bounded number of marks per pixel column however many rows it holds
//! ([`pixel_columns`](achart_view::pixel_columns)): lines keep each column's extremes, and a
//! histogram keeps its tallest bars.
//!
//! [`rows`] reads datasets for a series and groups the rows in view by pixel column. Series in
//! other crates build on it, such as the candles, OHLC bars, markers and volume profile of
//! `achart-market-series` (ADR 0030).
//!
//! A series in the graph is a [`Series`]: its settings, what it binds, and how it draws on a
//! [`Frame`](achart_view::Frame), the scales tools take too (ADR 0065). [`Line`], [`Area`],
//! [`Baseline`] and [`Histogram`] are these four as series, each with a settings schema an app
//! shows as a form, and they draw with the functions above. Their hit shapes name rows of the
//! main input, so a pointer finds the row under it.
//!
//! The SDK builds any [`Series`] as a plugin with `series_plugin!`, which binds and draws the
//! same to the bit (ADR 0065). The crate is `no_std` + `alloc` under the same rules as
//! `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

use achart_core::settings::{SettingError, Settings};
use achart_draw::{Dash, Paint};
use achart_view::{LinearScale, LogScale, YScale};
use alloc::string::String;
use core::fmt;

mod area;
mod baseline;
mod histogram;
mod line;
pub mod rows;
mod series;

pub use area::{Area, AreaStyle, area};
pub use baseline::{Baseline, BaselineStyle, baseline};
pub use histogram::{Histogram, HistogramColors, HistogramStyle, histogram};
pub use line::{Line, line};
pub use series::{Bound, Drawn, LegendValue, RowShape, Series, Unfit};

/// Reads the colour setting called `name` as a [`Paint`]: `#rrggbb`, `#rrggbbaa`, CSS
/// `oklch(...)`, or a non-host-only engine colour token such as `"{color.series-2}"` (ADR 0062).
///
/// # Errors
///
/// If `name` isn't set, isn't a `str`, or isn't a colour or an engine colour token.
pub fn paint_setting(settings: &Settings, name: &str) -> Result<Paint, SettingError> {
    let value = settings.str(name)?;
    Paint::from_setting(value)
        .ok_or_else(|| SettingError::invalid(name, "a colour or a colour token"))
}

/// Reads the line-style setting called `name` as a [`Dash`]: `"solid"`, `"dashed"`, `"dotted"`,
/// or an engine dash token such as `"{dash.series-2}"` (ADR 0062).
///
/// # Errors
///
/// If `name` isn't set, isn't a `str`, or isn't a line style or an engine dash token.
pub fn dash_setting(settings: &Settings, name: &str) -> Result<Dash, SettingError> {
    let value = settings.str(name)?;
    Dash::from_setting(value)
        .ok_or_else(|| SettingError::invalid(name, "a line style or a dash token"))
}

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

impl ValueScale for YScale {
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
    /// The series was given no dataset for this input.
    MissingInput(usize),
    /// A setting is missing or has another type.
    Setting(SettingError),
}

impl From<SettingError> for SeriesError {
    fn from(error: SettingError) -> Self {
        Self::Setting(error)
    }
}

impl fmt::Display for SeriesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTimeKey => write!(f, "the dataset isn't keyed by time"),
            Self::MissingColumn(name) => write!(f, "the dataset has no f64 column `{name}`"),
            Self::MissingStrColumn(name) => write!(f, "the dataset has no string column `{name}`"),
            Self::MissingInput(input) => write!(f, "the series has no dataset for input {input}"),
            Self::Setting(error) => write!(f, "{error}"),
        }
    }
}

impl core::error::Error for SeriesError {}

#[cfg(test)]
mod detail_tests;
#[cfg(test)]
mod determinism_tests;
#[cfg(test)]
mod series_tests;
#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests {
    use super::{SeriesError, ValueScale, dash_setting, paint_setting};
    use achart_core::Settings;
    use achart_draw::theme::{ColorToken, DashToken};
    use achart_draw::{Color, Dash, Paint};
    use achart_view::{LinearScale, LogScale, Span};
    use alloc::string::{String, ToString};

    #[test]
    fn paint_setting_reads_literals_and_tokens() {
        let settings = Settings::new()
            .with("hex", "#3366ff")
            .with("oklch", "oklch(0 0 0)")
            .with("tok", "{color.series-2}")
            .with("host", "{color.live}")
            .with("num", 1_i64);
        assert_eq!(
            paint_setting(&settings, "hex"),
            Ok(Paint::Color(Color::rgb(0x33, 0x66, 0xff))),
            "hex paint"
        );
        assert_eq!(
            paint_setting(&settings, "oklch"),
            Ok(Paint::Color(Color::rgb(0, 0, 0))),
            "oklch paint"
        );
        assert_eq!(
            paint_setting(&settings, "tok"),
            Ok(Paint::Token(ColorToken::Series2)),
            "token paint"
        );
        assert_eq!(
            paint_setting(&settings, "missing").unwrap_err().to_string(),
            "the setting `missing` is missing",
            "missing paint"
        );
        assert_eq!(
            paint_setting(&settings, "num").unwrap_err().to_string(),
            "the setting `num` must be a str",
            "wrong type paint"
        );
        assert_eq!(
            paint_setting(&settings, "host").unwrap_err().to_string(),
            "the setting `host` must be a colour or a colour token",
            "host-only token refused"
        );
    }

    #[test]
    fn dash_setting_reads_line_styles_and_tokens() {
        let settings = Settings::new()
            .with("solid", "solid")
            .with("dashed", "dashed")
            .with("dotted", "dotted")
            .with("dash_tok", "{dash.series-3}")
            .with("bad_dash", "{color.line}");
        assert_eq!(dash_setting(&settings, "solid"), Ok(Dash::SOLID), "solid");
        assert_eq!(
            dash_setting(&settings, "dashed"),
            Ok(Dash::DASHED),
            "dashed"
        );
        assert_eq!(
            dash_setting(&settings, "dotted"),
            Ok(Dash::DOTTED),
            "dotted"
        );
        assert_eq!(
            dash_setting(&settings, "dash_tok"),
            Ok(Dash::Token(DashToken::Series3)),
            "dash token"
        );
        assert_eq!(
            dash_setting(&settings, "missing").unwrap_err().to_string(),
            "the setting `missing` is missing",
            "missing dash"
        );
        assert_eq!(
            dash_setting(&settings, "bad_dash").unwrap_err().to_string(),
            "the setting `bad_dash` must be a line style or a dash token",
            "colour token refused in dash"
        );
    }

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
            (
                SeriesError::MissingInput(1),
                "the series has no dataset for input 1",
            ),
            (
                SeriesError::from(Settings::new().f64("base").unwrap_err()),
                "the setting `base` is missing",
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
