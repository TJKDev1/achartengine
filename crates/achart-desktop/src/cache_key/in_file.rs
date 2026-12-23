//! The key in a file, for the systems whose keychain wouldn't keep it from other programs of the
//! user (ADR 0071).

use std::fs::{self, File, TryLockError};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::path::Path;
use std::thread;
use std::time::Duration;

use super::{CacheKeyError, KEY_BYTES, ModuleCacheKey};
#[cfg(unix)]
use crate::dev_channel::unix::current_user;
use crate::disk::parent_of;

/// The key in the file at `path`, which is made if it is missing.
pub(super) fn key(path: &Path) -> Result<ModuleCacheKey, CacheKeyError> {
    let failed = |error| CacheKeyError::File {
        path: path.to_owned(),
        error,
    };
    fs::create_dir_all(parent_of(path)).map_err(failed)?;
    let mut file = open_locked(path).map_err(failed)?;
    if let Some(key) = read(&file).map_err(failed)? {
        return Ok(key);
    }
    let key = ModuleCacheKey::random()?;
    write(&mut file, &key).map_err(failed)?;
    Ok(key)
}

/// The key in `file`, or `None` if it holds none: it is new, or a crash cut its write short.
fn read(mut file: &File) -> io::Result<Option<ModuleCacheKey>> {
    if file.metadata()?.len() != KEY_BYTES as u64 {
        return Ok(None);
    }
    let mut stored = [0; KEY_BYTES];
    file.read_exact(&mut stored)?;
    Ok(ModuleCacheKey::from_stored(&stored))
}

/// Replaces what `file` holds with `key`, and waits until it is on disk.
fn write(file: &mut File, key: &ModuleCacheKey) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(key.bytes())?;
    file.sync_all()
}

/// Opens the file at `path`, creating it if it is missing, and locks it until it is dropped. Of
/// two processes that start at once, the second then waits for the first one's key.
///
/// On Unix only the user can read the file it returns. One that others could read is deleted and
/// a new one made, rather than changed, since they may still have the old one open. On Windows
/// the file is as private as its folder, whose access list it takes.
fn open_locked(path: &Path) -> io::Result<File> {
    for _try in 0..TRIES {
        let file = open(path)?;
        lock(&file, LOCK_TRIES)?;
        if is_settled(path, &file)? {
            return Ok(file);
        }
    }
    Err(io::Error::other("other users can read it"))
}

/// How often [`open_locked`] opens the file in all. The second time gets a private one, unless
/// other processes keep replacing it or its file system keeps no permissions.
const TRIES: usize = 4;

/// How often [`open_locked`] tries to lock the file, which makes 2 seconds. A process that writes
/// its key holds the lock for milliseconds. Another user may hold a file they can read for good,
/// and a start of the app mustn't wait for that.
const LOCK_TRIES: usize = 200;

/// How long [`lock`] pauses after a try.
const LOCK_PAUSE: Duration = Duration::from_millis(10);

/// Opens the file at `path` for reading and writing, or creates it.
fn open(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        // Opening another user's private file fails without saying whose it is, so this comes
        // first.
        if let Ok(metadata) = fs::symlink_metadata(path) {
            unix::check_owned_file(&metadata, current_user()?)?;
        }
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// Locks `file`, or fails if another process still holds it after `tries` tries.
pub(super) fn lock(file: &File, tries: usize) -> io::Result<()> {
    for _try in 0..tries {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => thread::park_timeout(LOCK_PAUSE),
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    Err(TryLockError::WouldBlock.into())
}

/// Whether the locked `file` is the one at `path` and, on Unix, the user's alone. Deletes one
/// that others could read.
#[cfg_attr(
    not(unix),
    expect(
        unused_variables,
        clippy::unnecessary_wraps,
        reason = "nothing replaces the file on Windows"
    )
)]
fn is_settled(path: &Path, file: &File) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        let metadata = file.metadata()?;
        unix::check_owned_file(&metadata, current_user()?)?;
        // Another process may have replaced the file while this one waited for its lock.
        if !unix::is_at(path, &metadata) {
            return Ok(false);
        }
        let others_can_open = metadata.mode() & 0o077 != 0;
        if others_can_open {
            fs::remove_file(path)?;
        }
        Ok(!others_can_open)
    }
    #[cfg(not(unix))]
    Ok(true)
}

#[cfg(unix)]
pub(super) mod unix {
    use std::fs::{self, Metadata};
    use std::io;
    use std::os::unix::fs::MetadataExt as _;
    use std::path::Path;

    /// Refuses what isn't a regular file, such as a link, and what another user owns, such as a
    /// file that a run with `sudo` left behind.
    pub(in super::super) fn check_owned_file(
        metadata: &Metadata,
        user: libc::uid_t,
    ) -> io::Result<()> {
        if !metadata.is_file() {
            return Err(io::Error::other("it isn't a regular file"));
        }
        if metadata.uid() != user {
            return Err(io::Error::other(format!(
                "it belongs to another user (id {})",
                metadata.uid()
            )));
        }
        Ok(())
    }

    /// Whether the file at `path` is the one `opened` describes.
    pub(in super::super) fn is_at(path: &Path, opened: &Metadata) -> bool {
        fs::symlink_metadata(path)
            .is_ok_and(|there| (there.dev(), there.ino()) == (opened.dev(), opened.ino()))
    }
}
