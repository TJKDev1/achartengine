//! Each palette provider's private store, cleared when its module changes (ADR 0075).

use achart_abi::{ErrorKind, HostError};
use alloc::collections::BTreeMap;
use alloc::string::String;
use sha2::{Digest as _, Sha256};

use super::{StorageBackend, StorageCall};

/// The SHA-256 digest of a plugin's WASM module (ADR 0075).
///
/// [`PaletteStorage`] tracks the digest of the module each plugin's palette store belongs to,
/// and clears that store whenever the module changes, so an upgrade that asks for network
/// finds no query the plugin stored while it had none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleDigest([u8; 32]);

impl ModuleDigest {
    /// Computes the SHA-256 digest of `wasm`.
    #[must_use]
    pub fn of(wasm: &[u8]) -> Self {
        Self(Sha256::digest(wasm).into())
    }

    /// Wraps 32 digest bytes read back from storage.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The 32 digest bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Keeps each palette provider's private store apart from its nodes' and its catalog's, and
/// clears a plugin's store whenever its module changes (ADR 0075).
///
/// Wrap a [`StorageBackend`] — such as a [`MemoryStorage`](crate::MemoryStorage) or a folder
/// of its own in `FileStorage` — and call [`bind_module`](Self::bind_module) with the plugin's
/// id and [`ModuleDigest::of`] before opening its [`PluginPalette`](crate::PluginPalette). If
/// the module differs from the one the store belonged to, or no module was bound yet, the
/// inner backend's store for that plugin is cleared first, so an upgraded plugin finds no
/// queries stored by an older module. A storage call for a plugin whose module wasn't bound
/// fails instead of exposing an unverified store.
///
/// Apps that keep palette stores on disk across restarts save [`modules`](Self::modules) and
/// pass them back to [`with_modules`](Self::with_modules) on startup, so an unchanged module
/// keeps its store while an upgrade clears it.
#[derive(Clone, Debug)]
pub struct PaletteStorage<B> {
    backend: B,
    /// The module each plugin's palette store currently belongs to.
    modules: BTreeMap<String, ModuleDigest>,
}

impl<B> PaletteStorage<B> {
    /// Palette stores backed by `backend`, with no module bound yet.
    #[must_use]
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            modules: BTreeMap::new(),
        }
    }

    /// Palette stores backed by `backend`, restoring the module bindings `modules` saved from
    /// an earlier session.
    #[must_use]
    pub fn with_modules(backend: B, modules: BTreeMap<String, ModuleDigest>) -> Self {
        Self { backend, modules }
    }

    /// The inner storage backend, for inspecting stored keys in apps or tests.
    #[must_use]
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// The module currently bound to `plugin`'s palette store, if any.
    #[must_use]
    pub fn module(&self, plugin: &str) -> Option<ModuleDigest> {
        self.modules.get(plugin).copied()
    }

    /// Every plugin's bound module digest, in id order, for persisting across restarts.
    #[must_use]
    pub fn modules(&self) -> &BTreeMap<String, ModuleDigest> {
        &self.modules
    }
}

impl<B: StorageBackend> PaletteStorage<B> {
    /// Binds `plugin`'s palette store to `module`, clearing the store if it belonged to
    /// another module or to none. Returns `Ok(true)` when the store was cleared and `Ok(false)`
    /// when `module` was already bound.
    ///
    /// # Errors
    ///
    /// Why the inner backend couldn't clear `plugin`'s store. Any prior binding is dropped first
    /// so later storage calls fail and the next bind retries instead of exposing an unverified
    /// store.
    pub fn bind_module(&mut self, plugin: &str, module: ModuleDigest) -> Result<bool, HostError> {
        if self.modules.get(plugin) == Some(&module) {
            return Ok(false);
        }
        // Drop any prior binding before clearing so a failed clear leaves the store unbound,
        // blocking reads and ensuring the next bind retries instead of persisting `module`.
        self.modules.remove(plugin);
        self.backend.clear(plugin)?;
        self.modules.insert(plugin.into(), module);
        Ok(true)
    }
}

impl<B: StorageBackend> StorageBackend for PaletteStorage<B> {
    fn start(&mut self, plugin: &str, call: StorageCall) {
        if !self.modules.contains_key(plugin) {
            fail_call(
                call,
                HostError {
                    kind: ErrorKind::Failed,
                    message: "the plugin's palette store isn't bound to a module".into(),
                },
            );
            return;
        }
        self.backend.start(plugin, call);
    }

    fn clear(&mut self, plugin: &str) -> Result<(), HostError> {
        self.modules.remove(plugin);
        self.backend.clear(plugin)
    }
}

fn fail_call(call: StorageCall, error: HostError) {
    match call {
        StorageCall::Get { done, .. } => done.finish(Err(error)),
        StorageCall::Set { done, .. } | StorageCall::Delete { done, .. } => {
            done.finish(Err(error));
        }
        StorageCall::Keys { done } => done.finish(Err(error)),
    }
}
