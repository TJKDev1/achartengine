//! A strategy that reads its own fills (ADR 0042): `LimitDip` trades a random walk through a
//! backtest broker whose fills reach it over a feedback edge. It reacts to fills and refusals,
//! runs the same every time on the same seed, replays from its journal, and given the whole
//! history at once settles on the orders it places bar by bar.

use crate::test_support::{describe, times, timestamps, values};
use crate::{BacktestBroker, LimitDip};
use achart_core::{
    Change, Context, Dataset, Graph, Input, Node, NodeDescription, NodeError, NodeId, Recomputed,
    Schema, Timestamp,
};
use achart_sources::RandomWalk;
use alloc::boxed::Box;
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

const STEPS: i64 = 300;
/// A minute, in nanoseconds.
const MINUTE: i64 = 60_000_000_000;
const DIP: f64 = 0.005;
const TARGET: f64 = 0.005;

/// The nodes of the backtest, by the kind in their descriptions.
fn build(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let node: Box<dyn Node> = match description.kind.as_str() {
        "random_walk" => Box::new(RandomWalk::new(100.0, 0.02).unwrap()),
        "limit_dip" => Box::new(Recomputed::new(LimitDip::new(DIP, TARGET, 1.0).unwrap())),
        "broker" => Box::new(Recomputed::new(BacktestBroker::new())),
        other => {
            return Err(NodeError {
                message: format!("no node kind {other}"),
            });
        }
    };
    Ok(node)
}

/// A source that sends `bars` as one reset in its first update, and nothing after.
#[derive(Debug)]
struct History {
    bars: Dataset,
}

impl Node for History {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.bars.schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let changes = if context.starting_over() {
            vec![Change::Reset(self.bars.clone())]
        } else {
            Vec::new()
        };
        Ok(vec![changes])
    }
}

/// `bars → strategy → broker`, with the bars into the broker too and its fills fed back into
/// the strategy.
struct Backtest {
    graph: Graph,
    bars: NodeId,
    strategy: NodeId,
    broker: NodeId,
}

impl Backtest {
    /// The backtest on a random walk seeded with `seed`.
    fn walk(seed: u64) -> Self {
        let mut graph = Graph::with_seed(seed);
        let description = describe("random_walk");
        let bars = graph.add_node(build(&description).unwrap(), description);
        Self::wire(graph, bars)
    }

    /// The backtest on `bars`, sent in one step.
    fn history(bars: &Dataset) -> Self {
        let mut graph = Graph::new();
        let node = History { bars: bars.clone() };
        let bars = graph.add_node(Box::new(node), describe("history"));
        Self::wire(graph, bars)
    }

    fn wire(mut graph: Graph, bars: NodeId) -> Self {
        let mut add = |kind| {
            let description = describe(kind);
            graph.add_node(build(&description).unwrap(), description)
        };
        let [strategy, broker] = ["limit_dip", "broker"].map(&mut add);
        graph.connect(bars.output(0), strategy.input(0)).unwrap();
        graph.connect(bars.output(0), broker.input(0)).unwrap();
        graph.connect(strategy.output(0), broker.input(1)).unwrap();
        graph
            .connect_feedback(broker.output(0), strategy.input(1))
            .unwrap();
        Self {
            graph,
            bars,
            strategy,
            broker,
        }
    }

    /// Runs a bar a minute for [`STEPS`] minutes.
    fn run(mut self) -> Self {
        for minute in 1..=STEPS {
            self.graph.wake(self.bars);
            self.graph.step(Timestamp(minute * MINUTE)).unwrap();
        }
        self
    }

    fn output(&self, node: NodeId, port: usize) -> &Dataset {
        self.graph.output(node.output(port)).unwrap()
    }

