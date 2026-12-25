//! A graph in the form a workspace stores it, and rebuilding a graph from that form (#128).
//!
//! A saved graph holds what a replay needs to build the graph again: the seed, each node's id
//! and description, the connections, the drawings, the windows, the charts and the series. It
//! holds no outputs, so a loaded graph starts over and its sources bring their data in again.
//! The node ids stay as they were, because each node's random numbers are seeded from its id
//! (DESIGN §7), and the app refers to nodes by id.
//!
//! It also holds the undo history, so the user can undo the edits made before the save
//! (ADR 0045). A load puts the history back only if the graph loaded whole and the history
//! fits it.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use super::wiring::{self, Connection, Edge};
use super::{AppEdit, ConnectError, Graph, InputPort, NodeError, NodeId};
use crate::chart::{ChartId, ChartState, MAX_CHART_ID, MAX_WINDOW_ID, Owner, WindowId};
use crate::description::{NodeDescription, NodeFactory};
use crate::drawing::{Drawing, DrawingId, DrawingPlacement};
use crate::journal::HostEdit;
use crate::layer::{LayerScope, SettingsLayer};
use crate::series::{MAX_SERIES_ID, Placement, Series, SeriesId};

/// A graph as a workspace stores it: what [`Graph::load`] needs to build it again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedGraph {
    /// The graph's seed, which seeds each node's random numbers.
    pub seed: u64,
    /// The nodes, in ascending order of id. The ids of removed nodes are missing, and a load
    /// hands out the ids after the highest one saved again, so a node added after a load can
    /// get the id of a node removed before the save.
    pub nodes: Vec<SavedNode>,
    /// The connections, in the order to make them.
    pub connections: Vec<Connection>,
    /// The drawings, in the order they are drawn. Their ids aren't saved: a load numbers them
    /// again from 0 in this order. The history names drawings by these numbers, and a drawing
    /// it puts back that the graph doesn't have gets a number after them (ADR 0045). Each is on
    /// a chart of [`charts`](Self::charts): a load drops one whose chart isn't.
    pub drawings: Vec<Drawing>,
    /// The windows the host added (ADR 0062).
    pub windows: BTreeSet<WindowId>,
    /// The charts, by id. Unlike drawings, they keep their ids, since the app names charts by
    /// them. A load hands out the ids after the highest one saved or named by the history.
    pub charts: BTreeMap<ChartId, ChartState>,
    /// Each node's owner, for the nodes that have one: a chart or a window of the saved graph.
    pub owners: BTreeMap<NodeId, Owner>,
    /// The settings layers, by key, each scoped to the workspace or to a saved chart, window or
    /// node.
    pub layers: BTreeMap<Vec<u8>, SettingsLayer>,
    /// The series, in the order the panes draw them (ADR 0065). They keep their ids, since hit
    /// targets and the app name series by them. A load hands out the ids after the highest one
    /// saved or named by the history.
    pub series: Vec<SavedSeries>,
    /// The undo history.
    pub history: SavedHistory,
}

/// An undo history as a workspace stores it: the steps that take back each edit, and those
/// that make each undone step again.
///
/// It doesn't keep the ports each node it puts back declared, as the live history does, so
/// an undo of a loaded step can't check that the factory built the node with the ports it had
/// before the save. It relies on the factory building the same node from a description, as a
/// replay does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedHistory {
    /// The steps to undo, in order, the latest step last.
    pub undo: Vec<SavedStep>,
    /// The steps to redo, in order, the latest undone step last.
    pub redo: Vec<SavedStep>,
}

/// One step of a [`SavedHistory`]: the edits that walk it and its optional group label (#511).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedStep {
    /// The edits that take the step back, for a step to undo, or make it again, for a step
    /// to redo, in order.
    pub edits: Vec<SavedEdit>,
    /// The label the host gave the group this step came from, if any.
    pub label: Option<String>,
}

/// An edit in a step of a [`SavedHistory`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedEdit {
    /// Take `node` out of the graph.
    Remove {
        /// The node.
        node: NodeId,
    },
    /// Put a removed node back.
    Restore {
        /// The node's id and how to build it.
        node: SavedNode,
    },
    /// Put a new node in the place of the node with the same id.
    Replace {
        /// The new node's id and how to build it.
        node: SavedNode,
    },
    /// Build `node` and every node downstream of it again.
    Restart {
        /// The node the restart starts from.
        node: NodeId,
        /// The nodes it builds again, `node` among them, in order of id.
        nodes: Vec<SavedNode>,
    },
    /// Make a connection.
    Connect(Connection),
    /// Remove the connection into `input`.
    Disconnect {
        /// The input port.
        input: InputPort,
    },
    /// Put a removed drawing back.
    AddDrawing {
        /// The drawing's id.
        id: DrawingId,
        /// The drawing.
        drawing: Drawing,
    },
    /// Give drawing `id` the state `state`.
    SetDrawing {
        /// The drawing.
        id: DrawingId,
        /// Its state.
        state: Vec<u8>,
    },
    /// Take drawing `id` off the chart.
    RemoveDrawing {
        /// The drawing.
        id: DrawingId,
    },
    /// Put a removed window back.
    AddWindow {
        /// The window.
        id: WindowId,
    },
    /// Remove window `id`, whose charts and nodes the edits before have removed.
    RemoveWindow {
        /// The window.
        id: WindowId,
    },
    /// Put a removed chart back.
    AddChart {
        /// The chart's id.
        id: ChartId,
        /// What the graph keeps of it.
        chart: ChartState,
    },
    /// Give chart `id` another symbol, timeframe or window.
    SetChart {
        /// The chart.
        id: ChartId,
        /// Its symbol, timeframe and window.
        chart: ChartState,
    },
    /// Remove chart `id`, whose nodes the edits before have removed.
    RemoveChart {
        /// The chart.
        id: ChartId,
    },
    /// Give `node` the owner `owner`, or none.
    SetOwner {
        /// The node.
        node: NodeId,
        /// Its owner, or `None` for none.
        owner: Option<Owner>,
    },
    /// Set the settings layer under `key`, or put it back.
    SetLayer {
        /// The layer's key.
        key: Vec<u8>,
        /// The layer.
        layer: SettingsLayer,
    },
    /// Remove the settings layer under `key`.
    RemoveLayer {
        /// The layer's key.
        key: Vec<u8>,
    },
    /// An app edit. An undo or a redo hands its `apply` to the app.
    App(AppEdit),
    /// Put a removed series back at position `at` in the order.
    AddSeries {
        /// The series' id.
        id: SeriesId,
        /// Its position in the order the panes draw the series.
        at: usize,
        /// The series.
        series: Series,
    },
    /// Give series `id` the kind, settings, bound outputs, owner and placements of `series`.
    SetSeries {
        /// The series.
        id: SeriesId,
        /// What it becomes.
        series: Series,
    },
    /// Take series `id` out of the graph.
    RemoveSeries {
        /// The series.
        id: SeriesId,
    },
    /// Move series `id` to position `to` in the order.
    MoveSeries {
        /// The series.
        id: SeriesId,
        /// Its position after the edit.
        to: usize,
    },
}

/// A series of a [`SavedGraph`], with its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSeries {
    /// The series' id, which it gets again when it is loaded.
    pub id: SeriesId,
    /// The series.
    pub series: Series,
}

/// A node of a [`SavedGraph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedNode {
    /// The node's id, which it gets again when it is loaded.
    pub id: NodeId,
    /// How the host's factory builds it.
    pub description: NodeDescription,
}

/// A graph [`Graph::load`] built, with the nodes and connections it couldn't put in it.
#[derive(Debug)]
pub struct Loaded {
    /// The graph, with every node the factory built and every connection that fits them.
    pub graph: Graph,
    /// The nodes the factory couldn't build, such as those whose plugin isn't installed. Their
    /// ids stay empty in the graph, so no other node gets them.
    pub unbuilt: Vec<Unbuilt>,
    /// The connections that couldn't be made, in the order they were saved. A connection to or
    /// from an unbuilt node is among them, and so is one the graph refuses between two built
    /// nodes, such as one whose types no longer fit after a plugin changed, including the types
    /// its source derives from what feeds it.
    pub unconnected: Vec<Unconnected>,
    /// Why the load dropped the saved undo history or some of its steps, or `None` if it kept it
    /// whole or there was none. The load checks the whole saved history, cutting the steps that
    /// don't fit the graph ([`HistoryDropped::Mismatched`]), then trims a history longer than
    /// the graph's [undo limit](Graph::set_undo_limit) to its latest steps, which doesn't count
    /// as dropped. A kind the factory knows no settings version of
    /// ([`NodeFactory::settings_version`] gives `None`) skips the settings version check.
    pub history_dropped: Option<HistoryDropped>,
    /// The placements the load dropped because their chart wasn't saved, in the order of the
    /// saved series and of each series' placements (ADR 0065). The series stays with its other
    /// placements, or none.
    pub unplaced: Vec<Unplaced>,
    /// The drawings the load dropped because their chart wasn't saved, in drawing order
    /// (#421). The others keep their order and are numbered from 0 without them.
    pub dropped_drawings: Vec<DroppedDrawing>,
}

