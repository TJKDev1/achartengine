//! Tests of writing a workspace and reading it back, and of rebuilding its graph (#128).

use achart_abi::SettingsCodec;
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::Settings;
use achart_core::{
    AppEdit, Change, ChartState, Column, ColumnType, ColumnValues, Connection, Context, Dataset,
    Drawing, DrawingId, Graph, Input, LayerScope, Node, NodeDescription, NodeError, NodeId, Owner,
    SavedEdit, SavedGraph, SavedHistory, SavedNode, SavedSeries, Schema, Series, SeriesId,
    SettingsLayer, Timestamp, WindowId,
};
use achart_view::{
    AxisId, AxisScale, AxisSide, Chart, ChartId, ChartLayout, ChartLayoutError, Direction,
    LayoutError, LayoutNode, LinkGroup, Pane, PaneId, PaneLayout, Place, Span, Split, SplitChild,
    SplitId, Viewport, ViewportError, YAxis, YRange,
};

use crate::{
    FORMAT_VERSION, MAX_WINDOW_KEY, ReadError, SavedTheme, SavedWindow, SyntaxError, WindowsError,
    Workspace,
};

/// A source of one `close` per step, drawn from its random numbers.
#[derive(Debug)]
struct Noise;

impl Node for Noise {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![closes()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let close = context.rng().next_f64();
        let bar = Dataset::new(
            vec![Column::new("close", ColumnValues::F64(vec![close]))],
            None,
        )
        .unwrap();
        Ok(vec![vec![Change::Reset(bar)]])
    }
}

/// Passes its input on.
#[derive(Debug)]
struct Pass;

impl Node for Pass {
    fn inputs(&self) -> Vec<Schema> {
        vec![closes()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![closes()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(inputs[0].dataset.clone())]])
    }
}

fn closes() -> Schema {
    Schema {
        columns: vec![achart_core::ColumnSpec::new("close", ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    }
}

/// Builds `noise` and `pass` nodes, as a host whose other plugins aren't installed.
fn factory(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    match description.kind.as_str() {
        "noise" => Ok(Box::new(Noise)),
        "pass" => Ok(Box::new(Pass)),
        other => Err(NodeError {
            message: format!("the plugin {other} isn't installed"),
        }),
    }
}

fn describe(kind: &str, settings: &Settings) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: settings.encode().unwrap(),
        settings_version: 1,
    }
}

fn layout() -> PaneLayout {
    PaneLayout::new(vec![
        Pane {
            id: PaneId(4),
            height: 2.0,
            axes: vec![
                YAxis {
                    id: AxisId(7),
                    side: AxisSide::Right,
                    y: YRange::Auto,
                    scale: AxisScale::Linear,
                },
                YAxis {
                    id: AxisId(8),
                    side: AxisSide::Hidden,
                    y: YRange::Fixed(Span::new(0.0, 1000.0)),
                    scale: AxisScale::Linear,
                },
            ],
        },
        Pane {
            id: PaneId(5),
            height: 1.0,
            axes: vec![YAxis {
                id: AxisId(9),
                side: AxisSide::Left,
                y: YRange::Auto,
                scale: AxisScale::Linear,
            }],
        },
    ])
    .unwrap()
}

/// A graph of `noise → pass`, with a removed node between them, and two windows of charts.
fn saved_chart() -> (Graph, Workspace) {
    let mut graph = Graph::with_seed(11);
    let noise = graph
        .add_described(
            describe("noise", &Settings::new().with("scale", 2.5)),
            &mut factory,
        )
        .unwrap();
    let removed = graph
        .add_described(describe("noise", &Settings::new()), &mut factory)
        .unwrap();
    let pass = graph
        .add_described(
            describe("pass", &Settings::new().with("label", "a \"b\"")),
            &mut factory,
        )
        .unwrap();
    graph.remove(removed);
    graph.connect(noise.output(0), pass.input(0)).unwrap();
    for (window, panel) in [(3, pass), (8, noise)] {
        assert!(graph.add_window(WindowId(window)));
        graph
            .set_owner(panel, Some(Owner::Window(WindowId(window))))
            .unwrap();
    }
    graph.add_drawing(Drawing {
        tool: String::from("trendline"),
        state: vec![0x92, 0x01, 0xff],
    });
    let workspace = Workspace {
        graph: graph.save(),
        windows: saved_windows([pass, noise]),
        shells: BTreeMap::from([(String::from("a \"b\""), vec![0x00, 0xff])]),
    };
    (graph, workspace)
}

/// A chart's theme layer: `color.up` black in dark mode, and a name that isn't a token.
fn dark_up() -> SavedTheme {
    SavedTheme {
        dark: strings(&[("color.up", "#000000"), ("not.a-token", "x")]),
        ..SavedTheme::new()
    }
}

/// A window of one chart, a window of three charts, one with a range and two that show every
/// row, with the first of `panels`, and a window of the second of `panels` alone, in the order
/// of their keys.
fn saved_windows(panels: [NodeId; 2]) -> Vec<SavedWindow> {
    let [panel, alone] = panels;
    let mut viewport = Viewport::new(Timestamp(-10), Timestamp(1_000)).unwrap();
    viewport.y = YRange::Fixed(Span::new(-1.5, 2.0));
    let mut charts = ChartLayout::single(Chart {
        viewport: Some(viewport),
        panes: layout(),
        link: Some(LinkGroup(1)),
        symbol: Some(String::from("a \"b\"")),
    });
    let first = charts.chart_mut(ChartId(0)).unwrap();
    let old = first.panes.set_axis_scale(AxisId(9), AxisScale::Log);
    assert_eq!(old, Ok(AxisScale::Linear), "the scale it had");
    let second = Chart {
        viewport: None,
        panes: PaneLayout::default(),
        link: None,
        symbol: None,
    };
    let below = charts
        .split(
            ChartId(0),
            Direction::TopToBottom,
            Place::After,
            second.clone(),
        )
        .unwrap();
    charts
        .split(below, Direction::LeftToRight, Place::Before, second)
        .unwrap();
    let other = ChartLayout::single(Chart {
        viewport: Some(Viewport::new(Timestamp(0), Timestamp(5)).unwrap()),
        panes: PaneLayout::default(),
        link: Some(LinkGroup(1)),
        symbol: None,
    });
    vec![
        SavedWindow::new(0, Some(other), Vec::new()),
        SavedWindow {
            theme: SavedTheme {
                values: strings(&[("knob.density", "1.5")]),
                ..SavedTheme::new()
            },
            chart_themes: BTreeMap::from([(below, dark_up())]),
            ..SavedWindow::new(3, Some(charts), vec![panel])
        },
        SavedWindow::new(8, None, vec![alone]),
    ]
}

#[test]
fn a_workspace_survives_a_round_trip() {
    let (_, workspace) = saved_chart();
    let text = workspace.to_json();
    assert_eq!(Workspace::from_json(&text), Ok(workspace), "{text}");
}

