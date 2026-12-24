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
//! Two nodes that write the same keys overwrite each other. A node that needs some to itself,
//! as a broker does for its account, takes them with [`claim`].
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

/// Claims `name`, 1 to 64 bytes, for this node alone: the result is whether the node holds it.
///
/// Claim it in Init, each time. A node that is built anew, as when a setting changes, loses the
/// names it held unless it claims them again by the end of its first update. Until the result
/// is `true`, neither read nor write what the name stands for: another node may be writing it.
///
/// What a name stands for is up to the plugin, such as the keys that start with it. The store
/// itself doesn't check claims. A plugin's nodes share one set of names, in every process that
/// has the workspace open.
///
/// The node holds the name until it is removed. One that failed keeps it, so a node beside it
/// can't take over an account that is about to come back. Claiming a name the node holds
/// already gives `true` again. After `false`, claim the name again later, as with a timer: the
/// host doesn't say when it's free.
///
/// When the result is `true`, everything the last holder set is in the store, and nothing it
/// set is still on its way.
///
/// ```
/// use achart_sdk::host::{Token, storage};
///
/// struct Account {
///     claiming: Option<Token<bool>>,
///     reading: Option<Token<Option<Vec<u8>>>>,
///     saved: Option<Vec<u8>>,
/// }
///
/// impl Account {
///     /// Called in Init, which also runs when the node is built anew.
///     fn new() -> Self {
///         let claiming = storage::claim("account").ok();
///         Self { claiming, reading: None, saved: None }
///     }
///
///     /// Called at the start of each update.
///     fn open(&mut self) {
///         if let Some(answer) = self.claiming.as_mut().and_then(Token::take) {
///             self.claiming = None;
///             // Read only now: before it, another node could still write the account.
///             if answer == Ok(true) {
///                 self.reading = storage::get("account").ok();
///             }
///         }
///         if let Some(value) = self.reading.as_mut().and_then(Token::take) {
///             self.reading = None;
///             self.saved = value.ok().flatten();
///         }
///     }
/// }
/// # let mut account = Account::new();
/// # account.open();
/// ```
///
/// # Errors
///
/// Why the host refused the call. An app that answers no claims fails it with
/// [`ErrorKind::Failed`](super::ErrorKind::Failed).
pub fn claim(name: &str) -> Result<Token<bool>, HostError> {
    start(&HostRequest::StorageClaim { name })
}
