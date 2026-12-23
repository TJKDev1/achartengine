//! The key in a keychain item that only this app can read (ADR 0071).

use super::{CacheKeyError, ModuleCacheKey};

/// The account of the key's item, under the app's service.
pub(super) const ACCOUNT: &str = "compiled plugins cache key";

/// How often [`key`] looks again after another process changed the item in between. Processes
/// that start at once settle on the second look.
const LOOKS: usize = 4;

/// What [`key`] needs of a keychain. Tests give it one in memory, so they run on every system
/// and leave the user's keychain alone.
pub(super) trait Items {
    /// Names one item, and never another that takes its place later.
    type Item;

    /// The item of `service` and `account`.
    fn find(&self, service: &str, account: &str) -> Result<Found<Self::Item>, CacheKeyError>;

    /// Adds an item, unless there is one.
    fn add(&self, service: &str, account: &str, secret: &[u8]) -> Result<Added, CacheKeyError>;

    /// Deletes `item` if it is still there.
    fn delete(&self, item: Self::Item);
}

/// What [`Items::find`] found.
pub(super) enum Found<Item> {
    /// There is no such item.
    Nothing,
    /// An item this app may read, and its secret.
    Readable(Item, Vec<u8>),
    /// An item another program made, or another build of this one.
    Refused(Item),
}

/// What [`Items::add`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Added {
    /// It added the item.
    Yes,
    /// There was an item already, which it left alone.
    AlreadyThere,
}

/// The key in the item of `service` in `keychain`. If there is no item, or it holds no key this
/// app can read, a new key takes its place.
pub(super) fn key(keychain: &impl Items, service: &str) -> Result<ModuleCacheKey, CacheKeyError> {
    for _look in 0..LOOKS {
        match keychain.find(service, ACCOUNT)? {
            Found::Nothing => {}
            Found::Readable(item, secret) => match secret.try_into() {
                Ok(key) => return Ok(ModuleCacheKey(key)),
                Err(_wrong_length) => keychain.delete(item),
            },
            Found::Refused(item) => keychain.delete(item),
        }
        let key = ModuleCacheKey::random()?;
        match keychain.add(service, ACCOUNT, key.bytes())? {
            Added::Yes => return Ok(key),
            // Another process added its key first, so both use that one.
            Added::AlreadyThere => {}
        }
    }
    Err(CacheKeyError::NotReplaced)
}

#[cfg(target_os = "macos")]
impl Items for crate::keychain::Keychain {
    type Item = crate::keychain::Item;

    fn find(&self, service: &str, account: &str) -> Result<Found<Self::Item>, CacheKeyError> {
        use crate::keychain::Secret;

        Ok(match self.look_up(service, account)? {
            None => Found::Nothing,
            Some((item, Secret::Readable(secret))) => Found::Readable(item, secret),
            Some((item, Secret::Refused)) => Found::Refused(item),
        })
    }

    fn add(&self, service: &str, account: &str, secret: &[u8]) -> Result<Added, CacheKeyError> {
        Ok(if self.add_item(service, account, secret)? {
            Added::Yes
        } else {
            Added::AlreadyThere
        })
    }

    fn delete(&self, item: Self::Item) {
        item.delete();
    }
}