#[test]
fn only_a_log_axis_writes_its_scale() {
    let (_, workspace) = saved_chart();
    let text = workspace.to_json();
    assert_eq!(
        text.matches(r#""scale": "log""#).count(),
        1,
        "the log axis has a scale and the linear ones don't: {text}"
    );
    assert!(!text.contains(r#""linear""#), "{text}");
    let spelled_out = text.replace(
        "\"y\": \"auto\"\n",
        "\"y\": \"auto\", \"scale\": \"linear\"\n",
    );
    assert_ne!(spelled_out, text, "some axis spelled out as linear");
    assert_eq!(
        Workspace::from_json(&spelled_out),
        Workspace::from_json(&text),
        "\"linear\" reads as a missing scale"
    );
}

#[test]
fn a_loaded_graph_runs_as_the_saved_one_did() {
    let (mut graph, workspace) = saved_chart();
    let read = Workspace::from_json(&workspace.to_json()).unwrap();
    let loaded = Graph::load(&read.graph, &mut factory).unwrap();
    assert!(loaded.unbuilt.is_empty(), "every node builds");
    assert!(loaded.unconnected.is_empty(), "every connection fits");
    let mut rebuilt = loaded.graph;
    assert_eq!(rebuilt.save(), graph.save(), "the same graph");
    for graph in [&mut graph, &mut rebuilt] {
        graph.wake(NodeId::from_index(0));
        graph.step(Timestamp(1)).unwrap();
    }
    assert_eq!(
        rebuilt.outputs_hash(),
        graph.outputs_hash(),
        "the same seed and ids give the same numbers"
    );
}

#[test]
fn a_missing_plugin_is_reported_and_the_rest_loads() {
    let text = r#"{
        "version": 1,
        "seed": 3,
        "nodes": [
            {"id": 0, "kind": "noise", "settings": {}},
            {"id": 1, "kind": "fancy-indicator", "settings": {"period": 14}},
            {"id": 2, "kind": "pass", "settings": {}}
        ],
        "connections": [
            {"from": {"node": 0, "port": 0}, "to": {"node": 1, "port": 0}},
            {"from": {"node": 0, "port": 0}, "to": {"node": 2, "port": 0}}
        ],
        "viewport": null,
        "panes": null,
        "drawings": []
    }"#;
    let workspace = Workspace::from_json(text).unwrap();
    let loaded = Graph::load(&workspace.graph, &mut factory).unwrap();

    let missing: Vec<_> = loaded
        .unbuilt
        .iter()
        .map(|node| (node.node.id, &node.error))
        .collect();
    assert_eq!(
        missing,
        vec![(
            NodeId::from_index(1),
            &NodeError {
                message: String::from("the plugin fancy-indicator isn't installed"),
            }
        )],
        "the node whose plugin is missing"
    );
    let unconnected: Vec<_> = loaded
        .unconnected
        .iter()
        .map(|wire| wire.connection)
        .collect();
    assert_eq!(
        unconnected,
        vec![Connection::forward(
            NodeId::from_index(0).output(0),
            NodeId::from_index(1).input(0)
        )],
        "only the connection to it"
    );

    let mut graph = loaded.graph;
    graph.wake(NodeId::from_index(0));
    graph.step(Timestamp(1)).unwrap();
    assert!(
        graph.output(NodeId::from_index(2).output(0)).is_some(),
        "the rest of the graph runs"
    );

    let mut again = graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    assert_eq!(
        again, workspace.graph,
        "saving again keeps the missing node"
    );
}

#[test]
fn version_2_still_opens() {
    // This file is frozen too. It is version 1's file with a feedback edge added.
    let text = include_str!("../fixtures/version-2.json");
    let mut expected = Workspace::from_json(include_str!("../fixtures/version-1.json")).unwrap();
    expected.graph.connections.push(Connection::feedback(
        NodeId::from_index(2).output(0),
        NodeId::from_index(0).input(0),
    ));
    assert_eq!(Workspace::from_json(text), Ok(expected));
}

/// A node of kind `kind` in the version 3 fixture.
fn fixture_node(id: usize, kind: &str, settings: &Settings) -> SavedNode {
    SavedNode {
        id: NodeId::from_index(id),
        description: describe(kind, settings),
    }
}

/// The fixture's node with settings that aren't a map.
fn fixture_pass() -> SavedNode {
    SavedNode {
        id: NodeId::from_index(2),
        description: NodeDescription {
            kind: String::from("pass"),
            settings: Vec::new(),
            settings_version: 1,
        },
    }
}

/// A forward connection between the first ports of `from` and `to`.
fn wire(from: usize, to: usize) -> Connection {
    Connection::forward(
        NodeId::from_index(from).output(0),
        NodeId::from_index(to).input(0),
    )
}

fn trendline(state: Vec<u8>) -> Drawing {
    Drawing {
        tool: String::from("trendline"),
        state,
    }
}

/// The history in `fixtures/version-3.json`: an edit of each kind.
fn fixture_history() -> SavedHistory {
    let noise = fixture_node(0, "noise", &Settings::new().with("scale", 2.5));
    SavedHistory {
        undo: vec![
            vec![SavedEdit::Remove {
                node: NodeId::from_index(2),
            }],
            vec![
                SavedEdit::Restore {
                    node: fixture_node(1, "noise", &Settings::new()),
                },
                SavedEdit::Connect(wire(1, 2)),
                SavedEdit::Connect(Connection::feedback(
                    NodeId::from_index(2).output(0),
                    NodeId::from_index(1).input(0),
                )),
            ],
            vec![
                SavedEdit::Restart {
                    node: NodeId::from_index(0),
                    nodes: vec![noise, fixture_pass()],
                },
                SavedEdit::Replace {
                    node: fixture_node(2, "pass", &Settings::new().with("label", "x")),
                },
                SavedEdit::Disconnect {
                    input: NodeId::from_index(2).input(0),
                },
            ],
            vec![
                SavedEdit::AddDrawing {
                    id: DrawingId(1),
                    drawing: trendline(vec![0x92, 0xcd, 0x03, 0xe8]),
                },
                SavedEdit::SetDrawing {
                    id: DrawingId(0),
                    state: vec![0x92, 0xcd, 0x07, 0xd0],
                },
            ],
        ],
        redo: vec![vec![
            SavedEdit::Remove {
                node: NodeId::from_index(1),
            },
            SavedEdit::RemoveDrawing { id: DrawingId(1) },
        ]],
    }
}

/// One edit of each kind version 6 adds, as [`written_history`] has them.
fn version_6_edits() -> Vec<SavedEdit> {
    let line = written_series().swap_remove(0);
    vec![
        SavedEdit::AddWindow { id: WindowId(6) },
        SavedEdit::RemoveWindow { id: WindowId(6) },
        SavedEdit::AddChart {
            id: ChartId(1),
            chart: btc(),
        },
        SavedEdit::SetChart {
            id: ChartId(1),
            chart: ChartState {
                symbol: "ETH".to_owned(),
                ..btc()
            },
        },
        SavedEdit::RemoveChart { id: ChartId(1) },
        SavedEdit::SetOwner {
            node: NodeId::from_index(2),
            owner: None,
        },
        SavedEdit::SetLayer {
            key: vec![0xfe],
            layer: SettingsLayer {
                scope: LayerScope::Window(WindowId(4)),
                version: 3,
                values: Settings::new().with("period", 9_i64).encode().unwrap(),
            },
        },
        SavedEdit::RemoveLayer {
            key: b"3:sma,9:workspace,3:all,".to_vec(),
        },
        SavedEdit::App(AppEdit {
            apply: vec![0x01],
            take_back: vec![0x02],
        }),
        SavedEdit::AddSeries {
            id: SeriesId(5),
            at: 1,
            series: line.series.clone(),
        },
        SavedEdit::SetSeries {
            id: SeriesId(5),
            series: Series {
                owner: None,
                ..line.series
            },
        },
        SavedEdit::RemoveSeries { id: SeriesId(5) },
        SavedEdit::MoveSeries {
            id: SeriesId(3),
            to: 1,
        },
    ]
}

#[test]
fn version_3_still_opens() {
    // This file is frozen: a later format version must still read it to the same workspace.
    let text = include_str!("../fixtures/version-3.json");
    let expected = Workspace {
        graph: SavedGraph {
            seed: 3,
            nodes: vec![
                fixture_node(0, "noise", &Settings::new().with("scale", 2.5)),
                fixture_pass(),
            ],
            connections: vec![wire(0, 2)],
            drawings: vec![trendline(vec![0x92, 0xcd, 0x03, 0xe8, 0xcd, 0x07, 0xd0])],
            windows: BTreeSet::new(),
            charts: BTreeMap::new(),
            owners: BTreeMap::new(),
            layers: BTreeMap::new(),
            series: Vec::new(),
            history: fixture_history(),
        },
        windows: Vec::new(),
        shells: BTreeMap::new(),
    };
    assert_eq!(Workspace::from_json(text), Ok(expected));
}

#[test]
fn versions_1_and_2_open_with_no_history() {
    for (version, text) in [
        (1, include_str!("../fixtures/version-1.json")),
        (2, include_str!("../fixtures/version-2.json")),
    ] {
        let read = Workspace::from_json(text).unwrap();
        assert_eq!(
            read.graph.history,
            SavedHistory::default(),
            "version {version}"
        );
        let loaded = Graph::load(&read.graph, &mut factory).unwrap();
        assert!(
            loaded.history_dropped.is_none(),
            "version {version}: none to drop"
        );
        assert!(
            !loaded.graph.can_undo() && !loaded.graph.can_redo(),
            "version {version}: nothing to undo or redo"
        );
    }
}

#[test]
fn version_2_ignores_a_history() {
    // A version 2 file has no history, so one a hand put there doesn't count.
    let text = r#"{"version": 2, "seed": 0, "nodes": [], "connections": [], "drawings": [],
        "history": {"undo": [[{"edit": "remove", "node": 0}]], "redo": []}}"#;
    let read = Workspace::from_json(text).unwrap();
    assert_eq!(read.graph.history, SavedHistory::default());
}

#[test]
fn an_undo_after_reopening_takes_back_the_edits_before_the_save() {
    let (mut graph, workspace) = saved_chart();
    let read = Workspace::from_json(&workspace.to_json()).unwrap();
    let loaded = Graph::load(&read.graph, &mut factory).unwrap();
    assert!(loaded.history_dropped.is_none(), "the history fits");
    let mut reopened = loaded.graph;
    // Bounded, so a history that never empties fails instead of hanging.
    for step in 0..10 {
        let undone = graph.undo(&mut factory).unwrap();
        assert_eq!(
            reopened.undo(&mut factory),
            Ok(undone.clone()),
            "undo {step}"
        );
        let (saved, reopened_saved) = (graph.save(), reopened.save());
        assert_eq!(
            (saved.nodes, saved.connections, saved.drawings),
            (
                reopened_saved.nodes,
                reopened_saved.connections,
                reopened_saved.drawings
            ),
            "the same graph after undo {step}"
        );
        if !undone.is_step() {
            assert_eq!(step, 6, "three adds, a remove, a connect and a drawing");
            break;
        }
    }
    assert!(reopened.can_redo(), "every step can be redone");
}

/// A version 3 workspace with `history` as its history.
fn with_history(history: &str) -> String {
    format!(
        r#"{{"version": 3, "seed": 0, "nodes": [], "connections": [], "drawings": [],
        "history": {history}}}"#
    )
}

/// What an error about the kind of a history's edit expects.
const EDIT_KINDS: &str = "one of remove, restore, replace, restart, connect, disconnect, \
    add-drawing, set-drawing and remove-drawing";

/// Histories that are wrong, with the path and the expectation of the error they give.
const BAD_HISTORIES: &[(&str, &str, &str)] = &[
    ("[]", "history", "an object"),
    (r#"{"undo": []}"#, "history.redo", "an array"),
    (
        r#"{"undo": [{}], "redo": []}"#,
        "history.undo[0]",
        "an array of edits",
    ),
    (
        r#"{"undo": [[{"edit": "add"}]], "redo": []}"#,
        "history.undo[0][0].edit",
        EDIT_KINDS,
    ),
    (
        r#"{"undo": [[{"node": 1}]], "redo": []}"#,
        "history.undo[0][0].edit",
        EDIT_KINDS,
    ),
    (
        r#"{"undo": [], "redo": [[{"edit": "remove", "node": -1}]]}"#,
        "history.redo[0][0].node",
        "an unsigned integer",
    ),
    (
        r#"{"undo": [[{"edit": "restore", "id": 1}]], "redo": []}"#,
        "history.undo[0][0].kind",
        "a string",
    ),
    (
        r#"{"undo": [[{"edit": "replace", "kind": "k", "settings": {}}]], "redo": []}"#,
        "history.undo[0][0].id",
        "an unsigned integer",
    ),
    (
        r#"{"undo": [[{"edit": "restart", "node": 0, "nodes": [{"id": 0}]}]], "redo": []}"#,
        "history.undo[0][0].nodes[0].kind",
        "a string",
    ),
    (
        r#"{"undo": [[{"edit": "restart", "nodes": []}]], "redo": []}"#,
        "history.undo[0][0].node",
        "an unsigned integer",
    ),
    (
        r#"{"undo": [[{"edit": "connect", "from": {"node": 0, "port": 0}}]], "redo": []}"#,
        "history.undo[0][0].to",
        "a port",
    ),
    (
        r#"{"undo": [[{"edit": "connect", "from": {"node": 0, "port": 0},
            "to": {"node": 1, "port": 0}, "edge": "back"}]], "redo": []}"#,
        "history.undo[0][0].edge",
        r#""forward" or "feedback""#,
    ),
    (
        r#"{"undo": [[{"edit": "disconnect", "input": 3}]], "redo": []}"#,
        "history.undo[0][0].input",
        "a port",
    ),
    (
        r#"{"undo": [[{"edit": "add-drawing", "tool": "t", "state": ""}]], "redo": []}"#,
        "history.undo[0][0].id",
        "an unsigned integer",
    ),
    (
        r#"{"undo": [[{"edit": "add-drawing", "id": 0, "state": ""}]], "redo": []}"#,
        "history.undo[0][0].tool",
        "a string",
    ),
    (
        r#"{"undo": [[{"edit": "set-drawing", "id": 0, "state": "0"}]], "redo": []}"#,
        "history.undo[0][0].state",
        "a string of hex digits",
    ),
    (
        r#"{"undo": [[{"edit": "remove-drawing", "id": -1}]], "redo": []}"#,
        "history.undo[0][0].id",
        "an unsigned integer",
    ),
];

