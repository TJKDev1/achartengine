use super::{Bars, Fills, FirstChanged, LimitDip, LimitDipSettings, Purpose};
use crate::order_rows::{NewOrder, OrderRows, SOLE_ID};
use crate::test_support::{
    Bar, bars_with_range, describe, integers, line, times, timestamps, values,
};
use crate::{BacktestBroker, UNTIL_CANCELLED, fills_schema, orders_schema};
use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph,
    Input, Licence, Node, NodeError, NodeId, Precision, Recompute, Recomputed, Rng, Schema,
    Timestamp, Unit, Validity,
};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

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

/// Runs a fresh `LimitDip` with [`SETTINGS`] on `bars` and `fills` in one reset.
fn run(bars: &Dataset, fills: &Dataset) -> Dataset {
    run_with(SETTINGS, bars, fills)
}

/// Runs a fresh `LimitDip` with `settings` on `bars` and `fills` in one reset.
fn run_with(settings: LimitDipSettings, bars: &Dataset, fills: &Dataset) -> Dataset {
    let mut strategy = LimitDip::new(settings).unwrap();
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, true);
    let inputs = [
        Input {
            dataset: bars,
            changes: &[],
        },
        Input {
            dataset: fills,
            changes: &[],
        },
    ];
    let mut outputs = strategy.update(&mut context, &inputs).unwrap();
    match outputs.pop().and_then(|mut changes| changes.pop()) {
        Some(Change::Reset(orders)) => orders,
        other => panic!("a new LimitDip resets, got {other:?}"),
    }
}

/// What the strategy does for `bars` and `fills`.
fn actions(bars: &Dataset, fills: &Dataset) -> Vec<Action> {
    let orders = run(bars, fills);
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
        (with(|s| s.dip = -0.1), false, "negative dip"),
        (with(|s| s.dip = 1.0), false, "a dip of all of it"),
        (with(|s| s.dip = f64::NAN), false, "a NaN dip"),
        (with(|s| s.dip = f64::INFINITY), false, "an infinite dip"),
        (with(|s| s.target = 0.0), false, "no target"),
        (with(|s| s.target = -0.1), false, "negative target"),
        (with(|s| s.target = 1.5), true, "a target past 100%"),
        (with(|s| s.target = f64::NAN), false, "a NaN target"),
        (
            with(|s| s.target = f64::INFINITY),
            false,
            "an infinite target",
        ),
        (with(|s| s.stop_loss = 0.0), false, "no stop-loss"),
        (with(|s| s.stop_loss = -0.1), false, "negative stop-loss"),
        (
            with(|s| s.stop_loss = 1.0),
            false,
            "a stop-loss of all of it",
        ),
        (with(|s| s.stop_loss = f64::NAN), false, "a NaN stop-loss"),
        (with(|s| s.patience = 0), false, "no patience"),
        (with(|s| s.patience = 1), true, "a bar of patience"),
        (with(|s| s.quantity = 0.0), false, "no quantity"),
        (with(|s| s.quantity = -1.0), false, "negative quantity"),
        (with(|s| s.quantity = f64::NAN), false, "a NaN quantity"),
        (
            with(|s| s.quantity = f64::INFINITY),
            false,
            "an infinite quantity",
        ),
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
    let orders = run(&bars, &fills(&[]));
    assert_eq!(orders.column("limit").unwrap().meta, price.derived());
    assert_eq!(orders.column("stop").unwrap().meta, price.derived());
}

/// Builds an orders dataset matching [`orders_schema`] (with default metadata) from `rows`.
fn orders_from_actions(rows: &[Action]) -> Dataset {
    orders_from_actions_with_meta(rows, &ColumnMeta::default())
}

/// Builds an orders dataset with `price_meta` on limits and stops from `rows`.
fn orders_from_actions_with_meta(rows: &[Action], price_meta: &ColumnMeta) -> Dataset {
    let mut orders = OrderRows::default();
    for &action in rows {
        match action {
            Action::Cancel(time, order) => orders.cancel(Timestamp(time), Timestamp(order)),
            Action::Place(time, quantity, Some(limit), None, Lifetime::UntilCancelled) => {
                orders.place(NewOrder::resting_limit(Timestamp(time), quantity, limit));
            }
            Action::Place(time, quantity, Some(limit), None, Lifetime::OneBar) => {
                orders.place(NewOrder::limit_for_one_bar(
                    Timestamp(time),
                    quantity,
                    limit,
                ));
            }
            Action::Place(time, quantity, None, Some(stop), Lifetime::UntilCancelled) => {
                orders.place(NewOrder::resting_stop(Timestamp(time), quantity, stop));
            }
            other @ Action::Place(..) => panic!("unexpected test action {other:?}"),
        }
    }
    orders.dataset(price_meta).unwrap()
}

/// The orders schema without its tag, which belongs to the port and not to a dataset.
fn untagged_orders() -> Schema {
    Schema {
        tags: Vec::new(),
        ..orders_schema()
    }
}

/// Whether a direct `LimitDip::update` call starts over or continues incrementally.
#[derive(Clone, Copy)]
enum UpdateMode {
    StartOver,
    Incremental,
}

/// Calls `LimitDip::update` directly and returns port 0's changes.
fn update_direct(
    strategy: &mut LimitDip,
    mode: UpdateMode,
    bars: Input<'_>,
    fills: Input<'_>,
) -> Vec<Change> {
    let mut rng = Rng::new(0);
    let mut context = Context::new(
        Timestamp(0),
        &mut rng,
        matches!(mode, UpdateMode::StartOver),
    );
    let [changes] = strategy
        .update(&mut context, &[bars, fills])
        .unwrap()
        .try_into()
        .unwrap();
    changes
}

/// Calls `LimitDip::update` starting over and returns port 0's changes.
fn reset_direct(strategy: &mut LimitDip, bars: Input<'_>, fills: Input<'_>) -> Vec<Change> {
    update_direct(strategy, UpdateMode::StartOver, bars, fills)
}

/// Calls `LimitDip::update` incrementally and returns port 0's changes.
fn step_direct(strategy: &mut LimitDip, bars: Input<'_>, fills: Input<'_>) -> Vec<Change> {
    update_direct(strategy, UpdateMode::Incremental, bars, fills)
}

/// Whether `changes` contains a [`Change::Reset`].
fn has_reset(changes: &[Change]) -> bool {
    changes
        .iter()
        .any(|change| matches!(change, Change::Reset(_)))
}

fn input<'a>(dataset: &'a Dataset, changes: &'a [Change]) -> Input<'a> {
    Input { dataset, changes }
}

/// An open order tracked by [`ReferenceBook`].
#[derive(Clone, Copy)]
struct ReferenceOrder {
    time: Timestamp,
    row: usize,
    purpose: Purpose,
    rests: bool,
    cancelled_at: Option<usize>,
}

impl ReferenceOrder {
    fn new(time: Timestamp, row: usize, purpose: Purpose) -> Self {
        Self {
            time,
            row,
            purpose,
            rests: false,
            cancelled_at: None,
        }
    }
}

/// Reference book state for [`reference_orders`].
#[derive(Default)]
struct ReferenceBook {
    order_out: Option<ReferenceOrder>,
    held: f64,
    paid: Option<f64>,
}

impl ReferenceBook {
    fn apply(&mut self, fills: &Fills<'_>, fill: usize) {
        let Some(out) = self.order_out.as_mut() else {
            return;
        };
        if fills.order_times[fill] != out.time || fills.ids.get(fill) != Some(SOLE_ID) {
            return;
        }
        match fills.remaining.get(fill) {
            Some(0.0) => self.order_out = None,
            Some(_) => out.rests = true,
            None => {}
        }
        let Some(quantity) = fills.quantity.get(fill) else {
            return;
        };
        self.held += quantity;
        if let Some(price) = fills.price.get(fill)
            && quantity > 0.0
        {
            self.paid = Some(price);
        }
    }
}

