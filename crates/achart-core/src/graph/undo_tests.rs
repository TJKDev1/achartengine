//! Tests of undo and redo of the host's edits (#119).

use super::replay_tests::{Orders, RandomWalk, closes, describe, factory, replay_all, run};
use super::{Graph, Node, NodeError, NodeId, ReplayError, UndoError};
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::journal::{HostEdit, JournalStep};
use crate::{InputPort, OutputPort};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// A node's id, description and connections, for comparing graphs.
type NodeShape = (
    NodeId,
    Option<NodeDescription>,
    Vec<Option<OutputPort>>,
    Vec<Vec<InputPort>>,
);

/// Every node in `graph`, with its description and connections.
///
/// The inputs each output feeds are sorted, because an undo that connects a node again adds it
/// at the end of its source's list. The order makes no difference to what the graph computes.
fn shape(graph: &Graph) -> Vec<NodeShape> {
    graph
        .nodes
        .iter()
        .zip(&graph.ports)
        .enumerate()
        .filter(|(_, (node, _))| node.is_some())
        .map(|(id, (_, ports))| {
            let mut consumers = ports.consumers.clone();
            for inputs in &mut consumers {
                inputs.sort();
            }
            (
                NodeId(id),
                ports.description.clone(),
                ports.sources.clone(),
                consumers,
            )
        })
        .collect()
}

/// `walk → jitter → last`, and a `spare` jitter fed by nothing, seeded with 5.
fn chain() -> (Graph, [NodeId; 4]) {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    let last = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    let spare = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    graph.connect(jitter.output(0), last.input(0)).unwrap();
    (graph, [walk, jitter, last, spare])
}

/// A factory that fails for every description.
fn broken(_: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    Err(NodeError {
        message: "out of memory".to_owned(),
    })
}

#[test]
fn every_edit_undoes_and_redoes() {
    type Edit = fn(&mut Graph, [NodeId; 4]);
    let cases: [(&str, Edit); 6] = [
        ("connect", |graph, [walk, _, _, spare]| {
            graph.connect(walk.output(0), spare.input(0)).unwrap();
        }),
        ("disconnect", |graph, [_, jitter, _, _]| {
            graph.disconnect(jitter.input(0)).unwrap();
        }),
        ("add", |graph, _| {
            let mut nodes = factory(RandomWalk::new(100.0));
            graph.add_described(describe("walk"), &mut nodes).unwrap();
        }),
        (
            "remove a node with wires in and out",
            |graph, [_, jitter, _, _]| {
                assert!(graph.remove(jitter));
            },
        ),
        (
            "replace, dropping the wire out",
            |graph, [_, jitter, _, _]| {
                let mut nodes = factory(RandomWalk::new(100.0));
                graph
                    .replace(jitter, describe("orders"), &mut nodes)
                    .unwrap();
            },
        ),
        (
            "replace, dropping the wire in",
            |graph, [_, jitter, _, _]| {
                let mut nodes = factory(RandomWalk::new(100.0));
                graph.replace(jitter, describe("walk"), &mut nodes).unwrap();
            },
        ),
    ];
    for (case, edit) in cases {
        let (mut graph, nodes) = chain();
        let mut built = factory(RandomWalk::new(100.0));
        let before = shape(&graph);
        edit(&mut graph, nodes);
        let after = shape(&graph);
        assert_ne!(before, after, "{case}: the edit changes the graph");
        assert_eq!(graph.undo(&mut built), Ok(true), "{case}: undo");
        assert_eq!(shape(&graph), before, "{case}: undone");
        assert_eq!(graph.redo(&mut built), Ok(true), "{case}: redo");
        assert_eq!(shape(&graph), after, "{case}: redone");
        assert_eq!(graph.undo(&mut built), Ok(true), "{case}: undo again");
        assert_eq!(shape(&graph), before, "{case}: undone again");
    }
}

#[test]
fn undoing_everything_empties_the_graph() {
    let (mut graph, _) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    let built_up = shape(&graph);
    // Four adds and two connects.
    for step in 0..6 {
        assert_eq!(graph.undo(&mut built), Ok(true), "undo {step}");
    }
    assert_eq!(graph.undo(&mut built), Ok(false), "nothing left to undo");
    assert_eq!(shape(&graph), [], "no nodes");
    for step in 0..6 {
        assert_eq!(graph.redo(&mut built), Ok(true), "redo {step}");
    }
    assert_eq!(graph.redo(&mut built), Ok(false), "nothing left to redo");
    assert_eq!(shape(&graph), built_up, "all back");
}

