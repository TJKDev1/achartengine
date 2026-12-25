//! The dataflow graph: nodes with typed ports, wired output to input (DESIGN §6.2), and the
//! scheduler that sends each node the changes on its inputs (DESIGN §6.3).
//!
//! The graph checks each connection when it is made, so a graph is always well typed and the
//! order its nodes run in has no loop. [`Graph::step`] updates the nodes that have something
//! new, in that order, and keeps the latest dataset on every output. It also records a
//! [`Journal`] of the host's edits to the graph and what the journaled nodes returned, which
//! [`Graph::replay`] repeats a run from (DESIGN §7), and a history of the host's edits that
//! [`Graph::undo`] and [`Graph::redo`] walk.
//!
//! Wires may form a loop through a feedback edge, which hands a node's changes to another one
//! step later, so a strategy can read its broker's fills (ADR 0042). The run order never loops:
//! a feedback edge's target runs before its source.
//!
//! A view wire feeds a panel what it shows now ([`Graph::connect_view`]). It isn't an edit of the
//! user's: no undo step has it, and no save.
//!
//! The graph also records the licence rules of everything each node has read, so an output
//! built without its input's metadata is still forbidden where the input is (ADR 0016).

use alloc::boxed::Box;
use alloc::collections::BinaryHeap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Reverse;
use core::sync::atomic::{AtomicU64, Ordering};
use core::{fmt, mem};

use crate::change::Change;
use crate::chart::{ChartId, ChartState, Owner, WindowId};
use crate::column::Timestamp;
use crate::dataset::Dataset;
use crate::description::{NodeDescription, NodeFactory};
use crate::drawing::{Drawing, DrawingId};
use crate::hash::StableHasher;
use crate::journal::{HostEdit, Journal, JournalEntry, JournalStep};
use crate::layer::{LayerScope, SettingsLayer};
use crate::meta::Licence;
use crate::rng::{Rng, stream_seed};
use crate::schema::Schema;
use crate::series::Series;

mod charts;
mod derive;
mod drawings;
mod error;
mod history;
mod layers;
mod migration;
mod repair;
mod run;
mod saved;
mod series;
mod table;
mod unbuilt;
mod wiring;

pub use error::{ConnectError, ReplaceError, ReplayError, RestartError, RunError, UndoError};
pub use history::{AbandonError, AppEdit, Walked};
use history::{Direction, History, InverseEdit};
pub use migration::{MigrationError, NodeMigration};
pub use repair::{RepairError, Repaired};
use run::{
    Failure, Inbox, Key, Plan, Ran, Update, appends_history, brings_stale_rows,
    feedback_brings_history, input_datasets, keeps_live_rows, key_at, plan, resets, stand_ins,
};
pub use saved::{
    DroppedDrawing, HistoryDropped, LoadError, Loaded, MAX_LOADED_ID, Missing, SavedEdit,
    SavedGraph, SavedHistory, SavedNode, SavedSeries, SavedStep, Unbuilt, Unconnected, Unplaced,
};
use series::KeptSeries;
use table::{SortedMap, SortedSet};
use wiring::{Built, Ports, Signature};
pub use wiring::{Connection, Edge};

/// A computation in the graph, such as a data source, a resampler or an indicator.
///
/// Plugins become nodes through the host. A node can also be any Rust type that implements
/// this trait.
pub trait Node: fmt::Debug {
    /// What each input port needs, in port order. The graph reads this once, when the node is
    /// added or put in another's place.
    fn inputs(&self) -> Vec<Schema>;

    /// What each output port produces, whatever feeds the inputs, in port order. Read once,
    /// like [`inputs`](Self::inputs).
    fn outputs(&self) -> Vec<Schema>;

    /// Whether input port `port` is optional, so the node runs without it (ADR 0105). Read once
    /// for each input, like [`inputs`](Self::inputs). By default every input is required.
    ///
    /// An optional input reads as an empty dataset while nothing is connected to it or its
    /// source has no dataset, as before the source's first reset. The columns are those of the
    /// source's schema, or of the input's own if there is no source. The source's first reset
    /// arrives as a change like any other, without the node
    /// [starting over](Context::starting_over). Connecting or disconnecting the input makes the
    /// node start over.
    ///
    /// The input's schema has to list the key column, so [`Dataset::empty`] can make that
    /// dataset. The graph treats an input whose schema can't as required.
    fn input_is_optional(&self, _port: usize) -> bool {
        false
    }

    /// The schemas of the output ports, in port order, given `inputs`: the schemas of the
    /// outputs feeding each input port, in port order.
    ///
    /// A transform that passes its input's extra columns through, such as Heikin-Ashi keeping
    /// the volume, lists them here. The graph asks once every required input is connected, and
    /// again whenever one of these schemas changes, and drops the connections out of the node
    /// that no longer fit ([`Graph::take_dropped`]). While a required input is unconnected, the
    /// outputs have the schemas from [`outputs`](Self::outputs). For an
    /// [optional](Self::input_is_optional) input that isn't connected, `inputs` has the schema
    /// the node declared.
    ///
    /// Each schema must satisfy the one `outputs` gives for its port, and its tags are always
    /// that port's. An answer that breaks these rules is ignored and `outputs` is used. The
    /// answer must depend only on the node's settings and `inputs`, since a replay or an undo
    /// derives it again. The default is `outputs`.
    fn outputs_for(&self, _inputs: &[Schema]) -> Vec<Schema> {
        self.outputs()
    }

    /// Brings the outputs up to date with the inputs.
    ///
    /// [`Graph::step`] calls this when an input has changed or the node was
    /// [woken](Graph::wake). `inputs` has one entry per input port, each satisfying that port's
    /// schema. The node returns one list of changes per output port, oldest first. An empty
    /// list means the port didn't change, and its consumers aren't woken. Neither are they for
    /// an append of no rows or a revise of no rows with no rows: the graph checks those, then
    /// drops them.
    ///
    /// An append means new rows at the live end. After a change that carries history, on an
    /// input or earlier on the node's own outputs in the same update, the graph passes each
    /// append the node returns on as a revise at the end of the output, since its rows may come
    /// from older data (ADR 0037). A change carries history if it's a reset, if it comes after
    /// one that did, if it's a revise that rewrites a row older than the output's first live
    /// row or puts an older row in its place, or if it's an append dated at or before the last
    /// row that came as history on one of the node's inputs (ADR 0044). A node that
    /// started over with no inputs, or none that had a dataset, had no row to date by, so it is
    /// bound by the time of that step until it starts over again (ADR 0047). A source's change
    /// whose first new row is dated more than its [`live_window`](Self::live_window) before the
    /// step's time carries history too (ADR 0050). The first live row is the first of the rows at the end of the output
    /// that came as appends that carried no history.
    ///
    /// A port's first change must be a [`Change::Reset`]. A node gets a reset on every input,
    /// in place of the changes, when it is new, when one of its inputs was rewired, when it
    /// failed its last update, and when it had to wait for an input. It is then starting over:
    /// [`Context::starting_over`] is `true`, which a node with no inputs can't see otherwise,
    /// and every output it changes must begin with a reset.
    ///
    /// A node that breaks this gets a [`RunError::UnansweredReset`], none of its outputs
    /// change, and it starts over again at its next update. [`Graph::step`] says when that is.
    ///
    /// # Errors
    ///
    /// Whatever the node finds wrong with its inputs or settings.
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError>;

    /// Whether the graph records what this node returns in its [`Journal`]. Read once, like
    /// [`inputs`](Self::inputs).
    ///
    /// Return `true` from nodes whose answers depend on the outside world, such as data sources
    /// and brokers: a replay feeds their recorded answers back instead of calling them
    /// (DESIGN §7). Every other node must give the same answer for the same inputs, time and
    /// random numbers, so a replay can run it again.
    fn journaled(&self) -> bool {
        false
    }

    /// How long before the step's time, in nanoseconds, a row this node brings in can be dated
    /// and still count as live. Read once, like [`inputs`](Self::inputs). Only a source is held
    /// to it (ADR 0050): a node with no inputs, or one while none of its inputs has a dataset, as
    /// when they are all [optional](Self::input_is_optional) and free.
    ///
    /// A source's append, update of the last row or revise whose first new row is dated more
    /// than the window before [`Context::now`] arrived late, as the bars a source fetches after
    /// a reconnect do. It carries history, and so does every other change the source returns in
    /// that update, on any port.
    ///
    /// Set it to how long a row on any of the source's ports stays open plus the feed's delay
    /// plus the wait between steps.
    /// One-minute bars dated when they open, over a feed a second behind, stepped every 100 ms,
    /// need at least 61.1 seconds. The default of 0 suits a source that dates each row at the
    /// step's time, as `RandomWalk` does. Rows keyed by something other than a time are never
    /// held back.
    ///
    /// The graph trusts the value: `u64::MAX` turns the check off. The host must step with its
    /// clock's time in a live session, since the window is measured from it.
    fn live_window(&self) -> u64 {
        0
    }
}

/// What the engine gives a node besides its inputs: the time, its random numbers, and the
/// licence rules of what it has read.
///
/// Nodes read these instead of the wall clock or the OS, so a run can be repeated exactly.
#[derive(Debug)]
pub struct Context<'a> {
    now: Timestamp,
    rng: &'a mut Rng,
    starting_over: bool,
    read_licence: Option<Licence>,
    load_older: Option<Timestamp>,
    update_again: bool,
}

impl<'a> Context<'a> {
    /// Builds a context for updating a node outside a [`Graph`], as a plugin does with the
    /// time and [`starting_over`](Self::starting_over) from the host's request. The caller
    /// seeds `rng`, so the node draws the same numbers as in a graph only if the caller seeds
    /// it the same way.
    #[must_use]
    pub fn new(now: Timestamp, rng: &'a mut Rng, starting_over: bool) -> Self {
        Self {
            now,
            rng,
            starting_over,
            read_licence: None,
            load_older: None,
            update_again: false,
        }
    }

    /// The same context, with `licence` as [`read_licence`](Context::read_licence). Without it,
    /// the context doesn't know what the node has read.
    #[must_use]
    pub fn with_read_licence(self, licence: Licence) -> Self {
        Self {
            read_licence: Some(licence),
            ..self
        }
    }

    /// The same context, asking the node for its rows from `from`, as
    /// [`load_older`](Context::load_older) gives. A plugin passes on the time the host's
    /// Update request carries (ADR 0036).
    #[must_use]
    pub fn with_load_older(self, from: Timestamp) -> Self {
        Self {
            load_older: Some(from),
            ..self
        }
    }
}