/// Reference full recompute: the stateless `LimitDip` algorithm over the whole inputs.
fn reference_orders(settings: LimitDipSettings, bars: &Dataset, fills: &Dataset) -> Dataset {
    let bars = Bars::read(bars).unwrap();
    let fills = Fills::read(fills).unwrap();
    let mut placed = OrderRows::default();
    let mut book = ReferenceBook::default();
    let mut fill_rows = (0..fills.times.len()).peekable();
    for (row, &time) in bars.times.iter().enumerate() {
        while let Some(fill) = fill_rows.next_if(|&f| fills.times[f] < time) {
            book.apply(&fills, fill);
        }
        let Some(close) = bars.close.get(row) else {
            continue;
        };
        let target_price = book.paid.unwrap_or(close) * (1.0 + settings.target);
        if let Some(out) = book.order_out {
            let resend_due = out
                .cancelled_at
                .is_none_or(|c| row.saturating_sub(c) >= settings.patience);
            let stale = match out.purpose {
                Purpose::Entry => out.rests && row.saturating_sub(out.row) >= settings.patience,
                Purpose::StopLoss => close >= target_price,
                Purpose::TakeProfit => false,
            };
            if resend_due && stale {
                placed.cancel(time, out.time);
                book.order_out = Some(ReferenceOrder {
                    cancelled_at: Some(row),
                    ..out
                });
            }
        } else if book.held <= 0.0 {
            let limit = close * (1.0 - settings.dip);
            placed.place(NewOrder::resting_limit(time, settings.quantity, limit));
            book.order_out = Some(ReferenceOrder::new(time, row, Purpose::Entry));
        } else if close >= target_price {
            placed.place(NewOrder::limit_for_one_bar(time, -book.held, target_price));
            book.order_out = Some(ReferenceOrder::new(time, row, Purpose::TakeProfit));
        } else {
            let stop = book.paid.unwrap_or(close) * (1.0 - settings.stop_loss);
            placed.place(NewOrder::resting_stop(time, -book.held, stop));
            book.order_out = Some(ReferenceOrder::new(time, row, Purpose::StopLoss));
        }
    }
    placed.dataset(&bars.close.meta().derived()).unwrap()
}

/// Checks that two datasets are equal and match to the bit on each named `f64` column.
fn assert_dataset_bit_identical(
    actual: &Dataset,
    expected: &Dataset,
    float_columns: &[&str],
    context: &str,
) {
    assert_eq!(actual, expected, "{context}");
    for &name in float_columns {
        let bits = |dataset: &Dataset| -> Vec<Option<u64>> {
            values(dataset, name)
                .into_iter()
                .map(|value| value.map(f64::to_bits))
                .collect()
        };
        assert_eq!(bits(actual), bits(expected), "{context}: `{name}` bits");
    }
}

/// Checks that two orders datasets match to the bit on every float column.
fn assert_orders_bit_identical(actual: &Dataset, expected: &Dataset, context: &str) {
    assert_dataset_bit_identical(actual, expected, &["quantity", "limit", "stop"], context);
}

/// A stateless `Recompute` wrapper around [`reference_orders`] for graph-level comparison.
#[derive(Debug)]
struct StatelessLimitDip {
    settings: LimitDipSettings,
}

impl Recompute for StatelessLimitDip {
    fn inputs(&self) -> Vec<Schema> {
        LimitDip::new(self.settings).unwrap().inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
    }

    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        Ok(vec![reference_orders(self.settings, inputs[0], inputs[1])])
    }
}

/// A source that sends its next batch of changes each time it updates.
#[derive(Debug)]
struct Script {
    schema: Schema,
    batches: VecDeque<Vec<Change>>,
}

