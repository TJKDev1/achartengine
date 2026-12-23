//! The palette's providers: plugins that serve `palette.search` or `palette.ask`, each run as an
//! instance outside the graph while the palette is open (ADR 0075).

use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::commands::Command;
use achart_abi::services::{Version, VersionRange};
use achart_abi::{Settings, SettingsCodec};
use achart_core::{NodeError, Timestamp};
use achart_host::manifest::{Manifest, Permission};
use achart_host::palette::{ASK_SERVICE, SEARCH_SERVICE};
use achart_host::{
    Grants, HostServices, InstanceRole, Limits, MemoryStorage, NetBackend, PaletteStorage,
    PluginPalette, Runtime, StorageBackend,
};
use achart_host_wasmtime::WasmtimePlugin;

use super::{FUEL_PER_REQUEST, Host, MEMORY_BYTES, YourDefaults, note_start};
use crate::DesktopError;
use crate::net::Network;

/// A palette instance on wasmtime.
type Instance = PluginPalette<WasmtimePlugin<HostServices>>;

/// The palette instances' stores, in memory: each lasts while the app runs, and a provider's is
/// cleared when its module changes.
pub(super) type PaletteStores = Rc<RefCell<PaletteStorage<MemoryStorage>>>;

/// The most each provider may keep in its palette store.
pub(super) const PALETTE_STORE_BYTES: usize = 1 << 20;

/// The contract versions the host takes (ADR 0075): `^0.1` of `palette.search` and `^0.2` of
/// `palette.ask`, which gained the plugin command step (#512).
const SEARCH_RANGE: &str = "^0.1";
const ASK_RANGE: &str = "^0.2";

/// A running palette instance and the settings it started with, which
/// [`set_approval`](Host::set_approval) starts it with again.
pub(super) struct OpenPalette {
    instance: Instance,
    settings: Vec<u8>,
}

/// A loaded plugin that serves the palette, as [`Host::palette_providers`] lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteProvider {
    /// The plugin's id.
    pub plugin_id: String,
    /// The plugin's name, or its id when its manifest gives none.
    pub name: String,
    /// The plugin's manifest, which says whether it has network.
    pub manifest: Manifest,
    /// The plugin's commands, which its rows may run.
    pub commands: Vec<Command>,
    /// Whether it serves a version of `palette.search` the host takes.
    pub search: bool,
    /// Whether it serves a version of `palette.ask` the host takes.
    pub ask: bool,
}

/// A palette instance that failed while the host stepped it, which the host stopped. Its
/// requests failed with the error, and it starts again the next time the palette opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteProviderFailed {
    /// The plugin whose instance it was.
    pub plugin: String,
    /// Why it failed, such as a trap or running out of fuel.
    pub error: NodeError,
}

impl Host {
    /// The loaded plugins that serve `palette.search` or `palette.ask` at a version the host
    /// takes, `^0.1` of search and `^0.2` of Ask, in id order. A plugin built for another
    /// version of both is left out, and gets no palette request.
    #[must_use]
    pub fn palette_providers(&self) -> Vec<PaletteProvider> {
        self.plugins
            .values()
            .filter_map(|loaded| {
                let search = serves(loaded, SEARCH_SERVICE);
                let ask = serves(loaded, ASK_SERVICE);
                (search || ask).then(|| PaletteProvider {
                    plugin_id: loaded.manifest.id.clone(),
                    name: loaded.manifest.display_name().to_owned(),
                    manifest: loaded.manifest.clone(),
                    commands: loaded.commands.commands.clone(),
                    search,
                    ask,
                })
            })
            .collect()
    }

