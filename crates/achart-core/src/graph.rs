//! The dataflow graph: nodes with typed ports, wired output to input (DESIGN §6.2), and the
//! scheduler that sends each node the changes on its inputs (DESIGN §6.3).
//!
//! The graph checks each connection when it is made, so a graph is always well typed and
//! acyclic. [`Graph::step`] updates the nodes that have something new, in a stable order, and
//! keeps the latest dataset on every output. It also records a [`Journal`] of the host's edits
//! to the graph and what the journaled nodes returned, which [`Graph::replay`] repeats a run
//! from (DESIGN §7), and a history of the host's edits that [`Graph::undo`] and [`Graph::redo`]
//! walk.
//!
//! The graph also records the licence rules of everything each node has read, so an output
//! built without its input's metadata is still forbidden where the input is (ADR 0016).

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::{fmt, mem};

use crate::change::Change;
use crate::column::Timestamp;
use crate::dataset::Dataset;
use crate::description::{NodeDescription, NodeFactory};
use crate::drawing::{Drawing, DrawingId};
use crate::hash::StableHasher;
use crate::journal::{HostEdit, Journal, JournalEntry, JournalStep};
use crate::meta::Licence;
use crate::rng::{Rng, stream_seed};
use crate::schema::Schema;

mod derive;
mod drawings;
mod error;
mod history;
mod run;
mod saved;
mod wiring;

