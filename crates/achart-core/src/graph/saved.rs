//! A graph in the form a workspace stores it, and rebuilding a graph from that form (#128).
//!
//! A saved graph holds what a replay needs to build the graph again: the seed, each node's id
//! and description, and the connections. It holds no outputs, so a loaded graph starts over and
//! its sources bring their data in again. The ids stay as they were, because each node's
//! random numbers are seeded from its id (DESIGN §7), and the app refers to nodes by id.
//!
//! It also holds the undo history, so the user can undo the edits made before the save
//! (ADR 0045). A load puts the history back only if the graph loaded whole and the history
//! fits it.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use super::{ConnectError, Graph, InputPort, NodeError, NodeId, OutputPort};
use crate::description::{NodeDescription, NodeFactory};
use crate::journal::HostEdit;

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
    /// The undo history.
    pub history: SavedHistory,
}

/// An undo history as a workspace stores it: the edits that take back each step, and those
/// that make each undone step again.
///
/// It doesn't keep the ports each node it puts back declared, as the live history does, so
/// an undo of a loaded step can't check that the factory built the node with the ports it had
/// before the save. It relies on the factory building the same node from a description, as a
/// replay does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedHistory {
    /// The edits that take back each step, in order, the latest step last.
    pub undo: Vec<Vec<SavedEdit>>,
    /// The edits that make each undone step again, in order, the latest undone step last.
    pub redo: Vec<Vec<SavedEdit>>,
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
}

/// A node of a [`SavedGraph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedNode {
    /// The node's id, which it gets again when it is loaded.
    pub id: NodeId,
    /// How the host's factory builds it.
    pub description: NodeDescription,
}

/// A connection from an output port to an input port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Connection {
    /// The output port.
    pub from: OutputPort,
    /// The input port.
    pub to: InputPort,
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
    /// Whether the load dropped the saved undo history, leaving the graph's empty. It does
    /// when a node wasn't built or a connection wasn't made, since the history may undo an
    /// edit of them, and when the history names a node the graph doesn't have, or one it has
    /// where the history puts back a removed node. A history longer than the graph's
    /// [undo limit](Graph::set_undo_limit) loses its oldest steps without counting as dropped.
    pub history_dropped: bool,
}

/// A node [`Graph::load`] couldn't build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unbuilt {
    /// The node as it was saved.
    pub node: SavedNode,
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
        }
    }
}

impl core::error::Error for LoadError {}

impl Graph {
    /// The graph as a workspace stores it: its seed, its nodes' ids and descriptions, its
    /// connections, by input port, and its undo history, where an open group's edits so far
    /// are the latest step.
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
        let connections = self
            .ports
            .iter()
            .enumerate()
            .flat_map(|(id, ports)| {
                ports
                    .sources
                    .iter()
                    .enumerate()
                    .filter_map(move |(port, from)| {
                        Some(Connection {
                            from: (*from)?,
                            to: NodeId(id).input(port),
                        })
                    })
            })
            .collect();
        SavedGraph {
            seed: self.journal.seed,
            nodes,
            connections,
            history: self.saved_history(),
        }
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
    /// The graph gets the saved [undo history](Self::undo), so the edits made before the save
    /// can be undone, unless the load drops it ([`Loaded::history_dropped`]). The load itself
    /// can't be undone. A replay from an empty graph with the same seed builds the graph and
    /// its history again.
    ///
    /// # Errors
    ///
    /// [`LoadError::IdsOutOfOrder`] if the nodes' ids don't ascend, and
    /// [`LoadError::IdTooHigh`] if one is above [`MAX_LOADED_ID`].
    pub fn load(saved: &SavedGraph, factory: &mut dyn NodeFactory) -> Result<Loaded, LoadError> {
        check_ids(&saved.nodes)?;
        let mut graph = Self::with_seed(saved.seed);
        let unbuilt: Vec<Unbuilt> = saved
            .nodes
            .iter()
            .filter_map(|node| graph.load_node(node, factory))
            .collect();
        let unconnected = graph.load_connections(&saved.connections);
        let loaded_whole = unbuilt.is_empty() && unconnected.is_empty();
        let history_dropped = graph.load_history(&saved.history, loaded_whole);
        Ok(Loaded {
            graph,
            unbuilt,
            unconnected,
            history_dropped,
        })
    }

