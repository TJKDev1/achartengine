//! Undo and redo of the host's edits (#119), and keeping them across a replay or a reload
//! (#155, ADR 0045).
//!
//! Each edit the graph records comes with its inverse: the edits that take it back. An undo
//! makes the inverse edits like any other, which records their own inverses, and those become
//! the redo step. A new edit clears what could be redone.
//!
//! The history holds every edit except [`wake`](Graph::wake) and
//! [`load_older`](Graph::load_older), which have nothing to take back, and the empty ids a
//! [load](Graph::load) reserves. Each of them can be taken back, since every
//! node has a description to build it again from. The history keeps the latest 1000 steps
//! unless the host sets another [limit](Graph::set_undo_limit).
//!
//! The journal marks what the history is built from: where each group starts and ends, the
//! edits each undo and redo made, and where the history was set. A [replay](Graph::replay)
//! records the edits it makes as the live graph did and follows the marks, so it builds the
//! same history. A [save](Graph::save) keeps the history, and a load puts it back. The edits
//! of a [repair](Graph::begin_repair) after a load leave no step.
//!
//! An undo or a redo is made whole or not at all. It builds every node it needs before it makes
//! any edit, so a factory that fails, or builds a node with other ports than before, leaves the
//! graph as it was. Once the nodes are built no edit can fail, because the history matches the
//! graph. A history loaded from a workspace hasn't kept the ports, so there the factory is
//! trusted to build the same node from its description, as a replay does.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::{fmt, mem};

use super::repair::OpenRepair;
use super::saved::{SavedEdit, SavedHistory, SavedNode, SavedStep};
use super::wiring::{Built, Connection, Signature};
use super::{Graph, NodeError, NodeId, Rebuild, ReplayError, UndoError, connect_edit};
use crate::InputPort;
use crate::chart::{ChartId, ChartState, Owner, WindowId};
use crate::description::{NodeDescription, NodeFactory};
use crate::drawing::{Drawing, DrawingId};
use crate::journal::HostEdit;
use crate::layer::SettingsLayer;
use crate::series::{Series, SeriesId};

/// How many steps the history keeps unless the host sets another limit.
const DEFAULT_UNDO_LIMIT: usize = 1000;

impl Graph {
    /// Starts an unlabeled group: the edits made until the matching
    /// [`end_group`](Self::end_group) are undone and redone as one step, such as every move of a
    /// dragged handle. The graph can [`step`](Self::step) while it is open.
    ///
    /// Groups nest: a group started inside another is part of it, and the step ends with the
    /// outermost group. To attach a short human-readable label to the step (such as
    /// `"RSI period 34"`), use [`begin_group_with_label`](Self::begin_group_with_label).
    pub fn begin_group(&mut self) {
        self.start_group(None);
    }

    /// Starts a group with a short human-readable `label`, such as `"RSI period 34"`, kept with
    /// the step across undo, redo, reload, repair and replay (#511).
    ///
    /// Leading and trailing whitespace is trimmed, and an empty or whitespace-only `label` is
    /// treated as unlabeled (`None`).
    ///
    /// Groups nest as with [`begin_group`](Self::begin_group): every nested group flattens into
    /// one undo step, and the outermost group's label wins — even when the outermost group is
    /// unlabeled and an inner group carries a label. A group closed with no edits leaves no step.
    pub fn begin_group_with_label(&mut self, label: impl Into<String>) {
        self.start_group(normalize_label(&label.into()));
    }

    /// Replays a [`HostEdit::BeginGroup`] with its optional `label`.
    pub(super) fn replay_begin_group(&mut self, label: Option<&str>) {
        self.start_group(label.and_then(normalize_label));
    }

    /// Opens a group with normalized `label` and journals it.
    fn start_group(&mut self, label: Option<String>) {
        self.open_group(label.clone());
        self.edits.push(HostEdit::BeginGroup { label });
    }

    /// Opens a group with normalized `label` without journaling it.
    fn open_group(&mut self, label: Option<String>) {
        self.history.group_depth = self.history.group_depth.saturating_add(1);
        let start = GroupStart {
            inverses: self.history.group.len(),
            recorded: self.history.recorded,
            label,
            redo: Vec::new(),
        };
        self.history.group_starts.push(start);
        // So an edit in the group can't be folded into one made before it, which an abandon
        // would then leave made.
        self.history.group.replaced = None;
        self.history.close_repair_window();
        if let Some(repair) = &mut self.history.repair {
            repair.begin_group();
        }
    }

    /// Reopens the latest undo step as a group, if that step added or removed `node`, and
    /// returns whether it did. End it with [`end_group`](Self::end_group), as a
    /// group [`begin_group`](Self::begin_group) starts.
    ///
    /// A host that learns only afterwards that a panel opened or closed adds its own edits this
    /// way, such as the panel's sources, so one undo takes back all of them (ADR 0098).
    /// [`abandon_group`](Self::abandon_group) takes back only the new edits.
    ///
    /// Changes nothing and returns `false` if a group or a repair is open, if the latest step to
    /// undo is another one, or if there is a step to redo.
    pub fn reopen_step(&mut self, node: NodeId) -> bool {
        let history = &mut self.history;
        if history.repair.is_some() || history.group_depth > 0 || !history.redo.is_empty() {
            return false;
        }
        let Some(step) = history.undo.pop_if(|step| step.adds_or_removes(node)) else {
            return false;
        };
        history.close_repair_window();
        history.group = Inverse::of(step.edits);
        history.group_depth = 1;
        history.group_starts.push(GroupStart {
            inverses: history.group.len(),
            recorded: history.recorded,
            label: step.label,
            redo: Vec::new(),
        });
        self.edits.push(HostEdit::ReopenStep { node });
        true
    }

    /// Replays a [`HostEdit::ReopenStep`]. A history with a limit of 0 has no step to reopen, so
    /// there it opens a group for the recorded [`end_group`](Self::end_group) to end.
    pub(super) fn replay_reopen_step(&mut self, node: NodeId) -> bool {
        if self.history.limit > 0 {
            return self.reopen_step(node);
        }
        self.open_group(None);
        self.edits.push(HostEdit::ReopenStep { node });
        true
    }

    /// Ends the group the latest [`begin_group`](Self::begin_group) or
    /// [`begin_group_with_label`](Self::begin_group_with_label) started. A group with no edits
    /// leaves no step.
    pub fn end_group(&mut self) {
        let label = self
            .history
            .group_starts
            .pop()
            .and_then(|start| self.history.hand_on_redo(start));
        if let Some(repair) = &mut self.history.repair {
            repair.end_group();
        }
        self.finish_group(label);
        self.edits.push(HostEdit::EndGroup);
    }

