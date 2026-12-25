//! The journal: what the host did to the graph and what the nodes that bring in outside data
//! returned, step by step, so a session can be replayed exactly (DESIGN §7).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::change::Change;
use crate::chart::{ChartId, ChartState, Owner, WindowId};
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::drawing::{Drawing, DrawingId};
use crate::graph::{AppEdit, InputPort, NodeError, NodeId, OutputPort, SavedHistory};
use crate::layer::{Hex, SettingsLayer};
use crate::series::{Series, SeriesId};

/// Everything a [`Graph`](crate::Graph) needs to repeat a run: its seed, and for each step the
/// host's edits, the time and the results of its [journaled](crate::Node::journaled) nodes.
///
/// Replaying it into an empty graph with the same seed, with
/// [`Graph::replay`](crate::Graph::replay), builds the same graph and gives the same outputs
/// without calling the journaled nodes. Every other node runs again and must give the same
/// answer, which the engine's determinism rules make sure of.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Journal {
    /// The graph's seed, which the replaying graph must be created with.
    pub seed: u64,
    /// One entry per [`step`](crate::Graph::step), oldest first.
    pub steps: Vec<JournalStep>,
}

/// One step of a [`Journal`].
#[derive(Clone, Debug, PartialEq)]
pub struct JournalStep {
    /// What the host did to the graph since the step before, in the order it did it.
    pub edits: Vec<HostEdit>,
    /// The time the step ran at.
    pub now: Timestamp,
    /// The journaled nodes that updated in this step, in the order they ran.
    pub entries: Vec<JournalEntry>,
}

