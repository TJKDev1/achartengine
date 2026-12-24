//! Datasets and helpers the tests share.

use crate::{hand_orders_schema, orders_schema};
use achart_core::{
    Change, Column, ColumnValues, Context, Dataset, Input, Node, NodeDescription, Rng, Schema,
    Timestamp, Validity,
};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A description for a node the test builds itself.
pub(crate) fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// What `node` makes of `inputs` in one reset, outside a graph.
pub(crate) fn run_node(node: &mut impl Node, inputs: &[&Dataset]) -> Vec<Dataset> {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, true);
    let inputs: Vec<Input<'_>> = inputs
        .iter()
        .map(|&dataset| Input {
            dataset,
            changes: &[],
        })
        .collect();
    node.update(&mut context, &inputs)
        .unwrap()
        .into_iter()
        .map(|mut changes| match changes.pop() {
            Some(Change::Reset(dataset)) => dataset,
            other => panic!("a new node resets, got {other:?}"),
        })
        .collect()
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

/// Market orders for one bar, one per `(time, quantity)`, each with its row as its id.
pub(crate) fn orders_from(rows: &[(i64, Option<f64>)]) -> Dataset {
    let rows: Vec<(i64, Option<f64>, Option<f64>)> = rows
        .iter()
        .map(|&(time, quantity)| (time, quantity, None))
        .collect();
    limit_orders_from(&rows)
}

/// Orders for one bar, one per `(time, quantity, limit)`, each with its row as its id. A
/// missing limit makes a market order.
pub(crate) fn limit_orders_from(rows: &[(i64, Option<f64>, Option<f64>)]) -> Dataset {
    let rows: Vec<TestOrder> = (0..)
        .zip(rows)
        .map(|(id, &(time, quantity, limit))| TestOrder {
            id: Some(id),
            quantity,
            limit,
            ..TestOrder::blank(time)
        })
        .collect();
    orders_dataset(&rows)
}

/// One row of orders, for [`orders_dataset`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct TestOrder {
    pub(crate) time: i64,
    pub(crate) id: Option<i64>,
    pub(crate) quantity: Option<f64>,
    pub(crate) limit: Option<f64>,
    pub(crate) stop: Option<f64>,
    pub(crate) until: Option<i64>,
    pub(crate) cancels: Option<i64>,
    pub(crate) closes: Option<bool>,
    pub(crate) replaces: Option<i64>,
    pub(crate) stop_loss: Option<f64>,
    pub(crate) take_profit: Option<f64>,
    /// Only of an order placed by hand.
    pub(crate) strategy: Option<bool>,
}

impl TestOrder {
    /// A row at `time` with id 0 and nothing else, which is no order.
    pub(crate) fn blank(time: i64) -> Self {
        Self {
            time,
            id: Some(0),
            quantity: None,
            limit: None,
            stop: None,
            until: None,
            cancels: None,
            closes: None,
            replaces: None,
            stop_loss: None,
            take_profit: None,
            strategy: None,
        }
    }

    /// A market order for one bar at `time`, with id 0.
    pub(crate) fn market(time: i64, quantity: f64) -> Self {
        Self {
            quantity: Some(quantity),
            ..Self::blank(time)
        }
    }

    /// A row at `time` that cancels the order placed at `order` with id `id`.
    pub(crate) fn cancel(time: i64, order: i64, id: i64) -> Self {
        Self {
            id: Some(id),
            cancels: Some(order),
            ..Self::blank(time)
        }
    }
}

/// A timestamp column, missing where the value is `None`.
fn time_column(rows: &[Option<i64>], name: &str) -> Column {
    let validity = Validity::from_bools(rows.iter().map(Option::is_some));
    let values = rows
        .iter()
        .map(|time| Timestamp(time.unwrap_or(0)))
        .collect();
    Column::with_validity(name, ColumnValues::Timestamp(values), validity)
}

/// A bool column, missing where the value is `None`. A missing row holds `true`, so a node that
/// reads it gives a result the tests notice.
fn bool_column(rows: &[Option<bool>], name: &str) -> Column {
    let validity = Validity::from_bools(rows.iter().map(Option::is_some));
    let values = rows.iter().map(|value| value.unwrap_or(true)).collect();
    Column::with_validity(name, ColumnValues::Bool(values), validity)
}

