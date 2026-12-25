//! The catalogs of the sources the app's symbol picker lists: opened, stepped and closed by the
//! host, outside the graph (ADR 0067).

use std::cell::RefCell;
use std::rc::Rc;

use achart_core::{NodeError, Timestamp};
use achart_host::catalog::SERVICE;
use achart_host::manifest::Permission;
use achart_host::{
    Grants, HostServices, Limits, NetBackend, PluginCatalog, Runtime, StopSlot, StorageBackend,
};
use achart_host_wasmtime::WasmtimePlugin;

use super::{FUEL_PER_REQUEST, Host, MEMORY_BYTES, YourDefaults, note_start};
use crate::DesktopError;
use crate::net::Network;
use crate::storage::FileStorage;

/// A source's catalog on wasmtime.
type Catalog = PluginCatalog<WasmtimePlugin<HostServices>>;

/// An open catalog and the settings it opened with, which
/// [`restart_catalog`](Host::restart_catalog) opens it with again.
pub(super) struct OpenCatalog {
    pub(super) catalog: Catalog,
    settings: Vec<u8>,
}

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
    /// store apart from its nodes' and outside the workspace, and gets no commands and no
    /// secrets, as the host gives its nodes none. It reaches the network as the plugin's nodes
    /// do, under the plugin's id, so their requests share the plugin's place in the queue, and
    /// closing it closes the connections and event streams it opened. It isn't a node, so
    /// nothing it does reaches the graph, the journal or the undo history.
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
        let catalog = self.start_catalog(plugin, &settings)?;
        self.catalogs
            .insert(plugin.to_owned(), OpenCatalog { catalog, settings });
        Ok(())
    }

    /// Closes the catalog of `plugin`, failing the requests it hasn't answered and closing its
    /// connections and event streams. Returns whether it was open.
    pub fn close_catalog(&mut self, plugin: &str) -> bool {
        self.catalogs.remove(plugin).is_some()
    }

    /// Closes the open catalog of `plugin` and opens it again with the settings it opened with
    /// and the plugin's grants now, as [`set_approval`](Self::set_approval) does when they
    /// change. The requests the catalog held fail, those it was fetching an answer for once
    /// the fetch finishes, and the app asks the new one for the query's first page again,
    /// since a cursor of the old one may not hold for it. Returns whether it was open.
    ///
    /// # Errors
    ///
    /// What [`open_catalog`](Self::open_catalog) reports when the catalog doesn't start again.
    /// It is then closed.
    pub fn restart_catalog(&mut self, plugin: &str) -> Result<bool, DesktopError> {
        let Some(OpenCatalog { catalog, settings }) = self.catalogs.remove(plugin) else {
            return Ok(false);
        };
        // The old instance goes first, so the requests it held fail before the new one serves.
        drop(catalog);
        let catalog = self.start_catalog(plugin, &settings)?;
        self.catalogs
            .insert(plugin.to_owned(), OpenCatalog { catalog, settings });
        Ok(true)
    }

    /// Closes every catalog, as the app does when its picker closes.
    pub fn close_catalogs(&mut self) {
        self.catalogs.clear();
    }

    /// The plugins whose catalogs are open, in id order.
    pub fn open_catalogs(&self) -> impl Iterator<Item = &str> {
        self.catalogs.keys().map(String::as_str)
    }

    /// The permissions whose absence made the host refuse a call of `plugin`'s catalog since the
    /// app's latest request reached it, each once. Empty if the catalog isn't open.
    ///
    /// The app offers to review the plugin's grants only when a `Denied` answer comes with a
    /// permission here, and names it (ADR 0067). [`PluginCatalog::refused_permissions`] says
    /// what counts. A catalog that [`set_approval`](Self::set_approval) or
    /// [`restart_catalog`](Self::restart_catalog) starts again starts with none, as does one
    /// the app opens again.
    #[must_use]
    pub fn catalog_refused_permissions(&self, plugin: &str) -> Vec<Permission> {
        self.catalogs
            .get(plugin)
            .map(|open| open.catalog.refused_permissions())
            .unwrap_or_default()
    }

    /// Passes on what the network received, delivers the bus, runs each open catalog that a
    /// request or a host call's result waits for at `now`, the step time, and delivers again,
    /// so the answers they sent reach their replies. The app calls it while its picker is open,
    /// as often as it steps the graph or more. A response to a catalog wakes the event loop as
    /// a node's does, and the step it runs passes the response on, so the app also calls this
    /// from [`MultiWindowApp::delivered`](crate::MultiWindowApp::delivered) to answer at once.
    /// A catalog that fails is closed, and returned.
    ///
    /// `now` must not go back, as for [`step`](Self::step).
    #[must_use = "a catalog that failed is closed, which the picker shows"]
    pub fn step_catalogs(&mut self, now: Timestamp) -> Vec<CatalogFailed> {
        self.network.borrow_mut().deliver();
        self.deliver();
        let mut failed = Vec::new();
        self.catalogs.retain(|plugin, open| {
            if !open.catalog.has_work() {
                return true;
            }
            match open.catalog.update(now) {
                Ok(()) => true,
                Err(error) => {
                    let record = open.catalog.link().stop_record();
                    record.keep(StopSlot::Catalog);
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

    /// Starts the catalog of the loaded plugin `plugin` with `settings` and its grants now.
    fn start_catalog(&mut self, plugin: &str, settings: &[u8]) -> Result<Catalog, DesktopError> {
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        let id = &loaded.manifest.id;
        let tools = loaded.tools.as_ref();
        let stores = tools.map_or(&self.catalog_storage, |tools| &tools.catalogs);
        let storage: Rc<RefCell<dyn StorageBackend>> = Rc::<RefCell<FileStorage>>::clone(stores);
        let network: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<Network>>::clone(&self.network);
        let services = HostServices::new(
            self.logs.written_by(id),
            Grants::new(&loaded.manifest, &loaded.approved),
        )
        .with_storage(id, storage)
        .with_net(id, network)
        .with_bus(self.bus.clone())
        .with_services(id, loaded.services.clone())
        .for_catalog();
        let link = services.link();
        let limits = Limits {
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            deadline_ticks: None,
        };
        let record = link.stop_record().clone();
        let seed = self.catalog_seeds.next_u64();
        note_start(&record, StopSlot::Catalog, || {
            let instance = self.runtime.instantiate(&loaded.module, limits, services)?;
            Ok(PluginCatalog::open(
                instance,
                settings,
                FUEL_PER_REQUEST,
                seed,
                link,
            )?)
        })
    }
}

#[cfg(test)]
mod tests;
