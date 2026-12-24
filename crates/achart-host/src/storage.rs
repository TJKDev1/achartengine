//! A plugin's private key-value store, behind the `storage` permission (DESIGN §8, ADR 0021).

mod palette;

pub use palette::{ModuleDigest, PaletteStorage};

use achart_abi::{CallResult, CallValue, ErrorKind, HostError};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use crate::link::Inbox;

/// The longest key a plugin may store a value under, in bytes. A longer key gets
/// [`ErrorKind::TooLarge`] before the call reaches the backend, so a backend can keep keys in
/// database columns of a fixed size.
pub const MAX_STORAGE_KEY_BYTES: usize = 256;

/// Where the app keeps each plugin's store. [`HostServices`](crate::HostServices) checks a
/// storage call's permission and key, then hands it to the backend with the plugin's id.
///
/// The desktop app keeps a store in the workspace's `plugins/<id>/` folder (ADR 0010), and a
/// browser can use `IndexedDB`. A backend may finish a call before `start` returns, or later,
/// once its I/O is done. Either way it must run one plugin's calls in the order they started,
/// so a get after a set reads what was set, and it must keep each plugin's store within a
/// quota, failing a set that would pass it with [`ErrorKind::TooLarge`].
///
/// A key is any string of 1 to [`MAX_STORAGE_KEY_BYTES`] bytes, `/`, `..` and NUL included.
/// The plugin chooses it, so a backend that keeps values in files must encode each key, in hex
/// say, rather than use it as a file name.
///
/// Each plugin id has one store, which every node running that plugin shares.
pub trait StorageBackend {
    /// Starts `call` on the store of the plugin with id `plugin`. Finish the call's
    /// [`Completion`] when it's done.
    fn start(&mut self, plugin: &str, call: StorageCall);

    /// Removes every key in `plugin`'s store, as the host does to a palette provider's store
    /// when the plugin's module changes (ADR 0075). Runs before any later [`start`](Self::start)
    /// call for `plugin`.
    ///
    /// # Errors
    ///
    /// Why the backend couldn't remove `plugin`'s store, such as an invalid plugin id or an I/O
    /// failure.
    fn clear(&mut self, plugin: &str) -> Result<(), HostError>;
}

/// A storage call, with the [`Completion`] to finish when it's done.
#[derive(Debug)]
pub enum StorageCall {
    /// Read the value stored under `key`, or `None` if it holds nothing.
    Get {
        /// The key, 1 to [`MAX_STORAGE_KEY_BYTES`] bytes.
        key: String,
        /// Where the value goes.
        done: Completion<Option<Vec<u8>>>,
    },
    /// Store `value` under `key`, in place of what it held.
    Set {
        /// The key, 1 to [`MAX_STORAGE_KEY_BYTES`] bytes.
        key: String,
        /// What to store.
        value: Vec<u8>,
        /// Finished once the value is stored.
        done: Completion<()>,
    },
    /// Remove `key` and its value. Removing a key that holds nothing succeeds.
    Delete {
        /// The key, 1 to [`MAX_STORAGE_KEY_BYTES`] bytes.
        key: String,
        /// Finished once the key is gone.
        done: Completion<()>,
    },
    /// List the store's keys in byte order.
    Keys {
        /// Where the keys go.
        done: Completion<Vec<String>>,
    },
}

/// How a backend reports that a pending host call is done. Finishing it queues the result for
/// the node's next update.
///
/// A completion dropped without being finished fails its call with [`ErrorKind::Failed`], so
/// a plugin never waits for a result that won't come.
pub struct Completion<T> {
    id: u64,
    /// `None` once finished.
    inbox: Option<Inbox>,
    value: PhantomData<fn(T)>,
}

impl<T> Completion<T> {
    /// A completion for call `id`, whose result `inbox` expects from now on.
    pub(crate) fn new(id: u64, inbox: Inbox) -> Self {
        inbox.expect(id);
        Self {
            id,
            inbox: Some(inbox),
            value: PhantomData,
        }
    }

    /// Whether the plugin still waits for the result, and so hasn't forgotten the call.
    pub(crate) fn is_wanted(&self) -> bool {
        self.inbox
            .as_ref()
            .is_some_and(|inbox| inbox.is_wanted(self.id))
    }

