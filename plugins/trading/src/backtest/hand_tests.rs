//! Orders placed by hand, the columns of ADR 0105 and the open orders.

use super::BacktestBroker;
use super::test_rows::{bar, closed, filled, limit, quiet, rests, run, stop};
use crate::test_support::{
    Bar, TestOrder, bars_with_range, bools, describe, full_orders_dataset, hand_orders_dataset,
    no_hand_orders, older_orders_schema, orders_dataset, run_node, times_with_gaps, values,
};
use crate::{
    HAND_ORDERS_TAG, ORDERS_TAG, fills_schema, hand_orders_schema, open_orders_schema,
    orders_schema, positions_schema,
};
use achart_core::{Change, Dataset, Graph, Node, SchemaMismatch, Timestamp};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

#[test]
fn an_order_by_hand_fills_as_a_strategys_does_and_is_answered_apart() {
    let bars = [quiet(10), quiet(20), bar(30, 94.0, 101.0)];
    let order = [limit(10, 1.0, 95.0)];
    let by_strategy = run(&bars, &order, &[]);
    let by_hand = run(&bars, &[], &order);
    assert_eq!(
        by_strategy.fills,
        [rests(20, 10, 1.0), filled(30, 10, 1.0, 95.0)]
    );
    assert_eq!(by_strategy.hand_fills, []);
    assert_eq!(by_hand.hand_fills, by_strategy.fills);
    assert_eq!(by_hand.fills, []);
    assert_eq!([by_hand.position, by_strategy.position], [Some(1.0); 2]);

    let both = run(&bars, &[TestOrder::market(10, 2.0)], &order);
    assert_eq!(both.fills, [filled(20, 10, 2.0, 100.0)]);
    assert_eq!(
        both.hand_fills, by_hand.hand_fills,
        "each on its own output"
    );
    assert_eq!(both.position, Some(3.0), "one account");
}

#[test]
fn a_cancel_by_hand_names_an_order_by_hand_unless_it_says_the_strategys() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    let order = [limit(10, 1.0, 95.0)];
    for (strategy, fills, hand_fills) in [
        (None, vec![], vec![closed(30, 10)]),
        (Some(false), vec![], vec![closed(30, 10)]),
        (Some(true), vec![closed(30, 10)], vec![]),
    ] {
        let cancel = TestOrder {
            strategy,
            ..TestOrder::cancel(20, 10, 0)
        };
        let answers = run(&bars, &order, &[order[0], cancel]);
        assert_eq!(answers.fills[1..], fills, "{strategy:?}");
        assert_eq!(answers.hand_fills[1..], hand_fills, "{strategy:?}");
        let left = strategy != Some(true);
        assert_eq!(answers.open, [(10, 0, left, 1.0)], "{strategy:?}");
    }

    let by_strategy = run(&bars, &[TestOrder::cancel(20, 10, 0)], &order);
    assert_eq!(by_strategy.hand_fills, [rests(20, 10, 1.0)]);
    assert_eq!(by_strategy.open.len(), 1, "a strategy cancels only its own");
}

#[test]
fn a_cancel_by_hand_reaches_an_order_placed_at_its_own_time() {
    let cancel = TestOrder {
        strategy: Some(true),
        ..TestOrder::cancel(10, 10, 0)
    };
    let answers = run(
        &[quiet(10), quiet(20)],
        &[TestOrder::market(10, 1.0)],
        &[cancel],
    );
    assert_eq!(answers.fills, [closed(20, 10)]);
    assert_eq!(answers.position, Some(0.0));
}

#[test]
fn rows_of_both_inputs_are_taken_in_by_time() {
    // The strategy's cancel at 12 comes before the user's order at 15, and its order at 18 after
    // it.
    let bars = [quiet(10), quiet(20)];
    let orders = [
        limit(10, 1.0, 95.0),
        TestOrder::cancel(12, 10, 0),
        TestOrder {
            closes: Some(true),
            ..TestOrder::market(18, -1.0)
        },
    ];
    let answers = run(&bars, &orders, &[TestOrder::market(15, 1.0)]);
    assert_eq!(answers.fills, [closed(20, 10), closed(20, 18)]);
    assert_eq!(answers.hand_fills, [filled(20, 15, 1.0, 100.0)]);
}

