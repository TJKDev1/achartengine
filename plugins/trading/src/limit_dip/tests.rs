use super::{LimitDip, LimitDipSettings};
use crate::test_support::{integers, line, recompute, times, timestamps, values};
use crate::{UNTIL_CANCELLED, orders_schema};
use achart_core::{
    Column, ColumnMeta, ColumnValues, Dataset, Licence, Precision, Schema, Timestamp, Unit,
    Validity,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Buys 2 at 10% below the close, cancels a buy that rested 2 bars, takes its profit 20% above
/// what it paid and stops its loss 10% below.
const SETTINGS: LimitDipSettings = LimitDipSettings {
    dip: 0.1,
    target: 0.2,
    stop_loss: 0.1,
    patience: 2,
    quantity: 2.0,
};

/// Bars at times 10, 20, 30 and so on, closing at each of `closes`.
fn bars(closes: &[f64]) -> Dataset {
    let rows: Vec<(i64, Option<f64>)> = (1..)
        .zip(closes)
        .map(|(n, &close)| (10 * n, Some(close)))
        .collect();
    line("close", &rows)
}

/// A row of fills as `(time, order, quantity, price, remaining)`, about an order with id 0.
type FillRow = (i64, i64, f64, Option<f64>, Option<f64>);

/// Fills, one per row.
fn fills(rows: &[FillRow]) -> Dataset {
    fills_with_ids(rows, &vec![0; rows.len()])
}

/// Fills, one per row, about the orders with `ids`.
fn fills_with_ids(rows: &[FillRow], ids: &[i64]) -> Dataset {
    let timestamps =
        |values: Vec<i64>| ColumnValues::Timestamp(values.into_iter().map(Timestamp).collect());
    let optional = |name, values: Vec<Option<f64>>| {
        let validity = Validity::from_bools(values.iter().map(Option::is_some));
        let values = values.iter().map(|value| value.unwrap_or(0.0)).collect();
        Column::with_validity(name, ColumnValues::F64(values), validity)
    };
    Dataset::new(
        vec![
            Column::new("time", timestamps(rows.iter().map(|row| row.0).collect())),
            Column::new("order", timestamps(rows.iter().map(|row| row.1).collect())),
            Column::new("id", ColumnValues::I64(ids.to_vec())),
            Column::new(
                "quantity",
                ColumnValues::F64(rows.iter().map(|row| row.2).collect()),
            ),
            optional("price", rows.iter().map(|row| row.3).collect()),
            optional("remaining", rows.iter().map(|row| row.4).collect()),
        ],
        Some("time"),
    )
    .unwrap()
}

/// What a row of orders does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    /// Buys or sells: `time`, `quantity`, `limit`, `stop`, and whether it lives one bar.
    Place(i64, f64, Option<f64>, Option<f64>, Lifetime),
    /// Cancels the order placed at the second time.
    Cancel(i64, i64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lifetime {
    OneBar,
    UntilCancelled,
}

/// A buy of 2 limited at `limit`, until cancelled.
fn buy(time: i64, limit: f64) -> Action {
    Action::Place(time, 2.0, Some(limit), None, Lifetime::UntilCancelled)
}

/// A sale of `quantity` at a stop of `stop`, until cancelled.
fn stop_loss(time: i64, quantity: f64, stop: f64) -> Action {
    Action::Place(time, -quantity, None, Some(stop), Lifetime::UntilCancelled)
}

/// A sale of `quantity` limited at `limit`, for one bar.
fn take_profit(time: i64, quantity: f64, limit: f64) -> Action {
    Action::Place(time, -quantity, Some(limit), None, Lifetime::OneBar)
}

/// What the strategy does for `bars` and `fills`.
fn actions(bars: &Dataset, fills: &Dataset) -> Vec<Action> {
    let [orders] = recompute(&mut LimitDip::new(SETTINGS).unwrap(), &[bars, fills])
        .try_into()
        .unwrap();
    let untagged = Schema {
        tags: Vec::new(),
        ..orders_schema()
    };
    assert_eq!(
        orders.schema(),
        untagged,
        "a dataset's own schema has no tags"
    );
    assert!(
        integers(&orders, "id").iter().all(|&id| id == 0),
        "every order has id 0"
    );
    let until_times = optional_timestamps(&orders, "until");
    let cancels = optional_timestamps(&orders, "cancels");
    let quantities = values(&orders, "quantity");
    let limits = values(&orders, "limit");
    let stops = values(&orders, "stop");
    times(&orders)
        .into_iter()
        .enumerate()
        .map(|(row, time)| match (cancels[row], quantities[row]) {
            (Some(order), None) => Action::Cancel(time, order),
            (None, Some(quantity)) => {
                let lifetime = match until_times[row] {
                    None => Lifetime::OneBar,
                    Some(until) if until == UNTIL_CANCELLED.0 => Lifetime::UntilCancelled,
                    Some(until) => panic!("an until of {until}"),
                };
                Action::Place(time, quantity, limits[row], stops[row], lifetime)
            }
            other => panic!("row {row} is neither a cancel nor an order: {other:?}"),
        })
        .collect()
}

/// The values of the timestamp column `name`, `None` where missing.
fn optional_timestamps(dataset: &Dataset, name: &str) -> Vec<Option<i64>> {
    let column = dataset.column(name).unwrap();
    timestamps(dataset, name)
        .into_iter()
        .enumerate()
        .map(|(row, time)| column.is_valid(row).then_some(time))
        .collect()
}

#[test]
fn the_settings_must_be_in_range() {
    let with = |change: fn(&mut LimitDipSettings)| {
        let mut settings = SETTINGS;
        change(&mut settings);
        settings
    };
    for (settings, valid, case) in [
        (SETTINGS, true, "all fine"),
        (with(|s| s.dip = 0.0), false, "no dip"),
        (with(|s| s.dip = 1.0), false, "a dip of all of it"),
        (with(|s| s.dip = f64::NAN), false, "a NaN dip"),
        (with(|s| s.target = 0.0), false, "no target"),
        (with(|s| s.target = 1.5), true, "a target past 100%"),
        (
            with(|s| s.target = f64::INFINITY),
            false,
            "an infinite target",
        ),
        (with(|s| s.stop_loss = 0.0), false, "no stop-loss"),
        (
            with(|s| s.stop_loss = 1.0),
            false,
            "a stop-loss of all of it",
        ),
        (with(|s| s.patience = 0), false, "no patience"),
        (with(|s| s.patience = 1), true, "a bar of patience"),
        (with(|s| s.quantity = 0.0), false, "no quantity"),
        (with(|s| s.quantity = f64::NAN), false, "a NaN quantity"),
    ] {
        assert_eq!(LimitDip::new(settings).is_some(), valid, "{case}");
    }
}

#[test]
fn it_bids_below_the_close_until_cancelled_and_waits_for_an_answer() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0]);
    assert_eq!(actions(&bars, &fills(&[])), [buy(10, 90.0)]);
}

