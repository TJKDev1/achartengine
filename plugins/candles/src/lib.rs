//! `achart-market-series`' [`Candles`] as a series plugin, built for wasm32 with `achart-sdk`
//! (ADR 0065).
//!
//! It takes the native candles' settings, binds the same columns and draws the same commands
//! and hit shapes, so an app can draw a chart's candles with either. The host gives its series
//! the plugin's id, `chart.candles`, as their kind.

use achart_market_series::Candles;

achart_sdk::series_plugin!(
    Candles,
    id = "chart.candles",
    name = "Candles",
    settings = Candles::SETTINGS,
);