    /// Ends the group the latest [`begin_group`](Self::begin_group) started, as
    /// [`end_group`](Self::end_group) does, after taking back the edits made in it: for a group
    /// a host abandons partway, such as when the graph refused one of its edits or a plan
    /// failed (ADR 0075). Edits made before the group, in the groups around it or in earlier
    /// steps, stay. The steps to redo that an edit in the group cleared come back, so a redo
    /// after the abandon makes the steps there were to redo when the group started (#636), or
    /// after the latest undo or redo in the group.
    ///
    /// Returns [`Walked::Nothing`] if no group is open or the group had no edits, and otherwise
    /// [`Walked::Step`] with the take-back bytes of the group's [app edits](Self::app_edit),
    /// latest first, for the app to apply after the graph has taken back its host edits, as
    /// [`undo`](Self::undo) does.
    ///
    /// The journal records the edits that took the group back as one
    /// [`HostEdit::AbandonGroup`], which a replay makes the same way, so the replayed graph
    /// has the same history. Nodes the abandon puts back start over, as after an undo.
    ///
    /// # Errors
    ///
    /// [`AbandonError::Undo`] if `factory` fails to build a node the abandon puts back, or
    /// builds one with other ports, which leaves the group's edits made, and
    /// [`AbandonError::Untracked`] if the undo limit is 0, so the history kept no edit to take
    /// back. The group ends either way.
    pub fn abandon_group(&mut self, factory: &mut dyn NodeFactory) -> Result<Walked, AbandonError> {
        let abandoned = self.take_back_group(factory);
        if let Some(repair) = &mut self.history.repair {
            if abandoned.is_ok() {
                repair.abandon_group();
            } else {
                repair.end_group();
            }
        }
        abandoned
    }

    /// Ends the innermost group for [`abandon_group`](Self::abandon_group), taking back its
    /// edits.
    fn take_back_group(&mut self, factory: &mut dyn NodeFactory) -> Result<Walked, AbandonError> {
        let Some(start) = self.history.group_starts.pop() else {
            self.finish_group(None);
            self.edits.push(HostEdit::EndGroup);
            return Ok(Walked::Nothing);
        };
        let at = start.inverses.min(self.history.group.len());
        let untracked = self.history.limit == 0 && self.history.recorded != start.recorded;
        let built = if untracked {
            Err(AbandonError::Untracked)
        } else {
            build_nodes(self.history.group.after(at), factory).map_err(AbandonError::Undo)
        };
        let built = match built {
            Ok(built) => built,
            Err(error) => {
                let label = self.history.hand_on_redo(start);
                self.finish_group(label);
                self.edits.push(HostEdit::EndGroup);
                return Err(error);
            }
        };
        let taken = self.history.group.split_off(at);
        let edits: Vec<HostEdit> = taken.iter().map(InverseEdit::to_edit).collect();
        let mut built = built.into_iter();
        let mut next_built = |_: NodeId, _: &NodeDescription| {
            built.next().ok_or_else(|| NodeError {
                message: String::from("the abandon built fewer nodes than it puts in place"),
            })
        };
        let made = self.make_abandon(&edits, start.label.clone(), &mut next_built);
        made.map(|()| {
            self.history.put_back_redo(start.redo);
            if taken.is_empty() {
                Walked::Nothing
            } else {
                Walked::Step {
                    app_edits: app_edits(&taken),
                    label: start.label,
                }
            }
        })
        .map_err(|(failed, edit, _)| {
            AbandonError::Undo(UndoError::Diverged {
                edit: edit.clone(),
                app_edits: app_edits(taken.iter().take(failed)),
            })
        })
    }

