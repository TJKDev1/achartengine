//! Tests of undo and redo of the host's edits (#119).

use super::replay_tests::{Orders, RandomWalk, closes, describe, factory, replay_all, run};
use super::{Connection, Graph, Node, NodeError, NodeId, ReplayError, UndoError, Walked, wiring};
use crate::InputPort;
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::journal::{HostEdit, JournalStep};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// A node's id, description and connections, for comparing graphs.
pub(super) type NodeShape = (
    NodeId,
    Option<NodeDescription>,
    Vec<Option<wiring::Source>>,
    Vec<Vec<InputPort>>,
);

/// Every node in `graph`, with its description and connections.
///
/// The inputs each output feeds are sorted, because an undo that connects a node again adds it
/// at the end of its source's list. The order makes no difference to what the graph computes.
pub(super) fn shape(graph: &Graph) -> Vec<NodeShape> {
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
pub(super) fn chain() -> (Graph, [NodeId; 4]) {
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
pub(super) fn broken(_: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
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
        let walked = graph.undo(&mut built);
        assert!(walked.is_ok_and(|walked| walked.is_step()), "{case}: undo");
        assert_eq!(shape(&graph), before, "{case}: undone");
        let walked = graph.redo(&mut built);
        assert!(walked.is_ok_and(|walked| walked.is_step()), "{case}: redo");
        assert_eq!(shape(&graph), after, "{case}: redone");
        let walked = graph.undo(&mut built);
        assert!(
            walked.is_ok_and(|walked| walked.is_step()),
            "{case}: undo again"
        );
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
        assert_eq!(
            graph.undo(&mut built).map(|walked| walked.is_step()),
            Ok(true),
            "undo {step}"
        );
    }
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "nothing left to undo"
    );
    assert_eq!(shape(&graph), [], "no nodes");
    for step in 0..6 {
        assert_eq!(
            graph.redo(&mut built).map(|walked| walked.is_step()),
            Ok(true),
            "redo {step}"
        );
    }
    assert_eq!(
        graph.redo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "nothing left to redo"
    );
    assert_eq!(shape(&graph), built_up, "all back");
}

#[test]
fn undos_are_journaled_and_replay() {
    let (mut graph, [walk, jitter, last, _]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    run(&mut graph, walk, 2);
    graph.remove(jitter);
    graph.step(Timestamp(30)).unwrap();
    assert!(graph.undo(&mut built).unwrap().is_step());
    graph.wake(walk);
    graph.step(Timestamp(40)).unwrap();
    assert_eq!(
        graph.journal().steps[3].edits,
        [
            HostEdit::Undo {
                edits: vec![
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
                ]
            },
            HostEdit::Wake { node: walk },
        ],
        "the undo is recorded as the edits it made, marked as an undo"
    );
    assert!(graph.undo(&mut built).unwrap().is_step());
    assert!(graph.redo(&mut built).unwrap().is_step());
    assert!(graph.redo(&mut built).unwrap().is_step());
    graph.wake(walk);
    graph.step(Timestamp(50)).unwrap();

    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(()); 5], "every step replays");
    assert_eq!(
        replayed.outputs_hash(),
        graph.outputs_hash(),
        "the same outputs"
    );
    assert_eq!(replayed.journal(), graph.journal(), "the same journal");
    assert_eq!(
        replayed.save().history,
        graph.save().history,
        "the same history"
    );
}

#[test]
fn a_node_put_back_starts_over_from_its_seed() {
    let (mut graph, [walk, ..]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    run(&mut graph, walk, 3);
    let first_close = closes(graph.output(walk.output(0)))[0];
    graph.remove(walk);
    assert!(graph.undo(&mut built).unwrap().is_step());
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
    let (mut graph, [walk, jitter, last, spare]) = chain();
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
    // Still in the outer group.
    graph.disconnect(jitter.input(0)).unwrap();
    graph.end_group();
    let after = shape(&graph);
    // The group is closed, so this is a step of its own.
    graph.connect(walk.output(0), spare.input(0)).unwrap();

    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "undo the connect"
    );
    assert_eq!(shape(&graph), after, "only the connect is undone");
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "undo the group"
    );
    assert_eq!(shape(&graph), before, "all of it is undone");
    assert_eq!(
        graph.redo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "redo the group"
    );
    assert_eq!(shape(&graph), after, "all of it is redone");
}