#[test]
fn a_buy_that_rested_its_patience_is_cancelled_and_placed_again_once_closed() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0, 60.0, 50.0]);
    let rests = (20, 10, 0.0, None, Some(2.0));
    assert_eq!(
        actions(&bars, &fills(&[rests])),
        [
            buy(10, 90.0),
            Action::Cancel(30, 10),
            Action::Cancel(50, 10)
        ],
        "it rests from 20, is known to at 30, and has rested 2 bars there; with no answer, the \
         cancel goes again at 50"
    );
    let cancelled = (40, 10, 0.0, None, Some(0.0));
    assert_eq!(
        actions(&bars, &fills(&[rests, cancelled])),
        [buy(10, 90.0), Action::Cancel(30, 10), buy(50, 60.0 * 0.9)],
        "the close at 40 is known at 50"
    );
}

#[test]
fn a_buy_with_no_word_that_it_rests_is_not_cancelled() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0]);
    let other = (20, 5, 0.0, None, Some(2.0));
    assert_eq!(actions(&bars, &fills(&[other])), [buy(10, 90.0)]);
}

#[test]
fn a_filled_buy_is_protected_by_a_stop_loss() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0]);
    let bought = (20, 10, 2.0, Some(95.0), Some(0.0));
    assert_eq!(
        actions(&bars, &fills(&[bought])),
        [buy(10, 90.0), stop_loss(30, 2.0, 95.0 * 0.9)]
    );
}

