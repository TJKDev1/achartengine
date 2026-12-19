//! The plugins the scenarios run: their wasm32 builds, compiled and started as the desktop host
//! starts them.
//!
//! Each benchmark compiles its plugins in its own process, during setup (ADR 0070). Valgrind
//! shows a program fewer CPU features than the machine has, so a module Cranelift compiled
//! outside Valgrind fails to load inside it. The `.wasm` files are built once with cargo, and
//! each process compiles them again with the host's own [`WasmtimeRuntime`].

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::{Rc, Weak};
use std::sync::{Mutex, PoisonError};

use achart_core::Node;
use achart_host::manifest::{Manifest, Role};
use achart_host::{
    Grants, HostCall, HostServices, Limits, Logs, MemoryStorage, NoHostCalls, Plugin as _,
    PluginError, PluginNode, PluginSeries, PluginTool, Runtime, read_manifest,
};
use achart_host_wasmtime::{WasmtimePlugin, WasmtimeRuntime};

use crate::Error;

/// A plugin the scenarios run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Plugin {
    /// The SMA compute plugin, `plugins/sma`.
    Sma,
    /// The EMA compute plugin, `plugins/ema`.
    Ema,
    /// The alert sink plugin, `plugins/alert`.
    Alert,
    /// The trendline tool plugin, `plugins/trendline`.
    Trendline,
    /// The random-walk source test plugin, `crates/achart-host-wasmtime/test-plugins/random-walk`.
    RandomWalk,
    /// The candle series plugin, `plugins/candles`.
    Candles,
    /// The line series plugin, `plugins/line`.
    Line,
    /// The panel test plugin, `crates/achart-host-wasmtime/test-plugins/panel`.
    Panel,
}

impl Plugin {
    /// Every plugin the scenarios use, built together in one cargo call.
    pub const ALL: [Self; 8] = [
        Self::Sma,
        Self::Ema,
        Self::Alert,
        Self::Trendline,
        Self::RandomWalk,
        Self::Candles,
        Self::Line,
        Self::Panel,
    ];

    /// The plugin's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sma => "sma",
            Self::Ema => "ema",
            Self::Alert => "alert",
            Self::Trendline => "trendline",
            Self::RandomWalk => "random_walk",
            Self::Candles => "candles",
            Self::Line => "line",
            Self::Panel => "panel",
        }
    }

    /// The plugin's cargo package.
    #[must_use]
    pub const fn package(self) -> &'static str {
        match self {
            Self::Sma => "achart-plugin-sma",
            Self::Ema => "achart-plugin-ema",
            Self::Alert => "achart-plugin-alert",
            Self::Trendline => "achart-plugin-trendline",
            Self::RandomWalk => "achart-test-plugin-random-walk",
            Self::Candles => "achart-plugin-candles",
            Self::Line => "achart-plugin-line",
            Self::Panel => "achart-test-plugin-panel",
        }
    }
}

/// Fuel for each request. The SMA of a million rows takes about 10^9, so this is far above
/// what any scenario needs and never stops a call.
pub const FUEL: u64 = 1 << 40;

/// The memory each plugin may take: 1 GiB, enough for a million rows held twice.
const MEMORY_BYTES: usize = 1 << 30;

/// The quota of each plugin's store.
const STORE_QUOTA: usize = 1 << 20;

