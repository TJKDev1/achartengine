//! Undo and redo of the host's edits (#119).
//!
//! Each edit the graph records comes with its inverse: the edits that take it back. An undo
//! makes the inverse edits like any other, so the journal records them as ordinary edits and a
//! replay repeats them without knowing they were an undo. Making them records their own
//! inverses, which become the redo step. A new edit clears what could be redone.
//!
//! Every edit is in the history except [`wake`](Graph::wake), which has nothing to take back.
//! Every edit can be taken back, since every node has a description to build it again from.
//! A [replay](Graph::replay) clears the history and its edits stay out of it, because the
//! journal doesn't say which edits were undos or which were grouped. The history keeps the
//! latest 1000 steps unless the host sets another [limit](Graph::set_undo_limit).
//!
//! An undo or a redo is made whole or not at all. It builds every node it needs first, then
//! tries its edits on a copy of the graph's wiring, and only then makes them.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

use super::wiring::{self, Built, Ports};
use super::{Graph, InputPort, NodeError, NodeId, OutputPort, UndoError};
use crate::description::{NodeDescription, NodeFactory};
use crate::journal::HostEdit;

/// How many steps the history keeps unless the host sets another limit.
const DEFAULT_UNDO_LIMIT: usize = 1000;

impl Graph {
    /// Starts a group: the edits made until the matching [`end_group`](Self::end_group) are
    /// undone and redone as one step, such as every move of a dragged handle. Steps can run
    /// while it is open.
    ///
    /// Groups nest: a group started inside another is part of it, and the step ends with the
    /// outermost group.
    pub fn begin_group(&mut self) {
        self.history.group_depth = self.history.group_depth.saturating_add(1);
    }

    /// Ends the group the latest [`begin_group`](Self::begin_group) started. A group with no
    /// edits leaves no step.
    ///
    /// Does nothing if no group is open, which is also the case after an [`undo`](Self::undo)
    /// or a [`redo`](Self::redo) ended the groups that were open.
    pub fn end_group(&mut self) {
        self.history.group_depth = self.history.group_depth.saturating_sub(1);
        if self.history.group_depth == 0 {
            self.history.close_group();
        }
    }

    /// Takes back the latest step, ending an open group first. Returns `false` if there is
    /// nothing to undo. Nodes it puts back or rewires start over, as after
    /// [`replace`](Self::replace).
    ///
    /// # Errors
    ///
    /// `factory` fails to build a node the undo puts back, or builds one with other ports than
    /// before. Nothing changes then: the step stays to be undone, and a later undo with a
    /// factory that works takes it back.
    pub fn undo(&mut self, factory: &mut dyn NodeFactory) -> Result<bool, UndoError> {
        self.history.end_groups();
        let Some(step) = self.history.undo.back().cloned() else {
            return Ok(false);
        };
        let redo = self.apply_step(&step, factory)?;
        self.history.undo.pop_back();
        self.history.redo.push(redo);
        Ok(true)
    }

    /// Makes the latest undone step again. Returns `false` if there is nothing to redo.
    ///
    /// # Errors
    ///
    /// As for [`undo`](Self::undo).
    pub fn redo(&mut self, factory: &mut dyn NodeFactory) -> Result<bool, UndoError> {
        self.history.end_groups();
        let Some(step) = self.history.redo.last().cloned() else {
            return Ok(false);
        };
        let undo = self.apply_step(&step, factory)?;
        self.history.redo.pop();
        self.history.push_undo(undo);
        Ok(true)
    }