fn script(batches: impl IntoIterator<Item = Vec<Change>>) -> Box<dyn Node> {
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

/// Records the changes it receives on its orders input, one entry per update.
#[derive(Debug, Default)]
struct Probe {
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl Node for Probe {
    fn inputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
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

/// Which sources to wake in a step.
#[derive(Clone, Copy, Debug)]
enum Wake {
    Bars,
    Fills,
    Both,
}

/// Two scripts feeding a `LimitDip`, whose orders go to a probe.
struct LimitDipGraph {
    graph: Graph,
    bars: NodeId,
    fills: NodeId,
    strategy: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl LimitDipGraph {
    fn new(
        bars: impl IntoIterator<Item = Vec<Change>>,
        fills: impl IntoIterator<Item = Vec<Change>>,
    ) -> Self {
        let mut graph = Graph::new();
        let bars = graph.add_node(script(bars), describe("bars"));
        let fills = graph.add_node(script(fills), describe("fills"));
        let strategy = graph.add_node(
            Box::new(LimitDip::new(SETTINGS).unwrap()),
            describe("limit_dip"),
        );
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(bars.output(0), strategy.input(0)).unwrap();
        graph.connect(fills.output(0), strategy.input(1)).unwrap();
        graph.connect(strategy.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            bars,
            fills,
            strategy,
            seen,
        }
    }

    fn step(&mut self, wake: Wake) {
        if matches!(wake, Wake::Bars | Wake::Both) {
            self.graph.wake(self.bars);
        }
        if matches!(wake, Wake::Fills | Wake::Both) {
            self.graph.wake(self.fills);
        }
        self.graph.step(Timestamp(0)).unwrap();
    }

    fn output(&self) -> Option<&Dataset> {
        self.graph.output(self.strategy.output(0))
    }

    fn last_sent(&self) -> Vec<Change> {
        self.seen.borrow().last().cloned().unwrap_or_default()
    }

    fn sent_in_update(&self, n: usize) -> Vec<Change> {
        self.seen.borrow().get(n).cloned().unwrap_or_default()
    }

    fn updates(&self) -> usize {
        self.seen.borrow().len()
    }
}

#[test]
fn empty_inputs_give_an_empty_orders_dataset() {
    for (case, b, f) in [
        ("both empty", bars(&[]), fills(&[])),
        (
            "bars empty, fills present",
            bars(&[]),
            fills(&[(10, 5, 2.0, Some(90.0), Some(0.0))]),
        ),
    ] {
        let orders = run(&b, &f);
        assert_eq!(orders.row_count(), 0, "{case}");
        assert_eq!(orders.schema(), untagged_orders(), "{case}: schema");
    }
}

#[test]
fn a_close_exactly_at_the_target_cancels_the_stop_and_takes_profit() {
    // Paid 95.0, target 20% => target price is exactly 114.0.
    let bars = bars(&[100.0, 90.0, 100.0, 114.0, 114.0, 114.0]);
    let bought = (20, 10, 2.0, Some(95.0), Some(0.0));
    let stop_closed = (50, 30, 0.0, None, Some(0.0));
    assert_eq!(
        actions(&bars, &fills(&[bought, stop_closed])),
        [
            buy(10, 90.0),
            stop_loss(30, 2.0, 95.0 * 0.9),
            Action::Cancel(40, 30),
            take_profit(60, 2.0, 95.0 * 1.2),
        ],
        "close equal to target cancels the stop at 40 and places take-profit at 60"
    );
}

#[test]
fn a_negative_position_still_places_a_buy() {
    let bars = bars(&[100.0, 90.0, 80.0]);
    let oversold = (20, 10, -1.0, Some(95.0), Some(0.0));
    assert_eq!(
        actions(&bars, &fills(&[oversold])),
        [buy(10, 90.0), buy(30, 80.0 * 0.9)],
        "held <= 0.0 enters a buy even when strictly negative"
    );
}

#[test]
fn non_finite_closes_and_fill_values_are_skipped() {
    for (value, case) in [
        (f64::NAN, "NaN"),
        (f64::INFINITY, "positive infinity"),
        (f64::NEG_INFINITY, "negative infinity"),
    ] {
        let b = line(
            "close",
            &[(10, Some(100.0)), (20, Some(value)), (30, Some(80.0))],
        );
        let bought = (15, 10, 2.0, Some(95.0), Some(0.0));
        assert_eq!(
            actions(&b, &fills(&[bought])),
            [buy(10, 90.0), stop_loss(30, 2.0, 95.0 * 0.9)],
            "{case} close at 20 consumes the fill at 15 and places nothing until 30"
        );
    }
    let b = bars(&[100.0, 90.0, 80.0]);
    let bad_qty = (20, 10, f64::NAN, Some(95.0), Some(0.0));
    assert_eq!(
        actions(&b, &fills(&[bad_qty])),
        [buy(10, 90.0), buy(30, 80.0 * 0.9)],
        "NaN fill quantity closes the order without changing held"
    );
}

#[test]
fn each_input_needs_its_columns_and_a_time_key() {
    let strategy = LimitDip::new(SETTINGS).unwrap();
    let [bars_schema, fills_in] = strategy.inputs().try_into().unwrap();
    assert_eq!(strategy.outputs(), vec![orders_schema()]);
    let b = bars(&[100.0]);
    let f = fills(&[]);
    assert!(b.schema().satisfies(&bars_schema).is_ok(), "bars on 0");
    assert!(f.schema().satisfies(&fills_in).is_ok(), "fills on 1");
    assert!(
        fills_schema().satisfies(&fills_in).is_ok(),
        "broker fills on 1"
    );
    assert!(f.schema().satisfies(&bars_schema).is_err(), "fills on 0");
    assert!(b.schema().satisfies(&fills_in).is_err(), "bars on 1");
    let untimed = Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    };
    assert!(untimed.satisfies(&bars_schema).is_err(), "no time key");
}

#[test]
fn it_needs_two_inputs_with_time_keys_and_their_columns() {
    let valid_bars = bars(&[100.0]);
    let valid_fills = fills(&[]);
    let no_key = Dataset::new(
        vec![Column::new("close", ColumnValues::F64(vec![100.0]))],
        None,
    )
    .unwrap();
    let wrong_col = line("open", &[(10, Some(100.0))]);
    let cases: [(&str, Vec<&Dataset>, &str); 6] = [
        (
            "one input",
            vec![&valid_bars],
            "a limit dip has 2 inputs, got 1",
        ),
        (
            "bars without time key",
            vec![&no_key, &valid_fills],
            "the bars have no time key",
        ),
        (
            "bars without close column",
            vec![&wrong_col, &valid_fills],
            "the bars have no f64 column `close`",
        ),
        (
            "fills without time key",
            vec![&valid_bars, &no_key],
            "the fills have no time key",
        ),
        (
            "fills without order column",
            vec![&valid_bars, &valid_bars],
            "the fills have no timestamp column `order`",
        ),
        (
            "three inputs",
            vec![&valid_bars, &valid_fills, &valid_fills],
            "a limit dip has 2 inputs, got 3",
        ),
    ];
    for (case, datasets, expected) in cases {
        let inputs: Vec<Input<'_>> = datasets
            .into_iter()
            .map(|dataset| input(dataset, &[]))
            .collect();
        let mut rng = Rng::new(0);
        let mut context = Context::new(Timestamp(0), &mut rng, true);
        let mut strategy = LimitDip::new(SETTINGS).unwrap();
        let error = strategy.update(&mut context, &inputs).unwrap_err();
        assert_eq!(error.message, expected, "{case}");
    }
}

#[test]
fn a_failed_update_leaves_state_uncorrupted() {
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    let mut b = bars(&[100.0, 90.0]);
    let mut f = fills(&[]);
    let init = reset_direct(&mut strategy, input(&b, &[]), input(&f, &[]));
    assert_eq!(
        init,
        vec![Change::Reset(orders_from_actions(&[buy(10, 90.0)]))]
    );

    // A bad update must fail without altering cached states, fill_times or orders.
    let bad = line("open", &[(10, Some(100.0))]);
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, false);
    assert!(
        strategy
            .update(&mut context, &[input(&bad, &[]), input(&f, &[])])
            .is_err(),
        "missing close column fails"
    );
    assert!(
        strategy.update(&mut context, &[input(&b, &[])]).is_err(),
        "wrong input count fails"
    );

    // A subsequent valid incremental update continues cleanly from before the errors.
    let fill_append = Change::Append(fills(&[(20, 10, 2.0, Some(95.0), Some(0.0))]));
    let bar_append = Change::Append(line("close", &[(30, Some(80.0))]));
    fill_append.apply(&mut f).unwrap();
    bar_append.apply(&mut b).unwrap();
    let sent = step_direct(
        &mut strategy,
        input(&b, &[bar_append]),
        input(&f, &[fill_append]),
    );
    assert_eq!(
        sent,
        vec![Change::Append(orders_from_actions(&[stop_loss(
            30,
            2.0,
            95.0 * 0.9
        )]))],
        "incremental update after errors still appends the stop-loss"
    );
}

#[test]
fn a_fill_only_replays_bars_strictly_after_its_timestamp() {
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    let b = line(
        "close",
        &[
            (10, Some(100.0)),
            (20, Some(90.0)),
            (20, Some(85.0)),
            (30, Some(80.0)),
        ],
    );
    let mut f = fills(&[]);
    reset_direct(&mut strategy, input(&b, &[]), input(&f, &[]));
    let parsed_bars = Bars::read(&b).unwrap();

    let steps = [
        (
            "bars at 10, 20 and 20 are <= 20 and need not replay",
            Change::Append(fills(&[(20, 10, 0.0, None, Some(2.0))])),
            FirstChanged { bar: 3, fill: 0 },
        ),
        (
            "a fill at the latest bar's time replays no bars",
            Change::Append(fills(&[(30, 10, 0.0, None, Some(0.0))])),
            FirstChanged { bar: 4, fill: 1 },
        ),
        (
            "moving fill earlier to 15 reaches the first bar after 15 (row 1 at 20)",
            Change::Revise {
                rows: 0..1,
                with: fills(&[(15, 10, 0.0, None, Some(2.0))]),
            },
            FirstChanged { bar: 1, fill: 0 },
        ),
    ];
    for (case, change, expected) in steps {
        change.apply(&mut f).unwrap();
        let parsed_fills = Fills::read(&f).unwrap();
        let got = strategy.first_changed(
            &input(&b, &[]),
            &input(&f, core::slice::from_ref(&change)),
            &parsed_bars,
            &parsed_fills,
        );
        assert_eq!(got, Some(expected), "{case}");
        step_direct(&mut strategy, input(&b, &[]), input(&f, &[change]));
    }
}

#[test]
fn signed_zero_limit_change_is_emitted_to_the_bit() {
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    let mut b = line("close", &[(10, Some(-0.0))]);
    let f = fills(&[]);
    let init = reset_direct(&mut strategy, input(&b, &[]), input(&f, &[]));
    let Change::Reset(mut current) = init.into_iter().next().unwrap() else {
        panic!("expected reset");
    };
    assert_eq!(
        values(&current, "limit")[0].unwrap().to_bits(),
        (-0.0_f64).to_bits(),
        "initial limit preserves -0.0 sign bit"
    );
    let to_pos_zero = Change::UpdateLast(line("close", &[(10, Some(0.0))]));
    to_pos_zero.apply(&mut b).unwrap();
    let sent = step_direct(&mut strategy, input(&b, &[to_pos_zero]), input(&f, &[]));
    assert_eq!(sent.len(), 1, "-0.0 to +0.0 must emit an update");
    assert!(matches!(sent[0], Change::UpdateLast(_)));
    sent[0].apply(&mut current).unwrap();
    assert_orders_bit_identical(&current, &reference_orders(SETTINGS, &b, &f), "+0.0 limit");
}

/// Runs one step after resetting to three bars (buy@10, stop@30) and checks bit-identical match.
fn sent_after_initial(bar_batch: Vec<Change>, fill_batch: Vec<Change>) -> Vec<Change> {
    let initial_bars = || {
        line(
            "close",
            &[(10, Some(100.0)), (20, Some(90.0)), (30, Some(80.0))],
        )
    };
    let initial_fills = || fills(&[(20, 10, 2.0, Some(95.0), Some(0.0))]);
    let mut whole_bars = initial_bars();
    let mut whole_fills = initial_fills();
    apply_batch(&mut whole_bars, &bar_batch);
    apply_batch(&mut whole_fills, &fill_batch);
    let mut graph = LimitDipGraph::new(
        [vec![Change::Reset(initial_bars())], bar_batch],
        [vec![Change::Reset(initial_fills())], fill_batch],
    );
    graph.step(Wake::Both);
    assert_eq!(
        graph.sent_in_update(0),
        vec![Change::Reset(orders_from_actions(&[
            buy(10, 90.0),
            stop_loss(30, 2.0, 95.0 * 0.9),
        ]))],
        "initial reset"
    );
    graph.step(Wake::Both);
    assert_orders_bit_identical(
        graph.output().unwrap(),
        &reference_orders(SETTINGS, &whole_bars, &whole_fills),
        "matches full recompute",
    );
    graph.sent_in_update(1)
}

#[test]
fn appends_and_last_row_updates_send_incremental_changes() {
    let cases = [
        (
            "hot path: appending a waiting bar sends nothing",
            vec![Change::Append(line("close", &[(40, Some(95.0))]))],
            vec![],
            vec![],
        ),
        (
            "appending a bar at target appends a cancel of the stop-loss",
            vec![Change::Append(line("close", &[(40, Some(120.0))]))],
            vec![],
            vec![Change::Append(orders_from_actions(&[Action::Cancel(
                40, 30,
            )]))],
        ),
        (
            "forming bar keeping the same stop-loss sends nothing",
            vec![Change::UpdateLast(line("close", &[(30, Some(85.0))]))],
            vec![],
            vec![],
        ),
        (
            "forming bar reaching target switches stop-loss to take-profit in place",
            vec![Change::UpdateLast(line("close", &[(30, Some(120.0))]))],
            vec![],
            vec![Change::UpdateLast(orders_from_actions(&[take_profit(
                30,
                2.0,
                95.0 * 1.2,
            )]))],
        ),
        (
            "forming bar moving later updates last order time in place",
            vec![Change::UpdateLast(line("close", &[(35, Some(80.0))]))],
            vec![],
            vec![Change::UpdateLast(orders_from_actions(&[stop_loss(
                35,
                2.0,
                95.0 * 0.9,
            )]))],
        ),
        (
            "forming bar losing its close revises the last order away",
            vec![Change::UpdateLast(line("close", &[(30, None)]))],
            vec![],
            vec![Change::Revise {
                rows: 1..2,
                with: orders_from_actions(&[]),
            }],
        ),
    ];
    for (case, bar_batch, fill_batch, expected) in cases {
        assert_eq!(
            sent_after_initial(bar_batch, fill_batch),
            expected,
            "{case}"
        );
    }
}

#[test]
fn a_forming_bar_moved_later_and_a_new_cancel_split_update_and_append() {
    let sent = sent_after_initial(
        vec![
            Change::UpdateLast(line("close", &[(35, Some(80.0))])),
            Change::Append(line("close", &[(40, Some(120.0))])),
        ],
        vec![],
    );
    assert_eq!(
        sent,
        vec![
            Change::UpdateLast(orders_from_actions(&[stop_loss(35, 2.0, 95.0 * 0.9)])),
            Change::Append(orders_from_actions(&[Action::Cancel(40, 35)])),
        ],
        "moving the last order and appending a cancel in one step"
    );
}

#[test]
fn appending_after_a_partial_fill_does_not_reapply_earlier_fills() {
    // Partial fill at 15 is consumed by bar 1 (time 20). Appending bar 2 (time 30) and a close
    // fill at 25 must NOT apply the fill at 15 a second time (which would double `held` to 1.0).
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    let mut b = line("close", &[(10, Some(100.0)), (20, Some(90.0))]);
    let mut f = fills(&[(15, 10, 0.5, Some(95.0), Some(1.5))]);
    reset_direct(&mut strategy, input(&b, &[]), input(&f, &[]));

    let bar_append = Change::Append(line("close", &[(30, Some(80.0))]));
    let fill_append = Change::Append(fills(&[(25, 10, 0.0, None, Some(0.0))]));
    bar_append.apply(&mut b).unwrap();
    fill_append.apply(&mut f).unwrap();
    let sent = step_direct(
        &mut strategy,
        input(&b, &[bar_append]),
        input(&f, &[fill_append]),
    );
    assert_eq!(
        sent,
        vec![Change::Append(orders_from_actions(&[stop_loss(
            30,
            0.5,
            95.0 * 0.9,
        )]))],
        "held stays 0.5, not 1.0"
    );
}

#[test]
fn appended_and_updated_orders_preserve_close_price_metadata() {
    let price = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: Licence::default(),
    };
    let with_price_meta = |rows: &[(i64, Option<f64>)]| -> Dataset {
        let base = line("close", rows);
        let columns = base
            .columns()
            .iter()
            .map(|col| match col.name.as_str() {
                "close" => col.clone().with_meta(price.clone()),
                _ => col.clone(),
            })
            .collect();
        Dataset::new(columns, Some("time")).unwrap()
    };
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    let mut b = with_price_meta(&[(10, Some(100.0))]);
    let mut f = fills(&[]);
    let init = reset_direct(&mut strategy, input(&b, &[]), input(&f, &[]));
    assert_eq!(
        init,
        vec![Change::Reset(orders_from_actions_with_meta(
            &[buy(10, 90.0)],
            &price.derived(),
        ))]
    );

    let update = Change::UpdateLast(with_price_meta(&[(10, Some(120.0))]));
    update.apply(&mut b).unwrap();
    let sent = step_direct(&mut strategy, input(&b, &[update]), input(&f, &[]));
    assert_eq!(
        sent,
        vec![Change::UpdateLast(orders_from_actions_with_meta(
            &[buy(10, 120.0 * 0.9)],
            &price.derived(),
        ))]
    );

    let fill_append = Change::Append(fills(&[(15, 10, 2.0, Some(100.0), Some(0.0))]));
    let bar_append = Change::Append(with_price_meta(&[(20, Some(95.0))]));
    fill_append.apply(&mut f).unwrap();
    bar_append.apply(&mut b).unwrap();
    let sent = step_direct(
        &mut strategy,
        input(&b, &[bar_append]),
        input(&f, &[fill_append]),
    );
    assert_eq!(
        sent,
        vec![Change::Append(orders_from_actions_with_meta(
            &[stop_loss(20, 2.0, 90.0)],
            &price.derived(),
        ))]
    );
}

#[test]
fn revising_middle_rows_keeps_matching_prefix_and_appends_new_orders() {
    // Orders at bar 0 (buy@10) and bar 2 (stop@30). Revising bars from row 2 keeps stop@30
    // (`first_order = 1, same = 1`, so `first_diff = 2`) and appends only the cancel at 40.
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    let mut b = bars(&[100.0, 90.0, 80.0]);
    let f = fills(&[(20, 10, 2.0, Some(95.0), Some(0.0))]);
    let init = reset_direct(&mut strategy, input(&b, &[]), input(&f, &[]));
    assert_eq!(
        init,
        vec![Change::Reset(orders_from_actions(&[
            buy(10, 90.0),
            stop_loss(30, 2.0, 95.0 * 0.9),
        ]))]
    );
    let revise = Change::Revise {
        rows: 2..3,
        with: line("close", &[(30, Some(85.0)), (40, Some(120.0))]),
    };
    revise.apply(&mut b).unwrap();
    let sent = step_direct(&mut strategy, input(&b, &[revise]), input(&f, &[]));
    assert_eq!(
        sent,
        vec![Change::Append(orders_from_actions(&[Action::Cancel(
            40, 30
        )]))],
        "stop@30 stayed identical, so only the cancel at 40 is appended"
    );

    // Revising from bar 0 keeps BOTH buy@10 and stop@30 (`same = 2`) and removes cancel@40.
    let revise_from_zero = Change::Revise {
        rows: 0..4,
        with: line(
            "close",
            &[
                (10, Some(100.0)),
                (20, Some(92.0)),
                (30, Some(85.0)),
                (40, Some(90.0)),
            ],
        ),
    };
    revise_from_zero.apply(&mut b).unwrap();
    let sent = step_direct(
        &mut strategy,
        input(&b, &[revise_from_zero]),
        input(&f, &[]),
    );
    assert_eq!(
        sent,
        vec![Change::Revise {
            rows: 2..3,
            with: orders_from_actions(&[]),
        }],
        "both leading orders matched (`same = 2`), so only row 2 is removed"
    );
}

/// One reset scenario tested both directly on `LimitDip` and end-to-end through `LimitDipGraph`.
struct ResetCase {
    label: &'static str,
    start_bars: Dataset,
    start_fills: Dataset,
    bar_batch: Vec<Change>,
    fill_batch: Vec<Change>,
    expected_direct: Vec<Change>,
    expected_in_graph: Vec<Change>,
}

fn check_reset_case(case: ResetCase) {
    let mut whole_bars = case.start_bars.clone();
    let mut whole_fills = case.start_fills.clone();
    apply_batch(&mut whole_bars, &case.bar_batch);
    apply_batch(&mut whole_fills, &case.fill_batch);
    let expected_orders = reference_orders(SETTINGS, &whole_bars, &whole_fills);

    // Direct node call checks the exact Change variants LimitDip returns.
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    let init = reset_direct(
        &mut strategy,
        input(&case.start_bars, &[]),
        input(&case.start_fills, &[]),
    );
    let Change::Reset(mut current) = init.into_iter().next().unwrap() else {
        panic!("expected initial reset");
    };
    let direct = step_direct(
        &mut strategy,
        input(&whole_bars, &case.bar_batch),
        input(&whole_fills, &case.fill_batch),
    );
    assert_eq!(direct, case.expected_direct, "{} (direct)", case.label);
    apply_batch(&mut current, &direct);
    assert_orders_bit_identical(&current, &expected_orders, case.label);

    // Graph run checks end-to-end delivery through the graph.
    let mut graph = LimitDipGraph::new(
        [vec![Change::Reset(case.start_bars)], case.bar_batch],
        [vec![Change::Reset(case.start_fills)], case.fill_batch],
    );
    graph.step(Wake::Both);
    graph.step(Wake::Both);
    assert_eq!(
        graph.sent_in_update(1),
        case.expected_in_graph,
        "{} (graph)",
        case.label
    );
    assert_orders_bit_identical(graph.output().unwrap(), &expected_orders, case.label);
}

#[test]
fn a_reset_on_bars_starts_over() {
    let init_b = bars(&[100.0, 90.0, 80.0]);
    let bought = (20, 10, 2.0, Some(95.0), Some(0.0));
    let reset_to_45 = || vec![Change::Reset(orders_from_actions(&[buy(10, 45.0)]))];
    for case in [
        ResetCase {
            label: "a reset on bars emits Change::Reset",
            start_bars: init_b.clone(),
            start_fills: fills(&[bought]),
            bar_batch: vec![Change::Reset(bars(&[50.0]))],
            fill_batch: vec![],
            expected_direct: reset_to_45(),
            expected_in_graph: reset_to_45(),
        },
        ResetCase {
            label: "a reset on both inputs emits Change::Reset",
            start_bars: init_b,
            start_fills: fills(&[bought]),
            bar_batch: vec![Change::Reset(bars(&[50.0]))],
            fill_batch: vec![Change::Reset(fills(&[]))],
            expected_direct: reset_to_45(),
            expected_in_graph: reset_to_45(),
        },
    ] {
        check_reset_case(case);
    }
}

#[test]
fn a_reset_on_fills_updates_incrementally() {
    let init_b = bars(&[100.0, 90.0, 80.0]);
    let bought = (20, 10, 2.0, Some(95.0), Some(0.0));
    let stopped = (40, 30, -2.0, Some(95.0 * 0.9), Some(0.0));
    let stop_at_30 = || orders_from_actions(&[stop_loss(30, 2.0, 95.0 * 0.9)]);
    let buy_at_50 = || orders_from_actions(&[buy(50, 60.0 * 0.9)]);
    for case in [
        ResetCase {
            label: "clearing all fills revises away the stop-loss without resetting",
            start_bars: init_b.clone(),
            start_fills: fills(&[bought]),
            bar_batch: vec![],
            fill_batch: vec![Change::Reset(fills(&[]))],
            expected_direct: vec![Change::Revise {
                rows: 1..2,
                with: orders_from_actions(&[]),
            }],
            expected_in_graph: vec![Change::Revise {
                rows: 1..2,
                with: orders_from_actions(&[]),
            }],
        },
        ResetCase {
            label: "adding a fill appends the stop-loss without resetting",
            start_bars: init_b.clone(),
            start_fills: fills(&[]),
            bar_batch: vec![],
            fill_batch: vec![Change::Reset(fills(&[bought]))],
            expected_direct: vec![Change::Append(stop_at_30())],
            // The graph turns an append caused by a reset (history) into an end-of-dataset
            // revise, never a reset.
            expected_in_graph: vec![Change::Revise {
                rows: 1..1,
                with: stop_at_30(),
            }],
        },
        ResetCase {
            label: "empty fills to empty fills sends nothing",
            start_bars: init_b,
            start_fills: fills(&[]),
            bar_batch: vec![],
            fill_batch: vec![Change::Reset(fills(&[]))],
            expected_direct: vec![],
            expected_in_graph: vec![],
        },
        ResetCase {
            label: "extending existing fills appends only the new order",
            start_bars: bars(&[100.0, 90.0, 80.0, 70.0, 60.0]),
            start_fills: fills(&[bought]),
            bar_batch: vec![],
            fill_batch: vec![Change::Reset(fills(&[bought, stopped]))],
            expected_direct: vec![Change::Append(buy_at_50())],
            expected_in_graph: vec![Change::Revise {
                rows: 2..2,
                with: buy_at_50(),
            }],
        },
    ] {
        check_reset_case(case);
    }
}

#[test]
fn an_empty_fills_reset_replays_no_bars() {
    let b = bars(&[100.0, 90.0, 80.0]);
    let f = fills(&[]);
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    reset_direct(&mut strategy, input(&b, &[]), input(&f, &[]));
    let parsed_bars = Bars::read(&b).unwrap();
    let parsed_fills = Fills::read(&f).unwrap();
    let reset_empty = Change::Reset(fills(&[]));
    assert_eq!(
        strategy.first_changed(
            &input(&b, &[]),
            &input(&f, &[reset_empty]),
            &parsed_bars,
            &parsed_fills,
        ),
        Some(FirstChanged { bar: 3, fill: 0 }),
        "empty-to-empty fills reset replays 0 bars"
    );
}

#[test]
fn deleting_or_moving_fills_later_reaches_their_old_times() {
    let init_b = bars(&[100.0, 90.0, 80.0, 70.0]);
    let init_f = fills(&[(15, 10, 2.0, Some(95.0), Some(0.0))]);
    let cases = [
        (
            "deleting the fill removes the stop-loss at 20",
            vec![Change::Revise {
                rows: 0..1,
                with: fills(&[]),
            }],
            vec![Change::Revise {
                rows: 1..2,
                with: orders_from_actions(&[]),
            }],
        ),
        (
            "moving the fill from 15 to 25 moves the stop-loss from 20 to 30",
            vec![Change::UpdateLast(fills(&[(
                25,
                10,
                2.0,
                Some(95.0),
                Some(0.0),
            )]))],
            vec![Change::UpdateLast(orders_from_actions(&[stop_loss(
                30,
                2.0,
                95.0 * 0.9,
            )]))],
        ),
    ];
    for (case, fill_batch, expected) in cases {
        let mut whole_fills = init_f.clone();
        apply_batch(&mut whole_fills, &fill_batch);
        let mut strategy = LimitDip::new(SETTINGS).unwrap();
        let init = reset_direct(&mut strategy, input(&init_b, &[]), input(&init_f, &[]));
        let Change::Reset(mut current) = init.into_iter().next().unwrap() else {
            panic!("expected reset");
        };
        let sent = step_direct(
            &mut strategy,
            input(&init_b, &[]),
            input(&whole_fills, &fill_batch),
        );
        assert_eq!(sent, expected, "{case}");
        apply_batch(&mut current, &sent);
        assert_orders_bit_identical(
            &current,
            &reference_orders(SETTINGS, &init_b, &whole_fills),
            case,
        );
    }
}

#[test]
fn moving_a_fill_earlier_reaches_the_newly_affected_bar() {
    let init_b = bars(&[100.0, 90.0, 80.0, 70.0]);
    let mut strategy = LimitDip::new(SETTINGS).unwrap();
    let mut f = fills(&[(25, 10, 2.0, Some(95.0), Some(0.0))]);
    reset_direct(&mut strategy, input(&init_b, &[]), input(&f, &[]));
    let earlier = Change::UpdateLast(fills(&[(15, 10, 2.0, Some(95.0), Some(0.0))]));
    earlier.apply(&mut f).unwrap();
    let sent = step_direct(&mut strategy, input(&init_b, &[]), input(&f, &[earlier]));
    assert_eq!(
        sent,
        vec![Change::UpdateLast(orders_from_actions(&[stop_loss(
            20,
            2.0,
            95.0 * 0.9,
        )]))]
    );
}

#[test]
fn prepending_to_bars_keeps_order_row_indices_accurate() {
    // Buy at time 10 (bar row 0). Prepending a gap bar at time 5 shifts it to bar row 1 without
    // changing the orders dataset. Updating bar row 1 must then revise that order away.
    let mut graph = LimitDipGraph::new(
        [
            vec![Change::Reset(line("close", &[(10, Some(100.0))]))],
            vec![Change::Revise {
                rows: 0..0,
                with: line("close", &[(5, None)]),
            }],
            vec![Change::UpdateLast(line("close", &[(10, None)]))],
        ],
        [vec![Change::Reset(fills(&[]))]],
    );
    graph.step(Wake::Both);
    assert_eq!(
        graph.output().unwrap(),
        &orders_from_actions(&[buy(10, 90.0)])
    );
    graph.step(Wake::Bars);
    assert_eq!(graph.updates(), 1, "unchanged order sends nothing");
    graph.step(Wake::Bars);
    assert_eq!(
        graph.last_sent(),
        vec![Change::Revise {
            rows: 0..1,
            with: orders_from_actions(&[]),
        }],
        "updating the shifted bar row removes the order"
    );
    assert_eq!(graph.output().unwrap().row_count(), 0);
}

#[test]
fn repeated_last_order_timestamp_splits_replaced_and_new_rows() {
    // With patience = 1 and duplicate bar timestamps at 20, two cancels share timestamp 20
    // (SentEnd key = 20, count = 2). Revising bars from row 1 adds a cancel at 15 and three
    // cancels at 20: the third cancel at 20 goes out as its own Append.
    let settings = LimitDipSettings {
        patience: 1,
        ..SETTINGS
    };
    let mut strategy = LimitDip::new(settings).unwrap();
    let mut b = line(
        "close",
        &[(10, Some(100.0)), (20, Some(90.0)), (20, Some(80.0))],
    );
    let f = fills(&[(12, 10, 0.0, None, Some(2.0))]);
    let init = reset_direct(&mut strategy, input(&b, &[]), input(&f, &[]));
    assert_eq!(
        init,
        vec![Change::Reset(orders_from_actions(&[
            buy(10, 90.0),
            Action::Cancel(20, 10),
            Action::Cancel(20, 10),
        ]))]
    );
    let revise = Change::Revise {
        rows: 1..3,
        with: line(
            "close",
            &[
                (15, Some(95.0)),
                (20, Some(90.0)),
                (20, Some(80.0)),
                (20, Some(70.0)),
            ],
        ),
    };
    revise.apply(&mut b).unwrap();
    let sent = step_direct(&mut strategy, input(&b, &[revise]), input(&f, &[]));
    assert_eq!(
        sent,
        vec![
            Change::Revise {
                rows: 1..3,
                with: orders_from_actions(&[
                    Action::Cancel(15, 10),
                    Action::Cancel(20, 10),
                    Action::Cancel(20, 10),
                ]),
            },
            Change::Append(orders_from_actions(&[Action::Cancel(20, 10)])),
        ],
        "the third cancel at time 20 goes out as an append of its own"
    );
}

#[test]
fn the_output_does_not_depend_on_which_input_updates_first() {
    let bar_batches = [
        vec![Change::Reset(line(
            "close",
            &[(10, Some(100.0)), (20, Some(90.0))],
        ))],
        vec![Change::Append(line(
            "close",
            &[(30, Some(80.0)), (40, Some(120.0))],
        ))],
        vec![Change::UpdateLast(line("close", &[(40, Some(115.0))]))],
    ];
    let fill_batches = [
        vec![Change::Reset(fills(&[]))],
        vec![Change::Append(fills(&[(
            20,
            10,
            2.0,
            Some(95.0),
            Some(0.0),
        )]))],
        vec![Change::Append(fills(&[(35, 30, 0.0, None, Some(-2.0))]))],
    ];
    let expected = orders_from_actions(&[
        buy(10, 90.0),
        stop_loss(30, 2.0, 95.0 * 0.9),
        Action::Cancel(40, 30),
    ]);
    let schedules: [(&str, &[Wake]); 3] = [
        ("together", &[Wake::Both, Wake::Both, Wake::Both]),
        (
            "bars first",
            &[Wake::Both, Wake::Bars, Wake::Fills, Wake::Bars, Wake::Fills],
        ),
        (
            "fills first",
            &[Wake::Both, Wake::Fills, Wake::Fills, Wake::Bars, Wake::Bars],
        ),
    ];
    for (case, steps) in schedules {
        let mut graph = LimitDipGraph::new(bar_batches.clone(), fill_batches.clone());
        for &wake in steps {
            graph.step(wake);
        }
        assert_orders_bit_identical(graph.output().unwrap(), &expected, case);
    }
}

#[test]
fn it_resets_when_it_starts_over() {
    let mut graph = LimitDipGraph::new(
        [vec![Change::Reset(bars(&[100.0, 90.0]))]],
        [vec![Change::Reset(fills(&[]))]],
    );
    graph.step(Wake::Both);
    graph.graph.disconnect(graph.strategy.input(0));
    graph
        .graph
        .connect(graph.bars.output(0), graph.strategy.input(0))
        .unwrap();
    graph.step(Wake::Both);
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(orders_from_actions(&[buy(10, 90.0)]))],
        "rewiring an input makes it start over"
    );
    assert_eq!(graph.updates(), 2, "one reset per update");
}

