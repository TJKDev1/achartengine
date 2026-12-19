//! The workspace's copies of your defaults that differ from the preferences file, and updating
//! one to the file's values (ADR 0062, #329). A workspace keeps the copy it took, so another
//! workspace's edits of your defaults, or a file edited by hand, leave it behind; the app lists
//! those on open and offers the update.

use std::collections::BTreeMap;

use achart_core::SettingsLayer;
use achart_host::settings_schema::SettingsSchema;
use achart_host::{Layer, LayerValues, resolve_for};

use super::entry::defaults_layers;
use super::{
    LayerTarget, Pending, StackError, TargetScope, Variant, YourDefaults, defaults_prefix,
};
use crate::host::Host;

impl Host {
    /// The loaded plugins, by id, whose copy of your defaults in the workspace differs from the
    /// one the host's preferences hold, for the app to offer to update with
    /// [`update_defaults_copy`](Self::update_defaults_copy) when it opens the workspace (ADR
    /// 0062). The copy and the file differ if one holds values, for every symbol and timeframe
    /// or for a variant, that the other doesn't, read at the plugin's settings version.
    ///
    /// A plugin with no node and no copy in the workspace isn't listed, since its first node
    /// takes the file's then. One whose node was added before the file held your defaults is,
    /// since its copy is empty. One whose section in the file is for a newer settings version
    /// than the plugin's isn't, since the plugin can't read it.
    ///
    /// It lists none before the app hands the host its preferences.
    #[must_use]
    pub fn outdated_defaults_copies(&self) -> Vec<String> {
        let Some(preferences) = self.preferences() else {
            return Vec::new();
        };
        self.plugins
            .iter()
            .filter_map(|(plugin, loaded)| Some((plugin, loaded.schema.as_ref()?)))
            .filter(|(plugin, schema)| {
                let saved = preferences.your_defaults(plugin, schema);
                saved.version <= schema.version
                    && self.took_copy_on_add(plugin)
                    && defaults_layers(plugin, saved.as_your_defaults())
                        .is_ok_and(|file| self.copy_differs(plugin, schema, file))
            })
            .map(|(plugin, _)| plugin.clone())
            .collect()
    }

    /// Makes the workspace's copy of your defaults for `plugin` hold `your_defaults`, in one
    /// undo group with the node replacements and series updates it causes. A variant the copy
    /// holds that `your_defaults` doesn't goes.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSchema`] if the plugin has no settings schema, [`StackError::TooLarge`]
    /// if a layer of `your_defaults` is larger than [`MAX_LAYER_BYTES`], and
    /// [`StackError::Build`] if a node doesn't build with its new settings. The host then makes
    /// no edit.
    ///
    /// [`MAX_LAYER_BYTES`]: achart_host::MAX_LAYER_BYTES
    pub fn update_defaults_copy(
        &mut self,
        plugin: &str,
        your_defaults: YourDefaults<'_>,
    ) -> Result<(), StackError> {
        self.schema_of(plugin)?;
        let mut edits: BTreeMap<Vec<u8>, Option<SettingsLayer>> = self
            .copy_layers(plugin)
            .map(|(key, _)| (key.to_vec(), None))
            .collect();
        for (key, layer) in defaults_layers(plugin, your_defaults)? {
            edits.insert(key, Some(layer));
        }
        let mut pending = Pending::default();
        pending.layers.clone_from(&edits);
        let all = LayerTarget {
            plugin: plugin.to_owned(),
            scope: TargetScope::Defaults,
            variant: Variant::All,
        };
        let plan = self.plan(pending, self.reached(&all))?;
        self.apply(plan, |graph| {
            for (key, layer) in edits {
                match layer {
                    Some(layer) => graph.set_layer(key, layer).map_err(StackError::Layer)?,
                    // Removing a layer the graph doesn't hold changes nothing.
                    None => {
                        let _removed = graph.remove_layer(&key);
                    }
                }
            }
            Ok(())
        })
    }

    /// The layers of the workspace's copy of your defaults for `plugin`, with their keys.
    fn copy_layers(&self, plugin: &str) -> impl Iterator<Item = (&[u8], &SettingsLayer)> {
        let prefix = defaults_prefix(plugin);
        self.graph
            .layers()
            .filter(move |(key, _)| key.starts_with(&prefix))
    }

    /// Whether the workspace's copy of your defaults for `plugin` reads differently from
    /// `file`, the layers the preferences file's section makes.
    fn copy_differs(
        &self,
        plugin: &str,
        schema: &SettingsSchema,
        file: Vec<(Vec<u8>, SettingsLayer)>,
    ) -> bool {
        let file_by_key: BTreeMap<Vec<u8>, SettingsLayer> = file.into_iter().collect();
        let copy: BTreeMap<&[u8], &SettingsLayer> = self.copy_layers(plugin).collect();
        copy.keys().any(|key| !file_by_key.contains_key(*key))
            || file_by_key.iter().any(|(key, layer)| {
                let held = copy.get(key.as_slice());
                held.and_then(|held| values_of(schema, plugin, held))
                    != values_of(schema, plugin, layer)
            })
    }
}

/// `layer`'s values as the resolver reads them for `plugin` at `schema`'s settings version.
fn values_of(schema: &SettingsSchema, plugin: &str, layer: &SettingsLayer) -> Option<LayerValues> {
    let layers = [Layer {
        name: "",
        version: layer.version,
        values: &layer.values,
    }];
    resolve_for(schema, &layers, Some(plugin))
        .layer(0)
        .map(|read| read.values.clone())
}

#[cfg(test)]
mod tests;
