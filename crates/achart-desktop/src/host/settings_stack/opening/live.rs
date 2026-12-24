//! Resolve one plugin against the graph that is running when compilation finishes.

use std::collections::BTreeMap;

use achart_chart::{PreparedSeries, Problem};
use achart_core::{
    Graph, HistoryDropped, NodeError, NodeMigration, SavedHistory, SavedNode, SeriesId,
    SettingsLayer, Unbuilt,
};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{Runtime, StopRecord, Trial};
use achart_host_wasmtime::WasmtimeRuntime;

use crate::host::series::start_plugin;

use super::{
    Host, LayerMigration, LayerTarget, Refresh, SavedLayers, history_mismatch, upgrade_layer,
};

struct UpgradedLayers {
    edits: BTreeMap<Vec<u8>, Option<SettingsLayer>>,
    changes: Vec<LayerMigration>,
}

impl Host {
    pub(in crate::host) fn node_upgrade(
        &self,
        plugin: &str,
        schema: &SettingsSchema,
    ) -> Result<(NodeMigration, Vec<LayerMigration>), NodeError> {
        let mut plan = NodeMigration::default();
        let layers = self.upgrade_layers(plugin, schema.version, &mut plan);
        for (id, description) in self.graph.descriptions().filter(|(_, d)| d.kind == plugin) {
            plan.replace.push(SavedNode {
                id,
                description: description.clone(),
            });
        }
        let upgraded = self.resolve_upgrade(plugin, schema, layers, |saved| {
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
            Ok(())
        })?;
        plan.layers = upgraded.edits;
        Ok((plan, upgraded.changes))
    }

    /// Migrates the plugin's series. A reload passes its new `module` to bind replacements
    /// before committing. A load has no running series to protect and passes `None`: the
    /// next frame starts them, as after an open.
    pub(in crate::host) fn series_upgrade(
        &mut self,
        plugin: &str,
        schema: &SettingsSchema,
        module: Option<&<WasmtimeRuntime as Runtime>::Module>,
    ) -> Result<crate::Reloaded, crate::DesktopError> {
        let layers = self.plugin_layers(plugin);
        let mut prepared = Vec::new();
        let mut updates = BTreeMap::<SeriesId, _>::new();
        let upgraded = self.resolve_upgrade(plugin, schema, layers, |saved| {
            for (id, current) in self
                .graph
                .series_in_order()
                .filter(|(_, s)| s.kind == plugin)
            {
                // An older module cannot interpret a future cache, even to bind it.
                if current.settings_version.is_some_and(|v| v > schema.version) {
                    continue;
                }
                let refresh =
                    saved
                        .refresh_series(schema, id, current)
                        .ok_or_else(|| NodeError {
                            message: format!(
                                "cannot resolve settings for series {id:?} of {plugin}"
                            ),
                        })?;
                let settings = match refresh {
                    Refresh::Rewritten(bytes) => updates.entry(id).or_insert(bytes),
                    Refresh::Unchanged => &current.settings,
                };
                if let Some(module) = module {
                    prepared.push(self.prepare_series((id, plugin), settings, module)?);
                }
            }
            Ok(())
        })?;
        let history_dropped = self
            .graph
            .migrate_series(
                schema.version,
                |id| updates.remove(&id),
                &upgraded.edits,
                |graph, history| {
                    history_mismatch(
                        |key| graph.layer(key),
                        history,
                        |kind| (kind == plugin).then_some(schema.version),
                        |kind| (kind == plugin).then_some(schema),
                    )
                },
            )
            .map_err(crate::DesktopError::Migration)?;
        // Drop even instances with newer saved settings. They have no prepared
        // replacement, so the next frame tries their untouched bytes on the new module.
        self.series.drop_kind(plugin);
        for (replacement, record) in prepared {
            replacement.install(&mut self.graph, &mut self.series);
            record.end_trial();
        }
        Ok(crate::Reloaded {
            migrated_layers: upgraded.changes,
            history_dropped,
            ..crate::Reloaded::default()
        })
    }

    fn prepare_series(
        &self,
        (id, plugin): (SeriesId, &str),
        settings: &[u8],
        module: &<WasmtimeRuntime as Runtime>::Module,
    ) -> Result<(PreparedSeries, StopRecord), NodeError> {
        let record = self
            .logs
            .written_by(plugin)
            .on_trial(Trial::NewBuild)
            .stop_record();
        start_plugin(&self.runtime, module, plugin, record.clone())
            .map_err(Problem::Start)
            .and_then(|instance| PreparedSeries::bind(&self.graph, id, settings, instance))
            .map(|prepared| (prepared, record))
            .map_err(|problem| NodeError {
                message: format!("series {id:?} of {plugin}: {problem}"),
            })
    }

    fn resolve_upgrade(
        &self,
        plugin: &str,
        schema: &SettingsSchema,
        mut layers: BTreeMap<Vec<u8>, SettingsLayer>,
        refresh: impl FnOnce(&mut SavedLayers<'_>) -> Result<(), NodeError>,
    ) -> Result<UpgradedLayers, NodeError> {
        let mut edits = BTreeMap::new();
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
                edits.insert(key.clone(), Some(layer.clone()));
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
        refresh(&mut saved)?;
        for (key, layer) in saved.shadowed.into_values() {
            edits.insert(key, Some(layer));
        }
        Ok(UpgradedLayers {
            edits,
            changes: saved.changes,
        })
    }

    fn plugin_layers(&self, plugin: &str) -> BTreeMap<Vec<u8>, SettingsLayer> {
        let mut layers = BTreeMap::new();
        for (key, layer) in self.graph.layers() {
            if LayerTarget::from_key(key, layer.scope).is_some_and(|target| target.plugin == plugin)
            {
                layers.insert(key.to_vec(), layer.clone());
            }
        }
        layers
    }

    fn upgrade_layers(
        &self,
        plugin: &str,
        version: u32,
        plan: &mut NodeMigration,
    ) -> BTreeMap<Vec<u8>, SettingsLayer> {
        let mut layers = self.plugin_layers(plugin);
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