    /// Adds `saved` with its id, leaving the ids before it that are missing empty. Returns the
    /// factory's error if it can't build the node, whose id then stays empty too.
    fn load_node(&mut self, saved: &SavedNode, factory: &mut dyn NodeFactory) -> Option<Unbuilt> {
        while self.nodes.len() < saved.id.0 {
            self.reserve();
        }
        match factory.build(&saved.description) {
            Ok(node) => {
                self.add_node(node, saved.description.clone());
                None
            }
            Err(error) => {
                self.reserve();
                Some(Unbuilt {
                    node: saved.clone(),
                    error,
                })
            }
        }
    }

    /// Makes `connections` in [wiring order](in_wiring_order), and returns the ones it couldn't
    /// make, in the order given, then any that derivation dropped.
    fn load_connections(&mut self, connections: &[Connection]) -> Vec<Unconnected> {
        let mut errors: Vec<Option<ConnectError>> = vec![None; connections.len()];
        for at in in_wiring_order(connections) {
            if let (Some(connection), Some(error)) = (connections.get(at), errors.get_mut(at)) {
                *error = self.connect(connection.from, connection.to).err();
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
        for (from, to) in self.take_dropped() {
            if let Err(error) = self.connect(from, to) {
                let connection = Connection { from, to };
                unconnected.push(Unconnected { connection, error });
            }
        }
        unconnected
    }

    /// Puts `history` in place if the graph loaded whole and the history fits it, and
    /// otherwise an empty one. Returns whether it dropped a history that wasn't empty.
    ///
    /// Either way, setting the history also drops what the load's own edits put in it, since
    /// loading isn't an edit the user made. The ids the history puts nodes back in that are
    /// above the highest saved node are reserved first, as the ids of removed nodes are. The
    /// journal records the history, so a replay of the load gets it too.
    fn load_history(&mut self, history: &SavedHistory, loaded_whole: bool) -> bool {
        if !loaded_whole || !self.history_fits(history) {
            self.set_history(SavedHistory::default());
            return *history != SavedHistory::default();
        }
        let highest = history.node_ids().max();
        while highest.is_some_and(|top| self.nodes.len() <= top.0) {
            self.reserve();
        }
        self.set_history(history.clone());
        false
    }

    /// Whether each edit in `history` finds the nodes it names. It walks the steps to undo
    /// from the latest, and separately the steps to redo from the next to redo, keeping track
    /// of the nodes the edits before have removed or put back. A restore needs its node
    /// absent, and every other edit needs its nodes there. Ids at or above the next free id
    /// count as absent, since the load reserves them, and ids above [`MAX_LOADED_ID`] don't
    /// fit.
    ///
    /// It doesn't check the wiring: an edit that fails when it is undone clears the history
    /// then ([`UndoError::Diverged`](super::UndoError::Diverged)).
    fn history_fits(&self, history: &SavedHistory) -> bool {
        history.node_ids().all(|id| id.0 <= MAX_LOADED_ID)
            && self.steps_fit(&history.undo)
            && self.steps_fit(&history.redo)
    }

    /// Whether `steps`, made latest first from the present graph, find their nodes as
    /// [`history_fits`](Self::history_fits) says.
    fn steps_fit(&self, steps: &[Vec<SavedEdit>]) -> bool {
        // Whether each node the edits so far have removed or put back is there now.
        let mut presence: BTreeMap<NodeId, bool> = BTreeMap::new();
        for edit in steps.iter().rev().flatten() {
            let there = |id: NodeId| presence.get(&id).copied().unwrap_or(self.exists(id));
            if !edit.finds_its_nodes(there) {
                return false;
            }
            if let Some((node, there)) = edit.presence_after() {
                presence.insert(node, there);
            }
        }
        true
    }

    /// Hands out the next id without a node in it, as if its node had been removed, and
    /// journals it. An undo has nothing to take back.
    pub(super) fn reserve(&mut self) -> NodeId {
        let id = self.insert_slot(None);
        self.edits.push(HostEdit::Reserve { node: id });
        id
    }
}

impl SavedGraph {
    /// Adds back what a [`Graph::load`] couldn't build: the `unbuilt` nodes, and the
    /// connections in `unconnected` to or from one of them. Call it on a loaded graph's
    /// [`save`](Graph::save), so its next save keeps the nodes whose plugin was missing.
    ///
    /// A connection comes back only if both its nodes are in the saved graph and nothing else
    /// feeds its input by now. One the graph refused between two built nodes stays out: the
    /// installed plugins say it can't be made, and the app learns of it from
    /// [`Loaded::unconnected`]. The connections end up in order of their input ports, as
    /// [`save`](Graph::save) gives them.
    pub fn keep_unbuilt(&mut self, unbuilt: &[Unbuilt], unconnected: &[Unconnected]) {
        for Unbuilt {
            node: saved_node, ..
        } in unbuilt
        {
            let at = self.nodes.partition_point(|saved| saved.id < saved_node.id);
            if self
                .nodes
                .get(at)
                .is_none_or(|saved| saved.id != saved_node.id)
            {
                self.nodes.insert(at, saved_node.clone());
            }
        }
        let is_unbuilt = |id: NodeId| unbuilt.iter().any(|u| u.node.id == id);
        for &Unconnected { connection, .. } in unconnected {
            let touches_unbuilt =
                is_unbuilt(connection.from.node) || is_unbuilt(connection.to.node);
            let input_taken = self
                .connections
                .iter()
                .any(|saved| saved.to == connection.to);
            if touches_unbuilt && !input_taken && self.both_nodes_saved(connection) {
                self.connections.push(connection);
            }
        }
        // In the order `save` gives them, so a graph saved and loaded saves the same.
        self.connections.sort_by_key(|connection| connection.to);
    }

    /// Whether both of `connection`'s nodes are saved.
    fn both_nodes_saved(&self, connection: Connection) -> bool {
        let saved = |id: NodeId| self.nodes.iter().any(|node| node.id == id);
        saved(connection.from.node) && saved(connection.to.node)
    }
}

impl SavedHistory {
    /// Every node id an edit names, with repeats.
    fn node_ids(&self) -> impl Iterator<Item = NodeId> {
        self.undo
            .iter()
            .chain(&self.redo)
            .flatten()
            .flat_map(SavedEdit::node_ids)
    }
}

impl SavedEdit {
    /// Whether the nodes the edit names are where it needs them, given `there`, which says
    /// whether a node is in the graph: absent for a restore, there for every other edit.
    fn finds_its_nodes(&self, there: impl Fn(NodeId) -> bool) -> bool {
        match self {
            Self::Remove { node } => there(*node),
            Self::Restore { node } => !there(node.id),
            Self::Replace { node } => there(node.id),
            Self::Restart { node, nodes } => {
                there(*node) && nodes.iter().all(|saved| there(saved.id))
            }
            Self::Connect(connection) => there(connection.from.node) && there(connection.to.node),
            Self::Disconnect { input } => there(input.node),
        }
    }

    /// The node the edit removes or puts back, and whether it is there after the edit.
    fn presence_after(&self) -> Option<(NodeId, bool)> {
        match self {
            Self::Remove { node } => Some((*node, false)),
            Self::Restore { node } => Some((node.id, true)),
            Self::Replace { .. }
            | Self::Restart { .. }
            | Self::Connect(_)
            | Self::Disconnect { .. } => None,
        }
    }

    /// The ids of the nodes the edit names.
    fn node_ids(&self) -> Vec<NodeId> {
        match self {
            Self::Remove { node } => vec![*node],
            Self::Restore { node } | Self::Replace { node } => vec![node.id],
            Self::Restart { node, nodes } => core::iter::once(*node)
                .chain(nodes.iter().map(|saved| saved.id))
                .collect(),
            Self::Connect(connection) => vec![connection.from.node, connection.to.node],
            Self::Disconnect { input } => vec![input.node],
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
/// A node derives its output schemas only once every input is connected (ADR 0032), so a
/// connection relying on a derived column fits only after the connections upstream of it. The
/// saved order, by input port, would put a consumer with a lower id than its source first.
fn in_wiring_order(connections: &[Connection]) -> Vec<usize> {
    let mut waiting_inputs: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut out_of: BTreeMap<NodeId, Vec<usize>> = BTreeMap::new();
    for (at, connection) in connections.iter().enumerate() {
        *waiting_inputs.entry(connection.to.node).or_default() += 1;
        out_of.entry(connection.from.node).or_default().push(at);
    }
    let is_ready = |node: &NodeId, waiting: &BTreeMap<NodeId, usize>| {
        waiting.get(node).is_none_or(|&count| count == 0)
    };
    let mut ready: BTreeSet<usize> = (0..connections.len())
        .filter(|&at| {
            connections
                .get(at)
                .is_some_and(|connection| is_ready(&connection.from.node, &waiting_inputs))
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
