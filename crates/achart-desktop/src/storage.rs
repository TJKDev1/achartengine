//! Each plugin's private store, kept in a file (ADR 0010, ADR 0021).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use achart_abi::{ErrorKind, HostError};
use achart_host::manifest::valid_id;
use achart_host::{StorageBackend, StorageCall};
use achart_workspace::StoresFolder;

use crate::disk::Disk;

/// The name of a plugin's store file in its folder.
pub(crate) const STORE_FILE: &str = "store";
/// What a store file is written to first, then renamed over [`STORE_FILE`], so a crash leaves
/// either the old store or the new one.
pub(crate) const PARTIAL_FILE: &str = "store.partial";
/// Locked in a workspace's stores folder while a process uses the stores (ADR 0096). A plugin
/// id has no space, so no plugin's folder has this name.
pub(crate) const IN_USE_FILE: &str = "in use";
/// How often a process locks [`IN_USE_FILE`] again because a save deleted it meanwhile. Each
/// save deletes it at most once.
const LOCK_TRIES: usize = 4;
/// The first bytes of a store file, then its format version.
const MAGIC: &[u8; 4] = b"ACHS";
const FORMAT_VERSION: u8 = 1;
/// The names Windows keeps for devices. A folder can't take one of them, even with an
/// extension after it.
const WINDOWS_DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];
/// The numbered device names Windows keeps, which take a digit after them.
const WINDOWS_NUMBERED_DEVICES: [&str; 2] = ["com", "lpt"];

/// A [`StorageBackend`] that keeps each plugin's store in `<folder>/<plugin id>/store`, under a
/// folder the app picks, such as a workspace's `plugins/` folder (ADR 0010).
///
/// It reads a store the first time one of the plugin's calls needs it, and keeps it in memory
/// from then on. Each set or delete writes the whole store again before the call finishes, to a
/// file beside it that is flushed to disk and then renamed over it, so a crash or a power cut
/// leaves the old store or the new one, never half of one. That makes
/// a write cost the size of the store, which the quota bounds. Every call finishes before
/// [`start`](StorageBackend::start) returns.
///
/// A store holds at most `quota` bytes of keys and values; a set that would pass it fails with
/// [`ErrorKind::TooLarge`]. A store file that doesn't read back fails every call on that store
/// with [`ErrorKind::Failed`] and is left as it is, so the user can look at it.
///
/// The file holds `ACHS`, a format version of 1, then each key and value in key order, each as
/// a little-endian `u32` length and its bytes.
#[derive(Debug)]
pub struct FileStorage {
    folder: PathBuf,
    quota: usize,
    /// The stores read so far, by plugin id.
    stores: BTreeMap<String, Store>,
    /// Why an earlier [`StorageBackend::clear`] couldn't remove a plugin's store file, kept so
    /// a later read or write fails instead of returning data from before the clear.
    failed_clear: BTreeMap<String, HostError>,
    /// Keeps a save in another process from deleting `folder`, once this one uses it.
    lock: Option<StoresLock>,
    unsynced: Unsynced,
}

/// Which plugins' folders may hold a new name that isn't on disk yet. Writing a store waits for
/// its bytes only, since a power cut then leaves the old store or the new one, and a save waits
/// for the names (ADR 0096).
#[derive(Debug, Default)]
enum Unsynced {
    /// Any of them: an earlier run may have changed them.
    #[default]
    Unknown,
    /// These.
    Only(BTreeSet<String>),
}

/// The lock on a stores folder, held until it is dropped.
#[derive(Debug)]
pub(crate) struct StoresLock {
    _file: File,
}

impl StoresLock {
    /// Marks `folder` as in use. Several processes may. `None` if there is no folder or it can't
    /// be locked, as on a read-only disk or some network shares.
    pub(crate) fn shared(folder: &Path) -> Option<Self> {
        let path = folder.join(IN_USE_FILE);
        for _ in 0..LOCK_TRIES {
            let file = Self::open(folder)?;
            file.lock_shared().ok()?;
            // A save that held the lock until now may have deleted the file.
            if path.exists() {
                return Some(Self { _file: file });
            }
        }
        None
    }

