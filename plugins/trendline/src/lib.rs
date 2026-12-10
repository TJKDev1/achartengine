//! `achart-tools`' [`Trendline`] as a tool plugin, built for wasm32 with `achart-sdk`
//! (ADR 0048).
//!
//! Its drawings have the state the native trendline saves (ADR 0038), so a drawing made by one
//! reads in the other. The host gives them the plugin's id as their kind.

use achart_tools::Trendline;

achart_sdk::tool_plugin!(Trendline, id = "achart.trendline");

#[cfg(test)]
mod tests;
