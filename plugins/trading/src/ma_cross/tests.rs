use super::MaCross;
use crate::datasets::{f64_column, time_key};
use crate::order_rows::{NewOrder, OrderRows};
use crate::orders_schema;
use crate::test_support::{describe, line, times, values};
use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph,
    Input, Node, NodeError, NodeId, Rng, Schema, Timestamp,
};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::cmp::Ordering;

/// The orders an MA cross trading 2 at a time makes of `fast` and `slow`, as `(time, quantity)`.
fn orders_for(fast: &[(i64, Option<f64>)], slow: &[(i64, Option<f64>)]) -> Vec<(i64, f64)> {
    let orders = run(&line("fast", fast), &line("slow", slow));
    order_pairs(&orders)
}

/// The `(time, quantity)` pairs of an orders dataset.
fn order_pairs(orders: &Dataset) -> Vec<(i64, f64)> {
    let quantities = values(orders, "quantity");
    times(orders)
        .into_iter()
        .zip(quantities)
        .map(|(time, quantity)| (time, quantity.unwrap()))
        .collect()
}

/// Runs a fresh `MaCross` trading 2 at a time on `fast` and `slow` in one reset.
fn run(fast: &Dataset, slow: &Dataset) -> Dataset {
    let mut strategy = MaCross::new("fast", "slow", 2.0).unwrap();
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, true);
    let inputs = [
        Input {
            dataset: fast,
            changes: &[],
        },
        Input {
            dataset: slow,
            changes: &[],
        },
    ];
    let mut outputs = strategy.update(&mut context, &inputs).unwrap();
    match outputs.pop().and_then(|mut changes| changes.pop()) {
        Some(Change::Reset(orders)) => orders,
        other => panic!("a new MaCross resets, got {other:?}"),
    }
}

/// A line with a value at each of the times 1, 2, 3 and so on.
fn at_each_time(values: &[f64]) -> Vec<(i64, Option<f64>)> {
    (1..).zip(values.iter().map(|&value| Some(value))).collect()
}

/// An orders dataset of market orders with id 0 for `(time, quantity)` pairs.
fn market_orders(pairs: &[(i64, f64)]) -> Dataset {
    let mut rows = OrderRows::default();
    for &(time, quantity) in pairs {
        rows.place(NewOrder::market(Timestamp(time), quantity));
    }
    rows.dataset(&ColumnMeta::default()).unwrap()
}

