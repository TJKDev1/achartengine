//! T12, the bar replay test of DESIGN §10: CSV bars go through a bar replay into the nodes of
//! T1 to T8, and the host moves the clock one bar at a time. Every node sees the bars as they
//! would arrive live, ends where a run on every bar at once does, goes back to what an earlier
//! time had when the clock moves back, and a replay of the journal repeats it all.

use crate::schemas::orders_schema;
use crate::test_support::{describe, times};
use crate::{BacktestBroker, MaCross};
use achart_core::{
    Change, ColumnSpec, ColumnType, Context, Dataset, Graph, Input, Node, NodeDescription,
    NodeError, NodeId, Recomputed, Schema, Timestamp,
};
use achart_indicators::{Ema, Sma};
use achart_sources::CsvBars;
use achart_transforms::{BarReplay, Resample, VolumeProfile};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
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
        // 120 at the start of each 40 minutes, down to 80 after 20 and back up.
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
        // An SMA's output column is `sma`.
        "ema_of_slow" => Box::new(Ema::new("sma", 10).unwrap()),
        "profile" => Box::new(Recomputed::new(VolumeProfile::new(5.0).unwrap())),
        // Trades one unit on the crossings of the fast and the slow `sma`.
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

/// The nodes of the replay's graph.
#[derive(Clone, Copy)]
struct Nodes {
    csv: NodeId,
    replay: NodeId,
    five_minutes: NodeId,
    fast: NodeId,
    slow: NodeId,
    ema_of_slow: NodeId,
    profile: NodeId,
    ma_cross: NodeId,
    broker: NodeId,
}

impl Nodes {
    /// Every node, in the order they were added.
    fn all(self) -> [NodeId; 9] {
        [
            self.csv,
            self.replay,
            self.five_minutes,
            self.fast,
            self.slow,
            self.ema_of_slow,
            self.profile,
            self.ma_cross,
            self.broker,
        ]
    }
}

/// The replay's graph and its nodes.
struct Replay {
    graph: Graph,
    nodes: Nodes,
}

impl Replay {
    fn new() -> Self {
        let mut graph = Graph::with_seed(12);
        let mut add = |kind| {
            let description = describe(kind);
            graph.add_node(build(&description).unwrap(), description)
        };
        let nodes = Nodes {
            csv: add("csv"),
            replay: add("replay"),
            five_minutes: add("five_minutes"),
            fast: add("fast"),
            slow: add("slow"),
            ema_of_slow: add("ema_of_slow"),
            profile: add("profile"),
            ma_cross: add("ma_cross"),
            broker: add("broker"),
        };
        let replay = nodes.replay.output(0);
        for (from, to) in [
            (nodes.csv.output(0), nodes.replay.input(0)),
            (replay, nodes.five_minutes.input(0)),
            (replay, nodes.fast.input(0)),
            (replay, nodes.slow.input(0)),
            (nodes.slow.output(0), nodes.ema_of_slow.input(0)),
            (replay, nodes.profile.input(0)),
            (nodes.fast.output(0), nodes.ma_cross.input(0)),
            (nodes.slow.output(0), nodes.ma_cross.input(1)),
            (replay, nodes.broker.input(0)),
            (nodes.ma_cross.output(0), nodes.broker.input(1)),
        ] {
            graph.connect(from, to).unwrap();
        }
        graph.wake(nodes.csv);
        Self { graph, nodes }
    }

    /// Moves the clock to `now`, waking the bar replay as the host does.
    fn seek(&mut self, now: Timestamp) -> &mut Self {
        self.graph.wake(self.nodes.replay);
        self.graph.step(now).unwrap();
        self
    }

    /// The datasets on every output of `nodes`, in order.
    fn outputs_of(&self, nodes: &[NodeId]) -> Vec<&Dataset> {
        nodes
            .iter()
            .flat_map(|node| (0..).map_while(|port| self.graph.output(node.output(port))))
            .collect()
    }

    /// The outputs of the nodes downstream of the bar replay, apart from the volume profile,
    /// which is keyed by price.
    fn downstream_timed_outputs(&self) -> Vec<&Dataset> {
        let Nodes {
            replay,
            five_minutes,
            fast,
            slow,
            ema_of_slow,
            ma_cross,
            broker,
            ..
        } = self.nodes;
        self.outputs_of(&[
            replay,
            five_minutes,
            fast,
            slow,
            ema_of_slow,
            ma_cross,
            broker,
        ])
    }

    /// The dataset on `node`'s first output.
    fn output(&self, node: NodeId) -> &Dataset {
        self.graph.output(node.output(0)).unwrap()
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
    let fills = stepped.output(stepped.nodes.broker);
    assert!(
        fills.row_count() >= 4,
        "the closes should cross a few times, got {} fills",
        fills.row_count()
    );
    assert_eq!(
        stepped.outputs_of(&stepped.nodes.all()),
        at_once.outputs_of(&at_once.nodes.all())
    );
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
        let shown = replay.output(replay.nodes.replay);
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
fn only_the_source_is_journaled() {
    let mut replay = Replay::new();
    replay.seek(bar_time(10));
    let journal = replay.graph.journal();
    let entries: Vec<NodeId> = journal
        .steps
        .iter()
        .flat_map(|step| step.entries.iter().map(|entry| entry.node))
        .collect();
    assert_eq!(
        entries,
        vec![replay.nodes.csv],
        "the bar replay runs again in a replay of the journal"
    );
}

/// Keeps every change it gets on its orders input, where a live broker would be.
#[derive(Debug)]
struct OrdersProbe(Rc<RefCell<Vec<Change>>>);

impl Node for OrdersProbe {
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
        for input in inputs {
            self.0.borrow_mut().extend_from_slice(input.changes);
        }
        Ok(Vec::new())
    }
}

/// The bars a replay reaches are history, so the strategy's orders on them never arrive as an
/// append, which a live broker's gate would pass and the alert sink would fire for (ADR 0037).
#[test]
fn a_replays_orders_never_arrive_as_an_append() {
    let mut replay = Replay::new();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let probe = replay
        .graph
        .add_node(Box::new(OrdersProbe(Rc::clone(&seen))), describe("probe"));
    replay
        .graph
        .connect(replay.nodes.ma_cross.output(0), probe.input(0))
        .unwrap();
    for n in 0..BARS {
        replay.seek(bar_time(n));
    }
    assert!(
        replay.output(replay.nodes.ma_cross).row_count() > 1,
        "the strategy traded"
    );
    let appends = seen
        .borrow()
        .iter()
        .filter(|change| matches!(change, Change::Append(_)))
        .count();
    assert_eq!(appends, 0, "no order arrived as an append");
}

/// Guards the bars the other tests rely on.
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
