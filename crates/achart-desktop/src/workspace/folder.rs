//! A workspace's folder on disk: which stores belong to its `workspace.json`, who is using them,
//! and which folders a crashed save left behind (ADR 0096).

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use achart_workspace::{ReadWorkspace, StoresFolder, Workspace};

use super::{WORKSPACE_FILE, WorkspaceError, read_error};
use crate::disk::{Disk, parent_of};
use crate::storage::{IN_USE_FILE, PARTIAL_FILE, STORE_FILE, StoresLock, names_a_plugin, wrote};

/// Locked while a save changes the workspace's folder, and while an open finds its stores. It
/// stays when nobody holds it, since deleting a lock file lets two processes lock two files.
pub(crate) const LOCK_FILE: &str = ".workspace.lock";

/// What an open read, with the lock that keeps the stores it names from being deleted.
pub(super) struct Found {
    pub(super) text: String,
    pub(super) version: u64,
    pub(super) read: ReadWorkspace,
    pub(super) stores: PathBuf,
    pub(super) lock: Option<StoresLock>,
}

impl Found {
    /// The stores folder if the file names one that isn't there. `plugins` doesn't count: it is
    /// missing until a plugin stores something, where a save has made any other.
    pub(super) fn missing_stores(&self) -> Option<PathBuf> {
        let made = self.read.workspace.stores != StoresFolder::Plugins;
        (made && !self.stores.is_dir()).then(|| self.stores.clone())
    }
}

/// Reads the workspace in `folder` and marks its stores as in use.
pub(super) fn find(folder: &Path) -> Result<Found, WorkspaceError> {
    find_after(folder, || {})
}

/// [`find`], calling `before_lock` between the first read and the lock, where a test saves.
fn find_after(folder: &Path, before_lock: impl FnOnce()) -> Result<Found, WorkspaceError> {
    let path = folder.join(WORKSPACE_FILE);
    let read_text = || {
        fs::read_to_string(&path).map_err(|error| WorkspaceError::Io {
            path: path.clone(),
            error,
        })
    };
    let parse = |text: &str| Workspace::from_json_with_version(text).map_err(read_error);
    // Read first without the lock, so a folder that doesn't open isn't touched.
    let mut text = read_text()?;
    let (mut version, mut read) = parse(&text)?;
    before_lock();
    // A save may be replacing the file and deleting the stores it named.
    let _no_save = lock_folder(folder, Access::Open);
    let now = read_text()?;
    if now != text {
        (version, read) = parse(&now)?;
        text = now;
    }
    let stores = folder.join(read.workspace.stores.to_string());
    let lock = StoresLock::shared(&stores);
    Ok(Found {
        text,
        version,
        read,
        stores,
        lock,
    })
}

/// Why a process locks a workspace's folder.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    /// To find the stores. Several processes may at once.
    Open,
    /// To change the folder. Waits for everyone else.
    Save,
}

/// Locks the workspace's folder until the file is dropped. Waits for a save in another process,
/// which holds the lock only while it writes. `None` if the lock file can't be made or locked,
/// as on a read-only disk or some network shares.
pub(super) fn lock_folder(folder: &Path, access: Access) -> Option<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(LOCK_FILE))
        .ok()?;
    match access {
        Access::Open => lock.lock_shared(),
        Access::Save => lock.lock(),
    }
    .ok()?;
    Some(lock)
}

/// Which of `workspace`'s stores folders `stores` is, if it is one of them.
pub(super) fn own_stores(workspace: &Path, stores: &Path) -> Option<StoresFolder> {
    let name = StoresFolder::from_name(stores.file_name()?.to_str()?)?;
    let parent = fs::canonicalize(parent_of(stores)).ok()?;
    (parent == fs::canonicalize(workspace).ok()?).then_some(name)
}

