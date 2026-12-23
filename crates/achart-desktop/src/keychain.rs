//! Items in a keychain: what the host asks of one and what its answers mean. macOS's own is in
//! `keychain/macos.rs`. Everything else builds on every system, so the tests run on each.

use std::fmt;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub(crate) use macos::Keychain;

/// The items of a keychain. Tests use one in memory, so they leave the user's alone.
pub(crate) trait Items {
    /// Names one item, and never another that takes its place later.
    type Item;

    /// The item of `service` and `account`.
    fn find(&self, service: &str, account: &str) -> Result<Found<Self::Item>, KeychainError>;

    /// Adds an item that keeps `secret` and that only this program may read, unless there is
    /// one of `service` and `account` already.
    fn add(&self, service: &str, account: &str, secret: &[u8]) -> Result<Added, KeychainError>;

    /// Deletes `item`, whichever program added it. One that is gone already, or that can't be
    /// deleted, is left as it is.
    fn delete(&self, item: Self::Item);
}

/// What [`Items::find`] found.
pub(crate) enum Found<Item> {
    /// There is no such item.
    Nothing,
    /// An item this program may read, and its secret.
    Readable(Item, Vec<u8>),
    /// An item that another program added, or another build of this one.
    Refused(Item),
}

/// What [`Items::add`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Added {
    /// It added the item.
    Yes,
    /// There was an item already, which it left alone.
    AlreadyThere,
}

/// Why a keychain didn't answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeychainError {
    /// It is locked, as in a session that nobody logged in to at the screen.
    Locked,
    /// It failed in another way, with what the system said.
    Failed(String),
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked => f.write_str("the keychain is locked"),
            Self::Failed(error) => f.write_str(error),
        }
    }
}

/// What the system says of an item instead of giving or adding it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// There is no such item.
    Missing,
    /// There is one already.
    AlreadyThere,
    /// It belongs to another program.
    Refused,
}

/// `errSecAuthFailed`.
const AUTH_FAILED: i32 = -25293;
/// `errSecDuplicateItem`.
const DUPLICATE_ITEM: i32 = -25299;
/// `errSecItemNotFound`.
const ITEM_NOT_FOUND: i32 = -25300;
/// `errSecInteractionNotAllowed`.
const INTERACTION_NOT_ALLOWED: i32 = -25308;

/// What the error `code` means, which the system describes as `message`, from a keychain that
/// is unlocked if `is_unlocked`.
///
/// With dialogs off, a locked keychain answers with the same codes as an unlocked one does for
/// another program's item. The host replaces another program's item, so without the lock state
/// it would delete a good one.
fn answer(code: i32, message: &str, is_unlocked: bool) -> Result<Answer, KeychainError> {
    match code {
        ITEM_NOT_FOUND => Ok(Answer::Missing),
        DUPLICATE_ITEM => Ok(Answer::AlreadyThere),
        AUTH_FAILED | INTERACTION_NOT_ALLOWED if is_unlocked => Ok(Answer::Refused),
        AUTH_FAILED | INTERACTION_NOT_ALLOWED => Err(KeychainError::Locked),
        _ => Err(failed(code, message)),
    }
}

/// The error for `code`, which the system describes as `message`.
fn failed(code: i32, message: &str) -> KeychainError {
    KeychainError::Failed(format!("{message} ({code})"))
}

#[cfg(test)]
mod tests {
    use super::{Answer, KeychainError, answer};

    #[test]
    fn a_refusal_means_another_programs_item_only_if_the_keychain_is_unlocked() {
        for code in [-25293, -25308] {
            assert_eq!(answer(code, "no", true), Ok(Answer::Refused), "{code}");
            assert_eq!(
                answer(code, "no", false),
                Err(KeychainError::Locked),
                "{code}"
            );
        }
        for is_unlocked in [true, false] {
            assert_eq!(answer(-25300, "", is_unlocked), Ok(Answer::Missing));
            assert_eq!(answer(-25299, "", is_unlocked), Ok(Answer::AlreadyThere));
        }
        let failed = answer(-25307, "no default keychain", true).unwrap_err();
        assert_eq!(failed.to_string(), "no default keychain (-25307)");
        assert_eq!(KeychainError::Locked.to_string(), "the keychain is locked");
    }
}