/// A drawing a load dropped because its chart or its pane is gone (#421).
///
/// [`Graph::load`] drops a drawing whose chart wasn't saved. The graph keeps pane ids without
/// reading them, so a host drops the drawings on a pane its chart's layout doesn't have before it
/// loads, with [`SavedGraph::take_drawings`], as it does the placements of series ([`Unplaced`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DroppedDrawing {
    /// The drawing as it was saved.
    pub drawing: Drawing,
    /// Whether its chart or its pane is gone.
    pub missing: Missing,
}

impl fmt::Display for DroppedDrawing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let DrawingPlacement { chart, pane, .. } = self.drawing.placement;
        let gone = match self.missing {
            Missing::Chart => "which is gone",
            Missing::Pane => "which has no such pane",
        };
        write!(
            f,
            "a drawing made with the tool {} was on pane {} of {chart}, {gone}",
            self.drawing.tool, pane.0
        )
    }
}

/// A placement a load dropped because its chart or its pane is gone (ADR 0065, ADR 0066).
///
/// [`Graph::load`] drops a placement whose chart wasn't saved. The graph keeps pane ids without
/// reading them, so it can't tell a pane that is gone: the host drops those against the panes
/// of the charts' layouts before it loads, which name the graph's charts from `workspace.json`
/// version 7 on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unplaced {
    /// The series it was a placement of.
    pub series: SeriesId,
    /// The placement it dropped.
    pub placement: Placement,
    /// Whether its chart or its pane is gone.
    pub missing: Missing,
}

/// What an [`Unplaced`] placement was on that is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// The chart.
    Chart,
    /// The pane, of a chart that is there.
    Pane,
}

impl fmt::Display for Unplaced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Placement { chart, pane, .. } = self.placement;
        let gone = match self.missing {
            Missing::Chart => "which is gone",
            Missing::Pane => "which has no such pane",
        };
        write!(
            f,
            "{} was on pane {} of {chart}, {gone}",
            self.series, pane.0
        )
    }
}

/// Why [`Graph::load`] or [`Graph::check_history`] dropped an undo history, or some of its
/// steps (ADR 0045, ADR 0062).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryDropped {
    /// A node wasn't built or a connection wasn't made, and the history may undo an edit of
    /// them.
    Incomplete,
    /// An edit names a node, drawing, chart, window, series or settings layer the graph doesn't
    /// have, or puts back one it has, or it names an id above its bound, such as a node id
    /// above [`MAX_LOADED_ID`]. The load cuts the step with that edit and every step past it,
    /// in the order an undo or a redo would run them, and keeps the steps before it: each stack
    /// keeps the steps from its latest end that fit.
    Mismatched {
        /// How many of the oldest steps to undo were cut.
        undo: usize,
        /// How many of the last steps to redo were cut.
        redo: usize,
    },
    /// A description in the history was resolved for another settings version than the one
    /// the factory builds its kind at now, so an undo would build a node from settings the
    /// plugin no longer reads that way. It names the first such description only, though
    /// others may name other plugins.
    SettingsVersion {
        /// The description's kind.
        kind: String,
        /// The settings version the history's description names.
        saved: u32,
        /// The settings version the factory builds `kind` at.
        installed: u32,
    },
}

/// A count of steps, which displays as "1 step" or "2 steps".
struct Steps(usize);

impl fmt::Display for Steps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            1 => write!(f, "1 step"),
            count => write!(f, "{count} steps"),
        }
    }
}

impl fmt::Display for HistoryDropped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Incomplete => write!(
                f,
                "the undo history was dropped, because a node wasn't built or a connection \
                 wasn't made"
            ),
            Self::Mismatched { undo, redo } => write!(
                f,
                "the load cut {} to undo and {} to redo from the undo history, because they \
                 don't match the graph",
                Steps(*undo),
                Steps(*redo)
            ),
            Self::SettingsVersion {
                kind,
                saved,
                installed,
            } => write!(
                f,
                "the undo history was dropped, because it names settings version {saved} of \
                 {kind}, which is at version {installed} now"
            ),
        }
    }
}

/// A node [`Graph::load`] couldn't build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unbuilt {
    /// The node as it was saved.
    pub node: SavedNode,
    /// Its saved owner, which [`SavedGraph::keep_unbuilt`] keeps.
    pub owner: Option<Owner>,
    /// The saved settings layers scoped to it, by key, which [`SavedGraph::keep_unbuilt`]
    /// keeps.
    pub layers: BTreeMap<Vec<u8>, SettingsLayer>,
    /// What the factory reported.
    pub error: NodeError,
}

/// A connection [`Graph::load`] couldn't make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unconnected {
    /// The connection as it was saved.
    pub connection: Connection,
    /// Why the graph refused it.
    pub error: ConnectError,
}

/// Why [`Graph::load`] refused a saved graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// A node's id isn't above the id of the node before it, so two nodes share an id or the
    /// nodes are out of order.
    IdsOutOfOrder {
        /// The node's id.
        node: NodeId,
    },
    /// A node's id is above [`MAX_LOADED_ID`].
    IdTooHigh {
        /// The node's id.
        node: NodeId,
    },
    /// A chart's id isn't below [`MAX_CHART_ID`].
    ChartIdTooHigh {
        /// The chart.
        chart: ChartId,
    },
    /// A window's id isn't below [`MAX_WINDOW_ID`].
    WindowIdTooHigh {
        /// The window.
        window: WindowId,
    },
    /// A chart is in a window the saved graph doesn't have.
    NoSuchWindow {
        /// The chart.
        chart: ChartId,
        /// The window it names.
        window: WindowId,
    },
    /// An owner is saved for a node the saved graph doesn't have.
    OwnerOfNoNode {
        /// The node.
        node: NodeId,
    },
    /// A node is owned by a chart, a window or a node the saved graph doesn't have.
    NoSuchOwner {
        /// The node.
        node: NodeId,
        /// The owner it names.
        owner: Owner,
    },
    /// A node that owns this one is itself owned by a node (ADR 0098).
    NestedOwner {
        /// The node.
        node: NodeId,
    },
    /// A settings layer is saved under an empty key.
    EmptyLayerKey,
    /// A settings layer is scoped to a chart, a window or a node the saved graph doesn't have.
    NoSuchScope {
        /// The scope it names.
        scope: LayerScope,
    },
    /// A series' id isn't below [`MAX_SERIES_ID`].
    SeriesIdTooHigh {
        /// The series.
        series: SeriesId,
    },
    /// Two series are saved with the same id.
    SeriesIdTwice {
        /// The id.
        series: SeriesId,
    },
    /// A series is owned by a chart or a window the saved graph doesn't have.
    NoSuchSeriesOwner {
        /// The series.
        series: SeriesId,
        /// The owner it names.
        owner: Owner,
    },
}

/// The highest node id [`Graph::load`] takes. A load fills the ids below a node's with empty
/// slots of a few hundred bytes each, and journals each one, so a file naming node 10^12 would
/// need terabytes. At 2^16 the slots take some tens of megabytes at most. Ids count every node
/// a graph has ever had, and a session adds hundreds, so 65,536 leaves plenty of room.
pub const MAX_LOADED_ID: usize = 1 << 16;

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IdsOutOfOrder { node } => write!(
                f,
                "{node} comes after a node with the same or a higher id; ids must ascend"
            ),
            Self::IdTooHigh { node } => {
                write!(
                    f,
                    "{node} is above the highest id a load takes, {MAX_LOADED_ID}"
                )
            }
            Self::ChartIdTooHigh { chart } => {
                write!(
                    f,
                    "{chart} isn't below the bound on chart ids, {MAX_CHART_ID}"
                )
            }
            Self::WindowIdTooHigh { window } => {
                write!(
                    f,
                    "{window} isn't below the bound on window ids, {MAX_WINDOW_ID}"
                )
            }
            Self::NoSuchWindow { chart, window } => {
                write!(f, "{chart} is in {window}, which wasn't saved")
            }
            Self::OwnerOfNoNode { node } => {
                write!(f, "an owner is saved for {node}, which wasn't saved")
            }
            Self::NoSuchOwner { node, owner } => {
                write!(f, "{node} is owned by {owner}, which wasn't saved")
            }
            Self::NestedOwner { node } => {
                write!(f, "{node} is owned by a node that a node owns")
            }
            Self::EmptyLayerKey => write!(f, "a settings layer is saved under an empty key"),
            Self::NoSuchScope { scope } => {
                write!(
                    f,
                    "a settings layer is scoped to {scope}, which wasn't saved"
                )
            }
            Self::SeriesIdTooHigh { series } => {
                write!(
                    f,
                    "{series} isn't below the bound on series ids, {MAX_SERIES_ID}"
                )
            }
            Self::SeriesIdTwice { series } => write!(f, "{series} is saved twice"),
            Self::NoSuchSeriesOwner { series, owner } => {
                write!(f, "{series} is owned by {owner}, which wasn't saved")
            }
        }
    }
}