    fn deliver(&mut self, outcome: Result<Vec<u8>, HostError>) {
        if let Some(inbox) = self.inbox.take() {
            inbox.push(CallResult {
                id: self.id,
                outcome,
            });
        }
    }
}

impl<T: CallValue> Completion<T> {
    /// Finishes the call with its value, or with why it failed.
    pub fn finish(mut self, outcome: Result<T, HostError>) {
        let outcome = outcome.and_then(|value| {
            value.encode().map_err(|_too_large| HostError {
                kind: ErrorKind::TooLarge,
                message: "the call's value is longer than 4 GiB".into(),
            })
        });
        self.deliver(outcome);
    }
}

impl<T> Drop for Completion<T> {
    fn drop(&mut self) {
        self.deliver(Err(HostError {
            kind: ErrorKind::Failed,
            message: "the app dropped the call without finishing it".into(),
        }));
    }
}

impl<T> fmt::Debug for Completion<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Completion")
            .field("id", &self.id)
            .field("finished", &self.inbox.is_none())
            .finish()
    }
}

/// A [`StorageBackend`] in memory, which finishes each call before `start` returns. Its stores
/// last as long as it does, so it suits tests and an app that has nowhere to save them.
///
/// It counts a store's size as the bytes of its keys and values, and fails a set that would
/// take a store past its quota with [`ErrorKind::TooLarge`].
#[derive(Clone, Debug)]
pub struct MemoryStorage {
    quota: usize,
    stores: BTreeMap<String, Store>,
}

#[derive(Clone, Debug, Default)]
struct Store {
    values: BTreeMap<String, Vec<u8>>,
    /// The bytes of the keys and values in `values`, at most the quota.
    bytes: usize,
}

impl MemoryStorage {
    /// Empty stores, each holding at most `quota` bytes of keys and values.
    #[must_use]
    pub fn new(quota: usize) -> Self {
        Self {
            quota,
            stores: BTreeMap::new(),
        }
    }

    /// The value stored under `key` in `plugin`'s store, for an app or a test to look at.
    #[must_use]
    pub fn get(&self, plugin: &str, key: &str) -> Option<&[u8]> {
        self.stores.get(plugin)?.values.get(key).map(Vec::as_slice)
    }

    /// The keys in `plugin`'s store, in byte order.
    #[must_use]
    pub fn keys(&self, plugin: &str) -> Vec<String> {
        self.stores
            .get(plugin)
            .map(|store| store.values.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// How many bytes of keys and values `plugin`'s store holds.
    #[must_use]
    pub fn bytes(&self, plugin: &str) -> usize {
        self.stores.get(plugin).map_or(0, |store| store.bytes)
    }

    fn set(&mut self, plugin: &str, key: String, value: Vec<u8>) -> Result<(), HostError> {
        let store = self.stores.entry(plugin.into()).or_default();
        let old = store
            .values
            .get(&key)
            .map_or(0, |old| key.len() + old.len());
        let new = key.len() + value.len();
        // `old` is part of `bytes`, so this can't underflow.
        let bytes = store.bytes - old + new;
        if bytes > self.quota {
            return Err(HostError {
                kind: ErrorKind::TooLarge,
                message: format!(
                    "storing {new} bytes would make the store {bytes} bytes, past its quota of {}",
                    self.quota
                ),
            });
        }
        store.values.insert(key, value);
        store.bytes = bytes;
        Ok(())
    }

    fn delete(&mut self, plugin: &str, key: &str) {
        if let Some(store) = self.stores.get_mut(plugin)
            && let Some(old) = store.values.remove(key)
        {
            store.bytes -= key.len() + old.len();
        }
    }
}

impl StorageBackend for MemoryStorage {
    fn start(&mut self, plugin: &str, call: StorageCall) {
        match call {
            StorageCall::Get { key, done } => {
                done.finish(Ok(self.get(plugin, &key).map(<[u8]>::to_vec)));
            }
            StorageCall::Set { key, value, done } => done.finish(self.set(plugin, key, value)),
            StorageCall::Delete { key, done } => {
                self.delete(plugin, &key);
                done.finish(Ok(()));
            }
            StorageCall::Keys { done } => done.finish(Ok(self.keys(plugin))),
        }
    }

    fn clear(&mut self, plugin: &str) -> Result<(), HostError> {
        self.stores.remove(plugin);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