    /// Whether [`undo`](Self::undo) has a step to take back, counting an open group.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.history.group.is_empty() || !self.history.undo.is_empty()
    }

    /// Whether [`redo`](Self::redo) has a step to make again.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    /// Keeps at most `limit` steps to undo, dropping the oldest ones. The default is 1000.
    /// With 0 nothing can be undone.
    pub fn set_undo_limit(&mut self, limit: usize) {
        self.history.limit = limit;
        self.history.trim();
    }

    /// Makes `step`'s edits for an undo or a redo, and returns what takes them back.
    ///
    /// Builds the nodes and tries the edits first, so a factory that fails or builds a node
    /// with other ports leaves the graph, the journal and the history as they were.
    fn apply_step(
        &mut self,
        step: &[HostEdit],
        factory: &mut dyn NodeFactory,
    ) -> Result<Vec<HostEdit>, UndoError> {
        let built = build_nodes(step, factory)?;
        rehearse(self.ports.clone(), step, &built)?;
        let mut built = built.into_iter();
        let mut next_built = |_: &NodeDescription| {
            built.next().ok_or_else(|| NodeError {
                message: String::from("the undo built fewer nodes than it puts in place"),
            })
        };
        self.history.making = Some(Inverse::default());
        let mut failed = None;
        for edit in step {
            if self.apply(edit, &mut next_built).is_err() {
                failed = Some(edit);
                break;
            }
        }
        let making = self.history.making.take().unwrap_or_default();
        if let Some(edit) = failed {
            // Can't happen: `rehearse` made the same edits on a copy. If it does, part of the
            // step is made and the history no longer matches the graph.
            self.history.clear();
            return Err(UndoError::Diverged { edit: edit.clone() });
        }
        Ok(making.finish())
    }
}

/// What undoes and redoes the host's edits.
#[derive(Debug)]
pub(super) struct History {
    /// What takes back each step, the latest last. At most `limit` long.
    undo: VecDeque<Vec<HostEdit>>,
    /// What makes each undone step again, the latest undone last.
    redo: Vec<Vec<HostEdit>>,
    /// What takes back the open group so far. Empty when no group is open.
    group: Inverse,
    /// How many groups are open, counting the ones inside others.
    group_depth: usize,
    /// What takes back the undo or redo being made.
    making: Option<Inverse>,
    /// Whether a replay is making edits, which stay out of the history.
    replaying: bool,
    /// How many steps `undo` keeps.
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            group: Inverse::default(),
            group_depth: 0,
            making: None,
            replaying: false,
            limit: DEFAULT_UNDO_LIMIT,
        }
    }
}

impl History {
    /// Adds `inverse`, the edits that undo the edit just made.
    pub(super) fn record(&mut self, inverse: Vec<HostEdit>) {
        if self.replaying {
            return;
        }
        if let Some(making) = &mut self.making {
            making.add(inverse);
            return;
        }
        self.redo.clear();
        if self.group_depth > 0 {
            self.group.add(inverse);
        } else {
            self.push_undo(inverse);
        }
    }

    /// Clears the history for a replay, and keeps the replay's edits out of it until
    /// [`end_replay`](Self::end_replay).
    pub(super) fn start_replay(&mut self) {
        self.clear();
        self.replaying = true;
    }

    pub(super) fn end_replay(&mut self) {
        self.replaying = false;
    }

    /// Forgets every step and open group, and keeps the limit.
    fn clear(&mut self) {
        *self = Self {
            limit: self.limit,
            ..Self::default()
        };
    }

    /// Ends every open group, for an undo or a redo.
    fn end_groups(&mut self) {
        self.group_depth = 0;
        self.close_group();
    }

    /// Puts the open group on the undo stack, unless it has no edits.
    fn close_group(&mut self) {
        let group = mem::take(&mut self.group);
        self.push_undo(group.finish());
    }

    /// Puts `step` on top of the undo stack, unless it is empty, and drops the oldest step if
    /// that makes too many.
    fn push_undo(&mut self, step: Vec<HostEdit>) {
        if !step.is_empty() {
            self.undo.push_back(step);
            self.trim();
        }
    }

    /// Drops the oldest steps until there are at most `limit`.
    fn trim(&mut self) {
        let excess = self.undo.len().saturating_sub(self.limit);
        self.undo.drain(..excess);
    }
}

/// The edits that take back a run of edits, built up as the edits are made.
#[derive(Debug, Default)]
struct Inverse {
    /// The edits in the reverse of the order to make them. The inverse of the latest edit
    /// goes on the end, and `finish` reverses the whole list once, which keeps adding O(1)
    /// per edit.
    reversed: Vec<HostEdit>,
    /// The node the latest inverse added replaces, if it starts with a replace.
    replaced: Option<NodeId>,
}

impl Inverse {
    fn is_empty(&self) -> bool {
        self.reversed.is_empty()
    }

