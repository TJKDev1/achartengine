//! Runs the table of stops and targets on the backtest's account, as it is and upside down.

use super::BacktestBroker;
use super::account::Account;
use super::book::{BySource, End, Fill, News, Source, Trade};
use super::in_bar::BarPrices;
use super::order_input::Orders;
use super::test_rows::{bar, closed, filled, limit, quiet, rests, run, stop, with_id};
use crate::UNTIL_CANCELLED;
use crate::exit_cases::{
    Bar, CASES, Case, Lives, Market, Name, Order, Part, Resting, Row, Scope, Step, Then, Why,
};
use crate::test_support::{
    Bar as TestBar, TestOrder, bars_with_range, bools, full_orders_dataset, integers,
    no_hand_orders, run_node, times_with_gaps, values,
};
use achart_core::Timestamp;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};

/// The rows of step `n` have this time, and its bar one that is 5 later.
fn time_of(step: i64) -> i64 {
    step * 10
}

/// A case as it is, or with every buy a sale and every price as far on the other side of 100.
#[derive(Clone, Copy, Debug)]
enum Way {
    Up,
    Down,
}

impl Way {
    fn size(self, size: f64) -> f64 {
        match self {
            Self::Up => size,
            Self::Down if size == 0.0 => 0.0,
            Self::Down => -size,
        }
    }

    fn price(self, price: f64) -> f64 {
        match self {
            Self::Up => price,
            Self::Down => 200.0 - price,
        }
    }

    fn row(self, step: i64, row: Row) -> TestOrder {
        let time = time_of(step);
        let order = |id, order: Order| TestOrder {
            id: Some(id),
            limit: order.limit.map(|price| self.price(price)),
            stop: order.stop.map(|price| self.price(price)),
            until: match order.lives {
                Lives::Unsaid => None,
                Lives::Until(step) => Some(time_of(step) + 5),
                Lives::UntilCancelled => Some(UNTIL_CANCELLED.0),
            },
            closes: Some(order.closes),
            stop_loss: order.stop_loss.map(|price| self.price(price)),
            take_profit: order.take_profit.map(|price| self.price(price)),
            ..TestOrder::market(time, self.size(order.size))
        };
        match row {
            Row::Place(id, placed) => order(id, placed),
            Row::Replace(old, placed) => TestOrder {
                replaces: Some(time_of(old.step)),
                ..order(old.id, placed)
            },
            Row::Cancel(name) => TestOrder::cancel(time, time_of(name.step), name.id),
        }
    }

    fn bar(self, step: i64, bar: Bar) -> TestBar {
        let (high, low) = match self {
            Self::Up => (bar.high, bar.low),
            Self::Down => (self.price(bar.low), self.price(bar.high)),
        };
        TestBar {
            time: time_of(step) + 5,
            open: Some(self.price(bar.open)),
            high: Some(high),
            low: Some(low),
            close: Some(self.price(bar.close)),
        }
    }

    fn part(self, part: Part) -> Part {
        Part {
            name: part.name,
            size: self.size(part.size),
            price: self.price(part.price),
        }
    }

    fn resting(self, order: Resting) -> Resting {
        Resting {
            size: self.size(order.size),
            limit: order.limit.map(|price| self.price(price)),
            stop: order.stop.map(|price| self.price(price)),
            ..order
        }
    }
}

fn why(end: End) -> Why {
    match end {
        End::Refused => Why::Refused,
        End::Cancelled => Why::Cancelled,
        End::Replaced => Why::Replaced,
        End::Expired => Why::Expired,
        End::PartnerFilled => Why::PartnerFilled,
        End::NothingLeft => Why::NothingLeft,
    }
}

fn step_of(time: Timestamp) -> i64 {
    time.0 / 10
}

fn name_in(fill: &Fill) -> Name {
    Name {
        step: step_of(fill.body.name.time),
        id: fill.body.name.id,
    }
}

