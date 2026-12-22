//! `achart-indicators`' [`Sma`] as a plugin, built for wasm32 with `achart-sdk`.
//!
//! Settings:
//!
//! - `column`, a str: the `f64` column to average, such as `close`.
//! - `period`, an integer from 1 to `u32::MAX`: how many rows each average covers.

use achart_indicators::Sma;
use achart_sdk::Settings;
use achart_sdk::settings_schema::SettingsSchema;

/// The SMA the settings describe.
fn sma(settings: &Settings) -> Result<Sma, String> {
    Sma::from_settings(settings)
}

/// The SMA's settings, which the host checks and an app shows as a form (ADR 0040).
/// `achart-indicators` declares them, so the lite web build checks the same ones.
const SETTINGS: SettingsSchema = Sma::SETTINGS;

achart_sdk::compute_plugin!(sma, id = "achart.sma", name = "SMA", settings = SETTINGS);

#[cfg(test)]
mod tests;
