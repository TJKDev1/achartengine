//! Tests of the drawings' placements in `workspace.json` (#421): where a read puts the drawings
//! of a file from before placements, how it fixes the history to match, and the files it
//! refuses.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_core::{
    ChartState, Drawing, DrawingId, DrawingPlacement, Graph, HistoryDropped, SavedEdit, SavedStep,
    WindowId,
};
use achart_view::{ChartId, PaneId};

use super::{clean, factory, read_clean};
use crate::{ReadError, Workspace};

/// A version 7 file from before #421: windows 0 and 5, each with a layout of one chart, chart 0
/// in window 0 with pane 6 on top, and two drawings without placements, with `history` as its
/// `history` member. The layouts are listed with key 5 first.
fn before_placements(history: &str) -> String {
    format!(
        r#"{{"version": 7, "seed": 0, "nodes": [], "connections": [],
        "drawings": [{{"tool": "t", "state": "01"}}, {{"tool": "t", "state": "02"}}],
        "windows": [0, 5],
        "charts": [{{"chart": 0, "window": 0, "symbol": "", "timeframe": ""}},
            {{"chart": 1, "window": 5, "symbol": "", "timeframe": ""}}],
        "series": [], "layers": [], "history": {history},
        "layouts": [
            {{"window": 5, "layout": {{"chart": 1, "viewport": null,
                "panes": [{{"id": 0, "height": 1.0,
                    "axes": [{{"id": 1, "side": "right", "y": "auto"}}]}}],
                "link": null}}}},
            {{"window": 0, "layout": {{"chart": 0, "viewport": null,
                "panes": [{{"id": 6, "height": 1.0,
                    "axes": [{{"id": 1, "side": "right", "y": "auto"}}]}},
                    {{"id": 2, "height": 1.0,
                    "axes": [{{"id": 3, "side": "right", "y": "auto"}}]}}],
                "link": null}}}}],
        "shells": {{}}}}"#
    )
}

/// Pane 6 of chart 0 on its main axis, where a read puts the drawings of
/// [`before_placements`].
const FIRST: DrawingPlacement = DrawingPlacement {
    chart: ChartId(0),
    pane: PaneId(6),
    axis: None,
};

/// A drawing of tool `t` with the state `state`, on [`FIRST`].
fn drawing(state: u8) -> Drawing {
    Drawing {
        tool: String::from("t"),
        state: vec![state],
        placement: FIRST,
    }
}

/// Chart 0 and window 0's removal, as a step that takes back opening the window.
const CLOSE: &str =
    r#"[{"edit": "remove-chart", "chart": 0}, {"edit": "remove-window", "window": 0}]"#;