#[test]
fn a_replacement_takes_the_place_of_a_resting_order() {
    let bars = [quiet(10), quiet(20), quiet(30), bar(40, 91.0, 101.0)];
    let moved = TestOrder {
        replaces: Some(10),
        ..limit(20, 3.0, 92.0)
    };
    let orders = [limit(10, 1.0, 95.0), moved];
    let expected = [
        rests(20, 10, 1.0),
        closed(30, 10),
        rests(30, 20, 3.0),
        filled(40, 20, 3.0, 92.0),
    ];
    let by_strategy = run(&bars, &orders, &[]);
    assert_eq!(by_strategy.fills, expected);
    assert_eq!(by_strategy.position, Some(3.0), "the old one never fills");
    assert_eq!(run(&bars, &[], &orders).hand_fills, expected);
}

#[test]
fn a_replacement_is_refused_unless_it_can_take_the_place() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    let order = limit(10, 1.0, 95.0);
    let row = |change: fn(&mut TestOrder)| {
        let mut row = moving_the_first();
        change(&mut row);
        row
    };
    let other_id = TestOrder {
        id: Some(1),
        ..order
    };
    let filled = TestOrder::market(10, 1.0);
    for (case, old, row) in [
        ("no such time", order, row(|row| row.replaces = Some(11))),
        ("no such id", other_id, row(|_| ())),
        ("it filled", filled, row(|_| ())),
        ("other side", order, row(|row| row.quantity = Some(-2.0))),
        ("no number", order, row(|row| row.limit = Some(f64::NAN))),
    ] {
        let answers = run(&bars, &[old, row], &[]);
        assert_eq!(answers.fills.last(), Some(&closed(30, 20)), "{case}");
        let left = usize::from(old.quantity == order.quantity && old.limit.is_some());
        assert_eq!(
            answers.open.len(),
            left,
            "{case}: the old one stays as it was"
        );
    }
}

/// A row at 20 that puts 2 at 92 in the place of the order placed at 10.
fn moving_the_first() -> TestOrder {
    TestOrder {
        replaces: Some(10),
        ..limit(20, 2.0, 92.0)
    }
}

#[test]
fn a_strategys_order_cant_be_moved_by_hand() {
    // The strategy would place its own again.
    let bars = [quiet(10), quiet(20), quiet(30)];
    let order = limit(10, 1.0, 95.0);
    let replacement = moving_the_first();
    let by_hand = TestOrder {
        strategy: Some(true),
        ..replacement
    };
    let answers = run(&bars, &[order], &[by_hand]);
    assert_eq!(answers.hand_fills, [closed(30, 20)]);
    assert_eq!(answers.open, [(10, 0, true, 1.0)]);
    let unmarked = run(&bars, &[order], &[replacement]);
    assert_eq!(
        unmarked.hand_fills,
        [closed(30, 20)],
        "nor by leaving that out"
    );
    assert_eq!(unmarked.open, answers.open);
}

#[test]
fn a_row_with_a_name_that_is_taken_is_skipped() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    let first = limit(10, 1.0, 95.0);
    let other = limit(20, 1.0, 94.0);
    // It would be named like the order placed at 20.
    let replacement = TestOrder {
        replaces: Some(10),
        ..limit(20, 5.0, 93.0)
    };
    let answers = run(&bars, &[first, other, replacement], &[]);
    assert_eq!(answers.open, [(10, 0, true, 1.0), (20, 0, true, 1.0)]);
    assert_eq!(answers.fills, [rests(20, 10, 1.0), rests(30, 20, 1.0)]);
    let answers = run(&bars, &[first], &[other]);
    assert_eq!(answers.open.len(), 2, "the inputs have names of their own");
    let same = run(&bars, &[first], &[first]);
    assert_eq!(same.open, [(10, 0, true, 1.0), (10, 0, false, 1.0)]);
}

