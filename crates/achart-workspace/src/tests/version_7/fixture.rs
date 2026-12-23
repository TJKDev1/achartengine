//! What the frozen `fixtures/version-7-drawing-placements.json` holds, written out here rather
//! than taken from the writer's tests, so a change to those can't change what the fixture must
//! read as. It is what `fixtures/version-6.json` converts to, with a log axis and drawings on
//! other panes and axes, so it has every member and every kind of edit. The frozen
//! `fixtures/version-7-theme-layers.json`, from before #421, holds the same workspace with no
//! placements, which a read puts on chart 2's pane 0 ([`before_placements`]), and the frozen
//! `fixtures/version-7.json`, from before #458, holds that with its theme layers as `theme`
//! members too.

use achart_abi::SettingsCodec;
use alloc::borrow::ToOwned;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::Settings;
use achart_core::{
    AppEdit, ChartState, Connection, Drawing, DrawingId, DrawingPlacement, LayerScope,
    NodeDescription, NodeId, Owner, Placement, SavedEdit, SavedGraph, SavedHistory, SavedNode,
    SavedSeries, SavedStep, Series, SeriesId, SettingsLayer, Timestamp, WindowId,
};
use achart_view::{
    AxisId, AxisMargins, AxisScale, AxisSide, Chart, ChartId, ChartLayout, ChartRange, Direction,
    LayoutNode, LinkGroup, Pane, PaneId, PaneLayout, Span, Split, SplitChild, SplitId, Viewport,
    YAxis, YRange,
};

use crate::{SavedWindow, Workspace};

/// The workspace `fixtures/version-7-drawing-placements.json` holds. Window 4's layout has the
/// graph's charts 2 to 4, and the graph's chart 0, which a series is placed on, is in no layout.
/// The drawing is on chart 4's hidden axis, and the one the history puts back on chart 3.
pub(super) fn version_7() -> Workspace {
    Workspace {
        graph: graph(),
        windows: vec![
            SavedWindow::new(4, Some(layout()), vec![NodeId::from_index(2)]),
            // A window of a panel alone, which window 9's owner gives it.
            SavedWindow::new(9, None, vec![NodeId::from_index(3)]),
        ],
        shells: BTreeMap::from([
            (String::from("desk"), vec![0x81, 0xa1]),
            (String::from("grid"), Vec::new()),
        ]),
        stores: crate::StoresFolder::Plugins,
    }
}

