//! Undo and redo of the host's edits (#119).
//!
//! Each edit the graph records comes with its inverse: the edits that take it back. An undo
//! makes the inverse edits like any other, so the journal records them as ordinary edits and a
//! replay repeats them without knowing they were an undo. Making them records their own
//! inverses, which become the redo step. A new edit clears what could be redone.
//!
//! Every edit is in the history except [`wake`](Graph::wake), which has nothing to take back,
//! and the empty ids a [load](Graph::load) reserves, since a load isn't an edit the user made.
//! Every edit can be taken back, since every node has a description to build it again from.
//! A [replay](Graph::replay) clears the history and its edits stay out of it, because the
//! journal doesn't say which edits were undos or which were grouped. The history keeps the
//! latest 1000 steps unless the host sets another [limit](Graph::set_undo_limit).
//!
//! An undo or a redo is made whole or not at all. The history keeps the ports of each node an
//! inverse puts back, and the undo builds every node it needs before it makes any edit. A
//! factory that fails, or builds a node with other ports, stops it there. Otherwise every edit
//! fits: the history matches the graph, and each node it puts back has the ports it had.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::wiring::{Built, Signature};
use super::{Graph, NodeError, NodeId, Rebuild, UndoError};
use crate::description::{NodeDescription, NodeFactory};
use crate::drawing::{Drawing, DrawingId};
use crate::journal::HostEdit;
use crate::{InputPort, OutputPort};

/// How many steps the history keeps unless the host sets another limit.
const DEFAULT_UNDO_LIMIT: usize = 1000;

impl Graph {
    /// Starts a group: the edits made until the matching [`end_group`](Self::end_group) are
    /// undone and redone as one step, such as every move of a dragged handle. The graph can
    /// [`step`](Self::step) while it is open.
    ///
    /// Groups nest: a group started inside another is part of it, and the step ends with the
    /// outermost group.
    pub fn begin_group(&mut self) {
        self.history.group_depth = self.history.group_depth.saturating_add(1);
    }

    /// Ends the group the latest [`begin_group`](Self::begin_group) started. A group with no
    /// edits leaves no step.
    pub fn end_group(&mut self) {
        self.history.group_depth = self.history.group_depth.saturating_sub(1);
        if self.history.group_depth == 0 {
            self.history.close_group();
        }
    }

    /// Takes back the latest step. Returns `false` if there is nothing to undo. Nodes it puts
    /// back or rewires start over, as after [`replace`](Self::replace).
    ///
    /// In an open group, the group's edits so far become a step, which is the one taken back.
    /// The group stays open, and the edits after the undo are a step of their own when the
    /// outermost group ends.
    ///
    /// # Errors
    ///
    /// `factory` fails to build a node the undo puts back, or builds one with other ports than
    /// before. Nothing changes then: the step stays to be undone, and a later undo with a
    /// factory that works takes it back.
    pub fn undo(&mut self, factory: &mut dyn NodeFactory) -> Result<bool, UndoError> {
        self.history.close_group();
        let Some(step) = self.history.undo.pop_back() else {
            return Ok(false);
        };
        let built = match build_nodes(&step, factory) {
            Ok(built) => built,
            Err(error) => {
                self.history.undo.push_back(step);
                return Err(error);
            }
        };
        let redo = self.apply_step(step, built)?;
        self.history.push_redo(redo);
        Ok(true)
    }

