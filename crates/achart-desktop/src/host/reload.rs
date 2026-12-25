//! Reloading a loaded plugin from a new build of its module while the host runs (#261, #364).
//!
//! The new module compiles on a worker thread as a load's does ([`Host::begin_load`]), and the
//! old one keeps running meanwhile. When it arrives, [`Host::finish_loads`] puts it in the old
//! one's place and starts the plugin's nodes, catalog, shell and series again on it, with the
//! settings they had (ADR 0074's amendment for reloads, #644).

use std::{error, fmt};

use achart_abi::SettingsCodec as _;
use achart_core::{HistoryDropped, NodeError, NodeId, SeriesId};
use achart_host::manifest::{Manifest, Permission, Role};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{Runtime, Trial, read_manifest, read_settings_schema};
use achart_host_wasmtime::WasmtimeRuntime;

use super::chart_type::reads_prices;
use super::loading::Load;
use super::series::{SeriesKind, start_plugin};
use super::{Host, Loaded, ReadPlugin, Regranted, settings_version};
use crate::{Approval, DesktopError, LayerMigration};

mod upgrade;

/// What a reload, or a load's settings upgrade, changed.
/// [`PluginLoaded::result`](crate::PluginLoaded::result) carries a reload's report, and
/// [`LoadUpgrade::result`](crate::LoadUpgrade::result) a load's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reloaded {
    /// What started again on the new module: the plugin's nodes and its catalog, reported as
    /// [`Host::set_approval`] reports a change of grants. The nodes start again in one undo
    /// step labelled `Reload` and the plugin's name unless their settings version changes.
    /// An upgrade restarts nodes outside undo history. See `migrated_layers` and `history_dropped`.
    pub restarted: Regranted,
    /// Whether the plugin is the app's shell and started again on the new module with the
    /// state it saved first. `false` if it isn't the shell, or if the new instance didn't
    /// start and the old one runs on.
    pub shell: bool,
    /// The graph's series of the plugin's series kind, in the graph's order, if the plugin is a
    /// loaded series plugin. A settings upgrade binds replacements before publication,
    /// except for newer saved settings, which the next frame tries as saved.
    /// A reload at the same version and a load's upgrade start them at the next [`before_frame`](Host::before_frame).
    pub series: Vec<SeriesId>,
    /// Nodes left unbuilt on open or unload that the upgrade started.
    pub activated: Vec<NodeId>,
    /// Layers upgraded outside undo history, including values the upgrade dropped.
    pub migrated_layers: Vec<LayerMigration>,
    /// Why the upgrade discarded undo or redo steps, if any.
    pub history_dropped: Option<HistoryDropped>,
}

/// Why [`Host::begin_reload`] refused a module before compiling it. The old module keeps
/// running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReloadRefused {
    /// Close the plugin's catalog or palette before retrying the upgrade.
    OpenInstances,
    /// The module's manifest names this other plugin.
    OtherPlugin(String),
    /// The module's nodes would take another role than the loaded plugin's: a panel, compute,
    /// sink or shell. Its nodes and windows would not fit what the graph holds. Or the plugin
    /// is a loaded series plugin, `loaded` is [`Role::Series`], and the module has no series
    /// role; `new` is then the first role its manifest lists.
    OtherRole {
        /// The loaded plugin's role.
        loaded: Role,
        /// The new module's role.
        new: Role,
    },
    /// The version change needs a restart, for example to upgrade a shell or a plugin with mixed roles.
    SettingsVersion {
        /// The loaded plugin's settings version.
        loaded: u32,
        /// The new module's.
        new: u32,
    },
    /// The module asks for permissions the approval doesn't cover. The app shows the
    /// permission prompt (ADR 0059) and begins the reload again with the approval the user
    /// gives.
    NewlyAsked(Vec<Permission>),
    /// A developer tool's build has a newer settings version, and the workspace had something of
    /// the plugin before. The upgrade would change that for good, so the developer has to ask for
    /// it.
    OldSettings {
        /// How many nodes it would change. There may be none, but a series, an undo step or a layer
        /// of settings.
        nodes: usize,
    },
}