/// Something the host did to the graph between steps. Only edits that succeeded are recorded.
///
/// Besides the edits that change the graph, the journal marks what the undo history needs to be
/// built again the same way: where groups start and end, which edits an undo or a redo made, and
/// where the history was set or cleared (ADR 0045).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEdit {
    /// [`Graph::add_node`](crate::Graph::add_node) or
    /// [`Graph::add_described`](crate::Graph::add_described) added a node.
    Add {
        /// The id the node got.
        node: NodeId,
        /// The node's description.
        description: NodeDescription,
    },
    /// [`Graph::replace`](crate::Graph::replace) put a new node in `node`'s place.
    Replace {
        /// The node replaced.
        node: NodeId,
        /// The new node's description.
        description: NodeDescription,
    },
    /// [`Graph::remove`](crate::Graph::remove) took `node` out of the graph. The layers scoped
    /// to it go first, by `RemoveLayer` edits, and then its owner, by a `SetOwner` edit, in the
    /// same group.
    Remove {
        /// The node removed.
        node: NodeId,
    },
    /// An [undo](crate::Graph::undo) or [redo](crate::Graph::redo) put removed `node` back, built
    /// from `description`. Its connections come back as `Connect` edits after it.
    Restore {
        /// The node put back.
        node: NodeId,
        /// The node's description.
        description: NodeDescription,
    },
    /// [`Graph::restart`](crate::Graph::restart) built `node` and every node downstream of it
    /// again from their descriptions. A replay works out the nodes downstream of `node` from its
    /// own graph, which has the recorded graph's wiring at that point.
    Restart {
        /// The node the restart started from.
        node: NodeId,
    },
    /// [`Graph::connect`](crate::Graph::connect) fed `from` into `to`.
    Connect {
        /// The output port.
        from: OutputPort,
        /// The input port.
        to: InputPort,
    },
    /// [`Graph::connect_feedback`](crate::Graph::connect_feedback) fed `from` into `to` over a
    /// feedback edge, which hands on the changes of one step at the start of the next.
    ConnectFeedback {
        /// The output port.
        from: OutputPort,
        /// The input port.
        to: InputPort,
    },
    /// [`Graph::disconnect`](crate::Graph::disconnect) removed the connection into `input`, of
    /// either kind.
    Disconnect {
        /// The input port.
        input: InputPort,
    },
    /// [`Graph::connect_view`](crate::Graph::connect_view) fed `from` into `to` over a view wire,
    /// in place of the view wire that was there. It is in no step of the undo history.
    ///
    /// The journal has no edit for a view wire that gives way to a wire of the user's or that no
    /// longer fits: a replay of the edit that took it away takes it away again.
    ConnectView {
        /// The output port.
        from: OutputPort,
        /// The input port.
        to: InputPort,
    },
    /// [`Graph::disconnect_view`](crate::Graph::disconnect_view) removed the view wire into
    /// `input`. It is in no step of the undo history.
    DisconnectView {
        /// The input port.
        input: InputPort,
    },
    /// [`Graph::wake`](crate::Graph::wake) asked `node` to update.
    Wake {
        /// The node woken.
        node: NodeId,
    },
    /// [`Graph::add_drawing`](crate::Graph::add_drawing) added a drawing, or an undo or a redo
    /// put a removed one back.
    AddDrawing {
        /// The drawing's id.
        id: DrawingId,
        /// The drawing.
        drawing: Drawing,
    },
    /// [`Graph::set_drawing_state`](crate::Graph::set_drawing_state) gave drawing `id` a new
    /// state.
    SetDrawing {
        /// The drawing.
        id: DrawingId,
        /// Its new state.
        state: Vec<u8>,
    },
    /// [`Graph::remove_drawing`](crate::Graph::remove_drawing) took drawing `id` off the chart.
    RemoveDrawing {
        /// The drawing removed.
        id: DrawingId,
    },
    /// [`Graph::add_window`](crate::Graph::add_window) added a window, or an undo or a redo put
    /// a removed one back.
    AddWindow {
        /// The window.
        id: WindowId,
    },
    /// [`Graph::remove_window`](crate::Graph::remove_window) removed a window with no charts
    /// and no nodes, series or layers it owns left. The removes of its charts, nodes, series
    /// and layers come before it.
    RemoveWindow {
        /// The window.
        id: WindowId,
    },
    /// [`Graph::add_chart`](crate::Graph::add_chart) added a chart, or an undo or a redo put a
    /// removed one back.
    AddChart {
        /// The chart's id.
        id: ChartId,
        /// What the graph keeps of it.
        chart: ChartState,
    },
    /// [`Graph::set_chart_symbol`](crate::Graph::set_chart_symbol),
    /// [`set_chart_timeframe`](crate::Graph::set_chart_timeframe) or
    /// [`move_chart`](crate::Graph::move_chart) changed chart `id`.
    SetChart {
        /// The chart.
        id: ChartId,
        /// Its symbol, timeframe and window after the edit.
        chart: ChartState,
    },
    /// [`Graph::remove_chart`](crate::Graph::remove_chart) removed chart `id`. The removes of
    /// the series and nodes it owned and of its layers, and the edits that took it out of other
    /// series' placements, come before it.
    RemoveChart {
        /// The chart removed.
        id: ChartId,
    },
    /// [`Graph::set_owner`](crate::Graph::set_owner) gave `node` an owner or took it away, or
    /// [`Graph::add_owned`](crate::Graph::add_owned) gave a node its owner right after its add.
    SetOwner {
        /// The node.
        node: NodeId,
        /// Its owner after the edit, or `None` for none.
        owner: Option<Owner>,
    },
    /// [`Graph::set_layer`](crate::Graph::set_layer) set the settings layer under `key`, or an
    /// undo or a redo put one back.
    SetLayer {
        /// The layer's key.
        key: Vec<u8>,
        /// The layer.
        layer: SettingsLayer,
    },
    /// [`Graph::remove_layer`](crate::Graph::remove_layer) removed the settings layer under
    /// `key`, or a remove of its chart, window or node took it.
    RemoveLayer {
        /// The layer's key.
        key: Vec<u8>,
    },
    /// [`Graph::app_edit`](crate::Graph::app_edit) recorded an app edit, or an undo, a redo or
    /// an abandon handed one to the app. The graph keeps it only in its history.
    App(AppEdit),
    /// [`Graph::add_series`](crate::Graph::add_series) added a series, or an undo or a redo put
    /// a removed one back.
    AddSeries {
        /// The series' id.
        id: SeriesId,
        /// Its position in the order the panes draw the series: the number of series for an
        /// add, and where it was for an undo of a remove.
        at: usize,
        /// The series, boxed so that every edit stays small: a replay's error holds one.
        series: Box<Series>,
    },
    /// [`Graph::set_series`](crate::Graph::set_series) changed series `id`, or a removal of a
    /// chart took the chart out of its placements.
    SetSeries {
        /// The series.
        id: SeriesId,
        /// The series after the edit, boxed as in `AddSeries`.
        series: Box<Series>,
    },
    /// [`Graph::remove_series`](crate::Graph::remove_series) took series `id` out of the graph.
    /// The removes of its settings layers come before it.
    RemoveSeries {
        /// The series removed.
        id: SeriesId,
    },
    /// [`Graph::move_series`](crate::Graph::move_series) moved series `id` to position `to`.
    MoveSeries {
        /// The series.
        id: SeriesId,
        /// Its position after the edit.
        to: usize,
    },
    /// [`Graph::load_older`](crate::Graph::load_older) asked source `node` for its rows from
    /// `from` up to its first row.
    LoadOlder {
        /// The source asked.
        node: NodeId,
        /// The earliest time wanted.
        from: Timestamp,
    },
    /// [`Graph::load`](crate::Graph::load) left id `node` empty: its node was removed before
    /// the graph was saved, the factory couldn't build it, or the loaded undo history puts it
    /// back.
    Reserve {
        /// The id left empty.
        node: NodeId,
    },
    /// [`Graph::begin_group`](crate::Graph::begin_group) or
    /// [`Graph::begin_group_with_label`](crate::Graph::begin_group_with_label) started a group.
    BeginGroup {
        /// The short label the host gave the group, if any (#511).
        label: Option<String>,
    },
    /// [`Graph::reopen_step`](crate::Graph::reopen_step) reopened the latest undo step as a
    /// group.
    ReopenStep {
        /// The node the step added or removed.
        node: NodeId,
    },
    /// [`Graph::end_group`](crate::Graph::end_group) ended the latest group started.
    EndGroup,
    /// [`Graph::abandon_group`](crate::Graph::abandon_group) took back the edits of the
    /// innermost group by making `edits`, kept nothing of them to redo, and ended the group.
    AbandonGroup {
        /// The edits the abandon made, in order, of the same kinds as an `Undo`'s.
        edits: Vec<HostEdit>,
    },
    /// [`Graph::undo`](crate::Graph::undo) took back the latest step by making `edits`.
    Undo {
        /// The edits the undo made, in order. None of them is an `Add`, a `Wake`, a `Reserve`
        /// or one of these markers.
        edits: Vec<HostEdit>,
    },
    /// [`Graph::redo`](crate::Graph::redo) made the latest undone step again by making `edits`.
    Redo {
        /// The edits the redo made, in order, of the same kinds as an `Undo`'s.
        edits: Vec<HostEdit>,
    },
    /// The undo history was replaced by `history`. A [load](crate::Graph::load) sets the
    /// history the graph was saved with, or an empty one if it dropped it, and an undo that
    /// finds the history doesn't match the graph sets an empty one, as does
    /// [`Graph::check_history`](crate::Graph::check_history) when it drops the history.
    SetHistory {
        /// The history, which is empty when it was cleared.
        history: SavedHistory,
    },
}

