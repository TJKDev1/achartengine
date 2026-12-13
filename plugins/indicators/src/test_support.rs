//! Nodes and datasets the tests share: a scripted source of bars and a probe that records what
//! it gets. `achart-core` has its own versions for its tests, which other crates can't use.

use achart_core::NodeDescription;
use achart_core::{
    Change, Column, ColumnMeta, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Rng, Schema, Timestamp, Validity,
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

/// Like [`bars`], but with the close missing where it is `None`, with the placeholder 1000.
pub(crate) fn bars_with_gaps(pairs: &[(i64, Option<f64>)]) -> Dataset {
    let times = pairs.iter().map(|&(t, _)| Timestamp(t)).collect();
    let closes = pairs
        .iter()
        .map(|&(_, close)| close.unwrap_or(1000.0))
        .collect();
    let validity = Validity::from_bools(pairs.iter().map(|(_, close)| close.is_some()));
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::with_validity("close", ColumnValues::F64(closes), validity),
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
    let pairs: Vec<(i64, Option<f64>)> = (1..).zip(closes.iter().copied()).collect();
    bars_with_gaps(&pairs)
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

/// `steps` batches of one to three random changes to a series of bars, starting with a reset,
/// and the series after each batch. `close` draws each bar's close, `None` for a missing one.
pub(crate) fn random_batches(
    seed: u64,
    steps: usize,
    close: fn(&mut Rng) -> Option<f64>,
) -> (Vec<Vec<Change>>, Vec<Dataset>) {
    let mut rng = Rng::new(seed);
    let mut input = bars(&[]);
    let mut batches = Vec::new();
    let mut inputs = Vec::new();
    for step in 0..steps {
        let mut batch = Vec::new();
        for _ in 0..=below(&mut rng, 3) {
            let change = if step == 0 && batch.is_empty() {
                random_reset(&mut rng, close)
            } else {
                random_change(&mut rng, &input, close)
            };
            change.apply(&mut input).unwrap();
            batch.push(change);
        }
        batches.push(batch);
        inputs.push(input.clone());
    }
    (batches, inputs)
}

/// A random change that fits `input`: mostly appends and updates of the last bar, as a live
/// feed sends, with some revises and the odd reset.
fn random_change(rng: &mut Rng, input: &Dataset, close: fn(&mut Rng) -> Option<f64>) -> Change {
    let times = time_values(input);
    let len = times.len();
    let next_time = times.last().map_or(1, |last| last + 1);
    match below(rng, 10) {
        0 => random_reset(rng, close),
        1..=4 => {
            let count = 1 + below(rng, 3);
            Change::Append(random_bars(rng, next_time, count, close))
        }
        5..=7 if len > 0 => {
            let last = times.last().copied().unwrap_or_default();
            Change::UpdateLast(random_bars(rng, last, 1, close))
        }
        _ => {
            let start = below(rng, len + 1);
            let end = start + below(rng, len - start + 1);
            let before = start.checked_sub(1).and_then(|row| times.get(row));
            let low = before.copied().unwrap_or(0);
            let high = times.get(end).copied().unwrap_or(low + 20);
            let count = below(rng, 4);
            Change::Revise {
                rows: start..end,
                with: random_bars_between(rng, low, high, count, close),
            }
        }
    }
}

/// A reset to up to seven bars from time 1.
fn random_reset(rng: &mut Rng, close: fn(&mut Rng) -> Option<f64>) -> Change {
    let count = below(rng, 8);
    Change::Reset(random_bars(rng, 1, count, close))
}

/// `count` bars one time unit apart from `first`, with random closes.
fn random_bars(
    rng: &mut Rng,
    first: i64,
    count: usize,
    close: fn(&mut Rng) -> Option<f64>,
) -> Dataset {
    let pairs: Vec<(i64, Option<f64>)> = (first..)
        .take(count)
        .map(|time| (time, close(rng)))
        .collect();
    bars_with_gaps(&pairs)
}

/// `count` bars at sorted random times from `low` to `high`, with random closes.
fn random_bars_between(
    rng: &mut Rng,
    low: i64,
    high: i64,
    count: usize,
    close: fn(&mut Rng) -> Option<f64>,
) -> Dataset {
    let span = u64::try_from(high - low + 1).unwrap();
    let mut times: Vec<i64> = (0..count)
        .map(|_| low + i64::try_from(rng.next_u64() % span).unwrap())
        .collect();
    times.sort_unstable();
    let pairs: Vec<(i64, Option<f64>)> = times.into_iter().map(|time| (time, close(rng))).collect();
    bars_with_gaps(&pairs)
}

/// A random number from 0 to `n - 1`.
pub(crate) fn below(rng: &mut Rng, n: usize) -> usize {
    usize::try_from(rng.next_u64() % u64::try_from(n).unwrap()).unwrap()
}

fn time_values(input: &Dataset) -> Vec<i64> {
    match input.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => times.iter().map(|t| t.0).collect(),
        other => panic!("expected a time key, got {other:?}"),
    }
}