/// A random integer in `0..n` (`n > 0`).
fn below(rng: &mut Rng, n: i64) -> i64 {
    let n = u64::try_from(n).unwrap();
    i64::try_from(rng.next_u64() % n).unwrap()
}

/// `count` random sorted timestamps in `from..=to`, with frequent repeats.
fn random_times(rng: &mut Rng, count: i64, from: i64, to: i64) -> Vec<i64> {
    let mut picked: Vec<i64> = (0..count)
        .map(|_| from + below(rng, to - from + 1))
        .collect();
    picked.sort_unstable();
    picked
}

/// A random close price: values near 100 that cross dip/stop/target thresholds, plus signed
/// zeros, missing rows, `NaN` and infinities.
fn random_close(rng: &mut Rng) -> Option<f64> {
    match below(rng, 20) {
        0..=1 => None,
        2 => Some(f64::NAN),
        3 => Some(f64::INFINITY),
        4 => Some(f64::NEG_INFINITY),
        5 => Some(-0.0),
        6 => Some(0.0),
        n => Some(75.0 + 5.0 * f64::from(i32::try_from(n - 7).unwrap())),
    }
}

/// Builds a close-only bars dataset at `timestamps` with random closes.
fn random_bars(rng: &mut Rng, timestamps: &[i64]) -> Dataset {
    let rows: Vec<(i64, Option<f64>)> = timestamps
        .iter()
        .map(|&time| (time, random_close(rng)))
        .collect();
    line("close", &rows)
}

