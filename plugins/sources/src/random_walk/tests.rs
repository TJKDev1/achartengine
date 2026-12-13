use super::RandomWalk;
use crate::bars_schema;
use achart_core::{
    Change, ColumnValues, Context, Dataset, Graph, Input, Node, NodeDescription, NodeError, NodeId,
    RunError, Schema, Timestamp,
};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A description for a node the test builds itself. Nothing builds it again from this.
fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

fn numbers(bars: &Dataset, column: &str) -> Vec<f64> {
    match bars.column(column).map(|column| &column.values) {
        Some(ColumnValues::F64(values)) => values.clone(),
        other => panic!("expected f64 {column}, got {other:?}"),
    }
}

fn describe_walk() -> NodeDescription {
    NodeDescription {
        kind: "walk".to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// Builds a walk from 100 with volatility 0.1, whatever the description.
#[expect(
    clippy::unnecessary_wraps,
    reason = "it's a NodeFactory, which returns a Result"
)]
fn build_walk(_: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    Ok(Box::new(RandomWalk::new(100.0, 0.1).unwrap()))
}

/// A graph with seed `seed` holding one walk from 100 with volatility 0.1, stepped at times
/// 1 to `bars`.
fn run_walk(seed: u64, bars: i64) -> (Graph, NodeId) {
    let mut graph = Graph::with_seed(seed);
    let walk = graph
        .add_described(describe_walk(), &mut build_walk)
        .unwrap();
    for time in 1..=bars {
        graph.wake(walk);
        graph.step(Timestamp(time)).unwrap();
    }
    (graph, walk)
}

#[test]
fn start_and_volatility_are_checked() {
    let cases = [
        (100.0, 0.1, true),
        (100.0, 0.0, true),
        (100.0, 0.999, true),
        (100.0, 1.0, false),
        (100.0, -0.1, false),
        (100.0, f64::NAN, false),
        (0.0, 0.1, false),
        (-1.0, 0.1, false),
        (f64::INFINITY, 0.1, false),
        (f64::NAN, 0.1, false),
    ];
    for (start, volatility, valid) in cases {
        assert_eq!(
            RandomWalk::new(start, volatility).is_some(),
            valid,
            "start {start}, volatility {volatility}"
        );
    }
}

#[test]
fn each_bar_opens_at_the_last_close_and_stays_in_bounds() {
    let (graph, walk) = run_walk(7, 50);
    let bars = graph.output(walk.output(0)).unwrap();
    assert_eq!(bars.row_count(), 50, "one bar per step");
    let [open, high, low, close, volume] =
        ["open", "high", "low", "close", "volume"].map(|column| numbers(bars, column));
    assert_eq!(open[0], 100.0, "the first bar opens at the start");
    for i in 0..50 {
        if i > 0 {
            assert_eq!(open[i], close[i - 1], "bar {i} opens at the last close");
        }
        let body = (open[i].min(close[i]), open[i].max(close[i]));
        assert!(
            (close[i] - open[i]).abs() <= open[i] * 0.1,
            "bar {i} moves at most the volatility"
        );
        assert!(
            high[i] >= body.1 && high[i] <= body.1 * 1.05,
            "bar {i}'s high"
        );
        assert!(low[i] <= body.0 && low[i] >= body.0 * 0.95, "bar {i}'s low");
        assert!(
            (500.0..1500.0).contains(&volume[i]),
            "bar {i}'s volume {}",
            volume[i]
        );
    }
    let moves = close.iter().zip(&open).filter(|(c, o)| c != o).count();
    assert!(moves > 40, "the price moves: {moves} of 50 bars");
}

#[test]
fn bars_are_appended_at_the_steps_time() {
    let (graph, walk) = run_walk(7, 3);
    let steps = &graph.journal().steps;
    assert!(
        steps.iter().all(|step| step.entries.is_empty()),
        "the walk isn't journaled"
    );
    let bars = graph.output(walk.output(0)).unwrap();
    assert_eq!(
        bars.column("time").map(|column| &column.values),
        Some(&ColumnValues::Timestamp(vec![
            Timestamp(1),
            Timestamp(2),
            Timestamp(3)
        ])),
        "times"
    );
    assert_eq!(bars.schema(), bars_schema(), "the schema");
    let node = RandomWalk::new(100.0, 0.1).unwrap();
    assert_eq!(node.outputs(), [bars_schema()], "the declared outputs");
}

