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
/// The result can be an error, as when the store is full or another process keeps writing it. Keep
/// the token of a write that must not be lost, and write again.
///
/// # Errors
///
/// Why the host refused the call.
pub fn set(key: &str, value: &[u8]) -> Result<Token<()>, HostError> {
    start(&HostRequest::StorageSet { key, value })
}

/// Removes `key` and its value. Removing a key that holds nothing succeeds.
///
/// It can fail as a [`set`] can, so keep the token of one that must not be lost.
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
/// The store itself doesn't check claims.
///
/// ```
/// use achart_sdk::host::{HostError, Token, storage};
///
/// enum Account {
///     Claiming(Token<bool>),
///     /// Another node holds the name.
///     Taken,
///     Reading(Token<Option<Vec<u8>>>),
///     /// What was stored. Only here does `None` mean a new account.
///     Open(Option<Vec<u8>>),
///     /// Why the account can't be used. Show it to the user, and write nothing.
///     Failed(HostError),
/// }
///
/// impl Account {
///     /// Called in Init, which also runs when the node is built anew.
///     fn claim() -> Self {
///         storage::claim("account").map_or_else(Self::Failed, Self::Claiming)
///     }
///
///     /// Called at the start of each update.
///     fn open(&mut self, has_new_input: bool) {
///         if has_new_input && matches!(self, Self::Taken | Self::Failed(_)) {
///             *self = Self::claim();
///         }
///         if let Self::Claiming(answer) = self
///             && let Some(is_ours) = answer.take()
///         {
///             *self = match is_ours {
///                 // Read only now: before it, another node could still write the account.
///                 Ok(true) => storage::get("account").map_or_else(Self::Failed, Self::Reading),
///                 Ok(false) => Self::Taken,
///                 Err(error) => Self::Failed(error),
///             };
///         }
///         if let Self::Reading(stored) = self
///             && let Some(stored) = stored.take()
///         {
///             *self = stored.map_or_else(Self::Failed, Self::Open);
///         }
///     }
/// }
/// # let mut account = Account::claim();
/// # account.open(true);
/// # assert!(matches!(account, Account::Failed(_)));
/// ```
///
/// What a name stands for is up to the plugin, such as the keys that start with it. A plugin's
/// nodes share one set of names, in every process that has the workspace open.
///
/// **While the node holds the name,** claiming it again gives `true` again. The node holds it until
/// it is removed. One that failed keeps it, so a node beside it can't take over an account that is
/// about to come back.
///
/// **After `false`,** claim the name again in an update that something else caused, such as new
/// input. The host doesn't say when the name is free. The answer itself wakes the node, so claiming
/// again at once would run it in every step.
///
/// **The result can also be an error:** the app couldn't lock the name, as on some network shares,
/// or too many names are held already ([`ErrorKind::TooLarge`](super::ErrorKind::TooLarge)), 16 by
/// the nodes of one plugin or 64 in the whole app. Treat it as `false`, and show the user why.
///
/// **When the result is `true`,** everything the last holder set without an error is in the store,
/// and nothing it set is still on its way. A [`set`] of this node can still fail, as when another
/// process writes the same store, so keep its token and write again.
///
/// Dropping the token before the result arrives withdraws the claim. Dropping it afterwards doesn't
/// free the name.
///
/// If the user saves the workspace to a folder where nothing can be locked, the nodes keep their
/// names there. No node of another process gets one of them, since its claims fail.
///
/// # Errors
///
/// Why the host refused the call. An app that answers no claims fails it with
/// [`ErrorKind::Failed`](super::ErrorKind::Failed).
pub fn claim(name: &str) -> Result<Token<bool>, HostError> {
    start(&HostRequest::StorageClaim { name })
}