impl Context<'_> {
    /// The engine's time for this step, as passed to [`Graph::step`].
    #[must_use]
    pub fn now(&self) -> Timestamp {
        self.now
    }

    /// The node's own random number generator, seeded from the graph's seed and the node's id.
    pub fn rng(&mut self) -> &mut Rng {
        self.rng
    }

    /// Whether the node got resets in place of changes, so every output it changes must begin
    /// with a [`Change::Reset`]. Always `true` for a node's first update.
    #[must_use]
    pub fn starting_over(&self) -> bool {
        self.starting_over
    }

    /// The licence rules of everything the node has read, the rows of this update included:
    /// what [`Graph::read_licence`] gives for it once the update returns. A plugin host hands
    /// it to the host calls the plugin makes during the update, so a sink's write can be
    /// checked against it (ADR 0016).
    ///
    /// `None` if the context doesn't know, as when it was built with [`Context::new`] and no
    /// [`with_read_licence`](Self::with_read_licence). A check must then refuse, as it would for
    /// rules that forbid the use.
    #[must_use]
    pub fn read_licence(&self) -> Option<Licence> {
        self.read_licence
    }

    /// The time the host asked this node to load rows back to, if [`Graph::load_older`] was
    /// called since the node last updated.
    ///
    /// A source that can load them sends the rows it has between this time and its first row as
    /// a [`Change::Revise`] of rows `0..0`, so the rows it sent before keep their place after
    /// them. When the node is [starting over](Self::starting_over), it puts them at the start of
    /// its reset instead, since this is the only time it sees the request. One that can't load
    /// older rows, or has none, ignores the request. `None` for a context built with
    /// [`Context::new`] and no [`with_load_older`](Context::with_load_older).
    ///
    /// [`Dataset::rows_before`] drops the rows of a fetch that the node has sent already.
    #[must_use]
    pub fn load_older(&self) -> Option<Timestamp> {
        self.load_older
    }

    /// Asks the graph to make this node due in the next [`Graph::step`], even if its inputs
    /// don't change and the host doesn't wake it.
    ///
    /// A node that works through history in pieces calls this until it finishes, sending a
    /// [`Change::Reset`] with the first rows and then [`Change::Revise`]s that add rows at the
    /// end, never appends (ADR 0037). While a node is waiting to update again,
    /// [`Graph::feedback_waiting`] returns `true` so the host knows to step again.
    ///
    /// The graph honours the request only if the update succeeds and publishes cleanly. Because
    /// it follows from the node's own update, the journal doesn't record it, and a replay that
    /// runs the node again makes the same request.
    pub fn update_again(&mut self) {
        self.update_again = true;
    }

    /// Whether the node called [`update_again`](Self::update_again) during this update.
    ///
    /// Starts as `false`. A plugin host or SDK reads this after [`Node::update`] returns to
    /// carry the request across the plugin ABI.
    #[must_use]
    pub fn wants_update_again(&self) -> bool {
        self.update_again
    }
}

/// What a node gets on one input port when it updates.
#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    /// The whole input, with `changes` already applied.
    pub dataset: &'a Dataset,
    /// What changed since the node last updated, oldest first. Empty if this input didn't
    /// change.
    pub changes: &'a [Change],
}

/// Why a [`Node`] couldn't update its outputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeError {
    /// What went wrong, for the user.
    pub message: String,
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl core::error::Error for NodeError {}

/// Identifies a node in its [`Graph`]. Nodes are numbered from 0 in the order they were added,
/// and a removed node's number isn't given to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(usize);

impl NodeId {
    /// The node's output port number `port`.
    #[must_use]
    pub fn output(self, port: usize) -> OutputPort {
        OutputPort { node: self, port }
    }

    /// The node's input port number `port`.
    #[must_use]
    pub fn input(self, port: usize) -> InputPort {
        InputPort { node: self, port }
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "node {}", self.0)
    }
}

/// An output port of a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputPort {
    /// The node.
    pub node: NodeId,
    /// The port's number, counting from 0.
    pub port: usize,
}

impl fmt::Display for OutputPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "output {} of {}", self.port, self.node)
    }
}

/// An input port of a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputPort {
    /// The node.
    pub node: NodeId,
    /// The port's number, counting from 0.
    pub port: usize,
}

impl fmt::Display for InputPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "input {} of {}", self.port, self.node)
    }
}

/// Opaque version of a graph output's dataset, from [`Graph::output_version`].
///
/// Equal versions mean the same dataset with no mutation between them, even across different
/// graphs. A reset, append, update or revise that alters the output gives a new version, and
/// clearing the output drops it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct OutputVersion(u64);

static NEXT_OUTPUT_VERSION: AtomicU64 = AtomicU64::new(1);

impl OutputVersion {
    fn next() -> Self {
        Self(NEXT_OUTPUT_VERSION.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Debug for OutputVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OutputVersion(..)")
    }
}

/// One output port's dataset with the version assigned when it was set or mutated.
#[derive(Debug)]
pub(super) struct OutputSlot {
    pub(super) dataset: Dataset,
    pub(super) version: OutputVersion,
}

/// Nodes and the connections between their ports.
///
/// Each input port takes at most one connection. An output port can feed any number of inputs.
#[derive(Debug, Default)]
pub struct Graph {
    /// Every step so far, for [`Graph::replay`]. Its seed seeds each node's random numbers.
    journal: Journal,
    /// The host's edits since the last step, which go into the next step's journal entry.
    edits: Vec<HostEdit>,
    /// Whether the graph records no journal.
    unrecorded: bool,
    /// What undoes and redoes the host's edits.
    history: History,
    /// How many times what [`Graph::save`] returns may have changed. See [`Graph::revision`].
    revision: u64,
    /// The connections dropped because they no longer fit, until [`Graph::take_dropped`]. The
    /// host's copy: each edit's inverse keeps its own list to connect again.
    dropped: Vec<Connection>,
    // These run in parallel: entry `i` of each belongs to node `i`. They are kept apart so
    // `step` can borrow one node mutably while it reads every node's ports and outputs.
    /// The nodes, in the order they were added. `None` for a removed node, whose other entries
    /// are empty: no ports, no outputs and an inbox that is never due.
    nodes: Vec<Option<Box<dyn Node>>>,
    /// Each node's schemas and connections.
    ports: Vec<Ports>,
    /// One entry per output port: its dataset and version, or `None` until the node's first reset.
    outputs: Vec<Vec<Option<OutputSlot>>>,
    /// One entry per output port: its first live row, the first of the rows at the end of its
    /// dataset that came as appends that carried no history, or the row count if none did
    /// (ADR 0044). It starts at 0, which is right for the empty dataset the port's first reset
    /// replaces, and that reset sets it.
    first_live_row: Vec<Vec<usize>>,
    /// The time of the step in which each node last started over while none of its inputs had a
    /// dataset, as a source always does. `None` if one had, or if the node hasn't run yet. It
    /// bounds the node's history until it starts over again ([`Graph::history_ends`]).
    started_at: Vec<Option<Timestamp>>,
    /// The licence rules of everything the node has read, which [`Graph::licence`] adds to
    /// its outputs' own. They only get stricter while the node lives ([`tighten`]).
    read: Vec<Licence>,
    /// What each node has waiting for its next update.
    inboxes: Vec<Inbox>,
    /// Each node's random number generator.
    rngs: Vec<Rng>,
    /// The drawings on the chart, in the order they are drawn (ADR 0038).
    drawings: SortedMap<DrawingId, Drawing>,
    /// The id the next drawing gets: one above every id handed out so far.
    next_drawing: u64,
    /// The windows the host added (ADR 0062).
    windows: SortedSet<WindowId>,
    /// The charts, each in one of `windows`.
    charts: SortedMap<ChartId, ChartState>,
    /// The id the next chart gets: one above every id handed out so far or named by the
    /// history.
    next_chart: u64,
    /// The owner of each node that has one, a chart in `charts` or a window in `windows`.
    owners: SortedMap<NodeId, Owner>,
    /// The settings layers, by the key the host gave each (ADR 0062).
    layers: SortedMap<Vec<u8>, SettingsLayer>,
    /// [`remove_in_group`](Self::remove_in_group), once a node has had an owner or the graph a
    /// layer. The lite web build has neither, so it doesn't link what only that calls (ADR 0068).
    remove_in_group: Option<fn(&mut Self, NodeId) -> bool>,
    /// The series, in the order the panes draw them (ADR 0065), each with what is queued for
    /// it. Each owner is in `charts` or `windows`, and so is each placement's chart.
    series: Vec<KeptSeries>,
    /// The id the next series gets: one above every id handed out so far or named by the
    /// history.
    next_series: u64,
}

impl Graph {
    /// Creates an empty graph with seed 0.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an empty graph whose nodes' random numbers come from `seed`.
    #[must_use]
    pub fn with_seed(seed: u64) -> Self {
        Self {
            journal: Journal::new(seed),
            ..Self::default()
        }
    }

    /// Adds `node`, which the host built from `description`, unconnected, and returns its id.
    /// The node updates in the next [`step`](Self::step) that it can, so a source produces its
    /// first data then.
    ///
    /// The journal records `description`, and a replay or an [undo](Self::undo) builds the node
    /// again from it with the factory they are given, which has to build the same node from it
    /// as the host did. [`add_described`](Self::add_described) builds the node with a factory
    /// in the first place.
    pub fn add_node(&mut self, node: Box<dyn Node>, description: NodeDescription) -> NodeId {
        self.add_built(Built::new(node, description))
    }

    /// Builds a node from `description` with `factory`, and adds it like
    /// [`add_node`](Self::add_node).
    ///
    /// # Errors
    ///
    /// What the factory reports. The graph is left unchanged.
    pub fn add_described(
        &mut self,
        description: NodeDescription,
        factory: &mut dyn NodeFactory,
    ) -> Result<NodeId, NodeError> {
        let node = factory.build(NodeId(self.nodes.len()), &description)?;
        Ok(self.add_node(node, description))
    }

    /// Builds a node from `description` with `factory`, and puts it in `node`'s place, which is
    /// how a node's settings change (ADR 0008).
    ///
    /// The new node keeps the id, and the connections whose ports it still has and whose
    /// schemas still fit.
    ///
    /// It starts over like a new node: it updates in the next step with a reset on every
    /// input, and its random numbers start again from the same seed. Its outputs have no
    /// dataset until it sends a reset. The nodes it still feeds update with resets when it
    /// does. A node whose connection from it was dropped goes on as after
    /// [`disconnect`](Self::disconnect).
    ///
    /// # Errors
    ///
    /// There is no such node, or the factory fails. The graph is left unchanged.
    pub fn replace(
        &mut self,
        node: NodeId,
        description: NodeDescription,
        factory: &mut dyn NodeFactory,
    ) -> Result<(), ReplaceError> {
        let Some(old) = self.recipe(node) else {
            return Err(ReplaceError::NoSuchNode { node });
        };
        let new = factory
            .build(node, &description)
            .map_err(|error| ReplaceError::Build { error })?;
        self.replace_with(node, old, Built::new(new, description));
        Ok(())
    }

    /// Builds `node` and every node downstream of it again from their descriptions with
    /// `factory`, and puts each in its own place with its connections.
    ///
    /// Each restarted node starts over as after [`replace`](Self::replace): it updates in the
    /// next step with a reset on every input, its random numbers start again from its seed,
    /// and its outputs have no dataset until it sends a reset. Its
    /// [`read_licence`](Self::read_licence) record starts again from the default too, since
    /// the node holds no rows read before (ADR 0016). So after a chain switches from a
    /// licensed feed to a free one, restarting the feed's consumer relaxes the chain. Nodes
    /// outside the restarted set keep their records.
    ///
    /// The journal records it as one edit, and a replay restarts the same nodes from the
    /// descriptions its graph holds. An [undo](Self::undo) restarts the same nodes again, as
    /// one step, since what they held before can't come back.
    ///
    /// # Errors
    ///
    /// There is no such node, the factory fails for one of the descriptions, or it builds a
    /// node with other ports than the one it stands for. Every node is built and checked
    /// before any is put in place, so the graph is then left unchanged.
    pub fn restart(
        &mut self,
        node: NodeId,
        factory: &mut dyn NodeFactory,
    ) -> Result<(), RestartError> {
        let Some(set) = self.restart_set(node) else {
            return Err(RestartError::NoSuchNode { node });
        };
        let mut build = |id: NodeId, description: &NodeDescription| {
            let new = factory.build(id, description)?;
            Ok(Built::new(new, description.clone()))
        };
        let rebuilt = build_restart(&set, &mut build)?;
        self.restart_with(node, set, rebuilt);
        Ok(())
    }

