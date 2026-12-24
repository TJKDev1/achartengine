//! Incremental update, differential and feedback-loop tests for [`BacktestBroker`].

use super::book::{
    BySource, Instruction, OrderName, Reason, Roots, Source, Told, Trade, WorkingOrder,
};
use super::in_bar::Outcome;
use super::order_input::Orders;
use super::{
    BacktestBroker, Bars, Changes, Fill, FirstChanged, Inputs, PositionRow, fills_dataset,
    positions_dataset,
};
use crate::test_support::{
    Bar, TestOrder, bars_from, bars_with_range, bools, describe, full_orders_dataset,
    hand_orders_dataset, no_hand_orders, older_orders_schema, orders_dataset, orders_from,
    run_node, times,
};
use crate::{LimitDip, LimitDipSettings, UNTIL_CANCELLED, fills_schema, positions_schema};
use achart_core::{
    Change, Column, ColumnMeta, ColumnValues, Context, Dataset, Graph, Input, Licence, LicenceRule,
    Node, NodeError, NodeId, Precision, Recompute, Recomputed, Rng, Schema, Timestamp, Unit,
};
use alloc::boxed::Box;
use alloc::collections::{BTreeSet, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

const LIMIT_DIP_SETTINGS: LimitDipSettings = LimitDipSettings {
    dip: 0.05,
    target: 0.1,
    stop_loss: 0.05,
    patience: 2,
    quantity: 1.0,
};

/// Stateless reference account for [`StatelessBacktestBroker`].
#[derive(Default)]
struct ReferenceAccount {
    next_row: usize,
    names_seen: BTreeSet<OrderName>,
    working: Vec<WorkingOrder>,
    position: f64,
    average: Option<f64>,
    cash: f64,
    fills: Vec<Fill>,
    positions: Vec<PositionRow>,
}

impl ReferenceAccount {
    fn take_in(&mut self, time: Timestamp, orders: &Orders<'_>) {
        let unread = orders.times.get(self.next_row..).unwrap_or_default();
        let due = unread.iter().take_while(|&&t| t < time).count();
        let end = self.next_row + due;
        for row in self.next_row..end {
            match orders.instruction(row) {
                Some(Instruction::Place(request)) if self.names_seen.insert(request.name) => {
                    let order = WorkingOrder::new(request, Roots::none(self.names_seen.len()));
                    self.working.push(order);
                }
                Some(Instruction::Cancel(name)) => {
                    if let Some(index) = self.working.iter().position(|o| o.name == name) {
                        let order = self.working.remove(index).asked();
                        self.fills.push(Fill::ended(time, order, Reason::Cancelled));
                    }
                }
                Some(Instruction::Refuse { order, .. }) if self.names_seen.insert(order.name) => {
                    self.fills.push(Fill::ended(time, order, Reason::Invalid));
                }
                Some(Instruction::Replace { .. }) => panic!("it knows no replacements"),
                Some(Instruction::Place(_) | Instruction::Refuse { .. }) | None => {}
            }
        }
        self.next_row = end;
    }

    /// What each unit held costs once `quantity` has filled at `price`.
    fn average_after(&self, quantity: f64, price: f64) -> Option<f64> {
        let (before, after) = (self.position, self.position + quantity);
        if after.abs() <= 1e-9 {
            None
        } else if before * after <= 0.0 {
            Some(price)
        } else if after.abs() < before.abs() {
            self.average
        } else {
            let average = self.average.unwrap();
            Some(average + (price - average) * (quantity / after))
        }
    }

    fn trade(&mut self, time: Timestamp, bars: &Bars<'_>, row: usize) {
        let bar = bars.prices(row);
        let mut resting = Vec::with_capacity(self.working.len());
        for mut order in core::mem::take(&mut self.working) {
            match order.trade(time, bar) {
                Outcome::Filled(price) => {
                    self.average = self.average_after(order.quantity, price);
                    self.position += order.quantity;
                    self.cash -= order.quantity * price;
                    self.fills.push(Fill::filled(
                        time,
                        &order,
                        Trade {
                            quantity: order.quantity,
                            price,
                        },
                        0.0,
                    ));
                }
                Outcome::Ended => {
                    self.fills
                        .push(Fill::ended(time, order.asked(), Reason::Expired));
                }
                Outcome::Rests { stop_reached } => {
                    order.stop_reached = stop_reached;
                    if !order.is_answered() {
                        self.fills.push(Fill::resting(time, &order));
                        order.told = Told::All;
                    }
                    resting.push(order);
                }
            }
        }
        self.working = resting;
        let pnl = bars
            .close
            .get(row)
            .map(|close| self.cash + self.position * close);
        self.positions.push(PositionRow {
            position: self.position,
            pnl,
            average: self.average,
            // Its orders claim nothing.
            free: self.position,
        });
    }
}

fn inputs_of<'a>(
    bars: &'a Dataset,
    orders: &'a Dataset,
    hand: &'a Dataset,
) -> Result<Inputs<'a>, NodeError> {
    Ok(Inputs {
        bars: Bars::read(bars)?,
        orders: BySource {
            strategy: Orders::read(orders, Source::Strategy)?,
            hand: Orders::read(hand, Source::Hand)?,
        },
    })
}

/// Reference full recompute: the original stateless `BacktestBroker` algorithm over whole inputs.
#[derive(Clone, Copy, Debug, Default)]
struct StatelessBacktestBroker;

impl StatelessBacktestBroker {
    fn run(bars_ds: &Dataset, orders_ds: &Dataset) -> Result<(Dataset, Dataset), NodeError> {
        let hand = no_hand_orders();
        let inputs = inputs_of(bars_ds, orders_ds, &hand)?;
        let mut account = ReferenceAccount::default();
        for (row, &time) in inputs.bars.times.iter().enumerate() {
            account.take_in(time, &inputs.orders.strategy);
            account.trade(time, &inputs.bars, row);
        }
        Ok((
            fills_dataset(&account.fills, Source::Strategy, &inputs)?,
            positions_dataset(inputs.bars.times, &account.positions, &inputs)?,
        ))
    }
}

impl Recompute for StatelessBacktestBroker {
    fn inputs(&self) -> Vec<Schema> {
        BacktestBroker::new().inputs()[..2].to_vec()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![fills_schema(), positions_schema()]
    }

    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let [bars, orders] = inputs else {
            return Err(NodeError {
                message: format!("expected 2 inputs, got {}", inputs.len()),
            });
        };
        let (fills, positions) = Self::run(bars, orders)?;
        Ok(vec![fills, positions])
    }
}

/// Checks that two datasets have equal schemas, metadata, validities and raw float bits.
fn assert_dataset_bit_identical(actual: &Dataset, expected: &Dataset, label: &str) {
    assert_eq!(actual.schema(), expected.schema(), "{label}: schema");
    assert_eq!(
        actual.row_count(),
        expected.row_count(),
        "{label}: row count"
    );
    assert_eq!(
        actual.columns().len(),
        expected.columns().len(),
        "{label}: column count"
    );
    for (left, right) in actual.columns().iter().zip(expected.columns()) {
        assert_eq!(left.name, right.name, "{label}: column name");
        assert_eq!(
            left.meta, right.meta,
            "{label}: column `{}` meta",
            left.name
        );
        for row in 0..actual.row_count() {
            assert_eq!(
                left.is_valid(row),
                right.is_valid(row),
                "{label}: column `{}` row {row} validity",
                left.name
            );
            if left.is_valid(row) {
                assert_column_value_bit_identical(left, right, row, label);
            }
        }
    }
}

fn assert_column_value_bit_identical(left: &Column, right: &Column, row: usize, label: &str) {
    match (&left.values, &right.values) {
        (ColumnValues::F64(a), ColumnValues::F64(b)) => assert_eq!(
            a[row].to_bits(),
            b[row].to_bits(),
            "{label}: column `{}` row {row} bits ({} vs {})",
            left.name,
            a[row],
            b[row]
        ),
        (ColumnValues::Timestamp(a), ColumnValues::Timestamp(b)) => {
            assert_eq!(a[row], b[row], "{label}: column `{}` row {row}", left.name);
        }
        (ColumnValues::I64(a), ColumnValues::I64(b)) => {
            assert_eq!(a[row], b[row], "{label}: column `{}` row {row}", left.name);
        }
        (ColumnValues::Bool(a), ColumnValues::Bool(b)) => {
            assert_eq!(a[row], b[row], "{label}: column `{}` row {row}", left.name);
        }
        (left_values, right_values) => {
            assert_eq!(left_values, right_values, "{label}: column `{}`", left.name);
        }
    }
}

/// Whether a direct `update` call starts over or continues incrementally.
#[derive(Clone, Copy)]
enum UpdateMode {
    StartOver,
    Incremental,
}