#[test]
fn an_undo_keeps_the_group_open() {
    let (mut graph, [_, jitter, last, spare]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    let before = shape(&graph);
    graph.begin_group();
    graph.replace(jitter, describe("walk"), &mut built).unwrap();
    assert!(graph.can_undo(), "the open group can be undone");
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "undo the replace"
    );
    assert_eq!(shape(&graph), before, "the jitter is back");
    // The group is still open, so these are one step.
    graph.replace(last, describe("walk"), &mut built).unwrap();
    graph.replace(spare, describe("walk"), &mut built).unwrap();
    graph.end_group();
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "undo both replaces"
    );
    assert_eq!(shape(&graph), before, "both are undone");
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the chain's last connect"
    );
    assert_eq!(shape(&graph)[2].2, [None], "the last jitter isn't fed");

    // Nested groups stay open too, and end with the outermost.
    let (mut graph, [walk, jitter, last, spare]) = chain();
    let before = shape(&graph);
    graph.begin_group();
    graph.begin_group();
    graph.disconnect(last.input(0)).unwrap();
    assert!(graph.undo(&mut built).unwrap().is_step());
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.end_group();
    graph.disconnect(jitter.input(0)).unwrap();
    graph.end_group();
    assert!(graph.undo(&mut built).unwrap().is_step());
    assert_eq!(
        shape(&graph),
        before,
        "the connect and the disconnect are one step"
    );
}

#[test]
fn empty_groups_leave_no_step() {
    let mut graph = Graph::new();
    let mut built = factory(RandomWalk::new(100.0));
    graph.begin_group();
    assert!(!graph.can_undo(), "an empty group has nothing to undo");
    graph.end_group();
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "no step"
    );

    graph.add_described(describe("walk"), &mut built).unwrap();
    assert!(graph.undo(&mut built).unwrap().is_step());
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
    assert!(graph.undo(&mut built).unwrap().is_step());
    assert!(graph.can_redo(), "one undone step");
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    assert!(!graph.can_redo(), "gone after an edit");
    assert_eq!(
        graph.redo(&mut built).map(|walked| walked.is_step()),
        Ok(false)
    );
}