    /// Starts the palette instance of the loaded plugin `plugin`, if it isn't running, as the
    /// app does for each of [`palette_providers`](Self::palette_providers) when the palette
    /// opens (ADR 0075).
    ///
    /// The instance resolves its settings as a catalog does
    /// ([`open_catalog`](Self::open_catalog)), or starts with none if the plugin has no
    /// settings schema. It runs with the plugin's grants less those a palette instance never
    /// gets, reaches the network under the plugin's id, and keeps a store of its own, apart
    /// from its nodes' and its catalog's, which is cleared when the plugin's module changes.
    /// Nothing it does reaches the graph, the journal or the undo history.
    ///
    /// The app sends it requests with [`Bus::call_palette`](achart_host::Bus::call_palette)
    /// on [`bus`](Self::bus), and
    /// [`step_palette_providers`](Self::step_palette_providers) runs it.
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`] if no plugin with that id is loaded,
    /// [`DesktopError::Settings`] if its settings don't resolve, [`DesktopError::Plugin`] if
    /// wasmtime can't start it, and [`DesktopError::Node`] if it serves neither contract at a
    /// version the host takes or its instance doesn't start ([`PluginPalette::open`]).
    pub fn open_palette_provider(
        &mut self,
        plugin: &str,
        your_defaults: YourDefaults<'_>,
    ) -> Result<(), DesktopError> {
        if self.palettes.contains_key(plugin) {
            return Ok(());
        }
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        if !serves(loaded, SEARCH_SERVICE) && !serves(loaded, ASK_SERVICE) {
            return Err(DesktopError::Node(NodeError {
                message: format!(
                    "`{plugin}` serves neither {SEARCH_SERVICE} at {SEARCH_RANGE} nor {ASK_SERVICE} at \
                     {ASK_RANGE}"
                ),
            }));
        }
        let settings = if loaded.schema.is_some() {
            self.catalog_settings(plugin, your_defaults)?
        } else {
            Settings::new()
                .encode()
                .map_err(|_too_large| super::StackError::Unencodable)?
        };
        let instance = self.start_palette(plugin, &settings)?;
        self.palettes
            .insert(plugin.to_owned(), OpenPalette { instance, settings });
        Ok(())
    }

    /// Stops every palette instance, as the app does when the palette closes. The requests
    /// they hold fail, and their connections and event streams close.
    pub fn close_palette_providers(&mut self) {
        self.palettes.clear();
    }

    /// The plugins whose palette instances are running, in id order.
    pub fn running_palette_providers(&self) -> impl Iterator<Item = &str> {
        self.palettes.keys().map(String::as_str)
    }

    /// The permissions whose absence made the host refuse a call of `plugin`'s palette
    /// instance since the app's latest request reached it, each once. Empty if it isn't
    /// running.
    ///
    /// A `Denied` answer is only the plugin's claim, so the app offers to review its grants
    /// only when this isn't empty, as for a catalog
    /// ([`catalog_refused_permissions`](Self::catalog_refused_permissions)).
    #[must_use]
    pub fn palette_refused_permissions(&self, plugin: &str) -> Vec<Permission> {
        self.palettes
            .get(plugin)
            .map(|open| open.instance.refused_permissions())
            .unwrap_or_default()
    }

    /// Passes on what the network received, delivers the bus, runs each palette instance that
    /// a request or a host call's result waits for at `now`, and delivers again, so the
    /// answers they sent reach their replies. The app calls it while the palette is open, as
    /// [`step_catalogs`](Self::step_catalogs) for catalogs. An instance that fails is
    /// stopped, and returned.
    ///
    /// `now` must not go back, as for [`step`](Self::step).
    #[must_use = "an instance that failed is stopped, which the palette shows"]
    pub fn step_palette_providers(&mut self, now: Timestamp) -> Vec<PaletteProviderFailed> {
        self.network.borrow_mut().deliver();
        self.deliver();
        let mut failed = Vec::new();
        self.palettes.retain(|plugin, open| {
            if !open.instance.has_work() {
                return true;
            }
            match open.instance.update(now) {
                Ok(()) => true,
                Err(error) => {
                    let record = open.instance.link().stop_record();
                    record.keep(InstanceRole::Palette);
                    failed.push(PaletteProviderFailed {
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

    /// Stops the running palette instance of `plugin` and starts it again with the settings
    /// it started with and the plugin's grants now. Returns whether it was running.
    ///
    /// # Errors
    ///
    /// What [`open_palette_provider`](Self::open_palette_provider) reports when the instance
    /// doesn't start again. It is then stopped.
    pub(super) fn restart_palette(&mut self, plugin: &str) -> Result<bool, DesktopError> {
        let Some(OpenPalette { instance, settings }) = self.palettes.remove(plugin) else {
            return Ok(false);
        };
        // The old instance goes first, so the requests it held fail before the new one serves.
        drop(instance);
        let instance = self.start_palette(plugin, &settings)?;
        self.palettes
            .insert(plugin.to_owned(), OpenPalette { instance, settings });
        Ok(true)
    }

    /// Starts the palette instance of the loaded plugin `plugin` with `settings` and its
    /// grants now.
    fn start_palette(&mut self, plugin: &str, settings: &[u8]) -> Result<Instance, DesktopError> {
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        let id = &loaded.manifest.id;
        // A changed module finds its store empty, so an upgrade that asks for network reads no
        // query the plugin kept while it had none.
        self.palette_storage
            .borrow_mut()
            .bind_module(id, loaded.digest)
            .map_err(|error| {
                DesktopError::Node(NodeError {
                    message: format!("`{plugin}`'s palette store didn't clear: {error:?}"),
                })
            })?;
        let storage: Rc<RefCell<dyn StorageBackend>> =
            Rc::<RefCell<PaletteStorage<MemoryStorage>>>::clone(&self.palette_storage);
        let network: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<Network>>::clone(&self.network);
        let services = HostServices::new(
            self.logs.written_by(id),
            Grants::new(&loaded.manifest, &loaded.approved),
        )
        .with_storage(id, storage)
        .with_net(id, network)
        .with_bus(self.bus.clone())
        .with_services(id, loaded.services.clone())
        .for_palette();
        let link = services.link();
        let limits = Limits {
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            deadline_ticks: None,
        };
        let record = link.stop_record().clone();
        let seed = self.catalog_seeds.next_u64();
        note_start(&record, InstanceRole::Palette, || {
            let instance = self.runtime.instantiate(&loaded.module, limits, services)?;
            Ok(PluginPalette::open(
                instance,
                settings,
                FUEL_PER_REQUEST,
                seed,
                link,
            )?)
        })
    }
}

/// Whether `loaded` serves `service` at a version the host takes.
fn serves(loaded: &super::Loaded, service: &str) -> bool {
    let range = if service == ASK_SERVICE {
        ASK_RANGE
    } else {
        SEARCH_RANGE
    };
    let Ok(range) = VersionRange::parse(range) else {
        return false;
    };
    loaded
        .services
        .provided(service)
        .is_some_and(|version: Version| range.contains(version))
}

/// Empty palette stores.
pub(super) fn palette_stores() -> PaletteStores {
    Rc::new(RefCell::new(PaletteStorage::new(MemoryStorage::new(
        PALETTE_STORE_BYTES,
    ))))
}

#[cfg(test)]
mod tests;
