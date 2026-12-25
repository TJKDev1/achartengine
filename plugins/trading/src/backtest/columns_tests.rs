//! What the outputs say beyond what a strategy needs: why an order ended, what was asked for, and
//! what a position cost and has free (ADR 0105).

use super::BacktestBroker;
use super::test_rows::{self, closing, limit, quiet, resting, stop, with_name};
use crate::test_support::{
    Bar, TestOrder, bars_with_range, bools, full_orders_dataset, hand_orders_dataset, integers,
    no_hand_orders, run_node, strings, timestamps, values,
};
use crate::{UNTIL_CANCELLED, market_schema, reason, terms_schema};
use achart_abi::orders::asks_for_order;
use achart_core::{
    ColumnMeta, ColumnType, ColumnValues, Dataset, Licence, LicenceRule, Precision, Schema,
    Timestamp, Unit,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// What the broker makes of `orders` in bars at 10, 20 and so on, which trade from 99 to 101.
fn run(bars: usize, orders: &[TestOrder]) -> Vec<Dataset> {
    let bars: Vec<Bar> = (1..).map(|n| quiet(n * 10)).take(bars).collect();
    let inputs = [
        &bars_with_range(&bars),
        &full_orders_dataset(orders),
        &no_hand_orders(),
    ];
    run_node(&mut BacktestBroker::new(), &inputs)
}

/// Each row of the fills that has a reason, as `(order, id, reason)`.
fn reasons(fills: &Dataset) -> Vec<(i64, i64, String)> {
    let names = timestamps(fills, "order")
        .into_iter()
        .zip(integers(fills, "id"));
    names
        .zip(strings(fills, "reason"))
        .filter_map(|((order, id), reason)| Some((order, id, reason?)))
        .collect()
}

/// Every row at 15 with and without an id, a cancel and a replacement, and with each kind of size.
fn every_kind_of_row() -> Vec<TestOrder> {
    let sizes = [None, Some(0.0), Some(f64::NAN), Some(1.0), Some(-1.0)];
    let mut rows: Vec<TestOrder> = sizes
        .into_iter()
        .map(|quantity| TestOrder {
            quantity,
            ..with_name(TestOrder::blank(15), 3)
        })
        .collect();
    let edits: [fn(TestOrder) -> TestOrder; 3] = [
        |row| TestOrder { id: None, ..row },
        |row| TestOrder {
            cancels: Some(5),
            ..row
        },
        |row| replacing(5, row),
    ];
    for edit in edits {
        rows.extend(rows.clone().into_iter().map(edit));
    }
    rows
}

/// The host waits for an answer to every row that `asks_for_order` picks (ADR 0105). This crate
/// can't call it, since it depends only on `achart-core`.
#[test]
fn the_broker_answers_the_rows_the_host_waits_for() {
    let rows = every_kind_of_row();
    let waits = |row: &TestOrder| {
        let [cancels, replaces] = [row.cancels, row.replaces].map(|time| time.map(Timestamp));
        asks_for_order(row.id, row.quantity, cancels, replaces)
    };
    for row in &rows {
        let answers = test_rows::run(&[quiet(10), quiet(20), quiet(30)], &[*row], &[]);
        let fills = answers.fills.iter().map(|&(_, order, id, ..)| (order, id));
        let open = answers.open.iter().map(|&(order, id, ..)| (order, id));
        let is_answered = fills.chain(open).any(|name| name == (15, 3));
        assert_eq!(is_answered, waits(row), "{row:?}");
    }
    let waited = rows.iter().filter(|row| waits(row)).count();
    assert_eq!((rows.len(), waited), (40, 7));
}

/// 2 bought at 10 with id 9.
fn bought() -> TestOrder {
    with_name(TestOrder::market(10, 2.0), 9)
}

/// `order`, in the place of the one placed at `old` with its id.
fn replacing(old: i64, order: TestOrder) -> TestOrder {
    TestOrder {
        replaces: Some(old),
        ..order
    }
}

/// Rows, and the orders they refuse, end or cut down, each with its reason.
type ReasonCase = (&'static str, Vec<TestOrder>, Vec<(i64, i64, &'static str)>);

