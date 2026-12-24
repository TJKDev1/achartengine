//! A live broker whose fills reach the strategy over a feedback edge (ADR 0042): the fills can
//! make the strategy rewrite orders it sent before, and the gate keeps them from the broker.

use achart_abi::manifest::Role;
use achart_abi::tags::{LIVE_ORDERS, ORDERS};
use achart_abi::{Request, Response};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeDescription, NodeError, Recompute, Recomputed, Rng, Schema, Timestamp,
};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::PluginNode;
use crate::NodeLink;
use crate::test_runtime::{RefuseHostCalls, TestPlugin};

type Broker = PluginNode<TestPlugin<RefuseHostCalls>>;

/// A broker in the graph that the test can still read the requests of.
#[derive(Debug)]
struct Shared(Rc<RefCell<Broker>>);

impl Node for Shared {
    fn inputs(&self) -> Vec<Schema> {
        self.0.borrow().inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.0.borrow().outputs()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.0.borrow_mut().update(context, inputs)
    }

    fn journaled(&self) -> bool {
        self.0.borrow().journaled()
    }
}

/// `time` and an `f64` column `name` keyed by `time`, with `values` at `times`.
fn keyed(name: &str, times: &[i64], values: Vec<f64>) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new(name, ColumnValues::F64(values)),
        ],
        Some("time"),
    )
    .unwrap()
}

/// A schema with the one `f64` column `name`, keyed by time, and `tags`.
fn schema(name: &str, tags: &[&str]) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(name, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: tags.iter().map(|&tag| tag.into()).collect(),
    }
}

/// A bar at each step's time.
#[derive(Debug)]
struct Clock;

impl Node for Clock {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema("close", &[])]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let bar = keyed("close", &[context.now().0], vec![1.0]);
        let change = if context.starting_over() {
            Change::Reset(bar)
        } else {
            Change::Append(bar)
        };
        Ok(vec![vec![change]])
    }
}

/// Orders one more unit at each bar than there are fills before it, so a fill reported late
/// changes the orders of the bars after it.
#[derive(Debug)]
struct CountFills;

impl Recompute for CountFills {
    fn inputs(&self) -> Vec<Schema> {
        vec![schema("close", &[]), Schema::default()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema("quantity", &[ORDERS, LIVE_ORDERS])]
    }

    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let [bars, fills] = inputs else {
            panic!("two inputs");
        };
        let bar_times = times(bars);
        let fill_times = times(fills);
        let quantities = bar_times
            .iter()
            .map(|&bar| {
                let before = fill_times.iter().filter(|&&fill| fill < bar).count();
                f64::from(u32::try_from(before).unwrap()) + 1.0
            })
            .collect();
        Ok(vec![keyed("quantity", &bar_times, quantities)])
    }
}

/// The times of `dataset`'s key, none for a dataset without a time key.
fn times(dataset: &Dataset) -> Vec<i64> {
    if let Some(ColumnValues::Timestamp(times)) = dataset.key().map(|key| &key.values) {
        times.iter().map(|time| time.0).collect()
    } else {
        Vec::new()
    }
}

/// The broker's answer to an update: `fills` on its one output.
fn answer(fills: Change) -> Vec<u8> {
    let response = Response::Changes {
        outputs: vec![vec![fills]],
        rng: Rng::new(0),
        update_again: false,
    };
    response.encode().unwrap()
}

fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// A live broker plugin whose node passes orders through a gate, answering each update with
/// the next of `fills`. The link arms it.
fn live_broker(fills: Vec<Change>) -> (Rc<RefCell<Broker>>, NodeLink) {
    let mut fills_out = schema("quantity", &[]);
    fills_out
        .columns
        .insert(0, ColumnSpec::new("time", ColumnType::Timestamp));
    let ports = Response::Ports {
        inputs: vec![schema("quantity", &[ORDERS, LIVE_ORDERS])],
        outputs: vec![fills_out],
        optional_inputs: Vec::new(),
    };
    let mut plugin = TestPlugin::new();
    plugin.responses = core::iter::once(ports.encode().unwrap())
        .chain(fills.into_iter().map(answer))
        .collect();
    let link = NodeLink::default();
    let node = PluginNode::new(plugin, Role::Compute, b"", 50, link.clone()).unwrap();
    (Rc::new(RefCell::new(node)), link)
}