#[test]
fn wakes_are_not_undone() {
    let (mut graph, [walk, jitter, last, _]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    assert!(graph.undo(&mut built).unwrap().is_step());
    graph.wake(walk);
    assert!(graph.can_redo(), "a wake keeps the redo");
    // The undo after the wake takes back the edit before the first undo.
    assert!(graph.undo(&mut built).unwrap().is_step());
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

/// What a failed undo must leave as it was: the graph's shape, the edits waiting for the next
/// step's journal entry, and what can be undone and redone.
fn state(graph: &Graph) -> (Vec<NodeShape>, Vec<HostEdit>, bool, bool) {
    (
        shape(graph),
        graph.edits.clone(),
        graph.can_undo(),
        graph.can_redo(),
    )
}

#[test]
fn a_failed_undo_changes_nothing() {
    let (mut graph, [walk, jitter, last, _]) = chain();
    let before = shape(&graph);
    graph.remove(jitter);
    let removed = state(&graph);
    assert_eq!(
        graph.undo(&mut broken),
        Err(UndoError::Build {
            edit: HostEdit::Restore {
                node: jitter,
                description: describe("jitter"),
            },
            error: broken(&describe("jitter")).unwrap_err(),
        }),
        "the jitter can't be built"
    );
    assert_eq!(state(&graph), removed, "nothing changed");

    let mut built = factory(RandomWalk::new(100.0));
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "a factory that works"
    );
    assert_eq!(shape(&graph), before, "the jitter and its wires are back");
    assert_eq!(
        graph.edits[removed.1.len()..],
        [HostEdit::Undo {
            edits: vec![
                HostEdit::Restore {
                    node: jitter,
                    description: describe("jitter"),
                },
                HostEdit::Connect {
                    from: walk.output(0),
                    to: jitter.input(0),
                },
                HostEdit::Connect {
                    from: jitter.output(0),
                    to: last.input(0),
                },
            ]
        }],
        "only the undo that worked is journaled"
    );
}

/// A factory that builds every node as orders, which have an input and no output.
#[expect(clippy::unnecessary_wraps, reason = "it is a node factory")]
pub(super) fn as_orders(_: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    Ok(Box::new(Orders))
}

#[test]
fn an_undo_that_doesnt_fit_changes_nothing() {
    // The walk comes back as orders, so the wire out of it wouldn't fit.
    let (mut graph, [walk, ..]) = chain();
    graph.remove(walk);
    let removed = state(&graph);
    assert_eq!(
        graph.undo(&mut as_orders),
        Err(UndoError::OtherPorts {
            edit: HostEdit::Restore {
                node: walk,
                description: describe("walk"),
            },
        }),
        "the walk has other ports"
    );
    assert_eq!(
        state(&graph),
        removed,
        "nothing changed, the walk isn't back"
    );

    // The spare has no wires to test its ports, and is refused all the same. Put back with
    // other ports, it would make the older steps fail.
    let (mut graph, [.., spare]) = chain();
    graph.remove(spare);
    let removed = state(&graph);
    assert_eq!(
        graph.undo(&mut as_orders),
        Err(UndoError::OtherPorts {
            edit: HostEdit::Restore {
                node: spare,
                description: describe("jitter"),
            },
        }),
        "the spare has other ports"
    );
    assert_eq!(state(&graph), removed, "nothing changed");
    let mut built = factory(RandomWalk::new(100.0));
    // Bounded, so a history that never empties fails instead of hanging.
    let undone = (0..10)
        .take_while(|_| graph.undo(&mut built).unwrap().is_step())
        .count();
    assert_eq!(undone, 7, "the remove and the chain's six steps undo");

    // Putting the jitter back as orders would drop the wire out of it, which the step doesn't
    // connect again since the replace being undone kept it.
    let (mut graph, [_, jitter, ..]) = chain();
    graph
        .replace(jitter, describe("jitter"), &mut built)
        .unwrap();
    let replaced = state(&graph);
    assert_eq!(
        graph.undo(&mut as_orders),
        Err(UndoError::OtherPorts {
            edit: HostEdit::Replace {
                node: jitter,
                description: describe("jitter"),
            },
        }),
        "reported, not dropped"
    );
    assert_eq!(state(&graph), replaced, "nothing changed");
}

#[test]
fn an_undo_that_diverges_clears_the_history() {
    // Feeding the last jitter behind the history's back makes the undo's last connect fail.
    let (mut graph, [_, jitter, last, spare]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    graph.remove(jitter);
    let wire = Connection::forward(spare.output(0), last.input(0));
    wiring::connect(&mut graph.ports, wire).unwrap();
    assert_eq!(
        graph.undo(&mut built),
        Err(UndoError::Diverged {
            edit: HostEdit::Connect {
                from: jitter.output(0),
                to: last.input(0),
            },
            app_edits: Vec::new(),
        })
    );
    assert_eq!(shape(&graph).len(), 4, "the edits before it stay made");
    assert!(
        !graph.can_undo() && !graph.can_redo(),
        "the history is cleared"
    );
}

#[test]
fn a_failed_redo_changes_nothing() {
    let (mut graph, [_, jitter, ..]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    graph.replace(jitter, describe("walk"), &mut built).unwrap();
    let replaced = shape(&graph);
    assert!(graph.undo(&mut built).unwrap().is_step());
    let undone = state(&graph);
    assert!(graph.redo(&mut broken).is_err(), "the walk can't be built");
    assert_eq!(state(&graph), undone, "nothing changed");
    assert_eq!(
        graph.redo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "a factory that works"
    );
    assert_eq!(shape(&graph), replaced, "redone");
}

#[test]
fn the_history_keeps_the_latest_steps() {
    let mut built = factory(RandomWalk::new(100.0));
    // The chain's six steps, then 1000 more, so the six are dropped.
    let (mut graph, [walk, _, _, spare]) = chain();
    let chained = shape(&graph);
    for _ in 0..500 {
        graph.connect(walk.output(0), spare.input(0)).unwrap();
        graph.disconnect(spare.input(0)).unwrap();
    }
    // Bounded, so a history that never empties fails instead of hanging.
    let undone = (0..2000)
        .take_while(|_| graph.undo(&mut built).unwrap().is_step())
        .count();
    assert_eq!(undone, 1000, "the default limit");
    assert_eq!(shape(&graph), chained, "the chain's steps were dropped");

    let (mut graph, [walk, _, _, spare]) = chain();
    graph.set_undo_limit(2);
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    assert!(graph.undo(&mut built).unwrap().is_step(), "the connect");
    assert!(
        graph.undo(&mut built).unwrap().is_step(),
        "the chain's last connect"
    );
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "only two steps kept"
    );

    let (mut graph, _) = chain();
    graph.set_undo_limit(1);
    assert!(
        graph.undo(&mut built).unwrap().is_step(),
        "lowering the limit keeps the latest"
    );
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "and drops the others"
    );

    // A replay keeps the limit.
    let mut graph = Graph::new();
    graph.set_undo_limit(1);
    let empty = JournalStep {
        edits: Vec::new(),
        now: Timestamp(1),
        entries: Vec::new(),
    };
    graph.replay(&empty, &mut built).unwrap();
    graph.add_described(describe("walk"), &mut built).unwrap();
    graph.add_described(describe("walk"), &mut built).unwrap();
    assert!(graph.undo(&mut built).unwrap().is_step(), "the second add");
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "the limit is still 1"
    );
}

