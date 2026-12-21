//! A settings version change on a running graph (ADR 0062).

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::{fmt, mem};

use super::repair::Repair;
use super::saved::{in_wiring_order, other_settings_version};
use super::wiring::{self, Built};
use super::{
    ConnectError, Connection, Graph, HistoryDropped, Node, NodeError, NodeFactory, NodeId,
    OutputSlot, Owner, SavedHistory, SavedNode,
};
use crate::{LayerScope, SeriesId, SettingsLayer};

/// The edits for one [migration](Graph::migrate_nodes), in the graph's existing slots.
///
/// The host resolves settings and chooses which of its unbuilt nodes and unconnected wires
/// to include. It removes those entries from its lists only on success.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeMigration {
    /// Live nodes to replace, with their new descriptions.
    pub replace: Vec<SavedNode>,
    /// Reserved, empty slots to fill, with their descriptions and owners.
    pub activate: Vec<(SavedNode, Option<Owner>)>,
    /// Layers to set, including those of activated nodes, or remove (a value of `None`).
    pub layers: BTreeMap<Vec<u8>, Option<SettingsLayer>>,
    /// Live connections to remove, including the old source of each input that changes source.
    pub disconnect: Vec<Connection>,
    /// Connections to make. Every other live connection stays required.
    pub connect: Vec<Connection>,
}

/// Why [a migration](Graph::migrate_nodes) left the graph as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationError {
    /// A group, repair or history walk is open.
    Busy,
    /// A repeated target, missing slot, wrong slot state or missing owner.
    Target(NodeId),
    /// An empty key, absent scope or removal of a missing layer.
    Layer(Vec<u8>),
    /// A missing disconnect, repeated input, missing endpoint or wire lost after derivation.
    Wire(Connection),
    /// The factory couldn't build the candidate for this slot.
    Build(NodeId, NodeError),
    /// A required connection didn't fit.
    Connect(Connection, ConnectError),
}

impl fmt::Display for MigrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("a group, repair or history walk is open"),
            Self::Target(id) => write!(f, "invalid migration target: {id}"),
            Self::Layer(key) => write!(f, "invalid migration layer: {key:?}"),
            Self::Wire(wire) => write!(f, "invalid migration connection: {wire:?}"),
            Self::Build(id, error) => write!(f, "couldn't build {id}: {error}"),
            Self::Connect(wire, error) => write!(f, "couldn't connect {wire:?}: {error}"),
        }
    }
}

impl core::error::Error for MigrationError {}

impl Graph {
    /// Migrates nodes, layers and wiring together, outside undo history (ADR 0062).
    ///
    /// The factory builds each candidate once. Its settings versions check descriptions on
    /// both history stacks. If they match, `check_history` checks the original graph for
    /// host settings, including the layer behind each [remove](super::SavedEdit::RemoveLayer).
    /// Either mismatch drops the whole history. Otherwise the history stops at steps that
    /// clash with these edits, as for [repairs](Self::end_repair). Returns the reason for
    /// any loss. The journal records the edits and the resulting history.
    ///
    /// # Errors
    ///
    /// Returns [`MigrationError`] if busy, a target is invalid, a build fails or any required
    /// wire fails. The original instances and their running state stay in place on error.
    /// The host stages its own links and module. Factory side effects aren't rolled back.
    pub fn migrate_nodes(
        &mut self,
        plan: &NodeMigration,
        factory: &mut dyn NodeFactory,
        check_history: impl FnOnce(&Self, &SavedHistory) -> Option<HistoryDropped>,
    ) -> Result<Option<HistoryDropped>, MigrationError> {
        self.check_migration_idle()?;
        let required = self.migration_wires(plan)?;
        let saved = self.history.save();
        let mismatch =
            other_settings_version(&saved, factory).or_else(|| check_history(self, &saved));
        let mut built = Vec::new();
        for node in plan
            .replace
            .iter()
            .chain(plan.activate.iter().map(|(node, _)| node))
        {
            let candidate = factory
                .build(node.id, &node.description)
                .map_err(|error| MigrationError::Build(node.id, error))?;
            built.push((node.id, Built::new(candidate, node.description.clone())));
        }

        self.check_migration_ports(&built, &required)?;

        self.with_migration_history(saved, mismatch, |graph| {
            graph.try_migration(plan, built, &required)
        })
    }