impl core::error::Error for LoadError {}

impl Graph {
    /// The graph as a workspace stores it: its seed, its nodes' ids and descriptions, the user's
    /// connections with their kinds of edge, by input port, its drawings, in drawing order, its
    /// windows and charts, its series in their order, and its undo history, where an open group's
    /// edits so far are the latest step.
    #[must_use]
    pub fn save(&self) -> SavedGraph {
        let nodes = self
            .ports
            .iter()
            .enumerate()
            .filter_map(|(id, ports)| {
                Some(SavedNode {
                    id: NodeId(id),
                    description: ports.description.clone()?,
                })
            })
            .collect();
        let connections = self.live_connections();
        let history = self.saved_history();
        let numbers = self.saved_drawing_ids(&history);
        SavedGraph {
            seed: self.journal.seed,
            nodes,
            connections,
            drawings: self.drawings.values().cloned().collect(),
            windows: self.windows.iter().copied().collect(),
            charts: self
                .charts
                .iter()
                .map(|(&id, chart)| (id, chart.clone()))
                .collect(),
            owners: self
                .owners
                .iter()
                .map(|(&node, &owner)| (node, owner))
                .collect(),
            layers: self
                .layers
                .iter()
                .map(|(key, layer)| (key.clone(), layer.clone()))
                .collect(),
            series: self
                .series_in_order()
                .map(|(id, series)| SavedSeries {
                    id,
                    series: series.clone(),
                })
                .collect(),
            history: history.with_drawings_numbered(&numbers),
        }
    }

    /// The user's connections, by input port. View wires aren't saved, and a migration leaves them
    /// to [`connect_view`](Self::connect_view).
    pub(super) fn live_connections(&self) -> Vec<Connection> {
        self.ports
            .iter()
            .enumerate()
            .flat_map(|(id, ports)| {
                (0..ports.sources.len()).filter_map(move |port| {
                    wiring::connection_into(&self.ports, NodeId(id).input(port))
                        .filter(|wire| wire.edge.is_users())
                })
            })
            .collect()
    }

    /// The id each drawing the graph has or `history` names gets in a saved graph: the
    /// drawings the graph has are numbered from 0 in drawing order, as a load numbers them,
    /// and the ones only the history names follow in the same order.
    ///
    /// Numbering the history's drawings after the graph's keeps each id the history names apart
    /// from the graph's. It moves a drawing an undo puts back after a reload above the drawings
    /// saved with the graph, since a load has no ids between theirs to give it.
    fn saved_drawing_ids(&self, history: &SavedHistory) -> BTreeMap<DrawingId, DrawingId> {
        let only_in_history: BTreeSet<DrawingId> = history
            .drawing_ids()
            .filter(|id| !self.drawings.contains_key(id))
            .collect();
        self.drawings
            .keys()
            .copied()
            .chain(only_in_history)
            .zip((0..).map(DrawingId))
            .collect()
    }

    /// Builds the graph `saved` describes, with `factory` building each node.
    ///
    /// Each node gets its saved id. A node the factory fails to build, such as one whose
    /// plugin isn't installed, leaves its id empty, and the rest of the graph loads without
    /// it. A connection the graph refuses, such as one to an unbuilt node or one that no longer
    /// fits what its source derives, is reported too. The connections into a node are made
    /// before those out of it, so each output has its derived schema
    /// ([`output_schema`](Self::output_schema)) by the time a connection relies on it, and the
    /// loaded graph has nothing for [`take_dropped`](Self::take_dropped).
    /// [`SavedGraph::keep_unbuilt`] puts the unbuilt nodes and their connections back when the
    /// graph is saved again, so loading without a plugin and saving doesn't lose its nodes.
    ///
    /// The windows are added first, then the charts with their saved ids, then the drawings in
    /// their saved order, numbered from 0, then the owners, then the series in their saved order
    /// with their saved ids, then the settings layers. The graph keeps a drawing without reading
    /// it, so one whose tool the app doesn't have is loaded too, and saved again with the graph.
    /// A drawing on a chart that wasn't saved is dropped and reported in
    /// [`Loaded::dropped_drawings`], as [`SavedGraph::take_drawings`] takes it, so the history
    /// keeps naming the other drawings by their numbers and doesn't fit if it names the dropped
    /// one. A node the factory couldn't build keeps its owner and its layers in
    /// [`Unbuilt`]. A series keeps its kind without the graph reading it, so one whose kind the
    /// app doesn't have is loaded too, and a series bound to an output of an unbuilt node has
    /// no rows on that input. A placement on a chart that wasn't saved is dropped and reported
    /// in [`Loaded::unplaced`], and the series loads with the rest of its placements.
    ///
    /// The graph gets the saved [undo history](Self::undo), so the edits made before the save
    /// can be undone, unless the load drops it ([`Loaded::history_dropped`]). The load itself
    /// can't be undone, and nor can the edits of a [repair](Self::begin_repair) the host makes
    /// right after it. A replay from an empty graph with the same seed builds the graph and
    /// its history again.
    ///
    /// # Errors
    ///
    /// [`LoadError::IdsOutOfOrder`] if the nodes' ids don't ascend, and
    /// [`LoadError::IdTooHigh`] if one is above [`MAX_LOADED_ID`],
    /// [`LoadError::WindowIdTooHigh`] and [`LoadError::ChartIdTooHigh`] if a window's or a
    /// chart's id isn't below [`MAX_WINDOW_ID`] or [`MAX_CHART_ID`],
    /// [`LoadError::NoSuchWindow`] if a chart is in a window that wasn't saved,
    /// [`LoadError::OwnerOfNoNode`] if an owner is saved for a node that wasn't,
    /// [`LoadError::NoSuchOwner`] if a node's owner wasn't saved,
    /// [`LoadError::NestedOwner`] if a node's owner is itself owned by a node,
    /// [`LoadError::EmptyLayerKey`] if a settings layer's key is empty,
    /// [`LoadError::NoSuchScope`] if a settings layer's chart, window or node wasn't saved,
    /// [`LoadError::SeriesIdTooHigh`] if a series' id isn't below [`MAX_SERIES_ID`],
    /// [`LoadError::SeriesIdTwice`] if two series share an id, and
    /// [`LoadError::NoSuchSeriesOwner`] if a series' owner wasn't saved.
    pub fn load(saved: &SavedGraph, factory: &mut dyn NodeFactory) -> Result<Loaded, LoadError> {
        check_ids(&saved.nodes)?;
        check_windows(saved)?;
        check_owners(saved)?;
        check_layers(saved)?;
        check_series(saved)?;
        let mut graph = Self::with_seed(saved.seed);
        let unbuilt: Vec<Unbuilt> = saved
            .nodes
            .iter()
            .filter_map(|node| graph.load_node(node, factory))
            .map(|unbuilt| Unbuilt {
                owner: saved.owners.get(&unbuilt.node.id).copied(),
                layers: saved.layers_of(unbuilt.node.id),
                ..unbuilt
            })
            .collect();
        let unconnected = graph.load_connections(&saved.connections);
        for &window in &saved.windows {
            graph.add_window(window);
        }
        for (&id, chart) in &saved.charts {
            graph.put_chart(id, chart.clone());
        }
        let (placed, dropped_drawings) = without_chartless_drawings(saved);
        let saved = placed.as_ref().unwrap_or(saved);
        for drawing in &saved.drawings {
            // Every chart is in, so no drawing is refused.
            graph.put_drawing(DrawingId(graph.next_drawing), drawing.clone());
        }
        for (&node, &owner) in &saved.owners {
            // An unbuilt node keeps its owner in `unbuilt` instead.
            graph.put_owner(node, Some(owner));
        }
        let mut unplaced = Vec::new();
        for saved_series in &saved.series {
            let (series, dropped) = saved.split_placements(saved_series);
            unplaced.extend(dropped);
            graph.put_series(saved_series.id, graph.series.len(), series);
        }
        for (key, layer) in &saved.layers {
            // An unbuilt node keeps its layers in `unbuilt` too.
            graph.put_layer(key.clone(), layer.clone());
        }
        let loaded_whole = unbuilt.is_empty() && unconnected.is_empty();
        let history_dropped = graph.load_history(&saved.history, loaded_whole, factory);
        // The load's own edits are no edits of the user's, so a repair can follow.
        graph.history.repairable = true;
        Ok(Loaded {
            graph,
            unbuilt,
            unconnected,
            history_dropped,
            unplaced,
            dropped_drawings,
        })
    }

