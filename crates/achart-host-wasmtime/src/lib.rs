//! Native WASM runtime for the AChartEngine plugin host.
//!
//! [`WasmtimeRuntime`] implements `achart-host`'s [`Runtime`] trait on wasmtime (ADR 0005). It
//! meters fuel on every call and applies an epoch deadline in live use (ADR 0001). The epoch
//! advances only when the app calls [`Ticker::tick`], so this crate never reads a clock.
//!
//! A runtime made [`with_cache`](WasmtimeRuntime::with_cache) keeps each module it compiles in
//! a folder, and a later launch loads it from there instead of compiling it again. Its
//! [`ModuleCompiler`] fills the cache from another thread (ADR 0071).
//!
//! With the `testing` feature, the `testing` module helps a plugin's tests run its wasm
//! build beside its native one.

use core::fmt;
use std::path::PathBuf;

use achart_host::{HostCall, Limits, Plugin, PluginError, Runtime};
use wasmtime::{
    AsContext, AsContextMut, Caller, Config, Engine, Extern, Func, Instance, Linker, Memory,
    Module, ResourceLimiter, Store, StoreLimits, StoreLimitsBuilder, Trap, Val, ValType,
    WasmBacktrace,
};

pub use cache::MODULE_CACHE_BYTES;
use cache::ModuleCache;
pub use compiler::{CacheError, ModuleCompiler};

mod cache;
mod compiler;
mod digest;
#[cfg(feature = "testing")]
pub mod testing;

/// Maximum table elements a plugin may hold. [`Limits::memory_bytes`] covers linear memory only,
/// and a table of funcrefs costs the host about 8 bytes per element, so this caps tables at
/// 8 MiB. Compilers emit one table for indirect calls, far smaller than this.
const TABLE_ELEMENTS: usize = 1 << 20;

/// Runs plugins on wasmtime, compiling them with Cranelift.
#[derive(Clone)]
pub struct WasmtimeRuntime {
    /// Compiles modules on this runtime's engine, through its cache if it has one.
    compiler: ModuleCompiler,
}

impl WasmtimeRuntime {
    /// Creates a runtime with fuel metering and epoch interruption turned on, and relaxed SIMD
    /// turned off because its results differ between machines (ADR 0005). It compiles every
    /// module it loads.
    ///
    /// # Errors
    ///
    /// [`PluginError::InvalidModule`] if wasmtime can't set up a compiler for this machine.
    /// `PluginError` has no variant for engine setup, so this one is reused.
    pub fn new() -> Result<Self, PluginError> {
        Ok(Self {
            compiler: ModuleCompiler::new(engine(&config())?, None),
        })
    }

    /// Creates a runtime as [`new`](Self::new) does that keeps the modules it compiles in
    /// `folder` and loads them from there on a later launch (ADR 0071).
    ///
    /// `folder` should be in the user's local cache folder and used for nothing else. The cache
    /// creates it private to the current user and keeps at most [`MODULE_CACHE_BYTES`] in it.
    /// `key` signs each entry, and an entry signed with another key is compiled again: the app
    /// makes 32 random bytes once per install and keeps them where other programs can't read
    /// them without the user's consent, such as the macOS keychain. ADR 0071 explains why.
    ///
    /// # Errors
    ///
    /// [`CacheError::Folder`] if the folder can't be created or made private, after which the
    /// app may run on a runtime from `new`, and [`CacheError::Runtime`] for the errors of
    /// `new`.
    pub fn with_cache(folder: impl Into<PathBuf>, key: &[u8; 32]) -> Result<Self, CacheError> {
        Self::with_config(&config(), folder.into(), *key, MODULE_CACHE_BYTES)
    }

    /// A runtime on an engine made from `config`, with a cache in `folder` of `capacity`
    /// bytes, so the tests can change both.
    fn with_config(
        config: &Config,
        folder: PathBuf,
        key: [u8; 32],
        capacity: u64,
    ) -> Result<Self, CacheError> {
        let engine = engine(config).map_err(CacheError::Runtime)?;
        let cache = ModuleCache::open(folder.clone(), &engine, key, capacity).map_err(|error| {
            CacheError::Folder {
                path: folder,
                error,
            }
        })?;
        Ok(Self {
            compiler: ModuleCompiler::new(engine, Some(cache)),
        })
    }

    /// How many modules this runtime and its [`ModuleCompiler`]s have compiled. A module loaded
    /// from the cache isn't counted, so on a launch after the first this stays 0 unless a
    /// plugin changed.
    #[must_use]
    pub fn compile_count(&self) -> u64 {
        self.compiler.compile_count()
    }