    /// Updates series settings and layers outside undo history (ADR 0062).
    ///
    /// For each live series in order, `settings` returns the bytes at `version` or
    /// `None` to leave it untouched. Bindings, queued changes, placements and owners stay
    /// with their series. History checks and journaling work as in [`Self::migrate_nodes`].
    ///
    /// # Errors
    ///
    /// Returns [`MigrationError::Busy`] or [`MigrationError::Layer`] before making any edit.
    pub fn migrate_series(
        &mut self,
        version: u32,
        settings: impl FnMut(SeriesId) -> Option<Vec<u8>>,
        layers: &BTreeMap<Vec<u8>, Option<SettingsLayer>>,
        check_history: impl FnOnce(&Self, &SavedHistory) -> Option<HistoryDropped>,
    ) -> Result<Option<HistoryDropped>, MigrationError> {
        self.check_migration_idle()?;
        self.check_migration_layers(layers, |id| self.exists(id))?;
        let saved = self.history.save();
        let mismatch = check_history(self, &saved);
        self.with_migration_history(saved, mismatch, |graph| {
            graph.update_series_settings(version, settings);
            graph.apply_migration_layers(layers);
            Ok(())
        })
    }

    fn check_migration_idle(&self) -> Result<(), MigrationError> {
        if self.in_repair() || self.history.group_depth() != 0 || self.history.applying.is_some() {
            return Err(MigrationError::Busy);
        }
        Ok(())
    }

    fn with_migration_history(
        &mut self,
        saved: SavedHistory,
        mismatch: Option<HistoryDropped>,
        apply: impl FnOnce(&mut Self) -> Result<(), MigrationError>,
    ) -> Result<Option<HistoryDropped>, MigrationError> {
        // A temporary history collects clashes without clearing redo or folding edits into
        // the live history. The original keeps its port signatures until commit.
        let history = mem::take(&mut self.history);
        self.set_undo_limit(0);
        self.history.repair = Some(Box::new(Repair::new(saved)));
        let result = apply(self);
        let repair = self.history.repair.take();
        let edits = mem::replace(&mut self.history, history);
        result?;
        let Some(repair) = repair else {
            return Ok(None);
        };
        let Some((kept, original)) = repair.finish(&mut |_| mismatch.is_some()) else {
            return Ok(None);
        };
        let undo = original.undo.len().saturating_sub(kept.undo.len());
        let redo = original.redo.len().saturating_sub(kept.redo.len());
        self.commit_migration_history(kept, &edits);
        Ok(mismatch.or_else(|| {
            (undo != 0 || redo != 0).then_some(HistoryDropped::Mismatched { undo, redo })
        }))
    }

    fn migration_wires(&self, plan: &NodeMigration) -> Result<Vec<Connection>, MigrationError> {
        let mut targets = BTreeSet::new();
        for node in &plan.replace {
            if !self.exists(node.id) || !targets.insert(node.id) {
                return Err(MigrationError::Target(node.id));
            }
        }
        for (node, owner) in &plan.activate {
            if !self.is_removed(node.id)
                || !targets.insert(node.id)
                || owner.is_some_and(|owner| !self.has_owner(owner))
            {
                return Err(MigrationError::Target(node.id));
            }
        }
        let present = |id| self.exists(id) || targets.contains(&id);
        self.check_migration_layers(&plan.layers, present)?;
        let mut required: BTreeMap<_, _> = self
            .live_connections()
            .into_iter()
            .map(|wire| (wire.to, wire))
            .collect();
        for &wire in &plan.disconnect {
            if required.remove(&wire.to) != Some(wire) {
                return Err(MigrationError::Wire(wire));
            }
        }
        for &wire in &plan.connect {
            if !present(wire.from.node)
                || !present(wire.to.node)
                || required.insert(wire.to, wire).is_some()
            {
                return Err(MigrationError::Wire(wire));
            }
        }
        Ok(required.into_values().collect())
    }

    fn check_migration_ports(
        &self,
        built: &[(NodeId, Built)],
        required: &[Connection],
    ) -> Result<(), MigrationError> {
        let changed: BTreeMap<_, _> = built.iter().map(|(id, node)| (*id, &node.ports)).collect();
        let ports = |id: NodeId| changed.get(&id).copied().or_else(|| self.ports.get(id.0));
        for &wire in required {
            let from = ports(wire.from.node).and_then(|p| p.outputs.get(wire.from.port));
            let to = ports(wire.to.node).and_then(|p| p.inputs.get(wire.to.port));
            if from.is_none() || to.is_none() {
                return Err(MigrationError::Wire(wire));
            }
        }
        Ok(())
    }