impl fmt::Display for ReloadRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenInstances => {
                f.write_str("close the plugin's catalog or palette and retry the upgrade")
            }
            Self::OtherPlugin(id) => write!(f, "the new module is the plugin `{id}`"),
            Self::OtherRole { loaded, new } => write!(
                f,
                "the new module's role is {new:?} and the loaded plugin's is {loaded:?}"
            ),
            Self::SettingsVersion { loaded, new } => write!(
                f,
                "the new module's settings version is {new} and the loaded plugin's is \
                 {loaded}; restart the app to load it"
            ),
            Self::OldSettings { nodes } => write!(
                f,
                "the new module has a newer settings version, and the workspace had settings of \
                 the plugin before, with {nodes} nodes. The upgrade changes them for good. Reload \
                 with upgrade_nodes: true to do it"
            ),
            Self::NewlyAsked(permissions) => write!(
                f,
                "the new module asks for {} permissions the user hasn't decided on",
                permissions.len()
            ),
        }
    }
}

impl error::Error for ReloadRefused {}

impl Host {
    /// Starts reloading the loaded plugin `plugin`, a node plugin, a series plugin or both,
    /// from the new build in `wasm`, to run with the permissions `approval` gives.
    ///
    /// The module compiles on a worker thread, and the plugin keeps running its old module
    /// meanwhile ([`is_compiling`](Self::is_compiling)). A higher settings version for a
    /// node plugin migrates its layers and rebuilds its live and unbuilt nodes outside undo
    /// history. A standalone series upgrade migrates layers and known settings versions
    /// outside undo history. It starts and binds replacements against current inputs before
    /// committing the settings or switching modules.
    /// A failed migration keeps the running graph and plugin. Files and external
    /// calls made during Init cannot be rolled back. Close catalogs and palettes first.
    ///
    /// For the same settings version, when the module is ready,
    /// [`finish_loads`](Self::finish_loads) swaps it in between two steps and then:
    ///
    /// - puts the new module's commands and services on the bus;
    /// - starts the plugin's nodes again from their descriptions, in one undo step labelled
    ///   `Reload` and the plugin's name, removing any that don't start, as
    ///   [`set_approval`](Self::set_approval) does;
    /// - starts its open catalog again with the settings it opened with;
    /// - starts the app's shell again with the state it saves first, if the plugin is the
    ///   shell;
    /// - takes the new module's settings schema for its series kind, if it is a series plugin,
    ///   and drops the running series of that kind, so the next
    ///   [`before_frame`](Self::before_frame) starts each on the new module with its settings.
    ///
    /// The app gets the [`Reloaded`] report, or the compile error with the old module still
    /// running, in [`App::plugin_loaded`](crate::App::plugin_loaded).
    ///
    /// The plugin's kind stays its id, so an undo or a replay across the reload builds its
    /// nodes and series on the module loaded then, the new one (ADR 0074). Starting the series
    /// again changes nothing in the graph, so it adds no undo step of its own.
    ///
    /// A series plugin's series run with no permissions (ADR 0065), so `approval` matters only
    /// for a plugin that is also a node plugin.
    ///
    /// # Errors
    ///
    /// With the host unchanged: [`DesktopError::UnknownPlugin`] if no plugin `plugin` is
    /// loaded, [`DesktopError::DeveloperTools`] if a developer tool loaded it,
    /// [`DesktopError::Compiling`] if a load or reload of it is compiling, what
    /// [`begin_load`](Self::begin_load) reports for a section that doesn't read, and
    /// [`DesktopError::Reload`] if the module can't replace the loaded one: see
    /// [`ReloadRefused`]. Asking for more than `approval` covers is one of them, so a reload
    /// never widens the plugin's grants without the user's approval.
    pub fn begin_reload(
        &mut self,
        plugin: &str,
        wasm: Vec<u8>,
        approval: &Approval,
    ) -> Result<(), DesktopError> {
        self.refuse_dev_tools_plugin(plugin)?;
        self.begin_any_reload(plugin, wasm, approval, true)
    }

