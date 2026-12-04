//! T12, the bar replay test of DESIGN §10: CSV bars go through a bar replay into the nodes of
//! T1 to T8, and the host moves the clock one bar at a time. Every node sees the bars as they
//! would arrive live, ends where a run on every bar at once does, goes back to what an earlier
//! time had when the clock moves back, and a replay of the journal repeats it all.

use crate::test_support::{describe, times};
use crate::{BacktestBroker, MaCross};
use achart_core::{
    ColumnSpec, ColumnType, Dataset, Graph, Node, NodeDescription, NodeError, NodeId, Recomputed,
    Timestamp,
};
use achart_indicators::{Ema, Sma};
use achart_sources::CsvBars;
use achart_transforms::{BarReplay, Resample, VolumeProfile};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

/// How many 1-minute bars the CSV holds: five hours, from midnight.
const BARS: i64 = 300;
/// A minute, in nanoseconds.
const MINUTE: i64 = 60_000_000_000;

/// The time of bar `n`, counted from 0.
fn bar_time(n: i64) -> Timestamp {
    Timestamp(n * MINUTE)
}

/// [`BARS`] bars from 1970-01-01 00:00 whose closes zigzag between 80 and 120 every 40 minutes,
/// so the averages cross several times.
fn csv() -> String {
    let mut text = String::from("time,open,high,low,close,volume\n");
    let mut previous: f64 = 100.0;
    for n in 0..BARS {
        let step = f64::from(u8::try_from(n % 40).unwrap());
        let close = 80.0 + (step - 20.0).abs() * 2.0;
        let (high, low) = (previous.max(close) + 1.0, previous.min(close) - 1.0);
        writeln!(
            text,
            "1970-01-01T{:02}:{:02},{previous},{high},{low},{close},{}",
            n / 60,
            n % 60,
            100 + n
        )
        .unwrap();
        previous = close;
    }
    text
}

