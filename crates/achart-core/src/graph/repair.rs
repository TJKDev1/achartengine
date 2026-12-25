//! Repairs a host makes to a graph it has just loaded, outside the undo history (#465,
//! ADR 0045).
//!
//! An app often fixes what it loaded before the user does anything, such as giving a chart saved
//! before charts drew series its candles. Made as ordinary edits, the fix would be the first
//! step an undo takes back. Made in a repair, it changes the graph, its revision and the
//! journal, and leaves the history as the load set it.
//!
//! The saved steps were recorded against the graph without the repair, and each is undone or
//! redone on top of it. A step that names something the repair changed, or removes something
//! the repair's edits need, such as the chart a new series is placed on, wouldn't apply there.
//! The repair is the history's floor for those: the first such step to undo and every older
//! one are dropped, and so are the first such step to redo and every one after it.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use super::Graph;
use super::history::InverseEdit;
use super::saved::{Named, SavedEdit, SavedHistory, SavedStep};
use super::table::SortedSet;
use crate::chart::Owner;
use crate::journal::HostEdit;

/// Indirects an open [`Repair`] behind a trait object so builds that never call
/// [`Graph::begin_repair`] don't link repair or saved-edit machinery into [`Graph::record`] or
/// `Graph`'s drop glue (#527).
pub(super) trait OpenRepair: fmt::Debug {
    fn record_edit(&mut self, edit: &HostEdit, inverse: &[InverseEdit]);
    fn begin_group(&mut self);
    fn end_group(&mut self);
    fn abandon_group(&mut self);
    fn set_saved(&mut self, history: SavedHistory);
    fn floored_history(&self, extra: &mut dyn FnMut(&[SavedEdit]) -> bool) -> SavedHistory;
    fn finish(
        self: Box<Self>,
        extra: &mut dyn FnMut(&[SavedEdit]) -> bool,
    ) -> Option<(SavedHistory, SavedHistory)>;
}

impl Graph {
    /// Starts a repair, for load time only: until [`end_repair`](Self::end_repair), edits change
    /// the graph, its [revision](Self::revision) and the journal as always, but leave no step to
    /// undo, and the steps to redo stay. It is for the edits an app makes right after a
    /// [load](Self::load) to fix what it loaded, so the user's first undo takes back the latest
    /// step the saved history holds.
    ///
    /// Groups work in a repair as outside one, [`abandon_group`](Self::abandon_group) included.
    /// [`undo`](Self::undo) and [`redo`](Self::redo) walk nothing while it is open, and
    /// [`can_undo`](Self::can_undo) and [`can_redo`](Self::can_redo) are `false`. A
    /// [save](Self::save) in a repair saves the history [`end_repair`](Self::end_repair) would
    /// leave.
    ///
    /// A repair that changes the app's own state as well, such as its layouts, ends with
    /// [`end_repair_with`](Self::end_repair_with), so the saved steps whose app edits no longer
    /// apply on top of it are dropped too.
    ///
    /// The journal records the repair's edits as ordinary edits, and its end as the history
    /// being set, so a replay builds the same graph and the same history.
    ///
    /// # Errors
    ///
    /// [`RepairError::Edited`] if the graph has had an edit, an undo, a redo, a group or a
    /// [step](Self::step) since it was made or loaded, and [`RepairError::Open`] if a repair is
    /// open already.
    pub fn begin_repair(&mut self) -> Result<(), RepairError> {
        if self.history.repair.is_some() {
            return Err(RepairError::Open);
        }
        if !self.history.repairable {
            return Err(RepairError::Edited);
        }
        self.history.repair = Some(Box::new(Repair::new(self.history.save())));
        Ok(())
    }

    /// Whether a [repair](Self::begin_repair) is open.
    #[must_use]
    pub fn in_repair(&self) -> bool {
        self.history.repair.is_some()
    }

    /// Ends the repair [`begin_repair`](Self::begin_repair) started, ending any group opened
    /// in it, and puts back the history as it was before the repair, without the steps that no
    /// longer apply on top of it. Returns how many steps it dropped, or zero counts if no
    /// repair was open.
    ///
    /// The saved steps were recorded against the graph without the repair. A step that names
    /// something the repair added, changed or removed, including a connection a remove or a
    /// replace dropped, or removes something the repair's edits need, such as the chart a new
    /// series is placed on, wouldn't apply on top of it. Nor would a saved add or move of a
    /// series once the repair has removed or moved one, or a saved connection once the repair
    /// has made one, which could close a cycle through it, or a saved owner that would nest
    /// under one the repair set (ADR 0098). The repair is the history's floor:
    /// the latest such step to undo and every one before it are dropped, and so are the next
    /// such step to redo and every one after it. The count includes steps the
    /// [undo limit](Self::set_undo_limit) trims.
    ///
    /// A repair that made no edit leaves the history and the journal as they were. Another
    /// repair can follow until the first edit or step made outside one.
    pub fn end_repair(&mut self) -> Repaired {
        self.end_repair_with(|_| false)
    }

