//! Unloading a plugin from a running [`Host`] (ADR 0059, ADR 0074).

use std::{error, fmt};

use achart_core::{NodeId, SeriesId, Unbuilt, Unconnected};
use achart_host::Dependent;

use super::Host;
use super::factory::keep_links;
use super::series::SeriesKind;

/// What [`Host::unload_plugin`] took down with the plugin.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unloaded {
    /// The plugin's nodes removed from the graph, in id order, in one undo step.
    pub nodes: Vec<NodeId>,
    /// The plugin's series removed from the graph, in the graph's series order, in the same
    /// undo step.
    pub series: Vec<SeriesId>,
    /// Loaded plugins that needed a service the unloaded plugin provided and had another loaded
    /// plugin providing it, so the bus now routes their calls there (ADR 0059).
    pub rerouted: Vec<Dependent>,
}

/// Why [`Host::unload_plugin`] left the host unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnloadError {
    /// No plugin with this id is loaded, as a node, catalog, shell or series plugin.
    NotLoaded(String),
    /// Loaded plugins need a service only this plugin provides, so unloading it would leave them
    /// without a provider (ADR 0059). Every entry has `fallback == None`.
    Needed(Vec<Dependent>),
    /// This plugin is the app's active shell (running or failed); stop it with
    /// [`Host::stop_shell`] or switch to another shell with [`Host::swap_shell`] first
    /// (ADR 0064).
    RunningShell(String),
    /// An open [repair](achart_core::Graph::begin_repair) is on the graph, which keeps edits out
    /// of the undo history; end the repair first.
    InRepair,
}

impl fmt::Display for UnloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotLoaded(id) => write!(f, "no plugin `{id}` is loaded"),
            Self::Needed(dependents) => {
                let ids: Vec<&str> = dependents
                    .iter()
                    .map(|dependent| dependent.plugin.as_str())
                    .collect();
                write!(f, "{} need it", ids.join(", "))
            }
            Self::RunningShell(id) => write!(f, "`{id}` is the running shell"),
            Self::InRepair => f.write_str("can't unload a plugin while a repair is open"),
        }
    }
}

impl error::Error for UnloadError {}

impl Host {
    /// Unloads plugin `id` from the running host (ADR 0059, ADR 0074).
    ///
    /// Removes all of the plugin's nodes and series from the graph in one undo step, closes its
    /// open catalog and palette instance if it has them, drops its nodes' links and series
    /// instances immediately, takes its services and commands off the bus, and drops its
    /// compiled module. If the plugin has neither nodes nor series in the graph, no undo step
    /// is pushed.
    ///
    /// Undoing the removal while `id` stays unloaded puts its nodes back into
    /// [`unbuilt_nodes`](Self::unbuilt_nodes) and their wires into
    /// [`unconnected`](Self::unconnected), kept as on [open](Self::open_workspace) so a
    /// [save](Self::save_workspace) preserves them; redoing removes them again.
    ///
    /// The plugin's store on disk (both node and catalog storage) is left untouched.
    ///
    /// A plugin that [`begin_load`](Self::begin_load) is still compiling isn't loaded yet:
    /// unloading it cancels the load, as [`cancel_load`](Self::cancel_load) does, and returns
    /// an empty [`Unloaded`]. A plugin whose [reload](Self::begin_reload) is compiling is
    /// unloaded and the reload cancelled, and the watch of its file
    /// ([`watch_plugin_file`](Self::watch_plugin_file)) stops.
    ///
    /// # Errors
    ///
    /// Leaves the host unchanged on any error:
    /// - [`UnloadError::NotLoaded`] if no plugin with id `id` is loaded or compiling (native
    ///   series are not plugins),
    /// - [`UnloadError::RunningShell`] if `id` is the active shell (running or failed),
    /// - [`UnloadError::Needed`] if any loaded plugin needs a service only `id` provides,
    /// - [`UnloadError::InRepair`] if a [repair](achart_core::Graph::begin_repair) is open on
    ///   the graph.
    pub fn unload_plugin(&mut self, id: &str) -> Result<Unloaded, UnloadError> {
        // A plugin with node and series roles may be a loaded series plugin while its node
        // load compiles; the series plugin then unloads below.
        let only_a_pending_load = self.is_compiling(id)
            && !self.plugins.contains_key(id)
            && !self.series_kinds.contains_key(id);
        if only_a_pending_load {
            let _cancelled = self.cancel_load(id);
            return Ok(Unloaded::default());
        }
        let (has_plugin, has_series_plugin, rerouted) = self.check_unloadable(id)?;
        // Checked first, so a refused unload leaves a compiling reload compiling.
        let _cancelled = self.cancel_load(id);
        self.unwatch_plugin_file(id);

        let nodes: Vec<NodeId> = if has_plugin {
            self.graph
                .descriptions()
                .filter(|(_, description)| description.kind == id)
                .map(|(node, _)| node)
                .collect()
        } else {
            Vec::new()
        };
        let series: Vec<SeriesId> = if has_series_plugin {
            self.graph
                .series_in_order()
                .filter(|(_, series)| series.kind == id)
                .map(|(series_id, _)| series_id)
                .collect()
        } else {
            Vec::new()
        };

        self.remove_for_unload(id, &nodes, &series);
        keep_links(&mut self.links, Vec::new());

        if has_plugin {
            self.catalogs.remove(id);
            self.palettes.remove(id);
            self.bus.remove_services(id);
            self.bus.remove_commands(id);
            self.plugins.remove(id);
        }
        if has_series_plugin {
            self.series.drop_kind(id);
            self.series_kinds.remove(id);
            self.chart_types.remove(id);
            self.refresh_installed_states();
        }

        Ok(Unloaded {
            nodes,
            series,
            rerouted,
        })
    }

