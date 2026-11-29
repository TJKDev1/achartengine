//! The journal: what the nodes that bring in outside data returned, step by step, so a session
//! can be replayed exactly (DESIGN §7).

use alloc::vec::Vec;

use crate::change::Change;
use crate::column::Timestamp;
use crate::graph::{NodeError, NodeId};

/// Everything a [`Graph`](crate::Graph) needs to repeat a run: its seed, and for each step the
/// time and the results of its [journaled](crate::Node::journaled) nodes.
///
/// Replaying it into a graph built the same way, with [`Graph::replay`](crate::Graph::replay),
/// gives the same outputs without calling the journaled nodes. Every other node runs again and
/// must give the same answer, which the engine's determinism rules make sure of.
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
    /// The time the step ran at.
    pub now: Timestamp,
    /// The journaled nodes that updated in this step, in the order they ran.
    pub entries: Vec<JournalEntry>,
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
