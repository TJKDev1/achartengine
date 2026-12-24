//! Orders that rest, expire, are cancelled, or wait for a stop (ADR 0049).

use super::BacktestBroker;
use crate::UNTIL_CANCELLED;
use crate::test_support::{
    Bar, TestOrder, bars_with_range, integers, no_hand_orders, orders_dataset, run_node, times,
    timestamps, values,
};
use achart_core::Dataset;
use alloc::vec::Vec;

/// A row of the fills as `(time, order, quantity, price, remaining)`.
type Row = (i64, i64, f64, Option<f64>, f64);

/// The fills and positions the broker makes of `bars` and `orders`.
fn run(bars: &[Bar], orders: &[TestOrder]) -> (Vec<Row>, Vec<Option<f64>>) {
    let bars = bars_with_range(bars);
    let orders = orders_dataset(orders);
    let inputs = [&bars, &orders, &no_hand_orders()];
    let [fills, positions, _, _] = run_node(&mut BacktestBroker::new(), &inputs)
        .try_into()
        .unwrap();
    (rows(&fills), values(&positions, "position"))
}

/// The row at `time` that says the order at `order` rests with `remaining` open.
fn rests(time: i64, order: i64, remaining: f64) -> Row {
    (time, order, 0.0, None, remaining)
}

/// The row at `time` that fills the order at `order` with `quantity` at `price`.
fn filled(time: i64, order: i64, quantity: f64, price: f64) -> Row {
    (time, order, quantity, Some(price), 0.0)
}

/// The row at `time` that closes the order at `order` unfilled.
fn closed(time: i64, order: i64) -> Row {
    (time, order, 0.0, None, 0.0)
}

fn rows(fills: &Dataset) -> Vec<Row> {
    let quantities = values(fills, "quantity");
    let remaining = values(fills, "remaining");
    times(fills)
        .into_iter()
        .zip(timestamps(fills, "order"))
        .zip(quantities.into_iter().zip(values(fills, "price")))
        .zip(remaining)
        .map(|(((time, order), (quantity, price)), remaining)| {
            (time, order, quantity.unwrap(), price, remaining.unwrap())
        })
        .collect()
}

/// A bar at `time` with every price.
fn bar(time: i64, open: f64, high: f64, low: f64, close: f64) -> Bar {
    Bar {
        time,
        open: Some(open),
        high: Some(high),
        low: Some(low),
        close: Some(close),
    }
}

/// A bar at `time` that opens and closes at 100 and trades from 99 to 101.
fn quiet(time: i64) -> Bar {
    bar(time, 100.0, 101.0, 99.0, 100.0)
}

/// A limit order dated 10 for `quantity` at `limit`, living until `until`.
fn limit_order(quantity: f64, limit: f64, until: Option<i64>) -> TestOrder {
    TestOrder {
        limit: Some(limit),
        until,
        ..TestOrder::market(10, quantity)
    }
}

const REST_UNTIL_CANCELLED: Option<i64> = Some(UNTIL_CANCELLED.0);

#[test]
fn an_order_until_cancelled_rests_and_fills_in_a_later_bar() {
    let reached = [
        quiet(10),
        quiet(20),
        bar(30, 100.0, 104.0, 96.0, 100.0),
        quiet(40),
    ];
    for (quantity, limit, case) in [(1.0, 97.0, "a buy"), (-1.0, 103.0, "a sell")] {
        let (fills, positions) = run(
            &reached,
            &[limit_order(quantity, limit, REST_UNTIL_CANCELLED)],
        );
        assert_eq!(
            fills,
            [rests(20, 10, quantity), filled(30, 10, quantity, limit)],
            "{case}: a row at 20 says it rests, with its sign"
        );
        assert_eq!(
            positions,
            [Some(0.0), Some(0.0), Some(quantity), Some(quantity)],
            "{case}"
        );
    }
}

