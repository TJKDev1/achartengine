//! Tests of keeping the undo history across a reload or a replay (#155, ADR 0045).

use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::undo_tests::{NodeShape, broken, chain, shape};
use super::{
    Connection, Graph, MAX_LOADED_ID, Node, NodeError, NodeId, ReplayError, SavedEdit, SavedGraph,
    SavedHistory, SavedNode, UndoError,
};
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::journal::{HostEdit, JournalStep};
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// The factory the tests build nodes with.
fn nodes() -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    factory(RandomWalk::new(100.0))
}

/// The chain after a restart, a replace, a remove of the last id and a disconnect that is
/// undone, so it has nine steps to undo and one to redo.
fn edited() -> Graph {
    edited_within(1000)
}

/// [`edited`] with an undo limit of `limit`, set before any step is made.
fn edited_within(limit: usize) -> Graph {
    let (mut graph, [_, jitter, last, spare]) = chain();
    // The chain's steps were made with the default limit, and this keeps the latest of them,
    // as a graph with this limit from the start would have.
    graph.set_undo_limit(limit);
    let mut built = nodes();
    graph.restart(jitter, &mut built).unwrap();
    graph.replace(spare, describe("walk"), &mut built).unwrap();
    graph.remove(spare);
    graph.disconnect(last.input(0)).unwrap();
    graph.undo(&mut built).unwrap();
    graph
}

/// Saves `graph` and loads it back, checking that the load kept the history.
fn reload(graph: &Graph) -> Graph {
    let loaded = Graph::load(&graph.save(), &mut nodes()).unwrap();
    assert!(!loaded.history_dropped, "the history fits");
    loaded.graph
}

/// Redoes one step, undoes every step, then redoes them all, and returns the graph's shape
/// after each, starting with the shape before.
fn walk_through(graph: &mut Graph) -> Vec<Vec<NodeShape>> {
    let mut built = nodes();
    let mut shapes = vec![shape(graph)];
    assert_eq!(graph.redo(&mut built), Ok(true), "the step to redo");
    shapes.push(shape(graph));
    // Bounded, so a history that never empties fails instead of hanging.
    for _ in 0..20 {
        if !graph.undo(&mut built).unwrap() {
            break;
        }
        shapes.push(shape(graph));
    }
    for _ in 0..20 {
        if !graph.redo(&mut built).unwrap() {
            break;
        }
        shapes.push(shape(graph));
    }
    shapes
}

#[test]
fn an_undo_after_a_reload_takes_back_the_edits_before_the_save() {
    let recorded = walk_through(&mut edited());
    // One redo, ten undos and ten redos.
    assert_eq!(recorded.len(), 22, "every step");
    // Index 11 is after the redo and the ten undos.
    assert_eq!(recorded[11], [], "undoing everything empties the graph");
    assert_eq!(
        walk_through(&mut reload(&edited())),
        recorded,
        "the reloaded graph undoes and redoes the same steps"
    );
}

#[test]
fn a_reload_reserves_the_ids_the_history_puts_nodes_back_in() {
    let (mut graph, [.., spare]) = chain();
    graph.remove(spare);
    let mut reloaded = reload(&graph);
    assert_eq!(reloaded.undo(&mut nodes()), Ok(true), "the remove");
    assert_eq!(shape(&reloaded), shape(&chain().0), "the spare is back");
    assert!(
        reloaded.edits.contains(&HostEdit::Reserve { node: spare }),
        "its id was reserved"
    );
}

#[test]
fn an_open_group_is_saved_as_a_step() {
    let (mut graph, [walk, _, _, spare]) = chain();
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.disconnect(spare.input(0)).unwrap();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    let mut reloaded = reload(&graph);
    assert_eq!(reloaded.undo(&mut nodes()), Ok(true), "the group");
    assert_eq!(shape(&reloaded), shape(&chain().0), "every edit in it");
}

/// The chain with groups, an undo in an open group, and redos, run over several steps.
fn grouped() -> Graph {
    let (mut graph, [walk, jitter, last, spare]) = chain();
    let mut built = nodes();
    graph.step(Timestamp(10)).unwrap();
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.begin_group();
    graph.disconnect(last.input(0)).unwrap();
    graph.end_group();
    graph.step(Timestamp(20)).unwrap();
    graph.replace(jitter, describe("walk"), &mut built).unwrap();
    graph.undo(&mut built).unwrap();
    graph.remove(last);
    graph.end_group();
    graph.undo(&mut built).unwrap();
    graph.undo(&mut built).unwrap();
    graph.redo(&mut built).unwrap();
    graph.step(Timestamp(30)).unwrap();
    graph
}