/// Rows at 20 of a closing kind, or with prices that are no numbers, which the broker refuses.
fn orders_with_exits_they_cant_have() -> [(&'static str, TestOrder); 6] {
    let row = |order: TestOrder, stop_loss, take_profit| TestOrder {
        stop_loss,
        take_profit,
        ..order
    };
    let closing = |order| TestOrder {
        closes: Some(true),
        ..order
    };
    let (nan, bought) = (Some(f64::NAN), TestOrder::market(20, 1.0));
    let sale = closing(TestOrder::market(20, -1.0));
    let protecting = closing(stop(20, -1.0, 90.0));
    [
        ("a stop loss that is no number", row(bought, nan, None)),
        ("a target that is no number", row(bought, None, nan)),
        ("a sale's stop loss", row(sale, Some(80.0), None)),
        ("a stop's stop loss", row(protecting, Some(80.0), None)),
        ("a sale's target", row(sale, None, Some(120.0))),
        (
            "a target already reached",
            row(protecting, None, Some(100.0)),
        ),
    ]
}

#[test]
fn an_exit_that_the_order_cant_have_refuses_it() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    let bought = TestOrder {
        id: Some(9),
        ..TestOrder::market(10, 1.0)
    };
    for (case, order) in orders_with_exits_they_cant_have() {
        let answers = run(&bars, &[bought, order], &[]);
        assert_eq!(answers.fills.last(), Some(&closed(30, 20)), "{case}");
        assert_eq!(answers.position, Some(1.0), "{case}");
        assert_eq!(answers.open, [], "{case}");
    }
}

#[test]
fn the_open_orders_are_those_that_can_still_fill_sorted_by_name() {
    let id = |id, order| TestOrder {
        id: Some(id),
        ..order
    };
    let strategys = [
        id(1, limit(10, 1.0, 95.0)),
        id(0, limit(10, 2.0, 90.0)),
        id(0, stop(20, 3.0, 120.0)),
    ];
    let by_hand = [
        id(1, limit(10, 4.0, 90.0)),
        limit(12, 5.0, 90.0),
        limit(30, 6.0, 90.0),
    ];
    let mut bars = vec![quiet(10), quiet(20), quiet(30)];
    let before = run(&bars, &strategys, &by_hand).open;
    let all = [
        (10, 0, true, 2.0),
        (10, 1, true, 1.0),
        (10, 1, false, 4.0),
        (12, 0, false, 5.0),
        (20, 0, true, 3.0),
    ];
    assert_eq!(
        before, all,
        "the one placed at 30 isn't with the broker yet"
    );
    bars.push(bar(40, 94.0, 101.0));
    let after = run(&bars, &strategys, &by_hand).open;
    let left = [all[0], all[2], all[3], all[4], (30, 0, false, 6.0)];
    assert_eq!(after, left, "the one that filled is gone");
}

#[test]
fn an_open_order_has_its_own_prices_and_times() {
    let stop_limit = TestOrder {
        limit: Some(121.0),
        until: Some(50),
        ..stop(10, 1.0, 120.0)
    };
    // A market order waits for a bar with an open.
    let no_open = Bar {
        open: None,
        ..quiet(20)
    };
    let waiting = TestOrder {
        id: Some(1),
        ..TestOrder::market(10, 1.0)
    };
    let inputs = [
        &bars_with_range(&[quiet(10), no_open]),
        &orders_dataset(&[stop_limit, waiting]),
        &no_hand_orders(),
    ];
    let open = run_node(&mut BacktestBroker::new(), &inputs).pop().unwrap();
    assert_eq!(open.schema(), open_orders_schema());
    assert_eq!(values(&open, "limit"), [Some(121.0), None]);
    assert_eq!(values(&open, "stop"), [Some(120.0), None]);
    assert_eq!(times_with_gaps(&open, "until"), [Some(50), None]);
    assert_eq!(bools(&open, "closes"), [Some(false), Some(false)]);
    for name in ["stop_loss", "take_profit"] {
        assert_eq!(values(&open, name), [None, None], "{name}");
    }
    assert_eq!(times_with_gaps(&open, "of"), [None, None]);
    assert_eq!(bools(&open, "kept"), [None, None]);
}

