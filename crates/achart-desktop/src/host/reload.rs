//! Reloading a loaded plugin from a new build of its module while the host runs (#261, #364).
//!
//! The new module compiles on a worker thread as a load's does ([`Host::begin_load`]), and the
//! old one keeps running meanwhile. When it arrives, [`Host::finish_loads`] puts it in the old
//! one's place and starts the plugin's nodes, catalog and shell again on it, with the settings
//! they had (ADR 0074's amendment for reloads).

use std::{error, fmt};

use achart_host::Runtime;
use achart_host::manifest::{Permission, Role};
use achart_host_wasmtime::WasmtimeRuntime;

use super::loading::{Load, LoadKind};
use super::{Host, Loaded, ReadPlugin, Regranted, settings_version};
use crate::{Approval, DesktopError};

/// What a reload started again on the new module, which
/// [`PluginLoaded::result`](crate::PluginLoaded::result) carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reloaded {
    /// What started again on the new module: the plugin's nodes and its catalog, reported as
    /// [`Host::set_approval`] reports a change of grants. The nodes start again in one undo
    /// step labelled `Reload` and the plugin's name.
    pub restarted: Regranted,
    /// Whether the plugin is the app's shell and started again on the new module with the
    /// state it saved first. `false` if it isn't the shell, or if the new instance didn't
    /// start and the old one runs on.
    pub shell: bool,
}

/// Why [`Host::begin_reload`] refused a module before compiling it. The old module keeps
/// running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReloadRefused {
    /// The module's manifest names this other plugin.
    OtherPlugin(String),
    /// The module's nodes would take another role than the loaded plugin's: a panel, compute,
    /// sink or shell. Its nodes and windows would not fit what the graph holds.
    OtherRole {
        /// The loaded plugin's role.
        loaded: Role,
        /// The new module's role.
        new: Role,
    },
    /// The module's settings schema has another settings version than the loaded one's. The
    /// workspace's settings would need migrating first (ADR 0062), which a reload doesn't do
    /// yet (#331), so the app loads it at the next start.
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
}

impl fmt::Display for ReloadRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
    /// Starts reloading the loaded plugin `plugin` from the new build in `wasm`, to run with
    /// the permissions `approval` gives.
    ///
    /// The module compiles on a worker thread, and the plugin keeps running its old module
    /// meanwhile ([`is_compiling`](Self::is_compiling)). When it is ready,
    /// [`finish_loads`](Self::finish_loads) swaps it in between two steps and then:
    ///
    /// - puts the new module's commands and services on the bus;
    /// - starts the plugin's nodes again from their descriptions, in one undo step labelled
    ///   `Reload` and the plugin's name, removing any that don't start, as
    ///   [`set_approval`](Self::set_approval) does;
    /// - starts its open catalog again with the settings it opened with;
    /// - starts the app's shell again with the state it saves first, if the plugin is the
    ///   shell.
    ///
    /// The app gets the [`Reloaded`] report, or the compile error with the old module still
    /// running, in [`App::plugin_loaded`](crate::App::plugin_loaded).
    ///
    /// The plugin's kind stays its id, so an undo or a replay across the reload builds its
    /// nodes on the module loaded then, the new one (ADR 0074). The series kind of a plugin
    /// that is also a series plugin stays on its old module (#644).
    ///
    /// # Errors
    ///
    /// With the host unchanged: [`DesktopError::UnknownPlugin`] if no plugin `plugin` is
    /// loaded, [`DesktopError::Compiling`] if a load or reload of it is compiling, what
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
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        if self.loads.is_compiling(plugin) {
            return Err(DesktopError::Compiling(plugin.to_owned()));
        }
        let read = ReadPlugin::from_wasm(&wasm)?;
        if read.manifest.id != plugin {
            return Err(DesktopError::Reload(ReloadRefused::OtherPlugin(
                read.manifest.id,
            )));
        }
        refuse_replacing(loaded, &read, approval).map_err(DesktopError::Reload)?;
        let load = Load {
            read,
            approved: approval.approved.clone(),
            kind: LoadKind::Reload,
        };
        self.loads.begin(&self.runtime.compiler(), wasm, load);
        Ok(())
    }

    /// Installs `module`, the compiled build that `read` describes, in place of the plugin's
    /// old one, then starts its nodes, catalog and shell again on it.
    pub(super) fn swap_module(
        &mut self,
        read: ReadPlugin,
        module: <WasmtimeRuntime as Runtime>::Module,
        approved: Vec<Permission>,
    ) -> Result<Reloaded, DesktopError> {
        let id = read.manifest.id.clone();
        // `unload_plugin` cancels the reload, so its module arrives only while the plugin is
        // loaded. The check keeps a module from being installed for a plugin that isn't there.
        if !self.plugins.contains_key(&id) {
            return Err(DesktopError::UnknownPlugin(id));
        }
        let label = format!("Reload {}", read.manifest.display_name());
        self.install_plugin(read, module, approved);
        let restarted = self.restart_plugin(&id, label);
        let is_shell = self.shell() == Some(id.as_str());
        let shell = is_shell && self.restart_shell_on_new_module();
        Ok(Reloaded { restarted, shell })
    }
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
    let (old, new) = (
        settings_version(loaded.schema.as_ref()),
        settings_version(read.schema.as_ref()),
    );
    if old != new {
        return Err(ReloadRefused::SettingsVersion { loaded: old, new });
    }
    let newly_asked = approval.newly_asked(&read.manifest);
    if !newly_asked.is_empty() {
        return Err(ReloadRefused::NewlyAsked(newly_asked));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