#[test]
fn lowering_the_limit_drops_the_furthest_redo_steps() {
    let mut built = factory(RandomWalk::new(100.0));
    let (mut graph, _) = chain();
    for _ in 0..3 {
        assert!(graph.undo(&mut built).unwrap().is_step());
    }
    graph.set_undo_limit(1);
    assert_eq!(
        graph.redo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the latest undone"
    );
    let nodes = shape(&graph);
    assert_eq!(nodes.len(), 4, "the spare is back");
    assert_eq!(nodes[1].2, [None], "the jitter isn't fed");
    assert_eq!(
        graph.redo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "the others were dropped"
    );
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the spare's add"
    );
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "only one step kept"
    );

    // An undo after lowering the limit keeps the redo steps within it too.
    let (mut graph, [walk, _, _, spare]) = chain();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    for _ in 0..6 {
        assert!(graph.undo(&mut built).unwrap().is_step());
    }
    graph.set_undo_limit(3);
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the walk's add"
    );
    // Bounded, so a redo stack that never empties fails instead of hanging.
    let redone = (0..10)
        .take_while(|_| graph.redo(&mut built).unwrap().is_step())
        .count();
    assert_eq!(redone, 3, "the limit");
}

#[test]
fn a_replay_keeps_the_groups_open() {
    let mut built = factory(RandomWalk::new(100.0));
    let mut graph = Graph::new();
    let empty = JournalStep {
        edits: Vec::new(),
        now: Timestamp(1),
        entries: Vec::new(),
    };
    graph.begin_group();
    graph.begin_group();
    graph.replay(&empty, &mut built).unwrap();
    graph.add_described(describe("walk"), &mut built).unwrap();
    graph.end_group();
    graph.add_described(describe("walk"), &mut built).unwrap();
    graph.end_group();
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the group"
    );
    assert!(shape(&graph).is_empty(), "takes back both adds");
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "as one step"
    );
}

