//! Tests of writing a workspace and reading it back, and of rebuilding its graph (#128).

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::Settings;
use achart_core::{
    Change, Column, ColumnType, ColumnValues, Connection, Context, Dataset, Drawing, Graph, Input,
    Node, NodeDescription, NodeError, NodeId, SavedGraph, SavedNode, Schema, Timestamp,
};
use achart_view::{
    AxisId, AxisSide, LayoutError, Pane, PaneId, PaneLayout, Span, Viewport, ViewportError, YAxis,
    YRange,
};

use crate::{FORMAT_VERSION, ReadError, SyntaxError, Workspace};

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
                },
                YAxis {
                    id: AxisId(8),
                    side: AxisSide::Hidden,
                    y: YRange::Fixed(Span::new(0.0, 1000.0)),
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
            }],
        },
    ])
    .unwrap()
}

/// A graph of `noise → pass`, with a removed node between them, and a chart.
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
    graph.add_drawing(Drawing {
        tool: String::from("trendline"),
        state: vec![0x92, 0x01, 0xff],
    });
    let mut viewport = Viewport::new(Timestamp(-10), Timestamp(1_000)).unwrap();
    viewport.y = YRange::Fixed(Span::new(-1.5, 2.0));
    let workspace = Workspace {
        graph: graph.save(),
        viewport: Some(viewport),
        panes: Some(layout()),
    };
    (graph, workspace)
}

#[test]
fn a_workspace_survives_a_round_trip() {
    let (_, workspace) = saved_chart();
    let text = workspace.to_json();
    assert_eq!(Workspace::from_json(&text), Ok(workspace), "{text}");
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
                        kind: String::from("sma"),
                        settings: Vec::new(),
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
        },
        viewport: Some(viewport),
        panes: Some(layout()),
    };
    assert_eq!(Workspace::from_json(text), Ok(expected));
}

/// What [`writes_the_current_format`] expects.
const WRITTEN: &str = r#"{
  "version": 2,
  "seed": 7,
  "nodes": [
    {
      "id": 1,
      "kind": "sma",
      "settings": {
        "gap": {
          "f64": "-inf"
        },
        "on": false,
        "period": 20,
        "start": 1e300
      }
    },
    {
      "id": 2,
      "kind": "raw",
      "settings_msgpack": "0aff"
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
  "drawings": []
}
"#;

#[test]
fn writes_the_current_format() {
    let workspace = Workspace {
        graph: SavedGraph {
            seed: 7,
            nodes: vec![
                SavedNode {
                    id: NodeId::from_index(1),
                    description: describe(
                        "sma",
                        &Settings::new()
                            .with("period", 20_i64)
                            .with("start", 1e300)
                            .with("on", false)
                            .with("gap", f64::NEG_INFINITY),
                    ),
                },
                SavedNode {
                    id: NodeId::from_index(2),
                    description: NodeDescription {
                        kind: String::from("raw"),
                        settings: vec![0x0a, 0xff],
                    },
                },
            ],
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
            drawings: Vec::new(),
        },
        viewport: Some(Viewport::new(Timestamp(1), Timestamp(2)).unwrap()),
        panes: Some(
            PaneLayout::new(vec![Pane {
                id: PaneId(0),
                height: 1.0,
                axes: vec![YAxis {
                    id: AxisId(1),
                    side: AxisSide::Right,
                    y: YRange::Fixed(Span::new(f64::NAN, f64::NEG_INFINITY)),
                }],
            }])
            .unwrap(),
        ),
    };
    assert_eq!(workspace.to_json(), WRITTEN);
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
        },
        viewport: None,
        panes: None,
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
                    },
                }],
                connections: Vec::new(),
                drawings: Vec::new(),
            },
            viewport: None,
            panes: None,
        };
        let text = workspace.to_json();
        assert!(text.contains("settings_msgpack"), "{case}: {text}");
        assert_eq!(Workspace::from_json(&text), Ok(workspace), "{case}");
    }
}

/// A workspace of the current version that the error cases below change one part of.
const BASE: &str = r#"{"version": 2, "seed": 0,
    "nodes": [{"id": 0, "kind": "k", "settings": {}}],
    "connections": [{"from": {"node": 0, "port": 0}, "to": {"node": 0, "port": 1}}],
    "viewport": {"start": 0, "end": 1, "y": "auto"},
    "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 0, "side": "left", "y": "auto"}]}],
    "drawings": [{"tool": "t", "state": ""}]}"#;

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
        part: r#""version": 2"#,
        by: r#""version": "2""#,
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
        path: "panes[0].height",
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
        path: "viewport",
        expected: "an object",
    },
    BadValue {
        part: r#""start": 0,"#,
        by: r#""start": 0.5,"#,
        path: "viewport.start",
        expected: "an integer of nanoseconds",
    },
    BadValue {
        part: r#""end": 1,"#,
        by: r#""end": "1","#,
        path: "viewport.end",
        expected: "an integer of nanoseconds",
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": "fixed""#,
        path: "viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"fixed": {"start": 1.0}}"#,
        path: "viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"fixed": {"end": 1.0}}"#,
        path: "viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"fixed": [1.0, 2.0]}"#,
        path: "viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"fixed": {"start": 0.0, "end": 1.0}, "x": 1}"#,
        path: "viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": {"range": {"start": 0.0, "end": 1.0}}"#,
        path: "viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""end": 1, "y": "auto""#,
        by: r#""end": 1, "y": null"#,
        path: "viewport.y",
        expected: super::read::Y_RANGE,
    },
    BadValue {
        part: r#""panes": [{"id": 0,"#,
        by: r#""panes": [{"id": "0","#,
        path: "panes[0].id",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""height": 1.0"#,
        by: r#""height": "tall""#,
        path: "panes[0].height",
        expected: "a number",
    },
    BadValue {
        part: r#""height": 1.0"#,
        by: r#""height": true"#,
        path: "panes[0].height",
        expected: "a number",
    },
    BadValue {
        part: r#""axes": [{"id": 0, "side": "left", "y": "auto"}]"#,
        by: r#""axes": {}"#,
        path: "panes[0].axes",
        expected: "an array",
    },
    BadValue {
        part: r#""axes": [{"id": 0,"#,
        by: r#""axes": [{"id": -1,"#,
        path: "panes[0].axes[0].id",
        expected: "an unsigned integer",
    },
    BadValue {
        part: r#""side": "left""#,
        by: r#""side": "top""#,
        path: "panes[0].axes[0].side",
        expected: "\"left\", \"right\" or \"hidden\"",
    },
    BadValue {
        part: r#""side": "left""#,
        by: r#""side": 0"#,
        path: "panes[0].axes[0].side",
        expected: "\"left\", \"right\" or \"hidden\"",
    },
    BadValue {
        part: r#""side": "left", "y": "auto""#,
        by: r#""side": "left", "y": 1"#,
        path: "panes[0].axes[0].y",
        expected: super::read::Y_RANGE,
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
    let workspace = Workspace::from_json(text).unwrap();
    assert_eq!((workspace.viewport, workspace.panes), (None, None));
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
            "workspace.json has format version 9, and this engine reads format versions 1 up to 2",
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
