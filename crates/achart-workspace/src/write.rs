//! A [`Workspace`] as the JSON value of the current format version.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

use achart_abi::{Setting, Settings};
use achart_core::{Connection, NodeId, SavedEdit, SavedHistory, SavedNode};
use achart_view::{AxisSide, Pane, PaneLayout, Span, Viewport, YAxis, YRange};

use crate::json::Json;
use crate::{Drawing, FORMAT_VERSION, Workspace};

pub(crate) fn workspace(workspace: &Workspace) -> Json {
    let graph = &workspace.graph;
    object([
        ("version", number(FORMAT_VERSION)),
        ("seed", number(graph.seed)),
        (
            "nodes",
            Json::Array(graph.nodes.iter().map(node_json).collect()),
        ),
        (
            "connections",
            Json::Array(graph.connections.iter().map(connection_json).collect()),
        ),
        ("history", history(&graph.history)),
        (
            "viewport",
            workspace.viewport.as_ref().map_or(Json::Null, viewport),
        ),
        ("panes", workspace.panes.as_ref().map_or(Json::Null, panes)),
        (
            "drawings",
            Json::Array(workspace.drawings.iter().map(drawing).collect()),
        ),
    ])
}

fn node_json(node: &SavedNode) -> Json {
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

fn connection_json(connection: &Connection) -> Json {
    object([
        ("from", port(connection.from.node, connection.from.port)),
        ("to", port(connection.to.node, connection.to.port)),
    ])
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
/// that kind needs beside it, as a node or a connection has them elsewhere.
fn saved_edit(edit: &SavedEdit) -> Json {
    let id = |node: NodeId| number(node.index());
    match edit {
        SavedEdit::Remove { node } => object([("edit", text("remove")), ("node", id(*node))]),
        SavedEdit::Restore { node } => tagged("restore", node_json(node)),
        SavedEdit::Replace { node } => tagged("replace", node_json(node)),
        SavedEdit::Restart { node, nodes } => object([
            ("edit", text("restart")),
            ("node", id(*node)),
            ("nodes", Json::Array(nodes.iter().map(node_json).collect())),
        ]),
        SavedEdit::Connect(connection) => tagged("connect", connection_json(connection)),
        SavedEdit::Disconnect { input } => object([
            ("edit", text("disconnect")),
            ("input", port(input.node, input.port)),
        ]),
    }
}

/// `json`, an object, with an `edit` member naming `kind` first.
fn tagged(kind: &str, json: Json) -> Json {
    let mut members = vec![(String::from("edit"), text(kind))];
    if let Json::Object(rest) = json {
        members.extend(rest);
    }
    Json::Object(members)
}

fn text(value: &str) -> Json {
    Json::Str(String::from(value))
}

fn port(node: NodeId, port: usize) -> Json {
    object([("node", number(node.index())), ("port", number(port))])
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

fn object<const N: usize>(members: [(&str, Json); N]) -> Json {
    let members: Vec<(String, Json)> = members
        .into_iter()
        .map(|(name, value)| (String::from(name), value))
        .collect();
    Json::Object(members)
}