#[test]
fn a_bad_history_is_reported_with_its_path() {
    for &(history, path, expected) in BAD_HISTORIES {
        let text = with_history(history);
        assert_eq!(
            Workspace::from_json(&text),
            Err(ReadError::Field {
                path: String::from(path),
                expected,
            }),
            "{text}"
        );
    }
    let missing = r#"{"version": 3, "seed": 0, "nodes": [], "connections": [], "drawings": []}"#;
    assert_eq!(
        Workspace::from_json(missing),
        Err(ReadError::Field {
            path: String::from("history"),
            expected: "an object",
        }),
        "version 3 has a history"
    );
}

#[test]
fn version_1_has_only_forward_edges() {
    // Version 1 ignores members it doesn't know, so an `edge` there changes nothing.
    let text = r#"{"version": 1, "seed": 0, "nodes": [], "drawings": [],
        "connections": [{"from": {"node": 1, "port": 0}, "to": {"node": 0, "port": 0},
            "edge": "feedback"}]}"#;
    let connections = Workspace::from_json(text).unwrap().graph.connections;
    assert_eq!(
        connections,
        [Connection::forward(
            NodeId::from_index(1).output(0),
            NodeId::from_index(0).input(0)
        )]
    );
}

#[test]
fn version_1_still_opens() {
    // This file is frozen: a later format version must still read it to the same workspace.
    let text = include_str!("../fixtures/version-1.json");
    let source_settings = Settings::new()
        .with("big", i64::MIN)
        .with("live", true)
        .with("missing", f64::NAN)
        .with("start", 100.0)
        .with("symbol", "BTC-USD");
    let sma_settings = Settings::new()
        .with("column", "close")
        .with("period", 20_i64);
    let mut viewport = Viewport::new(Timestamp(-5), Timestamp(86_400_000_000_000)).unwrap();
    viewport.y = YRange::Fixed(Span::new(0.5, f64::INFINITY));
    let expected = Workspace {
        graph: SavedGraph {
            seed: u64::MAX,
            nodes: vec![
                SavedNode {
                    id: NodeId::from_index(0),
                    description: describe("source", &source_settings),
                },
                SavedNode {
                    id: NodeId::from_index(2),
                    description: describe("sma", &sma_settings),
                },
                SavedNode {
                    id: NodeId::from_index(3),
                    description: NodeDescription {
                        settings: Vec::new(),
                        ..describe("sma", &sma_settings)
                    },
                },
            ],
            connections: vec![Connection::forward(
                NodeId::from_index(0).output(0),
                NodeId::from_index(2).input(0),
            )],
            drawings: vec![Drawing {
                tool: String::from("trendline"),
                state: vec![0x92, 0xcd, 0x03, 0xe8, 0xcd, 0x07, 0xd0],
            }],
            windows: BTreeSet::new(),
            charts: BTreeMap::new(),
            owners: BTreeMap::new(),
            layers: BTreeMap::new(),
            series: Vec::new(),
            history: SavedHistory::default(),
        },
        windows: vec![SavedWindow::new(
            0,
            Some(ChartLayout::single(Chart {
                viewport: Some(viewport),
                panes: layout(),
                link: None,
                symbol: None,
            })),
            Vec::new(),
        )],
        shells: BTreeMap::new(),
    };
    assert_eq!(Workspace::from_json(text), Ok(expected));
}

/// The window theme [`writes_the_current_format`] writes.
fn written_theme() -> SavedTheme {
    SavedTheme {
        values: strings(&[("knob.weight", "2"), ("color.up", "{color.down}")]),
        light: BTreeMap::new(),
        dark: strings(&[("color.down", "#7ed3bc")]),
    }
}

/// The chart theme [`writes_the_current_format`] writes.
fn written_chart_theme() -> SavedTheme {
    SavedTheme {
        light: strings(&[("color.text", "mix(#000000, #ffffff, 0.1)")]),
        ..SavedTheme::new()
    }
}

