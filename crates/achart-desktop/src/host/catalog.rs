//! The catalogs of the sources the app's symbol picker lists: opened, stepped and closed by the
//! host, outside the graph (ADR 0067).

use std::cell::RefCell;
use std::rc::Rc;

use achart_core::{NodeError, Timestamp};
use achart_host::catalog::SERVICE;
use achart_host::{Grants, HostServices, Limits, PluginCatalog, Runtime, StorageBackend};
use achart_host_wasmtime::WasmtimePlugin;

use super::{FUEL_PER_REQUEST, Host, MEMORY_BYTES, YourDefaults};
use crate::DesktopError;
use crate::storage::FileStorage;

/// A source's catalog on wasmtime.
pub(super) type Catalog = PluginCatalog<WasmtimePlugin<HostServices>>;

/// A catalog that failed while the host stepped it, which the host closed. Its pending
/// requests failed with the error, and the app opens it again the next time its picker opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogFailed {
    /// The plugin whose catalog it was.
    pub plugin: String,
    /// Why it failed, such as a trap or running out of fuel.
    pub error: NodeError,
}

impl Host {
    /// Opens the catalog of the loaded plugin `plugin`, a source that provides
    /// `source.catalog`, if it isn't open yet, as the app does when its symbol picker opens on
    /// the source, for each source the user pinned, and for one the user moves to (ADR 0067).
    ///
    /// The catalog resolves its settings from the plugin's defaults, the workspace's copy of
    /// your defaults and the workspace's values. A workspace with no node of the plugin has no
    /// copy yet, so `your_defaults`, the plugin's section of the preferences file, stands in
    /// for it. The catalog runs with the plugin's grants, serves the app over the bus, keeps its
    /// store apart from its nodes' and outside the workspace, and gets no commands. It gets no
    /// network yet (#430). It isn't a node, so nothing it does reaches the graph, the journal
    /// or the undo history.
    ///
    /// The app sends it a request for each page with [`Bus::call_catalog`] on
    /// [`bus`](Self::bus), and [`step_catalogs`](Self::step_catalogs) runs it.
    ///
    /// [`Bus::call_catalog`]: achart_host::Bus::call_catalog
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`] if no plugin with that id is loaded,
    /// [`DesktopError::Settings`] if its settings don't resolve, such as for a plugin without a
    /// settings schema, [`DesktopError::Plugin`] if wasmtime can't start it, and
    /// [`DesktopError::Node`] if it doesn't provide `source.catalog`, its node has inputs, or
    /// its catalog doesn't start ([`PluginCatalog::open`]).
    pub fn open_catalog(
        &mut self,
        plugin: &str,
        your_defaults: YourDefaults<'_>,
    ) -> Result<(), DesktopError> {
        if self.catalogs.contains_key(plugin) {
            return Ok(());
        }
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        if loaded.services.provided(SERVICE).is_none() {
            return Err(DesktopError::Node(NodeError {
                message: format!("`{plugin}` doesn't provide {SERVICE}"),
            }));
        }
        let settings = self.catalog_settings(plugin, your_defaults)?;
        let id = &loaded.manifest.id;
        let storage: Rc<RefCell<dyn StorageBackend>> =
            Rc::<RefCell<FileStorage>>::clone(&self.catalog_storage);
        let services = HostServices::new(
            self.logs.clone(),
            Grants::new(&loaded.manifest, &loaded.approved),
        )
        .with_storage(id, storage)
        .with_bus(self.bus.clone())
        .with_services(id, loaded.services.clone())
        .for_catalog();
        let link = services.link();
        let limits = Limits {
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            deadline_ticks: None,
        };
        let instance = self.runtime.instantiate(&loaded.module, limits, services)?;
        let seed = self.catalog_seeds.next_u64();
        let catalog = PluginCatalog::open(instance, &settings, FUEL_PER_REQUEST, seed, link)?;
        self.catalogs.insert(plugin.to_owned(), catalog);
        Ok(())
    }

    /// Closes the catalog of `plugin`, failing the requests it hasn't answered. Returns whether
    /// it was open.
    pub fn close_catalog(&mut self, plugin: &str) -> bool {
        self.catalogs.remove(plugin).is_some()
    }

    /// Closes every catalog, as the app does when its picker closes.
    pub fn close_catalogs(&mut self) {
        self.catalogs.clear();
    }

    /// The plugins whose catalogs are open, in id order.
    pub fn open_catalogs(&self) -> impl Iterator<Item = &str> {
        self.catalogs.keys().map(String::as_str)
    }

    /// Delivers the bus, runs each open catalog that a request or a host call's result waits
    /// for at `now`, the step time, and delivers again, so the answers they sent reach their
    /// replies. The app calls it while its picker is open, as often as it steps the graph or
    /// more. A catalog that fails is closed, and returned.
    ///
    /// `now` must not go back, as for [`step`](Self::step).
    #[must_use = "a catalog that failed is closed, which the picker shows"]
    pub fn step_catalogs(&mut self, now: Timestamp) -> Vec<CatalogFailed> {
        self.deliver();
        let mut failed = Vec::new();
        self.catalogs.retain(|plugin, catalog| {
            if !catalog.has_work() {
                return true;
            }
            match catalog.update(now) {
                Ok(()) => true,
                Err(error) => {
                    failed.push(CatalogFailed {
                        plugin: plugin.clone(),
                        error,
                    });
                    false
                }
            }
        });
        self.deliver();
        failed
    }
}

#[cfg(test)]
mod tests;
