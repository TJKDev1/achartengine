//! Upgrade the saved graph before the factory builds nodes or starts the journal (ADR 0062).

use std::collections::BTreeMap;

use achart_abi::{Settings, SettingsCodec};
use achart_core::{
    HistoryDropped, NodeId, SavedEdit, SavedGraph, SavedHistory, SavedNode, SettingsLayer,
};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{
    Layer, LayerValues, MAX_LAYER_BYTES, PresetId, Resolved, WarningKind, resolve_for,
};

use super::{Host, LayerTarget, Subject, TargetScope, differences, layer_bytes, own_target};
use crate::LayerMigration;

struct SavedLayers<'a> {
    legacy: bool,
    layers: &'a BTreeMap<Vec<u8>, SettingsLayer>,
    shadowed: BTreeMap<NodeId, (Vec<u8>, SettingsLayer)>,
}

impl SavedLayers<'_> {
    fn stack<'a>(
        &'a self,
        node: &'a SavedNode,
        stack: &[LayerTarget],
        implicit: Option<&LayerTarget>,
    ) -> (Vec<Layer<'a>>, Option<usize>) {
        let mut saved = Vec::new();
        let mut own_index = None;
        for target in stack {
            if implicit == Some(target) {
                // In a modern file without an own layer, the description supplies its
                // values above inherited settings but below the node's variants.
                own_index = Some(saved.len());
                saved.push(Layer {
                    name: "",
                    version: node.description.settings_version,
                    values: &node.description.settings,
                });
            } else if let Some(layer) = self.layers.get(&target.key()) {
                saved.push(Layer {
                    name: "",
                    version: layer.version,
                    values: &layer.values,
                });
            }
        }
        (saved, own_index)
    }
}

impl Host {
    /// Core checks the versions in saved descriptions. Only the host knows which plugin
    /// a layer key names, including a rule no live node uses.
    pub(crate) fn check_layer_history(&self, graph: &mut SavedGraph) -> Option<HistoryDropped> {
        let reason = layer_history_mismatch(&graph.layers, &graph.history, |plugin| {
            Some(self.node_schema(plugin)?.version)
        })?;
        graph.history = SavedHistory::default();
        Some(reason)
    }

    pub(crate) fn migrate_workspace(
        &self,
        graph: &mut SavedGraph,
        legacy: bool,
    ) -> (Vec<LayerMigration>, Vec<NodeId>) {
        let mut changes = Vec::new();
        for (key, layer) in &mut graph.layers {
            if let Some(target) = LayerTarget::from_key(key, layer.scope)
                && let Some(schema) = self.node_schema(&target.plugin)
                && let Some(change) = upgrade_layer(schema, target, layer)
            {
                changes.push(change);
            }
        }
        let mut saved = SavedLayers {
            shadowed: BTreeMap::new(),
            legacy,
            layers: &graph.layers,
        };
        let mut rewritten = Vec::new();
        for node in &mut graph.nodes {
            let subject = Subject::Node(node.id);
            let owner = graph.owners.get(&node.id).copied();
            let plugin = &node.description.kind;
            let prefix = PresetId::prefix(plugin, node.id);
            let preset = graph
                .layers
                .range(prefix.clone()..)
                .take_while(|(key, _)| key.starts_with(&prefix))
                .filter(|(_, layer)| layer.scope == achart_core::LayerScope::Node(node.id))
                .find_map(|(key, _)| PresetId::from_key(key, plugin, node.id))
                .map(|id| TargetScope::Preset(node.id, Box::new(id)));
            let stack = Self::stack_targets(plugin, owner, Some(subject), preset, |id| {
                graph.charts.get(&id)
            });
            if let Some(schema) = self.node_schema(plugin)
                && refresh_description(schema, node, &stack, &mut saved, &mut changes).is_some()
            {
                rewritten.push(node.id);
            }
        }
        let mut seeded = BTreeMap::new();
        for (id, (key, layer)) in saved.shadowed {
            graph.layers.insert(key.clone(), layer);
            seeded.insert(id, key);
        }
        super::legacy::remove_before_change(&mut graph.history.undo, seeded.clone());
        super::legacy::remove_before_change(&mut graph.history.redo, seeded);
        (changes, rewritten)
    }

    // Series cache settings separately and carry no description version.
    fn node_schema(&self, plugin: &str) -> Option<&SettingsSchema> {
        self.plugins.get(plugin)?.schema.as_ref()
    }
}

// RemoveLayer carries no version, so read it from the layer before migration.
fn layer_history_mismatch(
    original_layers: &BTreeMap<Vec<u8>, SettingsLayer>,
    history: &SavedHistory,
    version_of: impl Fn(&str) -> Option<u32>,
) -> Option<HistoryDropped> {
    history
        .undo
        .iter()
        .chain(&history.redo)
        .flat_map(|step| &step.edits)
        .find_map(|edit| {
            let (key, layer) = if let SavedEdit::SetLayer { key, layer } = edit {
                (key, layer)
            } else if let SavedEdit::RemoveLayer { key } = edit {
                (key, original_layers.get(key)?)
            } else {
                return None;
            };
            let target = LayerTarget::from_key(key, layer.scope)?;
            let installed = version_of(&target.plugin)?;
            (layer.version != installed).then_some(HistoryDropped::SettingsVersion {
                kind: target.plugin,
                saved: layer.version,
                installed,
            })
        })
}

fn upgrade_layer(
    schema: &SettingsSchema,
    target: LayerTarget,
    layer: &mut SettingsLayer,
) -> Option<LayerMigration> {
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
    schema: &SettingsSchema,
    node: &mut SavedNode,
    stack: &[LayerTarget],
    source: &mut SavedLayers<'_>,
    changes: &mut Vec<LayerMigration>,
) -> Option<()> {
    let description = &node.description;
    let plugin = &description.kind;
    let from = description.settings_version;
    if from > schema.version || (source.legacy && from == schema.version) {
        return None;
    }
    let original = Settings::decode(&description.settings).ok()?;
    let own = own_target(plugin.clone(), Subject::Node(node.id));
    let implicit = match (source.legacy, source.layers.contains_key(&own.key())) {
        (_, true) => false,
        (false, false) => true,
        (true, false) => {
            // A legacy description too large to seed is still the only copy.
            layer_bytes(&differences(&original, &schema.defaults())).ok()?;
            false
        }
    };
    let (mut saved, own_index) = source.stack(node, stack, implicit.then_some(&own));
    let mut resolved = resolve_for(schema, &saved, Some(plugin));
    let mut hidden = None;
    if let Some(index) = own_index {
        let LayerValues::Applied(values) = &resolved.layer(index)?.values else {
            return None;
        };
        if differences(values, &resolved.settings)
            .iter()
            .next()
            .is_some()
        {
            // Match own_layer: fields already supplied by the stack must
            // keep following later edits to defaults and inherited rules.
            saved.remove(index);
            let below = resolve_for(schema, &saved, Some(plugin));
            hidden = layer_bytes(&differences(values, &below.settings)).ok()?;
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
    // The description will hold the active variant. Keep any values it hides
    // in a real own layer so switching symbols can restore them.
    if let Some(values) = hidden {
        let layer = SettingsLayer {
            scope: own.graph_scope(),
            version: schema.version,
            values,
        };
        source.shadowed.insert(node.id, (own.key(), layer));
    }
    if implicit && from < schema.version {
        changes.push(change(own, from, schema.version, resolved));
    }
    node.description.settings = bytes;
    node.description.settings_version = schema.version;
    Some(())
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