#[test]
fn a_replay_builds_the_same_history() {
    let mut recorded = grouped();
    let (mut replayed, results) = replay_all(&recorded, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "every step replays");
    assert_eq!(replayed.journal(), recorded.journal(), "the same journal");
    assert_eq!(
        replayed.save().history,
        recorded.save().history,
        "the same history"
    );
    assert_eq!(
        walk_through(&mut replayed),
        walk_through(&mut recorded),
        "the same steps to undo and redo"
    );
}

#[test]
fn a_replay_of_a_reloaded_graph_builds_the_loaded_history() {
    let mut reloaded = reload(&edited());
    reloaded.undo(&mut nodes()).unwrap();
    reloaded.step(Timestamp(10)).unwrap();
    let (mut replayed, results) = replay_all(&reloaded, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "every step replays");
    assert_eq!(
        replayed.save().history,
        reloaded.save().history,
        "the same history"
    );
    assert_eq!(walk_through(&mut replayed), walk_through(&mut reloaded));
}

/// How many steps `graph` can undo, and then how many it can redo, which undoes and redoes
/// them all.
fn undo_redo_counts(graph: &mut Graph) -> (usize, usize) {
    let mut built = nodes();
    let undos = (0..20)
        .take_while(|_| graph.undo(&mut built).unwrap())
        .count();
    let redos = (0..40)
        .take_while(|_| graph.redo(&mut built).unwrap())
        .count();
    (undos, redos)
}

#[test]
fn a_replay_keeps_the_history_within_its_own_limit() {
    let mut built = nodes();
    let undone = |mut graph: Graph| {
        for _ in 0..4 {
            graph.undo(&mut nodes()).unwrap();
        }
        graph
    };
    let mut recorded = undone(edited());
    recorded.step(Timestamp(10)).unwrap();
    let mut replayed = Graph::with_seed(recorded.journal().seed);
    replayed.set_undo_limit(2);
    for step in &recorded.journal().steps {
        replayed.replay(step, &mut built).unwrap();
    }
    assert_eq!(shape(&replayed), shape(&recorded), "the same graph");
    // Nine steps to undo less four undos leave five, and redoing then makes all ten again.
    assert_eq!(
        undo_redo_counts(&mut recorded),
        (5, 10),
        "the recorded graph's"
    );
    // With a limit of 2 the first two undos take the two steps kept, and the next two find
    // none, so nothing is left to undo and the latest two undone can be redone.
    assert_eq!(
        undo_redo_counts(&mut undone(edited_within(2))),
        (0, 2),
        "a live graph's with a limit of 2"
    );
    assert_eq!(
        undo_redo_counts(&mut replayed),
        (0, 2),
        "the replay's, the same as the live graph's with its limit"
    );
}

#[test]
fn a_loaded_history_keeps_the_limit() {
    let mut reloaded = reload(&edited());
    reloaded.set_undo_limit(3);
    assert_eq!(
        undo_redo_counts(&mut reloaded),
        (3, 3),
        "the latest three of nine steps"
    );
}

#[test]
fn a_replayed_undo_with_no_step_still_leaves_a_redo() {
    let mut graph = Graph::new();
    let mut built = nodes();
    let step = |edits| JournalStep {
        edits,
        now: Timestamp(1),
        entries: Vec::new(),
    };
    let add = HostEdit::Add {
        node: NodeId(0),
        description: describe("walk"),
    };
    let cleared = HostEdit::SetHistory {
        history: SavedHistory::default(),
    };
    graph.replay(&step(vec![add, cleared]), &mut built).unwrap();
    assert!(!graph.can_undo(), "the history was cleared");
    let undo = HostEdit::Undo {
        edits: vec![HostEdit::Remove { node: NodeId(0) }],
    };
    graph.replay(&step(vec![undo]), &mut built).unwrap();
    assert_eq!(shape(&graph), [], "the undo's edits are made");
    assert_eq!(graph.redo(&mut built), Ok(true), "and can be redone");
    assert_eq!(shape(&graph).len(), 1, "redone");
}

#[test]
fn a_replayed_undo_of_another_step_clears_the_history() {
    let mut recorded = Graph::new();
    let mut built = nodes();
    let first = recorded
        .add_described(describe("walk"), &mut built)
        .unwrap();
    let second = recorded
        .add_described(describe("walk"), &mut built)
        .unwrap();
    recorded.undo(&mut built).unwrap();
    recorded.step(Timestamp(1)).unwrap();
    let mut step = recorded.journal().steps[0].clone();
    // The undo took back the second add; make the journal say it removed the first.
    step.edits[2] = HostEdit::Undo {
        edits: vec![HostEdit::Remove { node: first }],
    };
    let mut replayed = Graph::new();
    replayed.replay(&step, &mut built).unwrap();
    assert_eq!(shape(&replayed)[0].0, second, "the edits are made");
    assert!(!replayed.can_undo(), "the steps to undo are dropped");
    assert_eq!(
        replayed.redo(&mut built),
        Ok(true),
        "the undo can be redone"
    );
    assert_eq!(
        undo_redo_counts(&mut replayed),
        (1, 1),
        "and it is the only step"
    );
}

