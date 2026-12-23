//! A [`Workspace`] from the JSON value of any format version.
//!
//! Each version has its own reader. When the format changes, the new version gets a reader and
//! the old ones stay, so every workspace written before still opens (ADR 0010). Members the
//! version doesn't know are ignored.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{
    AppEdit, ChartState, Connection, Drawing, DrawingId, DrawingPlacement, Edge, InputPort,
    LayerScope, NodeDescription, NodeId, OutputPort, Owner, Placement, SavedEdit, SavedGraph,
    SavedHistory, SavedNode, SavedSeries, SavedStep, Series, SeriesId, SettingsLayer, Timestamp,
    WindowId,
};
use achart_json::Json;
use achart_view::{
    AxisId, AxisMargins, AxisScale, AxisSide, Chart, ChartId, ChartLayout, ChartRange, Direction,
    Latest, LatestError, LayoutNode, LinkGroup, Pane, PaneId, PaneLayout, Span, Split, SplitChild,
    SplitId, Viewport, YAxis, YRange,
};

use crate::read::placement::{UNPLACED, place_drawings};
use crate::{
    FramePosition, FrameSize, MAX_THEME_LAYER_BYTES, ReadError, ReadWarning, ReadWorkspace,
    SavedTheme, SavedWindow, StoresFolder, ThemeScope, ViewportProblem, WindowFrame, Workspace,
    check_windows, check_workspace,
};

mod placement;

pub(crate) fn workspace(json: &Json) -> Result<(u64, ReadWorkspace), ReadError> {
    let root = Object::new(json, String::new())?;
    let version = root.field("version", "an unsigned integer", as_u64)?;
    let read = match version {
        1 => old_chart(&root, connection_1, SavedHistory::default()),
        2 => old_chart(&root, connection_2, SavedHistory::default()),
        3 => old_chart(
            &root,
            connection_2,
            saved_history(&root, Format::BeforeSix)?,
        ),
        4 => version_4(&root),
        5 => version_5(&root),
        6 => version_6(&root),
        7 => version_7_on(&root, Format::Seven),
        8 => version_7_on(&root, Format::Eight),
        9 | 10 => version_9_on(&root),
        version => Err(ReadError::UnknownVersion { version }),
    }?;
    Ok((version, read))
}

/// Version 9 is version 8 with the name of the folder that holds the plugins' stores (ADR 0096).
/// Version 10 adds only that a node may own a node (ADR 0098).
fn version_9_on(root: &Object<'_>) -> Result<ReadWorkspace, ReadError> {
    let mut read = version_7_on(root, Format::Eight)?;
    read.workspace.stores =
        root.field("stores", "`plugins` or `stores-` and a number", |json| {
            as_str(json).and_then(StoresFolder::from_name)
        })?;
    Ok(read)
}

/// Version 7 is version 6 with each layout's key a window of the graph and each of its charts'
/// ids the graph's, so a layout's chart has no `symbol`: the graph's chart has it (ADR 0066).
fn version_7_on(root: &Object<'_>, format: Format) -> Result<ReadWorkspace, ReadError> {
    let mut graph = graph_6_on(root, format)?;
    let mut windows = Vec::new();
    let mut warnings = Vec::new();
    for mut read in root.items("layouts", |json, path| {
        saved_window(json, path, format, Layouts::Graph)
    })? {
        let window = WindowId(read.saved.key);
        warnings.extend(
            core::mem::take(&mut read.bad_viewports)
                .into_iter()
                .map(|bad| {
                    let chart = bad.chart;
                    bad.into_warning(window, chart)
                }),
        );
        warnings.extend(
            core::mem::take(&mut read.bad_frame)
                .into_iter()
                .map(|path| ReadWarning::Frame { window, path }),
        );
        windows.push(read.into_graph(&mut graph, &root.path("layouts"))?);
    }
    place_drawings(&mut graph, &mut windows, &root.path("drawings"))?;
    for window in &mut windows {
        window.panels = crate::panels_of(&graph, window.key);
    }
    let workspace = Workspace {
        graph,
        windows,
        shells: optional_shells(root)?,
        stores: StoresFolder::Plugins,
    };
    check_workspace(&workspace).map_err(ReadError::Windows)?;
    Ok(ReadWorkspace {
        workspace,
        warnings,
    })
}

/// Version 6 adds the graph's windows, charts, series and settings layers, each node's owner
/// and settings version, and the history's edits of them (ADR 0062, ADR 0065). The app's
/// windows move to `layouts`, without `panels`: a window's panels are the nodes the graph's
/// owners put in it. A layout's key and chart ids are its own, which [`adopt`] makes the
/// graph's.
fn version_6(root: &Object<'_>) -> Result<ReadWorkspace, ReadError> {
    let mut graph = graph_6_on(root, Format::Six)?;
    let mut windows = root.items("layouts", |json, path| {
        saved_window(json, path, Format::Six, Layouts::Own)
    })?;
    for window in &mut windows {
        window.saved.panels = crate::panels_of(&graph, window.saved.key);
    }
    check_windows(&saved_of(&windows)).map_err(ReadError::Windows)?;
    let mut warnings = Vec::new();
    let mut windows = adopt(&mut graph, windows, &root.path("layouts"), &mut warnings)?;
    place_drawings(&mut graph, &mut windows, &root.path("drawings"))?;
    let workspace = Workspace {
        graph,
        windows,
        shells: optional_shells(root)?,
        stores: StoresFolder::Plugins,
    };
    check_workspace(&workspace).map_err(ReadError::Windows)?;
    Ok(ReadWorkspace {
        workspace,
        warnings,
    })
}

/// The windows of `read`, without what [`adopt`] reads of them.
fn saved_of(read: &[ReadWindow]) -> Vec<SavedWindow> {
    read.iter().map(|read| read.saved.clone()).collect()
}

/// A chart's viewport that didn't fit, recorded with the chart's id as written in the layout
/// until [`adopt`] gives pre-version-7 charts their graph ids.
struct BadViewport {
    chart: ChartId,
    path: String,
    reason: ViewportProblem,
}

impl BadViewport {
    fn into_warning(self, window: WindowId, chart: ChartId) -> ReadWarning {
        ReadWarning::Viewport {
            window,
            chart,
            path: self.path,
            reason: self.reason,
        }
    }
}

/// A window as a file has it: before version 7 its layout's chart ids are its own, with the
/// symbol of each of its charts that has one. Its `theme` members are by those ids too.
struct ReadWindow {
    saved: SavedWindow,
    symbols: BTreeMap<ChartId, String>,
    /// The window's `theme`, which may set nothing.
    theme: SavedTheme,
    /// The `theme` of each chart that has one that sets something.
    chart_themes: BTreeMap<ChartId, SavedTheme>,
    /// Viewports of this window's layout that didn't fit, in reading order.
    bad_viewports: Vec<BadViewport>,
    /// The paths of the frame members that didn't fit, in reading order. Kept here, as
    /// `bad_viewports` are, because the warning names the window, which the read only has
    /// once it is done with it.
    bad_frame: Vec<String>,
}

impl ReadWindow {
    /// `saved`, with no symbols, `theme` members or bad viewports yet.
    const fn new(saved: SavedWindow) -> Self {
        Self {
            saved,
            symbols: BTreeMap::new(),
            theme: SavedTheme::new(),
            chart_themes: BTreeMap::new(),
            bad_viewports: Vec::new(),
            bad_frame: Vec::new(),
        }
    }

    /// The window, with its chart ids the graph's, after its `theme` members join `graph`'s
    /// settings layers (ADR 0066, #458). A member that sets nothing adds no layer, and neither
    /// does one whose key the graph has a layer under: the layer wins. The saved history then
    /// removes each layer it adds where it removes the layer's window or chart
    /// ([`remove_layer_first`]).
    fn into_graph(self, graph: &mut SavedGraph, path: &str) -> Result<SavedWindow, ReadError> {
        let window = ThemeScope::Window(WindowId(self.saved.key));
        let charts = self
            .chart_themes
            .iter()
            .map(|(&chart, theme)| (ThemeScope::Chart(chart), theme));
        for (scope, theme) in core::iter::once((window, &self.theme)).chain(charts) {
            let key = scope.key();
            if theme.is_empty() || graph.layers.contains_key(&key) {
                continue;
            }
            let layer = theme
                .layer(scope)
                .ok()
                .filter(|layer| layer.values.len() <= MAX_THEME_LAYER_BYTES)
                .ok_or_else(|| ReadError::Field {
                    path: path.into(),
                    expected: "themes that take at most 64 KiB as a settings layer",
                })?;
            graph.layers.insert(key.clone(), layer);
            remove_layer_first(&mut graph.history.undo, scope, &key);
            remove_layer_first(&mut graph.history.redo, scope, &key);
        }
        Ok(self.saved)
    }
}

