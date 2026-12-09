//! Undo and redo of the host's edits (#119), and keeping them across a replay or a reload
//! (#155, ADR 0045).
//!
//! Each edit the graph records comes with its inverse: the edits that take it back. An undo
//! makes the inverse edits like any other, which records their own inverses, and those become
//! the redo step. A new edit clears what could be redone.
//!
//! Every edit is in the history except [`wake`](Graph::wake), which has nothing to take back,
//! and the empty ids a [load](Graph::load) reserves. Every edit can be taken back, since every
//! node has a description to build it again from. The history keeps the latest 1000 steps
//! unless the host sets another [limit](Graph::set_undo_limit).
//!
//! The journal marks what the history is built from: where each group starts and ends, the
//! edits each undo and redo made, and where the history was set. A [replay](Graph::replay)
//! records the edits it makes as the live graph did and follows the marks, so it builds the
//! same history. A [save](Graph::save) keeps the history, and a load puts it back.
//!
//! An undo or a redo is made whole or not at all. The history keeps the ports of each node an
//! inverse puts back, and the undo builds every node it needs before it makes any edit. A
//! factory that fails, or builds a node with other ports, stops it there. Otherwise every edit
//! fits: the history matches the graph, and each node it puts back has the ports it had. A
//! history loaded from a workspace hasn't kept the ports, so its steps rely on the factory
//! building the same node from a description, as a replay does.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::saved::{Connection, SavedEdit, SavedHistory, SavedNode};
use super::wiring::{Built, Signature};
use super::{Graph, NodeError, NodeId, Rebuild, ReplayError, UndoError};
use crate::description::{NodeDescription, NodeFactory};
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
        self.edits.push(HostEdit::BeginGroup);
    }

    /// Ends the group the latest [`begin_group`](Self::begin_group) started. A group with no
    /// edits leaves no step.
    pub fn end_group(&mut self) {
        self.history.group_depth = self.history.group_depth.saturating_sub(1);
        if self.history.group_depth == 0 {
            self.history.close_group();
        }
        self.edits.push(HostEdit::EndGroup);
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
        self.take_step(Direction::Undo, factory)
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
        self.take_step(Direction::Redo, factory)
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
    ///
    /// The journal doesn't record the limit. A replay builds the history with its own graph's
    /// limit, so a host sets the same limit before it replays to get the same history.
    pub fn set_undo_limit(&mut self, limit: usize) {
        self.history.limit = limit;
        self.history.trim();
    }

    /// Undoes or redoes the latest step, as `direction` says.
    fn take_step(
        &mut self,
        direction: Direction,
        factory: &mut dyn NodeFactory,
    ) -> Result<bool, UndoError> {
        // While there is a step to redo the open group has no edits, since an edit clears the
        // redo steps, so for a redo this closes nothing. It keeps the two alike.
        self.history.close_group();
        let Some(step) = self.history.pop(direction) else {
            return Ok(false);
        };
        let built = match build_nodes(&step, factory) {
            Ok(built) => built,
            Err(error) => {
                self.history.put_back(direction, step);
                return Err(error);
            }
        };
        let opposite = self.apply_step(step, built, direction)?;
        self.history.push_opposite(direction, opposite);
        Ok(true)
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
        direction: Direction,
    ) -> Result<Vec<InverseEdit>, UndoError> {
        let mut built = built.into_iter();
        let mut next_built = |_: &NodeDescription| {
            built.next().ok_or_else(|| NodeError {
                message: String::from("the undo built fewer nodes than it puts in place"),
            })
        };
        let edits: Vec<HostEdit> = step.into_iter().map(InverseEdit::into_edit).collect();
        // Can't fail: the history matches the graph, and every node the step put in place has
        // the ports the node it stands for had. A loaded history hasn't kept the ports, so
        // there it can fail when the factory breaks its promise to build the same node.
        self.make_step(&edits, &mut next_built, direction)
            .map_err(|(edit, _)| UndoError::Diverged { edit: edit.clone() })
    }

    /// Makes `edits` for an undo or a redo, building the nodes they put in place with `build`,
    /// journals them as one [`HostEdit::Undo`] or [`HostEdit::Redo`], and returns what takes
    /// them back.
    ///
    /// If an edit fails, the edits before it stay made and the history is cleared, since it no
    /// longer matches the graph. The error names the edit.
    fn make_step<'a>(
        &mut self,
        edits: &'a [HostEdit],
        build: &mut dyn FnMut(&NodeDescription) -> Result<Built, NodeError>,
        direction: Direction,
    ) -> Result<Vec<InverseEdit>, (&'a HostEdit, ReplayError)> {
        let start = self.edits.len();
        self.history.applying = Some(Inverse::default());
        let made = edits
            .iter()
            .try_for_each(|edit| self.apply(edit, build).map_err(|error| (edit, error)));
        let applying = self.history.applying.take().unwrap_or_default();
        if let Err(failed) = made {
            self.set_history(SavedHistory::default());
            return Err(failed);
        }
        let made: Vec<HostEdit> = self.edits.drain(start.min(self.edits.len())..).collect();
        self.edits.push(direction.journaled(made));
        Ok(applying.finish())
    }

    /// Replays an undo or a redo the journal records as `edits`: makes them, and moves the
    /// step between the stacks as the live graph did.
    ///
    /// The step it takes off has to be the one the edits took back. If it isn't, this history
    /// isn't the recorded graph's, so it is cleared before the edits are made. Finding no step
    /// is no mismatch: the replay started after the step was made, as when the journal was
    /// handed over in parts, or keeps fewer steps.
    pub(super) fn replay_step(
        &mut self,
        edits: &[HostEdit],
        build: &mut dyn FnMut(&NodeDescription) -> Result<Built, NodeError>,
        direction: Direction,
    ) -> Result<(), ReplayError> {
        if let Some(marker) = edits.iter().find(|edit| edit.marks_history()) {
            return Err(ReplayError::Diverged {
                edit: marker.clone(),
            });
        }
        self.history.close_group();
        if let Some(step) = self.history.pop(direction)
            && !step
                .iter()
                .map(InverseEdit::to_edit)
                .eq(edits.iter().cloned())
        {
            self.history.clear();
        }
        let opposite = self
            .make_step(edits, build, direction)
            .map_err(|(_, error)| error)?;
        self.history.push_opposite(direction, opposite);
        Ok(())
    }

    /// Sets the history to `history`, and journals it.
    pub(super) fn set_history(&mut self, history: SavedHistory) {
        self.history.set(&history);
        self.edits.push(HostEdit::SetHistory { history });
    }

    /// The history as a workspace stores it. An open group's edits so far are the latest step
    /// to undo.
    pub(super) fn saved_history(&self) -> SavedHistory {
        self.history.save()
    }
}

