//! Tests of [`Graph::load_older`]: a source asked for the rows before its first one (#123).

use super::replay_tests::describe;
use super::tests::{Scale, bars_at, close_column, time_column};
use super::{
    Connection, Context, Graph, Input, Node, NodeError, NodeId, SavedGraph, SavedHistory, SavedNode,
};
use crate::change::Change;
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::journal::HostEdit;
use crate::schema::Schema;
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

const NOW: Timestamp = Timestamp(100);

/// What a [`Backfill`] saw from [`Context::load_older`] at each update.
type Asked = Rc<RefCell<Vec<Option<Timestamp>>>>;

/// A source with bars at times 1 to 10, whose close is ten times the time. It starts with the
/// bars from 6 on, and sends older ones when asked, as a revise of rows `0..0`. It records what
/// [`Context::load_older`] said at each update, and isn't journaled, so a replay runs it again.
#[derive(Debug, Default)]
struct Backfill {
    /// The time of the first bar sent, or `None` before the first update.
    first: Option<i64>,
    asked: Asked,
}

impl Backfill {
    fn bars(from: i64, to: i64) -> crate::dataset::Dataset {
        let times: Vec<Timestamp> = (from..to).map(Timestamp).collect();
        let closes: Vec<f64> = (from..to)
            .map(|t| f64::from(i32::try_from(t * 10).unwrap()))
            .collect();
        bars_at(&times, &closes)
    }
}

impl Node for Backfill {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![super::tests::bars_output()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.asked.borrow_mut().push(context.load_older());
        let first = self.first.unwrap_or(6);
        // The feed has bars from time 1 on, and a request never drops bars already sent.
        let older = context.load_older().map(|from| from.0.clamp(1, first));
        if context.starting_over() {
            let from = older.unwrap_or(first);
            self.first = Some(from);
            return Ok(vec![vec![Change::Reset(Self::bars(from, 11))]]);
        }
        let Some(from) = older else {
            return Ok(vec![Vec::new()]);
        };
        self.first = Some(from);
        Ok(vec![vec![Change::Revise {
            rows: 0..0,
            with: Self::bars(from, first),
        }]])
    }
}

/// `Backfill → Scale(2)`, with its source sent. Returns the graph, the source, the scale and
/// what the source is asked from then on.
fn backfill_and_scale() -> (Graph, NodeId, NodeId, Asked) {
    let asked = Asked::default();
    let mut graph = Graph::new();
    let mut nodes = factory(Rc::clone(&asked));
    let source = graph
        .add_described(describe("backfill"), &mut nodes)
        .unwrap();
    let scale = graph.add_described(describe("scale"), &mut nodes).unwrap();
    graph.connect(source.output(0), scale.input(0)).unwrap();
    graph.step(NOW).unwrap();
    asked.borrow_mut().clear();
    (graph, source, scale, asked)
}

/// Builds `backfill` nodes that record into `asked`, and `scale` nodes.
fn factory(asked: Asked) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    move |description| match description.kind.as_str() {
        "backfill" => Ok(Box::new(Backfill {
            first: None,
            asked: Rc::clone(&asked),
        })),
        "scale" => Ok(Box::new(Scale(2.0))),
        other => Err(NodeError {
            message: format!("there is no {other} node"),
        }),
    }
}

fn times(graph: &Graph, node: NodeId) -> Vec<i64> {
    let output = graph.output(node.output(0)).expect("an output");
    time_column(output).iter().map(|t| t.0).collect()
}

#[test]
fn a_source_asked_for_older_rows_prepends_them_downstream() {
    let (mut graph, source, scale, asked) = backfill_and_scale();
    assert!(graph.load_older(source, Timestamp(3)));
    graph.step(NOW).unwrap();
    assert_eq!(
        *asked.borrow(),
        [Some(Timestamp(3))],
        "the source saw the time"
    );
    assert_eq!(
        times(&graph, source),
        [3, 4, 5, 6, 7, 8, 9, 10],
        "source rows"
    );
    assert_eq!(
        times(&graph, scale),
        [3, 4, 5, 6, 7, 8, 9, 10],
        "scaled rows"
    );
    assert_eq!(
        close_column(graph.output(scale.output(0)).unwrap()),
        [60.0, 80.0, 100.0, 120.0, 140.0, 160.0, 180.0, 200.0],
        "scaled closes"
    );
}

#[test]
fn a_source_starting_over_sees_the_request() {
    let asked = Asked::default();
    let mut graph = Graph::new();
    let source = graph
        .add_described(describe("backfill"), &mut factory(Rc::clone(&asked)))
        .unwrap();
    assert!(graph.load_older(source, Timestamp(3)));
    graph.step(NOW).unwrap();
    assert_eq!(
        *asked.borrow(),
        [Some(Timestamp(3))],
        "the new source saw the time"
    );
    assert_eq!(
        times(&graph, source),
        [3, 4, 5, 6, 7, 8, 9, 10],
        "its reset starts there"
    );
}

