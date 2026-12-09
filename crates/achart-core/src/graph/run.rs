//! The bookkeeping behind [`Graph::step`](super::Graph::step): what each node has waiting, how
//! a step gets each node's result, and why publishing a result stopped.

use alloc::vec;
use alloc::vec::Vec;

use super::wiring::{self, Edge};
use super::{NodeError, NodeId, Ports, RunError};
use crate::change::Change;
use crate::dataset::Dataset;
use crate::journal::JournalStep;

/// What a node has waiting for its next update.
#[derive(Debug, PartialEq)]
pub(super) struct Inbox {
    /// One list per input port: the changes since the node last updated, oldest first.
    ///
    /// The nodes before this one fill it during a step, and this node empties it later in the
    /// same step, by updating or starting over. So it is empty between steps.
    pub(super) changes: Vec<Vec<Change>>,
    /// One list per input port: the changes a feedback edge brought in this step, which
    /// [`deliver_feedback`](Self::deliver_feedback) moves to `changes` at the start of the next
    /// (ADR 0042). Empty for an input fed over a forward edge.
    pub(super) next_step: Vec<Vec<Change>>,
    /// The node is new or rewired, or [`Graph::wake`](super::Graph::wake) asked for it.
    pub(super) woken: bool,
    /// The node gets a reset on every input instead of `changes`.
    /// [`Node::update`](super::Node::update) lists when.
    pub(super) needs_reset: bool,
}

impl Inbox {
    pub(super) fn new(inputs: usize) -> Self {
        Self {
            changes: vec![Vec::new(); inputs],
            next_step: vec![Vec::new(); inputs],
            woken: true,
            needs_reset: true,
        }
    }

    /// The inbox of a removed node, which has no inputs and is never woken.
    pub(super) fn never_due() -> Self {
        Self {
            changes: Vec::new(),
            next_step: Vec::new(),
            woken: false,
            needs_reset: false,
        }
    }

    /// Whether the node should update in this step.
    pub(super) fn is_due(&self) -> bool {
        self.woken || self.changes.iter().any(|changes| !changes.is_empty())
    }

    /// Whether a feedback edge brought changes for the next step.
    pub(super) fn has_next_step(&self) -> bool {
        self.next_step.iter().any(|changes| !changes.is_empty())
    }

    /// Moves the changes feedback edges brought in the last step to `changes`, at the start of
    /// a step. `changes` is empty between steps, so they arrive alone and in the order they
    /// were made.
    pub(super) fn deliver_feedback(&mut self) {
        for (changes, next_step) in self.changes.iter_mut().zip(&mut self.next_step) {
            changes.append(next_step);
        }
    }

    /// For a node whose input was just connected: it updates in the next step, with resets.
    pub(super) fn rewired(&mut self) {
        self.woken = true;
        self.needs_reset = true;
    }

    /// Drops the queued changes and asks for resets instead, for a node that couldn't use
    /// them. The node isn't due again until new changes arrive or it is woken.
    pub(super) fn wait_for_reset(&mut self) {
        for changes in &mut self.changes {
            changes.clear();
        }
        self.woken = false;
        self.needs_reset = true;
    }
}

/// How [`Graph::run_step`](super::Graph::run_step) gets a node's result.
pub(super) enum Plan<'a> {
    /// Call the node, if it is due.
    Live,
    /// Replaying a journaled node that updated in the recorded step: use what it returned.
    Recorded(&'a Result<Vec<Vec<Change>>, NodeError>),
    /// Replaying a journaled node that didn't update in the recorded step.
    NotRecorded,
}

/// The [`Plan`] for node `id` in a step that replays `recorded`, or runs live if `None`.
pub(super) fn plan(id: NodeId, journaled: bool, recorded: Option<&JournalStep>) -> Plan<'_> {
    match recorded {
        Some(step) if journaled => step.result_of(id).map_or(Plan::NotRecorded, Plan::Recorded),
        Some(_) | None => Plan::Live,
    }
}

/// What happened when the graph tried to update a node.
pub(super) enum Update {
    /// An input is unconnected or has no data yet, so the node wasn't called.
    Waiting,
    /// The node ran and returned `result`. `starting_over` says whether it got resets in place
    /// of its queued changes, and `from_history` whether any input got a reset or a revise.
    Ran {
        result: Result<Vec<Vec<Change>>, NodeError>,
        starting_over: bool,
        from_history: bool,
    },
}

/// Why [`Graph::publish`](super::Graph::publish) stopped.
pub(super) struct Failure {
    /// The error that stopped publishing.
    pub(super) error: RunError,
    /// Whether a change that altered an output reached the consumers before the failure.
    pub(super) published_some: bool,
}

impl Failure {
    pub(super) fn before_publishing(error: RunError) -> Self {
        Self {
            error,
            published_some: false,
        }
    }
}

/// The datasets feeding `node`, one per input port in port order. `None` if a port is
/// unconnected, or fed over a forward edge by a source that has no dataset yet.
///
/// A port fed over a feedback edge by a source with no dataset gets an empty dataset with the
/// source's columns, so the node doesn't wait for a source that runs after it and may be
/// waiting for it in turn (ADR 0042).
pub(super) fn input_datasets<'a>(
    ports: &'a [Ports],
    node: NodeId,
    outputs: &'a [Vec<Option<Dataset>>],
) -> Option<Vec<&'a Dataset>> {
    ports
        .get(node.0)?
        .sources
        .iter()
        .map(|source| {
            let source = (*source)?;
            let from = source.from;
            let dataset = outputs.get(from.node.0)?.get(from.port)?.as_ref();
            match source.edge {
                Edge::Forward => dataset,
                Edge::Feedback => dataset.or_else(|| wiring::empty_output(ports, from)),
            }
        })
        .collect()
}

/// Whether `sent`, node `node`'s changes on each input, may bring older data, so the rows the
/// node returns may come from it ([`Graph::publish`](super::Graph::publish), ADR 0037).
///
/// A reset or a revise does over a forward edge. Over a feedback edge only a reset does
/// (ADR 0042): a source in the loop that got a revise sends its new rows on as a revise too,
/// so if that revise counted, every step after one would mute the next, and a live strategy
/// fed its broker's fills would never pass another order. A revise over the edge can make the
/// node rewrite rows it sent, which go on as a revise or an update that no order gate passes.
/// The rows it adds at the end are no older than those a late append on the edge could bring.
pub(super) fn holds_history(ports: &[Ports], node: NodeId, sent: &[Vec<Change>]) -> bool {
    let edges = ports
        .get(node.0)
        .map_or(&[][..], |ports| &ports.sources[..]);
    sent.iter().enumerate().any(|(port, changes)| {
        let over_feedback = edges
            .get(port)
            .copied()
            .flatten()
            .is_some_and(|source| source.edge == Edge::Feedback);
        changes.iter().any(|change| match change {
            Change::Reset(_) => true,
            Change::Revise { .. } => !over_feedback,
            Change::Append(_) | Change::UpdateLast(_) => false,
        })
    })
}

/// A reset of each of `datasets`, for a node starting over.
pub(super) fn resets(datasets: &[&Dataset]) -> Vec<Vec<Change>> {
    datasets
        .iter()
        .map(|&dataset| vec![Change::Reset(dataset.clone())])
        .collect()
}