/// Runs one step on `account`, and returns the rows it told.
fn run_step(
    account: &mut Account,
    orders: &BySource<Orders<'_>>,
    (index, step): (i64, &Step),
    way: Way,
) -> Vec<Fill> {
    let mut news = News::default();
    let time = Timestamp(time_of(index) + 5);
    account.take_in_orders_before(time, orders, &mut news);
    match step.then {
        Then::Bar(bar) => {
            let bar = way.bar(index, bar);
            let prices = BarPrices {
                open: bar.open,
                high: bar.high,
                low: bar.low,
            };
            account.trade_bar(time, prices, &mut news);
            account.book.see_price(bar.close.unwrap());
        }
        Then::Fills(parts) => {
            for part in parts.iter().map(|&part| way.part(part)) {
                let mut seqs = Vec::new();
                account.book.put_in_trading_order(|_| true, &mut seqs);
                let named = |&seq: &usize| {
                    let name = account.book.order(seq).unwrap().name;
                    (step_of(name.time), name.id) == (part.name.step, part.name.id)
                };
                let seq = seqs.into_iter().find(named).unwrap();
                let trade = Trade {
                    quantity: part.size,
                    price: part.price,
                };
                account.book.fill(seq, trade, time, &mut news);
            }
        }
    }
    assert!(news.hand.is_empty());
    news.strategy
}

fn check_step(account: &Account, told: &[Fill], step: &Step, way: Way, label: &str) {
    let fills: Vec<Part> = told
        .iter()
        .filter_map(|fill| {
            Some(Part {
                name: name_in(fill),
                size: fill.body.quantity,
                price: fill.body.price?,
            })
        })
        .collect();
    let expected: Vec<Part> = step.fills.iter().map(|&part| way.part(part)).collect();
    assert_eq!(fills, expected, "{label}: fills");
    let ended: Vec<(Name, Why)> = told
        .iter()
        .filter_map(|fill| Some((name_in(fill), why(fill.body.end?))))
        .collect();
    assert_eq!(ended, step.ended, "{label}: ended");
    let open = account.book.open_orders().into_iter();
    let resting: Vec<Resting> = open
        .map(|order| Resting {
            name: Name {
                step: step_of(order.name.time),
                id: order.name.id,
            },
            size: order.quantity,
            limit: order.limit,
            stop: order.stop,
            of: order.of.map(step_of),
        })
        .collect();
    let expected: Vec<Resting> = step
        .resting
        .iter()
        .map(|&order| way.resting(order))
        .collect();
    assert_eq!(resting, expected, "{label}: resting");
    assert_eq!(
        Some(account.book.position()),
        Some(way.size(step.position)),
        "{label}: position"
    );
}

/// Every row of `case`, as the orders dataset has them.
fn rows_of(case: &Case, way: Way) -> Vec<TestOrder> {
    let steps = (0..).zip(case.steps);
    steps
        .flat_map(|(index, step)| step.rows.iter().map(move |&row| way.row(index, row)))
        .collect()
}

fn run_case(case: &Case, way: Way) {
    let dataset = full_orders_dataset(&rows_of(case, way));
    let hand = no_hand_orders();
    let orders = BySource {
        strategy: Orders::read(&dataset, Source::Strategy).unwrap(),
        hand: Orders::read(&hand, Source::Hand).unwrap(),
    };
    let mut account = Account::default();
    for (index, step) in (0..).zip(case.steps) {
        let label: String = format!("{}, {way:?}, step {index}", case.name);
        let told = run_step(&mut account, &orders, (index, step), way);
        check_step(&account, &told, step, way, &label);
    }
}

fn all() -> impl Iterator<Item = &'static Case> {
    CASES.iter().copied().flatten()
}

#[test]
fn every_case_comes_out_as_the_table_says() {
    for case in all() {
        run_case(case, Way::Up);
        run_case(case, Way::Down);
    }
}