fn refusals() -> Vec<ReasonCase> {
    let over = |order: TestOrder| TestOrder {
        until: Some(order.time),
        ..order
    };
    let nan = TestOrder {
        limit: Some(f64::NAN),
        ..TestOrder::market(20, 1.0)
    };
    let nothing = TestOrder {
        quantity: None,
        ..limit(20, 1.0, 90.0)
    };
    vec![
        (
            "a replacement whose time is over",
            vec![
                limit(10, 1.0, 90.0),
                replacing(10, over(limit(20, 1.0, 91.0))),
            ],
            vec![(20, 0, reason::LATE)],
        ),
        (
            "a price that is no number",
            vec![nan],
            vec![(20, 0, reason::INVALID)],
        ),
        (
            "a replacement without a size",
            vec![limit(10, 1.0, 90.0), replacing(10, nothing)],
            vec![(20, 0, reason::INVALID)],
        ),
        (
            "a replacement on the other side",
            vec![limit(10, 1.0, 90.0), replacing(10, limit(20, -1.0, 110.0))],
            vec![(20, 0, reason::INVALID)],
        ),
    ]
}

fn closing_nothing() -> Vec<ReasonCase> {
    vec![
        (
            "a sale of nothing",
            vec![closing(limit(20, -1.0, 110.0))],
            vec![(20, 0, reason::NOTHING_FREE)],
        ),
        (
            "a sale in the bar in which another sells everything",
            vec![
                bought(),
                closing(TestOrder::market(20, -2.0)),
                with_name(closing(TestOrder::market(20, -2.0)), 1),
            ],
            vec![(20, 1, reason::NOTHING_FREE)],
        ),
        (
            "a purchase that only closes, while more is held",
            vec![bought(), closing(limit(20, 1.0, 90.0))],
            vec![(20, 0, reason::NOTHING_FREE)],
        ),
        (
            "a sale of what another order claims",
            vec![
                bought(),
                closing(stop(20, -2.0, 90.0)),
                closing(limit(30, -1.0, 110.0)),
            ],
            vec![(30, 0, reason::NOTHING_FREE)],
        ),
        (
            "a replacement of an order that filled",
            vec![
                TestOrder::market(10, 1.0),
                replacing(10, limit(20, 1.0, 90.0)),
            ],
            vec![(20, 0, reason::GONE)],
        ),
        (
            "a stop for one bar moved after it",
            vec![
                bought(),
                closing(TestOrder {
                    until: None,
                    ..stop(20, -1.0, 90.0)
                }),
                replacing(20, closing(stop(31, -1.0, 91.0))),
            ],
            vec![(20, 0, reason::EXPIRED), (31, 0, reason::GONE)],
        ),
    ]
}

/// Orders whose time is over end for that, whatever else happens in the bar.
fn times_over() -> Vec<ReasonCase> {
    let until = |until: i64, order: TestOrder| TestOrder {
        until: Some(until),
        ..order
    };
    let short_stop = until(30, closing(stop(20, -2.0, 90.0)));
    let sale = |size| closing(TestOrder::market(30, size));
    vec![
        (
            "a new order",
            vec![until(10, limit(10, 1.0, 90.0))],
            vec![(10, 0, reason::EXPIRED)],
        ),
        (
            "a new sale of nothing",
            vec![until(20, closing(limit(20, -1.0, 110.0)))],
            vec![(20, 0, reason::EXPIRED)],
        ),
        (
            "a new sale of more than is held",
            vec![bought(), until(20, closing(limit(20, -5.0, 110.0)))],
            vec![(20, 0, reason::EXPIRED)],
        ),
        (
            "a new sale of nothing that is wrong by itself",
            vec![TestOrder {
                stop_loss: Some(90.0),
                ..until(20, closing(limit(20, -1.0, 110.0)))
            }],
            vec![(20, 0, reason::INVALID)],
        ),
        (
            "a stop when everything is sold",
            vec![bought(), short_stop, sale(-2.0)],
            vec![(20, 0, reason::EXPIRED)],
        ),
        (
            "a stop when a part is sold",
            vec![bought(), short_stop, sale(-1.5)],
            vec![(20, 0, reason::EXPIRED)],
        ),
    ]
}

