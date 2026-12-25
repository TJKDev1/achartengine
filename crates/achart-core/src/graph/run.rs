//! The bookkeeping behind [`Graph::step`](super::Graph::step): what each node has waiting, how
//! a step gets each node's result, and why publishing a result stopped.

use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::wiring::{self, Edge};
use super::{NodeError, NodeId, OutputPort, OutputSlot, Ports, RunError};
use crate::change::Change;
use crate::column::{ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::journal::JournalStep;

/// What a node has queued for the next step: changes over feedback edges (ADR 0042) and
/// whether the node asked to update again ([`Context::update_again`](super::Context::update_again)).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NextStep {
    /// One list per input port: the changes a feedback edge brought in this step, which
    /// [`Inbox::deliver_next_step`] moves to [`Inbox::changes`] at the start of the next. Empty
    /// for an input fed over a forward edge.
    pub(super) changes: Vec<Vec<Change>>,
    /// One flag per input port: a change in `changes` on it carries history of its source's
    /// own making, so it counts once delivered. History the source only took from its own
    /// inputs doesn't count over a feedback edge
    /// ([`Graph::publish_change`](super::Graph::publish_change), ADR 0044).
    pub(super) history: Vec<bool>,
    /// The node asked to update again in the next step, which [`Inbox::deliver_next_step`]
    /// turns into [`Inbox::woken`] at the start of the next step.
    pub(super) update_again: bool,
}

impl NextStep {
    fn new(inputs: usize) -> Self {
        Self {
            changes: vec![Vec::new(); inputs],
            history: vec![false; inputs],
            update_again: false,
        }
    }

    fn empty() -> Self {
        Self {
            changes: Vec::new(),
            history: Vec::new(),
            update_again: false,
        }
    }
}

/// What a node has waiting for its next update.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Inbox {
    /// One list per input port: the changes since the node last updated, oldest first.
    ///
    /// The nodes before this one fill it during a step, and this node empties it later in the
    /// same step, by updating or starting over. So it is empty between steps.
    pub(super) changes: Vec<Vec<Change>>,
    /// Changes over feedback edges and any pending update-again request for the next step.
    pub(super) next: NextStep,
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
            next: NextStep::new(inputs),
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
            next: NextStep::empty(),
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
        let mut queued = Vec::with_capacity(self.changes.len());
        for changes in &mut self.changes {
            queued.push(mem::take(changes));
        }
        let taken = Taken {
            queued,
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

    /// Whether a feedback edge brought changes for the next step, or the node asked to update
    /// again.
    pub(super) fn has_next_step(&self) -> bool {
        self.next.update_again || self.next.changes.iter().any(|changes| !changes.is_empty())
    }

    /// Drops the changes input `port` holds for the next step, and any pending
    /// `update_again` request on this node.
    pub(super) fn drop_next_step(&mut self, port: usize) {
        if let Some(changes) = self.next.changes.get_mut(port) {
            changes.clear();
        }
        self.next.update_again = false;
    }

    /// Moves the changes feedback edges brought in the last step to `changes`, and turns a
    /// pending `update_again` request into `woken`, at the start of a step. `changes` is empty
    /// between steps, so feedback changes arrive alone and in the order they were made.
    pub(super) fn deliver_next_step(&mut self) {
        for (changes, next_step) in self.changes.iter_mut().zip(&mut self.next.changes) {
            changes.append(next_step);
        }
        for history in &mut self.next.history {
            self.inputs_carry_history |= mem::take(history);
        }
        self.woken |= mem::take(&mut self.next.update_again);
    }

    /// For a node whose input was just connected, or whose optional input was disconnected: it
    /// updates in the next step, with resets.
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
    /// A required input is unconnected or has no data yet, so the node wasn't called.
    Waiting,
    /// The node ran and returned its outcome.
    Ran(Ran),
}