    /// [`begin_reload`](Self::begin_reload), also of a plugin that a developer tool loaded. That
    /// one's nodes from before are upgraded to a newer settings version only with `upgrade_nodes`.
    pub(super) fn begin_any_reload(
        &mut self,
        plugin: &str,
        wasm: Vec<u8>,
        approval: &Approval,
        upgrade_nodes: bool,
    ) -> Result<(), DesktopError> {
        let loaded = self.plugins.get(plugin);
        let series = self
            .series_kinds
            .get(plugin)
            .filter(|kind| kind.is_plugin());
        if loaded.is_none() && series.is_none() {
            return Err(DesktopError::UnknownPlugin(plugin.to_owned()));
        }
        if self.loads.is_compiling(plugin) {
            return Err(DesktopError::Compiling(plugin.to_owned()));
        }
        let manifest = read_manifest(&wasm)?;
        if manifest.id != plugin {
            return Err(DesktopError::Reload(ReloadRefused::OtherPlugin(
                manifest.id,
            )));
        }
        let node = match loaded {
            Some(loaded) => {
                let read = ReadPlugin::from_wasm(&wasm)?;
                refuse_replacing(loaded, &read, approval).map_err(DesktopError::Reload)?;
                if self.check_upgrade(loaded, &read)? {
                    self.refuse_upgrade_for_tool(plugin, upgrade_nodes)?;
                }
                Some((read, approval.approved.clone()))
            }
            None => None,
        };
        let series = match series {
            Some(_) => {
                let read = ReadSeries {
                    manifest,
                    schema: read_settings_schema(&wasm)?,
                };
                self.check_series_upgrade(&read)?;
                Some(read)
            }
            None => None,
        };
        let load = Load::Reload(Box::new(Reload {
            node,
            series,
            upgrade_nodes,
        }));
        self.loads
            .begin(&self.runtime.compiler(), plugin.to_owned(), wasm, load);
        Ok(())
    }

    /// Whether `plugin` is a loaded node plugin or series plugin, which
    /// [`begin_reload`](Self::begin_reload) can reload.
    pub(super) fn is_reloadable(&self, plugin: &str) -> bool {
        self.plugins.contains_key(plugin)
            || self
                .series_kinds
                .get(plugin)
                .is_some_and(SeriesKind::is_plugin)
    }

    /// Installs `module`, the compiled build of plugin `plugin` that `reload` describes, in
    /// place of the old one, then starts its nodes, catalog, shell and series again on it.
    pub(super) fn swap_module(
        &mut self,
        plugin: &str,
        reload: Reload,
        module: <WasmtimeRuntime as Runtime>::Module,
    ) -> Result<Reloaded, DesktopError> {
        // `unload_plugin` cancels the reload, so its module arrives only while the plugin is
        // loaded. The check keeps a module from being installed for a plugin that isn't there.
        if !self.is_reloadable(plugin) {
            return Err(DesktopError::UnknownPlugin(plugin.to_owned()));
        }
        // The new module is whose the old one was.
        let old = self.plugins.get(plugin);
        let dev_stores = old.and_then(|loaded| loaded.dev_stores.clone());
        if let Some((read, _)) = &reload.node {
            let loaded = self
                .plugins
                .get(plugin)
                .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
            // A catalog or another role may have opened during compilation.
            if self.check_upgrade(loaded, read)?
                && let Some((read, approved)) = reload.node
            {
                // The user may have opened a workspace since the reload began.
                self.refuse_upgrade_for_tool(plugin, reload.upgrade_nodes)?;
                return self.upgrade_nodes(read.compiled(module, approved, dev_stores));
            }
        }
        let mut reloaded = Reloaded::default();
        if let Some(series) = reload.series {
            reloaded = self.reload_series(plugin, series, module.clone())?;
        } else {
            self.remember_workspace_losses(plugin);
        }
        if let Some((read, approved)) = reload.node {
            let label = format!("Reload {}", read.manifest.display_name());
            self.install_plugin(read, module, approved, dev_stores);
            reloaded.restarted = self.restart_plugin(plugin, label);
            let is_shell = self.shell() == Some(plugin);
            reloaded.shell = is_shell && self.restart_shell_on_new_module();
        }
        Ok(reloaded)
    }

    /// Starts the candidate even without live series. As in `note_chart_type`, refusing
    /// defaults without inputs rules out a chart type, but says nothing about a live Bind.
    fn probe_series_defaults(
        &self,
        plugin: &str,
        schema: &SettingsSchema,
        module: &<WasmtimeRuntime as Runtime>::Module,
    ) -> Result<bool, NodeError> {
        let record = self
            .logs
            .written_by(plugin)
            .on_trial(Trial::NewBuild)
            .stop_record();
        let mut instance = start_plugin(&self.runtime, module, plugin, record)
            .map_err(|message| NodeError { message })?;
        let defaults = schema.defaults().encode().map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(instance
            .bind(&defaults, &[])
            .is_ok_and(|bound| reads_prices(&bound)))
    }