#[test]
fn a_request_is_seen_once() {
    let (mut graph, source, _, asked) = backfill_and_scale();
    graph.load_older(source, Timestamp(3));
    graph.step(NOW).unwrap();
    graph.wake(source);
    graph.step(NOW).unwrap();
    assert_eq!(*asked.borrow(), [Some(Timestamp(3)), None]);
}

#[test]
fn two_requests_before_a_step_ask_for_the_earlier_time() {
    for (first, second) in [(5, 3), (3, 5)] {
        let (mut graph, source, _, asked) = backfill_and_scale();
        graph.load_older(source, Timestamp(first));
        graph.load_older(source, Timestamp(second));
        graph.step(NOW).unwrap();
        assert_eq!(
            *asked.borrow(),
            [Some(Timestamp(3))],
            "asked for {first} then {second}"
        );
    }
}

#[test]
fn a_request_to_a_missing_node_is_refused_and_not_journaled() {
    let (mut graph, source, scale, _) = backfill_and_scale();
    graph.remove(scale);
    assert!(!graph.load_older(scale, Timestamp(3)), "a removed node");
    assert!(
        !graph.load_older(NodeId(9), Timestamp(3)),
        "a node never added"
    );
    graph.step(NOW).unwrap();
    let last = graph.journal().steps.last().unwrap();
    assert_eq!(last.edits, [HostEdit::Remove { node: scale }]);
    assert_eq!(
        times(&graph, source),
        [6, 7, 8, 9, 10],
        "the source's rows are as before"
    );
}

#[test]
fn requests_are_journaled_and_replayed() {
    let (mut graph, source, scale, _) = backfill_and_scale();
    graph.load_older(source, Timestamp(4));
    graph.step(NOW).unwrap();
    let last = graph.journal().steps.last().unwrap();
    let edit = HostEdit::LoadOlder {
        node: source,
        from: Timestamp(4),
    };
    assert_eq!(last.edits, core::slice::from_ref(&edit));
    assert_eq!(edit.to_string(), "ask node 0 for rows from time 4");

    let mut replayed = Graph::new();
    let mut nodes = factory(Asked::default());
    for step in &graph.journal().steps {
        replayed.replay(step, &mut nodes).unwrap();
    }
    assert_eq!(times(&replayed, scale), [4, 5, 6, 7, 8, 9, 10]);
    assert_eq!(replayed.outputs_hash(), graph.outputs_hash());
}

#[test]
fn a_replay_of_a_request_to_a_missing_node_diverges() {
    let mut graph = Graph::new();
    let edit = HostEdit::LoadOlder {
        node: NodeId(0),
        from: Timestamp(4),
    };
    let recorded = crate::journal::JournalStep {
        edits: vec![edit.clone()],
        now: NOW,
        entries: Vec::new(),
    };
    let error = graph
        .replay(&recorded, &mut factory(Asked::default()))
        .unwrap_err();
    assert_eq!(error, super::ReplayError::Diverged { edit });
}

#[test]
fn a_loaded_graph_with_an_empty_id_replays_its_requests() {
    // Id 1 was removed before the save, so the load leaves it empty (#196).
    let saved = SavedGraph {
        seed: 1,
        nodes: vec![
            SavedNode {
                id: NodeId(0),
                description: describe("backfill"),
            },
            SavedNode {
                id: NodeId(2),
                description: describe("scale"),
            },
        ],
        connections: vec![Connection::forward(NodeId(0).output(0), NodeId(2).input(0))],
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let mut graph = Graph::load(&saved, &mut factory(Asked::default()))
        .unwrap()
        .graph;
    let (source, scale) = (NodeId(0), NodeId(2));
    graph.step(NOW).unwrap();
    assert!(!graph.load_older(NodeId(1), Timestamp(2)), "id 1 is empty");
    assert!(graph.load_older(source, Timestamp(2)));
    graph.step(NOW).unwrap();
    assert_eq!(times(&graph, scale), [2, 3, 4, 5, 6, 7, 8, 9, 10]);

    let mut replayed = Graph::with_seed(1);
    let mut nodes = factory(Asked::default());
    for step in &graph.journal().steps {
        replayed.replay(step, &mut nodes).unwrap();
    }
    assert_eq!(replayed.save(), graph.save(), "the same graph");
    assert_eq!(times(&replayed, scale), [2, 3, 4, 5, 6, 7, 8, 9, 10]);
    assert_eq!(replayed.outputs_hash(), graph.outputs_hash());
}

#[test]
fn a_context_built_outside_a_graph_carries_the_request_it_was_given() {
    let mut rng = crate::rng::Rng::new(1);
    let context = Context::new(NOW, &mut rng, false);
    assert_eq!(context.load_older(), None, "no request");
    let asked = context.with_load_older(Timestamp(3));
    assert_eq!(asked.load_older(), Some(Timestamp(3)), "the request");
    assert_eq!(asked.now(), NOW, "the rest of the context is kept");
}