/// The stores folder the `workspace.json` in `workspace` names, or `None` without a file.
fn named(workspace: &Path) -> io::Result<Option<StoresFolder>> {
    let text = match fs::read_to_string(workspace.join(WORKSPACE_FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let read = Workspace::from_json(&text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    Ok(Some(read.workspace.stores))
}

/// A stores folder a save made and `workspace.json` doesn't name yet.
pub(super) struct NewStores {
    pub(super) name: StoresFolder,
    pub(super) path: PathBuf,
    pub(super) lock: Option<StoresLock>,
}

impl NewStores {
    /// Makes an empty stores folder in `workspace` and copies the store of each of `plugins`
    /// from `source` to it. On an error, removes what it made.
    pub(super) fn copy(
        disk: &Disk,
        workspace: &Path,
        source: &Path,
        plugins: &[String],
    ) -> Result<Self, WorkspaceError> {
        let new = Self::create(disk, workspace)?;
        let copied = plugins
            .iter()
            .try_for_each(|plugin| new.copy_store(disk, source, plugin))
            .and_then(|()| disk.sync_dir(&new.path).map_err(at(&new.path)));
        match copied {
            Ok(()) => Ok(new),
            Err(error) => {
                new.discard(disk);
                Err(error)
            }
        }
    }

    fn create(disk: &Disk, workspace: &Path) -> Result<Self, WorkspaceError> {
        let current = named(workspace);
        // The first save into a folder uses `plugins` if it can. With a `workspace.json` there
        // it can't, even if `plugins` is missing: a file from before version 9, or one that
        // doesn't read, may mean that folder, and would find the new stores after a crash.
        if matches!(current, Ok(None)) {
            let name = StoresFolder::Plugins;
            let path = workspace.join(name.to_string());
            match disk.create_dir(&path) {
                Ok(()) => return Ok(Self::locked(name, path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(at(&path)(error)),
            }
        }
        let number = unused_number(workspace, current.ok().flatten()).map_err(at(workspace))?;
        let name = StoresFolder::Numbered(number);
        let path = workspace.join(name.to_string());
        disk.create_dir(&path).map_err(at(&path))?;
        Ok(Self::locked(name, path))
    }

    fn locked(name: StoresFolder, path: PathBuf) -> Self {
        let lock = StoresLock::shared(&path);
        Self { name, path, lock }
    }

    fn copy_store(&self, disk: &Disk, source: &Path, plugin: &str) -> Result<(), WorkspaceError> {
        let from = source.join(plugin).join(STORE_FILE);
        let bytes = fs::read(&from).map_err(at(&from))?;
        let folder = self.path.join(plugin);
        disk.create_dir(&folder).map_err(at(&folder))?;
        let to = folder.join(STORE_FILE);
        disk.write(&to, &bytes).map_err(at(&to))?;
        disk.sync_dir(&folder).map_err(at(&folder))
    }

    fn discard(self, disk: &Disk) {
        // The next save removes what this one can't.
        let _ignored = remove_stores(disk, &self.path);
    }

    /// Removes the folder after a save failed, unless the `workspace.json` in `workspace` is the
    /// one of `bytes` all the same: a network share can report a failure for a rename it made.
    pub(super) fn discard_unless_saved(self, disk: &Disk, workspace: &Path, bytes: &[u8]) {
        let unsaved = match fs::read(workspace.join(WORKSPACE_FILE)) {
            Ok(now) => now != bytes,
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
        if unsaved {
            self.discard(disk);
        }
    }
}

/// A number above that of every numbered stores folder in `workspace` and of `current`, so that
/// neither the file there nor a backup of it names the new folder.
fn unused_number(workspace: &Path, current: Option<StoresFolder>) -> io::Result<u32> {
    let numbers: BTreeSet<u32> = stores_folders(workspace)?
        .into_iter()
        .map(|(name, _)| name)
        .chain(current)
        .filter_map(|name| match name {
            StoresFolder::Plugins => None,
            StoresFolder::Numbered(number) => Some(number),
        })
        .collect();
    numbers
        .last()
        .map_or(Some(1), |last| last.checked_add(1))
        .ok_or_else(|| io::Error::other("no number is left for a stores folder"))
}

/// Everything in `workspace` with the name of a stores folder, whatever it is.
fn stores_folders(workspace: &Path) -> io::Result<Vec<(StoresFolder, fs::DirEntry)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(workspace)? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str().and_then(StoresFolder::from_name) {
            found.push((name, entry));
        }
    }
    Ok(found)
}

/// Removes the stores folders in `workspace` other than `keep` that no process uses: the ones
/// the replaced `workspace.json` named, and those of saves that crashed. One it can't remove
/// stays for the next save. The caller holds the folder's lock for a save.
pub(super) fn sweep(disk: &Disk, workspace: &Path, keep: StoresFolder) {
    for (name, entry) in stores_folders(workspace).unwrap_or_default() {
        // `file_type` doesn't follow links.
        if name != keep && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ignored = remove_stores(disk, &entry.path());
        }
    }
}

/// Removes the stores in `folder` unless another process uses them, then the folder if nothing
/// else is in it.
fn remove_stores(disk: &Disk, folder: &Path) -> io::Result<()> {
    let Some(lock) = StoresLock::unused(folder) else {
        return Ok(());
    };
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let is_plugin = entry.file_name().to_str().is_some_and(names_a_plugin);
        if !is_plugin || !entry.file_type()?.is_dir() {
            continue;
        }
        for file in [STORE_FILE, PARTIAL_FILE] {
            let path = entry.path().join(file);
            if wrote(&path) {
                disk.remove_file(&path)?;
            }
        }
        // Fails if someone else's file is in it, which then keeps the folder too.
        let _ignored = disk.remove_dir(&entry.path());
    }
    disk.remove_file(&folder.join(IN_USE_FILE))?;
    drop(lock);
    let _ignored = disk.remove_dir(folder);
    Ok(())
}

/// Makes the [`WorkspaceError`] of an operation on `path`.
pub(super) fn at(path: &Path) -> impl FnOnce(io::Error) -> WorkspaceError {
    let path = path.to_path_buf();
    move |error| WorkspaceError::Io { path, error }
}

#[cfg(test)]
mod tests;
