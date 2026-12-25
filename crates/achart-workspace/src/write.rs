//! A [`Workspace`] as the JSON value of the current format version.

use alloc::format;
use alloc::string::{String, ToString as _};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{
    AppEdit, ChartState, Connection, Drawing, DrawingId, DrawingPlacement, Edge, LayerScope,
    NodeId, OutputPort, Owner, Placement, SavedEdit, SavedGraph, SavedHistory, SavedNode,
    SavedSeries, SavedStep, Series, SeriesId, SettingsLayer, WindowId,
};
use achart_json::Json;
use achart_view::{
    AxisMargins, AxisScale, AxisSide, Chart, ChartId, ChartRange, Direction, LayoutNode, Pane,
    PaneLayout, Span, Split, YAxis, YRange,
};

use crate::{FORMAT_VERSION, SavedWindow, WindowFrame, Workspace};

pub(crate) fn workspace(workspace: &Workspace) -> Json {
    let graph = &workspace.graph;
    let mut layouts: Vec<&SavedWindow> = workspace.windows.iter().collect();
    layouts.sort_by_key(|window| window.key);
    let nodes = graph
        .nodes
        .iter()
        .map(|saved| owned(node(saved), graph.owners.get(&saved.id).copied()))
        .collect();
    let [windows, charts, series, layers] = graph_state(graph);
    object([
        ("version", number(FORMAT_VERSION)),
        ("stores", Json::Str(workspace.stores.to_string())),
        ("seed", number(graph.seed)),
        ("nodes", Json::Array(nodes)),
        (
            "connections",
            Json::Array(graph.connections.iter().map(connection).collect()),
        ),
        (
            "drawings",
            Json::Array(graph.drawings.iter().map(drawing).collect()),
        ),
        windows,
        charts,
        series,
        layers,
        ("history", history(&graph.history)),
        (
            "layouts",
            Json::Array(layouts.into_iter().map(window).collect()),
        ),
        (
            "shells",
            Json::Object(
                workspace
                    .shells
                    .iter()
                    .map(|(id, state)| (id.clone(), Json::Str(hex(state))))
                    .collect(),
            ),
        ),
    ])
}