    /// Makes `edits`, which take back the innermost group's edits, without recording them in
    /// the history, ends the group, and journals them as one [`HostEdit::AbandonGroup`]. The
    /// edits left are those of a [reopened step](Self::reopen_step), which keeps `label`.
    ///
    /// If an edit fails, the edits before it stay made, the history is cleared, since it no
    /// longer matches the graph, and the group ends.
    fn make_abandon<'a>(
        &mut self,
        edits: &'a [HostEdit],
        label: Option<String>,
        build: &mut dyn FnMut(NodeId, &NodeDescription) -> Result<Built, NodeError>,
    ) -> Result<(), (usize, &'a HostEdit, ReplayError)> {
        let start = self.edits.len();
        self.history.applying = Some(Inverse::default());
        let made = edits
            .iter()
            .enumerate()
            .try_for_each(|(at, edit)| self.apply(edit, build).map_err(|error| (at, edit, error)));
        self.history.applying = None;
        if made.is_err() {
            self.set_history(SavedHistory::default());
        }
        self.finish_group(label);
        let made_edits: Vec<HostEdit> = self.edits.drain(start.min(self.edits.len())..).collect();
        self.edits
            .push(HostEdit::AbandonGroup { edits: made_edits });
        made
    }

    /// Replays an abandon the journal recorded as `edits`. If the innermost group's edits
    /// aren't the ones `edits` take back, the history isn't the recorded graph's, so it is
    /// cleared before the edits are made.
    pub(super) fn replay_abandon(
        &mut self,
        edits: &[HostEdit],
        build: &mut dyn FnMut(NodeId, &NodeDescription) -> Result<Built, NodeError>,
    ) -> Result<(), ReplayError> {
        if let Some(edit) = edits.iter().find(|edit| !edit.is_undoable()) {
            return Err(ReplayError::Diverged { edit: edit.clone() });
        }
        let start = self.history.group_starts.pop();
        let at = start
            .as_ref()
            .map_or(0, |start| start.inverses.min(self.history.group.len()));
        let matches = self
            .history
            .group
            .after(at)
            .into_iter()
            .map(InverseEdit::to_edit)
            .eq(edits.iter().cloned());
        let (label, redo) = if matches {
            self.history.group.split_off(at);
            start.map(|start| (start.label, start.redo))
        } else {
            self.history.clear();
            None
        }
        .unwrap_or_default();
        self.make_abandon(edits, label, build)
            .map_err(|(_, _, error)| error)?;
        self.history.put_back_redo(redo);
        Ok(())
    }

    /// Ends the innermost group, without journaling it: the step ends with the outermost,
    /// carrying `label` if the outermost group was opened with one.
    fn finish_group(&mut self, label: Option<String>) {
        self.history.group_depth = self.history.group_depth.saturating_sub(1);
        if self.history.group_depth == 0 {
            // Closing a group with edits can push the oldest step past the limit.
            if !self.history.group.is_empty() {
                self.revised();
            }
            self.history.close_group(label);
        }
    }

    /// Records an app edit in the history (ADR 0065). The app makes the edit itself, then
    /// records it here in the group of the host edits it goes with, such as a new pane in the
    /// group that adds an indicator, so one undo takes back both. A drag is one app edit, on
    /// release.
    ///
    /// [`undo`](Self::undo) and [`abandon_group`](Self::abandon_group) hand the edit's
    /// `take_back` to the app, and [`redo`](Self::redo) hands its `apply`, in a [`Walked`]. The
    /// graph makes all of the step's host edits first, and the app applies the bytes after them.
    /// The app can't refuse an edit, so it should put a version in its bytes and skip those it
    /// can't read. View state such as a chart's viewport stays out of them (ADR 0066), and they
    /// should be small: a diff rather than the whole layout.
    ///
    /// The journal records the app edit only as a mark for the history, and a replay applies
    /// none, since they change no output.
    pub fn app_edit(&mut self, edit: AppEdit) {
        self.put_app_edit(edit);
    }

    /// Records an app edit, for [`app_edit`](Self::app_edit) and for an undo or a replay.
    pub(super) fn put_app_edit(&mut self, edit: AppEdit) {
        let inverse = InverseEdit::App(AppEdit {
            apply: edit.take_back.clone(),
            take_back: edit.apply.clone(),
        });
        self.record(HostEdit::App(edit), vec![inverse]);
    }

    /// Takes back the latest step. Returns [`Walked::Nothing`] if there is nothing to undo,
    /// and otherwise the app edits the app has to apply. Nodes it puts back or rewires start
    /// over, as after [`replace`](Self::replace).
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
    pub fn undo(&mut self, factory: &mut dyn NodeFactory) -> Result<Walked, UndoError> {
        self.take_step(Direction::Undo, factory)
    }

    /// Makes the latest undone step again. Returns [`Walked::Nothing`] if there is nothing to
    /// redo, and otherwise the app edits the app has to apply.
    ///
    /// In an open group it works as an undo does: the group stays open, and the edits after
    /// the redo are a step of their own when the outermost group ends.
    ///
    /// # Errors
    ///
    /// As for [`undo`](Self::undo).
    pub fn redo(&mut self, factory: &mut dyn NodeFactory) -> Result<Walked, UndoError> {
        self.take_step(Direction::Redo, factory)
    }

    /// Whether [`undo`](Self::undo) has a step to take back, counting an open group.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.history.repair.is_none()
            && (!self.history.group.is_empty() || !self.history.undo.is_empty())
    }

    /// Whether [`redo`](Self::redo) has a step to make again.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        self.history.repair.is_none() && !self.history.redo.is_empty()
    }

    /// The label of the step [`undo`](Self::undo) will take back next, or `None` if there is
    /// nothing to undo, a [repair](Self::begin_repair) is open, or that step has no label
    /// (#511).
    ///
    /// An open group with edits is the next step to undo, so this returns the outermost open
    /// group's label then; an open group with no edits leaves the step below it visible.
    #[must_use]
    pub fn undo_label(&self) -> Option<&str> {
        if self.history.repair.is_some() {
            return None;
        }
        self.history.next_label(Direction::Undo)
    }

    /// The label of the step [`redo`](Self::redo) will make again next, or `None` if there is
    /// nothing to redo, a [repair](Self::begin_repair) is open, or that step has no label
    /// (#511).
    #[must_use]
    pub fn redo_label(&self) -> Option<&str> {
        if self.history.repair.is_some() {
            return None;
        }
        self.history.next_label(Direction::Redo)
    }

    /// Keeps at most `limit` steps to undo and `limit` to redo, dropping the ones furthest
    /// from the present. The default is 1000. With 0 nothing is recorded, and nothing can be
    /// undone.
    ///
    /// The journal doesn't record the limit. A replay builds the history with its own graph's
    /// limit, so a host sets the same limit before it replays to get the same history.
    pub fn set_undo_limit(&mut self, limit: usize) {
        let steps = |history: &History| {
            (
                history.undo.len(),
                history.redo.len(),
                history.group.is_empty(),
            )
        };
        let before = steps(&self.history);
        self.history.limit = limit;
        self.history.trim();
        if steps(&self.history) != before {
            self.revised();
        }
    }

    /// Undoes or redoes the latest step, as `direction` says.
    ///
    /// It builds the step's nodes before it touches the history, so an undo that fails leaves
    /// an open group's edits in the group, as a replay, which never sees the failed undo,
    /// has them.
    fn take_step(
        &mut self,
        direction: Direction,
        factory: &mut dyn NodeFactory,
    ) -> Result<Walked, UndoError> {
        if self.history.repair.is_some() {
            return Ok(Walked::Nothing);
        }
        let Some(step) = self.history.next_step(direction) else {
            return Ok(Walked::Nothing);
        };
        let built = build_nodes(step, factory)?;
        self.history.close_group_for(direction);
        let Some(step) = self.history.pop(direction) else {
            return Ok(Walked::Nothing);
        };
        let inverse = self.apply_step(&step.edits, built, direction)?;
        self.history.push_inverse(
            direction,
            HistoryStep {
                edits: inverse,
                label: step.label.clone(),
            },
        );
        Ok(Walked::Step {
            app_edits: app_edits(&step.edits),
            label: step.label,
        })
    }

    /// Makes `step`'s edits for an undo or a redo, putting `built` in place in order, and
    /// returns what takes them back.
    ///
    /// [`build_nodes`] built them from the same step, before any edit, so a factory that fails
    /// or builds a node with other ports leaves the graph, the journal and the history as they
    /// were.
    fn apply_step(
        &mut self,
        step: &[InverseEdit],
        built: Vec<Built>,
        direction: Direction,
    ) -> Result<Vec<InverseEdit>, UndoError> {
        let mut built = built.into_iter();
        let mut next_built = |_: NodeId, _: &NodeDescription| {
            built.next().ok_or_else(|| NodeError {
                message: String::from("the step built fewer nodes than it puts in place"),
            })
        };
        let edits: Vec<HostEdit> = step.iter().map(InverseEdit::to_edit).collect();
        // Fails only for a history loaded from a workspace, which doesn't keep ports: there a
        // factory that builds a different node diverges here. For a live history `build_nodes`
        // checked the ports.
        self.make_step(&edits, &mut next_built, direction)
            .map_err(|(failed, edit, _)| UndoError::Diverged {
                edit: edit.clone(),
                app_edits: app_edits(step.iter().take(failed)),
            })
    }

    /// Makes `edits` for an undo or a redo, building the nodes they put in place with `build`,
    /// journals them as one [`HostEdit::Undo`] or [`HostEdit::Redo`], and returns what takes
    /// them back.
    ///
    /// If an edit fails, the edits before it stay made and the history is cleared, since it no
    /// longer matches the graph. The error gives the edit and its place in `edits`.
    fn make_step<'a>(
        &mut self,
        edits: &'a [HostEdit],
        build: &mut dyn FnMut(NodeId, &NodeDescription) -> Result<Built, NodeError>,
        direction: Direction,
    ) -> Result<Vec<InverseEdit>, (usize, &'a HostEdit, ReplayError)> {
        let start = self.edits.len();
        self.history.applying = Some(Inverse::default());
        let made = edits
            .iter()
            .enumerate()
            .try_for_each(|(at, edit)| self.apply(edit, build).map_err(|error| (at, edit, error)));
        let applying = self.history.applying.take().unwrap_or_default();
        if let Err(failed) = made {
            self.set_history(SavedHistory::default());
            return Err(failed);
        }
        let made: Vec<HostEdit> = self.edits.drain(start.min(self.edits.len())..).collect();
        self.edits.push(direction.journaled(made));
        Ok(applying.finish())
    }

    /// Replays an undo or a redo the journal recorded as `edits`.
    ///
    /// If the step on top of this history isn't the one `edits` took back, the history isn't
    /// the recorded graph's, so it is cleared before the edits are made. If there is no step on
    /// top, nothing is cleared: the replay may have started after that step was made, or its
    /// limit may be lower. Either way the edits are made and the step that takes them back goes
    /// on the other stack. An edit an undo can't make, such as an add or another undo, is
    /// refused as diverged.
    pub(super) fn replay_step(
        &mut self,
        edits: &[HostEdit],
        build: &mut dyn FnMut(NodeId, &NodeDescription) -> Result<Built, NodeError>,
        direction: Direction,
    ) -> Result<(), ReplayError> {
        if let Some(edit) = edits.iter().find(|edit| !edit.is_undoable()) {
            return Err(ReplayError::Diverged { edit: edit.clone() });
        }
        self.history.close_group_for(direction);
        let label = match self.history.pop(direction) {
            Some(step)
                if step
                    .edits
                    .iter()
                    .map(InverseEdit::to_edit)
                    .eq(edits.iter().cloned()) =>
            {
                step.label
            }
            Some(_) => {
                self.history.clear();
                None
            }
            None => None,
        };
        let inverse = self
            .make_step(edits, build, direction)
            .map_err(|(_, _, error)| error)?;
        self.history.push_inverse(
            direction,
            HistoryStep {
                edits: inverse,
                label,
            },
        );
        Ok(())
    }

    /// Sets the history to `history`, and journals it. The drawing, chart and series ids it
    /// names are no longer handed out, as if their drawings, charts and series had been added.
    /// In a repair, `history` is also the one the repair puts back when it ends.
    pub(super) fn set_history(&mut self, history: SavedHistory) {
        if let Some(repair) = &mut self.history.repair {
            repair.set_saved(history.clone());
        }
        if let Some(top) = history.drawing_ids().max() {
            self.next_drawing = self.next_drawing.max(top.0.saturating_add(1));
        }
        if let Some(top) = history.chart_ids().max() {
            self.reserve_chart(top);
        }
        if let Some(top) = history.series_ids().max() {
            self.reserve_series(top);
        }
        self.history.set(&history);
        self.revised();
        self.edits.push(HostEdit::SetHistory { history });
    }

    /// A migration keeps suffixes of the two live stacks. Rebuilding them from the journal
    /// would lose the port signatures that guard a later undo or redo.
    pub(super) fn commit_migration_history(&mut self, history: SavedHistory, edits: &History) {
        let live = &mut self.history;
        live.undo
            .drain(..live.undo.len().saturating_sub(history.undo.len()));
        live.redo
            .drain(..live.redo.len().saturating_sub(history.redo.len()));
        live.recorded = live.recorded.wrapping_add(edits.recorded);
        live.repairable = false;
        self.revised();
        self.edits.push(HostEdit::SetHistory { history });
    }

    /// The history as a workspace stores it. An open group's edits so far are the latest step
    /// to undo. In a repair, it is the history [`end_repair`](Graph::end_repair) would leave.
    pub(super) fn saved_history(&self) -> SavedHistory {
        match &self.history.repair {
            Some(repair) => repair.floored_history(&mut |_| false),
            None => self.history.save(),
        }
    }
}

