//! Settings upgrades for a plugin that loads while the workspace is already open, such as
//! a newer version installed after the old one was removed (ADR 0074).

use achart_core::SavedHistory;
use achart_host::settings_schema::SettingsSchema;

use super::{Host, LayerTarget, history_mismatch};
use crate::{DesktopError, Reloaded};

/// The outcome of a settings upgrade that a load ran in the open workspace, which
/// [`Host::take_load_upgrades`] returns.
#[derive(Debug)]
pub struct LoadUpgrade {
    /// The plugin's id. It is loaded even if its upgrade failed.
    pub plugin: String,
    /// What changed, or why the workspace kept its old settings. After an error the nodes of
    /// the old version stay in [`Host::unbuilt_nodes`] and the series keep their saved bytes.
    /// Opening the workspace again tries the migration again.
    pub result: Result<Reloaded, DesktopError>,
}

impl Host {
    /// The upgrades that loads ran since the last call, in load order. A load upgrades the open
    /// workspace if its nodes, series, layers or undo history hold another settings version
    /// of the plugin. A plugin with node and series roles can have one entry for each.
    ///
    /// Call after [`load_plugin`](Self::load_plugin),
    /// [`load_series_plugin`](Self::load_series_plugin) or
    /// [`App::plugin_loaded`](crate::App::plugin_loaded), and mark the workspace unsaved if
    /// an upgrade succeeded. [Opening](Self::open_workspace) a workspace clears the list.
    #[must_use = "the reports say what an upgrade dropped, or why it failed"]
    pub fn take_load_upgrades(&mut self) -> Vec<LoadUpgrade> {
        std::mem::take(&mut self.load_upgrades)
    }

    /// Whether loading node plugin `plugin` has to upgrade what the workspace kept for it.
    pub(in crate::host) fn nodes_need_upgrade(
        &self,
        plugin: &str,
        schema: &SettingsSchema,
    ) -> bool {
        let old_node = self.unbuilt_nodes().iter().any(|entry| {
            let description = &entry.node.description;
            description.kind == plugin && description.settings_version < schema.version
        });
        if old_node || self.has_old_layer(plugin, schema.version) {
            return true;
        }
        // Newer nodes and layers stay as saved, but no undo step can bring back settings of
        // either a newer or an older version.
        let history = self.graph.save().history;
        let other_version = history.descriptions().any(|description| {
            description.kind == plugin && description.settings_version != schema.version
        });
        other_version || self.series_or_layer_history_differs(&history, plugin, schema)
    }

    /// Whether loading series plugin `plugin` has to upgrade what the workspace kept for it.
    pub(in crate::host) fn series_need_upgrade(
        &self,
        plugin: &str,
        schema: &SettingsSchema,
    ) -> bool {
        let old_series = self
            .graph
            .series_in_order()
            .filter(|(_, series)| series.kind == plugin)
            .any(|(_, series)| {
                series
                    .settings_version
                    .is_some_and(|version| version < schema.version)
            });
        old_series
            || self.has_old_layer(plugin, schema.version)
            || self.series_or_layer_history_differs(&self.graph.save().history, plugin, schema)
    }

    fn has_old_layer(&self, plugin: &str, version: u32) -> bool {
        self.graph.layers().any(|(key, layer)| {
            layer.version < version
                && LayerTarget::from_key(key, layer.scope)
                    .is_some_and(|target| target.plugin == plugin)
        })
    }

    fn series_or_layer_history_differs(
        &self,
        history: &SavedHistory,
        plugin: &str,
        schema: &SettingsSchema,
    ) -> bool {
        history_mismatch(
            |key| self.graph.layer(key),
            history,
            |kind| (kind == plugin).then_some(schema.version),
            |kind| (kind == plugin).then_some(schema),
        )
        .is_some()
    }
}