#[test]
fn a_limit_of_0_records_nothing() {
    let mut built = factory(RandomWalk::new(100.0));
    let (mut graph, [walk, jitter, last, spare]) = chain();
    graph.set_undo_limit(0);
    assert!(!graph.can_undo(), "with 0 nothing can be undone");
    graph.begin_group();
    graph.disconnect(jitter.input(0)).unwrap();
    assert!(!graph.can_undo(), "nor recorded, even in a group");
    graph.end_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(false),
        "nothing to undo"
    );

    // Setting 0 in a group drops its edits so far.
    let (mut graph, _) = chain();
    graph.begin_group();
    graph.disconnect(last.input(0)).unwrap();
    graph.set_undo_limit(0);
    assert!(!graph.can_undo(), "the group's edits are dropped");
}

#[test]
fn a_dragged_setting_undoes_with_one_replace() {
    let (mut graph, [walk, jitter, ..]) = chain();
    let mut built = factory(RandomWalk::new(100.0));
    let before = shape(&graph);
    graph.begin_group();
    // The first move drops the wire in, which the undo has to connect again.
    for _ in 0..100 {
        graph.replace(jitter, describe("walk"), &mut built).unwrap();
    }
    graph.end_group();
    let made = graph.edits.len();
    assert!(graph.undo(&mut built).unwrap().is_step());
    assert_eq!(
        graph.edits[made..],
        [HostEdit::Undo {
            edits: vec![
                HostEdit::Replace {
                    node: jitter,
                    description: describe("jitter"),
                },
                HostEdit::Connect {
                    from: walk.output(0),
                    to: jitter.input(0),
                },
            ]
        }],
        "one replace with the setting from before the drag"
    );
    assert_eq!(shape(&graph), before, "undone");

    // A replace of another node in between keeps both.
    let (mut graph, [_, jitter, last, _]) = chain();
    graph.begin_group();
    graph
        .replace(jitter, describe("jitter"), &mut built)
        .unwrap();
    graph.replace(last, describe("jitter"), &mut built).unwrap();
    graph
        .replace(jitter, describe("jitter"), &mut built)
        .unwrap();
    graph.end_group();
    assert!(graph.undo(&mut built).unwrap().is_step());
    assert!(
        matches!(graph.edits.last(), Some(HostEdit::Undo { edits }) if edits.len() == 3),
        "each replace is undone"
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
    assert!(graph.can_undo(), "the remove can be undone");
    assert_eq!(graph.replay(&restore, &mut built), Ok(()), "it was removed");
    assert_eq!(
        graph.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the replayed restore"
    );
    assert_eq!(shape(&graph), [], "is a step of its own");
}

#[test]
fn error_messages() {
    let messages = [
        (
            UndoError::Build {
                edit: HostEdit::Restore {
                    node: NodeId(1),
                    description: describe("walk"),
                },
                error: broken(&describe("walk")).unwrap_err(),
            }
            .to_string(),
            "can't put node 1 back as a node of kind walk: out of memory",
        ),
        (
            UndoError::OtherPorts {
                edit: HostEdit::Restore {
                    node: NodeId(1),
                    description: describe("walk"),
                },
            }
            .to_string(),
            "can't put node 1 back as a node of kind walk, because the factory built a node \
             with other ports than before",
        ),
        (
            UndoError::Diverged {
                edit: HostEdit::Disconnect {
                    input: NodeId(1).input(0),
                },
                app_edits: vec![vec![1]],
            }
            .to_string(),
            "can't disconnect input 0 of node 1, because the undo history doesn't match the \
             graph, so it was cleared",
        ),
    ];
    for (found, expected) in messages {
        assert_eq!(found, expected);
    }
}

/// A [`RandomWalk`] that declares a live window.
#[derive(Debug)]
struct WindowedWalk {
    walk: RandomWalk,
    window: u64,
}

impl Node for WindowedWalk {
    fn inputs(&self) -> Vec<crate::schema::Schema> {
        self.walk.inputs()
    }
    fn outputs(&self) -> Vec<crate::schema::Schema> {
        self.walk.outputs()
    }
    fn update(
        &mut self,
        context: &mut super::Context<'_>,
        inputs: &[super::Input<'_>],
    ) -> Result<Vec<Vec<crate::change::Change>>, NodeError> {
        self.walk.update(context, inputs)
    }
    fn journaled(&self) -> bool {
        self.walk.journaled()
    }
    fn live_window(&self) -> u64 {
        self.window
    }
}

#[test]
fn an_undo_refuses_a_node_rebuilt_with_another_live_window() {
    let mut graph = Graph::with_seed(1);
    let walk = graph.add_node(
        Box::new(WindowedWalk {
            walk: RandomWalk::new(100.0),
            window: 5,
        }),
        describe("walk"),
    );
    graph.remove(walk);
    let mut rebuilt = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Ok(Box::new(WindowedWalk {
            walk: RandomWalk::new(100.0),
            window: 7,
        }))
    };
    // The window decides which rows carry history, so a node with another window isn't the one
    // the journal's steps ran (ADR 0050).
    assert_eq!(
        graph.undo(&mut rebuilt),
        Err(UndoError::OtherPorts {
            edit: HostEdit::Restore {
                node: walk,
                description: describe("walk"),
            },
        }),
    );
}

/// `kind`'s description with `settings`, so two replaces of a node differ.
fn described(kind: &str, settings: u8) -> NodeDescription {
    NodeDescription {
        settings: vec![settings],
        ..describe(kind)
    }
}

#[test]
fn an_abandoned_group_takes_back_its_edits_and_replays_alike() {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.step(Timestamp(10)).unwrap();
    let before = shape(&graph);
    graph.begin_group();
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        })
    );
    graph.step(Timestamp(20)).unwrap();
    let mut after = shape(&graph);
    after.retain(|(node, ..)| *node != jitter);
    assert_eq!(after, before, "the group's connect is gone");
    assert!(graph.description(jitter).is_none(), "and so is its node");
    assert!(!graph.can_redo(), "nothing to make again");
    assert!(graph.can_undo(), "the walk's add stays to undo");
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(replayed.can_redo(), graph.can_redo());
    assert_eq!(replayed.save().history, graph.save().history);
    assert_eq!(shape(&replayed), shape(&graph));
}

