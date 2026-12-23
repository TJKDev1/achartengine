//! The key that signs the compiled-module cache (ADR 0071): 32 random bytes made on first use,
//! kept in the keychain on macOS, in a file only the user can read on Linux, and in a file as
//! private as its folder on Windows.

use std::path::{Path, PathBuf};
use std::{fmt, io};

/// How many bytes the key has.
const KEY_BYTES: usize = 32;

/// The key an app passes to [`WasmtimeRuntime::with_cache`](crate::WasmtimeRuntime::with_cache),
/// from [`module_cache_key`]. Its `Debug` doesn't show the bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct ModuleCacheKey([u8; KEY_BYTES]);

impl ModuleCacheKey {
    /// The key's bytes. Whoever has them can put native code in the app, so don't log them.
    #[must_use]
    pub const fn bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }

    /// A new key from the system's random source.
    fn random() -> Result<Self, CacheKeyError> {
        let mut key = [0; KEY_BYTES];
        getrandom::fill(&mut key).map_err(|error| CacheKeyError::Random(error.to_string()))?;
        Ok(Self(key))
    }

    /// The key in `stored`, or `None` if that holds none. Zeros are no key: after a power cut a
    /// file can have its length without its bytes.
    fn from_stored(stored: &[u8]) -> Option<Self> {
        let key = <[u8; KEY_BYTES]>::try_from(stored).ok()?;
        (key != [0; KEY_BYTES]).then_some(Self(key))
    }
}

impl fmt::Debug for ModuleCacheKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModuleCacheKey").finish_non_exhaustive()
    }
}

/// Why [`module_cache_key`] has no key to give.
#[derive(Debug)]
pub enum CacheKeyError {
    /// The operating system's random source failed.
    Random(String),
    /// The key's file can't be read or written, or it isn't the user's own private file.
    File {
        /// The file.
        path: PathBuf,
        /// What the system answered.
        error: io::Error,
    },
    /// The user's keychain is locked, as in a session that nobody logged in to at the screen.
    KeychainLocked,
    /// The keychain holds an item the app can't use, and it didn't let the app replace it.
    NotReplaced,
    /// The keychain failed in another way, with what the system said.
    Keychain(String),
}

impl fmt::Display for CacheKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Random(error) => write!(f, "the system's random source failed: {error}"),
            Self::File { path, error } => {
                write!(f, "can't keep the key in {}: {error}", path.display())
            }
            Self::KeychainLocked => f.write_str("the keychain is locked"),
            Self::NotReplaced => {
                f.write_str("the keychain's item can't be used or replaced by this app")
            }
            Self::Keychain(error) => write!(f, "the keychain failed: {error}"),
        }
    }
}

impl std::error::Error for CacheKeyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::File { error, .. } => Some(error),
            Self::Random(_) | Self::KeychainLocked | Self::NotReplaced | Self::Keychain(_) => None,
        }
    }
}

/// The key that signs the app's compiled modules, made on the first call and the same after it,
/// for [`WasmtimeRuntime::with_cache`](crate::WasmtimeRuntime::with_cache).
///
/// On macOS the key is in the user's default keychain, in an item named `service`, such as the
/// app's bundle id. The system lets only the program that made the item read it. Every version of
/// an app signed with the same certificate is one program, but each unsigned or ad hoc signed
/// build is one of its own. An item the app can't read, or one that holds no key, is replaced by
/// a new key, which costs compiling each plugin once more. Builds with different signatures would
/// replace each other's, so give a beta or a developer build its own `service`. `file` isn't
/// used.
///
/// On Windows and Linux the key is in `file`. Put it in the user's local data folder, outside the
/// cache folder. On Linux only the user can read it, and one that others could read is replaced.
/// On Windows it is as private as its folder. `service` isn't used.
///
/// The key keeps native code that other programs write into the cache out of the app only on
/// macOS, in an app signed with the hardened runtime and library validation. Any other build can
/// be started with code of another program inside it, so the cache gives that program nothing it
/// didn't have. Even in a signed app, another program can replace the item with a key of its own,
/// until #988. ADR 0071 has the details.
///
/// It shows no dialog, with one exception: a keychain that locks in the moment between the check
/// of its lock and the read could ask for its password. On macOS it turns the keychain's dialogs
/// off for the whole process while it runs, some tens of milliseconds, and another thread's use
/// of the keychain that needs one fails meanwhile, and for about 5 seconds after. Call it at the
/// start, before other code uses the keychain.
///
/// After an error, run without the cache: [`WasmtimeRuntime::new`](crate::WasmtimeRuntime::new)
/// compiles each plugin on every start. Don't keep the key in a file on macOS instead, since
/// other programs could read it there and put native code in the app.
///
/// # Errors
///
/// On macOS, [`CacheKeyError::KeychainLocked`], [`CacheKeyError::NotReplaced`] or
/// [`CacheKeyError::Keychain`]. Elsewhere, [`CacheKeyError::File`]. [`CacheKeyError::Random`] if
/// a new key can't be made.
#[expect(unused_variables, reason = "each system uses one of the two")]
pub fn module_cache_key(service: &str, file: &Path) -> Result<ModuleCacheKey, CacheKeyError> {
    #[cfg(target_os = "macos")]
    {
        in_keychain::key(&crate::keychain::Keychain::open_default()?, service)
    }
    #[cfg(not(target_os = "macos"))]
    {
        in_file::key(file)
    }
}

#[cfg(any(target_os = "macos", test))]
mod in_keychain;

#[cfg(any(not(target_os = "macos"), test))]
mod in_file;

#[cfg(test)]
mod tests;
