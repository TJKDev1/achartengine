//! A strategy that reads its own fills (ADR 0042, ADR 0049): `LimitDip` trades a random walk
//! through a backtest broker whose fills reach it over a feedback edge. It rests buys, cancels
//! the stale ones, protects what it holds with a stop-loss and takes its profit, runs the same
//! every time on the same seed, replays from its journal, and given the whole history at once
//! settles on the orders it places bar by bar.

use crate::test_support::{describe, times, timestamps, values};
use crate::{BacktestBroker, LimitDip, LimitDipSettings};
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
const SETTINGS: LimitDipSettings = LimitDipSettings {
    dip: 0.005,
    target: 0.01,
    stop_loss: 0.01,
    patience: 3,
    quantity: 1.0,
};

/// The nodes of the backtest, by the kind in their descriptions.
fn build(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let node: Box<dyn Node> = match description.kind.as_str() {
        "random_walk" => Box::new(RandomWalk::new(100.0, 0.02).unwrap()),
        "limit_dip" => Box::new(Recomputed::new(LimitDip::new(SETTINGS).unwrap())),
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

    /// The order rows as `(time, quantity, limit, stop, cancels)`.
    fn orders(&self) -> Vec<OrderRow> {
        let orders = self.output(self.strategy, 0);
        let cancels = orders.column("cancels").unwrap();
        let cancelled = timestamps(orders, "cancels")
            .into_iter()
            .enumerate()
            .map(|(row, order)| cancels.is_valid(row).then_some(order));
        let prices = values(orders, "limit")
            .into_iter()
            .zip(values(orders, "stop"));
        times(orders)
            .into_iter()
            .zip(values(orders, "quantity"))
            .zip(prices.zip(cancelled))
            .map(|((time, quantity), ((limit, stop), cancels))| OrderRow {
                time,
                quantity,
                limit,
                stop,
                cancels,
            })
            .collect()
    }

    /// The broker's rows.
    fn answers(&self) -> Vec<Answer> {
        let fills = self.output(self.broker, 0);
        let quantities = values(fills, "quantity").into_iter().map(Option::unwrap);
        let remaining = values(fills, "remaining").into_iter().map(Option::unwrap);
        times(fills)
            .into_iter()
            .zip(timestamps(fills, "order"))
            .zip(quantities.zip(values(fills, "price")))
            .zip(remaining)
            .map(|(((time, order), (quantity, price)), remaining)| Answer {
                time,
                order,
                quantity,
                price,
                remaining,
            })
            .collect()
    }
}

/// A row of the strategy's orders.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OrderRow {
    time: i64,
    quantity: Option<f64>,
    limit: Option<f64>,
    stop: Option<f64>,
    cancels: Option<i64>,
}

/// A row of the broker's fills.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Answer {
    time: i64,
    order: i64,
    quantity: f64,
    price: Option<f64>,
    remaining: f64,
}

impl Answer {
    /// Whether the row sells, filling an order of `orders` that `kind` picks.
    fn sells_by(&self, orders: &[OrderRow], kind: fn(&OrderRow) -> bool) -> bool {
        self.quantity < 0.0
            && orders
                .iter()
                .any(|order| order.time == self.order && kind(order))
    }
}

#[test]
fn the_strategy_rests_cancels_and_stops_its_losses() {
    let backtest = Backtest::walk(7).run();
    let orders = backtest.orders();
    let answers = backtest.answers();
    let count = |what: fn(&OrderRow) -> bool| orders.iter().filter(|row| what(row)).count();
    let cancels = count(|row| row.cancels.is_some());
    let stops = count(|row| row.stop.is_some());
    let stopped_out = answers
        .iter()
        .filter(|answer| answer.sells_by(&orders, |order| order.stop.is_some()))
        .count();
    let profits = answers
        .iter()
        .filter(|answer| answer.sells_by(&orders, |order| order.limit.is_some()))
        .count();
    let rested = answers
        .iter()
        .filter(|answer| answer.remaining != 0.0)
        .count();
    assert!(
        cancels >= 3 && stops >= 3 && stopped_out >= 2 && rested >= 3 && profits >= 2,
        "the walk should give each: {cancels} cancels, {stops} stops, {stopped_out} stopped out, \
         {rested} rests, {profits} profits taken"
    );
    let positions = values(backtest.output(backtest.broker, 1), "position");
    assert!(
        positions.iter().flatten().all(|&held| held >= 0.0),
        "it never sells more than it holds"
    );
}

#[test]
fn each_order_waits_for_the_last_to_close_and_each_cancel_names_it() {
    let backtest = Backtest::walk(7).run();
    let orders = backtest.orders();
    let answers = backtest.answers();
    for (row, order) in orders.iter().enumerate().skip(1) {
        let closed_before = |time: i64| {
            answers.iter().any(|answer| {
                answer.order == time && answer.remaining == 0.0 && answer.time < order.time
            })
        };
        let last_placed = orders[..row]
            .iter()
            .rev()
            .find(|row| row.cancels.is_none())
            .expect("the first row places an order");
        match order.cancels {
            Some(cancelled) => {
                assert_eq!(
                    cancelled, last_placed.time,
                    "{order:?} cancels the order out"
                );
                assert!(!closed_before(cancelled), "{order:?}: it was still out");
            }
            None => assert!(
                closed_before(last_placed.time),
                "{order:?} comes after {last_placed:?} closed"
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
    // The broker answers an order in the step after the strategy placed it, and the strategy
    // places its next order only once the last one closed, so the bound is the number of
    // orders and a few more.
    for minute in 1..=STEPS {
        at_once.graph.step(Timestamp(minute)).unwrap();
        steps += 1;
        if !at_once.graph.feedback_waiting() {
            break;
        }
    }
    assert!(!at_once.graph.feedback_waiting(), "it settled");
    let placed = stepped
        .orders()
        .iter()
        .filter(|row| row.cancels.is_none())
        .count();
    assert!(
        steps > placed,
        "a step at least for each of {placed} orders placed: {steps} steps"
    );
    assert_eq!(at_once.orders(), stepped.orders());
    assert_eq!(at_once.answers(), stepped.answers());
}
