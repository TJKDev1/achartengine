//! Nodes and datasets the tests share: a scripted source of bars and a probe that records what
//! it gets. `achart-core` and `achart-indicators` have their own versions, which other crates
//! can't use.

use achart_core::{
    Change, Column, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError, Schema,
    Timestamp,
};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A bar as `(time, open, high, low, close, volume)`.
pub(crate) type Row = (i64, f64, f64, f64, f64, f64);

/// Bars keyed by `time`, one per row.
pub(crate) fn bars(rows: &[Row]) -> Dataset {
    let column = |pick: fn(&Row) -> f64| ColumnValues::F64(rows.iter().map(pick).collect());
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(rows.iter().map(|row| Timestamp(row.0)).collect()),
            ),
            Column::new("open", column(|row| row.1)),
            Column::new("high", column(|row| row.2)),
            Column::new("low", column(|row| row.3)),
            Column::new("close", column(|row| row.4)),
            Column::new("volume", column(|row| row.5)),
        ],
        Some("time"),
    )
    .unwrap()
}

/// A source that sends its next batch of changes each time it updates, and nothing once they
/// run out. Its schema is the schema of its first batch's first dataset.
#[derive(Debug)]
pub(crate) struct Script {
    schema: Schema,
    batches: VecDeque<Vec<Change>>,
}

/// A [`Script`] that sends `batches`, one per update.
pub(crate) fn script(batches: impl IntoIterator<Item = Vec<Change>>) -> Box<dyn Node> {
    let batches: VecDeque<Vec<Change>> = batches.into_iter().collect();
    let schema = match batches.front().and_then(|batch| batch.first()) {
        Some(Change::Reset(dataset)) => dataset.schema(),
        other => panic!("a script starts with a reset, got {other:?}"),
    };
    Box::new(Script { schema, batches })
}

impl Node for Script {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema.clone()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.batches.pop_front().unwrap_or_default()])
    }
}

/// Records the changes it gets on its one input, which takes anything with a time key, one
/// list per update.
#[derive(Debug, Default)]
pub(crate) struct Probe {
    pub(crate) seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl Node for Probe {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: Vec::new(),
            key: Some(ColumnType::Timestamp),
        }]
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("Probe has one input, got {}", inputs.len());
        };
        self.seen.borrow_mut().push(input.changes.to_vec());
        Ok(Vec::new())
    }
}