    /// Locks `folder` for deleting it, or gives `None` if a process uses it or it can't be
    /// locked.
    pub(crate) fn unused(folder: &Path) -> Option<Self> {
        let file = Self::open(folder)?;
        file.try_lock().ok()?;
        Some(Self { _file: file })
    }

    fn open(folder: &Path) -> Option<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(folder.join(IN_USE_FILE))
            .ok()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Store {
    values: BTreeMap<String, Vec<u8>>,
    /// The bytes of the keys and values in `values`.
    bytes: usize,
}

impl FileStorage {
    /// Stores under `folder`, each holding at most `quota` bytes of keys and values. Nothing
    /// is read or created until a plugin's call needs it.
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>, quota: usize) -> Self {
        Self {
            folder: folder.into(),
            quota,
            stores: BTreeMap::new(),
            failed_clear: BTreeMap::new(),
            lock: None,
            unsynced: Unsynced::Unknown,
        }
    }

    /// The folder holding each plugin's store.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Keeps the stores under `folder`, which `lock` marks as in use, from now on, as when the
    /// host opens a workspace. The stores read so far are forgotten, so each is read from its
    /// file there on first use. Returns the folder and the lock it had.
    pub(crate) fn switch_to(
        &mut self,
        folder: PathBuf,
        lock: Option<StoresLock>,
    ) -> (PathBuf, Option<StoresLock>) {
        self.stores.clear();
        self.failed_clear.clear();
        self.unsynced = Unsynced::Unknown;
        (
            std::mem::replace(&mut self.folder, folder),
            std::mem::replace(&mut self.lock, lock),
        )
    }

    /// Waits until every store is on disk under its name, for a save whose `workspace.json` goes
    /// with them. Costs nothing if no store changed since the last call.
    pub(crate) fn sync(&mut self, disk: &Disk) -> io::Result<()> {
        if !self.folder.is_dir() {
            return Ok(());
        }
        // The file is about to name stores that no plugin may have read yet.
        self.hold();
        let changed: Vec<PathBuf> = match &self.unsynced {
            Unsynced::Only(plugins) if plugins.is_empty() => return Ok(()),
            Unsynced::Only(plugins) => plugins.iter().map(|id| self.folder.join(id)).collect(),
            Unsynced::Unknown => plugin_folders(&self.folder)?,
        };
        for folder in changed.iter().filter(|folder| folder.is_dir()) {
            disk.sync_dir(folder)?;
        }
        disk.sync_dir(&self.folder)?;
        self.unsynced = Unsynced::Only(BTreeSet::new());
        Ok(())
    }

    /// Marks the folder as in use if it is a workspace's stores folder, the only kind that a
    /// save deletes.
    fn hold(&mut self) {
        let is_stores = |folder: &Path| {
            let name = folder.file_name().and_then(|name| name.to_str());
            name.and_then(StoresFolder::from_name).is_some()
        };
        if self.lock.is_none() && is_stores(&self.folder) {
            self.lock = StoresLock::shared(&self.folder);
        }
    }

    /// Writes `changed` as `plugin`'s store and keeps it in memory.
    fn replace(&mut self, plugin: &str, changed: Store) -> Result<(), HostError> {
        let folder = self.plugin_folder(plugin)?;
        // The folder is in use before it holds the store, so no save deletes the store.
        fs::create_dir_all(&self.folder)
            .map_err(|error| io_failed("create", &self.folder, &error))?;
        self.hold();
        if let Unsynced::Only(plugins) = &mut self.unsynced {
            plugins.insert(plugin.to_owned());
        }
        save(&folder, &changed)?;
        self.stores.insert(plugin.to_owned(), changed);
        Ok(())
    }

