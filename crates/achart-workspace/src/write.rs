//! A [`Workspace`] as the JSON value of the current format version.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

use achart_abi::{Setting, Settings};
use achart_core::{
    Connection, Drawing, DrawingId, Edge, NodeId, SavedEdit, SavedHistory, SavedNode,
};
use achart_view::{
    AxisSide, Chart, ChartId, Direction, LayoutNode, Pane, PaneLayout, Span, Split, Viewport,
    YAxis, YRange,
};

use crate::json::Json;
use crate::{FORMAT_VERSION, SavedTheme, SavedWindow, Workspace};

pub(crate) fn workspace(workspace: &Workspace) -> Json {
    let graph = &workspace.graph;
    let mut windows: Vec<&SavedWindow> = workspace.windows.iter().collect();
    windows.sort_by_key(|window| window.key);
    object([
        ("version", number(FORMAT_VERSION)),
        ("seed", number(graph.seed)),
        ("nodes", Json::Array(graph.nodes.iter().map(node).collect())),
        (
            "connections",
            Json::Array(graph.connections.iter().map(connection).collect()),
        ),
        ("history", history(&graph.history)),
        (
            "windows",
            Json::Array(windows.into_iter().map(window).collect()),
        ),
        (
            "drawings",
            Json::Array(graph.drawings.iter().map(drawing).collect()),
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

fn node(node: &SavedNode) -> Json {
    let id = number(node.id.index());
    let kind = Json::Str(node.description.kind.clone());
    let bytes = &node.description.settings;
    match readable_settings(bytes) {
        Some(settings) => object([("id", id), ("kind", kind), ("settings", settings)]),
        None => object([
            ("id", id),
            ("kind", kind),
            ("settings_msgpack", Json::Str(hex(bytes))),
        ]),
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

/// A connection, with an `edge` member only for a feedback edge.
fn connection(connection: &Connection) -> Json {
    let from = ("from", port(connection.from.node, connection.from.port));
    let to = ("to", port(connection.to.node, connection.to.port));
    match connection.edge {
        Edge::Forward => object([from, to]),
        Edge::Feedback => object([from, to, ("edge", Json::Str(String::from("feedback")))]),
    }
}

fn history(history: &SavedHistory) -> Json {
    let steps = |steps: &[Vec<SavedEdit>]| {
        Json::Array(
            steps
                .iter()
                .map(|step| Json::Array(step.iter().map(saved_edit).collect()))
                .collect(),
        )
    };
    object([
        ("undo", steps(&history.undo)),
        ("redo", steps(&history.redo)),
    ])
}

/// An edit of the undo history: an object with the kind of edit in `edit`, and the members
/// that kind needs beside it, as a node, a connection or a drawing has them elsewhere.
fn saved_edit(edit: &SavedEdit) -> Json {
    let node_id = |id: NodeId| number(id.index());
    let drawing_id = |id: DrawingId| ("id", number(id.0));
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
        // A save refuses these edits until version 6 (`fits_format`), and the names they'll be
        // written under are decided with it, in #315. Until then they write nothing a reader
        // takes for an edit.
        SavedEdit::AddWindow { .. }
        | SavedEdit::RemoveWindow { .. }
        | SavedEdit::AddChart { .. }
        | SavedEdit::SetChart { .. }
        | SavedEdit::RemoveChart { .. }
        | SavedEdit::SetOwner { .. }
        | SavedEdit::SetLayer { .. }
        | SavedEdit::RemoveLayer { .. }
        | SavedEdit::App(_)
        | SavedEdit::AddSeries { .. }
        | SavedEdit::SetSeries { .. }
        | SavedEdit::RemoveSeries { .. }
        | SavedEdit::MoveSeries { .. } => Json::Null,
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

fn window(window: &SavedWindow) -> Json {
    let mut written = members([
        ("window", number(window.key)),
        (
            "layout",
            window.layout.as_ref().map_or(Json::Null, |layout| {
                layout_node(layout.root(), &window.chart_themes)
            }),
        ),
        (
            "panels",
            Json::Array(window.panels.iter().map(|id| number(id.index())).collect()),
        ),
    ]);
    written.extend(theme(&window.theme));
    Json::Object(written)
}

/// The `theme` member for `layer`, unless it sets nothing.
fn theme(layer: &SavedTheme) -> Option<(String, Json)> {
    if layer.is_empty() {
        return None;
    }
    let maps = [
        ("values", &layer.values),
        ("light", &layer.light),
        ("dark", &layer.dark),
    ];
    let objects = maps
        .into_iter()
        .filter(|(_, values)| !values.is_empty())
        .map(|(name, values)| {
            let values = values
                .iter()
                .map(|(token, value)| (token.clone(), text(value)))
                .collect();
            (String::from(name), Json::Object(values))
        })
        .collect();
    Some((String::from("theme"), Json::Object(objects)))
}

/// A node of the layout: a chart with its id in `chart`, or a split with its id in `split`, with
/// the theme layer in `themes` of each chart that has one.
fn layout_node(node: &LayoutNode, themes: &BTreeMap<ChartId, SavedTheme>) -> Json {
    match node {
        LayoutNode::Chart { id, chart: state } => chart(*id, state, themes.get(id)),
        LayoutNode::Split(one) => split(one, themes),
    }
}

fn chart(id: ChartId, chart: &Chart, layer: Option<&SavedTheme>) -> Json {
    let mut written = members([
        ("chart", number(id.0)),
        (
            "viewport",
            chart.viewport.as_ref().map_or(Json::Null, viewport),
        ),
        ("panes", panes(&chart.panes)),
        (
            "link",
            chart.link.map_or(Json::Null, |group| number(group.0)),
        ),
        (
            "symbol",
            chart
                .symbol
                .as_ref()
                .map_or(Json::Null, |symbol| text(symbol)),
        ),
    ]);
    written.extend(layer.and_then(theme));
    Json::Object(written)
}

fn split(split: &Split, themes: &BTreeMap<ChartId, SavedTheme>) -> Json {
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
                ("node", layout_node(&child.node, themes)),
            ])
        })
        .collect();
    object([
        ("split", number(split.id.0)),
        ("direction", text(direction)),
        ("children", Json::Array(children)),
    ])
}

fn viewport(viewport: &Viewport) -> Json {
    object([
        ("start", Json::Number(format!("{}", viewport.start().0))),
        ("end", Json::Number(format!("{}", viewport.end().0))),
        ("y", y_range(viewport.y)),
    ])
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
    object([
        ("id", number(axis.id.0)),
        ("side", Json::Str(String::from(side))),
        ("y", y_range(axis.y)),
    ])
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

fn drawing(drawing: &Drawing) -> Json {
    object([
        ("tool", Json::Str(drawing.tool.clone())),
        ("state", Json::Str(hex(&drawing.state))),
    ])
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