    /// A handle that compiles modules into this runtime's cache from any thread, such as a
    /// plugin the user just installed, so the next launch loads it from the cache.
    #[must_use]
    pub fn compiler(&self) -> ModuleCompiler {
        self.compiler.clone()
    }

    fn engine(&self) -> &Engine {
        &self.compiler.engine
    }

    /// A handle that advances this runtime's epoch, for the app's timer.
    #[must_use]
    pub fn ticker(&self) -> Ticker {
        Ticker {
            engine: self.engine().clone(),
        }
    }
}

impl fmt::Debug for WasmtimeRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WasmtimeRuntime").finish_non_exhaustive()
    }
}

impl Runtime for WasmtimeRuntime {
    type Module = Module;
    type Plugin<H: HostCall + 'static> = WasmtimePlugin<H>;

    /// Loads the module from the cache if it has one compiled for this engine, and otherwise
    /// compiles it and keeps it there.
    fn load(&self, wasm: &[u8]) -> Result<Module, PluginError> {
        self.compiler.load(wasm)
    }

    fn instantiate<H: HostCall + 'static>(
        &self,
        module: &Module,
        limits: Limits,
        host: H,
    ) -> Result<WasmtimePlugin<H>, PluginError> {
        let state = State {
            host: Some(host),
            // One instance with one memory and one table, so the caps below are the whole budget.
            limits: WatchedLimits {
                limits: StoreLimitsBuilder::new()
                    .memory_size(limits.memory_bytes)
                    .table_elements(TABLE_ELEMENTS)
                    .instances(1)
                    .memories(1)
                    .tables(1)
                    .build(),
                memory_refused: false,
            },
        };
        let mut store = Store::new(self.engine(), state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(limits.fuel).map_err(from_wasmtime)?;
        // wasmtime saturates the deadline, so `u64::MAX` ticks never arrive.
        store.set_epoch_deadline(limits.deadline_ticks.unwrap_or(u64::MAX));

        let mut linker = Linker::new(self.engine());
        linker
            .func_wrap("achart", "host_call", host_call_import::<H>)
            .map_err(|error| invalid_module(&error))?;
        let instance = linker
            .instantiate(&mut store, module)
            .map_err(|error| instantiate_error(error, store.data().limits.memory_refused))?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(no_memory)?;
        Ok(WasmtimePlugin {
            store,
            instance,
            memory,
            deadline_ticks: limits.deadline_ticks,
        })
    }
}

/// An engine with `config`.
fn engine(config: &Config) -> Result<Engine, PluginError> {
    Engine::new(config).map_err(|error| invalid_module(&error))
}

/// The engine's settings: fuel and epochs on, relaxed SIMD off (ADR 0005).
fn config() -> Config {
    let mut config = Config::new();
    config.consume_fuel(true);
    config.epoch_interruption(true);
    config.wasm_relaxed_simd(false);
    config
}

/// Advances the epoch of the [`WasmtimeRuntime`] it came from. A call stops with
/// [`PluginError::DeadlineExceeded`] after [`Limits::deadline_ticks`] ticks.
///
/// It can be sent to another thread, so the app can tick it from a timer.
#[derive(Clone)]
pub struct Ticker {
    engine: Engine,
}

impl Ticker {
    /// Advances the epoch by one tick.
    pub fn tick(&self) {
        self.engine.increment_epoch();
    }
}

impl fmt::Debug for Ticker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ticker").finish_non_exhaustive()
    }
}

/// A plugin instance running on wasmtime.
pub struct WasmtimePlugin<H: 'static> {
    store: Store<State<H>>,
    instance: Instance,
    memory: Memory,
    deadline_ticks: Option<u64>,
}

impl<H: 'static> fmt::Debug for WasmtimePlugin<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WasmtimePlugin")
            .field("deadline_ticks", &self.deadline_ticks)
            .finish_non_exhaustive()
    }
}

impl<H: HostCall + 'static> Plugin for WasmtimePlugin<H> {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        let func = self
            .instance
            .get_func(&mut self.store, name)
            .ok_or_else(|| PluginError::NoSuchExport(name.into()))?;
        // The deadline counts from the start of each call, not from instantiation.
        if let Some(ticks) = self.deadline_ticks {
            self.store.set_epoch_deadline(ticks);
        }
        self.store.data_mut().limits.memory_refused = false;
        call_func(&mut self.store, func, name, args)
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        read_memory(&self.store, self.memory, ptr, buffer)
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        write_memory(&mut self.store, self.memory, ptr, bytes)
    }

    fn memory_refused(&self) -> bool {
        self.store.data().limits.memory_refused
    }

    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.store.set_fuel(fuel).map_err(from_wasmtime)
    }

    fn set_deadline(&mut self, ticks: Option<u64>) -> Result<Option<u64>, PluginError> {
        // `call` sets the store's deadline from this at the start of each call.
        let previous = core::mem::replace(&mut self.deadline_ticks, ticks);
        if ticks.is_none() {
            // wasmtime saturates the deadline, so `u64::MAX` ticks never arrive.
            self.store.set_epoch_deadline(u64::MAX);
        }
        Ok(previous)
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        self.store.get_fuel().map_err(from_wasmtime)
    }
}