#[test]
fn a_journal_cut_off_in_a_group_recovers_without_the_groups_edits() {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.step(Timestamp(10)).unwrap();
    let before = graph.save();
    // As the palette previews a plugin: a group in a group, still open when the app dies.
    graph.begin_group();
    graph.begin_group();
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    graph.end_group();
    graph.step(Timestamp(20)).unwrap();

    let (mut recovered, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert!(
        recovered.description(jitter).is_some(),
        "the replay ends inside the group"
    );
    assert!(recovered.abandon_group(&mut nodes).unwrap().is_step());
    assert_eq!(recovered.save(), before, "nothing of the group is left");
    assert_eq!(
        recovered.abandon_group(&mut nodes),
        Ok(Walked::Nothing),
        "no group is left open"
    );
}

#[test]
fn a_nested_abandon_leaves_the_outer_groups_edits() {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.begin_group();
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.begin_group();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        })
    );
    graph.end_group();
    assert!(
        graph.description(jitter).is_some(),
        "the outer group's add stays"
    );
    assert_eq!(
        graph.connections(jitter),
        [],
        "the inner group's connect is gone"
    );
    let _walked = graph.undo(&mut nodes).unwrap();
    assert!(
        graph.description(jitter).is_none(),
        "one undo takes the outer group back"
    );
    assert!(
        graph.description(walk).is_some(),
        "and leaves the step before it"
    );
}