/// Builds a random fills dataset at `timestamps`, frequently naming timestamps from `bar_times`.
fn random_fills(rng: &mut Rng, timestamps: &[i64], bar_times: &[i64]) -> Dataset {
    let mut rows = Vec::with_capacity(timestamps.len());
    let mut ids = Vec::with_capacity(timestamps.len());
    for &time in timestamps {
        let order = if !bar_times.is_empty() && below(rng, 4) != 0 {
            let idx = usize::try_from(below(rng, i64::try_from(bar_times.len()).unwrap())).unwrap();
            bar_times[idx]
        } else {
            time - below(rng, 4)
        };
        let id = i64::from(below(rng, 6) == 0);
        let quantity = match below(rng, 8) {
            0 => 0.0,
            1 => 0.5,
            2..=4 => 2.0,
            5 => -2.0,
            6 => -0.5,
            _ => f64::NAN,
        };
        let price = match below(rng, 6) {
            0 => None,
            1 => Some(f64::NAN),
            n => Some(85.0 + 5.0 * f64::from(i32::try_from(n - 2).unwrap())),
        };
        let remaining = match below(rng, 7) {
            0..=2 => Some(0.0),
            3 => Some(-0.0),
            4 => Some(1.5),
            5 => None,
            _ => Some(f64::NAN),
        };
        rows.push((time, order, quantity, price, remaining));
        ids.push(id);
    }
    fills_with_ids(&rows, &ids)
}

