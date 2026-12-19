//! Changing a loaded plugin's grants while the host runs, by building what runs it again
//! (ADR 0079).

use std::collections::BTreeSet;

use achart_core::{Graph, NodeError, NodeId, RestartError};
use achart_host::Grants;
use achart_host::manifest::Permission;

use super::Host;
use super::factory::{keep_links, node_error};
use crate::DesktopError;

/// What [`Host::set_approval`] started again with the plugin's new grants.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Regranted {
    /// The plugin's nodes built again from their descriptions, in id order, in one undo step.
    /// The nodes downstream of them start over too, as after [`Graph::restart`].
    pub restarted: Vec<NodeId>,
    /// The plugin's nodes that didn't start again, which the same undo step removes so that
    /// none runs on with the grants it had.
    pub removed: Vec<NotRestarted>,
    /// What happened to the plugin's catalog.
    pub catalog: CatalogRestart,
}

/// A node of the plugin that [`Host::set_approval`] couldn't build again, and removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotRestarted {
    /// The node, which is no longer in the graph.
    pub node: NodeId,
    /// Why it didn't start, such as an Init that needs a permission the user took away.
    pub error: RestartError,
}

/// What [`Host::set_approval`] did with the plugin's catalog.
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
    /// and restarts its open catalog with the settings it opened with
    /// ([`restart_catalog`](Self::restart_catalog)). Each instance holds the grants it started
    /// with, so a narrowed grant holds from the plugin's next host call, and the old instances
    /// go with their connections and event streams. A response to a request an old instance
    /// sent arrives after it is gone and reaches no instance: the call it answers fails, and
    /// so do the service requests the old instance held, once the last of its network
    /// requests has finished. The restarts are one undo step,
    /// labelled `Restart` and the plugin's name: an undo builds the nodes again with the grants
    /// they have then, since the grants aren't in the history. If the grants don't change,
    /// nothing starts again.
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
        let (restarted, removed) = self.restart_nodes_of(plugin, label);
        let catalog = match self.restart_catalog(plugin) {
            Ok(true) => CatalogRestart::Restarted,
            Ok(false) => CatalogRestart::NotOpen,
            Err(error) => CatalogRestart::Failed(node_error(error)),
        };
        Ok(Regranted {
            restarted,
            removed,
            catalog,
        })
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
            if covered.contains(&node) {
                continue;
            }
            match self.restart(node) {
                Ok(()) => covered.extend(downstream(&self.graph, node)),
                Err(error) => removed.push(NotRestarted { node, error }),
            }
        }
        for failed in &removed {
            let _removed = self.graph.remove(failed.node);
        }
        keep_links(&mut self.links, Vec::new());
        self.graph.end_group();
        let restarted = nodes
            .into_iter()
            .filter(|node| removed.iter().all(|failed| failed.node != *node))
            .collect();
        (restarted, removed)
    }
}

/// `nodes` with those no other of them reaches first, then the rest, each part in id order.
/// Nodes on a cycle reach each other, so they all come in the second part.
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

/// `node` and every node its outputs feed, directly or through others.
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
                .filter(|connection| connection.from.node == next)
                .map(|connection| connection.to.node),
        );
    }
    seen
}

#[cfg(test)]
mod tests;