    /// Adds `inverse`, the edits that take back the edit made after the others.
    ///
    /// A bare replace of the node the previous inverse replaces is skipped, so dragging a
    /// setting through 100 values undoes with one replace. The previous inverse runs right
    /// after it and puts the node back as it was before both, keeping its wires, since the
    /// skipped replace dropped none.
    fn add(&mut self, inverse: Vec<HostEdit>) {
        let replaced = match inverse.first() {
            Some(HostEdit::Replace { node, .. }) => Some(*node),
            Some(
                HostEdit::Add { .. }
                | HostEdit::Remove { .. }
                | HostEdit::Restore { .. }
                | HostEdit::Connect { .. }
                | HostEdit::Disconnect { .. }
                | HostEdit::Wake { .. },
            )
            | None => None,
        };
        if inverse.len() == 1 && replaced.is_some() && replaced == self.replaced {
            return;
        }
        self.replaced = replaced;
        self.reversed.extend(inverse.into_iter().rev());
    }

    /// The edits, in the order to make them.
    fn finish(self) -> Vec<HostEdit> {
        let mut edits = self.reversed;
        edits.reverse();
        edits
    }
}

/// Builds the node for each edit in `step` that puts one in place, in order.
fn build_nodes(step: &[HostEdit], factory: &mut dyn NodeFactory) -> Result<Vec<Built>, UndoError> {
    let mut built = Vec::new();
    for edit in step {
        let description = match edit {
            HostEdit::Restore { description, .. } | HostEdit::Replace { description, .. } => {
                description
            }
            HostEdit::Add { .. }
            | HostEdit::Remove { .. }
            | HostEdit::Connect { .. }
            | HostEdit::Disconnect { .. }
            | HostEdit::Wake { .. } => continue,
        };
        let node = factory
            .build(description)
            .map_err(|error| UndoError::Build {
                edit: edit.clone(),
                error,
            })?;
        built.push(Built::new(node, description.clone()));
    }
    Ok(built)
}

/// Makes `step`'s edits on `ports`, a copy of the graph's wiring, with `built` the nodes from
/// [`build_nodes`]. Fails at the first edit the graph would refuse, or the first replace that
/// would drop a connection.
fn rehearse(mut ports: Vec<Ports>, step: &[HostEdit], built: &[Built]) -> Result<(), UndoError> {
    let mut built = built.iter();
    for edit in step {
        if !rehearse_edit(&mut ports, edit, &mut built) {
            return Err(UndoError::Diverged { edit: edit.clone() });
        }
    }
    Ok(())
}

/// Makes `edit` on `ports`, and returns whether it fits.
fn rehearse_edit<'a>(
    ports: &mut [Ports],
    edit: &HostEdit,
    built: &mut impl Iterator<Item = &'a Built>,
) -> bool {
    match edit {
        HostEdit::Connect { from, to } => wiring::connect(ports, *from, *to).is_ok(),
        HostEdit::Disconnect { input } => wiring::disconnect(ports, *input).is_some(),
        HostEdit::Remove { node } => put(ports, *node, Present::Yes, None).is_some(),
        HostEdit::Restore { node, .. } => put(ports, *node, Present::No, built.next()).is_some(),
        HostEdit::Replace { node, .. } => put(ports, *node, Present::Yes, built.next())
            .is_some_and(|wires| {
                // The graph would drop the connections that don't fit the new node, and that
                // only happens if it has other ports than the node built before.
                wires
                    .into_iter()
                    .all(|(from, to)| wiring::connect(ports, from, to).is_ok())
            }),
        // An inverse never adds a node or wakes one.
        HostEdit::Add { .. } | HostEdit::Wake { .. } => false,
    }
}

/// Whether a slot must hold a node for an edit to fit.
#[derive(Clone, Copy)]
enum Present {
    Yes,
    No,
}

/// Empties slot `node` of `ports` and puts `new`'s ports in it, or leaves it empty with
/// `None`. Returns the connections it had, or `None` if the slot doesn't exist or isn't
/// `present`.
fn put(
    ports: &mut [Ports],
    node: NodeId,
    present: Present,
    new: Option<&Built>,
) -> Option<Vec<(OutputPort, InputPort)>> {
    let holds_node = ports.get(node.0)?.description.is_some();
    let fits = match present {
        Present::Yes => holds_node,
        Present::No => !holds_node,
    };
    if !fits {
        return None;
    }
    let wires = wiring::disconnect_all(ports, node);
    let slot = ports.get_mut(node.0)?;
    *slot = new.map_or_else(Ports::default, Built::slot_ports);
    Some(wires)
}