#[test]
fn a_buy_that_fills_after_its_cancel_was_sent_still_counts() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0, 60.0]);
    let rows = [
        (20, 10, 0.0, None, Some(2.0)),
        (40, 10, 2.0, Some(88.0), Some(0.0)),
    ];
    assert_eq!(
        actions(&bars, &fills(&rows)),
        [
            buy(10, 90.0),
            Action::Cancel(30, 10),
            stop_loss(50, 2.0, 88.0 * 0.9)
        ]
    );
}

#[test]
fn a_close_at_the_target_cancels_the_stop_then_takes_the_profit() {
    let bars = bars(&[100.0, 90.0, 100.0, 120.0, 120.0, 120.0, 110.0]);
    let bought = (20, 10, 2.0, Some(95.0), Some(0.0));
    let stop_rests = (40, 30, 0.0, None, Some(-2.0));
    assert_eq!(
        actions(&bars, &fills(&[bought, stop_rests])),
        [
            buy(10, 90.0),
            stop_loss(30, 2.0, 95.0 * 0.9),
            Action::Cancel(40, 30),
            Action::Cancel(60, 30)
        ],
        "the close at 40 reaches 114, and it waits for the stop to close, cancelling it again \
         at 60"
    );
    let stop_closed = (50, 30, 0.0, None, Some(0.0));
    assert_eq!(
        actions(&bars, &fills(&[bought, stop_rests, stop_closed])),
        [
            buy(10, 90.0),
            stop_loss(30, 2.0, 95.0 * 0.9),
            Action::Cancel(40, 30),
            take_profit(60, 2.0, 95.0 * 1.2)
        ]
    );
    let profit_closed = (70, 60, 0.0, None, Some(0.0));
    let rows = [bought, stop_rests, stop_closed, profit_closed];
    let bars = bars_with_more(&bars, &[(80, 100.0)]);
    assert_eq!(
        actions(&bars, &fills(&rows)).last(),
        Some(&stop_loss(80, 2.0, 95.0 * 0.9)),
        "a take-profit that closed unfilled below the target is followed by a stop again"
    );
}

/// `bars` with more rows of `(time, close)` after them.
fn bars_with_more(bars: &Dataset, more: &[(i64, f64)]) -> Dataset {
    let closes = values(bars, "close");
    let rows: Vec<(i64, Option<f64>)> = times(bars)
        .into_iter()
        .zip(closes)
        .chain(more.iter().map(|&(time, close)| (time, Some(close))))
        .collect();
    line("close", &rows)
}

#[test]
fn a_stop_loss_that_fills_leaves_it_flat_to_buy_again() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0, 60.0]);
    let rows = [
        (20, 10, 2.0, Some(95.0), Some(0.0)),
        (40, 30, -2.0, Some(95.0 * 0.9), Some(0.0)),
    ];
    assert_eq!(
        actions(&bars, &fills(&rows)),
        [
            buy(10, 90.0),
            stop_loss(30, 2.0, 95.0 * 0.9),
            buy(50, 60.0 * 0.9)
        ]
    );
}

#[test]
fn a_partial_fill_counts_and_the_order_stays_out() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0, 60.0]);
    let rows = [
        (20, 10, 0.5, Some(95.0), Some(1.5)),
        (40, 10, 0.0, None, Some(0.0)),
    ];
    assert_eq!(
        actions(&bars, &fills(&rows)),
        [
            buy(10, 90.0),
            Action::Cancel(30, 10),
            stop_loss(50, 0.5, 95.0 * 0.9)
        ],
        "the rest of the buy is cancelled, and it protects what filled"
    );
}