#[test]
fn a_replayed_undo_makes_only_edits_an_undo_can() {
    let add = HostEdit::Add {
        node: NodeId(0),
        description: describe("walk"),
    };
    for edit in [HostEdit::BeginGroup, add] {
        let directions = [
            HostEdit::Undo {
                edits: vec![edit.clone()],
            },
            HostEdit::Redo {
                edits: vec![edit.clone()],
            },
        ];
        for direction in directions {
            let step = JournalStep {
                edits: vec![direction],
                now: Timestamp(1),
                entries: Vec::new(),
            };
            assert_eq!(
                Graph::new().replay(&step, &mut nodes()),
                Err(ReplayError::Diverged { edit: edit.clone() }),
                "{edit}"
            );
        }
    }
}

#[test]
fn a_step_that_does_nothing_in_a_group_leaves_the_group_whole() {
    let (mut recorded, [walk, jitter, _, spare]) = chain();
    recorded.begin_group();
    recorded.remove(jitter);
    assert_eq!(recorded.redo(&mut nodes()), Ok(false), "nothing to redo");
    assert!(
        recorded.undo(&mut broken).is_err(),
        "the jitter can't be put back"
    );
    recorded.connect(walk.output(0), spare.input(0)).unwrap();
    recorded.end_group();
    recorded.step(Timestamp(1)).unwrap();
    let (mut replayed, results) = replay_all(&recorded, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "every step replays");
    assert_eq!(
        replayed.save().history,
        recorded.save().history,
        "the same history"
    );
    for graph in [&mut recorded, &mut replayed] {
        assert_eq!(graph.undo(&mut nodes()), Ok(true), "the group");
        assert_eq!(shape(graph), shape(&chain().0), "is one step");
    }
}

/// The chain, saved with `history`.
fn chain_with(history: SavedHistory) -> SavedGraph {
    SavedGraph {
        history,
        ..chain().0.save()
    }
}

/// A saved node of kind `walk`.
fn saved_walk(id: usize) -> SavedNode {
    SavedNode {
        id: NodeId(id),
        description: describe("walk"),
    }
}

/// Histories that don't fit the chain, as lists of steps, each named.
fn misfits() -> Vec<(&'static str, Vec<Vec<SavedEdit>>)> {
    let one = |edit: SavedEdit| vec![vec![edit]];
    let missing = NodeId(9);
    let connect = |from: usize, to: usize| {
        SavedEdit::Connect(Connection {
            from: NodeId(from).output(0),
            to: NodeId(to).input(0),
        })
    };
    vec![
        (
            "a remove of a missing node",
            one(SavedEdit::Remove { node: missing }),
        ),
        (
            "a restore of a node that is there",
            one(SavedEdit::Restore {
                node: saved_walk(0),
            }),
        ),
        (
            "a replace of a missing node",
            one(SavedEdit::Replace {
                node: saved_walk(9),
            }),
        ),
        (
            "a restart of a missing node",
            one(SavedEdit::Restart {
                node: missing,
                nodes: Vec::new(),
            }),
        ),
        (
            "a restart that rebuilds a missing node",
            one(SavedEdit::Restart {
                node: NodeId(0),
                nodes: vec![saved_walk(0), saved_walk(9)],
            }),
        ),
        ("a connect from a missing node", one(connect(9, 1))),
        ("a connect into a missing node", one(connect(0, 9))),
        (
            "a disconnect of a missing node",
            one(SavedEdit::Disconnect {
                input: missing.input(0),
            }),
        ),
    ]
}

/// More histories that don't fit the chain: an id too high, and edits that need what an
/// earlier step changed.
fn more_misfits() -> Vec<(&'static str, Vec<Vec<SavedEdit>>)> {
    vec![
        (
            "an id above the highest a load takes",
            vec![vec![SavedEdit::Restore {
                node: saved_walk(MAX_LOADED_ID + 1),
            }]],
        ),
        (
            "a node removed twice",
            twice(SavedEdit::Remove { node: NodeId(1) }),
        ),
        (
            "a node put back twice",
            twice(SavedEdit::Restore {
                node: saved_walk(9),
            }),
        ),
    ]
}

/// Two steps of `edit` each.
fn twice(edit: SavedEdit) -> Vec<Vec<SavedEdit>> {
    vec![vec![edit.clone()], vec![edit]]
}