    fn get(&mut self, plugin: &str, key: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.store(plugin)?.values.get(key).cloned())
    }

    fn keys(&mut self, plugin: &str) -> Result<Vec<String>, HostError> {
        Ok(self.store(plugin)?.values.keys().cloned().collect())
    }

    pub(crate) fn set(
        &mut self,
        plugin: &str,
        key: String,
        value: Vec<u8>,
    ) -> Result<(), HostError> {
        let quota = self.quota;
        let store = self.store(plugin)?;
        let old = store
            .values
            .get(&key)
            .map_or(0, |old| key.len() + old.len());
        let new = key.len() + value.len();
        // `old` is part of `bytes`, so this can't underflow.
        let bytes = store.bytes - old + new;
        if bytes > quota {
            return Err(HostError {
                kind: ErrorKind::TooLarge,
                message: format!(
                    "storing {new} bytes would make the store {bytes} bytes, past its quota of {quota}"
                ),
            });
        }
        let mut changed = store.clone();
        changed.values.insert(key, value);
        changed.bytes = bytes;
        self.replace(plugin, changed)
    }

    fn delete(&mut self, plugin: &str, key: &str) -> Result<(), HostError> {
        let store = self.store(plugin)?;
        let Some(old) = store.values.get(key) else {
            return Ok(());
        };
        let mut changed = store.clone();
        changed.bytes -= key.len() + old.len();
        changed.values.remove(key);
        self.replace(plugin, changed)
    }

    /// `plugin`'s store, read from its file the first time.
    fn store(&mut self, plugin: &str) -> Result<&mut Store, HostError> {
        if let Some(error) = self.failed_clear.get(plugin) {
            return Err(error.clone());
        }
        if !self.stores.contains_key(plugin) {
            self.hold();
            let store = load(&self.plugin_folder(plugin)?)?;
            self.stores.insert(plugin.to_owned(), store);
        }
        self.stores.get_mut(plugin).ok_or_else(|| HostError {
            kind: ErrorKind::Failed,
            message: "the store went missing".into(),
        })
    }

    /// Removes `plugin`'s cached store and its files on disk.
    fn remove_store(&mut self, plugin: &str) -> Result<(), HostError> {
        self.stores.remove(plugin);
        let folder = self.plugin_folder(plugin)?;
        if let Unsynced::Only(plugins) = &mut self.unsynced {
            plugins.insert(plugin.to_owned());
        }
        for file in [STORE_FILE, PARTIAL_FILE] {
            let path = folder.join(file);
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_failed("remove", &path, &error)),
            }
        }
        Ok(())
    }

    /// The folder of `plugin`'s store. The id becomes a folder name, so it must follow the
    /// manifest's rule for ids (ADR 0012), which keeps out `/` and `\`, and also be a name
    /// that every platform keeps apart from the others; see [`names_a_plugin`].
    fn plugin_folder(&self, plugin: &str) -> Result<PathBuf, HostError> {
        if !names_a_plugin(plugin) {
            return Err(HostError {
                kind: ErrorKind::Failed,
                message: format!("`{plugin}` can't name a folder"),
            });
        }
        Ok(self.folder.join(plugin))
    }
}

impl StorageBackend for FileStorage {
    fn start(&mut self, plugin: &str, call: StorageCall) {
        match call {
            StorageCall::Get { key, done } => done.finish(self.get(plugin, &key)),
            StorageCall::Set { key, value, done } => done.finish(self.set(plugin, key, value)),
            StorageCall::Delete { key, done } => done.finish(self.delete(plugin, &key)),
            StorageCall::Keys { done } => done.finish(self.keys(plugin)),
        }
    }

    fn clear(&mut self, plugin: &str) -> Result<(), HostError> {
        match self.remove_store(plugin) {
            Ok(()) => {
                self.failed_clear.remove(plugin);
                Ok(())
            }
            Err(error) => {
                self.failed_clear.insert(plugin.to_owned(), error.clone());
                Err(error)
            }
        }
    }
}

/// Whether `name` is a plugin id that names a folder of its own, such as the folder of the
/// plugin's store or of its install.
pub(crate) fn names_a_plugin(name: &str) -> bool {
    valid_id(name) && names_a_folder(name)
}

/// Whether `id`, which follows the manifest's rule, names a folder of its own on every platform.
/// `.` and `..` name folders that are already there. Windows drops dots at the end of a name, so
/// `a.` would share `a`'s folder, and it keeps device names such as `con` and `com1`, with or
/// without an extension, for devices. The same ids are refused on every platform, so a
/// workspace's stores move between them.
pub(crate) fn names_a_folder(id: &str) -> bool {
    if id.ends_with('.') {
        return false;
    }
    let stem = id.split('.').next().unwrap_or(id);
    let numbered = WINDOWS_NUMBERED_DEVICES.iter().any(|device| {
        stem.strip_prefix(device).is_some_and(|digit| {
            digit.len() == 1 && digit.bytes().all(|byte| byte.is_ascii_digit())
        })
    });
    !numbered && !WINDOWS_DEVICES.contains(&stem)
}