/// A theme layer's names and values.
fn strings(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|&(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// What [`writes_the_current_format`] expects.
const WRITTEN: &str = r##"{
  "version": 6,
  "seed": 7,
  "nodes": [
    {
      "id": 1,
      "kind": "sma",
      "settings_version": 3,
      "settings": {
        "gap": {
          "f64": "-inf"
        },
        "on": false,
        "period": 20,
        "start": 1e300
      },
      "owner": {
        "chart": 0
      }
    },
    {
      "id": 2,
      "kind": "raw",
      "settings_version": 1,
      "settings_msgpack": "0aff",
      "owner": {
        "window": 4
      }
    },
    {
      "id": 3,
      "kind": "panel",
      "settings_version": 1,
      "settings": {
        "inf": {
          "f64": "inf"
        },
        "nan": {
          "f64": "NaN"
        },
        "offset": -3,
        "ratio": 0.25
      },
      "owner": {
        "window": 9
      }
    },
    {
      "id": 5,
      "kind": "note",
      "settings_version": 1,
      "settings": {}
    }
  ],
  "connections": [
    {
      "from": {
        "node": 1,
        "port": 0
      },
      "to": {
        "node": 2,
        "port": 3
      }
    },
    {
      "from": {
        "node": 2,
        "port": 0
      },
      "to": {
        "node": 1,
        "port": 0
      },
      "edge": "feedback"
    }
  ],
  "drawings": [
    {
      "tool": "trendline",
      "state": "9201"
    }
  ],
  "windows": [4, 9],
  "charts": [
    {
      "chart": 0,
      "window": 4,
      "symbol": "BTC",
      "timeframe": "1h"
    }
  ],
  "series": [
    {
      "id": 3,
      "kind": "chart.line",
      "settings": {
        "color": "#fff"
      },
      "inputs": [
        {
          "node": 1,
          "port": 0
        }
      ],
      "placements": [
        {
          "chart": 0,
          "pane": 0,
          "axis": 1
        }
      ],
      "owner": {
        "chart": 0
      }
    },
    {
      "id": 1,
      "kind": "someone.else",
      "settings_msgpack": "c1",
      "inputs": [
        {
          "node": 2,
          "port": 0
        },
        {
          "node": 1,
          "port": 0
        }
      ],
      "placements": []
    }
  ],
  "layers": [
    {
      "key": "10:chart.line,6:series,1:3,3:all,",
      "scope": {
        "series": 3
      },
      "settings_version": 1,
      "values": {
        "color": "#000"
      }
    },
    {
      "key": "3:sma,5:chart,1:0,3:all,",
      "scope": {
        "chart": 0
      },
      "settings_version": 3,
      "values": {
        "period": 30
      }
    },
    {
      "key": "3:sma,6:window,1:4,3:all,",
      "scope": {
        "window": 4
      },
      "settings_version": 3,
      "values": {
        "period": 9
      }
    },
    {
      "key": "3:sma,9:workspace,3:all,",
      "scope": "workspace",
      "settings_version": 3,
      "values": {
        "period": 14
      }
    },
    {
      "key_hex": "ff01",
      "scope": {
        "node": 1
      },
      "settings_version": 2,
      "values_msgpack": "c1"
    }
  ],
  "history": {
    "undo": [
      [
        {
          "edit": "restore",
          "id": 0,
          "kind": "raw",
          "settings_version": 1,
          "settings_msgpack": "0aff"
        },
        {
          "edit": "replace",
          "id": 2,
          "kind": "raw",
          "settings_version": 1,
          "settings_msgpack": "0aff"
        },
        {
          "edit": "disconnect",
          "input": {
            "node": 2,
            "port": 3
          }
        },
        {
          "edit": "connect",
          "from": {
            "node": 2,
            "port": 0
          },
          "to": {
            "node": 1,
            "port": 0
          },
          "edge": "feedback"
        }
      ],
      [
        {
          "edit": "add-drawing",
          "id": 1,
          "tool": "trendline",
          "state": "92ff"
        },
        {
          "edit": "set-drawing",
          "id": 0,
          "state": "01"
        }
      ],
      [
        {
          "edit": "add-window",
          "window": 6
        },
        {
          "edit": "remove-window",
          "window": 6
        },
        {
          "edit": "add-chart",
          "chart": 1,
          "window": 4,
          "symbol": "BTC",
          "timeframe": "1h"
        },
        {
          "edit": "set-chart",
          "chart": 1,
          "window": 4,
          "symbol": "ETH",
          "timeframe": "1h"
        },
        {
          "edit": "remove-chart",
          "chart": 1
        },
        {
          "edit": "set-owner",
          "node": 2,
          "owner": null
        },
        {
          "edit": "set-layer",
          "key_hex": "fe",
          "scope": {
            "window": 4
          },
          "settings_version": 3,
          "values": {
            "period": 9
          }
        },
        {
          "edit": "remove-layer",
          "key": "3:sma,9:workspace,3:all,"
        },
        {
          "edit": "app",
          "apply": "01",
          "take_back": "02"
        },
        {
          "edit": "add-series",
          "at": 1,
          "id": 5,
          "kind": "chart.line",
          "settings": {
            "color": "#fff"
          },
          "inputs": [
            {
              "node": 1,
              "port": 0
            }
          ],
          "placements": [
            {
              "chart": 0,
              "pane": 0,
              "axis": 1
            }
          ],
          "owner": {
            "chart": 0
          }
        },
        {
          "edit": "set-series",
          "id": 5,
          "kind": "chart.line",
          "settings": {
            "color": "#fff"
          },
          "inputs": [
            {
              "node": 1,
              "port": 0
            }
          ],
          "placements": [
            {
              "chart": 0,
              "pane": 0,
              "axis": 1
            }
          ]
        },
        {
          "edit": "remove-series",
          "id": 5
        },
        {
          "edit": "move-series",
          "id": 3,
          "to": 1
        }
      ]
    ],
    "redo": [
      [
        {
          "edit": "remove",
          "node": 1
        },
        {
          "edit": "restart",
          "node": 1,
          "nodes": [
            {
              "id": 1,
              "kind": "raw",
              "settings_version": 1,
              "settings_msgpack": "0aff"
            }
          ]
        },
        {
          "edit": "remove-drawing",
          "id": 1
        },
        {
          "edit": "set-owner",
          "node": 2,
          "owner": {
            "chart": 0
          }
        },
        {
          "edit": "set-owner",
          "node": 3,
          "owner": {
            "window": 9
          }
        },
        {
          "edit": "connect",
          "from": {
            "node": 1,
            "port": 0
          },
          "to": {
            "node": 2,
            "port": 3
          }
        }
      ]
    ]
  },
  "layouts": [
    {
      "window": 4,
      "layout": {
        "split": 1,
        "direction": "top-to-bottom",
        "children": [
          {
            "share": 1.0,
            "node": {
              "chart": 0,
              "viewport": {
                "start": 1,
                "end": 2,
                "y": "auto"
              },
              "panes": [
                {
                  "id": 0,
                  "height": 1.0,
                  "axes": [
                    {
                      "id": 1,
                      "side": "right",
                      "y": {
                        "fixed": {
                          "start": "NaN",
                          "end": "-inf"
                        }
                      }
                    }
                  ]
                }
              ],
              "link": 7,
              "symbol": "a \"b\""
            }
          },
          {
            "share": 0.5,
            "node": {
              "split": 4,
              "direction": "left-to-right",
              "children": [
                {
                  "share": 1.0,
                  "node": {
                    "chart": 2,
                    "viewport": null,
                    "panes": [
                      {
                        "id": 0,
                        "height": 1.0,
                        "axes": [
                          {
                            "id": 1,
                            "side": "right",
                            "y": "auto"
                          }
                        ]
                      }
                    ],
                    "link": null,
                    "symbol": null,
                    "theme": {
                      "light": {
                        "color.text": "mix(#000000, #ffffff, 0.1)"
                      }
                    }
                  }
                },
                {
                  "share": 1.0,
                  "node": {
                    "chart": 3,
                    "viewport": null,
                    "panes": [
                      {
                        "id": 0,
                        "height": 1.0,
                        "axes": [
                          {
                            "id": 2,
                            "side": "left",
                            "y": "auto"
                          },
                          {
                            "id": 3,
                            "side": "hidden",
                            "y": "auto"
                          }
                        ]
                      }
                    ],
                    "link": null,
                    "symbol": null
                  }
                }
              ]
            }
          }
        ]
      },
      "theme": {
        "values": {
          "color.up": "{color.down}",
          "knob.weight": "2"
        },
        "dark": {
          "color.down": "#7ed3bc"
        }
      }
    },
    {
      "window": 9,
      "layout": null
    }
  ],
  "shells": {
    "desk": "81a1",
    "grid": ""
  }
}
"##;

/// The history [`writes_the_current_format`] writes: an edit of each kind.
fn written_history() -> SavedHistory {
    let raw = SavedNode {
        id: NodeId::from_index(2),
        description: NodeDescription {
            kind: String::from("raw"),
            settings: vec![0x0a, 0xff],
            settings_version: 1,
        },
    };
    SavedHistory {
        undo: vec![
            vec![
                SavedEdit::Restore {
                    node: SavedNode {
                        id: NodeId::from_index(0),
                        ..raw.clone()
                    },
                },
                SavedEdit::Replace { node: raw.clone() },
                SavedEdit::Disconnect {
                    input: NodeId::from_index(2).input(3),
                },
                SavedEdit::Connect(Connection::feedback(
                    NodeId::from_index(2).output(0),
                    NodeId::from_index(1).input(0),
                )),
            ],
            vec![
                SavedEdit::AddDrawing {
                    id: DrawingId(1),
                    drawing: Drawing {
                        tool: String::from("trendline"),
                        state: vec![0x92, 0xff],
                    },
                },
                SavedEdit::SetDrawing {
                    id: DrawingId(0),
                    state: vec![0x01],
                },
            ],
            version_6_edits(),
        ],
        redo: vec![written_redo()],
    }
}

/// The step to redo [`written_history`] has.
fn written_redo() -> Vec<SavedEdit> {
    let raw = SavedNode {
        id: NodeId::from_index(1),
        description: NodeDescription {
            kind: String::from("raw"),
            settings: vec![0x0a, 0xff],
            settings_version: 1,
        },
    };
    vec![
        SavedEdit::Remove {
            node: NodeId::from_index(1),
        },
        SavedEdit::Restart {
            node: NodeId::from_index(1),
            nodes: vec![raw],
        },
        SavedEdit::RemoveDrawing { id: DrawingId(1) },
        SavedEdit::SetOwner {
            node: NodeId::from_index(2),
            owner: Some(Owner::Chart(ChartId(0))),
        },
        SavedEdit::SetOwner {
            node: NodeId::from_index(3),
            owner: Some(Owner::Window(WindowId(9))),
        },
        SavedEdit::Connect(Connection::forward(
            NodeId::from_index(1).output(0),
            NodeId::from_index(2).input(3),
        )),
    ]
}

/// The layout [`writes_the_current_format`] writes: chart 0, with a range, a link group and a
/// symbol to escape, above a split of chart 2, with none of them, and chart 3, whose axes are on
/// the left and hidden.
fn written_layout() -> ChartLayout {
    let first = Chart {
        viewport: Some(Viewport::new(Timestamp(1), Timestamp(2)).unwrap()),
        panes: PaneLayout::new(vec![Pane {
            id: PaneId(0),
            height: 1.0,
            axes: vec![YAxis {
                id: AxisId(1),
                side: AxisSide::Right,
                y: YRange::Fixed(Span::new(f64::NAN, f64::NEG_INFINITY)),
                scale: AxisScale::Linear,
            }],
        }])
        .unwrap(),
        link: Some(LinkGroup(7)),
        symbol: Some(String::from("a \"b\"")),
    };
    let second = Chart {
        viewport: None,
        panes: PaneLayout::default(),
        link: None,
        symbol: None,
    };
    ChartLayout::new(LayoutNode::Split(Split {
        id: SplitId(1),
        direction: Direction::TopToBottom,
        children: vec![
            SplitChild {
                share: 1.0,
                node: LayoutNode::Chart {
                    id: ChartId(0),
                    chart: first,
                },
            },
            SplitChild {
                share: 0.5,
                node: LayoutNode::Split(Split {
                    id: SplitId(4),
                    direction: Direction::LeftToRight,
                    children: vec![
                        SplitChild {
                            share: 1.0,
                            node: LayoutNode::Chart {
                                id: ChartId(2),
                                chart: second,
                            },
                        },
                        SplitChild {
                            share: 1.0,
                            node: LayoutNode::Chart {
                                id: ChartId(3),
                                chart: left_axis(),
                            },
                        },
                    ],
                }),
            },
        ],
    }))
    .unwrap()
}

/// A chart with one pane, with an axis on the left and a hidden one.
fn left_axis() -> Chart {
    Chart {
        viewport: None,
        panes: PaneLayout::new(vec![Pane {
            id: PaneId(0),
            height: 1.0,
            axes: vec![
                YAxis {
                    id: AxisId(2),
                    side: AxisSide::Left,
                    y: YRange::Auto,
                    scale: AxisScale::Linear,
                },
                YAxis {
                    id: AxisId(3),
                    side: AxisSide::Hidden,
                    y: YRange::Auto,
                    scale: AxisScale::Linear,
                },
            ],
        }])
        .unwrap(),
        link: None,
        symbol: None,
    }
}

/// The workspace [`writes_the_current_format`] writes, which the version 6 fixture holds too:
/// one of each part of the format, with three charts in window 4's layout, the first of which
/// is the graph's chart 0, and window 9 of a panel alone.
fn written_workspace() -> Workspace {
    Workspace {
        graph: SavedGraph {
            seed: 7,
            nodes: written_nodes(),
            connections: vec![
                Connection::forward(
                    NodeId::from_index(1).output(0),
                    NodeId::from_index(2).input(3),
                ),
                Connection::feedback(
                    NodeId::from_index(2).output(0),
                    NodeId::from_index(1).input(0),
                ),
            ],
            drawings: vec![Drawing {
                tool: String::from("trendline"),
                state: vec![0x92, 0x01],
            }],
            windows: BTreeSet::from([WindowId(4), WindowId(9)]),
            charts: BTreeMap::from([(ChartId(0), btc())]),
            owners: BTreeMap::from([
                (NodeId::from_index(1), Owner::Chart(ChartId(0))),
                (NodeId::from_index(2), Owner::Window(WindowId(4))),
                (NodeId::from_index(3), Owner::Window(WindowId(9))),
            ]),
            layers: written_layers(),
            series: written_series(),
            history: written_history(),
        },
        windows: vec![
            SavedWindow {
                theme: written_theme(),
                chart_themes: BTreeMap::from([(ChartId(2), written_chart_theme())]),
                ..SavedWindow::new(4, Some(written_layout()), vec![NodeId::from_index(2)])
            },
            SavedWindow::new(9, None, vec![NodeId::from_index(3)]),
        ],
        shells: BTreeMap::from([
            (String::from("grid"), Vec::new()),
            (String::from("desk"), vec![0x81, 0xa1]),
        ]),
    }
}

/// The nodes [`written_workspace`] has: an SMA at settings version 3, settings that aren't
/// canonical, a panel with every kind of number, and a node with no owner.
fn written_nodes() -> Vec<SavedNode> {
    let mut sma = describe(
        "sma",
        &Settings::new()
            .with("period", 20_i64)
            .with("start", 1e300)
            .with("on", false)
            .with("gap", f64::NEG_INFINITY),
    );
    sma.settings_version = 3;
    vec![
        SavedNode {
            id: NodeId::from_index(1),
            description: sma,
        },
        SavedNode {
            id: NodeId::from_index(2),
            description: NodeDescription {
                kind: String::from("raw"),
                settings: vec![0x0a, 0xff],
                settings_version: 1,
            },
        },
        SavedNode {
            id: NodeId::from_index(3),
            description: describe(
                "panel",
                &Settings::new()
                    .with("nan", f64::NAN)
                    .with("inf", f64::INFINITY)
                    .with("ratio", 0.25)
                    .with("offset", -3_i64),
            ),
        },
        SavedNode {
            id: NodeId::from_index(5),
            description: describe("note", &Settings::new()),
        },
    ]
}

/// BTC hourly in window 4.
fn btc() -> ChartState {
    ChartState {
        symbol: "BTC".to_owned(),
        timeframe: "1h".to_owned(),
        window: WindowId(4),
    }
}

/// The settings layers [`written_workspace`] has: the workspace's for every SMA, with a key
/// made as `achart-desktop` makes them, chart 0's, window 4's and series 3's, and node 1's under
/// a key that isn't UTF-8, with values that aren't canonical settings.
fn written_layers() -> BTreeMap<Vec<u8>, SettingsLayer> {
    BTreeMap::from([
        (
            b"3:sma,6:window,1:4,3:all,".to_vec(),
            SettingsLayer {
                scope: LayerScope::Window(WindowId(4)),
                version: 3,
                values: Settings::new().with("period", 9_i64).encode().unwrap(),
            },
        ),
        (
            b"3:sma,5:chart,1:0,3:all,".to_vec(),
            SettingsLayer {
                scope: LayerScope::Chart(ChartId(0)),
                version: 3,
                values: Settings::new().with("period", 30_i64).encode().unwrap(),
            },
        ),
        (
            b"10:chart.line,6:series,1:3,3:all,".to_vec(),
            SettingsLayer {
                scope: LayerScope::Series(SeriesId(3)),
                version: 1,
                values: Settings::new().with("color", "#000").encode().unwrap(),
            },
        ),
        (
            b"3:sma,9:workspace,3:all,".to_vec(),
            SettingsLayer {
                scope: LayerScope::Workspace,
                version: 3,
                values: Settings::new().with("period", 14_i64).encode().unwrap(),
            },
        ),
        (
            vec![0xff, 0x01],
            SettingsLayer {
                scope: LayerScope::Node(NodeId::from_index(1)),
                version: 2,
                values: vec![0xc1],
            },
        ),
    ])
}

/// The series [`written_workspace`] has, in their order: a line on chart 0 owned by it, and
/// one of a kind no app has with settings that aren't canonical, placed nowhere.
fn written_series() -> Vec<SavedSeries> {
    vec![
        SavedSeries {
            id: SeriesId(3),
            series: Series {
                kind: "chart.line".to_owned(),
                settings: Settings::new().with("color", "#fff").encode().unwrap(),
                inputs: vec![NodeId::from_index(1).output(0)],
                owner: Some(Owner::Chart(ChartId(0))),
                placements: vec![achart_core::Placement {
                    chart: ChartId(0),
                    pane: PaneId(0),
                    axis: AxisId(1),
                }],
            },
        },
        SavedSeries {
            id: SeriesId(1),
            series: Series {
                kind: "someone.else".to_owned(),
                settings: vec![0xc1],
                inputs: vec![
                    NodeId::from_index(2).output(0),
                    NodeId::from_index(1).output(0),
                ],
                owner: None,
                placements: Vec::new(),
            },
        },
    ]
}

#[test]
fn writes_the_current_format() {
    let mut workspace = written_workspace();
    assert_eq!(workspace.to_json(), WRITTEN);
    let window = workspace.windows.first_mut().unwrap();
    window.chart_themes.insert(ChartId(0), SavedTheme::new());
    assert_eq!(
        workspace.to_json(),
        WRITTEN,
        "a theme that sets nothing isn't written"
    );
}

#[test]
fn settings_keep_their_types_and_bits() {
    let settings = Settings::new()
        .with("int", 3_i64)
        .with("whole", 3.0)
        .with("tiny", 5e-324)
        .with("negative_zero", -0.0)
        .with("max", i64::MAX)
        .with("inf", f64::INFINITY)
        .with("negative_inf", f64::NEG_INFINITY)
        .with("nan", f64::NAN)
        .with("number_text", "1.5")
        .with("nan_text", "NaN");
    let workspace = Workspace {
        graph: SavedGraph {
            seed: 0,
            nodes: vec![SavedNode {
                id: NodeId::from_index(0),
                description: describe("x", &settings),
            }],
            connections: Vec::new(),
            drawings: Vec::new(),
            windows: BTreeSet::new(),
            charts: BTreeMap::new(),
            owners: BTreeMap::new(),
            layers: BTreeMap::new(),
            series: Vec::new(),
            history: SavedHistory::default(),
        },
        windows: Vec::new(),
        shells: BTreeMap::new(),
    };
    let read = Workspace::from_json(&workspace.to_json()).unwrap();
    assert_eq!(read, workspace, "the same bytes come back");
}

#[test]
fn settings_that_arent_canonical_are_kept_as_bytes() {
    let cases: [(&str, Vec<u8>); 3] = [
        ("not a map", vec![0x01]),
        // An f64 NaN with a payload, which `Settings` would write back as the canonical NaN.
        (
            "an odd NaN",
            vec![0x81, 0xa1, b'x', 0xcb, 0x7f, 0xf0, 0, 0, 0, 0, 0, 1],
        ),
        // An integer in more bytes than it needs.
        (
            "a wide integer",
            vec![0x81, 0xa1, b'x', 0xd3, 0, 0, 0, 0, 0, 0, 0, 1],
        ),
    ];
    for (case, bytes) in cases {
        let workspace = Workspace {
            graph: SavedGraph {
                seed: 0,
                nodes: vec![SavedNode {
                    id: NodeId::from_index(0),
                    description: NodeDescription {
                        kind: String::from("x"),
                        settings: bytes,
                        settings_version: 1,
                    },
                }],
                connections: Vec::new(),
                drawings: Vec::new(),
                windows: BTreeSet::new(),
                charts: BTreeMap::new(),
                owners: BTreeMap::new(),
                layers: BTreeMap::new(),
                series: Vec::new(),
                history: SavedHistory::default(),
            },
            windows: Vec::new(),
            shells: BTreeMap::new(),
        };
        let text = workspace.to_json();
        assert!(text.contains("settings_msgpack"), "{case}: {text}");
        assert_eq!(Workspace::from_json(&text), Ok(workspace), "{case}");
    }
}

/// A workspace of version 5 that the error cases below change one part of.
const BASE: &str = r#"{"version": 5, "seed": 0,
    "nodes": [{"id": 0, "kind": "k", "settings": {}}],
    "connections": [{"from": {"node": 0, "port": 0}, "to": {"node": 0, "port": 1}}],
    "windows": [{"window": 2, "layout": {"split": 1, "direction": "left-to-right", "children": [
        {"share": 1.0, "node": {"chart": 0,
            "viewport": {"start": 0, "end": 1, "y": "auto"},
            "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 0, "side": "left", "y": "auto"}]}],
            "link": 3, "symbol": "s"}},
        {"share": 2.0, "node": {"chart": 2,
            "viewport": {"start": 5, "end": 9, "y": "auto"},
            "panes": [{"id": 0, "height": 2.0, "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
            "link": null, "symbol": null}}]},
        "panels": [0, 7]},
        {"window": 5, "layout": {"chart": 0, "viewport": null,
            "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
            "link": null, "symbol": null}}],
    "drawings": [{"tool": "t", "state": ""}],
    "shells": {"s": "00"},
    "history": {"undo": [], "redo": []}}"#;

/// [`BASE`] with its first `part` replaced by `by`.
fn with(part: &str, by: &str) -> String {
    assert!(BASE.contains(part), "BASE has {part}");
    BASE.replacen(part, by, 1)
}

/// A change to [`BASE`] that makes a value wrong, and the error it gives.
struct BadValue {
    /// The part of [`BASE`] to replace.
    part: &'static str,
    /// What replaces it.
    by: &'static str,
    /// The error's path.
    path: &'static str,
    /// What the error says was expected.
    expected: &'static str,
}

const BAD_VALUES: &[BadValue] = &[
    BadValue {
        part: r#""version": 5"#,
        by: r#""version": "5""#,
        path: "version",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""seed": 0"#,
        by: r#""seed": -1"#,
        path: "seed",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""nodes": [{"id": 0, "kind": "k", "settings": {}}]"#,
        by: r#""nodes": {}"#,
        path: "nodes",
        expected: "an array",
    },
    BadValue {
        part: r#""nodes": [{"id": 0,"#,
        by: r#""nodes": [{"id": 1.0,"#,
        path: "nodes[0].id",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""kind": "k""#,
        by: r#""kind": 3"#,
        path: "nodes[0].kind",
        expected: "a string",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": []"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": {"a": null}"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": {"a": [1]}"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": {"a": 9223372036854775808}"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": {"a": 1e999}"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""height": 1.0"#,
        by: r#""height": -1e999"#,
        path: "windows[0].layout.children[0].node.panes[0].height",
        expected: "a number",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": {"a": {"f64": "nan"}}"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": {"a": {"f32": "NaN"}}"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": {"a": {"f64": 1.0}}"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings": {"a": {"f64": "inf", "b": 1}}"#,
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#", "settings": {}"#,
        by: "",
        path: "nodes[0].settings",
        expected: "an object of settings",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings_msgpack": "abc""#,
        path: "nodes[0].settings_msgpack",
        expected: "a string of hex digits",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings_msgpack": "zz""#,
        path: "nodes[0].settings_msgpack",
        expected: "a string of hex digits",
    },
    BadValue {
        part: r#""settings": {}"#,
        by: r#""settings_msgpack": 12"#,
        path: "nodes[0].settings_msgpack",
        expected: "a string of hex digits",
    },
    BadValue {
        part: r#""nodes": [{"id": 0, "kind": "k", "settings": {}}]"#,
        by: r#""nodes": [3]"#,
        path: "nodes[0]",
        expected: "an object",
    },
    BadValue {
        part: r#""to": {"node": 0, "port": 1}"#,
        by: r#""to": {"node": 0, "port": 1}, "edge": "back""#,
        path: "connections[0].edge",
        expected: r#""forward" or "feedback""#,
    },
    BadValue {
        part: r#""from": {"node": 0, "port": 0}"#,
        by: r#""from": {"node": 0}"#,
        path: "connections[0].from",
        expected: "a port",
    },
    BadValue {
        part: r#""to": {"node": 0, "port": 1}"#,
        by: r#""to": {"port": 1}"#,
        path: "connections[0].to",
        expected: "a port",
    },
    BadValue {
        part: r#""to": {"node": 0, "port": 1}"#,
        by: r#""to": [0, 1]"#,
        path: "connections[0].to",
        expected: "a port",
    },
    BadValue {
        part: r#""viewport": {"start": 0, "end": 1, "y": "auto"}"#,
        by: r#""viewport": []"#,
        path: "windows[0].layout.children[0].node.viewport",
        expected: "an object",
    },
    BadValue {
        part: r#""start": 0,"#,
        by: r#""start": 0.5,"#,
        path: "windows[0].layout.children[0].node.viewport.start",
        expected: "an integer of nanoseconds",
    },
    BadValue {
        part: r#""end": 1,"#,
        by: r#""end": "1","#,
        path: "windows[0].layout.children[0].node.viewport.end",
        expected: "an integer of nanoseconds",
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": "fixed""#,
        path: "windows[0].layout.children[0].node.viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"fixed": {"start": 1.0}}"#,
        path: "windows[0].layout.children[0].node.viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"fixed": {"end": 1.0}}"#,
        path: "windows[0].layout.children[0].node.viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"fixed": [1.0, 2.0]}"#,
        path: "windows[0].layout.children[0].node.viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"fixed": {"start": 0.0, "end": 1.0}, "x": 1}"#,
        path: "windows[0].layout.children[0].node.viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"range": {"start": 0.0, "end": 1.0}}"#,
        path: "windows[0].layout.children[0].node.viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": null"#,
        path: "windows[0].layout.children[0].node.viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""panes": [{"id": 0,"#,
        by: r#""panes": [{"id": "0","#,
        path: "windows[0].layout.children[0].node.panes[0].id",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""height": 1.0"#,
        by: r#""height": "tall""#,
        path: "windows[0].layout.children[0].node.panes[0].height",
        expected: "a number",
    },
    BadValue {
        part: r#""height": 1.0"#,
        by: r#""height": true"#,
        path: "windows[0].layout.children[0].node.panes[0].height",
        expected: "a number",
    },
    BadValue {
        part: r#""axes": [{"id": 0, "side": "left", "y": "auto"}]"#,
        by: r#""axes": {}"#,
        path: "windows[0].layout.children[0].node.panes[0].axes",
        expected: "an array",
    },
    BadValue {
        part: r#""axes": [{"id": 0,"#,
        by: r#""axes": [{"id": -1,"#,
        path: "windows[0].layout.children[0].node.panes[0].axes[0].id",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""side": "left""#,
        by: r#""side": "top""#,
        path: "windows[0].layout.children[0].node.panes[0].axes[0].side",
        expected: "\"left\", \"right\" or \"hidden\"",
    },
    BadValue {
        part: r#""side": "left""#,
        by: r#""side": 0"#,
        path: "windows[0].layout.children[0].node.panes[0].axes[0].side",
        expected: "\"left\", \"right\" or \"hidden\"",
    },
    BadValue {
        part: r#""side": "left", "y": "auto""#,
        by: r#""side": "left", "y": 1"#,
        path: "windows[0].layout.children[0].node.panes[0].axes[0].y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""side": "left", "y": "auto""#,
        by: r#""side": "left", "y": "auto", "scale": "ln""#,
        path: "windows[0].layout.children[0].node.panes[0].axes[0].scale",
        expected: "\"linear\" or \"log\"",
    },
    BadValue {
        part: r#""viewport": {"start": 0, "end": 1, "y": "auto"},"#,
        by: "",
        path: "windows[0].layout.children[0].node.viewport",
        expected: "an object or null",
    },
    BadValue {
        part: r#""split": 1"#,
        by: r#""split": "1""#,
        path: "windows[0].layout.split",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""layout": {"split": 1, "#,
        by: r#""layout": {"#,
        path: "windows[0].layout",
        expected: "a chart or a split",
    },
    BadValue {
        part: r#""direction": "left-to-right""#,
        by: r#""direction": "across""#,
        path: "windows[0].layout.direction",
        expected: r#""left-to-right" or "top-to-bottom""#,
    },
    BadValue {
        part: r#""children": ["#,
        by: r#""children": 1, "old": ["#,
        path: "windows[0].layout.children",
        expected: "an array",
    },
    BadValue {
        part: r#""share": 1.0"#,
        by: r#""share": "wide""#,
        path: "windows[0].layout.children[0].share",
        expected: "a number",
    },
    BadValue {
        part: r#"{"share": 1.0, "node": "#,
        by: r#"{"share": 1.0, "nodes": "#,
        path: "windows[0].layout.children[0].node",
        expected: "a chart or a split",
    },
    BadValue {
        part: r#""node": {"chart": 0,"#,
        by: r#""node": {"graph": 0,"#,
        path: "windows[0].layout.children[0].node",
        expected: "a chart or a split",
    },
    BadValue {
        part: r#""node": {"chart": 0,"#,
        by: r#""node": {"chart": 0, "split": 9, "direction": "left-to-right", "children": [],"#,
        path: "windows[0].layout.children[0].node",
        expected: "a chart or a split",
    },
    BadValue {
        part: r#""node": {"chart": 0,"#,
        by: r#""node": {"chart": -1,"#,
        path: "windows[0].layout.children[0].node.chart",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""link": 3"#,
        by: r#""link": "red""#,
        path: "windows[0].layout.children[0].node.link",
        expected: "an unsigned integer or null",
    },
    BadValue {
        part: r#""symbol": "s""#,
        by: r#""symbol": 5"#,
        path: "windows[0].layout.children[0].node.symbol",
        expected: "a string or null",
    },
    BadValue {
        part: r#""windows": ["#,
        by: r#""windows": 3, "old": ["#,
        path: "windows",
        expected: "an array",
    },
    BadValue {
        part: r#"{"window": 2,"#,
        by: r#"{"window": "2","#,
        path: "windows[0].window",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#"{"window": 2, "layout": "#,
        by: r#"{"window": 2, "charts": "#,
        path: "windows[0].layout",
        expected: "a chart, a split or null",
    },
    BadValue {
        part: r#""panels": [0, 7]"#,
        by: r#""panels": {}"#,
        path: "windows[0].panels",
        expected: "an array",
    },
    BadValue {
        part: r#""panels": [0, 7]"#,
        by: r#""panels": [0, -7]"#,
        path: "windows[0].panels[1]",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""shells": {"s": "00"}"#,
        by: r#""shells": []"#,
        path: "shells",
        expected: "an object",
    },
    BadValue {
        part: r#""shells": {"s": "00"}"#,
        by: r#""shells": {"s": "0"}"#,
        path: "shells.s",
        expected: "a string of hex digits",
    },
    BadValue {
        part: r#"{"window": 5,"#,
        by: r#"3, {"window": 5,"#,
        path: "windows[1]",
        expected: "an object",
    },
    BadValue {
        part: r#""tool": "t""#,
        by: r#""tool": null"#,
        path: "drawings[0].tool",
        expected: "a string",
    },
    BadValue {
        part: r#""state": """#,
        by: r#""state": "0g""#,
        path: "drawings[0].state",
        expected: "a string of hex digits",
    },
    BadValue {
        part: r#""drawings": [{"tool": "t", "state": ""}]"#,
        by: r#""drawings": null"#,
        path: "drawings",
        expected: "an array",
    },
];

#[test]
fn a_bad_value_is_reported_with_its_path() {
    for &BadValue {
        part,
        by,
        path,
        expected,
    } in BAD_VALUES
    {
        let text = with(part, by);
        assert_eq!(
            Workspace::from_json(&text),
            Err(ReadError::Field {
                path: String::from(path),
                expected,
            }),
            "{text}"
        );
    }
}

#[test]
fn base_text_is_valid() {
    assert!(
        Workspace::from_json(BASE).is_ok(),
        "the base of the cases above"
    );
}

#[test]
fn a_workspace_must_be_an_object() {
    assert_eq!(
        Workspace::from_json("[]"),
        Err(ReadError::Field {
            path: String::from("the workspace"),
            expected: "an object",
        })
    );
}

#[test]
fn unknown_versions_are_refused() {
    for version in [0, FORMAT_VERSION + 1] {
        let text = format!(r#"{{"version": {version}}}"#);
        assert_eq!(
            Workspace::from_json(&text),
            Err(ReadError::UnknownVersion { version }),
            "version {version}"
        );
    }
}

#[test]
fn a_chart_is_optional() {
    let text = r#"{"version": 1, "seed": 0, "nodes": [], "connections": [], "drawings": []}"#;
    assert_eq!(Workspace::from_json(text).unwrap().windows, [], "version 1");
    let text = VERSION_4.replacen(r#""layout": {"#, r#""layout": null, "old": {"#, 1);
    assert_eq!(
        Workspace::from_json(&text).unwrap().windows,
        [],
        "version 4"
    );
    let text = format!(r#"{{"version": 5, "windows": [], {VERSION_4_GRAPH}}}"#);
    let read = Workspace::from_json(&text).unwrap();
    assert_eq!(read.windows, [], "version 5");
    assert!(read.shells.is_empty(), "no shells without the member");
}

/// The members of [`VERSION_4`] besides its layout.
const VERSION_4_GRAPH: &str = r#""seed": 0, "nodes": [], "connections": [], "drawings": [],
    "history": {"undo": [], "redo": []}"#;

/// A version 4 workspace with one chart.
const VERSION_4: &str = r#"{"version": 4, "seed": 0, "nodes": [], "connections": [],
    "drawings": [], "history": {"undo": [], "redo": []},
    "layout": {"chart": 0, "viewport": {"start": 0, "end": 1, "y": "auto"},
        "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 1, "side": "left", "y": "auto"}]}],
        "link": null, "symbol": null}}"#;

#[test]
fn version_4_opens_as_window_0() {
    let read = Workspace::from_json(VERSION_4).unwrap();
    let keys: Vec<u64> = read.windows.iter().map(|window| window.key).collect();
    assert_eq!(keys, [0], "one window");
    let charts = read
        .windows
        .first()
        .unwrap()
        .layout
        .as_ref()
        .unwrap()
        .charts();
    let viewports: Vec<_> = charts.iter().map(|(_, chart)| chart.viewport).collect();
    assert_eq!(
        viewports,
        [Some(Viewport::new(Timestamp(0), Timestamp(1)).unwrap())],
        "its chart's range"
    );
}

#[test]
fn only_version_5_shows_every_row_with_a_null_viewport() {
    let text = VERSION_4.replacen(
        r#""viewport": {"start": 0, "end": 1, "y": "auto"}"#,
        r#""viewport": null"#,
        1,
    );
    assert_eq!(
        Workspace::from_json(&text),
        Err(ReadError::Field {
            path: String::from("layout.viewport"),
            expected: "an object",
        }),
        "version 4 always has a range"
    );
    let chart = |viewport| {
        format!(
            r#"{{"chart": 0, "viewport": {viewport}, "panes": [{{"id": 0, "height": 1.0,
                "axes": [{{"id": 1, "side": "left", "y": "auto"}}]}}], "link": null,
                "symbol": null}}"#
        )
    };
    let split = format!(
        r#"{{"version": 4, {VERSION_4_GRAPH}, "layout": {{"split": 1,
            "direction": "left-to-right", "children": [{{"share": 1.0, "node": {}}},
            {{"share": 1.0, "node": {}}}]}}}}"#,
        chart("null"),
        chart(r#"{"start": 0, "end": 1, "y": "auto"}"#).replacen(
            r#""chart": 0"#,
            r#""chart": 2"#,
            1
        ),
    );
    assert_eq!(
        Workspace::from_json(&split),
        Err(ReadError::Field {
            path: String::from("layout.children[0].node.viewport"),
            expected: "an object",
        }),
        "nor does a chart in a split"
    );
    let read = Workspace::from_json(BASE).unwrap();
    let window = read.windows.get(1).unwrap();
    assert_eq!(
        window
            .layout
            .as_ref()
            .unwrap()
            .chart(ChartId(0))
            .unwrap()
            .viewport,
        None,
        "version 5"
    );
}

