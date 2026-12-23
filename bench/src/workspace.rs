//! Opening and saving the large workspace (ADR 0070).
//!
//! The large workspace has 4 windows of 4 charts each, laid out two by two. Each chart has the
//! standard chart's graph, a source, an SMA and an EMA, its four series and 25 drawings: 48
//! nodes, 64 series and 400 drawings. Each window and each chart has a theme layer and a
//! settings layer of five values, and the undo history holds 200 edits.

use std::collections::BTreeMap;

use achart_abi::{Settings, SettingsCodec as _};
use achart_core::{
    AxisId, ChartId, ChartState, Drawing, DrawingId, DrawingPlacement, Graph, LayerScope, Node,
    NodeDescription, NodeError, NodeId, Owner, PaneId, Placement, Series, SettingsLayer, WindowId,
};
use achart_indicators::{Ema, Sma};
use achart_sources::RandomWalk;
use achart_view::{
    Chart, ChartLayout, ChartRange, Direction, LayoutNode, LinkGroup, Split, SplitChild, SplitId,
    Viewport,
};
use achart_workspace::{SavedTheme, SavedWindow, ThemeScope, Workspace};

use crate::chart::standard_panes;
use crate::rows::{FIRST_BAR, bar_time};
use crate::standard::{EMA_PERIOD, SMA_PERIOD, indicator_settings};
use crate::{Error, SEED, encode};

/// Windows in the large workspace.
const WINDOWS: u64 = 4;
/// Charts in each window, two by two.
const CHARTS_PER_WINDOW: u64 = 4;
/// Drawings on each chart.
const DRAWINGS_PER_CHART: usize = 25;
/// Edits in the saved undo history.
const UNDO_EDITS: usize = 200;

/// The large workspace as the desktop host holds it: the graph and the windows.
#[derive(Debug)]
pub struct LargeWorkspace {
    /// The graph, with every node, series, drawing, layer and edit, theme layers included.
    pub graph: Graph,
    /// The windows, with their layouts.
    pub windows: Vec<SavedWindow>,
}

impl LargeWorkspace {
    /// Builds the large workspace.
    ///
    /// # Errors
    ///
    /// If an edit the graph should accept fails.
    pub fn new() -> Result<Self, Error> {
        let mut graph = Graph::with_seed(SEED);
        let mut windows = Vec::new();
        let mut drawings = Vec::new();
        for window in 0..WINDOWS {
            let id = WindowId(window);
            graph.add_window(id);
            graph
                .set_layer(
                    layer_key("window", window),
                    settings_layer(LayerScope::Window(id))?,
                )
                .map_err(|error| Error::context("window layer", error))?;
            set_theme_layer(&mut graph, ThemeScope::Window(id))?;
            let mut charts = Vec::new();
            for _ in 0..CHARTS_PER_WINDOW {
                let chart = add_chart(&mut graph, id)?;
                set_theme_layer(&mut graph, ThemeScope::Chart(chart))?;
                drawings.extend(add_drawings(&mut graph, chart)?);
                charts.push(chart);
            }
            windows.push(saved_window(window, &charts)?);
        }
        // The undo history keeps the last 200 steps, the drawings' edits, and drops the steps
        // that built the workspace.
        graph.set_undo_limit(UNDO_EDITS);
        for (edit, &drawing) in (0..UNDO_EDITS).zip(drawings.iter().cycle()) {
            graph.set_drawing_state(drawing, trendline_state(edit)?);
        }
        Ok(Self { graph, windows })
    }

    /// The workspace as `workspace.json` text.
    #[must_use]
    pub fn json(&self) -> String {
        save(&self.graph, &self.windows)
    }
}

/// Saving: `Graph::save` and `Workspace::to_json`, with the host's windows copied into the
/// workspace. Writing the file isn't counted (ADR 0070).
#[must_use]
pub fn save(graph: &Graph, windows: &[SavedWindow]) -> String {
    Workspace {
        graph: graph.save(),
        windows: windows.to_vec(),
        shells: BTreeMap::new(),
        stores: achart_workspace::StoresFolder::Plugins,
    }
    .to_json()
}

/// What opening a workspace gives the host: the workspace as read, and the graph built from
/// it. A scenario returns it, so freeing it isn't measured.
#[derive(Debug)]
pub struct Opened {
    /// The workspace, as `Workspace::from_json` read it.
    pub workspace: Workspace,
    /// The graph `Graph::load` built.
    pub graph: Graph,
}