fn input<'a>(dataset: &'a Dataset, changes: &'a [Change]) -> Input<'a> {
    Input { dataset, changes }
}

fn update_direct(
    broker: &mut BacktestBroker,
    bars: Input<'_>,
    orders: Input<'_>,
    mode: UpdateMode,
) -> (Vec<Change>, Vec<Change>) {
    let mut rng = Rng::new(0);
    let starting_over = matches!(mode, UpdateMode::StartOver);
    let mut context = Context::new(Timestamp(0), &mut rng, starting_over);
    let hand = no_hand_orders();
    let [fills, positions, hand_fills, _] = broker
        .update(&mut context, &[bars, orders, input(&hand, &[])])
        .unwrap()
        .try_into()
        .unwrap();
    let empty = Change::Reset(Dataset::empty(&fills_schema()).unwrap());
    assert!(
        hand_fills.iter().all(|change| *change == empty),
        "nobody placed an order by hand: {hand_fills:?}"
    );
    (fills, positions)
}

fn reset_direct(
    broker: &mut BacktestBroker,
    bars: Input<'_>,
    orders: Input<'_>,
) -> (Vec<Change>, Vec<Change>) {
    update_direct(broker, bars, orders, UpdateMode::StartOver)
}

fn step_direct(
    broker: &mut BacktestBroker,
    bars: Input<'_>,
    orders: Input<'_>,
) -> (Vec<Change>, Vec<Change>) {
    update_direct(broker, bars, orders, UpdateMode::Incremental)
}

fn has_reset(changes: &[Change]) -> bool {
    changes
        .iter()
        .any(|change| matches!(change, Change::Reset(_)))
}

fn bar(time: i64, open: f64, high: f64, low: f64, close: f64) -> Bar {
    Bar {
        time,
        open: Some(open),
        high: Some(high),
        low: Some(low),
        close: Some(close),
    }
}

fn quiet(time: i64) -> Bar {
    bar(time, 100.0, 101.0, 99.0, 100.0)
}

fn with_meta(dataset: &Dataset, names: &[&str], meta: &ColumnMeta) -> Dataset {
    let columns: Vec<Column> = dataset
        .columns()
        .iter()
        .map(|column| {
            if names.contains(&column.name.as_str()) {
                column.clone().with_meta(meta.clone())
            } else {
                column.clone()
            }
        })
        .collect();
    Dataset::new(columns, Some("time")).unwrap()
}

fn apply_batch(dataset: &mut Dataset, batch: &[Change]) {
    for change in batch {
        change.apply(dataset).unwrap();
    }
}

fn apply_to_option(current: &mut Option<Dataset>, changes: &[Change], label: &str) {
    for change in changes {
        match (&mut *current, change) {
            (_, Change::Reset(dataset)) => *current = Some(dataset.clone()),
            (Some(dataset), change) => change.apply(dataset).unwrap(),
            (None, change) => panic!("{label}: {change:?} before a reset"),
        }
    }
}

/// Applies `changes` on `bars` and `orders` and asserts both outputs stay bit-identical to
/// [`StatelessBacktestBroker`].
struct DirectRunner {
    broker: BacktestBroker,
    bars: Dataset,
    orders: Dataset,
    fills: Option<Dataset>,
    positions: Option<Dataset>,
}

impl DirectRunner {
    fn new(bars: Dataset, orders: Dataset) -> Self {
        let mut broker = BacktestBroker::new();
        let (fill_changes, pos_changes) =
            reset_direct(&mut broker, input(&bars, &[]), input(&orders, &[]));
        let mut fills = None;
        let mut positions = None;
        apply_to_option(&mut fills, &fill_changes, "init fills");
        apply_to_option(&mut positions, &pos_changes, "init positions");
        let (ref_fills, ref_positions) = StatelessBacktestBroker::run(&bars, &orders).unwrap();
        assert_dataset_bit_identical(fills.as_ref().unwrap(), &ref_fills, "init fills");
        assert_dataset_bit_identical(
            positions.as_ref().unwrap(),
            &ref_positions,
            "init positions",
        );
        Self {
            broker,
            bars,
            orders,
            fills,
            positions,
        }
    }

    fn step(
        &mut self,
        bar_changes: &[Change],
        order_changes: &[Change],
        label: &str,
    ) -> (Vec<Change>, Vec<Change>) {
        apply_batch(&mut self.bars, bar_changes);
        apply_batch(&mut self.orders, order_changes);
        let (fill_changes, pos_changes) = step_direct(
            &mut self.broker,
            input(&self.bars, bar_changes),
            input(&self.orders, order_changes),
        );
        apply_to_option(&mut self.fills, &fill_changes, label);
        apply_to_option(&mut self.positions, &pos_changes, label);
        let (ref_fills, ref_positions) =
            StatelessBacktestBroker::run(&self.bars, &self.orders).unwrap();
        assert_dataset_bit_identical(
            self.fills.as_ref().unwrap(),
            &ref_fills,
            &format!("{label} fills"),
        );
        assert_dataset_bit_identical(
            self.positions.as_ref().unwrap(),
            &ref_positions,
            &format!("{label} positions"),
        );
        (fill_changes, pos_changes)
    }
}

/// A source that sends its next scripted batch on each update.
#[derive(Debug)]
struct Script {
    schema: Schema,
    batches: VecDeque<Vec<Change>>,
}

