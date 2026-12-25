//! Undoing and redoing graph edits while keeping nodes of unloaded plugins as [`Unbuilt`]
//! entries, matching [`Graph::load`] (ADR 0035, ADR 0055, ADR 0074).

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::history::{Direction, HistoryStep, Inverse, InverseEdit, Walked, app_edits};
use super::saved::{SavedHistory, SavedNode, Unbuilt, Unconnected};
use super::wiring::{self, Built, Connection, Signature};
use super::{
    ConnectError, Graph, NodeDescription, NodeError, NodeFactory, NodeId, Rebuild, ReplayError,
    UndoError, Unwired, then_connect,
};
use crate::chart::Owner;
use crate::journal::HostEdit;
use crate::layer::{LayerScope, SettingsLayer};

impl Graph {
    /// Takes back the latest step as [`undo`](Self::undo) does, keeping any node `factory`
    /// doesn't know (`NodeFactory::settings_version` is `None` and `build` fails) in `unbuilt`
    /// and its wires in `unconnected`, as [`Graph::load`] does on open (ADR 0074).
    ///
    /// Live nodes, drawings, charts, windows, series and layers still apply on the graph, and a
    /// node whose kind the factory knows (`settings_version` is `Some`) still fails with
    /// [`UndoError::Build`] if building it fails. Edits that touch a node already kept in
    /// `unbuilt` update `unbuilt` and `unconnected` in place, so a following
    /// [`redo_keeping_unbuilt`](Self::redo_keeping_unbuilt) takes them back cleanly.
    ///
    /// # Errors
    ///
    /// What [`undo`](Self::undo) reports, except that restoring or replacing with an unknown
    /// kind records an [`Unbuilt`] entry instead of failing with [`UndoError::Build`].
    pub fn undo_keeping_unbuilt(
        &mut self,
        factory: &mut dyn NodeFactory,
        unbuilt: &mut Vec<Unbuilt>,
        unconnected: &mut Vec<Unconnected>,
    ) -> Result<Walked, UndoError> {
        self.take_step_keeping_unbuilt(Direction::Undo, factory, unbuilt, unconnected)
    }

    /// Makes the latest undone step again as [`redo`](Self::redo) does, updating `unbuilt` and
    /// `unconnected` alongside the graph as
    /// [`undo_keeping_unbuilt`](Self::undo_keeping_unbuilt) does.
    ///
    /// # Errors
    ///
    /// As for [`undo_keeping_unbuilt`](Self::undo_keeping_unbuilt).
    pub fn redo_keeping_unbuilt(
        &mut self,
        factory: &mut dyn NodeFactory,
        unbuilt: &mut Vec<Unbuilt>,
        unconnected: &mut Vec<Unconnected>,
    ) -> Result<Walked, UndoError> {
        self.take_step_keeping_unbuilt(Direction::Redo, factory, unbuilt, unconnected)
    }

    /// Moves live `node` out of the graph into `unbuilt`, and its wires into `unconnected`.
    ///
    /// The entry keeps the node's owner and its settings layers, as [`Graph::load`] does for a
    /// node whose plugin is missing (ADR 0059, #693). An app calls this for each node of a
    /// plugin it removes, so a [save](super::SavedGraph::keep_unbuilt) keeps the node and
    /// [`rebuild_unbuilt`](Self::rebuild_unbuilt) can put it back.
    ///
    /// The undo history doesn't change: its steps that touch `node` apply to the `unbuilt`
    /// entry through [`undo_keeping_unbuilt`](Self::undo_keeping_unbuilt). The journal records
    /// the removal, so a replay matches. `error` is what the entry reports, such as "plugin
    /// removed". Returns `false`, changing nothing, if `node` isn't live.
    pub fn unbuild(
        &mut self,
        node: NodeId,
        error: NodeError,
        unbuilt: &mut Vec<Unbuilt>,
        unconnected: &mut Vec<Unconnected>,
    ) -> bool {
        let Some((description, _)) = self.recipe(node) else {
            return false;
        };
        // `recipe` is `None` for a node that isn't live, so this only guards against an entry
        // the caller already holds for a live node.
        if has_unbuilt(unbuilt, node) {
            return false;
        }
        let demoted = self.take_live_for_demote(node);
        unbuilt.push(Unbuilt {
            node: SavedNode {
                id: node,
                description,
            },
            owner: demoted.owner,
            layers: demoted.layers,
            error,
        });
        unbuilt.sort_by_key(|entry| entry.node.id);
        self.without_inverse(|graph| {
            let _stashed =
                graph.stash_demoted_wires(demoted.wires, demoted.derived_dropped, unconnected);
        });
        true
    }

