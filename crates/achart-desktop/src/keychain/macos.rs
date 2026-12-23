//! The user's default keychain on macOS, read and changed without showing a dialog.
//!
//! The system lets only the program that added an item read it, and asks the user before another
//! may. With dialogs off, the other program is refused instead. The system knows a program by
//! its signature. Every version signed with the same certificate is one program, but a build
//! that Cargo signs is known only by its hash, so a rebuilt one counts as another program. Any
//! program may add and delete items.

use std::ffi::c_void;
use std::ptr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use security_framework::base::Error;
use security_framework::item::{ItemClass, ItemSearchOptions, Reference, SearchResult};
use security_framework::os::macos::keychain::{KeychainUserInteractionLock, SecKeychain};
use security_framework::os::macos::keychain_item::SecKeychainItem;
use security_framework::os::macos::passwords::find_generic_password;

use super::{Added, Answer, Found, Items, KeychainError, answer, failed};

/// A keychain that was unlocked when it was opened. Until it is dropped, the process shows no
/// keychain dialogs.
///
/// Hold one at a time: opening a second on the same thread deadlocks, since each holds the lock
/// on the process's dialogs. A second thread waits for the first to drop its own.
///
/// The system may go on refusing without a dialog for some 5 seconds after the drop, so other
/// code that uses the keychain right after may be refused where it would have asked the user.
pub(crate) struct Keychain {
    opened: SecKeychain,
    /// The same keychain for [`is_unlocked`], since the crate doesn't give its pointer. Null, or
    /// valid for as long as this lives.
    pointer: KeychainPointer,
    _dialogs_off: DialogsOff,
}

/// A `SecKeychainRef`, or null for what is the user's default keychain at the time of the call.
type KeychainPointer = *const c_void;

/// One item of a keychain. An item that later takes its place is another one.
pub(crate) struct Item(SecKeychainItem);

impl Keychain {
    /// Opens the user's default keychain, which is their login keychain unless they chose
    /// another. Fails with [`KeychainError::Locked`] if it is locked.
    pub(crate) fn open_default() -> Result<Self, KeychainError> {
        let dialogs_off = DialogsOff::new()?;
        Self::open(SecKeychain::default()?, ptr::null(), dialogs_off)
    }

    /// Opens `keychain`, which `pointer` must point to for as long as the result lives, or be null
    /// for the default keychain.
    fn open(
        keychain: SecKeychain,
        pointer: KeychainPointer,
        dialogs_off: DialogsOff,
    ) -> Result<Self, KeychainError> {
        let keychain = Self {
            opened: keychain,
            pointer,
            _dialogs_off: dialogs_off,
        };
        // Before any use, because a locked keychain may ask for its password even with dialogs
        // off, if other code in the process opened it while they were on.
        if !keychain.is_unlocked()? {
            return Err(KeychainError::Locked);
        }
        Ok(keychain)
    }

    /// Whether the keychain is unlocked.
    fn is_unlocked(&self) -> Result<bool, KeychainError> {
        let is_unlocked = is_unlocked(self.pointer)?;
        // The user may have made another keychain their default, whose state says nothing about
        // the open one.
        if self.pointer.is_null() && SecKeychain::default()? != self.opened {
            return Err(KeychainError::Failed("the default keychain changed".into()));
        }
        Ok(is_unlocked)
    }

    /// What `error` means. It asks for the lock state again, since the keychain may have been
    /// locked after it was opened.
    fn answer(&self, error: Error) -> Result<Answer, KeychainError> {
        answer(error.code(), &error.to_string(), self.is_unlocked()?)
    }

    /// The item of `service` and `account`, which any program may look up.
    fn item(&self, service: &str, account: &str) -> Result<Option<Item>, KeychainError> {
        let found = ItemSearchOptions::new()
            .keychains(std::slice::from_ref(&self.opened))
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
            Err(error) => match self.answer(error)? {
                Answer::Missing => Ok(None),
                Answer::AlreadyThere | Answer::Refused => Err(error.into()),
            },
        }
    }
}

impl Items for Keychain {
    type Item = Item;

    fn find(&self, service: &str, account: &str) -> Result<Found<Item>, KeychainError> {
        // The item first: if another process replaces it before the read, the caller deletes the
        // old item at most, and never the new one.
        let Some(item) = self.item(service, account)? else {
            return Ok(Found::Nothing);
        };
        let keychains = std::slice::from_ref(&self.opened);
        match find_generic_password(Some(keychains), service, account) {
            Ok((secret, _)) => Ok(Found::Readable(item, secret.to_vec())),
            Err(error) => match self.answer(error)? {
                Answer::Refused => Ok(Found::Refused(item)),
                Answer::Missing => Ok(Found::Nothing),
                Answer::AlreadyThere => Err(error.into()),
            },
        }
    }

    fn add(&self, service: &str, account: &str, secret: &[u8]) -> Result<Added, KeychainError> {
        match self.opened.add_generic_password(service, account, secret) {
            Ok(()) => Ok(Added::Yes),
            Err(error) => match self.answer(error)? {
                Answer::AlreadyThere => Ok(Added::AlreadyThere),
                Answer::Missing | Answer::Refused => Err(error.into()),
            },
        }
    }

    fn delete(&self, item: Item) {
        // The crate doesn't pass on what the system answers.
        item.0.delete();
    }
}

impl From<Error> for KeychainError {
    fn from(error: Error) -> Self {
        failed(error.code(), &error.to_string())
    }
}

/// Whether `keychain` is unlocked. It never asks the user. `keychain` must be null or valid.
#[expect(
    unsafe_code,
    reason = "SecKeychainGetStatus is a system call that security-framework doesn't wrap; ADR 0071 \
              needs it to leave a locked keychain alone"
)]
fn is_unlocked(keychain: KeychainPointer) -> Result<bool, KeychainError> {
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainGetStatus(keychain: *const c_void, status: *mut u32) -> i32;
    }
    /// `kSecUnlockStateStatus`.
    const UNLOCKED: u32 = 1;

    let mut status = 0;
    // SAFETY: `keychain` is null, which the call takes for the default keychain, or a live
    // `SecKeychainRef`, and `status` is a live local that it writes one `u32` into.
    let code = unsafe { SecKeychainGetStatus(keychain, &raw mut status) };
    if code != 0 {
        return Err(Error::from_code(code).into());
    }
    Ok(status & UNLOCKED != 0)
}

/// Held while one thread works with dialogs off. The setting is the whole process's, so a second
/// thread that finished first would turn them on again under the other.
static DIALOGS: Mutex<()> = Mutex::new(());

/// Keeps the process's keychain dialogs off until it is dropped.
struct DialogsOff {
    /// Dropping it turns the dialogs on again. `None` if the app had them off before.
    _on_again_when_dropped: Option<KeychainUserInteractionLock>,
    /// Last, since fields are dropped in order.
    _one_at_a_time: MutexGuard<'static, ()>,
}

impl DialogsOff {
    fn new() -> Result<Self, KeychainError> {
        let one_at_a_time = DIALOGS.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Self {
            _on_again_when_dropped: turn_dialogs_off()?,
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
