//! The locks between processes that share stores.
//!
//! | File | Who locks it | What it protects | If it is taken |
//! |---|---|---|---|
//! | `.workspace.lock` in the workspace's folder | A save, alone. A process that finds its stores or marks them as in use, together with others. | Which stores folder `workspace.json` names, and that folder until it is marked (ADR 0096) | The process waits. A save holds it only while it writes. |
//! | `in use` in a stores folder | A process for as long as it uses the stores, together with others. A save that deletes the folder, alone. | The folder and the lock files in it, from being deleted (ADR 0096) | The save leaves the folder. |
//! | `write <plugin id>` in a stores folder | A process while it changes that plugin's store | What another process wrote to the store (ADR 0021) | The process waits, for 50 ms in all in one step, and then the write fails. |
//! | `claim <plugin id> <name in hex>` in a stores folder | A process while one of its nodes holds the name | The name (ADR 0021) | The claim gets `false`. |
//!
//! A process takes `.workspace.lock` first, then `in use`, and only then one of the others. Two
//! processes can't wait for each other: a process that waits for `.workspace.lock` holds nothing
//! that another waits for without giving up, and one that has it waits for no other lock.
//!
//! The system drops a lock when its process ends. A lock file stays when nobody holds it, since
//! deleting one lets two processes lock two files. A file is locked even where it can only be read,
//! so a process that may not write in a workspace still keeps its stores.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const LOCK_FILE: &str = ".workspace.lock";
/// A plugin id has no space, so no plugin's folder has the name of this file or of the two below.
pub(crate) const IN_USE_FILE: &str = "in use";
/// What the name of a store's write lock starts with. The plugin's id comes after it.
pub(crate) const WRITE_PREFIX: &str = "write ";
/// What the name of a claimed name's lock starts with. After it come the plugin's id and the name
/// in hex, so names that differ only in case are different files on every platform.
pub(crate) const CLAIM_PREFIX: &str = "claim ";
/// How long a write waits before it asks for the lock again. Writing a store to the disk takes a
/// few milliseconds, so a shorter wait would only ask more often.
const WRITE_PAUSE: Duration = Duration::from_millis(2);
/// How many times the writes of one step wait, which makes 50 ms in all.
const PAUSES_IN_A_STEP: u32 = 25;
/// The system's errors for too many open files, in one process or in all.
#[cfg(unix)]
const TOO_MANY_OPEN_FILES: &[i32] = &[23, 24];
#[cfg(not(unix))]
const TOO_MANY_OPEN_FILES: &[i32] = &[4];

/// Why a process didn't get a lock.
#[derive(Debug)]
pub(crate) enum NoLock {
    /// Another process holds it.
    Taken,
    /// An error that goes away, such as too many open files.
    Passing(io::Error),
    /// Nothing can be locked there, as on some network shares.
    Impossible(io::Error),
}

impl From<io::Error> for NoLock {
    fn from(error: io::Error) -> Self {
        let too_many_files = error
            .raw_os_error()
            .is_some_and(|code| TOO_MANY_OPEN_FILES.contains(&code));
        if too_many_files || error.kind() == io::ErrorKind::Interrupted {
            Self::Passing(error)
        } else {
            Self::Impossible(error)
        }
    }
}

impl From<TryLockError> for NoLock {
    fn from(error: TryLockError) -> Self {
        match error {
            TryLockError::WouldBlock => Self::Taken,
            TryLockError::Error(error) => error.into(),
        }
    }
}

/// The lock, or `None` where nothing can be locked, so that stores work there too. Any other
/// reason for having no lock is an error.
pub(crate) fn where_possible<T>(lock: Result<T, NoLock>) -> io::Result<Option<T>> {
    match lock {
        Ok(lock) => Ok(Some(lock)),
        Err(NoLock::Impossible(_)) => Ok(None),
        Err(NoLock::Passing(error)) => Err(error),
        Err(NoLock::Taken) => Err(io::Error::other("another process is writing it")),
    }
}

/// A locked file, unlocked and closed when this is dropped.
///
/// Closing alone isn't enough. A process that another thread starts has a copy of each open file
/// until it runs its own program, and on macOS and Linux the lock lasts as long as any copy is
/// open. Whoever asked next would then find the file locked, and a save would leave a stores folder
/// that it was to delete.
#[derive(Debug)]
pub(crate) struct Held(File);

impl Held {
    /// Keeps `file` locked, which the caller has locked.
    pub(crate) const fn new(file: File) -> Self {
        Self(file)
    }

    /// Another handle to the same open file, which is what a process that starts has of it.
    #[cfg(test)]
    pub(crate) fn copy(&self) -> File {
        self.0.try_clone().unwrap()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // If this fails, closing the file still ends the lock, once no process has a copy.
        let _closing_is_left = self.0.unlock();
    }
}