/// The outcome of a node that ran in [`Graph::update_node`](super::Graph::update_node).
pub(super) struct Ran {
    pub(super) result: Result<Vec<Vec<Change>>, NodeError>,
    /// Whether the node got resets in place of its queued changes.
    pub(super) starting_over: bool,
    /// Whether an input change carried history.
    pub(super) from_history: bool,
    /// Whether the node called [`Context::update_again`](super::Context::update_again).
    pub(super) update_again: bool,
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

/// For each optional input of `node` fed over a forward edge by a source that has no dataset,
/// its port and an empty dataset with the columns the source produces now, which are the ones
/// `node` derived its output schemas from (ADR 0032). Empty for almost every update.
pub(super) fn stand_ins(
    ports: &[Ports],
    node: NodeId,
    outputs: &[Vec<Option<OutputSlot>>],
) -> Vec<(usize, Dataset)> {
    let mut stand_ins = Vec::new();
    let Some(own) = ports.get(node.0) else {
        return stand_ins;
    };
    for (port, (source, free)) in own.sources.iter().zip(&own.empty_inputs).enumerate() {
        if let (Some(source), Some(_)) = (*source, free)
            && source.edge != Edge::Feedback
            && dataset_of(outputs, source.from).is_none()
            && let Some(empty) = wiring::fed_schema(ports, source).and_then(Dataset::empty)
        {
            stand_ins.push((port, empty));
        }
    }
    stand_ins
}

/// The dataset of `output`, or `None` until its first reset.
fn dataset_of(outputs: &[Vec<Option<OutputSlot>>], output: OutputPort) -> Option<&Dataset> {
    let slot = outputs.get(output.node.0)?.get(output.port)?;
    slot.as_ref().map(|slot| &slot.dataset)
}

/// The datasets feeding `node`, one per input port in port order. `None` if a required port is
/// unconnected, or fed over a forward edge by a source that has no dataset yet.
///
/// An optional port with no source reads an empty dataset with its schema's columns. One whose
/// source has no dataset reads its entry in `stand_ins`, from [`stand_ins`], or the same as
/// with no source if the source's schema can't describe a dataset.
///
/// A port fed over a feedback edge by a source with no dataset gets an empty dataset with the
/// source's columns, so the node doesn't wait for a source that runs after it and may be
/// waiting for it in turn (ADR 0042).
pub(super) fn input_datasets<'a>(
    ports: &'a [Ports],
    node: NodeId,
    outputs: &'a [Vec<Option<OutputSlot>>],
    stand_ins: &'a [(usize, Dataset)],
) -> Option<Vec<&'a Dataset>> {
    let sources = &ports.get(node.0)?.sources;
    let mut datasets = Vec::with_capacity(sources.len());
    for (port, source) in sources.iter().enumerate() {
        let Some(source) = *source else {
            datasets.push(wiring::empty_input(ports, node.input(port))?);
            continue;
        };
        let resolved = dataset_of(outputs, source.from).or_else(|| match source.edge {
            Edge::Forward | Edge::View => stand_ins
                .iter()
                .find_map(|(at, empty)| (*at == port).then_some(empty))
                .or_else(|| wiring::empty_input(ports, node.input(port))),
            Edge::Feedback => wiring::empty_output(ports, source.from),
        })?;
        datasets.push(resolved);
    }
    Some(datasets)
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

    /// Whether `self` sorts before `other`. Keys of different types never do.
    pub(super) fn is_before(self, other: Self) -> bool {
        match (self, other) {
            (Self::F64(a), Self::F64(b)) => a < b,
            (Self::I64(a), Self::I64(b)) => a < b,
            (Self::Timestamp(a), Self::Timestamp(b)) => a < b,
            (Self::F64(_) | Self::I64(_) | Self::Timestamp(_), _) => false,
        }
    }
}

/// Whether `change` is an append whose first row is dated at or before one of `history_ends`,
/// the bounds of the node's history ([`Graph::history_ends`](super::Graph::history_ends)), so
/// it carries history (ADR 0044, ADR 0047). Only a bound of the same key type counts, so an
/// output keyed by another type than every bound, or with no key, has nothing to compare.
pub(super) fn appends_history(change: &Change, history_ends: &[Key]) -> bool {
    match change {
        Change::Append(rows) => key_at(rows, 0)
            .is_some_and(|first| history_ends.iter().any(|end| end.is_at_or_after(first))),
        Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. } => false,
    }
}

/// Whether `change` brings rows dated before `stale_before`, the oldest time a source's live row
/// can have ([`Graph::stale_before`](super::Graph::stale_before)), so it carries history
/// (ADR 0050). Only the first new row of an append, an update of the last row or a revise is
/// read, since the rows after it are sorted after it. A reset carries history anyway, and a
/// row keyed by another type than a time has nothing to compare with.
pub(super) fn brings_stale_rows(change: &Change, stale_before: Option<Key>) -> bool {
    let first = match change {
        Change::Append(rows) | Change::UpdateLast(rows) | Change::Revise { with: rows, .. } => {
            key_at(rows, 0)
        }
        Change::Reset(_) => None,
    };
    stale_before
        .zip(first)
        .is_some_and(|(oldest_live, first)| first.is_before(oldest_live))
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

/// Whether the changes node `node` got over its feedback edges carry history, apart from what
/// their source flagged ([`NextStep::history`]). `datasets` are the inputs'
/// datasets with `sent`, the changes on each input, applied.
///
/// Any change fed back carries history unless it only adds rows at the end or updates the last
/// row ([`only_new_rows`]): a reset, older rows loaded in front, a fill rewritten (ADR 0042).
/// Changes over a forward edge are left to the flag their source set.
pub(super) fn feedback_brings_history(
    ports: &[Ports],
    node: NodeId,
    datasets: &[&Dataset],
    sent: &[Vec<Change>],
) -> bool {
    let sources = ports
        .get(node.0)
        .map_or(&[][..], |ports| &ports.sources[..]);
    sent.iter().enumerate().any(|(port, changes)| {
        let over_feedback = sources
            .get(port)
            .copied()
            .flatten()
            .is_some_and(|source| source.edge == Edge::Feedback);
        let rows = datasets.get(port).map_or(0, |dataset| dataset.row_count());
        over_feedback && !only_new_rows(changes, rows)
    })
}

/// Whether `changes`, which left a dataset with `rows` rows, only add rows at its end or update
/// its last row: appends, updates of the last row, and revises of no rows at the end.
pub(super) fn only_new_rows(changes: &[Change], rows: usize) -> bool {
    // Walks back from the end, so `rows` is the row count after each change in turn.
    let mut rows = rows;
    for change in changes.iter().rev() {
        let before = match change {
            Change::Reset(_) => return false,
            Change::Append(new) => rows.checked_sub(new.row_count()),
            Change::UpdateLast(_) => Some(rows),
            Change::Revise { rows: range, with } => {
                let before = rows
                    .checked_sub(with.row_count())
                    .and_then(|kept| kept.checked_add(range.len()));
                if !range.is_empty() || before != Some(range.start) {
                    return false;
                }
                before
            }
        };
        let Some(before) = before else {
            return false;
        };
        rows = before;
    }
    true
}

/// A reset of each of `datasets`, for a node starting over.
pub(super) fn resets(datasets: &[&Dataset]) -> Vec<Vec<Change>> {
    let mut out = Vec::with_capacity(datasets.len());
    for &dataset in datasets {
        out.push(vec![Change::Reset(dataset.clone())]);
    }
    out
}
