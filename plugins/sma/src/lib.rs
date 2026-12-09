//! `achart-indicators`' [`Sma`] as a plugin, built for wasm32 with `achart-sdk`.
//!
//! Settings:
//!
//! - `column`, a str: the `f64` column to average, such as `close`.
//! - `period`, an integer from 1 to `u32::MAX`: how many rows each average covers.

use achart_indicators::Sma;
use achart_sdk::Settings;
use achart_sdk::core::ColumnType;
use achart_sdk::core::Recomputed;
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};

/// The SMA the settings describe.
fn sma(settings: &Settings) -> Result<Recomputed<Sma>, String> {
    let column = settings.str("column")?;
    // `new` refuses 0, so a period outside `u32` becomes 0 and gets the same error.
    let period = u32::try_from(settings.int("period")?).unwrap_or(0);
    let sma = Sma::new(column, period).ok_or("the period must be from 1 to u32::MAX")?;
    Ok(Recomputed::new(sma))
}

/// The SMA's settings, which the host checks and an app shows as a form (ADR 0040).
const SETTINGS: SettingsSchema = SettingsSchema {
    groups: &[Group {
        label: "Inputs",
        fields: &[
            Field::column("column", "Source", "close", &[ColumnType::F64]),
            Field::int("period", "Period", 20, 1..=u32::MAX as i64, 1),
        ],
    }],
};

achart_sdk::compute_plugin!(sma, id = "achart.sma", settings = SETTINGS);

#[cfg(test)]
mod tests;