    /// The orders as `(time, quantity, limit)`.
    fn orders(&self) -> Vec<(i64, f64, f64)> {
        let orders = self.output(self.strategy, 0);
        let quantities = values(orders, "quantity").into_iter().map(Option::unwrap);
        let limits = values(orders, "limit").into_iter().map(Option::unwrap);
        times(orders)
            .into_iter()
            .zip(quantities.zip(limits))
            .map(|(time, (quantity, limit))| (time, quantity, limit))
            .collect()
    }

    /// The broker's answers as `(time, order, quantity, price)`.
    fn answers(&self) -> Vec<(i64, i64, f64, Option<f64>)> {
        let fills = self.output(self.broker, 0);
        let quantities = values(fills, "quantity").into_iter().map(Option::unwrap);
        times(fills)
            .into_iter()
            .zip(timestamps(fills, "order"))
            .zip(quantities.zip(values(fills, "price")))
            .map(|((time, order), (quantity, price))| (time, order, quantity, price))
            .collect()
    }
}

#[test]
fn the_strategy_reacts_to_its_fills_and_refusals() {
    let backtest = Backtest::walk(7).run();
    let orders = backtest.orders();
    let answers = backtest.answers();
    let refusals = answers.iter().filter(|answer| answer.2 == 0.0).count();
    let fills = answers.len() - refusals;
    assert!(
        refusals >= 3 && fills >= 3,
        "the walk should give both: {refusals} refusals, {fills} fills"
    );
    for pair in orders.windows(2).zip(&answers) {
        let ([before, after], &(answered, order, quantity, price)) = pair else {
            panic!("windows of two");
        };
        assert_eq!(order, before.0, "the broker answers the orders in turn");
        assert!(
            after.0 > answered,
            "{after:?} comes after the answer to {before:?} at {answered}"
        );
        match price {
            Some(paid) if quantity > 0.0 => assert_eq!(
                (after.1, after.2),
                (-quantity, paid * (1.0 + TARGET)),
                "a filled buy is sold at the target"
            ),
            Some(_) => assert!(
                after.1 > 0.0,
                "a filled sell is followed by a buy: {after:?}"
            ),
            None => assert_eq!(
                after.1 > 0.0,
                before.1 > 0.0,
                "a refused order is placed again on the same side: {before:?} then {after:?}"
            ),
        }
    }
}

#[test]
fn the_same_seed_gives_the_same_trades() {
    let first = Backtest::walk(7).run();
    let second = Backtest::walk(7).run();
    assert_eq!(first.answers(), second.answers());
    assert_eq!(first.graph.outputs_hash(), second.graph.outputs_hash());
    let other = Backtest::walk(8).run();
    assert_ne!(
        first.graph.outputs_hash(),
        other.graph.outputs_hash(),
        "another seed walks elsewhere"
    );
}

#[test]
fn a_replay_of_the_journal_gives_the_same_outputs() {
    let recorded = Backtest::walk(7).run();
    let journal = recorded.graph.journal();
    let mut replayed = Graph::with_seed(journal.seed);
    let mut factory = build;
    for step in &journal.steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(replayed.outputs_hash(), recorded.graph.outputs_hash());
    assert_eq!(
        replayed.output(recorded.strategy.output(0)),
        Some(recorded.output(recorded.strategy, 0)),
        "the orders"
    );
}

#[test]
fn history_in_one_step_settles_on_the_bar_by_bar_orders() {
    let stepped = Backtest::walk(7).run();
    let mut at_once = Backtest::history(stepped.output(stepped.bars, 0));
    let mut steps = 0;
    // Each step adds one order, so the bound is the number of orders and a few more.
    for minute in 1..=STEPS {
        at_once.graph.step(Timestamp(minute)).unwrap();
        steps += 1;
        if !at_once.graph.feedback_waiting() {
            break;
        }
    }
    assert!(!at_once.graph.feedback_waiting(), "it settled");
    assert!(
        steps > stepped.orders().len(),
        "one order a step: {steps} steps"
    );
    assert_eq!(at_once.orders(), stepped.orders());
    assert_eq!(at_once.answers(), stepped.answers());
}