/// Makes `steps`, the saved history's steps to undo or to redo, remove the layer under `key`,
/// which a read just added for `scope`, before the edit that removes the window or the chart,
/// as a live graph records a close. Without that edit, the graph refuses to remove a window or a
/// chart that still has a layer, and the undo or redo fails.
///
/// It walks the steps as an undo or a redo runs them, the latest first, and puts the edit only
/// where the layer is there: before the first removal of `scope`. A history from before #458
/// that puts the window or the chart back after that doesn't put its theme layer back with it,
/// so a later removal needs no edit. Edits of the layer itself, which only a history written
/// after #458 holds, count too. A step this doesn't fit fails the check a load makes, which
/// cuts it with the steps past it and says so ([`HistoryDropped`](achart_core::HistoryDropped)).
fn remove_layer_first(steps: &mut [SavedStep], scope: ThemeScope, key: &[u8]) {
    let mut there = true;
    for step in steps.iter_mut().rev() {
        for edit in core::mem::take(&mut step.edits) {
            if let SavedEdit::SetLayer { key: edited, .. } = &edit
                && edited.as_slice() == key
            {
                there = true;
            } else if let SavedEdit::RemoveLayer { key: edited } = &edit
                && edited.as_slice() == key
            {
                there = false;
            } else if there && removes(&edit, scope) {
                step.edits
                    .push(SavedEdit::RemoveLayer { key: key.to_vec() });
                there = false;
            }
            step.edits.push(edit);
        }
    }
}

/// Whether `edit` removes the window or the chart `scope`.
fn removes(edit: &SavedEdit, scope: ThemeScope) -> bool {
    match scope {
        ThemeScope::Window(window) => *edit == SavedEdit::RemoveWindow { id: window },
        ThemeScope::Chart(chart) => *edit == SavedEdit::RemoveChart { id: chart },
    }
}

/// Makes `windows`, from a file before version 7, windows of `graph` (ADR 0066). Each key
/// names the graph's window, which is added if the graph doesn't have it.
///
/// A layout whose window the graph has with as many charts as the layout, which only a version
/// 6 file can hold, takes those charts: the graph's in order of id are the layout's in reading
/// order, and keep their symbols and timeframes. Any other layout's charts get new ids, counting
/// up from [`SavedGraph::next_chart_id`] in the order of the keys and then of the layout's
/// charts, and the graph gets a chart of each new id in the window, with the layout chart's
/// symbol and no timeframe. The charts' `theme` members follow their charts' ids, and then
/// each `theme` member joins the graph's settings layers ([`ReadWindow::into_graph`]).
fn adopt(
    graph: &mut SavedGraph,
    mut windows: Vec<ReadWindow>,
    path: &str,
    warnings: &mut Vec<ReadWarning>,
) -> Result<Vec<SavedWindow>, ReadError> {
    windows.sort_by_key(|read| read.saved.key);
    let mut in_window: BTreeMap<WindowId, Vec<ChartId>> = BTreeMap::new();
    for (&id, chart) in &graph.charts {
        in_window.entry(chart.window).or_default().push(id);
    }
    let mut next = graph.next_chart_id().0;
    let mut adopted = Vec::new();
    for mut read in windows {
        let window = WindowId(read.saved.key);
        graph.windows.insert(window);
        let Some(layout) = read.saved.layout.take() else {
            adopted.push(read.into_graph(graph, path)?);
            continue;
        };
        let old: Vec<ChartId> = layout.charts().iter().map(|&(id, _)| id).collect();
        let graphs = in_window.remove(&window).unwrap_or_default();
        let new: Vec<ChartId> = if graphs.len() == old.len() {
            graphs
        } else {
            let count = u64::try_from(old.len()).unwrap_or(u64::MAX);
            let end = next.checked_add(count).filter(|&end| end <= ID_BOUND);
            let Some(end) = end else {
                return Err(ReadError::Field {
                    path: path.into(),
                    expected: "layouts whose charts fit below 2^53 with the graph's",
                });
            };
            let fresh: Vec<ChartId> = (next..end).map(ChartId).collect();
            next = end;
            for (old, &new) in old.iter().zip(&fresh) {
                let state = ChartState {
                    symbol: read.symbols.get(old).cloned().unwrap_or_default(),
                    timeframe: String::new(),
                    window,
                };
                graph.charts.insert(new, state);
            }
            fresh
        };
        let ids: BTreeMap<ChartId, ChartId> = old.into_iter().zip(new).collect();
        let mut root = layout.root().clone();
        renumber(&mut root, &ids);
        read.chart_themes = core::mem::take(&mut read.chart_themes)
            .into_iter()
            .filter_map(|(old, theme)| Some((*ids.get(&old)?, theme)))
            .collect();
        adopt_warnings(
            core::mem::take(&mut read.bad_viewports),
            window,
            &ids,
            warnings,
        );
        read.saved.layout = Some(ChartLayout::new(root).map_err(ReadError::Layout)?);
        adopted.push(read.into_graph(graph, path)?);
    }
    Ok(adopted)
}

/// Turns `bad_viewports` into warnings for `window`, replacing each pre-version-7 chart id with
/// its new id in `ids`.
fn adopt_warnings(
    bad_viewports: Vec<BadViewport>,
    window: WindowId,
    ids: &BTreeMap<ChartId, ChartId>,
    warnings: &mut Vec<ReadWarning>,
) {
    for bad in bad_viewports {
        let chart = ids.get(&bad.chart).copied().unwrap_or(bad.chart);
        warnings.push(bad.into_warning(window, chart));
    }
}

/// Gives each chart under `node` its new id in `ids`, by its old one.
fn renumber(node: &mut LayoutNode, ids: &BTreeMap<ChartId, ChartId>) {
    match node {
        LayoutNode::Chart { id, .. } => {
            if let Some(&new) = ids.get(id) {
                *id = new;
            }
        }
        LayoutNode::Split(split) => {
            for child in &mut split.children {
                renumber(&mut child.node, ids);
            }
        }
    }
}

/// The graph of version 6 and later, read in `format`.
fn graph_6_on(root: &Object<'_>, format: Format) -> Result<SavedGraph, ReadError> {
    let owned_nodes = root.items("nodes", owned_node)?;
    let owners = owned_nodes
        .iter()
        .filter_map(|(node, owner)| Some((node.id, (*owner)?)))
        .collect();
    Ok(SavedGraph {
        seed: root.field("seed", "an unsigned integer", as_u64)?,
        nodes: owned_nodes.into_iter().map(|(node, _)| node).collect(),
        connections: root.items("connections", connection_2)?,
        drawings: root.items("drawings", |json, path| drawing(json, path, format))?,
        windows: unique(
            root.items("windows", |json, path| {
                id_below_bound(json, path).map(|id| (WindowId(id), ()))
            })?,
            root.path("windows"),
        )?
        .into_keys()
        .collect(),
        charts: unique(
            root.items("charts", |json, path| {
                chart_state(&Object::new(json, path)?)
            })?,
            root.path("charts"),
        )?,
        owners,
        layers: unique(
            root.items("layers", |json, path| layer(&Object::new(json, path)?))?,
            root.path("layers"),
        )?,
        series: root.items("series", |json, path| {
            saved_series(&Object::new(json, path)?, format)
        })?,
        history: saved_history(root, format)?,
    })
}

/// Which format version a part of the file is read in, where versions differ inside a part.
#[derive(Clone, Copy)]
enum Format {
    /// Versions 1 to 5: descriptions have no settings version, a window lists its panels, and
    /// the history has no edits of windows, charts, owners, layers or series and no app edits.
    BeforeSix,
    /// Version 6.
    Six,
    /// Version 7, whose drawings may have a placement (#421).
    Seven,
    /// Version 8 records the settings version of each series.
    Eight,
}