/// The bytes of the app edits in `step`, in order: the `apply` of each, which for a step to
/// undo is what takes the edit back.
pub(super) fn app_edits<'a>(step: impl IntoIterator<Item = &'a InverseEdit>) -> Vec<Vec<u8>> {
    step.into_iter()
        .filter_map(|edit| {
            if let InverseEdit::App(edit) = edit {
                Some(edit.apply.clone())
            } else {
                None
            }
        })
        .collect()
}

/// An edit the app makes to its own arrangement, such as its panes, in bytes the graph doesn't
/// read: `apply` makes it and `take_back` takes it back. The app records it in the undo history
/// with [`Graph::app_edit`], which says what the bytes should hold (ADR 0065).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppEdit {
    /// What makes the edit.
    pub apply: Vec<u8>,
    /// What takes it back.
    pub take_back: Vec<u8>,
}

/// What an [undo](Graph::undo), a [redo](Graph::redo) or an
/// [abandoned group](Graph::abandon_group) walked.
///
/// The graph has made all of the step's host edits when it returns this, and the app applies
/// the app edits after them, in order. It can't refuse one, so it skips bytes it can't read,
/// such as those of a version it doesn't know ([`Graph::app_edit`] says more). Dropping a
/// `Walked` loses the app edits, so it is `#[must_use]`:
///
/// ```
/// #![deny(unused_must_use)]
/// # use achart_core::{Graph, NodeFactory, UndoError, Walked};
/// # fn apply(_: &[u8]) {}
/// fn undo(graph: &mut Graph, factory: &mut dyn NodeFactory) -> Result<(), UndoError> {
///     if let Walked::Step { app_edits, .. } = graph.undo(factory)? {
///         for bytes in &app_edits {
///             apply(bytes);
///         }
///     }
///     Ok(())
/// }
/// ```
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// # use achart_core::{Graph, NodeFactory, UndoError};
/// fn undo(graph: &mut Graph, factory: &mut dyn NodeFactory) -> Result<(), UndoError> {
///     graph.undo(factory)?;
///     Ok(())
/// }
/// ```
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// # use achart_core::{AbandonError, Graph, NodeFactory};
/// fn abandon(graph: &mut Graph, factory: &mut dyn NodeFactory) -> Result<(), AbandonError> {
///     graph.abandon_group(factory)?;
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[must_use = "the app has to apply the step's app edits"]
pub enum Walked {
    /// There was no step to walk, or an abandoned group had no edits.
    Nothing,
    /// The graph walked a step, or took back an abandoned group's edits.
    Step {
        /// The bytes of each app edit of the step, in the order to apply them: each one's
        /// `take_back` for an undo or an abandoned group, latest first, and each one's `apply`
        /// for a redo, in the order they were made.
        app_edits: Vec<Vec<u8>>,
        /// The label the host gave the group this step came from, if any (#511).
        label: Option<String>,
    },
}