#[test]
fn the_broker_gives_what_the_table_says_of_whole_bars() {
    let mut ran = 0;
    for case in all().filter(|case| case.scope != Scope::Parts) {
        let bars = (0..)
            .zip(case.steps)
            .filter_map(|(index, step)| match step.then {
                Then::Bar(bar) => Some(Way::Up.bar(index, bar)),
                Then::Fills(_) => None,
            });
        let bars: Vec<TestBar> = bars.collect();
        assert_eq!(bars.len(), case.steps.len(), "{}: whole bars", case.name);
        let inputs = [
            &bars_with_range(&bars),
            &full_orders_dataset(&rows_of(case, Way::Up)),
            &no_hand_orders(),
        ];
        let outputs = run_node(&mut BacktestBroker::new(), &inputs);
        let prices = values(&outputs[0], "price").into_iter().flatten();
        let expected = case.steps.iter().flat_map(|step| step.fills);
        assert_eq!(
            prices.collect::<Vec<_>>(),
            expected.map(|fill| fill.price).collect::<Vec<_>>(),
            "{}",
            case.name
        );
        let positions = case.steps.iter().map(|step| Some(step.position));
        assert_eq!(
            values(&outputs[1], "position"),
            positions.collect::<Vec<_>>(),
            "{}",
            case.name
        );
        let last = case.steps.last().unwrap();
        assert_eq!(outputs[3].row_count(), last.resting.len(), "{}", case.name);
        ran += 1;
    }
    assert!(ran > 20, "{ran}");
}

#[test]
fn the_tables_numbers_are_whole_steps_and_its_names_differ() {
    let mut names = Vec::new();
    for case in all() {
        assert!(!names.contains(&case.name), "{}: once", case.name);
        names.push(case.name);
        let Market {
            price_step,
            size_step,
        } = case.market;
        let whole = |value: f64, step: f64| {
            let steps = value / step;
            assert!(
                (steps - steps.round()).abs() < 1e-12,
                "{}: {value}",
                case.name
            );
        };
        for step in case.steps {
            for part in step.fills {
                whole(part.price, price_step);
                whole(part.size, size_step);
            }
            for order in step.resting {
                whole(order.size, size_step);
                let prices = vec![order.limit, order.stop];
                prices
                    .into_iter()
                    .flatten()
                    .for_each(|price| whole(price, price_step));
            }
            if let Then::Bar(bar) = step.then {
                for price in [bar.open, bar.high, bar.low, bar.close] {
                    whole(price, price_step);
                }
                assert!(bar.low <= bar.open.min(bar.close), "{}", case.name);
                assert!(bar.high >= bar.open.max(bar.close), "{}", case.name);
            }
        }
    }
}

/// 1 bought at 10 with a stop at 95 and a target at 105, as an order placed by hand or a
/// strategy's.
fn bought_with_exits() -> TestOrder {
    TestOrder {
        stop_loss: Some(95.0),
        take_profit: Some(105.0),
        ..TestOrder::market(10, 1.0)
    }
}

const STOP: i64 = 1 << 32;
const TARGET: i64 = 2 << 32;

#[test]
fn a_target_doesnt_fill_in_a_bar_that_reached_a_stop_that_couldnt() {
    let stop_limit = TestOrder {
        id: Some(STOP),
        stop: Some(95.0),
        limit: Some(96.0),
        until: Some(UNTIL_CANCELLED.0),
        closes: Some(true),
        replaces: Some(10),
        ..TestOrder::market(20, -1.0)
    };
    let bars = [
        quiet(10),
        quiet(20),
        bar(30, 94.0, 106.0),
        bar(40, 99.0, 106.0),
    ];
    let orders = [bought_with_exits(), stop_limit];
    let answers = run(&bars[..3], &orders, &[]);
    assert_eq!(
        answers.open,
        [(10, TARGET, true, -1.0), (20, STOP, true, -1.0)],
        "which came first can't be told, so neither fills"
    );
    // From the next bar the stop is a limit order, and the target counts again.
    let answers = run(&bars, &orders, &[]);
    assert_eq!(answers.position, Some(0.0));
    assert_eq!(answers.open, []);
}

#[test]
fn the_exits_of_an_order_by_hand_are_answered_with_it() {
    let bars = [quiet(10), quiet(20), quiet(30), bar(40, 94.0, 101.0)];
    let answers = run(&bars, &[], &[bought_with_exits()]);
    assert_eq!(answers.fills, []);
    let of = |id, row| with_id(row, id);
    assert_eq!(
        answers.hand_fills,
        [
            filled(20, 10, 1.0, 100.0),
            of(STOP, rests(30, 10, -1.0)),
            of(TARGET, rests(30, 10, -1.0)),
            of(STOP, filled(40, 10, -1.0, 95.0)),
            of(TARGET, closed(40, 10)),
        ]
    );
}