    /// Makes the latest undone step again. Returns `false` if there is nothing to redo.
    ///
    /// In an open group it works as an undo does: the group stays open, and the edits after
    /// the redo are a step of their own when the outermost group ends.
    ///
    /// # Errors
    ///
    /// As for [`undo`](Self::undo).
    pub fn redo(&mut self, factory: &mut dyn NodeFactory) -> Result<bool, UndoError> {
        // An edit clears the redo steps, so while there is one to redo the open group has no
        // edits, and this closes nothing. It keeps the two alike.
        self.history.close_group();
        let Some(step) = self.history.redo.pop() else {
            return Ok(false);
        };
        let built = match build_nodes(&step, factory) {
            Ok(built) => built,
            Err(error) => {
                self.history.redo.push(step);
                return Err(error);
            }
        };
        let undo = self.apply_step(step, built)?;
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

    /// Keeps at most `limit` steps to undo and `limit` to redo, dropping the ones furthest
    /// from the present. The default is 1000. With 0 nothing is recorded, and nothing can be
    /// undone.
    pub fn set_undo_limit(&mut self, limit: usize) {
        self.history.limit = limit;
        self.history.trim();
    }

    /// Makes `step`'s edits for an undo or a redo, putting `built` in place in order, and
    /// returns what takes them back.
    ///
    /// [`build_nodes`] built them from the same step, before any edit, so a factory that fails
    /// or builds a node with other ports leaves the graph, the journal and the history as they
    /// were.
    fn apply_step(
        &mut self,
        step: Vec<InverseEdit>,
        built: Vec<Built>,
    ) -> Result<Vec<InverseEdit>, UndoError> {
        let mut built = built.into_iter();
        let mut next_built = |_: &NodeDescription| {
            built.next().ok_or_else(|| NodeError {
                message: String::from("the undo built fewer nodes than it puts in place"),
            })
        };
        self.history.applying = Some(Inverse::default());
        let mut failed = None;
        for inverse in step {
            let edit = inverse.into_edit();
            if self.apply(&edit, &mut next_built).is_err() {
                failed = Some(edit);
                break;
            }
        }
        let applying = self.history.applying.take().unwrap_or_default();
        if let Some(edit) = failed {
            // Can't happen: the history matches the graph, and every node the step put in
            // place has the ports the node it stands for had. If it does, part of the step is
            // made and the history no longer matches the graph.
            self.history.clear();
            return Err(UndoError::Diverged { edit });
        }
        Ok(applying.finish())
    }
}

/// An edit that takes back part of an edit, as the history keeps it.
///
/// These are the [`HostEdit`]s an undo or a redo makes: it never adds a node, and nothing it
/// does needs a wake. An edit that puts a node back has the ports that node declared, which the
/// node built for it has to declare too.
#[derive(Debug)]
pub(super) enum InverseEdit {
    /// [`HostEdit::Remove`].
    Remove { node: NodeId },
    /// [`HostEdit::Restore`], of a node that declared `signature`.
    Restore {
        node: NodeId,
        description: NodeDescription,
        signature: Signature,
    },
    /// [`HostEdit::Replace`], with a node that declared `signature`.
    Replace {
        node: NodeId,
        description: NodeDescription,
        signature: Signature,
    },
    /// [`HostEdit::Restart`], of nodes that are built from `rebuilds` in order: `node` and
    /// every node downstream of it, by id.
    Restart {
        node: NodeId,
        rebuilds: Vec<Rebuild>,
    },
    /// [`HostEdit::Connect`].
    Connect { from: OutputPort, to: InputPort },
    /// [`HostEdit::Disconnect`].
    Disconnect { input: InputPort },
    /// [`HostEdit::AddDrawing`], putting a removed drawing back.
    AddDrawing { id: DrawingId, drawing: Drawing },
    /// [`HostEdit::SetDrawing`].
    SetDrawing { id: DrawingId, state: Vec<u8> },
    /// [`HostEdit::RemoveDrawing`].
    RemoveDrawing { id: DrawingId },
}

impl InverseEdit {
    /// The description of each node this edit puts in place, in order, and the ports it has to
    /// declare.
    fn rebuilds(&self) -> Vec<(&NodeDescription, &Signature)> {
        match self {
            Self::Restore {
                description,
                signature,
                ..
            }
            | Self::Replace {
                description,
                signature,
                ..
            } => vec![(description, signature)],
            Self::Restart { rebuilds, .. } => rebuilds
                .iter()
                .map(|rebuild| (&rebuild.description, &rebuild.signature))
                .collect(),
            Self::Remove { .. }
            | Self::Connect { .. }
            | Self::Disconnect { .. }
            | Self::AddDrawing { .. }
            | Self::SetDrawing { .. }
            | Self::RemoveDrawing { .. } => Vec::new(),
        }
    }

    /// The edit as the journal records it.
    fn into_edit(self) -> HostEdit {
        match self {
            Self::Remove { node } => HostEdit::Remove { node },
            Self::Restore {
                node, description, ..
            } => HostEdit::Restore { node, description },
            Self::Replace {
                node, description, ..
            } => HostEdit::Replace { node, description },
            Self::Restart { node, .. } => HostEdit::Restart { node },
            Self::Connect { from, to } => HostEdit::Connect { from, to },
            Self::Disconnect { input } => HostEdit::Disconnect { input },
            Self::AddDrawing { id, drawing } => HostEdit::AddDrawing { id, drawing },
            Self::SetDrawing { id, state } => HostEdit::SetDrawing { id, state },
            Self::RemoveDrawing { id } => HostEdit::RemoveDrawing { id },
        }
    }

    /// The same as [`into_edit`](Self::into_edit), for an error that names the edit.
    fn to_edit(&self) -> HostEdit {
        match self {
            Self::Remove { node } => HostEdit::Remove { node: *node },
            Self::Restore {
                node, description, ..
            } => HostEdit::Restore {
                node: *node,
                description: description.clone(),
            },
            Self::Replace {
                node, description, ..
            } => HostEdit::Replace {
                node: *node,
                description: description.clone(),
            },
            Self::Restart { node, .. } => HostEdit::Restart { node: *node },
            Self::Connect { from, to } => HostEdit::Connect {
                from: *from,
                to: *to,
            },
            Self::Disconnect { input } => HostEdit::Disconnect { input: *input },
            Self::AddDrawing { id, drawing } => HostEdit::AddDrawing {
                id: *id,
                drawing: drawing.clone(),
            },
            Self::SetDrawing { id, state } => HostEdit::SetDrawing {
                id: *id,
                state: state.clone(),
            },
            Self::RemoveDrawing { id } => HostEdit::RemoveDrawing { id: *id },
        }
    }
}

/// What undoes and redoes the host's edits.
#[derive(Debug)]
pub(super) struct History {
    /// What takes back each step, the latest last. At most `limit` long.
    undo: VecDeque<Vec<InverseEdit>>,
    /// What makes each undone step again, the latest undone last. At most `limit` long.
    redo: Vec<Vec<InverseEdit>>,
    /// What takes back the open group's edits so far. Empty when no group is open.
    group: Inverse,
    /// How many groups are open, counting the ones inside others.
    group_depth: usize,
    /// What takes back the undo or redo being applied.
    applying: Option<Inverse>,
    /// Whether a replay is making edits, which stay out of the history.
    replaying: bool,
    /// How many steps `undo` and `redo` each keep.
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            group: Inverse::default(),
            group_depth: 0,
            applying: None,
            replaying: false,
            limit: DEFAULT_UNDO_LIMIT,
        }
    }
}

