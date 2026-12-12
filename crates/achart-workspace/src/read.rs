//! A [`Workspace`] from the JSON value of any format version.
//!
//! Each version has its own reader. When the format changes, the new version gets a reader and
//! the old ones stay, so every workspace written before still opens (ADR 0010). Members the
//! version doesn't know are ignored.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use achart_abi::{Setting, Settings};
use achart_core::{
    Connection, Drawing, DrawingId, Edge, InputPort, NodeDescription, NodeId, OutputPort,
    SavedEdit, SavedGraph, SavedHistory, SavedNode, Timestamp,
};
use achart_view::{
    AxisId, AxisSide, Chart, ChartId, ChartLayout, Direction, LayoutNode, LinkGroup, Pane, PaneId,
    PaneLayout, Span, Split, SplitChild, SplitId, Viewport, YAxis, YRange,
};

use crate::json::Json;
use crate::{ReadError, SavedTheme, SavedWindow, Workspace, check_windows};

pub(crate) fn workspace(json: &Json) -> Result<Workspace, ReadError> {
    let root = Object::new(json, String::new())?;
    let version = root.field("version", "an unsigned integer", as_u64)?;
    match version {
        1 => old_chart(&root, connection_1, SavedHistory::default()),
        2 => old_chart(&root, connection_2, SavedHistory::default()),
        3 => old_chart(&root, connection_2, saved_history(&root)?),
        4 => version_4(&root),
        5 => version_5(&root, Themes::Ignored),
        6 => version_5(&root, Themes::Read),
        version => Err(ReadError::UnknownVersion { version }),
    }
}

/// Whether a format version has the theme layers of windows and charts.
#[derive(Clone, Copy)]
enum Themes {
    /// Version 5, which has none.
    Ignored,
    /// Version 6.
    Read,
}

