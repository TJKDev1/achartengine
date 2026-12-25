//! Tests of the clock, the nodes' random numbers, the journal and replays (#52), and the test
//! nodes and helpers that `edit_tests` uses too.

use super::{Context, Graph, Input, Node, NodeError, NodeId, ReplayError, RunError};
use crate::change::Change;
use crate::column::{Column, ColumnType, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::meta::{ColumnMeta, Licence, LicenceRule};
use crate::schema::{ColumnSpec, Schema};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// `t` and `close`, keyed by `t`.
pub(super) fn bars_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("t", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

pub(super) fn bar(t: Timestamp, close: f64) -> Dataset {
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![t])),
            Column::new("close", ColumnValues::F64(vec![close])),
        ],
        Some("t"),
    )
    .unwrap()
}

pub(super) fn closes(dataset: Option<&Dataset>) -> Vec<f64> {
    match dataset.and_then(|d| d.column("close")).map(|c| &c.values) {
        Some(ColumnValues::F64(values)) => values.clone(),
        other => panic!("expected f64 closes, got {other:?}"),
    }
}

/// A journaled source: a random walk with one bar per step, at the step's time.
///
/// It draws `draws` numbers per step and uses the last, so tests can make it draw more without
/// changing what it does with them. It fails on the steps listed in `fail_at`. Its copies
/// share one count of calls.
#[derive(Clone, Debug)]
pub(super) struct RandomWalk {
    last: Option<f64>,
    start: f64,
    draws: usize,
    fail_at: Vec<Timestamp>,
    /// The licence of its `close` column.
    licence: Licence,
    calls: Rc<Cell<usize>>,
}

impl RandomWalk {
    pub(super) fn new(start: f64) -> Self {
        Self {
            last: None,
            start,
            draws: 1,
            fail_at: Vec::new(),
            licence: Licence::default(),
            calls: Rc::default(),
        }
    }
}

impl Node for RandomWalk {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn journaled(&self) -> bool {
        true
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.calls.set(self.calls.get() + 1);
        let now = context.now();
        if self.fail_at.contains(&now) {
            return Err(NodeError {
                message: "feed dropped".to_owned(),
            });
        }
        let mut step = 0.0;
        for _ in 0..self.draws {
            step = context.rng().next_f64() - 0.5;
        }
        let close = self.last.unwrap_or(self.start) + step;
        let meta = ColumnMeta {
            licence: self.licence,
            ..ColumnMeta::default()
        };
        let columns = bar(now, close)
            .columns()
            .iter()
            .cloned()
            .map(|column| {
                if column.name == "close" {
                    column.with_meta(meta.clone())
                } else {
                    column
                }
            })
            .collect();
        let bar = Dataset::new(columns, Some("t")).unwrap();
        // A real feed would send its history again on a reset; this one has only the new bar.
        let change = if context.starting_over() {
            Change::Reset(bar)
        } else {
            Change::Append(bar)
        };
        self.last = Some(close);
        Ok(vec![vec![change]])
    }
}

/// Not journaled: resets its output to its input plus noise from its own random numbers, and
/// records the times it ran at.
#[derive(Debug, Default)]
pub(super) struct Jitter {
    times: Rc<RefCell<Vec<Timestamp>>>,
}

impl Node for Jitter {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.times.borrow_mut().push(context.now());
        let [input] = inputs else {
            panic!("Jitter has one input, got {}", inputs.len());
        };
        let jittered: Vec<f64> = closes(Some(input.dataset))
            .iter()
            .map(|close| close + context.rng().next_f64())
            .collect();
        let times = input.dataset.column("t").unwrap().values.clone();
        let output = Dataset::new(
            vec![
                Column::new("t", times),
                Column::new("close", ColumnValues::F64(jittered)),
            ],
            Some("t"),
        )
        .unwrap();
        Ok(vec![vec![Change::Reset(output)]])
    }
}

/// A description of the kind `kind`, with no settings.
pub(super) fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// A factory for this file's nodes: a `walk` is a copy of `walk`, and `jitter` and `orders`
/// are new.
pub(super) fn factory(
    walk: RandomWalk,
) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    move |description| match description.kind.as_str() {
        "walk" => Ok(Box::new(walk.clone())),
        "jitter" => Ok(Box::<Jitter>::default()),
        "orders" => Ok(Box::new(Orders)),
        other => Err(NodeError {
            message: format!("there is no {other} node"),
        }),
    }
}

/// `walk → Jitter`, seeded with `seed`. Returns the graph and the ids of the walk and the
/// jitter.
fn walk_and_jitter(seed: u64, walk: RandomWalk) -> (Graph, NodeId, NodeId) {
    let mut graph = Graph::with_seed(seed);
    let mut nodes = factory(walk);
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    (graph, walk, jitter)
}

