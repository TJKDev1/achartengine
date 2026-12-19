//! The tool plugins the app loaded and the one it made active, which the shell's Installed lists
//! so a rail can show the drawing tools and mark the active one (ADR 0048, ADR 0064).

use achart_abi::shell::ToolPlugin;
use achart_host::manifest::Role;
use achart_host::{Runtime as _, read_manifest};

use super::Host;
use crate::DesktopError;

impl Host {
    /// Compiles the tool plugin in `wasm`, or takes it from the module cache, and returns its id,
    /// the kind of drawing it makes.
    ///
    /// The shell doesn't hear of it until the app sends Installed again with
    /// [`shell_installed`](Self::shell_installed).
    ///
    /// # Errors
    ///
    /// [`DesktopError::Plugin`] if the manifest doesn't read or wasmtime can't compile the
    /// module, [`DesktopError::NotATool`] if the plugin has no tool role, and
    /// [`DesktopError::AlreadyLoaded`] if a tool of its id is.
    pub fn load_tool_plugin(&mut self, wasm: &[u8]) -> Result<String, DesktopError> {
        let manifest = read_manifest(wasm)?;
        if !manifest.roles.contains(&Role::Tool) {
            return Err(DesktopError::NotATool(manifest.id));
        }
        if self.tool_plugins.contains_key(&manifest.id) {
            return Err(DesktopError::AlreadyLoaded(manifest.id));
        }
        // Compile now, so a broken module fails here and not once the shell offers it.
        let _module = self.runtime.load(wasm)?;
        let id = manifest.id.clone();
        self.tool_plugins.insert(id.clone(), manifest);
        Ok(id)
    }

    /// Makes the loaded tool plugin `tool` the one the next press on a chart draws with, or
    /// makes none active with `None`.
    ///
    /// The shell gets Installed again if that changed what it has, so its rail marks the tool
    /// on the next View. A tool loaded since the shell's last Installed stays unmarked, since
    /// that Installed doesn't list it, until the app sends Installed again with
    /// [`shell_installed`](Self::shell_installed).
    ///
    /// # Errors
    ///
    /// [`DesktopError::NotATool`] if no tool plugin of that id is loaded, and the active tool
    /// stays as it was.
    pub fn set_active_tool(&mut self, tool: Option<&str>) -> Result<(), DesktopError> {
        if let Some(tool) = tool
            && !self.tool_plugins.contains_key(tool)
        {
            return Err(DesktopError::NotATool(tool.to_owned()));
        }
        self.active_tool = tool.map(ToOwned::to_owned);
        self.refresh_installed_states();
        Ok(())
    }

    /// The active tool plugin's id, if one is active.
    #[must_use]
    pub fn active_tool(&self) -> Option<&str> {
        self.active_tool.as_deref()
    }

    /// Each loaded tool plugin, by id, with its display name, as Installed lists them.
    pub(super) fn tool_list(&self) -> Vec<ToolPlugin> {
        self.tool_plugins
            .iter()
            .map(|(id, manifest)| ToolPlugin {
                plugin: id.clone(),
                name: manifest.display_name().to_owned(),
            })
            .collect()
    }
}