/// Version 5 is version 4 with a list of windows, each with its key, layout and panels, in
/// place of one layout, a chart's viewport that may be `null`, and the shells' states
/// (ADR 0066). A missing `panels` or `shells` is empty. The windows may come in any order.
/// Version 6 adds a `theme` to a window or a chart (ADR 0060).
fn version_5(root: &Object<'_>, themes: Themes) -> Result<Workspace, ReadError> {
    let windows = root.items("windows", |json, path| saved_window(json, path, themes))?;
    check_windows(&windows).map_err(ReadError::Windows)?;
    let shells = match root.get("shells") {
        None => BTreeMap::new(),
        Some(json) => shells(json, root.path("shells"))?,
    };
    Ok(Workspace {
        graph: graph(root, connection_2, saved_history(root)?)?,
        windows,
        shells,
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

fn saved_window(json: &Json, path: String, themes: Themes) -> Result<SavedWindow, ReadError> {
    let window = Object::new(json, path)?;
    let key = window.field("window", "an unsigned integer", as_u64)?;
    let layout = match window.get("layout") {
        None => {
            return Err(ReadError::Field {
                path: window.path("layout"),
                expected: "a chart, a split or null",
            });
        }
        Some(Json::Null) => None,
        Some(json) => {
            let node = layout_node(json, window.path("layout"), Viewports::RangeOrNull)?;
            Some(ChartLayout::new(node).map_err(ReadError::Layout)?)
        }
    };
    let panels = match window.get("panels") {
        None => Vec::new(),
        Some(_) => window.items("panels", panel)?,
    };
    let mut saved = SavedWindow::new(key, layout, panels);
    match themes {
        Themes::Ignored => {}
        Themes::Read => {
            if let Some(json) = window.get("theme") {
                saved.theme = saved_theme(json, window.path("theme"))?;
            }
            if let Some(json @ Json::Object(_)) = window.get("layout") {
                chart_themes(json, window.path("layout"), &mut saved.chart_themes)?;
            }
        }
    }
    Ok(saved)
}

/// Reads the `theme` of each chart in the layout node `json`, which [`layout_node`] has read, into
/// `themes`, leaving out those that set nothing.
fn chart_themes(
    json: &Json,
    path: String,
    themes: &mut BTreeMap<ChartId, SavedTheme>,
) -> Result<(), ReadError> {
    let node = Object::new(json, path)?;
    if node.get("chart").is_some() {
        let id = ChartId(node.field("chart", "an unsigned integer", as_u64)?);
        if let Some(json) = node.get("theme") {
            let layer = saved_theme(json, node.path("theme"))?;
            if !layer.is_empty() {
                themes.insert(id, layer);
            }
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
            chart_themes(json, child.path("node"), themes)?;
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
fn version_4(root: &Object<'_>) -> Result<Workspace, ReadError> {
    let layout = match root.get("layout") {
        None | Some(Json::Null) => None,
        Some(json) => {
            let node = layout_node(json, root.path("layout"), Viewports::Range)?;
            Some(ChartLayout::new(node).map_err(ReadError::Layout)?)
        }
    };
    Ok(Workspace {
        graph: graph(root, connection_2, saved_history(root)?)?,
        windows: first_window(layout),
        shells: BTreeMap::new(),
    })
}

/// A list of one window with key 0 holding `layout`, or none without a layout, as a file from
/// before version 5 opens.
fn first_window(layout: Option<ChartLayout>) -> Vec<SavedWindow> {
    layout
        .map(|layout| SavedWindow::new(0, Some(layout), Vec::new()))
        .into_iter()
        .collect()
}

/// A workspace of version 1, 2 or 3, which has one chart's `viewport` and `panes`. They differ
/// in how they read a connection and in the history: version 2 adds the kind of each
/// connection's edge (ADR 0042), since a version 1 reader would ignore that member and load a
/// feedback edge as a forward one, and version 3 adds the history (ADR 0045).
fn old_chart(
    root: &Object<'_>,
    connection: fn(&Json, String) -> Result<Connection, ReadError>,
    history: SavedHistory,
) -> Result<Workspace, ReadError> {
    let graph = graph(root, connection, history)?;
    let viewport = match root.get("viewport") {
        None | Some(Json::Null) => None,
        Some(json) => Some(viewport(json, root.path("viewport"))?),
    };
    let panes = match root.get("panes") {
        None | Some(Json::Null) => None,
        Some(_) => Some(PaneLayout::new(root.items("panes", pane)?).map_err(ReadError::Panes)?),
    };
    let layout = viewport.map(|viewport| {
        ChartLayout::single(Chart {
            viewport: Some(viewport),
            panes: panes.unwrap_or_default(),
            link: None,
            symbol: None,
        })
    });
    Ok(Workspace {
        graph,
        windows: first_window(layout),
        shells: BTreeMap::new(),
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
        nodes: root.items("nodes", node)?,
        connections: root.items("connections", connection)?,
        drawings: root.items("drawings", drawing)?,
        windows: BTreeSet::new(),
        charts: BTreeMap::new(),
        owners: BTreeMap::new(),
        layers: BTreeMap::new(),
        history,
    })
}

/// The `history` member, which versions 3 and later must have.
fn saved_history(root: &Object<'_>) -> Result<SavedHistory, ReadError> {
    let path = root.path("history");
    let Some(json) = root.get("history") else {
        return Err(ReadError::Field {
            path,
            expected: "an object",
        });
    };
    history(json, path)
}

fn node(json: &Json, path: String) -> Result<SavedNode, ReadError> {
    let node = Object::new(json, path)?;
    let id = node.field("id", "an unsigned integer", as_usize)?;
    let kind = node.field("kind", "a string", as_string)?;
    let bytes = match node.get("settings_msgpack") {
        Some(_) => node.field("settings_msgpack", "a string of hex digits", as_hex)?,
        None => node.field("settings", "an object of settings", settings_bytes)?,
    };
    Ok(SavedNode {
        id: NodeId::from_index(id),
        description: NodeDescription {
            kind,
            settings: bytes,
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

fn viewport(json: &Json, path: String) -> Result<Viewport, ReadError> {
    let fields = Object::new(json, path)?;
    let start = fields.field("start", "an integer of nanoseconds", as_i64)?;
    let end = fields.field("end", "an integer of nanoseconds", as_i64)?;
    let y = fields.field("y", Y_RANGE, y_range)?;
    let mut viewport =
        Viewport::new(Timestamp(start), Timestamp(end)).map_err(ReadError::Viewport)?;
    viewport.y = y;
    Ok(viewport)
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
    })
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
fn layout_node(json: &Json, path: String, viewports: Viewports) -> Result<LayoutNode, ReadError> {
    let node = Object::new(json, path)?;
    match (node.get("chart"), node.get("split")) {
        (Some(_), None) => chart(&node, viewports),
        (None, Some(_)) => split(&node, viewports),
        (None, None) | (Some(_), Some(_)) => Err(ReadError::Field {
            path: node.path,
            expected: LAYOUT_NODE,
        }),
    }
}

fn chart(node: &Object<'_>, viewports: Viewports) -> Result<LayoutNode, ReadError> {
    let id = ChartId(node.field("chart", "an unsigned integer", as_u64)?);
    let viewport = match (node.get("viewport"), viewports) {
        (Some(Json::Null), Viewports::RangeOrNull) => None,
        (Some(json), Viewports::Range | Viewports::RangeOrNull) => {
            Some(viewport(json, node.path("viewport"))?)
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
    let symbol = node.optional("symbol", "a string or null", as_string)?;
    let chart = Chart {
        viewport,
        panes,
        link: link.map(LinkGroup),
        symbol,
    };
    Ok(LayoutNode::Chart { id, chart })
}

fn split(node: &Object<'_>, viewports: Viewports) -> Result<LayoutNode, ReadError> {
    Ok(LayoutNode::Split(Split {
        id: SplitId(node.field("split", "an unsigned integer", as_u64)?),
        direction: node.field(
            "direction",
            r#""left-to-right" or "top-to-bottom""#,
            direction,
        )?,
        children: node.items("children", |json, path| split_child(json, path, viewports))?,
    }))
}

fn split_child(json: &Json, path: String, viewports: Viewports) -> Result<SplitChild, ReadError> {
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
        node: layout_node(node, child.path("node"), viewports)?,
    })
}

fn direction(json: &Json) -> Option<Direction> {
    match as_str(json)? {
        "left-to-right" => Some(Direction::LeftToRight),
        "top-to-bottom" => Some(Direction::TopToBottom),
        _ => None,
    }
}

fn history(json: &Json, path: String) -> Result<SavedHistory, ReadError> {
    let history = Object::new(json, path)?;
    Ok(SavedHistory {
        undo: history.items("undo", step)?,
        redo: history.items("redo", step)?,
    })
}

/// A step of the undo history: an array of edits.
fn step(json: &Json, path: String) -> Result<Vec<SavedEdit>, ReadError> {
    let Json::Array(edits) = json else {
        return Err(ReadError::Field {
            path,
            expected: "an array of edits",
        });
    };
    edits
        .iter()
        .enumerate()
        .map(|(i, edit)| saved_edit(edit, format!("{path}[{i}]")))
        .collect()
}

/// The kinds of edit a step of the undo history holds, as an error names them.
const EDIT_KINDS: &str = "one of remove, restore, replace, restart, connect, disconnect, \
    add-drawing, set-drawing and remove-drawing";

/// An edit of the undo history: an object whose `edit` member names the kind of edit, with
/// that kind's members beside it.
fn saved_edit(json: &Json, path: String) -> Result<SavedEdit, ReadError> {
    let edit = Object::new(json, path.clone())?;
    let node_id = |name: &str| {
        edit.field(name, "an unsigned integer", as_usize)
            .map(NodeId::from_index)
    };
    let drawing_id = || {
        edit.field("id", "an unsigned integer", as_u64)
            .map(DrawingId)
    };
    let kind = edit.field("edit", EDIT_KINDS, as_string)?;
    match kind.as_str() {
        "remove" => Ok(SavedEdit::Remove {
            node: node_id("node")?,
        }),
        "restore" => Ok(SavedEdit::Restore {
            node: node(json, path)?,
        }),
        "replace" => Ok(SavedEdit::Replace {
            node: node(json, path)?,
        }),
        "restart" => Ok(SavedEdit::Restart {
            node: node_id("node")?,
            nodes: edit.items("nodes", node)?,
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
            drawing: drawing(json, path)?,
        }),
        "set-drawing" => Ok(SavedEdit::SetDrawing {
            id: drawing_id()?,
            state: edit.field("state", "a string of hex digits", as_hex)?,
        }),
        "remove-drawing" => Ok(SavedEdit::RemoveDrawing { id: drawing_id()? }),
        _ => Err(ReadError::Field {
            path: edit.path("edit"),
            expected: EDIT_KINDS,
        }),
    }
}

fn drawing(json: &Json, path: String) -> Result<Drawing, ReadError> {
    let drawing = Object::new(json, path)?;
    Ok(Drawing {
        tool: drawing.field("tool", "a string", as_string)?,
        state: drawing.field("state", "a string of hex digits", as_hex)?,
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
        read: impl Fn(&Json, String) -> Result<T, ReadError>,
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
