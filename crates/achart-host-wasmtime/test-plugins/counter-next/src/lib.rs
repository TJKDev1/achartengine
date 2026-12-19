//! The next build of the counter test plugin, for the desktop host's reload tests: the same id,
//! role, permissions and settings, and a module that counts in tens.
//!
//! It keeps its count in memory and outputs it as one row at each update's time, so a test
//! that reloads the counter with it sees 10, 20, … where the counter gave 1, 2, ….

use achart_sdk::Settings;
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};

/// What each update adds to the count.
const STEP: i64 = 10;

/// Counts its updates in tens.
#[derive(Debug)]
struct Counter {
    count: i64,
}

impl Node for Counter {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("count", ColumnType::I64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.count += STEP;
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("count", ColumnValues::I64(vec![self.count])),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(row)]])
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the SDK's macro takes a builder that may fail"
)]
fn counter(_settings: &Settings) -> Result<Counter, String> {
    Ok(Counter { count: 0 })
}

// The counter's permissions, so a reload from the counter asks for nothing new.
achart_sdk::compute_plugin!(
    counter,
    id = "test.counter",
    permissions = [achart_sdk::Permission::Storage]
);

#[cfg(test)]
mod tests;
