//! `achart-series`' [`Line`] as a series plugin, built for wasm32 with `achart-sdk`
//! (ADR 0065).
//!
//! It takes the native line's settings, binds the same column and draws the same commands and
//! hit shapes, so an app can draw a chart's lines with either. The host gives its series the
//! plugin's id, `chart.line`, as their kind.

use achart_sdk::series::Line;

achart_sdk::series_plugin!(
    Line,
    id = "chart.line",
    name = "Line",
    settings = Line::SETTINGS,
);
