//! Datasets and helpers the tests share.

use achart_core::{
    Column, ColumnValues, Context, Dataset, NodeDescription, Recompute, Rng, Timestamp, Validity,
};
use alloc::borrow::ToOwned;
use alloc::vec;
use alloc::vec::Vec;

/// A description for a node the test builds itself.
pub(crate) fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
    }
}

/// What `computation` makes of `inputs`, outside a graph.
pub(crate) fn recompute(computation: &mut impl Recompute, inputs: &[&Dataset]) -> Vec<Dataset> {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, true);
    computation.recompute(&mut context, inputs).unwrap()
}

/// `time` and an `f64` column `name`, keyed by `time`, missing where the value is `None`.
pub(crate) fn line(name: &str, rows: &[(i64, Option<f64>)]) -> Dataset {
    let times = rows.iter().map(|&(t, _)| Timestamp(t)).collect();
    let values: Vec<Option<f64>> = rows.iter().map(|&(_, value)| value).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            column_with_gaps(name, &values),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Bars with `time`, `open` and `close`, one per `(time, open, close)`.
pub(crate) fn bars_from(rows: &[(i64, Option<f64>, Option<f64>)]) -> Dataset {
    let times = rows.iter().map(|&(t, _, _)| Timestamp(t)).collect();
    let opens: Vec<Option<f64>> = rows.iter().map(|&(_, open, _)| open).collect();
    let closes: Vec<Option<f64>> = rows.iter().map(|&(_, _, close)| close).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            column_with_gaps("open", &opens),
            column_with_gaps("close", &closes),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Orders, one per `(time, quantity)`.
pub(crate) fn orders_from(rows: &[(i64, Option<f64>)]) -> Dataset {
    line("quantity", rows)
}

/// The times of `dataset`'s key.
pub(crate) fn times(dataset: &Dataset) -> Vec<i64> {
    match dataset.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => times.iter().map(|t| t.0).collect(),
        other => panic!("expected a time key, got {other:?}"),
    }
}

/// The values of the `f64` column `name` of `dataset`, `None` where missing.
pub(crate) fn values(dataset: &Dataset, name: &str) -> Vec<Option<f64>> {
    match dataset.column(name) {
        Some(
            column @ Column {
                values: ColumnValues::F64(values),
                ..
            },
        ) => values
            .iter()
            .enumerate()
            .map(|(row, &value)| column.is_valid(row).then_some(value))
            .collect(),
        other => panic!("expected an f64 column {name}, got {other:?}"),
    }
}

/// An `f64` column, missing where the value is `None`. A missing row holds 1000, far from the
/// other values, so a node that reads it gives a result the tests notice.
fn column_with_gaps(name: &str, values: &[Option<f64>]) -> Column {
    let placeholders = values.iter().map(|value| value.unwrap_or(1000.0)).collect();
    let validity = Validity::from_bools(values.iter().map(Option::is_some));
    Column::with_validity(name, ColumnValues::F64(placeholders), validity)
}