    /// Adds `saved` with its id, leaving the ids before it that are missing empty. Returns the
    /// factory's error if it can't build the node, whose id then stays empty too.
    fn load_node(&mut self, saved: &SavedNode, factory: &mut dyn NodeFactory) -> Option<Unbuilt> {
        while self.nodes.len() < saved.id.0 {
            self.reserve();
        }
        match factory.build(saved.id, &saved.description) {
            Ok(node) => {
                self.add_node(node, saved.description.clone());
                None
            }
            Err(error) => {
                self.reserve();
                Some(Unbuilt {
                    node: saved.clone(),
                    owner: None,
                    layers: BTreeMap::new(),
                    error,
                })
            }
        }
    }

    /// Makes `connections` in [wiring order](in_wiring_order), and returns the ones it couldn't
    /// make, in the order given, then any that derivation dropped. A view wire is left out: no
    /// save has one.
    fn load_connections(&mut self, connections: &[Connection]) -> Vec<Unconnected> {
        let connections: Vec<Connection> = connections
            .iter()
            .copied()
            .filter(|connection| connection.edge.is_users())
            .collect();
        let mut errors: Vec<Option<ConnectError>> = vec![None; connections.len()];
        for at in in_wiring_order(&connections) {
            if let (Some(connection), Some(error)) = (connections.get(at), errors.get_mut(at)) {
                *error = self.connect_users(*connection).err();
            }
        }
        let mut unconnected: Vec<Unconnected> = connections
            .iter()
            .zip(errors)
            .filter_map(|(&connection, error)| {
                Some(Unconnected {
                    connection,
                    error: error?,
                })
            })
            .collect();
        // The wiring order leaves derivation nothing to drop, except around a cycle a file
        // shouldn't hold. Trying a dropped connection again reports why it doesn't fit.
        for connection in self.take_dropped() {
            if let Err(error) = self.connect_users(connection) {
                unconnected.push(Unconnected { connection, error });
            }
        }
        unconnected
    }

    /// Puts the steps of `history` that fit the graph in place if the graph loaded whole and
    /// every description in those steps is at the settings version `factory` builds its kind
    /// at, and otherwise an empty history. Returns why it dropped a history that wasn't empty,
    /// or the steps it cut ([`HistoryDropped::Mismatched`]).
    ///
    /// Either way, setting the history also drops what the load's own edits put in it, since
    /// loading isn't an edit the user made. The ids the history puts nodes back in that are
    /// above the highest saved node are reserved first, as the ids of removed nodes are. The
    /// journal records the history, so a replay of the load gets it too.
    fn load_history(
        &mut self,
        history: &SavedHistory,
        loaded_whole: bool,
        factory: &dyn NodeFactory,
    ) -> Option<HistoryDropped> {
        if !loaded_whole {
            return self.drop_history(history, HistoryDropped::Incomplete);
        }
        let (kept, cut) = self.fitting_history(history);
        if let Some(why) = other_settings_version(&kept, factory) {
            return self.drop_history(history, why);
        }
        // Counted before reserving rather than looped on the slot count, so the loop has a
        // bound: `fitting_history` caps the ids at `MAX_LOADED_ID`.
        let missing = kept
            .node_ids()
            .max()
            .map_or(0, |top| (top.0 + 1).saturating_sub(self.nodes.len()));
        for _ in 0..missing {
            self.reserve();
        }
        self.set_history(kept);
        cut
    }

    /// Empties the history, and returns `why` if `history`, which the load dropped, wasn't
    /// empty.
    fn drop_history(
        &mut self,
        history: &SavedHistory,
        why: HistoryDropped,
    ) -> Option<HistoryDropped> {
        self.set_history(SavedHistory::default());
        (*history != SavedHistory::default()).then_some(why)
    }

    /// Drops the undo history if a description in it was resolved for another settings
    /// version than the one `factory` builds its kind at now, as a [load](Self::load) does,
    /// and says why. A kind the factory knows no version of is skipped.
    ///
    /// The host calls it after any install or hot reload, and after rebuilding a plugin's
    /// nodes at a new settings version outside the history (ADR 0062). The journal records the
    /// dropped history, so a replay drops it too.
    pub fn check_history(&mut self, factory: &dyn NodeFactory) -> Option<HistoryDropped> {
        let why = other_settings_version(&self.saved_history(), factory)?;
        self.set_history(SavedHistory::default());
        Some(why)
    }

    /// The steps of `history` that fit the graph, and the steps it cut, if any.
    ///
    /// A step fits if each of its edits finds the nodes, drawings, charts, windows, series and
    /// settings layers it names. It walks the steps to undo from the latest, and separately the
    /// steps to redo from the next to redo, keeping track of what the edits before have removed
    /// or put back. A restore and an add of a drawing, a chart, a window or a series need what
    /// they put back absent, and every other edit needs what it names there, as does a chart
    /// for the window it is in, a drawing for its chart, a series for its owner and its
    /// placements' charts and a layer for its scope. A chart's remove needs every drawing on it
    /// gone, since the graph refuses to remove a chart with a drawing on it (#421). A layer's
    /// key mustn't be empty. Node ids at or above the next free id count as absent, since the
    /// load reserves them. Node ids above [`MAX_LOADED_ID`] don't fit, nor do chart, window and
    /// series ids at or above [`MAX_CHART_ID`], [`MAX_WINDOW_ID`] and [`MAX_SERIES_ID`].
    ///
    /// The first step in a stack that doesn't fit is cut with every step past it, since each
    /// step is checked against what the steps before it leave. The steps before it are kept, as
    /// an [undo limit](Graph::set_undo_limit) keeps the latest steps.
    ///
    /// It doesn't check the wiring or the positions of series: an edit that fails when it is
    /// undone clears the history then ([`UndoError::Diverged`](super::UndoError::Diverged)).
    fn fitting_history(&self, history: &SavedHistory) -> (SavedHistory, Option<HistoryDropped>) {
        let cut_from = |steps: &[SavedStep]| {
            let cut = steps.len().saturating_sub(self.steps_that_fit(steps));
            let kept: Vec<SavedStep> = steps.iter().skip(cut).cloned().collect();
            (kept, cut)
        };
        let (undo, undo_cut) = cut_from(&history.undo);
        let (redo, redo_cut) = cut_from(&history.redo);
        let cut = (undo_cut, redo_cut) != (0, 0);
        let why = cut.then_some(HistoryDropped::Mismatched {
            undo: undo_cut,
            redo: redo_cut,
        });
        (SavedHistory { undo, redo }, why)
    }

    /// How many of `steps`, made latest first from the present graph, fit it in a row from the
    /// latest, as [`fitting_history`](Self::fitting_history) says.
    fn steps_that_fit(&self, steps: &[SavedStep]) -> usize {
        // Whether each node, drawing, chart, window or layer the edits so far have removed or
        // put back is there now.
        let mut presence: BTreeMap<Named, bool> = BTreeMap::new();
        // The chart of each drawing the edits so far have put back, which wins over the
        // graph's.
        let mut put_back: BTreeMap<DrawingId, ChartId> = BTreeMap::new();
        let mut fit = 0;
        for step in steps.iter().rev() {
            for edit in &step.edits {
                if !self.edit_fits(edit, &presence, &put_back) {
                    return fit;
                }
                if let SavedEdit::AddDrawing { id, drawing } = edit {
                    put_back.insert(*id, drawing.placement.chart);
                }
                if let Some((named, there)) = edit.presence_after() {
                    presence.insert(named, there);
                }
            }
            fit += 1;
        }
        fit
    }

