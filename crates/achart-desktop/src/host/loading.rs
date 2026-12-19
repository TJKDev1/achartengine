//! Loading a plugin whose module compiles on a worker thread, so the windows keep drawing
//! while Cranelift runs (#519, ADR 0074).
//!
//! [`Host::begin_load`] reads the plugin's sections on the event loop and hands its bytes to a
//! thread, which compiles them through the [`ModuleCompiler`] or takes them from the module
//! cache (ADR 0071), sends the module back and rings the loop. The loop calls
//! [`Host::finish_loads`], which puts each plugin among the loaded ones between two steps, as
//! [`Host::load_plugin`] does, so a load never lands in the middle of a step.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use achart_host::manifest::Permission;
use achart_host::{PluginError, Runtime};
use achart_host_wasmtime::{ModuleCompiler, WasmtimeRuntime};

use super::{Host, ReadPlugin};
use crate::DesktopError;
use crate::net::Wake;

/// How a load that [`Host::begin_load`] started ended, which [`Host::finish_loads`] returns
/// and the event loop passes to [`App::plugin_loaded`](crate::App::plugin_loaded).
#[derive(Debug)]
pub struct PluginLoaded {
    /// The plugin's id, as `begin_load` returned it.
    pub plugin: String,
    /// `Ok` once the plugin is loaded. [`DesktopError::Plugin`] if wasmtime couldn't compile
    /// its module, and [`DesktopError::AlreadyLoaded`] if a plugin with its id was loaded by
    /// another way while it compiled, such as a series plugin. Either way the host is as it was
    /// before the load began, and whatever ran under the id runs on.
    pub result: Result<(), DesktopError>,
}

/// The loads compiling on worker threads, and the channel their modules come back on.
pub(crate) struct Loads {
    /// Numbers each load, so a module that arrives for a load the app cancelled, or for an
    /// earlier load of a plugin the app began loading again, is dropped.
    next_ticket: u64,
    /// The loads still compiling, by plugin id. At most one per plugin.
    compiling: BTreeMap<String, Compiling>,
    sender: Sender<Compiled>,
    modules: Receiver<Compiled>,
    /// What a worker rings once it has sent its module. The event loop sets it to wake itself.
    wake: Wake,
}

/// A load waiting for its module.
struct Compiling {
    ticket: u64,
    read: ReadPlugin,
    approved: Vec<Permission>,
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
        }
    }
}

impl Loads {
    /// What rings when a module arrives. The event loop sets it to wake itself.
    pub(crate) fn wake(&self) -> &Wake {
        &self.wake
    }

    /// Whether a load of plugin `id` is compiling.
    pub(crate) fn is_compiling(&self, id: &str) -> bool {
        self.compiling.contains_key(id)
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
                // The receiver lives as long as the host; once it's gone no one wants the module.
                let _host_gone = sender.send(Compiled {
                    ticket,
                    plugin,
                    module,
                });
                wake.ring();
            }
        };
        let started = thread::Builder::new()
            .name("achart-plugin-compile".into())
            .spawn(job);
        if started.is_err() {
            // The system has no thread to give. A load that stalls the windows beats none, and
            // the module still arrives through the channel, so the loop finishes it as any
            // other.
            let module = compiler.load(wasm);
            let _same_host = self.sender.send(Compiled {
                ticket,
                plugin,
                module,
            });
            self.wake.ring();
        }
    }
}

impl fmt::Debug for Loads {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Loads")
            .field("compiling", &self.compiling.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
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
    /// The errors of [`load_plugin`](Self::load_plugin) that its sections show at once, with
    /// the host unchanged: [`DesktopError::Plugin`] if the manifest, settings schema, services
    /// or commands don't read, [`DesktopError::NotANode`] if the plugin has no node role,
    /// [`DesktopError::AlreadyLoaded`] if a plugin with its id is loaded, and
    /// [`DesktopError::Compiling`] if a load of a plugin with its id is compiling. A module that
    /// doesn't compile is reported by `finish_loads`.
    pub fn begin_load(
        &mut self,
        wasm: Vec<u8>,
        approved: Vec<Permission>,
    ) -> Result<String, DesktopError> {
        let read = ReadPlugin::from_wasm(&wasm)?;
        let id = read.manifest.id.clone();
        self.check_free(&id)?;
        let ticket = self.loads.next_ticket;
        self.loads.next_ticket += 1;
        self.loads
            .spawn(&self.runtime.compiler(), id.clone(), ticket, &wasm.into());
        self.loads.compiling.insert(
            id.clone(),
            Compiling {
                ticket,
                read,
                approved,
            },
        );
        Ok(id)
    }

    /// Loads each plugin whose module arrived since the last call, in the order they arrived,
    /// and returns how each load ended. A module for a load that was cancelled is dropped and
    /// reported nowhere.
    pub fn finish_loads(&mut self) -> Vec<PluginLoaded> {
        self.loads.wake.clear();
        let arrived: Vec<Compiled> = self.loads.modules.try_iter().collect();
        let mut finished = Vec::new();
        for Compiled {
            ticket,
            plugin,
            module,
        } in arrived
        {
            // A module for a cancelled load, or for an earlier load of a plugin the app
            // began loading again, while the newer load waits on.
            if self
                .loads
                .compiling
                .get(&plugin)
                .is_none_or(|compiling| compiling.ticket != ticket)
            {
                continue;
            }
            let Some(compiling) = self.loads.compiling.remove(&plugin) else {
                continue;
            };
            let result = module.map_err(DesktopError::Plugin).and_then(|module| {
                if self.plugins.contains_key(&plugin) {
                    return Err(DesktopError::AlreadyLoaded(plugin.clone()));
                }
                self.install_plugin(compiling.read, module, compiling.approved);
                Ok(())
            });
            finished.push(PluginLoaded { plugin, result });
        }
        finished
    }

    /// Whether a load of plugin `id` that [`begin_load`](Self::begin_load) started is still
    /// compiling.
    #[must_use]
    pub fn is_compiling(&self, id: &str) -> bool {
        self.loads.is_compiling(id)
    }

    /// Cancels the load of plugin `id` that [`begin_load`](Self::begin_load) started, if it
    /// is compiling, and returns whether it was. The worker runs to the end, since Cranelift
    /// can't be stopped, and [`finish_loads`](Self::finish_loads) drops its module. The module
    /// cache keeps the module, so loading the plugin again doesn't compile it again.
    pub fn cancel_load(&mut self, id: &str) -> bool {
        self.loads.compiling.remove(id).is_some()
    }
}

#[cfg(test)]
mod tests;