#[test]
fn an_empty_abandon_leaves_the_step_before_it() {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    let history = graph.save().history;
    graph.begin_group();
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Ok(Walked::Nothing),
        "an empty group takes back nothing"
    );
    assert!(graph.description(walk).is_some());
    assert_eq!(graph.save().history, history, "the history is as it was");
}

#[test]
fn an_abandon_takes_back_a_replace_like_one_before_the_group_in_the_outer_one() {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.begin_group();
    graph
        .replace(walk, described("walk", 1), &mut nodes)
        .unwrap();
    graph.begin_group();
    graph
        .replace(walk, described("walk", 2), &mut nodes)
        .unwrap();
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        })
    );
    graph.end_group();
    assert_eq!(
        graph.description(walk),
        Some(&described("walk", 1)),
        "the group's replace isn't folded into the one before it"
    );
}

#[test]
fn an_abandon_with_no_history_says_so() {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    graph.set_undo_limit(0);
    graph.begin_group();
    graph.begin_group();
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Ok(Walked::Nothing),
        "an empty one is fine"
    );
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.begin_group();
    graph
        .replace(walk, described("walk", 1), &mut nodes)
        .unwrap();
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Err(super::AbandonError::Untracked)
    );
    graph.end_group();
}

#[test]
fn an_abandon_that_cant_rebuild_a_node_leaves_the_group_made() {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.begin_group();
    assert!(graph.remove(walk));
    let mut broken = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Err(NodeError {
            message: "out of memory".to_owned(),
        })
    };
    assert!(matches!(
        graph.abandon_group(&mut broken),
        Err(super::AbandonError::Undo(UndoError::Build { .. }))
    ));
    assert!(graph.description(walk).is_none(), "the remove stays");
    let _walked = graph.undo(&mut nodes).unwrap();
    assert!(graph.description(walk).is_some(), "and undoes as a step");
}

#[test]
fn abandon_errors_read_as_sentences() {
    let build = UndoError::Build {
        edit: HostEdit::Remove { node: NodeId(0) },
        error: NodeError {
            message: "out of memory".to_owned(),
        },
    };
    assert_eq!(
        super::AbandonError::Undo(build.clone()).to_string(),
        alloc::format!("couldn't take the group back: {build}")
    );
    assert_eq!(
        super::AbandonError::Untracked.to_string(),
        "the undo limit is 0, so the group's edits can't be taken back"
    );
}

/// [`chain`] with its last connect undone, and the shape a redo puts back.
fn chain_with_a_step_to_redo() -> (Graph, [NodeId; 4], Vec<NodeShape>) {
    let (mut graph, ids) = chain();
    let redone = shape(&graph);
    assert!(graph.undo(&mut broken).unwrap().is_step());
    (graph, ids, redone)
}

/// Redoes the latest undone step of `graph`, and returns its shape then.
fn redone(graph: &mut Graph) -> Vec<NodeShape> {
    assert!(graph.redo(&mut broken).unwrap().is_step(), "a step to redo");
    shape(graph)
}

