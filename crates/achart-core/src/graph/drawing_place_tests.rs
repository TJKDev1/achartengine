//! Tests of where drawings are: on a chart's pane, removed with the chart or the pane in the same
//! undo step, and dropped at a load when their chart is gone (#421).

use super::chart_tests::{LEFT, RIGHT, edits, redo, undo};
use super::drawing_tests::on;
use super::replay_tests::{RandomWalk, factory, replay_all};
use super::series_tests::{BTC, ETH, two_charts};
use super::{
    AppEdit, DroppedDrawing, Graph, HistoryDropped, Missing, ReplayError, SavedEdit, SavedGraph,
    SavedHistory, SavedStep,
};
use crate::chart::ChartId;
use crate::column::Timestamp;
use crate::drawing::{Drawing, DrawingError, DrawingId, DrawingPlacement};
use crate::journal::{HostEdit, JournalStep};
use crate::series::{AxisId, PaneId};
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// Each drawing's id and first state byte, in draw order.
fn drawn(graph: &Graph) -> Vec<(u64, u8)> {
    graph
        .drawings()
        .map(|(id, drawing)| (id.0, drawing.state.first().copied().unwrap_or(0)))
        .collect()
}

/// [`two_charts`] with drawing 0 on BTC's pane 0, drawing 1 on BTC's pane 1, drawing 2 on ETH's
/// pane 0 and drawing 3 on BTC's pane 0 again, each with its number as its state.
fn four_drawings() -> Graph {
    let mut graph = two_charts();
    for (number, (chart, pane)) in [(BTC, 0), (BTC, 1), (ETH, 0), (BTC, 0)]
        .into_iter()
        .enumerate()
    {
        let state = u8::try_from(number).unwrap();
        assert_eq!(
            graph.add_drawing(on(chart, pane, &[state])),
            Ok(DrawingId(u64::from(state)))
        );
    }
    graph
}

#[test]
fn a_drawing_needs_its_chart() {
    let mut graph = two_charts();
    edits(&mut graph);
    let gone = ChartId(7);
    assert_eq!(
        graph.add_drawing(on(gone, 0, &[1])),
        Err(DrawingError::NoSuchChart(gone)),
        "the graph has no chart 7"
    );
    assert_eq!(edits(&mut graph), [], "nothing recorded");
    assert_eq!(drawn(&graph), [], "nothing added");
    assert_eq!(
        graph.add_drawing(on(ETH, 0, &[1])),
        Ok(DrawingId(0)),
        "the refused add took no id"
    );
    assert_eq!(
        DrawingError::NoSuchChart(gone).to_string(),
        "the graph has no chart 7 to show a drawing"
    );
}

#[test]
fn a_pane_lists_its_drawings_with_their_axes_in_drawing_order() {
    let mut graph = four_drawings();
    let on_axis = Drawing {
        placement: DrawingPlacement {
            axis: Some(AxisId(5)),
            ..on(BTC, 0, &[]).placement
        },
        ..on(BTC, 0, &[4])
    };
    assert_eq!(graph.add_drawing(on_axis), Ok(DrawingId(4)));
    let in_pane = |chart, pane| -> Vec<(u64, Option<u64>)> {
        graph
            .drawings_in_pane(chart, PaneId(pane))
            .map(|(id, axis, _)| (id.0, axis.map(|axis| axis.0)))
            .collect()
    };
    assert_eq!(
        in_pane(BTC, 0),
        [(0, None), (3, None), (4, Some(5))],
        "BTC's pane 0"
    );
    assert_eq!(in_pane(BTC, 1), [(1, None)], "BTC's pane 1");
    assert_eq!(in_pane(ETH, 0), [(2, None)], "ETH's pane 0");
    assert_eq!(in_pane(ETH, 1), [], "nothing on ETH's pane 1");
}

