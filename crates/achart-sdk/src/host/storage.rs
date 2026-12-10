//! The plugin's private key-value store, which needs the `storage` permission (DESIGN §8,
//! ADR 0021).
//!
//! Each plugin has one store per workspace, which every node running the plugin shares. A key
//! is 1 to 256 bytes of UTF-8, and a value is bytes in whatever encoding the plugin chooses,
//! short enough that the call fits in the 64 KiB the host reads. The app sets a quota on the
//! whole store, and a set that would pass it fails with [`ErrorKind::TooLarge`].
//!
//! Each function returns a [`Token`] whose result arrives with a later update. If the host
//! refuses the call, it returns a [`HostError`] instead, such as [`ErrorKind::Denied`] when the
//! user didn't grant the permission. The host runs one plugin's calls in order, so a get after
//! a set reads what was set.
//!
//! A node that reads a cached value when it's built and uses it once it arrives:
//!
//! ```
//! use achart_sdk::host::{Token, storage};
//!
//! struct Cached {
//!     loading: Option<Token<Option<Vec<u8>>>>,
//!     cache: Option<Vec<u8>>,
//! }
//!
//! impl Cached {
//!     fn new() -> Self {
//!         // Without the permission, or natively, the node runs without its cache.
//!         let loading = storage::get("cache").ok();
//!         Self { loading, cache: None }
//!     }
//!
//!     /// Called at the start of each update.
//!     fn check_cache(&mut self) {
//!         let Some(token) = &mut self.loading else { return };
//!         if let Some(result) = token.take() {
//!             self.cache = result.ok().flatten();
//!             self.loading = None;
//!         }
//!     }
//! }
//! # let mut node = Cached::new();
//! # node.check_cache();
//! ```
//!
//! A source that caches the older rows it loads keeps them in a [`RangeCache`], which lists the
//! ranges of times it stored and leaves the encoding of their rows to the plugin (ADR 0057).
//!
//! [`ErrorKind::TooLarge`]: super::ErrorKind::TooLarge
//! [`ErrorKind::Denied`]: super::ErrorKind::Denied

use achart_abi::HostRequest;

use super::{HostError, Token, start};

mod range_cache;

pub use range_cache::{CacheError, CachedRange, CachedRead, RangeCache, join_ranges};

/// Reads the value stored under `key`, which is `None` if the key holds nothing.
///
/// # Errors
///
/// Why the host refused the call.
pub fn get(key: &str) -> Result<Token<Option<Vec<u8>>>, HostError> {
    start(&HostRequest::StorageGet { key })
}

/// Stores `value` under `key`, in place of what the key held.
///
/// # Errors
///
/// Why the host refused the call.
pub fn set(key: &str, value: &[u8]) -> Result<Token<()>, HostError> {
    start(&HostRequest::StorageSet { key, value })
}

/// Removes `key` and its value. Removing a key that holds nothing succeeds.
///
/// # Errors
///
/// Why the host refused the call.
pub fn delete(key: &str) -> Result<Token<()>, HostError> {
    start(&HostRequest::StorageDelete { key })
}

/// Lists the store's keys, in byte order.
///
/// # Errors
///
/// Why the host refused the call.
pub fn keys() -> Result<Token<Vec<String>>, HostError> {
    start(&HostRequest::StorageKeys)
}