impl History {
    /// Adds `inverse`, the edits that undo the edit just made.
    pub(super) fn record(&mut self, inverse: Vec<InverseEdit>) {
        if self.replaying || self.limit == 0 {
            return;
        }
        if let Some(applying) = &mut self.applying {
            applying.add(inverse);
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

    /// Forgets every step, and the open group's edits so far. Keeps the limit, and how many
    /// groups are open, since the host still ends them.
    fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.group = Inverse::default();
    }

    /// Puts the open group's edits so far on the undo stack, unless there are none. The group
    /// stays open, if one is.
    fn close_group(&mut self) {
        let group = mem::take(&mut self.group);
        self.push_undo(group.finish());
    }

    /// Puts `step` on top of the undo stack, unless it is empty, and drops the oldest step if
    /// that makes too many.
    fn push_undo(&mut self, step: Vec<InverseEdit>) {
        if !step.is_empty() {
            self.undo.push_back(step);
            self.trim();
        }
    }

    /// Puts `step` on top of the redo stack, and drops the first undone step if that makes
    /// too many.
    fn push_redo(&mut self, step: Vec<InverseEdit>) {
        self.redo.push(step);
        self.trim();
    }

    /// Drops steps until each stack has at most `limit`: the oldest steps to undo, and the
    /// first undone of the steps to redo. With a limit of 0 it drops the open group's edits
    /// too.
    fn trim(&mut self) {
        let excess = self.undo.len().saturating_sub(self.limit);
        self.undo.drain(..excess);
        let excess = self.redo.len().saturating_sub(self.limit);
        self.redo.drain(..excess);
        if self.limit == 0 {
            self.group = Inverse::default();
        }
    }
}

/// The edits that take back a run of edits, built up as the edits are made.
#[derive(Debug, Default)]
struct Inverse {
    /// The edits in the reverse of the order to make them. The inverse of the latest edit
    /// goes on the end, and `finish` reverses the whole list once, which keeps adding O(1)
    /// per edit.
    reversed: Vec<InverseEdit>,
    /// The node that the most recently added inverse starts by replacing, if any.
    replaced: Option<NodeId>,
}

impl Inverse {
    fn is_empty(&self) -> bool {
        self.reversed.is_empty()
    }

    /// Adds `inverse`, the edits that take back the edit made after the others.
    ///
    /// An inverse that is only a replace of the node the previous inverse replaces (no
    /// connects follow it) is skipped, so dragging a setting through 100 values undoes with
    /// one replace. The previous inverse runs right after it and puts the node back as it was
    /// before both, keeping its wires, since the skipped replace dropped none.
    fn add(&mut self, inverse: Vec<InverseEdit>) {
        let replaced = match inverse.first() {
            Some(InverseEdit::Replace { node, .. }) => Some(*node),
            Some(
                InverseEdit::Remove { .. }
                | InverseEdit::Restore { .. }
                | InverseEdit::Restart { .. }
                | InverseEdit::Connect { .. }
                | InverseEdit::Disconnect { .. }
                | InverseEdit::AddDrawing { .. }
                | InverseEdit::SetDrawing { .. }
                | InverseEdit::RemoveDrawing { .. },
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
    fn finish(self) -> Vec<InverseEdit> {
        let mut edits = self.reversed;
        edits.reverse();
        edits
    }
}

/// Builds each node the edits in `step` put in place, in order, and checks that each declares
/// the ports the node it stands for did.
fn build_nodes(
    step: &[InverseEdit],
    factory: &mut dyn NodeFactory,
) -> Result<Vec<Built>, UndoError> {
    let mut built = Vec::new();
    for inverse in step {
        for (description, signature) in inverse.rebuilds() {
            let node = factory
                .build(description)
                .map_err(|error| UndoError::Build {
                    edit: inverse.to_edit(),
                    error,
                })?;
            let node = Built::new(node, description.clone());
            if !node.has(signature) {
                return Err(UndoError::OtherPorts {
                    edit: inverse.to_edit(),
                });
            }
            built.push(node);
        }
    }
    Ok(built)
}