    /// Builds the nodes of kind `kind` in `unbuilt` with `factory` and puts them back in the
    /// graph, and returns those it put back.
    ///
    /// It goes in id order and works outside the undo history (ADR 0059, #693). Each node gets
    /// back its owner, if the graph still has it, its settings layers and every wire in
    /// `unconnected` that fits again. A node that doesn't build or doesn't go back stays in
    /// `unbuilt` with the error that stopped it. So does a node whose owner was a node that is
    /// gone, since it would run for nothing (ADR 0098). The journal records each node put back, so a
    /// replay matches.
    pub fn rebuild_unbuilt(
        &mut self,
        kind: &str,
        factory: &mut dyn NodeFactory,
        unbuilt: &mut Vec<Unbuilt>,
        unconnected: &mut Vec<Unconnected>,
    ) -> Vec<NodeId> {
        let of_kind: Vec<(NodeId, NodeDescription)> = unbuilt
            .iter()
            .filter(|entry| entry.node.description.kind == kind)
            .map(|entry| (entry.node.id, entry.node.description.clone()))
            .collect();
        let mut rebuilt = Vec::new();
        for (node, description) in of_kind {
            if !self.is_removed(node) {
                continue;
            }
            let lists = (&mut *unbuilt, &mut *unconnected);
            match self.rebuild_one(node, &description, factory, lists) {
                Ok(()) => rebuilt.push(node),
                Err(error) => {
                    if let Some(entry) = unbuilt.iter_mut().find(|entry| entry.node.id == node) {
                        entry.error = error;
                    }
                }
            }
        }
        rebuilt
    }

    /// Builds unbuilt `node` from `description` and puts it back in the graph, as
    /// [`rebuild_unbuilt`](Self::rebuild_unbuilt) does for each node, or says why it can't.
    fn rebuild_one(
        &mut self,
        node: NodeId,
        description: &NodeDescription,
        factory: &mut dyn NodeFactory,
        (unbuilt, unconnected): (&mut Vec<Unbuilt>, &mut Vec<Unconnected>),
    ) -> Result<(), NodeError> {
        let owner = unbuilt
            .iter()
            .find(|entry| entry.node.id == node)
            .and_then(|entry| entry.owner);
        if let Some(Owner::Node(owning)) = owner
            && !self.exists(owning)
            && !has_unbuilt(unbuilt, owning)
        {
            return Err(NodeError {
                message: String::from("the node that owns it was removed"),
            });
        }
        let built = Built::new(factory.build(node, description)?, description.clone());
        let mut state = ApplyState {
            planned: Vec::new().into_iter(),
            nodes: unbuilt,
            wires: unconnected,
        };
        let diverged = || ReplayError::Diverged {
            edit: HostEdit::Restore {
                node,
                description: description.clone(),
            },
        };
        self.without_inverse(|graph| {
            graph.promote_unbuilt_to_live(node, built, &mut state, diverged)
        })
        .map_err(|error| NodeError {
            message: alloc::format!("{error}"),
        })
    }