/// The folders under `folder` named after a plugin id.
fn plugin_folders(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(names_a_plugin) && entry.file_type()?.is_dir() {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// Whether the file at `path`, which has the name of a store or of a partial one, is one this
/// module wrote: it starts as a store does, even if a crash cut it short. A link isn't.
pub(crate) fn wrote(path: &Path) -> bool {
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let mut start = Vec::new();
    let read = File::open(path)
        .and_then(|file| io::Read::read_to_end(&mut io::Read::take(file, 4), &mut start));
    read.is_ok() && MAGIC.starts_with(&start)
}

/// Reads the store in `folder`, or an empty one if it has no store file yet.
fn load(folder: &Path) -> Result<Store, HostError> {
    let path = folder.join(STORE_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Store::default()),
        Err(error) => return Err(io_failed("read", &path, &error)),
    };
    decode(&bytes).ok_or_else(|| HostError {
        kind: ErrorKind::Failed,
        message: format!("{} is damaged", path.display()),
    })
}

/// Writes `store` into `folder`, creating the folder if it's missing.
fn save(folder: &Path, store: &Store) -> Result<(), HostError> {
    let bytes = encode(store).ok_or_else(|| HostError {
        kind: ErrorKind::TooLarge,
        message: "a key or value is longer than 4 GiB".into(),
    })?;
    fs::create_dir_all(folder).map_err(|error| io_failed("create", folder, &error))?;
    let partial = folder.join(PARTIAL_FILE);
    write_synced(&partial, &bytes).map_err(|error| io_failed("write", &partial, &error))?;
    let path = folder.join(STORE_FILE);
    fs::rename(&partial, &path).map_err(|error| io_failed("replace", &path, &error))
}

/// Writes `bytes` to the file at `path` and waits until they're on disk. Without the wait, a
/// power cut after the rename could leave the store file empty, because the file system may
/// write the rename before the data.
pub(crate) fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn io_failed(what: &str, path: &Path, error: &io::Error) -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message: format!("couldn't {what} {}: {error}", path.display()),
    }
}

/// The bytes of a store file, or `None` if a key or value is too long for its length field.
fn encode(store: &Store) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(MAGIC.len() + 1 + store.bytes + 8 * store.values.len());
    bytes.extend_from_slice(MAGIC);
    bytes.push(FORMAT_VERSION);
    for (key, value) in &store.values {
        for part in [key.as_bytes(), value] {
            let len = u32::try_from(part.len()).ok()?;
            bytes.extend_from_slice(&len.to_le_bytes());
            bytes.extend_from_slice(part);
        }
    }
    Some(bytes)
}

/// The store in a file's `bytes`, or `None` if they aren't one: a wrong start or version, a
/// length past the end, a key that isn't UTF-8, or keys out of order or repeated.
fn decode(bytes: &[u8]) -> Option<Store> {
    let mut rest = bytes.strip_prefix(MAGIC)?.strip_prefix(&[FORMAT_VERSION])?;
    let mut store = Store::default();
    while !rest.is_empty() {
        let key = String::from_utf8(take_part(&mut rest)?.to_vec()).ok()?;
        let value = take_part(&mut rest)?.to_vec();
        if store
            .values
            .last_key_value()
            .is_some_and(|(last, _)| *last >= key)
        {
            return None;
        }
        store.bytes += key.len() + value.len();
        store.values.insert(key, value);
    }
    Some(store)
}

/// Takes a length and that many bytes off the front of `rest`.
fn take_part<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (len, tail) = rest.split_first_chunk::<4>()?;
    let len = usize::try_from(u32::from_le_bytes(*len)).ok()?;
    let part = tail.get(..len)?;
    *rest = tail.get(len..)?;
    Some(part)
}

#[cfg(test)]
pub(crate) mod tests;