/// The orders schema without its tag, which belongs to the port and not to a dataset.
fn untagged_orders() -> Schema {
    Schema {
        tags: Vec::new(),
        ..orders_schema()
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
    Fast,
    Slow,
    Both,
}

/// Two scripts feeding a `MaCross` trading 2 at a time, whose orders go to a probe.
struct MaCrossGraph {
    graph: Graph,
    fast: NodeId,
    slow: NodeId,
    strategy: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl MaCrossGraph {
    fn new(
        fast: impl IntoIterator<Item = Vec<Change>>,
        slow: impl IntoIterator<Item = Vec<Change>>,
    ) -> Self {
        let mut graph = Graph::new();
        let fast = graph.add_node(script(fast), describe("fast"));
        let slow = graph.add_node(script(slow), describe("slow"));
        let strategy = graph.add_node(
            Box::new(MaCross::new("fast", "slow", 2.0).unwrap()),
            describe("ma_cross"),
        );
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(fast.output(0), strategy.input(0)).unwrap();
        graph.connect(slow.output(0), strategy.input(1)).unwrap();
        graph.connect(strategy.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            fast,
            slow,
            strategy,
            seen,
        }
    }

    fn step(&mut self, wake: Wake) {
        if matches!(wake, Wake::Fast | Wake::Both) {
            self.graph.wake(self.fast);
        }
        if matches!(wake, Wake::Slow | Wake::Both) {
            self.graph.wake(self.slow);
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

/// Reference full recompute: the original stateless `MaCross` algorithm over the whole inputs.
fn reference_orders(fast: &Dataset, slow: &Dataset, quantity: f64) -> Dataset {
    let fast_times = time_key(fast, "fast average").unwrap();
    let fast_values = f64_column(fast, "fast", "fast average").unwrap();
    let slow_times = time_key(slow, "slow average").unwrap();
    let slow_values = f64_column(slow, "slow", "slow average").unwrap();
    let fast_at = |time: Timestamp| -> Option<f64> {
        let row = fast_times.partition_point(|&t| t < time);
        if fast_times.get(row) != Some(&time) {
            return None;
        }
        fast_values.get(row)
    };
    let mut orders = OrderRows::default();
    let mut was_above = None;
    let mut long = false;
    for (row, &time) in slow_times.iter().enumerate() {
        let (Some(slow_value), Some(fast_value)) = (slow_values.get(row), fast_at(time)) else {
            continue;
        };
        let above = match fast_value.partial_cmp(&slow_value) {
            Some(Ordering::Greater) => true,
            Some(Ordering::Less) => false,
            Some(Ordering::Equal) | None => continue,
        };
        let crossed_up = was_above == Some(false) && above;
        let crossed_down = was_above == Some(true) && !above;
        if crossed_up && !long {
            orders.place(NewOrder::market(time, quantity));
            long = true;
        } else if crossed_down && long {
            orders.place(NewOrder::market(time, -quantity));
            long = false;
        }
        was_above = Some(above);
    }
    orders.dataset(&ColumnMeta::default()).unwrap()
}

/// Checks that two orders datasets are equal and match to the bit on every float value.
fn assert_orders_bit_identical(actual: &Dataset, expected: &Dataset, context: &str) {
    assert_eq!(actual, expected, "{context}");
    let quantity_bits = |dataset: &Dataset| -> Vec<Option<u64>> {
        values(dataset, "quantity")
            .into_iter()
            .map(|value| value.map(f64::to_bits))
            .collect()
    };
    assert_eq!(
        quantity_bits(actual),
        quantity_bits(expected),
        "{context}: quantity bits"
    );
}

#[test]
fn the_quantity_must_be_positive_and_finite() {
    for (quantity, valid) in [
        (1.0, true),
        (0.5, true),
        (0.0, false),
        (-1.0, false),
        (f64::NAN, false),
        (f64::INFINITY, false),
        (f64::NEG_INFINITY, false),
    ] {
        assert_eq!(
            MaCross::new("fast", "slow", quantity).is_some(),
            valid,
            "quantity {quantity}"
        );
    }
}

#[test]
fn buys_on_a_crossing_above_and_sells_on_one_below() {
    let fast = at_each_time(&[1.0, 2.0, 4.0, 5.0, 3.0, 2.0, 6.0]);
    let slow = at_each_time(&[3.0, 3.0, 3.0, 3.0, 3.5, 3.5, 3.5]);
    assert_eq!(
        orders_for(&fast, &slow),
        [(3, 2.0), (5, -2.0), (7, 2.0)],
        "above at 3, below at 5, above again at 7"
    );
}

#[test]
fn waits_for_a_crossing_before_the_first_trade() {
    let fast = at_each_time(&[5.0, 6.0, 2.0, 4.0]);
    let slow = at_each_time(&[3.0, 3.0, 3.0, 3.0]);
    assert_eq!(
        orders_for(&fast, &slow),
        [(4, 2.0)],
        "above from the start, so the dip at 3 sells nothing and the rise at 4 buys"
    );
}

#[test]
fn averages_that_touch_and_part_again_have_not_crossed() {
    let fast = at_each_time(&[2.0, 4.0, 3.0, 4.0, 3.0, 2.0]);
    let slow = at_each_time(&[3.0, 3.0, 3.0, 3.0, 3.0, 3.0]);
    assert_eq!(
        orders_for(&fast, &slow),
        [(2, 2.0), (6, -2.0)],
        "buys at 2; the touches at 3 and 5 are skipped, so only the fall below at 6 sells"
    );
    let signed_zeros = orders_for(
        &at_each_time(&[-1.0, -0.0, 1.0, 0.0, -1.0]),
        &at_each_time(&[0.0, 0.0, 0.0, -0.0, 0.0]),
    );
    assert_eq!(
        signed_zeros,
        [(3, 2.0), (5, -2.0)],
        "-0.0 and +0.0 compare equal and are skipped"
    );
}

#[test]
fn compares_only_times_both_averages_have_values_at() {
    let fast = [
        (1, Some(9.0)),
        (2, Some(1.0)),
        (3, None),
        (4, Some(9.0)),
        (5, Some(9.0)),
    ];
    let slow = [(2, Some(5.0)), (3, Some(5.0)), (4, None), (5, Some(5.0))];
    assert_eq!(
        orders_for(&fast, &slow),
        [(5, 2.0)],
        "the slow average starts at 2, where the fast one is below. 3 has no fast value and 4 no \
         slow one, so the crossing shows at 5"
    );
}

#[test]
fn a_value_that_is_not_finite_is_skipped() {
    for (value, case) in [
        (f64::NAN, "NaN"),
        (f64::INFINITY, "positive infinity"),
        (f64::NEG_INFINITY, "negative infinity"),
    ] {
        let fast = [
            (1, Some(1.0)),
            (2, Some(9.0)),
            (3, Some(value)),
            (4, Some(9.0)),
        ];
        let slow = at_each_time(&[5.0, 5.0, 5.0, 5.0]);
        assert_eq!(
            orders_for(&fast, &slow),
            [(2, 2.0)],
            "a {case} fast average at 3 neither sells nor buys again at 4"
        );
        let slow_non_finite = [
            (1, Some(5.0)),
            (2, Some(5.0)),
            (3, Some(value)),
            (4, Some(5.0)),
        ];
        assert_eq!(
            orders_for(&at_each_time(&[1.0, 9.0, 1.0, 9.0]), &slow_non_finite),
            [(2, 2.0)],
            "a {case} slow average at 3 is skipped"
        );
    }
}

#[test]
fn a_time_the_fast_average_lacks_is_skipped() {
    let fast = [(1, Some(1.0)), (3, Some(9.0))];
    let slow = [(1, Some(5.0)), (2, Some(0.0)), (3, Some(5.0))];
    assert_eq!(
        orders_for(&fast, &slow),
        [(3, 2.0)],
        "time 2 has no fast value, so it isn't compared"
    );
}

#[test]
fn empty_and_single_bar_inputs_give_no_orders() {
    for (case, fast, slow) in [
        ("both empty", &[][..], &[][..]),
        ("fast empty", &[][..], &[(1, Some(3.0))][..]),
        ("slow empty", &[(1, Some(3.0))][..], &[][..]),
        ("single bar", &[(1, Some(5.0))][..], &[(1, Some(3.0))][..]),
    ] {
        let orders = run(&line("fast", fast), &line("slow", slow));
        assert_eq!(orders.row_count(), 0, "{case}");
        assert_eq!(orders.schema(), untagged_orders(), "{case}: schema");
    }
}

#[test]
fn each_input_needs_its_column_and_a_time_key() {
    let strategy = MaCross::new("fast", "slow", 1.0).unwrap();
    let [fast_input, slow_input] = strategy.inputs().try_into().unwrap();
    let fast = line("fast", &[(1, Some(1.0))]);
    let slow = line("slow", &[(1, Some(1.0))]);
    assert!(fast.schema().satisfies(&fast_input).is_ok(), "fast on 0");
    assert!(slow.schema().satisfies(&slow_input).is_ok(), "slow on 1");
    assert!(slow.schema().satisfies(&fast_input).is_err(), "slow on 0");
    assert!(fast.schema().satisfies(&slow_input).is_err(), "fast on 1");
    let untimed = Schema {
        columns: vec![ColumnSpec::new("fast", ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    };
    assert!(untimed.satisfies(&fast_input).is_err(), "no time key");
}

#[test]
fn it_needs_two_inputs_with_time_keys_and_their_columns() {
    let fast = line("fast", &[(1, Some(1.0))]);
    let slow = line("slow", &[(1, Some(1.0))]);
    let no_key = Dataset::new(
        vec![Column::new("fast", ColumnValues::F64(vec![1.0]))],
        None,
    )
    .unwrap();
    let cases: [(&str, Vec<&Dataset>, &str); 5] = [
        ("one input", vec![&fast], "an MA cross has 2 inputs, got 1"),
        (
            "fast without time key",
            vec![&no_key, &slow],
            "the fast average have no time key",
        ),
        (
            "slow without time key",
            vec![&fast, &no_key],
            "the slow average have no time key",
        ),
        (
            "fast without fast column",
            vec![&slow, &slow],
            "the fast average have no f64 column `fast`",
        ),
        (
            "slow without slow column",
            vec![&fast, &fast],
            "the slow average have no f64 column `slow`",
        ),
    ];
    for (case, datasets, expected) in cases {
        let inputs: Vec<Input<'_>> = datasets
            .into_iter()
            .map(|dataset| Input {
                dataset,
                changes: &[],
            })
            .collect();
        let mut rng = Rng::new(0);
        let mut context = Context::new(Timestamp(0), &mut rng, true);
        let mut strategy = MaCross::new("fast", "slow", 1.0).unwrap();
        let error = strategy.update(&mut context, &inputs).unwrap_err();
        assert_eq!(error.message, expected, "{case}");
    }
}

#[test]
fn no_crossings_give_an_empty_orders_dataset() {
    let orders = run(
        &line("fast", &at_each_time(&[1.0, 1.0])),
        &line("slow", &at_each_time(&[2.0, 2.0])),
    );
    assert_eq!(orders.row_count(), 0);
    assert_eq!(orders.schema(), untagged_orders(), "even with no rows");
}

#[test]
fn the_orders_are_of_the_orders_schema() {
    let fast = at_each_time(&[1.0, 4.0]);
    let slow = at_each_time(&[3.0, 3.0]);
    let orders = run(&line("fast", &fast), &line("slow", &slow));
    assert_eq!(orders.schema(), untagged_orders());
}

/// Initial fast rows: below at 1, above at 2 (buys), below at 3 (sells).
const INITIAL_FAST: [(i64, Option<f64>); 3] = [(1, Some(1.0)), (2, Some(5.0)), (3, Some(1.0))];

/// Initial slow rows, steady at 3.
const INITIAL_SLOW: [(i64, Option<f64>); 3] = [(1, Some(3.0)), (2, Some(3.0)), (3, Some(3.0))];

/// Runs one step after resetting to [`INITIAL_FAST`] and [`INITIAL_SLOW`], checks that the
/// resulting output matches [`reference_orders`] to the bit, and returns the changes sent in
/// the second step (empty if the probe didn't update).
fn sent_after_initial(fast_batch: Vec<Change>, slow_batch: Vec<Change>) -> Vec<Change> {
    let mut whole_fast = line("fast", &INITIAL_FAST);
    let mut whole_slow = line("slow", &INITIAL_SLOW);
    for change in &fast_batch {
        change.apply(&mut whole_fast).unwrap();
    }
    for change in &slow_batch {
        change.apply(&mut whole_slow).unwrap();
    }
    let mut graph = MaCrossGraph::new(
        [vec![Change::Reset(line("fast", &INITIAL_FAST))], fast_batch],
        [vec![Change::Reset(line("slow", &INITIAL_SLOW))], slow_batch],
    );
    graph.step(Wake::Both);
    assert_eq!(
        graph.sent_in_update(0),
        vec![Change::Reset(market_orders(&[(2, 2.0), (3, -2.0)]))],
        "initial reset"
    );
    graph.step(Wake::Both);
    assert_orders_bit_identical(
        graph.output().unwrap(),
        &reference_orders(&whole_fast, &whole_slow, 2.0),
        "matches full recompute",
    );
    graph.sent_in_update(1)
}

#[test]
fn appends_and_last_row_updates_send_incremental_changes() {
    let cases = [
        (
            "a non-crossing bar sends nothing",
            vec![Change::Append(line("fast", &[(4, Some(2.0))]))],
            vec![Change::Append(line("slow", &[(4, Some(3.0))]))],
            vec![],
        ),
        (
            "a crossing bar appends one order",
            vec![Change::Append(line("fast", &[(4, Some(5.0))]))],
            vec![Change::Append(line("slow", &[(4, Some(3.0))]))],
            vec![Change::Append(market_orders(&[(4, 2.0)]))],
        ),
        (
            "a forming bar that keeps the same order sends nothing",
            vec![Change::UpdateLast(line("fast", &[(3, Some(2.0))]))],
            vec![],
            vec![],
        ),
        (
            "a forming bar that cancels the last crossing revises it away",
            vec![Change::UpdateLast(line("fast", &[(3, Some(5.0))]))],
            vec![],
            vec![Change::Revise {
                rows: 1..2,
                with: market_orders(&[]),
            }],
        ),
        (
            "a forming bar moved later updates the last order in place",
            vec![Change::UpdateLast(line("fast", &[(4, Some(1.0))]))],
            vec![Change::UpdateLast(line("slow", &[(4, Some(3.0))]))],
            vec![Change::UpdateLast(market_orders(&[(4, -2.0)]))],
        ),
        (
            "a forming bar unchanged, then a new crossing bar, appends only the new order",
            vec![
                Change::UpdateLast(line("fast", &[(3, Some(2.0))])),
                Change::Append(line("fast", &[(4, Some(5.0))])),
            ],
            vec![Change::Append(line("slow", &[(4, Some(3.0))]))],
            vec![Change::Append(market_orders(&[(4, 2.0)]))],
        ),
    ];
    for (case, fast_batch, slow_batch, expected) in cases {
        assert_eq!(
            sent_after_initial(fast_batch, slow_batch),
            expected,
            "{case}"
        );
    }
}

#[test]
fn a_forming_bar_moved_later_and_a_new_crossing_split_update_and_append() {
    let sent = sent_after_initial(
        vec![
            Change::UpdateLast(line("fast", &[(4, Some(1.0))])),
            Change::Append(line("fast", &[(5, Some(5.0))])),
        ],
        vec![
            Change::UpdateLast(line("slow", &[(4, Some(3.0))])),
            Change::Append(line("slow", &[(5, Some(3.0))])),
        ],
    );
    assert_eq!(
        sent,
        vec![
            Change::UpdateLast(market_orders(&[(4, -2.0)])),
            Change::Append(market_orders(&[(5, 2.0)])),
        ],
        "moving the last order and appending a new crossing in one step"
    );
}

#[test]
fn a_reset_on_either_input_starts_over() {
    let cases = [
        (
            "a reset on fast",
            vec![Change::Reset(line(
                "fast",
                &[(1, Some(1.0)), (2, Some(5.0))],
            ))],
            vec![],
            vec![Change::Reset(market_orders(&[(2, 2.0)]))],
        ),
        (
            "a reset on slow",
            vec![],
            vec![Change::Reset(line(
                "slow",
                &[(1, Some(3.0)), (2, Some(3.0))],
            ))],
            vec![Change::Reset(market_orders(&[(2, 2.0)]))],
        ),
    ];
    for (case, fast_batch, slow_batch, expected) in cases {
        assert_eq!(
            sent_after_initial(fast_batch, slow_batch),
            expected,
            "{case}"
        );
    }
}

#[test]
fn deleting_or_moving_fast_rows_later_reaches_their_old_times() {
    let cases = [
        (
            "deleting a fast row removes the crossing at its old time",
            vec![Change::Revise {
                rows: 1..2,
                with: line("fast", &[]),
            }],
            vec![],
            vec![Change::Revise {
                rows: 0..2,
                with: market_orders(&[]),
            }],
        ),
        (
            "truncating fast removes the crossing at its old last time",
            vec![Change::Revise {
                rows: 2..3,
                with: line("fast", &[]),
            }],
            vec![],
            vec![Change::Revise {
                rows: 1..2,
                with: market_orders(&[]),
            }],
        ),
        (
            "moving fast's last row later drops the old time and adds the new one",
            vec![Change::UpdateLast(line("fast", &[(4, Some(1.0))]))],
            vec![Change::Append(line("slow", &[(4, Some(3.0))]))],
            vec![Change::UpdateLast(market_orders(&[(4, -2.0)]))],
        ),
        (
            "emptying fast removes every order",
            vec![Change::Revise {
                rows: 0..3,
                with: line("fast", &[]),
            }],
            vec![],
            vec![Change::Revise {
                rows: 0..2,
                with: market_orders(&[]),
            }],
        ),
    ];
    for (case, fast_batch, slow_batch, expected) in cases {
        assert_eq!(
            sent_after_initial(fast_batch, slow_batch),
            expected,
            "{case}"
        );
    }
}

#[test]
fn moving_or_appending_fast_rows_earlier_reaches_their_new_times() {
    // Moving fast's last row earlier reaches the new time, earlier than the old one.
    let mut graph = MaCrossGraph::new(
        [
            vec![Change::Reset(line(
                "fast",
                &[(1, Some(1.0)), (4, Some(5.0))],
            ))],
            vec![Change::UpdateLast(line("fast", &[(2, Some(5.0))]))],
        ],
        [vec![Change::Reset(line(
            "slow",
            &[(1, Some(3.0)), (2, Some(3.0)), (4, Some(3.0))],
        ))]],
    );
    graph.step(Wake::Both);
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(market_orders(&[(4, 2.0)]))],
        "initial buy at 4"
    );
    graph.step(Wake::Fast);
    assert_eq!(
        graph.last_sent(),
        vec![Change::UpdateLast(market_orders(&[(2, 2.0)]))],
        "moving fast row 1 from 4 to 2 moves the buy to 2"
    );

    // Appending to fast at a time slow already has triggers the crossing at that time.
    // Because slow's row 2 arrived in its reset, the graph holds the append back as a revise at
    // row 0 (ADR 0044), while `MaCross::update` itself emits an append.
    let mut graph = MaCrossGraph::new(
        [
            vec![Change::Reset(line("fast", &[(1, Some(1.0))]))],
            vec![Change::Append(line("fast", &[(2, Some(5.0))]))],
        ],
        [vec![Change::Reset(line(
            "slow",
            &[(1, Some(3.0)), (2, Some(3.0)), (3, Some(3.0))],
        ))]],
    );
    graph.step(Wake::Both);
    assert_eq!(graph.output().unwrap().row_count(), 0, "no match at 2 yet");
    graph.step(Wake::Fast);
    assert_eq!(
        graph.last_sent(),
        vec![Change::Revise {
            rows: 0..0,
            with: market_orders(&[(2, 2.0)]),
        }],
        "appended fast row matches existing slow row at 2"
    );
}

#[test]
fn prepending_to_slow_keeps_order_row_indices_accurate() {
    // Buy at time 20 (slow row 1). Prepending a bar at time 5 shifts it to slow row 2 without
    // changing the orders dataset. Updating slow row 2 must then revise that order away.
    let mut graph = MaCrossGraph::new(
        [vec![Change::Reset(line(
            "fast",
            &[(10, Some(1.0)), (20, Some(5.0))],
        ))]],
        [
            vec![Change::Reset(line(
                "slow",
                &[(10, Some(3.0)), (20, Some(3.0))],
            ))],
            vec![Change::Revise {
                rows: 0..0,
                with: line("slow", &[(5, Some(3.0))]),
            }],
            vec![Change::UpdateLast(line("slow", &[(20, Some(8.0))]))],
        ],
    );
    graph.step(Wake::Both);
    assert_eq!(order_pairs(graph.output().unwrap()), [(20, 2.0)]);
    graph.step(Wake::Slow);
    assert_eq!(graph.updates(), 1, "unchanged order sends nothing");
    graph.step(Wake::Slow);
    assert_eq!(
        graph.last_sent(),
        vec![Change::Revise {
            rows: 0..1,
            with: market_orders(&[]),
        }],
        "updating the shifted slow row removes the order"
    );
    assert_eq!(graph.output().unwrap().row_count(), 0);
}

/// Calls `MaCross::update` directly with `starting_over` and returns port 0's changes.
fn update_direct(
    strategy: &mut MaCross,
    starting_over: bool,
    fast: Input<'_>,
    slow: Input<'_>,
) -> Vec<Change> {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, starting_over);
    let [changes] = strategy
        .update(&mut context, &[fast, slow])
        .unwrap()
        .try_into()
        .unwrap();
    changes
}

fn input<'a>(dataset: &'a Dataset, changes: &'a [Change]) -> Input<'a> {
    Input { dataset, changes }
}

#[test]
fn revising_middle_rows_keeps_matching_prefix_and_appends_new_orders() {
    // Orders at times 2 (buy) and 3 (sell). Revising slow from row 2 keeps the sell at 3
    // (`first_order = 1, same = 1`) and appends only the new buy at 4.
    let mut strategy = MaCross::new("fast", "slow", 2.0).unwrap();
    let mut fast = line("fast", &INITIAL_FAST);
    let mut slow = line("slow", &INITIAL_SLOW);
    let initial = update_direct(&mut strategy, true, input(&fast, &[]), input(&slow, &[]));
    assert_eq!(
        initial,
        vec![Change::Reset(market_orders(&[(2, 2.0), (3, -2.0)]))],
        "initial orders"
    );
    let fast_change = Change::Append(line("fast", &[(4, Some(5.0))]));
    let slow_change = Change::Revise {
        rows: 2..3,
        with: line("slow", &[(3, Some(2.5)), (4, Some(3.0))]),
    };
    fast_change.apply(&mut fast).unwrap();
    slow_change.apply(&mut slow).unwrap();
    let sent = update_direct(
        &mut strategy,
        false,
        input(&fast, &[fast_change]),
        input(&slow, &[slow_change]),
    );
    assert_eq!(
        sent,
        vec![Change::Append(market_orders(&[(4, 2.0)]))],
        "the sell at 3 stayed identical, so only the new buy at 4 is appended"
    );
}

#[test]
fn duplicate_timestamps_use_first_fast_row_and_every_slow_row() {
    // Multiple slow rows at time 5 can place multiple orders at time 5. Calling `update`
    // directly inspects the raw changes `MaCross` emits before the graph's history filter.
    let mut strategy = MaCross::new("fast", "slow", 2.0).unwrap();
    let mut fast = line("fast", &[(1, Some(1.0)), (5, Some(5.0)), (5, Some(99.0))]);
    let mut slow = line("slow", &[(1, Some(3.0)), (5, Some(2.0)), (5, Some(8.0))]);
    let initial = update_direct(&mut strategy, true, input(&fast, &[]), input(&slow, &[]));
    assert_eq!(
        initial,
        vec![Change::Reset(market_orders(&[(5, 2.0), (5, -2.0)]))],
        "first fast value at 5 is 5.0: above 2.0 buys, below 8.0 sells"
    );
    let slow_append = Change::Append(line("slow", &[(5, Some(2.0))]));
    slow_append.apply(&mut slow).unwrap();
    let sent = update_direct(
        &mut strategy,
        false,
        input(&fast, &[]),
        input(&slow, &[slow_append]),
    );
    assert_eq!(
        sent,
        vec![Change::Append(market_orders(&[(5, 2.0)]))],
        "another order at the repeated last timestamp appends cleanly"
    );
    // Deleting the first fast row at time 5 exposes the second (99.0), which is above every
    // slow row at time 5, so only the first buy at 5 remains.
    let fast_delete = Change::Revise {
        rows: 1..2,
        with: line("fast", &[]),
    };
    fast_delete.apply(&mut fast).unwrap();
    let sent = update_direct(
        &mut strategy,
        false,
        input(&fast, &[fast_delete]),
        input(&slow, &[]),
    );
    assert_eq!(
        sent,
        vec![Change::Revise {
            rows: 1..3,
            with: market_orders(&[]),
        }],
        "fast row 0 at 5 deleted: 99.0 stays above every slow row at 5"
    );
}

#[test]
fn repeated_last_order_timestamp_splits_replaced_and_new_rows() {
    // Two orders at time 5 (SentEnd key = 5, count = 2). Revising slow from row 1 produces
    // Buy@4, Sell@5, Buy@5, Sell@5: the third order at time 5 is new beyond the 2 already sent
    // at time 5, so `MaCross` sends it as an Append after the Revise.
    let mut strategy = MaCross::new("fast", "slow", 2.0).unwrap();
    let fast = line("fast", &[(1, Some(1.0)), (4, Some(5.0)), (5, Some(5.0))]);
    let mut slow = line("slow", &[(1, Some(3.0)), (5, Some(2.0)), (5, Some(8.0))]);
    let initial = update_direct(&mut strategy, true, input(&fast, &[]), input(&slow, &[]));
    assert_eq!(
        initial,
        vec![Change::Reset(market_orders(&[(5, 2.0), (5, -2.0)]))],
        "initial two orders at time 5"
    );
    let slow_revise = Change::Revise {
        rows: 1..3,
        with: line(
            "slow",
            &[
                (4, Some(2.0)),
                (5, Some(8.0)),
                (5, Some(2.0)),
                (5, Some(8.0)),
            ],
        ),
    };
    slow_revise.apply(&mut slow).unwrap();
    let sent = update_direct(
        &mut strategy,
        false,
        input(&fast, &[]),
        input(&slow, &[slow_revise]),
    );
    assert_eq!(
        sent,
        vec![
            Change::Revise {
                rows: 0..2,
                with: market_orders(&[(4, 2.0), (5, -2.0), (5, 2.0)]),
            },
            Change::Append(market_orders(&[(5, -2.0)])),
        ],
        "the third order at time 5 goes out as an append of its own"
    );
}

#[test]
fn the_output_does_not_depend_on_which_input_updates_first() {
    let fast = [
        vec![Change::Reset(line(
            "fast",
            &[(1, Some(1.0)), (2, Some(5.0))],
        ))],
        vec![Change::Append(line(
            "fast",
            &[(3, Some(1.0)), (4, Some(5.0))],
        ))],
        vec![Change::Revise {
            rows: 1..2,
            with: line("fast", &[(2, Some(1.0))]),
        }],
    ];
    let slow = [
        vec![Change::Reset(line(
            "slow",
            &[(1, Some(3.0)), (2, Some(3.0))],
        ))],
        vec![Change::Append(line(
            "slow",
            &[(3, Some(3.0)), (4, Some(3.0))],
        ))],
        vec![Change::UpdateLast(line("slow", &[(4, Some(2.0))]))],
    ];
    let orders: [(&str, &[Wake]); 3] = [
        ("together", &[Wake::Both, Wake::Both, Wake::Both]),
        (
            "fast first",
            &[Wake::Both, Wake::Fast, Wake::Slow, Wake::Fast, Wake::Slow],
        ),
        (
            "slow first",
            &[Wake::Both, Wake::Slow, Wake::Slow, Wake::Fast, Wake::Fast],
        ),
    ];
    let expected = market_orders(&[(4, 2.0)]);
    for (case, steps) in orders {
        let mut graph = MaCrossGraph::new(fast.clone(), slow.clone());
        for &wake in steps {
            graph.step(wake);
        }
        assert_orders_bit_identical(graph.output().unwrap(), &expected, case);
    }
}

#[test]
fn it_resets_when_it_starts_over() {
    let mut graph = MaCrossGraph::new(
        [vec![Change::Reset(line("fast", &INITIAL_FAST))]],
        [vec![Change::Reset(line("slow", &INITIAL_SLOW))]],
    );
    graph.step(Wake::Both);
    graph.graph.disconnect(graph.strategy.input(0));
    graph
        .graph
        .connect(graph.fast.output(0), graph.strategy.input(0))
        .unwrap();
    graph.step(Wake::Both);
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(market_orders(&[(2, 2.0), (3, -2.0)]))],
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

/// A random average value: finite integers from a small set (so crossings and ties happen
/// often), plus `-0.0`, missing rows, `NaN` and infinities.
fn random_value(rng: &mut Rng) -> Option<f64> {
    match below(rng, 20) {
        0..=2 => None,
        3 => Some(f64::NAN),
        4 => Some(f64::INFINITY),
        5 => Some(f64::NEG_INFINITY),
        6 => Some(-0.0),
        7 => Some(0.0),
        n => Some(f64::from(i32::try_from(n - 10).unwrap())),
    }
}

/// Builds a line dataset named `column` at `timestamps` with random values.
fn random_line(rng: &mut Rng, column: &str, timestamps: &[i64]) -> Dataset {
    let rows: Vec<(i64, Option<f64>)> = timestamps
        .iter()
        .map(|&time| (time, random_value(rng)))
        .collect();
    line(column, &rows)
}

/// A random change fitting `dataset` (named `column`): appends, last-row updates (at the same,
/// earlier or later time), revises (edits, inserts, prepends, truncations, empties) and resets.
fn random_change(rng: &mut Rng, column: &str, dataset: &Dataset) -> Change {
    let keys = times(dataset);
    let last = keys.last().copied().unwrap_or(0);
    match below(rng, 12) {
        0 => {
            let count = below(rng, 10);
            let picked = random_times(rng, count, 0, 10);
            Change::Reset(random_line(rng, column, &picked))
        }
        1..=5 => {
            let count = below(rng, 4);
            let picked = random_times(rng, count, last, last + 2);
            Change::Append(random_line(rng, column, &picked))
        }
        6..=8 if !keys.is_empty() => {
            let before_last = keys.iter().rev().nth(1).copied().unwrap_or(last - 2);
            let picked = random_times(rng, 1, before_last, last + 2);
            Change::UpdateLast(random_line(rng, column, &picked))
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
                with: random_line(rng, column, &picked),
            }
        }
    }
}

/// Applies one to three random changes to `dataset` and returns them.
fn random_batch(rng: &mut Rng, column: &str, dataset: &mut Dataset) -> Vec<Change> {
    let mut batch = Vec::new();
    for _ in 0..=below(rng, 3) {
        let change = random_change(rng, column, dataset);
        change.apply(dataset).unwrap();
        batch.push(change);
    }
    batch
}

#[test]
fn streaming_random_changes_match_full_recompute_to_the_bit() {
    let mut appends = 0usize;
    let mut updates = 0usize;
    let mut revises = 0usize;
    let mut resets = 0usize;
    for seed in 0..50 {
        let mut rng = Rng::new(seed);
        let mut strategy = MaCross::new("fast", "slow", 1.5).unwrap();
        let mut fast = line("fast", &[]);
        let mut slow = line("slow", &[]);
        let mut output: Option<Dataset> = None;
        for step in 0..120 {
            let which = below(&mut rng, 3);
            let fast_changes = if step == 0 || which != 1 {
                random_batch(&mut rng, "fast", &mut fast)
            } else {
                Vec::new()
            };
            let slow_changes = if step == 0 || which != 2 {
                random_batch(&mut rng, "slow", &mut slow)
            } else {
                Vec::new()
            };
            let mut context_rng = Rng::new(0);
            let mut context = Context::new(Timestamp(0), &mut context_rng, step == 0);
            let inputs = [
                Input {
                    dataset: &fast,
                    changes: &fast_changes,
                },
                Input {
                    dataset: &slow,
                    changes: &slow_changes,
                },
            ];
            let sent = strategy.update(&mut context, &inputs).unwrap();
            for change in sent.into_iter().flatten() {
                match &change {
                    Change::Append(_) => appends += 1,
                    Change::UpdateLast(_) => updates += 1,
                    Change::Revise { .. } => revises += 1,
                    Change::Reset(_) => resets += 1,
                }
                match (&mut output, change) {
                    (_, Change::Reset(dataset)) => output = Some(dataset),
                    (Some(current), change) => change.apply(current).unwrap(),
                    (None, change) => {
                        panic!("seed {seed}, step {step}: {change:?} before a reset")
                    }
                }
            }
            let expected = reference_orders(&fast, &slow, 1.5);
            let context_label = alloc::format!("seed {seed}, step {step}");
            assert_orders_bit_identical(output.as_ref().unwrap(), &expected, &context_label);
        }
    }
    assert!(appends > 100, "expected many appends, got {appends}");
    assert!(updates > 0, "expected last-row updates, got {updates}");
    assert!(revises > 100, "expected many revises, got {revises}");
    assert!(resets > 50, "expected many resets, got {resets}");
}

/// Advances `fast` and `slow` by one scripted step (live append, forming-bar update, or random
/// revise/reset), returning the two batches to feed into a graph.
fn next_graph_step(
    rng: &mut Rng,
    step: usize,
    fast: &mut Dataset,
    slow: &mut Dataset,
    next_time: &mut i64,
) -> (Vec<Change>, Vec<Change>) {
    if step == 0 {
        let init_times: Vec<i64> = (1..=5).collect();
        *next_time = 6;
        let fb = vec![Change::Reset(random_line(rng, "fast", &init_times))];
        let sb = vec![Change::Reset(random_line(rng, "slow", &init_times))];
        apply_batch(fast, &fb);
        apply_batch(slow, &sb);
        return (fb, sb);
    }
    if below(rng, 5) >= 3 {
        let fb = random_batch(rng, "fast", fast);
        let sb = random_batch(rng, "slow", slow);
        let latest = times(fast)
            .last()
            .copied()
            .max(times(slow).last().copied())
            .unwrap_or(0);
        *next_time = latest + 1;
        return (fb, sb);
    }
    if below(rng, 2) == 0 {
        let time = *next_time;
        *next_time += 1;
        let fb = vec![Change::Append(random_line(rng, "fast", &[time]))];
        let sb = vec![Change::Append(random_line(rng, "slow", &[time]))];
        apply_batch(fast, &fb);
        apply_batch(slow, &sb);
        return (fb, sb);
    }
    let last = times(slow).last().copied().unwrap_or(1);
    let fb = if fast.row_count() > 0 && times(fast).last() == Some(&last) {
        vec![Change::UpdateLast(random_line(rng, "fast", &[last]))]
    } else {
        Vec::new()
    };
    let sb = if slow.row_count() > 0 {
        vec![Change::UpdateLast(random_line(rng, "slow", &[last]))]
    } else {
        Vec::new()
    };
    apply_batch(fast, &fb);
    apply_batch(slow, &sb);
    (fb, sb)
}

fn apply_batch(dataset: &mut Dataset, batch: &[Change]) {
    for change in batch {
        change.apply(dataset).unwrap();
    }
}

#[test]
fn streaming_through_a_graph_matches_full_recompute_to_the_bit() {
    let mut incremental = 0usize;
    for seed in 0..25 {
        let mut rng = Rng::new(seed + 1000);
        let mut fast = line("fast", &[]);
        let mut slow = line("slow", &[]);
        let mut fast_batches = Vec::new();
        let mut slow_batches = Vec::new();
        let mut snapshots = Vec::new();
        let mut next_time = 1_i64;
        for step in 0..80 {
            let (fb, sb) = next_graph_step(&mut rng, step, &mut fast, &mut slow, &mut next_time);
            fast_batches.push(fb);
            slow_batches.push(sb);
            snapshots.push((fast.clone(), slow.clone()));
        }
        let mut graph = MaCrossGraph::new(fast_batches, slow_batches);
        for (step, (fast_snap, slow_snap)) in snapshots.iter().enumerate() {
            graph.step(Wake::Both);
            let expected = reference_orders(fast_snap, slow_snap, 2.0);
            let label = alloc::format!("graph seed {seed}, step {step}");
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
        incremental > 100,
        "expected many incremental changes in graph runs, got {incremental}"
    );
}