    /// Ends the repair as [`end_repair`](Self::end_repair) does, also treating as clashing
    /// each saved step `clashes` returns `true` for, such as one whose app edits name a layout
    /// the repair changed. `clashes` gets each step as the edits that take it back, for the
    /// steps to undo, or make it again, for the steps to redo.
    ///
    /// The history it leaves is journaled, so a replay builds it without calling `clashes`.
    pub fn end_repair_with(&mut self, mut clashes: impl FnMut(&[SavedEdit]) -> bool) -> Repaired {
        // Without a repair there is nothing to end, and the groups open are the user's.
        if self.history.repair.is_none() {
            return Repaired::default();
        }
        for _ in 0..self.history.group_depth() {
            self.end_group();
        }
        let Some(repair) = self.history.repair.take() else {
            return Repaired::default();
        };
        let Some((history, saved)) = repair.finish(&mut clashes) else {
            return Repaired::default();
        };
        self.set_history(history);
        // Counted after setting, so steps the undo limit trims count too.
        let set = self.history.save();
        Repaired {
            undo_dropped: saved.undo.len().saturating_sub(set.undo.len()),
            redo_dropped: saved.redo.len().saturating_sub(set.redo.len()),
        }
    }
}

/// How many saved steps [`Graph::end_repair`] dropped because they no longer apply on top of
/// the repair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Repaired {
    /// The steps to undo it dropped: the latest that doesn't apply and every one before it.
    pub undo_dropped: usize,
    /// The steps to redo it dropped: the next to redo that doesn't apply and every one after
    /// it.
    pub redo_dropped: usize,
}

/// Why [`Graph::begin_repair`] couldn't start a repair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairError {
    /// The graph has had an edit, an undo, a redo or a group since it was made or loaded, so
    /// the history may hold steps the user made after the load.
    Edited,
    /// A repair is open already.
    Open,
}

impl fmt::Display for RepairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Edited => f.write_str(
                "the graph has been edited since it was loaded, so it can't be repaired outside \
                 the undo history",
            ),
            Self::Open => f.write_str("a repair is open already"),
        }
    }
}

impl core::error::Error for RepairError {}

/// An open repair: the history to put back when it ends, and what its edits named.
#[derive(Debug)]
pub(super) struct Repair {
    /// The history as it was when the repair started.
    saved: SavedHistory,
    /// What the saved steps can't touch.
    clashes: Clashes,
    /// `clashes` as it was when each group open in the repair started, the innermost last, so
    /// an abandon forgets what the group's edits named.
    groups: Vec<Clashes>,
    /// Whether the repair made an edit. An abandon keeps it set: the edits it takes back
    /// cleared the steps to redo, which the end of the repair puts back.
    made: bool,
}

/// What a repair's edits touched, which a saved step mustn't.
#[derive(Clone, Debug, Default)]
struct Clashes {
    /// Everything the repair's edits named: what they added, changed or removed, and what
    /// taking them back would name, such as each connection a remove or a replace dropped.
    named: SortedSet<Named>,
    /// What the repair's edits need to stay in the graph: the window of each chart they added
    /// or changed, the owner of each node and series and the chart of each placement they set,
    /// and the scope of each layer they set.
    needed: SortedSet<Named>,
    /// Whether the repair removed or moved a series, which shifts the positions a saved add or
    /// move of a series puts it at.
    reordered: bool,
    /// Whether the repair made a connection, through which a saved connection could close a
    /// cycle.
    connected: bool,
}

impl OpenRepair for Repair {
    fn record_edit(&mut self, edit: &HostEdit, inverse: &[InverseEdit]) {
        let saved: Vec<SavedEdit> = inverse.iter().map(InverseEdit::to_saved).collect();
        self.note(edit, &saved);
    }

    fn begin_group(&mut self) {
        self.groups.push(self.clashes.clone());
    }

    fn end_group(&mut self) {
        self.groups.pop();
    }

    fn abandon_group(&mut self) {
        if let Some(clashes) = self.groups.pop() {
            self.clashes = clashes;
        }
    }

    fn set_saved(&mut self, history: SavedHistory) {
        self.saved = history;
    }

    fn floored_history(&self, extra: &mut dyn FnMut(&[SavedEdit]) -> bool) -> SavedHistory {
        self.floored(extra)
    }

    fn finish(
        self: Box<Self>,
        extra: &mut dyn FnMut(&[SavedEdit]) -> bool,
    ) -> Option<(SavedHistory, SavedHistory)> {
        let history = self.floored(extra);
        if !self.made && history == self.saved {
            return None;
        }
        Some((history, self.saved))
    }
}

impl Repair {
    /// A repair that started with `saved` as the history.
    pub(super) fn new(saved: SavedHistory) -> Self {
        Self {
            saved,
            clashes: Clashes::default(),
            groups: Vec::new(),
            made: false,
        }
    }

    /// Notes an edit the repair made, with `inverse`, the edits that take it back.
    pub(super) fn note(&mut self, edit: &HostEdit, inverse: &[SavedEdit]) {
        self.made = true;
        let clashes = &mut self.clashes;
        let (named, needed) = touched(edit);
        clashes.named.extend(named);
        clashes
            .named
            .extend(inverse.iter().flat_map(SavedEdit::names));
        clashes.needed.extend(needed);
        clashes.reordered |= matches!(
            edit,
            HostEdit::RemoveSeries { .. } | HostEdit::MoveSeries { .. }
        );
        clashes.connected |= matches!(
            edit,
            HostEdit::Connect { .. } | HostEdit::ConnectFeedback { .. }
        );
    }