/// What a plugin's store holds besides the instance.
struct State<H> {
    /// Taken out while `host_call` runs, so the handler can be given the plugin.
    host: Option<H>,
    limits: WatchedLimits,
}

/// The caps on what the instance may allocate, which note when it was refused memory.
///
/// A refusal stops nothing by itself: `memory.grow` returns -1 and the plugin runs on. It only
/// helps [`call_error`] to explain a trap that follows.
struct WatchedLimits {
    limits: StoreLimits,
    /// Whether the plugin was refused memory in this call, with nothing since to show that it got
    /// by without: it hasn't got more memory or called the host.
    memory_refused: bool,
}

impl ResourceLimiter for WatchedLimits {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let allowed = self.limits.memory_growing(current, desired, maximum)?;
        self.memory_refused = !allowed;
        Ok(allowed)
    }

    fn memory_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        // The computer had no memory left for a growth that the cap allowed.
        self.memory_refused = true;
        self.limits.memory_grow_failed(error)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.limits.table_growing(current, desired, maximum)
    }

    fn table_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.limits.table_grow_failed(error)
    }

    fn instances(&self) -> usize {
        self.limits.instances()
    }

    fn tables(&self) -> usize {
        self.limits.tables()
    }

    fn memories(&self) -> usize {
        self.limits.memories()
    }
}

/// The `achart::host_call` import: hands the call to the host's [`HostCall`] handler.
fn host_call_import<H: HostCall + 'static>(
    mut caller: Caller<'_, State<H>>,
    ptr: u32,
    len: u32,
) -> wasmtime::Result<u64> {
    let mut host =
        caller.data_mut().host.take().ok_or_else(|| {
            wasmtime::Error::new(PluginError::Trap("`host_call` re-entered".into()))
        })?;
    caller.data_mut().limits.memory_refused = false;
    let mut plugin = CallerPlugin {
        caller: &mut caller,
    };
    let answer = host.host_call(&mut plugin, ptr, len);
    caller.data_mut().host = Some(host);
    answer.map_err(wasmtime::Error::new)
}

/// The plugin as seen from inside `host_call`, where wasmtime only gives access through the
/// [`Caller`].
struct CallerPlugin<'a, 'b, H: 'static> {
    caller: &'a mut Caller<'b, State<H>>,
}

impl<H: 'static> CallerPlugin<'_, '_, H> {
    fn memory(&mut self) -> Result<Memory, PluginError> {
        self.caller
            .get_export("memory")
            .and_then(Extern::into_memory)
            .ok_or_else(no_memory)
    }
}

impl<H: 'static> Plugin for CallerPlugin<'_, '_, H> {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        let func = self
            .caller
            .get_export(name)
            .and_then(Extern::into_func)
            .ok_or_else(|| PluginError::NoSuchExport(name.into()))?;
        self.caller.data_mut().limits.memory_refused = false;
        call_func(&mut *self.caller, func, name, args)
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        let memory = self.memory()?;
        read_memory(&*self.caller, memory, ptr, buffer)
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        let memory = self.memory()?;
        write_memory(&mut *self.caller, memory, ptr, bytes)
    }

    fn memory_refused(&self) -> bool {
        self.caller.data().limits.memory_refused
    }

    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.caller.set_fuel(fuel).map_err(from_wasmtime)
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        self.caller.get_fuel().map_err(from_wasmtime)
    }
}

/// Calls `func`, converting the integer arguments and results to and from wasm types.
fn call_func<H: 'static>(
    mut store: impl AsContextMut<Data = State<H>>,
    func: Func,
    name: &str,
    args: &[u64],
) -> Result<Vec<u64>, PluginError> {
    let no_such_export = || PluginError::NoSuchExport(name.into());
    let ty = func.ty(&store);
    if ty.params().len() != args.len() {
        return Err(no_such_export());
    }
    let params = ty
        .params()
        .zip(args)
        .map(|(param, arg)| to_val(&param, *arg).ok_or_else(no_such_export))
        .collect::<Result<Vec<_>, _>>()?;
    let mut results = vec![Val::I32(0); ty.results().len()];
    func.call(&mut store, &params, &mut results)
        .map_err(|error| {
            let memory_refused = store.as_context().data().limits.memory_refused;
            call_error(error, memory_refused)
        })?;
    results.iter().map(from_val).collect()
}