/// A random change fitting `dataset`, using `build` to make replacement rows for `timestamps`.
fn random_change(
    rng: &mut Rng,
    dataset: &Dataset,
    mut build: impl FnMut(&mut Rng, &[i64]) -> Dataset,
) -> Change {
    let keys = times(dataset);
    let last = keys.last().copied().unwrap_or(0);
    match below(rng, 12) {
        0 => {
            let count = below(rng, 10);
            let picked = random_times(rng, count, 0, 12);
            Change::Reset(build(rng, &picked))
        }
        1..=5 => {
            let count = below(rng, 4);
            let picked = random_times(rng, count, last, last + 2);
            Change::Append(build(rng, &picked))
        }
        6..=8 if !keys.is_empty() => {
            let before_last = keys.iter().rev().nth(1).copied().unwrap_or(last - 2);
            let picked = random_times(rng, 1, before_last, last + 2);
            Change::UpdateLast(build(rng, &picked))
        }
        _ => {
            let len = i64::try_from(keys.len()).unwrap();
            let start = below(rng, len + 1);
            let end = start + below(rng, len - start + 1);
            let start_idx = usize::try_from(start).unwrap();
            let end_idx = usize::try_from(end).unwrap();
            let from = start_idx
                .checked_sub(1)
                .and_then(|row| keys.get(row))
                .copied()
                .unwrap_or_else(|| keys.first().copied().unwrap_or(0) - 2);
            let to = keys.get(end_idx).copied().unwrap_or(from.max(last) + 2);
            let count = below(rng, 5);
            let picked = random_times(rng, count, from, to);
            Change::Revise {
                rows: start_idx..end_idx,
                with: build(rng, &picked),
            }
        }
    }
}