/// Pins the bars, so a change to how they are drawn from the random numbers shows up here.
#[test]
fn the_first_bars_for_seed_7() {
    let (graph, walk) = run_walk(7, 2);
    let bars = graph.output(walk.output(0)).unwrap();
    let columns = ["open", "high", "low", "close", "volume"].map(|column| numbers(bars, column));
    let expected = [
        [100.0, 103.110_294_988_377_85],
        [108.145_695_245_759_97, 105.954_338_826_649_35],
        [97.320_893_937_087_9, 100.342_191_245_763_69],
        [103.110_294_988_377_85, 101.057_518_680_942_92],
        [1_113.534_919_276_359_2, 1_335.339_688_411_415_9],
    ];
    assert_eq!(columns, expected, "open, high, low, close and volume");
}

#[test]
fn the_seed_decides_the_bars() {
    let hash = |seed| run_walk(seed, 20).0.outputs_hash();
    assert_eq!(hash(7), hash(7), "same seed");
    assert_ne!(hash(7), hash(8), "different seeds");
}

#[test]
fn a_replay_runs_the_walk_again() {
    let (graph, _) = run_walk(7, 20);
    let mut replay = Graph::with_seed(7);
    for step in &graph.journal().steps {
        replay.replay(step, &mut build_walk).unwrap();
    }
    assert_eq!(replay.outputs_hash(), graph.outputs_hash(), "same bars");
}

#[test]
fn an_overflowing_price_fails_the_update() {
    let mut graph = Graph::with_seed(7);
    let walk = graph.add_node(
        Box::new(RandomWalk::new(f64::MAX, 0.5).unwrap()),
        describe("walk"),
    );
    graph.wake(walk);
    assert_eq!(
        graph.step(Timestamp(1)),
        Err(vec![RunError::Node {
            node: walk,
            error: NodeError {
                message: format!("the price overflowed after {}", f64::MAX),
            },
        }]),
        "a walk from the largest f64"
    );
    assert_eq!(graph.output(walk.output(0)), None, "no bar added");
}

#[test]
fn time_must_move_forward() {
    let (mut graph, walk) = run_walk(7, 2);
    let before = graph.output(walk.output(0)).cloned();
    graph.wake(walk);
    assert_eq!(
        graph.step(Timestamp(2)),
        Err(vec![RunError::Node {
            node: walk,
            error: NodeError {
                message: "a new bar needs a time after the last one (2), got 2".to_owned(),
            },
        }]),
        "a step at the last bar's time"
    );
    assert_eq!(
        graph.output(walk.output(0)).cloned(),
        before,
        "no bar added"
    );
}

/// Records the changes it gets on its one input, one list per update.
#[derive(Debug, Default)]
struct Probe {
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl Node for Probe {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let changes = inputs
            .iter()
            .flat_map(|input| input.changes.iter().cloned());
        self.seen.borrow_mut().push(changes.collect());
        Ok(Vec::new())
    }
}

#[test]
fn after_a_failure_it_resets_to_every_bar_so_far() {
    let mut graph = Graph::with_seed(7);
    let walk = graph.add_node(
        Box::new(RandomWalk::new(100.0, 0.1).unwrap()),
        describe("walk"),
    );
    let probe = Probe::default();
    let seen = Rc::clone(&probe.seen);
    let probe = graph.add_node(Box::new(probe), describe("probe"));
    graph.connect(walk.output(0), probe.input(0)).unwrap();
    for time in [1, 2] {
        graph.wake(walk);
        graph.step(Timestamp(time)).unwrap();
    }
    graph.wake(walk);
    graph.step(Timestamp(2)).unwrap_err();

    graph.wake(walk);
    graph.step(Timestamp(3)).unwrap();
    let bars = graph.output(walk.output(0)).unwrap();
    assert_eq!(
        bars.row_count(),
        3,
        "the bars before the failure, and the new one"
    );
    let seen = seen.borrow();
    assert!(
        matches!(seen[1].as_slice(), [Change::Append(_)]),
        "before the failure, bars are appended: {:?}",
        seen[1]
    );
    assert_eq!(
        seen.last().unwrap(),
        &vec![Change::Reset(bars.clone())],
        "after it, one reset"
    );
}