/// Replays every step of `recorded`'s journal into an empty graph with its seed, building
/// walks from `walk`. Returns the graph and what each step returned.
pub(super) fn replay_all(
    recorded: &Graph,
    walk: RandomWalk,
) -> (Graph, Vec<Result<(), ReplayError>>) {
    let mut replayed = Graph::with_seed(recorded.journal().seed);
    let mut nodes = factory(walk);
    let results = recorded
        .journal()
        .steps
        .iter()
        .map(|step| replayed.replay(step, &mut nodes))
        .collect();
    (replayed, results)
}

/// Runs `steps` live steps at times 10, 20, 30, …, waking the source before each.
pub(super) fn run(graph: &mut Graph, source: NodeId, steps: i64) -> Vec<Result<(), Vec<RunError>>> {
    (1..=steps)
        .map(|step| {
            graph.wake(source);
            graph.step(Timestamp(step * 10))
        })
        .collect()
}

#[test]
fn nodes_read_the_steps_time() {
    let mut graph = Graph::new();
    let walk = graph.add_node(Box::new(RandomWalk::new(100.0)), describe("walk"));
    let jitter_node = Jitter::default();
    let times = Rc::clone(&jitter_node.times);
    let jitter = graph.add_node(Box::new(jitter_node), describe("jitter"));
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    run(&mut graph, walk, 3);
    assert_eq!(
        *times.borrow(),
        [Timestamp(10), Timestamp(20), Timestamp(30)],
        "the jitter's view of the time"
    );
    let bar_times = graph.output(walk.output(0)).unwrap().column("t").unwrap();
    assert_eq!(
        bar_times.values,
        ColumnValues::Timestamp(vec![Timestamp(10), Timestamp(20), Timestamp(30)]),
        "the walk stamps each bar with the step's time"
    );
}

#[test]
fn the_seed_decides_the_random_numbers() {
    let hash_after_run = |seed| {
        let (mut graph, walk, _) = walk_and_jitter(seed, RandomWalk::new(100.0));
        run(&mut graph, walk, 5);
        graph.outputs_hash()
    };
    assert_eq!(hash_after_run(1), hash_after_run(1), "same seed");
    assert_ne!(hash_after_run(1), hash_after_run(2), "other seed");
}

#[test]
fn a_nodes_random_numbers_dont_depend_on_other_nodes() {
    let second_walk = |first_draws| {
        let mut graph = Graph::new();
        let mut first_node = RandomWalk::new(100.0);
        first_node.draws = first_draws;
        let first = graph.add_node(Box::new(first_node), describe("first"));
        let second = graph.add_node(Box::new(RandomWalk::new(100.0)), describe("second"));
        for step in 1..=3 {
            graph.wake(first);
            graph.wake(second);
            graph.step(Timestamp(step)).unwrap();
        }
        closes(graph.output(second.output(0)))
    };
    assert_eq!(
        second_walk(1),
        second_walk(5),
        "the second walk's numbers when the first draws more of its own"
    );
}

#[test]
fn replays_give_the_same_outputs_without_calling_journaled_nodes() {
    let (mut recorded, walk, _) = walk_and_jitter(7, RandomWalk::new(100.0));
    run(&mut recorded, walk, 20);

    // A walk from another start would give other bars if the replay called it.
    let decoy = RandomWalk::new(5.0);
    let calls = Rc::clone(&decoy.calls);
    let (replayed, results) = replay_all(&recorded, decoy);

    assert!(results.iter().all(Result::is_ok), "every step replays");
    assert_eq!(calls.get(), 0, "the walk was never called");
    assert_eq!(
        replayed.outputs_hash(),
        recorded.outputs_hash(),
        "the same outputs"
    );
    assert_eq!(
        replayed.journal(),
        recorded.journal(),
        "a replay records the same journal"
    );
}

#[test]
fn replays_give_the_same_licences() {
    let mut walk = RandomWalk::new(100.0);
    walk.licence = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    let (mut recorded, source, jitter) = walk_and_jitter(7, walk.clone());
    run(&mut recorded, source, 3);
    let (replayed, _) = replay_all(&recorded, RandomWalk::new(100.0));
    for (name, node) in [("walk", source), ("jitter", jitter)] {
        assert_eq!(
            replayed.licence(node.output(0)),
            recorded.licence(node.output(0)),
            "{name}'s output"
        );
        assert_eq!(
            replayed.read_licence(node),
            recorded.read_licence(node),
            "{name}'s record"
        );
    }
    assert_eq!(
        replayed.licence(jitter.output(0)),
        Some(walk.licence),
        "the jitter's output, built without the walk's metadata"
    );
}