    fn take_step_keeping_unbuilt(
        &mut self,
        direction: Direction,
        factory: &mut dyn NodeFactory,
        unbuilt: &mut Vec<Unbuilt>,
        unconnected: &mut Vec<Unconnected>,
    ) -> Result<Walked, UndoError> {
        if self.history.repair.is_some() {
            return Ok(Walked::Nothing);
        }
        let Some(step) = self.history.next_step(direction) else {
            return Ok(Walked::Nothing);
        };
        let planned = self.plan_nodes(&step, factory)?;
        self.history.close_group_for(direction);
        let Some(step) = self.history.pop(direction) else {
            return Ok(Walked::Nothing);
        };
        self.history.repairable = false;
        let mut state = ApplyState {
            planned: planned.into_iter(),
            nodes: unbuilt,
            wires: unconnected,
        };
        let inverse = self.apply_step_keeping_unbuilt(&step.edits, direction, &mut state)?;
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

    /// Pre-flights every node build in `step` before mutating the graph or `unbuilt`, tracking
    /// which nodes will be live across earlier edits in the step.
    fn plan_nodes(
        &self,
        step: &[&InverseEdit],
        factory: &mut dyn NodeFactory,
    ) -> Result<Vec<PlannedEdit>, UndoError> {
        let mut sim = StepSim::new(self);
        let mut planned = Vec::new();
        for &edit in step {
            sim.plan_edit(edit, factory, &mut planned)?;
        }
        Ok(planned)
    }

    fn apply_step_keeping_unbuilt(
        &mut self,
        step: &[InverseEdit],
        direction: Direction,
        state: &mut ApplyState<'_>,
    ) -> Result<Vec<InverseEdit>, UndoError> {
        let edits: Vec<HostEdit> = step.iter().map(InverseEdit::to_edit).collect();
        let start = self.edits.len();
        self.history.applying = Some(Inverse::default());
        let made = edits.iter().enumerate().try_for_each(|(at, edit)| {
            self.apply_edit_keeping_unbuilt(edit, state)
                .map_err(|error| (at, edit, error))
        });
        let applying = self.history.applying.take().unwrap_or_default();
        if let Err((failed, edit, _)) = made {
            self.set_history(SavedHistory::default());
            return Err(UndoError::Diverged {
                edit: edit.clone(),
                app_edits: app_edits(step.iter().take(failed)),
            });
        }
        let made: Vec<HostEdit> = self.edits.drain(start.min(self.edits.len())..).collect();
        if !made.is_empty() {
            self.edits.push(direction.journaled(made));
        }
        Ok(applying.finish())
    }

    #[expect(clippy::too_many_lines, reason = "one short arm per kind of edit")]
    fn apply_edit_keeping_unbuilt(
        &mut self,
        edit: &HostEdit,
        state: &mut ApplyState<'_>,
    ) -> Result<(), ReplayError> {
        let diverged = || ReplayError::Diverged { edit: edit.clone() };
        match edit {
            HostEdit::Restore { node, description } => {
                self.apply_restore_unbuilt(*node, description, state, diverged)
            }
            HostEdit::Remove { node } => self.apply_remove_unbuilt(*node, state, diverged),
            HostEdit::Replace { node, description } => {
                self.apply_replace_unbuilt(*node, description, state, diverged)
            }
            HostEdit::Restart { node } => self.apply_restart_unbuilt(edit, *node, state, diverged),
            HostEdit::Connect { from, to } => {
                self.apply_connect_unbuilt(Connection::forward(*from, *to), state, diverged)
            }
            HostEdit::ConnectFeedback { from, to } => {
                self.apply_connect_unbuilt(Connection::feedback(*from, *to), state, diverged)
            }
            HostEdit::Disconnect { input } => {
                if self.disconnect(*input).is_some() {
                    return Ok(());
                }
                let pos = state
                    .wires
                    .iter()
                    .position(|wire| wire.connection.to == *input)
                    .ok_or_else(diverged)?;
                let removed = state.wires.remove(pos);
                self.record_unbuilt_inverse(vec![InverseEdit::Connect(removed.connection)]);
                Ok(())
            }
            HostEdit::SetOwner { node, owner } => {
                self.apply_owner_unbuilt(*node, *owner, state, diverged)
            }
            HostEdit::SetLayer { key, layer } => {
                self.apply_set_layer_unbuilt(key, layer, state, diverged)
            }
            HostEdit::RemoveLayer { key } => self.apply_remove_layer_unbuilt(key, state, diverged),
            HostEdit::Add { .. }
            | HostEdit::ConnectView { .. }
            | HostEdit::DisconnectView { .. }
            | HostEdit::Wake { .. }
            | HostEdit::AddDrawing { .. }
            | HostEdit::SetDrawing { .. }
            | HostEdit::RemoveDrawing { .. }
            | HostEdit::AddWindow { .. }
            | HostEdit::RemoveWindow { .. }
            | HostEdit::AddChart { .. }
            | HostEdit::SetChart { .. }
            | HostEdit::RemoveChart { .. }
            | HostEdit::App(_)
            | HostEdit::AddSeries { .. }
            | HostEdit::SetSeries { .. }
            | HostEdit::RemoveSeries { .. }
            | HostEdit::MoveSeries { .. }
            | HostEdit::LoadOlder { .. }
            | HostEdit::Reserve { .. }
            | HostEdit::BeginGroup { .. }
            | HostEdit::ReopenStep { .. }
            | HostEdit::EndGroup
            | HostEdit::AbandonGroup { .. }
            | HostEdit::Undo { .. }
            | HostEdit::Redo { .. }
            | HostEdit::SetHistory { .. } => {
                let mut unused = |_: NodeId, _: &NodeDescription| {
                    Err(NodeError {
                        message: String::from("this edit builds no node"),
                    })
                };
                self.apply(edit, &mut unused)
            }
        }
    }

    fn apply_restore_unbuilt(
        &mut self,
        node: NodeId,
        description: &NodeDescription,
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        if !self.is_removed(node) || has_unbuilt(state.nodes, node) {
            return Err(diverged());
        }
        let Some(PlannedEdit::Node(planned)) = state.planned.next() else {
            return Err(diverged());
        };
        match planned {
            PlannedBuild::Built(built) => self.restore_with(node, *built),
            PlannedBuild::Unbuilt(error) => {
                state.nodes.push(Unbuilt {
                    node: SavedNode {
                        id: node,
                        description: description.clone(),
                    },
                    owner: None,
                    layers: BTreeMap::new(),
                    error,
                });
                state.nodes.sort_by_key(|entry| entry.node.id);
                self.record_unbuilt_inverse(vec![InverseEdit::Remove { node }]);
            }
        }
        Ok(())
    }

    fn apply_remove_unbuilt(
        &mut self,
        node: NodeId,
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        if self.exists(node) {
            return self.remove_unowned(node).then_some(()).ok_or_else(diverged);
        }
        let pos = state
            .nodes
            .iter()
            .position(|entry| entry.node.id == node)
            .ok_or_else(&diverged)?;
        let can_remove = state
            .nodes
            .get(pos)
            .is_some_and(|entry| entry.owner.is_none() && entry.layers.is_empty());
        if !can_remove {
            return Err(diverged());
        }
        let removed = state.nodes.remove(pos);
        let wires = drain_wires_touching(state.wires, node);
        let restore = InverseEdit::Restore {
            node,
            description: removed.node.description,
            signature: None,
        };
        self.record_unbuilt_inverse(then_connect(restore, wires));
        Ok(())
    }

    fn apply_replace_unbuilt(
        &mut self,
        node: NodeId,
        description: &NodeDescription,
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        let Some(PlannedEdit::Node(planned)) = state.planned.next() else {
            return Err(diverged());
        };
        match (self.recipe(node), planned) {
            (Some(old), PlannedBuild::Built(built)) => {
                self.replace_with(node, old, *built);
                Ok(())
            }
            (Some(old), PlannedBuild::Unbuilt(error)) => self
                .demote_live_to_unbuilt(node, old, (description, error), state)
                .then_some(())
                .ok_or_else(diverged),
            (None, PlannedBuild::Built(built)) => {
                self.promote_unbuilt_to_live(node, *built, state, diverged)
            }
            (None, PlannedBuild::Unbuilt(error)) => {
                let entry = state
                    .nodes
                    .iter_mut()
                    .find(|entry| entry.node.id == node)
                    .ok_or_else(diverged)?;
                let old = mem::replace(&mut entry.node.description, description.clone());
                entry.error = error;
                self.record_unbuilt_inverse(vec![InverseEdit::Replace {
                    node,
                    description: old,
                    signature: None,
                }]);
                Ok(())
            }
        }
    }

    /// Demotes a live node into `state.nodes` when a `Replace` targets an unloaded plugin,
    /// moving its owner, node-scoped layers and wires into `state` and journaling the live
    /// removal without disturbing the undo/redo stacks.
    fn demote_live_to_unbuilt(
        &mut self,
        node: NodeId,
        old: (NodeDescription, Signature),
        target: (&NodeDescription, NodeError),
        state: &mut ApplyState<'_>,
    ) -> bool {
        if has_unbuilt(state.nodes, node) {
            return false;
        }
        let (description, error) = target;
        let demoted = self.take_live_for_demote(node);
        state.nodes.push(Unbuilt {
            node: SavedNode {
                id: node,
                description: description.clone(),
            },
            owner: demoted.owner,
            layers: demoted.layers,
            error,
        });
        state.nodes.sort_by_key(|entry| entry.node.id);
        if !self.stash_demoted_wires(demoted.wires, demoted.derived_dropped, state.wires) {
            return false;
        }
        let (old_description, old_signature) = old;
        self.record_unbuilt_inverse(vec![InverseEdit::Replace {
            node,
            description: old_description,
            signature: Some(old_signature),
        }]);
        true
    }

    fn take_live_for_demote(&mut self, node: NodeId) -> DemotedLive {
        self.without_inverse(|graph| {
            let owner = graph.owner(node);
            if owner.is_some() {
                let _cleared = graph.put_owner(node, None);
            }
            let mut layers = BTreeMap::new();
            for key in graph.layers_scoped(LayerScope::Node(node)) {
                if let Some(layer) = graph.remove_layer(&key) {
                    layers.insert(key, layer);
                }
            }
            let Unwired { wires, .. } = graph.disconnect_all(node);
            graph.reset_slot(node, None);
            let fed: Vec<NodeId> = wires
                .iter()
                .filter(|connection| connection.from.node == node)
                .map(|connection| connection.to.node)
                .collect();
            let derived_dropped = graph.rederive(&fed);
            graph.record(HostEdit::Remove { node }, Vec::new());
            DemotedLive {
                owner,
                layers,
                wires,
                derived_dropped,
            }
        })
    }

    fn stash_demoted_wires(
        &mut self,
        wires: Vec<Connection>,
        derived_dropped: Vec<Connection>,
        unconnected: &mut Vec<Unconnected>,
    ) -> bool {
        for connection in wires {
            let error = unbuilt_wire_error(self.exists(connection.from.node), connection);
            if !insert_unconnected(unconnected, Unconnected { connection, error }) {
                return false;
            }
        }
        for connection in derived_dropped {
            if let Err(error) = self.without_inverse(|graph| graph.connect_edge(connection))
                && !insert_unconnected(unconnected, Unconnected { connection, error })
            {
                return false;
            }
        }
        true
    }

    /// Promotes an unbuilt node in `state.nodes` back into a live node when a `Replace` targets
    /// a loaded plugin, restoring its owner, layers and fitting wires from `state`.
    fn promote_unbuilt_to_live(
        &mut self,
        node: NodeId,
        built: Built,
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        let pos = state
            .nodes
            .iter()
            .position(|entry| entry.node.id == node)
            .ok_or_else(&diverged)?;
        let entry = state.nodes.remove(pos);
        self.without_inverse(|graph| {
            graph.restore_with(node, built);
            if let Some(owner) = entry.owner
                && graph.has_owner(owner)
                && graph.nested_by(Some(node), owner).is_none()
            {
                let _set = graph.put_owner(node, Some(owner));
            }
            for (key, layer) in entry.layers {
                let _set = graph.put_layer(key, layer);
            }
        });
        self.reconnect_promoted_wires(node, state.wires);
        self.record_unbuilt_inverse(vec![InverseEdit::Replace {
            node,
            description: entry.node.description,
            signature: None,
        }]);
        Ok(())
    }

    /// Reconnects wires in `wires` that can now wire live after `node` became live: inputs first
    /// so `node`'s derived outputs are ready, then outputs, then downstream `Mismatch` wires in
    /// a fixed-point loop so multi-hop derived chains reconnect regardless of node id order.
    fn reconnect_promoted_wires(&mut self, node: NodeId, wires: &mut Vec<Unconnected>) {
        let mut into = Vec::new();
        let mut out_of = Vec::new();
        let mut retry_mismatch = Vec::new();
        let mut kept = Vec::new();
        for wire in mem::take(wires) {
            if wire.connection.to.node == node {
                into.push(wire);
            } else if wire.connection.from.node == node {
                out_of.push(wire);
            } else if matches!(wire.error, ConnectError::Mismatch { .. }) {
                retry_mismatch.push(wire);
            } else {
                kept.push(wire);
            }
        }
        *wires = kept;
        for wire in into {
            self.reconnect_or_keep(wire.connection, wires);
        }
        let _dropped = self.rederive(&[node]);
        for wire in out_of {
            self.reconnect_or_keep(wire.connection, wires);
        }
        self.retry_mismatch_wires(retry_mismatch, wires);
    }

    /// Tries to wire `connection` live without recording an inverse; keeps it in `wires` on error.
    fn reconnect_or_keep(&mut self, connection: Connection, wires: &mut Vec<Unconnected>) {
        if let Err(error) = self.without_inverse(|graph| graph.connect_edge(connection)) {
            let _kept = insert_unconnected(wires, Unconnected { connection, error });
        }
    }

    /// Retries `Mismatch` wires between live nodes until a pass makes no progress, returning any
    /// still-failing wires to `wires` with their latest errors.
    fn retry_mismatch_wires(
        &mut self,
        mut pending: Vec<Unconnected>,
        wires: &mut Vec<Unconnected>,
    ) {
        for _ in 0..pending.len() {
            let before = pending.len();
            let mut next = Vec::new();
            for wire in pending {
                if let Err(error) =
                    self.without_inverse(|graph| graph.connect_edge(wire.connection))
                {
                    next.push(Unconnected {
                        connection: wire.connection,
                        error,
                    });
                }
            }
            pending = next;
            if pending.len() == before {
                break;
            }
        }
        for wire in pending {
            let _kept = insert_unconnected(wires, wire);
        }
    }

    fn apply_restart_unbuilt(
        &mut self,
        edit: &HostEdit,
        node: NodeId,
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        if self.exists(node) {
            let Some(PlannedEdit::Restart(mut built)) = state.planned.next() else {
                return Err(diverged());
            };
            let mut take_built = |id: NodeId, _: &NodeDescription| {
                built.remove(&id).ok_or_else(|| NodeError {
                    message: String::from("the step built fewer nodes than it puts in place"),
                })
            };
            return self.apply_restart(edit, node, &mut take_built);
        }
        let entry = state
            .nodes
            .iter()
            .find(|entry| entry.node.id == node)
            .ok_or_else(diverged)?;
        self.record_unbuilt_inverse(vec![InverseEdit::Restart {
            node,
            rebuilds: vec![Rebuild {
                node,
                description: entry.node.description.clone(),
                signature: None,
            }],
        }]);
        Ok(())
    }

    fn apply_connect_unbuilt(
        &mut self,
        connection: Connection,
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        let from_live = self.exists(connection.from.node);
        let to_live = self.exists(connection.to.node);
        if from_live && to_live {
            match self.connect_edge(connection) {
                Ok(()) => return Ok(()),
                Err(error @ ConnectError::Mismatch { .. }) if !state.nodes.is_empty() => {
                    if !insert_unconnected(state.wires, Unconnected { connection, error }) {
                        return Err(diverged());
                    }
                    self.record_unbuilt_inverse(vec![InverseEdit::Disconnect {
                        input: connection.to,
                    }]);
                    return Ok(());
                }
                Err(_) => return Err(diverged()),
            }
        }
        let from_known = from_live || has_unbuilt(state.nodes, connection.from.node);
        let to_known = to_live || has_unbuilt(state.nodes, connection.to.node);
        // A view wire gives way once this one is made.
        let live_taken = wiring::connection_into(&self.ports, connection.to)
            .is_some_and(|live| live.edge.is_users());
        if !from_known || !to_known || live_taken {
            return Err(diverged());
        }
        let error = unbuilt_wire_error(from_live, connection);
        if !insert_unconnected(state.wires, Unconnected { connection, error }) {
            return Err(diverged());
        }
        self.record_unbuilt_inverse(vec![InverseEdit::Disconnect {
            input: connection.to,
        }]);
        Ok(())
    }

    fn connect_edge(&mut self, connection: Connection) -> Result<(), ConnectError> {
        self.connect_with(connection)
    }

    fn apply_owner_unbuilt(
        &mut self,
        node: NodeId,
        owner: Option<Owner>,
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        if self.exists(node) {
            return self
                .put_owner(node, owner)
                .then_some(())
                .ok_or_else(diverged);
        }
        if owner.is_some_and(|owner| !self.has_owner(owner)) {
            return Err(diverged());
        }
        let entry = state
            .nodes
            .iter_mut()
            .find(|entry| entry.node.id == node)
            .ok_or_else(&diverged)?;
        let old = mem::replace(&mut entry.owner, owner);
        if old != owner {
            self.record_unbuilt_inverse(vec![InverseEdit::SetOwner { node, owner: old }]);
        }
        Ok(())
    }

    fn apply_set_layer_unbuilt(
        &mut self,
        key: &[u8],
        layer: &SettingsLayer,
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        if key.is_empty() {
            return Err(diverged());
        }
        if let LayerScope::Node(node) = layer.scope
            && !self.exists(node)
        {
            return self
                .set_layer_on_unbuilt(node, key, layer, state)
                .then_some(())
                .ok_or_else(diverged);
        }
        if !self.has_scope(layer.scope) {
            return Err(diverged());
        }
        let old_unbuilt = state
            .nodes
            .iter_mut()
            .find_map(|entry| entry.layers.remove(key));
        if let Some(old) = old_unbuilt {
            let ok = self.without_inverse(|graph| graph.put_layer(key.to_vec(), layer.clone()));
            if !ok {
                return Err(diverged());
            }
            self.record_unbuilt_inverse(vec![InverseEdit::SetLayer {
                key: key.to_vec(),
                layer: old,
            }]);
            return Ok(());
        }
        self.put_layer(key.to_vec(), layer.clone())
            .then_some(())
            .ok_or_else(diverged)
    }

    /// Sets `key` to `layer` on unbuilt `node`, removing any prior entry under `key` from
    /// `self.layers` or any other unbuilt node so layer keys remain globally unique.
    fn set_layer_on_unbuilt(
        &mut self,
        node: NodeId,
        key: &[u8],
        layer: &SettingsLayer,
        state: &mut ApplyState<'_>,
    ) -> bool {
        let Some(pos) = state.nodes.iter().position(|entry| entry.node.id == node) else {
            return false;
        };
        if state
            .nodes
            .get(pos)
            .is_some_and(|entry| entry.layers.get(key) == Some(layer))
        {
            return true;
        }
        let old = self
            .without_inverse(|graph| graph.remove_layer(key))
            .or_else(|| {
                state
                    .nodes
                    .iter_mut()
                    .find_map(|entry| entry.layers.remove(key))
            });
        let Some(entry) = state.nodes.get_mut(pos) else {
            return false;
        };
        entry.layers.insert(key.to_vec(), layer.clone());
        let inverse = match old {
            Some(old) => InverseEdit::SetLayer {
                key: key.to_vec(),
                layer: old,
            },
            None => InverseEdit::RemoveLayer { key: key.to_vec() },
        };
        self.record_unbuilt_inverse(vec![inverse]);
        true
    }

    fn apply_remove_layer_unbuilt(
        &mut self,
        key: &[u8],
        state: &mut ApplyState<'_>,
        diverged: impl Fn() -> ReplayError,
    ) -> Result<(), ReplayError> {
        if self.remove_layer(key).is_some() {
            return Ok(());
        }
        let removed = state
            .nodes
            .iter_mut()
            .find_map(|entry| entry.layers.remove(key))
            .ok_or_else(diverged)?;
        self.record_unbuilt_inverse(vec![InverseEdit::SetLayer {
            key: key.to_vec(),
            layer: removed,
        }]);
        Ok(())
    }

    /// Runs `f` while swallowing the inverses recorded by live helpers (keeping their journaled
    /// edits and leaving the undo/redo stacks untouched).
    fn without_inverse<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved = self.history.applying.replace(Inverse::default());
        let result = f(self);
        self.history.applying = saved;
        result
    }