#[test]
fn an_answer_without_a_remaining_leaves_the_order_out() {
    let bars = bars(&[100.0, 90.0, 80.0]);
    for remaining in [None, Some(f64::NAN)] {
        let bought = (20, 10, 2.0, Some(95.0), remaining);
        assert_eq!(
            actions(&bars, &fills(&[bought])),
            [buy(10, 90.0)],
            "remaining {remaining:?}: the buy may still rest, so no sale yet"
        );
    }
    let closed = (30, 10, 0.0, None, Some(0.0));
    let bars = bars_with_more(&bars, &[(40, 70.0)]);
    let bought = (20, 10, 2.0, Some(95.0), None);
    assert_eq!(
        actions(&bars, &fills(&[bought, closed])),
        [buy(10, 90.0), stop_loss(40, 2.0, 95.0 * 0.9)],
        "the fill still counts once a later row closes the order"
    );
}

#[test]
fn a_cancel_is_sent_again_every_patience_bars_while_the_order_is_out() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0, 60.0, 50.0, 40.0]);
    let rests = (20, 10, 0.0, None, Some(2.0));
    assert_eq!(
        actions(&bars, &fills(&[rests])),
        [
            buy(10, 90.0),
            Action::Cancel(30, 10),
            Action::Cancel(50, 10),
            Action::Cancel(70, 10)
        ],
        "no answer to the cancel at 30, so it goes again at 50 and 70"
    );
}

#[test]
fn a_stop_loss_without_a_price_paid_counts_from_the_close() {
    let bars = bars(&[100.0, 90.0, 80.0]);
    let bought = (20, 10, 2.0, None, Some(0.0));
    assert_eq!(
        actions(&bars, &fills(&[bought])),
        [buy(10, 90.0), stop_loss(30, 2.0, 80.0 * 0.9)]
    );
}

#[test]
fn a_fill_counts_only_from_the_bar_after_it() {
    // A fill dated 20 came with or after the bar at 20, so the decision at 20 can't know it.
    let bars = bars(&[100.0, 90.0]);
    let bought = (20, 10, 2.0, Some(95.0), Some(0.0));
    assert_eq!(actions(&bars, &fills(&[bought])), [buy(10, 90.0)]);
}

#[test]
fn an_answer_to_another_order_is_ignored() {
    let bars = bars(&[100.0, 90.0, 80.0]);
    let other_time = (20, 5, 2.0, Some(95.0), Some(0.0));
    assert_eq!(actions(&bars, &fills(&[other_time])), [buy(10, 90.0)]);
    let other_id = fills_with_ids(&[(20, 10, 2.0, Some(95.0), Some(0.0))], &[1]);
    assert_eq!(actions(&bars, &other_id), [buy(10, 90.0)]);
}

#[test]
fn a_bar_without_a_close_places_nothing() {
    let bars = line("close", &[(10, None), (20, Some(50.0))]);
    assert_eq!(actions(&bars, &fills(&[])), [buy(20, 50.0 * 0.9)]);
}

#[test]
fn the_limits_and_stops_have_the_closes_unit() {
    let price = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: Licence::default(),
    };
    let bars = bars(&[100.0]);
    let columns = bars
        .columns()
        .iter()
        .map(|column| match column.name.as_str() {
            "close" => column.clone().with_meta(price.clone()),
            _ => column.clone(),
        })
        .collect();
    let bars = Dataset::new(columns, Some("time")).unwrap();
    let [orders] = recompute(&mut LimitDip::new(SETTINGS).unwrap(), &[&bars, &fills(&[])])
        .try_into()
        .unwrap();
    assert_eq!(orders.column("limit").unwrap().meta, price.derived());
    assert_eq!(orders.column("stop").unwrap().meta, price.derived());
}
