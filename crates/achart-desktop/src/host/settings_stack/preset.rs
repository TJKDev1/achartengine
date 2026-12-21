//! A node follows one copy, even if its file changes or disappears.

use achart_abi::Settings;
use achart_core::{LayerScope, NodeId, SettingsLayer};
use achart_host::{LayerValues, PresetId};

use super::{
    Host, LayerTarget, Pending, StackError, Subject, TargetScope, Variant, encoded, layer_bytes,
    own_target,
};

impl Host {
    /// The preset this node follows, including when its source is no longer available.
    #[must_use]
    pub fn followed_preset(&self, node: NodeId) -> Option<PresetId> {
        let plugin = &self.graph.description(node)?.kind;
        self.preset_ids(plugin, node).next()
    }

    fn preset_ids<'a>(
        &'a self,
        plugin: &'a str,
        node: NodeId,
    ) -> impl Iterator<Item = PresetId> + 'a {
        self.graph
            .layers()
            .filter(move |(_, layer)| layer.scope == LayerScope::Node(node))
            .filter_map(move |(key, _)| PresetId::from_key(key, plugin, node))
    }

    pub(super) fn preset_scope(
        &self,
        plugin: &str,
        node: NodeId,
        pending: &Pending,
    ) -> Option<TargetScope> {
        let prefix = PresetId::prefix(plugin, node);
        let picked = pending
            .layers
            .range(prefix.clone()..)
            .take_while(|(key, _)| key.starts_with(&prefix))
            .find_map(|(key, layer)| {
                layer
                    .as_ref()
                    .and_then(|_| PresetId::from_key(key, plugin, node))
            });
        let kept = || {
            self.preset_ids(plugin, node)
                .find(|id| !pending.layers.contains_key(&id.key(plugin, node)))
        };
        picked
            .or_else(kept)
            .map(|id| TargetScope::Preset(node, Box::new(id)))
    }

    pub(crate) fn refresh_preset(
        &mut self,
        plugin: &str,
        id: &PresetId,
        values: &Settings,
    ) -> Result<(), StackError> {
        let schema = self.schema_of(plugin)?;
        let bytes = preset_bytes(values)?;
        let mut pending = Pending::default();
        let mut subjects = Vec::new();
        for (node, desc) in self.graph.descriptions() {
            if desc.kind != plugin || self.followed_preset(node).as_ref() != Some(id) {
                continue;
            }
            let target = LayerTarget {
                plugin: plugin.into(),
                scope: TargetScope::Preset(node, Box::new(id.clone())),
                variant: Variant::All,
            };
            if !matches!(
                self.layer_values(schema, &target),
                Some(LayerValues::Applied(_))
            ) {
                return Err(StackError::Unwritable(target));
            }
            let layer = SettingsLayer {
                scope: LayerScope::Node(node),
                version: schema.version,
                values: bytes.clone(),
            };
            pending.layers.insert(target.key(), Some(layer));
            subjects.push(Subject::Node(node));
        }
        self.commit_preset(pending, subjects)
    }

    pub(crate) fn apply_preset(
        &mut self,
        node: NodeId,
        id: &PresetId,
        values: &Settings,
    ) -> Result<(), StackError> {
        let subject = Subject::Node(node);
        let (plugin, _) = self.subject_of(subject, &Pending::default())?;
        let schema = self.schema_of(&plugin)?;
        let own = own_target(plugin.clone(), subject);
        let current = match self.layer_values(schema, &own) {
            Some(LayerValues::Applied(settings)) => settings,
            Some(LayerValues::Newer(_) | LayerValues::Unreadable) => {
                return Err(StackError::Unwritable(own));
            }
            None => Settings::new(),
        };
        let kept = current
            .iter()
            .filter(|(name, _)| values.get(name).is_none())
            .fold(Settings::new(), |settings, (name, value)| {
                settings.with(name, value.clone())
            });
        let layer = |bytes| SettingsLayer {
            scope: LayerScope::Node(node),
            version: schema.version,
            values: bytes,
        };
        let mut pending = Pending::default();
        for old in self.preset_ids(&plugin, node) {
            let target = LayerTarget {
                plugin: plugin.clone(),
                scope: TargetScope::Preset(node, Box::new(old)),
                variant: Variant::All,
            };
            if !matches!(
                self.layer_values(schema, &target),
                Some(LayerValues::Applied(_))
            ) {
                return Err(StackError::Unwritable(target));
            }
            pending.layers.insert(target.key(), None);
        }
        pending
            .layers
            .insert(id.key(&plugin, node), Some(layer(preset_bytes(values)?)));
        pending
            .layers
            .insert(own.key(), layer_bytes(&kept)?.map(layer));
        self.commit_preset(pending, vec![subject])
    }

    fn commit_preset(
        &mut self,
        pending: Pending,
        subjects: Vec<Subject>,
    ) -> Result<(), StackError> {
        let edits = pending.layers.clone();
        let plan = self.plan(pending, subjects)?;
        self.apply(plan, |graph| {
            for (key, change) in edits {
                if let Some(layer) = change {
                    graph.set_layer(key, layer).map_err(StackError::Layer)?;
                } else {
                    drop(graph.remove_layer(&key));
                }
            }
            Ok(())
        })
    }
}

// An empty built-in still has a name, so it needs a layer too.
fn preset_bytes(values: &Settings) -> Result<Vec<u8>, StackError> {
    match layer_bytes(values)? {
        Some(bytes) => Ok(bytes),
        None => encoded(values),
    }
}
