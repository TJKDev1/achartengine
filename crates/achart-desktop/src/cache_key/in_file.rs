//! The key in a file, for the systems whose keychain wouldn't keep it from other programs of the
//! user (ADR 0071).

use std::fs::File;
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
    let mut file = open_locked(path).map_err(failed)?;
    if let Some(key) = read(&file).map_err(failed)? {
        return Ok(key);
    }
    let key = ModuleCacheKey::random()?;
    write(&mut file, &key).map_err(failed)?;
    Ok(key)
}

/// Opens the file at `path`, creating it if it is missing, and locks it until it is dropped. Of
/// two processes that start at once, the second then waits for the first one's key.
fn open_locked(path: &Path) -> io::Result<File> {
    std::fs::create_dir_all(parent_of(path))?;
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    file.lock()?;
    Ok(file)
}

/// The key in `file`, or `None` if it holds none: it is new, a crash cut its write short, or
/// other users could read it.
fn read(mut file: &File) -> io::Result<Option<ModuleCacheKey>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            return Ok(None);
        }
    }
    if file.metadata()?.len() != KEY_BYTES as u64 {
        return Ok(None);
    }
    let mut key = [0; KEY_BYTES];
    file.read_exact(&mut key)?;
    Ok(Some(ModuleCacheKey(key)))
}

/// Replaces what `file` holds with `key`, and waits until it is on disk: after a power cut a
/// file can have its length but zeros in place of the key.
fn write(file: &mut File, key: &ModuleCacheKey) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(key.bytes())?;
    file.sync_all()
}