#[test]
fn drawings_without_a_placement_go_on_the_lowest_keys_first_chart_and_its_top_pane() {
    let read = read_clean(&before_placements(r#"{"undo": [], "redo": []}"#));
    assert_eq!(
        read.graph.drawings,
        [drawing(1), drawing(2)],
        "window 0 comes before window 5, and pane 6 is chart 0's top pane"
    );
    let written = read_clean(&read.to_json());
    assert_eq!(written.graph, read.graph, "a save writes the placements");
}

/// The steps of a close of chart 0 and window 0 that first take the drawings `drawings`.
fn close_taking(drawings: &[u64]) -> Vec<SavedEdit> {
    let mut step: Vec<SavedEdit> = drawings
        .iter()
        .map(|&id| SavedEdit::RemoveDrawing { id: DrawingId(id) })
        .collect();
    step.push(SavedEdit::RemoveChart { id: ChartId(0) });
    step.push(SavedEdit::RemoveWindow { id: WindowId(0) });
    step
}

#[test]
fn a_redo_that_closes_the_chart_takes_its_drawings_first_and_an_undo_is_cut() {
    let history = format!(
        r#"{{"undo": [{CLOSE}, [{{"edit": "add-drawing", "id": 2, "tool": "t", "state": "03"}}]],
            "redo": [{CLOSE}]}}"#
    );
    let read = read_clean(&before_placements(&history));
    assert_eq!(
        read.graph.history.undo,
        [
            SavedStep {
                edits: close_taking(&[]),
                label: None,
            },
            SavedStep {
                edits: vec![SavedEdit::AddDrawing {
                    id: DrawingId(2),
                    drawing: drawing(3),
                }],
                label: None,
            }
        ],
        "the steps to undo are left as they are"
    );
    assert_eq!(
        read.graph.history.redo,
        [SavedStep {
            edits: close_taking(&[0, 1]),
            label: None,
        }],
        "the redo closes the chart, so it takes the two drawings first"
    );

    let mut loaded = Graph::load(&read.graph, &mut factory).unwrap();
    assert_eq!(
        loaded.history_dropped,
        Some(HistoryDropped::Mismatched { undo: 1, redo: 0 }),
        "the undo that takes back opening chart 0 would take its drawings, so it is cut"
    );
    let graph = &mut loaded.graph;
    let states = |graph: &Graph| -> Vec<u8> {
        graph
            .drawings()
            .filter_map(|(_, drawing)| drawing.state.first().copied())
            .collect()
    };
    assert!(
        graph.undo(&mut factory).unwrap().is_step(),
        "the newer step"
    );
    assert_eq!(states(graph), [1, 2, 3], "puts drawing 2 back");
    assert!(!graph.can_undo(), "the cut step is gone");
    assert!(graph.chart(ChartId(0)).is_some(), "so chart 0 stays");
    assert!(graph.redo(&mut factory).unwrap().is_step());
    assert_eq!(states(graph), [1, 2], "the redo takes drawing 2 again");
    assert!(graph.redo(&mut factory).unwrap().is_step());
    assert_eq!(states(graph), [], "the saved redo closes the chart");
    assert!(graph.chart(ChartId(0)).is_none(), "and the chart");
    assert!(graph.undo(&mut factory).unwrap().is_step());
    assert_eq!(states(graph), [1, 2], "an undo puts them back");
    assert!(graph.chart(ChartId(0)).is_some(), "with the chart");
}

#[test]
fn a_redo_that_puts_a_drawing_back_on_a_closed_chart_is_cut_at_the_load() {
    let history = format!(
        r#"{{"undo": [],
            "redo": [[{{"edit": "add-drawing", "id": 2, "tool": "t", "state": "03"}}], {CLOSE}]}}"#
    );
    let read = read_clean(&before_placements(&history));
    let loaded = Graph::load(&read.graph, &mut factory).unwrap();
    assert_eq!(
        loaded.history_dropped,
        Some(HistoryDropped::Mismatched { undo: 0, redo: 1 }),
        "chart 0 is gone when the later step puts drawing 2 back, so the load cuts it"
    );
    let graph = loaded.graph;
    assert_eq!(graph.drawings().count(), 2, "the drawings load");
    assert_eq!(
        graph.save().history.redo,
        [SavedStep {
            edits: close_taking(&[0, 1]),
            label: None,
        }],
        "the close before it is kept"
    );
}

#[test]
fn a_file_without_a_layout_gets_a_window_of_one_chart_for_its_drawings() {
    let text = r#"{"version": 7, "seed": 0, "nodes": [], "connections": [],
        "drawings": [{"tool": "t", "state": "01"}],
        "windows": [3], "charts": [{"chart": 4, "window": 3, "symbol": "", "timeframe": ""}],
        "series": [], "layers": [],
        "history": {"undo": [[{"edit": "remove-window", "window": 8}],
            [{"edit": "remove-chart", "chart": 6}]], "redo": []},
        "layouts": [], "shells": {}}"#;
    let read = read_clean(text);
    let placement = DrawingPlacement {
        chart: ChartId(7),
        pane: PaneId(0),
        axis: None,
    };
    assert_eq!(
        read.graph.drawings.first().map(|drawing| drawing.placement),
        Some(placement),
        "a chart above chart 6, which the history names, on the default panes' top pane"
    );
    assert_eq!(
        read.graph.charts.get(&ChartId(7)),
        Some(&ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(9),
        }),
        "in a window above window 8, which the history names"
    );
    let keys: Vec<u64> = read.windows.iter().map(|window| window.key).collect();
    assert_eq!(keys, [9], "the new window has a layout of the chart");
    assert_eq!(
        read.unshown_charts(),
        [ChartId(4)],
        "the new chart is shown"
    );
    assert_eq!(Workspace::from_json(&read.to_json()), Ok(clean(read)));
}