#[test]
fn a_strategys_stop_can_be_cancelled_by_hand_and_not_moved() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    let cancel = TestOrder {
        strategy: Some(true),
        ..TestOrder::cancel(20, 10, STOP)
    };
    let answers = run(&bars, &[bought_with_exits()], &[cancel]);
    assert_eq!(answers.open, [(10, TARGET, true, -1.0)]);
    let moves = TestOrder {
        id: Some(STOP),
        replaces: Some(10),
        closes: Some(true),
        ..stop(20, -1.0, 97.0)
    };
    let answers = run(&bars, &[bought_with_exits()], &[moves]);
    assert_eq!(answers.hand_fills, [with_id(closed(30, 20), STOP)]);
    assert_eq!(answers.open.len(), 2, "both stay");
}

#[test]
fn a_stop_that_the_user_makes_an_ordinary_order_still_shares_with_its_target() {
    let bars = [quiet(10), quiet(20), quiet(30), bar(40, 99.0, 103.5)];
    let not_a_stop = TestOrder {
        id: Some(STOP),
        replaces: Some(10),
        closes: Some(true),
        ..limit(20, -1.0, 103.0)
    };
    let answers = run(&bars, &[bought_with_exits(), not_a_stop], &[]);
    assert_eq!(answers.position, Some(0.0));
    assert_eq!(answers.fills.last(), Some(&with_id(closed(40, 10), TARGET)));
}

#[test]
fn a_users_stop_isnt_cut_by_a_strategys_sale() {
    // The strategy holds 1 with exits of its own, and the user 1 with theirs.
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let sale = TestOrder::market(30, -1.0);
    let answers = run(&bars, &[bought_with_exits(), sale], &[bought_with_exits()]);
    assert_eq!(answers.position, Some(1.0));
    assert_eq!(
        answers.open,
        [(10, STOP, false, -1.0), (10, TARGET, false, -1.0)],
        "the strategy's own exits are gone"
    );
}

#[test]
fn the_open_orders_show_exits_and_what_they_came_with() {
    let resting = TestOrder {
        id: Some(1),
        limit: Some(90.0),
        until: Some(UNTIL_CANCELLED.0),
        ..bought_with_exits()
    };
    let own_stop = TestOrder {
        closes: Some(true),
        ..stop(20, -1.0, 94.0)
    };
    let inputs = [
        &bars_with_range(&[quiet(10), quiet(20), quiet(30)]),
        &full_orders_dataset(&[
            TestOrder::market(10, 1.0),
            TestOrder {
                id: Some(2),
                ..bought_with_exits()
            },
            resting,
            own_stop,
        ]),
        &no_hand_orders(),
    ];
    let open = run_node(&mut BacktestBroker::new(), &inputs).pop().unwrap();
    let ids = [1, 2 + STOP, 2 + TARGET, 0];
    assert_eq!(integers(&open, "id"), ids);
    let of_the_entry = |price: f64| [Some(price), None, None, None];
    assert_eq!(values(&open, "stop_loss"), of_the_entry(95.0));
    assert_eq!(values(&open, "take_profit"), of_the_entry(105.0));
    assert_eq!(values(&open, "stop"), [None, Some(95.0), None, Some(94.0)]);
    assert_eq!(
        values(&open, "limit"),
        [Some(90.0), None, Some(105.0), None]
    );
    assert_eq!(
        times_with_gaps(&open, "of"),
        [None, Some(10), Some(10), Some(20)]
    );
    let held = Some(false);
    assert_eq!(bools(&open, "kept"), [None, held, held, held]);
    assert_eq!(
        bools(&open, "closes"),
        [Some(false), Some(true), Some(true), Some(true)]
    );
}

#[test]
fn an_order_that_doesnt_only_close_cant_replace_a_stop() {
    let bars = [quiet(10), quiet(20), quiet(30), bar(40, 94.0, 101.0)];
    let forgets_to_close = TestOrder {
        id: Some(STOP),
        replaces: Some(10),
        take_profit: Some(90.0),
        ..limit(20, -1.0, 103.0)
    };
    let answers = run(&bars, &[bought_with_exits(), forgets_to_close], &[]);
    assert_eq!(answers.position, Some(0.0), "the stop is still there");
}
