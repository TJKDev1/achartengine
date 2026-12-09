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

/// Bars with `time`, `open`, `high`, `low` and `close`, one per `(time, open, close)`. Each bar
/// trades only between its open and close, or at the one of them it has, and has no high or
/// low where both are missing.
pub(crate) fn bars_from(rows: &[(i64, Option<f64>, Option<f64>)]) -> Dataset {
    let rows: Vec<Bar> = rows
        .iter()
        .map(|&(time, open, close)| {
            let prices = || {
                open.into_iter()
                    .chain(close)
                    .filter(|price| price.is_finite())
            };
            Bar {
                time,
                open,
                high: prices().reduce(f64::max),
                low: prices().reduce(f64::min),
                close,
            }
        })
        .collect();
    bars_with_range(&rows)
}

/// One bar's time and prices, for [`bars_with_range`].
#[derive(Clone, Copy)]
pub(crate) struct Bar {
    pub(crate) time: i64,
    pub(crate) open: Option<f64>,
    pub(crate) high: Option<f64>,
    pub(crate) low: Option<f64>,
    pub(crate) close: Option<f64>,
}

/// Bars with `time`, `open`, `high`, `low` and `close`, one per `Bar`.
pub(crate) fn bars_with_range(rows: &[Bar]) -> Dataset {
    let prices =
        |price: fn(&Bar) -> Option<f64>| -> Vec<Option<f64>> { rows.iter().map(price).collect() };
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(rows.iter().map(|bar| Timestamp(bar.time)).collect()),
            ),
            column_with_gaps("open", &prices(|bar| bar.open)),
            column_with_gaps("high", &prices(|bar| bar.high)),
            column_with_gaps("low", &prices(|bar| bar.low)),
            column_with_gaps("close", &prices(|bar| bar.close)),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Market orders, one per `(time, quantity)`.
pub(crate) fn orders_from(rows: &[(i64, Option<f64>)]) -> Dataset {
    let rows: Vec<(i64, Option<f64>, Option<f64>)> = rows
        .iter()
        .map(|&(time, quantity)| (time, quantity, None))
        .collect();
    limit_orders_from(&rows)
}

/// Orders, one per `(time, quantity, limit)`. A missing limit makes a market order.
pub(crate) fn limit_orders_from(rows: &[(i64, Option<f64>, Option<f64>)]) -> Dataset {
    let times = rows.iter().map(|&(t, _, _)| Timestamp(t)).collect();
    let quantities: Vec<Option<f64>> = rows.iter().map(|&(_, quantity, _)| quantity).collect();
    let limits: Vec<Option<f64>> = rows.iter().map(|&(_, _, limit)| limit).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            column_with_gaps("quantity", &quantities),
            column_with_gaps("limit", &limits),
        ],
        Some("time"),
    )
    .unwrap()
}

/// The times in the timestamp column `name` of `dataset`.
pub(crate) fn timestamps(dataset: &Dataset, name: &str) -> Vec<i64> {
    match dataset.column(name).map(|column| &column.values) {
        Some(ColumnValues::Timestamp(times)) => times.iter().map(|t| t.0).collect(),
        other => panic!("expected a timestamp column {name}, got {other:?}"),
    }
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