pub use error::{ConnectError, ReplaceError, ReplayError, RestartError, RunError, UndoError};
use history::{History, InverseEdit};
use run::{
    Failure, Inbox, Key, Plan, Update, appends_history, input_datasets, keeps_live_rows, key_at,
    plan, resets,
};
pub use saved::{
    Connection, LoadError, Loaded, MAX_LOADED_ID, SavedGraph, SavedNode, Unbuilt, Unconnected,
};
use wiring::{Built, Ports, Signature};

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

    /// The schemas of the output ports, in port order, given `inputs`: the schemas of the
    /// outputs feeding each input port, in port order.
    ///
    /// A transform that passes its input's extra columns through, such as Heikin-Ashi keeping
    /// the volume, lists them here. The graph asks once every input is connected, and again
    /// whenever one of these schemas changes, and drops the connections out of the node that
    /// no longer fit ([`Graph::take_dropped`]). While an input is unconnected, the outputs have
    /// the schemas from [`outputs`](Self::outputs).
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
    /// row that came as history on one of the node's inputs (ADR 0044). The first live row is
    /// the first of the rows at the end of the output that came as appends that carried no
    /// history.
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
    /// [`Context::new`].
    #[must_use]
    pub fn load_older(&self) -> Option<Timestamp> {
        self.load_older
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

/// Nodes and the connections between their ports.
///
/// Each input port takes at most one connection. An output port can feed any number of inputs.
#[derive(Debug, Default)]
pub struct Graph {
    /// Every step so far, for [`Graph::replay`]. Its seed seeds each node's random numbers.
    journal: Journal,
    /// The host's edits since the last step, which go into the next step's journal entry.
    edits: Vec<HostEdit>,
    /// What undoes and redoes the host's edits.
    history: History,
    /// The connections dropped because they no longer fit, until [`Graph::take_dropped`]. The
    /// host's copy: each edit's inverse keeps its own list to connect again.
    dropped: Vec<(OutputPort, InputPort)>,
    // These run in parallel: entry `i` of each belongs to node `i`. They are kept apart so
    // `step` can borrow one node mutably while it reads every node's ports and outputs.
    /// The nodes, in the order they were added. `None` for a removed node, whose other entries
    /// are empty: no ports, no outputs and an inbox that is never due.
    nodes: Vec<Option<Box<dyn Node>>>,
    /// Each node's schemas and connections.
    ports: Vec<Ports>,
    /// One entry per output port: its dataset, or `None` until the node's first reset.
    outputs: Vec<Vec<Option<Dataset>>>,
    /// One entry per output port: its first live row, the first of the rows at the end of its
    /// dataset that came as appends that carried no history, or the row count if none did
    /// (ADR 0044). It starts at 0, which is right for the empty dataset the port's first reset
    /// replaces, and that reset sets it.
    first_live_row: Vec<Vec<usize>>,
    /// The licence rules of everything the node has read, which [`Graph::licence`] adds to
    /// its outputs' own. They only get stricter while the node lives ([`tighten`]).
    read: Vec<Licence>,
    /// What each node has waiting for its next update.
    inboxes: Vec<Inbox>,
    /// Each node's random number generator.
    rngs: Vec<Rng>,
    /// The drawings on the chart, in the order they are drawn (ADR 0038).
    drawings: BTreeMap<DrawingId, Drawing>,
    /// The id the next drawing gets: one above every id handed out so far.
    next_drawing: u64,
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
        let node = factory.build(&description)?;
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
    /// does. A node whose connection from it was dropped waits, as after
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
            .build(&description)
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
        let mut build = |description: &NodeDescription| {
            let new = factory.build(description)?;
            Ok(Built::new(new, description.clone()))
        };
        let rebuilt = build_restart(&set, &mut build)?;
        self.restart_with(node, set, rebuilt);
        Ok(())
    }

    /// Takes `node` out of the graph, with its connections. Returns `false` if there is no
    /// such node.
    ///
    /// The nodes it fed wait, as after [`disconnect`](Self::disconnect), and connections
    /// further downstream that relied on a schema it passed on are dropped
    /// ([`take_dropped`](Self::take_dropped)). The other nodes keep their ids.
    pub fn remove(&mut self, node: NodeId) -> bool {
        let Some((description, signature)) = self.recipe(node) else {
            return false;
        };
        let mut wires = wiring::disconnect_all(&mut self.ports, node);
        self.reset_slot(node, None);
        let fed: Vec<NodeId> = wires
            .iter()
            .filter(|(from, _)| from.node == node)
            .map(|(_, to)| to.node)
            .collect();
        wires.extend(self.rederive(fed));
        let restore = InverseEdit::Restore {
            node,
            description,
            signature,
        };
        self.record(HostEdit::Remove { node }, then_connect(restore, wires));
        true
    }

    /// Feeds output port `from` into input port `to`.
    ///
    /// `to`'s node then updates in the next step, with a reset on every input.
    ///
    /// # Errors
    ///
    /// The checks run in this order, and the first failure is returned:
    ///
    /// 1. either port doesn't exist,
    /// 2. `to` is already connected,
    /// 3. the output's schema doesn't satisfy the input's,
    /// 4. the connection would close a cycle.
    ///
    /// May drop connections downstream that no longer fit; see
    /// [`take_dropped`](Self::take_dropped).
    pub fn connect(&mut self, from: OutputPort, to: InputPort) -> Result<(), ConnectError> {
        self.wire(from, to)?;
        let dropped = self.rederive([to.node]);
        self.record(
            HostEdit::Connect { from, to },
            then_connect(InverseEdit::Disconnect { input: to }, dropped),
        );
        Ok(())
    }

    /// Removes the connection into input port `port`, and returns the output port that fed it.
    ///
    /// The node waits from then on, until the port is connected again. Its outputs keep their
    /// last datasets meanwhile. They go back to the schemas from [`Node::outputs`], so the
    /// consumers that still fit keep working from those datasets, and the connections that
    /// relied on a derived column are dropped ([`take_dropped`](Self::take_dropped)). `None`
    /// if the port doesn't exist or wasn't connected.
    pub fn disconnect(&mut self, port: InputPort) -> Option<OutputPort> {
        let from = wiring::disconnect(&mut self.ports, port)?;
        let dropped = self.rederive([port.node]);
        self.record(
            HostEdit::Disconnect { input: port },
            then_connect(InverseEdit::Connect { from, to: port }, dropped),
        );
        Some(from)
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
        self.rederive([id]);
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
        let wires = wiring::disconnect_all(&mut self.ports, node);
        self.reset_slot(node, Some(new));
        // Connecting again runs every check `connect` does, so only the connections that fit
        // the new ports come back. They are a subset of the old ones, so none closes a cycle.
        // The inputs go first, so the outputs have the schemas derived from them when the
        // connections out of them are checked.
        let (into, out_of): (Vec<_>, Vec<_>) = wires.iter().partition(|(_, to)| to.node == node);
        for &(from, to) in &into {
            let _refused = self.wire(from, to);
        }
        self.rederive([node]);
        for &(from, to) in &out_of {
            let _refused = self.wire(from, to);
        }
        // Putting the old node back keeps the wires that are left, since they fit it, so only
        // the dropped ones need connecting again: the ones the new node refused, then the ones
        // dropped downstream. `rederive` lists its own drops for `take_dropped`; the refused
        // ones are added here.
        let refused: Vec<_> = wires
            .into_iter()
            .filter(|&(from, to)| !wiring::is_wired(&self.ports, from, to))
            .collect();
        self.dropped.extend(refused.iter().copied());
        let dropped_downstream = self.rederive(out_of.iter().map(|(_, to)| to.node));
        let dropped = refused.into_iter().chain(dropped_downstream);
        let (old, signature) = old;
        let put_back = InverseEdit::Replace {
            node,
            description: old,
            signature,
        };
        let inverse = then_connect(put_back, dropped);
        self.record(HostEdit::Replace { node, description }, inverse);
    }

    /// Puts `new` in removed `node`'s slot, for an undo or a replay of one.
    fn restore_with(&mut self, node: NodeId, new: Built) {
        let description = new.description.clone();
        self.reset_slot(node, Some(new));
        self.rederive([node]);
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
    }

    /// The nodes a restart of `node` builds again: `node` and every node it feeds, directly or
    /// through others, by id, each with how to build it and the ports it declared. `None` if
    /// there is no such node.
    fn restart_set(&self, node: NodeId) -> Option<Vec<Rebuild>> {
        if !self.exists(node) {
            return None;
        }
        let mut set = BTreeSet::new();
        let mut pending = vec![node];
        while let Some(next) = pending.pop() {
            if set.insert(next) {
                let consumers = self
                    .ports
                    .get(next.0)
                    .into_iter()
                    .flat_map(|ports| ports.consumers.iter().flatten());
                pending.extend(consumers.map(|input| input.node));
            }
        }
        set.into_iter()
            .map(|id| {
                let (description, signature) = self.recipe(id)?;
                Some(Rebuild {
                    node: id,
                    description,
                    signature,
                })
            })
            .collect()
    }

    /// Journals `edit`, and adds `inverse`, the edits that undo it, to the history.
    fn record(&mut self, edit: HostEdit, inverse: Vec<InverseEdit>) {
        self.edits.push(edit);
        self.history.record(inverse);
    }

    /// [`connect`](Self::connect) without recording it.
    fn wire(&mut self, from: OutputPort, to: InputPort) -> Result<(), ConnectError> {
        wiring::connect(&mut self.ports, from, to)?;
        // A dropped connection made again, by an undo or by the host, is no longer dropped.
        self.dropped.retain(|&wire| wire != (from, to));
        if let Some(inbox) = self.inboxes.get_mut(to.node.0) {
            inbox.rewired();
        }
        Ok(())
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
            Some(read),
            Some(inbox),
            Some(rng),
        ) = (
            self.nodes.get_mut(id.0),
            self.ports.get_mut(id.0),
            self.outputs.get_mut(id.0),
            self.first_live_row.get_mut(id.0),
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
        *outputs = vec![None; ports.outputs.len()];
        *first_live_row = vec![0; ports.outputs.len()];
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
    fn is_removed(&self, node: NodeId) -> bool {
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
    /// Every node comes after the nodes feeding it. Among nodes that are ready at the same
    /// time, the one added first goes first, so the same graph always gives the same order.
    #[must_use]
    pub fn order(&self) -> Vec<NodeId> {
        let downstream = wiring::downstream(&self.ports);
        let mut waiting_on: Vec<usize> = self
            .ports
            .iter()
            .map(|ports| ports.sources.iter().flatten().count())
            .collect();
        // A BTreeSet hands out the lowest ready id first, which is what makes the order stable.
        let mut ready: BTreeSet<NodeId> = (0..self.nodes.len())
            .filter(|&node| waiting_on.get(node) == Some(&0))
            .map(NodeId)
            .collect();
        let mut order = Vec::with_capacity(self.nodes.len());
        while let Some(node) = ready.pop_first() {
            order.push(node);
            for &next in downstream.get(node.0).into_iter().flatten() {
                let Some(count) = waiting_on.get_mut(next.0) else {
                    continue;
                };
                // Queue `next` when this was its last unmet input. Checking before the decrement
                // means a node can't be queued twice, even if the count is ever wrong.
                if *count == 1 {
                    ready.insert(next);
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
    /// order. A node waits, without an error, while an input is unconnected or its source has
    /// produced nothing yet. [`Node::update`] says when a node gets resets instead of changes.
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
    /// A replay clears the [undo history](Self::undo), and its edits don't go into it. The
    /// journal doesn't say which edits were undos or which were grouped, so a history built
    /// from it would undo other steps than the recorded graph's.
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
        let mut build = |description: &NodeDescription| {
            let node = factory.build(description)?;
            Ok(Built::new(node, description.clone()))
        };
        self.history.start_replay();
        let applied = recorded
            .edits
            .iter()
            .try_for_each(|edit| self.apply(edit, &mut build));
        self.history.end_replay();
        applied?;
        self.run_step(recorded.now, Some(recorded))
            .map_err(ReplayError::Run)
    }

    /// Makes `edit` again, for [`replay`](Self::replay) and [`undo`](Self::undo). `build`
    /// builds each node the edit adds or puts in place.
    fn apply(
        &mut self,
        edit: &HostEdit,
        build: &mut dyn FnMut(&NodeDescription) -> Result<Built, NodeError>,
    ) -> Result<(), ReplayError> {
        let diverged = || ReplayError::Diverged { edit: edit.clone() };
        let mut build_node =
            |description| build(description).map_err(|error| ReplayError::Build { error });
        match edit {
            HostEdit::Add { node, description } => {
                // Ids are handed out in order, so a graph that didn't start empty, or got the
                // steps out of order, gives the node another id.
                if *node != NodeId(self.nodes.len()) {
                    return Err(diverged());
                }
                self.add_built(build_node(description)?);
                Ok(())
            }
            HostEdit::Replace { node, description } => {
                let Some(old) = self.recipe(*node) else {
                    return Err(diverged());
                };
                self.replace_with(*node, old, build_node(description)?);
                Ok(())
            }
            HostEdit::Remove { node } => self.remove(*node).then_some(()).ok_or_else(diverged),
            HostEdit::Restore { node, description } => {
                if !self.is_removed(*node) {
                    return Err(diverged());
                }
                self.restore_with(*node, build_node(description)?);
                Ok(())
            }
            HostEdit::Connect { from, to } => {
                self.connect(*from, *to).map_err(|_refused| diverged())
            }
            HostEdit::Disconnect { input } => {
                self.disconnect(*input).map(drop).ok_or_else(diverged)
            }
            HostEdit::Restart { node } => self.apply_restart(edit, *node, build),
            HostEdit::Wake { node } => self.wake(*node).then_some(()).ok_or_else(diverged),
            HostEdit::AddDrawing { id, drawing } => self
                .put_drawing(*id, drawing.clone())
                .then_some(())
                .ok_or_else(diverged),
            HostEdit::SetDrawing { id, state } => self
                .set_drawing_state(*id, state.clone())
                .then_some(())
                .ok_or_else(diverged),
            HostEdit::RemoveDrawing { id } => {
                self.remove_drawing(*id).map(drop).ok_or_else(diverged)
            }
            HostEdit::LoadOlder { node, from } => self
                .load_older(*node, *from)
                .then_some(())
                .ok_or_else(diverged),
            HostEdit::Reserve { node } => {
                if *node != NodeId(self.nodes.len()) {
                    return Err(diverged());
                }
                self.reserve();
                Ok(())
            }
        }
    }

    /// Replays `edit`, a restart of `node`, for [`apply`](Self::apply).
    fn apply_restart(
        &mut self,
        edit: &HostEdit,
        node: NodeId,
        build: &mut dyn FnMut(&NodeDescription) -> Result<Built, NodeError>,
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
            if let Some(dataset) = output {
                hasher.write_dataset(dataset);
            }
        }
        hasher.finish()
    }

    /// The dataset on output port `port`.
    ///
    /// `None` if the port doesn't exist or its node hasn't sent a reset on it yet.
    #[must_use]
    pub fn output(&self, port: OutputPort) -> Option<&Dataset> {
        self.outputs.get(port.node.0)?.get(port.port)?.as_ref()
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

    /// One step at time `now`: live when `recorded` is `None`, otherwise a replay of it.
    fn run_step(
        &mut self,
        now: Timestamp,
        recorded: Option<&JournalStep>,
    ) -> Result<(), Vec<RunError>> {
        let mut errors = Vec::new();
        let mut entries = Vec::new();
        for id in self.order() {
            let due = self.inboxes.get(id.0).is_some_and(Inbox::is_due);
            let replayed = match plan(id, self.is_journaled(id), recorded) {
                Plan::Live if due => None,
                Plan::Recorded(result) => Some(result),
                // Live, a due node only goes unrecorded when it had to wait for an input.
                Plan::NotRecorded if due => {
                    self.wait_for_reset(id);
                    continue;
                }
                Plan::Live | Plan::NotRecorded => continue,
            };
            let (result, starting_over, from_history) = match self.update_node(id, now, replayed) {
                Update::Waiting => {
                    self.wait_for_reset(id);
                    continue;
                }
                Update::Ran {
                    result,
                    starting_over,
                    from_history,
                } => (result, starting_over, from_history),
            };
            let published = match &result {
                Ok(produced) => self.publish(id, produced, starting_over, from_history),
                Err(error) => Err(Failure::before_publishing(RunError::Node {
                    node: id,
                    error: error.clone(),
                })),
            };
            if self.is_journaled(id) {
                entries.push(JournalEntry { node: id, result });
            }
            if let Err(failure) = published {
                self.wait_for_reset(id);
                // Not when it was already starting over: a node that always fails the same way
                // would otherwise be woken, and reset its consumers, after every failure.
                if failure.published_some && !starting_over {
                    self.wake_inbox(id);
                }
                errors.push(failure.error);
            }
        }
        self.journal.steps.push(JournalStep {
            edits: mem::take(&mut self.edits),
            now,
            entries,
        });
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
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
        let Some(datasets) = ports
            .get(id.0)
            .and_then(|ports| input_datasets(ports, outputs))
        else {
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
        let from_history = taken.from_history;
        let licence = handed_licence(read, ports, id, &sent);
        tighten(read, ports, id, licence);
        if let Some(result) = replayed {
            return Update::Ran {
                result: result.clone(),
                starting_over,
                from_history,
            };
        }
        let inputs: Vec<Input<'_>> = datasets
            .iter()
            .zip(&sent)
            .map(|(&dataset, port_changes)| Input {
                dataset,
                changes: port_changes,
            })
            .collect();
        let mut context = Context {
            now,
            rng,
            starting_over,
            read_licence: Some(read.get(id.0).copied().unwrap_or_default()),
            load_older: taken.load_older,
        };
        Update::Ran {
            result: node.update(&mut context, &inputs),
            starting_over,
            from_history,
        }
    }

    /// Applies what node `id` returned to its outputs, and queues it for their consumers.
    /// `starting_over` says whether the node got resets, and so must answer with them.
    ///
    /// `from_history` says whether a change on the inputs carries history (see
    /// [`publish_change`](Self::publish_change)). Each append the node
    /// returns then goes on as a revise at the end of the output (see [`Node::update`]).
    ///
    /// The answer to resets is checked on every port before any is published, so a node that
    /// gets it wrong leaves all its outputs as they were.
    fn publish(
        &mut self,
        id: NodeId,
        produced: &[Vec<Change>],
        starting_over: bool,
        from_history: bool,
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
        let mut published_some = false;
        // Once one of the node's changes carries history, so do the rest, since a node can
        // return older rows and then an append on the same port.
        let mut carries_history = from_history;
        let history_end = self.history_end(id);
        for (port, changes) in produced.iter().enumerate() {
            let output = id.output(port);
            for change in changes {
                carries_history |= appends_history(change, history_end);
                let change = if carries_history {
                    self.append_as_revise(output, change)
                } else {
                    change.clone()
                };
                carries_history = self
                    .publish_change(output, &change, carries_history)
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
    /// Returns whether the change carries history: if `after_history` is set, because the
    /// node's inputs or an earlier change of its own did, or if it doesn't keep the output's
    /// live rows ([`keeps_live_rows`]). The consumers then send their appends on as revises,
    /// and the output has no live rows until its next append (ADR 0044). A change that alters
    /// nothing carries no history of its own.
    fn publish_change(
        &mut self,
        output: OutputPort,
        change: &Change,
        after_history: bool,
    ) -> Result<bool, RunError> {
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
            return Ok(after_history);
        }
        let carries_history = after_history
            || !self.output(output).is_some_and(|dataset| {
                keeps_live_rows(change, dataset, first_live, first_live_key)
            });
        if carries_history {
            self.drop_live_rows(output);
        }
        self.queue_for_consumers(output, change, carries_history);
        Ok(carries_history)
    }

    /// The key of the last row that came as history on node `id`'s inputs, the latest across
    /// them, or `None` if no input has such a row (ADR 0044). On each input it's the row just
    /// before the first live one. An input with no live rows ends its history just before its
    /// last row, since a forming bar that came as history is still the live end.
    ///
    /// A node with several inputs can date a row by one input while it reacts to a live change
    /// on another, as a strategy that looks up the hour forming on a second input does for
    /// the minutes of that hour that came as history. Each output's live rows can't show it,
    /// so the node's appends are held to this bound.
    fn history_end(&self, id: NodeId) -> Option<Key> {
        let sources = self.ports.get(id.0)?.sources.iter().flatten();
        sources
            .filter_map(|&source| {
                let dataset = self.output(source)?;
                let live_end = dataset.row_count().checked_sub(1)?;
                let first_live = self.first_live_row(source).min(live_end);
                key_at(dataset, first_live.checked_sub(1)?)
            })
            .reduce(|latest, key| {
                if latest.is_at_or_after(key) {
                    latest
                } else {
                    key
                }
            })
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
        let current = self
            .outputs
            .get(output.node.0)
            .and_then(|slots| slots.get(output.port))
            .and_then(Option::as_ref);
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
            Some(current) => change
                .apply(current)
                .map_err(|error| RunError::Edit { output, error }),
            None => match change {
                Change::Reset(dataset) => {
                    *slot = Some(dataset.clone());
                    Ok(())
                }
                Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => {
                    Err(RunError::MissingReset { output })
                }
            },
        }
    }

    /// Queues `change` on `output` for its consumers, and notes in their inboxes when it
    /// carries history.
    fn queue_for_consumers(&mut self, output: OutputPort, change: &Change, carries_history: bool) {
        let consumers = self
            .ports
            .get(output.node.0)
            .and_then(|ports| ports.consumers.get(output.port));
        for consumer in consumers.into_iter().flatten() {
            if let Some(inbox) = self.inboxes.get_mut(consumer.node.0)
                && let Some(queued) = inbox.changes.get_mut(consumer.port)
            {
                queued.push(change.clone());
                inbox.inputs_carry_history |= carries_history;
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

/// A node a restart builds again.
#[derive(Debug)]
struct Rebuild {
    /// The node's id.
    node: NodeId,
    /// How to build it.
    description: NodeDescription,
    /// The ports it declared, which the node built for it has to declare too.
    signature: Signature,
}

/// Builds a node for each entry of `set` with `build`, in order, and checks that each declares
/// the ports the node it stands for did. Stops at the first that fails, before anything is put
/// in place.
fn build_restart(
    set: &[Rebuild],
    build: &mut dyn FnMut(&NodeDescription) -> Result<Built, NodeError>,
) -> Result<Vec<Built>, RestartError> {
    set.iter()
        .map(|rebuild| {
            let node = rebuild.node;
            let new =
                build(&rebuild.description).map_err(|error| RestartError::Build { node, error })?;
            if new.has(&rebuild.signature) {
                Ok(new)
            } else {
                Err(RestartError::OtherPorts { node })
            }
        })
        .collect()
}

/// `first`, then a `Connect` for each of `wires`.
fn then_connect(
    first: InverseEdit,
    wires: impl IntoIterator<Item = (OutputPort, InputPort)>,
) -> Vec<InverseEdit> {
    let mut edits = vec![first];
    edits.extend(
        wires
            .into_iter()
            .map(|(from, to)| InverseEdit::Connect { from, to }),
    );
    edits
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
    let upstream = ports
        .get(id.0)
        .into_iter()
        .flat_map(|ports| ports.sources.iter().flatten())
        .filter_map(|source| read.get(source.node.0).copied());
    let resets = sent.iter().flatten().filter_map(|change| match change {
        Change::Reset(dataset) => Some(dataset.licence()),
        Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => None,
    });
    upstream
        .chain(resets)
        .fold(Licence::default(), Licence::and)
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
        let consumers = ports
            .get(node.0)
            .into_iter()
            .flat_map(|ports| ports.consumers.iter().flatten());
        pending.extend(consumers.map(|input| input.node));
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
mod licence_tests;

#[cfg(test)]
mod restart_tests;

#[cfg(test)]
mod drawing_tests;

#[cfg(test)]
mod older_tests;

#[cfg(test)]
mod saved_tests;

#[cfg(test)]
mod derive_tests;

#[cfg(test)]
mod live_tests;