#[test]
fn an_order_with_an_until_trades_to_that_time_and_closes_after_it() {
    let reach_at = |time: Option<i64>| {
        [10, 20, 30, 40].map(|t| {
            if Some(t) == time {
                bar(t, 100.0, 101.0, 94.0, 100.0)
            } else {
                quiet(t)
            }
        })
    };
    for (until, reached, expected, case) in [
        (
            30,
            None,
            [rests(20, 10, 1.0), closed(40, 10)].as_slice(),
            "it closes at the first bar after 30",
        ),
        (
            30,
            Some(30),
            &[rests(20, 10, 1.0), filled(30, 10, 1.0, 95.0)],
            "a bar at its until trades",
        ),
        (
            30,
            Some(40),
            &[rests(20, 10, 1.0), closed(40, 10)],
            "a bar after its until doesn't",
        ),
        (
            15,
            Some(20),
            &[closed(20, 10)],
            "an until before the first bar closes it there unfilled",
        ),
    ] {
        let order = limit_order(1.0, 95.0, Some(until));
        let (fills, _) = run(&reach_at(reached), &[order]);
        assert_eq!(fills, expected, "{case}");
    }
}

#[test]
fn a_cancel_closes_a_resting_order_before_the_next_bar_trades() {
    let bars = [
        quiet(10),
        quiet(20),
        bar(30, 100.0, 101.0, 94.0, 100.0),
        quiet(40),
    ];
    let order = limit_order(1.0, 95.0, REST_UNTIL_CANCELLED);
    let (fills, positions) = run(&bars, &[order, TestOrder::cancel(20, 10, 0)]);
    assert_eq!(
        fills,
        [rests(20, 10, 1.0), closed(30, 10)],
        "the cancel at 20 closes it at 30, though 30 reaches its limit"
    );
    assert_eq!(positions, [Some(0.0); 4]);
    let (fills, positions) = run(&bars, &[order, TestOrder::cancel(30, 10, 0)]);
    assert_eq!(
        fills,
        [rests(20, 10, 1.0), filled(30, 10, 1.0, 95.0)],
        "a cancel at 30 comes after the fill, and does nothing"
    );
    assert_eq!(positions, [Some(0.0), Some(0.0), Some(1.0), Some(1.0)]);
}

#[test]
fn a_cancel_names_its_order_by_time_and_id() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    let order = limit_order(1.0, 95.0, REST_UNTIL_CANCELLED);
    for (cancel, case) in [
        (TestOrder::cancel(20, 10, 1), "another id"),
        (TestOrder::cancel(20, 5, 0), "another time"),
    ] {
        let (fills, _) = run(&bars, &[order, cancel]);
        assert_eq!(fills, [rests(20, 10, 1.0)], "{case}: it still rests");
    }
    let (fills, _) = run(&bars, &[TestOrder::cancel(5, 10, 0), order]);
    assert_eq!(
        fills,
        [rests(20, 10, 1.0)],
        "a cancel dated before its order cancels nothing, at 20 or later"
    );
}

#[test]
fn an_order_and_its_cancel_before_one_bar_never_trade() {
    let bars = [quiet(10), bar(20, 94.0, 95.0, 93.0, 94.0)];
    let order = limit_order(1.0, 95.0, REST_UNTIL_CANCELLED);
    let (fills, positions) = run(&bars, &[order, TestOrder::cancel(10, 10, 0)]);
    assert_eq!(fills, [closed(20, 10)], "closed, never rested");
    assert_eq!(positions, [Some(0.0), Some(0.0)]);
}

