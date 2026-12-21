//! Resolve one plugin against the graph that is running when compilation finishes.

use std::collections::BTreeMap;

use achart_core::{
    Graph, HistoryDropped, NodeError, NodeMigration, SavedHistory, SavedNode, SettingsLayer,
    Unbuilt,
};
use achart_host::settings_schema::SettingsSchema;

use super::{Host, LayerMigration, LayerTarget, SavedLayers, history_mismatch, upgrade_layer};

impl Host {
    pub(in crate::host) fn node_upgrade(
        &self,
        plugin: &str,
        schema: &SettingsSchema,
    ) -> Result<(NodeMigration, Vec<LayerMigration>), NodeError> {
        let mut plan = NodeMigration::default();
        let mut layers = self.upgrade_layers(plugin, schema.version, &mut plan);
        let mut changes = Vec::new();
        for (key, layer) in &mut layers {
            if layer.version < schema.version
                && let Some(target) = LayerTarget::from_key(key, layer.scope)
                && target.plugin == plugin
            {
                changes.push(
                    upgrade_layer(schema, target, layer).ok_or_else(|| NodeError {
                        message: format!("cannot migrate settings layer {key:?} of {plugin}"),
                    })?,
                );
            }
            if self.graph.layer(key) != Some(layer) {
                plan.layers.insert(key.clone(), Some(layer.clone()));
            }
        }
        let charts = self
            .graph
            .charts()
            .map(|(id, chart)| (id, chart.clone()))
            .collect();
        let mut saved = SavedLayers {
            legacy: false,
            charts: &charts,
            changes,
            layers: &layers,
            shadowed: BTreeMap::new(),
        };
        for (id, description) in self.graph.descriptions().filter(|(_, d)| d.kind == plugin) {
            plan.replace.push(SavedNode {
                id,
                description: description.clone(),
            });
        }
        let live = plan.replace.iter_mut().map(|node| {
            let owner = self.graph.owner(node.id);
            (node, owner)
        });
        for (node, owner) in
            live.chain(plan.activate.iter_mut().map(|(node, owner)| (node, *owner)))
        {
            saved
                .refresh_node(schema, node.id, owner, &mut node.description)
                .ok_or_else(|| NodeError {
                    message: format!("cannot resolve settings for {} of {plugin}", node.id),
                })?;
        }
        for (key, layer) in saved.shadowed.into_values() {
            plan.layers.insert(key, Some(layer));
        }
        Ok((plan, saved.changes))
    }

    fn upgrade_layers(
        &self,
        plugin: &str,
        version: u32,
        plan: &mut NodeMigration,
    ) -> BTreeMap<Vec<u8>, SettingsLayer> {
        let mut layers = BTreeMap::new();
        for (key, layer) in self.graph.layers() {
            if LayerTarget::from_key(key, layer.scope).is_some_and(|target| target.plugin == plugin)
            {
                layers.insert(key.to_vec(), layer.clone());
            }
        }
        for entry in self
            .unbuilt_nodes()
            .iter()
            .filter(|e| e.node.description.kind == plugin)
        {
            // Without the owner we cannot resolve inherited settings. Keep the saved
            // description and layers together for a later upgrade or workspace open.
            if entry.owner.is_some_and(|owner| !self.has_owner(owner))
                || entry.node.description.settings_version > version
                || entry
                    .layers
                    .iter()
                    .any(|(key, layer)| self.graph.layer(key).unwrap_or(layer).version > version)
            {
                continue;
            }
            plan.activate.push((entry.node.clone(), entry.owner));
            for (key, layer) in &entry.layers {
                // A rule set since open takes precedence over the reserved slot's copy.
                if self.graph.layer(key).is_none() {
                    layers.insert(key.clone(), layer.clone());
                }
            }
        }
        layers
    }

    pub(in crate::host) fn upgrade_history(
        graph: &Graph,
        history: &SavedHistory,
        unbuilt: &[Unbuilt],
        plugin: &str,
        version: u32,
    ) -> Option<HistoryDropped> {
        history_mismatch(
            |key| {
                graph
                    .layer(key)
                    .or_else(|| unbuilt.iter().find_map(|entry| entry.layers.get(key)))
            },
            history,
            |kind| (kind == plugin).then_some(version),
            |_| None,
        )
    }
}

#[cfg(test)]
mod tests;
