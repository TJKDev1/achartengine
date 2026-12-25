//! Changing a loaded plugin's grants while the host runs, by building what runs it again
//! (ADR 0079).

use std::collections::BTreeSet;

use achart_core::{Graph, NodeError, NodeId, RestartError};
use achart_host::Grants;
use achart_host::manifest::Permission;

use super::Host;
use super::factory::node_error;
use crate::DesktopError;

/// The result of applying a plugin's new grants with [`Host::set_approval`], or of starting its
/// nodes and catalog again on a new module after a reload ([`Reloaded`](crate::Reloaded)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Regranted {
    /// The plugin's nodes built again from their descriptions, in id order, in one undo step.
    /// The nodes downstream of them start over too, as after [`Graph::restart`].
    pub restarted: Vec<NodeId>,
    /// The plugin's nodes that didn't start again, which the same undo step removes so that
    /// none runs on with the grants or the module it had. A node of the plugin is also removed
    /// when a node of another plugin downstream of it doesn't start again.
    pub removed: Vec<NotRestarted>,
    /// What happened to the plugin's catalog.
    pub catalog: CatalogRestart,
    /// What happened to the plugin's palette instance, which the variants of
    /// [`CatalogRestart`] say as for its catalog.
    pub palette: CatalogRestart,
}

/// A node of the plugin that [`Host::set_approval`] or a reload couldn't build again, and
/// removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotRestarted {
    /// The node, which is no longer in the graph.
    pub node: NodeId,
    /// Why it didn't start, such as an Init that needs a permission the user took away.
    pub error: RestartError,
}

/// What [`Host::set_approval`] or a reload did with the plugin's catalog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CatalogRestart {
    /// No catalog of the plugin was open, or the grants didn't change.
    #[default]
    NotOpen,
    /// The open catalog started again with the new grants. The requests the old one held
    /// fail, and the app asks the new one for the query's first page again.
    Restarted,
    /// The catalog didn't start again, for this reason, and is closed.
    Failed(NodeError),
}

