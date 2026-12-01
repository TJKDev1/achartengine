//! A compute plugin for `achart-host-wasmtime`'s tests: `achart-sources`' [`RandomWalk`],
//! which logs through the host as it runs, so the tests can check that a plugin's log lines
//! reach its node's log.
//!
//! It logs a line when it's built and a line per update. Before the first line it logs one
//! longer than the host reads, which the host refuses without failing the node.
//!
//! The settings are `start`, the first price, and `volatility`, both `f64`s.

use achart_sdk::Settings;
use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
use achart_sdk::host::{LogLevel, log};
use achart_sources::RandomWalk;

/// A line that makes a host call longer than the 64 KiB the host reads, once its header is
/// added.
const LONG_LINE_BYTES: usize = 64 * 1024;

/// A random walk that logs each update.
#[derive(Debug)]
struct Logger {
    walk: RandomWalk,
    updates: u64,
}

impl Node for Logger {
    fn inputs(&self) -> Vec<Schema> {
        self.walk.inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.walk.outputs()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.updates += 1;
        log(LogLevel::Debug, &format!("update {}", self.updates));
        self.walk.update(context, inputs)
    }
}

/// The logging walk the settings describe.
fn logger(settings: &Settings) -> Result<Logger, String> {
    let start = settings.f64("start")?;
    let walk = RandomWalk::new(start, settings.f64("volatility")?)
        .ok_or("the start must be positive and the volatility in [0, 1)")?;
    log(LogLevel::Warn, &"x".repeat(LONG_LINE_BYTES));
    log(LogLevel::Info, &format!("walking from {start}"));
    Ok(Logger { walk, updates: 0 })
}

achart_sdk::compute_plugin!(logger, id = "test.logger");

#[cfg(test)]
mod tests;
