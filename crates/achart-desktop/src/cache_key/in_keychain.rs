//! The key in a keychain item that only this app can read (ADR 0071).

use super::{CacheKeyError, ModuleCacheKey};
use crate::keychain::{Added, Found, Items, KeychainError};

/// The account of the key's item, under the app's service.
pub(super) const ACCOUNT: &str = "compiled plugins cache key";

/// How often [`key`] looks for the item in all. Processes that start at once settle on the
/// second look, so an item still in the way after the last one can't be deleted.
const LOOKS: usize = 4;

/// The key in the item of `service` in `keychain`. If there is no item, or it holds no key this
/// app can read, a new key takes its place.
pub(super) fn key(keychain: &impl Items, service: &str) -> Result<ModuleCacheKey, CacheKeyError> {
    for _look in 0..LOOKS {
        match keychain.find(service, ACCOUNT)? {
            Found::Nothing => {}
            Found::Readable(item, secret) => match ModuleCacheKey::from_stored(&secret) {
                Some(key) => return Ok(key),
                None => keychain.delete(item),
            },
            Found::Refused(item) => keychain.delete(item),
        }
        let key = ModuleCacheKey::random()?;
        match keychain.add(service, ACCOUNT, key.bytes())? {
            Added::Yes => return Ok(key),
            // Another process added its key first, or the delete didn't work. The next look
            // tells.
            Added::AlreadyThere => {}
        }
    }
    Err(CacheKeyError::NotReplaced)
}

impl From<KeychainError> for CacheKeyError {
    fn from(error: KeychainError) -> Self {
        match error {
            KeychainError::Locked => Self::KeychainLocked,
            KeychainError::Failed(error) => Self::Keychain(error),
        }
    }
}
