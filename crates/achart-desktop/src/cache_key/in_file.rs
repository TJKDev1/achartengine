//! The key in a file, for the systems whose keychain wouldn't keep it from other programs of the
//! user (ADR 0071).

use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::path::Path;

use super::{CacheKeyError, KEY_BYTES, ModuleCacheKey};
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

/// How the file is opened on every system: for reading and writing, and created if missing.
fn options() -> fs::OpenOptions {
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    options
}

/// Opens the file at `path`, creating it if it is missing, and locks it until it is dropped. Of
/// two processes that start at once, the second then waits for the first one's key.
///
/// The file is as private as its folder, whose access list it takes.
#[cfg(not(unix))]
fn open_locked(path: &Path) -> io::Result<File> {
    let file = options().open(path)?;
    file.lock()?;
    Ok(file)
}

#[cfg(unix)]
use unix::open_locked;

#[cfg(unix)]
pub(super) mod unix {
    use std::fs::{self, File, Metadata};
    use std::io;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    use std::path::Path;

    use crate::dev_channel::unix::current_user;

    /// How often [`open_locked`] opens the file in all. The second time gets a private one,
    /// unless other processes keep replacing it or its file system keeps no permissions.
    const TRIES: usize = 4;

    /// Opens the file at `path`, creating it if it is missing, and locks it until it is dropped.
    /// Of two processes that start at once, the second then waits for the first one's key.
    ///
    /// Only the user can read the file it returns. One that others could read is deleted and a
    /// new one made, rather than changed, since they may still have the old one open.
    pub(super) fn open_locked(path: &Path) -> io::Result<File> {
        let user = current_user()?;
        for _try in 0..TRIES {
            // Before opening it too, which fails for another user's private file without saying
            // whose it is.
            if let Ok(metadata) = fs::symlink_metadata(path) {
                check_owned_file(&metadata, user)?;
            }
            let file = super::options()
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)?;
            file.lock()?;
            let metadata = file.metadata()?;
            check_owned_file(&metadata, user)?;
            // Another process may have replaced the file while this one waited for its lock.
            if is_at(path, &metadata) {
                let others_can_open = metadata.mode() & 0o077 != 0;
                if !others_can_open {
                    return Ok(file);
                }
                fs::remove_file(path)?;
            }
        }
        Err(io::Error::other("other users can read it"))
    }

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