/// The nodes of the replay, by the kind in their descriptions.
fn build(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let columns = ["open", "high", "low", "close", "volume"]
        .map(|name| ColumnSpec::new(name, ColumnType::F64))
        .to_vec();
    let node: Box<dyn Node> = match description.kind.as_str() {
        "csv" => Box::new(CsvBars::parse(&csv()).unwrap()),
        "replay" => Box::new(BarReplay::new(columns)),
        "five_minutes" => Box::new(Resample::new(5 * MINUTE).unwrap()),
        "fast" => Box::new(Recomputed::new(Sma::new("close", 5).unwrap())),
        "slow" => Box::new(Recomputed::new(Sma::new("close", 20).unwrap())),
        "ema_of_slow" => Box::new(Ema::new("sma", 10).unwrap()),
        "profile" => Box::new(Recomputed::new(VolumeProfile::new(5.0).unwrap())),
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

/// The kinds of the nodes, in the order they are added.
const KINDS: [&str; 9] = [
    "csv",
    "replay",
    "five_minutes",
    "fast",
    "slow",
    "ema_of_slow",
    "profile",
    "ma_cross",
    "broker",
];

/// The replay's graph, with every node's id in the order of [`KINDS`].
struct Replay {
    graph: Graph,
    nodes: [NodeId; 9],
}

impl Replay {
    fn new() -> Self {
        let mut graph = Graph::with_seed(12);
        let nodes = KINDS.map(|kind| {
            let description = describe(kind);
            graph.add_node(build(&description).unwrap(), description)
        });
        let [
            csv,
            replay,
            five_minutes,
            fast,
            slow,
            ema,
            profile,
            strategy,
            broker,
        ] = nodes;
        for (from, to) in [
            (csv.output(0), replay.input(0)),
            (replay.output(0), five_minutes.input(0)),
            (replay.output(0), fast.input(0)),
            (replay.output(0), slow.input(0)),
            (slow.output(0), ema.input(0)),
            (replay.output(0), profile.input(0)),
            (fast.output(0), strategy.input(0)),
            (slow.output(0), strategy.input(1)),
            (replay.output(0), broker.input(0)),
            (strategy.output(0), broker.input(1)),
        ] {
            graph.connect(from, to).unwrap();
        }
        graph.wake(csv);
        Self { graph, nodes }
    }

    /// Moves the clock to `now`, waking the bar replay as the host does.
    fn seek(&mut self, now: Timestamp) -> &mut Self {
        let [_, replay, ..] = self.nodes;
        self.graph.wake(replay);
        self.graph.step(now).unwrap();
        self
    }

    /// Every output of every node, in node order.
    fn outputs(&self) -> Vec<&Dataset> {
        let mut outputs = Vec::new();
        for node in self.nodes {
            let ports = (0..).map_while(|port| self.graph.output(node.output(port)));
            outputs.extend(ports);
        }
        outputs
    }

    /// The outputs of the nodes downstream of the bar replay, apart from the volume profile,
    /// which is keyed by price.
    fn downstream_timed_outputs(&self) -> Vec<&Dataset> {
        let [csv, _, _, _, _, _, profile, _, _] = self.nodes;
        let mut outputs = Vec::new();
        let downstream = self.nodes.into_iter().filter(|&node| node != csv);
        for node in downstream.filter(|&node| node != profile) {
            let ports = (0..).map_while(|port| self.graph.output(node.output(port)));
            outputs.extend(ports);
        }
        outputs
    }
}

#[test]
fn stepping_bar_by_bar_ends_where_every_bar_at_once_does() {
    let mut stepped = Replay::new();
    for n in 0..BARS {
        stepped.seek(bar_time(n));
    }
    let mut at_once = Replay::new();
    at_once.seek(bar_time(BARS - 1));
    let [.., broker] = stepped.nodes;
    let fills = stepped.graph.output(broker.output(0)).unwrap();
    assert!(
        fills.row_count() >= 4,
        "the closes should cross a few times, got {} fills",
        fills.row_count()
    );
    assert_eq!(stepped.outputs(), at_once.outputs());
    assert_eq!(stepped.graph.outputs_hash(), at_once.graph.outputs_hash());
}

#[test]
fn no_node_sees_a_bar_before_the_clock_reaches_it() {
    let mut replay = Replay::new();
    for n in 0..BARS {
        let now = bar_time(n);
        replay.seek(now);
        for output in replay.downstream_timed_outputs() {
            let last = times(output).last().copied();
            assert!(last <= Some(now.0), "at {now:?}, a row at {last:?}");
        }
        let [_, shown, ..] = replay.nodes;
        let shown = replay.graph.output(shown.output(0)).unwrap();
        assert_eq!(
            times(shown).last(),
            Some(&now.0),
            "bar {n} shows at its time"
        );
    }
}

#[test]
fn moving_the_clock_back_gives_the_outputs_that_time_had() {
    let mut replay = Replay::new();
    let mut hashes = Vec::new();
    for n in 0..BARS {
        hashes.push(replay.seek(bar_time(n)).graph.outputs_hash());
    }
    for n in [150, 20, 0, 299] {
        let hash = replay.seek(bar_time(n)).graph.outputs_hash();
        assert_eq!(
            Some(&hash),
            hashes.get(usize::try_from(n).unwrap()),
            "bar {n}"
        );
    }
}

#[test]
fn a_replay_of_the_journal_gives_the_same_outputs() {
    let mut recorded = Replay::new();
    for n in (0..BARS).chain([100, 40]).chain(200..BARS) {
        recorded.seek(bar_time(n));
    }
    let journal = recorded.graph.journal();
    let mut replayed = Graph::with_seed(journal.seed);
    let mut factory = build;
    for step in &journal.steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(replayed.outputs_hash(), recorded.graph.outputs_hash());
}

#[test]
fn the_source_is_journaled_and_the_replay_runs_again() {
    let mut replay = Replay::new();
    replay.seek(bar_time(10));
    let [csv, shown, ..] = replay.nodes;
    let journal = replay.graph.journal();
    let entries: Vec<NodeId> = journal
        .steps
        .iter()
        .flat_map(|step| step.entries.iter().map(|entry| entry.node))
        .collect();
    assert_eq!(
        entries,
        vec![csv],
        "only the CSV source's answers are recorded"
    );
    assert!(
        replay.graph.output(shown.output(0)).is_some(),
        "the replay ran"
    );
}

#[test]
fn the_csv_parses_to_every_bar() {
    let bars = CsvBars::parse(&csv()).unwrap();
    let times = times(bars.bars());
    assert_eq!(times.len(), usize::try_from(BARS).unwrap());
    assert_eq!(times.last(), Some(&bar_time(BARS - 1).0));
    assert_eq!(
        vec![0, MINUTE],
        times.into_iter().take(2).collect::<Vec<_>>()
    );
}
