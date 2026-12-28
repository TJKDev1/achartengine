//! Loading a plugin whose module compiles on a worker thread, so the windows keep drawing
//! while Cranelift runs (#519, ADR 0074).
//!
//! [`Host::begin_load`] reads the plugin's sections on the event loop and hands its bytes to a
//! thread, which compiles them through the [`ModuleCompiler`] or takes them from the module
//! cache (ADR 0071), sends the module back and rings the loop. The loop calls
//! [`Host::finish_loads`], which puts each plugin among the loaded ones between two steps, as
//! [`Host::load_plugin`] does, so a load never lands in the middle of a step. A reload that
//! [`Host::begin_reload`] started compiles the same way, and swaps the module there.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use achart_host::manifest::Permission;
use achart_host::{PluginError, Runtime};
use achart_host_wasmtime::{ModuleCompiler, WasmtimeRuntime};

use super::reload::Reload;
use super::watch::Watches;
use super::whose::DevStores;
use super::{Host, ReadPlugin, Reloaded};
use crate::DesktopError;
use crate::net::Wake;

/// How a load or reload ended, which [`Host::finish_loads`] returns and the event loop passes
/// to [`App::plugin_loaded`](crate::App::plugin_loaded).
#[derive(Debug)]
pub struct PluginLoaded {
    /// The plugin's id, as `begin_load` returned it or `begin_reload` took it.
    pub plugin: String,
    /// The outcome.
    ///
    /// `Ok(None)` is a new plugin that is now loaded; see [`Host::take_load_upgrades`] for
    /// what it changed in the open workspace. `Ok(Some(report))` is a reload that
    /// swapped the plugin's module, with what started again on it. `Err` leaves the host
    /// unchanged, and a plugin being reloaded keeps its old module: [`DesktopError::Plugin`]
    /// if the module didn't compile, or, for a reload that a
    /// [watched file](Host::watch_plugin_file) began, what
    /// [`begin_reload`](Host::begin_reload) refuses.
    pub result: Result<Option<Reloaded>, DesktopError>,
}

/// The loads and reloads compiling on worker threads, the channel their modules come back on,
/// and the watched files whose new builds begin reloads.
pub(crate) struct Loads {
    /// Numbers each load, so a module that arrives for a load the app cancelled, or for an
    /// earlier load of a plugin the app began loading again, is dropped.
    next_ticket: u64,
    /// The loads still compiling, by plugin id. At most one per plugin.
    compiling: BTreeMap<String, Compiling>,
    sender: Sender<Compiled>,
    modules: Receiver<Compiled>,
    /// What a worker rings once it has sent its module, and a watch once it has sent a build.
    /// The event loop sets it to wake itself.
    wake: Wake,
    /// The plugins' files the host watches for new builds (#261).
    pub(super) watches: Watches,
}

/// A load waiting for its module.
struct Compiling {
    ticket: u64,
    load: Load,
}

/// What a load does with its module once it arrives.
pub(super) enum Load {
    /// [`Host::begin_load`]: the plugin `read` describes isn't loaded yet, and runs with the
    /// permissions `approved` once it is.
    New {
        read: Box<ReadPlugin>,
        approved: Vec<Permission>,
        /// What a developer tool's load has besides, if one began it.
        dev: Option<DevLoad>,
    },
    /// [`Host::begin_reload`]: the module replaces the loaded plugin's.
    Reload(Box<Reload>),
}

/// What a load has that a developer tool began.
pub(super) struct DevLoad {
    /// The stores the plugin gets.
    pub(super) stores: DevStores,
    /// Whether it may upgrade nodes that the workspace had before
    /// ([`Host::may_upgrade_for_tool`]).
    pub(super) upgrade_nodes: bool,
}

impl Load {
    /// Whether the module loads a new plugin or replaces a loaded one's.
    fn kind(&self) -> LoadKind {
        match self {
            Self::New { .. } => LoadKind::New,
            Self::Reload(_) => LoadKind::Reload,
        }
    }
}

