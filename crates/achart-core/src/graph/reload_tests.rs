//! Tests of keeping the undo history across a reload or a replay (#155, ADR 0045).

use super::chart_tests::{LEFT, hourly};
use super::drawing_tests::line;
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::undo_tests::{NodeShape, broken, chain, shape};
use super::{
    Connection, Graph, HistoryDropped, MAX_LOADED_ID, Node, NodeError, NodeId, ReplayError,
    SavedEdit, SavedGraph, SavedHistory, SavedNode, SavedStep, UndoError,
};
use crate::chart::ChartId;
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::drawing::DrawingId;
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
    assert!(graph.undo(&mut built).unwrap().is_step());
    graph
}

/// Saves `graph` and loads it back, checking that the load kept the history.
fn reload(graph: &Graph) -> Graph {
    let loaded = Graph::load(&graph.save(), &mut nodes()).unwrap();
    assert!(loaded.history_dropped.is_none(), "the history fits");
    loaded.graph
}

/// Redoes one step, undoes every step, then redoes them all, and returns the graph's shape
/// after each, starting with the shape before.
fn walk_through(graph: &mut Graph) -> Vec<Vec<NodeShape>> {
    let mut built = nodes();
    let mut shapes = vec![shape(graph)];
    assert_eq!(
        graph.redo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the step to redo"
    );
    shapes.push(shape(graph));
    // Bounded, so a history that never empties fails instead of hanging.
    for _ in 0..20 {
        if !graph.undo(&mut built).unwrap().is_step() {
            break;
        }
        shapes.push(shape(graph));
    }
    for _ in 0..20 {
        if !graph.redo(&mut built).unwrap().is_step() {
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
    let next = reloaded.next_node_id();
    assert_eq!(next.index(), spare.index() + 1, "not the removed one's");
    assert_eq!(
        reloaded.undo(&mut nodes()).map(|walked| walked.is_step()),
        Ok(true),
        "the remove"
    );
    assert_eq!(reloaded.next_node_id(), next);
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
    assert_eq!(
        reloaded.undo(&mut nodes()).map(|walked| walked.is_step()),
        Ok(true),
        "the group"
    );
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
    assert!(graph.undo(&mut built).unwrap().is_step());
    graph.remove(last);
    graph.end_group();
    assert!(graph.undo(&mut built).unwrap().is_step());
    assert!(graph.undo(&mut built).unwrap().is_step());
    assert!(graph.redo(&mut built).unwrap().is_step());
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
    assert!(reloaded.undo(&mut nodes()).unwrap().is_step());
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
        .take_while(|_| graph.undo(&mut built).unwrap().is_step())
        .count();
    let redos = (0..40)
        .take_while(|_| graph.redo(&mut built).unwrap().is_step())
        .count();
    (undos, redos)
}

#[test]
fn a_replay_keeps_the_history_within_its_own_limit() {
    let mut built = nodes();
    let undone = |mut graph: Graph| {
        // With a limit of 2 the last two find no step.
        for _ in 0..4 {
            let _walked = graph.undo(&mut nodes()).unwrap();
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
    assert_eq!(
        graph.redo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "and can be redone"
    );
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
    assert!(recorded.undo(&mut built).unwrap().is_step());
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
        replayed.redo(&mut built).map(|walked| walked.is_step()),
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
    for edit in [HostEdit::BeginGroup { label: None }, add] {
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
    assert_eq!(
        recorded.redo(&mut nodes()).map(|walked| walked.is_step()),
        Ok(false),
        "nothing to redo"
    );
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
        assert_eq!(
            graph.undo(&mut nodes()).map(|walked| walked.is_step()),
            Ok(true),
            "the group"
        );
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
        SavedEdit::Connect(Connection::forward(
            NodeId(from).output(0),
            NodeId(to).input(0),
        ))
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
fn the_step_that_doesnt_fit_is_cut_with_the_steps_past_it() {
    // In each case the oldest step, the one an undo or a redo runs last, doesn't fit, and a
    // step before it does if there is one.
    for (case, steps) in misfits().into_iter().chain(more_misfits()) {
        let steps: Vec<SavedStep> = steps
            .into_iter()
            .map(|edits| SavedStep { edits, label: None })
            .collect();
        let kept = steps.len() - 1;
        let cases = [
            (
                SavedHistory {
                    undo: steps.clone(),
                    redo: Vec::new(),
                },
                HistoryDropped::Mismatched { undo: 1, redo: 0 },
            ),
            (
                SavedHistory {
                    undo: Vec::new(),
                    redo: steps.clone(),
                },
                HistoryDropped::Mismatched { undo: 0, redo: 1 },
            ),
        ];
        for (history, cut) in cases {
            let latest: Vec<SavedStep> = steps.iter().skip(1).cloned().collect();
            let expected = SavedHistory {
                undo: if history.undo.is_empty() {
                    Vec::new()
                } else {
                    latest.clone()
                },
                redo: if history.redo.is_empty() {
                    Vec::new()
                } else {
                    latest
                },
            };
            let loaded = Graph::load(&chain_with(history), &mut nodes()).unwrap();
            assert_eq!(loaded.history_dropped, Some(cut), "{case}: cut");
            let graph = loaded.graph;
            assert_eq!(
                graph.saved_history(),
                expected,
                "{case}: the latest {kept} kept"
            );
            if kept == 0 {
                assert_eq!(graph.nodes.len(), 4, "{case}: no id is reserved");
            }
        }
    }
}

#[test]
fn a_cut_keeps_the_latest_steps_that_fit_and_they_undo() {
    // Oldest first. The node above the bound makes the middle step not fit, so the oldest
    // goes with it, though it would fit on its own.
    let step = |edits| SavedStep { edits, label: None };
    let fits = step(vec![SavedEdit::Remove { node: NodeId(1) }]);
    let history = SavedHistory {
        undo: vec![
            fits.clone(),
            step(vec![SavedEdit::Remove {
                node: NodeId(MAX_LOADED_ID + 1),
            }]),
            step(vec![SavedEdit::Restore {
                node: saved_walk(1),
            }]),
            step(vec![SavedEdit::Remove { node: NodeId(1) }]),
        ],
        redo: vec![step(vec![SavedEdit::Remove { node: NodeId(9) }]), fits],
    };
    let loaded = Graph::load(&chain_with(history), &mut nodes()).unwrap();
    assert_eq!(
        loaded.history_dropped,
        Some(HistoryDropped::Mismatched { undo: 2, redo: 1 }),
        "the oldest two steps to undo and the last step to redo"
    );
    let mut graph = loaded.graph;
    assert_eq!(graph.nodes.len(), 4, "no id is reserved for the cut steps");
    assert!(
        graph.undo(&mut nodes()).unwrap().is_step(),
        "the latest step"
    );
    assert!(!graph.exists(NodeId(1)), "which removed node 1");
    assert!(
        graph.undo(&mut nodes()).unwrap().is_step(),
        "the one before"
    );
    assert!(graph.exists(NodeId(1)), "which put it back");
    assert!(!graph.can_undo(), "and no more");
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
                SavedEdit::Connect(Connection::forward(NodeId(0).output(0), NodeId(3).input(0))),
            ]],
        ),
    ];
    for (case, steps) in cases {
        let history = SavedHistory {
            undo: steps
                .into_iter()
                .map(|edits| SavedStep { edits, label: None })
                .collect(),
            redo: Vec::new(),
        };
        let loaded = Graph::load(&chain_with(history.clone()), &mut nodes()).unwrap();
        assert!(loaded.history_dropped.is_none(), "{case}: kept");
        assert_eq!(loaded.graph.save().history, history, "{case}: as saved");
    }
}

#[test]
fn a_load_that_isnt_whole_drops_the_history() {
    let history = SavedHistory {
        undo: vec![SavedStep {
            edits: vec![SavedEdit::Remove { node: NodeId(0) }],
            label: None,
        }],
        redo: Vec::new(),
    };
    let mut unbuilt = chain_with(history.clone());
    unbuilt.nodes[3].description = describe("plugin");
    let mut unconnected = chain_with(history);
    unconnected
        .connections
        .push(Connection::forward(NodeId(0).output(0), NodeId(9).input(0)));
    for (case, saved) in [("unbuilt", unbuilt), ("unconnected", unconnected)] {
        let loaded = Graph::load(&saved, &mut nodes()).unwrap();
        assert_eq!(
            loaded.history_dropped,
            Some(HistoryDropped::Incomplete),
            "{case}: dropped"
        );
        assert!(!loaded.graph.can_undo(), "{case}: nothing to undo");
    }

    let mut unbuilt = chain_with(SavedHistory::default());
    unbuilt.nodes[3].description = describe("plugin");
    let loaded = Graph::load(&unbuilt, &mut nodes()).unwrap();
    assert!(
        loaded.history_dropped.is_none(),
        "an empty history isn't dropped"
    );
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
        reloaded.undo(&mut nodes()).map(|walked| walked.is_step()),
        Ok(true),
        "a factory that works"
    );
}

#[test]
fn a_diverged_undo_journals_the_cleared_history() {
    let (mut graph, [_, jitter, last, spare]) = chain();
    graph.remove(jitter);
    super::wiring::connect(
        &mut graph.ports,
        Connection::forward(spare.output(0), last.input(0)),
    )
    .unwrap();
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
        undo: vec![SavedStep::default(), SavedStep::default()],
        redo: vec![SavedStep::default()],
    };
    let messages = [
        (
            HostEdit::BeginGroup { label: None },
            "start a group of edits",
        ),
        (
            HostEdit::BeginGroup {
                label: Some(alloc::string::String::from("RSI period 34")),
            },
            "start a group of edits: RSI period 34",
        ),
        (HostEdit::EndGroup, "end a group of edits"),
        (
            HostEdit::Undo {
                edits: vec![HostEdit::BeginGroup { label: None }],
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

/// [`chain`] with window `LEFT` and chart 0 in it, which [`line`] draws on.
fn charted_chain() -> Graph {
    let (mut graph, _) = chain();
    assert!(graph.add_window(LEFT));
    assert_eq!(graph.add_chart(hourly("BTC", LEFT)), Ok(ChartId(0)));
    graph
}

/// Each drawing's id and state, in drawing order.
fn drawn(graph: &Graph) -> Vec<(u64, Vec<u8>)> {
    graph
        .drawings()
        .map(|(id, drawing)| (id.0, drawing.state.clone()))
        .collect()
}

#[test]
fn an_undo_after_a_reload_takes_back_a_drawing_move() {
    let mut graph = charted_chain();
    let id = graph.add_drawing(line(&[1])).unwrap();
    graph.begin_group();
    graph.set_drawing_state(id, vec![2]);
    graph.set_drawing_state(id, vec![3]);
    graph.end_group();
    let mut reloaded = reload(&graph);
    let mut built = nodes();
    assert_eq!(
        reloaded.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the move"
    );
    assert_eq!(drawn(&reloaded), [(0, vec![1])], "back where it was drawn");
    assert_eq!(
        reloaded.redo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the move again"
    );
    assert_eq!(drawn(&reloaded), [(0, vec![3])], "where it was dragged to");
    assert_eq!(
        reloaded.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the move"
    );
    assert_eq!(
        reloaded.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the add"
    );
    assert_eq!(drawn(&reloaded), [], "no drawing left");
}

#[test]
fn a_save_numbers_the_drawings_its_history_puts_back_after_the_graphs() {
    let mut graph = charted_chain();
    graph.add_drawing(line(&[1])).unwrap();
    let removed = graph.add_drawing(line(&[2])).unwrap();
    graph.add_drawing(line(&[3])).unwrap();
    graph.remove_drawing(removed);
    let saved = graph.save();
    assert_eq!(
        saved.history.undo.last().map(|step| &step.edits),
        Some(&vec![SavedEdit::AddDrawing {
            id: DrawingId(2),
            drawing: line(&[2]),
        }]),
        "the removed drawing comes after the two saved"
    );
    let mut reloaded = reload(&graph);
    assert_eq!(reloaded.save(), saved, "a reload saves the same");
    assert_eq!(
        reloaded.add_drawing(line(&[4])),
        Ok(DrawingId(3)),
        "a new drawing gets no id the history names"
    );
    let mut built = nodes();
    assert_eq!(
        reloaded.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the new drawing"
    );
    assert_eq!(
        reloaded.undo(&mut built).map(|walked| walked.is_step()),
        Ok(true),
        "the remove"
    );
    assert_eq!(
        drawn(&reloaded),
        [(0, vec![1]), (1, vec![3]), (2, vec![2])],
        "the removed drawing is back, drawn last"
    );
}

#[test]
fn a_replay_of_a_reloaded_graph_repeats_its_drawing_undos() {
    let mut graph = charted_chain();
    let id = graph.add_drawing(line(&[1])).unwrap();
    graph.set_drawing_state(id, vec![2]);
    graph.remove_drawing(id);
    let mut reloaded = reload(&graph);
    let mut built = nodes();
    assert!(reloaded.undo(&mut built).unwrap().is_step());
    assert!(reloaded.undo(&mut built).unwrap().is_step());
    reloaded.step(Timestamp(10)).unwrap();
    let (replayed, results) = replay_all(&reloaded, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "every step replays");
    assert_eq!(drawn(&replayed), [(0, vec![1])], "the drawing as undone");
    assert_eq!(
        replayed.save(),
        reloaded.save(),
        "the same graph and history"
    );
}

#[test]
fn a_history_that_names_a_drawing_where_it_isnt_is_dropped() {
    let one = |edit: SavedEdit| SavedHistory {
        undo: vec![SavedStep {
            edits: vec![edit],
            label: None,
        }],
        redo: Vec::new(),
    };
    let mut drawn_once = charted_chain().save();
    drawn_once.history = SavedHistory::default();
    drawn_once.drawings = vec![line(&[1])];
    let cases = [
        (
            "a set of a missing drawing",
            one(SavedEdit::SetDrawing {
                id: DrawingId(1),
                state: vec![2],
            }),
        ),
        (
            "a remove of a missing drawing",
            one(SavedEdit::RemoveDrawing { id: DrawingId(1) }),
        ),
        (
            "an add of a drawing the graph has",
            one(SavedEdit::AddDrawing {
                id: DrawingId(0),
                drawing: line(&[2]),
            }),
        ),
    ];
    for (case, history) in cases {
        let saved = SavedGraph {
            history,
            ..drawn_once.clone()
        };
        let loaded = Graph::load(&saved, &mut nodes()).unwrap();
        assert_eq!(
            loaded.history_dropped,
            Some(HistoryDropped::Mismatched { undo: 1, redo: 0 }),
            "{case}: cut"
        );
    }
    let fits = one(SavedEdit::SetDrawing {
        id: DrawingId(0),
        state: vec![2],
    });
    let saved = SavedGraph {
        history: fits,
        ..drawn_once
    };
    assert!(
        Graph::load(&saved, &mut nodes())
            .unwrap()
            .history_dropped
            .is_none(),
        "a set of a drawing the graph has fits"
    );
}