fn ends() -> Vec<ReasonCase> {
    let one_bar = TestOrder {
        limit: Some(90.0),
        ..TestOrder::market(10, 1.0)
    };
    vec![
        (
            "a cancel",
            vec![limit(10, 1.0, 90.0), TestOrder::cancel(20, 10, 0)],
            vec![(10, 0, reason::CANCELLED)],
        ),
        (
            "a replacement",
            vec![limit(10, 1.0, 90.0), replacing(10, limit(20, 1.0, 91.0))],
            vec![(10, 0, reason::REPLACED)],
        ),
        ("one bar", vec![one_bar], vec![(10, 0, reason::EXPIRED)]),
        (
            "a sale of everything",
            vec![
                bought(),
                closing(stop(20, -2.0, 90.0)),
                TestOrder::market(30, -2.0),
            ],
            vec![(20, 0, reason::FLAT)],
        ),
        (
            "a sale of a part",
            vec![
                bought(),
                closing(stop(20, -1.0, 90.0)),
                with_name(closing(limit(20, -1.0, 110.0)), 1),
                TestOrder::market(30, -1.0),
            ],
            vec![(20, 1, reason::NOTHING_FREE)],
        ),
    ]
}

fn cuts() -> Vec<ReasonCase> {
    vec![
        (
            "a sale of more than is held",
            vec![bought(), closing(TestOrder::market(20, -5.0))],
            vec![(20, 0, reason::CUT_TO_FREE)],
        ),
        (
            "a stop for more than is held, told once",
            vec![bought(), closing(stop(20, -5.0, 90.0))],
            vec![(20, 0, reason::CUT_TO_FREE)],
        ),
        (
            "a stop for what is held",
            vec![bought(), closing(stop(20, -2.0, 90.0))],
            vec![],
        ),
        (
            "a stop that rests while a part is sold",
            vec![
                bought(),
                closing(stop(20, -2.0, 90.0)),
                TestOrder::market(30, -1.5),
            ],
            vec![(20, 0, reason::CUT_TO_FREE)],
        ),
        (
            "a stop that comes with the sale of a part",
            vec![
                bought(),
                closing(stop(20, -2.0, 90.0)),
                with_name(closing(TestOrder::market(20, -1.5)), 1),
            ],
            vec![(20, 0, reason::CUT_TO_FREE)],
        ),
    ]
}

#[test]
fn the_fills_say_why_an_order_was_refused_cut_or_ended() {
    for (case, orders, expected) in
        [refusals(), closing_nothing(), times_over(), ends(), cuts()].concat()
    {
        let fills = run(5, &orders).swap_remove(0);
        let expected: Vec<(i64, i64, String)> = expected
            .into_iter()
            .map(|(order, id, reason)| (order, id, reason.into()))
            .collect();
        assert_eq!(reasons(&fills), expected, "{case}");
    }
}

#[test]
fn a_strategys_sale_that_leaves_what_the_user_claims_was_cut() {
    let bars: Vec<Bar> = (1..5).map(|n| quiet(n * 10)).collect();
    let inputs = [
        &bars_with_range(&bars),
        &full_orders_dataset(&[bought(), closing(TestOrder::market(30, -2.0))]),
        &hand_orders_dataset(&[
            closing(limit(20, -0.5, 110.0)),
            with_name(closing(stop(30, -1.0, 90.0)), 1),
        ]),
    ];
    let fills = run_node(&mut BacktestBroker::new(), &inputs).swap_remove(0);
    assert_eq!(values(&fills, "quantity"), [Some(2.0), Some(-0.5)]);
    assert_eq!(values(&fills, "asked"), [Some(2.0), Some(-2.0)]);
    assert_eq!(reasons(&fills), [(30, 0, reason::CUT_TO_FREE.into())]);
}

