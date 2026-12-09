//! The bookkeeping behind [`Graph::step`](super::Graph::step): what each node has waiting, how
//! a step gets each node's result, and why publishing a result stopped.

use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::{NodeError, NodeId, Ports, RunError};
use crate::change::Change;
use crate::column::{ColumnValues, Timestamp};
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
    /// The node is new or rewired, or [`Graph::wake`](super::Graph::wake) asked for it.
    pub(super) woken: bool,
    /// The node gets a reset on every input instead of `changes`.
    /// [`Node::update`](super::Node::update) lists when.
    pub(super) needs_reset: bool,
    /// A change in `changes` carries history, so the node's appends go on as revises
    /// ([`Graph::publish_change`](super::Graph::publish_change)).
    pub(super) inputs_carry_history: bool,
    /// The earliest time [`Graph::load_older`](super::Graph::load_older) asked for since the
    /// node last updated.
    pub(super) load_older: Option<Timestamp>,
}

impl Inbox {
    pub(super) fn new(inputs: usize) -> Self {
        Self {
            changes: vec![Vec::new(); inputs],
            woken: true,
            needs_reset: true,
            inputs_carry_history: false,
            load_older: None,
        }
    }

    /// The inbox of a removed node, which has no inputs and is never woken.
    pub(super) fn never_due() -> Self {
        Self {
            changes: Vec::new(),
            woken: false,
            needs_reset: false,
            inputs_carry_history: false,
            load_older: None,
        }
    }

    /// Whether the node should update in this step.
    pub(super) fn is_due(&self) -> bool {
        self.woken || self.changes.iter().any(|changes| !changes.is_empty())
    }

    /// Empties the inbox for an update.
    ///
    /// The changes are drained even when resets replace them, so stale changes can't reach a
    /// later update.
    pub(super) fn take(&mut self) -> Taken {
        let taken = Taken {
            queued: self.changes.iter_mut().map(mem::take).collect(),
            starting_over: self.needs_reset,
            from_history: self.needs_reset || self.inputs_carry_history,
            load_older: self.load_older.take(),
        };
        self.woken = false;
        self.needs_reset = false;
        self.inputs_carry_history = false;
        taken
    }

    /// Wakes the node and asks it for rows back to `from`, or to an earlier time asked for
    /// since it last updated.
    pub(super) fn ask_older(&mut self, from: Timestamp) {
        self.woken = true;
        self.load_older = Some(self.load_older.map_or(from, |asked| asked.min(from)));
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
        self.inputs_carry_history = false;
    }
}

/// What [`Inbox::take`] empties out of an inbox for one update.
pub(super) struct Taken {
    /// The changes queued on each input port.
    pub(super) queued: Vec<Vec<Change>>,
    /// The node gets a reset on every input instead of `queued`.
    pub(super) starting_over: bool,
    /// A queued change carries history, or the node is starting over.
    pub(super) from_history: bool,
    /// The earliest time [`Graph::load_older`](super::Graph::load_older) asked for.
    pub(super) load_older: Option<Timestamp>,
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
    /// of its queued changes, and `from_history` whether one of them carries history.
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

/// The datasets feeding a node, one per input port in port order. `None` if a port is
/// unconnected or its source has no dataset yet.
pub(super) fn input_datasets<'a>(
    ports: &Ports,
    outputs: &'a [Vec<Option<Dataset>>],
) -> Option<Vec<&'a Dataset>> {
    ports
        .sources
        .iter()
        .map(|source| {
            let from = (*source)?;
            outputs.get(from.node.0)?.get(from.port)?.as_ref()
        })
        .collect()
}

/// Whether `change`, which has been applied to make `output`, keeps the output's live rows,
/// those from `first_live` on (ADR 0044). `first_live_key` is the key row `first_live` had
/// before the change, or `None` if there was no such row.
///
/// An append or an update of the last row keeps them, and a reset doesn't. A revise keeps them
/// if it rewrites no row before `first_live` and the row now at `first_live` isn't dated
/// earlier than the one that was there. Older rows loaded in front of the live rows fail the
/// date check. An output with no live rows, or no key, has no key to compare, so its revises
/// never keep them; bar replay relies on this.
pub(super) fn keeps_live_rows(
    change: &Change,
    output: &Dataset,
    first_live: usize,
    first_live_key: Option<Key>,
) -> bool {
    match change {
        Change::Append(_) | Change::UpdateLast(_) => true,
        Change::Reset(_) => false,
        Change::Revise { rows, .. } => {
            first_live <= rows.start
                && first_live_key.is_some_and(|before| {
                    key_at(output, first_live).is_some_and(|after| after.is_at_or_after(before))
                })
        }
    }
}

/// A key value, of the key column's type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Key {
    F64(f64),
    I64(i64),
    Timestamp(Timestamp),
}

impl Key {
    /// Whether `self` sorts at or after `other`. Keys of different types never do.
    pub(super) fn is_at_or_after(self, other: Self) -> bool {
        match (self, other) {
            (Self::F64(a), Self::F64(b)) => a >= b,
            (Self::I64(a), Self::I64(b)) => a >= b,
            (Self::Timestamp(a), Self::Timestamp(b)) => a >= b,
            (Self::F64(_) | Self::I64(_) | Self::Timestamp(_), _) => false,
        }
    }
}

/// Whether `change` is an append whose first row is dated at or before `history_end`, the last
/// row that came as history on the node's inputs
/// ([`Graph::history_end`](super::Graph::history_end)), so it carries history (ADR 0044). An
/// output keyed by another type than its inputs, or with no key, has nothing to compare.
pub(super) fn appends_history(change: &Change, history_end: Option<Key>) -> bool {
    match change {
        Change::Append(rows) => history_end
            .zip(key_at(rows, 0))
            .is_some_and(|(end, first)| end.is_at_or_after(first)),
        Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. } => false,
    }
}

/// The key of row `row` of `dataset`, or `None` if it has no key or no such row.
pub(super) fn key_at(dataset: &Dataset, row: usize) -> Option<Key> {
    match &dataset.key()?.values {
        ColumnValues::F64(values) => values.get(row).copied().map(Key::F64),
        ColumnValues::I64(values) => values.get(row).copied().map(Key::I64),
        ColumnValues::Timestamp(values) => values.get(row).copied().map(Key::Timestamp),
        // Keys are never of these types.
        ColumnValues::Str(_) | ColumnValues::Bool(_) => None,
    }
}

/// A reset of each of `datasets`, for a node starting over.
pub(super) fn resets(datasets: &[&Dataset]) -> Vec<Vec<Change>> {
    datasets
        .iter()
        .map(|&dataset| vec![Change::Reset(dataset.clone())])
        .collect()
}