    /// Marks the graph revised and records `inverse` for an edit applied to the unbuilt lists.
    fn record_unbuilt_inverse(&mut self, inverse: Vec<InverseEdit>) {
        self.revised();
        if let Some(applying) = &mut self.history.applying {
            applying.add(inverse);
        }
    }
}

/// What pre-flight building produced for one node an undo or redo puts in place.
enum PlannedBuild {
    Built(Box<Built>),
    Unbuilt(NodeError),
}

/// What pre-flight building produced for one edit in a step.
enum PlannedEdit {
    Node(PlannedBuild),
    Restart(BTreeMap<NodeId, Built>),
}

/// One node an undo or redo edit wants to build during pre-flight.
#[derive(Clone, Copy)]
struct BuildTarget<'a> {
    node: NodeId,
    description: &'a NodeDescription,
    signature: Option<&'a Signature>,
    edit: &'a InverseEdit,
    allow_unbuilt: bool,
}

/// Tracks which nodes will be live at each edit of a step during pre-flight planning.
struct StepSim<'a> {
    graph: &'a Graph,
    live: BTreeMap<NodeId, bool>,
}

impl<'a> StepSim<'a> {
    fn new(graph: &'a Graph) -> Self {
        Self {
            graph,
            live: BTreeMap::new(),
        }
    }