/// Whether a compiling module is for a plugin that isn't loaded yet or replaces a loaded one's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoadKind {
    /// [`Host::begin_load`]: the plugin isn't loaded yet.
    New,
    /// [`Host::begin_reload`]: the module replaces the loaded plugin's.
    Reload,
}

/// What a worker sends back: the module of the load `ticket` of `plugin`, or why it didn't
/// compile.
struct Compiled {
    ticket: u64,
    plugin: String,
    module: Result<<WasmtimeRuntime as Runtime>::Module, PluginError>,
}

impl Default for Loads {
    fn default() -> Self {
        let (sender, modules) = mpsc::channel();
        Self {
            next_ticket: 0,
            compiling: BTreeMap::new(),
            sender,
            modules,
            wake: Wake::default(),
            watches: Watches::default(),
        }
    }
}

impl Loads {
    /// The wake the event loop sets.
    pub(crate) fn wake(&self) -> &Wake {
        &self.wake
    }

    /// Whether a load of plugin `id` is compiling.
    pub(crate) fn is_compiling(&self, id: &str) -> bool {
        self.compiling.contains_key(id)
    }

    /// Whether a load of plugin `id` of `kind` is compiling.
    pub(super) fn is_compiling_as(&self, id: &str, kind: LoadKind) -> bool {
        self.compiling
            .get(id)
            .is_some_and(|compiling| compiling.load.kind() == kind)
    }

    /// Whether a developer tool began the load of plugin `id` that is compiling, or `None` if
    /// none is or it reloads a loaded plugin.
    pub(super) fn is_for_tool(&self, id: &str) -> Option<bool> {
        match &self.compiling.get(id)?.load {
            Load::New { dev, .. } => Some(dev.is_some()),
            Load::Reload(_) => None,
        }
    }

    /// The ids of the plugins whose load or reload is compiling.
    pub(super) fn ids(&self) -> impl Iterator<Item = &String> {
        self.compiling.keys()
    }

    /// Starts compiling `wasm` with `compiler` on a worker thread, for `load` of plugin `id`,
    /// which was read from it.
    pub(super) fn begin(
        &mut self,
        compiler: &ModuleCompiler,
        id: String,
        wasm: Vec<u8>,
        load: Load,
    ) {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.spawn(compiler, id.clone(), ticket, &wasm.into());
        self.compiling.insert(id, Compiling { ticket, load });
    }

    /// Compiles `wasm` with `compiler` on a worker thread for the load `ticket` of `plugin`.
    fn spawn(&self, compiler: &ModuleCompiler, plugin: String, ticket: u64, wasm: &Arc<[u8]>) {
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        let job = {
            let wasm = Arc::clone(wasm);
            let plugin = plugin.clone();
            let compiler = compiler.clone();
            move || {
                let module = compiler.load(&wasm);
                send_module(
                    &sender,
                    &wake,
                    Compiled {
                        ticket,
                        plugin,
                        module,
                    },
                );
            }
        };
        let started = thread::Builder::new()
            .name("achart-plugin-compile".into())
            .spawn(job);
        if started.is_err() {
            // No thread available: compile here, stalling the loop, rather than fail the load.
            let module = compiler.load(wasm);
            send_module(
                &self.sender,
                &self.wake,
                Compiled {
                    ticket,
                    plugin,
                    module,
                },
            );
        }
    }
}

/// Sends `compiled` to the loop and wakes it.
fn send_module(sender: &Sender<Compiled>, wake: &Wake, compiled: Compiled) {
    // The receiver lives as long as the host; once it's gone no one wants the module.
    let _host_gone = sender.send(compiled);
    wake.ring();
}

