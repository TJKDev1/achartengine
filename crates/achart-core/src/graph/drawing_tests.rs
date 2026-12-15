//! Tests of the drawings the graph keeps: their edits, undo and redo, and replays (ADR 0038),
//! and their placements on a chart's pane (#421).

use super::chart_tests::{LEFT, hourly, redo, undo};
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::{Graph, ReplayError};
use crate::chart::ChartId;
use crate::column::Timestamp;
use crate::drawing::{Drawing, DrawingId, DrawingPlacement};
use crate::journal::{HostEdit, JournalStep};
use crate::series::PaneId;
use alloc::borrow::ToOwned;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// The chart [`charted`] adds.
const CHART: ChartId = ChartId(0);

/// A trendline-like drawing whose state is `state`, on pane 0 of [`CHART`] and its main axis.
pub(super) fn line(state: &[u8]) -> Drawing {
    on(CHART, 0, state)
}

/// A trendline-like drawing whose state is `state`, on pane `pane` of `chart` and its main
/// axis.
pub(super) fn on(chart: ChartId, pane: u64, state: &[u8]) -> Drawing {
    Drawing {
        tool: "line".to_owned(),
        state: state.to_vec(),
        placement: DrawingPlacement {
            chart,
            pane: PaneId(pane),
            axis: None,
        },
    }
}

/// The edits that add window `LEFT` and [`CHART`] in it, as [`charted`] makes them.
fn chart_edits() -> Vec<HostEdit> {
    vec![
        HostEdit::AddWindow { id: LEFT },
        HostEdit::AddChart {
            id: CHART,
            chart: hourly("BTC", LEFT),
        },
    ]
}

/// A graph seeded with `seed` that has [`CHART`] in window `LEFT`.
fn charted_with_seed(seed: u64) -> Graph {
    let mut graph = Graph::with_seed(seed);
    assert!(graph.add_window(LEFT));
    assert_eq!(graph.add_chart(hourly("BTC", LEFT)), Ok(CHART));
    graph
}

/// [`charted_with_seed`] with the default seed.
fn charted() -> Graph {
    charted_with_seed(0)
}

/// Each drawing's id and state, in draw order.
fn states(graph: &Graph) -> Vec<(u64, Vec<u8>)> {
    graph
        .drawings()
        .map(|(id, drawing)| (id.0, drawing.state.clone()))
        .collect()
}

/// Adds `drawing` to `graph`, which must take it.
fn add(graph: &mut Graph, drawing: Drawing) -> DrawingId {
    graph.add_drawing(drawing).unwrap()
}

#[test]
fn drawings_get_ids_in_order_and_are_drawn_in_that_order() {
    let mut graph = charted();
    let first = add(&mut graph, line(&[1]));
    let second = add(&mut graph, line(&[2]));
    assert_eq!(
        (first, second),
        (DrawingId(0), DrawingId(1)),
        "ids count up"
    );
    assert_eq!(
        states(&graph),
        vec![(0, vec![1]), (1, vec![2])],
        "drawn first to last"
    );
    assert_eq!(graph.drawing(second), Some(&line(&[2])), "found by id");
    assert_eq!(graph.drawing(DrawingId(2)), None, "no third drawing");
}

#[test]
fn setting_and_removing_need_the_drawing() {
    let mut graph = charted();
    let id = add(&mut graph, line(&[1]));
    assert!(graph.set_drawing_state(id, vec![5]), "the drawing exists");
    assert_eq!(states(&graph), vec![(0, vec![5])], "the new state");
    assert!(
        !graph.set_drawing_state(DrawingId(9), vec![6]),
        "there is no drawing 9"
    );
    assert_eq!(graph.remove_drawing(id), Some(line(&[5])), "removed");
    assert_eq!(graph.remove_drawing(id), None, "already gone");
    assert!(
        !graph.set_drawing_state(id, vec![7]),
        "a removed drawing has no state"
    );
    assert_eq!(states(&graph), Vec::new(), "no drawings left");
}

#[test]
fn ids_are_not_handed_out_again() {
    let mut graph = charted();
    let first = add(&mut graph, line(&[1]));
    graph.remove_drawing(first);
    assert_eq!(add(&mut graph, line(&[2])), DrawingId(1), "after a remove");
    undo(&mut graph);
    assert_eq!(
        add(&mut graph, line(&[3])),
        DrawingId(2),
        "after an undone add"
    );
}

#[test]
fn undo_and_redo_take_back_each_drawing_edit() {
    let mut graph = charted();
    let first = add(&mut graph, line(&[1]));
    let second = add(&mut graph, line(&[2]));
    let third = add(&mut graph, line(&[3]));
    graph.set_drawing_state(first, vec![10]);
    graph.remove_drawing(second);
    let edited = states(&graph);
    assert_eq!(
        edited,
        vec![(0, vec![10]), (2, vec![3])],
        "the edits were made"
    );

    undo(&mut graph);
    assert_eq!(
        states(&graph),
        vec![(0, vec![10]), (1, vec![2]), (2, vec![3])],
        "the removed drawing is back in its place"
    );
    undo(&mut graph);
    assert_eq!(
        states(&graph),
        vec![(0, vec![1]), (1, vec![2]), (2, vec![3])],
        "the old state is back"
    );
    undo(&mut graph);
    assert_eq!(graph.drawing(third), None, "the add is taken back");

    redo(&mut graph);
    redo(&mut graph);
    redo(&mut graph);
    assert_eq!(states(&graph), edited, "the redos make the edits again");
    assert_eq!(
        add(&mut graph, line(&[4])),
        DrawingId(3),
        "putting an old drawing back keeps the next id"
    );
}

