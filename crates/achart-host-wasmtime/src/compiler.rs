//! Compiling modules through the module cache, from any thread (ADR 0071).

use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use achart_host::PluginError;
use wasmtime::{Engine, Module};

use crate::cache::ModuleCache;
use crate::invalid_module;

/// Compiles modules on a [`WasmtimeRuntime`](crate::WasmtimeRuntime)'s engine into its module
/// cache. It can be sent to another thread, so an app compiles a plugin the user installed
/// without stopping its windows, and the next launch loads the plugin from the cache.
#[derive(Clone)]
pub struct ModuleCompiler {
    pub(crate) engine: Engine,
    cache: Option<Arc<ModuleCache>>,
    /// How many modules this compiler and its clones have compiled.
    compile_count: Arc<AtomicU64>,
}

impl ModuleCompiler {
    pub(crate) fn new(engine: Engine, cache: Option<ModuleCache>) -> Self {
        Self {
            engine,
            cache: cache.map(Arc::new),
            compile_count: Arc::default(),
        }
    }

    /// Compiles `wasm` into the cache, unless the cache holds it already. Without a cache it
    /// compiles the module and drops it.
    ///
    /// # Errors
    ///
    /// [`PluginError::InvalidModule`] if `wasm` isn't a valid module.
    pub fn compile_ahead(&self, wasm: &[u8]) -> Result<(), PluginError> {
        self.load(wasm)?;
        Ok(())
    }

    /// How many modules this compiler, its clones and its runtime have compiled.
    #[must_use]
    pub fn compile_count(&self) -> u64 {
        self.compile_count.load(Ordering::Relaxed)
    }

    /// The module in `wasm`, from the cache if it holds one compiled for this engine, or
    /// compiled and written to the cache. It is what
    /// [`Runtime::load`](achart_host::Runtime::load) returns, made on any thread, so a host
    /// compiles a plugin on a worker and instantiates it on its own thread.
    ///
    /// # Errors
    ///
    /// [`PluginError::InvalidModule`] if `wasm` isn't a valid module.
    pub fn load(&self, wasm: &[u8]) -> Result<Module, PluginError> {
        let Some(cache) = &self.cache else {
            return self.compile(wasm);
        };
        let entry = cache.entry(wasm);
        if let Some(module) = entry.read(&self.engine) {
            return Ok(module);
        }
        let module = self.compile(wasm)?;
        entry.write(&module);
        Ok(module)
    }

    /// Compiles `wasm` with Cranelift.
    fn compile(&self, wasm: &[u8]) -> Result<Module, PluginError> {
        let module = Module::new(&self.engine, wasm).map_err(|error| invalid_module(&error))?;
        self.compile_count.fetch_add(1, Ordering::Relaxed);
        Ok(module)
    }

    #[cfg(test)]
    pub(crate) fn cache(&self) -> Option<&ModuleCache> {
        self.cache.as_deref()
    }
}

impl fmt::Debug for ModuleCompiler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModuleCompiler")
            .field("cached", &self.cache.is_some())
            .finish_non_exhaustive()
    }
}

/// Why [`WasmtimeRuntime::with_cache`](crate::WasmtimeRuntime::with_cache) couldn't make a
/// runtime.
#[derive(Debug)]
pub enum CacheError {
    /// wasmtime can't set up a compiler for this machine, as with
    /// [`WasmtimeRuntime::new`](crate::WasmtimeRuntime::new).
    Runtime(PluginError),
    /// The cache's folder couldn't be created or made private to the user.
    Folder {
        /// The folder.
        path: PathBuf,
        /// What went wrong.
        error: io::Error,
    },
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Runtime(error) => write!(f, "{error}"),
            Self::Folder { path, error } => {
                write!(f, "the module cache {}: {error}", path.display())
            }
        }
    }
}

impl std::error::Error for CacheError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Runtime(error) => Some(error),
            Self::Folder { error, .. } => Some(error),
        }
    }
}
