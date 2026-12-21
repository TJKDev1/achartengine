//! Upgrade the saved graph before the factory builds nodes or starts the journal (ADR 0062).

use achart_abi::{Settings, SettingsCodec};
use achart_core::{
    HistoryDropped, NodeId, SavedEdit, SavedGraph, SavedHistory, SavedNode, SettingsLayer,
};
use achart_host::{Layer, LayerValues, MAX_LAYER_BYTES, Resolved, WarningKind, resolve_for};

use super::{Host, LayerTarget, Subject, own_target};
use crate::LayerMigration;

struct SavedLayers<'a> {
    format: u64,
    layers: &'a std::collections::BTreeMap<Vec<u8>, SettingsLayer>,
}

impl Host {
    /// Core checks the versions in saved descriptions. Only the host knows which plugin
    /// a layer key names, including a rule no live node uses.
    pub(crate) fn check_layer_history(&self, graph: &mut SavedGraph) -> Option<HistoryDropped> {
        let history = &graph.history;
        let reason = history
            .undo
            .iter()
            .chain(&history.redo)
            .flat_map(|step| &step.edits)
            .find_map(|edit| {
                let (key, layer) = if let SavedEdit::SetLayer { key, layer } = edit {
                    (key, layer)
                } else if let SavedEdit::RemoveLayer { key } = edit {
                    (key, graph.layers.get(key)?)
                } else {
                    return None;
                };
                let target = LayerTarget::from_key(key, layer.scope)?;
                let installed = self.schema_of(&target.plugin).ok()?.version;
                (layer.version != installed).then_some(HistoryDropped::SettingsVersion {
                    kind: target.plugin,
                    saved: layer.version,
                    installed,
                })
            })?;
        graph.history = SavedHistory::default();
        Some(reason)
    }

    pub(crate) fn migrate_workspace(
        &self,
        graph: &mut SavedGraph,
        format: u64,
    ) -> (Vec<LayerMigration>, Vec<NodeId>) {
        let mut changes = Vec::new();
        for (key, layer) in &mut graph.layers {
            if let Some(target) = LayerTarget::from_key(key, layer.scope)
                && let Some(change) = self.upgrade_layer(target, layer)
            {
                changes.push(change);
            }
        }
        let saved = SavedLayers {
            format,
            layers: &graph.layers,
        };
        let mut rewritten = Vec::new();
        for node in &mut graph.nodes {
            let subject = Subject::Node(node.id);
            let owner = graph.owners.get(&node.id).copied();
            let stack = Self::stack_targets(&node.description.kind, owner, Some(subject), |id| {
                graph.charts.get(&id)
            });
            if self
                .refresh_description(node, &stack, &saved, &mut changes)
                .is_some()
            {
                rewritten.push(node.id);
            }
        }
        (changes, rewritten)
    }

    fn upgrade_layer(
        &self,
        target: LayerTarget,
        layer: &mut SettingsLayer,
    ) -> Option<LayerMigration> {
        let schema = self.schema_of(&target.plugin).ok()?;
        if layer.version >= schema.version {
            return None;
        }
        let resolved = target.resolve_layer(schema, layer);
        let LayerValues::Applied(values) = &resolved.layer(0)?.values else {
            return None;
        };
        // Keep even an empty own layer: its absence would seed the stale description again.
        let bytes = values.encode().ok()?;
        if bytes.len() > MAX_LAYER_BYTES {
            return None;
        }
        let from = layer.version;
        layer.version = schema.version;
        layer.values = bytes;
        Some(change(target, from, schema.version, resolved))
    }

    fn refresh_description(
        &self,
        node: &mut SavedNode,
        stack: &[LayerTarget],
        source: &SavedLayers<'_>,
        changes: &mut Vec<LayerMigration>,
    ) -> Option<()> {
        let description = &mut node.description;
        let plugin = &description.kind;
        let schema = self.plugins.get(plugin)?.schema.as_ref()?;
        let from = description.settings_version;
        if from > schema.version || (source.format < 6 && from == schema.version) {
            return None;
        }
        Settings::decode(&description.settings).ok()?;
        let own = own_target(plugin.clone(), Subject::Node(node.id));
        let implicit = source.format >= 6 && !source.layers.contains_key(&own.key());
        let mut saved = Vec::new();
        let mut own_index = None;
        for target in stack {
            if implicit && target == &own {
                // In a modern file without an own layer, the description supplies its
                // values above inherited settings but below the node's variants.
                own_index = Some(saved.len());
                saved.push(Layer {
                    name: "",
                    version: from,
                    values: &description.settings,
                });
            } else if let Some(layer) = source.layers.get(&target.key()) {
                saved.push(Layer {
                    name: "",
                    version: layer.version,
                    values: &layer.values,
                });
            }
        }
        let mut resolved = resolve_for(schema, &saved, Some(plugin));
        if let Some(index) = own_index {
            if !matches!(resolved.layer(index)?.values, LayerValues::Applied(_)) {
                return None;
            }
            // With no own layer, rejected fields exist only in the description. Keep
            // them for a plugin that can read them instead of silently deleting them.
            resolved.warnings.retain(|warning| warning.layer == index);
            if from == schema.version && !resolved.warnings.is_empty() {
                return None;
            }
        }
        let bytes = resolved.settings.encode().ok()?;
        if from == schema.version && bytes == description.settings {
            return None;
        }
        if implicit && from < schema.version {
            changes.push(change(own, from, schema.version, resolved));
        }
        description.settings = bytes;
        description.settings_version = schema.version;
        Some(())
    }
}

fn change(target: LayerTarget, from: u32, to: u32, resolved: Resolved) -> LayerMigration {
    let dropped = resolved
        .warnings
        .into_iter()
        .filter_map(|warning| {
            if let WarningKind::Dropped(value) = warning.kind {
                Some(value)
            } else {
                None
            }
        })
        .collect();
    LayerMigration {
        target,
        from,
        to,
        dropped,
    }
}