    fn try_migration(
        &mut self,
        plan: &NodeMigration,
        built: Vec<(NodeId, Built)>,
        required: &[Connection],
    ) -> Result<(), MigrationError> {
        // Derivation can reach any inbox and port. Only the slots being replaced can lose
        // their instances and datasets. Move those out just before each replacement, so
        // earlier rewiring still sees the old nodes, as it will during replay.
        let ports = self.ports.clone();
        let inboxes = self.inboxes.clone();
        let dropped = self.dropped.clone();
        let revision = self.revision;
        let edits = self.edits.len();
        let mut slots = Vec::new();
        for &wire in &plan.disconnect {
            // An earlier disconnect may already have dropped it downstream.
            self.disconnect(wire.to);
        }
        for (id, candidate) in built {
            let recipe = self.recipe(id);
            slots.push(OldSlot::take(self, id));
            match recipe {
                Some(old) => self.replace_with(id, old, candidate),
                None => self.restore_with(id, candidate),
            }
        }
        if let Err(error) = self.require_wires(required) {
            for mut slot in slots {
                slot.swap(self);
            }
            self.ports = ports;
            self.inboxes = inboxes;
            self.dropped = dropped;
            self.revision = revision;
            self.edits.truncate(edits);
            return Err(error);
        }
        // Owners and scopes were checked before the builds. No node was removed.
        for (node, owner) in &plan.activate {
            self.put_owner(node.id, *owner);
        }
        self.apply_migration_layers(&plan.layers);
        Ok(())
    }

    fn check_migration_layers(
        &self,
        layers: &BTreeMap<Vec<u8>, Option<SettingsLayer>>,
        present: impl Fn(NodeId) -> bool,
    ) -> Result<(), MigrationError> {
        for (key, layer) in layers {
            let valid = match layer {
                Some(layer) => match layer.scope {
                    LayerScope::Node(id) => present(id),
                    LayerScope::Workspace
                    | LayerScope::Chart(_)
                    | LayerScope::Window(_)
                    | LayerScope::Series(_) => self.has_scope(layer.scope),
                },
                None => self.layer(key).is_some(),
            };
            if key.is_empty() || !valid {
                return Err(MigrationError::Layer(key.clone()));
            }
        }
        Ok(())
    }

    fn apply_migration_layers(&mut self, layers: &BTreeMap<Vec<u8>, Option<SettingsLayer>>) {
        for (key, layer) in layers {
            match layer {
                Some(layer) => {
                    self.put_layer(key.clone(), layer.clone());
                }
                None => {
                    self.remove_layer(key);
                }
            }
        }
    }

    fn require_wires(&mut self, required: &[Connection]) -> Result<(), MigrationError> {
        for at in in_wiring_order(required) {
            if let Some(&wire) = required.get(at)
                && !wiring::is_wired(&self.ports, wire)
            {
                self.connect_with(wire)
                    .map_err(|error| MigrationError::Connect(wire, error))?;
            }
        }
        for &wire in required {
            if !wiring::is_wired(&self.ports, wire) {
                return Err(MigrationError::Wire(wire));
            }
        }
        Ok(())
    }
}

struct OldSlot {
    id: NodeId,
    node: Option<Box<dyn Node>>,
    outputs: Vec<Option<OutputSlot>>,
    live: Vec<usize>,
    started: Option<crate::Timestamp>,
    read: crate::Licence,
    rng: crate::Rng,
}

impl OldSlot {
    fn take(graph: &mut Graph, id: NodeId) -> Self {
        let mut slot = Self {
            id,
            node: None,
            outputs: Vec::new(),
            live: Vec::new(),
            started: None,
            read: crate::Licence::default(),
            rng: crate::Rng::new(0),
        };
        slot.swap(graph);
        slot
    }

    // As in reset_slot, insert_slot gave every list an entry at this id.
    fn swap(&mut self, graph: &mut Graph) {
        let i = self.id.0;
        if let (Some(node), Some(outputs), Some(live), Some(started), Some(read), Some(rng)) = (
            graph.nodes.get_mut(i),
            graph.outputs.get_mut(i),
            graph.first_live_row.get_mut(i),
            graph.started_at.get_mut(i),
            graph.read.get_mut(i),
            graph.rngs.get_mut(i),
        ) {
            mem::swap(node, &mut self.node);
            mem::swap(outputs, &mut self.outputs);
            mem::swap(live, &mut self.live);
            mem::swap(started, &mut self.started);
            mem::swap(read, &mut self.read);
            mem::swap(rng, &mut self.rng);
        }
    }
}