    fn is_live(&self, node: NodeId) -> bool {
        self.live
            .get(&node)
            .copied()
            .unwrap_or_else(|| self.graph.exists(node))
    }

    fn plan_edit(
        &mut self,
        edit: &InverseEdit,
        factory: &mut dyn NodeFactory,
        planned: &mut Vec<PlannedEdit>,
    ) -> Result<(), UndoError> {
        match edit {
            InverseEdit::Restore {
                node,
                description,
                signature,
            }
            | InverseEdit::Replace {
                node,
                description,
                signature,
            } => {
                let target = BuildTarget {
                    node: *node,
                    description,
                    signature: signature.as_ref(),
                    edit,
                    allow_unbuilt: true,
                };
                let built = plan_one(target, factory)?;
                self.live
                    .insert(*node, matches!(built, PlannedBuild::Built(_)));
                planned.push(PlannedEdit::Node(built));
            }
            InverseEdit::Restart { node, rebuilds } => {
                if let Some(restart) = self.plan_restart(*node, rebuilds, edit, factory)? {
                    planned.push(restart);
                }
            }
            InverseEdit::Remove { .. }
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
            | InverseEdit::MoveSeries { .. } => {}
        }
        Ok(())
    }

    fn plan_restart(
        &self,
        node: NodeId,
        rebuilds: &[Rebuild],
        edit: &InverseEdit,
        factory: &mut dyn NodeFactory,
    ) -> Result<Option<PlannedEdit>, UndoError> {
        if !self.is_live(node) {
            return Ok(None);
        }
        let mut built_map = BTreeMap::new();
        for rebuild in rebuilds {
            if !self.is_live(rebuild.node) {
                continue;
            }
            let target = BuildTarget {
                node: rebuild.node,
                description: &rebuild.description,
                signature: rebuild.signature.as_ref(),
                edit,
                allow_unbuilt: false,
            };
            if let PlannedBuild::Built(built) = plan_one(target, factory)? {
                built_map.insert(rebuild.node, *built);
            }
        }
        Ok(Some(PlannedEdit::Restart(built_map)))
    }
}