impl Host {
    /// Starts loading the plugin in `wasm` as [`load_plugin`](Self::load_plugin) does, with its
    /// module compiled on a worker thread or taken from the module cache there, and returns
    /// its id. The windows keep drawing while it compiles.
    ///
    /// The plugin isn't loaded yet: [`is_compiling`](Self::is_compiling) says it is compiling,
    /// and its id isn't among the loaded plugins, so [`add_node`](Self::add_node) refuses it.
    /// Once the module is ready, [`finish_loads`](Self::finish_loads) loads it on the event
    /// loop's thread, between two steps. The event loop of [`run`](crate::run) and
    /// [`run_windows`](crate::run_windows) calls it when the worker wakes the loop and passes
    /// each result to [`App::plugin_loaded`](crate::App::plugin_loaded).
    /// [`cancel_load`](Self::cancel_load) or [`unload_plugin`](Self::unload_plugin) cancels
    /// the load, and the module is dropped when it arrives.
    ///
    /// # Errors
    ///
    /// As [`load_plugin`](Self::load_plugin) before it compiles, with the host unchanged:
    /// [`DesktopError::Plugin`] if a section doesn't read, [`DesktopError::NotANode`],
    /// [`DesktopError::AlreadyLoaded`] and [`DesktopError::Compiling`]. A module that doesn't
    /// compile is reported by `finish_loads`.
    pub fn begin_load(
        &mut self,
        wasm: Vec<u8>,
        approved: Vec<Permission>,
    ) -> Result<String, DesktopError> {
        self.begin_load_with(None, wasm, approved)
    }

    /// [`begin_load`](Self::begin_load), for a developer tool if there is a `dev`.
    pub(super) fn begin_load_with(
        &mut self,
        dev: Option<DevLoad>,
        wasm: Vec<u8>,
        approved: Vec<Permission>,
    ) -> Result<String, DesktopError> {
        let read = ReadPlugin::from_wasm(&wasm)?;
        let id = read.manifest.id.clone();
        self.refuse_taken_id(&id)?;
        if dev.is_none() {
            self.whose.claim(&id);
        }
        let load = Load::New {
            read: Box::new(read),
            approved,
            dev,
        };
        self.loads
            .begin(&self.runtime.compiler(), id.clone(), wasm, load);
        Ok(id)
    }

    /// Finishes each load and reload whose module arrived since the last call, in the order
    /// they arrived, and returns how each ended. A module for a cancelled load is dropped and
    /// reported nowhere.
    ///
    /// It first begins the reloads that [watched files](Self::watch_plugin_file) queued. Those
    /// that [`begin_reload`](Self::begin_reload) refuses come first in the result.
    pub fn finish_loads(&mut self) -> Vec<PluginLoaded> {
        self.loads.wake.clear();
        let mut finished = self.begin_watched_reloads();
        let arrived: Vec<Compiled> = self.loads.modules.try_iter().collect();
        for Compiled {
            ticket,
            plugin,
            module,
        } in arrived
        {
            // Stale: cancelled, or replaced by a newer load of the same id.
            let current = self
                .loads
                .compiling
                .get(&plugin)
                .is_some_and(|compiling| compiling.ticket == ticket);
            let Some(compiling) = current
                .then(|| self.loads.compiling.remove(&plugin))
                .flatten()
            else {
                continue;
            };
            // No other load can take the id while this one compiles: `load_plugin` and
            // `begin_load` refuse it with `Compiling`.
            let result = match module {
                Err(error) => Err(DesktopError::Plugin(error)),
                Ok(module) => match compiling.load {
                    Load::New {
                        read,
                        approved,
                        dev,
                    } => {
                        self.install_new_plugin(*read, module, approved, dev);
                        Ok(None)
                    }
                    Load::Reload(reload) => self.swap_module(&plugin, *reload, module).map(Some),
                },
            };
            finished.push(PluginLoaded { plugin, result });
        }
        self.note_dev_loads(&finished);
        finished
    }

    /// Whether a load or reload of plugin `id` is still compiling.
    #[must_use]
    pub fn is_compiling(&self, id: &str) -> bool {
        self.loads.is_compiling(id)
    }

    /// Cancels the load or reload of plugin `id`, if it is compiling, and returns whether it
    /// was. A plugin whose reload is cancelled keeps running its old module. The worker runs to the end, since Cranelift
    /// can't be stopped, and [`finish_loads`](Self::finish_loads) drops its module. The module
    /// cache keeps the module, so loading the plugin again doesn't compile it again.
    pub fn cancel_load(&mut self, id: &str) -> bool {
        self.loads.compiling.remove(id).is_some()
    }
}

#[cfg(test)]
pub(crate) mod tests;
