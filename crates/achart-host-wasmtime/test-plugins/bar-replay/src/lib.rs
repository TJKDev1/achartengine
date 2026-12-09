//! A compute plugin for `achart-host-wasmtime`'s tests: `achart-transforms`' [`BarReplay`],
//! built for wasm32 with `achart-sdk`. It needs only a `close` and passes on every column its
//! input has, which lets the tests check that a plugin derives its output schemas (ADR 0032,
//! ADR 0043). It has no settings.

use achart_sdk::Settings;
use achart_sdk::core::{ColumnSpec, ColumnType};
use achart_transforms::BarReplay;

/// A replay of bars with a `close`.
#[expect(
    clippy::unnecessary_wraps,
    reason = "`compute_plugin!` takes a constructor that may refuse its settings"
)]
fn bar_replay(_settings: &Settings) -> Result<BarReplay, String> {
    Ok(BarReplay::new(vec![ColumnSpec::new(
        "close",
        ColumnType::F64,
    )]))
}

achart_sdk::compute_plugin!(bar_replay, id = "test.bar-replay");

#[cfg(test)]
mod tests;
