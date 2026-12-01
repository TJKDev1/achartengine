//! Native WASM runtime for the AChartEngine plugin host.
//!
//! [`WasmtimeRuntime`] implements `achart-host`'s [`Runtime`] trait on wasmtime (ADR 0005). It
//! meters fuel on every call and applies an epoch deadline in live use (ADR 0001). The epoch
//! advances only when the app calls [`Ticker::tick`], so this crate never reads a clock.
//!
//! With the `testing` feature, the `testing` module helps a plugin's tests run its wasm
//! build beside its native one.

use core::fmt;

#[cfg(feature = "testing")]
pub mod testing;

use achart_host::{HostCall, Limits, Plugin, PluginError, Runtime};
use wasmtime::{
    AsContext, AsContextMut, Caller, Config, Engine, Extern, Func, Instance, Linker, Memory,
    Module, Store, StoreLimits, StoreLimitsBuilder, Trap, Val, ValType,
};

/// Maximum table elements a plugin may hold. [`Limits::memory_bytes`] covers linear memory only,
/// and a table of funcrefs costs the host about 8 bytes per element, so this caps tables at
/// 8 MiB. Compilers emit one table for indirect calls, far smaller than this.
const TABLE_ELEMENTS: usize = 1 << 20;

/// Runs plugins on wasmtime, compiling them with Cranelift.
pub struct WasmtimeRuntime {
    engine: Engine,
}

impl WasmtimeRuntime {
    /// Creates a runtime with fuel metering and epoch interruption turned on, and relaxed SIMD
    /// turned off because its results differ between machines (ADR 0005).
    ///
    /// # Errors
    ///
    /// [`PluginError::InvalidModule`] if wasmtime can't set up a compiler for this machine.
    /// `PluginError` has no variant for engine setup, so this one is reused.
    pub fn new() -> Result<Self, PluginError> {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        config.wasm_relaxed_simd(false);
        let engine = Engine::new(&config).map_err(|error| invalid_module(&error))?;
        Ok(Self { engine })
    }

    /// A handle that advances this runtime's epoch, for the app's timer.
    #[must_use]
    pub fn ticker(&self) -> Ticker {
        Ticker {
            engine: self.engine.clone(),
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

    fn load(&self, wasm: &[u8]) -> Result<Module, PluginError> {
        Module::new(&self.engine, wasm).map_err(|error| invalid_module(&error))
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
            limits: StoreLimitsBuilder::new()
                .memory_size(limits.memory_bytes)
                .table_elements(TABLE_ELEMENTS)
                .instances(1)
                .memories(1)
                .tables(1)
                .build(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(limits.fuel).map_err(from_wasmtime)?;
        // wasmtime saturates the deadline, so `u64::MAX` ticks never arrive.
        store.set_epoch_deadline(limits.deadline_ticks.unwrap_or(u64::MAX));

        let mut linker = Linker::new(&self.engine);
        linker
            .func_wrap("achart", "host_call", host_call_import::<H>)
            .map_err(|error| invalid_module(&error))?;
        let instance = linker
            .instantiate(&mut store, module)
            .map_err(instantiate_error)?;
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
        call_func(&mut self.store, func, name, args)
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        read_memory(&self.store, self.memory, ptr, buffer)
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        write_memory(&mut self.store, self.memory, ptr, bytes)
    }

    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.store.set_fuel(fuel).map_err(from_wasmtime)
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        self.store.get_fuel().map_err(from_wasmtime)
    }
}

/// What a plugin's store holds besides the instance.
struct State<H> {
    /// Taken out while `host_call` runs, so the handler can be given the plugin.
    host: Option<H>,
    limits: StoreLimits,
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

    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.caller.set_fuel(fuel).map_err(from_wasmtime)
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        self.caller.get_fuel().map_err(from_wasmtime)
    }
}

/// Calls `func`, converting the integer arguments and results to and from wasm types.
fn call_func(
    mut store: impl AsContextMut,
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
        .map_err(from_wasmtime)?;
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

/// Instantiation fails either because the module doesn't link, or because its start
/// function trapped.
fn instantiate_error(error: wasmtime::Error) -> PluginError {
    if error.downcast_ref::<Trap>().is_some() || error.is::<PluginError>() {
        from_wasmtime(error)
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
