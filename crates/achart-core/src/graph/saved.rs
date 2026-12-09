//! A graph in the form a workspace stores it, and rebuilding a graph from that form (#128).
//!
//! A saved graph holds what a replay needs to build the graph again: the seed, each node's id
//! and description, the connections and the drawings. It holds no outputs, so a loaded graph
//! starts over and its sources bring their data in again. The node ids stay as they were,
//! because each node's random numbers are seeded from its id (DESIGN §7), and the app refers to
//! nodes by id.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use super::{ConnectError, Graph, InputPort, NodeError, NodeId, OutputPort};
use crate::description::{NodeDescription, NodeFactory};
use crate::drawing::Drawing;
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
    /// The drawings, in the order they are drawn. Their ids aren't saved: a load numbers them
    /// again from 0 in this order, since nothing saved refers to a drawing by id (ADR 0038).
    pub drawings: Vec<Drawing>,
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
    /// connections, by input port, and its drawings, in drawing order.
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
            drawings: self.drawings.values().cloned().collect(),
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
    /// The drawings are added in their saved order and numbered from 0. The graph keeps a
    /// drawing without reading it, so one whose tool the app doesn't have is loaded too, and
    /// saved again with the graph.
    ///
    /// The graph starts with an empty [undo history](Self::undo), and its journal's first step
    /// holds the edits that built it, so a replay from an empty graph with the same seed
    /// builds it again.
    ///
    /// # Errors
    ///
    /// [`LoadError::IdsOutOfOrder`] if the nodes' ids don't ascend, and
    /// [`LoadError::IdTooHigh`] if one is above [`MAX_LOADED_ID`].
    pub fn load(saved: &SavedGraph, factory: &mut dyn NodeFactory) -> Result<Loaded, LoadError> {
        check_ids(&saved.nodes)?;
        let mut graph = Self::with_seed(saved.seed);
        // Loading isn't an edit the user made, so undo can't take it apart.
        graph.history.start_replay();
        let unbuilt = saved
            .nodes
            .iter()
            .filter_map(|node| graph.load_node(node, factory))
            .collect();
        let unconnected = graph.load_connections(&saved.connections);
        for drawing in &saved.drawings {
            graph.add_drawing(drawing.clone());
        }
        graph.history.end_replay();
        Ok(Loaded {
            graph,
            unbuilt,
            unconnected,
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