#[test]
fn undos_are_journaled_and_replay() {
    let (mut graph, [walk, jitter, last, _]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    run(&mut graph, walk, 2);
    graph.remove(jitter);
    graph.step(Timestamp(30)).unwrap();
    graph.undo(&mut built).unwrap();
    graph.wake(walk);
    graph.step(Timestamp(40)).unwrap();
    assert_eq!(
        graph.journal().steps[3].edits,
        [
            HostEdit::Restore {
                node: jitter,
                description: describe("jitter")
            },
            HostEdit::Connect {
                from: walk.output(0),
                to: jitter.input(0)
            },
            HostEdit::Connect {
                from: jitter.output(0),
                to: last.input(0)
            },
            HostEdit::Wake { node: walk },
        ],
        "the undo is recorded as the edits it made"
    );
    graph.undo(&mut built).unwrap();
    graph.redo(&mut built).unwrap();
    graph.redo(&mut built).unwrap();
    graph.wake(walk);
    graph.step(Timestamp(50)).unwrap();

    let (mut replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(()); 5], "every step replays");
    assert_eq!(
        replayed.outputs_hash(),
        graph.outputs_hash(),
        "the same outputs"
    );
    assert_eq!(replayed.journal(), graph.journal(), "the same journal");
    assert_eq!(
        replayed.undo(&mut built),
        Ok(true),
        "a replay's edits can be undone"
    );
}