    /// Whether `edit` fits after the edits that left `presence` and `put_back`, as
    /// [`steps_that_fit`](Self::steps_that_fit) tracks them.
    fn edit_fits(
        &self,
        edit: &SavedEdit,
        presence: &BTreeMap<Named, bool>,
        put_back: &BTreeMap<DrawingId, ChartId>,
    ) -> bool {
        let there = |named: Named| {
            presence
                .get(&named)
                .copied()
                .unwrap_or_else(|| self.has(named))
        };
        if !edit.ids_fit() || !edit.finds_what_it_names(there) {
            return false;
        }
        let SavedEdit::RemoveChart { id } = edit else {
            return true;
        };
        let mut on_chart = self
            .drawings
            .iter()
            .filter(|(drawing, _)| !put_back.contains_key(drawing))
            .map(|(&drawing, kept)| (drawing, kept.placement.chart))
            .chain(put_back.iter().map(|(&drawing, &chart)| (drawing, chart)));
        !on_chart.any(|(drawing, chart)| chart == *id && there(Named::Drawing(drawing)))
    }

    /// Whether the graph has `named`.
    fn has(&self, named: Named) -> bool {
        match named {
            Named::Node(id) => self.exists(id),
            Named::Drawing(id) => self.drawings.contains_key(&id),
            Named::Chart(id) => self.charts.contains_key(&id),
            Named::Window(id) => self.windows.contains(&id),
            Named::Layer(key) => self.layers.contains_key(&key),
            Named::Series(id) => self.series(id).is_some(),
        }
    }

    /// Hands out the next id without a node in it, as if its node had been removed, and
    /// journals it. An undo has nothing to take back.
    pub(super) fn reserve(&mut self) -> NodeId {
        let id = self.insert_slot(None);
        self.edits.push(HostEdit::Reserve { node: id });
        id
    }

    /// [`reserve`](Self::reserve)s `node`, for a replay of a load. Returns `false`, changing
    /// nothing, if `node` isn't the next id, as when the replay started from a graph that
    /// wasn't empty.
    pub(super) fn reserve_at(&mut self, node: NodeId) -> bool {
        if node != NodeId(self.nodes.len()) {
            return false;
        }
        self.reserve();
        true
    }
}

impl SavedGraph {
    /// The id a [load](Graph::load) of this graph hands the next chart it adds: one above every
    /// chart the graph has or its history names. A reader that adds charts to a saved graph,
    /// as `workspace.json` does when it converts an older file's layouts, numbers them from
    /// here.
    #[must_use]
    pub fn next_chart_id(&self) -> ChartId {
        let top = self
            .charts
            .keys()
            .copied()
            .chain(self.history.chart_ids())
            .max();
        ChartId(top.map_or(0, |top| top.0.saturating_add(1)))
    }

    /// Takes the drawings `gone` picks out of the saved graph and returns them in drawing
    /// order, as a host drops the drawings on a pane that is gone before it loads (#421).
    ///
    /// The others keep their order, so a load numbers them from 0 without the ones taken, and
    /// the history's drawing ids change to match: each drawing the graph keeps gets its new
    /// number, the drawings only the history names follow in the same order, and each one taken
    /// gets a number after all of them. So the history never names another drawing in place of
    /// one taken, and a step that names one taken as there doesn't fit, which the load cuts with
    /// the steps past it ([`HistoryDropped::Mismatched`]).
    pub fn take_drawings(&mut self, mut gone: impl FnMut(&Drawing) -> bool) -> Vec<Drawing> {
        let saved = core::mem::take(&mut self.drawings);
        let count = u64::try_from(saved.len()).unwrap_or(u64::MAX);
        let mut taken = Vec::new();
        let mut kept_ids = Vec::new();
        let mut taken_ids = Vec::new();
        for (id, drawing) in (0..).map(DrawingId).zip(saved) {
            if gone(&drawing) {
                taken.push(drawing);
                taken_ids.push(id);
            } else {
                self.drawings.push(drawing);
                kept_ids.push(id);
            }
        }
        if taken.is_empty() {
            return taken;
        }
        let only_in_history: BTreeSet<DrawingId> = self
            .history
            .drawing_ids()
            .filter(|id| id.0 >= count)
            .collect();
        let numbers: BTreeMap<DrawingId, DrawingId> = kept_ids
            .into_iter()
            .chain(only_in_history)
            .chain(taken_ids)
            .zip((0..).map(DrawingId))
            .collect();
        self.history = core::mem::take(&mut self.history).with_drawings_numbered(&numbers);
        taken
    }

    /// Adds back what a [`Graph::load`] couldn't build: the `unbuilt` nodes, and the
    /// connections in `unconnected` to or from one of them. Call it on a loaded graph's
    /// [`save`](Graph::save), so its next save keeps the nodes whose plugin was missing.
    ///
    /// Each unbuilt node comes back with its owner and its settings layers, unless its owner is
    /// no longer saved: then it stays out with its layers, as a removed owner takes the nodes it
    /// owns with it. A layer of the graph under the same key as one of an unbuilt node's, set
    /// since the load, wins. A built node whose unbuilt owner stays out is saved with no owner,
    /// and so is a node whose owner is owned by a node by now, since owners don't nest
    /// (ADR 0098).
    ///
    /// A connection comes back only if both its nodes are in the saved graph and nothing else
    /// feeds its input by now. Connections touching an unbuilt node come back, and so does a
    /// [`ConnectError::Mismatch`] connection between two built nodes whose source is downstream
    /// of a kept unbuilt node along forward edges (whose derived output schema depended on the
    /// missing node). Any other connection refused between two built nodes stays out: the
    /// installed plugins say it can't be made, and the app learns of it from
    /// [`Loaded::unconnected`]. The connections end up in order of their input ports, as
    /// [`save`](Graph::save) gives them.
    pub fn keep_unbuilt(&mut self, unbuilt: &[Unbuilt], unconnected: &[Unconnected]) {
        let mut kept_unbuilt = BTreeSet::new();
        // Put owners back before the nodes they own, which are kept only if their owner is saved.
        let by_node = |entry: &&Unbuilt| matches!(entry.owner, Some(Owner::Node(_)));
        let owners_first = unbuilt
            .iter()
            .filter(|entry| !by_node(entry))
            .chain(unbuilt.iter().filter(by_node));
        for Unbuilt {
            node: saved_node,
            owner,
            layers,
            ..
        } in owners_first
        {
            if let Some(owner) = owner {
                // The owner was removed since the load, so the node went with it,
                // and its connections stay out with it.
                if !self.has_owner(*owner) {
                    continue;
                }
                self.owners.insert(saved_node.id, *owner);
            }
            for (key, layer) in layers {
                // A layer set since the load under the same key is the newer one.
                self.layers
                    .entry(key.clone())
                    .or_insert_with(|| layer.clone());
            }
            let at = self.nodes.partition_point(|saved| saved.id < saved_node.id);
            if self
                .nodes
                .get(at)
                .is_none_or(|saved| saved.id != saved_node.id)
            {
                self.nodes.insert(at, saved_node.clone());
            }
            kept_unbuilt.insert(saved_node.id);
        }
        self.drop_owners_that_dont_fit();
        let affected = self.forward_downstream(&kept_unbuilt, unconnected);
        for Unconnected { connection, error } in unconnected {
            let connection = *connection;
            let touches_unbuilt = kept_unbuilt.contains(&connection.from.node)
                || kept_unbuilt.contains(&connection.to.node);
            let derived_from_unbuilt = matches!(error, ConnectError::Mismatch { .. })
                && affected.contains(&connection.from.node);
            let input_taken = self
                .connections
                .iter()
                .any(|saved| saved.to == connection.to);
            if (touches_unbuilt || derived_from_unbuilt)
                && !input_taken
                && self.both_nodes_saved(connection)
            {
                self.connections.push(connection);
            }
        }
        // In the order `save` gives them, so a graph saved and loaded saves the same.
        self.connections.sort_by_key(|connection| connection.to);
    }

    /// Drops each owner that is a node which isn't saved or which a node owns.
    fn drop_owners_that_dont_fit(&mut self) {
        // An unbuilt panel whose window closed isn't saved, so its built sources lose their
        // owner. A panel with an unbuilt source can have got an owner itself, since the graph
        // doesn't see the source.
        let nodes: BTreeSet<NodeId> = self.nodes.iter().map(|saved| saved.id).collect();
        let owned_by_node: BTreeSet<NodeId> = self
            .owners
            .iter()
            .filter(|(_, owner)| matches!(owner, Owner::Node(_)))
            .map(|(&node, _)| node)
            .collect();
        self.owners.retain(|_, owner| match owner {
            Owner::Node(owning) => nodes.contains(owning) && !owned_by_node.contains(owning),
            Owner::Chart(_) | Owner::Window(_) => true,
        });
    }