impl Walked {
    /// Whether the graph walked a step.
    #[must_use]
    pub fn is_step(&self) -> bool {
        matches!(self, Self::Step { .. })
    }

    /// The walked step's label, or `None` if nothing was walked or the step has no label.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Nothing => None,
            Self::Step { label, .. } => label.as_deref(),
        }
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
    pub(super) fn journaled(self, edits: Vec<HostEdit>) -> HostEdit {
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
    /// [`HostEdit::Restart`] of `node` and every node downstream of it. `rebuilds` lists those
    /// nodes by id, each with what it is built from.
    Restart {
        node: NodeId,
        rebuilds: Vec<Rebuild>,
    },
    /// [`HostEdit::Connect`] or [`HostEdit::ConnectFeedback`], by the wire's edge.
    Connect(Connection),
    /// [`HostEdit::Disconnect`].
    Disconnect { input: InputPort },
    /// [`HostEdit::AddDrawing`], putting a removed drawing back.
    AddDrawing { id: DrawingId, drawing: Drawing },
    /// [`HostEdit::SetDrawing`].
    SetDrawing { id: DrawingId, state: Vec<u8> },
    /// [`HostEdit::RemoveDrawing`].
    RemoveDrawing { id: DrawingId },
    /// [`HostEdit::AddWindow`], putting a removed window back.
    AddWindow { id: WindowId },
    /// [`HostEdit::RemoveWindow`].
    RemoveWindow { id: WindowId },
    /// [`HostEdit::AddChart`], putting a removed chart back.
    AddChart { id: ChartId, chart: ChartState },
    /// [`HostEdit::SetChart`].
    SetChart { id: ChartId, chart: ChartState },
    /// [`HostEdit::RemoveChart`].
    RemoveChart { id: ChartId },
    /// [`HostEdit::SetOwner`].
    SetOwner { node: NodeId, owner: Option<Owner> },
    /// [`HostEdit::App`]. Its `apply` is what the step hands the app.
    App(AppEdit),
    /// [`HostEdit::SetLayer`], putting a layer back or setting its old values.
    SetLayer { key: Vec<u8>, layer: SettingsLayer },
    /// [`HostEdit::RemoveLayer`].
    RemoveLayer { key: Vec<u8> },
    /// [`HostEdit::AddSeries`], putting a removed series back in its place.
    AddSeries {
        id: SeriesId,
        at: usize,
        series: Series,
    },
    /// [`HostEdit::SetSeries`].
    SetSeries { id: SeriesId, series: Series },
    /// [`HostEdit::RemoveSeries`].
    RemoveSeries { id: SeriesId },
    /// [`HostEdit::MoveSeries`].
    MoveSeries { id: SeriesId, to: usize },
}

impl InverseEdit {
    /// The id and description of each node this edit puts in place, in order, and the ports it
    /// has to declare.
    pub(super) fn rebuilds(&self) -> Vec<(NodeId, &NodeDescription, Option<&Signature>)> {
        match self {
            Self::Restore {
                node,
                description,
                signature,
            }
            | Self::Replace {
                node,
                description,
                signature,
            } => vec![(*node, description, signature.as_ref())],
            Self::Restart { rebuilds, .. } => rebuilds
                .iter()
                .map(|rebuild| {
                    (
                        rebuild.node,
                        &rebuild.description,
                        rebuild.signature.as_ref(),
                    )
                })
                .collect(),
            Self::Remove { .. }
            | Self::Connect(_)
            | Self::Disconnect { .. }
            | Self::AddDrawing { .. }
            | Self::SetDrawing { .. }
            | Self::RemoveDrawing { .. }
            | Self::AddWindow { .. }
            | Self::RemoveWindow { .. }
            | Self::AddChart { .. }
            | Self::SetChart { .. }
            | Self::RemoveChart { .. }
            | Self::SetOwner { .. }
            | Self::SetLayer { .. }
            | Self::RemoveLayer { .. }
            | Self::App(_)
            | Self::AddSeries { .. }
            | Self::SetSeries { .. }
            | Self::RemoveSeries { .. }
            | Self::MoveSeries { .. } => Vec::new(),
        }
    }