    /// The nodes kept out of the graph because their plugin isn't loaded — from the latest
    /// [open](Self::open_workspace) or from [undoing](Self::undo) the removal of an unloaded
    /// plugin's nodes. Each [save](Self::save_workspace) puts them back.
    #[must_use]
    pub fn unbuilt_nodes(&self) -> &[Unbuilt] {
        self.left_out.unbuilt()
    }

    /// The connections kept out of the graph beside [`unbuilt_nodes`](Self::unbuilt_nodes), from
    /// the latest [open](Self::open_workspace) or [undo](Self::undo). Each
    /// [save](Self::save_workspace) puts back those touching an unbuilt node as well as
    /// [`ConnectError::Mismatch`](achart_core::ConnectError::Mismatch) connections downstream of
    /// one.
    #[must_use]
    pub fn unconnected(&self) -> &[Unconnected] {
        self.left_out.unconnected()
    }

    fn check_unloadable(&self, id: &str) -> Result<(bool, bool, Vec<Dependent>), UnloadError> {
        let has_plugin = self.plugins.contains_key(id);
        let has_series_plugin = self.series_kinds.get(id).is_some_and(SeriesKind::is_plugin);
        if !has_plugin && !has_series_plugin {
            return Err(UnloadError::NotLoaded(id.to_owned()));
        }
        if self.shell() == Some(id) {
            return Err(UnloadError::RunningShell(id.to_owned()));
        }
        let (needed, rerouted): (Vec<_>, Vec<_>) = self
            .bus
            .dependents(id)
            .into_iter()
            .partition(|dependent| dependent.fallback.is_none());
        if !needed.is_empty() {
            return Err(UnloadError::Needed(needed));
        }
        if self.graph.in_repair() {
            return Err(UnloadError::InRepair);
        }
        Ok((has_plugin, has_series_plugin, rerouted))
    }

    /// Removes `nodes` and `series` of plugin `id` in one labeled undo group when non-empty.
    fn remove_for_unload(&mut self, id: &str, nodes: &[NodeId], series: &[SeriesId]) {
        if nodes.is_empty() && series.is_empty() {
            return;
        }
        let name = self
            .plugins
            .get(id)
            .map(|loaded| loaded.manifest.display_name())
            .or_else(|| self.series_kinds.get(id).and_then(SeriesKind::display_name))
            .unwrap_or(id);
        let label = format!("Unload {name}");
        self.graph.begin_group_with_label(label);
        for &node in nodes {
            let _removed = self.graph.remove(node);
        }
        for &series_id in series {
            let _removed = self.graph.remove_series(series_id);
        }
        self.graph.end_group();
    }
}

#[cfg(test)]
mod tests;
