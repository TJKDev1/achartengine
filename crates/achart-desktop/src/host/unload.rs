//! Unloading a plugin from a running [`Host`] (ADR 0059, ADR 0074).

use std::collections::{BTreeMap, BTreeSet};
use std::{error, fmt};

use achart_core::{ChartId, NodeError, NodeId, Series, SeriesId, Unbuilt, Unconnected};
use achart_host::{Dependent, StorageBackend as _};

use super::Host;
use super::series::SeriesKind;
use super::whose::LoadedBy;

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

/// What [`Host::unload_plugin_keeping`] kept of the plugin it unloaded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// The plugin's nodes taken out of the graph into [`Host::unbuilt_nodes`], in id order.
    pub nodes: Vec<NodeId>,
    /// The plugin's series, which stay in the graph with their kind and aren't drawn, in the
    /// graph's series order.
    pub series: Vec<SeriesId>,
    /// Loaded plugins whose calls the bus now routes to another provider, as for
    /// [`Unloaded::rerouted`].
    pub rerouted: Vec<Dependent>,
}

/// The plugin a chart lacks to draw anything, from [`Host::missing_plugin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingPlugin {
    /// The plugin's id: the series kind, or the kind of the unbuilt node a series reads from.
    pub plugin: String,
    /// Its display name if [`Host::unload_plugin_keeping`] removed it, else its id.
    pub name: String,
    /// Whether [`Host::unload_plugin_keeping`] removed it, rather than it never being loaded,
    /// as when an opened workspace uses a plugin the app lacks.
    pub removed: bool,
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
    /// The palette previews a plugin on a chart, in an undo group the unload would join. Take
    /// the preview back with
    /// [`PaletteLayer::before_outside_edit`](crate::PaletteLayer::before_outside_edit) first.
    Previewing,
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
            Self::Previewing => f.write_str("can't unload a plugin while the palette previews one"),
        }
    }
}

impl error::Error for UnloadError {}