/// Whether an undo history step is being taken back or made again.
#[derive(Clone, Copy, Debug)]
pub(super) enum Direction {
    Undo,
    Redo,
}

impl Direction {
    /// `edits` as the journal records them.
    fn journaled(self, edits: Vec<HostEdit>) -> HostEdit {
        match self {
            Self::Undo => HostEdit::Undo { edits },
            Self::Redo => HostEdit::Redo { edits },
        }
    }
}

/// An edit that takes back part of an edit, as the history keeps it.
///
/// These are the [`HostEdit`]s an undo or a redo makes: it never adds a node, and nothing it
/// does needs a wake. An edit that puts a node back has the ports that node declared, which the
/// node built for it has to declare too, unless the edit was loaded from a workspace.
#[derive(Debug)]
pub(super) enum InverseEdit {
    /// [`HostEdit::Remove`].
    Remove { node: NodeId },
    /// [`HostEdit::Restore`], of a node that declared `signature`.
    Restore {
        node: NodeId,
        description: NodeDescription,
        signature: Option<Signature>,
    },
    /// [`HostEdit::Replace`], with a node that declared `signature`.
    Replace {
        node: NodeId,
        description: NodeDescription,
        signature: Option<Signature>,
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
}

impl InverseEdit {
    /// The description of each node this edit puts in place, in order, and the ports it has to
    /// declare.
    fn rebuilds(&self) -> Vec<(&NodeDescription, Option<&Signature>)> {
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
            } => vec![(description, signature.as_ref())],
            Self::Restart { rebuilds, .. } => rebuilds
                .iter()
                .map(|rebuild| (&rebuild.description, rebuild.signature.as_ref()))
                .collect(),
            Self::Remove { .. } | Self::Connect { .. } | Self::Disconnect { .. } => Vec::new(),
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
        }
    }

    /// The edit as a workspace stores it, without the ports.
    fn to_saved(&self) -> SavedEdit {
        let saved_node = |node: &NodeId, description: &NodeDescription| SavedNode {
            id: *node,
            description: description.clone(),
        };
        match self {
            Self::Remove { node } => SavedEdit::Remove { node: *node },
            Self::Restore {
                node, description, ..
            } => SavedEdit::Restore {
                node: saved_node(node, description),
            },
            Self::Replace {
                node, description, ..
            } => SavedEdit::Replace {
                node: saved_node(node, description),
            },
            Self::Restart { node, rebuilds } => SavedEdit::Restart {
                node: *node,
                nodes: rebuilds
                    .iter()
                    .map(|rebuild| saved_node(&rebuild.node, &rebuild.description))
                    .collect(),
            },
            Self::Connect { from, to } => SavedEdit::Connect(Connection {
                from: *from,
                to: *to,
            }),
            Self::Disconnect { input } => SavedEdit::Disconnect { input: *input },
        }
    }

    /// The edit a workspace stored, with no ports to check.
    fn from_saved(saved: &SavedEdit) -> Self {
        match saved {
            SavedEdit::Remove { node } => Self::Remove { node: *node },
            SavedEdit::Restore { node } => Self::Restore {
                node: node.id,
                description: node.description.clone(),
                signature: None,
            },
            SavedEdit::Replace { node } => Self::Replace {
                node: node.id,
                description: node.description.clone(),
                signature: None,
            },
            SavedEdit::Restart { node, nodes } => Self::Restart {
                node: *node,
                rebuilds: nodes
                    .iter()
                    .map(|saved| Rebuild {
                        node: saved.id,
                        description: saved.description.clone(),
                        signature: None,
                    })
                    .collect(),
            },
            SavedEdit::Connect(connection) => Self::Connect {
                from: connection.from,
                to: connection.to,
            },
            SavedEdit::Disconnect { input } => Self::Disconnect { input: *input },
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
            limit: DEFAULT_UNDO_LIMIT,
        }
    }
}

