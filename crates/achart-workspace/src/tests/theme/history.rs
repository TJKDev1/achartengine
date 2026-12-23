//! Tests of the saved history of a file whose `theme` members a read turns into settings layers:
//! its older steps that add or close a themed window or chart still undo and redo (#458).

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_core::{ChartState, Graph, SavedEdit, SavedHistory, SavedStep, SettingsLayer, WindowId};
use achart_view::{Chart, ChartId, ChartLayout, ChartRange, Direction, PaneLayout, Place};

use crate::tests::{add_chart, beside, factory, read_clean};
use crate::{SavedWindow, ThemeScope, Workspace};

/// A `theme` member that sets `color.up`.
const MEMBER: &str = r##"{"values": {"color.up": "#123456"}}"##;

/// `text`, a workspace, with [`MEMBER`] on each window and chart of `scopes` in its layouts.
fn with_members(text: &str, scopes: &[ThemeScope]) -> String {
    let at = text.find("\"layouts\": [").unwrap();
    let (graph, layouts) = text.split_at(at);
    let mut layouts = layouts.to_owned();
    for scope in scopes {
        let part = match scope {
            ThemeScope::Window(window) => format!("\"window\": {},", window.0),
            ThemeScope::Chart(chart) => format!("\"chart\": {},", chart.0),
        };
        assert!(layouts.contains(&part), "{part} in {layouts}");
        layouts = layouts.replacen(&part, &format!("{part} \"theme\": {MEMBER},"), 1);
    }
    format!("{graph}{layouts}")
}

/// A layout of `charts`, side by side, each showing every row.
fn layout(charts: &[ChartId]) -> ChartLayout {
    let chart = || Chart {
        range: ChartRange::All,
        panes: PaneLayout::default(),
        link: None,
    };
    let (&first, rest) = charts.split_first().unwrap();
    let mut layout = ChartLayout::single(first, chart());
    let mut last = first;
    for &id in rest {
        let next_to = beside(last, Direction::LeftToRight, Place::After);
        layout.split(next_to, id, chart()).unwrap();
        last = id;
    }
    layout
}

/// The theme layer `graph` holds for `scope`.
fn theme_layer(graph: &Graph, scope: ThemeScope) -> Option<SettingsLayer> {
    graph.layer(&scope.key()).cloned()
}

/// A graph from before #458, saved with its windows: chart `added` in window 0, added in a
/// step; window 5 with a chart, added in one step; and chart `closed` in window 0, added, closed
/// and the close undone, so the close is to redo. Gives the graph, the file with a `theme`
/// member on `added`, `closed` and window 5, and those scopes.
fn older_file() -> (Graph, String, [ThemeScope; 3]) {
    let mut graph = Graph::with_seed(1);
    assert!(graph.add_window(WindowId(0)));
    let added = add_chart(&mut graph, 0, "added");
    graph.begin_group();
    assert!(graph.add_window(WindowId(5)));
    let in_new = add_chart(&mut graph, 5, "");
    graph.end_group();
    let closed = add_chart(&mut graph, 0, "closed");
    assert!(graph.remove_chart(closed).is_some());
    assert!(graph.undo(&mut factory).unwrap().is_step());
    let windows = vec![
        SavedWindow::new(0, Some(layout(&[added, closed])), Vec::new()),
        SavedWindow::new(5, Some(layout(&[in_new])), Vec::new()),
    ];
    let text = Workspace {
        graph: graph.save(),
        windows,
        shells: BTreeMap::new(),
        stores: crate::StoresFolder::Plugins,
    }
    .to_json();
    let scopes = [
        ThemeScope::Chart(added),
        ThemeScope::Chart(closed),
        ThemeScope::Window(WindowId(5)),
    ];
    (graph, with_members(&text, &scopes), scopes)
}

#[test]
fn a_read_removes_a_converted_layer_before_its_window_or_chart_in_the_history() {
    let (_, text, [added, closed, window]) = older_file();
    let read = read_clean(&text);
    let remove = |scope: ThemeScope| SavedEdit::RemoveLayer { key: scope.key() };
    let history = &read.graph.history;
    let closed_id = ChartId(2);
    assert_eq!(closed, ThemeScope::Chart(closed_id));
    assert_eq!(
        history.redo,
        vec![SavedStep {
            edits: vec![remove(closed), SavedEdit::RemoveChart { id: closed_id }],
            label: None,
        }],
        "the close to redo removes the layer first"
    );
    let undo: Vec<&Vec<SavedEdit>> = history
        .undo
        .iter()
        .rev()
        .take(3)
        .map(|step| &step.edits)
        .collect();
    assert_eq!(
        undo[0],
        &vec![remove(closed), SavedEdit::RemoveChart { id: closed_id }]
    );
    assert_eq!(
        undo[1]
            .iter()
            .filter(|edit| **edit == remove(window))
            .count(),
        1,
        "{:?}",
        undo[1]
    );
    let at = |edit: &SavedEdit| undo[1].iter().position(|e| e == edit).unwrap();
    assert_eq!(
        at(&remove(window)) + 1,
        at(&SavedEdit::RemoveWindow { id: WindowId(5) }),
        "right before the window's removal"
    );
    assert_eq!(undo[2].first(), Some(&remove(added)), "{:?}", undo[2]);
}