/// The release build of `plugin` for `wasm32-unknown-unknown`, as the app ships it.
///
/// The first call in a process runs one `cargo build` for all benchmark plugins together, which
/// compiles them in parallel and does nothing when the build is up to date; later calls on any
/// thread take the module from memory. The build goes to `target/bench-plugins`, because the
/// `cargo bench` running the benchmarks holds the lock on the workspace's own target directory.
///
/// # Errors
///
/// If cargo can't be run, the build fails, or a module can't be read.
pub fn wasm(plugin: Plugin) -> Result<Vec<u8>, Error> {
    static BUILT: Mutex<BTreeMap<Plugin, Vec<u8>>> = Mutex::new(BTreeMap::new());
    // Held through the build, so tests on other threads wait for it instead of building the
    // plugins again. A thread that panicked while holding it left the map whole.
    let mut built = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(wasm) = built.get(&plugin) {
        return Ok(wasm.clone());
    }
    let workspace = workspace_dir()?;
    let target_dir = workspace.join("target/bench-plugins");
    let mut command = Command::new(env!("CARGO"));
    command
        .args(["build", "--locked", "--release"])
        .args(["--target", "wasm32-unknown-unknown"]);
    for each in Plugin::ALL {
        command.args(["-p", each.package()]);
    }
    let status = command
        .arg("--target-dir")
        .arg(&target_dir)
        .env("CARGO_INCREMENTAL", "0")
        .current_dir(&workspace)
        .status()
        .map_err(|error| Error::context("running cargo", error))?;
    if !status.success() {
        return Err(Error::new(
            "building benchmark plugins for wasm32 failed; see cargo's output above",
        ));
    }
    for each in Plugin::ALL {
        let file = target_dir.join(format!(
            "wasm32-unknown-unknown/release/{}.wasm",
            each.package().replace('-', "_")
        ));
        let bytes = std::fs::read(&file)
            .map_err(|error| Error::context(&file.display().to_string(), error))?;
        built.insert(each, bytes);
    }
    built
        .get(&plugin)
        .cloned()
        .ok_or_else(|| Error::new(format!("missing built module for `{}`", plugin.package())))
}

/// The workspace this crate is in: the folder above `bench/`.
fn workspace_dir() -> Result<PathBuf, Error> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::new("the bench crate has no parent folder"))
}

/// The module type of the host's runtime: wasmtime's `Module`.
pub type Module = <WasmtimeRuntime as Runtime>::Module;

/// A series plugin as the host runs it.
pub type SeriesPlugin = PluginSeries<Shared<NoHostCalls>>;

/// A plugin compiled with the desktop host's runtime, ready to start.
///
/// It is a [`Runtime`] itself, which starts instances of its module through the host's and
/// keeps a weak handle on each, so a memory scenario can read their memories.
#[derive(Debug)]
pub struct Compiled {
    /// The runtime, with the host's `Config` from [`WasmtimeRuntime::new`].
    pub runtime: WasmtimeRuntime,
    /// The compiled module.
    pub module: Module,
    /// The module's manifest, read once.
    manifest: Manifest,
    /// The instances started from the module. Weak, so an instance a scenario drops is freed.
    instances: RefCell<Vec<Weak<dyn LinearMemory>>>,
}

impl Compiled {
    /// Builds `plugin` if it isn't built yet and compiles it with Cranelift.
    ///
    /// # Errors
    ///
    /// If the build fails or wasmtime refuses the module.
    pub fn new(plugin: Plugin) -> Result<Self, Error> {
        Self::from_wasm(&wasm(plugin)?)
    }

    /// Compiles `wasm` with Cranelift.
    ///
    /// # Errors
    ///
    /// If wasmtime refuses the module.
    pub fn from_wasm(wasm: &[u8]) -> Result<Self, Error> {
        let (runtime, module) = compile_module(wasm)?;
        let manifest = read_manifest(wasm).map_err(|error| Error::context("manifest", error))?;
        Ok(Self {
            runtime,
            module,
            manifest,
            instances: RefCell::new(Vec::new()),
        })
    }

    /// The plugin as a graph node with `settings`, started and initialised. Its host calls are
    /// answered as the desktop host answers them, with a store in memory and every permission
    /// it asks for granted.
    ///
    /// # Errors
    ///
    /// If the plugin isn't a compute or sink plugin, or it fails to start or to answer Init.
    pub fn node(&self, settings: &[u8]) -> Result<Box<dyn Node>, Error> {
        Ok(Box::new(self.plugin_node(settings)?))
    }

