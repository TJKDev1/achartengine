//! The locks between processes that have one workspace open. They keep a save from deleting
//! stores another process uses (ADR 0096), and a name a node claimed for it alone (ADR 0021).
//!
//! The system drops a lock when its process ends. A file is locked even where it can only be
//! read, so a process that may not write in a workspace still keeps its stores.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

/// Locked while a save changes a workspace's folder, while a process writes one of its stores,
/// and while one finds its stores or marks them as in use. It stays when nobody holds it, since deleting a lock file lets two processes lock two
/// files.
pub(crate) const LOCK_FILE: &str = ".workspace.lock";
/// Locked in a stores folder while a process uses the stores. A plugin id has no space, so no
/// plugin's folder has this name.
pub(crate) const IN_USE_FILE: &str = "in use";
/// What the name of each file starts with that is locked in a stores folder while a node holds a
/// name. After it come the plugin's id and the name in hex, so names that differ only in case
/// are different files on every platform.
const CLAIM_PREFIX: &str = "claim ";

/// Why a process locks a workspace's folder.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// To find stores or mark them as in use. Several processes may at once.
    Stores,
    /// To change the folder or a store in it. Waits for everyone else.
    Save,
}

/// Locks the workspace's `folder` until the file is dropped. Waits for a save or a store's write
/// in another process, which holds the lock only while it writes. `None` if the lock file can't be opened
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
    _file: File,
}

impl StoresLock {
    /// Marks `folder` as in use. Several processes may. `None` if there is no folder or it can't
    /// be locked.
    pub(crate) fn shared(folder: &Path) -> Option<Self> {
        let file = open(&folder.join(IN_USE_FILE))?;
        file.lock_shared().ok()?;
        Some(Self { _file: file })
    }

    /// Locks `folder` for deleting it, or gives `None` if a process uses it or it can't be
    /// locked.
    pub(crate) fn try_exclusive(folder: &Path) -> Option<Self> {
        let file = open(&folder.join(IN_USE_FILE))?;
        file.try_lock().ok()?;
        Some(Self { _file: file })
    }
}

/// The lock on a name that a node claimed in its plugin's store, held until it is dropped.
#[derive(Debug)]
pub(crate) struct ClaimLock {
    _file: File,
}

impl ClaimLock {
    /// Locks `name` for `plugin` in the stores folder `folder`, or gives `None` if another process
    /// holds it. Take one only while holding the folder's [`StoresLock`], so that no save deletes
    /// the file.
    pub(crate) fn try_new(folder: &Path, plugin: &str, name: &str) -> io::Result<Option<Self>> {
        let mut file_name = format!("{CLAIM_PREFIX}{plugin} ");
        for byte in name.bytes() {
            // Writing to a string can't fail.
            let _written = write!(file_name, "{byte:02x}");
        }
        let path = folder.join(file_name);
        let Some(file) = open(&path) else {
            let message = format!("couldn't open {}", path.display());
            return Err(io::Error::other(message));
        };
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Whether the file at `path` in a stores folder is one this makes. It holds nothing, and a
    /// link isn't one.
    pub(crate) fn is_file(path: &Path) -> bool {
        let name = path.file_name().and_then(|name| name.to_str());
        name.is_some_and(|name| name.starts_with(CLAIM_PREFIX))
            && path
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() == 0)
    }
}

/// A folder this process found, to tell it from another that takes its place.
#[derive(Debug)]
pub(crate) struct FolderId {
    /// The device and the number of the folder on it, or zeros on Windows. It moves no folder
    /// that holds an open file, such as the lock on the stores, so any folder there counts.
    number: (u64, u64),
    /// Open, so the system doesn't give the number to a new folder. It isn't read again: after
    /// its disk went away, that fails for good.
    #[cfg(unix)]
    _folder: File,
}

impl FolderId {
    /// The folder at `path`, or `None` if there is none.
    pub(crate) fn of(path: &Path) -> io::Result<Option<Self>> {
        match path.metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let folder = File::open(path)?;
            let meta = folder.metadata()?;
            Ok(Some(Self {
                number: (meta.dev(), meta.ino()),
                _folder: folder,
            }))
        }
        #[cfg(not(unix))]
        Ok(Some(Self { number: (0, 0) }))
    }

    /// Whether the folder at `path` is this one.
    pub(crate) fn is_at(&self, path: &Path) -> io::Result<bool> {
        let there = Self::of(path)?;
        Ok(there.is_some_and(|there| there.number == self.number))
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

    use super::{Access, FolderId, IN_USE_FILE, LOCK_FILE, StoresLock, lock_folder};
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

    #[test]
    fn a_file_or_nothing_in_the_folders_place_is_no_folder() {
        let folder = empty_folder("locks-id");
        fs::create_dir_all(&folder).unwrap();
        let id = FolderId::of(&folder).unwrap().unwrap();
        assert!(id.is_at(&folder).unwrap());
        let file = folder.join("plugins");
        assert!(FolderId::of(&file).unwrap().is_none(), "nothing");
        fs::write(&file, b"not a folder").unwrap();
        assert!(FolderId::of(&file).unwrap().is_none(), "a file");
        assert!(!id.is_at(&file).unwrap());
        fs::remove_dir_all(folder).unwrap();
    }
}