#[test]
fn every_row_about_an_order_repeats_what_it_asked_for() {
    let nan = TestOrder {
        id: Some(1),
        quantity: Some(f64::NAN),
        replaces: Some(10),
        ..TestOrder::blank(30)
    };
    let orders = [
        TestOrder {
            stop_loss: Some(90.0),
            ..bought()
        },
        TestOrder {
            limit: Some(80.0),
            ..closing(stop(20, 3.0, 120.0))
        },
        closing(TestOrder::market(30, -5.0)),
        nan,
    ];
    let fills = run(5, &orders).swap_remove(0);
    let stop_id = 9 + (1 << 32);
    let rows = integers(&fills, "id")
        .into_iter()
        .zip(values(&fills, "asked"));
    assert_eq!(
        rows.collect::<Vec<_>>(),
        [
            (9, Some(2.0)),
            // The refused purchase, and then the stop that rests.
            (0, Some(3.0)),
            (stop_id, Some(-2.0)),
            (1, None),
            (0, Some(-5.0)),
            (stop_id, Some(-2.0)),
        ]
    );
    assert_eq!(
        values(&fills, "quantity")[4],
        Some(-2.0),
        "it was cut to what is held"
    );
    let no = None;
    let its_stop = Some(90.0);
    assert_eq!(values(&fills, "limit"), [no, Some(80.0), no, no, no, no]);
    assert_eq!(
        values(&fills, "stop"),
        [no, Some(120.0), its_stop, no, no, its_stop]
    );
    let closes = [false, true, true, false, true, true];
    assert_eq!(bools(&fills, "closes"), closes.map(Some));
    assert_eq!(values(&fills, "fee"), [None; 6]);
    assert_eq!(strings(&fills, "message"), vec![None; 6]);
}

#[test]
fn rounding_alone_is_no_cut() {
    let orders = [
        TestOrder::market(10, 100_000.7),
        TestOrder::market(20, -100_000.0),
        closing(TestOrder::market(30, -0.7)),
    ];
    let fills = run(5, &orders).swap_remove(0);
    let quantity = values(&fills, "quantity")[2].unwrap();
    assert!(quantity > -0.7, "{quantity} is a little less");
    assert_eq!(reasons(&fills), []);
}

/// Whether the last row says that its order closes, after the stop at 20 that only closes and
/// `last`, whose row doesn't say so.
fn last_closes(stop_until: Option<i64>, last: TestOrder) -> Option<bool> {
    let old = TestOrder {
        until: stop_until,
        ..closing(stop(20, -2.0, 90.0))
    };
    let fills = run(5, &[bought(), old, last]).swap_remove(0);
    let names = timestamps(&fills, "order").into_iter();
    let mut rows = names.zip(bools(&fills, "closes"));
    rows.rfind(|row| row.0 == last.time).unwrap().1
}

#[test]
fn a_refused_replacement_of_a_closing_order_is_one_too() {
    let blank = replacing(20, TestOrder::blank(30));
    let purchase = replacing(20, limit(30, 1.0, 80.0));
    let cases = [
        ("no size", UNTIL_CANCELLED.0, blank, true),
        ("the other side", UNTIL_CANCELLED.0, purchase, true),
        ("no size, on its last close", 30, blank, true),
        (
            "too late, in the bar that ends it",
            30,
            replacing(20, stop(31, -2.0, 91.0)),
            true,
        ),
        (
            "an order that ended before",
            30,
            replacing(20, stop(41, -2.0, 91.0)),
            false,
        ),
        (
            "an order that never was",
            UNTIL_CANCELLED.0,
            replacing(19, stop(30, -2.0, 91.0)),
            false,
        ),
        (
            "no replacement",
            UNTIL_CANCELLED.0,
            TestOrder {
                limit: Some(f64::NAN),
                ..stop(30, -2.0, 91.0)
            },
            false,
        ),
    ];
    for (case, until, last, closes) in cases {
        assert_eq!(last_closes(Some(until), last), Some(closes), "{case}");
    }
    // It ended in the bar at 30, and a row from its close still finds it.
    assert_eq!(last_closes(None, blank), Some(true), "after its one bar");
}