/// Why a process locks a workspace's folder.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// To find stores or mark them as in use. Several processes may at once.
    Stores,
    /// To change the folder. Waits for everyone else.
    Save,
}

/// Locks the workspace's `folder` until the lock is dropped. Waits for a save in another
/// process, which holds the lock only while it writes.
pub(crate) fn lock_folder(folder: &Path, access: Access) -> Result<Held, NoLock> {
    let lock = open(&folder.join(LOCK_FILE))?;
    match access {
        Access::Stores => lock.lock_shared(),
        Access::Save => lock.lock(),
    }?;
    Ok(Held::new(lock))
}

/// The lock on a stores folder, held until it is dropped.
///
/// In a workspace, take one only while holding the workspace's folder with [`lock_folder`], so
/// that no save deletes the lock file in between.
#[derive(Debug)]
pub(crate) struct StoresLock {
    folder: PathBuf,
    _file: Held,
}

impl StoresLock {
    /// Marks `folder` as in use. Several processes may.
    pub(crate) fn shared(folder: &Path) -> Result<Self, NoLock> {
        let file = open(&folder.join(IN_USE_FILE))?;
        file.lock_shared()?;
        Ok(Self {
            folder: folder.to_path_buf(),
            _file: Held::new(file),
        })
    }

    /// Locks `folder` for deleting it, unless a process uses it.
    pub(crate) fn try_exclusive(folder: &Path) -> Result<Self, NoLock> {
        let file = open(&folder.join(IN_USE_FILE))?;
        file.try_lock()?;
        Ok(Self {
            folder: folder.to_path_buf(),
            _file: Held::new(file),
        })
    }
}

/// How much longer the writes of one step may wait for other processes. Together they get 50 ms, so
/// that a plugin that writes many times in an update can't hold the window up for longer.
#[derive(Debug)]
pub(crate) struct Patience {
    /// How many more times they may wait for [`WRITE_PAUSE`].
    pub(crate) pauses: u32,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            pauses: PAUSES_IN_A_STEP,
        }
    }
}

/// The lock on changing one plugin's store, held until it is dropped.
#[derive(Debug)]
pub(crate) struct WriteLock {
    _file: Held,
}

impl WriteLock {
    /// Locks `plugin`'s store in the stores folder `folder`, waiting for other processes while
    /// `patience` lasts.
    pub(crate) fn wait(
        folder: &Path,
        plugin: &str,
        patience: &mut Patience,
    ) -> Result<Self, NoLock> {
        Self::wait_with(folder, plugin, patience, pause)
    }

    fn wait_with(
        folder: &Path,
        plugin: &str,
        patience: &mut Patience,
        mut pause: impl FnMut(),
    ) -> Result<Self, NoLock> {
        let file = open(&folder.join(format!("{WRITE_PREFIX}{plugin}")))?;
        for _ in 0..patience.pauses {
            match file.try_lock().map_err(NoLock::from) {
                Ok(()) => {
                    return Ok(Self {
                        _file: Held::new(file),
                    });
                }
                Err(NoLock::Taken) => {
                    patience.pauses -= 1;
                    pause();
                }
                Err(no_lock) => return Err(no_lock),
            }
        }
        file.try_lock()?;
        Ok(Self {
            _file: Held::new(file),
        })
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "nothing says when another process drops its lock"
)]
fn pause() {
    std::thread::sleep(WRITE_PAUSE);
}

/// The lock on a name that a node claimed in its plugin's store, held until it is dropped.
#[derive(Debug)]
pub(crate) struct ClaimLock {
    _file: Held,
}

impl ClaimLock {
    /// Locks `name` for `plugin` in the folder that `stores` marks as in use, so that no save
    /// deletes the file.
    pub(crate) fn try_new(stores: &StoresLock, plugin: &str, name: &str) -> Result<Self, NoLock> {
        let mut file_name = format!("{CLAIM_PREFIX}{plugin} ");
        for byte in name.bytes() {
            // Writing to a string can't fail.
            let _written = write!(file_name, "{byte:02x}");
        }
        let file = open(&stores.folder.join(file_name))?;
        file.try_lock()?;
        Ok(Self {
            _file: Held::new(file),
        })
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
fn open(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    let file = options.open(path).or_else(|error| {
        // Where both fail, the first says why there is no lock.
        File::open(path).map_err(|_second| error)
    })?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::other("there is something else in its place"))
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io};