    /// Replaces the series module, manifest and schema and reports its series in graph order.
    /// An upgrade prepares replacements before committing. At the same settings version,
    /// the next frame starts the series again with their current settings.
    fn reload_series(
        &mut self,
        plugin: &str,
        read: ReadSeries,
        module: <WasmtimeRuntime as Runtime>::Module,
    ) -> Result<Reloaded, DesktopError> {
        let mut report = Reloaded::default();
        // Some(false) is an upgrade to a non-chart type. Only a same-version reload
        // needs to discover the chart type after installing the module.
        let upgraded_draws_prices = if let Some(schema) = self.check_series_upgrade(&read)? {
            let draws_prices = self.probe_series_defaults(plugin, schema, &module)?;
            report = self.series_upgrade(plugin, schema, Some(&module))?;
            self.workspace_file.record_upgrade(&report.migrated_layers);
            Some(draws_prices)
        } else {
            self.series.drop_kind(plugin);
            None
        };
        // The old schema may be the last one that can report losses from earlier edits.
        self.remember_workspace_losses(plugin);
        self.logs.forget_stops(plugin);
        let ReadSeries { manifest, schema } = read;
        self.series_kinds.insert(
            plugin.to_owned(),
            SeriesKind::Plugin {
                module,
                manifest,
                schema,
            },
        );
        if let Some(draws_prices) = upgraded_draws_prices {
            // Check the original file against the new schema too: a layer edited
            // since open may no longer contain the values the file would lose.
            self.remember_workspace_losses(plugin);
            self.set_chart_type_flag(plugin, draws_prices);
        } else {
            self.note_chart_type(plugin);
        }
        report.series = self.series_of_kind(plugin);
        Ok(report)
    }
}

/// What [`Host::begin_reload`] read from the new module, for what the plugin has loaded.
pub(super) struct Reload {
    /// The module read as a node plugin, with the permissions its nodes run with, if the plugin
    /// is a loaded node plugin.
    node: Option<(ReadPlugin, Vec<Permission>)>,
    /// The module read as a series plugin, if the plugin is a loaded series plugin.
    series: Option<ReadSeries>,
    /// Whether a developer tool's build may upgrade nodes that the workspace had before
    /// ([`Host::may_upgrade_for_tool`]). The app's own may always.
    upgrade_nodes: bool,
}

/// A series plugin's manifest and settings schema, read from its new module.
struct ReadSeries {
    manifest: Manifest,
    schema: Option<SettingsSchema>,
}

/// Why the module `read` describes, approved by `approval`, can't replace the plugin `loaded`.
fn refuse_replacing(
    loaded: &Loaded,
    read: &ReadPlugin,
    approval: &Approval,
) -> Result<(), ReloadRefused> {
    if read.role != loaded.role {
        return Err(ReloadRefused::OtherRole {
            loaded: loaded.role,
            new: read.role,
        });
    }
    let newly_asked = approval.newly_asked(&read.manifest);
    if !newly_asked.is_empty() {
        return Err(ReloadRefused::NewlyAsked(newly_asked));
    }
    Ok(())
}

impl Host {
    // Check again when compilation finishes: a node of this kind may have appeared.
    fn check_series_upgrade<'a>(
        &self,
        read: &'a ReadSeries,
    ) -> Result<Option<&'a SettingsSchema>, DesktopError> {
        let manifest = &read.manifest;
        let id = &manifest.id;
        let loaded = self
            .series_kinds
            .get(id)
            .filter(|kind| kind.is_plugin())
            .ok_or_else(|| DesktopError::UnknownPlugin(id.clone()))?;
        if !manifest.roles.contains(&Role::Series) {
            let new = manifest.roles.first().copied().unwrap_or(Role::Series);
            return Err(DesktopError::Reload(ReloadRefused::OtherRole {
                loaded: Role::Series,
                new,
            }));
        }
        let old = settings_version(loaded.schema());
        let new = settings_version(read.schema.as_ref());
        let refused = || DesktopError::Reload(ReloadRefused::SettingsVersion { loaded: old, new });
        match new.cmp(&old) {
            std::cmp::Ordering::Equal => return Ok(None),
            std::cmp::Ordering::Less => return Err(refused()),
            std::cmp::Ordering::Greater => {}
        }
        if !loaded.manifest().is_some_and(|m| m.roles == [Role::Series])
            || manifest.roles != [Role::Series]
            || self.plugins.contains_key(id)
            || self.drawings.plugins.contains_key(id)
            || self.graph.descriptions().any(|(_, d)| d.kind == *id)
            || self
                .unbuilt_nodes()
                .iter()
                .any(|entry| entry.node.description.kind == *id)
        {
            return Err(refused());
        }
        Ok(read.schema.as_ref())
    }
}

#[cfg(test)]
mod tests;
