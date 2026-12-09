//! The journal: what the host did to the graph and what the nodes that bring in outside data
//! returned, step by step, so a session can be replayed exactly (DESIGN §7).

use alloc::vec::Vec;
use core::fmt;

use crate::change::Change;
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::drawing::{Drawing, DrawingId};
use crate::graph::{InputPort, NodeError, NodeId, OutputPort};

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
    /// [`Graph::remove`](crate::Graph::remove) took `node` out of the graph.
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
    /// [`Graph::load_older`](crate::Graph::load_older) asked source `node` for its rows from
    /// `from` up to its first row.
    LoadOlder {
        /// The source asked.
        node: NodeId,
        /// The earliest time wanted.
        from: Timestamp,
    },
    /// [`Graph::load`](crate::Graph::load) left id `node` empty: its node was removed before
    /// the graph was saved, or the factory couldn't build it.
    Reserve {
        /// The id left empty.
        node: NodeId,
    },
}

impl fmt::Display for HostEdit {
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
            Self::Wake { node } => write!(f, "wake {node}"),
            Self::AddDrawing { id, drawing } => {
                write!(f, "add {id}, made with the tool {}", drawing.tool)
            }
            Self::SetDrawing { id, .. } => write!(f, "change the state of {id}"),
            Self::RemoveDrawing { id } => write!(f, "remove {id}"),
            Self::LoadOlder { node, from } => {
                write!(f, "ask {node} for rows from time {}", from.0)
            }
            Self::Reserve { node } => write!(f, "leave {node} empty"),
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
