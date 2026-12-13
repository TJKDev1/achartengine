//! Nodes and datasets the tests share: a scripted source of bars and a probe that records what
//! it gets. `achart-core` has its own versions for its tests, which other crates can't use.

use achart_core::NodeDescription;
use achart_core::{
    Change, Column, ColumnMeta, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, Timestamp, Validity,
};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A description for a node the test builds itself. Nothing builds it again from this.
pub(crate) fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// Bars with `time` and `close`, keyed by `time`, one per `(time, close)` pair.
pub(crate) fn bars(pairs: &[(i64, f64)]) -> Dataset {
    let times = pairs.iter().map(|&(t, _)| Timestamp(t)).collect();
    let closes = pairs.iter().map(|&(_, close)| close).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Bars at times 1, 2, 3 and so on.
pub(crate) fn closes(closes: &[f64]) -> Dataset {
    let pairs: Vec<(i64, f64)> = (1..).zip(closes.iter().copied()).collect();
    bars(&pairs)
}

/// An indicator's output: `time` and the values in a column called `name`.
pub(crate) fn line(name: &str, pairs: &[(i64, f64)]) -> Dataset {
    let times = pairs.iter().map(|&(t, _)| Timestamp(t)).collect();
    let values = pairs.iter().map(|&(_, value)| value).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new(name, ColumnValues::F64(values)),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Like [`line`], but missing where the value is `None`, with the 0 placeholder that indicators
/// write.
pub(crate) fn line_with_gaps(name: &str, pairs: &[(i64, Option<f64>)]) -> Dataset {
    let times = pairs.iter().map(|&(t, _)| Timestamp(t)).collect();
    let values = pairs
        .iter()
        .map(|&(_, value)| value.unwrap_or(0.0))
        .collect();
    let validity = Validity::from_bools(pairs.iter().map(|(_, value)| value.is_some()));
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::with_validity(name, ColumnValues::F64(values), validity),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Bars at times 1, 2, 3 and so on, with the close missing where it is `None`.
///
/// A missing close holds the placeholder 1000, far from the other closes, so an indicator
/// that reads it gives a value the tests notice.
pub(crate) fn closes_with_gaps(closes: &[Option<f64>]) -> Dataset {
    let times = (1..).take(closes.len()).map(Timestamp).collect();
    let values = closes.iter().map(|close| close.unwrap_or(1000.0)).collect();
    let validity = Validity::from_bools(closes.iter().map(Option::is_some));
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::with_validity("close", ColumnValues::F64(values), validity),
        ],
        Some("time"),
    )
    .unwrap()
}

/// `dataset` with each column named in `metas` given that metadata.
pub(crate) fn with_meta(dataset: &Dataset, metas: &[(&str, ColumnMeta)]) -> Dataset {
    let columns = dataset
        .columns()
        .iter()
        .map(|column| {
            let meta = metas.iter().find(|(name, _)| *name == column.name);
            match meta {
                Some((_, meta)) => column.clone().with_meta(meta.clone()),
                None => column.clone(),
            }
        })
        .collect();
    let key = dataset.key().map(|key| key.name.clone());
    Dataset::new(columns, key.as_deref()).unwrap()
}

/// The metadata of the column `name` of `dataset`.
pub(crate) fn meta_of(dataset: &Dataset, name: &str) -> ColumnMeta {
    match dataset.column(name) {
        Some(column) => column.meta.clone(),
        None => panic!("no column {name} in {dataset:?}"),
    }
}

/// The values in the `f64` column `name` of `dataset`.
pub(crate) fn values(dataset: &Dataset, name: &str) -> Vec<f64> {
    match dataset.column(name).map(|column| &column.values) {
        Some(ColumnValues::F64(values)) => values.clone(),
        other => panic!("expected an f64 column {name}, got {other:?}"),
    }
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
            tags: Vec::new(),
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