/// Whose ids a file's layouts have.
#[derive(Clone, Copy)]
enum Layouts {
    /// Their own, with a symbol on each chart, as before version 7.
    Own,
    /// The graph's, from version 7.
    Graph,
}

/// `pairs` as a map, refusing a key that comes twice, since keeping either would drop the
/// other.
fn unique<K: Ord, V>(pairs: Vec<(K, V)>, path: String) -> Result<BTreeMap<K, V>, ReadError> {
    let count = pairs.len();
    let map: BTreeMap<K, V> = pairs.into_iter().collect();
    if map.len() == count {
        Ok(map)
    } else {
        Err(ReadError::Field {
            path,
            expected: "an array with each id or key once",
        })
    }
}

/// The bound the graph keeps window, chart and series ids below: 2^53 for each, the integers
/// every JSON reader keeps exactly.
const ID_BOUND: u64 = achart_core::MAX_CHART_ID;

// One bound serves the three kinds of id only while they are equal.
const _: () = assert!(
    ID_BOUND == achart_core::MAX_WINDOW_ID && ID_BOUND == achart_core::MAX_SERIES_ID,
    "window, chart and series ids share one bound"
);

/// What an id of a window, a chart or a series must be.
const ID_BELOW_BOUND: &str = "an unsigned integer below 2^53";

/// An id of a window, a chart or a series, below [`ID_BOUND`].
fn id_below_bound(json: &Json, path: String) -> Result<u64, ReadError> {
    as_u64(json)
        .filter(|&id| id < ID_BOUND)
        .ok_or(ReadError::Field {
            path,
            expected: ID_BELOW_BOUND,
        })
}

/// The member `name` of `object` as an id below [`ID_BOUND`].
fn bounded(object: &Object<'_>, name: &str) -> Result<u64, ReadError> {
    let path = object.path(name);
    match object.get(name) {
        Some(json) => id_below_bound(json, path),
        None => Err(ReadError::Field {
            path,
            expected: ID_BELOW_BOUND,
        }),
    }
}

/// A node of version 6 with its owner, if it has one.
fn owned_node(json: &Json, path: String) -> Result<(SavedNode, Option<Owner>), ReadError> {
    let node_object = Object::new(json, path.clone())?;
    let owner = match node_object.get("owner") {
        None => None,
        Some(json) => Some(owner(json, node_object.path("owner"))?),
    };
    Ok((node(json, path, Format::Six)?, owner))
}

/// What an owner must be.
const OWNER: &str = r#"{"chart": an id}, {"window": an id} or {"node": an id}"#;

/// An owner: an object with one member, `chart`, `window` or `node`, holding the id. A `node`
/// owner is accepted in a file of any version, since no engine before version 10 wrote one.
fn owner(json: &Json, path: String) -> Result<Owner, ReadError> {
    let found = match one_member(json, &["chart", "window", "node"]) {
        Some(("chart", id)) => Some(Owner::Chart(ChartId(id))),
        Some(("window", id)) => Some(Owner::Window(WindowId(id))),
        Some(("node", id)) => usize::try_from(id)
            .ok()
            .map(|id| Owner::Node(NodeId::from_index(id))),
        _ => None,
    };
    found.ok_or(ReadError::Field {
        path,
        expected: OWNER,
    })
}

/// What a layer's scope must be.
const SCOPE: &str =
    r#""workspace", or {"chart": an id}, {"window": an id}, {"node": an id} or {"series": an id}"#;

/// A layer's scope: `"workspace"`, or an object with one member, `chart`, `window`, `node` or
/// `series`, holding the id.
fn scope(json: &Json) -> Option<LayerScope> {
    if as_str(json) == Some("workspace") {
        return Some(LayerScope::Workspace);
    }
    match one_member(json, &["chart", "window", "node", "series"])? {
        ("chart", id) => Some(LayerScope::Chart(ChartId(id))),
        ("window", id) => Some(LayerScope::Window(WindowId(id))),
        ("series", id) => Some(LayerScope::Series(SeriesId(id))),
        ("node", id) => Some(LayerScope::Node(NodeId::from_index(
            usize::try_from(id).ok()?,
        ))),
        _ => None,
    }
}