/// Live state taken from a node when demoting it to [`Unbuilt`].
struct DemotedLive {
    owner: Option<Owner>,
    layers: BTreeMap<Vec<u8>, SettingsLayer>,
    wires: Vec<Connection>,
    derived_dropped: Vec<Connection>,
}

/// Mutable state carried while applying one step's edits against the graph and its unbuilt lists.
struct ApplyState<'a> {
    planned: vec::IntoIter<PlannedEdit>,
    nodes: &'a mut Vec<Unbuilt>,
    wires: &'a mut Vec<Unconnected>,
}

/// Builds one node during pre-flight, returning [`PlannedBuild::Unbuilt`] when
/// `target.allow_unbuilt` is true and `factory` doesn't know `target.description.kind`.
fn plan_one(
    target: BuildTarget<'_>,
    factory: &mut dyn NodeFactory,
) -> Result<PlannedBuild, UndoError> {
    match factory.build(target.node, target.description) {
        Ok(built_node) => {
            let built = Built::new(built_node, target.description.clone());
            if target.signature.is_some_and(|sig| !built.has(sig)) {
                return Err(UndoError::OtherPorts {
                    edit: target.edit.to_edit(),
                });
            }
            Ok(PlannedBuild::Built(Box::new(built)))
        }
        Err(error)
            if target.allow_unbuilt
                && factory.settings_version(&target.description.kind).is_none() =>
        {
            Ok(PlannedBuild::Unbuilt(error))
        }
        Err(error) => Err(UndoError::Build {
            edit: target.edit.to_edit(),
            error,
        }),
    }
}