    /// Takes `node` out of the graph, with its connections. Returns `false` if there is no
    /// such node.
    ///
    /// The nodes it fed go on as after [`disconnect`](Self::disconnect), and connections
    /// further downstream that relied on a schema it passed on are dropped
    /// ([`take_dropped`](Self::take_dropped)). The other nodes keep their ids.
    ///
    /// The nodes it [owns](Owner::Node) go first, in order of id, except those something else still
    /// reads (ADR 0098). Such a node goes to the first node that reads it, or to the node that owns
    /// that one. If only series read it, it goes to the first chart that draws it, or stays with no
    /// owner if none does. Then the [settings layers](Self::set_layer) scoped to the node go, in
    /// order of key, and its [owner](Self::owner). All of it is in a group with the remove, so one
    /// undo puts back the node, its owner, its layers and the nodes it owned.
    pub fn remove(&mut self, node: NodeId) -> bool {
        match self.remove_in_group {
            Some(remove) => remove(self, node),
            None => self.remove_unowned(node),
        }
    }

    /// Removes `node` with its layers, its owner and the nodes it owns, in a group if it has any,
    /// for [`remove`](Self::remove).
    fn remove_in_group(&mut self, node: NodeId) -> bool {
        let scope = LayerScope::Node(node);
        let owned = self.owners.contains_key(&node);
        let owns = self.owned_by(Owner::Node(node));
        if !self.exists(node) || (!owned && owns.is_empty() && !self.has_layers_scoped(scope)) {
            return self.remove_unowned(node);
        }
        self.begin_group();
        self.release_owned(node, &owns);
        self.remove_layers_scoped(scope);
        self.put_owner(node, None);
        let removed = self.remove_unowned(node);
        self.end_group();
        removed
    }

    /// Takes `node` out of the graph as [`remove`](Self::remove) does, for it and for an undo
    /// or a replay of a remove. Returns `false`, changing nothing, if there is no such node, or
    /// it has an owner or a layer scoped to it.
    fn remove_unowned(&mut self, node: NodeId) -> bool {
        if self.owners.contains_key(&node) || self.has_layers_scoped(LayerScope::Node(node)) {
            return false;
        }
        let Some((description, signature)) = self.recipe(node) else {
            return false;
        };
        let mut wires = self.disconnect_all(node);
        self.reset_slot(node, None);
        let fed: Vec<NodeId> = wires
            .iter()
            .filter(|connection| connection.from.node == node)
            .map(|connection| connection.to.node)
            .collect();
        wires.extend(self.rederive(&fed));
        let restore = InverseEdit::Restore {
            node,
            description,
            signature: Some(signature),
        };
        self.record(HostEdit::Remove { node }, then_connect(restore, wires));
        true
    }

    /// Feeds output port `from` into input port `to`, so `from`'s node runs first in each step
    /// and `to`'s node gets its changes in the same step.
    ///
    /// The next update of `to`'s node is a reset on every input.
    ///
    /// # Errors
    ///
    /// The checks run in this order, and the first failure is returned:
    ///
    /// 1. either port doesn't exist,
    /// 2. `to` is already connected by the user,
    /// 3. the output's schema doesn't satisfy the input's,
    /// 4. the connection would close a cycle: `to`'s node already runs before `from`'s.
    ///
    /// A [view wire](Self::connect_view) into `to` gives way, and an undo of this doesn't bring it
    /// back.
    ///
    /// May drop connections downstream that no longer fit; see
    /// [`take_dropped`](Self::take_dropped).
    pub fn connect(&mut self, from: OutputPort, to: InputPort) -> Result<(), ConnectError> {
        self.connect_users(Connection::forward(from, to))
    }

    /// Feeds output port `from` into input port `to` over a feedback edge: `to`'s node gets the
    /// changes `from`'s node makes in one step at the start of the next, and runs before it.
    /// This is how a strategy reads its broker's fills (DESIGN §6.2, ADR 0042).
    ///
    /// Until `from`'s node sends its first reset on the port, `to` reads an empty dataset with
    /// the columns of `from`'s declared schema ([`Node::outputs`]), so the two nodes don't wait
    /// for each other. The schema is checked against `to`'s as that declared one, never the
    /// one `from`'s node derives, and `to`'s node derives its own schemas from it.
    ///
    /// The next update of `to`'s node is a reset on every input.
    ///
    /// # Errors
    ///
    /// Fails like [`connect`](Self::connect), except that the cycle is in the other direction:
    /// `from`'s node already runs before `to`'s, or the two are the same node. Then fails with
    /// [`ConnectError::NotKeyedByTime`] if the declared schema's key isn't a timestamp, and
    /// with [`ConnectError::NoEmptyDataset`] if the schema has no column of its key's
    /// type, or two columns of one name, so there's no empty dataset to read.
    ///
    /// Every [view wire](Self::connect_view) into `to`'s node gives way, not only one into `to`.
    pub fn connect_feedback(
        &mut self,
        from: OutputPort,
        to: InputPort,
    ) -> Result<(), ConnectError> {
        self.connect_users(Connection::feedback(from, to))
    }

    /// Feeds output port `from` into input port `to` over a view wire, in place of the view wire
    /// that was there: `to`'s node, such as a panel, shows `from` now. The same view wire again
    /// changes nothing.
    ///
    /// Use [`connect`](Self::connect) for a wire that belongs to the workspace, and this for one
    /// that follows what the app shows, such as the account of the chart in front. It makes no
    /// [undo](Self::undo) step, leaves an open group and [`revision`](Self::revision) alone, and
    /// isn't [saved](Self::save). Call it again before the next step after a [`load`](Self::load),
    /// an undo, a redo or any edit of either node: the wire may be gone, and repeating it changes
    /// nothing.
    ///
    /// No undo or redo makes, moves or brings back a view wire. It stays as set last while its two
    /// nodes stay, and goes with either of them. If one is built again, by a
    /// [`restart`](Self::restart) or a [`replace`](Self::replace), the wire stays if it still fits.
    /// When it goes, the input is empty until the app connects it, and
    /// [`take_dropped`](Self::take_dropped) doesn't list it.
    ///
    /// The user's wires win. One into `to`, or a [feedback edge](Self::connect_feedback) into any
    /// input of its node, takes the view wire away, also when an undo or a redo makes it. When the
    /// user's wire goes again, the input is empty.
    ///
    /// Otherwise it is like a [connection](Self::connect): the next update of `to`'s node is a
    /// reset on every input, `from`'s node runs first in each step, and the node reads `from`'s
    /// data under its licence rules. If `from` has no rows yet, the reset of `to` is empty, so
    /// nothing of the old source is left on the screen.
    ///
    /// If the panel can order, as over the desktop host's `connect_panel_to_broker`, make this wire
    /// first and that connection after it. A change of what feeds the panel ends the connection.
    ///
    /// # Errors
    ///
    /// On an error the old view wire stays, so call [`disconnect_view`](Self::disconnect_view), or
    /// the panel keeps showing the old source. The checks run in this order, and the first failure
    /// is returned:
    ///
    /// 1. either port doesn't exist,
    /// 2. `to` is already connected by the user ([`ConnectError::InputTaken`]),
    /// 3. `to`'s node has an output or a feedback edge into it ([`ConnectError::NotForViews`]),
    /// 4. some input of `to`'s node isn't [optional](Node::input_is_optional)
    ///    ([`ConnectError::ViewIntoRequired`]): a node waits while a required input has no rows, so
    ///    it would keep the old source's on the screen,
    /// 5. the output's schema doesn't satisfy the input's.
    pub fn connect_view(&mut self, from: OutputPort, to: InputPort) -> Result<(), ConnectError> {
        let connection = Connection::view(from, to);
        if wiring::is_wired(&self.ports, connection) {
            return Ok(());
        }
        // The node has no outputs, so there are no schemas to derive again.
        self.wire_view(connection)?;
        self.edits.push(HostEdit::ConnectView { from, to });
        Ok(())
    }

    /// Removes the [view wire](Self::connect_view) into input port `port`, and returns the output
    /// port that fed it. The node goes on as after [`disconnect`](Self::disconnect).
    ///
    /// Like `connect_view`, this has no undo step and leaves [`revision`](Self::revision) alone.
    ///
    /// `None` if the port doesn't exist or has no view wire. A wire of the user's stays.
    pub fn disconnect_view(&mut self, port: InputPort) -> Option<OutputPort> {
        let from = self.unwire_view(port)?;
        self.edits.push(HostEdit::DisconnectView { input: port });
        Some(from)
    }

    /// Removes the user's connection into input port `port`, forward or feedback, and returns the
    /// output port that fed it.
    ///
    /// If the port is required, the node waits from then on, until the port is connected again.
    /// Its outputs keep their last datasets meanwhile. They go back to the schemas from
    /// [`Node::outputs`], so the consumers that still fit keep working from those datasets, and
    /// the connections that relied on a derived column are dropped
    /// ([`take_dropped`](Self::take_dropped)).
    ///
    /// If it is [optional](Node::input_is_optional), the node starts over with this input empty,
    /// and derives its schemas from the one it declared for it.
    ///
    /// `None` if the port doesn't exist or the user didn't connect it. A [view
    /// wire](Self::connect_view) stays; [`disconnect_view`](Self::disconnect_view) removes it.
    pub fn disconnect(&mut self, port: InputPort) -> Option<OutputPort> {
        if !wiring::connection_into(&self.ports, port)?.edge.is_users() {
            return None;
        }
        let connection = wiring::disconnect(&mut self.ports, port)?;
        self.unplugged(port);
        let dropped = self.rederive(&[port.node]);
        self.record(
            HostEdit::Disconnect { input: port },
            then_connect(InverseEdit::Connect(connection), dropped),
        );
        Some(connection.from)
    }

    /// The id that the next node added gets. A graph never gives an id to a second node, so it is
    /// above the id of every node the graph has or had, also of one whose add was undone.
    ///
    /// A [load](Self::load) leaves the ids free that its history can bring nodes back in, so this
    /// is above those too. It can be the id of a node that was removed before the save and that no
    /// step of the history knows.
    #[must_use]
    pub fn next_node_id(&self) -> NodeId {
        NodeId(self.nodes.len())
    }