#[test]
fn an_abandon_puts_back_the_steps_to_redo_its_edits_cleared() {
    let (mut graph, [walk, _, _, spare], before) = chain_with_a_step_to_redo();
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    assert!(!graph.can_redo(), "the edit clears the redo");
    graph.disconnect(spare.input(0));
    assert!(graph.abandon_group(&mut broken).unwrap().is_step());
    assert!(graph.can_redo(), "the abandon puts it back");
    graph.step(Timestamp(10)).unwrap();
    let (mut replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(
        replayed.save().history,
        graph.save().history,
        "a replay puts it back too"
    );
    assert_eq!(redone(&mut graph), before, "the redo makes the undone step");
    assert_eq!(redone(&mut replayed), before, "and so does the replay's");
}

#[test]
fn an_ended_group_with_edits_keeps_nothing_to_redo() {
    let (mut graph, [walk, _, _, spare], _) = chain_with_a_step_to_redo();
    graph.begin_group();
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.end_group();
    graph.end_group();
    assert!(
        !graph.can_redo(),
        "the group is a step, which clears the redo"
    );
    graph.begin_group();
    assert_eq!(graph.abandon_group(&mut broken), Ok(Walked::Nothing));
    assert!(!graph.can_redo(), "a later abandon doesn't bring it back");
}

#[test]
fn an_outer_abandon_puts_back_what_an_inner_groups_edit_cleared() {
    let (mut graph, [walk, _, _, spare], before) = chain_with_a_step_to_redo();
    graph.begin_group();
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.end_group();
    assert!(!graph.can_redo(), "the outer group is still open");
    assert!(graph.abandon_group(&mut broken).unwrap().is_step());
    assert_eq!(redone(&mut graph), before);
}

#[test]
fn an_inner_abandon_puts_back_the_steps_to_redo() {
    let (mut graph, [walk, _, _, spare], before) = chain_with_a_step_to_redo();
    graph.begin_group();
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    assert!(graph.abandon_group(&mut broken).unwrap().is_step());
    graph.end_group();
    assert!(graph.can_redo(), "the outer group has no edits");
    assert_eq!(redone(&mut graph), before);
}

#[test]
fn an_inner_abandon_after_an_outer_edit_keeps_nothing_to_redo() {
    let (mut graph, [walk, _, _, spare], _) = chain_with_a_step_to_redo();
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.begin_group();
    graph.disconnect(spare.input(0));
    assert!(graph.abandon_group(&mut broken).unwrap().is_step());
    assert!(!graph.can_redo(), "the outer group's edit cleared the redo");
    graph.begin_group();
    graph.end_group();
    assert!(graph.abandon_group(&mut broken).unwrap().is_step());
    assert!(graph.can_redo(), "until the outer group is abandoned too");
}

#[test]
fn a_failed_inner_abandon_leaves_the_steps_to_redo_to_the_outer_group() {
    let (mut graph, [_, _, _, spare], before) = chain_with_a_step_to_redo();
    let mut nodes = factory(RandomWalk::new(100.0));
    graph.begin_group();
    graph.begin_group();
    assert!(graph.remove(spare));
    assert!(matches!(
        graph.abandon_group(&mut broken),
        Err(super::AbandonError::Undo(UndoError::Build { .. }))
    ));
    assert!(!graph.can_redo(), "the remove stays made");
    assert!(graph.abandon_group(&mut nodes).unwrap().is_step());
    assert_eq!(redone(&mut graph), before);
}

#[test]
fn an_abandon_after_an_undo_in_the_group_goes_back_to_the_undo() {
    let (mut graph, [walk, _, _, spare], _) = chain_with_a_step_to_redo();
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    assert!(graph.undo(&mut broken).unwrap().is_step());
    let after_undo = graph.save().history;
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    assert!(graph.abandon_group(&mut broken).unwrap().is_step());
    assert_eq!(
        graph.save().history,
        after_undo,
        "the steps to redo are the undo's, not the ones before the group"
    );
}

#[test]
fn the_steps_an_abandon_puts_back_keep_to_the_limit() {
    let (mut graph, [walk, _, _, spare], _) = chain_with_a_step_to_redo();
    assert!(graph.undo(&mut broken).unwrap().is_step());
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.set_undo_limit(1);
    assert!(graph.abandon_group(&mut broken).unwrap().is_step());
    assert_eq!(
        graph.save().history.redo.len(),
        1,
        "one of the two undone steps"
    );
}
