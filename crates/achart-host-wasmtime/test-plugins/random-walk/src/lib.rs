//! A compute plugin for `achart-host-wasmtime`'s tests: `achart-sources`' [`RandomWalk`], built
//! for wasm32 with `achart-sdk`. It draws every price from the node's random numbers, so the
//! tests can check that a plugin draws the numbers a native node would.
//!
//! The settings are the start price and the volatility, each a little-endian `f64`.

use achart_sources::RandomWalk;

/// The walk the settings describe.
fn random_walk(settings: &[u8]) -> Result<RandomWalk, String> {
    let floats = settings
        .split_first_chunk::<8>()
        .and_then(|(start, rest)| Some((*start, <[u8; 8]>::try_from(rest).ok()?)));
    let Some((start, volatility)) = floats else {
        return Err("the settings are two 8-byte floats".into());
    };
    RandomWalk::new(f64::from_le_bytes(start), f64::from_le_bytes(volatility))
        .ok_or_else(|| "the start must be positive and the volatility in [0, 1)".into())
}

achart_sdk::compute_plugin!(random_walk);

#[cfg(test)]
mod tests;
