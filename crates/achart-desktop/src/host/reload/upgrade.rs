//! Publish a settings upgrade only after the graph accepts all its nodes and wires.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use achart_core::{
    ConnectError, Connection, Edge, Graph, InputPort, MigrationError, Node, NodeDescription,
    NodeError, NodeFactory, NodeId, NodeMigration, Unconnected,
};

use achart_host::Trial;

use super::{
    DesktopError, Host, Loaded, ReadPlugin, ReloadRefused, Reloaded, Role, settings_version,
};
use crate::host::wires::{candidates, same_kind};

#[cfg(test)]
mod tests;

impl Host {
    pub(super) fn check_upgrade(
        &self,
        loaded: &Loaded,
        read: &ReadPlugin,
    ) -> Result<bool, DesktopError> {
        let old = settings_version(loaded.schema.as_ref());
        let new = settings_version(read.schema.as_ref());
        let incompatible = ReloadRefused::SettingsVersion { loaded: old, new };
        match new.cmp(&old) {
            Ordering::Equal => return Ok(false),
            Ordering::Less => return Err(DesktopError::Reload(incompatible)),
            Ordering::Greater => {}
        }
        let id = &read.manifest.id;
        let node_only = loaded
            .manifest
            .roles
            .iter()
            .chain(&read.manifest.roles)
            .all(|role| matches!(role, Role::Compute | Role::Sink | Role::Panel));
        if !node_only
            || self.series_kinds.contains_key(id)
            || self
                .graph
                .series_in_order()
                .any(|(_, series)| series.kind == *id)
            || self.drawings.plugins.contains_key(id)
        {
            return Err(DesktopError::Reload(incompatible));
        }
        if self.catalogs.contains_key(id) || self.palettes.contains_key(id) {
            return Err(DesktopError::Reload(ReloadRefused::OpenInstances));
        }
        Ok(true)
    }

    pub(in crate::host) fn upgrade_nodes(
        &mut self,
        candidate: Loaded,
    ) -> Result<Reloaded, DesktopError> {
        let plugin = &candidate.manifest.id;
        let schema = candidate
            .schema
            .as_ref()
            .ok_or_else(|| DesktopError::NotANode(plugin.clone()))?;
        let version = schema.version;
        let (mut plan, migrated_layers) = self.node_upgrade(plugin, schema)?;
        let mut report = Reloaded {
            activated: plan.activate.iter().map(|(node, _)| node.id).collect(),
            migrated_layers,
            ..Reloaded::default()
        };
        report.restarted.restarted = plan.replace.iter().map(|node| node.id).collect();
        let staged = self
            .stage_plugin(
                candidate,
                Some(Trial::NewBuild),
                |id, graph, factory, pending| {
                    let mut ready = Prepared::build_nodes(&plan, factory)?;
                    let restored = ready.plan_wires(graph, &mut plan, pending.unconnected())?;
                    let views = ready.views_to_empty(graph, &plan);
                    report.history_dropped =
                        graph.migrate_nodes(&plan, &mut ready, |original, history| {
                            Self::upgrade_history(original, history, pending.unbuilt(), id, version)
                        })?;
                    for input in views {
                        graph.disconnect_view(input);
                    }
                    let (nodes, wires) = pending.parts_mut();
                    let activated: BTreeSet<_> = report.activated.iter().copied().collect();
                    nodes.retain(|entry| !activated.contains(&entry.node.id));
                    wires.retain(|entry| !restored.contains(&entry.connection));
                    Ok::<_, MigrationError>(())
                },
            )
            .map_err(DesktopError::Migration)?;
        // A saved layer can return through history. Remember losses under both schemas.
        self.remember_workspace_losses(&staged.candidate.manifest.id);
        self.workspace_file.record_upgrade(&report.migrated_layers);
        self.register_plugin(&staged.candidate);
        self.logs.forget_stops(&staged.candidate.manifest.id);
        let id = self.publish_plugin(staged);
        self.remember_workspace_losses(&id);
        Ok(report)
    }
}

// Init supplies the port schemas. Give migrate_nodes those same instances, including
// their links, instead of running Init a second time after choosing ports.
struct Prepared<'a> {
    nodes: BTreeMap<NodeId, Box<dyn Node>>,
    versions: &'a dyn NodeFactory,
}

impl<'a> Prepared<'a> {
    fn build_nodes(
        plan: &NodeMigration,
        factory: &'a mut dyn NodeFactory,
    ) -> Result<Self, MigrationError> {
        let mut nodes = BTreeMap::new();
        for node in plan
            .replace
            .iter()
            .chain(plan.activate.iter().map(|(node, _)| node))
        {
            let built = factory
                .build(node.id, &node.description)
                .map_err(|error| MigrationError::Build(node.id, error))?;
            nodes.insert(node.id, built);
        }
        Ok(Self {
            nodes,
            versions: factory,
        })
    }