/// Each order that the fills name as `(order, id, of)`, by its first row.
fn came_with(orders: &[TestOrder]) -> Vec<(i64, i64, Option<i64>)> {
    let fills = run(5, orders).swap_remove(0);
    let of = fills.column("of").unwrap();
    let ColumnValues::Timestamp(times) = &of.values else {
        panic!("no times: {of:?}");
    };
    let times = times.iter().enumerate();
    let of = times.map(|(row, time)| of.is_valid(row).then_some(time.0));
    let mut seen = Vec::new();
    for ((order, id), of) in timestamps(&fills, "order")
        .into_iter()
        .zip(integers(&fills, "id"))
        .zip(of)
    {
        match seen
            .iter()
            .find(|row: &&(i64, i64, _)| (row.0, row.1) == (order, id))
        {
            Some(row) => assert_eq!(row.2, of, "all rows about an order say the same"),
            None => seen.push((order, id, of)),
        }
    }
    seen
}

/// The ids of the first and the second stop of the order with id 0.
const STOP_ID: i64 = 1 << 32;
const NEXT_STOP_ID: i64 = 3 << 32;

/// 2 bought at `time` with id 0 and a stop at 90.
fn bought_with_stop(time: i64) -> TestOrder {
    TestOrder {
        stop_loss: Some(90.0),
        ..TestOrder::market(time, 2.0)
    }
}

#[test]
fn a_moved_stop_doesnt_look_as_if_it_came_with_a_new_order() {
    let moved = with_name(closing(stop(20, -2.0, 91.0)), STOP_ID);
    let orders = [
        bought_with_stop(10),
        replacing(10, moved),
        bought_with_stop(20),
    ];
    assert_eq!(
        came_with(&orders),
        [
            (10, 0, None),
            (10, STOP_ID, Some(10)),
            (20, STOP_ID, Some(10)),
            (20, 0, None),
            (20, NEXT_STOP_ID, Some(20)),
        ]
    );
}

#[test]
fn a_stop_that_ends_in_its_first_row_shows_that_the_broker_made_it() {
    let orders = [
        bought_with_stop(10),
        with_name(TestOrder::market(10, -2.0), 1),
    ];
    let made = (10, STOP_ID, Some(10));
    assert_eq!(came_with(&orders), [(10, 0, None), (10, 1, None), made]);
    let fills = run(5, &orders).swap_remove(0);
    assert_eq!(reasons(&fills), [(10, STOP_ID, reason::FLAT.into())]);
}

#[test]
fn a_refused_order_says_what_it_would_have_belonged_to() {
    let purchase = |id| with_name(limit(30, 1.0, 80.0), id);
    let cases = [
        ("a move of a made stop", 10, purchase(STOP_ID), Some(10)),
        (
            "one of an order that isn't there",
            15,
            purchase(STOP_ID),
            None,
        ),
        ("one of a limit order", 20, limit(30, -1.0, 110.0), None),
    ];
    for (case, old, last, of) in cases {
        let orders = [
            bought_with_stop(10),
            limit(20, 1.0, 80.0),
            replacing(old, last),
        ];
        let row = (30, last.id.unwrap(), of);
        assert!(came_with(&orders).contains(&row), "{case}");
    }
    // Nothing is held, so both are refused.
    let sales = [
        closing(stop(20, -1.0, 90.0)),
        with_name(closing(limit(20, -1.0, 110.0)), 1),
    ];
    assert_eq!(came_with(&sales), [(20, 0, Some(20)), (20, 1, None)]);
}

/// A bar at `time` that trades at `price` alone.
fn bar_at(time: i64, price: f64) -> Bar {
    let price = Some(price);
    Bar {
        time,
        open: price,
        high: price,
        low: price,
        close: price,
    }
}

#[test]
fn the_average_is_what_the_units_held_cost() {
    let trades = [
        (100.0, 1.0, Some(100.0)),
        (130.0, 2.0, Some(120.0)),
        // A sale of a part leaves it.
        (200.0, -1.0, Some(120.0)),
        // Beyond the position, the rest opens at its own price.
        (90.0, -5.0, Some(90.0)),
        (60.0, -2.0, Some(78.0)),
        (50.0, 1.0, Some(78.0)),
        (70.0, 4.0, None),
        (40.0, 3.0, Some(40.0)),
    ];
    let times = || (0..).map(|n| n * 10);
    let bars: Vec<Bar> = times()
        .zip(&trades)
        .map(|(time, trade)| bar_at(time + 5, trade.0))
        .collect();
    let orders: Vec<TestOrder> = times()
        .zip(&trades)
        .map(|(time, trade)| TestOrder::market(time, trade.1))
        .collect();
    let inputs = [
        &bars_with_range(&bars),
        &full_orders_dataset(&orders),
        &no_hand_orders(),
    ];
    let positions = run_node(&mut BacktestBroker::new(), &inputs).swap_remove(1);
    let averages: Vec<Option<f64>> = trades.iter().map(|trade| trade.2).collect();
    assert_eq!(values(&positions, "average"), averages);
    for unknown in ["cash", "free_cash"] {
        assert_eq!(values(&positions, unknown), [None; 8], "{unknown}");
    }
}

