//! Tests of feedback edges, which hand a node's changes to another one step later (ADR 0042).

use super::replay_tests::{RandomWalk, bar, bars_schema, describe};
use super::{ConnectError, Context, Graph, Input, Node, NodeError, NodeId};
use crate::change::Change;
use crate::column::{Column, ColumnType, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::journal::HostEdit;
use crate::schema::{ColumnSpec, Schema};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// What a [`Counter`] got on its feedback input in one update.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    now: Timestamp,
    /// The input's dataset.
    dataset: Dataset,
    /// The input's changes.
    changes: Vec<Change>,
}

/// Reads bars on input 0 and anything on input 1, which the tests feed back from downstream.
/// Each update adds a bar at the step's time whose close is the number of rows on input 1, and
/// records what input 1 held.
#[derive(Debug, Default)]
struct Counter {
    seen: Rc<RefCell<Vec<Seen>>>,
}

impl Node for Counter {
    fn inputs(&self) -> Vec<Schema> {
        let bars = Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        vec![bars, Schema::default()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [_, fed_back] = inputs else {
            panic!("Counter has two inputs, got {}", inputs.len());
        };
        self.seen.borrow_mut().push(Seen {
            now: context.now(),
            dataset: fed_back.dataset.clone(),
            changes: fed_back.changes.to_vec(),
        });
        let rows = f64::from(u32::try_from(fed_back.dataset.row_count()).unwrap());
        let row = bar(context.now(), rows);
        let change = if context.starting_over() {
            Change::Reset(row)
        } else {
            Change::Append(row)
        };
        Ok(vec![vec![change]])
    }
}

/// Passes the changes on its input to its output.
#[derive(Debug)]
struct Mirror;

impl Node for Mirror {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema::default()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("Mirror has one input, got {}", inputs.len());
        };
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(input.dataset.clone())]]);
        }
        Ok(vec![input.changes.to_vec()])
    }
}

/// Builds `walk`, `counter` and `mirror` nodes. Every counter records into `seen`.
fn factory(
    seen: Rc<RefCell<Vec<Seen>>>,
) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    move |description| match description.kind.as_str() {
        "walk" => Ok(Box::new(RandomWalk::new(100.0))),
        "counter" => Ok(Box::new(Counter {
            seen: Rc::clone(&seen),
        })),
        "mirror" => Ok(Box::new(Mirror)),
        other => Err(NodeError {
            message: format!("there is no {other} node"),
        }),
    }
}

/// `walk → counter → mirror`, with the mirror fed back into the counter's input 1.
struct Loop {
    graph: Graph,
    walk: NodeId,
    counter: NodeId,
    mirror: NodeId,
    seen: Rc<RefCell<Vec<Seen>>>,
}

impl Loop {
    fn new() -> Self {
        let seen = Rc::default();
        let mut nodes = factory(Rc::clone(&seen));
        let mut graph = Graph::with_seed(3);
        let [walk, counter, mirror] = ["walk", "counter", "mirror"]
            .map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
        graph.connect(walk.output(0), counter.input(0)).unwrap();
        graph.connect(counter.output(0), mirror.input(0)).unwrap();
        graph
            .connect_feedback(mirror.output(0), counter.input(1))
            .unwrap();
        Self {
            graph,
            walk,
            counter,
            mirror,
            seen,
        }
    }

    /// A step at `now`, after waking the walk.
    fn step(&mut self, now: i64) {
        self.graph.wake(self.walk);
        self.graph.step(Timestamp(now)).unwrap();
    }

    fn mirrored(&self) -> Dataset {
        self.graph.output(self.mirror.output(0)).unwrap().clone()
    }
}

#[test]
fn a_feedback_edge_hands_a_steps_changes_on_at_the_next() {
    let mut fed = Loop::new();
    fed.step(10);
    let after_first = fed.mirrored();
    fed.step(20);
    let after_second = fed.mirrored();
    fed.step(30);
    let seen = fed.seen.borrow();
    assert_eq!(seen.len(), 3, "the counter ran in each step");
    assert_eq!(
        seen[0].dataset,
        Dataset::new(
            vec![
                Column::new("t", ColumnValues::Timestamp(Vec::new())),
                Column::new("close", ColumnValues::F64(Vec::new())),
            ],
            Some("t"),
        )
        .unwrap(),
        "before the mirror's first reset, the input is empty, with the mirror's columns"
    );
    assert_eq!(
        seen[1],
        Seen {
            now: Timestamp(20),
            dataset: after_first.clone(),
            changes: vec![Change::Reset(after_first)],
        },
        "the second step brings the first step's reset, as the first step left the output"
    );
    assert_eq!(
        seen[2],
        Seen {
            now: Timestamp(30),
            dataset: after_second,
            changes: vec![Change::Append(bar(Timestamp(20), 1.0))],
        },
        "the third step brings the second step's append"
    );
}