    /// The edit as the journal records it.
    pub(super) fn to_edit(&self) -> HostEdit {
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
            Self::Connect(wire) => connect_edit(*wire),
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
            Self::AddWindow { id } => HostEdit::AddWindow { id: *id },
            Self::RemoveWindow { id } => HostEdit::RemoveWindow { id: *id },
            Self::AddChart { id, chart } => HostEdit::AddChart {
                id: *id,
                chart: chart.clone(),
            },
            Self::SetChart { id, chart } => HostEdit::SetChart {
                id: *id,
                chart: chart.clone(),
            },
            Self::RemoveChart { id } => HostEdit::RemoveChart { id: *id },
            Self::SetOwner { node, owner } => HostEdit::SetOwner {
                node: *node,
                owner: *owner,
            },
            Self::SetLayer { key, layer } => HostEdit::SetLayer {
                key: key.clone(),
                layer: layer.clone(),
            },
            Self::RemoveLayer { key } => HostEdit::RemoveLayer { key: key.clone() },
            Self::App(edit) => HostEdit::App(edit.clone()),
            Self::AddSeries { id, at, series } => HostEdit::AddSeries {
                id: *id,
                at: *at,
                series: Box::new(series.clone()),
            },
            Self::SetSeries { id, series } => HostEdit::SetSeries {
                id: *id,
                series: Box::new(series.clone()),
            },
            Self::RemoveSeries { id } => HostEdit::RemoveSeries { id: *id },
            Self::MoveSeries { id, to } => HostEdit::MoveSeries { id: *id, to: *to },
        }
    }

    /// The edit as a workspace stores it, without the ports.
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of edit")]
    pub(super) fn to_saved(&self) -> SavedEdit {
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
            Self::Connect(wire) => SavedEdit::Connect(*wire),
            Self::Disconnect { input } => SavedEdit::Disconnect { input: *input },
            Self::AddDrawing { id, drawing } => SavedEdit::AddDrawing {
                id: *id,
                drawing: drawing.clone(),
            },
            Self::SetDrawing { id, state } => SavedEdit::SetDrawing {
                id: *id,
                state: state.clone(),
            },
            Self::RemoveDrawing { id } => SavedEdit::RemoveDrawing { id: *id },
            Self::AddWindow { id } => SavedEdit::AddWindow { id: *id },
            Self::RemoveWindow { id } => SavedEdit::RemoveWindow { id: *id },
            Self::AddChart { id, chart } => SavedEdit::AddChart {
                id: *id,
                chart: chart.clone(),
            },
            Self::SetChart { id, chart } => SavedEdit::SetChart {
                id: *id,
                chart: chart.clone(),
            },
            Self::RemoveChart { id } => SavedEdit::RemoveChart { id: *id },
            Self::SetOwner { node, owner } => SavedEdit::SetOwner {
                node: *node,
                owner: *owner,
            },
            Self::SetLayer { key, layer } => SavedEdit::SetLayer {
                key: key.clone(),
                layer: layer.clone(),
            },
            Self::RemoveLayer { key } => SavedEdit::RemoveLayer { key: key.clone() },
            Self::App(edit) => SavedEdit::App(edit.clone()),
            Self::AddSeries { id, at, series } => SavedEdit::AddSeries {
                id: *id,
                at: *at,
                series: series.clone(),
            },
            Self::SetSeries { id, series } => SavedEdit::SetSeries {
                id: *id,
                series: series.clone(),
            },
            Self::RemoveSeries { id } => SavedEdit::RemoveSeries { id: *id },
            Self::MoveSeries { id, to } => SavedEdit::MoveSeries { id: *id, to: *to },
        }
    }

    /// The edit a workspace stored, with no ports to check.
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of edit")]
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
            SavedEdit::Connect(connection) => Self::Connect(*connection),
            SavedEdit::Disconnect { input } => Self::Disconnect { input: *input },
            SavedEdit::AddDrawing { id, drawing } => Self::AddDrawing {
                id: *id,
                drawing: drawing.clone(),
            },
            SavedEdit::SetDrawing { id, state } => Self::SetDrawing {
                id: *id,
                state: state.clone(),
            },
            SavedEdit::RemoveDrawing { id } => Self::RemoveDrawing { id: *id },
            SavedEdit::AddWindow { id } => Self::AddWindow { id: *id },
            SavedEdit::RemoveWindow { id } => Self::RemoveWindow { id: *id },
            SavedEdit::AddChart { id, chart } => Self::AddChart {
                id: *id,
                chart: chart.clone(),
            },
            SavedEdit::SetChart { id, chart } => Self::SetChart {
                id: *id,
                chart: chart.clone(),
            },
            SavedEdit::RemoveChart { id } => Self::RemoveChart { id: *id },
            SavedEdit::SetOwner { node, owner } => Self::SetOwner {
                node: *node,
                owner: *owner,
            },
            SavedEdit::SetLayer { key, layer } => Self::SetLayer {
                key: key.clone(),
                layer: layer.clone(),
            },
            SavedEdit::RemoveLayer { key } => Self::RemoveLayer { key: key.clone() },
            SavedEdit::App(edit) => Self::App(edit.clone()),
            SavedEdit::AddSeries { id, at, series } => Self::AddSeries {
                id: *id,
                at: *at,
                series: series.clone(),
            },
            SavedEdit::SetSeries { id, series } => Self::SetSeries {
                id: *id,
                series: series.clone(),
            },
            SavedEdit::RemoveSeries { id } => Self::RemoveSeries { id: *id },
            SavedEdit::MoveSeries { id, to } => Self::MoveSeries { id: *id, to: *to },
        }
    }
}

/// Trims `label`, turning empty or whitespace-only text into `None`.
fn normalize_label(label: &str) -> Option<String> {
    let trimmed = label.trim();
    (!trimmed.is_empty()).then(|| String::from(trimmed))
}

/// One step on the undo or redo stack: the edits that walk it and its optional group label.
#[derive(Debug)]
pub(super) struct HistoryStep {
    pub(super) edits: Vec<InverseEdit>,
    pub(super) label: Option<String>,
}

impl HistoryStep {
    /// Whether the step added `node` to the graph or removed it.
    fn adds_or_removes(&self, node: NodeId) -> bool {
        self.edits.iter().any(|edit| {
            matches!(
                edit,
                InverseEdit::Remove { node: named } | InverseEdit::Restore { node: named, .. }
                    if *named == node
            )
        })
    }
}

/// Where the open group's edits stood when a group started, and the label it was opened with.
#[derive(Debug)]
struct GroupStart {
    /// How many edits `History::group` held.
    inverses: usize,
    /// `History::recorded` then.
    recorded: u64,
    /// The normalized label this group was opened with, if any.
    label: Option<String>,
    /// The steps to redo that the group's first edit cleared, which an abandon puts back.
    /// Empty if there were none, or once an undo or a set history in the group moves the
    /// point an abandon goes back to past them.
    redo: Vec<HistoryStep>,
}

/// Why [`Graph::abandon_group`] couldn't take the group's edits back. The group ended, and its
/// edits stay made, apart from those an [`UndoError::Diverged`] says were taken back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbandonError {
    /// Taking an edit back failed, as an undo would.
    Undo(UndoError),
    /// The undo limit is 0, so the history kept none of the group's edits to take back.
    Untracked,
}

impl fmt::Display for AbandonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undo(error) => write!(f, "couldn't take the group back: {error}"),
            Self::Untracked => {
                f.write_str("the undo limit is 0, so the group's edits can't be taken back")
            }
        }
    }
}

impl core::error::Error for AbandonError {}