/// The times of the orders the broker's gate passed to its plugin.
fn orders_passed(broker: &Broker) -> Vec<i64> {
    broker
        .plugin
        .borrow()
        .requests
        .iter()
        .filter_map(|request| match Request::decode(request).unwrap() {
            Request::Update { inputs, .. } => Some(inputs),
            Request::Init { .. }
            | Request::OutputsFor { .. }
            | Request::Create { .. }
            | Request::Drag { .. }
            | Request::Draw { .. }
            | Request::Bind { .. }
            | Request::Feed { .. }
            | Request::DrawSeries { .. }
            | Request::InitCatalog { .. }
            | Request::InitPalette { .. }
            | Request::InitQuotes { .. } => None,
        })
        .flatten()
        .flatten()
        .flat_map(|change| match change {
            Change::Append(rows) => times(&rows),
            Change::Reset(rows) | Change::UpdateLast(rows) | Change::Revise { with: rows, .. } => {
                assert_eq!(rows.row_count(), 0, "the gate passes only appends");
                Vec::new()
            }
        })
        .collect()
}

/// The loop the tests run: a clock's bars into a [`CountFills`] strategy, its orders into a
/// live broker that answers with `fills`, and the fills fed back into the strategy. Runs steps
/// 1 to 5 armed, and returns the strategy's orders and the broker.
fn run_loop(fills: Vec<Change>) -> (Dataset, Rc<RefCell<Broker>>, NodeLink) {
    let (shared, link) = live_broker(fills);
    let mut graph = Graph::new();
    let clock = graph.add_node(Box::new(Clock), describe("clock"));
    let strategy = graph.add_node(Box::new(Recomputed::new(CountFills)), describe("strategy"));
    let broker = graph.add_node(Box::new(Shared(Rc::clone(&shared))), describe("broker"));
    graph.connect(clock.output(0), strategy.input(0)).unwrap();
    graph.connect(strategy.output(0), broker.input(0)).unwrap();
    graph
        .connect_feedback(broker.output(0), strategy.input(1))
        .unwrap();
    assert!(link.arm());
    for now in 1..=5 {
        graph.wake(clock);
        graph.step(Timestamp(now)).unwrap();
    }
    let orders = graph.output(strategy.output(0)).unwrap().clone();
    (orders, shared, link)
}

#[test]
fn orders_rewritten_by_an_older_fill_never_reach_the_broker() {
    let (orders, shared, link) = run_loop(vec![
        Change::Reset(keyed("quantity", &[], Vec::new())),
        Change::Append(keyed("quantity", &[2], vec![1.0])),
        // In step 3 the broker loads an older fill at 1, before the one at 2. It reaches the
        // strategy in step 4 and raises the quantity of the orders at 2 and 3.
        Change::Revise {
            rows: 0..0,
            with: keyed("quantity", &[1], vec![1.0]),
        },
        Change::Append(keyed("quantity", &[4], vec![1.0])),
        Change::Append(keyed("quantity", &[5], vec![1.0])),
    ]);
    assert_eq!(
        orders.column("quantity").unwrap().values,
        ColumnValues::F64(vec![1.0, 2.0, 3.0, 3.0, 4.0]),
        "the strategy rewrote the orders at 2 and 3"
    );
    // The older fill counts as history, and the order at 4 goes on in the revise that rewrites
    // 2 and 3, so the gate holds it back with them. The broker sends the fill at 4 on as a
    // revise of no rows at the end, since its orders input got a revise, and that doesn't
    // count when fed back, so the order at 5 passes (ADR 0042).
    assert_eq!(orders_passed(&shared.borrow()), [3, 5]);
    assert_eq!(link.arm_state(), Some(crate::ArmState::Armed));
}

#[test]
fn orders_rewritten_by_fills_fed_back_never_reach_the_broker() {
    let (orders, shared, link) = run_loop(vec![
        Change::Reset(keyed("quantity", &[], Vec::new())),
        Change::Append(keyed("quantity", &[2], vec![1.0])),
        Change::Append(keyed("quantity", &[3], vec![1.0])),
        // A reconnect in step 4 reports a fill at 1 the broker hadn't sent. It reaches the
        // strategy in step 5 and raises the quantity of every order from 2 on.
        Change::Reset(keyed("quantity", &[1, 2, 3, 4], vec![1.0; 4])),
        Change::Append(keyed("quantity", &[5], vec![1.0])),
    ]);
    assert_eq!(
        orders.column("quantity").unwrap().values,
        ColumnValues::F64(vec![1.0, 2.0, 3.0, 4.0, 5.0]),
        "the strategy rewrote the orders at 2, 3 and 4"
    );
    // The strategy got a reset of the fills in steps 2 and 5, the broker's first and its
    // reconnect, so the orders it added then go on as revises and the gate holds them back
    // (ADR 0037). The rewritten orders at 2 to 4 are revises too. Only 3 and 4 pass.
    assert_eq!(orders_passed(&shared.borrow()), [3, 4]);
    assert_eq!(
        link.arm_state(),
        Some(crate::ArmState::Armed),
        "a reset of the fills fed back doesn't touch the gate"
    );
}