    /// Nodes reachable from `seeds` along forward connections in `self` and `unconnected` whose
    /// endpoints are saved. Feedback edges carry declared schemas, so they don't propagate
    /// derived-schema mismatches.
    fn forward_downstream(
        &self,
        seeds: &BTreeSet<NodeId>,
        unconnected: &[Unconnected],
    ) -> BTreeSet<NodeId> {
        let mut affected = seeds.clone();
        let mut pending: Vec<NodeId> = seeds.iter().copied().collect();
        while let Some(from) = pending.pop() {
            let edges = self.connections.iter().copied().chain(
                unconnected
                    .iter()
                    .map(|wire| wire.connection)
                    .filter(|wire| !self.connections.iter().any(|saved| saved.to == wire.to)),
            );
            for connection in edges {
                let is_saved_forward = connection.edge == Edge::Forward
                    && connection.from.node == from
                    && self.both_nodes_saved(connection);
                if !is_saved_forward {
                    continue;
                }
                if affected.insert(connection.to.node) {
                    pending.push(connection.to.node);
                }
            }
        }
        affected
    }

    /// The settings layers scoped to `node`, by key.
    fn layers_of(&self, node: NodeId) -> BTreeMap<Vec<u8>, SettingsLayer> {
        self.layers
            .iter()
            .filter(|(_, layer)| layer.scope == LayerScope::Node(node))
            .map(|(key, layer)| (key.clone(), layer.clone()))
            .collect()
    }

    /// `series` without its placements on charts that weren't saved, and those placements as
    /// [`Unplaced`].
    fn split_placements(&self, series: &SavedSeries) -> (Series, Vec<Unplaced>) {
        let id = series.id;
        let mut series = series.series.clone();
        let mut unplaced = Vec::new();
        series.placements.retain(|&placement| {
            let kept = self.charts.contains_key(&placement.chart);
            if !kept {
                unplaced.push(Unplaced {
                    series: id,
                    placement,
                    missing: Missing::Chart,
                });
            }
            kept
        });
        (series, unplaced)
    }

    /// Whether the chart, window or node `owner` is saved.
    fn has_owner(&self, owner: Owner) -> bool {
        match owner {
            Owner::Chart(chart) => self.charts.contains_key(&chart),
            Owner::Window(window) => self.windows.contains(&window),
            Owner::Node(node) => self.has_node(node),
        }
    }

    fn has_node(&self, id: NodeId) -> bool {
        self.nodes.iter().any(|node| node.id == id)
    }

    /// Whether both of `connection`'s nodes are saved.
    fn both_nodes_saved(&self, connection: Connection) -> bool {
        self.has_node(connection.from.node) && self.has_node(connection.to.node)
    }
}

/// A node, a drawing, a chart, a window, a series or a settings layer that an edit of a saved
/// history names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Named {
    Node(NodeId),
    Drawing(DrawingId),
    Chart(ChartId),
    Window(WindowId),
    Layer(Vec<u8>),
    Series(SeriesId),
}

impl Named {
    /// The chart, window or node `owner` is.
    pub(super) fn owner(owner: Owner) -> Self {
        match owner {
            Owner::Chart(chart) => Self::Chart(chart),
            Owner::Window(window) => Self::Window(window),
            Owner::Node(node) => Self::Node(node),
        }
    }

    /// What `series` needs in the graph: its owner and the chart of each placement.
    pub(super) fn needed_by(series: &Series) -> impl Iterator<Item = Self> {
        series.owner.map(Self::owner).into_iter().chain(
            series
                .placements
                .iter()
                .map(|placement| Self::Chart(placement.chart)),
        )
    }

    /// The chart, window or node `scope` is, or `None` for the workspace, which is always
    /// there.
    pub(super) fn scope(scope: LayerScope) -> Option<Self> {
        match scope {
            LayerScope::Workspace => None,
            LayerScope::Chart(chart) => Some(Self::Chart(chart)),
            LayerScope::Window(window) => Some(Self::Window(window)),
            LayerScope::Node(node) => Some(Self::Node(node)),
            LayerScope::Series(series) => Some(Self::Series(series)),
        }
    }
}

impl SavedHistory {
    /// Every node id an edit names, with repeats.
    fn node_ids(&self) -> impl Iterator<Item = NodeId> {
        self.edits().flat_map(SavedEdit::node_ids)
    }

    /// Every drawing id an edit names, with repeats.
    pub(super) fn drawing_ids(&self) -> impl Iterator<Item = DrawingId> {
        self.edits().filter_map(SavedEdit::drawing_id)
    }

    /// Every chart id an edit names, with repeats.
    pub(super) fn chart_ids(&self) -> impl Iterator<Item = ChartId> {
        self.edits().filter_map(SavedEdit::chart_id)
    }

    /// Every series id an edit names, with repeats.
    pub(super) fn series_ids(&self) -> impl Iterator<Item = SeriesId> {
        self.edits().filter_map(SavedEdit::series_id)
    }

    /// The history with each drawing id an edit names changed to its number in `numbers`.
    fn with_drawings_numbered(mut self, numbers: &BTreeMap<DrawingId, DrawingId>) -> Self {
        for edit in self
            .undo
            .iter_mut()
            .chain(&mut self.redo)
            .flat_map(|step| &mut step.edits)
        {
            if let Some(id) = edit.drawing_id_mut()
                && let Some(number) = numbers.get(id)
            {
                *id = *number;
            }
        }
        self
    }

    /// Every edit, of the steps to undo and then of the steps to redo.
    fn edits(&self) -> impl Iterator<Item = &SavedEdit> {
        self.undo
            .iter()
            .chain(&self.redo)
            .flat_map(|step| &step.edits)
    }

    /// Every node description an edit builds a node from, with repeats.
    pub fn descriptions(&self) -> impl Iterator<Item = &NodeDescription> {
        self.edits().flat_map(SavedEdit::descriptions)
    }
}

/// `saved` without the drawings on charts it doesn't hold, taken as
/// [`SavedGraph::take_drawings`] takes them, and those drawings, or `None` and no drawings if
/// every drawing's chart is saved. Taking one renumbers the history, so the saved graph is
/// copied only when one has to go.
fn without_chartless_drawings(saved: &SavedGraph) -> (Option<SavedGraph>, Vec<DroppedDrawing>) {
    let gone = |drawing: &Drawing| !saved.charts.contains_key(&drawing.placement.chart);
    if !saved.drawings.iter().any(gone) {
        return (None, Vec::new());
    }
    let mut copy = saved.clone();
    let dropped = copy
        .take_drawings(gone)
        .into_iter()
        .map(|drawing| DroppedDrawing {
            drawing,
            missing: Missing::Chart,
        })
        .collect();
    (Some(copy), dropped)
}

/// Why `history` doesn't fit the settings versions `factory` builds at, if it doesn't: the
/// first description whose kind the factory builds at another settings version.
pub(super) fn other_settings_version(
    history: &SavedHistory,
    factory: &dyn NodeFactory,
) -> Option<HistoryDropped> {
    history.descriptions().find_map(|description| {
        let installed = factory.settings_version(&description.kind)?;
        (installed != description.settings_version).then(|| HistoryDropped::SettingsVersion {
            kind: description.kind.clone(),
            saved: description.settings_version,
            installed,
        })
    })
}

impl SavedEdit {
    /// Whether what the edit names is where it needs it, given `there`, which says whether a
    /// node, a drawing, a chart, a window or a settings layer is in the graph: absent for a
    /// restore or an add, there for every other edit. A chart's window must be there too, and a
    /// drawing's chart and a layer's scope, and a layer's key mustn't be empty. A view wire never
    /// fits, since no undo makes one.
    fn finds_what_it_names(&self, there: impl Fn(Named) -> bool) -> bool {
        let node_there = |id: NodeId| there(Named::Node(id));
        match self {
            Self::Remove { node } => node_there(*node),
            Self::Restore { node } => !node_there(node.id),
            Self::Replace { node } => node_there(node.id),
            Self::Restart { node, nodes } => {
                node_there(*node) && nodes.iter().all(|saved| node_there(saved.id))
            }
            Self::Connect(connection) => {
                connection.edge.is_users()
                    && node_there(connection.from.node)
                    && node_there(connection.to.node)
            }
            Self::Disconnect { input } => node_there(input.node),
            Self::AddDrawing { id, drawing } => {
                !there(Named::Drawing(*id)) && there(Named::Chart(drawing.placement.chart))
            }
            Self::SetDrawing { id, .. } | Self::RemoveDrawing { id } => there(Named::Drawing(*id)),
            Self::AddWindow { id } => !there(Named::Window(*id)),
            // It doesn't check that no chart is left in the window, as the wiring isn't checked:
            // an undo or a redo that finds one fails then.
            Self::RemoveWindow { id } => there(Named::Window(*id)),
            Self::AddChart { id, chart } => {
                !there(Named::Chart(*id)) && there(Named::Window(chart.window))
            }
            Self::SetChart { id, chart } => {
                there(Named::Chart(*id)) && there(Named::Window(chart.window))
            }
            Self::RemoveChart { id } => there(Named::Chart(*id)),
            Self::SetOwner { node, owner } => {
                node_there(*node) && owner.is_none_or(|owner| there(Named::owner(owner)))
            }
            Self::SetLayer { key, layer } => {
                !key.is_empty() && Named::scope(layer.scope).is_none_or(&there)
            }
            Self::RemoveLayer { key } => there(Named::Layer(key.clone())),
            // The graph doesn't read an app edit, so it fits any graph.
            Self::App(_) => true,
            Self::AddSeries { id, series, .. } => {
                !there(Named::Series(*id)) && series_finds(series, &there)
            }
            Self::SetSeries { id, series } => {
                there(Named::Series(*id)) && series_finds(series, &there)
            }
            Self::RemoveSeries { id } | Self::MoveSeries { id, .. } => there(Named::Series(*id)),
        }
    }