#[test]
fn removing_a_chart_takes_its_drawings_in_the_same_step() {
    let mut graph = four_drawings();
    edits(&mut graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(drawn(&graph), [(2, 2)], "only ETH's drawing is left");
    assert_eq!(
        edits(&mut graph),
        [
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveDrawing { id: DrawingId(0) },
            HostEdit::RemoveDrawing { id: DrawingId(1) },
            HostEdit::RemoveDrawing { id: DrawingId(3) },
            HostEdit::RemoveChart { id: BTC },
            HostEdit::EndGroup,
        ],
        "the drawings in drawing order, then the chart"
    );
    undo(&mut graph);
    assert!(graph.chart(BTC).is_some(), "the chart is back");
    assert_eq!(
        drawn(&graph),
        [(0, 0), (1, 1), (2, 2), (3, 3)],
        "one undo puts its drawings back in their places"
    );
    redo(&mut graph);
    assert_eq!(drawn(&graph), [(2, 2)], "the redo takes them again");
    assert!(graph.chart(BTC).is_none());
}

#[test]
fn removing_a_window_takes_the_drawings_on_its_charts() {
    let mut graph = four_drawings();
    assert!(graph.remove_window(LEFT));
    assert_eq!(drawn(&graph), [(2, 2)], "BTC was in the left window");
    undo(&mut graph);
    assert_eq!(drawn(&graph), [(0, 0), (1, 1), (2, 2), (3, 3)], "all back");
    assert!(graph.remove_window(RIGHT));
    assert_eq!(drawn(&graph), [(0, 0), (1, 1), (3, 3)], "ETH's went");
}

#[test]
fn removing_a_pane_takes_its_drawings_with_the_apps_edit() {
    let mut graph = four_drawings();
    edits(&mut graph);
    let removal = AppEdit {
        apply: b"remove pane".to_vec(),
        take_back: b"insert pane".to_vec(),
    };
    graph.remove_pane(BTC, PaneId(0), removal.clone()).unwrap();
    assert_eq!(
        drawn(&graph),
        [(1, 1), (2, 2)],
        "the other pane's and the other chart's stay"
    );
    assert_eq!(
        edits(&mut graph),
        [
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveDrawing { id: DrawingId(0) },
            HostEdit::RemoveDrawing { id: DrawingId(3) },
            HostEdit::App(removal),
            HostEdit::EndGroup,
        ],
        "the drawings, then the app's edit"
    );
    undo(&mut graph);
    assert_eq!(
        drawn(&graph),
        [(0, 0), (1, 1), (2, 2), (3, 3)],
        "one undo puts them back"
    );
}

#[test]
fn a_replay_refuses_drawings_that_their_chart_does_not_hold() {
    let graph = four_drawings();
    let cases = [
        (
            "an add on a chart the graph lacks",
            HostEdit::AddDrawing {
                id: DrawingId(9),
                drawing: on(ChartId(7), 0, &[]),
            },
        ),
        (
            "a remove of a chart with a drawing on it",
            HostEdit::RemoveChart { id: ETH },
        ),
    ];
    for (case, edit) in cases {
        let mut graph = replay_all(&graph, RandomWalk::new(100.0)).0;
        let step = JournalStep {
            edits: vec![edit.clone()],
            now: Timestamp(10),
            entries: Vec::new(),
        };
        let result = graph.replay(&step, &mut factory(RandomWalk::new(100.0)));
        assert_eq!(result, Err(ReplayError::Diverged { edit }), "{case}");
    }
}

/// [`four_drawings`] saved without its history, with ETH left out of the charts.
fn saved_without_eth() -> SavedGraph {
    let mut saved = four_drawings().save();
    saved.history = SavedHistory::default();
    saved.charts.remove(&ETH);
    saved
}

#[test]
fn a_load_drops_and_reports_a_drawing_whose_chart_is_gone() {
    let loaded = Graph::load(&saved_without_eth(), &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(
        loaded.dropped_drawings,
        [DroppedDrawing {
            drawing: on(ETH, 0, &[2]),
            missing: Missing::Chart,
        }],
        "ETH's drawing"
    );
    assert_eq!(
        drawn(&loaded.graph),
        [(0, 0), (1, 1), (2, 3)],
        "the others are numbered from 0 without it"
    );
    assert_eq!(
        loaded.dropped_drawings.first().map(ToString::to_string),
        Some("a drawing made with the tool line was on pane 0 of chart 1, which is gone".into())
    );
    let pane_gone = DroppedDrawing {
        drawing: on(BTC, 2, &[]),
        missing: Missing::Pane,
    };
    assert_eq!(
        pane_gone.to_string(),
        "a drawing made with the tool line was on pane 2 of chart 0, which has no such pane"
    );
}

#[test]
fn a_load_with_every_chart_drops_no_drawing() {
    let saved = four_drawings().save();
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(loaded.dropped_drawings, [], "none dropped");
    assert_eq!(loaded.graph.save(), saved, "the same graph");
}

#[test]
fn a_history_that_names_a_dropped_drawing_is_dropped_and_one_that_does_not_is_renumbered() {
    let mut saved = saved_without_eth();
    saved.history.undo = vec![SavedStep {
        edits: vec![SavedEdit::SetDrawing {
            id: DrawingId(2),
            state: vec![9],
        }],
        label: None,
    }];
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(
        loaded.history_dropped,
        Some(HistoryDropped::Mismatched { undo: 1, redo: 0 }),
        "the step names ETH's drawing"
    );

    saved.history.undo = vec![SavedStep {
        edits: vec![SavedEdit::SetDrawing {
            id: DrawingId(3),
            state: vec![9],
        }],
        label: None,
    }];
    let mut graph = Graph::load(&saved, &mut factory(RandomWalk::new(100.0)))
        .unwrap()
        .graph;
    undo(&mut graph);
    assert_eq!(
        drawn(&graph),
        [(0, 0), (1, 1), (2, 9)],
        "the step finds the last drawing by its new number"
    );
}

#[test]
fn taking_drawings_numbers_the_history_after_the_ones_kept() {
    let mut saved = four_drawings().save();
    // Drawing 4 is one only the history names, which it puts back.
    let put_back = on(BTC, 0, &[4]);
    saved.history = SavedHistory {
        undo: vec![
            SavedStep {
                edits: vec![SavedEdit::AddDrawing {
                    id: DrawingId(4),
                    drawing: put_back.clone(),
                }],
                label: None,
            },
            SavedStep {
                edits: vec![SavedEdit::SetDrawing {
                    id: DrawingId(1),
                    state: vec![7],
                }],
                label: None,
            },
        ],
        redo: vec![SavedStep {
            edits: vec![SavedEdit::RemoveDrawing { id: DrawingId(3) }],
            label: None,
        }],
    };
    let taken = saved.take_drawings(|drawing| drawing.placement.pane == PaneId(1));
    assert_eq!(taken, [on(BTC, 1, &[1])], "the drawing on pane 1");
    assert_eq!(
        saved.drawings,
        [on(BTC, 0, &[0]), on(ETH, 0, &[2]), on(BTC, 0, &[3])],
        "the others in their order"
    );
    assert_eq!(
        saved.history,
        SavedHistory {
            undo: vec![
                SavedStep {
                    edits: vec![SavedEdit::AddDrawing {
                        id: DrawingId(3),
                        drawing: put_back,
                    }],
                    label: None,
                },
                SavedStep {
                    edits: vec![SavedEdit::SetDrawing {
                        id: DrawingId(4),
                        state: vec![7],
                    }],
                    label: None,
                },
            ],
            redo: vec![SavedStep {
                edits: vec![SavedEdit::RemoveDrawing { id: DrawingId(2) }],
                label: None,
            }],
        },
        "kept drawings by their new numbers, the history's next and the taken one last"
    );
    let unchanged = saved.clone();
    assert_eq!(saved.take_drawings(|_| false), [], "nothing taken");
    assert_eq!(saved, unchanged, "nothing renumbered");
}

/// [`four_drawings`] saved with `undo` as its steps to undo.
fn saved_with_undo(undo: Vec<Vec<SavedEdit>>) -> SavedGraph {
    let mut saved = four_drawings().save();
    saved.history = SavedHistory {
        undo: undo
            .into_iter()
            .map(|edits| SavedStep { edits, label: None })
            .collect(),
        redo: Vec::new(),
    };
    saved
}

#[test]
fn a_saved_history_must_take_a_charts_drawings_before_the_chart() {
    let remove_eth = vec![SavedEdit::RemoveChart { id: ETH }];
    let dropped = |undo| {
        Graph::load(&saved_with_undo(undo), &mut factory(RandomWalk::new(100.0)))
            .unwrap()
            .history_dropped
    };
    assert_eq!(
        dropped(vec![remove_eth.clone()]),
        Some(HistoryDropped::Mismatched { undo: 1, redo: 0 }),
        "drawing 2 is still on ETH"
    );
    let first_the_drawing = vec![
        SavedEdit::RemoveDrawing { id: DrawingId(2) },
        SavedEdit::RemoveChart { id: ETH },
    ];
    assert_eq!(dropped(vec![first_the_drawing]), None, "it fits");
    let put_back_on_btc = vec![
        SavedEdit::RemoveDrawing { id: DrawingId(2) },
        SavedEdit::AddDrawing {
            id: DrawingId(2),
            drawing: on(BTC, 0, &[2]),
        },
        SavedEdit::RemoveChart { id: ETH },
    ];
    assert_eq!(
        dropped(vec![put_back_on_btc]),
        None,
        "a drawing put back on another chart counts there"
    );
    let put_back_on_eth = vec![
        SavedEdit::RemoveDrawing { id: DrawingId(0) },
        SavedEdit::AddDrawing {
            id: DrawingId(0),
            drawing: on(ETH, 0, &[0]),
        },
        SavedEdit::RemoveDrawing { id: DrawingId(2) },
        SavedEdit::RemoveChart { id: ETH },
    ];
    assert_eq!(
        dropped(vec![put_back_on_eth]),
        Some(HistoryDropped::Mismatched { undo: 1, redo: 0 }),
        "a drawing put back on ETH counts there"
    );
    let added_on_a_missing_chart = vec![SavedEdit::AddDrawing {
        id: DrawingId(9),
        drawing: on(ChartId(7), 0, &[]),
    }];
    assert_eq!(
        dropped(vec![added_on_a_missing_chart]),
        Some(HistoryDropped::Mismatched { undo: 1, redo: 0 }),
        "a drawing needs its chart"
    );
}
