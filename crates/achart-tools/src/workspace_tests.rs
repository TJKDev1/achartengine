//! Tests of drawings saved in a workspace and loaded back (ADR 0038, ADR 0035).

use achart_core::{Drawing, DrawingId, Graph, Node, NodeDescription, NodeError};
use achart_draw::Color;
use achart_workspace::Workspace;
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use crate::tests::{PANE_0, at, charted, frame, plot};
use crate::{Editor, Tool, Trendline, TrendlineState};

/// A rising trendline and a falling one, with a drawing between them from a tool the app
/// doesn't have.
fn chart() -> (Graph, [TrendlineState; 2]) {
    let rising = TrendlineState {
        start: at(100, 200.0),
        end: at(300, 400.0),
        color: None,
    };
    // Extreme values and a colour of its own, to check that the JSON round trip keeps every
    // bit.
    let falling = TrendlineState {
        start: at(-5, 0.25),
        end: at(i64::MAX, -1e300),
        color: Some(Color {
            r: 0xff,
            g: 0x00,
            b: 0x80,
            a: 0xc0,
        }),
    };
    let mut graph = charted(11);
    graph.add_drawing(trendline(rising)).unwrap();
    graph
        .add_drawing(Drawing {
            tool: "fibonacci".to_owned(),
            state: vec![0x91, 0x07],
            placement: PANE_0,
        })
        .unwrap();
    graph.add_drawing(trendline(falling)).unwrap();
    (graph, [rising, falling])
}

fn trendline(state: TrendlineState) -> Drawing {
    Drawing {
        tool: Trendline::KIND.to_owned(),
        state: state.encode(),
        placement: PANE_0,
    }
}

/// Saves `graph` as workspace.json text and loads it back from the text.
fn through_json(graph: &Graph) -> Graph {
    let workspace = Workspace {
        graph: graph.save(),
        windows: Vec::new(),
        shells: BTreeMap::new(),
        stores: achart_workspace::StoresFolder::Plugins,
    };
    let read = Workspace::from_json(&workspace.to_json()).unwrap();
    assert_eq!(read.warnings, [], "round-trip leaves no warnings");
    let mut no_nodes = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Err(NodeError {
            message: "the chart has no nodes".to_owned(),
        })
    };
    Graph::load(&read.workspace.graph, &mut no_nodes)
        .unwrap()
        .graph
}

#[test]
fn a_trendline_survives_workspace_json() {
    let (graph, [rising, falling]) = chart();
    let mut loaded = through_json(&graph);
    let lines: Vec<(DrawingId, TrendlineState)> = loaded
        .drawings()
        .filter(|(_, drawing)| drawing.tool == Trendline::KIND)
        .map(|(id, drawing)| (id, TrendlineState::decode(&drawing.state).unwrap()))
        .collect();
    assert_eq!(
        lines,
        vec![(DrawingId(0), rising), (DrawingId(2), falling)],
        "both lines, exactly, in their order"
    );
    let mut no_nodes = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Err(NodeError {
            message: "the chart has no nodes".to_owned(),
        })
    };
    // Bounded, so a history that never empties fails instead of hanging.
    let undone = (0..10)
        .take_while(|_| loaded.undo(&mut no_nodes).unwrap().is_step())
        .count();
    assert_eq!(
        undone, 3,
        "the three adds made before the save, and not the load"
    );
    assert_eq!(loaded.drawings().count(), 0, "undone");
}

#[test]
fn a_loaded_trendline_draws_as_the_saved_one_did() {
    let (graph, _) = chart();
    let tools: [&dyn Tool; 1] = [&Trendline];
    let editor = Editor::new(5.0);
    let before = editor.draw(&graph, &tools, &plot(&frame())).unwrap();
    let after = editor
        .draw(&through_json(&graph), &tools, &plot(&frame()))
        .unwrap();
    assert_eq!(after, before, "the same commands and shapes");
    assert!(!after.commands.is_empty(), "the lines are drawn");
}

#[test]
fn a_drawing_from_a_missing_tool_is_kept_through_saves() {
    let (graph, _) = chart();
    let once = through_json(&graph);
    let twice = through_json(&once);
    assert_eq!(
        twice.save(),
        graph.save(),
        "every drawing, the unknown one too"
    );
}