#[test]
fn changes_fed_back_make_the_node_due_without_a_wake() {
    let mut fed = Loop::new();
    assert!(!fed.graph.feedback_waiting(), "nothing has run");
    fed.step(10);
    assert!(fed.graph.feedback_waiting(), "the mirror's reset waits");
    fed.graph.step(Timestamp(20)).unwrap();
    let times: Vec<Timestamp> = fed.seen.borrow().iter().map(|seen| seen.now).collect();
    assert_eq!(
        times,
        [Timestamp(10), Timestamp(20)],
        "the counter ran unwoken"
    );
}

#[test]
fn disconnecting_a_feedback_edge_drops_what_it_held() {
    let mut fed = Loop::new();
    fed.step(10);
    assert_eq!(
        fed.graph.disconnect(fed.counter.input(1)),
        Some(fed.mirror.output(0))
    );
    assert!(!fed.graph.feedback_waiting(), "after a disconnect");

    let mut fed = Loop::new();
    fed.step(10);
    fed.graph.remove(fed.mirror);
    assert!(!fed.graph.feedback_waiting(), "after removing the source");
}

#[test]
fn the_node_fed_back_runs_before_the_source() {
    // The mirror is added before the counter and could run first, but the feedback edge puts
    // the counter ahead of it.
    let seen = Rc::default();
    let mut nodes = factory(Rc::clone(&seen));
    let mut graph = Graph::new();
    let [walk, mirror, counter] = ["walk", "mirror", "counter"]
        .map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
    graph.connect(walk.output(0), mirror.input(0)).unwrap();
    graph.connect(walk.output(0), counter.input(0)).unwrap();
    assert_eq!(graph.order(), [walk, mirror, counter], "without feedback");
    graph
        .connect_feedback(mirror.output(0), counter.input(1))
        .unwrap();
    assert_eq!(graph.order(), [walk, counter, mirror], "with feedback");
}

#[test]
fn an_edge_that_makes_the_order_a_loop_is_refused() {
    let seen = Rc::default();
    let mut nodes = factory(Rc::clone(&seen));
    let mut graph = Graph::new();
    let [walk, mirror, counter, other] = ["walk", "mirror", "counter", "counter"]
        .map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
    graph.connect(walk.output(0), counter.input(0)).unwrap();
    let cases = [
        (
            walk.output(0),
            counter.input(1),
            "from a node that runs first",
        ),
        (counter.output(0), counter.input(1), "from the node itself"),
    ];
    for (from, to, case) in cases {
        assert_eq!(
            graph.connect_feedback(from, to),
            Err(ConnectError::Cycle { from, to }),
            "{case}"
        );
    }
    graph
        .connect_feedback(mirror.output(0), other.input(1))
        .unwrap();
    assert_eq!(
        graph.connect(mirror.output(0), other.input(0)),
        Err(ConnectError::Cycle {
            from: mirror.output(0),
            to: other.input(0)
        }),
        "a forward edge the other way round"
    );
}

#[test]
fn a_replay_feeds_back_the_same_changes() {
    let mut recorded = Loop::new();
    for now in [10, 20, 30] {
        recorded.step(now);
    }
    recorded.graph.step(Timestamp(40)).unwrap();
    let seen = Rc::default();
    let mut nodes = factory(Rc::clone(&seen));
    let mut replayed = Graph::with_seed(recorded.graph.journal().seed);
    for step in &recorded.graph.journal().steps {
        replayed.replay(step, &mut nodes).unwrap();
    }
    assert_eq!(*seen.borrow(), *recorded.seen.borrow());
    assert_eq!(replayed.outputs_hash(), recorded.graph.outputs_hash());
    let edit = HostEdit::ConnectFeedback {
        from: recorded.mirror.output(0),
        to: recorded.counter.input(1),
    };
    assert!(
        recorded.graph.journal().steps[0].edits.contains(&edit),
        "the journal records the feedback edge"
    );
}

#[test]
fn undo_puts_a_feedback_edge_back_as_one() {
    let mut fed = Loop::new();
    let mut nodes = factory(Rc::clone(&fed.seen));
    fed.step(10);
    let feedback = HostEdit::ConnectFeedback {
        from: fed.mirror.output(0),
        to: fed.counter.input(1),
    };
    fed.graph.remove(fed.mirror);
    assert_eq!(fed.graph.undo(&mut nodes), Ok(true));
    assert_eq!(
        fed.graph.edits.last(),
        Some(&feedback),
        "undoing the remove connects the mirror's feedback edge again"
    );
    fed.graph.disconnect(fed.counter.input(1));
    assert_eq!(fed.graph.undo(&mut nodes), Ok(true));
    assert_eq!(
        fed.graph.edits.last(),
        Some(&feedback),
        "undoing the disconnect connects it again as feedback"
    );
    assert_eq!(fed.graph.order(), [fed.walk, fed.counter, fed.mirror]);
}

#[test]
fn a_feedback_edit_says_what_it_did() {
    let edit = HostEdit::ConnectFeedback {
        from: NodeId(2).output(0),
        to: NodeId(1).input(1),
    };
    assert_eq!(
        edit.to_string(),
        "feed output 0 of node 2 back into input 1 of node 1 one step later"
    );
}
