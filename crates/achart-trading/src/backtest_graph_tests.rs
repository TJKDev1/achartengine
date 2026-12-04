//! T8, the strategy and broker test of DESIGN §10: an MA-cross strategy trading through a
//! backtest broker gives the same outputs every time it runs on the same seed, and a replay of
//! its journal gives them too.

use crate::test_support::{describe, recompute, values};
use crate::{BacktestBroker, MaCross};
use achart_core::{
    Dataset, Graph, Node, NodeDescription, NodeError, NodeId, Recomputed, Timestamp,
};
use achart_indicators::Sma;
use achart_sources::RandomWalk;
use alloc::boxed::Box;
use alloc::format;

const STEPS: i64 = 300;
/// A minute, in nanoseconds.
const MINUTE: i64 = 60_000_000_000;

/// The nodes of the backtest, by the kind in their descriptions.
fn build(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let node: Box<dyn Node> = match description.kind.as_str() {
        "random_walk" => Box::new(RandomWalk::new(100.0, 0.02).unwrap()),
        "fast" => Box::new(Recomputed::new(Sma::new("close", 5).unwrap())),
        "slow" => Box::new(Recomputed::new(Sma::new("close", 20).unwrap())),
        "ma_cross" => Box::new(Recomputed::new(MaCross::new("sma", "sma", 1.0).unwrap())),
        "broker" => Box::new(Recomputed::new(BacktestBroker::new())),
        other => {
            return Err(NodeError {
                message: format!("no node kind {other}"),
            });
        }
    };
    Ok(node)
}

/// The backtest's graph, with the ids of the walk, the strategy and the broker.
struct Backtest {
    graph: Graph,
    walk: NodeId,
    strategy: NodeId,
    broker: NodeId,
}

impl Backtest {
    fn new(seed: u64) -> Self {
        let mut graph = Graph::with_seed(seed);
        let mut add = |kind| {
            let description = describe(kind);
            graph.add_node(build(&description).unwrap(), description)
        };
        let [walk, fast, slow, strategy, broker] =
            ["random_walk", "fast", "slow", "ma_cross", "broker"].map(&mut add);
        for (from, to) in [
            (walk.output(0), fast.input(0)),
            (walk.output(0), slow.input(0)),
            (fast.output(0), strategy.input(0)),
            (slow.output(0), strategy.input(1)),
            (walk.output(0), broker.input(0)),
            (strategy.output(0), broker.input(1)),
        ] {
            graph.connect(from, to).unwrap();
        }
        Self {
            graph,
            walk,
            strategy,
            broker,
        }
    }

    /// Runs a bar a minute for [`STEPS`] minutes.
    fn run(mut self) -> Self {
        for minute in 1..=STEPS {
            self.graph.wake(self.walk);
            self.graph.step(Timestamp(minute * MINUTE)).unwrap();
        }
        self
    }

    fn output(&self, node: NodeId, port: usize) -> &Dataset {
        self.graph.output(node.output(port)).unwrap()
    }
}

#[test]
fn the_same_seed_gives_the_same_trades() {
    let first = Backtest::new(7).run();
    let second = Backtest::new(7).run();
    let fills = first.output(first.broker, 0);
    assert!(
        fills.row_count() >= 4,
        "the walk should cross a few times, got {} fills",
        fills.row_count()
    );
    assert_eq!(fills, second.output(second.broker, 0));
    assert_eq!(first.graph.outputs_hash(), second.graph.outputs_hash());
    let other = Backtest::new(8).run();
    assert_ne!(
        first.graph.outputs_hash(),
        other.graph.outputs_hash(),
        "another seed walks elsewhere"
    );
}

#[test]
fn a_replay_of_the_journal_gives_the_same_outputs() {
    let recorded = Backtest::new(7).run();
    let journal = recorded.graph.journal();
    let mut replayed = Graph::with_seed(journal.seed);
    let mut factory = build;
    for step in &journal.steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(replayed.outputs_hash(), recorded.graph.outputs_hash());
}

#[test]
fn an_incremental_run_matches_one_recompute() {
    let backtest = Backtest::new(7).run();
    let bars = backtest.output(backtest.walk, 0);
    let orders = backtest.output(backtest.strategy, 0);
    let all_at_once = recompute(&mut BacktestBroker::new(), &[bars, orders]);
    assert_eq!(
        [
            backtest.output(backtest.broker, 0),
            backtest.output(backtest.broker, 1)
        ],
        [&all_at_once[0], &all_at_once[1]]
    );
}

#[test]
fn the_strategy_is_long_or_flat() {
    let backtest = Backtest::new(7).run();
    let positions = values(backtest.output(backtest.broker, 1), "position");
    assert!(
        positions
            .iter()
            .all(|&position| position == Some(0.0) || position == Some(1.0)),
        "positions {positions:?}"
    );
    assert!(positions.contains(&Some(1.0)), "it bought at some point");
}