impl Host {
    /// Runs the loaded plugin `plugin` with `approved` from now on, the permissions the user
    /// approved in a review (ADR 0059). The app passes the approval it saved with
    /// [`PluginFolder::set_approval`](crate::PluginFolder::set_approval), so a permission
    /// that widens the grants is one the user has just allowed.
    ///
    /// If the grants change, the host builds the plugin's nodes again from their descriptions
    /// and restarts its open catalog and its running palette instance with the settings they
    /// started with ([`restart_catalog`](Self::restart_catalog)). Its quotes and its price feeds
    /// stop, and start again in the next [`step`](Self::step). Each instance holds the
    /// grants it started with, so a narrowed grant holds from the plugin's next host call, and
    /// the old instances go with their connections and event streams. A response to a request
    /// an old instance sent arrives after it is gone and reaches no instance: the call it
    /// answers fails, and so do the service requests the old instance held, once the last of
    /// its network requests has finished. The restarts are one undo step, labelled `Restart`
    /// and the plugin's name: an undo builds the nodes again with the grants
    /// they have then, since the grants aren't in the history. During a
    /// [repair](achart_core::Graph::begin_repair) the restarts leave no undo step, as every
    /// edit of a repair. If the grants don't change, nothing starts again.
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`] if no plugin with that id is loaded. The host is then
    /// unchanged.
    pub fn set_approval(
        &mut self,
        plugin: &str,
        approved: &[Permission],
    ) -> Result<Regranted, DesktopError> {
        let loaded = self
            .plugins
            .get_mut(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        let before = Grants::new(&loaded.manifest, &loaded.approved);
        loaded.approved = approved.to_vec();
        if Grants::new(&loaded.manifest, approved) == before {
            return Ok(Regranted::default());
        }
        let label = format!("Restart {}", loaded.manifest.display_name());
        self.refit_feeds_of(plugin);
        Ok(self.restart_plugin(plugin, label))
    }

    /// Builds the nodes of `plugin` again in one undo step labelled `label`, removing those
    /// that fail, and restarts its open catalog and running palette instance, as [`set_approval`](Self::set_approval) does
    /// when the grants change and a reload does with the new module.
    pub(super) fn restart_plugin(&mut self, plugin: &str, label: String) -> Regranted {
        let (restarted, removed) = self.restart_nodes_of(plugin, label);
        self.stop_quotes(plugin);
        let catalog = match self.restart_catalog(plugin) {
            Ok(true) => CatalogRestart::Restarted,
            Ok(false) => CatalogRestart::NotOpen,
            Err(error) => CatalogRestart::Failed(node_error(error)),
        };
        let palette = match self.restart_palette(plugin) {
            Ok(true) => CatalogRestart::Restarted,
            Ok(false) => CatalogRestart::NotOpen,
            Err(error) => CatalogRestart::Failed(node_error(error)),
        };
        Regranted {
            restarted,
            removed,
            catalog,
            palette,
        }
    }

    /// Builds every node of `plugin` again in one undo step labelled `label`, and removes those
    /// that fail. Returns the nodes it built and those it removed.
    fn restart_nodes_of(
        &mut self,
        plugin: &str,
        label: String,
    ) -> (Vec<NodeId>, Vec<NotRestarted>) {
        let nodes: Vec<NodeId> = self
            .graph
            .descriptions()
            .filter(|(_, description)| description.kind == plugin)
            .map(|(node, _)| node)
            .collect();
        if nodes.is_empty() {
            return (Vec::new(), Vec::new());
        }
        self.graph.begin_group_with_label(label);
        // A restart builds the nodes downstream again too, so a node of the plugin that one
        // before it reaches is already built with the new grants.
        let mut covered = BTreeSet::new();
        let mut removed = Vec::new();
        for node in roots_first(&self.graph, &nodes) {
            // A node is gone if an earlier restart removed it.
            let pending = !covered.contains(&node) && self.graph.description(node).is_some();
            if pending && self.restart_or_remove(plugin, node, &mut removed) {
                covered.extend(downstream(&self.graph, node));
            }
        }
        self.links.keep(Vec::new());
        self.graph.end_group();
        let restarted = nodes
            .into_iter()
            .filter(|node| removed.iter().all(|failed| failed.node != *node))
            .collect();
        (restarted, removed)
    }

    /// Builds `node` and the nodes downstream of it again. A node of `plugin` that fails to
    /// build is removed and added to `removed`, and the restart tried again without it. A node
    /// of another plugin that fails is left as it is, and `node` is removed instead, so no node
    /// of `plugin` runs on with its old grants. Returns whether `node` started again.
    fn restart_or_remove(
        &mut self,
        plugin: &str,
        node: NodeId,
        removed: &mut Vec<NotRestarted>,
    ) -> bool {
        loop {
            let Err(error) = self.restart(node) else {
                return true;
            };
            let failed = match &error {
                RestartError::NoSuchNode { node: failed }
                | RestartError::Build { node: failed, .. }
                | RestartError::OtherPorts { node: failed } => *failed,
            };
            let ours = self
                .graph
                .description(failed)
                .is_some_and(|description| description.kind == plugin);
            let failed = if ours { failed } else { node };
            let _removed = self.graph.remove(failed);
            removed.push(NotRestarted {
                node: failed,
                error,
            });
            // Each turn removes a node, so the loop ends.
            if failed == node {
                return false;
            }
        }
    }
}

/// `nodes` ordered so that those no other node of the list reaches come first, each part in id
/// order. Nodes on a cycle reach each other, so they come after those roots.
fn roots_first(graph: &Graph, nodes: &[NodeId]) -> Vec<NodeId> {
    let reached: BTreeSet<NodeId> = nodes
        .iter()
        .flat_map(|&node| {
            let mut below = downstream(graph, node);
            below.remove(&node);
            below
        })
        .collect();
    let (inner, roots): (Vec<NodeId>, Vec<NodeId>) =
        nodes.iter().partition(|node| reached.contains(node));
    roots.into_iter().chain(inner).collect()
}

/// `node` and every node a restart of it builds again: those its outputs feed, directly or through
/// others, over the user's wires.
fn downstream(graph: &Graph, node: NodeId) -> BTreeSet<NodeId> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![node];
    while let Some(next) = pending.pop() {
        if !seen.insert(next) {
            continue;
        }
        pending.extend(
            graph
                .connections(next)
                .into_iter()
                .filter(|wire| wire.from.node == next && wire.edge.is_users())
                .map(|connection| connection.to.node),
        );
    }
    seen
}

#[cfg(test)]
mod tests;