/// What undoes and redoes the host's edits.
#[derive(Debug)]
pub(super) struct History {
    /// What takes back each step, the latest last. At most `limit` long.
    undo: Vec<HistoryStep>,
    /// What makes each undone step again, the latest undone last. At most `limit` long.
    redo: Vec<HistoryStep>,
    /// What takes back the open group's edits so far. Empty when no group is open.
    group: Inverse,
    /// How many groups are open, counting the ones inside others.
    group_depth: usize,
    /// Where `group` stood when each open group started, the innermost last, so an abandon
    /// takes back only the innermost group's edits.
    group_starts: Vec<GroupStart>,
    /// How many edits the host has made outside undos, redos and abandons, counting those
    /// a limit of 0 kept out of the history.
    recorded: u64,
    /// What takes back the undo or redo being applied.
    pub(super) applying: Option<Inverse>,
    /// How many steps `undo` and `redo` each keep.
    limit: usize,
    /// The open repair, if there is one (ADR 0045), boxed behind a trait object so builds that
    /// never start a repair don't link repair or saved-edit machinery into [`Graph::record`].
    pub(super) repair: Option<Box<dyn OpenRepair>>,
    /// Whether a repair can start: no edit, undo, redo or group has been made outside one
    /// since the graph was made or loaded.
    pub(super) repairable: bool,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            group: Inverse::default(),
            group_depth: 0,
            group_starts: Vec::new(),
            recorded: 0,
            applying: None,
            limit: DEFAULT_UNDO_LIMIT,
            repair: None,
            repairable: true,
        }
    }
}

impl History {
    /// Notes `edit`, which was just made, with `inverse`, the edits that take it back: in the
    /// open repair, or else as an edit that stops a repair from starting.
    pub(super) fn note(&mut self, edit: &HostEdit, inverse: &[InverseEdit]) {
        match &mut self.repair {
            Some(repair) => repair.record_edit(edit, inverse),
            None => self.repairable = false,
        }
    }

    /// Stops a repair from starting, after a group made outside one (#465).
    fn close_repair_window(&mut self) {
        if self.repair.is_none() {
            self.repairable = false;
        }
    }

    /// How many groups are open.
    pub(super) fn group_depth(&self) -> usize {
        self.group_depth
    }

    /// Adds `inverse`, the edits that undo the edit just made.
    pub(super) fn record(&mut self, inverse: Vec<InverseEdit>) {
        if self.applying.is_none() {
            self.recorded = self.recorded.wrapping_add(1);
        }
        if self.limit == 0 {
            return;
        }
        if let Some(applying) = &mut self.applying {
            applying.add(inverse);
            return;
        }
        self.clear_redo();
        if self.group_depth > 0 {
            self.group.add(inverse);
        } else {
            self.push_undo(HistoryStep {
                edits: inverse,
                label: None,
            });
        }
    }

    /// Replaces the steps with `saved`'s, keeping the limit, and drops the open group's edits
    /// so far. An edit that makes a view wire is left out: no step has one.
    fn set(&mut self, saved: &SavedHistory) {
        let step = |step: &SavedStep| HistoryStep {
            edits: step
                .edits
                .iter()
                .filter(|edit| !matches!(edit, SavedEdit::Connect(wire) if !wire.edge.is_users()))
                .map(InverseEdit::from_saved)
                .collect(),
            label: step.label.as_deref().and_then(normalize_label),
        };
        self.undo = saved.undo.iter().map(step).collect();
        self.redo = saved.redo.iter().map(step).collect();
        let _dropped = self.clear_group();
        self.trim();
    }

    /// The steps as a workspace stores them, with the open group's edits so far as the latest
    /// step to undo.
    pub(super) fn save(&self) -> SavedHistory {
        let save_step = |step: &HistoryStep| SavedStep {
            edits: step.edits.iter().map(InverseEdit::to_saved).collect(),
            label: step.label.clone(),
        };
        let mut undo: Vec<SavedStep> = self.undo.iter().map(save_step).collect();
        if !self.group.is_empty() {
            undo.push(SavedStep {
                edits: self.group.edits().map(InverseEdit::to_saved).collect(),
                label: self.open_group_label().map(String::from),
            });
        }
        SavedHistory {
            undo,
            redo: self.redo.iter().map(save_step).collect(),
        }
    }

    /// The edits of the step an undo or a redo takes next, without taking it: for an undo, an
    /// open group's edits so far, or else the latest step.
    pub(super) fn next_step(&self, direction: Direction) -> Option<Vec<&InverseEdit>> {
        match direction {
            Direction::Undo if !self.group.is_empty() => Some(self.group.edits().collect()),
            Direction::Undo => self.undo.last().map(|step| step.edits.iter().collect()),
            Direction::Redo => self.redo.last().map(|step| step.edits.iter().collect()),
        }
    }

    /// The label of the step an undo or a redo takes next, without taking it: for an undo, the
    /// outermost open group's label when the open group has edits, or else the latest step's.
    fn next_label(&self, direction: Direction) -> Option<&str> {
        match direction {
            Direction::Undo if !self.group.is_empty() => self.open_group_label(),
            Direction::Undo => self.undo.last().and_then(|step| step.label.as_deref()),
            Direction::Redo => self.redo.last().and_then(|step| step.label.as_deref()),
        }
    }

    /// The outermost open group's label, if a group is open and has one.
    fn open_group_label(&self) -> Option<&str> {
        self.group_starts
            .first()
            .and_then(|start| start.label.as_deref())
    }

    /// Before an undo, makes an open group's edits so far a step, which is the one the undo
    /// takes back. A redo closes nothing: an edit clears the redo stack, so while there is a
    /// step to redo an open group has no edits.
    pub(super) fn close_group_for(&mut self, direction: Direction) {
        match direction {
            Direction::Undo => {
                let label = self.open_group_label().map(String::from);
                self.close_group(label);
            }
            Direction::Redo => {}
        }
    }

    /// Takes the latest step off the stack `direction` takes steps from.
    pub(super) fn pop(&mut self, direction: Direction) -> Option<HistoryStep> {
        match direction {
            Direction::Undo => self.undo.pop(),
            Direction::Redo => self.redo.pop(),
        }
    }

    /// Puts `step`, which takes back an undo or a redo, on the other stack.
    pub(super) fn push_inverse(&mut self, direction: Direction, step: HistoryStep) {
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
        let _dropped = self.clear_group();
    }