fn graph() -> SavedGraph {
    let sma = Settings::new()
        .with("gap", f64::NEG_INFINITY)
        .with("on", false)
        .with("period", 20_i64)
        .with("start", 1e300);
    let panel = Settings::new()
        .with("inf", f64::INFINITY)
        .with("nan", f64::NAN)
        .with("offset", -3_i64)
        .with("ratio", 0.25);
    SavedGraph {
        seed: 7,
        nodes: vec![
            node(1, "sma", sma.encode().unwrap(), 3),
            node(2, "raw", vec![0x0a, 0xff], 1),
            node(3, "panel", panel.encode().unwrap(), 1),
            node(5, "note", Settings::new().encode().unwrap(), 1),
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
        drawings: vec![trendline(vec![0x92, 0x01], on(4, 0, Some(3)))],
        windows: BTreeSet::from([WindowId(4), WindowId(9)]),
        charts: charts(),
        owners: BTreeMap::from([
            (NodeId::from_index(1), Owner::Chart(ChartId(0))),
            (NodeId::from_index(2), Owner::Window(WindowId(4))),
            (NodeId::from_index(3), Owner::Window(WindowId(9))),
        ]),
        layers: layers(),
        series: vec![
            SavedSeries {
                id: SeriesId(3),
                series: line(),
            },
            SavedSeries {
                id: SeriesId(1),
                series: Series {
                    kind: "someone.else".to_owned(),
                    settings_version: None,
                    settings: vec![0xc1],
                    inputs: vec![
                        NodeId::from_index(2).output(0),
                        NodeId::from_index(1).output(0),
                    ],
                    owner: None,
                    placements: Vec::new(),
                },
            },
        ],
        history: history(),
    }
}

fn layers() -> BTreeMap<Vec<u8>, SettingsLayer> {
    let layer = |scope, version, values| SettingsLayer {
        scope,
        version,
        values,
    };
    let period = |period: i64| Settings::new().with("period", period).encode().unwrap();
    // The window's and the chart's `theme` members, as the settings layers they become
    // (#458): one string for each token, under its part.
    let theme = |pairs: &[(&str, &str)]| {
        let mut settings = Settings::new();
        for &(name, value) in pairs {
            settings = settings.with(name, value);
        }
        settings.encode().unwrap()
    };
    BTreeMap::from([
        (
            b"10:chart.line,6:series,1:3,3:all,".to_vec(),
            layer(
                LayerScope::Series(SeriesId(3)),
                1,
                Settings::new().with("color", "#000").encode().unwrap(),
            ),
        ),
        (
            b"3:sma,5:chart,1:0,3:all,".to_vec(),
            layer(LayerScope::Chart(ChartId(0)), 3, period(30)),
        ),
        (
            b"3:sma,6:window,1:4,3:all,".to_vec(),
            layer(LayerScope::Window(WindowId(4)), 3, period(9)),
        ),
        (
            b"3:sma,9:workspace,3:all,".to_vec(),
            layer(LayerScope::Workspace, 3, period(14)),
        ),
        (
            vec![0xff, 0x01],
            layer(LayerScope::Node(NodeId::from_index(1)), 2, vec![0xc1]),
        ),
        (
            b"12:achart.theme,6:window,1:4,3:all,".to_vec(),
            layer(
                LayerScope::Window(WindowId(4)),
                1,
                theme(&[
                    ("dark/color.down", "#7ed3bc"),
                    ("values/color.up", "{color.down}"),
                    ("values/knob.weight", "2"),
                ]),
            ),
        ),
        (
            b"12:achart.theme,5:chart,1:3,3:all,".to_vec(),
            layer(
                LayerScope::Chart(ChartId(3)),
                1,
                theme(&[("light/color.text", "mix(#000000, #ffffff, 0.1)")]),
            ),
        ),
    ])
}

fn history() -> SavedHistory {
    let step = |edits| SavedStep { edits, label: None };
    SavedHistory {
        undo: vec![
            step(vec![
                SavedEdit::Restore {
                    node: node(0, "raw", vec![0x0a, 0xff], 1),
                },
                SavedEdit::Replace {
                    node: node(2, "raw", vec![0x0a, 0xff], 1),
                },
                SavedEdit::Disconnect {
                    input: NodeId::from_index(2).input(3),
                },
                SavedEdit::Connect(Connection::feedback(
                    NodeId::from_index(2).output(0),
                    NodeId::from_index(1).input(0),
                )),
            ]),
            step(vec![
                SavedEdit::AddDrawing {
                    id: DrawingId(1),
                    drawing: trendline(vec![0x92, 0xff], on(3, 0, None)),
                },
                SavedEdit::SetDrawing {
                    id: DrawingId(0),
                    state: vec![0x01],
                },
            ]),
            step(graph_edits()),
        ],
        redo: vec![step(vec![
            SavedEdit::Remove {
                node: NodeId::from_index(1),
            },
            SavedEdit::Restart {
                node: NodeId::from_index(1),
                nodes: vec![node(1, "raw", vec![0x0a, 0xff], 1)],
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
        ])],
    }
}

/// The edits of windows, charts, owners, layers and series, and the app edit.
fn graph_edits() -> Vec<SavedEdit> {
    vec![
        SavedEdit::AddWindow { id: WindowId(6) },
        SavedEdit::RemoveWindow { id: WindowId(6) },
        SavedEdit::AddChart {
            id: ChartId(1),
            chart: chart("BTC"),
        },
        SavedEdit::SetChart {
            id: ChartId(1),
            chart: chart("ETH"),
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
            series: line(),
        },
        SavedEdit::SetSeries {
            id: SeriesId(5),
            series: Series {
                owner: None,
                ..line()
            },
        },
        SavedEdit::RemoveSeries { id: SeriesId(5) },
        SavedEdit::MoveSeries {
            id: SeriesId(3),
            to: 1,
        },
    ]
}

fn node(id: usize, kind: &str, settings: Vec<u8>, settings_version: u32) -> SavedNode {
    SavedNode {
        id: NodeId::from_index(id),
        description: NodeDescription {
            kind: kind.to_owned(),
            settings,
            settings_version,
        },
    }
}

fn trendline(state: Vec<u8>, placement: DrawingPlacement) -> Drawing {
    Drawing {
        tool: String::from("trendline"),
        state,
        placement,
    }
}

/// The workspace the frozen files from before #421 read as: [`version_7`] with every drawing on
/// the first chart of window 4's layout, chart 2, on its top pane and main axis.
pub(super) fn before_placements() -> Workspace {
    let mut workspace = version_7();
    let graph = &mut workspace.graph;
    let history = graph.history.undo.iter_mut().chain(&mut graph.history.redo);
    let put_back = history.flat_map(|step| &mut step.edits).filter_map(|edit| {
        if let SavedEdit::AddDrawing { drawing, .. } = edit {
            Some(drawing)
        } else {
            None
        }
    });
    for drawing in graph.drawings.iter_mut().chain(put_back) {
        drawing.placement = on(2, 0, None);
    }
    workspace
}

/// Pane `pane` of chart `chart`, on `axis` or the pane's main axis.
fn on(chart: u64, pane: u64, axis: Option<u64>) -> DrawingPlacement {
    DrawingPlacement {
        chart: ChartId(chart),
        pane: PaneId(pane),
        axis: axis.map(AxisId),
    }
}

/// `symbol` hourly in window 4.
fn chart(symbol: &str) -> ChartState {
    ChartState {
        symbol: symbol.to_owned(),
        timeframe: "1h".to_owned(),
        window: WindowId(4),
    }
}

/// The graph's charts: chart 0, and the charts of window 4's layout, 2 to 4.
fn charts() -> BTreeMap<ChartId, ChartState> {
    BTreeMap::from([
        (ChartId(0), chart("BTC")),
        (ChartId(2), converted("a \"b\"")),
        (ChartId(3), converted("")),
        (ChartId(4), converted("")),
    ])
}

/// A chart of window 4's layout, which the graph gets with the layout chart's symbol and no
/// timeframe.
fn converted(symbol: &str) -> ChartState {
    ChartState {
        symbol: symbol.to_owned(),
        timeframe: String::new(),
        window: WindowId(4),
    }
}

/// Series 3: a white line on node 1, owned by chart 0 and placed on its pane 0.
fn line() -> Series {
    Series {
        settings_version: None,
        kind: "chart.line".to_owned(),
        settings: Settings::new().with("color", "#fff").encode().unwrap(),
        inputs: vec![NodeId::from_index(1).output(0)],
        owner: Some(Owner::Chart(ChartId(0))),
        placements: vec![Placement {
            chart: ChartId(0),
            pane: PaneId(0),
            axis: AxisId(1),
        }],
    }
}

/// Window 4's layout: chart 2 above charts 3 and 4 side by side.
fn layout() -> ChartLayout {
    let axis = |y| YAxis {
        id: AxisId(1),
        side: AxisSide::Right,
        y,
        scale: AxisScale::Linear,
        margins: AxisMargins::default(),
    };
    let panes = |y| {
        PaneLayout::new(vec![Pane {
            id: PaneId(0),
            height: 1.0,
            axes: vec![axis(y)],
        }])
        .unwrap()
    };
    let top = Chart {
        range: ChartRange::Fixed(Viewport::new(Timestamp(1), Timestamp(2)).unwrap()),
        panes: panes(YRange::Fixed(Span::new(f64::NAN, f64::NEG_INFINITY))),
        link: Some(LinkGroup(7)),
    };
    let bottom = Chart {
        range: ChartRange::All,
        panes: panes(YRange::Auto),
        link: None,
    };
    let child = |share, id, chart| SplitChild {
        share,
        node: LayoutNode::Chart {
            id: ChartId(id),
            chart,
        },
    };
    let right = left_and_hidden();
    let below = SplitChild {
        share: 0.5,
        node: LayoutNode::Split(Split {
            id: SplitId(4),
            direction: Direction::LeftToRight,
            children: vec![child(1.0, 3, bottom), child(1.0, 4, right)],
        }),
    };
    ChartLayout::new(LayoutNode::Split(Split {
        id: SplitId(1),
        direction: Direction::TopToBottom,
        children: vec![child(1.0, 2, top), below],
    }))
    .unwrap()
}

/// Chart 4: one pane with a log axis on the left and a hidden one.
fn left_and_hidden() -> Chart {
    Chart {
        range: ChartRange::All,
        panes: PaneLayout::new(vec![Pane {
            id: PaneId(0),
            height: 1.0,
            axes: vec![
                YAxis {
                    id: AxisId(2),
                    side: AxisSide::Left,
                    y: YRange::Auto,
                    scale: AxisScale::Log,
                    margins: AxisMargins::default(),
                },
                YAxis {
                    id: AxisId(3),
                    side: AxisSide::Hidden,
                    y: YRange::Auto,
                    scale: AxisScale::Linear,
                    margins: AxisMargins::default(),
                },
            ],
        }])
        .unwrap(),
        link: None,
    }
}