impl HostEdit {
    /// Whether an undo or a redo can make this edit: whether it is one of the edits that take
    /// another back. An undo never adds a node or reserves an id, a view wire is in no step, a
    /// wake and a request for older rows have nothing to take back, and the marks of the undo
    /// history are no edits of the graph.
    pub(crate) fn is_undoable(&self) -> bool {
        match self {
            Self::Replace { .. }
            | Self::Remove { .. }
            | Self::Restore { .. }
            | Self::Restart { .. }
            | Self::Connect { .. }
            | Self::ConnectFeedback { .. }
            | Self::Disconnect { .. }
            | Self::AddDrawing { .. }
            | Self::SetDrawing { .. }
            | Self::RemoveDrawing { .. }
            | Self::AddWindow { .. }
            | Self::RemoveWindow { .. }
            | Self::AddChart { .. }
            | Self::SetChart { .. }
            | Self::RemoveChart { .. }
            | Self::SetOwner { .. }
            | Self::SetLayer { .. }
            | Self::RemoveLayer { .. }
            | Self::App(_)
            | Self::AddSeries { .. }
            | Self::SetSeries { .. }
            | Self::RemoveSeries { .. }
            | Self::MoveSeries { .. } => true,
            Self::Add { .. }
            | Self::ConnectView { .. }
            | Self::DisconnectView { .. }
            | Self::Wake { .. }
            | Self::LoadOlder { .. }
            | Self::Reserve { .. }
            | Self::BeginGroup { .. }
            | Self::ReopenStep { .. }
            | Self::EndGroup
            | Self::AbandonGroup { .. }
            | Self::Undo { .. }
            | Self::Redo { .. }
            | Self::SetHistory { .. } => false,
        }
    }
}

