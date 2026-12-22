//! The locks that keep a save from deleting stores another process uses (ADR 0096).
//!
//! The system drops a lock when its process ends. A file is locked even where it can only be
//! read, so a process that may not write in a workspace still keeps its stores.

use std::fs::{File, OpenOptions};
use std::path::Path;

/// Locked while a save changes a workspace's folder, and while a process finds or claims its
/// stores. It stays when nobody holds it, since deleting a lock file lets two processes lock two
/// files.
pub(crate) const LOCK_FILE: &str = ".workspace.lock";
/// Locked in a stores folder while a process uses the stores. A plugin id has no space, so no
/// plugin's folder has this name.
pub(crate) const IN_USE_FILE: &str = "in use";

/// Why a process locks a workspace's folder.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// To find or claim stores. Several processes may at once.
    Stores,
    /// To change the folder. Waits for everyone else.
    Save,
}

/// Locks the workspace's `folder` until the file is dropped. Waits for a save in another
/// process, which holds the lock only while it writes. `None` if the lock file can't be opened
/// or locked, as on some network shares.
pub(crate) fn lock_folder(folder: &Path, access: Access) -> Option<File> {
    let lock = open(&folder.join(LOCK_FILE))?;
    match access {
        Access::Stores => lock.lock_shared(),
        Access::Save => lock.lock(),
    }
    .ok()?;
    Some(lock)
}

/// The lock on a stores folder, held until it is dropped.
///
/// Take one only while holding the workspace's folder with [`lock_folder`], so that no save
/// deletes the lock file in between.
#[derive(Debug)]
pub(crate) struct StoresLock {
    file: File,
}

impl StoresLock {
    /// Marks `folder` as in use. Several processes may. `None` if there is no folder or it can't
    /// be locked.
    pub(crate) fn shared(folder: &Path) -> Option<Self> {
        let file = open(&folder.join(IN_USE_FILE))?;
        file.lock_shared().ok()?;
        Some(Self { file })
    }

    /// Whether `folder` is still the one this locked. Another may be in its place, if someone
    /// moved or deleted the folder.
    pub(crate) fn is_of(&self, folder: &Path) -> bool {
        let Ok(there) = folder.join(IN_USE_FILE).metadata() else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            self.file
                .metadata()
                .is_ok_and(|own| (own.dev(), own.ino()) == (there.dev(), there.ino()))
        }
        // Windows moves no folder that holds an open file, so a lock file there is this one.
        #[cfg(not(unix))]
        {
            there.is_file() && self.file.metadata().is_ok()
        }
    }

    /// Locks `folder` for deleting it, or gives `None` if a process uses it or it can't be
    /// locked.
    pub(crate) fn try_exclusive(folder: &Path) -> Option<Self> {
        let file = open(&folder.join(IN_USE_FILE))?;
        file.try_lock().ok()?;
        Some(Self { file })
    }
}

/// Opens the lock file at `path`, making it if it's missing. One that may only be read, such as
/// another user's, still locks.
fn open(path: &Path) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .or_else(|_| File::open(path))
        .ok()
        .filter(|file| file.metadata().is_ok_and(|meta| meta.is_file()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Access, IN_USE_FILE, LOCK_FILE, StoresLock, lock_folder};
    use crate::tests::empty_folder;

    #[test]
    fn a_save_locks_the_folder_alone_and_others_share_it() {
        let folder = empty_folder("locks-folder");
        fs::create_dir_all(&folder).unwrap();
        let open = lock_folder(&folder, Access::Stores).unwrap();
        let other = fs::File::open(folder.join(LOCK_FILE)).unwrap();
        assert!(other.try_lock_shared().is_ok(), "a second open");
        other.unlock().unwrap();
        assert!(other.try_lock().is_err(), "no save during an open");
        drop(open);
        let save = lock_folder(&folder, Access::Save).unwrap();
        assert!(other.try_lock_shared().is_err(), "no open during a save");
        drop(save);
        assert!(other.try_lock().is_ok(), "free again");
        let missing = folder.join("missing");
        assert!(lock_folder(&missing, Access::Stores).is_none());
        drop(other);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_lock_file_that_may_only_be_read_still_locks() {
        let folder = empty_folder("locks-read-only");
        fs::create_dir_all(&folder).unwrap();
        for file in [LOCK_FILE, IN_USE_FILE] {
            let path = folder.join(file);
            fs::write(&path, b"").unwrap();
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&path, permissions).unwrap();
        }
        assert!(lock_folder(&folder, Access::Stores).is_some());
        let live = StoresLock::shared(&folder).unwrap();
        assert!(StoresLock::try_exclusive(&folder).is_none(), "in use");
        drop(live);
        assert!(StoresLock::try_exclusive(&folder).is_some());
        #[cfg(windows)]
        for file in [LOCK_FILE, IN_USE_FILE] {
            // Windows deletes no read-only file.
            let path = folder.join(file);
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            #[expect(clippy::permissions_set_readonly_false, reason = "Windows only")]
            permissions.set_readonly(false);
            fs::set_permissions(&path, permissions).unwrap();
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
