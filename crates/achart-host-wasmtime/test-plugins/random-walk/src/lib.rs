//! A compute plugin for `achart-host-wasmtime`'s tests: `achart-sources`' [`RandomWalk`], built
//! for wasm32 with `achart-sdk`. It draws every price from the node's random numbers, so the
//! tests can check that a plugin draws the numbers a native node would.
//!
//! The settings are `start`, the first price, and `volatility`, both `f64`s.

use achart_sdk::Settings;
use achart_sources::RandomWalk;

/// The walk the settings describe.
fn random_walk(settings: &Settings) -> Result<RandomWalk, String> {
    RandomWalk::new(settings.f64("start")?, settings.f64("volatility")?)
        .ok_or_else(|| "the start must be positive and the volatility in [0, 1)".into())
}

achart_sdk::compute_plugin!(random_walk, id = "test.random-walk");

#[cfg(test)]
mod tests;
