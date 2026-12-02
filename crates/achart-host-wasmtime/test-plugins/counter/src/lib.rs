//! A compute plugin for `achart-host-wasmtime`'s tests: it counts its updates in its private
//! store, so the tests can check that storage calls reach the host and their results come
//! back in a later update.
//!
//! When it's built, it reads the count it stored last. Each update after that count arrives
//! adds one, stores the new count, and outputs it as one row at the update's time. Updates
//! before then output nothing. It has no settings and no inputs.

use achart_sdk::Settings;
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::host::{HostError, Token, storage};

/// The key the count is stored under, as 8 little-endian bytes.
const KEY: &str = "count";

/// Counts its updates across runs.
#[derive(Debug)]
struct Counter {
    /// The read of the stored count, until its result arrives.
    loading: Option<Token<Option<Vec<u8>>>>,
    /// The count, once it's known.
    count: Option<i64>,
}

impl Counter {
    /// Takes the stored count, if it has arrived.
    fn check_loaded(&mut self) -> Result<(), NodeError> {
        let Some(token) = &mut self.loading else {
            return Ok(());
        };
        let Some(result) = token.take() else {
            return Ok(());
        };
        self.loading = None;
        self.count = Some(match result.map_err(node_error)? {
            Some(bytes) => {
                let bytes: [u8; 8] = bytes.try_into().map_err(|_wrong_length| NodeError {
                    message: "the stored count isn't 8 bytes".into(),
                })?;
                i64::from_le_bytes(bytes)
            }
            None => 0,
        });
        Ok(())
    }
}

impl Node for Counter {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("count", ColumnType::I64)],
            key: Some(ColumnType::Timestamp),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.check_loaded()?;
        let Some(count) = &mut self.count else {
            return Ok(vec![Vec::new()]);
        };
        *count += 1;
        // The set's result tells the node nothing it needs, so it drops the token.
        drop(storage::set(KEY, &count.to_le_bytes()).map_err(node_error)?);
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("count", ColumnValues::I64(vec![*count])),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(row)]])
    }
}

fn node_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

/// Starts reading the stored count.
fn counter(_settings: &Settings) -> Result<Counter, String> {
    let loading = storage::get(KEY).map_err(|error| error.message)?;
    Ok(Counter {
        loading: Some(loading),
        count: None,
    })
}

achart_sdk::compute_plugin!(
    counter,
    id = "test.counter",
    permissions = [achart_sdk::Permission::Storage]
);

#[cfg(test)]
mod tests;