#[test]
fn each_output_has_the_schema_its_port_declares() {
    let broker = BacktestBroker::new();
    let schemas = [
        fills_schema(),
        positions_schema(),
        fills_schema(),
        open_orders_schema(),
    ];
    assert_eq!(broker.outputs(), schemas);
    let inputs = [
        &bars_with_range(&[quiet(10), quiet(20)]),
        &full_orders_dataset(&[TestOrder::market(10, 1.0)]),
        &hand_orders_dataset(&[limit(10, 1.0, 90.0)]),
    ];
    let outputs = run_node(&mut BacktestBroker::new(), &inputs);
    let made: Vec<_> = outputs.iter().map(Dataset::schema).collect();
    for (made, declared) in made.iter().zip(&schemas) {
        assert_eq!(made.columns, declared.columns);
    }
}

#[test]
fn only_the_hosts_own_node_can_feed_the_orders_by_hand() {
    let inputs = BacktestBroker::new().inputs();
    let hand = &inputs[2];
    assert_eq!(hand_orders_schema().satisfies(hand), Ok(()));
    let mut strategys = hand_orders_schema();
    strategys.tags = vec![ORDERS_TAG.into()];
    let missing = SchemaMismatch::MissingTag {
        tag: HAND_ORDERS_TAG.into(),
    };
    assert_eq!(strategys.satisfies(hand), Err(missing));
    let missing = SchemaMismatch::MissingTag {
        tag: ORDERS_TAG.into(),
    };
    assert_eq!(hand_orders_schema().satisfies(&inputs[1]), Err(missing));
    assert_eq!(orders_schema().satisfies(&inputs[1]), Ok(()));
    assert_eq!(older_orders_schema().satisfies(&inputs[1]), Ok(()));
}

#[test]
fn a_column_that_holds_something_else_is_an_error() {
    let mut columns = orders_dataset(&[TestOrder::market(10, 1.0)])
        .columns()
        .to_vec();
    let mut closes = columns[2].clone();
    closes.name = "closes".into();
    columns.push(closes);
    let orders = Dataset::new(columns, Some("time")).unwrap();
    let error = super::Orders::read(&orders, super::Source::Strategy).err();
    assert_eq!(
        error.unwrap().message,
        "the orders have no bool column `closes`"
    );
}

/// A source that sends `dataset` once.
#[derive(Debug)]
struct Once(Dataset, Vec<achart_core::Schema>);

impl Node for Once {
    fn inputs(&self) -> Vec<achart_core::Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<achart_core::Schema> {
        self.1.clone()
    }

    fn update(
        &mut self,
        _: &mut achart_core::Context<'_>,
        _: &[achart_core::Input<'_>],
    ) -> Result<Vec<Vec<Change>>, achart_core::NodeError> {
        Ok(vec![vec![Change::Reset(self.0.clone())]])
    }
}

#[test]
fn the_broker_runs_without_a_strategy_and_without_orders_by_hand() {
    let broker = BacktestBroker::new();
    let optional = [0, 1, 2].map(|port| broker.input_is_optional(port));
    assert_eq!(optional, [false, true, true], "it can't trade without bars");
    let bars = bars_with_range(&[quiet(10), quiet(20)]);
    let order = [TestOrder::market(10, 1.0)];
    for (with_strategy, with_hand, position) in [
        (false, false, 0.0),
        (true, false, 1.0),
        (false, true, 1.0),
        (true, true, 2.0),
    ] {
        let mut graph = Graph::new();
        let broker = graph.add_node(Box::new(BacktestBroker::new()), describe("broker"));
        let mut connect = |dataset: Dataset, schema, port| {
            let source = graph.add_node(Box::new(Once(dataset, vec![schema])), describe("source"));
            graph.connect(source.output(0), broker.input(port)).unwrap();
        };
        connect(bars.clone(), bars.schema(), 0);
        if with_strategy {
            connect(orders_dataset(&order), older_orders_schema(), 1);
        }
        if with_hand {
            connect(hand_orders_dataset(&order), hand_orders_schema(), 2);
        }
        graph.step(Timestamp(0)).unwrap();
        let positions = values(graph.output(broker.output(1)).unwrap(), "position");
        assert_eq!(positions, [Some(0.0), Some(position)]);
    }
}
