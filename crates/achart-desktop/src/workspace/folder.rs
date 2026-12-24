//! A workspace's folder on disk: which stores belong to its `workspace.json`, the folder a save
//! copies stores to, and which ones it deletes afterwards (ADR 0096).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use achart_workspace::{ReadWorkspace, StoresFolder, Workspace};

use super::{WORKSPACE_FILE, WorkspaceError, read_error};
use crate::disk::{Disk, parent_of};
use crate::locks::{Access, CLAIM_PREFIX, IN_USE_FILE, StoresLock, WRITE_PREFIX, lock_folder};
use crate::storage::{
    FileStorage, STORE_FILE, Stores, is_store_file, names_a_plugin, names_a_store_file,
};

/// What an open read, and the stores it goes with.
pub(super) struct Found {
    pub(super) text: String,
    pub(super) version: u64,
    pub(super) read: ReadWorkspace,
    pub(super) stores: Stores,
}

impl Found {
    /// The stores folder the file names, if it is gone. A missing `plugins` is normal, since it
    /// appears when a plugin first stores something. A save always makes a numbered folder.
    pub(super) fn missing_stores(&self) -> Option<PathBuf> {
        let numbered = self.read.workspace.stores != StoresFolder::Plugins;
        let folder = &self.stores.folder;
        (numbered && !folder.is_dir()).then(|| folder.clone())
    }
}

/// Reads the workspace in `folder` and marks its stores as in use.
pub(super) fn find(folder: &Path) -> Result<Found, WorkspaceError> {
    find_after(folder, || {})
}

/// [`find`], calling `before_lock` between the first read and the lock, where a test saves.
fn find_after(folder: &Path, before_lock: impl FnOnce()) -> Result<Found, WorkspaceError> {
    let path = folder.join(WORKSPACE_FILE);
    let read_text = || fs::read_to_string(&path).map_err(at(&path));
    let parse = |text: &str| Workspace::from_json_with_version(text).map_err(read_error);
    // Read first without the lock, so a folder whose file doesn't read isn't touched.
    let mut text = read_text()?;
    let (mut version, mut read) = parse(&text)?;
    before_lock();
    // A save may be replacing the file and deleting the stores it named.
    let _no_save = lock_folder(folder, Access::Stores).ok();
    let now = read_text()?;
    if now != text {
        (version, read) = parse(&now)?;
        text = now;
    }
    let folder = folder.join(read.workspace.stores.to_string());
    let lock = StoresLock::shared(&folder).ok();
    let mut stores = Stores::new(folder, lock);
    // Look now, so a store that another process deletes later is missed. If it can't be listed,
    // the first read of a store tries again.
    let _listed = stores.kept();
    Ok(Found {
        text,
        version,
        read,
        stores,
    })
}

/// Which of `workspace`'s stores folders `stores` is, if it is one of them.
pub(super) fn own_stores(workspace: &Path, stores: &Path) -> Option<StoresFolder> {
    let name = StoresFolder::from_name(stores.file_name()?.to_str()?)?;
    let parent = fs::canonicalize(parent_of(stores)).ok()?;
    (parent == fs::canonicalize(workspace).ok()?).then_some(name)
}

/// A stores folder a save made and `workspace.json` doesn't name yet. The caller holds the
/// workspace's folder for a save.
pub(super) struct NewStores {
    pub(super) name: StoresFolder,
    pub(super) stores: Stores,
}

impl NewStores {
    /// Makes a new stores folder in `workspace` and copies the stores of `storage` to it. On an
    /// error, removes what it made.
    pub(super) fn copy(
        disk: &Disk,
        workspace: &Path,
        storage: &mut FileStorage,
    ) -> Result<Self, WorkspaceError> {
        let plugins = storage.plugins().map_err(at(storage.folder()))?;
        // Never `plugins`, even if it is missing. A `workspace.json` from before version 9 means
        // that folder and would open with the new stores after a crash, and a process with a
        // new workspace here keeps its stores there without having made the folder yet.
        let number = unused_number(workspace).map_err(at(workspace))?;
        let name = StoresFolder::Numbered(number);
        let folder = workspace.join(name.to_string());
        disk.create_dir(&folder).map_err(at(&folder))?;
        let lock = StoresLock::shared(&folder).ok();
        let mut new = Self {
            name,
            stores: Stores::new(folder, lock),
        };
        let to = &new.stores.folder;
        let copied = plugins
            .iter()
            .try_for_each(|plugin| copy_store(disk, storage, plugin, to))
            .and_then(|()| disk.sync_dir(to).map_err(at(to)));
        match copied {
            Ok(()) => {
                new.stores.copy_claims(storage);
                Ok(new)
            }
            Err(error) => {
                new.discard(disk);
                Err(error)
            }
        }
    }