/// Opening: `Workspace::from_json` and `Graph::load`, building each node with a factory of
/// native nodes.
///
/// # Errors
///
/// If the text doesn't read or leaves warnings, or the load fails or leaves a node unbuilt.
pub fn open(json: &str) -> Result<Opened, Error> {
    let read =
        Workspace::from_json(json).map_err(|error| Error::context("workspace.json", error))?;
    if !read.warnings.is_empty() {
        return Err(Error::new("reading the workspace left warnings"));
    }
    let workspace = read.workspace;
    let loaded = Graph::load(&workspace.graph, &mut native_node)
        .map_err(|error| Error::context("loading the graph", error))?;
    if !loaded.unbuilt.is_empty() {
        return Err(Error::new("the load left nodes unbuilt"));
    }
    Ok(Opened {
        workspace,
        graph: loaded.graph,
    })
}

/// Adds a chart to `window`, with its source, SMA, EMA, series and settings layer.
fn add_chart(graph: &mut Graph, window: WindowId) -> Result<ChartId, Error> {
    let symbol = format!("SYM{}", graph.charts().count());
    let chart = graph
        .add_chart(ChartState {
            symbol,
            timeframe: "1m".into(),
            window,
        })
        .map_err(|error| Error::context("chart", error))?;
    let owner = Owner::Chart(chart);
    let mut add = |description: NodeDescription| {
        graph
            .add_described_owned(description, owner, &mut native_node)
            .map_err(|error| Error::context("node", error))
    };
    let source = add(description("random-walk", walk_settings()?))?;
    let sma = add(description("sma", indicator_settings(SMA_PERIOD)?))?;
    let ema = add(description("ema", indicator_settings(EMA_PERIOD)?))?;
    for node in [sma, ema] {
        graph
            .connect(source.output(0), node.input(0))
            .map_err(|error| Error::context("connection", error))?;
    }
    add_series(graph, chart, source, sma, ema)?;
    graph
        .set_layer(
            layer_key("chart", chart.0),
            settings_layer(LayerScope::Chart(chart))?,
        )
        .map_err(|error| Error::context("chart layer", error))?;
    Ok(chart)
}

/// The chart's four series: candles and two lines in the price pane, volume in the pane below.
fn add_series(
    graph: &mut Graph,
    chart: ChartId,
    source: NodeId,
    sma: NodeId,
    ema: NodeId,
) -> Result<(), Error> {
    let price = Placement {
        chart,
        pane: PaneId(0),
        axis: AxisId(1),
    };
    let volume = Placement {
        chart,
        pane: PaneId(2),
        axis: AxisId(3),
    };
    let series = [
        ("chart.candles", source, price),
        ("chart.line", sma, price),
        ("chart.line", ema, price),
        ("chart.histogram", source, volume),
    ];
    for (kind, node, placement) in series {
        graph
            .add_series(Series {
                kind: kind.into(),
                settings_version: None,
                settings: encode(&Settings::new().with("width", 1_i64))?,
                inputs: vec![node.output(0)],
                owner: Some(Owner::Chart(chart)),
                placements: vec![placement],
            })
            .map_err(|error| Error::context("series", error))?;
    }
    Ok(())
}

/// Adds `chart`'s trendlines, on its price pane.
fn add_drawings(graph: &mut Graph, chart: ChartId) -> Result<Vec<DrawingId>, Error> {
    (0..DRAWINGS_PER_CHART)
        .map(|drawing| {
            graph
                .add_drawing(Drawing {
                    tool: "achart.trendline".into(),
                    state: trendline_state(drawing)?,
                    placement: DrawingPlacement {
                        chart,
                        pane: PaneId(0),
                        axis: None,
                    },
                })
                .map_err(|error| Error::context("drawing", error))
        })
        .collect()
}

/// A trendline's state: two points, each a time and a price.
fn trendline_state(seed: usize) -> Result<Vec<u8>, Error> {
    let offset = i64::try_from(seed).unwrap_or(0);
    encode(
        &Settings::new()
            .with("from", bar_time(seed).0)
            .with(
                "from_price",
                100.0 + 0.25 * f64::from(u32::try_from(seed).unwrap_or(0)),
            )
            .with("to", FIRST_BAR.0 + 3_600_000_000_000 * (offset + 1))
            .with("to_price", 101.5),
    )
}