/// The one member of the object `json`, if it has one and `names` lists its name, with its
/// value as an id below [`ID_BOUND`].
fn one_member(json: &Json, names: &[&'static str]) -> Option<(&'static str, u64)> {
    let Json::Object(members) = json else {
        return None;
    };
    let [(name, id)] = members.as_slice() else {
        return None;
    };
    let name = names.iter().copied().find(|known| known == name)?;
    let id = as_u64(id).filter(|&id| id < ID_BOUND)?;
    Some((name, id))
}

/// A chart of the graph: `chart`, its id, with its `window`, `symbol` and `timeframe`.
fn chart_state(chart: &Object<'_>) -> Result<(ChartId, ChartState), ReadError> {
    Ok((
        ChartId(bounded(chart, "chart")?),
        ChartState {
            window: WindowId(bounded(chart, "window")?),
            symbol: chart.field("symbol", "a string", as_string)?,
            timeframe: chart.field("timeframe", "a string", as_string)?,
        },
    ))
}

/// A series with its id: `id`, `kind`, its settings as a node has them, `inputs`, the outputs
/// it reads, `placements` and an optional `owner`.
fn saved_series(series: &Object<'_>, format: Format) -> Result<SavedSeries, ReadError> {
    let owner = match series.get("owner") {
        None => None,
        Some(json) => Some(owner(json, series.path("owner"))?),
    };
    Ok(SavedSeries {
        id: SeriesId(bounded(series, "id")?),
        series: Series {
            kind: series.field("kind", "a string", as_string)?,
            settings_version: match (format, series.get("settings_version")) {
                (Format::BeforeSix | Format::Six | Format::Seven, _)
                | (Format::Eight, Some(Json::Null)) => None,
                (Format::Eight, value) => {
                    Some(value.and_then(as_u32).ok_or_else(|| ReadError::Field {
                        path: series.path("settings_version"),
                        expected: "an unsigned 32-bit integer or null",
                    })?)
                }
            },
            settings: settings_member(series, "settings")?,
            inputs: series.items("inputs", |json, path| {
                let (node, port) = port(json).ok_or(ReadError::Field {
                    path,
                    expected: "a port",
                })?;
                Ok(NodeId::from_index(node).output(port))
            })?,
            owner,
            placements: series.items("placements", placement)?,
        },
    })
}

fn placement(json: &Json, path: String) -> Result<Placement, ReadError> {
    let placement = Object::new(json, path)?;
    Ok(Placement {
        chart: ChartId(bounded(&placement, "chart")?),
        pane: PaneId(placement.field("pane", "an unsigned integer", as_u64)?),
        axis: AxisId(placement.field("axis", "an unsigned integer", as_u64)?),
    })
}

/// A settings layer with its key: `key`, or `key_hex` for a key that isn't UTF-8, `scope`,
/// `settings_version` and its values as a node has its settings.
fn layer(layer: &Object<'_>) -> Result<(Vec<u8>, SettingsLayer), ReadError> {
    Ok((
        layer_key(layer)?,
        SettingsLayer {
            scope: layer.field("scope", SCOPE, scope)?,
            version: layer.field("settings_version", "an unsigned 32-bit integer", as_u32)?,
            values: settings_member(layer, "values")?,
        },
    ))
}

/// A layer's key: `key_hex` if it is there, and otherwise `key`, a string.
fn layer_key(layer: &Object<'_>) -> Result<Vec<u8>, ReadError> {
    match layer.get("key_hex") {
        Some(_) => layer.field("key_hex", "a string of hex digits", as_hex),
        None => layer.field("key", "a string", |json| {
            as_str(json).map(|key| key.as_bytes().to_vec())
        }),
    }
}

/// MessagePack settings: `<name>_msgpack` in hex if it is there, and otherwise `name`, an
/// object of settings.
fn settings_member(object: &Object<'_>, name: &str) -> Result<Vec<u8>, ReadError> {
    let raw = format!("{name}_msgpack");
    match object.get(&raw) {
        Some(_) => object.field(&raw, "a string of hex digits", as_hex),
        None => object.field(name, "an object of settings", settings_bytes),
    }
}

/// The `shells` member, or none if it is missing.
fn optional_shells(root: &Object<'_>) -> Result<BTreeMap<String, Vec<u8>>, ReadError> {
    match root.get("shells") {
        None => Ok(BTreeMap::new()),
        Some(json) => shells(json, root.path("shells")),
    }
}

/// Version 5 is version 4 with a list of windows, each with its key, layout and panels, in
/// place of one layout, a chart's viewport that may be `null`, and the shells' states
/// (ADR 0066). A missing `panels` or `shells` is empty. The windows may come in any order.
/// A window or a chart may have a `theme` (ADR 0060).
///
/// Its panels become owners, as version 6 keeps them (ADR 0066), and each panel's node is
/// owned by the graph's window with the window's key. A panel whose node isn't saved is
/// dropped, since nothing could own it, and so is a window left with neither a chart nor a
/// panel. No engine or app ever wrote a version 5 file with a panel, so nothing is lost
/// silently in practice. Then [`adopt`] makes the windows the graph's, as for version 6.
fn version_5(root: &Object<'_>) -> Result<ReadWorkspace, ReadError> {
    let mut windows = root.items("windows", |json, path| {
        saved_window(json, path, Format::BeforeSix, Layouts::Own)
    })?;
    check_windows(&saved_of(&windows)).map_err(ReadError::Windows)?;
    let mut graph = graph(root, connection_2, saved_history(root, Format::BeforeSix)?)?;
    for read in &mut windows {
        let id = WindowId(read.saved.key);
        let panels = core::mem::take(&mut read.saved.panels);
        for panel in panels {
            if graph.nodes.iter().any(|node| node.id == panel) {
                graph.owners.insert(panel, Owner::Window(id));
                read.saved.panels.push(panel);
            }
        }
    }
    windows.retain(|read| read.saved.layout.is_some() || !read.saved.panels.is_empty());
    let mut warnings = Vec::new();
    let mut windows = adopt(&mut graph, windows, &root.path("windows"), &mut warnings)?;
    place_drawings(&mut graph, &mut windows, &root.path("drawings"))?;
    let mut workspace = Workspace {
        graph,
        windows,
        shells: optional_shells(root)?,
        stores: StoresFolder::Plugins,
    };
    workspace.take_panels_from_owners();
    Ok(ReadWorkspace {
        workspace,
        warnings,
    })
}

/// The `shells` member: an object of each shell's state in hex, by the shell's id. The parser
/// refuses an object that names a member twice, so no state is dropped.
fn shells(json: &Json, path: String) -> Result<BTreeMap<String, Vec<u8>>, ReadError> {
    let object = Object::new(json, path)?;
    object
        .members
        .iter()
        .map(|(id, _)| {
            Ok((
                id.clone(),
                object.field(id, "a string of hex digits", as_hex)?,
            ))
        })
        .collect()
}

/// A window of `windows` in version 5 or of `layouts` from version 6 on, which have no
/// `panels`, with its charts' symbols if its layouts are [`Layouts::Own`].
fn saved_window(
    json: &Json,
    path: String,
    format: Format,
    layouts: Layouts,
) -> Result<ReadWindow, ReadError> {
    let window = Object::new(json, path)?;
    let key = window.field("window", "an unsigned integer", as_u64)?;
    let mut bad_viewports = Vec::new();
    let layout = match window.get("layout") {
        None => {
            return Err(ReadError::Field {
                path: window.path("layout"),
                expected: "a chart, a split or null",
            });
        }
        Some(Json::Null) => None,
        Some(json) => {
            let node = layout_node(
                json,
                window.path("layout"),
                Viewports::RangeOrNull,
                &mut bad_viewports,
            )?;
            Some(ChartLayout::new(node).map_err(ReadError::Layout)?)
        }
    };
    let panels = match (format, window.get("panels")) {
        (Format::BeforeSix, Some(_)) => window.items("panels", panel)?,
        (Format::BeforeSix | Format::Six | Format::Seven | Format::Eight, None)
        | (Format::Six | Format::Seven | Format::Eight, Some(_)) => Vec::new(),
    };
    let mut bad_frame = Vec::new();
    let mut saved = SavedWindow::new(key, layout, panels);
    if matches!(format, Format::Seven | Format::Eight) {
        saved.frame = window_frame(&window, &mut bad_frame);
    }
    let mut read = ReadWindow::new(saved);
    read.bad_viewports = bad_viewports;
    read.bad_frame = bad_frame;
    if let Some(json) = window.get("theme") {
        read.theme = saved_theme(json, window.path("theme"))?;
    }
    if let Some(json @ Json::Object(_)) = window.get("layout") {
        chart_members(json, window.path("layout"), layouts, &mut read)?;
    }
    Ok(read)
}

/// The frame members of `window` (#334), from version 7 on. A member that doesn't fit
/// reads as unknown, or `false`, and its path goes in `bad`: a window opening where the system
/// puts it is no reason to refuse the workspace.
fn window_frame(window: &Object<'_>, bad: &mut Vec<String>) -> WindowFrame {
    WindowFrame {
        size: lenient(window, "size", frame_size, bad),
        position: lenient(window, "position", frame_position, bad),
        maximized: lenient(window, "maximized", as_bool, bad).unwrap_or(false),
        full_screen: lenient(window, "full_screen", as_bool, bad).unwrap_or(false),
    }
}

/// The member `name` of `object` converted by `convert`. `None` if it is missing, `null` or
/// doesn't convert; in the last case its path also goes in `bad`.
fn lenient<T>(
    object: &Object<'_>,
    name: &str,
    convert: impl FnOnce(&Json) -> Option<T>,
    bad: &mut Vec<String>,
) -> Option<T> {
    let json = object
        .get(name)
        .filter(|json| !matches!(json, Json::Null))?;
    let read = convert(json);
    if read.is_none() {
        bad.push(object.path(name));
    }
    read
}

/// `{"width": w, "height": h}`, each from 1 to 2^32 - 1.
fn frame_size(json: &Json) -> Option<FrameSize> {
    let sides = Object::new(json, String::new()).ok()?;
    let side = |name| sides.get(name).and_then(as_u32).filter(|&side| side > 0);
    Some(FrameSize {
        width: side("width")?,
        height: side("height")?,
    })
}

/// `{"x": x, "y": y}`, each an `i32`.
fn frame_position(json: &Json) -> Option<FramePosition> {
    let position = Object::new(json, String::new()).ok()?;
    let coordinate = |name| position.get(name).and_then(as_i32);
    Some(FramePosition {
        x: coordinate("x")?,
        y: coordinate("y")?,
    })
}

/// Reads the `theme` of each chart in the layout node `json`, which [`layout_node`] has read,
/// into `read`'s chart themes, leaving out those that set nothing, and its `symbol` if the
/// layouts are [`Layouts::Own`].
fn chart_members(
    json: &Json,
    path: String,
    layouts: Layouts,
    read: &mut ReadWindow,
) -> Result<(), ReadError> {
    let node = Object::new(json, path)?;
    if node.get("chart").is_some() {
        let id = ChartId(node.field("chart", "an unsigned integer", as_u64)?);
        if let Some(json) = node.get("theme") {
            let layer = saved_theme(json, node.path("theme"))?;
            if !layer.is_empty() {
                read.chart_themes.insert(id, layer);
            }
        }
        let symbol = match layouts {
            Layouts::Own => node.optional("symbol", "a string or null", as_string)?,
            Layouts::Graph => None,
        };
        if let Some(symbol) = symbol {
            read.symbols.insert(id, symbol);
        }
        return Ok(());
    }
    let children = match node.get("children") {
        Some(Json::Array(children)) => children.as_slice(),
        // `layout_node` read this split, so its children are an array.
        None
        | Some(Json::Null | Json::Bool(_) | Json::Number(_) | Json::Str(_) | Json::Object(_)) => {
            &[]
        }
    };
    for (i, child) in children.iter().enumerate() {
        let child = Object::new(child, format!("{}[{i}]", node.path("children")))?;
        if let Some(json) = child.get("node") {
            chart_members(json, child.path("node"), layouts, read)?;
        }
    }
    Ok(())
}

/// A window's or a chart's `theme`: `values`, `light` and `dark` objects of strings, each
/// optional.
fn saved_theme(json: &Json, path: String) -> Result<SavedTheme, ReadError> {
    let theme = Object::new(json, path)?;
    let strings = |name: &str| match theme.get(name) {
        None => Ok(BTreeMap::new()),
        Some(json) => {
            let object = Object::new(json, theme.path(name))?;
            object
                .members
                .iter()
                .map(|(token, _)| Ok((token.clone(), object.field(token, "a string", as_string)?)))
                .collect()
        }
    };
    Ok(SavedTheme {
        values: strings("values")?,
        light: strings("light")?,
        dark: strings("dark")?,
    })
}

/// A panel's node id.
fn panel(json: &Json, path: String) -> Result<NodeId, ReadError> {
    as_usize(json)
        .map(NodeId::from_index)
        .ok_or(ReadError::Field {
            path,
            expected: "an unsigned integer",
        })
}

/// Version 4 is version 3 with a layout of charts in place of one chart's viewport and panes
/// (ADR 0051). It opens as one window with key 0.
fn version_4(root: &Object<'_>) -> Result<ReadWorkspace, ReadError> {
    let mut graph = graph(root, connection_2, saved_history(root, Format::BeforeSix)?)?;
    let window = match root.get("layout") {
        None | Some(Json::Null) => None,
        Some(json) => {
            let mut bad_viewports = Vec::new();
            let node = layout_node(
                json,
                root.path("layout"),
                Viewports::Range,
                &mut bad_viewports,
            )?;
            let layout = ChartLayout::new(node).map_err(ReadError::Layout)?;
            let mut read = first_window(layout);
            read.bad_viewports = bad_viewports;
            chart_members(json, root.path("layout"), Layouts::Own, &mut read)?;
            Some(read)
        }
    };
    let mut warnings = Vec::new();
    let mut windows = adopt(
        &mut graph,
        window.into_iter().collect(),
        &root.path("layout"),
        &mut warnings,
    )?;
    place_drawings(&mut graph, &mut windows, &root.path("drawings"))?;
    Ok(ReadWorkspace {
        workspace: Workspace {
            windows,
            graph,
            shells: BTreeMap::new(),
            stores: StoresFolder::Plugins,
        },
        warnings,
    })
}

/// A window with key 0 holding `layout`, as a file from before version 5 opens.
fn first_window(layout: ChartLayout) -> ReadWindow {
    ReadWindow::new(SavedWindow::new(0, Some(layout), Vec::new()))
}

/// A workspace of version 1, 2 or 3, which has one chart's `viewport` and `panes`. They differ
/// in how they read a connection and in the history: version 2 adds the kind of each
/// connection's edge (ADR 0042), since a version 1 reader would ignore that member and load a
/// feedback edge as a forward one, and version 3 adds the history (ADR 0045).
fn old_chart(
    root: &Object<'_>,
    connection: fn(&Json, String) -> Result<Connection, ReadError>,
    history: SavedHistory,
) -> Result<ReadWorkspace, ReadError> {
    let mut graph = graph(root, connection, history)?;
    let mut bad_viewports = Vec::new();
    let range = match root.get("viewport") {
        None | Some(Json::Null) => None,
        Some(json) => Some(read_range(
            json,
            root.path("viewport"),
            ChartId(0),
            &mut bad_viewports,
        )?),
    };
    let panes = match root.get("panes") {
        None | Some(Json::Null) => None,
        Some(_) => Some(PaneLayout::new(root.items("panes", pane)?).map_err(ReadError::Panes)?),
    };
    let window = range.map(|range| {
        let mut read = first_window(ChartLayout::single(
            ChartId(0),
            Chart {
                range,
                panes: panes.unwrap_or_default(),
                link: None,
            },
        ));
        read.bad_viewports = bad_viewports;
        read
    });
    let mut warnings = Vec::new();
    let mut windows = adopt(
        &mut graph,
        window.into_iter().collect(),
        &root.path("viewport"),
        &mut warnings,
    )?;
    place_drawings(&mut graph, &mut windows, &root.path("drawings"))?;
    Ok(ReadWorkspace {
        workspace: Workspace {
            windows,
            graph,
            shells: BTreeMap::new(),
            stores: StoresFolder::Plugins,
        },
        warnings,
    })
}

/// The members of a workspace's graph, with `history`.
fn graph(
    root: &Object<'_>,
    connection: fn(&Json, String) -> Result<Connection, ReadError>,
    history: SavedHistory,
) -> Result<SavedGraph, ReadError> {
    Ok(SavedGraph {
        seed: root.field("seed", "an unsigned integer", as_u64)?,
        nodes: root.items("nodes", |json, path| node(json, path, Format::BeforeSix))?,
        connections: root.items("connections", connection)?,
        drawings: root.items("drawings", |json, path| {
            drawing(json, path, Format::BeforeSix)
        })?,
        windows: BTreeSet::new(),
        charts: BTreeMap::new(),
        owners: BTreeMap::new(),
        layers: BTreeMap::new(),
        series: Vec::new(),
        history,
    })
}

/// The `history` member, which versions 3 and later must have.
fn saved_history(root: &Object<'_>, format: Format) -> Result<SavedHistory, ReadError> {
    let path = root.path("history");
    let Some(json) = root.get("history") else {
        return Err(ReadError::Field {
            path,
            expected: "an object",
        });
    };
    history(json, path, format)
}

/// A node: `id`, `kind`, its settings, and in version 6 `settings_version`. Versions before
/// it saved no settings version, and their engines resolved every description at version 1.
fn node(json: &Json, path: String, format: Format) -> Result<SavedNode, ReadError> {
    let node = Object::new(json, path)?;
    let id = node.field("id", "an unsigned integer", as_usize)?;
    let kind = node.field("kind", "a string", as_string)?;
    let settings_version = match format {
        Format::BeforeSix => 1,
        Format::Six | Format::Seven | Format::Eight => {
            node.field("settings_version", "an unsigned 32-bit integer", as_u32)?
        }
    };
    Ok(SavedNode {
        id: NodeId::from_index(id),
        description: NodeDescription {
            kind,
            settings: settings_member(&node, "settings")?,
            settings_version,
        },
    })
}

/// A JSON object of settings as the MessagePack `Settings` encode it to.
fn settings_bytes(json: &Json) -> Option<Vec<u8>> {
    let Json::Object(members) = json else {
        return None;
    };
    let mut settings = Settings::new();
    for (name, value) in members {
        settings = settings.with(name.as_str(), setting(value)?);
    }
    settings.encode().ok()
}

/// A setting's value. A number with a decimal point or an exponent is an `f64`, and one
/// without is an integer. A non-finite `f64` is tagged, since a bare string is a `Str`.
fn setting(json: &Json) -> Option<Setting> {
    match json {
        Json::Bool(value) => Some(Setting::Bool(*value)),
        Json::Number(text) if text.contains(['.', 'e', 'E']) => finite(text).map(Setting::F64),
        Json::Number(text) => text.parse().ok().map(Setting::Int),
        Json::Str(text) => Some(Setting::Str(text.clone())),
        Json::Object(members) => match members.as_slice() {
            [(tag, Json::Str(text))] if tag == "f64" => parse_non_finite(text).map(Setting::F64),
            _ => None,
        },
        Json::Null | Json::Array(_) => None,
    }
}

/// A connection of version 1, which are all forward edges.
fn connection_1(json: &Json, path: String) -> Result<Connection, ReadError> {
    connection(&Object::new(json, path)?, Edge::Forward)
}

/// A connection of version 2: version 1's, with an `edge` of `"feedback"` for a feedback edge.
/// A missing `edge` is a forward one.
fn connection_2(json: &Json, path: String) -> Result<Connection, ReadError> {
    let object = Object::new(json, path)?;
    let edge = match object.get("edge") {
        None => Edge::Forward,
        Some(_) => object.field("edge", r#""forward" or "feedback""#, edge)?,
    };
    connection(&object, edge)
}

/// The ports of `connection`, joined by an edge of kind `edge`.
fn connection(connection: &Object<'_>, edge: Edge) -> Result<Connection, ReadError> {
    let (from_node, from_port) = connection.field("from", "a port", port)?;
    let (to_node, to_port) = connection.field("to", "a port", port)?;
    Ok(Connection {
        from: OutputPort {
            node: NodeId::from_index(from_node),
            port: from_port,
        },
        to: InputPort {
            node: NodeId::from_index(to_node),
            port: to_port,
        },
        edge,
    })
}

fn edge(json: &Json) -> Option<Edge> {
    match as_str(json)? {
        "forward" => Some(Edge::Forward),
        "feedback" => Some(Edge::Feedback),
        _ => None,
    }
}

/// A port's node and number.
fn port(json: &Json) -> Option<(usize, usize)> {
    let Json::Object(members) = json else {
        return None;
    };
    let member = |name: &str| {
        members
            .iter()
            .find(|(member, _)| member == name)
            .and_then(|(_, value)| as_usize(value))
    };
    Some((member("node")?, member("port")?))
}

pub(crate) const Y_RANGE: &str =
    "\"auto\" or {\"fixed\": {\"start\": a number, \"end\": a number}}";

/// What a [`Latest`]'s bar width must be.
const BAR_WIDTH: &str = "a number above zero";
/// What a [`Latest`]'s room must be.
const ROOM: &str = "a number, at least zero";

/// Reads a chart's `viewport` object `json` at `path`: the newest rows if it has a `bar_width`,
/// and otherwise a range of times.
///
/// Refuses a non-object as [`ReadError::Field`]. If the object's fields don't fit, returns
/// [`ChartRange::All`] and notes the problem in `bad_viewports` so the chart opens showing every
/// row (#369).
fn read_range(
    json: &Json,
    path: String,
    chart: ChartId,
    bad_viewports: &mut Vec<BadViewport>,
) -> Result<ChartRange, ReadError> {
    let fields = Object::new(json, path)?;
    let range = if fields.get("bar_width").is_some() {
        latest_fields(&fields).map(ChartRange::Latest)
    } else {
        viewport_fields(&fields).map(ChartRange::Fixed)
    };
    Ok(range.unwrap_or_else(|(path, reason)| {
        bad_viewports.push(BadViewport {
            chart,
            path,
            reason,
        });
        ChartRange::All
    }))
}

fn viewport_fields(fields: &Object<'_>) -> Result<Viewport, (String, ViewportProblem)> {
    let start = viewport_field(fields, "start", "an integer of nanoseconds", as_i64)?;
    let end = viewport_field(fields, "end", "an integer of nanoseconds", as_i64)?;
    let y = viewport_field(fields, "y", Y_RANGE, y_range)?;
    let Ok(mut viewport) = Viewport::new(Timestamp(start), Timestamp(end)) else {
        return Err((fields.path.clone(), ViewportProblem::EmptyRange));
    };
    viewport.y = y;
    Ok(viewport)
}

fn latest_fields(fields: &Object<'_>) -> Result<Latest, (String, ViewportProblem)> {
    let bar_width = viewport_field(fields, "bar_width", BAR_WIDTH, as_f64)?;
    let room = viewport_field(fields, "room", ROOM, as_f64)?;
    Latest::new(bar_width, room).map_err(|error| {
        let (name, expected) = match error {
            LatestError::InvalidBarWidth => ("bar_width", BAR_WIDTH),
            LatestError::InvalidRoom => ("room", ROOM),
        };
        (fields.path(name), ViewportProblem::Field { expected })
    })
}

fn viewport_field<T>(
    fields: &Object<'_>,
    name: &str,
    expected: &'static str,
    convert: impl FnOnce(&Json) -> Option<T>,
) -> Result<T, (String, ViewportProblem)> {
    fields
        .get(name)
        .and_then(convert)
        .ok_or_else(|| (fields.path(name), ViewportProblem::Field { expected }))
}

fn pane(json: &Json, path: String) -> Result<Pane, ReadError> {
    let pane = Object::new(json, path)?;
    Ok(Pane {
        id: PaneId(pane.field("id", "an unsigned integer", as_u64)?),
        height: pane.field("height", "a number", as_f64)?,
        axes: pane.items("axes", axis)?,
    })
}

fn axis(json: &Json, path: String) -> Result<YAxis, ReadError> {
    let axis = Object::new(json, path)?;
    Ok(YAxis {
        id: AxisId(axis.field("id", "an unsigned integer", as_u64)?),
        side: axis.field("side", "\"left\", \"right\" or \"hidden\"", side)?,
        y: axis.field("y", Y_RANGE, y_range)?,
        scale: axis
            .optional("scale", "\"linear\" or \"log\"", axis_scale)?
            .unwrap_or(AxisScale::Linear),
        margins: axis
            .optional("margins", MARGINS, axis_margins)?
            .unwrap_or_default(),
    })
}

pub(crate) const MARGINS: &str = "an object with the numbers \"top\" and \"bottom\"";

fn axis_margins(json: &Json) -> Option<AxisMargins> {
    let fields = Object::new(json, String::new()).ok()?;
    Some(AxisMargins {
        top: fields.get("top").and_then(as_f64)?,
        bottom: fields.get("bottom").and_then(as_f64)?,
    })
}

fn axis_scale(json: &Json) -> Option<AxisScale> {
    match as_str(json)? {
        "linear" => Some(AxisScale::Linear),
        "log" => Some(AxisScale::Log),
        _ => None,
    }
}

fn side(json: &Json) -> Option<AxisSide> {
    match as_str(json)? {
        "left" => Some(AxisSide::Left),
        "right" => Some(AxisSide::Right),
        "hidden" => Some(AxisSide::Hidden),
        _ => None,
    }
}

fn y_range(json: &Json) -> Option<YRange> {
    match json {
        Json::Str(text) if text == "auto" => Some(YRange::Auto),
        Json::Object(members) => match members.as_slice() {
            [(tag, Json::Object(span))] if tag == "fixed" => {
                let member = |name: &str| {
                    span.iter()
                        .find(|(member, _)| member == name)
                        .and_then(|(_, value)| as_f64(value))
                };
                Some(YRange::Fixed(Span::new(member("start")?, member("end")?)))
            }
            _ => None,
        },
        Json::Null | Json::Bool(_) | Json::Number(_) | Json::Str(_) | Json::Array(_) => None,
    }
}

/// A layout as [`layout_to_json`](crate::layout_to_json) writes it.
pub(crate) fn layout(json: &Json) -> Result<ChartLayout, ReadError> {
    let mut ignored = Vec::new();
    let node = layout_node(json, String::new(), Viewports::RangeOrNull, &mut ignored)?;
    ChartLayout::new(node).map_err(ReadError::Layout)
}

/// What a node of the layout must be.
const LAYOUT_NODE: &str = "a chart or a split";

/// What a chart's `viewport` may be in a format version.
#[derive(Clone, Copy)]
enum Viewports {
    /// A range, as version 4 always has.
    Range,
    /// A range, or `null` for a chart that shows every row, as version 5 has.
    RangeOrNull,
}

/// A node of the layout: an object with a `chart` member for a chart, or a `split` member for a
/// split. One with both is an error, since reading either would drop the other when it saves.
fn layout_node(
    json: &Json,
    path: String,
    viewports: Viewports,
    bad_viewports: &mut Vec<BadViewport>,
) -> Result<LayoutNode, ReadError> {
    let node = Object::new(json, path)?;
    match (node.get("chart"), node.get("split")) {
        (Some(_), None) => chart(&node, viewports, bad_viewports),
        (None, Some(_)) => split(&node, viewports, bad_viewports),
        (None, None) | (Some(_), Some(_)) => Err(ReadError::Field {
            path: node.path,
            expected: LAYOUT_NODE,
        }),
    }
}

fn chart(
    node: &Object<'_>,
    viewports: Viewports,
    bad_viewports: &mut Vec<BadViewport>,
) -> Result<LayoutNode, ReadError> {
    let id = ChartId(node.field("chart", "an unsigned integer", as_u64)?);
    let range = match (node.get("viewport"), viewports) {
        (Some(Json::Null), Viewports::RangeOrNull) => ChartRange::All,
        (Some(json), Viewports::Range | Viewports::RangeOrNull) => {
            read_range(json, node.path("viewport"), id, bad_viewports)?
        }
        (None, Viewports::Range) => {
            return Err(ReadError::Field {
                path: node.path("viewport"),
                expected: "an object",
            });
        }
        (None, Viewports::RangeOrNull) => {
            return Err(ReadError::Field {
                path: node.path("viewport"),
                expected: "an object or null",
            });
        }
    };
    let panes = PaneLayout::new(node.items("panes", pane)?).map_err(ReadError::Panes)?;
    let link = node.optional("link", "an unsigned integer or null", as_u64)?;
    let chart = Chart {
        range,
        panes,
        link: link.map(LinkGroup),
    };
    Ok(LayoutNode::Chart { id, chart })
}

fn split(
    node: &Object<'_>,
    viewports: Viewports,
    bad_viewports: &mut Vec<BadViewport>,
) -> Result<LayoutNode, ReadError> {
    Ok(LayoutNode::Split(Split {
        id: SplitId(node.field("split", "an unsigned integer", as_u64)?),
        direction: node.field(
            "direction",
            r#""left-to-right" or "top-to-bottom""#,
            direction,
        )?,
        children: node.items("children", |json, path| {
            split_child(json, path, viewports, bad_viewports)
        })?,
    }))
}

fn split_child(
    json: &Json,
    path: String,
    viewports: Viewports,
    bad_viewports: &mut Vec<BadViewport>,
) -> Result<SplitChild, ReadError> {
    let child = Object::new(json, path)?;
    let share = child.field("share", "a number", as_f64)?;
    let Some(node) = child.get("node") else {
        return Err(ReadError::Field {
            path: child.path("node"),
            expected: LAYOUT_NODE,
        });
    };
    Ok(SplitChild {
        share,
        node: layout_node(node, child.path("node"), viewports, bad_viewports)?,
    })
}

fn direction(json: &Json) -> Option<Direction> {
    match as_str(json)? {
        "left-to-right" => Some(Direction::LeftToRight),
        "top-to-bottom" => Some(Direction::TopToBottom),
        _ => None,
    }
}

fn history(json: &Json, path: String, format: Format) -> Result<SavedHistory, ReadError> {
    let history = Object::new(json, path)?;
    let undo_edits = history.items("undo", |json, path| step(json, path, format))?;
    let redo_edits = history.items("redo", |json, path| step(json, path, format))?;
    let undo_labels = optional_labels(&history, "undo_labels", undo_edits.len(), format)?;
    let redo_labels = optional_labels(&history, "redo_labels", redo_edits.len(), format)?;
    Ok(SavedHistory {
        undo: zip_steps(undo_edits, undo_labels),
        redo: zip_steps(redo_edits, redo_labels),
    })
}

/// Optional step labels parallel to `undo` or `redo`, read from version 7 on (#511).
fn optional_labels(
    history: &Object<'_>,
    name: &str,
    expected_len: usize,
    format: Format,
) -> Result<Vec<Option<String>>, ReadError> {
    let json = match (format, history.get(name)) {
        (Format::Seven | Format::Eight, Some(json)) => json,
        (Format::Seven | Format::Eight, None) | (Format::BeforeSix | Format::Six, _) => {
            return Ok(vec![None; expected_len]);
        }
    };
    let path = history.path(name);
    let Json::Array(items) = json else {
        return Err(ReadError::Field {
            path,
            expected: "an array of strings or null",
        });
    };
    if items.len() != expected_len {
        return Err(ReadError::Field {
            path,
            expected: "one label per step",
        });
    }
    items
        .iter()
        .enumerate()
        .map(|(i, item)| match item {
            Json::Null => Ok(None),
            Json::Str(text) => Ok(Some(text.clone())),
            Json::Bool(_) | Json::Number(_) | Json::Array(_) | Json::Object(_) => {
                Err(ReadError::Field {
                    path: format!("{path}[{i}]"),
                    expected: "a string or null",
                })
            }
        })
        .collect()
}

/// Pairs each step's edits with its optional label.
fn zip_steps(edits: Vec<Vec<SavedEdit>>, labels: Vec<Option<String>>) -> Vec<SavedStep> {
    edits
        .into_iter()
        .zip(labels)
        .map(|(edits, label)| SavedStep { edits, label })
        .collect()
}

/// A step of the undo history: an array of edits.
fn step(json: &Json, path: String, format: Format) -> Result<Vec<SavedEdit>, ReadError> {
    let Json::Array(edits) = json else {
        return Err(ReadError::Field {
            path,
            expected: "an array of edits",
        });
    };
    edits
        .iter()
        .enumerate()
        .map(|(i, edit)| saved_edit(edit, format!("{path}[{i}]"), format))
        .collect()
}

/// The kinds of edit a step of the undo history holds before version 6, as an error names
/// them.
const EDIT_KINDS: &str = "one of remove, restore, replace, restart, connect, disconnect, \
    add-drawing, set-drawing and remove-drawing";

/// The kinds of edit a step of the undo history holds in version 6, as an error names them.
pub(crate) const EDIT_KINDS_6: &str = "one of remove, restore, replace, restart, connect, \
    disconnect, add-drawing, set-drawing, remove-drawing, add-window, remove-window, add-chart, \
    set-chart, remove-chart, set-owner, set-layer, remove-layer, app, add-series, set-series, \
    remove-series and move-series";

/// An edit of the undo history: an object whose `edit` member names the kind of edit, with
/// that kind's members beside it.
fn saved_edit(json: &Json, path: String, format: Format) -> Result<SavedEdit, ReadError> {
    let edit = Object::new(json, path.clone())?;
    let kinds = match format {
        Format::BeforeSix => EDIT_KINDS,
        Format::Six | Format::Seven | Format::Eight => EDIT_KINDS_6,
    };
    let node_id = |name: &str| {
        edit.field(name, "an unsigned integer", as_usize)
            .map(NodeId::from_index)
    };
    let drawing_id = || {
        edit.field("id", "an unsigned integer", as_u64)
            .map(DrawingId)
    };
    let kind = edit.field("edit", kinds, as_string)?;
    match kind.as_str() {
        "remove" => Ok(SavedEdit::Remove {
            node: node_id("node")?,
        }),
        "restore" => Ok(SavedEdit::Restore {
            node: node(json, path, format)?,
        }),
        "replace" => Ok(SavedEdit::Replace {
            node: node(json, path, format)?,
        }),
        "restart" => Ok(SavedEdit::Restart {
            node: node_id("node")?,
            nodes: edit.items("nodes", |json, path| node(json, path, format))?,
        }),
        "connect" => Ok(SavedEdit::Connect(connection_2(json, path)?)),
        "disconnect" => {
            let (input_node, input_port) = edit.field("input", "a port", port)?;
            Ok(SavedEdit::Disconnect {
                input: NodeId::from_index(input_node).input(input_port),
            })
        }
        "add-drawing" => Ok(SavedEdit::AddDrawing {
            id: drawing_id()?,
            drawing: drawing(json, path, format)?,
        }),
        "set-drawing" => Ok(SavedEdit::SetDrawing {
            id: drawing_id()?,
            state: edit.field("state", "a string of hex digits", as_hex)?,
        }),
        "remove-drawing" => Ok(SavedEdit::RemoveDrawing { id: drawing_id()? }),
        other => {
            let graph_edit = match format {
                Format::Six | Format::Seven | Format::Eight => graph_edit(&edit, other, format),
                Format::BeforeSix => None,
            };
            graph_edit.unwrap_or_else(|| {
                Err(ReadError::Field {
                    path: edit.path("edit"),
                    expected: kinds,
                })
            })
        }
    }
}

/// An edit of version 6 of a window, a chart, an owner, a layer or a series, or an app edit,
/// or `None` if `kind` names none of them.
fn graph_edit(
    edit: &Object<'_>,
    kind: &str,
    format: Format,
) -> Option<Result<SavedEdit, ReadError>> {
    let window_id = || bounded(edit, "window").map(WindowId);
    let series_id = || bounded(edit, "id").map(SeriesId);
    let edit = match kind {
        "add-window" => window_id().map(|id| SavedEdit::AddWindow { id }),
        "remove-window" => window_id().map(|id| SavedEdit::RemoveWindow { id }),
        "add-chart" => chart_state(edit).map(|(id, chart)| SavedEdit::AddChart { id, chart }),
        "set-chart" => chart_state(edit).map(|(id, chart)| SavedEdit::SetChart { id, chart }),
        "remove-chart" => {
            bounded(edit, "chart").map(|id| SavedEdit::RemoveChart { id: ChartId(id) })
        }
        "set-owner" => set_owner(edit),
        "set-layer" => layer(edit).map(|(key, layer)| SavedEdit::SetLayer { key, layer }),
        "remove-layer" => layer_key(edit).map(|key| SavedEdit::RemoveLayer { key }),
        "app" => app_edit(edit),
        "add-series" => saved_series(edit, format).and_then(|SavedSeries { id, series }| {
            Ok(SavedEdit::AddSeries {
                id,
                at: edit.field("at", "an unsigned integer", as_usize)?,
                series,
            })
        }),
        "set-series" => saved_series(edit, format)
            .map(|SavedSeries { id, series }| SavedEdit::SetSeries { id, series }),
        "remove-series" => series_id().map(|id| SavedEdit::RemoveSeries { id }),
        "move-series" => series_id().and_then(|id| {
            Ok(SavedEdit::MoveSeries {
                id,
                to: edit.field("to", "an unsigned integer", as_usize)?,
            })
        }),
        _ => return None,
    };
    Some(edit)
}

/// A `set-owner` edit: `node`, and `owner`, an owner or `null` for none.
fn set_owner(edit: &Object<'_>) -> Result<SavedEdit, ReadError> {
    let node = edit.field("node", "an unsigned integer", as_usize)?;
    let owner = match edit.get("owner") {
        Some(Json::Null) => None,
        Some(json) => Some(owner(json, edit.path("owner"))?),
        None => {
            return Err(ReadError::Field {
                path: edit.path("owner"),
                expected: OWNER_OR_NULL,
            });
        }
    };
    Ok(SavedEdit::SetOwner {
        node: NodeId::from_index(node),
        owner,
    })
}

/// What a `set-owner` edit's `owner` must be.
const OWNER_OR_NULL: &str = r#"{"chart": an id}, {"window": an id}, {"node": an id} or null"#;

/// An app edit: `apply` and `take_back`, each in hex.
fn app_edit(edit: &Object<'_>) -> Result<SavedEdit, ReadError> {
    Ok(SavedEdit::App(AppEdit {
        apply: edit.field("apply", "a string of hex digits", as_hex)?,
        take_back: edit.field("take_back", "a string of hex digits", as_hex)?,
    }))
}

/// A drawing: `tool`, `state` in hex and, from version 7 on, an optional `placement`. One
/// without a placement gets [`UNPLACED`], which [`place_drawings`] replaces.
fn drawing(json: &Json, path: String, format: Format) -> Result<Drawing, ReadError> {
    let drawing = Object::new(json, path)?;
    let placement = match (format, drawing.get("placement")) {
        (Format::Seven | Format::Eight, Some(json)) => {
            drawing_placement(json, drawing.path("placement"))?
        }
        (Format::Seven | Format::Eight, None) | (Format::BeforeSix | Format::Six, _) => UNPLACED,
    };
    Ok(Drawing {
        tool: drawing.field("tool", "a string", as_string)?,
        state: drawing.field("state", "a string of hex digits", as_hex)?,
        placement,
    })
}

/// A drawing's placement: `chart`, below 2^53, `pane` and an optional `axis`, which is the
/// pane's main axis when it is missing.
fn drawing_placement(json: &Json, path: String) -> Result<DrawingPlacement, ReadError> {
    let placement = Object::new(json, path)?;
    Ok(DrawingPlacement {
        chart: ChartId(bounded(&placement, "chart")?),
        pane: PaneId(placement.field("pane", "an unsigned integer", as_u64)?),
        axis: placement
            .optional("axis", "an unsigned integer", as_u64)?
            .map(AxisId),
    })
}

/// A JSON object being read, with its path for errors, such as `nodes[1].settings`.
struct Object<'a> {
    members: &'a [(String, Json)],
    path: String,
}

impl<'a> Object<'a> {
    fn new(json: &'a Json, path: String) -> Result<Self, ReadError> {
        match json {
            Json::Object(members) => Ok(Self { members, path }),
            Json::Null | Json::Bool(_) | Json::Number(_) | Json::Str(_) | Json::Array(_) => {
                let path = if path.is_empty() {
                    String::from("the workspace")
                } else {
                    path
                };
                Err(ReadError::Field {
                    path,
                    expected: "an object",
                })
            }
        }
    }

    fn get(&self, name: &str) -> Option<&'a Json> {
        self.members
            .iter()
            .find(|(member, _)| member == name)
            .map(|(_, value)| value)
    }

    /// The member `name`, converted by `convert`, which gives `None` if it isn't `expected`.
    fn field<T>(
        &self,
        name: &str,
        expected: &'static str,
        convert: impl FnOnce(&Json) -> Option<T>,
    ) -> Result<T, ReadError> {
        self.get(name)
            .and_then(convert)
            .ok_or_else(|| ReadError::Field {
                path: self.path(name),
                expected,
            })
    }

    /// The member `name` converted by `convert`, or `None` if it is missing or `null`.
    fn optional<T>(
        &self,
        name: &str,
        expected: &'static str,
        convert: impl FnOnce(&Json) -> Option<T>,
    ) -> Result<Option<T>, ReadError> {
        match self.get(name) {
            None | Some(Json::Null) => Ok(None),
            Some(_) => self.field(name, expected, convert).map(Some),
        }
    }

    /// The array `name`, each item read by `read` with its path.
    fn items<T>(
        &self,
        name: &str,
        mut read: impl FnMut(&Json, String) -> Result<T, ReadError>,
    ) -> Result<Vec<T>, ReadError> {
        let path = self.path(name);
        let Some(Json::Array(items)) = self.get(name) else {
            return Err(ReadError::Field {
                path,
                expected: "an array",
            });
        };
        items
            .iter()
            .enumerate()
            .map(|(i, item)| read(item, format!("{path}[{i}]")))
            .collect()
    }

    /// The path of member `name`. The workspace itself has an empty path.
    fn path(&self, name: &str) -> String {
        if self.path.is_empty() {
            String::from(name)
        } else {
            format!("{}.{name}", self.path)
        }
    }
}