#[test]
fn the_windows_keep_their_rules() {
    let refused = |part, by| match Workspace::from_json(&with(part, by)) {
        Err(ReadError::Windows(error)) => error,
        other => panic!("{part} as {by}: {other:?}"),
    };
    assert_eq!(
        refused(r#"{"window": 5,"#, r#"{"window": 2,"#),
        WindowsError::DuplicateWindow(2),
        "a key used twice"
    );
    assert_eq!(
        refused(r#"{"window": 5,"#, r#"{"window": 9007199254740992,"#),
        WindowsError::KeyTooHigh(MAX_WINDOW_KEY),
        "a key at the bound"
    );
    let highest = with(r#"{"window": 5,"#, r#"{"window": 9007199254740991,"#);
    let keys: Vec<u64> = Workspace::from_json(&highest)
        .unwrap()
        .windows
        .iter()
        .map(|window| window.key)
        .collect();
    assert_eq!(keys, [2, MAX_WINDOW_KEY - 1], "the highest key opens");
    assert_eq!(
        refused(r#""panels": [0, 7]"#, r#""panels": [7, 0, 7]"#),
        WindowsError::DuplicatePanel(NodeId::from_index(7)),
        "a panel twice in one window"
    );
    assert_eq!(
        refused(
            r#""link": null, "symbol": null}}],"#,
            r#""link": null, "symbol": null}, "panels": [0]}],"#
        ),
        WindowsError::DuplicatePanel(NodeId::from_index(0)),
        "a panel in two windows"
    );
}

#[test]
fn a_window_of_panels_alone_has_a_null_layout() {
    let alone = r#"{"window": 5, "layout": null, "panels": [1]}"#;
    let text = with(
        r#"{"window": 5, "layout": {"chart": 0, "viewport": null,"#,
        &format!(r#"{alone}, {{"window": 6, "layout": {{"chart": 0, "viewport": null,"#),
    )
    .replacen(
        r#""nodes": [{"id": 0, "kind": "k", "settings": {}}]"#,
        r#""nodes": [{"id": 0, "kind": "k", "settings": {}}, {"id": 1, "kind": "k", "settings": {}}]"#,
        1,
    );
    let read = Workspace::from_json(&text).unwrap();
    let window = read.windows.get(1).unwrap();
    assert_eq!(
        (window.key, &window.layout, &window.panels[..]),
        (5, &None, &[NodeId::from_index(1)][..])
    );
    let empty = with(
        r#"{"window": 5, "layout": {"chart": 0, "viewport": null,"#,
        r#"{"window": 5, "layout": null}, {"window": 6, "layout": {"chart": 0, "viewport": null,"#,
    );
    assert_eq!(
        Workspace::from_json(&empty),
        Err(ReadError::Windows(WindowsError::EmptyWindow(5))),
        "a window that shows nothing"
    );
}

#[test]
fn windows_open_in_any_order_and_save_in_the_order_of_their_keys() {
    let mut workspace = Workspace::from_json(BASE).unwrap();
    workspace.windows.reverse();
    let keys = |workspace: &Workspace| -> Vec<u64> {
        workspace.windows.iter().map(|window| window.key).collect()
    };
    assert_eq!(keys(&workspace), [5, 2]);
    let read = Workspace::from_json(&workspace.to_json()).unwrap();
    assert_eq!(keys(&read), [2, 5], "written in key order");
    let reversed = Workspace::from_json(&read.to_json().replacen(
        "\"window\": 2,\n      \"layout\"",
        "\"window\": 9,\n      \"layout\"",
        1,
    ))
    .unwrap();
    assert_eq!(keys(&reversed), [9, 5], "read in the order written");
}

#[test]
fn the_viewport_and_panes_keep_their_rules() {
    assert_eq!(
        Workspace::from_json(&with(r#""end": 1"#, r#""end": 0"#)),
        Err(ReadError::Viewport(ViewportError::EmptyRange)),
        "an empty range"
    );
    assert_eq!(
        Workspace::from_json(&with(
            r#""panes": [{"id": 0, "height": 1.0, "axes": [{"id": 0, "side": "left", "y": "auto"}]}]"#,
            r#""panes": []"#
        )),
        Err(ReadError::Panes(LayoutError::NoPanes)),
        "no panes"
    );
    assert_eq!(
        Workspace::from_json(&with(r#""height": 1.0"#, r#""height": 0.0"#)),
        Err(ReadError::Panes(LayoutError::InvalidHeight)),
        "a flat pane"
    );
}

#[test]
fn text_that_isnt_json_is_a_syntax_error() {
    assert_eq!(
        Workspace::from_json("{"),
        Err(ReadError::Syntax(SyntaxError {
            at: 1,
            expected: "a member's name",
        }))
    );
}

#[test]
fn read_errors_say_what_is_wrong() {
    let cases = [
        (
            ReadError::Syntax(SyntaxError {
                at: 4,
                expected: "a value",
            }),
            "workspace.json isn't JSON: expected a value at byte 4",
        ),
        (
            ReadError::UnknownVersion { version: 9 },
            "workspace.json has format version 9, and this engine reads format versions 1 up to 6",
        ),
        (
            ReadError::Field {
                path: String::from("nodes[0].id"),
                expected: "an unsigned integer",
            },
            "nodes[0].id must be an unsigned integer",
        ),
        (
            ReadError::Viewport(ViewportError::EmptyRange),
            "viewport: the viewport's end must be after its start",
        ),
        (
            ReadError::Panes(LayoutError::NoPanes),
            "panes: a chart needs at least one pane",
        ),
        (
            ReadError::Layout(ChartLayoutError::LastChart),
            "layout: a window needs at least one chart",
        ),
        (
            ReadError::Windows(WindowsError::DuplicateWindow(3)),
            "windows: two windows have the key 3",
        ),
        (
            ReadError::Windows(WindowsError::KeyTooHigh(MAX_WINDOW_KEY)),
            "windows: window key 9007199254740992 isn't below 2^53",
        ),
        (
            ReadError::Windows(WindowsError::EmptyWindow(4)),
            "windows: window 4 has neither a chart nor a panel",
        ),
        (
            ReadError::Windows(WindowsError::DuplicatePanel(NodeId::from_index(6))),
            "windows: node 6 is listed as a panel twice",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(format!("{error}"), message);
    }
}

#[test]
fn version_2_reads_each_kind_of_edge() {
    let text = r#"{"version": 2, "seed": 0, "nodes": [], "drawings": [], "connections": [
        {"from": {"node": 1, "port": 0}, "to": {"node": 0, "port": 0}, "edge": "forward"},
        {"from": {"node": 1, "port": 0}, "to": {"node": 0, "port": 1}, "edge": "feedback"},
        {"from": {"node": 1, "port": 0}, "to": {"node": 0, "port": 2}}]}"#;
    let from = NodeId::from_index(1).output(0);
    let to = |port| NodeId::from_index(0).input(port);
    assert_eq!(
        Workspace::from_json(text).unwrap().graph.connections,
        [
            Connection::forward(from, to(0)),
            Connection::feedback(from, to(1)),
            Connection::forward(from, to(2)),
        ],
        "named forward, named feedback, and forward by default"
    );
}

#[test]
fn the_layout_keeps_its_rules() {
    let cases = [
        (
            with(r#""share": 2.0"#, r#""share": 0.0"#),
            ChartLayoutError::InvalidShare,
            "a share of zero",
        ),
        (
            with(r#""node": {"chart": 2,"#, r#""node": {"chart": 0,"#),
            ChartLayoutError::DuplicateChart(ChartId(0)),
            "a chart id twice",
        ),
    ];
    for (text, expected, case) in cases {
        assert_eq!(
            Workspace::from_json(&text),
            Err(ReadError::Layout(expected)),
            "{case}"
        );
    }
    let lonely = r#"{"version": 4, "seed": 0, "nodes": [], "connections": [], "drawings": [],
        "history": {"undo": [], "redo": []},
        "layout": {"split": 4, "direction": "top-to-bottom", "children": [{"share": 1.0,
            "node": {"chart": 0, "viewport": {"start": 0, "end": 1, "y": "auto"},
            "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 1, "side": "left", "y": "auto"}]}],
            "link": null, "symbol": null}}]}}"#;
    assert_eq!(
        Workspace::from_json(lonely),
        Err(ReadError::Layout(ChartLayoutError::LonelySplit(SplitId(4)))),
        "a split of one chart"
    );
    assert_eq!(
        Workspace::from_json(&with(r#""end": 9"#, r#""end": 5"#)),
        Err(ReadError::Viewport(ViewportError::EmptyRange)),
        "the second chart's viewport"
    );
    assert_eq!(
        Workspace::from_json(&with(r#""height": 2.0"#, r#""height": 0.0"#)),
        Err(ReadError::Panes(LayoutError::InvalidHeight)),
        "the second chart's panes"
    );
}

#[test]
fn the_base_layout_reads_as_written() {
    let read = Workspace::from_json(BASE).unwrap();
    assert_eq!(
        read.shells,
        BTreeMap::from([(String::from("s"), vec![0])]),
        "the shells"
    );
    let windows = read.windows;
    let keys: Vec<u64> = windows.iter().map(|window| window.key).collect();
    assert_eq!(keys, [2, 5], "the windows in their order");
    let panels: Vec<&[NodeId]> = windows.iter().map(|window| &window.panels[..]).collect();
    assert_eq!(
        panels,
        [&[NodeId::from_index(0)][..], &[]],
        "the panels of saved nodes, none where the member is missing"
    );
    let read = windows[0].layout.as_ref().unwrap();
    let charts: Vec<(u64, Option<LinkGroup>, Option<&str>, i64)> = read
        .charts()
        .iter()
        .map(|(id, chart)| {
            (
                id.0,
                chart.link,
                chart.symbol.as_deref(),
                chart.viewport.unwrap().end().0,
            )
        })
        .collect();
    assert_eq!(
        charts,
        [(0, Some(LinkGroup(3)), Some("s"), 1), (2, None, None, 9)]
    );
    let LayoutNode::Split(root) = read.root() else {
        panic!("the root is a chart");
    };
    assert_eq!(root.id, SplitId(1));
    assert_eq!(root.direction, Direction::LeftToRight);
    let shares: Vec<f64> = root.children.iter().map(|child| child.share).collect();
    assert_eq!(shares, [1.0, 2.0]);
    let pane = read
        .chart(ChartId(2))
        .unwrap()
        .panes
        .panes()
        .first()
        .unwrap();
    let axis = pane.axes.first().unwrap();
    assert_eq!(
        (pane.height, axis.id, axis.side),
        (2.0, AxisId(1), AxisSide::Right)
    );
}

#[test]
fn version_3_opens_as_one_chart() {
    let base = r#"{"version": 3, "seed": 0, "nodes": [], "connections": [], "drawings": [],
        "history": {"undo": [], "redo": []}, "#;
    let viewport = Viewport::new(Timestamp(0), Timestamp(1)).unwrap();
    let one = |panes| {
        vec![SavedWindow::new(
            0,
            Some(ChartLayout::single(Chart {
                viewport: Some(viewport),
                panes,
                link: None,
                symbol: None,
            })),
            Vec::new(),
        )]
    };
    let panes = r#"[{"id": 3, "height": 1.0, "axes": [{"id": 4, "side": "left", "y": "auto"}]}]"#;
    let viewport_json = r#"{"start": 0, "end": 1, "y": "auto"}"#;
    let saved_panes = PaneLayout::new(vec![Pane {
        id: PaneId(3),
        height: 1.0,
        axes: vec![YAxis {
            id: AxisId(4),
            side: AxisSide::Left,
            y: YRange::Auto,
            scale: AxisScale::Linear,
        }],
    }])
    .unwrap();
    let cases = [
        (
            viewport_json,
            panes,
            one(saved_panes),
            "a viewport and panes",
        ),
        (
            viewport_json,
            "null",
            one(PaneLayout::default()),
            "the default panes",
        ),
        ("null", panes, Vec::new(), "no viewport, no chart"),
    ];
    for (viewport, panes, expected, case) in cases {
        let text = format!(r#"{base}"viewport": {viewport}, "panes": {panes}}}"#);
        assert_eq!(
            Workspace::from_json(&text).unwrap().windows,
            expected,
            "{case}"
        );
    }
    let text = format!(r#"{base}"viewport": {{"start": 0, "end": "1", "y": "auto"}}}}"#);
    assert_eq!(
        Workspace::from_json(&text),
        Err(ReadError::Field {
            path: String::from("viewport.end"),
            expected: "an integer of nanoseconds",
        }),
        "a version 3 viewport has its own path"
    );
}

#[test]
fn version_4_still_opens() {
    // This file is frozen: a later format version must still read it to the same workspace.
    let text = include_str!("../fixtures/version-4.json");
    let read = Workspace::from_json(text).unwrap();
    let viewport = |start, end| Some(Viewport::new(Timestamp(start), Timestamp(end)).unwrap());
    let chart = |id, viewport, link: Option<u64>, symbol: Option<&str>| LayoutNode::Chart {
        id: ChartId(id),
        chart: Chart {
            viewport,
            panes: PaneLayout::default(),
            link: link.map(LinkGroup),
            symbol: symbol.map(String::from),
        },
    };
    let mut fixed = Viewport::new(Timestamp(0), Timestamp(3_600_000_000_000)).unwrap();
    fixed.y = YRange::Fixed(Span::new(10.0, 20.0));
    let right = LayoutNode::Split(Split {
        id: SplitId(3),
        direction: Direction::TopToBottom,
        children: vec![
            SplitChild {
                share: 1.0,
                node: chart(2, viewport(0, 86_400_000_000_000), Some(1), Some("BTC-USD")),
            },
            SplitChild {
                share: 1.5,
                node: chart(4, Some(fixed), None, None),
            },
        ],
    });
    let expected = ChartLayout::new(LayoutNode::Split(Split {
        id: SplitId(1),
        direction: Direction::LeftToRight,
        children: vec![
            SplitChild {
                share: 2.0,
                node: chart(0, viewport(0, 3_600_000_000_000), Some(1), Some("BTC-USD")),
            },
            SplitChild {
                share: 1.0,
                node: right,
            },
        ],
    }))
    .unwrap();
    assert_eq!(
        read.windows,
        [SavedWindow::new(0, Some(expected), Vec::new())]
    );
    assert_eq!(read.graph.seed, 4);
    assert_eq!(read.graph.nodes.len(), 1);
}

#[test]
fn version_5_still_opens() {
    // This file is frozen: a later format version must still read it to the same workspace.
    let text = include_str!("../fixtures/version-5.json");
    let read = Workspace::from_json(text).unwrap();
    let hour = Viewport::new(Timestamp(0), Timestamp(3_600_000_000_000)).unwrap();
    let single = ChartLayout::single(fixture_chart(Some(hour), Some(1), Some("BTC-USD")));
    assert_eq!(
        read.windows,
        [
            SavedWindow::new(0, Some(single), Vec::new()),
            SavedWindow::new(1, Some(fixture_split()), Vec::new()),
            SavedWindow::new(2, None, vec![NodeId::from_index(0)]),
        ]
    );
    assert_eq!(
        read.shells,
        BTreeMap::from([(
            String::from("achart.desk"),
            vec![0x81, 0xa4, b't', b'a', b'b', b's', 0x92, 0x00, 0x01]
        )]),
        "a shell's state, kept as bytes"
    );
    assert_eq!(read.graph.seed, 5);
    assert_eq!(read.graph.nodes.len(), 1);
}

/// A chart of the version 5 fixture.
fn fixture_chart(viewport: Option<Viewport>, link: Option<u64>, symbol: Option<&str>) -> Chart {
    Chart {
        viewport,
        panes: PaneLayout::default(),
        link: link.map(LinkGroup),
        symbol: symbol.map(String::from),
    }
}

/// The split of window 1 of the version 5 fixture.
fn fixture_split() -> ChartLayout {
    let mut fixed = Viewport::new(Timestamp(0), Timestamp(86_400_000_000_000)).unwrap();
    fixed.y = YRange::Fixed(Span::new(10.0, 20.0));
    ChartLayout::new(LayoutNode::Split(Split {
        id: SplitId(1),
        direction: Direction::LeftToRight,
        children: vec![
            SplitChild {
                share: 2.0,
                node: LayoutNode::Chart {
                    id: ChartId(0),
                    chart: fixture_chart(None, Some(1), Some("BTC-USD")),
                },
            },
            SplitChild {
                share: 1.0,
                node: LayoutNode::Chart {
                    id: ChartId(2),
                    chart: fixture_chart(Some(fixed), None, None),
                },
            },
        ],
    }))
    .unwrap()
}

#[test]
fn the_deepest_layout_opens_again() {
    // A fixed y range nests deepest inside a chart, and the splits alternate direction so each
    // one adds a level.
    let mut layout = ChartLayout::single(chart_with_fixed_y());
    let mut next_to = ChartId(0);
    let mut direction = Direction::LeftToRight;
    while let Ok(id) = layout.split(next_to, direction, Place::After, chart_with_fixed_y()) {
        next_to = id;
        direction = match direction {
            Direction::LeftToRight => Direction::TopToBottom,
            Direction::TopToBottom => Direction::LeftToRight,
        };
    }
    assert_eq!(
        layout.charts().len(),
        ChartLayout::MAX_DEPTH + 1,
        "the splits stopped at the limit"
    );
    let workspace = Workspace {
        graph: SavedGraph::default(),
        windows: vec![SavedWindow::new(0, Some(layout), Vec::new())],
        shells: BTreeMap::new(),
    };
    assert_eq!(
        Workspace::from_json(&workspace.to_json()),
        Ok(workspace),
        "every layout the engine builds can be read back"
    );
}

fn chart_with_fixed_y() -> Chart {
    Chart {
        viewport: Some(Viewport::new(Timestamp(1), Timestamp(2)).unwrap()),
        panes: PaneLayout::new(vec![Pane {
            id: PaneId(0),
            height: 1.0,
            axes: vec![YAxis {
                id: AxisId(1),
                side: AxisSide::Right,
                y: YRange::Fixed(Span::new(0.0, 1.0)),
                scale: AxisScale::Linear,
            }],
        }])
        .unwrap(),
        link: None,
        symbol: None,
    }
}

mod theme;
mod version_6;
