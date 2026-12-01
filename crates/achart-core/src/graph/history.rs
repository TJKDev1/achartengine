//! Undo and redo of the host's edits (#119).
//!
//! Each edit the graph records comes with its inverse: the edits that take it back. An undo
//! makes the inverse edits like any other, so the journal records them as ordinary edits and a
//! replay repeats them without knowing they were an undo. Making them records their own
//! inverses, which become the redo step.

use alloc::vec::Vec;

use super::{Graph, ReplayError, UndoError};
use crate::description::NodeFactory;
use crate::journal::HostEdit;

impl Graph {
    /// Starts a group: the edits made until [`end_group`](Self::end_group) are undone and redone
    /// as one step, such as every move of a dragged handle. Steps can run while it is open.
    ///
    /// Does nothing if a group is already open, so the edits join that group.
    pub fn begin_group(&mut self) {
        if self.history.group.is_none() {
            self.history.group = Some(Revert::new());
        }
    }

    /// Ends the group [`begin_group`](Self::begin_group) started. A group with no edits leaves
    /// no step. Does nothing if no group is open.
    pub fn end_group(&mut self) {
        if let Some(group) = self.history.group.take() {
            push(&mut self.history.undo, group);
        }
    }

    /// Takes back the latest step of edits that isn't undone yet, ending an open group first.
    /// Returns `false` if there is nothing to undo.
    ///
    /// An undo makes edits like the host does, and the journal records them, so a replay
    /// repeats it. The graph's structure ends up as it was before the step. The nodes an undo
    /// puts back or rewires start over, as after [`replace`](Self::replace), so their outputs
    /// are empty until the next [`step`](Self::step).
    ///
    /// Every edit is in the history except [`wake`](Self::wake), which has nothing to take
    /// back. An edit that can't be undone clears the history, because the steps before it
    /// expect the graph as it was before it. Those are removing or replacing a node added with
    /// [`add_node`](Self::add_node), since nothing says how to build it again. For the same
    /// reason, undoing the add of such a node can't be redone. A new edit clears what could be
    /// redone.
    ///
    /// # Errors
    ///
    /// `factory` fails to build a node the undo puts back, or builds one with other ports than
    /// before. The edits before stay made, and the history is cleared.
    pub fn undo(&mut self, factory: &mut dyn NodeFactory) -> Result<bool, UndoError> {
        self.end_group();
        let Some(step) = self.history.undo.pop() else {
            return Ok(false);
        };
        let redo = self.make(&step, factory)?;
        push(&mut self.history.redo, redo);
        Ok(true)
    }

    /// Makes the latest undone step again. Returns `false` if there is nothing to redo.
    ///
    /// # Errors
    ///
    /// As for [`undo`](Self::undo).
    pub fn redo(&mut self, factory: &mut dyn NodeFactory) -> Result<bool, UndoError> {
        self.end_group();
        let Some(step) = self.history.redo.pop() else {
            return Ok(false);
        };
        let undo = self.make(&step, factory)?;
        push(&mut self.history.undo, undo);
        Ok(true)
    }

    /// Whether [`undo`](Self::undo) has a step to take back, counting an open group.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        match &self.history.group {
            None => !self.history.undo.is_empty(),
            // Ending the group puts it on top of the others.
            Some(Revert(Some(edits))) => !edits.is_empty() || !self.history.undo.is_empty(),
            // Ending the group clears the history.
            Some(Revert(None)) => false,
        }
    }

    /// Whether [`redo`](Self::redo) has a step to make again.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    /// Makes `step`'s edits for an undo or a redo, and returns what takes them back.
    fn make(
        &mut self,
        step: &[HostEdit],
        factory: &mut dyn NodeFactory,
    ) -> Result<Revert, UndoError> {
        self.history.capture = Some(Revert::new());
        for edit in step {
            if let Err(error) = self.apply(edit, factory) {
                self.history = History::default();
                return Err(undo_error(error, edit));
            }
        }
        Ok(self.history.capture.take().unwrap_or_else(Revert::new))
    }
}

/// What undoes and redoes the host's edits.
#[derive(Debug, Default)]
pub(super) struct History {
    /// What takes back each step, the latest last.
    undo: Vec<Vec<HostEdit>>,
    /// What makes each undone step again, the latest undone last.
    redo: Vec<Vec<HostEdit>>,
    /// What takes back the open group so far, if one is open.
    group: Option<Revert>,
    /// What takes back an undo or a redo while it runs.
    capture: Option<Revert>,
}

impl History {
    /// Adds `inverse`, the edits that undo the edit just made, or `None` if it can't be undone.
    pub(super) fn record(&mut self, inverse: Option<Vec<HostEdit>>) {
        if let Some(capture) = &mut self.capture {
            capture.add(inverse);
            return;
        }
        self.redo.clear();
        match &mut self.group {
            Some(group) => group.add(inverse),
            None => push(&mut self.undo, Revert(inverse)),
        }
    }
}

/// The edits that take something back, in the order to make them, or `None` once part of it
/// can't be taken back.
#[derive(Debug)]
struct Revert(Option<Vec<HostEdit>>);

impl Revert {
    fn new() -> Self {
        Self(Some(Vec::new()))
    }

    /// Adds the inverse of the edit made after the others, which has to be taken back first.
    fn add(&mut self, inverse: Option<Vec<HostEdit>>) {
        match (&mut self.0, inverse) {
            (Some(edits), Some(inverse)) => {
                edits.splice(0..0, inverse);
            }
            (_, None) | (None, _) => self.0 = None,
        }
    }
}

/// Puts `revert` on top of `stack`. One that can't be made clears the stack instead, because
/// the steps below expect the graph as it was before the part that can't be taken back.
fn push(stack: &mut Vec<Vec<HostEdit>>, revert: Revert) {
    match revert.0 {
        Some(edits) if edits.is_empty() => {}
        Some(edits) => stack.push(edits),
        None => stack.clear(),
    }
}

/// Why `edit` failed in an undo or a redo.
fn undo_error(error: ReplayError, edit: &HostEdit) -> UndoError {
    match error {
        ReplayError::Build { error } => UndoError::Build { error },
        // The history holds the edits in the order they were made, so an edit only stops
        // fitting when a node the factory built has other ports than before. An undo or a redo
        // never adds a node or runs a step, so the other two can't happen.
        ReplayError::Diverged { .. } | ReplayError::Undescribed | ReplayError::Run(_) => {
            UndoError::Diverged { edit: edit.clone() }
        }
    }
}
