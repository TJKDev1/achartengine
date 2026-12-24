//! A source plugin for `achart-host-wasmtime`'s and `achart-desktop`'s tests, which reports
//! whether it is connected (ADR 0064), as an exchange's feed would.
//!
//! When it's built it reports [`ConnectionState::Connecting`]. Each update outputs one bar at
//! the update's time, whose close counts the updates from 100, and the first update reports
//! [`ConnectionState::Connected`]. Its display name is `Test exchange`. It has no inputs, so it
//! updates only when it's woken.
//!
//! With the setting `flaky` it reports nothing when it's built, and its second update reports
//! [`ConnectionState::Reconnecting`].

use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, Timestamp,
};
use achart_sdk::host::source::{self, ConnectionState};
use achart_sdk::{Setting, Settings};

/// The feed, with the bars it made so far, which an update that starts over sends again.
#[derive(Debug, Default)]
struct Exchange {
    times: Vec<Timestamp>,
    closes: Vec<f64>,
    flaky: bool,
}

impl Node for Exchange {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        match self.times.len() {
            0 => report(ConnectionState::Connected)?,
            1 if self.flaky => report(ConnectionState::Reconnecting)?,
            _ => {}
        }
        let close = 100.0 + f64::from(u32::try_from(self.closes.len()).unwrap_or(u32::MAX));
        self.times.push(context.now());
        self.closes.push(close);
        let change = if context.starting_over() {
            Change::Reset(bars(self.times.clone(), self.closes.clone())?)
        } else {
            Change::Append(bars(vec![context.now()], vec![close])?)
        };
        Ok(vec![vec![change]])
    }
}

/// The bars at `times` with `closes`, as a dataset.
fn bars(times: Vec<Timestamp>, closes: Vec<f64>) -> Result<Dataset, NodeError> {
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("time"),
    )
    .map_err(|error| NodeError {
        message: error.to_string(),
    })
}

/// Reports `state`, failing the update if the host refuses it.
fn report(state: ConnectionState) -> Result<(), NodeError> {
    source::set_connection_state(state).map_err(|error| NodeError {
        message: error.message,
    })
}

/// Builds the feed and reports `Connecting`, unless it is flaky.
fn exchange(settings: &Settings) -> Result<Exchange, String> {
    let flaky = matches!(settings.get("flaky"), Some(Setting::Bool(true)));
    if !flaky {
        report(ConnectionState::Connecting).map_err(|error| error.message)?;
    }
    Ok(Exchange {
        flaky,
        ..Exchange::default()
    })
}

achart_sdk::compute_plugin!(
    exchange,
    id = "test.exchange",
    name = "Test exchange",
    author = "AChart tests",
    summary = "Reports its connection and makes a bar in each update",
);

#[cfg(test)]
mod tests;
