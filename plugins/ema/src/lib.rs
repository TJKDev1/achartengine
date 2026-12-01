//! `achart-indicators`' [`Ema`] as a plugin, built for wasm32 with `achart-sdk`.
//!
//! Settings:
//!
//! - `column`, a str: the `f64` column to average, such as `close`.
//! - `period`, an integer from 1 to `u32::MAX`: sets the weight of each new value,
//!   `2 / (period + 1)`.

use achart_indicators::Ema;
use achart_sdk::Settings;

/// The EMA the settings describe.
fn ema(settings: &Settings) -> Result<Ema, String> {
    let column = settings.str("column")?;
    // `new` refuses 0, so a period outside `u32` becomes 0 and gets the same error.
    let period = u32::try_from(settings.int("period")?).unwrap_or(0);
    Ema::new(column, period).ok_or_else(|| "the period must be from 1 to u32::MAX".into())
}

achart_sdk::compute_plugin!(ema, id = "achart.ema");

#[cfg(test)]
mod tests;
