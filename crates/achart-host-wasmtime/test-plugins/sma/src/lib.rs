//! A compute plugin for `achart-host-wasmtime`'s tests: `achart-indicators`' [`Sma`], built for
//! wasm32 with `achart-sdk` and run behind the ABI, so the tests can check that it gives the
//! native results to the bit.
//!
//! The settings are the period as a little-endian `u32`, followed by the column's name in UTF-8.

use achart_indicators::Sma;
use achart_sdk::core::Recomputed;

/// The SMA the settings describe.
fn sma(settings: &[u8]) -> Result<Recomputed<Sma>, String> {
    let Some((period, column)) = settings.split_first_chunk::<4>() else {
        return Err("the settings start with a 4-byte period".into());
    };
    let column = str::from_utf8(column).map_err(|error| format!("the column name: {error}"))?;
    let sma = Sma::new(column, u32::from_le_bytes(*period)).ok_or("the period is 0")?;
    Ok(Recomputed::new(sma))
}

achart_sdk::compute_plugin!(sma);

#[cfg(test)]
mod tests;