#[test]
fn a_history_that_doesnt_fit_is_dropped() {
    for (case, steps) in misfits().into_iter().chain(more_misfits()) {
        for history in [
            SavedHistory {
                undo: steps.clone(),
                redo: Vec::new(),
            },
            SavedHistory {
                undo: Vec::new(),
                redo: steps.clone(),
            },
        ] {
            let loaded = Graph::load(&chain_with(history), &mut nodes()).unwrap();
            assert!(loaded.history_dropped, "{case}: dropped");
            let graph = loaded.graph;
            assert!(!graph.can_undo() && !graph.can_redo(), "{case}: empty");
            assert_eq!(graph.nodes.len(), 4, "{case}: no id is reserved");
        }
    }
}

#[test]
fn a_history_that_fits_is_kept() {
    let cases = [
        // The steps are oldest first, and undone from the last.
        (
            "a node put back, then removed again",
            vec![
                vec![SavedEdit::Remove { node: NodeId(9) }],
                vec![SavedEdit::Restore {
                    node: saved_walk(9),
                }],
            ],
        ),
        (
            "a node removed, then put back again",
            vec![
                vec![SavedEdit::Restore {
                    node: saved_walk(1),
                }],
                vec![SavedEdit::Remove { node: NodeId(1) }],
            ],
        ),
        (
            "a restart, a replace, a connect and a disconnect of nodes that are there",
            vec![vec![
                SavedEdit::Restart {
                    node: NodeId(0),
                    nodes: vec![saved_walk(0), saved_walk(3)],
                },
                SavedEdit::Replace {
                    node: saved_walk(3),
                },
                SavedEdit::Disconnect {
                    input: NodeId(1).input(0),
                },
                SavedEdit::Connect(Connection {
                    from: NodeId(0).output(0),
                    to: NodeId(3).input(0),
                }),
            ]],
        ),
    ];
    for (case, steps) in cases {
        let history = SavedHistory {
            undo: steps,
            redo: Vec::new(),
        };
        let loaded = Graph::load(&chain_with(history.clone()), &mut nodes()).unwrap();
        assert!(!loaded.history_dropped, "{case}: kept");
        assert_eq!(loaded.graph.save().history, history, "{case}: as saved");
    }
}

#[test]
fn a_load_that_isnt_whole_drops_the_history() {
    let history = SavedHistory {
        undo: vec![vec![SavedEdit::Remove { node: NodeId(0) }]],
        redo: Vec::new(),
    };
    let mut unbuilt = chain_with(history.clone());
    unbuilt.nodes[3].description = describe("plugin");
    let mut unconnected = chain_with(history);
    unconnected.connections.push(Connection {
        from: NodeId(0).output(0),
        to: NodeId(9).input(0),
    });
    for (case, saved) in [("unbuilt", unbuilt), ("unconnected", unconnected)] {
        let loaded = Graph::load(&saved, &mut nodes()).unwrap();
        assert!(loaded.history_dropped, "{case}: dropped");
        assert!(!loaded.graph.can_undo(), "{case}: nothing to undo");
    }

    let mut unbuilt = chain_with(SavedHistory::default());
    unbuilt.nodes[3].description = describe("plugin");
    let loaded = Graph::load(&unbuilt, &mut nodes()).unwrap();
    assert!(!loaded.history_dropped, "an empty history isn't dropped");
}

#[test]
fn a_loaded_step_that_cant_build_its_node_changes_nothing() {
    let mut reloaded = reload(&edited());
    let before = shape(&reloaded);
    assert!(
        matches!(reloaded.undo(&mut broken), Err(UndoError::Build { .. })),
        "the undo can't put the removed spare back"
    );
    assert_eq!(shape(&reloaded), before, "nothing changed");
    assert_eq!(
        reloaded.undo(&mut nodes()),
        Ok(true),
        "a factory that works"
    );
}

#[test]
fn a_diverged_undo_journals_the_cleared_history() {
    let (mut graph, [_, jitter, last, spare]) = chain();
    graph.remove(jitter);
    super::wiring::connect(&mut graph.ports, spare.output(0), last.input(0)).unwrap();
    assert!(graph.undo(&mut nodes()).is_err(), "diverged");
    assert_eq!(
        graph.edits.last(),
        Some(&HostEdit::SetHistory {
            history: SavedHistory::default()
        })
    );
}

#[test]
fn history_marks_display_as_sentences() {
    let history = SavedHistory {
        undo: vec![Vec::new(), Vec::new()],
        redo: vec![Vec::new()],
    };
    let messages = [
        (HostEdit::BeginGroup, "start a group of edits"),
        (HostEdit::EndGroup, "end a group of edits"),
        (
            HostEdit::Undo {
                edits: vec![HostEdit::BeginGroup],
            },
            "undo the latest step",
        ),
        (
            HostEdit::Redo { edits: Vec::new() },
            "redo the latest step undone",
        ),
        (
            HostEdit::SetHistory { history },
            "set the undo history to 2 steps to undo and 1 to redo",
        ),
    ];
    for (edit, expected) in messages {
        assert_eq!(edit.to_string(), expected);
    }
}