impl fmt::Display for HostEdit {
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of edit")]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Add { node, description } => {
                write!(f, "add {node} of kind {}", description.kind)
            }
            Self::Replace { node, description } => {
                write!(f, "replace {node} with a node of kind {}", description.kind)
            }
            Self::Remove { node } => write!(f, "remove {node}"),
            Self::Restore { node, description } => {
                write!(f, "put {node} back as a node of kind {}", description.kind)
            }
            Self::Restart { node } => write!(f, "restart {node} and the nodes downstream of it"),
            Self::Connect { from, to } => write!(f, "feed {from} into {to}"),
            Self::ConnectFeedback { from, to } => {
                write!(f, "feed {from} back into {to} one step later")
            }
            Self::Disconnect { input } => write!(f, "disconnect {input}"),
            Self::ConnectView { from, to } => write!(f, "show {from} in {to}"),
            Self::DisconnectView { input } => write!(f, "show nothing in {input}"),
            Self::Wake { node } => write!(f, "wake {node}"),
            Self::AddDrawing { id, drawing } => {
                write!(f, "add {id}, made with the tool {}", drawing.tool)
            }
            Self::SetDrawing { id, .. } => write!(f, "change the state of {id}"),
            Self::RemoveDrawing { id } => write!(f, "remove {id}"),
            Self::AddWindow { id } => write!(f, "add {id}"),
            Self::RemoveWindow { id } => write!(f, "remove {id}"),
            Self::AddChart { id, chart } => write!(f, "add {id}, showing {chart}"),
            Self::SetChart { id, chart } => write!(f, "set {id} to show {chart}"),
            Self::RemoveChart { id } => write!(f, "remove {id}"),
            Self::SetOwner {
                node,
                owner: Some(owner),
            } => write!(f, "give {node} to {owner}"),
            Self::SetOwner { node, owner: None } => write!(f, "leave {node} with no owner"),
            Self::SetLayer { key, layer } => {
                write!(f, "set the settings layer {} {layer}", Hex(key))
            }
            Self::RemoveLayer { key } => write!(f, "remove the settings layer {}", Hex(key)),
            Self::App(edit) => write!(f, "record an app edit of {} bytes", edit.apply.len()),
            Self::AddSeries { id, at, series } => {
                write!(f, "add {id} of kind {} at position {at}", series.kind)
            }
            Self::SetSeries { id, .. } => write!(f, "change {id}"),
            Self::RemoveSeries { id } => write!(f, "remove {id}"),
            Self::MoveSeries { id, to } => write!(f, "move {id} to position {to}"),
            Self::LoadOlder { node, from } => {
                write!(f, "ask {node} for rows from time {}", from.0)
            }
            Self::Reserve { node } => write!(f, "leave {node} empty"),
            Self::BeginGroup { label: Some(label) } => {
                write!(f, "start a group of edits: {label}")
            }
            Self::BeginGroup { label: None } => write!(f, "start a group of edits"),
            Self::ReopenStep { node } => {
                write!(f, "reopen the step that added or removed {node}")
            }
            Self::EndGroup => write!(f, "end a group of edits"),
            Self::AbandonGroup { .. } => write!(f, "take back a group of edits and end it"),
            Self::Undo { .. } => write!(f, "undo the latest step"),
            Self::Redo { .. } => write!(f, "redo the latest step undone"),
            Self::SetHistory { history } => write!(
                f,
                "set the undo history to {} steps to undo and {} to redo",
                history.undo.len(),
                history.redo.len()
            ),
        }
    }
}

/// What one journaled node returned in one step.
#[derive(Clone, Debug, PartialEq)]
pub struct JournalEntry {
    /// The node.
    pub node: NodeId,
    /// Its changes per output port, or its error.
    pub result: Result<Vec<Vec<Change>>, NodeError>,
}

impl Journal {
    /// An empty journal for a graph seeded with `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            steps: Vec::new(),
        }
    }
}

impl JournalStep {
    /// What `node` returned in this step, if it updated.
    pub(crate) fn result_of(&self, node: NodeId) -> Option<&Result<Vec<Vec<Change>>, NodeError>> {
        self.entries
            .iter()
            .find(|entry| entry.node == node)
            .map(|entry| &entry.result)
    }
}