#[test]
fn drawing_and_node_edits_share_one_history() {
    let mut graph = charted();
    let walk = graph.add_node(
        alloc::boxed::Box::new(RandomWalk::new(100.0)),
        describe("walk"),
    );
    add(&mut graph, line(&[1]));
    undo(&mut graph);
    assert_eq!(states(&graph), Vec::new(), "the later edit goes first");
    assert!(graph.exists(walk), "the node stays for the next undo");
    undo(&mut graph);
    assert!(!graph.exists(walk), "then the node goes");
}

#[test]
fn a_group_of_drawing_edits_is_one_step() {
    let mut graph = charted();
    let id = add(&mut graph, line(&[1]));
    graph.begin_group();
    graph.set_drawing_state(id, vec![2]);
    graph.set_drawing_state(id, vec![3]);
    graph.end_group();
    undo(&mut graph);
    assert_eq!(states(&graph), vec![(0, vec![1])], "both sets taken back");
}

#[test]
fn the_journal_records_drawing_edits_and_a_replay_repeats_them() {
    let mut graph = charted_with_seed(3);
    let first = add(&mut graph, line(&[1]));
    add(&mut graph, line(&[2]));
    graph.set_drawing_state(first, vec![4]);
    graph.remove_drawing(first);
    undo(&mut graph);
    graph.step(Timestamp(10)).unwrap();
    let edits = &graph.journal().steps.first().unwrap().edits;
    assert_eq!(
        edits.get(..2),
        Some(chart_edits().as_slice()),
        "the chart first"
    );
    assert_eq!(
        edits.get(2..),
        Some(
            [
                HostEdit::AddDrawing {
                    id: DrawingId(0),
                    drawing: line(&[1]),
                },
                HostEdit::AddDrawing {
                    id: DrawingId(1),
                    drawing: line(&[2]),
                },
                HostEdit::SetDrawing {
                    id: DrawingId(0),
                    state: vec![4],
                },
                HostEdit::RemoveDrawing { id: DrawingId(0) },
                HostEdit::Undo {
                    edits: vec![HostEdit::AddDrawing {
                        id: DrawingId(0),
                        drawing: line(&[4]),
                    }],
                },
            ]
            .as_slice()
        ),
        "every edit, the undo's too"
    );
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "the replay applies every edit");
    assert_eq!(states(&replayed), states(&graph), "the same drawings");
    assert_eq!(
        replayed.save().history,
        graph.save().history,
        "a replay builds the same history"
    );
}

#[test]
fn a_replay_refuses_drawing_edits_that_do_not_fit() {
    let id = DrawingId(0);
    let cases = [
        (
            "an add of an id the graph has",
            vec![
                HostEdit::AddDrawing {
                    id,
                    drawing: line(&[1]),
                },
                HostEdit::AddDrawing {
                    id,
                    drawing: line(&[2]),
                },
            ],
        ),
        (
            "a set of a drawing the graph lacks",
            vec![HostEdit::SetDrawing { id, state: vec![] }],
        ),
        (
            "a remove of a drawing the graph lacks",
            vec![HostEdit::RemoveDrawing { id }],
        ),
    ];
    for (case, edits) in cases {
        let last = edits.last().cloned().unwrap();
        let step = JournalStep {
            edits,
            now: Timestamp(10),
            entries: Vec::new(),
        };
        let mut graph = charted();
        let result = graph.replay(&step, &mut factory(RandomWalk::new(100.0)));
        assert_eq!(result, Err(ReplayError::Diverged { edit: last }), "{case}");
    }
}

#[test]
fn a_replayed_add_moves_the_next_id_past_it() {
    let step = JournalStep {
        edits: vec![HostEdit::AddDrawing {
            id: DrawingId(4),
            drawing: line(&[1]),
        }],
        now: Timestamp(10),
        entries: Vec::new(),
    };
    let mut graph = charted();
    graph
        .replay(&step, &mut factory(RandomWalk::new(100.0)))
        .unwrap();
    assert_eq!(add(&mut graph, line(&[2])), DrawingId(5), "the next id");
}

#[test]
fn drawing_edits_read_as_sentences() {
    let id = DrawingId(3);
    let cases = [
        (
            HostEdit::AddDrawing {
                id,
                drawing: line(&[]),
            },
            "add drawing 3, made with the tool line",
        ),
        (
            HostEdit::SetDrawing { id, state: vec![] },
            "change the state of drawing 3",
        ),
        (HostEdit::RemoveDrawing { id }, "remove drawing 3"),
    ];
    for (edit, expected) in cases {
        assert_eq!(edit.to_string(), expected, "{edit:?}");
    }
}