/// Applies one to three random changes to `dataset` and returns them.
fn random_batch(
    rng: &mut Rng,
    dataset: &mut Dataset,
    mut build: impl FnMut(&mut Rng, &[i64]) -> Dataset,
) -> Vec<Change> {
    let mut batch = Vec::new();
    for _ in 0..=below(rng, 3) {
        let change = random_change(rng, dataset, &mut build);
        change.apply(dataset).unwrap();
        batch.push(change);
    }
    batch
}

fn apply_batch(dataset: &mut Dataset, batch: &[Change]) {
    for change in batch {
        change.apply(dataset).unwrap();
    }
}

/// Counts of emitted change kinds across a randomized streaming test.
#[derive(Default)]
struct ChangeCounts {
    appends: usize,
    updates: usize,
    revises: usize,
    resets: usize,
    fill_only_resets: usize,
}

impl ChangeCounts {
    fn apply(&mut self, output: &mut Option<Dataset>, sent: Vec<Change>, label: &str) {
        for change in sent {
            match &change {
                Change::Append(_) => self.appends += 1,
                Change::UpdateLast(_) => self.updates += 1,
                Change::Revise { .. } => self.revises += 1,
                Change::Reset(_) => self.resets += 1,
            }
            match (&mut *output, change) {
                (_, Change::Reset(dataset)) => *output = Some(dataset),
                (Some(current), change) => change.apply(current).unwrap(),
                (None, change) => panic!("{label}: {change:?} before a reset"),
            }
        }
    }
}

#[test]
fn streaming_random_changes_match_full_recompute_to_the_bit() {
    let mut counts = ChangeCounts::default();
    for seed in 0..50 {
        let mut rng = Rng::new(seed);
        let settings = LimitDipSettings {
            patience: usize::try_from(1 + (seed % 3)).unwrap(),
            ..SETTINGS
        };
        let mut strategy = LimitDip::new(settings).unwrap();
        let mut bar_data = line("close", &[]);
        let mut fill_data = fills(&[]);
        let mut output: Option<Dataset> = None;
        for step in 0..120 {
            let which = below(&mut rng, 3);
            let bar_changes = if step == 0 || which != 1 {
                random_batch(&mut rng, &mut bar_data, random_bars)
            } else {
                Vec::new()
            };
            let bar_keys = times(&bar_data);
            let fill_changes = if step == 0 || which != 2 {
                random_batch(&mut rng, &mut fill_data, |r, ts| {
                    random_fills(r, ts, &bar_keys)
                })
            } else {
                Vec::new()
            };
            let bars_in = input(&bar_data, &bar_changes);
            let fills_in = input(&fill_data, &fill_changes);
            let sent = if step == 0 {
                reset_direct(&mut strategy, bars_in, fills_in)
            } else {
                step_direct(&mut strategy, bars_in, fills_in)
            };
            let bars_reset = step == 0 || has_reset(&bar_changes);
            if !bars_reset && has_reset(&fill_changes) {
                counts.fill_only_resets += 1;
            }
            let label = alloc::format!("seed {seed}, step {step}");
            assert_eq!(
                has_reset(&sent),
                bars_reset,
                "{label}: resets iff starting over or bars reset"
            );
            counts.apply(&mut output, sent, &label);
            let expected = reference_orders(settings, &bar_data, &fill_data);
            assert_orders_bit_identical(output.as_ref().unwrap(), &expected, &label);
        }
    }
    assert!(counts.appends > 100, "appends: {}", counts.appends);
    assert!(counts.updates > 0, "updates: {}", counts.updates);
    assert!(counts.revises > 100, "revises: {}", counts.revises);
    assert!(counts.resets > 50, "resets: {}", counts.resets);
    assert!(
        counts.fill_only_resets > 100,
        "fills-only resets: {}",
        counts.fill_only_resets
    );
}

/// Builds OHLC bars at `timestamps` with wide ranges so limit, stop and target orders fill often.
fn random_ohlc_bars(rng: &mut Rng, timestamps: &[i64]) -> Dataset {
    let rows: Vec<Bar> = timestamps
        .iter()
        .map(|&time| {
            let Some(close) = random_close(rng) else {
                return Bar {
                    time,
                    open: None,
                    high: None,
                    low: None,
                    close: None,
                };
            };
            let spread = 12.0;
            Bar {
                time,
                open: Some(close),
                high: Some(close + spread),
                low: Some(close - spread),
                close: Some(close),
            }
        })
        .collect();
    bars_with_range(&rows)
}

/// Advances OHLC `bars` by one step (append, forming-bar update, or random revise/reset).
fn next_ohlc_step(
    rng: &mut Rng,
    step: usize,
    bars: &mut Dataset,
    next_time: &mut i64,
) -> Vec<Change> {
    if step == 0 {
        let init_times: Vec<i64> = (1..=4).collect();
        *next_time = 5;
        let batch = vec![Change::Reset(random_ohlc_bars(rng, &init_times))];
        apply_batch(bars, &batch);
        return batch;
    }
    if below(rng, 5) == 0 {
        let batch = random_batch(rng, bars, random_ohlc_bars);
        *next_time = times(bars).last().copied().unwrap_or(0) + 1;
        return batch;
    }
    if below(rng, 3) != 0 || bars.row_count() == 0 {
        let time = *next_time;
        *next_time += 1;
        let batch = vec![Change::Append(random_ohlc_bars(rng, &[time]))];
        apply_batch(bars, &batch);
        return batch;
    }
    let last = times(bars).last().copied().unwrap();
    let batch = vec![Change::UpdateLast(random_ohlc_bars(rng, &[last]))];
    apply_batch(bars, &batch);
    batch
}

