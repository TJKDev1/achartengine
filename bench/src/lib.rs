//! The engine's benchmark scenarios (ADR 0070).
//!
//! Each scenario is written once here. `benches/times.rs` times it with criterion on the
//! reference machine, and `benches/counts.rs` counts its instructions with gungraun on Linux, for
//! CI's comparison with a PR's base. A scenario is a type whose constructor sets up the state,
//! which isn't measured, and whose `run` method is the measured part. `run` can be called again
//! and again on the same state and does the same work each time, so criterion can repeat it and
//! gungraun can count one call.
//!
//! Most scenarios use the **standard chart** of ADR 0070: one-minute bars from the random walk of
//! `achart-sources`, an SMA of 20 and an EMA of 50 of their close, drawn as candles and two lines
//! in a price pane and volume bars in a pane below, on a plot 2,000 by 1,000 pixels at a scale
//! factor of 1. [`standard`] builds it, and [`frame`] draws it.
//!
//! The crate isn't published and has no API of its own: only the two bench targets call it.

use core::fmt;
use std::path::PathBuf;

use achart_abi::{Settings, SettingsCodec as _};

pub mod abi;
pub mod calls;
pub mod catalog;
pub mod chart;
pub mod data;
pub mod frame;
pub mod frontends;
pub mod inspect;
pub mod memory;
pub mod orders;
pub mod panels;
pub mod plugins;
pub mod rows;
pub mod series;
pub mod series_plugin;
pub mod settings;
pub mod standard;
pub mod tools;
pub mod workspace;

/// The seed of every graph and random walk in the scenarios.
pub const SEED: u64 = 7;

/// 1,000 rows: the common case of a chart in view, and the rows of each linked chart.
pub const THOUSAND: usize = 1_000;

/// 100,000 rows: the plugin build's frames and the dataset edits.
pub const HUNDRED_THOUSAND: usize = 100_000;

/// The rows in view that the frame and series budgets name: 1,000, 100,000 and 1,000,000.
pub const ROW_COUNTS: [usize; 3] = [1_000, 100_000, 1_000_000];

/// The environment variable that names the folder `benches/counts.rs` prepares outside
/// Valgrind. When it is set, a [`rows::Walk`] reads its bars from there, and the plugins go
/// through the host's module cache there (ADR 0071).
pub const PREPARED_VARIABLE: &str = "ACHART_BENCH_PREPARED";

/// The folder [`PREPARED_VARIABLE`] names, if it is set.
#[must_use]
pub fn prepared_folder() -> Option<PathBuf> {
    std::env::var_os(PREPARED_VARIABLE).map(PathBuf::from)
}

/// Why a scenario couldn't be set up or run. A scenario that fails is a bug in the scenario or
/// in the engine, so the harnesses stop with the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error saying `message`.
    pub fn new(message: impl fmt::Display) -> Self {
        Self {
            message: message.to_string(),
        }
    }

    /// An error saying `message`, from what `context` was doing.
    pub fn context(context: &str, message: impl fmt::Display) -> Self {
        Self {
            message: format!("{context}: {message}"),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// `settings` as the bytes a node's description or a layer holds.
///
/// # Errors
///
/// If a value is too large to encode, which no scenario's is.
pub fn encode(settings: &Settings) -> Result<Vec<u8>, Error> {
    settings
        .encode()
        .map_err(|error| Error::context("encoding settings", error))
}