    /// [`node`](Self::node), as the host's own type.
    ///
    /// # Errors
    ///
    /// As [`node`](Self::node).
    pub fn plugin_node(&self, settings: &[u8]) -> Result<PluginNode<Shared>, Error> {
        let manifest = &self.manifest;
        let role = [Role::Compute, Role::Sink]
            .into_iter()
            .find(|role| manifest.roles.contains(role))
            .ok_or_else(|| Error::new(format!("`{}` isn't a node", manifest.id)))?;
        let grants = Grants::new(manifest, &manifest.permissions);
        let services = HostServices::new(Logs::new(), grants).with_storage(
            &manifest.id,
            Rc::new(RefCell::new(MemoryStorage::new(STORE_QUOTA))),
        );
        let link = services.link();
        let plugin = self.start(services)?;
        PluginNode::new(plugin, role, settings, FUEL, link)
            .map_err(|error| Error::context("Init", error))
    }

    /// The plugin as a drawing tool, started.
    ///
    /// # Errors
    ///
    /// If the plugin isn't a tool, or it fails to start.
    pub fn tool(&self) -> Result<PluginTool<Shared>, Error> {
        let manifest = &self.manifest;
        if !manifest.roles.contains(&Role::Tool) {
            return Err(Error::new(format!("`{}` isn't a tool", manifest.id)));
        }
        let services = HostServices::new(Logs::new(), Grants::new(manifest, &[]));
        let plugin = self.start(services)?;
        Ok(PluginTool::new(plugin, manifest.id.clone(), FUEL))
    }

    /// The plugin as a series, started and not yet bound.
    ///
    /// # Errors
    ///
    /// If the plugin isn't a series plugin, or it fails to start.
    pub fn series(&self) -> Result<SeriesPlugin, Error> {
        let manifest = &self.manifest;
        if !manifest.roles.contains(&Role::Series) {
            return Err(Error::new(format!("`{}` isn't a series", manifest.id)));
        }
        PluginSeries::start_with_limits(self, &self.module, limits(), manifest.id.clone(), FUEL)
            .map_err(|error| Error::context("starting a series", error))
    }

    /// The bytes of linear memory of every instance of the module that is still running, as
    /// wasmtime holds them. DHAT doesn't see them, because wasmtime maps each memory itself
    /// (ADR 0070).
    #[must_use]
    pub fn linear_memory_bytes(&self) -> usize {
        self.instances
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .map(|plugin| plugin.bytes())
            .sum()
    }

    /// The module's manifest.
    #[must_use]
    pub const fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Starts an instance whose host calls `host` answers.
    ///
    /// # Errors
    ///
    /// If wasmtime can't start the instance.
    pub fn start<H: HostCall + 'static>(&self, host: H) -> Result<Shared<H>, Error> {
        self.instantiate(&self.module, limits(), host)
            .map_err(|error| Error::context("instantiating", error))
    }
}

impl Runtime for Compiled {
    type Module = Module;
    type Plugin<H: HostCall + 'static> = Shared<H>;

    fn load(&self, wasm: &[u8]) -> Result<Module, PluginError> {
        self.runtime.load(wasm)
    }

    fn instantiate<H: HostCall + 'static>(
        &self,
        module: &Module,
        limits: Limits,
        host: H,
    ) -> Result<Shared<H>, PluginError> {
        let plugin = Rc::new(RefCell::new(
            self.runtime.instantiate(module, limits, host)?,
        ));
        let mut instances = self.instances.borrow_mut();
        instances.retain(|instance| instance.strong_count() > 0);
        let weak = Rc::downgrade(&plugin);
        instances.push(weak);
        Ok(Shared(plugin))
    }
}

/// A plugin instance that a node, a tool or a series runs while a scenario keeps a handle on
/// it, to read the size of its memory.
#[derive(Debug)]
pub struct Shared<H: 'static = HostServices>(Rc<RefCell<WasmtimePlugin<H>>>);

/// What holds a plugin instance's linear memory.
trait LinearMemory: fmt::Debug {
    /// The size of the instance's linear memory in bytes, as wasmtime bounds its reads.
    fn bytes(&self) -> usize;
}