    /// Empties the open group's edit buffer and resets every open group's offset into it so a
    /// later abandon takes back edits made after this point. The steps to redo the groups kept
    /// are dropped, since an abandon then puts back the ones there are now.
    fn clear_group(&mut self) -> Inverse {
        for start in &mut self.group_starts {
            start.inverses = 0;
            start.redo.clear();
        }
        mem::take(&mut self.group)
    }

    /// Clears the steps to redo for a new edit. In an open group the innermost group keeps
    /// them, unless it already holds the ones an earlier edit cleared, so an abandon can put
    /// them back.
    fn clear_redo(&mut self) {
        let redo = mem::take(&mut self.redo);
        if let Some(start) = self.group_starts.last_mut()
            && start.redo.is_empty()
        {
            start.redo = redo;
        }
    }

    /// Ends the group `ended` started without taking back its edits, and returns its label.
    /// The steps to redo it kept go to the group around it, whose abandon goes back past them,
    /// and are dropped at the outermost group, since its edits are a step now.
    fn hand_on_redo(&mut self, ended: GroupStart) -> Option<String> {
        if let Some(outer) = self.group_starts.last_mut()
            && outer.redo.is_empty()
        {
            outer.redo = ended.redo;
        }
        ended.label
    }

    /// Puts back `redo`, the steps to redo an abandoned group's first edit cleared, if it
    /// cleared any.
    fn put_back_redo(&mut self, redo: Vec<HistoryStep>) {
        if !redo.is_empty() {
            self.redo = redo;
            self.trim();
        }
    }

    /// Puts the open group's edits so far on the undo stack with `label`, unless there are
    /// none. The group stays open, if one is.
    fn close_group(&mut self, label: Option<String>) {
        let group = self.clear_group();
        self.push_undo(HistoryStep {
            edits: group.finish(),
            label,
        });
    }

    /// Puts `step` on top of the undo stack, unless it has no edits, and drops the oldest step
    /// if that makes too many.
    fn push_undo(&mut self, step: HistoryStep) {
        if !step.edits.is_empty() {
            self.undo.push(step);
            self.trim();
        }
    }

    /// Puts `step` on top of the redo stack, unless it has no edits, and drops the first undone
    /// step if that makes too many.
    fn push_redo(&mut self, step: HistoryStep) {
        if !step.edits.is_empty() {
            self.redo.push(step);
            self.trim();
        }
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
            let _dropped = self.clear_group();
        }
    }
}

/// The edits that take back a run of edits, built up as the edits are made.
#[derive(Debug, Default)]
pub(super) struct Inverse {
    /// The edits in the reverse of the order to make them. The inverse of the latest edit
    /// goes on the end, and `finish` reverses the whole list once, which keeps adding O(1)
    /// per edit.
    reversed: Vec<InverseEdit>,
    /// The node that the most recently added inverse starts by replacing, if any.
    replaced: Option<NodeId>,
}

impl Inverse {
    /// What [`finish`](Self::finish) gave as `edits`, to add more to. The next edit can't be
    /// folded into them.
    fn of(mut edits: Vec<InverseEdit>) -> Self {
        edits.reverse();
        Self {
            reversed: edits,
            replaced: None,
        }
    }

    fn is_empty(&self) -> bool {
        self.reversed.is_empty()
    }

    /// How many edits it holds.
    fn len(&self) -> usize {
        self.reversed.len()
    }

    /// The edits added after the first `at`, in the order to make them, which takes back the
    /// latest first.
    fn after(&self, at: usize) -> Vec<&InverseEdit> {
        self.reversed
            .get(at..)
            .unwrap_or_default()
            .iter()
            .rev()
            .collect()
    }

    /// Takes out the edits added after the first `at`, in the order to make them. The next
    /// edit can't be folded into one before them.
    fn split_off(&mut self, at: usize) -> Vec<InverseEdit> {
        let mut edits = self.reversed.split_off(at.min(self.reversed.len()));
        edits.reverse();
        self.replaced = None;
        edits
    }

    /// Adds `inverse`, the edits that take back the edit made after the others.
    ///
    /// An inverse that is only a replace of the node the previous inverse replaces (no
    /// connects follow it) is skipped, so dragging a setting through 100 values undoes with
    /// one replace. The previous inverse runs right after it and puts the node back as it was
    /// before both, keeping its wires, since the skipped replace dropped none.
    pub(super) fn add(&mut self, inverse: Vec<InverseEdit>) {
        let replaced = match inverse.first() {
            Some(InverseEdit::Replace { node, .. }) => Some(*node),
            Some(
                InverseEdit::Remove { .. }
                | InverseEdit::Restore { .. }
                | InverseEdit::Restart { .. }
                | InverseEdit::Connect(_)
                | InverseEdit::Disconnect { .. }
                | InverseEdit::AddDrawing { .. }
                | InverseEdit::SetDrawing { .. }
                | InverseEdit::RemoveDrawing { .. }
                | InverseEdit::AddWindow { .. }
                | InverseEdit::RemoveWindow { .. }
                | InverseEdit::AddChart { .. }
                | InverseEdit::SetChart { .. }
                | InverseEdit::RemoveChart { .. }
                | InverseEdit::SetOwner { .. }
                | InverseEdit::SetLayer { .. }
                | InverseEdit::RemoveLayer { .. }
                | InverseEdit::App(_)
                | InverseEdit::AddSeries { .. }
                | InverseEdit::SetSeries { .. }
                | InverseEdit::RemoveSeries { .. }
                | InverseEdit::MoveSeries { .. },
            )
            | None => None,
        };
        if inverse.len() == 1 && replaced.is_some() && replaced == self.replaced {
            return;
        }
        self.replaced = replaced;
        let mut inverse = inverse;
        self.reversed.reserve(inverse.len());
        while let Some(edit) = inverse.pop() {
            self.reversed.push(edit);
        }
    }

    /// The edits, in the order to make them, without taking them.
    fn edits(&self) -> impl Iterator<Item = &InverseEdit> {
        self.reversed.iter().rev()
    }

    /// The edits, in the order to make them.
    pub(super) fn finish(self) -> Vec<InverseEdit> {
        let mut edits = self.reversed;
        edits.reverse();
        edits
    }
}

/// Builds each node the edits in `step` put in place, in order, and checks that each declares
/// the ports the node it stands for did.
fn build_nodes(
    step: Vec<&InverseEdit>,
    factory: &mut dyn NodeFactory,
) -> Result<Vec<Built>, UndoError> {
    let mut built = Vec::new();
    for inverse in step {
        for (id, description, signature) in inverse.rebuilds() {
            let node = factory
                .build(id, description)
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