#[test]
fn what_is_free_is_what_no_resting_order_claims() {
    let long = [
        TestOrder {
            quantity: Some(3.0),
            stop_loss: Some(90.0),
            take_profit: Some(110.0),
            ..bought()
        },
        with_name(TestOrder::market(20, 2.0), 8),
        closing(TestOrder {
            until: Some(40),
            ..limit(30, -0.5, 105.0)
        }),
        // An order that opens claims nothing of it.
        with_name(limit(30, -1.0, 120.0), 7),
    ];
    let short = long.map(|order| TestOrder {
        quantity: order.quantity.map(|size| -size),
        limit: order.limit.map(|price| 200.0 - price),
        stop_loss: order.stop_loss.map(|price| 200.0 - price),
        take_profit: order.take_profit.map(|price| 200.0 - price),
        ..order
    });
    let free = |orders: &[TestOrder]| values(&run(5, orders)[1], "free");
    let bits = |rows: Vec<Option<f64>>| -> Vec<u64> {
        rows.into_iter().map(|row| row.unwrap().to_bits()).collect()
    };
    // The stop and the target are one claim. The limit order's time is over after the bar at 40.
    let expected = [0.0, 0.0, 2.0, 1.5, 2.0];
    assert_eq!(bits(free(&long)), expected.map(f64::to_bits));
    let expected = [0.0, 0.0, -2.0, -1.5, -2.0];
    assert_eq!(bits(free(&short)), expected.map(f64::to_bits));
}

#[test]
fn an_order_that_waits_for_a_price_counts_for_what_is_free() {
    let only_open = |time: i64| Bar {
        high: None,
        low: None,
        ..quiet(time)
    };
    let one_bar = |order: TestOrder| TestOrder {
        until: None,
        ..closing(order)
    };
    let bars = [
        quiet(20),
        quiet(30),
        only_open(40),
        only_open(50),
        quiet(60),
    ];
    let strategy = [
        with_name(TestOrder::market(10, 5.0), 9),
        one_bar(stop(30, -2.0, 90.0)),
    ];
    let hand = [
        closing(limit(20, -1.0, 110.0)),
        with_name(closing(limit(40, -4.0, 112.0)), 1),
    ];
    let free = |hand: &[TestOrder]| {
        let inputs = [
            &bars_with_range(&bars),
            &full_orders_dataset(&strategy),
            &hand_orders_dataset(hand),
        ];
        let outputs = run_node(&mut BacktestBroker::new(), &inputs);
        let free = values(&outputs[1], "free");
        free.into_iter().map(Option::unwrap).collect::<Vec<f64>>()
    };
    assert_eq!(free(&[]), [5.0, 5.0, 3.0, 3.0, 5.0]);
    // At 50, orders for 1, 2 and 4 are there to close 5.
    assert_eq!(free(&hand), [5.0, 4.0, 2.0, 0.0, 0.0]);
}

/// `dataset` with this licence and unit on the column `name`.
fn licensed(dataset: &Dataset, name: &str, licence: Licence) -> Dataset {
    let meta = ColumnMeta {
        licence,
        precision: Precision::Step(0.5),
        unit: Unit::Label(name.into()),
    };
    let columns = dataset.columns().iter().cloned();
    let columns = columns.map(|column| {
        if column.name == name {
            column.with_meta(meta.clone())
        } else {
            column
        }
    });
    Dataset::new(columns.collect(), Some("time")).unwrap()
}