#[test]
fn a_file_with_a_placement_on_some_drawings_only_is_refused() {
    let placed = before_placements(r#"{"undo": [], "redo": []}"#).replacen(
        r#"{"tool": "t", "state": "01"}"#,
        r#"{"tool": "t", "state": "01", "placement": {"chart": 1, "pane": 0}}"#,
        1,
    );
    let expected = Err(ReadError::Field {
        path: String::from("drawings"),
        expected: "a placement on every drawing, in the history too, or on none",
    });
    assert_eq!(
        Workspace::from_json(&placed),
        expected,
        "one of two drawings"
    );
    let in_history = placed.replacen(
        r#"{"tool": "t", "state": "02"}"#,
        r#"{"tool": "t", "state": "02", "placement": {"chart": 1, "pane": 0}}"#,
        1,
    );
    let in_history = in_history.replacen(
        r#""history": {"undo": [], "redo": []}"#,
        r#""history": {"undo": [[{"edit": "add-drawing", "id": 2, "tool": "t", "state": "03"}]],
            "redo": []}"#,
        1,
    );
    assert_eq!(
        Workspace::from_json(&in_history),
        expected,
        "a drawing the history puts back"
    );
}

#[test]
fn versions_before_7_read_past_a_placement() {
    let text = before_placements(r#"{"undo": [], "redo": []}"#)
        .replacen(r#""version": 7"#, r#""version": 6"#, 1)
        .replacen(
            r#"{"tool": "t", "state": "01"}"#,
            r#"{"tool": "t", "state": "01", "placement": {"chart": 1, "pane": 0}}"#,
            1,
        );
    let read = read_clean(&text);
    let placements: Vec<DrawingPlacement> = read
        .graph
        .drawings
        .iter()
        .map(|drawing| drawing.placement)
        .collect();
    assert_eq!(
        placements.first().map(|placement| placement.chart),
        placements.get(1).map(|placement| placement.chart),
        "version 6 has no placements, so both drawings go on the same chart"
    );
}

#[test]
fn a_file_without_a_layout_needs_ids_below_2_53_for_the_window_it_gets() {
    let text = |windows: &str, history: &str| {
        format!(
            r#"{{"version": 7, "seed": 0, "nodes": [], "connections": [],
            "drawings": [{{"tool": "t", "state": "01"}}],
            "windows": [{windows}], "charts": [], "series": [], "layers": [],
            "history": {{"undo": [{history}], "redo": []}},
            "layouts": [], "shells": {{}}}}"#
        )
    };
    let refused = Err(ReadError::Field {
        path: String::from("drawings"),
        expected: "drawings that a new window and chart below 2^53 can hold",
    });
    let top = "9007199254740991";
    assert_eq!(
        Workspace::from_json(&text(top, "")),
        refused,
        "window 2^53 - 1 leaves no window id"
    );
    let chart_named = format!(r#"[{{"edit": "remove-chart", "chart": {top}}}]"#);
    assert_eq!(
        Workspace::from_json(&text("", &chart_named)),
        refused,
        "the history names chart 2^53 - 1, which leaves no chart id"
    );
    let below = "9007199254740990";
    let read = read_clean(&text(below, ""));
    let keys: Vec<u64> = read.windows.iter().map(|window| window.key).collect();
    assert_eq!(
        keys,
        [9_007_199_254_740_991],
        "the last window id below 2^53"
    );
}