#[test]
fn a_node_put_back_starts_over_from_its_seed() {
    let (mut graph, [walk, ..]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    run(&mut graph, walk, 3);
    let first_close = closes(graph.output(walk.output(0)))[0];
    graph.remove(walk);
    graph.undo(&mut built).unwrap();
    assert!(
        graph.output(walk.output(0)).is_none(),
        "no dataset until it runs"
    );
    graph.step(Timestamp(40)).unwrap();
    assert_eq!(
        closes(graph.output(walk.output(0))),
        [first_close],
        "the walk starts again from its first bar"
    );
}

#[test]
fn a_group_is_one_step() {
    let (mut graph, [_, jitter, last, _]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    let before = shape(&graph);
    graph.begin_group();
    let added = graph.add_described(describe("jitter"), &mut built).unwrap();
    graph.connect(jitter.output(0), added.input(0)).unwrap();
    graph.step(Timestamp(1)).unwrap();
    // A group opened inside another joins it.
    graph.begin_group();
    graph.disconnect(last.input(0)).unwrap();
    graph.end_group();
    graph.end_group();
    let after = shape(&graph);

    assert_eq!(graph.undo(&mut built), Ok(true), "undo the group");
    assert_eq!(shape(&graph), before, "all of it is undone");
    assert_eq!(graph.redo(&mut built), Ok(true), "redo the group");
    assert_eq!(shape(&graph), after, "all of it is redone");
}

#[test]
fn an_undo_ends_the_open_group() {
    let (mut graph, [walk, jitter, last, spare]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    graph.begin_group();
    graph.disconnect(last.input(0)).unwrap();
    assert!(graph.can_undo(), "the open group can be undone");
    assert_eq!(graph.undo(&mut built), Ok(true));
    assert_eq!(
        shape(&graph)[2].2,
        [Some(jitter.output(0))],
        "the last jitter is fed again"
    );
    // The group is closed, so these are a step each.
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.disconnect(last.input(0)).unwrap();
    graph.undo(&mut built).unwrap();
    assert_eq!(
        shape(&graph)[3].2,
        [Some(walk.output(0))],
        "the spare is still fed"
    );
}

#[test]
fn empty_groups_leave_no_step() {
    let mut graph = Graph::new();
    let mut built = factory(RandomWalk::new(100.0));
    graph.begin_group();
    assert!(!graph.can_undo(), "an empty group has nothing to undo");
    graph.end_group();
    assert_eq!(graph.undo(&mut built), Ok(false), "no step");

    graph.add_described(describe("walk"), &mut built).unwrap();
    graph.undo(&mut built).unwrap();
    graph.begin_group();
    graph.end_group();
    assert!(graph.can_redo(), "and leave the redo alone");
}

#[test]
fn an_open_group_with_edits_can_be_undone() {
    let mut graph = Graph::new();
    let mut built = factory(RandomWalk::new(100.0));
    graph.begin_group();
    graph.add_described(describe("walk"), &mut built).unwrap();
    assert!(graph.can_undo(), "the group is the only step");
}

#[test]
fn a_new_edit_clears_the_redo() {
    let (mut graph, [walk, _, _, spare]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    assert!(!graph.can_redo(), "nothing undone yet");
    graph.undo(&mut built).unwrap();
    assert!(graph.can_redo(), "one undone step");
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    assert!(!graph.can_redo(), "gone after an edit");
    assert_eq!(graph.redo(&mut built), Ok(false));
}

#[test]
fn wakes_are_not_undone() {
    let (mut graph, [walk, jitter, last, _]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    graph.undo(&mut built).unwrap();
    graph.wake(walk);
    assert!(graph.can_redo(), "a wake keeps the redo");
    // The undo after the wake takes back the edit before the first undo.
    graph.undo(&mut built).unwrap();
    let nodes = shape(&graph);
    assert_eq!(
        nodes[1],
        (jitter, Some(describe("jitter")), vec![None], vec![vec![]])
    );
    assert_eq!(
        nodes[2],
        (last, Some(describe("jitter")), vec![None], vec![vec![]])
    );
}

#[test]
fn edits_on_undescribed_nodes_cant_all_be_undone() {
    let mut built = factory(RandomWalk::new(100.0));

    // Adding one can be undone, but not redone: nothing says how to build it again.
    let mut graph = Graph::new();
    graph.add_described(describe("walk"), &mut built).unwrap();
    graph.add_node(Box::new(RandomWalk::new(100.0)));
    assert_eq!(graph.undo(&mut built), Ok(true), "the add is undone");
    assert!(!graph.can_redo(), "but can't be redone");
    assert!(graph.can_undo(), "the steps before it still can");

    // Removing or replacing one can't be undone, and the steps before can't either.
    let mut graph = Graph::new();
    graph.add_described(describe("walk"), &mut built).unwrap();
    let undescribed = graph.add_node(Box::new(RandomWalk::new(100.0)));
    graph.remove(undescribed);
    assert!(!graph.can_undo(), "removing");

    let mut graph = Graph::new();
    let undescribed = graph.add_node(Box::new(RandomWalk::new(100.0)));
    graph
        .replace(undescribed, describe("walk"), &mut built)
        .unwrap();
    assert!(!graph.can_undo(), "replacing");

    // In a group, the whole group can't be undone.
    let mut graph = Graph::new();
    graph.add_described(describe("walk"), &mut built).unwrap();
    graph.begin_group();
    let undescribed = graph.add_node(Box::new(RandomWalk::new(100.0)));
    graph.remove(undescribed);
    assert!(!graph.can_undo(), "the open group");
    graph.end_group();
    assert_eq!(graph.undo(&mut built), Ok(false), "the closed group");
}

#[test]
fn a_failed_undo_clears_the_history() {
    let (mut graph, [walk, ..]) = chain();
    graph.remove(walk);
    assert_eq!(
        graph.undo(&mut broken),
        Err(UndoError::Build {
            error: broken(&describe("walk")).unwrap_err()
        }),
        "the walk can't be built"
    );
    assert!(!graph.can_undo() && !graph.can_redo(), "nothing left");

    // A walk built as orders has no output, so the wire from it doesn't fit.
    let (mut graph, [walk, jitter, ..]) = chain();
    graph.remove(walk);
    let mut as_orders =
        |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> { Ok(Box::new(Orders)) };
    assert_eq!(
        graph.undo(&mut as_orders),
        Err(UndoError::Diverged {
            edit: HostEdit::Connect {
                from: walk.output(0),
                to: jitter.input(0)
            }
        }),
        "the walk has other ports"
    );
    assert!(!graph.can_undo() && !graph.can_redo(), "nothing left");
    assert_eq!(
        shape(&graph)[0].1,
        Some(describe("walk")),
        "the edits before the failure stay"
    );
}

#[test]
fn replays_put_back_only_removed_nodes() {
    let restore = JournalStep {
        edits: vec![HostEdit::Restore {
            node: NodeId(0),
            description: describe("walk"),
        }],
        now: Timestamp(1),
        entries: Vec::new(),
    };
    let diverged = Err(ReplayError::Diverged {
        edit: restore.edits[0].clone(),
    });
    let mut built = factory(RandomWalk::new(100.0));
    let mut empty = Graph::new();
    assert_eq!(empty.replay(&restore, &mut built), diverged, "no such node");
    let mut graph = Graph::new();
    graph.add_described(describe("walk"), &mut built).unwrap();
    assert_eq!(graph.replay(&restore, &mut built), diverged, "it is there");
    graph.remove(NodeId(0));
    assert_eq!(graph.replay(&restore, &mut built), Ok(()), "it was removed");
}

#[test]
fn error_messages() {
    let messages = [
        (
            UndoError::Build {
                error: broken(&describe("walk")).unwrap_err(),
            }
            .to_string(),
            "can't build the node to put back: out of memory",
        ),
        (
            UndoError::Diverged {
                edit: HostEdit::Disconnect {
                    input: NodeId(1).input(0),
                },
            }
            .to_string(),
            "can't disconnect input 0 of node 1, because the factory built a node with other \
             ports than before",
        ),
    ];
    for (found, expected) in messages {
        assert_eq!(found, expected);
    }
}