fn as_str(json: &Json) -> Option<&str> {
    match json {
        Json::Str(text) => Some(text),
        Json::Null | Json::Bool(_) | Json::Number(_) | Json::Array(_) | Json::Object(_) => None,
    }
}

fn as_string(json: &Json) -> Option<String> {
    as_str(json).map(String::from)
}

fn number(json: &Json) -> Option<&str> {
    match json {
        Json::Number(text) => Some(text),
        Json::Null | Json::Bool(_) | Json::Str(_) | Json::Array(_) | Json::Object(_) => None,
    }
}

fn as_u64(json: &Json) -> Option<u64> {
    number(json)?.parse().ok()
}

fn as_u32(json: &Json) -> Option<u32> {
    number(json)?.parse().ok()
}

fn as_i32(json: &Json) -> Option<i32> {
    number(json)?.parse().ok()
}

fn as_bool(json: &Json) -> Option<bool> {
    match json {
        Json::Bool(value) => Some(*value),
        Json::Null | Json::Number(_) | Json::Str(_) | Json::Array(_) | Json::Object(_) => None,
    }
}

fn as_usize(json: &Json) -> Option<usize> {
    number(json)?.parse().ok()
}

fn as_i64(json: &Json) -> Option<i64> {
    number(json)?.parse().ok()
}