impl Host {
    /// Unloads plugin `id` from the running host (ADR 0059, ADR 0074).
    ///
    /// Removes all of the plugin's nodes and series from the graph in one undo step, closes its
    /// open catalog, palette instance and quotes if it has them, drops its nodes' links and series
    /// instances immediately, takes its services and commands off the bus, and drops its
    /// compiled module. If the plugin has neither nodes nor series in the graph, no undo step
    /// is pushed.
    ///
    /// Undoing the removal while `id` stays unloaded puts its nodes back into
    /// [`unbuilt_nodes`](Self::unbuilt_nodes) and their wires into
    /// [`unconnected`](Self::unconnected), kept as on [open](Self::open_workspace) so a
    /// [save](Self::save_workspace) preserves them; redoing removes them again.
    ///
    /// Unloading a tool cancels its gestures and hides its drawings. They stay in the graph
    /// and draw again when the tool is loaded.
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
    ///   the graph,
    /// - [`UnloadError::Previewing`] while the palette previews a plugin.
    pub fn unload_plugin(&mut self, id: &str) -> Result<Unloaded, UnloadError> {
        if self.is_only_compiling(id) {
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
        self.drop_plugin(id, (has_plugin, has_series_plugin));

        Ok(Unloaded {
            nodes,
            series,
            rerouted,
        })
    }

    /// Unloads plugin `id` like [`unload_plugin`](Self::unload_plugin), but keeps its nodes and
    /// series so a save still has them.
    ///
    /// This is what the app's Remove does for a bundled plugin (ADR 0059, #693). The nodes leave
    /// the graph into [`unbuilt_nodes`](Self::unbuilt_nodes) with their owners, settings layers
    /// and wires, as an [open](Self::open_workspace) keeps the nodes of a missing plugin. The
    /// series stay in the graph with their kind and settings, undrawn with
    /// [`Problem::UnknownKind`](achart_chart::Problem::UnknownKind). Neither is an undo step,
    /// and a [save](Self::save_workspace) keeps both. Loading the plugin again with
    /// [`load_plugin`](Self::load_plugin), [`begin_load`](Self::begin_load) or
    /// [`load_series_plugin`](Self::load_series_plugin) builds the nodes back and draws the
    /// series again, without opening the workspace again.
    ///
    /// [`removed_plugins`](Self::removed_plugins) lists the plugin with its display name until
    /// it is back, so a chart can name what it lacks.
    ///
    /// # Errors
    ///
    /// As [`unload_plugin`](Self::unload_plugin), with the host unchanged. A shell has to be
    /// stopped with [`stop_shell`](Self::stop_shell) first.
    pub fn unload_plugin_keeping(&mut self, id: &str) -> Result<Kept, UnloadError> {
        let name = self.plugin_display_name(id).to_owned();
        let was_loaded = !self.is_only_compiling(id);
        let kept = self.unload_keeping(id)?;
        if was_loaded {
            self.removed.insert(id.to_owned(), name);
        }
        Ok(kept)
    }

    /// Does what [`unload_plugin_keeping`](Self::unload_plugin_keeping) says, but notes no removal:
    /// a chart then says that the plugin is missing, and not that the user removed it.
    pub(super) fn unload_keeping(&mut self, id: &str) -> Result<Kept, UnloadError> {
        if self.is_only_compiling(id) {
            let _cancelled = self.cancel_load(id);
            return Ok(Kept::default());
        }
        let (has_plugin, has_series_plugin, rerouted) = self.check_unloadable(id)?;
        let _cancelled = self.cancel_load(id);
        self.unwatch_plugin_file(id);
        let nodes = if has_plugin {
            self.unbuild_nodes_of(id)
        } else {
            Vec::new()
        };
        let series = if has_series_plugin {
            self.series_of_kind(id)
        } else {
            Vec::new()
        };
        self.drop_plugin(id, (has_plugin, has_series_plugin));
        Ok(Kept {
            nodes,
            series,
            rerouted,
        })
    }

    /// Whether the plugin `id` is compiling and nothing of it is loaded yet. One with node and
    /// series roles may be a loaded series plugin while its node load compiles.
    fn is_only_compiling(&self, id: &str) -> bool {
        self.is_compiling(id)
            && !self.plugins.contains_key(id)
            && !self.series_kinds.contains_key(id)
            && !self.drawings.plugins.contains_key(id)
    }

    /// The plugins [`unload_plugin_keeping`](Self::unload_plugin_keeping) unloaded, by id, with
    /// the display name each had, until each is back: its node plugin and series kind loaded
    /// again and none of its nodes left unbuilt.
    #[must_use]
    pub fn removed_plugins(&self) -> &BTreeMap<String, String> {
        &self.removed
    }

    /// The plugin chart `chart` is missing, or `None` if any of its series can draw.
    ///
    /// A series can't draw when its kind isn't loaded or a node it reads from, directly or
    /// upstream, is in [`unbuilt_nodes`](Self::unbuilt_nodes) (#693). When no series can draw,
    /// the first one in the graph's order names the plugin. A chart without series gets `None`.
    ///
    /// [`Windows::draw_window`](crate::Windows::draw_window) draws such a chart's grid with an
    /// empty state naming the plugin and a Restore button, which reports
    /// [`ShellEffect::RestorePlugin`](crate::ShellEffect::RestorePlugin).
    #[must_use]
    pub fn missing_plugin(&self, chart: ChartId) -> Option<MissingPlugin> {
        let mut first = None;
        let on_chart = self
            .graph
            .series_in_order()
            .filter(|(_, series)| series.placements.iter().any(|at| at.chart == chart));
        for (_, series) in on_chart {
            // One series that can draw means the chart isn't empty.
            let plugin = self.missing_for(series)?;
            first.get_or_insert(plugin);
        }
        first.map(|plugin| {
            let removed = self.removed.get(&plugin);
            MissingPlugin {
                name: removed.cloned().unwrap_or_else(|| plugin.clone()),
                removed: removed.is_some(),
                plugin,
            }
        })
    }

    /// The plugin `series` lacks: its kind if no such series kind is loaded, else the kind of the
    /// first unbuilt node it reads from, following live and unconnected wires upstream.
    fn missing_for(&self, series: &Series) -> Option<String> {
        if !self.series_kinds.contains_key(&series.kind) {
            return Some(series.kind.clone());
        }
        // Each frame asks this of every series; with nothing unbuilt there is nothing to find.
        if self.left_out.unbuilt().is_empty() {
            return None;
        }
        let mut seen = BTreeSet::new();
        let mut waiting: Vec<NodeId> = series.inputs.iter().map(|port| port.node).collect();
        while let Some(node) = waiting.pop() {
            if !seen.insert(node) {
                continue;
            }
            if let Some(entry) = self.left_out.unbuilt().iter().find(|e| e.node.id == node) {
                return Some(entry.node.description.kind.clone());
            }
            let live = self.graph.connections(node);
            let kept = self
                .left_out
                .unconnected()
                .iter()
                .map(|wire| wire.connection);
            waiting.extend(
                live.into_iter()
                    .chain(kept)
                    .filter(|connection| connection.to.node == node)
                    .map(|connection| connection.from.node),
            );
        }
        None
    }

    /// Forgets that plugin `id` was removed once nothing of it is missing: none of its nodes
    /// is unbuilt, and its series kind is loaded if the graph has series of it. Each load of
    /// the plugin, by node or series role, calls this.
    pub(super) fn forget_removal_if_back(&mut self, id: &str) {
        let nodes_back = !self
            .left_out
            .unbuilt()
            .iter()
            .any(|entry| entry.node.description.kind == id);
        let series_back = self.series_kinds.contains_key(id)
            || !self
                .graph
                .series_in_order()
                .any(|(_, series)| series.kind == id);
        if nodes_back && series_back {
            self.removed.remove(id);
        }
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
        if self.previewing {
            return Err(UnloadError::Previewing);
        }
        let has_plugin = self.plugins.contains_key(id);
        let has_series_plugin = self.series_kinds.get(id).is_some_and(SeriesKind::is_plugin);
        if !has_plugin && !has_series_plugin && !self.drawings.plugins.contains_key(id) {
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

    /// The graph's series of kind `id`, in the graph's series order.
    pub(super) fn series_of_kind(&self, id: &str) -> Vec<SeriesId> {
        self.graph
            .series_in_order()
            .filter(|(_, series)| series.kind == id)
            .map(|(series_id, _)| series_id)
            .collect()
    }

    /// Takes plugin `id`'s module, catalog, palette instance, quotes, bus entries and series kind
    /// out of the host, for the roles `(has_plugin, has_series_plugin)` it was loaded with. That
    /// stops its price feeds.
    fn drop_plugin(&mut self, id: &str, (has_plugin, has_series_plugin): (bool, bool)) {
        self.remember_workspace_losses(id);
        self.links.keep(Vec::new());
        if has_plugin {
            if self.loaded_by(id) == Some(LoadedBy::DeveloperTool) {
                // The app's palette provider with this id mustn't find what the tool's kept.
                let _cleared = self.palette_storage.borrow_mut().clear(id);
            }
            self.catalogs.remove(id);
            self.palettes.remove(id);
            self.stop_quotes(id);
            self.bus.remove_services(id);
            self.bus.remove_commands(id);
            self.plugins.remove(id);
            self.refit_feeds_of(id);
        }
        // What a feed wrote as it stopped goes too.
        self.logs.forget_plugin(id);
        if has_series_plugin {
            self.series.drop_kind(id);
            self.series_kinds.remove(id);
            self.chart_types.remove(id);
        }
        let had_tool = self.drawings.plugins.remove(id).is_some();
        if had_tool {
            self.forget_tool(id);
        }
        if has_series_plugin || had_tool {
            self.refresh_installed_states();
        }
    }

    /// Takes every live node of plugin `id` out of the graph into [`Self::left_out`].
    fn unbuild_nodes_of(&mut self, id: &str) -> Vec<NodeId> {
        let nodes: Vec<NodeId> = self
            .graph
            .descriptions()
            .filter(|(_, description)| description.kind == id)
            .map(|(node, _)| node)
            .collect();
        let (unbuilt, unconnected) = self.left_out.parts_mut();
        nodes
            .into_iter()
            .filter(|&node| {
                let error = NodeError {
                    message: format!("`{id}` was removed"),
                };
                self.graph.unbuild(node, error, unbuilt, unconnected)
            })
            .collect()
    }

    /// The display name of loaded plugin `id`, node or series, or `id` if it has none.
    fn plugin_display_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.plugins
            .get(id)
            .map(|loaded| loaded.manifest.display_name())
            .or_else(|| self.series_kinds.get(id).and_then(SeriesKind::display_name))
            .or_else(|| {
                self.drawings
                    .plugins
                    .get(id)
                    .map(|(listing, _)| listing.name.as_str())
            })
            .unwrap_or(id)
    }

    /// Removes `nodes` and `series` of plugin `id` in one labeled undo group when non-empty.
    fn remove_for_unload(&mut self, id: &str, nodes: &[NodeId], series: &[SeriesId]) {
        if nodes.is_empty() && series.is_empty() {
            return;
        }
        let label = format!("Unload {}", self.plugin_display_name(id));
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
mod keep_tests;
#[cfg(test)]
mod tests;