/// The members for what the graph keeps for the host: its windows, its charts, its series in
/// their order and its settings layers in the order of their keys (ADR 0062, ADR 0065).
fn graph_state(graph: &SavedGraph) -> [(&'static str, Json); 4] {
    [
        (
            "windows",
            Json::Array(graph.windows.iter().map(|id| number(id.0)).collect()),
        ),
        (
            "charts",
            Json::Array(
                graph
                    .charts
                    .iter()
                    .map(|(&id, state)| chart_state(id, state))
                    .collect(),
            ),
        ),
        (
            "series",
            Json::Array(
                graph
                    .series
                    .iter()
                    .map(|SavedSeries { id, series: saved }| series(*id, saved))
                    .collect(),
            ),
        ),
        (
            "layers",
            Json::Array(
                graph
                    .layers
                    .iter()
                    .map(|(key, saved)| layer(key, saved))
                    .collect(),
            ),
        ),
    ]
}

/// A node: its id, its kind, the settings version its settings were resolved for and its
/// settings.
fn node(node: &SavedNode) -> Json {
    let mut written = members([
        ("id", number(node.id.index())),
        ("kind", text(&node.description.kind)),
        (
            "settings_version",
            number(node.description.settings_version),
        ),
    ]);
    written.push(settings_member("settings", &node.description.settings));
    Json::Object(written)
}

/// `json`, an object, with an `owner` member after the others if `owner` is `Some`.
fn owned(json: Json, owner: Option<Owner>) -> Json {
    match (json, owner) {
        (Json::Object(mut written), Some(owner)) => {
            written.push((String::from("owner"), owner_json(owner)));
            Json::Object(written)
        }
        (json, _) => json,
    }
}

/// MessagePack settings as the member `name`, a JSON object if [`readable_settings`] can
/// write them as one, and otherwise `<name>_msgpack` in hex.
fn settings_member(name: &str, bytes: &[u8]) -> (String, Json) {
    match readable_settings(bytes) {
        Some(settings) => (String::from(name), settings),
        None => (format!("{name}_msgpack"), Json::Str(hex(bytes))),
    }
}

/// An owner: `{"chart": id}`, `{"window": id}` or `{"node": id}`.
fn owner_json(owner: Owner) -> Json {
    match owner {
        Owner::Chart(chart) => object([("chart", number(chart.0))]),
        Owner::Window(window) => object([("window", number(window.0))]),
        Owner::Node(node) => object([("node", number(node.index()))]),
    }
}

/// A chart of the graph: its id, its window, its symbol and its timeframe.
fn chart_state(id: ChartId, chart: &ChartState) -> Json {
    object([
        ("chart", number(id.0)),
        ("window", number(chart.window.0)),
        ("symbol", text(&chart.symbol)),
        ("timeframe", text(&chart.timeframe)),
    ])
}

/// A series: its id, kind, settings, the outputs it reads, its placements and its owner if it
/// has one.
fn series(id: SeriesId, series: &Series) -> Json {
    let mut written = members([
        ("id", number(id.0)),
        ("kind", text(&series.kind)),
        (
            "settings_version",
            series.settings_version.map_or(Json::Null, number),
        ),
    ]);
    written.push(settings_member("settings", &series.settings));
    written.extend(members([
        (
            "inputs",
            Json::Array(
                series
                    .inputs
                    .iter()
                    .map(|output| output_port(*output))
                    .collect(),
            ),
        ),
        (
            "placements",
            Json::Array(series.placements.iter().map(placement).collect()),
        ),
    ]));
    owned(Json::Object(written), series.owner)
}

fn output_port(output: OutputPort) -> Json {
    port(output.node, output.port)
}

fn placement(placement: &Placement) -> Json {
    object([
        ("chart", number(placement.chart.0)),
        ("pane", number(placement.pane.0)),
        ("axis", number(placement.axis.0)),
    ])
}

/// A settings layer: its key, its scope, the settings version its values were written for and
/// its values.
fn layer(key: &[u8], layer: &SettingsLayer) -> Json {
    let mut written = vec![layer_key(key)];
    written.extend(members([
        ("scope", scope(layer.scope)),
        ("settings_version", number(layer.version)),
    ]));
    written.push(settings_member("values", &layer.values));
    Json::Object(written)
}

/// A layer's key as `key`, a string, if it is UTF-8, as the keys `achart-desktop` makes are,
/// and otherwise as `key_hex`.
fn layer_key(key: &[u8]) -> (String, Json) {
    match core::str::from_utf8(key) {
        Ok(key) => (String::from("key"), text(key)),
        Err(_) => (String::from("key_hex"), Json::Str(hex(key))),
    }
}

/// A layer's scope: `"workspace"`, or `{"chart": id}`, `{"window": id}`, `{"node": id}` or
/// `{"series": id}`.
fn scope(scope: LayerScope) -> Json {
    match scope {
        LayerScope::Workspace => text("workspace"),
        LayerScope::Chart(chart) => object([("chart", number(chart.0))]),
        LayerScope::Window(window) => object([("window", number(window.0))]),
        LayerScope::Node(node) => object([("node", number(node.index()))]),
        LayerScope::Series(series) => object([("series", number(series.0))]),
    }
}

/// `bytes` as a JSON object, if they are `Settings` that encode back to the same bytes, so
/// reading the object gives the node the settings it was saved with.
fn readable_settings(bytes: &[u8]) -> Option<Json> {
    let settings = Settings::decode(bytes).ok()?;
    if settings.encode().ok()? != bytes {
        return None;
    }
    let members = settings
        .iter()
        .map(|(name, value)| (String::from(name), setting(value)))
        .collect();
    Some(Json::Object(members))
}

fn setting(value: &Setting) -> Json {
    match value {
        Setting::Bool(value) => Json::Bool(*value),
        Setting::Int(value) => number(value),
        // A string would read back as a `Str` setting, so a value JSON can't hold is tagged.
        Setting::F64(value) if !value.is_finite() => object([("f64", non_finite_json(*value))]),
        Setting::F64(value) => float(*value),
        Setting::Str(value) => Json::Str(value.clone()),
    }
}

/// A connection, with an `edge` member unless it is a forward edge. No save has a view wire, and
/// the reader refuses one.
fn connection(connection: &Connection) -> Json {
    let from = ("from", port(connection.from.node, connection.from.port));
    let to = ("to", port(connection.to.node, connection.to.port));
    match connection.edge {
        Edge::Forward => object([from, to]),
        Edge::Feedback => object([from, to, ("edge", Json::Str(String::from("feedback")))]),
        Edge::View => object([from, to, ("edge", Json::Str(String::from("view")))]),
    }
}

fn history(history: &SavedHistory) -> Json {
    let steps = |steps: &[SavedStep]| {
        Json::Array(
            steps
                .iter()
                .map(|step| Json::Array(step.edits.iter().map(saved_edit).collect()))
                .collect(),
        )
    };
    let mut written = members([
        ("undo", steps(&history.undo)),
        ("redo", steps(&history.redo)),
    ]);
    if let Some(labels) = step_labels(&history.undo) {
        written.push((String::from("undo_labels"), labels));
    }
    if let Some(labels) = step_labels(&history.redo) {
        written.push((String::from("redo_labels"), labels));
    }
    Json::Object(written)
}

/// The labels of `steps` as a JSON array of strings and `null`s, or `None` if no step has a
/// label, so unlabeled histories write the same JSON as before (#511).
fn step_labels(steps: &[SavedStep]) -> Option<Json> {
    if steps.iter().all(|step| step.label.is_none()) {
        return None;
    }
    Some(Json::Array(
        steps
            .iter()
            .map(|step| match &step.label {
                Some(label) => text(label),
                None => Json::Null,
            })
            .collect(),
    ))
}

/// An edit of the undo history: an object with the kind of edit in `edit`, and the members
/// that kind needs beside it, as a node, a connection, a drawing, a chart, a series or a layer
/// has them elsewhere.
#[expect(clippy::too_many_lines, reason = "one short arm per kind of edit")]
fn saved_edit(edit: &SavedEdit) -> Json {
    let node_id = |id: NodeId| number(id.index());
    let drawing_id = |id: DrawingId| ("id", number(id.0));
    let window_id = |id: WindowId| ("window", number(id.0));
    let series_id = |id: SeriesId| ("id", number(id.0));
    match edit {
        SavedEdit::Remove { node: id } => {
            object([("edit", text("remove")), ("node", node_id(*id))])
        }
        SavedEdit::Restore { node: saved } => tagged("restore", [], node(saved)),
        SavedEdit::Replace { node: saved } => tagged("replace", [], node(saved)),
        SavedEdit::Restart { node: id, nodes } => object([
            ("edit", text("restart")),
            ("node", node_id(*id)),
            ("nodes", Json::Array(nodes.iter().map(node).collect())),
        ]),
        SavedEdit::Connect(wire) => tagged("connect", [], connection(wire)),
        SavedEdit::Disconnect { input } => object([
            ("edit", text("disconnect")),
            ("input", port(input.node, input.port)),
        ]),
        SavedEdit::AddDrawing { id, drawing: saved } => {
            tagged("add-drawing", [drawing_id(*id)], drawing(saved))
        }
        SavedEdit::SetDrawing { id, state } => object([
            ("edit", text("set-drawing")),
            drawing_id(*id),
            ("state", Json::Str(hex(state))),
        ]),
        SavedEdit::RemoveDrawing { id } => {
            object([("edit", text("remove-drawing")), drawing_id(*id)])
        }
        SavedEdit::AddWindow { id } => object([("edit", text("add-window")), window_id(*id)]),
        SavedEdit::RemoveWindow { id } => object([("edit", text("remove-window")), window_id(*id)]),
        SavedEdit::AddChart { id, chart } => tagged("add-chart", [], chart_state(*id, chart)),
        SavedEdit::SetChart { id, chart } => tagged("set-chart", [], chart_state(*id, chart)),
        SavedEdit::RemoveChart { id } => {
            object([("edit", text("remove-chart")), ("chart", number(id.0))])
        }
        SavedEdit::SetOwner { node: id, owner } => object([
            ("edit", text("set-owner")),
            ("node", node_id(*id)),
            ("owner", owner.map_or(Json::Null, owner_json)),
        ]),
        SavedEdit::SetLayer { key, layer: saved } => tagged("set-layer", [], layer(key, saved)),
        SavedEdit::RemoveLayer { key } => Json::Object(vec![
            (String::from("edit"), text("remove-layer")),
            layer_key(key),
        ]),
        SavedEdit::App(AppEdit { apply, take_back }) => object([
            ("edit", text("app")),
            ("apply", Json::Str(hex(apply))),
            ("take_back", Json::Str(hex(take_back))),
        ]),
        SavedEdit::AddSeries {
            id,
            at,
            series: saved,
        } => tagged("add-series", [("at", number(at))], series(*id, saved)),
        SavedEdit::SetSeries { id, series: saved } => tagged("set-series", [], series(*id, saved)),
        SavedEdit::RemoveSeries { id } => object([("edit", text("remove-series")), series_id(*id)]),
        SavedEdit::MoveSeries { id, to } => object([
            ("edit", text("move-series")),
            series_id(*id),
            ("to", number(to)),
        ]),
    }
}

/// `json`, an object, with an `edit` member naming `kind` first and then `members`.
fn tagged<const N: usize>(kind: &str, members: [(&str, Json); N], json: Json) -> Json {
    let mut all = vec![(String::from("edit"), text(kind))];
    all.extend(
        members
            .into_iter()
            .map(|(name, value)| (String::from(name), value)),
    );
    if let Json::Object(rest) = json {
        all.extend(rest);
    }
    Json::Object(all)
}

fn text(value: &str) -> Json {
    Json::Str(String::from(value))
}

fn port(node: NodeId, port: usize) -> Json {
    object([("node", number(node.index())), ("port", number(port))])
}

/// A window's layout, with its key and what is known of its frame. Its panels are the nodes the
/// graph's owners put in it, and its theme layers are the graph's settings layers (ADR 0066),
/// so neither is written here.
fn window(window: &SavedWindow) -> Json {
    let mut written = members([
        ("window", number(window.key)),
        (
            "layout",
            window
                .layout
                .as_ref()
                .map_or(Json::Null, |layout| layout_node(layout.root())),
        ),
    ]);
    written.extend(frame_members(&window.frame));
    Json::Object(written)
}

/// The members of `frame` that say something: an unknown size or position and a `false` flag
/// are left out.
fn frame_members(frame: &WindowFrame) -> Vec<(String, Json)> {
    let mut written = Vec::new();
    if let Some(size) = frame.size {
        let size = object([
            ("width", number(size.width)),
            ("height", number(size.height)),
        ]);
        written.push((String::from("size"), size));
    }
    if let Some(position) = frame.position {
        let position = object([("x", number(position.x)), ("y", number(position.y))]);
        written.push((String::from("position"), position));
    }
    for (name, set) in [
        ("maximized", frame.maximized),
        ("full_screen", frame.full_screen),
    ] {
        if set {
            written.push((String::from(name), Json::Bool(true)));
        }
    }
    written
}

/// A node of the layout: a chart with its id in `chart`, or a split with its id in `split`.
pub(crate) fn layout_node(node: &LayoutNode) -> Json {
    match node {
        LayoutNode::Chart { id, chart: state } => chart(*id, state),
        LayoutNode::Split(one) => split(one),
    }
}

fn chart(id: ChartId, chart: &Chart) -> Json {
    object([
        ("chart", number(id.0)),
        ("viewport", range(&chart.range)),
        ("panes", panes(&chart.panes)),
        (
            "link",
            chart.link.map_or(Json::Null, |group| number(group.0)),
        ),
    ])
}

fn split(split: &Split) -> Json {
    let direction = match split.direction {
        Direction::LeftToRight => "left-to-right",
        Direction::TopToBottom => "top-to-bottom",
    };
    let children = split
        .children
        .iter()
        .map(|child| {
            object([
                ("share", float(child.share)),
                ("node", layout_node(&child.node)),
            ])
        })
        .collect();
    object([
        ("split", number(split.id.0)),
        ("direction", text(direction)),
        ("children", Json::Array(children)),
    ])
}

fn range(range: &ChartRange) -> Json {
    match range {
        ChartRange::All => Json::Null,
        ChartRange::Fixed(viewport) => object([
            ("start", Json::Number(format!("{}", viewport.start().0))),
            ("end", Json::Number(format!("{}", viewport.end().0))),
            ("y", y_range(viewport.y)),
        ]),
        ChartRange::Latest(latest) => object([
            ("bar_width", float(latest.bar_width())),
            ("room", float(latest.room())),
        ]),
    }
}

fn panes(layout: &PaneLayout) -> Json {
    Json::Array(layout.panes().iter().map(pane).collect())
}

fn pane(pane: &Pane) -> Json {
    object([
        ("id", number(pane.id.0)),
        ("height", float(pane.height)),
        ("axes", Json::Array(pane.axes.iter().map(axis).collect())),
    ])
}

fn axis(axis: &YAxis) -> Json {
    let side = match axis.side {
        AxisSide::Left => "left",
        AxisSide::Right => "right",
        AxisSide::Hidden => "hidden",
    };
    let mut members = members([
        ("id", number(axis.id.0)),
        ("side", Json::Str(String::from(side))),
        ("y", y_range(axis.y)),
    ]);
    // A linear axis leaves the member out, as files written before log axes do.
    match axis.scale {
        AxisScale::Linear => {}
        AxisScale::Log => members.push((String::from("scale"), Json::Str(String::from("log")))),
    }
    // An axis that fills its pane leaves out `margins`.
    if axis.margins != AxisMargins::default() {
        let AxisMargins { top, bottom } = axis.margins;
        let margins = object([("top", float(top)), ("bottom", float(bottom))]);
        members.push((String::from("margins"), margins));
    }
    Json::Object(members)
}

fn y_range(range: YRange) -> Json {
    match range {
        YRange::Auto => Json::Str(String::from("auto")),
        YRange::Fixed(span) => object([("fixed", span_json(span))]),
    }
}

fn span_json(span: Span) -> Json {
    object([("start", float(span.start)), ("end", float(span.end))])
}

/// A drawing: its `tool`, its `state` in hex and its `placement`.
fn drawing(drawing: &Drawing) -> Json {
    object([
        ("tool", Json::Str(drawing.tool.clone())),
        ("state", Json::Str(hex(&drawing.state))),
        ("placement", drawing_placement(drawing.placement)),
    ])
}

/// A drawing's placement: `chart`, `pane` and `axis`, which is left out for the pane's main
/// axis (#421).
fn drawing_placement(placement: DrawingPlacement) -> Json {
    let mut placed = members([
        ("chart", number(placement.chart.0)),
        ("pane", number(placement.pane.0)),
    ]);
    if let Some(axis) = placement.axis {
        placed.push(("axis".into(), number(axis.0)));
    }
    Json::Object(placed)
}

/// An `f64` as a JSON number with a decimal point or an exponent, which reads back to the same
/// bits. JSON has no NaN or infinity, so those are the strings `"NaN"`, `"inf"` and `"-inf"`.
fn float(value: f64) -> Json {
    if value.is_finite() {
        // Rust's `Debug` gives the shortest text that reads back as the same `f64`, and always
        // with a `.` or an `e`.
        Json::Number(format!("{value:?}"))
    } else {
        non_finite_json(value)
    }
}

fn non_finite_json(value: f64) -> Json {
    let text = if value.is_nan() {
        "NaN"
    } else if value.is_sign_positive() {
        "inf"
    } else {
        "-inf"
    };
    Json::Str(String::from(text))
}

/// An integer as a JSON number.
fn number(value: impl core::fmt::Display) -> Json {
    Json::Number(format!("{value}"))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String can't fail.
        let _infallible = write!(out, "{byte:02x}");
    }
    out
}

fn object<const N: usize>(named: [(&str, Json); N]) -> Json {
    Json::Object(members(named))
}

/// The members of an object, in order.
fn members<const N: usize>(named: [(&str, Json); N]) -> Vec<(String, Json)> {
    named
        .into_iter()
        .map(|(name, value)| (String::from(name), value))
        .collect()
}