    use super::{
        Access, ClaimLock, FolderId, IN_USE_FILE, LOCK_FILE, NoLock, Patience, StoresLock,
        TOO_MANY_OPEN_FILES, WRITE_PAUSE, WriteLock, lock_folder, pause, where_possible,
    };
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
        assert!(lock_folder(&missing, Access::Stores).is_err());
        drop(other);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[expect(
        clippy::used_underscore_binding,
        reason = "the locks keep their files only to hold them"
    )]
    fn a_dropped_lock_ends_while_a_process_that_starts_has_a_copy_of_its_file() {
        let folder = empty_folder("locks-copy");
        fs::create_dir_all(&folder).unwrap();
        let save = lock_folder(&folder, Access::Save).unwrap();
        let _copy_of_save = save.copy();
        drop(save);
        let other = fs::File::open(folder.join(LOCK_FILE)).unwrap();
        assert!(other.try_lock().is_ok(), "the workspace's folder");

        let in_use = StoresLock::shared(&folder).unwrap();
        let _copy_of_in_use = in_use._file.copy();
        drop(in_use);
        let alone = StoresLock::try_exclusive(&folder).unwrap();
        let _copy_of_alone = alone._file.copy();
        drop(alone);
        let stores = StoresLock::try_exclusive(&folder).unwrap();

        let write = || WriteLock::wait(&folder, "test.a", &mut Patience { pauses: 0 });
        let writing = write().unwrap();
        let _copy_of_writing = writing._file.copy();
        drop(writing);
        assert!(write().is_ok(), "a plugin's store");

        let claim = || ClaimLock::try_new(&stores, "test.a", "main");
        let claimed = claim().unwrap();
        let _copy_of_claimed = claimed._file.copy();
        drop(claimed);
        assert!(claim().is_ok(), "a name");
        drop((other, stores));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the pause has to take real time, or a write gives up at once"
    )]
    fn a_pause_lasts_as_long_as_it_says() {
        let start = std::time::Instant::now();
        pause();
        assert!(start.elapsed() >= WRITE_PAUSE);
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
        assert!(lock_folder(&folder, Access::Stores).is_ok());
        let live = StoresLock::shared(&folder).unwrap();
        assert!(StoresLock::try_exclusive(&folder).is_err(), "in use");
        drop(live);
        assert!(StoresLock::try_exclusive(&folder).is_ok());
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
    fn the_writes_of_a_step_wait_for_others_25_times_in_all() {
        let folder = empty_folder("locks-write");
        fs::create_dir_all(&folder).unwrap();
        let mut writing = WriteLock::wait(&folder, "test.a", &mut Patience::default()).ok();
        assert!(writing.is_some());
        let mut patience = Patience::default();
        let mut pauses = 0;
        let mut wait = |pause: &mut dyn FnMut()| {
            WriteLock::wait_with(&folder, "test.a", &mut patience, || {
                pauses += 1;
                pause();
            })
        };
        let next = wait(&mut || writing = None);
        assert!(next.is_ok(), "the other is done after one pause");
        assert!(matches!(wait(&mut || {}), Err(NoLock::Taken)), "it holds");
        assert!(matches!(wait(&mut || {}), Err(NoLock::Taken)), "at once");
        assert_eq!(pauses, 25);
        let other = WriteLock::wait_with(&folder, "test.b", &mut patience, || {});
        assert!(other.is_ok(), "another plugin's store");
        drop(next);
        let free = WriteLock::wait_with(&folder, "test.a", &mut patience, || {});
        assert!(free.is_ok(), "one that is free takes no wait");
        drop((other, free));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_name_is_locked_for_its_plugin_alone() {
        let folder = empty_folder("locks-claim");
        fs::create_dir_all(&folder).unwrap();
        let stores = StoresLock::shared(&folder).unwrap();
        let claim = |plugin, name| ClaimLock::try_new(&stores, plugin, name);
        let held = claim("test.a", "Main/é").unwrap();
        assert!(matches!(claim("test.a", "Main/é"), Err(NoLock::Taken)));
        let others = [claim("test.b", "Main/é"), claim("test.a", "main/é")];
        assert!(others.iter().all(Result::is_ok));
        let file = folder.join("claim test.a 4d61696e2fc3a9");
        assert!(file.is_file(), "the name in hex");
        drop(held);
        assert!(claim("test.a", "Main/é").is_ok(), "free again");
        drop((others, stores));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_an_error_that_stays_means_that_nothing_can_be_locked() {
        for &code in TOO_MANY_OPEN_FILES {
            let error = io::Error::from_raw_os_error(code);
            assert!(matches!(error.into(), NoLock::Passing(_)), "{code}");
        }
        let interrupted = NoLock::from(io::Error::from(io::ErrorKind::Interrupted));
        let error = where_possible::<()>(Err(interrupted)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        for kind in [io::ErrorKind::Unsupported, io::ErrorKind::PermissionDenied] {
            let no_lock = NoLock::from(io::Error::from(kind));
            assert!(where_possible::<()>(Err(no_lock)).unwrap().is_none());
        }
        let taken = where_possible::<()>(Err(NoLock::Taken)).unwrap_err();
        assert_eq!(taken.to_string(), "another process is writing it");
        assert!(where_possible(Ok(())).unwrap().is_some());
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