/// An integer argument as the wasm type the export takes. `None` if it doesn't fit.
fn to_val(ty: &ValType, arg: u64) -> Option<Val> {
    match ty {
        ValType::I32 => u32::try_from(arg)
            .ok()
            .map(|arg| Val::I32(arg.cast_signed())),
        ValType::I64 => Some(Val::I64(arg.cast_signed())),
        ValType::F32 | ValType::F64 | ValType::V128 | ValType::Ref(_) => None,
    }
}

/// An export's result as an integer. Plugins only return integers (ADR 0001).
fn from_val(val: &Val) -> Result<u64, PluginError> {
    match val {
        Val::I32(value) => Ok(u64::from(value.cast_unsigned())),
        Val::I64(value) => Ok(value.cast_unsigned()),
        Val::F32(_)
        | Val::F64(_)
        | Val::V128(_)
        | Val::FuncRef(_)
        | Val::ExternRef(_)
        | Val::AnyRef(_)
        | Val::ExnRef(_)
        | Val::ContRef(_) => Err(PluginError::Abi(
            "an export returned a non-integer value".into(),
        )),
    }
}

fn read_memory(
    store: impl AsContext,
    memory: Memory,
    ptr: u32,
    buffer: &mut [u8],
) -> Result<(), PluginError> {
    let len = buffer.len();
    memory
        .read(&store, ptr as usize, buffer)
        .map_err(|_out_of_bounds| PluginError::OutOfBounds { ptr, len })
}

fn write_memory(
    store: impl AsContextMut,
    memory: Memory,
    ptr: u32,
    bytes: &[u8],
) -> Result<(), PluginError> {
    memory
        .write(store, ptr as usize, bytes)
        .map_err(|_out_of_bounds| PluginError::OutOfBounds {
            ptr,
            len: bytes.len(),
        })
}

/// Converts the `wasmtime::Error` of a failed call or fuel operation. An error raised by the
/// host's `host_call` comes back unchanged, and the fuel and deadline traps get their own
/// variants.
fn from_wasmtime(error: wasmtime::Error) -> PluginError {
    // `downcast` gives the error back when it holds something else.
    let error = match error.downcast::<PluginError>() {
        Ok(error) => return error,
        Err(error) => error,
    };
    match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => PluginError::OutOfFuel,
        Some(Trap::Interrupt) => PluginError::DeadlineExceeded,
        Some(_) | None => PluginError::Trap(format!("{error:#}")),
    }
}

/// Converts the `error` of a failed call. A trap after the plugin was refused memory becomes
/// [`PluginError::OutOfMemory`] if the refusal looks like its cause.
fn call_error(error: wasmtime::Error, memory_refused: bool) -> PluginError {
    if memory_refused && is_out_of_memory(&error) {
        PluginError::OutOfMemory
    } else {
        from_wasmtime(error)
    }
}

/// Whether the trap `error`, which followed a refusal of memory, looks like it came from that.
///
/// Rust's collections can't report a refusal, so they abort with `unreachable`. A panic ends in
/// the same trap, also that of a plugin that handled the refusal and failed later for another
/// reason. The names of the functions that ran tell the two apart. A plugin built without names
/// counts as out of memory. Any other trap, such as a division by zero, has a cause of its own.
///
/// It is a best guess, and ADR 0014 lists the cases it gets wrong.
fn is_out_of_memory(error: &wasmtime::Error) -> bool {
    if error.downcast_ref::<Trap>() != Some(&Trap::UnreachableCodeReached) {
        return false;
    }
    let ran = |part: &str| {
        error.downcast_ref::<WasmBacktrace>().is_some_and(|trace| {
            let mut names = trace.frames().iter().filter_map(|frame| frame.func_name());
            names.any(|name| name.contains(part))
        })
    };
    // Without `std`, Rust's handler for a refused allocation panics itself.
    !ran("panicking") || ran("alloc_error")
}

/// Instantiation fails either because the module doesn't link, or because its start
/// function trapped.
fn instantiate_error(error: wasmtime::Error, memory_refused: bool) -> PluginError {
    if error.downcast_ref::<Trap>().is_some() || error.is::<PluginError>() {
        call_error(error, memory_refused)
    } else {
        invalid_module(&error)
    }
}

fn invalid_module(error: &wasmtime::Error) -> PluginError {
    PluginError::InvalidModule(format!("{error:#}"))
}

fn no_memory() -> PluginError {
    PluginError::InvalidModule("no memory exported as `memory`".into())
}

#[cfg(test)]
mod tests;