/// A case of one order in a bar that opens at 100 and trades from 96 to 104:
/// `(quantity, stop, limit, price filled at, case)`.
type StopCase = (f64, f64, Option<f64>, Option<f64>, &'static str);

/// Checks that each order of `cases`, for one bar, fills where the case says or closes.
fn check_stops(cases: &[StopCase]) {
    let bars = [quiet(10), bar(20, 100.0, 104.0, 96.0, 101.0)];
    for &(quantity, stop, limit, price, case) in cases {
        let order = TestOrder {
            stop: Some(stop),
            limit,
            ..TestOrder::market(10, quantity)
        };
        let (fills, _) = run(&bars, &[order]);
        let filled = if price.is_some() { quantity } else { 0.0 };
        assert_eq!(fills, [(20, 10, filled, price, 0.0)], "{case}");
    }
}

#[test]
fn a_stop_order_fills_at_its_stop_or_at_the_open_past_it() {
    check_stops(&[
        (
            1.0,
            103.0,
            None,
            Some(103.0),
            "a buy stop reached in the bar",
        ),
        (1.0, 104.0, None, Some(104.0), "a buy stop at the high"),
        (1.0, 105.0, None, None, "a buy stop above the high"),
        (1.0, 99.0, None, Some(100.0), "a buy stop the open is past"),
        (
            -1.0,
            97.0,
            None,
            Some(97.0),
            "a sell stop reached in the bar",
        ),
        (-1.0, 96.0, None, Some(96.0), "a sell stop at the low"),
        (-1.0, 95.0, None, None, "a sell stop below the low"),
        (
            -1.0,
            101.0,
            None,
            Some(100.0),
            "a sell stop the open is past",
        ),
        (1.0, f64::NAN, None, None, "a NaN stop"),
    ]);
}

#[test]
fn a_stop_limit_order_trades_as_a_limit_order_from_its_stop() {
    check_stops(&[
        (
            1.0,
            103.0,
            Some(103.5),
            Some(103.0),
            "a buy whose limit allows its stop",
        ),
        (
            1.0,
            103.0,
            Some(102.0),
            None,
            "a buy whose limit is below its stop",
        ),
        (1.0, 105.0, Some(106.0), None, "a buy never reached"),
        (
            1.0,
            99.0,
            Some(100.5),
            Some(100.0),
            "a buy past at the open, limited above it",
        ),
        (
            1.0,
            99.0,
            Some(98.0),
            Some(98.0),
            "a buy past at the open, limited above the low",
        ),
        (
            1.0,
            99.0,
            Some(95.0),
            None,
            "a buy past at the open, limited below the low",
        ),
        (
            -1.0,
            97.0,
            Some(96.5),
            Some(97.0),
            "a sell whose limit allows its stop",
        ),
        (
            -1.0,
            101.0,
            Some(102.0),
            Some(102.0),
            "a sell past at the open, limited below the high",
        ),
        (1.0, 103.0, Some(f64::INFINITY), None, "an infinite limit"),
    ]);
}

#[test]
fn a_stop_limit_reached_in_a_bar_rests_as_a_limit_order() {
    let bars = [
        quiet(10),
        bar(20, 100.0, 104.0, 99.0, 101.0),
        bar(30, 101.0, 102.0, 97.0, 98.0),
    ];
    let order = TestOrder {
        stop: Some(103.0),
        limit: Some(102.0),
        until: REST_UNTIL_CANCELLED,
        ..TestOrder::market(10, 1.0)
    };
    let (fills, _) = run(&bars, &[order]);
    assert_eq!(
        fills,
        [rests(20, 10, 1.0), filled(30, 10, 1.0, 101.0)],
        "reached at 20, it fills at 30's open below its limit, though 30 stays below its stop"
    );
}

#[test]
fn a_stop_waits_for_a_bar_with_a_high_and_a_low() {
    for (high, low, case) in [
        (None, Some(96.0), "no high"),
        (Some(104.0), None, "no low"),
        (Some(f64::NAN), Some(96.0), "a NaN high"),
    ] {
        let bars = [
            quiet(10),
            Bar {
                time: 20,
                open: Some(100.0),
                high,
                low,
                close: Some(101.0),
            },
            bar(30, 100.0, 101.0, 96.0, 98.0),
        ];
        let order = TestOrder {
            stop: Some(97.0),
            ..TestOrder::market(10, -1.0)
        };
        let (fills, _) = run(&bars, &[order]);
        assert_eq!(
            fills,
            [rests(20, 10, -1.0), filled(30, 10, -1.0, 97.0)],
            "{case}: the order for one bar rests at 20 and trades at 30"
        );
    }
}

#[test]
fn an_order_named_like_one_before_is_skipped() {
    let bars = [quiet(10), quiet(20)];
    let orders = [
        TestOrder::market(10, 1.0),
        TestOrder::market(10, 2.0),
        TestOrder {
            id: Some(1),
            ..TestOrder::market(10, 3.0)
        },
        TestOrder {
            id: None,
            ..TestOrder::market(10, 4.0)
        },
    ];
    let bars_dataset = bars_with_range(&bars);
    let [fills, positions, _, _] = run_node(
        &mut BacktestBroker::new(),
        &[&bars_dataset, &orders_dataset(&orders), &no_hand_orders()],
    )
    .try_into()
    .unwrap();
    assert_eq!(
        rows(&fills),
        [filled(20, 10, 1.0, 100.0), filled(20, 10, 3.0, 100.0)],
        "the second id 0 is skipped, and an order with no id is none"
    );
    assert_eq!(integers(&fills, "id"), [0, 1]);
    assert_eq!(values(&positions, "position"), [Some(0.0), Some(4.0)]);
}