/// A window's two by two layout of `charts`.
fn saved_window(key: u64, charts: &[ChartId]) -> Result<SavedWindow, Error> {
    let [first, second, third, fourth] = charts else {
        return Err(Error::new("a window has four charts"));
    };
    // Split ids only need to differ from each other and from the charts' ids.
    let (top, bottom, rows) = (SplitId(100), SplitId(101), SplitId(102));
    let root = split(
        rows,
        Direction::TopToBottom,
        [
            split(
                top,
                Direction::LeftToRight,
                [chart(*first)?, chart(*second)?],
            ),
            split(
                bottom,
                Direction::LeftToRight,
                [chart(*third)?, chart(*fourth)?],
            ),
        ],
    );
    let layout = ChartLayout::new(root).map_err(|error| Error::context("layout", error))?;
    Ok(SavedWindow::new(key, Some(layout), Vec::new()))
}

/// Chart `id` of a layout, showing 10,000 bars in the standard chart's panes.
fn chart(id: ChartId) -> Result<LayoutNode, Error> {
    let viewport = Viewport::new(bar_time(0), bar_time(10_000))
        .map_err(|error| Error::context("viewport", error))?;
    Ok(LayoutNode::Chart {
        id,
        chart: Chart {
            range: ChartRange::Fixed(viewport),
            panes: standard_panes()?,
            link: Some(LinkGroup(1)),
        },
    })
}

fn split(id: SplitId, direction: Direction, nodes: [LayoutNode; 2]) -> LayoutNode {
    LayoutNode::Split(Split {
        id,
        direction,
        children: nodes
            .into_iter()
            .map(|node| SplitChild { share: 1.0, node })
            .collect(),
    })
}

/// Gives `scope` [`theme_layer`] in `graph`, as the desktop's windows keep a theme layer.
fn set_theme_layer(graph: &mut Graph, scope: ThemeScope) -> Result<(), Error> {
    let layer = theme_layer()
        .layer(scope)
        .map_err(|error| Error::context("theme layer", error))?;
    graph
        .set_layer(scope.key(), layer)
        .map_err(|error| Error::context("theme layer", error))
}

/// A theme layer of five values.
fn theme_layer() -> SavedTheme {
    let mut theme = SavedTheme::new();
    for (token, value) in [
        ("color.background", "#131722"),
        ("color.text", "#d1d4dc"),
        ("color.grid", "#2a2e39"),
        ("color.candle.up.body", "#26a69a"),
        ("color.candle.down.body", "#ef5350"),
    ] {
        theme.values.insert(token.into(), value.into());
    }
    theme
}

/// A settings layer of five values on `scope`.
fn settings_layer(scope: LayerScope) -> Result<SettingsLayer, Error> {
    Ok(SettingsLayer {
        scope,
        version: 1,
        values: encode(
            &Settings::new()
                .with("period", 21_i64)
                .with("level", 70.0)
                .with("source", "close")
                .with("smooth", true)
                .with("color", "#2962ff"),
        )?,
    })
}

fn layer_key(scope: &str, id: u64) -> Vec<u8> {
    format!("{scope}/{id}").into_bytes()
}

fn description(kind: &str, settings: Vec<u8>) -> NodeDescription {
    NodeDescription {
        kind: kind.into(),
        settings,
        settings_version: 1,
    }
}

fn walk_settings() -> Result<Vec<u8>, Error> {
    encode(
        &Settings::new()
            .with("start", 100.0)
            .with("volatility", 0.002),
    )
}

/// The host's factory for the large workspace: the native random walk, SMA and EMA.
fn native_node(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let settings = Settings::decode(&description.settings).map_err(node_error)?;
    let period = || -> Result<u32, NodeError> {
        let period = settings.int("period").map_err(node_error)?;
        u32::try_from(period).map_err(node_error)
    };
    let refused = || NodeError {
        message: format!("`{}` refused its settings", description.kind),
    };
    match description.kind.as_str() {
        "random-walk" => {
            let start = settings.f64("start").map_err(node_error)?;
            let volatility = settings.f64("volatility").map_err(node_error)?;
            Ok(Box::new(
                RandomWalk::new(start, volatility).ok_or_else(refused)?,
            ))
        }
        "sma" => {
            let column = settings.str("column").map_err(node_error)?;
            let sma = Sma::new(column, period()?).ok_or_else(refused)?;
            Ok(Box::new(sma))
        }
        "ema" => {
            let column = settings.str("column").map_err(node_error)?;
            Ok(Box::new(Ema::new(column, period()?).ok_or_else(refused)?))
        }
        kind => Err(NodeError {
            message: format!("no native node `{kind}`"),
        }),
    }
}

fn node_error(error: impl std::fmt::Display) -> NodeError {
    NodeError {
        message: error.to_string(),
    }
}