#[test]
fn older_steps_of_a_themed_window_or_chart_undo_and_redo_with_its_converted_layer() {
    let (_, text, scopes) = older_file();
    let [added, closed, window] = scopes;
    let read = read_clean(&text);
    let saved: Vec<SettingsLayer> = scopes
        .iter()
        .map(|scope| read.graph.layers.get(&scope.key()).cloned().unwrap())
        .collect();
    let loaded = Graph::load(&read.graph, &mut factory).unwrap();
    assert_eq!(loaded.history_dropped, None, "the history fits");
    let mut graph = loaded.graph;
    let has = |graph: &Graph| scopes.map(|scope| theme_layer(graph, scope).is_some());

    // The close of `closed`, to redo, takes its layer, and an undo brings the same bytes back.
    assert!(graph.redo(&mut factory).unwrap().is_step());
    assert_eq!(has(&graph), [true, false, true]);
    assert!(graph.undo(&mut factory).unwrap().is_step());
    assert_eq!(theme_layer(&graph, closed).as_ref(), saved.get(1));

    // The adds of `closed`, of window 5 with its chart and of `added` undo with their layers.
    let expected = [
        [true, false, true],
        [true, false, false],
        [false, false, false],
    ];
    for (step, expected) in expected.into_iter().enumerate() {
        assert!(graph.undo(&mut factory).unwrap().is_step(), "undo {step}");
        assert_eq!(has(&graph), expected, "after undo {step}");
    }
    for step in 0..3 {
        assert!(graph.redo(&mut factory).unwrap().is_step(), "redo {step}");
    }
    for (scope, layer) in [added, closed, window].into_iter().zip(&saved) {
        assert_eq!(theme_layer(&graph, scope).as_ref(), Some(layer), "{scope}");
    }
}

/// What a read makes of `undo` and `redo`, the history of a graph whose chart 0, in window 0,
/// has a `theme` member.
fn read_history(undo: Vec<Vec<SavedEdit>>, redo: Vec<Vec<SavedEdit>>) -> SavedHistory {
    let mut graph = Graph::with_seed(1);
    assert!(graph.add_window(WindowId(0)));
    let chart = add_chart(&mut graph, 0, "");
    let mut saved = graph.save();
    let steps = |list: Vec<Vec<SavedEdit>>| -> Vec<SavedStep> {
        list.into_iter()
            .map(|edits| SavedStep { edits, label: None })
            .collect()
    };
    saved.history = SavedHistory {
        undo: steps(undo),
        redo: steps(redo),
    };
    let workspace = Workspace {
        graph: saved,
        windows: vec![SavedWindow::new(0, Some(layout(&[chart])), Vec::new())],
        shells: BTreeMap::new(),
        stores: crate::StoresFolder::Plugins,
    };
    let text = with_members(&workspace.to_json(), &[ThemeScope::Chart(chart)]);
    read_clean(&text).graph.history
}

#[test]
fn only_the_first_removal_of_a_themed_chart_removes_its_layer() {
    let scope = ThemeScope::Chart(ChartId(0));
    let remove_chart = || SavedEdit::RemoveChart { id: ChartId(0) };
    let add_chart = || SavedEdit::AddChart {
        id: ChartId(0),
        chart: ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(0),
        },
    };
    let remove_layer = || SavedEdit::RemoveLayer { key: scope.key() };
    let set_layer = || SavedEdit::SetLayer {
        key: scope.key(),
        layer: SettingsLayer {
            scope: scope.layer_scope(),
            version: 1,
            values: vec![0x80],
        },
    };
    // Each stack runs from its end. An add of the chart doesn't bring its theme layer back.
    let three = vec![
        vec![remove_chart()],
        vec![add_chart()],
        vec![remove_chart()],
    ];
    let history = read_history(three.clone(), three);
    let first = vec![
        vec![remove_chart()],
        vec![add_chart()],
        vec![remove_layer(), remove_chart()],
    ];
    let edits = |steps: &[SavedStep]| -> Vec<Vec<SavedEdit>> {
        steps.iter().map(|step| step.edits.clone()).collect()
    };
    assert_eq!(edits(&history.undo), first);
    assert_eq!(edits(&history.redo), first);
    // An edit of the layer itself counts.
    let removed = vec![vec![remove_chart()], vec![remove_layer()]];
    assert_eq!(
        edits(&read_history(removed.clone(), Vec::new()).undo),
        removed
    );
    let set = vec![
        vec![remove_chart()],
        vec![set_layer()],
        vec![remove_layer()],
    ];
    let history = read_history(Vec::new(), set);
    assert_eq!(
        edits(&history.redo),
        vec![
            vec![remove_layer(), remove_chart()],
            vec![set_layer()],
            vec![remove_layer()],
        ]
    );
}