fn script(schema: Schema, batches: impl IntoIterator<Item = Vec<Change>>) -> Box<dyn Node> {
    Box::new(Script {
        schema,
        batches: batches.into_iter().collect(),
    })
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

/// Records every change batch delivered to an input.
#[derive(Debug)]
struct Probe {
    schema: Schema,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl Probe {
    fn new(schema: Schema) -> (Self, Rc<RefCell<Vec<Vec<Change>>>>) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        (
            Self {
                schema,
                seen: Rc::clone(&seen),
            },
            seen,
        )
    }
}

impl Node for Probe {
    fn inputs(&self) -> Vec<Schema> {
        vec![self.schema.clone()]
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        for input in inputs {
            self.seen.borrow_mut().push(input.changes.to_vec());
        }
        Ok(Vec::new())
    }
}

fn bars_schema() -> Schema {
    BacktestBroker::new().inputs().remove(0)
}

/// Which inputs to wake on a step of [`BrokerGraph`].
#[derive(Clone, Copy)]
enum Wake {
    Bars,
    Orders,
    Both,
}

/// Two script sources feeding a broker node and two probes (fills and positions).
struct BrokerGraph {
    graph: Graph,
    bars: NodeId,
    orders: NodeId,
    broker: NodeId,
    fills_seen: Rc<RefCell<Vec<Vec<Change>>>>,
    positions_seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl BrokerGraph {
    fn new(
        bar_batches: impl IntoIterator<Item = Vec<Change>>,
        order_batches: impl IntoIterator<Item = Vec<Change>>,
        broker_node: Box<dyn Node>,
    ) -> Self {
        let mut graph = Graph::new();
        let bars = graph.add_node(script(bars_schema(), bar_batches), describe("bars"));
        let orders = graph.add_node(
            script(older_orders_schema(), order_batches),
            describe("orders"),
        );
        let broker = graph.add_node(broker_node, describe("broker"));
        let (fills_probe, fills_seen) = Probe::new(fills_schema());
        let (pos_probe, positions_seen) = Probe::new(positions_schema());
        let fills_probe = graph.add_node(Box::new(fills_probe), describe("fills_probe"));
        let pos_probe = graph.add_node(Box::new(pos_probe), describe("pos_probe"));
        graph.connect(bars.output(0), broker.input(0)).unwrap();
        graph.connect(orders.output(0), broker.input(1)).unwrap();
        graph
            .connect(broker.output(0), fills_probe.input(0))
            .unwrap();
        graph.connect(broker.output(1), pos_probe.input(0)).unwrap();
        Self {
            graph,
            bars,
            orders,
            broker,
            fills_seen,
            positions_seen,
        }
    }

    fn step(&mut self, wake: Wake) {
        match wake {
            Wake::Bars => {
                self.graph.wake(self.bars);
            }
            Wake::Orders => {
                self.graph.wake(self.orders);
            }
            Wake::Both => {
                self.graph.wake(self.bars);
                self.graph.wake(self.orders);
            }
        }
        self.graph.step(Timestamp(0)).unwrap();
    }

    fn fills(&self) -> &Dataset {
        self.graph.output(self.broker.output(0)).unwrap()
    }

    fn positions(&self) -> &Dataset {
        self.graph.output(self.broker.output(1)).unwrap()
    }
}

fn changes_of<'a>(bars: &'a [Change], orders: &'a [Change]) -> Changes<'a> {
    Changes {
        bars,
        orders: BySource {
            strategy: orders,
            hand: &[],
        },
    }
}

/// Replays from bar `bar`, with the strategy's orders changed from row `order` on.
fn first_at(bar: usize, order: usize) -> FirstChanged {
    FirstChanged {
        bar,
        orders: BySource {
            strategy: order,
            hand: 0,
        },
    }
}

#[test]
fn first_changed_maps_order_changes_to_the_first_strictly_later_bar() {
    let b = bars_with_range(&[quiet(10), quiet(20), quiet(20), quiet(30)]);
    let mut o = orders_dataset(&[TestOrder::market(15, 1.0)]);
    let mut broker = BacktestBroker::new();
    reset_direct(&mut broker, input(&b, &[]), input(&o, &[]));
    let hand = no_hand_orders();
    let revise = |rows, with| Change::Revise {
        rows,
        with: orders_dataset(with),
    };
    let steps = [
        (
            "order at bar time 20 reaches row 3 (30), skipping both bars at 20",
            Change::Append(orders_dataset(&[TestOrder::market(20, 1.0)])),
            first_at(3, 1),
        ),
        (
            "order at latest bar time 30 replays no bars",
            Change::Append(orders_dataset(&[TestOrder::market(30, 1.0)])),
            first_at(4, 2),
        ),
        (
            "order after all bars replays no bars",
            Change::Append(orders_dataset(&[TestOrder::market(40, 1.0)])),
            first_at(4, 3),
        ),
        (
            "moving order 0 earlier from 15 to 5 reaches bar 0 (10)",
            revise(0..1, &[TestOrder::market(5, 1.0)]),
            first_at(0, 0),
        ),
        (
            "moving order 0 later from 5 to 12 still reaches old time 5 (bar 0)",
            revise(0..1, &[TestOrder::market(12, 1.0)]),
            first_at(0, 0),
        ),
        (
            "deleting order 1 at 20 reaches bar 3 (30)",
            revise(1..2, &[]),
            first_at(3, 1),
        ),
        (
            "orders reset with unchanged metadata replays from order 0 without resetting",
            Change::Reset(orders_dataset(&[TestOrder::market(12, 1.0)])),
            first_at(1, 0),
        ),
    ];
    for (case, change, expected) in steps {
        change.apply(&mut o).unwrap();
        let changes = changes_of(&[], core::slice::from_ref(&change));
        let got = broker.first_changed(changes, &inputs_of(&b, &o, &hand).unwrap());
        assert_eq!(got, Some(expected), "{case}");
        step_direct(&mut broker, input(&b, &[]), input(&o, &[change]));
    }
}

#[test]
fn empty_orders_reset_replays_no_bars_and_bars_reset_returns_none() {
    let b = bars_with_range(&[quiet(10), quiet(20), quiet(30)]);
    let o = orders_dataset(&[]);
    let mut broker = BacktestBroker::new();
    reset_direct(&mut broker, input(&b, &[]), input(&o, &[]));
    let hand = no_hand_orders();
    let inputs = inputs_of(&b, &o, &hand).unwrap();
    let reset_empty = Change::Reset(orders_dataset(&[]));
    assert_eq!(
        broker.first_changed(changes_of(&[], &[reset_empty]), &inputs),
        Some(first_at(3, 0)),
        "empty-to-empty orders reset replays 0 bars"
    );
    let reset_bars = Change::Reset(b.clone());
    assert_eq!(
        broker.first_changed(changes_of(&[reset_bars], &[]), &inputs),
        None,
        "a bars reset triggers a full reset"
    );
}

#[test]
fn appends_and_forming_bar_updates_emit_minimal_changes() {
    let mut runner = DirectRunner::new(
        bars_with_range(&[quiet(10), quiet(20)]),
        orders_dataset(&[TestOrder {
            limit: Some(95.0),
            until: Some(UNTIL_CANCELLED.0),
            ..TestOrder::market(10, 1.0)
        }]),
    );
    // Forming bar update that leaves fill and close identical emits nothing on either output.
    let (fills, positions) = runner.step(
        &[Change::UpdateLast(bars_with_range(&[bar(
            20, 100.0, 102.0, 98.0, 100.0,
        )]))],
        &[],
        "forming bar unchanged fill and close",
    );
    assert!(fills.is_empty(), "fills unchanged: {fills:?}");
    assert!(positions.is_empty(), "positions unchanged: {positions:?}");

    // Forming bar dips to fill the resting limit order -> UpdateLast on both outputs.
    let (fills, positions) = runner.step(
        &[Change::UpdateLast(bars_with_range(&[bar(
            20, 100.0, 101.0, 94.0, 102.0,
        )]))],
        &[],
        "forming bar fills resting limit",
    );
    assert!(
        matches!(fills.as_slice(), [Change::UpdateLast(rows)] if rows.row_count() == 1),
        "expected UpdateLast on fills, got {fills:?}"
    );
    assert!(
        matches!(positions.as_slice(), [Change::UpdateLast(rows)] if rows.row_count() == 1),
        "expected UpdateLast on positions, got {positions:?}"
    );

    // Forming bar updates close only -> fills unchanged, positions UpdateLast.
    let (fills, positions) = runner.step(
        &[Change::UpdateLast(bars_with_range(&[bar(
            20, 100.0, 101.0, 94.0, 105.0,
        )]))],
        &[],
        "forming bar close-only update",
    );
    assert!(fills.is_empty(), "fills unchanged: {fills:?}");
    assert!(
        matches!(positions.as_slice(), [Change::UpdateLast(rows)] if rows.row_count() == 1),
        "expected UpdateLast on positions, got {positions:?}"
    );

    // Append a new bar with no new orders -> fills unchanged, positions Append.
    let (fills, positions) = runner.step(
        &[Change::Append(bars_with_range(&[bar(
            30, 105.0, 106.0, 104.0, 106.0,
        )]))],
        &[],
        "append quiet bar",
    );
    assert!(fills.is_empty(), "no new fills: {fills:?}");
    assert!(
        matches!(positions.as_slice(), [Change::Append(rows)] if rows.row_count() == 1),
        "expected Append on positions, got {positions:?}"
    );
}

#[test]
fn undo_reverses_refusals_and_stop_transitions() {
    let mut refusal_runner = DirectRunner::new(
        bars_with_range(&[quiet(10), bar(20, 100.0, 101.0, 95.0, 100.0)]),
        orders_dataset(&[TestOrder {
            limit: Some(f64::NAN),
            ..TestOrder::market(10, 1.0)
        }]),
    );
    refusal_runner.step(
        &[],
        &[Change::UpdateLast(orders_dataset(&[TestOrder {
            limit: Some(96.0),
            ..TestOrder::market(10, 1.0)
        }]))],
        "replace refused order with valid limit",
    );

    let stop_limit = TestOrder {
        stop: Some(103.0),
        limit: Some(102.0),
        until: Some(UNTIL_CANCELLED.0),
        ..TestOrder::market(10, 1.0)
    };
    let mut stop_runner = DirectRunner::new(
        bars_with_range(&[
            quiet(10),
            bar(20, 100.0, 104.0, 99.0, 101.0),
            bar(30, 101.0, 102.0, 97.0, 98.0),
        ]),
        orders_dataset(&[stop_limit]),
    );
    stop_runner.step(
        &[Change::Revise {
            rows: 1..2,
            with: bars_with_range(&[bar(20, 100.0, 102.0, 99.0, 101.0)]),
        }],
        &[],
        "rewind stop_reached transition on bar 1",
    );

    let mut later_stop = DirectRunner::new(
        bars_with_range(&[
            quiet(10),
            quiet(20),
            bar(30, 100.0, 104.0, 99.0, 101.0),
            bar(40, 101.0, 102.0, 97.0, 98.0),
        ]),
        orders_dataset(&[stop_limit]),
    );
    later_stop.step(
        &[Change::Revise {
            rows: 2..3,
            with: bars_with_range(&[bar(30, 100.0, 102.0, 99.0, 101.0)]),
        }],
        &[],
        "rewind stop_reached on bar 2 after resting on bar 1",
    );
}

#[test]
fn undo_reverses_cancels_fills_and_expiries_in_placement_order() {
    let resting_buy = TestOrder {
        limit: Some(95.0),
        until: Some(UNTIL_CANCELLED.0),
        ..TestOrder::market(10, 1.0)
    };
    let mut cancel_runner = DirectRunner::new(
        bars_with_range(&[quiet(10), quiet(20), bar(30, 100.0, 101.0, 94.0, 100.0)]),
        orders_dataset(&[resting_buy, TestOrder::cancel(20, 10, 0)]),
    );
    cancel_runner.step(
        &[],
        &[Change::Revise {
            rows: 1..2,
            with: orders_dataset(&[]),
        }],
        "remove cancel so resting order fills at bar 2",
    );

    let order_a = TestOrder {
        id: Some(0),
        limit: Some(96.0),
        until: Some(30),
        ..TestOrder::market(10, 1.0)
    };
    let order_b = TestOrder {
        id: Some(1),
        limit: Some(94.0),
        until: Some(25),
        ..TestOrder::market(10, 2.0)
    };
    let mut order_seq = DirectRunner::new(
        bars_with_range(&[quiet(10), quiet(20), bar(30, 100.0, 101.0, 95.0, 100.0)]),
        orders_dataset(&[order_a, order_b]),
    );
    order_seq.step(
        &[Change::UpdateLast(bars_with_range(&[bar(
            25, 100.0, 101.0, 93.0, 100.0,
        )]))],
        &[],
        "rewind fill and expiry so both fill in placement order",
    );
}

#[test]
fn common_prefix_skips_matching_fills_and_positions() {
    let mut prefix = DirectRunner::new(
        bars_with_range(&[quiet(10), quiet(20), quiet(30), quiet(40)]),
        orders_dataset(&[
            TestOrder::market(10, 1.0),
            TestOrder::market(20, 1.0),
            TestOrder::market(30, 1.0),
        ]),
    );
    let (fills, positions) = prefix.step(
        &[Change::Revise {
            rows: 2..4,
            with: bars_with_range(&[
                bar(30, 100.0, 105.0, 95.0, 100.0),
                bar(40, 102.0, 103.0, 101.0, 102.0),
            ]),
        }],
        &[],
        "revise bars 2..4 with bar 2 fill and position unchanged",
    );
    assert!(
        matches!(fills.as_slice(), [Change::UpdateLast(rows)] if rows.row_count() == 1),
        "bar 2 fill skipped by common prefix, only bar 3 updated: {fills:?}"
    );
    assert!(
        matches!(positions.as_slice(), [Change::UpdateLast(rows)] if rows.row_count() == 1),
        "bar 2 position skipped by common prefix, only bar 3 updated: {positions:?}"
    );
}

#[test]
fn prefix_comparison_detects_each_fill_and_position_field_individually() {
    let resting = |qty| TestOrder {
        limit: Some(90.0),
        until: Some(UNTIL_CANCELLED.0),
        ..TestOrder::market(10, qty)
    };
    let fill_cases = [
        (
            "only order id changes",
            TestOrder::market(10, 1.0),
            TestOrder {
                id: Some(7),
                ..TestOrder::market(10, 1.0)
            },
        ),
        (
            "only order timestamp changes",
            TestOrder::market(10, 1.0),
            TestOrder::market(15, 1.0),
        ),
        ("only resting remaining changes", resting(1.0), resting(3.0)),
    ];
    for (case, before, after) in fill_cases {
        let mut runner = DirectRunner::new(
            bars_with_range(&[quiet(10), quiet(20)]),
            orders_dataset(&[before]),
        );
        let (fills, _) = runner.step(&[], &[Change::UpdateLast(orders_dataset(&[after]))], case);
        assert_eq!(fills.len(), 1, "{case}: emits fill update");
    }

    let mut pos_only = DirectRunner::new(
        bars_with_range(&[
            quiet(10),
            Bar {
                time: 20,
                open: Some(100.0),
                high: Some(101.0),
                low: Some(99.0),
                close: None,
            },
        ]),
        orders_dataset(&[TestOrder::market(10, 1.0)]),
    );
    let (_, positions) = pos_only.step(
        &[],
        &[Change::UpdateLast(orders_dataset(&[TestOrder::market(
            10, 2.0,
        )]))],
        "only position changes while pnl is None",
    );
    assert_eq!(positions.len(), 1, "position-only change emits update");
}

#[test]
fn signed_zero_price_and_pnl_changes_are_emitted_to_the_bit() {
    let mut runner = DirectRunner::new(
        bars_with_range(&[quiet(10), bar(20, -0.0, 1.0, -1.0, -0.0)]),
        orders_dataset(&[TestOrder::market(10, 1.0)]),
    );
    let (fills, _) = runner.step(
        &[Change::UpdateLast(bars_with_range(&[bar(
            20, 0.0, 1.0, -1.0, 0.0,
        )]))],
        &[],
        "-0.0 open to +0.0 open",
    );
    assert_eq!(fills.len(), 1, "-0.0 to +0.0 fill price must emit update");

    // Verify pnl transition from Some(0.0) to None (placeholder 0.0) emits an update.
    let (_, positions) = runner.step(
        &[Change::UpdateLast(bars_with_range(&[Bar {
            time: 20,
            open: Some(0.0),
            high: Some(1.0),
            low: Some(-1.0),
            close: None,
        }]))],
        &[],
        "Some(0.0) pnl to None",
    );
    assert_eq!(positions.len(), 1, "Some(0.0) to None pnl must emit update");
}

fn lots_meta() -> ColumnMeta {
    ColumnMeta {
        precision: Precision::Decimals(0),
        unit: Unit::Label(String::from("lots")),
        licence: Licence::default(),
    }
}

fn shares_meta() -> ColumnMeta {
    ColumnMeta {
        precision: Precision::Decimals(2),
        unit: Unit::Label(String::from("shares")),
        licence: Licence {
            export: LicenceRule::Forbidden,
            ..Licence::default()
        },
    }
}

#[test]
fn orders_reset_stays_incremental_with_same_metadata_and_resets_when_metadata_changes() {
    let lots = lots_meta();
    let shares = shares_meta();
    let init_orders = with_meta(&orders_from(&[(10, Some(1.0))]), &["quantity"], &lots);
    let mut runner = DirectRunner::new(
        bars_with_range(&[quiet(10), quiet(20), quiet(30)]),
        init_orders.clone(),
    );

    let (fills, positions) = runner.step(&[], &[Change::Reset(init_orders)], "identical reset");
    assert!(fills.is_empty() && positions.is_empty(), "unchanged reset");

    let added = with_meta(
        &orders_from(&[(10, Some(1.0)), (20, Some(-1.0))]),
        &["quantity"],
        &lots,
    );
    let (fills, positions) = runner.step(&[], &[Change::Reset(added)], "same-meta add");
    assert!(
        !has_reset(&fills) && !has_reset(&positions),
        "must not reset: fills={fills:?}, pos={positions:?}"
    );
    assert!(
        matches!(fills.as_slice(), [Change::Append(r)] if r.row_count() == 1),
        "expected Append on fills, got {fills:?}"
    );
    assert!(
        matches!(positions.as_slice(), [Change::UpdateLast(r)] if r.row_count() == 1),
        "expected UpdateLast on positions, got {positions:?}"
    );

    let renamed = with_meta(
        &orders_from(&[(10, Some(1.0)), (20, Some(-1.0))]),
        &["quantity"],
        &shares,
    );
    let (fills, positions) = runner.step(&[], &[Change::Reset(renamed.clone())], "new meta");
    assert!(
        has_reset(&fills) && has_reset(&positions),
        "metadata change must reset both outputs"
    );

    let (fills, positions) = runner.step(&[], &[Change::Reset(renamed)], "matches new meta");
    assert!(
        fills.is_empty() && positions.is_empty(),
        "now matches cached metadata"
    );
}

#[test]
fn prepending_historical_rows_never_emits_existing_rows_as_appends() {
    let mut runner = DirectRunner::new(
        bars_with_range(&[quiet(20), quiet(30)]),
        orders_dataset(&[TestOrder::market(10, 1.0), TestOrder::market(20, 1.0)]),
    );
    let (fills, positions) = runner.step(
        &[Change::Revise {
            rows: 0..0,
            with: bars_with_range(&[quiet(15)]),
        }],
        &[Change::Revise {
            rows: 1..1,
            with: orders_dataset(&[TestOrder::market(15, 1.0)]),
        }],
        "prepend bar 15 and insert order 15",
    );
    for (name, changes) in [("fills", fills), ("positions", positions)] {
        assert!(
            matches!(
                changes.as_slice(),
                [Change::Revise { rows, with }] if *rows == (0..2) && with.row_count() == 3
            ),
            "historical {name} must stay in one Revise, got {changes:?}"
        );
    }

    let (fills, positions) = runner.step(
        &[
            Change::Revise {
                rows: 0..0,
                with: bars_with_range(&[quiet(12)]),
            },
            Change::Append(bars_with_range(&[quiet(40)])),
        ],
        &[
            Change::Revise {
                rows: 0..0,
                with: orders_dataset(&[TestOrder::market(5, 1.0)]),
            },
            Change::Append(orders_dataset(&[TestOrder::market(30, 1.0)])),
        ],
        "prepend bar 12 and append bar 40 together",
    );
    for (name, changes) in [("fills", fills), ("positions", positions)] {
        assert!(
            matches!(
                changes.as_slice(),
                [Change::Revise { rows, with }, Change::Append(appended)]
                    if *rows == (0..3) && with.row_count() == 4 && appended.row_count() == 1
            ),
            "{name} split Revise(4) + Append(1), got {changes:?}"
        );
    }
}

#[test]
fn prepending_truncating_and_repeated_timestamps_split_replaced_and_new_rows() {
    // Prepending older bars shifts bar row indices and replays from bar 0.
    let mut runner = DirectRunner::new(
        bars_with_range(&[quiet(20), quiet(30)]),
        orders_dataset(&[TestOrder::market(10, 1.0), TestOrder::market(20, 1.0)]),
    );
    runner.step(
        &[Change::Revise {
            rows: 0..0,
            with: bars_with_range(&[quiet(15)]),
        }],
        &[],
        "prepend older bar at 15",
    );

    // Truncating bars to empty removes all fills and positions, then appending resumes cleanly.
    runner.step(
        &[Change::Revise {
            rows: 0..3,
            with: bars_with_range(&[]),
        }],
        &[],
        "truncate all bars",
    );
    runner.step(
        &[Change::Append(bars_with_range(&[quiet(25)]))],
        &[],
        "append bar after empty",
    );

    // Repeated last fill timestamp: two fills at bar 20, then a third order added before bar 20
    // produces a third fill at bar 20 (same key) -> Append.
    let mut repeated = DirectRunner::new(
        bars_with_range(&[quiet(10), quiet(20)]),
        orders_dataset(&[
            TestOrder {
                id: Some(0),
                ..TestOrder::market(10, 1.0)
            },
            TestOrder {
                id: Some(1),
                ..TestOrder::market(10, 2.0)
            },
        ]),
    );
    let (fills, _) = repeated.step(
        &[],
        &[Change::Append(orders_dataset(&[TestOrder {
            id: Some(2),
            ..TestOrder::market(10, 3.0)
        }]))],
        "third fill at repeated bar timestamp 20",
    );
    assert!(
        matches!(fills.as_slice(), [Change::Append(rows)] if rows.row_count() == 1),
        "third fill at same timestamp appends: {fills:?}"
    );
}

#[test]
fn invalid_inputs_return_errors_and_leave_broker_state_uncorrupted() {
    let mut broker = BacktestBroker::new();
    let mut bars = bars_with_range(&[quiet(10), quiet(20)]);
    let orders = orders_dataset(&[TestOrder::market(10, 1.0)]);
    let (init_fills, init_positions) =
        reset_direct(&mut broker, input(&bars, &[]), input(&orders, &[]));
    let mut current_fills = None;
    let mut current_positions = None;
    apply_to_option(&mut current_fills, &init_fills, "init fills");
    apply_to_option(&mut current_positions, &init_positions, "init positions");

    let mut rng = Rng::new(0);
    // Wrong input count:
    let mut ctx = Context::new(Timestamp(0), &mut rng, false);
    assert!(
        broker.update(&mut ctx, &[input(&bars, &[])]).is_err(),
        "1 input rejected"
    );
    let mut ctx = Context::new(Timestamp(0), &mut rng, false);
    assert!(
        broker
            .update(&mut ctx, &[input(&bars, &[]), input(&orders, &[])])
            .is_err(),
        "2 inputs rejected"
    );

    // Missing required column on bars or orders:
    let hand = no_hand_orders();
    let keyless = Dataset::new(
        vec![Column::new("open", ColumnValues::F64(vec![1.0]))],
        None,
    )
    .unwrap();
    let mut ctx = Context::new(Timestamp(0), &mut rng, false);
    assert!(
        broker
            .update(
                &mut ctx,
                &[input(&keyless, &[]), input(&orders, &[]), input(&hand, &[])]
            )
            .is_err(),
        "keyless bars rejected"
    );
    let mut ctx = Context::new(Timestamp(0), &mut rng, false);
    assert!(
        broker
            .update(
                &mut ctx,
                &[input(&bars, &[]), input(&keyless, &[]), input(&hand, &[])]
            )
            .is_err(),
        "keyless orders rejected"
    );

    // After errors, an ordinary incremental append still matches full recompute.
    let append = Change::Append(bars_with_range(&[bar(30, 102.0, 105.0, 101.0, 104.0)]));
    append.apply(&mut bars).unwrap();
    let (fills, positions) = step_direct(&mut broker, input(&bars, &[append]), input(&orders, &[]));
    apply_to_option(&mut current_fills, &fills, "after errors fills");
    apply_to_option(&mut current_positions, &positions, "after errors positions");
    let (ref_fills, ref_positions) = StatelessBacktestBroker::run(&bars, &orders).unwrap();
    assert_dataset_bit_identical(current_fills.as_ref().unwrap(), &ref_fills, "fills");
    assert_dataset_bit_identical(
        current_positions.as_ref().unwrap(),
        &ref_positions,
        "positions",
    );
}

#[test]
fn input_wake_order_does_not_affect_outputs() {
    let bar_batches = [
        vec![Change::Reset(bars_with_range(&[quiet(10)]))],
        vec![Change::Append(bars_with_range(&[bar(
            20, 102.0, 105.0, 95.0, 103.0,
        )]))],
        vec![Change::Append(bars_with_range(&[bar(
            30, 104.0, 106.0, 100.0, 105.0,
        )]))],
    ];
    let order_batches = [
        vec![Change::Reset(orders_dataset(&[TestOrder::market(10, 2.0)]))],
        vec![Change::Append(orders_dataset(&[TestOrder::market(
            20, -1.0,
        )]))],
    ];
    let full_bars = bars_with_range(&[
        quiet(10),
        bar(20, 102.0, 105.0, 95.0, 103.0),
        bar(30, 104.0, 106.0, 100.0, 105.0),
    ]);
    let full_orders = orders_dataset(&[TestOrder::market(10, 2.0), TestOrder::market(20, -1.0)]);
    let (expected_fills, expected_positions) =
        StatelessBacktestBroker::run(&full_bars, &full_orders).unwrap();

    let schedules: [(&str, &[Wake]); 3] = [
        ("together", &[Wake::Both, Wake::Both, Wake::Bars]),
        (
            "bars first",
            &[Wake::Both, Wake::Bars, Wake::Bars, Wake::Orders],
        ),
        (
            "orders first",
            &[Wake::Both, Wake::Orders, Wake::Bars, Wake::Bars],
        ),
    ];
    for (case, steps) in schedules {
        let mut graph = BrokerGraph::new(
            bar_batches.clone(),
            order_batches.clone(),
            Box::new(BacktestBroker::new()),
        );
        for &wake in steps {
            graph.step(wake);
        }
        assert_dataset_bit_identical(graph.fills(), &expected_fills, case);
        assert_dataset_bit_identical(graph.positions(), &expected_positions, case);
    }
}

#[test]
fn rewiring_starts_over_and_resets_both_outputs() {
    let mut graph = BrokerGraph::new(
        [vec![Change::Reset(bars_from(&[(
            10,
            Some(100.0),
            Some(101.0),
        )]))]],
        [vec![Change::Reset(orders_dataset(&[]))]],
        Box::new(BacktestBroker::new()),
    );
    graph.step(Wake::Both);
    graph.graph.disconnect(graph.broker.input(0));
    graph
        .graph
        .connect(graph.bars.output(0), graph.broker.input(0))
        .unwrap();
    graph.step(Wake::Both);
    assert!(
        has_reset(graph.fills_seen.borrow().last().unwrap()),
        "rewiring resets fills"
    );
    assert!(
        has_reset(graph.positions_seen.borrow().last().unwrap()),
        "rewiring resets positions"
    );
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

fn random_price(rng: &mut Rng) -> Option<f64> {
    match below(rng, 16) {
        0 => None,
        1 => Some(f64::NAN),
        2 => Some(f64::INFINITY),
        3 => Some(-0.0),
        4 => Some(0.0),
        n => Some(85.0 + 3.0 * f64::from(i32::try_from(n - 5).unwrap())),
    }
}

fn random_bars(rng: &mut Rng, timestamps: &[i64]) -> Dataset {
    let rows: Vec<Bar> = timestamps
        .iter()
        .map(|&time| {
            let open = random_price(rng);
            let close = random_price(rng);
            let (high, low) = match (open, close, below(rng, 10)) {
                (_, _, 0) => (None, random_price(rng)),
                (_, _, 1) => (random_price(rng), None),
                (_, _, 2) => (Some(f64::NAN), Some(90.0)),
                (Some(o), Some(c), _) if o.is_finite() && c.is_finite() => {
                    let spread = f64::from(i32::try_from(below(rng, 4) * 3).unwrap());
                    (Some(o.max(c) + spread), Some(o.min(c) - spread))
                }
                _ => (random_price(rng), random_price(rng)),
            };
            Bar {
                time,
                open,
                high,
                low,
                close,
            }
        })
        .collect();
    bars_with_range(&rows)
}

fn random_orders(rng: &mut Rng, timestamps: &[i64]) -> Dataset {
    let rows: Vec<TestOrder> = timestamps
        .iter()
        .map(|&time| {
            let id = match below(rng, 8) {
                0 => None,
                n => Some(n % 3),
            };
            if below(rng, 5) == 0 {
                return TestOrder {
                    time,
                    id,
                    cancels: Some(time - below(rng, 6)),
                    ..TestOrder::blank(time)
                };
            }
            let quantity = match below(rng, 10) {
                0 => None,
                1 => Some(0.0),
                2 => Some(-0.0),
                3 => Some(f64::NAN),
                4..=6 => Some(f64::from(i32::try_from(1 + below(rng, 3)).unwrap())),
                _ => Some(-f64::from(i32::try_from(1 + below(rng, 3)).unwrap())),
            };
            let limit = match below(rng, 6) {
                0..=2 => None,
                3 => Some(f64::NAN),
                _ => random_price(rng),
            };
            let stop = match below(rng, 6) {
                0..=2 => None,
                3 => Some(f64::INFINITY),
                _ => random_price(rng),
            };
            let until = match below(rng, 4) {
                0 => None,
                1 => Some(UNTIL_CANCELLED.0),
                2 => Some(time + below(rng, 6)),
                _ => Some(time - 1),
            };
            TestOrder {
                id,
                quantity,
                limit,
                stop,
                until,
                ..TestOrder::blank(time)
            }
        })
        .collect();
    orders_dataset(&rows)
}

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

#[derive(Default)]
struct ChangeCounts {
    appends: usize,
    updates: usize,
    revises: usize,
    resets: usize,
}

impl ChangeCounts {
    fn apply(&mut self, output: &mut Option<Dataset>, sent: &[Change], label: &str) {
        for change in sent {
            match change {
                Change::Append(_) => self.appends += 1,
                Change::UpdateLast(_) => self.updates += 1,
                Change::Revise { .. } => self.revises += 1,
                Change::Reset(_) => self.resets += 1,
            }
        }
        apply_to_option(output, sent, label);
    }
}

fn run_random_stream_seed(
    seed: u64,
    fill_counts: &mut ChangeCounts,
    pos_counts: &mut ChangeCounts,
    order_only_resets: &mut usize,
) {
    let mut rng = Rng::new(seed + 100);
    let mut broker = BacktestBroker::new();
    let mut bar_data = bars_with_range(&[]);
    let mut order_data = orders_dataset(&[]);
    let mut fills_out: Option<Dataset> = None;
    let mut pos_out: Option<Dataset> = None;
    for step in 0..120 {
        let which = below(&mut rng, 3);
        let bar_changes = if step == 0 || which != 1 {
            random_batch(&mut rng, &mut bar_data, random_bars)
        } else {
            Vec::new()
        };
        let order_changes = if step == 0 || which != 2 {
            random_batch(&mut rng, &mut order_data, random_orders)
        } else {
            Vec::new()
        };
        let (fill_sent, pos_sent) = if step == 0 {
            reset_direct(
                &mut broker,
                input(&bar_data, &bar_changes),
                input(&order_data, &order_changes),
            )
        } else {
            step_direct(
                &mut broker,
                input(&bar_data, &bar_changes),
                input(&order_data, &order_changes),
            )
        };
        let bars_reset = step == 0 || has_reset(&bar_changes);
        if !bars_reset && has_reset(&order_changes) {
            *order_only_resets += 1;
        }
        let label = format!("seed {seed}, step {step}");
        assert_eq!(has_reset(&fill_sent), bars_reset, "{label}: fills reset");
        assert_eq!(has_reset(&pos_sent), bars_reset, "{label}: positions reset");
        fill_counts.apply(&mut fills_out, &fill_sent, &label);
        pos_counts.apply(&mut pos_out, &pos_sent, &label);
        let (ref_fills, ref_pos) = StatelessBacktestBroker::run(&bar_data, &order_data).unwrap();
        assert_dataset_bit_identical(fills_out.as_ref().unwrap(), &ref_fills, &label);
        assert_dataset_bit_identical(pos_out.as_ref().unwrap(), &ref_pos, &label);
    }
}

#[test]
fn streaming_random_changes_match_full_recompute_to_the_bit() {
    let mut fill_counts = ChangeCounts::default();
    let mut pos_counts = ChangeCounts::default();
    let mut order_only_resets = 0usize;
    for seed in 0..50 {
        run_random_stream_seed(
            seed,
            &mut fill_counts,
            &mut pos_counts,
            &mut order_only_resets,
        );
    }
    assert!(
        fill_counts.appends > 100,
        "fill appends: {}",
        fill_counts.appends
    );
    assert!(
        fill_counts.updates > 0,
        "fill updates: {}",
        fill_counts.updates
    );
    assert!(
        fill_counts.revises > 100,
        "fill revises: {}",
        fill_counts.revises
    );
    assert!(
        fill_counts.resets > 50,
        "fill resets: {}",
        fill_counts.resets
    );
    assert!(
        pos_counts.appends > 100,
        "pos appends: {}",
        pos_counts.appends
    );
    assert!(
        pos_counts.updates > 100,
        "pos updates: {}",
        pos_counts.updates
    );
    assert!(
        pos_counts.revises > 100,
        "pos revises: {}",
        pos_counts.revises
    );
    assert!(
        order_only_resets > 100,
        "orders-only resets: {order_only_resets}"
    );
}

#[test]
fn streaming_two_scripts_through_a_graph_matches_full_recompute_to_the_bit() {
    for seed in 0..25 {
        let mut rng = Rng::new(seed + 500);
        let mut bar_data = bars_with_range(&[]);
        let mut order_data = orders_dataset(&[]);
        let mut bar_batches = Vec::with_capacity(60);
        let mut order_batches = Vec::with_capacity(60);
        let mut wakes = Vec::with_capacity(60);
        for step in 0..60 {
            let wake = match below(&mut rng, 3) {
                0 if step > 0 => Wake::Bars,
                1 if step > 0 => Wake::Orders,
                _ => Wake::Both,
            };
            wakes.push(wake);
            if matches!(wake, Wake::Bars | Wake::Both) {
                let batch = if step == 0 {
                    let picked = random_times(&mut rng, 4, 0, 10);
                    let init = random_bars(&mut rng, &picked);
                    bar_data = init.clone();
                    vec![Change::Reset(init)]
                } else {
                    random_batch(&mut rng, &mut bar_data, random_bars)
                };
                bar_batches.push(batch);
            }
            if matches!(wake, Wake::Orders | Wake::Both) {
                let batch = if step == 0 {
                    let picked = random_times(&mut rng, 4, 0, 10);
                    let init = random_orders(&mut rng, &picked);
                    order_data = init.clone();
                    vec![Change::Reset(init)]
                } else {
                    random_batch(&mut rng, &mut order_data, random_orders)
                };
                order_batches.push(batch);
            }
        }
        let mut inc = BrokerGraph::new(
            bar_batches.clone(),
            order_batches.clone(),
            Box::new(BacktestBroker::new()),
        );
        let mut ref_g = BrokerGraph::new(
            bar_batches,
            order_batches,
            Box::new(Recomputed::new(StatelessBacktestBroker)),
        );
        for (step, &wake) in wakes.iter().enumerate() {
            inc.step(wake);
            ref_g.step(wake);
            let label = format!("graph seed {seed}, step {step}");
            assert_dataset_bit_identical(inc.fills(), ref_g.fills(), &format!("{label} fills"));
            assert_dataset_bit_identical(
                inc.positions(),
                ref_g.positions(),
                &format!("{label} positions"),
            );
        }
    }
}

/// Strategy wrapper that always emits `Change::Reset` on orders to verify `BacktestBroker` does
/// not bounce `Change::Reset` back over a feedback edge.
#[derive(Debug)]
struct ResettingStrategy {
    inner: LimitDip,
    current: Option<Dataset>,
}

impl ResettingStrategy {
    fn new(settings: LimitDipSettings) -> Self {
        Self {
            inner: LimitDip::new(settings).unwrap(),
            current: None,
        }
    }
}

impl Node for ResettingStrategy {
    fn inputs(&self) -> Vec<Schema> {
        self.inner.inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.inner.outputs()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [changes] = self.inner.update(context, inputs)?.try_into().unwrap();
        if changes.is_empty() && !context.starting_over() {
            return Ok(vec![Vec::new()]);
        }
        apply_to_option(&mut self.current, &changes, "resetting strategy");
        Ok(vec![vec![Change::Reset(
            self.current.as_ref().unwrap().clone(),
        )]])
    }
}

/// Whether to wake the bar source on a feedback harness step.
#[derive(Clone, Copy)]
enum WakeBars {
    Yes,
    No,
}

/// Wires `bars -> strategy -> broker` with a feedback edge from broker fills to strategy and
/// probes on both broker outputs.
struct FeedbackGraph {
    graph: Graph,
    bars: NodeId,
    strategy: NodeId,
    broker: NodeId,
    fills_seen: Rc<RefCell<Vec<Vec<Change>>>>,
    positions_seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl FeedbackGraph {
    fn new(
        bar_batches: Vec<Vec<Change>>,
        strategy_node: Box<dyn Node>,
        broker_node: Box<dyn Node>,
    ) -> Self {
        let mut graph = Graph::new();
        let bars = graph.add_node(script(bars_schema(), bar_batches), describe("bars"));
        let strategy = graph.add_node(strategy_node, describe("strategy"));
        let broker = graph.add_node(broker_node, describe("broker"));
        let (fills_probe, fills_seen) = Probe::new(fills_schema());
        let (pos_probe, positions_seen) = Probe::new(positions_schema());
        let fills_probe = graph.add_node(Box::new(fills_probe), describe("fills_probe"));
        let pos_probe = graph.add_node(Box::new(pos_probe), describe("pos_probe"));
        graph.connect(bars.output(0), strategy.input(0)).unwrap();
        graph.connect(bars.output(0), broker.input(0)).unwrap();
        graph.connect(strategy.output(0), broker.input(1)).unwrap();
        graph
            .connect_feedback(broker.output(0), strategy.input(1))
            .unwrap();
        graph
            .connect(broker.output(0), fills_probe.input(0))
            .unwrap();
        graph.connect(broker.output(1), pos_probe.input(0)).unwrap();
        Self {
            graph,
            bars,
            strategy,
            broker,
            fills_seen,
            positions_seen,
        }
    }

    fn step(&mut self, wake: WakeBars) {
        if matches!(wake, WakeBars::Yes) {
            self.graph.wake(self.bars);
        }
        self.graph.step(Timestamp(0)).unwrap();
    }

    fn step_tracking_resets(&mut self, wake: WakeBars) -> (bool, bool) {
        let fills_before = self.fills_seen.borrow().len();
        let pos_before = self.positions_seen.borrow().len();
        self.step(wake);
        let fills_reset = self.fills_seen.borrow()[fills_before..]
            .iter()
            .any(|batch| has_reset(batch));
        let pos_reset = self.positions_seen.borrow()[pos_before..]
            .iter()
            .any(|batch| has_reset(batch));
        (fills_reset, pos_reset)
    }

    fn orders(&self) -> &Dataset {
        self.graph.output(self.strategy.output(0)).unwrap()
    }

    fn fills(&self) -> &Dataset {
        self.graph.output(self.broker.output(0)).unwrap()
    }

    fn positions(&self) -> &Dataset {
        self.graph.output(self.broker.output(1)).unwrap()
    }
}

#[test]
fn orders_reset_inside_a_feedback_loop_does_not_ping_pong_resets() {
    let ohlc = bars_with_range(&[
        bar(10, 100.0, 105.0, 95.0, 100.0),
        bar(20, 95.0, 96.0, 85.0, 92.0),
        bar(30, 92.0, 96.0, 91.0, 95.0),
        bar(40, 95.0, 96.0, 94.0, 95.0),
    ]);
    let mut graph = FeedbackGraph::new(
        vec![vec![Change::Reset(ohlc)]],
        Box::new(ResettingStrategy::new(LIMIT_DIP_SETTINGS)),
        Box::new(BacktestBroker::new()),
    );

    // Step 1: initial reset on bars & orders -> broker emits initial Reset on both outputs.
    let (fills_reset, pos_reset) = graph.step_tracking_resets(WakeBars::Yes);
    assert!(fills_reset && pos_reset, "Step 1 emits initial resets");
    assert!(graph.graph.feedback_waiting(), "fills queued on feedback");

    // Step 2: ResettingStrategy sees fill and emits Change::Reset(orders) to BacktestBroker.
    // BacktestBroker must NOT emit Change::Reset back onto fills or positions.
    let (fills_reset, pos_reset) = graph.step_tracking_resets(WakeBars::No);
    assert!(
        !fills_reset,
        "Step 2 orders reset must not emit Change::Reset on fills"
    );
    assert!(
        !pos_reset,
        "Step 2 orders reset must not emit Change::Reset on positions"
    );
    assert!(graph.graph.feedback_waiting(), "resting stop queued");

    // Step 3: strategy sees resting stop, orders unchanged, loop settles immediately.
    let (fills_reset, pos_reset) = graph.step_tracking_resets(WakeBars::No);
    assert!(!fills_reset && !pos_reset, "Step 3 emits no resets");
    assert!(!graph.graph.feedback_waiting(), "feedback loop settled");
}

fn next_feedback_bar_step(
    rng: &mut Rng,
    step: usize,
    bars: &mut Dataset,
    next_time: &mut i64,
) -> Vec<Change> {
    if step == 0 {
        let init_times: Vec<i64> = (1..=4).collect();
        *next_time = 5;
        let batch = vec![Change::Reset(random_bars(rng, &init_times))];
        apply_batch(bars, &batch);
        return batch;
    }
    if below(rng, 5) == 0 {
        let batch = random_batch(rng, bars, random_bars);
        *next_time = times(bars).last().copied().unwrap_or(0) + 1;
        return batch;
    }
    if below(rng, 3) != 0 || bars.row_count() == 0 {
        let time = *next_time;
        *next_time += 1;
        let batch = vec![Change::Append(random_bars(rng, &[time]))];
        apply_batch(bars, &batch);
        return batch;
    }
    let last = times(bars).last().copied().unwrap();
    let batch = vec![Change::UpdateLast(random_bars(rng, &[last]))];
    apply_batch(bars, &batch);
    batch
}

fn assert_feedback_graphs_equal(inc: &FeedbackGraph, ref_g: &FeedbackGraph, label: &str) {
    assert_dataset_bit_identical(inc.orders(), ref_g.orders(), &format!("{label} orders"));
    assert_dataset_bit_identical(inc.fills(), ref_g.fills(), &format!("{label} fills"));
    assert_dataset_bit_identical(
        inc.positions(),
        ref_g.positions(),
        &format!("{label} positions"),
    );
}

fn run_feedback_seed(seed: u64, feedback_steps: &mut usize) {
    let mut rng = Rng::new(seed + 3000);
    let mut bars = bars_with_range(&[]);
    let mut next_time = 1_i64;
    let batches: Vec<Vec<Change>> = (0..50)
        .map(|step| next_feedback_bar_step(&mut rng, step, &mut bars, &mut next_time))
        .collect();
    let mut inc = FeedbackGraph::new(
        batches.clone(),
        Box::new(LimitDip::new(LIMIT_DIP_SETTINGS).unwrap()),
        Box::new(BacktestBroker::new()),
    );
    let mut ref_g = FeedbackGraph::new(
        batches.clone(),
        Box::new(LimitDip::new(LIMIT_DIP_SETTINGS).unwrap()),
        Box::new(Recomputed::new(StatelessBacktestBroker)),
    );
    for (step, bar_batch) in batches.iter().enumerate() {
        let bars_reset = step == 0 || has_reset(bar_batch);
        let (fills_reset, pos_reset) = inc.step_tracking_resets(WakeBars::Yes);
        ref_g.step(WakeBars::Yes);
        let label = format!("feedback seed {seed}, step {step}");
        assert_eq!(fills_reset, bars_reset, "{label}: fills reset");
        assert_eq!(pos_reset, bars_reset, "{label}: positions reset");
        assert_feedback_graphs_equal(&inc, &ref_g, &label);
        for settle in 1..=30 {
            if !inc.graph.feedback_waiting() && !ref_g.graph.feedback_waiting() {
                break;
            }
            *feedback_steps += 1;
            let (fills_reset, pos_reset) = inc.step_tracking_resets(WakeBars::No);
            ref_g.step(WakeBars::No);
            let settle_label = format!("{label}, settle {settle}");
            assert!(
                !fills_reset && !pos_reset,
                "{settle_label}: broker must not reset during feedback settle"
            );
            assert_feedback_graphs_equal(&inc, &ref_g, &settle_label);
        }
        assert!(
            !inc.graph.feedback_waiting(),
            "{label}: incremental settled"
        );
        assert!(
            !ref_g.graph.feedback_waiting(),
            "{label}: reference settled"
        );
    }
}

#[test]
fn limit_dip_feedback_loop_settles_cleanly_and_matches_full_recompute_to_the_bit() {
    let mut feedback_steps = 0usize;
    for seed in 0..25 {
        run_feedback_seed(seed, &mut feedback_steps);
    }
    assert!(
        feedback_steps > 50,
        "exercised feedback settling steps: {feedback_steps}"
    );
}

/// Random orders with every column, for either input.
fn random_full_orders(rng: &mut Rng, timestamps: &[i64]) -> Vec<TestOrder> {
    timestamps
        .iter()
        .map(|&time| {
            // Some name a stop or a target.
            let id = Some(below(rng, 3) + (below(rng, 4) << 32));
            let named = time - below(rng, 5);
            let strategy = Some(below(rng, 3) == 0);
            if below(rng, 6) == 0 {
                return TestOrder {
                    strategy,
                    ..TestOrder::cancel(time, named, below(rng, 3))
                };
            }
            let size = f64::from(i32::try_from(1 + below(rng, 5)).unwrap()) * 0.1;
            let quantity = Some(if below(rng, 2) == 0 { size } else { -size });
            // Some prices are near, and some so far that the order rests.
            let price = |rng: &mut Rng| {
                let far = [-8.0, 0.0, 8.0][usize::try_from(below(rng, 3)).unwrap()];
                let price = random_price(rng).filter(|_| below(rng, 2) == 0);
                price
                    .filter(|price| price.is_finite())
                    .map(|price| price + far)
            };
            TestOrder {
                id,
                quantity,
                limit: price(rng),
                stop: price(rng),
                until: (below(rng, 4) > 0).then(|| time + below(rng, 40)),
                closes: Some(below(rng, 2) == 0),
                replaces: (below(rng, 4) == 0).then_some(named),
                stop_loss: price(rng).filter(|_| below(rng, 2) == 0),
                take_profit: price(rng).filter(|_| below(rng, 2) == 0),
                strategy: strategy.filter(|_| below(rng, 4) == 0),
                ..TestOrder::blank(time)
            }
        })
        .collect()
}

/// Checks that the closing orders claim no more than `broker` holds, and all of them the right way.
fn assert_claims_fit(broker: &BacktestBroker, label: &str) {
    let book = &broker.account.book;
    let position = book.position();
    for order in book.open_orders().iter().filter(|order| order.closes) {
        assert!(
            order.quantity * position < 0.0,
            "{label}: {order:?} of {position}"
        );
    }
    let claimed: f64 = book
        .claims(Timestamp(i64::MIN))
        .values()
        .map(|claim| claim.size)
        .sum();
    assert!(
        claimed <= position.abs() * (1.0 + 1e-9),
        "{label}: {claimed} claimed of {position}"
    );
}

#[test]
fn random_changes_of_every_input_match_a_new_broker_on_every_output() {
    let mut closing_seen = 0;
    for seed in 0..60 {
        let mut rng = Rng::new(seed + 900);
        let mut broker = BacktestBroker::new();
        let mut data = [
            bars_with_range(&[]),
            full_orders_dataset(&[]),
            hand_orders_dataset(&[]),
        ];
        let mut outputs: [Option<Dataset>; 4] = [None, None, None, None];
        for step in 0..60 {
            let label = format!("seed {seed}, step {step}");
            let mut changes: [Vec<Change>; 3] = [Vec::new(), Vec::new(), Vec::new()];
            for (port, (data, changes)) in data.iter_mut().zip(&mut changes).enumerate() {
                if step > 0 && below(&mut rng, 2) == 0 {
                    continue;
                }
                *changes = random_batch(&mut rng, data, |rng, times| match port {
                    0 => random_bars(rng, times),
                    1 => full_orders_dataset(&random_full_orders(rng, times)),
                    _ => hand_orders_dataset(&random_full_orders(rng, times)),
                });
            }
            let inputs: Vec<Input<'_>> = data
                .iter()
                .zip(&changes)
                .map(|(data, changes)| input(data, changes))
                .collect();
            let mut node_rng = Rng::new(0);
            let mut context = Context::new(Timestamp(step), &mut node_rng, step == 0);
            let sent = broker.update(&mut context, &inputs).unwrap();
            for (output, sent) in outputs.iter_mut().zip(&sent) {
                apply_to_option(output, sent, &label);
            }
            let new = run_node(&mut BacktestBroker::new(), &data.each_ref());
            for (port, (output, new)) in outputs.iter().zip(&new).enumerate() {
                let label = format!("{label}, output {port}");
                assert_dataset_bit_identical(output.as_ref().unwrap(), new, &label);
            }
            assert_claims_fit(&broker, &label);
            closing_seen += bools(&new[3], "closes")
                .iter()
                .filter(|&&closes| closes == Some(true))
                .count();
        }
    }
    assert!(closing_seen > 100, "closing orders rested: {closing_seen}");
}

#[test]
fn bars_in_one_reset_and_one_by_one_give_the_same_rows() {
    let mut rng = Rng::new(41);
    let bar_times: Vec<i64> = (0..80).collect();
    let bars = random_bars(&mut rng, &bar_times);
    let order_times = random_times(&mut rng, 40, 0, 79);
    let orders = full_orders_dataset(&random_full_orders(&mut rng, &order_times));
    let hand_times = random_times(&mut rng, 40, 0, 79);
    let hand = hand_orders_dataset(&random_full_orders(&mut rng, &hand_times));
    let at_once = run_node(&mut BacktestBroker::new(), &[&bars, &orders, &hand]);
    let mut broker = BacktestBroker::new();
    let mut outputs: [Option<Dataset>; 4] = [None, None, None, None];
    let mut now = Vec::new();
    for row in 0..bars.row_count() {
        let so_far = bars.copy_rows(0..row + 1).unwrap();
        let change = Change::Append(bars.copy_rows(row..row + 1).unwrap());
        let mut node_rng = Rng::new(0);
        // The steps are far from the bars' times, which none of the rows may show.
        let step = Timestamp(1_000_000 + i64::try_from(row).unwrap());
        let mut context = Context::new(step, &mut node_rng, row == 0);
        let changes = [change];
        let inputs = [
            input(&so_far, &changes),
            input(&orders, &[]),
            input(&hand, &[]),
        ];
        let sent = broker.update(&mut context, &inputs).unwrap();
        for (output, sent) in outputs.iter_mut().zip(&sent) {
            apply_to_option(output, sent, "one by one");
        }
        now.push(outputs[3].as_ref().unwrap().row_count());
    }
    for (port, (output, at_once)) in outputs.iter().zip(&at_once).enumerate() {
        let label = format!("output {port}");
        assert_dataset_bit_identical(output.as_ref().unwrap(), at_once, &label);
    }
    for port in [0, 2] {
        assert!(at_once[port].row_count() > 20, "output {port} has rows");
    }
    let together = now.iter().filter(|&&open| open > 1).count();
    assert!(together > 10, "several orders rested at once: {now:?}");
}

#[test]
fn a_changed_list_of_open_orders_goes_out_without_a_reset() {
    let rests = |time| TestOrder {
        limit: Some(90.0),
        until: Some(UNTIL_CANCELLED.0),
        ..TestOrder::market(time, 1.0)
    };
    let mut bars = bars_with_range(&[quiet(10), quiet(20)]);
    let (orders, hand) = (
        full_orders_dataset(&[rests(10), rests(20)]),
        no_hand_orders(),
    );
    let mut broker = BacktestBroker::new();
    let mut rng = Rng::new(0);
    let mut step = |bars: &Dataset, changes: &[Change], starting_over| {
        let mut context = Context::new(Timestamp(0), &mut rng, starting_over);
        let inputs = [input(bars, changes), input(&orders, &[]), input(&hand, &[])];
        broker.update(&mut context, &inputs).unwrap().pop().unwrap()
    };
    step(&bars, &[], true);
    let mut next = |bar: Bar| {
        let append = Change::Append(bars_with_range(&[bar]));
        append.apply(&mut bars).unwrap();
        step(&bars, &[append], false)
    };
    let added = next(quiet(30));
    assert!(
        matches!(added.as_slice(), [Change::Append(rows)] if times(rows) == [20]),
        "a new order is added: {added:?}"
    );
    let same = next(quiet(40));
    assert!(same.is_empty(), "nothing changed: {same:?}");
    let filled = next(bar(50, 100.0, 101.0, 85.0, 100.0));
    assert!(
        matches!(filled.as_slice(), [Change::Revise { rows, with }]
            if *rows == (0..2) && with.row_count() == 0),
        "both are gone: {filled:?}"
    );
}