    fn discard(self, disk: &Disk) {
        let folder = self.stores.folder.clone();
        // Its own locks would count as a process that uses the stores.
        drop(self);
        // The next save removes what this one can't.
        let _ignored = remove_stores(disk, &folder);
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

/// Copies the store of `plugin` in `storage` to the stores folder `to`, which has none of it.
fn copy_store(
    disk: &Disk,
    storage: &mut FileStorage,
    plugin: &str,
    to: &Path,
) -> Result<(), WorkspaceError> {
    let source = storage.folder().join(plugin).join(STORE_FILE);
    let Some(bytes) = storage.bytes_of(plugin).map_err(at(&source))? else {
        return Ok(());
    };
    let folder = to.join(plugin);
    disk.create_dir(&folder).map_err(at(&folder))?;
    let copy = folder.join(STORE_FILE);
    disk.write(&copy, &bytes).map_err(at(&copy))?;
    disk.sync_dir(&folder).map_err(at(&folder))
}

/// A number above that of every numbered stores folder in `workspace`, and of every one that
/// `workspace.json` or a migration backup of it names, so none of them comes to name the new
/// folder.
fn unused_number(workspace: &Path) -> io::Result<u32> {
    let mut last = 0;
    for entry in fs::read_dir(workspace)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        // `workspace.json`, its partial file and its backups, such as `workspace.a-v1.json`.
        let found = if name.starts_with("workspace.") {
            named_in(&entry.path())
        } else {
            StoresFolder::from_name(name)
        };
        if let Some(StoresFolder::Numbered(number)) = found {
            last = last.max(number);
        }
    }
    last.checked_add(1)
        .ok_or_else(|| io::Error::other("no number is left for a stores folder"))
}

/// The stores folder the workspace file at `path` names, or `None` if it doesn't read.
fn named_in(path: &Path) -> Option<StoresFolder> {
    let text = fs::read_to_string(path).ok()?;
    let read = Workspace::from_json(&text).ok()?;
    Some(read.workspace.stores)
}

/// Removes the stores folders in `workspace` that no process uses, except those `keep` is true
/// for: the one the
/// replaced `workspace.json` named, and those of saves that crashed. One it can't remove stays
/// for the next save. The caller holds the workspace's folder for a save.
pub(super) fn sweep(disk: &Disk, workspace: &Path, keep: impl Fn(StoresFolder, &Path) -> bool) {
    let Ok(entries) = entries_by_name(workspace) else {
        return;
    };
    for entry in entries {
        let name = entry.file_name().to_str().and_then(StoresFolder::from_name);
        // `file_type` doesn't follow links.
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_folder && name.is_some_and(|name| !keep(name, &entry.path())) {
            let _ignored = remove_stores(disk, &entry.path());
        }
    }
}

/// Removes the stores in `folder` unless a process uses them, then the folder if nothing else is
/// in it.
fn remove_stores(disk: &Disk, folder: &Path) -> io::Result<()> {
    let Ok(lock) = StoresLock::try_exclusive(folder) else {
        return Ok(());
    };
    // Nobody writes a store or holds a name here: that takes the folder's lock. So each partial
    // file and each lock file is one that was left.
    let content = Content::of(folder)?;
    for (plugin, files) in content.plugins {
        for file in files {
            disk.remove_file(&file)?;
        }
        // Fails if someone else's file is in it, which then keeps the folder too.
        let _ignored = disk.remove_dir(&plugin);
    }
    for file in content.locks {
        disk.remove_file(&file)?;
    }
    disk.remove_file(&folder.join(IN_USE_FILE))?;
    drop(lock);
    let _ignored = disk.remove_dir(folder);
    Ok(())
}

/// Whether the stores folder `folder`, such as a workspace's `plugins`, holds nothing but the
/// stores of plugins and what goes with them: the files a write that was cut short left, and the
/// files that processes lock. By this rule a save deletes the stores that nobody uses (ADR 0096).
/// An app can ask before it takes a folder for its own, as other programs have a `plugins` folder
/// too.
///
/// It is true for an empty folder, and false for a link.
///
/// # Errors
///
/// If `folder` is missing or can't be read.
pub fn holds_only_stores(folder: &Path) -> io::Result<bool> {
    // Doesn't follow links.
    let is_folder = folder.symlink_metadata()?.is_dir();
    Ok(is_folder && !Content::of(folder)?.has_others)
}

/// What is in a stores folder, in order of name. No link counts as one of its files or folders.
#[derive(Default)]
struct Content {
    /// The folder of each plugin, with its store and partial files.
    plugins: Vec<(PathBuf, Vec<PathBuf>)>,
    /// What processes lock to write a store or to hold a name.
    locks: Vec<PathBuf>,
    /// Whether anything else is in the folder or in one of a plugin.
    has_others: bool,
}

impl Content {
    fn of(folder: &Path) -> io::Result<Self> {
        let mut content = Self::default();
        for entry in entries_by_name(folder)? {
            let (path, kind) = (entry.path(), entry.file_type()?);
            let name = entry.file_name();
            let is_plugin = name.to_str().is_some_and(names_a_plugin);
            if is_plugin && kind.is_dir() {
                let all = entries_by_name(&path)?.into_iter();
                let (stores, others): (Vec<_>, Vec<_>) =
                    all.map(|entry| entry.path()).partition(|path| {
                        let name = path.file_name().and_then(|name| name.to_str());
                        name.is_some_and(names_a_store_file) && is_store_file(path)
                    });
                content.has_others |= !others.is_empty();
                content.plugins.push((path, stores));
            } else if is_lock_file(&path) {
                content.locks.push(path);
            } else if name != IN_USE_FILE || !kind.is_file() {
                content.has_others = true;
            }
        }
        Ok(content)
    }
}

/// Whether the file at `path` in a stores folder is one that a process locks to write a store or
/// to hold a name. It is empty, and a link isn't one.
fn is_lock_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| name.starts_with(WRITE_PREFIX) || name.starts_with(CLAIM_PREFIX))
        && path
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() == 0)
}

/// What is in `folder`, in order of name. A file system lists it in an order of its own, and a
/// save takes the same steps on each, so that a crash at one of them can be repeated.
fn entries_by_name(folder: &Path) -> io::Result<Vec<fs::DirEntry>> {
    let mut entries = fs::read_dir(folder)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}

/// Makes the [`WorkspaceError`] of an operation on `path`.
pub(super) fn at(path: &Path) -> impl FnOnce(io::Error) -> WorkspaceError {
    let path = path.to_path_buf();
    move |error| WorkspaceError::Io { path, error }
}

#[cfg(test)]
mod tests;