    /// A number that changes whenever an edit, an undo or redo, an ended group or an
    /// [undo limit](Self::set_undo_limit) changes what [`save`](Self::save) returns. Steps,
    /// wakes and [`load_older`](Self::load_older) leave it alone.
    ///
    /// A host that saves only what changed keeps the revision it saved at and compares, instead
    /// of comparing whole saves. Two revisions of one graph that are equal mean an equal save;
    /// different ones mean it may differ, since an undo and its redo put back what was there
    /// and still count. Compare revisions of one graph only: a graph that [`load`](Self::load)
    /// or a replay builds counts from 0 again, so a host takes the revision of the graph it
    /// opened as its saved one.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Notes that what [`save`](Self::save) returns may have changed.
    fn revised(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Whether a feedback edge holds changes for the next step, or a node asked to
    /// [update again](Context::update_again), which makes it due then.
    ///
    /// A host that steps only when it wakes a node should also step while this is `true`, or
    /// a strategy never sees its last fills and a node working in pieces never finishes.
    #[must_use]
    pub fn feedback_waiting(&self) -> bool {
        self.inboxes.iter().any(Inbox::has_next_step)
    }

    /// [`connect`](Self::connect), [`connect_feedback`](Self::connect_feedback) or
    /// [`connect_view`](Self::connect_view), by the connection's edge.
    fn connect_with(&mut self, connection: Connection) -> Result<(), ConnectError> {
        if !connection.edge.is_users() {
            return self.connect_view(connection.from, connection.to);
        }
        self.connect_users(connection)
    }

    /// [`connect_with`](Self::connect_with) for a connection of the user's.
    fn connect_users(&mut self, connection: Connection) -> Result<(), ConnectError> {
        self.wire(connection)?;
        let dropped = self.rederive(&[connection.to.node]);
        self.record(
            connect_edit(connection),
            then_connect(
                InverseEdit::Disconnect {
                    input: connection.to,
                },
                dropped,
            ),
        );
        Ok(())
    }

    /// Asks `node` to update in the next [`step`](Self::step), even if its inputs haven't
    /// changed. The host wakes a source when it has new data.
    ///
    /// Returns `false` if there is no such node. A wake leaves nothing to undo, so it isn't
    /// part of the [history](Self::undo).
    pub fn wake(&mut self, node: NodeId) -> bool {
        if !self.exists(node) {
            return false;
        }
        self.wake_inbox(node);
        self.edits.push(HostEdit::Wake { node });
        true
    }

    /// Whether a change that reaches `node` in the next [`step`](Self::step) would be lost, since
    /// the node starts over: it gets a reset on every input in place of the changes
    /// ([`Node::update`] lists when), or it can't update in that step and starts over later, as
    /// while a required input is unconnected or its source has no dataset. `None` if there is no
    /// such node.
    ///
    /// The answer holds whatever the other nodes do in the step, until an edit changes it. A host
    /// asks this right before a step when a change must reach `node` as what it is: an order placed
    /// by hand has to arrive as an append (ADR 0105).
    #[must_use]
    pub fn will_start_over(&self, node: NodeId) -> Option<bool> {
        let inbox = self.inboxes.get(node.0)?;
        if !self.exists(node) {
            return None;
        }
        let stand_ins = stand_ins(&self.ports, node, &self.outputs);
        let can_update = input_datasets(&self.ports, node, &self.outputs, &stand_ins).is_some();
        Some(inbox.needs_reset || !can_update)
    }

    /// Asks source `node` for its rows from `from` up to its current first row, and wakes it
    /// for the next [`step`](Self::step). The host calls this when the user scrolls to the start
    /// of a chart's data, and the node reads `from` from [`Context::load_older`].
    ///
    /// Two requests before the node updates count as one, for the earlier time. Returns `false`
    /// if there is no such node. Like a wake, the request is journaled, so a replay asks again,
    /// and it leaves nothing to undo.
    pub fn load_older(&mut self, node: NodeId, from: Timestamp) -> bool {
        if !self.exists(node) {
            return false;
        }
        if let Some(inbox) = self.inboxes.get_mut(node.0) {
            inbox.ask_older(from);
        }
        self.edits.push(HostEdit::LoadOlder { node, from });
        true
    }

    /// [`add_node`](Self::add_node) with a node already built.
    fn add_built(&mut self, node: Built) -> NodeId {
        let description = node.description.clone();
        let id = self.insert_slot(Some(node));
        self.rederive(&[id]);
        self.record(
            HostEdit::Add {
                node: id,
                description,
            },
            vec![InverseEdit::Remove { node: id }],
        );
        id
    }

    /// Puts `new` in `node`'s place, for [`replace`](Self::replace) and for an undo or a replay
    /// of one. `old` is how to build the node it replaces, and the ports that node declared.
    fn replace_with(&mut self, node: NodeId, old: (NodeDescription, Signature), new: Built) {
        let description = new.description.clone();
        let mut views = self.connections(node);
        views.retain(|connection| !connection.is_users());
        let wires = self.disconnect_all(node);
        self.reset_slot(node, Some(new));
        // Connecting again runs every check `connect` does, so only the connections that fit
        // the new ports come back. They are a subset of the old ones, so none closes a cycle.
        // The inputs go first, so the outputs have the schemas derived from them when the
        // connections out of them are checked.
        let (into, out_of): (Vec<_>, Vec<_>) = wires
            .iter()
            .partition(|connection| connection.to.node == node);
        for &connection in &into {
            let _refused = self.wire(connection);
        }
        self.rederive(&[node]);
        for &connection in &out_of {
            let _refused = self.wire(connection);
        }
        // A view wire that no longer fits is gone: neither the undo nor `take_dropped` has it.
        for connection in views {
            let _refused = self.wire_view(connection);
        }
        // Putting the old node back keeps the wires that are left, since they fit it, so only
        // the dropped ones need connecting again: the ones the new node refused, then the ones
        // dropped downstream. `rederive` lists its own drops for `take_dropped`; the refused
        // ones are added here.
        let refused: Vec<_> = wires
            .into_iter()
            .filter(|&connection| !wiring::is_wired(&self.ports, connection))
            .collect();
        self.dropped.extend(refused.iter().copied());
        let fed: Vec<NodeId> = out_of.iter().map(|connection| connection.to.node).collect();
        let dropped_downstream = self.rederive(&fed);
        let dropped = refused.into_iter().chain(dropped_downstream);
        let (old, signature) = old;
        let put_back = InverseEdit::Replace {
            node,
            description: old,
            signature: Some(signature),
        };
        let inverse = then_connect(put_back, dropped);
        self.record(HostEdit::Replace { node, description }, inverse);
    }

    /// Puts `new` in removed `node`'s slot, for an undo or a replay of one.
    fn restore_with(&mut self, node: NodeId, new: Built) {
        let description = new.description.clone();
        self.reset_slot(node, Some(new));
        self.rederive(&[node]);
        self.record(
            HostEdit::Restore { node, description },
            vec![InverseEdit::Remove { node }],
        );
    }

    /// Puts `built`, one node per entry of `set`, in place of the nodes `set` lists, for
    /// [`restart`](Self::restart) and for an undo or a replay of one. `node` is the node the
    /// restart started from.
    fn restart_with(&mut self, node: NodeId, set: Vec<Rebuild>, built: Vec<Built>) {
        for (rebuild, new) in set.iter().zip(built) {
            self.restart_slot(rebuild.node, new);
        }
        // The restarted nodes have the descriptions and ports of the ones they replace, so
        // restarting the same set again is the undo.
        self.record(
            HostEdit::Restart { node },
            vec![InverseEdit::Restart {
                node,
                rebuilds: set,
            }],
        );
    }

    /// Puts `new` in slot `id` as if it were new, keeping the slot's connections and output
    /// schemas. `new` has the ports of the node it replaces, and derives its schemas from the
    /// same settings and inputs ([`Node::outputs_for`]), so every connection still fits.
    ///
    /// A node that a view wire feeds isn't restarted with its source, so it starts over instead.
    fn restart_slot(&mut self, id: NodeId, new: Built) {
        let Some(ports) = self.ports.get_mut(id.0) else {
            return;
        };
        let sources = mem::take(&mut ports.sources);
        let consumers = mem::take(&mut ports.consumers);
        let outputs = mem::take(&mut ports.outputs);
        self.reset_slot(id, Some(new));
        if let Some(ports) = self.ports.get_mut(id.0) {
            ports.sources = sources;
            ports.consumers = consumers;
            ports.outputs = outputs;
        }
        for wire in wiring::consumer_connections(&self.ports, id) {
            if !wire.edge.is_users()
                && let Some(inbox) = self.inboxes.get_mut(wire.to.node.0)
            {
                inbox.rewired();
            }
        }
    }

    /// The nodes a restart of `node` builds again: `node` and every node it feeds, directly or
    /// through others, by id, each with how to build it and the ports it declared. `None` if
    /// there is no such node.
    ///
    /// It doesn't follow view wires, or an undo of the restart would depend on what a panel showed
    /// at the time.
    fn restart_set(&self, node: NodeId) -> Option<Vec<Rebuild>> {
        if !self.exists(node) {
            return None;
        }
        let mut seen = vec![false; self.nodes.len()];
        let mut pending = vec![node];
        while let Some(next) = pending.pop() {
            let Some(slot) = seen.get_mut(next.0) else {
                continue;
            };
            if *slot {
                continue;
            }
            *slot = true;
            let wires = self.user_connections_from(next).into_iter();
            pending.extend(wires.map(|wire| wire.to.node));
        }
        seen.into_iter()
            .enumerate()
            .filter_map(|(id, included)| included.then_some(NodeId(id)))
            .map(|id| {
                let (description, signature) = self.recipe(id)?;
                Some(Rebuild {
                    node: id,
                    description,
                    signature: Some(signature),
                })
            })
            .collect()
    }

    /// Journals `edit`, and adds `inverse`, the edits that undo it, to the history.
    fn record(&mut self, edit: HostEdit, inverse: Vec<InverseEdit>) {
        self.revised();
        self.history.note(&edit, &inverse);
        self.edits.push(edit);
        self.history.record(inverse);
    }

    /// Removes every connection into and out of `node`, and returns the user's in the order
    /// [`wiring::disconnect_all`] does. The changes a feedback edge among them held for the next
    /// step go too.
    fn disconnect_all(&mut self, node: NodeId) -> Vec<Connection> {
        let mut connections = wiring::disconnect_all(&mut self.ports, node);
        for connection in &connections {
            self.unplugged(connection.to);
        }
        connections.retain(Connection::is_users);
        connections
    }

    /// Drops the changes input `port` holds for the next step, and any pending
    /// [`Context::update_again`] request on its node, once nothing feeds `port`. If `port` is
    /// optional, its node starts over in the next step, since the input is empty now.
    ///
    /// Its flag in [`NextStep::history`](run::NextStep) can stay: the port is unconnected, so
    /// the node waits and drops it, or the node starts over.
    fn unplugged(&mut self, port: InputPort) {
        let Some(inbox) = self.inboxes.get_mut(port.node.0) else {
            return;
        };
        inbox.drop_next_step(port.port);
        if wiring::empty_input(&self.ports, port).is_some() {
            inbox.rewired();
        }
    }

    /// [`connect_with`](Self::connect_with) without recording it or deriving schemas again. The
    /// view wires that give way leave no edit in the journal, since a replay of the edit that
    /// calls this takes them away too.
    fn wire(&mut self, connection: Connection) -> Result<(), ConnectError> {
        wiring::check(&self.ports, connection)?;
        // The view wire into the same input gives way, and for a feedback edge every one into the
        // same node, since no node with a feedback edge into it has any.
        let Connection { to, edge, .. } = connection;
        for port in 0..wiring::input_count(&self.ports, to.node) {
            if port == to.port || edge == Edge::Feedback {
                self.unwire_view(to.node.input(port));
            }
        }
        wiring::connect(&mut self.ports, connection);
        // A dropped connection made again, by an undo or by the host, is no longer dropped.
        self.dropped.retain(|&dropped| dropped != connection);
        if let Some(inbox) = self.inboxes.get_mut(connection.to.node.0) {
            inbox.rewired();
        }
        Ok(())
    }

    /// [`wire`](Self::wire) for a view wire, which only some nodes can have. The user's go another
    /// way, so that a build which never connects a view wire doesn't have these checks.
    fn wire_view(&mut self, connection: Connection) -> Result<(), ConnectError> {
        wiring::check_view(&self.ports, connection)?;
        self.wire(connection)
    }

    /// Removes the view wire into `port`, and returns the output that fed it. `None` if there is
    /// none.
    fn unwire_view(&mut self, port: InputPort) -> Option<OutputPort> {
        let connection = wiring::connection_into(&self.ports, port)?;
        if connection.is_users() {
            return None;
        }
        wiring::disconnect(&mut self.ports, port);
        self.unplugged(port);
        Some(connection.from)
    }

    /// How to build `node` again, and the ports it declared, which a node built again has to
    /// declare too. `None` if there is no such node.
    fn recipe(&self, node: NodeId) -> Option<(NodeDescription, Signature)> {
        let ports = self.ports.get(node.0)?;
        Some((ports.description.clone()?, ports.signature()))
    }

    /// Adds `node` with no connections and a fresh state, and returns its id. With `None` the
    /// id stays empty, as if its node had been removed.
    fn insert_slot(&mut self, node: Option<Built>) -> NodeId {
        let id = NodeId(self.nodes.len());
        // Placeholders, which `reset_slot` replaces.
        self.nodes.push(None);
        self.ports.push(Ports::default());
        self.outputs.push(Vec::new());
        self.first_live_row.push(Vec::new());
        self.started_at.push(None);
        self.read.push(Licence::default());
        self.inboxes.push(Inbox::new(0));
        self.rngs.push(Rng::new(0));
        self.reset_slot(id, node);
        id
    }

    /// Puts `node` in slot `id`, unconnected, as if it were new: it updates in the next step
    /// with resets, and its random numbers start from its seed. With `None` the slot stays
    /// empty, for a removed node.
    ///
    /// The slot's connections must already be removed, from both ends. Every list has the
    /// slot, since `insert` pushes to all of them.
    fn reset_slot(&mut self, id: NodeId, node: Option<Built>) {
        let (
            Some(slot),
            Some(ports),
            Some(outputs),
            Some(first_live_row),
            Some(started_at),
            Some(read),
            Some(inbox),
            Some(rng),
        ) = (
            self.nodes.get_mut(id.0),
            self.ports.get_mut(id.0),
            self.outputs.get_mut(id.0),
            self.first_live_row.get_mut(id.0),
            self.started_at.get_mut(id.0),
            self.read.get_mut(id.0),
            self.inboxes.get_mut(id.0),
            self.rngs.get_mut(id.0),
        )
        else {
            return;
        };
        let (node, new_ports) = match node {
            Some(built) => {
                let (node, ports) = built.into_slot();
                (Some(node), ports)
            }
            None => (None, Ports::default()),
        };
        *ports = new_ports;
        outputs.clear();
        outputs.resize_with(ports.outputs.len(), || None);
        *first_live_row = vec![0; ports.outputs.len()];
        *started_at = None;
        *read = Licence::default();
        *inbox = if node.is_some() {
            Inbox::new(ports.inputs.len())
        } else {
            Inbox::never_due()
        };
        // usize is at most 64 bits on every target Rust supports.
        let stream = u64::try_from(id.0).unwrap_or(u64::MAX);
        *rng = Rng::new(stream_seed(self.journal.seed, stream));
        *slot = node;
    }

    /// Whether `node` is in the graph: it was added, and not removed since.
    fn exists(&self, node: NodeId) -> bool {
        self.nodes.get(node.0).is_some_and(Option::is_some)
    }

    /// Whether `node` was added and then removed.
    pub(crate) fn is_removed(&self, node: NodeId) -> bool {
        self.nodes.get(node.0).is_some_and(Option::is_none)
    }

    /// [`wake`](Self::wake) without recording it.
    fn wake_inbox(&mut self, node: NodeId) {
        if let Some(inbox) = self.inboxes.get_mut(node.0) {
            inbox.woken = true;
        }
    }

    /// The order [`step`](Self::step) visits the nodes in.
    ///
    /// Every node comes after the nodes feeding it over forward edges, and before the nodes
    /// feeding it over feedback edges. Among nodes that are ready at the same time, the one
    /// added first goes first, so the same graph always gives the same order.
    #[must_use]
    pub fn order(&self) -> Vec<NodeId> {
        let after = wiring::must_run_after(&self.ports);
        let mut waiting_on = vec![0_usize; self.nodes.len()];
        for next in after.iter().flatten() {
            if let Some(count) = waiting_on.get_mut(next.0) {
                *count += 1;
            }
        }
        // A min-heap hands out the lowest ready id first, which is what makes the order stable,
        // without instantiating `BTreeSet<NodeId>` in the lite `.wasm` (#527).
        let mut ready: BinaryHeap<Reverse<NodeId>> = BinaryHeap::new();
        for (node, &waiting) in waiting_on.iter().enumerate() {
            if waiting == 0 {
                ready.push(Reverse(NodeId(node)));
            }
        }
        let mut order = Vec::with_capacity(self.nodes.len());
        while let Some(Reverse(node)) = ready.pop() {
            order.push(node);
            let Some(nexts) = after.get(node.0) else {
                continue;
            };
            for &next in nexts {
                let Some(count) = waiting_on.get_mut(next.0) else {
                    continue;
                };
                // Queue `next` when this was its last unmet input. Checking before the decrement
                // means a node can't be queued twice, even if the count is ever wrong.
                if *count == 1 {
                    ready.push(Reverse(next));
                }
                *count = count.saturating_sub(1);
            }
        }
        order
    }

    /// Updates every node that was woken or has changes on its inputs, in
    /// [`order`](Self::order), at time `now`.
    ///
    /// `now` is what [`Context::now`] tells the nodes. The host picks it, usually from the wall
    /// clock, and it shouldn't go back. Each step is added to the [`journal`](Self::journal).
    ///
    /// A node's changes reach its consumers in the same step, because they come later in the
    /// order. Changes over a feedback edge are the exception: they arrive at the start of the
    /// next step (ADR 0042).
    ///
    /// A node waits, without an error, while an input is unconnected or its source has
    /// produced nothing yet, unless the input is [optional](Node::input_is_optional).
    /// [`Node::update`] says when a node gets resets instead of changes.
    ///
    /// # Errors
    ///
    /// Every node that failed, in the order they ran. One failure doesn't stop the others.
    ///
    /// A failed node's outputs keep the changes it returned before the bad one, and its
    /// consumers get those same changes, so every cached dataset matches what was sent
    /// downstream. A node with several outputs can fail with some ports changed and others
    /// not. If it had already changed an output, the graph wakes it for the next step, where it
    /// starts over and resets every output. That retry happens once: a node that fails while
    /// starting over, or before changing anything, waits for an input change or a host wake.
    pub fn step(&mut self, now: Timestamp) -> Result<(), Vec<RunError>> {
        // A repair is for load time: the first step ends the time a repair can start.
        self.history.repairable = false;
        self.run_step(now, None)
    }

    /// Repeats one step from another graph's [`Journal`].
    ///
    /// A journal replays by calling this for each of its steps in order, on a graph created
    /// empty with the journal's seed. The edits build the graph, with `factory` building each
    /// node from its description. The factory has to build the same node from the same
    /// description each time, as the one that built the recorded graph did. A journal handed
    /// over in parts by [`take_journal`](Self::take_journal) replays part after part into the
    /// same graph.
    ///
    /// The host's edits are applied first, in the order they were made. The step then runs at
    /// the recorded time. Journaled nodes aren't called: each one that updated in the recorded
    /// step gets its recorded result back, and the others don't update. The rest of the graph
    /// runs as in [`step`](Self::step). The edits and the step are added to this graph's
    /// journal too.
    ///
    /// A replay builds the [undo history](Self::undo) as the recorded graph did: its edits go
    /// into the history, and it follows the journal's marks for groups, undos, redos and
    /// histories set by a load (ADR 0045). With the same [limit](Self::set_undo_limit), a
    /// replay from an empty graph ends with the recorded graph's history. If the step on top
    /// of this history isn't the one a recorded undo took back, the history is cleared.
    ///
    /// A journal cut off inside a group, as a crash leaves it, replays with that group open.
    /// Take it back with [`abandon_group`](Self::abandon_group) before using the graph, so that
    /// what the group only tried, such as the palette's preview of a plugin, isn't kept.
    ///
    /// # Errors
    ///
    /// The first edit that can't be applied, in which case the edits before it stay applied and
    /// the step doesn't run. The graph then no longer matches the recorded one, so a new replay
    /// has to start from an empty graph. Otherwise the node failures, as for
    /// [`step`](Self::step): a recorded error is reported again.
    pub fn replay(
        &mut self,
        recorded: &JournalStep,
        factory: &mut dyn NodeFactory,
    ) -> Result<(), ReplayError> {
        let mut build = |id: NodeId, description: &NodeDescription| {
            let node = factory.build(id, description)?;
            Ok(Built::new(node, description.clone()))
        };
        recorded
            .edits
            .iter()
            .try_for_each(|edit| self.apply(edit, &mut build))?;
        self.run_step(recorded.now, Some(recorded))
            .map_err(ReplayError::Run)
    }

    /// Makes `edit` again for [`apply`](Self::apply), if it is one that builds no node and
    /// walks no history. Returns whether it found what the edit changes, or `None`, changing
    /// nothing, for an edit it doesn't handle, which `apply` never sends it.
    fn apply_without_build(&mut self, edit: &HostEdit) -> Option<bool> {
        let made = match edit {
            HostEdit::AddDrawing { id, drawing } => self.put_drawing(*id, drawing.clone()),
            HostEdit::SetDrawing { id, state } => self.set_drawing_state(*id, state.clone()),
            HostEdit::RemoveDrawing { id } => self.remove_drawing(*id).is_some(),
            HostEdit::AddWindow { id } => self.add_window(*id),
            HostEdit::RemoveWindow { id } => self.remove_empty_window(*id),
            HostEdit::AddChart { id, chart } => self.put_chart(*id, chart.clone()),
            HostEdit::SetChart { id, chart } => self.set_chart(*id, chart.clone()).is_ok(),
            HostEdit::RemoveChart { id } => self.remove_unowning_chart(*id).is_some(),
            HostEdit::SetOwner { node, owner } => self.put_owner(*node, *owner),
            HostEdit::SetLayer { key, layer } => self.put_layer(key.clone(), layer.clone()),
            HostEdit::RemoveLayer { key } => self.remove_layer(key).is_some(),
            HostEdit::App(edit) => {
                self.put_app_edit(edit.clone());
                true
            }
            HostEdit::AddSeries { id, at, series } => {
                self.put_series(*id, *at, Series::clone(series))
            }
            HostEdit::SetSeries { id, series } => {
                self.set_series(*id, Series::clone(series)).is_ok()
            }
            HostEdit::RemoveSeries { id } => self.remove_unlayered_series(*id).is_some(),
            HostEdit::MoveSeries { id, to } => self.move_series(*id, *to).is_ok(),
            HostEdit::LoadOlder { node, from } => self.load_older(*node, *from),
            HostEdit::Reserve { node } => self.reserve_at(*node),
            HostEdit::BeginGroup { label } => {
                self.replay_begin_group(label.as_deref());
                true
            }
            HostEdit::ReopenStep { node } => self.replay_reopen_step(*node),
            HostEdit::EndGroup => {
                self.end_group();
                true
            }
            HostEdit::SetHistory { history } => {
                self.set_history(history.clone());
                true
            }
            HostEdit::Add { .. }
            | HostEdit::Replace { .. }
            | HostEdit::Remove { .. }
            | HostEdit::Restore { .. }
            | HostEdit::Restart { .. }
            | HostEdit::Connect { .. }
            | HostEdit::ConnectFeedback { .. }
            | HostEdit::Disconnect { .. }
            | HostEdit::ConnectView { .. }
            | HostEdit::DisconnectView { .. }
            | HostEdit::Wake { .. }
            | HostEdit::AbandonGroup { .. }
            | HostEdit::Undo { .. }
            | HostEdit::Redo { .. } => return None,
        };
        Some(made)
    }

    /// Makes `edit` again, for [`replay`](Self::replay) and [`undo`](Self::undo). `build`
    /// builds each node the edit adds or puts in place. An undo makes no edit that marks the
    /// history.
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of edit")]
    fn apply(
        &mut self,
        edit: &HostEdit,
        build: &mut dyn FnMut(NodeId, &NodeDescription) -> Result<Built, NodeError>,
    ) -> Result<(), ReplayError> {
        let diverged = || ReplayError::Diverged { edit: edit.clone() };
        // For the edits that report whether they found what they change.
        let found = |made: bool| made.then_some(()).ok_or_else(diverged);
        let mut build_node =
            |id, described| build(id, described).map_err(|error| ReplayError::Build { error });
        match edit {
            HostEdit::Add { node, description } => {
                // Ids are handed out in order, so a graph that didn't start empty, or got the
                // steps out of order, gives the node another id.
                if *node != NodeId(self.nodes.len()) {
                    return Err(diverged());
                }
                self.add_built(build_node(*node, description)?);
                Ok(())
            }
            HostEdit::Replace { node, description } => {
                let Some(old) = self.recipe(*node) else {
                    return Err(diverged());
                };
                self.replace_with(*node, old, build_node(*node, description)?);
                Ok(())
            }
            HostEdit::Remove { node } => found(self.remove_unowned(*node)),
            HostEdit::Restore { node, description } => {
                if !self.is_removed(*node) {
                    return Err(diverged());
                }
                self.restore_with(*node, build_node(*node, description)?);
                Ok(())
            }
            HostEdit::Connect { from, to } => found(self.connect(*from, *to).is_ok()),
            HostEdit::ConnectFeedback { from, to } => {
                found(self.connect_feedback(*from, *to).is_ok())
            }
            HostEdit::Disconnect { input } => found(self.disconnect(*input).is_some()),
            HostEdit::ConnectView { from, to } => found(self.connect_view(*from, *to).is_ok()),
            HostEdit::DisconnectView { input } => found(self.disconnect_view(*input).is_some()),
            HostEdit::Restart { node } => self.apply_restart(edit, *node, build),
            HostEdit::Wake { node } => found(self.wake(*node)),
            HostEdit::AddDrawing { .. }
            | HostEdit::SetDrawing { .. }
            | HostEdit::RemoveDrawing { .. }
            | HostEdit::AddWindow { .. }
            | HostEdit::RemoveWindow { .. }
            | HostEdit::AddChart { .. }
            | HostEdit::SetChart { .. }
            | HostEdit::RemoveChart { .. }
            | HostEdit::SetOwner { .. }
            | HostEdit::SetLayer { .. }
            | HostEdit::RemoveLayer { .. }
            | HostEdit::App(_)
            | HostEdit::AddSeries { .. }
            | HostEdit::SetSeries { .. }
            | HostEdit::RemoveSeries { .. }
            | HostEdit::MoveSeries { .. }
            | HostEdit::LoadOlder { .. }
            | HostEdit::Reserve { .. }
            | HostEdit::BeginGroup { .. }
            | HostEdit::ReopenStep { .. }
            | HostEdit::EndGroup
            | HostEdit::SetHistory { .. } => {
                let made = self.apply_without_build(edit);
                // `apply_without_build` handles every edit this arm sends it, so `None` is a bug
                // in this match. Release builds report it as a divergence rather than a crash.
                debug_assert!(made.is_some(), "apply_without_build doesn't handle {edit}");
                made.map_or_else(|| Err(diverged()), found)
            }
            HostEdit::AbandonGroup { edits } => self.replay_abandon(edits, build),
            HostEdit::Undo { edits } => self.replay_step(edits, build, Direction::Undo),
            HostEdit::Redo { edits } => self.replay_step(edits, build, Direction::Redo),
        }
    }

    /// Makes `edit`, a restart of `node`, for [`apply`](Self::apply).
    fn apply_restart(
        &mut self,
        edit: &HostEdit,
        node: NodeId,
        build: &mut dyn FnMut(NodeId, &NodeDescription) -> Result<Built, NodeError>,
    ) -> Result<(), ReplayError> {
        let diverged = || ReplayError::Diverged { edit: edit.clone() };
        let set = self.restart_set(node).ok_or_else(diverged)?;
        let rebuilt = build_restart(&set, build).map_err(|error| match error {
            RestartError::NoSuchNode { .. } => diverged(),
            RestartError::Build { error, .. } => ReplayError::Build { error },
            RestartError::OtherPorts { .. } => ReplayError::OtherPorts { edit: edit.clone() },
        })?;
        self.restart_with(node, set, rebuilt);
        Ok(())
    }

    /// The steps run so far, with what the journaled nodes returned in each.
    #[must_use]
    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// Records no journal from now on, and drops the one so far. The graph can't be replayed then.
    ///
    /// For a graph that nobody replays and that runs for as long as the app does, whose journal
    /// would grow all that time.
    pub fn stop_recording(&mut self) {
        self.unrecorded = true;
        let _dropped = self.take_journal();
    }

    /// Hands over the journal and starts an empty one, so a long session can save it in parts.
    /// Edits made since the last step stay, for the next step.
    pub fn take_journal(&mut self) -> Journal {
        let empty = Journal::new(self.journal.seed);
        mem::replace(&mut self.journal, empty)
    }

    /// A hash of every output's dataset, for checking that two runs agree.
    ///
    /// It is the same on every platform. It covers each output's columns, values and key,
    /// counts outputs that have no dataset yet, and treats every NaN as the same value.
    #[must_use]
    pub fn outputs_hash(&self) -> u64 {
        let mut hasher = StableHasher::new();
        for output in self.outputs.iter().flatten() {
            hasher.write_present(output.is_some());
            if let Some(slot) = output {
                hasher.write_dataset(&slot.dataset);
            }
        }
        hasher.finish()
    }

    /// The dataset on output port `port`.
    ///
    /// `None` if the port doesn't exist or its node hasn't sent a reset on it yet.
    #[must_use]
    pub fn output(&self, port: OutputPort) -> Option<&Dataset> {
        self.outputs
            .get(port.node.0)?
            .get(port.port)?
            .as_ref()
            .map(|slot| &slot.dataset)
    }

    /// The opaque version of the dataset on output port `port`.
    ///
    /// `None` if the port doesn't exist or has no dataset yet. Changes whenever a reset, append,
    /// update or revise alters the output, and never matches an output from another graph.
    #[must_use]
    pub fn output_version(&self, port: OutputPort) -> Option<OutputVersion> {
        self.outputs
            .get(port.node.0)?
            .get(port.port)?
            .as_ref()
            .map(|slot| slot.version)
    }

    /// The uses output `port`'s dataset may be put to. A use is forbidden if any of the
    /// dataset's columns forbids it, or anything its node has read does (ADR 0016).
    ///
    /// Exports ask this rather than [`Dataset::licence`], which sees only the dataset's own
    /// columns. `None` if the port doesn't exist or has no dataset yet.
    #[must_use]
    pub fn licence(&self, port: OutputPort) -> Option<Licence> {
        let dataset = self.output(port)?;
        let read = self.read.get(port.node.0).copied().unwrap_or_default();
        Some(dataset.licence().and(read))
    }

    /// The uses the licences of everything `node` has read allow, since the node was added,
    /// last replaced or last [restarted](Self::restart). The rules only get stricter; ADR 0016
    /// says how the graph keeps them.
    ///
    /// A sink has no outputs, so the host checks the sink's writes against this rather than
    /// trusting the plugin to check. During the sink's update the graph is busy, so the node
    /// gets the same rules as [`Context::read_licence`], and a plugin host hands them to the
    /// host calls made during it. Rows a plugin brings in another
    /// way, through `storage`, `read-graph` or the bus, aren't counted: approving those
    /// permissions covers them (DESIGN §8). `None` if there is no such node.
    #[must_use]
    pub fn read_licence(&self, node: NodeId) -> Option<Licence> {
        if self.exists(node) {
            self.read.get(node.0).copied()
        } else {
            None
        }
    }

    /// Every node in the graph with the description it was built from, in the order of their
    /// ids. A removed node isn't listed.
    ///
    /// A host uses it to find the nodes that run a plugin and rebuild them from a new module,
    /// and a graph inspector can list the nodes with it.
    pub fn descriptions(&self) -> impl Iterator<Item = (NodeId, &NodeDescription)> {
        self.ports
            .iter()
            .enumerate()
            .filter_map(|(id, ports)| Some((NodeId(id), ports.description.as_ref()?)))
    }

    /// The description `node` was built from, or `None` if the graph doesn't have the node.
    #[must_use]
    pub fn description(&self, node: NodeId) -> Option<&NodeDescription> {
        self.ports.get(node.0)?.description.as_ref()
    }

    /// The schemas of `node`'s input ports, as the node declared them, or `None` if the graph
    /// doesn't have the node. A source has none.
    #[must_use]
    pub fn inputs(&self, node: NodeId) -> Option<&[Schema]> {
        let ports = self.ports.get(node.0)?;
        ports.description.as_ref()?;
        Some(&ports.inputs)
    }

    /// The schemas of `node`'s output ports, as they are derived from its inputs now, or `None`
    /// if the graph doesn't have the node. A sink has none.
    #[must_use]
    pub fn outputs(&self, node: NodeId) -> Option<&[Schema]> {
        let ports = self.ports.get(node.0)?;
        ports.description.as_ref()?;
        Some(&ports.outputs)
    }

    /// The connections into `node`, by input port, then those out of it, so a host that puts
    /// another node in its place can move them. Empty if the graph doesn't have the node.
    ///
    /// [View wires](Self::connect_view) are among them. To follow only what the user wired, use
    /// [`user_connections_from`](Self::user_connections_from) or [`Edge::is_users`].
    #[must_use]
    pub fn connections(&self, node: NodeId) -> Vec<Connection> {
        wiring::connections_of(&self.ports, node)
    }

    /// The user's connections out of `node`, by output port, without the
    /// [view wires](Self::connect_view). Empty if the graph doesn't have the node.
    #[must_use]
    pub fn user_connections_from(&self, node: NodeId) -> Vec<Connection> {
        let mut connections = wiring::consumer_connections(&self.ports, node);
        connections.retain(Connection::is_users);
        connections
    }

    /// One step at time `now`: live when `recorded` is `None`, otherwise a replay of it.
    fn run_step(
        &mut self,
        now: Timestamp,
        recorded: Option<&JournalStep>,
    ) -> Result<(), Vec<RunError>> {
        let mut errors = Vec::new();
        let mut entries = Vec::new();
        for inbox in &mut self.inboxes {
            inbox.deliver_next_step();
        }
        for id in self.order() {
            let (entry, error) = self.step_node(id, now, recorded);
            if let Some(entry) = entry {
                entries.push(entry);
            }
            if let Some(error) = error {
                errors.push(error);
            }
        }
        let edits = mem::take(&mut self.edits);
        if !self.unrecorded {
            self.journal.steps.push(JournalStep {
                edits,
                now,
                entries,
            });
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Runs one node inside [`run_step`](Self::run_step), returning its journal entry if it is
    /// journaled and its error if it failed.
    fn step_node(
        &mut self,
        id: NodeId,
        now: Timestamp,
        recorded: Option<&JournalStep>,
    ) -> (Option<JournalEntry>, Option<RunError>) {
        let due = self.inboxes.get(id.0).is_some_and(Inbox::is_due);
        let replayed = match plan(id, self.is_journaled(id), recorded) {
            Plan::Live if due => None,
            Plan::Recorded(result) => Some(result),
            // Live, a due node only goes unrecorded when it had to wait for an input.
            Plan::NotRecorded if due => {
                self.wait_for_reset(id);
                return (None, None);
            }
            Plan::Live | Plan::NotRecorded => return (None, None),
        };
        let Update::Ran(ran) = self.update_node(id, now, replayed) else {
            self.wait_for_reset(id);
            return (None, None);
        };
        if ran.starting_over {
            let ports = self.ports.get(id.0);
            let as_a_source = ports.is_some_and(|ports| self.runs_like_a_source(ports));
            if let Some(started) = self.started_at.get_mut(id.0) {
                *started = as_a_source.then_some(now);
            }
        }
        let published = match &ran.result {
            Ok(produced) => self
                .check_answer(id, produced, ran.starting_over)
                .and_then(|()| self.publish(id, now, produced, ran.from_history)),
            Err(error) => Err(Failure::before_publishing(RunError::Node {
                node: id,
                error: error.clone(),
            })),
        };
        let entry = self.is_journaled(id).then_some(JournalEntry {
            node: id,
            result: ran.result,
        });
        let error = match published {
            Ok(()) => {
                if ran.update_again
                    && let Some(inbox) = self.inboxes.get_mut(id.0)
                {
                    inbox.next.update_again = true;
                }
                None
            }
            Err(failure) => {
                self.wait_for_reset(id);
                // Not when it was already starting over: a node that always fails the same way
                // would otherwise be woken, and reset its consumers, after every failure.
                if failure.published_some && !ran.starting_over {
                    self.wake_inbox(id);
                }
                Some(failure.error)
            }
        };
        (entry, error)
    }

    /// Calls node `id`'s [`Node::update`] with the changes queued on its inputs, or resets if
    /// it needs them. Doesn't call the node if an input has nothing to read yet.
    ///
    /// Before the update, adds the licence rules of what the node is handed to its record
    /// ([`tighten`]), so the node's [`Context::read_licence`] includes them.
    ///
    /// When replaying, `replayed` is the node's recorded result, which is returned in place of
    /// calling it. The inputs are still checked and drained, and the record tightened, as for
    /// a live update, so the node's inbox and record end up the same.
    fn update_node(
        &mut self,
        id: NodeId,
        now: Timestamp,
        replayed: Option<&Result<Vec<Vec<Change>>, NodeError>>,
    ) -> Update {
        let Self {
            nodes,
            ports,
            outputs,
            read,
            inboxes,
            rngs,
            ..
        } = self;
        let stand_ins = stand_ins(ports, id, outputs);
        let Some(datasets) = input_datasets(ports, id, outputs, &stand_ins) else {
            return Update::Waiting;
        };
        let (Some(node), Some(inbox), Some(rng)) = (
            nodes.get_mut(id.0).and_then(Option::as_mut),
            inboxes.get_mut(id.0),
            rngs.get_mut(id.0),
        ) else {
            return Update::Waiting;
        };
        let taken = inbox.take();
        let starting_over = taken.starting_over;
        let sent = if starting_over {
            resets(&datasets)
        } else {
            taken.queued
        };
        let from_history =
            taken.from_history || feedback_brings_history(ports, id, &datasets, &sent);
        let licence = handed_licence(read, ports, id, &sent);
        tighten(read, ports, id, licence);
        if let Some(result) = replayed {
            return Update::Ran(Ran {
                result: result.clone(),
                starting_over,
                from_history,
                update_again: false,
            });
        }
        let inputs: Vec<Input<'_>> = datasets
            .iter()
            .zip(&sent)
            .map(|(&dataset, changes)| Input { dataset, changes })
            .collect();
        let mut context = Context {
            now,
            rng,
            starting_over,
            read_licence: Some(read.get(id.0).copied().unwrap_or_default()),
            load_older: taken.load_older,
            update_again: false,
        };
        let result = node.update(&mut context, &inputs);
        Update::Ran(Ran {
            result,
            starting_over,
            from_history,
            update_again: context.wants_update_again(),
        })
    }

    /// Checks that what node `id` returned has one list of changes per output port, and, when
    /// `starting_over` says the node got resets, that each list it changes starts with a reset.
    ///
    /// Every port is checked before any is published, so a node that gets it wrong leaves all
    /// its outputs as they were.
    fn check_answer(
        &self,
        id: NodeId,
        produced: &[Vec<Change>],
        starting_over: bool,
    ) -> Result<(), Failure> {
        let expected = self.ports.get(id.0).map_or(0, |ports| ports.outputs.len());
        if produced.len() != expected {
            return Err(Failure::before_publishing(RunError::WrongOutputCount {
                node: id,
                expected,
                found: produced.len(),
            }));
        }
        if starting_over {
            let unanswered = produced
                .iter()
                .position(|changes| !matches!(changes.first(), None | Some(Change::Reset(_))));
            if let Some(port) = unanswered {
                return Err(Failure::before_publishing(RunError::UnansweredReset {
                    output: id.output(port),
                }));
            }
        }
        Ok(())
    }

    /// Applies what node `id` returned in the step at `now` to its outputs, and queues it for
    /// their consumers. Call [`check_answer`](Self::check_answer) first.
    ///
    /// `from_history` says whether a change on the inputs carries history (see
    /// [`publish_change`](Self::publish_change)). If one does, each append the node returns goes
    /// on as a revise at the end of the output (see [`Node::update`]).
    fn publish(
        &mut self,
        id: NodeId,
        now: Timestamp,
        produced: &[Vec<Change>],
        from_history: bool,
    ) -> Result<(), Failure> {
        let mut published_some = false;
        let stale_before = self.stale_before(id, now);
        // Once one of the node's changes carries history of its own, so do the rest, since a
        // node can return older rows and then an append on the same port. A late row on any port
        // means the source is filling a gap, and its other ports may carry rows of that gap
        // dated inside its window, so then every change carries history (ADR 0050).
        let mut own_history = false;
        'stale: for changes in produced {
            for change in changes {
                if brings_stale_rows(change, stale_before) {
                    own_history = true;
                    break 'stale;
                }
            }
        }
        let history_ends = self.history_ends(id);
        for (port, changes) in produced.iter().enumerate() {
            let output = id.output(port);
            for change in changes {
                own_history |= appends_history(change, &history_ends);
                own_history = self
                    .publish_change(output, change, from_history, own_history)
                    .map_err(|error| Failure {
                        error,
                        published_some,
                    })?;
                published_some |= !change.changes_nothing();
            }
        }
        Ok(())
    }

    /// Checks `change` against `output`'s schema, applies it to the cached dataset and
    /// queues it for the consumers.
    ///
    /// A change that alters nothing, such as an append of no rows, is still checked but not
    /// queued, so it doesn't wake the consumers (#74).
    ///
    /// Returns whether the change carries history of its own ([`Carries`]). It does if
    /// `own_history` is set, because an earlier change of the node's did, or if it doesn't keep
    /// the output's live rows ([`keeps_live_rows`]), unless it alters nothing. It carries
    /// history over a forward edge if it carries its own or `from_history` is set, because the
    /// node's inputs did. If it carries history there, an append goes on as a revise of no rows
    /// at the end, the consumers send their appends on as revises, and the output has no live
    /// rows until its next append (ADR 0044).
    fn publish_change(
        &mut self,
        output: OutputPort,
        returned: &Change,
        from_history: bool,
        own_history: bool,
    ) -> Result<bool, RunError> {
        let change = if from_history || own_history {
            &self.append_as_revise(output, returned)
        } else {
            returned
        };
        if let (Change::Reset(dataset), Some(declared)) =
            (change, wiring::output_schema(&self.ports, output))
        {
            // A dataset carries no tags, so give it the port's own. Only the columns and key are
            // checked here.
            let produced = Schema {
                tags: declared.tags.clone(),
                ..dataset.schema()
            };
            produced
                .satisfies(declared)
                .map_err(|mismatch| RunError::OutputMismatch { output, mismatch })?;
        }
        // Read before the change applies, since a revise can replace this row.
        let first_live = self.first_live_row(output);
        let first_live_key = self
            .output(output)
            .and_then(|dataset| key_at(dataset, first_live));
        self.apply_to_output(output, change)?;
        if change.changes_nothing() {
            return Ok(own_history);
        }
        // `returned`, not `change`: an append sent on as a revise keeps the live rows, as the
        // append would. Its history is the inputs', which `from_history` holds.
        let own = own_history
            || !self.output(output).is_some_and(|dataset| {
                keeps_live_rows(returned, dataset, first_live, first_live_key)
            });
        let history = Carries {
            own,
            forward: from_history || own,
        };
        if history.forward {
            self.drop_live_rows(output);
        }
        self.queue_for_consumers(output, change, history);
        self.queue_for_series(output, change);
        Ok(own)
    }

    /// The keys that bound node `id`'s history. An append whose first row is dated at or before
    /// a bound of its own key type carries history ([`appends_history`]).
    ///
    /// A node with inputs has one bound per input that has history: the key of the row just
    /// before the input's first live row. If the input has no live rows, the bound is the row
    /// before its last, because a forming bar that came as history is still the live end
    /// (ADR 0044). Every bound is kept, not only the latest, since keys of different types can't
    /// be compared with each other.
    ///
    /// The bounds are needed because a node can date a row by one input while it reacts to a
    /// live change on another. A strategy that looks up the hour forming on a second input does
    /// this for the minutes of that hour that came as history. The output's live rows can't
    /// show that, so the node's appends are checked against the bounds.
    ///
    /// A node that started over while no input had a dataset, as a source always does
    /// ([`runs_like_a_source`](Self::runs_like_a_source)), has one bound more: the time of that
    /// step (ADR 0047). Rows dated then or before were history when it started, even if they
    /// arrive later, as bars do when a source fetches them over a host call after answering with
    /// an empty reset. The bound stays when an input gets its first dataset, until the node starts
    /// over again, since that dataset doesn't make those rows live. It can hold back a row on the
    /// bar that was forming when the node started, and an order dated by that bar. That is the
    /// safe side: a live broker misses an order, and doesn't get one made on old data.
    fn history_ends(&self, id: NodeId) -> Vec<Key> {
        let Some(ports) = self.ports.get(id.0) else {
            return Vec::new();
        };
        let started = self.started_at.get(id.0).copied().flatten();
        let mut ends: Vec<Key> = started.map(Key::Timestamp).into_iter().collect();
        for source in ports.sources.iter().flatten() {
            let Some(dataset) = self.output(source.from) else {
                continue;
            };
            let Some(live_end) = dataset.row_count().checked_sub(1) else {
                continue;
            };
            let first_live = self.first_live_row(source.from).min(live_end);
            if let Some(prev) = first_live.checked_sub(1)
                && let Some(key) = key_at(dataset, prev)
            {
                ends.push(key);
            }
        }
        ends
    }

    /// Whether no input of the node with `ports` has a dataset, as for a source, which has no
    /// inputs, or a node whose inputs are all optional and free (ADR 0105). Nothing but the
    /// clock dates what such a node brings in.
    fn runs_like_a_source(&self, ports: &Ports) -> bool {
        let mut sources = ports.sources.iter().flatten();
        !sources.any(|source| self.output(source.from).is_some())
    }

    /// For a source, the time its new rows have to be dated at or after to be live: the step's
    /// time `now` less the source's [`live_window`](Node::live_window) (ADR 0050). A row dated
    /// earlier arrived late, as the bars a source fetches after a reconnect do. `None` for a
    /// node that doesn't [run like a source](Self::runs_like_a_source), which is held to its
    /// inputs' history instead ([`Graph::history_ends`]).
    fn stale_before(&self, id: NodeId, now: Timestamp) -> Option<Key> {
        let ports = self.ports.get(id.0)?;
        let oldest_live = now.0.saturating_sub_unsigned(ports.live_window);
        self.runs_like_a_source(ports)
            .then_some(Key::Timestamp(Timestamp(oldest_live)))
    }

    /// `output`'s first live row (ADR 0044), or 0 if there's no such port.
    fn first_live_row(&self, output: OutputPort) -> usize {
        self.first_live_row
            .get(output.node.0)
            .and_then(|ports| ports.get(output.port))
            .copied()
            .unwrap_or(0)
    }

    /// Leaves `output` with no live rows, after a change that carries history.
    fn drop_live_rows(&mut self, output: OutputPort) {
        let rows = self.output(output).map_or(0, Dataset::row_count);
        if let Some(first) = self
            .first_live_row
            .get_mut(output.node.0)
            .and_then(|ports| ports.get_mut(output.port))
        {
            *first = rows;
        }
    }

    /// `change`, with an append turned into a revise of no rows at the end of `output`, which
    /// applies the same. Any other change comes back unchanged, as does an append to an output
    /// with no dataset, which publishing refuses.
    fn append_as_revise(&self, output: OutputPort, change: &Change) -> Change {
        let current = self.output(output);
        match (change, current) {
            (Change::Append(rows), Some(current)) => {
                let end = current.row_count();
                Change::Revise {
                    rows: end..end,
                    with: rows.clone(),
                }
            }
            (Change::Append(_), None)
            | (Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. }, _) => {
                change.clone()
            }
        }
    }

    fn apply_to_output(&mut self, output: OutputPort, change: &Change) -> Result<(), RunError> {
        let Some(slot) = self
            .outputs
            .get_mut(output.node.0)
            .and_then(|slots| slots.get_mut(output.port))
        else {
            // Can't happen: `publish` checked that the node has this many output ports.
            return Ok(());
        };
        match slot {
            Some(current) => {
                change
                    .apply(&mut current.dataset)
                    .map_err(|error| RunError::Edit { output, error })?;
                if !change.changes_nothing() {
                    current.version = OutputVersion::next();
                }
                Ok(())
            }
            None => match change {
                Change::Reset(dataset) => {
                    *slot = Some(OutputSlot {
                        dataset: dataset.clone(),
                        version: OutputVersion::next(),
                    });
                    Ok(())
                }
                Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => {
                    Err(RunError::MissingReset { output })
                }
            },
        }
    }

    /// Queues `change` for each input `output` feeds: for this step over a forward edge or a view
    /// wire, and for the next over a feedback edge. `history` says whether it carries history, for
    /// each kind of edge ([`publish_change`](Self::publish_change)).
    fn queue_for_consumers(&mut self, output: OutputPort, change: &Change, history: Carries) {
        let consumers = self
            .ports
            .get(output.node.0)
            .and_then(|ports| ports.consumers.get(output.port));
        for &consumer in consumers.into_iter().flatten() {
            let Some(inbox) = self.inboxes.get_mut(consumer.node.0) else {
                continue;
            };
            // Every consumer of an output is connected to it, so `None` doesn't happen.
            let Some(connection) = wiring::connection_into(&self.ports, consumer) else {
                continue;
            };
            let (queue, carries, flag) = match connection.edge {
                Edge::Forward | Edge::View => (
                    &mut inbox.changes,
                    history.forward,
                    Some(&mut inbox.inputs_carry_history),
                ),
                Edge::Feedback => (
                    &mut inbox.next.changes,
                    history.own,
                    inbox.next.history.get_mut(consumer.port),
                ),
            };
            if let (Some(queued), Some(flag)) = (queue.get_mut(consumer.port), flag) {
                queued.push(change.clone());
                *flag |= carries;
            }
        }
    }

    /// Drops what node `id` has queued, and gives it resets on its next update.
    fn wait_for_reset(&mut self, id: NodeId) {
        if let Some(inbox) = self.inboxes.get_mut(id.0) {
            inbox.wait_for_reset();
        }
    }

    fn is_journaled(&self, id: NodeId) -> bool {
        self.ports.get(id.0).is_some_and(|ports| ports.journaled)
    }
}

/// Whether a change carries history, for each kind of edge it goes over (ADR 0044).
#[derive(Clone, Copy, Debug)]
struct Carries {
    /// The change carries history of its own making: it's a reset, it doesn't keep its output's
    /// live rows, it's an append dated in its node's inputs' history, or it comes after a change
    /// of the node's own that carried history. This is what counts over a feedback edge, along
    /// with any change that does more than add rows at the end ([`feedback_brings_history`]).
    own: bool,
    /// The change carries history over a forward edge: it carries its own, or the node's inputs
    /// carried history.
    ///
    /// Over a feedback edge the inputs' history doesn't count, since it would go round the loop:
    /// a strategy whose orders came with history makes its broker's fills carry it, they would
    /// make the strategy's next orders carry it, and so on, so no live order would pass again
    /// (ADR 0042).
    forward: bool,
}

/// A node a restart builds again.
#[derive(Debug)]
struct Rebuild {
    /// The node's id.
    node: NodeId,
    /// How to build it.
    description: NodeDescription,
    /// The ports it declared, which the node built for it has to declare too. `None` in a
    /// history loaded from a workspace, which doesn't keep them.
    signature: Option<Signature>,
}

/// Builds a node for each entry of `set` with `build`, in order, and checks that each declares
/// the ports the node it stands for did. Stops at the first that fails, before anything is put
/// in place.
fn build_restart(
    set: &[Rebuild],
    build: &mut dyn FnMut(NodeId, &NodeDescription) -> Result<Built, NodeError>,
) -> Result<Vec<Built>, RestartError> {
    let mut nodes = Vec::with_capacity(set.len());
    for rebuild in set {
        let node = rebuild.node;
        let new = build(node, &rebuild.description)
            .map_err(|error| RestartError::Build { node, error })?;
        if rebuild
            .signature
            .as_ref()
            .is_some_and(|signature| !new.has(signature))
        {
            return Err(RestartError::OtherPorts { node });
        }
        nodes.push(new);
    }
    Ok(nodes)
}

/// `first`, then an edit that makes each of `connections` again, with its kind of edge.
fn then_connect(
    first: InverseEdit,
    connections: impl IntoIterator<Item = Connection>,
) -> Vec<InverseEdit> {
    let mut edits = vec![first];
    for connection in connections {
        edits.push(InverseEdit::Connect(connection));
    }
    edits
}

/// The edit the journal records for making `connection`.
fn connect_edit(connection: Connection) -> HostEdit {
    let Connection { from, to, edge } = connection;
    match edge {
        Edge::Forward => HostEdit::Connect { from, to },
        Edge::Feedback => HostEdit::ConnectFeedback { from, to },
        Edge::View => HostEdit::ConnectView { from, to },
    }
}

/// The licence rules of what node `id` is handed in an update: the records of the nodes behind
/// its inputs, and the columns of every reset in `sent`.
///
/// A reset counts even when a later one on the same input replaced it, since the node gets
/// both and may keep the first one's rows. Other changes bring no new rules: an edit has the
/// metadata of the dataset it edits, which reached the node in an earlier reset. A node gets
/// resets on every input in its first update, after it waited or failed, and after it was
/// connected again.
fn handed_licence(read: &[Licence], ports: &[Ports], id: NodeId, sent: &[Vec<Change>]) -> Licence {
    let mut licence = Licence::default();
    if let Some(own) = ports.get(id.0) {
        for source in own.sources.iter().flatten() {
            if let Some(&record) = read.get(source.from.node.0) {
                licence = licence.and(record);
            }
        }
    }
    for port_changes in sent {
        for change in port_changes {
            if let Change::Reset(dataset) = change {
                licence = licence.and(dataset.licence());
            }
        }
    }
    licence
}

/// Adds `licence` to the record in `read` of node `from`, and of every node it feeds, directly
/// or through others.
///
/// The nodes downstream are marked whether or not they run: one whose output didn't change may
/// still hold rows worked out from `from`'s. The walk stops at a node whose record already has
/// the rules. That node passed them on when it got them, and a node connected to it since then
/// gets its record in its next update, which starts with a reset.
///
/// The record never relaxes: the graph can't see what rows a node keeps, so a node that read
/// licensed rows may still hold them after any reset. Only replacing, restarting or removing
/// the node clears it.
fn tighten(read: &mut [Licence], ports: &[Ports], from: NodeId, licence: Licence) {
    let mut pending = vec![from];
    while let Some(node) = pending.pop() {
        let Some(record) = read.get_mut(node.0) else {
            continue;
        };
        let stricter = record.and(licence);
        if stricter == *record {
            continue;
        }
        *record = stricter;
        if let Some(own) = ports.get(node.0) {
            for consumers in &own.consumers {
                for input in consumers {
                    pending.push(input.node);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod replay_tests;

#[cfg(test)]
mod edit_tests;

#[cfg(test)]
mod undo_tests;

#[cfg(test)]
mod reload_tests;

#[cfg(test)]
mod licence_tests;

#[cfg(test)]
mod restart_tests;

#[cfg(test)]
mod drawing_tests;

#[cfg(test)]
mod feedback_tests;

#[cfg(test)]
mod older_tests;

#[cfg(test)]
mod saved_tests;

#[cfg(test)]
mod derive_tests;

#[cfg(test)]
mod migration_tests;

#[cfg(test)]
mod live_tests;

#[cfg(test)]
mod feedback_live_tests;

#[cfg(test)]
mod factory_tests;

#[cfg(test)]
mod revision_tests;

#[cfg(test)]
mod app_edit_tests;
#[cfg(test)]
mod chart_tests;
#[cfg(test)]
mod drawing_place_tests;
#[cfg(test)]
mod layer_tests;
#[cfg(test)]
mod owner_node_tests;
#[cfg(test)]
mod owner_tests;
#[cfg(test)]
mod repair_tests;
#[cfg(test)]
mod series_layer_tests;
#[cfg(test)]
mod series_pane_tests;
#[cfg(test)]
mod series_queue_tests;
#[cfg(test)]
mod series_tests;
#[cfg(test)]
mod settings_version_tests;
#[cfg(test)]
mod shared_node_tests;

#[cfg(test)]
mod optional_tests;

#[cfg(test)]
mod update_again_tests;

#[cfg(test)]
mod view_wire_tests;

#[cfg(test)]
mod will_start_over_tests;

#[cfg(test)]
mod label_tests;

#[cfg(test)]
mod unbuilt_tests;