    fn plan_wires(
        &self,
        graph: &Graph,
        plan: &mut NodeMigration,
        pending: &[Unconnected],
    ) -> Result<BTreeSet<Connection>, MigrationError> {
        for node in &plan.replace {
            for wire in graph
                .connections(node.id)
                .into_iter()
                .filter(|w| w.from.node == node.id && w.edge.is_users())
            {
                let replacement = self.rewire(graph, wire)?;
                if replacement != wire {
                    plan.disconnect.push(wire);
                    plan.connect.push(replacement);
                }
            }
        }
        let restored = self.pending_wires(graph, pending);
        for &wire in &restored {
            plan.connect.push(self.rewire(graph, wire)?);
        }
        Ok(restored)
    }

    /// The inputs that a view wire feeds from an output that has another number in the new build.
    /// The plan has only the user's wires, and the app connects these again, so until then they
    /// are empty rather than show another output.
    fn views_to_empty(&self, graph: &Graph, plan: &NodeMigration) -> Vec<InputPort> {
        plan.replace
            .iter()
            .flat_map(|node| graph.connections(node.id))
            .filter(|wire| !wire.edge.is_users() && self.rewire(graph, *wire) != Ok(*wire))
            .map(|wire| wire.to)
            .collect()
    }

    fn pending_wires(&self, graph: &Graph, pending: &[Unconnected]) -> BTreeSet<Connection> {
        let present = |id| self.nodes.contains_key(&id) || graph.description(id).is_some();
        let mut waiting = BTreeMap::<_, Vec<_>>::new();
        for entry in pending {
            let wire = entry.connection;
            if !present(wire.from.node)
                || !present(wire.to.node)
                || graph
                    .connections(wire.to.node)
                    .iter()
                    .any(|live| live.to == wire.to && live.edge.is_users())
            {
                continue;
            }
            if self.nodes.contains_key(&wire.to.node) {
                waiting.entry(wire.to.node).or_default().push(wire);
            } else if self.nodes.contains_key(&wire.from.node)
                || matches!(entry.error, ConnectError::Mismatch { .. })
            {
                waiting.entry(wire.from.node).or_default().push(wire);
            }
        }
        let mut affected: BTreeSet<_> = self.nodes.keys().copied().collect();
        let mut restored = BTreeSet::new();
        let mut visit: Vec<_> = affected.iter().copied().collect();
        // A missing upstream can also have left a derived output between two live
        // nodes too narrow. Follow only forward edges, which carry derived schemas.
        while let Some(node) = visit.pop() {
            if waiting.is_empty() {
                break;
            }
            let outgoing = graph
                .connections(node)
                .into_iter()
                .filter(|w| w.from.node == node);
            let retry = waiting.remove(&node).unwrap_or_default();
            restored.extend(retry.iter().copied());
            for wire in outgoing.chain(retry) {
                if wire.edge == Edge::Forward && affected.insert(wire.to.node) {
                    visit.push(wire.to.node);
                }
            }
        }
        restored
    }

    fn rewire(&self, graph: &Graph, wire: Connection) -> Result<Connection, MigrationError> {
        let source = wire.from.node;
        let Some(node) = self.nodes.get(&source) else {
            return Ok(wire);
        };
        let Some(old) = graph
            .outputs(source)
            .and_then(|schemas| schemas.get(wire.from.port))
        else {
            // A reserved slot has no old schemas. Its saved port is the only identity.
            return Ok(wire);
        };
        let outputs = node.outputs();
        let ports = same_kind(wire.from.port, old, &outputs);
        let staged = self.nodes.get(&wire.to.node).map(|node| node.inputs());
        let inputs = staged
            .as_deref()
            .or_else(|| graph.inputs(wire.to.node))
            .ok_or(MigrationError::Wire(wire))?;
        let choices = candidates(wire.edge, (source, &outputs), &ports, (wire.to, inputs));
        if let Some(first) = choices.first() {
            return Ok(*first);
        }
        // A forward output may gain columns when the graph derives its schema.
        // The graph checks the final wire after connecting its inputs.
        let port = ports.first().ok_or(MigrationError::Wire(wire))?;
        Ok(Connection {
            from: source.output(*port),
            ..wire
        })
    }
}

impl NodeFactory for Prepared<'_> {
    fn build(&mut self, node: NodeId, _: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
        self.nodes.remove(&node).ok_or_else(|| NodeError {
            message: format!("no staged node for {node}"),
        })
    }

    fn settings_version(&self, kind: &str) -> Option<u32> {
        self.versions.settings_version(kind)
    }
}
