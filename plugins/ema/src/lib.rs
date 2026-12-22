//! `achart-indicators`' [`Ema`] as a plugin, built for wasm32 with `achart-sdk`.
//!
//! Settings:
//!
//! - `column`, a str: the `f64` column to average, such as `close`.
//! - `period`, an integer from 1 to `u32::MAX`: sets the weight of each new value,
//!   `2 / (period + 1)`.

use achart_indicators::Ema;
use achart_sdk::Settings;
use achart_sdk::settings_schema::SettingsSchema;

/// The EMA the settings describe.
fn ema(settings: &Settings) -> Result<Ema, String> {
    Ema::from_settings(settings)
}

/// The EMA's settings, which the host checks and an app shows as a form (ADR 0040).
/// `achart-indicators` declares them, so the lite web build checks the same ones.
const SETTINGS: SettingsSchema = Ema::SETTINGS;

achart_sdk::compute_plugin!(ema, id = "achart.ema", name = "EMA", settings = SETTINGS);

#[cfg(test)]
mod tests;