#[test]
fn the_new_columns_keep_the_metadata_of_what_they_come_from() {
    let no_export = Licence {
        export: LicenceRule::Forbidden,
        ..Licence::default()
    };
    let no_redistribution = Licence {
        redistribute: LicenceRule::Forbidden,
        ..Licence::default()
    };
    let bars = bars_with_range(&[quiet(10), quiet(20)]);
    let bars = licensed(&bars, "open", no_export);
    let orders = full_orders_dataset(&[bought(), resting(limit(10, 1.0, 90.0))]);
    let orders = licensed(&orders, "quantity", no_redistribution);
    let outputs = run_node(
        &mut BacktestBroker::new(),
        &[&bars, &orders, &hand_orders_dataset(&[])],
    );
    let meta = |port: usize, name: &str| outputs[port].column(name).unwrap().meta.clone();
    let (price, size) = (meta(0, "price"), meta(0, "quantity"));
    assert_eq!(price.unit, Unit::Label("open".into()));
    assert_eq!(size.unit, Unit::Label("quantity".into()));
    for (port, name) in [(0, "limit"), (0, "stop"), (3, "limit")] {
        assert_eq!(meta(port, name), price, "{name}");
    }
    for (port, name) in [(0, "asked"), (1, "free"), (3, "filled")] {
        assert_eq!(meta(port, name), size, "{name}");
    }
    let average = meta(1, "average");
    assert_eq!(average.licence, no_export.and(no_redistribution));
    assert_eq!(
        average,
        ColumnMeta {
            licence: average.licence,
            ..price.derived()
        },
        "a mean of prices is off their tick size"
    );
}

/// The columns of `schema`, which is keyed by its time and has no tag.
fn untagged_columns(schema: &Schema) -> Vec<(&str, ColumnType)> {
    assert_eq!(schema.key, Some(ColumnType::Timestamp));
    assert!(schema.tags.is_empty());
    let columns = schema.columns.iter();
    columns
        .map(|column| (column.name.as_str(), column.column_type))
        .collect()
}

#[test]
fn the_terms_have_a_column_for_each_cost_and_limit_of_a_market() {
    let number = |name| (name, ColumnType::F64);
    assert_eq!(
        untagged_columns(&terms_schema()),
        [
            ("time", ColumnType::Timestamp),
            number("taker_fee"),
            number("maker_fee"),
            number("slippage"),
            number("min_size"),
            number("min_value"),
            number("size_step"),
            number("price_step"),
            ("exits", ColumnType::I64),
        ]
    );
}

#[test]
fn a_market_says_its_id_its_currencies_and_what_an_order_may_be() {
    let schema = market_schema();
    let number = |name| (name, ColumnType::F64);
    let columns = untagged_columns(&schema);
    assert_eq!(
        columns,
        [
            ("time", ColumnType::Timestamp),
            ("market", ColumnType::Str),
            ("base", ColumnType::Str),
            ("quote", ColumnType::Str),
            number("size_step"),
            number("price_step"),
            number("min_size"),
            number("min_value"),
            ("exits", ColumnType::I64),
            ("complete_to", ColumnType::Timestamp),
        ]
    );
    // A broker repeats these in its terms, so they are the same there.
    let terms = terms_schema();
    let terms = untagged_columns(&terms);
    for name in ["size_step", "price_step", "min_size", "min_value", "exits"] {
        let own = columns.iter().find(|column| column.0 == name);
        let repeated = terms.iter().find(|column| column.0 == name);
        assert_eq!(own, repeated, "{name}");
    }
}

#[test]
fn what_rounding_leaves_of_a_position_shows_nowhere() {
    let orders = [
        TestOrder::market(10, 0.1),
        with_name(TestOrder::market(10, 0.2), 1),
        TestOrder::market(20, -0.3),
    ];
    let positions = &run(4, &orders)[1];
    let held = Some(0.1 + 0.2);
    let zero = Some(0.0);
    for name in ["position", "free"] {
        assert_eq!(values(positions, name), [zero, held, zero, zero], "{name}");
    }
    let average = values(positions, "average");
    assert_eq!(average, [None, Some(100.0), None, None]);
}