    /// What the edit removes or puts back, and whether it is there after the edit.
    pub(super) fn presence_after(&self) -> Option<(Named, bool)> {
        match self {
            Self::Remove { node } => Some((Named::Node(*node), false)),
            Self::Restore { node } => Some((Named::Node(node.id), true)),
            Self::AddDrawing { id, .. } => Some((Named::Drawing(*id), true)),
            Self::RemoveDrawing { id } => Some((Named::Drawing(*id), false)),
            Self::AddWindow { id } => Some((Named::Window(*id), true)),
            Self::RemoveWindow { id } => Some((Named::Window(*id), false)),
            Self::AddChart { id, .. } => Some((Named::Chart(*id), true)),
            Self::RemoveChart { id } => Some((Named::Chart(*id), false)),
            Self::SetLayer { key, .. } => Some((Named::Layer(key.clone()), true)),
            Self::RemoveLayer { key } => Some((Named::Layer(key.clone()), false)),
            Self::AddSeries { id, .. } => Some((Named::Series(*id), true)),
            Self::RemoveSeries { id } => Some((Named::Series(*id), false)),
            Self::Replace { .. }
            | Self::Restart { .. }
            | Self::Connect(_)
            | Self::Disconnect { .. }
            | Self::SetDrawing { .. }
            | Self::SetChart { .. }
            | Self::SetOwner { .. }
            | Self::App(_)
            | Self::SetSeries { .. }
            | Self::MoveSeries { .. } => None,
        }
    }

    /// Everything the edit names, with repeats: what it changes, removes or puts back, and
    /// what that needs there, such as a chart's window or a series' owner.
    pub(super) fn names(&self) -> Vec<Named> {
        match self {
            Self::Remove { node } => vec![Named::Node(*node)],
            Self::Restore { node } | Self::Replace { node } => vec![Named::Node(node.id)],
            Self::Restart { node, nodes } => core::iter::once(*node)
                .chain(nodes.iter().map(|saved| saved.id))
                .map(Named::Node)
                .collect(),
            Self::Connect(connection) => vec![
                Named::Node(connection.from.node),
                Named::Node(connection.to.node),
            ],
            Self::Disconnect { input } => vec![Named::Node(input.node)],
            Self::AddDrawing { id, drawing } => {
                vec![Named::Drawing(*id), Named::Chart(drawing.placement.chart)]
            }
            Self::SetDrawing { id, .. } | Self::RemoveDrawing { id } => {
                vec![Named::Drawing(*id)]
            }
            Self::AddWindow { id } | Self::RemoveWindow { id } => vec![Named::Window(*id)],
            Self::AddChart { id, chart } | Self::SetChart { id, chart } => {
                vec![Named::Chart(*id), Named::Window(chart.window)]
            }
            Self::RemoveChart { id } => vec![Named::Chart(*id)],
            Self::SetOwner { node, owner } => core::iter::once(Named::Node(*node))
                .chain(owner.map(Named::owner))
                .collect(),
            Self::SetLayer { key, layer } => core::iter::once(Named::Layer(key.clone()))
                .chain(Named::scope(layer.scope))
                .collect(),
            Self::RemoveLayer { key } => vec![Named::Layer(key.clone())],
            Self::App(_) => Vec::new(),
            Self::AddSeries { id, series, .. } | Self::SetSeries { id, series } => {
                core::iter::once(Named::Series(*id))
                    .chain(Named::needed_by(series))
                    .collect()
            }
            Self::RemoveSeries { id } | Self::MoveSeries { id, .. } => vec![Named::Series(*id)],
        }
    }

    /// The id of the series the edit names, if it names one.
    fn series_id(&self) -> Option<SeriesId> {
        match self {
            Self::AddSeries { id, .. }
            | Self::SetSeries { id, .. }
            | Self::RemoveSeries { id }
            | Self::MoveSeries { id, .. } => Some(*id),
            Self::Remove { .. }
            | Self::Restore { .. }
            | Self::Replace { .. }
            | Self::Restart { .. }
            | Self::Connect(_)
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
            | Self::App(_) => None,
        }
    }

    /// The id of the drawing the edit names, if it names one.
    fn drawing_id(&self) -> Option<DrawingId> {
        match self {
            Self::AddDrawing { id, .. }
            | Self::SetDrawing { id, .. }
            | Self::RemoveDrawing { id } => Some(*id),
            Self::Remove { .. }
            | Self::Restore { .. }
            | Self::Replace { .. }
            | Self::Restart { .. }
            | Self::Connect(_)
            | Self::Disconnect { .. }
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
            | Self::MoveSeries { .. } => None,
        }
    }

    /// Whether every node, chart, window and series id the edit names is within its bound:
    /// [`MAX_LOADED_ID`] for a node, and below [`MAX_CHART_ID`], [`MAX_WINDOW_ID`] and
    /// [`MAX_SERIES_ID`] for the others. A chart's window must be in the graph, which a load
    /// keeps below the bound, so only an add or a remove of a window has its id checked.
    fn ids_fit(&self) -> bool {
        self.node_ids().iter().all(|id| id.0 <= MAX_LOADED_ID)
            && self.chart_id().is_none_or(|id| id.0 < MAX_CHART_ID)
            && self.window_id().is_none_or(|id| id.0 < MAX_WINDOW_ID)
            && self.series_id().is_none_or(|id| id.0 < MAX_SERIES_ID)
    }

    /// The id of the chart the edit names, if it names one.
    fn chart_id(&self) -> Option<ChartId> {
        match self {
            Self::AddChart { id, .. } | Self::SetChart { id, .. } | Self::RemoveChart { id } => {
                Some(*id)
            }
            Self::Remove { .. }
            | Self::Restore { .. }
            | Self::Replace { .. }
            | Self::Restart { .. }
            | Self::Connect(_)
            | Self::Disconnect { .. }
            | Self::AddDrawing { .. }
            | Self::SetDrawing { .. }
            | Self::RemoveDrawing { .. }
            | Self::AddWindow { .. }
            | Self::RemoveWindow { .. }
            | Self::SetOwner { .. }
            | Self::SetLayer { .. }
            | Self::RemoveLayer { .. }
            | Self::App(_)
            | Self::AddSeries { .. }
            | Self::SetSeries { .. }
            | Self::RemoveSeries { .. }
            | Self::MoveSeries { .. } => None,
        }
    }

    /// The id of the window the edit adds or removes, if it adds or removes one.
    fn window_id(&self) -> Option<WindowId> {
        match self {
            Self::AddWindow { id } | Self::RemoveWindow { id } => Some(*id),
            Self::Remove { .. }
            | Self::Restore { .. }
            | Self::Replace { .. }
            | Self::Restart { .. }
            | Self::Connect(_)
            | Self::Disconnect { .. }
            | Self::AddDrawing { .. }
            | Self::SetDrawing { .. }
            | Self::RemoveDrawing { .. }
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
            | Self::MoveSeries { .. } => None,
        }
    }

    /// The id of the drawing the edit names, to change it, if it names one.
    fn drawing_id_mut(&mut self) -> Option<&mut DrawingId> {
        match self {
            Self::AddDrawing { id, .. }
            | Self::SetDrawing { id, .. }
            | Self::RemoveDrawing { id } => Some(id),
            Self::Remove { .. }
            | Self::Restore { .. }
            | Self::Replace { .. }
            | Self::Restart { .. }
            | Self::Connect(_)
            | Self::Disconnect { .. }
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
            | Self::MoveSeries { .. } => None,
        }
    }

    /// The descriptions the edit builds nodes from.
    fn descriptions(&self) -> Vec<&NodeDescription> {
        match self {
            Self::Restore { node } | Self::Replace { node } => vec![&node.description],
            Self::Restart { nodes, .. } => nodes.iter().map(|saved| &saved.description).collect(),
            Self::Remove { .. }
            | Self::Connect(_)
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
            | Self::AddSeries { .. }
            | Self::SetSeries { .. }
            | Self::RemoveSeries { .. }
            | Self::MoveSeries { .. }
            | Self::App(_) => Vec::new(),
        }
    }

