//! The user's default keychain on macOS, read and changed without ever showing a dialog.
//!
//! An item belongs to the program that added it: the system lets only that program read it, and
//! asks the user before another may. With dialogs off, the other program is refused instead. The
//! system knows a program by its signature, and Cargo signs each build with nothing but its own
//! hash, so a rebuilt program counts as another one. Any program may add and delete items.

use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};

use security_framework::base::Error;
use security_framework::item::{ItemClass, ItemSearchOptions, Reference, SearchResult};
use security_framework::os::macos::keychain::{KeychainUserInteractionLock, SecKeychain};
use security_framework::os::macos::keychain_item::SecKeychainItem;
use security_framework::os::macos::passwords::find_generic_password;

/// `errSecAuthFailed`: with dialogs off, what a locked keychain answers, and what an unlocked
/// one answers for another program's item.
const AUTH_FAILED: i32 = -25293;
/// `errSecDuplicateItem`: there is such an item already.
const DUPLICATE_ITEM: i32 = -25299;
/// `errSecItemNotFound`: there is no such item.
const ITEM_NOT_FOUND: i32 = -25300;
/// `errSecInteractionNotAllowed`: the system would have to ask the user.
const INTERACTION_NOT_ALLOWED: i32 = -25308;

/// Why the keychain didn't answer.
#[derive(Clone, Copy, Debug)]
pub(crate) enum KeychainError {
    /// It is locked, as in a session that nobody logged in to at the screen.
    Locked,
    /// It failed in another way.
    Failed(Error),
}

impl From<Error> for KeychainError {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked => f.write_str("the keychain is locked"),
            Self::Failed(error) => write!(f, "{error} ({})", error.code()),
        }
    }
}

/// An open and unlocked keychain. Until it is dropped, the process shows no keychain dialogs.
pub(crate) struct Keychain {
    keychain: SecKeychain,
    _dialogs_off: DialogsOff,
}

/// One item of a keychain. An item that later takes its place is another one.
pub(crate) struct Item(SecKeychainItem);

/// What an item keeps.
pub(crate) enum Secret {
    /// The item's secret bytes.
    Readable(Vec<u8>),
    /// The item belongs to another program, or to another build of this one.
    Refused,
}

impl Keychain {
    /// Opens the user's default keychain, which is their login keychain unless they chose
    /// another.
    pub(crate) fn open_default() -> Result<Self, KeychainError> {
        let dialogs_off = DialogsOff::new()?;
        Self::open(SecKeychain::default()?, dialogs_off)
    }

    fn open(mut keychain: SecKeychain, dialogs_off: DialogsOff) -> Result<Self, KeychainError> {
        // Without a password this asks the user for it, unless the keychain is unlocked already.
        // With dialogs off it fails instead.
        keychain.unlock(None).map_err(|error| {
            if would_ask(error) {
                KeychainError::Locked
            } else {
                KeychainError::Failed(error)
            }
        })?;
        Ok(Self {
            keychain,
            _dialogs_off: dialogs_off,
        })
    }

    /// The item of `service` and `account`, and what it keeps, or `None` if there is none.
    pub(crate) fn look_up(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<(Item, Secret)>, KeychainError> {
        // The item first: if another process replaces it before the read, the caller deletes the
        // old item at most, and never the new one.
        let Some(item) = self.item(service, account)? else {
            return Ok(None);
        };
        let keychains = std::slice::from_ref(&self.keychain);
        match find_generic_password(Some(keychains), service, account) {
            Ok((secret, _)) => Ok(Some((item, Secret::Readable(secret.to_vec())))),
            Err(error) if would_ask(error) => Ok(Some((item, Secret::Refused))),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// The item of `service` and `account`, which any program may look up.
    fn item(&self, service: &str, account: &str) -> Result<Option<Item>, KeychainError> {
        let found = ItemSearchOptions::new()
            .keychains(std::slice::from_ref(&self.keychain))
            .class(ItemClass::generic_password())
            .service(service)
            .account(account)
            .load_refs(true)
            .search();
        match found {
            Ok(found) => Ok(found.into_iter().find_map(|result| match result {
                SearchResult::Ref(Reference::KeychainItem(item)) => Some(Item(item)),
                SearchResult::Ref(_)
                | SearchResult::Dict(_)
                | SearchResult::Data(_)
                | SearchResult::Other => None,
            })),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Adds an item that keeps `secret` and that only this program may read. Returns `false`,
    /// and changes nothing, if there is an item of `service` and `account` already.
    pub(crate) fn add_item(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<bool, KeychainError> {
        match self.keychain.add_generic_password(service, account, secret) {
            Ok(()) => Ok(true),
            Err(error) if error.code() == DUPLICATE_ITEM => Ok(false),
            // It was unlocked when it was opened, and has been locked since.
            Err(error) if would_ask(error) => Err(KeychainError::Locked),
            Err(error) => Err(error.into()),
        }
    }
}

impl Item {
    /// Deletes the item, whichever program added it. An item that is gone already, or that can't
    /// be deleted, is left as it is: the system's answer isn't passed on by the crate.
    pub(crate) fn delete(self) {
        self.0.delete();
    }
}

/// Whether the system refused with `error` because it would have to ask the user.
fn would_ask(error: Error) -> bool {
    matches!(error.code(), AUTH_FAILED | INTERACTION_NOT_ALLOWED)
}

/// Held while one thread works with dialogs off. The setting is the whole process's, so a second
/// thread that finished first would turn them on again under the other.
static DIALOGS: Mutex<()> = Mutex::new(());

/// Keeps the process's keychain dialogs off until it is dropped.
struct DialogsOff {
    /// Turns them on again when dropped. `None` if the app had them off before.
    _turn_on: Option<KeychainUserInteractionLock>,
    /// After `_turn_on`, since fields are dropped in order.
    _one_at_a_time: MutexGuard<'static, ()>,
}

impl DialogsOff {
    fn new() -> Result<Self, KeychainError> {
        let one_at_a_time = DIALOGS.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Self {
            _turn_on: turn_dialogs_off()?,
            _one_at_a_time: one_at_a_time,
        })
    }
}

/// Turns the process's keychain dialogs off until the result is dropped, or gives `None` if they
/// are off already. The caller holds [`DIALOGS`].
fn turn_dialogs_off() -> Result<Option<KeychainUserInteractionLock>, Error> {
    SecKeychain::user_interaction_allowed()?
        .then(SecKeychain::disable_user_interaction)
        .transpose()
}

#[cfg(test)]
mod tests;