impl<H: HostCall + 'static> LinearMemory for RefCell<WasmtimePlugin<H>> {
    /// The host's API has no call for the size, so it is found by reading one byte at the end
    /// of each candidate size, in a binary search over the 65,536 pages a 32-bit memory can
    /// have.
    fn bytes(&self) -> usize {
        let reads_at = |address: u64| {
            let Ok(address) = u32::try_from(address) else {
                return false;
            };
            let mut byte = [0];
            self.borrow_mut().read(address, &mut byte).is_ok()
        };
        // The most pages that read, and the fewest that don't.
        let (mut readable, mut unreadable) = (0_u64, 1_u64 << 16);
        while unreadable - readable > 1 {
            let pages = u64::midpoint(readable, unreadable);
            if reads_at(pages * PAGE - 1) {
                readable = pages;
            } else {
                unreadable = pages;
            }
        }
        usize::try_from(readable * PAGE).unwrap_or(usize::MAX)
    }
}

/// The size of a page of wasm memory: 64 KiB.
const PAGE: u64 = 1 << 16;

impl<H: HostCall + 'static> achart_host::Plugin for Shared<H> {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        self.0.borrow_mut().call(name, args)
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        self.0.borrow_mut().read(ptr, buffer)
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        self.0.borrow_mut().write(ptr, bytes)
    }

    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.0.borrow_mut().set_fuel(fuel)
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        self.0.borrow().fuel()
    }
}

/// The folder of the module cache in the prepared folder, which `benches/counts.rs` empties
/// before each run.
pub const MODULE_CACHE: &str = "modules";

/// The host's runtime with its module cache (ADR 0071): in the prepared folder if there is
/// one, and in `target/bench-modules` otherwise.
///
/// # Errors
///
/// If the cache's folder can't be created, or wasmtime can't set up a compiler.
pub fn cached_runtime() -> Result<WasmtimeRuntime, Error> {
    // Signs the cache's entries. The cache holds only modules the benchmarks compiled, so the
    // key guards nothing secret.
    const KEY: [u8; 32] = *b"achart-bench-module-cache-key!!!";
    let folder = match crate::prepared_folder() {
        Some(prepared) => prepared.join(MODULE_CACHE),
        None => workspace_dir()?.join("target/bench-modules"),
    };
    WasmtimeRuntime::with_cache(folder, &KEY)
        .map_err(|error| Error::context("the module cache", error))
}

/// The host's runtime that compiles the scenarios' plugins: [`cached_runtime`] in the counted
/// benchmarks, which share the prepared folder's cache, and one without a cache otherwise.
#[cfg(not(test))]
fn scenario_runtime() -> Result<WasmtimeRuntime, Error> {
    if crate::prepared_folder().is_some() {
        cached_runtime()
    } else {
        WasmtimeRuntime::new().map_err(|error| Error::context("wasmtime", error))
    }
}

/// Compiles `wasm` on a fresh runtime. Under `cfg(test)`, reuses modules compiled earlier in
/// the same process so `achart-bench` unit tests don't recompile every plugin per scenario
/// while keeping benchmarks (including Valgrind runs) isolated.
fn compile_module(wasm: &[u8]) -> Result<(WasmtimeRuntime, Module), Error> {
    #[cfg(test)]
    {
        static COMPILED: Mutex<BTreeMap<Vec<u8>, (WasmtimeRuntime, Module)>> =
            Mutex::new(BTreeMap::new());
        let mut cache = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = cache.get(wasm) {
            return Ok(cached.clone());
        }
        let runtime = WasmtimeRuntime::new().map_err(|error| Error::context("wasmtime", error))?;
        let module = runtime
            .load(wasm)
            .map_err(|error| Error::context("compiling", error))?;
        cache.insert(wasm.to_vec(), (runtime.clone(), module.clone()));
        Ok((runtime, module))
    }
    #[cfg(not(test))]
    {
        let runtime = scenario_runtime()?;
        let module = runtime
            .load(wasm)
            .map_err(|error| Error::context("compiling", error))?;
        Ok((runtime, module))
    }
}

/// The limits of each plugin: [`FUEL`] for its start function, [`MEMORY_BYTES`] of memory and
/// no deadline, since the scenarios never tick the epoch.
fn limits() -> Limits {
    Limits {
        fuel: FUEL,
        memory_bytes: MEMORY_BYTES,
        deadline_ticks: None,
    }
}
