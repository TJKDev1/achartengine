//! A compute plugin for `achart-host-wasmtime`'s tests: `achart-sources`' [`RandomWalk`], built
//! for wasm32 with `achart-sdk`. It draws every price from the node's random numbers, so the
//! tests can check that a plugin draws the numbers a native node would.
//!
//! The settings are `start`, the first price, and `volatility`, both `f64`s.

use achart_sdk::Settings;
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
use achart_sources::RandomWalk;

/// The walk the settings describe.
fn random_walk(settings: &Settings) -> Result<RandomWalk, String> {
    RandomWalk::new(settings.f64("start")?, settings.f64("volatility")?)
        .ok_or_else(|| "the start must be positive and the volatility in [0, 1)".into())
}

/// The walk's settings (ADR 0040). [`RandomWalk::new`] takes a volatility below 1, which a
/// closed range can't say, so the schema stops at 0.99.
const SETTINGS: SettingsSchema = SettingsSchema {
    groups: &[Group {
        label: "Walk",
        fields: &[
            Field::f64("start", "Start", 100.0, f64::MIN_POSITIVE..=f64::MAX, 1.0),
            Field::f64("volatility", "Volatility", 0.01, 0.0..=0.99, 0.01),
        ],
    }],
};

achart_sdk::compute_plugin!(random_walk, id = "test.random-walk", settings = SETTINGS);

#[cfg(test)]
mod tests;
