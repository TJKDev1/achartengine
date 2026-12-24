//! What the broker answers, as rows that a test can write down.

use super::BacktestBroker;
use crate::UNTIL_CANCELLED;
use crate::test_support::{
    Bar, TestOrder, bars_with_range, bools, full_orders_dataset, hand_orders_dataset, integers,
    run_node, times, timestamps, values,
};
use achart_core::Dataset;
use alloc::vec::Vec;

/// A row of the fills as `(time, order, id, quantity, price, remaining)`.
pub(super) type Row = (i64, i64, i64, f64, Option<f64>, f64);
/// A row of the open orders as `(time, id, whether it is the strategy's, remaining)`.
pub(super) type Open = (i64, i64, bool, f64);

/// What the broker makes of its inputs.
#[derive(Debug, PartialEq)]
pub(super) struct Answers {
    pub(super) fills: Vec<Row>,
    pub(super) hand_fills: Vec<Row>,
    /// The position after the last bar.
    pub(super) position: Option<f64>,
    pub(super) open: Vec<Open>,
}

/// What the broker makes of `bars`, the strategy's `orders` and those placed by `hand`.
pub(super) fn run(bars: &[Bar], orders: &[TestOrder], hand: &[TestOrder]) -> Answers {
    let inputs = [
        &bars_with_range(bars),
        &full_orders_dataset(orders),
        &hand_orders_dataset(hand),
    ];
    let outputs = run_node(&mut BacktestBroker::new(), &inputs);
    let [fills, positions, hand_fills, open] = &outputs[..] else {
        panic!("four outputs, got {outputs:?}");
    };
    Answers {
        fills: rows(fills),
        hand_fills: rows(hand_fills),
        position: values(positions, "position").pop().unwrap(),
        open: open_rows(open),
    }
}

fn rows(fills: &Dataset) -> Vec<Row> {
    let quantities = values(fills, "quantity");
    let remaining = values(fills, "remaining");
    let names = timestamps(fills, "order")
        .into_iter()
        .zip(integers(fills, "id"));
    let amounts = quantities
        .into_iter()
        .zip(values(fills, "price"))
        .zip(remaining);
    times(fills)
        .into_iter()
        .zip(names.zip(amounts))
        .map(|(time, ((order, id), ((quantity, price), remaining)))| {
            (
                time,
                order,
                id,
                quantity.unwrap(),
                price,
                remaining.unwrap(),
            )
        })
        .collect()
}

fn open_rows(open: &Dataset) -> Vec<Open> {
    let names = times(open).into_iter().zip(integers(open, "id"));
    let about = bools(open, "strategy")
        .into_iter()
        .zip(values(open, "remaining"));
    names
        .zip(about)
        .map(|((time, id), (strategy, remaining))| {
            (time, id, strategy.unwrap(), remaining.unwrap())
        })
        .collect()
}

/// The row at `time` that says the order at `order` with id 0 rests with `remaining` open.
pub(super) fn rests(time: i64, order: i64, remaining: f64) -> Row {
    (time, order, 0, 0.0, None, remaining)
}

/// The row at `time` that fills all of the order at `order` with id 0.
pub(super) fn filled(time: i64, order: i64, quantity: f64, price: f64) -> Row {
    (time, order, 0, quantity, Some(price), 0.0)
}

/// The row at `time` that ends the order at `order` with id 0 unfilled.
pub(super) fn closed(time: i64, order: i64) -> Row {
    (time, order, 0, 0.0, None, 0.0)
}

/// `row` about the order with this `id`.
pub(super) fn with_id(row: Row, id: i64) -> Row {
    (row.0, row.1, id, row.3, row.4, row.5)
}

/// A bar at `time` that opens and closes at 100 and trades from `low` to `high`.
pub(super) fn bar(time: i64, low: f64, high: f64) -> Bar {
    Bar {
        time,
        open: Some(100.0),
        high: Some(high),
        low: Some(low),
        close: Some(100.0),
    }
}

/// A bar at `time` that trades from 99 to 101.
pub(super) fn quiet(time: i64) -> Bar {
    bar(time, 99.0, 101.0)
}

/// `order`, resting until it fills or is cancelled.
pub(super) fn resting(order: TestOrder) -> TestOrder {
    TestOrder {
        until: Some(UNTIL_CANCELLED.0),
        ..order
    }
}

/// A limit order at `time` for `quantity` at `limit` that rests.
pub(super) fn limit(time: i64, quantity: f64, limit: f64) -> TestOrder {
    resting(TestOrder {
        limit: Some(limit),
        ..TestOrder::market(time, quantity)
    })
}

/// A stop order at `time` for `quantity` at `stop` that rests.
pub(super) fn stop(time: i64, quantity: f64, stop: f64) -> TestOrder {
    resting(TestOrder {
        stop: Some(stop),
        ..TestOrder::market(time, quantity)
    })
}

/// `order`, as one that only closes.
pub(super) fn closing(order: TestOrder) -> TestOrder {
    TestOrder {
        closes: Some(true),
        ..order
    }
}

/// `order` with this `id`.
pub(super) fn with_name(order: TestOrder, id: i64) -> TestOrder {
    TestOrder {
        id: Some(id),
        ..order
    }
}