/// A number, or one of the strings an `f64` JSON can't hold is written as.
fn as_f64(json: &Json) -> Option<f64> {
    match json {
        Json::Number(text) => finite(text),
        Json::Str(text) => parse_non_finite(text),
        Json::Null | Json::Bool(_) | Json::Array(_) | Json::Object(_) => None,
    }
}

/// A number's text as an `f64`. One too large for an `f64`, such as `1e999`, is refused
/// rather than read as infinity, since infinity is written as a string.
fn finite(text: &str) -> Option<f64> {
    text.parse().ok().filter(|value: &f64| value.is_finite())
}

fn parse_non_finite(text: &str) -> Option<f64> {
    match text {
        "NaN" => Some(f64::NAN),
        "inf" => Some(f64::INFINITY),
        "-inf" => Some(f64::NEG_INFINITY),
        _ => None,
    }
}

fn as_hex(json: &Json) -> Option<Vec<u8>> {
    let text = as_str(json)?.as_bytes();
    if text.len() % 2 != 0 {
        return None;
    }
    text.chunks(2)
        .map(|pair| {
            let digit = |byte: u8| char::from(byte).to_digit(16);
            let [high, low] = pair else { return None };
            let byte = digit(*high)? * 16 + digit(*low)?;
            u8::try_from(byte).ok()
        })
        .collect()
}