impl History {
    /// Adds `inverse`, the edits that undo the edit just made.
    pub(super) fn record(&mut self, inverse: Vec<InverseEdit>) {
        if self.limit == 0 {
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

    /// Replaces the steps with `saved`'s, keeping the limit, and drops the open group's edits
    /// so far.
    fn set(&mut self, saved: &SavedHistory) {
        let step = |step: &Vec<SavedEdit>| step.iter().map(InverseEdit::from_saved).collect();
        self.undo = saved.undo.iter().map(step).collect();
        self.redo = saved.redo.iter().map(step).collect();
        self.group = Inverse::default();
        self.trim();
    }

    /// The steps as a workspace stores them, with the open group's edits so far as the latest
    /// step to undo.
    fn save(&self) -> SavedHistory {
        let step = |step: &[InverseEdit]| step.iter().map(InverseEdit::to_saved).collect();
        let mut undo: Vec<Vec<SavedEdit>> = self.undo.iter().map(|edits| step(edits)).collect();
        if !self.group.is_empty() {
            undo.push(self.group.edits().map(InverseEdit::to_saved).collect());
        }
        SavedHistory {
            undo,
            redo: self.redo.iter().map(|edits| step(edits)).collect(),
        }
    }

    /// Takes the latest step off the stack `direction` takes steps from.
    fn pop(&mut self, direction: Direction) -> Option<Vec<InverseEdit>> {
        match direction {
            Direction::Undo => self.undo.pop_back(),
            Direction::Redo => self.redo.pop(),
        }
    }

    /// Puts `step` back where [`pop`](Self::pop) took it from.
    fn put_back(&mut self, direction: Direction, step: Vec<InverseEdit>) {
        match direction {
            Direction::Undo => self.undo.push_back(step),
            Direction::Redo => self.redo.push(step),
        }
    }

    /// Puts `step`, which takes back an undo or a redo, on the other stack.
    fn push_opposite(&mut self, direction: Direction, step: Vec<InverseEdit>) {
        match direction {
            Direction::Undo => self.push_redo(step),
            Direction::Redo => self.push_undo(step),
        }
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
                | InverseEdit::Disconnect { .. },
            )
            | None => None,
        };
        if inverse.len() == 1 && replaced.is_some() && replaced == self.replaced {
            return;
        }
        self.replaced = replaced;
        self.reversed.extend(inverse.into_iter().rev());
    }

    /// The edits, in the order to make them, without taking them.
    fn edits(&self) -> impl Iterator<Item = &InverseEdit> {
        self.reversed.iter().rev()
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
            if signature.is_some_and(|signature| !node.has(signature)) {
                return Err(UndoError::OtherPorts {
                    edit: inverse.to_edit(),
                });
            }
            built.push(node);
        }
    }
    Ok(built)
}
