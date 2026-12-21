//! Upgrade the saved graph before the factory builds nodes or starts the journal (ADR 0062).

use std::collections::BTreeMap;

use achart_abi::{Settings, SettingsCodec};
use achart_core::{
    ChartId, ChartState, HistoryDropped, NodeId, SavedEdit, SavedGraph, SavedHistory, SavedSeries,
    SeriesId, SettingsLayer,
};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{
    Layer, LayerValues, MAX_LAYER_BYTES, PresetId, Resolved, WarningKind, resolve_for,
};

use super::{Host, LayerTarget, Subject, TargetScope, differences, layer_bytes, own_target};
use crate::LayerMigration;

struct Cache<'a> {
    subject: Subject,
    plugin: &'a str,
    version: u32,
    settings: &'a [u8],
}

struct SavedLayers<'a> {
    legacy: bool,
    layers: &'a BTreeMap<Vec<u8>, SettingsLayer>,
    shadowed: BTreeMap<Subject, (Vec<u8>, SettingsLayer)>,
}

impl SavedLayers<'_> {
    fn preset(&self, plugin: &str, node: NodeId) -> Option<TargetScope> {
        let prefix = PresetId::prefix(plugin, node);
        self.layers
            .range(prefix.clone()..)
            .take_while(|(key, _)| key.starts_with(&prefix))
            .filter(|(_, layer)| layer.scope == achart_core::LayerScope::Node(node))
            .find_map(|(key, _)| PresetId::from_key(key, plugin, node))
            .map(|id| TargetScope::Preset(node, Box::new(id)))
    }

    fn stack<'a>(
        &'a self,
        cache: &Cache<'a>,
        stack: &[LayerTarget],
        implicit: Option<&LayerTarget>,
    ) -> (Vec<Layer<'a>>, Option<usize>) {
        let mut saved = Vec::new();
        let mut own_index = None;
        for target in stack {
            if implicit == Some(target) {
                // In a modern file without an own layer, the cache supplies its
                // values above inherited settings but below its own variants.
                own_index = Some(saved.len());
                saved.push(Layer {
                    name: "",
                    version: cache.version,
                    values: cache.settings,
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
    /// Core checks node descriptions. The host knows the schemas of series and layers,
    /// including rules no live node or series uses.
    pub(crate) fn check_layer_history(&self, graph: &mut SavedGraph) -> Option<HistoryDropped> {
        let reason = history_mismatch(self, &graph.layers, &graph.history)?;
        graph.history = SavedHistory::default();
        Some(reason)
    }

    pub(crate) fn migrate_workspace(
        &self,
        graph: &mut SavedGraph,
        legacy: bool,
    ) -> (Vec<LayerMigration>, Vec<NodeId>, Vec<SeriesId>) {
        let mut changes = Vec::new();
        for (key, layer) in &mut graph.layers {
            if let Some(target) = LayerTarget::from_key(key, layer.scope)
                && let Ok(schema) = self.schema_of(&target.plugin)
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
            let preset = saved.preset(plugin, node.id);
            let stack = Self::stack_targets(plugin, owner, Some(subject), preset, |id| {
                graph.charts.get(&id)
            });
            let cache = Cache {
                subject,
                plugin,
                version: node.description.settings_version,
                settings: &node.description.settings,
            };
            if let Some(schema) = self.node_schema(plugin)
                && let Some(bytes) = refresh_cache(schema, &cache, &stack, &mut saved, &mut changes)
            {
                node.description.settings = bytes;
                node.description.settings_version = schema.version;
                rewritten.push(node.id);
            }
        }
        let rewritten_series =
            self.refresh_series(&mut graph.series, &graph.charts, &mut saved, &mut changes);
        let mut seeded = BTreeMap::new();
        for (id, (key, layer)) in saved.shadowed {
            graph.layers.insert(key.clone(), layer);
            seeded.insert(id, key);
        }
        super::legacy::remove_before_change(&mut graph.history.undo, seeded.clone());
        super::legacy::remove_before_change(&mut graph.history.redo, seeded);
        (changes, rewritten, rewritten_series)
    }

    fn refresh_series(
        &self,
        series: &mut [SavedSeries],
        charts: &BTreeMap<ChartId, ChartState>,
        saved: &mut SavedLayers<'_>,
        changes: &mut Vec<LayerMigration>,
    ) -> Vec<SeriesId> {
        let mut rewritten = Vec::new();
        for entry in series {
            let series = &mut entry.series;
            let plugin = &series.kind;
            let Some(version) = series.settings_version else {
                continue;
            };
            let Some(schema) = self.series_schema(plugin) else {
                continue;
            };
            let subject = Subject::Series(entry.id);
            let cache = Cache {
                subject,
                plugin,
                version,
                settings: &series.settings,
            };
            let stack = Self::stack_targets(plugin, series.owner, Some(subject), None, |id| {
                charts.get(&id)
            });
            if let Some(bytes) = refresh_cache(schema, &cache, &stack, saved, changes) {
                series.settings = bytes;
                series.settings_version = Some(schema.version);
                rewritten.push(entry.id);
            }
        }
        rewritten
    }

    fn series_schema(&self, plugin: &str) -> Option<&SettingsSchema> {
        self.series_kinds.get(plugin)?.schema()
    }

    fn node_schema(&self, plugin: &str) -> Option<&SettingsSchema> {
        self.plugins.get(plugin)?.schema.as_ref()
    }
}

// RemoveLayer carries no version, so read it from the layer before migration.
fn history_mismatch(
    host: &Host,
    original_layers: &BTreeMap<Vec<u8>, SettingsLayer>,
    history: &SavedHistory,
) -> Option<HistoryDropped> {
    history
        .undo
        .iter()
        .chain(&history.redo)
        .flat_map(|step| &step.edits)
        .find_map(|edit| {
            if let SavedEdit::AddSeries { series, .. } | SavedEdit::SetSeries { series, .. } = edit
            {
                let saved = series.settings_version?;
                let installed = host.series_schema(&series.kind)?.version;
                return (saved != installed).then(|| HistoryDropped::SettingsVersion {
                    kind: series.kind.clone(),
                    saved,
                    installed,
                });
            }
            let (key, layer) = if let SavedEdit::SetLayer { key, layer } = edit {
                (key, layer)
            } else if let SavedEdit::RemoveLayer { key } = edit {
                (key, original_layers.get(key)?)
            } else {
                return None;
            };
            let target = LayerTarget::from_key(key, layer.scope)?;
            let installed = host.schema_of(&target.plugin).ok()?.version;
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
    // Keep even an empty own layer: its absence would seed the stale cache again.
    let bytes = values.encode().ok()?;
    if bytes.len() > MAX_LAYER_BYTES {
        return None;
    }
    let from = layer.version;
    layer.version = schema.version;
    layer.values = bytes;
    Some(change(target, from, schema.version, resolved))
}

fn refresh_cache(
    schema: &SettingsSchema,
    cache: &Cache<'_>,
    stack: &[LayerTarget],
    source: &mut SavedLayers<'_>,
    changes: &mut Vec<LayerMigration>,
) -> Option<Vec<u8>> {
    let plugin = cache.plugin;
    let from = cache.version;
    if from > schema.version || (source.legacy && from == schema.version) {
        return None;
    }
    let original = Settings::decode(cache.settings).ok()?;
    let own = own_target(plugin.to_owned(), cache.subject);
    let implicit = match (source.legacy, source.layers.contains_key(&own.key())) {
        (_, true) => false,
        (false, false) => true,
        (true, false) => {
            // A legacy description too large to seed is still the only copy.
            layer_bytes(&differences(&original, &schema.defaults())).ok()?;
            false
        }
    };
    let (mut saved, own_index) = source.stack(cache, stack, implicit.then_some(&own));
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
        // With no own layer, rejected fields exist only in the cache. Keep
        // them for a plugin that can read them instead of silently deleting them.
        resolved.warnings.retain(|warning| warning.layer == index);
        if from == schema.version && !resolved.warnings.is_empty() {
            return None;
        }
    }
    let bytes = resolved.settings.encode().ok()?;
    if from == schema.version && bytes == cache.settings {
        return None;
    }
    // The cache will hold the active variant. Keep any values it hides
    // in a real own layer so switching symbols can restore them.
    if let Some(values) = hidden {
        let layer = SettingsLayer {
            scope: own.graph_scope(),
            version: schema.version,
            values,
        };
        source.shadowed.insert(cache.subject, (own.key(), layer));
    }
    if implicit && from < schema.version {
        changes.push(change(own, from, schema.version, resolved));
    }
    Some(bytes)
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