/// Wires `script(bars) -> strategy -> broker` with a feedback edge from broker fills to strategy
/// and a probe on the strategy's orders.
struct FeedbackHarness {
    graph: Graph,
    bars: NodeId,
    strategy: NodeId,
    broker: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl FeedbackHarness {
    fn new(bar_batches: Vec<Vec<Change>>, strategy_node: Box<dyn Node>) -> Self {
        let mut graph = Graph::new();
        let bars = graph.add_node(script(bar_batches), describe("bars"));
        let strategy = graph.add_node(strategy_node, describe("strategy"));
        let broker = graph.add_node(
            Box::new(Recomputed::new(BacktestBroker::new())),
            describe("broker"),
        );
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(bars.output(0), strategy.input(0)).unwrap();
        graph.connect(bars.output(0), broker.input(0)).unwrap();
        graph.connect(strategy.output(0), broker.input(1)).unwrap();
        graph
            .connect_feedback(broker.output(0), strategy.input(1))
            .unwrap();
        graph.connect(strategy.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            bars,
            strategy,
            broker,
            seen,
        }
    }

    fn step(&mut self, wake_bars: WakeBars) {
        if matches!(wake_bars, WakeBars::Yes) {
            self.graph.wake(self.bars);
        }
        self.graph.step(Timestamp(0)).unwrap();
    }

    fn step_tracking_reset(&mut self, wake_bars: WakeBars) -> bool {
        let before = self.seen.borrow().len();
        self.step(wake_bars);
        self.seen.borrow()[before..]
            .iter()
            .any(|batch| has_reset(batch))
    }
}

/// Whether to wake the bar source before stepping a [`FeedbackHarness`].
#[derive(Clone, Copy)]
enum WakeBars {
    Yes,
    No,
}

#[test]
fn broker_reset_on_feedback_edge_does_not_reset_limit_dip() {
    // Bar 0 (10): close 100 -> LimitDip places buy@10 limit 90.
    // Bar 1 (20): low 85 <= 90 -> BacktestBroker fills buy@10 at 90 and queues Change::Reset on
    // the feedback edge in Step 1.
    // Bar 2 (30): close 95 -> after seeing fill@20 on Step 2, LimitDip appends stop_loss@30
    // incrementally without emitting a second Change::Reset.
    // Bar 3 (40): stop_loss@30 rests; broker feeds that back and Step 3 settles cleanly.
    let bar = |time, open, high, low, close| Bar {
        time,
        open: Some(open),
        high: Some(high),
        low: Some(low),
        close: Some(close),
    };
    let ohlc = bars_with_range(&[
        bar(10, 100.0, 105.0, 95.0, 100.0),
        bar(20, 95.0, 96.0, 85.0, 92.0),
        bar(30, 92.0, 96.0, 91.0, 95.0),
        bar(40, 95.0, 96.0, 94.0, 95.0),
    ]);
    let mut harness = FeedbackHarness::new(
        vec![vec![Change::Reset(ohlc)]],
        Box::new(LimitDip::new(SETTINGS).unwrap()),
    );

    // Step 1: initial reset places buy@10; broker fills it and queues Change::Reset on feedback.
    harness.step(WakeBars::Yes);
    assert_eq!(
        *harness.seen.borrow(),
        vec![vec![Change::Reset(orders_from_actions(&[buy(10, 90.0)]))]],
        "Step 1 emits the initial reset"
    );
    assert!(harness.graph.feedback_waiting(), "broker reset queued");

    // Step 2: broker's Change::Reset reaches LimitDip; it updates incrementally and must NOT
    // emit a second Change::Reset. The graph delivers the append as an end-of-dataset revise
    // because the broker's Step 1 reset carries history (ADR 0044, ADR 0047).
    harness.step(WakeBars::No);
    assert_eq!(harness.seen.borrow().len(), 2, "Step 2 wakes probe");
    assert_eq!(
        harness.seen.borrow()[1],
        vec![Change::Revise {
            rows: 1..1,
            with: orders_from_actions(&[stop_loss(30, 2.0, 90.0 * 0.9)]),
        }],
        "Step 2 broker reset on feedback edge must emit an incremental change, never Change::Reset"
    );
    assert!(harness.graph.feedback_waiting(), "resting stop queued");

    // Step 3: resting stop arrives; no orders change, no reset is emitted, and loop settles.
    harness.step(WakeBars::No);
    assert_eq!(harness.seen.borrow().len(), 2, "Step 3 emits nothing");
    assert!(!harness.graph.feedback_waiting(), "feedback loop settled");
}

#[test]
fn streaming_through_a_graph_with_feedback_matches_full_recompute_to_the_bit() {
    let mut incremental = 0usize;
    let mut feedback_steps = 0usize;
    for seed in 0..25 {
        let mut rng = Rng::new(seed + 2000);
        let mut bars = random_ohlc_bars(&mut rng, &[]);
        let mut next_time = 1_i64;
        let batches: Vec<Vec<Change>> = (0..60)
            .map(|step| next_ohlc_step(&mut rng, step, &mut bars, &mut next_time))
            .collect();
        let mut inc =
            FeedbackHarness::new(batches.clone(), Box::new(LimitDip::new(SETTINGS).unwrap()));
        let mut ref_g = FeedbackHarness::new(
            batches.clone(),
            Box::new(Recomputed::new(StatelessLimitDip { settings: SETTINGS })),
        );
        for (step, bar_batch) in batches.iter().enumerate() {
            let bars_reset = step == 0 || has_reset(bar_batch);
            let sent_reset = inc.step_tracking_reset(WakeBars::Yes);
            ref_g.step(WakeBars::Yes);
            assert_eq!(
                sent_reset, bars_reset,
                "feedback seed {seed}, step {step}: LimitDip resets iff bars reset"
            );
            assert_feedback_graphs_equal(&inc, &ref_g, seed, step, 0);
            for settle in 1..=3 {
                if !inc.graph.feedback_waiting() && !ref_g.graph.feedback_waiting() {
                    break;
                }
                feedback_steps += 1;
                let sent_reset = inc.step_tracking_reset(WakeBars::No);
                ref_g.step(WakeBars::No);
                assert!(
                    !sent_reset,
                    "feedback seed {seed}, step {step}, settle {settle}: broker feedback must \
                     never trigger Change::Reset"
                );
                assert_feedback_graphs_equal(&inc, &ref_g, seed, step, settle);
            }
        }
        incremental += inc
            .seen
            .borrow()
            .iter()
            .flatten()
            .filter(|change| matches!(change, Change::Append(_) | Change::UpdateLast(_)))
            .count();
    }
    assert!(incremental > 100, "incremental updates: {incremental}");
    assert!(feedback_steps > 100, "feedback steps: {feedback_steps}");
}

/// Checks that two feedback harnesses agree to the bit on orders, fills, positions and waiting
/// feedback state.
fn assert_feedback_graphs_equal(
    inc: &FeedbackHarness,
    ref_g: &FeedbackHarness,
    seed: u64,
    step: usize,
    settle: usize,
) {
    let label = alloc::format!("feedback seed {seed}, step {step}, settle {settle}");
    assert_eq!(
        inc.graph.feedback_waiting(),
        ref_g.graph.feedback_waiting(),
        "{label}: feedback_waiting"
    );
    assert_orders_bit_identical(
        inc.graph.output(inc.strategy.output(0)).unwrap(),
        ref_g.graph.output(ref_g.strategy.output(0)).unwrap(),
        &label,
    );
    assert_dataset_bit_identical(
        inc.graph.output(inc.broker.output(0)).unwrap(),
        ref_g.graph.output(ref_g.broker.output(0)).unwrap(),
        &["quantity", "price", "remaining"],
        &label,
    );
    assert_dataset_bit_identical(
        inc.graph.output(inc.broker.output(1)).unwrap(),
        ref_g.graph.output(ref_g.broker.output(1)).unwrap(),
        &["position", "pnl"],
        &label,
    );
}

#[test]
fn streaming_two_scripts_through_a_graph_matches_full_recompute_to_the_bit() {
    let mut incremental = 0usize;
    for seed in 0..20 {
        let mut rng = Rng::new(seed + 3000);
        let mut bar_data = line("close", &[]);
        let mut fill_data = fills(&[]);
        let mut bar_batches = Vec::new();
        let mut fill_batches = Vec::new();
        let mut snapshots = Vec::new();
        for step in 0..60 {
            let bar_batch = if step == 0 {
                let init = vec![Change::Reset(random_bars(&mut rng, &[1, 2, 3, 4]))];
                apply_batch(&mut bar_data, &init);
                init
            } else {
                random_batch(&mut rng, &mut bar_data, random_bars)
            };
            let bar_keys = times(&bar_data);
            let fill_batch = if step == 0 {
                let init = vec![Change::Reset(random_fills(&mut rng, &[2], &bar_keys))];
                apply_batch(&mut fill_data, &init);
                init
            } else {
                random_batch(&mut rng, &mut fill_data, |r, ts| {
                    random_fills(r, ts, &bar_keys)
                })
            };
            bar_batches.push(bar_batch);
            fill_batches.push(fill_batch);
            snapshots.push((bar_data.clone(), fill_data.clone()));
        }
        let mut graph = LimitDipGraph::new(bar_batches, fill_batches);
        for (step, (bars, fills)) in snapshots.iter().enumerate() {
            graph.step(Wake::Both);
            let expected = reference_orders(SETTINGS, bars, fills);
            let label = alloc::format!("two-script graph seed {seed}, step {step}");
            assert_orders_bit_identical(graph.output().unwrap(), &expected, &label);
        }
        incremental += graph
            .seen
            .borrow()
            .iter()
            .flatten()
            .filter(|change| matches!(change, Change::Append(_) | Change::UpdateLast(_)))
            .count();
    }
    assert!(
        incremental > 50,
        "expected many incremental order changes, got {incremental}"
    );
}