fn has_unbuilt(unbuilt: &[Unbuilt], node: NodeId) -> bool {
    unbuilt.iter().any(|entry| entry.node.id == node)
}

fn unbuilt_wire_error(from_live: bool, connection: Connection) -> ConnectError {
    if from_live {
        ConnectError::NoSuchInput {
            input: connection.to,
        }
    } else {
        ConnectError::NoSuchOutput {
            output: connection.from,
        }
    }
}

/// Drains every wire in `wires` touching `node`, returning incoming wires (`to.node == node`)
/// before outgoing wires (`from.node == node`), matching [`wiring::disconnect_all`].
fn drain_wires_touching(wires: &mut Vec<Unconnected>, node: NodeId) -> Vec<Connection> {
    let mut incoming = Vec::new();
    let mut outgoing = Vec::new();
    wires.retain(|wire| {
        if wire.connection.to.node == node {
            incoming.push(wire.connection);
            false
        } else if wire.connection.from.node == node {
            outgoing.push(wire.connection);
            false
        } else {
            true
        }
    });
    incoming.extend(outgoing);
    incoming
}

/// Records `wire` in `wires` (sorting by `connection.to`), returning `false` if another entry
/// already targets `wire.connection.to`.
fn insert_unconnected(wires: &mut Vec<Unconnected>, wire: Unconnected) -> bool {
    if wires
        .iter()
        .any(|existing| existing.connection.to == wire.connection.to)
    {
        return false;
    }
    wires.push(wire);
    wires.sort_by_key(|existing| existing.connection.to);
    true
}