    /// Whether `step` might not apply on top of the repair: one of its edits names something
    /// the repair named or removes something it needs, gives a node that the repair made an
    /// owner to a node, adds or moves a series after the repair removed or moved one, or makes a
    /// connection after the repair made one.
    fn clashes(&self, step: &[SavedEdit]) -> bool {
        let clashes = &self.clashes;
        step.iter().any(|edit| {
            edit.names()
                .iter()
                .any(|named| clashes.named.contains(named))
                || edit
                    .presence_after()
                    .is_some_and(|(named, there)| !there && clashes.needed.contains(&named))
                // A node that a node owns can't own nodes (ADR 0098).
                || matches!(
                    edit,
                    SavedEdit::SetOwner { node, owner: Some(Owner::Node(_)) }
                        if clashes.needed.contains(&Named::Node(*node))
                )
                || (clashes.reordered
                    && matches!(
                        edit,
                        SavedEdit::AddSeries { .. } | SavedEdit::MoveSeries { .. }
                    ))
                || (clashes.connected && matches!(edit, SavedEdit::Connect(_)))
        })
    }

    /// The history to put back: the saved one, from the latest step to undo down to the first
    /// that clashes with the repair or that `extra` says clashes, and from the next step to
    /// redo up to the first such one.
    pub(super) fn floored(&self, extra: &mut dyn FnMut(&[SavedEdit]) -> bool) -> SavedHistory {
        let mut kept = |steps: &[SavedStep]| -> Vec<SavedStep> {
            let clean = steps
                .iter()
                .rev()
                .take_while(|step| !self.clashes(&step.edits) && !extra(&step.edits))
                .count();
            steps
                .get(steps.len().saturating_sub(clean)..)
                .unwrap_or_default()
                .to_vec()
        };
        SavedHistory {
            undo: kept(&self.saved.undo),
            redo: kept(&self.saved.redo),
        }
    }
}

/// What `edit` names, and what it needs to stay in the graph, as [`Repair`] keeps them.
fn touched(edit: &HostEdit) -> (Vec<Named>, Vec<Named>) {
    match edit {
        HostEdit::Add { node, .. }
        | HostEdit::Replace { node, .. }
        | HostEdit::Remove { node }
        | HostEdit::Restore { node, .. }
        | HostEdit::Restart { node } => (vec![Named::Node(*node)], Vec::new()),
        HostEdit::Connect { from, to } | HostEdit::ConnectFeedback { from, to } => (
            vec![Named::Node(from.node), Named::Node(to.node)],
            Vec::new(),
        ),
        HostEdit::Disconnect { input } => (vec![Named::Node(input.node)], Vec::new()),
        HostEdit::AddDrawing { id, .. }
        | HostEdit::SetDrawing { id, .. }
        | HostEdit::RemoveDrawing { id } => (vec![Named::Drawing(*id)], Vec::new()),
        HostEdit::AddWindow { id } | HostEdit::RemoveWindow { id } => {
            (vec![Named::Window(*id)], Vec::new())
        }
        HostEdit::AddChart { id, chart } | HostEdit::SetChart { id, chart } => {
            (vec![Named::Chart(*id)], vec![Named::Window(chart.window)])
        }
        HostEdit::RemoveChart { id } => (vec![Named::Chart(*id)], Vec::new()),
        HostEdit::SetOwner { node, owner } => (
            vec![Named::Node(*node)],
            owner.map(Named::owner).into_iter().collect(),
        ),
        HostEdit::SetLayer { key, layer } => (
            vec![Named::Layer(key.clone())],
            Named::scope(layer.scope).into_iter().collect(),
        ),
        HostEdit::RemoveLayer { key } => (vec![Named::Layer(key.clone())], Vec::new()),
        HostEdit::AddSeries { id, series, .. } | HostEdit::SetSeries { id, series } => {
            (vec![Named::Series(*id)], Named::needed_by(series).collect())
        }
        HostEdit::RemoveSeries { id } | HostEdit::MoveSeries { id, .. } => {
            (vec![Named::Series(*id)], Vec::new())
        }
        // An app edit names nothing in the graph. The rest are never recorded: they are marks
        // for the history, or change nothing an undo takes back.
        HostEdit::App(_)
        | HostEdit::ConnectView { .. }
        | HostEdit::DisconnectView { .. }
        | HostEdit::Wake { .. }
        | HostEdit::LoadOlder { .. }
        | HostEdit::Reserve { .. }
        | HostEdit::BeginGroup { .. }
        | HostEdit::ReopenStep { .. }
        | HostEdit::EndGroup
        | HostEdit::AbandonGroup { .. }
        | HostEdit::Undo { .. }
        | HostEdit::Redo { .. }
        | HostEdit::SetHistory { .. } => (Vec::new(), Vec::new()),
    }
}