    /// The ids of the nodes the edit names.
    fn node_ids(&self) -> Vec<NodeId> {
        match self {
            Self::Remove { node } | Self::SetOwner { node, .. } => vec![*node],
            Self::Restore { node } | Self::Replace { node } => vec![node.id],
            Self::Restart { node, nodes } => core::iter::once(*node)
                .chain(nodes.iter().map(|saved| saved.id))
                .collect(),
            Self::Connect(connection) => vec![connection.from.node, connection.to.node],
            Self::Disconnect { input } => vec![input.node],
            Self::SetLayer { layer, .. } => match layer.scope {
                LayerScope::Node(node) => vec![node],
                LayerScope::Workspace
                | LayerScope::Chart(_)
                | LayerScope::Window(_)
                | LayerScope::Series(_) => Vec::new(),
            },
            Self::AddDrawing { .. }
            | Self::SetDrawing { .. }
            | Self::RemoveDrawing { .. }
            | Self::AddWindow { .. }
            | Self::RemoveWindow { .. }
            | Self::AddChart { .. }
            | Self::SetChart { .. }
            | Self::RemoveChart { .. }
            | Self::RemoveLayer { .. }
            | Self::App(_)
            | Self::AddSeries { .. }
            | Self::SetSeries { .. }
            | Self::RemoveSeries { .. }
            | Self::MoveSeries { .. } => Vec::new(),
        }
    }
}

impl NodeId {
    /// The id numbered `index`. Nodes are numbered from 0 in the order they were added, so
    /// this is for ids read back from a saved graph.
    #[must_use]
    pub const fn from_index(index: usize) -> Self {
        Self(index)
    }

    /// The id's number.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0
    }
}

/// The positions of `connections` in the order to make them: the ones into a node before the
/// ones out of it, and otherwise in the order given. Those around a cycle, which the graph
/// refuses anyway, come last.
///
/// A node derives its output schemas only once every required input is connected (ADR 0032), so a
/// connection relying on a derived column fits only after the connections upstream of it. The
/// saved order, by input port, would put a consumer with a lower id than its source first.
///
/// A feedback edge hands on its source's declared schema, which needs nothing connected first
/// (`wiring::fed_schema`), so a feedback connection is ready from the start. Its target still
/// waits for it, as for any input.
pub(super) fn in_wiring_order(connections: &[Connection]) -> Vec<usize> {
    let mut waiting_inputs: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut out_of: BTreeMap<NodeId, Vec<usize>> = BTreeMap::new();
    for (at, connection) in connections.iter().enumerate() {
        *waiting_inputs.entry(connection.to.node).or_default() += 1;
        match connection.edge {
            Edge::Forward | Edge::View => {
                out_of.entry(connection.from.node).or_default().push(at);
            }
            Edge::Feedback => {}
        }
    }
    let is_ready = |node: &NodeId, waiting: &BTreeMap<NodeId, usize>| {
        waiting.get(node).is_none_or(|&count| count == 0)
    };
    let mut ready: BTreeSet<usize> = (0..connections.len())
        .filter(|&at| {
            connections
                .get(at)
                .is_some_and(|connection| match connection.edge {
                    Edge::Forward | Edge::View => is_ready(&connection.from.node, &waiting_inputs),
                    Edge::Feedback => true,
                })
        })
        .collect();
    let mut ordered = Vec::with_capacity(connections.len());
    while let Some(at) = ready.pop_first() {
        ordered.push(at);
        let Some(to) = connections.get(at).map(|connection| connection.to.node) else {
            continue;
        };
        if let Some(waiting) = waiting_inputs.get_mut(&to) {
            *waiting = waiting.saturating_sub(1);
        }
        if is_ready(&to, &waiting_inputs) {
            ready.extend(out_of.remove(&to).into_iter().flatten());
        }
    }
    let mut made = vec![false; connections.len()];
    for &at in &ordered {
        if let Some(made) = made.get_mut(at) {
            *made = true;
        }
    }
    let around_cycles = made.iter().enumerate().filter(|(_, made)| !**made);
    ordered.extend(around_cycles.map(|(at, _)| at));
    ordered
}

/// Checks that each settings layer of `saved` has a key and is scoped to the workspace or to a
/// saved chart, window, node or series.
fn check_layers(saved: &SavedGraph) -> Result<(), LoadError> {
    if saved.layers.contains_key([].as_slice()) {
        return Err(LoadError::EmptyLayerKey);
    }
    for layer in saved.layers.values() {
        let there = match layer.scope {
            LayerScope::Workspace => true,
            LayerScope::Chart(chart) => saved.charts.contains_key(&chart),
            LayerScope::Window(window) => saved.windows.contains(&window),
            LayerScope::Node(node) => saved
                .nodes
                .binary_search_by_key(&node, |saved| saved.id)
                .is_ok(),
            LayerScope::Series(series) => saved.series.iter().any(|saved| saved.id == series),
        };
        if !there {
            return Err(LoadError::NoSuchScope { scope: layer.scope });
        }
    }
    Ok(())
}

/// Checks that each owner of `saved` is of a saved node and is a saved chart, window or node, and
/// that no node which owns one is owned by a node.
fn check_owners(saved: &SavedGraph) -> Result<(), LoadError> {
    for (&node, &owner) in &saved.owners {
        if saved
            .nodes
            .binary_search_by_key(&node, |saved| saved.id)
            .is_err()
        {
            return Err(LoadError::OwnerOfNoNode { node });
        }
        if !saved.has_owner(owner) {
            return Err(LoadError::NoSuchOwner { node, owner });
        }
        if let Owner::Node(owning) = owner
            && matches!(saved.owners.get(&owning), Some(Owner::Node(_)))
        {
            return Err(LoadError::NestedOwner { node });
        }
    }
    Ok(())
}

/// Checks that each series of `saved` has an id below [`MAX_SERIES_ID`] that no other series
/// has, and that its owner is saved.
///
/// # Errors
///
/// [`LoadError::SeriesIdTooHigh`], [`LoadError::SeriesIdTwice`] and
/// [`LoadError::NoSuchSeriesOwner`], for the first series that breaks a rule.
fn check_series(saved: &SavedGraph) -> Result<(), LoadError> {
    let mut ids = BTreeSet::new();
    for SavedSeries { id, series } in &saved.series {
        if id.0 >= MAX_SERIES_ID {
            return Err(LoadError::SeriesIdTooHigh { series: *id });
        }
        if !ids.insert(*id) {
            return Err(LoadError::SeriesIdTwice { series: *id });
        }
        // Only a chart or a window can own a series (ADR 0098).
        if let Some(owner) = series.owner
            && (matches!(owner, Owner::Node(_)) || !saved.has_owner(owner))
        {
            return Err(LoadError::NoSuchSeriesOwner { series: *id, owner });
        }
    }
    Ok(())
}

/// Whether `series`' owner and each of its placements' charts are there, given `there`.
fn series_finds(series: &Series, there: impl Fn(Named) -> bool) -> bool {
    Named::needed_by(series).all(there)
}

/// Checks that `saved`'s window and chart ids are below their bounds, and that every chart is in
/// one of its windows.
fn check_windows(saved: &SavedGraph) -> Result<(), LoadError> {
    if let Some(&window) = saved.windows.iter().find(|id| id.0 >= MAX_WINDOW_ID) {
        return Err(LoadError::WindowIdTooHigh { window });
    }
    if let Some(&chart) = saved.charts.keys().find(|id| id.0 >= MAX_CHART_ID) {
        return Err(LoadError::ChartIdTooHigh { chart });
    }
    match saved
        .charts
        .iter()
        .find(|(_, chart)| !saved.windows.contains(&chart.window))
    {
        Some((&chart, state)) => Err(LoadError::NoSuchWindow {
            chart,
            window: state.window,
        }),
        None => Ok(()),
    }
}

/// Checks that `nodes`' ids ascend and stay within [`MAX_LOADED_ID`].
fn check_ids(nodes: &[SavedNode]) -> Result<(), LoadError> {
    if let Some(node) = nodes.iter().find(|node| node.id.0 > MAX_LOADED_ID) {
        return Err(LoadError::IdTooHigh { node: node.id });
    }
    for pair in nodes.windows(2) {
        if let [before, after] = pair
            && after.id <= before.id
        {
            return Err(LoadError::IdsOutOfOrder { node: after.id });
        }
    }
    Ok(())
}