/// Orders of `orders_schema`, one per `TestOrder`.
pub(crate) fn full_orders_dataset(rows: &[TestOrder]) -> Dataset {
    let mut columns = orders_dataset(rows).columns().to_vec();
    let closes: Vec<_> = rows.iter().map(|row| row.closes).collect();
    let replaces: Vec<_> = rows.iter().map(|row| row.replaces).collect();
    let stop_losses: Vec<_> = rows.iter().map(|row| row.stop_loss).collect();
    let take_profits: Vec<_> = rows.iter().map(|row| row.take_profit).collect();
    columns.push(bool_column(&closes, "closes"));
    columns.push(time_column(&replaces, "replaces"));
    columns.push(column_with_gaps("stop_loss", &stop_losses));
    columns.push(column_with_gaps("take_profit", &take_profits));
    Dataset::new(columns, Some("time")).unwrap()
}

/// Orders of `hand_orders_schema`, one per `TestOrder`.
pub(crate) fn hand_orders_dataset(rows: &[TestOrder]) -> Dataset {
    let mut columns = full_orders_dataset(rows).columns().to_vec();
    let strategy: Vec<_> = rows.iter().map(|row| row.strategy).collect();
    columns.push(bool_column(&strategy, "strategy"));
    Dataset::new(columns, Some("time")).unwrap()
}

/// Orders of a strategy from before ADR 0105, one per `TestOrder`, without its columns.
pub(crate) fn orders_dataset(rows: &[TestOrder]) -> Dataset {
    let column = |rows: Vec<Option<f64>>, name| column_with_gaps(name, &rows);
    let time_column = |rows: Vec<Option<i64>>, name| time_column(&rows, name);
    let ids: Vec<Option<i64>> = rows.iter().map(|row| row.id).collect();
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(rows.iter().map(|row| Timestamp(row.time)).collect()),
            ),
            // A missing id holds 1000, as `column_with_gaps` does.
            Column::with_validity(
                "id",
                ColumnValues::I64(ids.iter().map(|id| id.unwrap_or(1000)).collect()),
                Validity::from_bools(ids.iter().map(Option::is_some)),
            ),
            column(rows.iter().map(|row| row.quantity).collect(), "quantity"),
            column(rows.iter().map(|row| row.limit).collect(), "limit"),
            column(rows.iter().map(|row| row.stop).collect(), "stop"),
            time_column(rows.iter().map(|row| row.until).collect(), "until"),
            time_column(rows.iter().map(|row| row.cancels).collect(), "cancels"),
        ],
        Some("time"),
    )
    .unwrap()
}

/// What an unconnected input for orders placed by hand reads.
pub(crate) fn no_hand_orders() -> Dataset {
    Dataset::empty(&hand_orders_schema()).unwrap()
}

/// The schema of a strategy from before ADR 0105, which has none of its columns, as the datasets of
/// [`orders_dataset`] have none.
pub(crate) fn older_orders_schema() -> Schema {
    Schema {
        columns: orders_dataset(&[]).schema().columns,
        ..orders_schema()
    }
}

/// The values of the string column `name` of `dataset`, `None` where missing.
pub(crate) fn strings(dataset: &Dataset, name: &str) -> Vec<Option<String>> {
    let column = dataset.column(name).unwrap();
    let ColumnValues::Str(values) = &column.values else {
        panic!("expected a string column {name}, got {column:?}");
    };
    let rows = 0..dataset.row_count();
    rows.map(|row| {
        column
            .is_valid(row)
            .then(|| values.get(row).unwrap().into())
    })
    .collect()
}

/// The values of the bool column `name` of `dataset`, `None` where missing.
pub(crate) fn bools(dataset: &Dataset, name: &str) -> Vec<Option<bool>> {
    let column = dataset.column(name).unwrap();
    let ColumnValues::Bool(values) = &column.values else {
        panic!("expected a bool column {name}, got {column:?}");
    };
    let rows = values.iter().enumerate();
    rows.map(|(row, &value)| column.is_valid(row).then_some(value))
        .collect()
}

/// The times in the timestamp column `name` of `dataset`, `None` where missing.
pub(crate) fn times_with_gaps(dataset: &Dataset, name: &str) -> Vec<Option<i64>> {
    let column = dataset.column(name).unwrap();
    let rows = timestamps(dataset, name).into_iter().enumerate();
    rows.map(|(row, time)| column.is_valid(row).then_some(time))
        .collect()
}

/// The values of the `i64` column `name` of `dataset`.
pub(crate) fn integers(dataset: &Dataset, name: &str) -> Vec<i64> {
    match dataset.column(name).map(|column| &column.values) {
        Some(ColumnValues::I64(values)) => values.clone(),
        other => panic!("expected an i64 column {name}, got {other:?}"),
    }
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