#[test]
fn replays_repeat_recorded_errors() {
    let mut walk = RandomWalk::new(100.0);
    walk.fail_at = vec![Timestamp(20)];
    let (mut recorded, source, _) = walk_and_jitter(0, walk);
    let live = run(&mut recorded, source, 3);
    let failed = Err(vec![RunError::Node {
        node: source,
        error: NodeError {
            message: "feed dropped".to_owned(),
        },
    }]);
    assert_eq!(live, [Ok(()), failed.clone(), Ok(())], "live");

    let (replayed, again) = replay_all(&recorded, RandomWalk::new(100.0));
    let live: Vec<_> = live
        .into_iter()
        .map(|r| r.map_err(ReplayError::Run))
        .collect();
    assert_eq!(again, live, "replayed");
    assert_eq!(
        replayed.outputs_hash(),
        recorded.outputs_hash(),
        "the same outputs"
    );
}

#[test]
fn steps_record_only_journaled_nodes() {
    let (mut graph, walk, _) = walk_and_jitter(3, RandomWalk::new(100.0));
    run(&mut graph, walk, 2);
    graph.step(Timestamp(25)).unwrap();
    let journal = graph.journal();
    assert_eq!(journal.seed, 3, "seed");
    let recorded: Vec<(Timestamp, Vec<NodeId>)> = journal
        .steps
        .iter()
        .map(|step| (step.now, step.entries.iter().map(|e| e.node).collect()))
        .collect();
    assert_eq!(
        recorded,
        [
            (Timestamp(10), vec![walk]),
            (Timestamp(20), vec![walk]),
            (Timestamp(25), vec![])
        ],
        "the walk in the steps it ran, never the jitter"
    );
}

#[test]
fn take_journal_hands_over_the_steps_so_far() {
    let (mut graph, walk, _) = walk_and_jitter(9, RandomWalk::new(100.0));
    run(&mut graph, walk, 2);
    let first = graph.take_journal();
    run(&mut graph, walk, 1);
    assert_eq!(first.steps.len(), 2, "the first part");
    assert_eq!(graph.journal().seed, 9, "the seed carries over");
    assert_eq!(graph.journal().steps.len(), 1, "the second part");
}

#[test]
fn a_graph_told_to_stop_recording_runs_on_without_a_journal() {
    let (mut graph, walk, _) = walk_and_jitter(9, RandomWalk::new(100.0));
    let (mut recorded, same_walk, _) = walk_and_jitter(9, RandomWalk::new(100.0));
    run(&mut graph, walk, 2);
    graph.stop_recording();
    assert_eq!(graph.journal().steps, [], "the steps so far are dropped");
    run(&mut graph, walk, 2);
    graph.add_node(Box::<Jitter>::default(), describe("jitter"));
    graph.step(Timestamp(100)).unwrap();
    assert_eq!(graph.journal().steps, [], "nothing is recorded after it");
    run(&mut recorded, same_walk, 2);
    run(&mut recorded, same_walk, 2);
    recorded.add_node(Box::<Jitter>::default(), describe("jitter"));
    recorded.step(Timestamp(100)).unwrap();
    assert_eq!(graph.outputs_hash(), recorded.outputs_hash());
}

#[test]
fn the_outputs_hash_changes_with_any_output() {
    let mut graph = Graph::new();
    let walk = graph.add_node(Box::new(RandomWalk::new(100.0)), describe("walk"));
    let jitter = graph.add_node(Box::<Jitter>::default(), describe("jitter"));
    let empty = graph.outputs_hash();
    graph.step(Timestamp(1)).unwrap();
    let walked = graph.outputs_hash();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    graph.step(Timestamp(2)).unwrap();
    let jittered = graph.outputs_hash();
    assert_ne!(empty, walked, "the walk's first bar");
    assert_ne!(walked, jittered, "the jitter's first output");
}

/// A journaled node with one input and no outputs, like a broker that only takes orders.
#[derive(Debug)]
pub(super) struct Orders;

impl Node for Orders {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn journaled(&self) -> bool {
        true
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

#[test]
fn replays_leave_waiting_journaled_nodes_waiting() {
    let mut walk = RandomWalk::new(100.0);
    walk.fail_at = vec![Timestamp(10)];
    let mut nodes = factory(walk);
    let mut recorded = Graph::with_seed(4);
    let walk = recorded
        .add_described(describe("walk"), &mut nodes)
        .unwrap();
    let orders = recorded
        .add_described(describe("orders"), &mut nodes)
        .unwrap();
    recorded.connect(walk.output(0), orders.input(0)).unwrap();
    let mut replayed = Graph::with_seed(4);
    // In the first step the walk fails, so the orders wait for a bar and aren't recorded. In
    // the last nothing is woken, so neither node is due.
    for step in 1..=4 {
        if step < 4 {
            recorded.wake(walk);
        }
        let live = recorded.step(Timestamp(step * 10));
        assert_eq!(live.is_ok(), step != 1, "live step {step}");
        let last = recorded.journal().steps.last().unwrap().clone();
        assert_eq!(
            replayed.replay(&last, &mut nodes),
            live.map_err(ReplayError::Run),
            "replayed step {step}"
        );
        assert_eq!(
            replayed.inboxes, recorded.inboxes,
            "inboxes after step {step}"
        );
    }
}
