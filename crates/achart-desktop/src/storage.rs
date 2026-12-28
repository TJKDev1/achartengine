//! Each plugin's private store, kept in a file (ADR 0010, ADR 0021).

use std::collections::{BTreeMap, BTreeSet, hash_map::RandomState};
use std::fs::{self, File};
use std::hash::BuildHasher as _;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use achart_abi::{ErrorKind, HostError};
use achart_core::NodeId;
use achart_host::manifest::valid_id;
use achart_host::{Claims, LockReason, NodeLink, StorageBackend, StorageCall};
use achart_workspace::StoresFolder;

use crate::disk::{Disk, parent_of};
use crate::locks::{
    Access, ClaimLock, FolderId, NoLock, Patience, StoresLock, WriteLock, lock_folder,
    where_possible,
};

/// The name of a plugin's store file in its folder.
pub(crate) const STORE_FILE: &str = "store";
/// What the name of a partial file starts with. A store is written to one first, which is then
/// renamed over [`STORE_FILE`], so a crash leaves either the old store or the new one. A word of
/// its own for each [`FileStorage`] comes after it: where nothing can be locked, two processes may
/// write one store at the same time.
const PARTIAL_PREFIX: &str = "store.partial";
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
/// Several processes may use the folder. A set or delete locks the plugin's store and reads the
/// file again, so it keeps what another process wrote. If other processes hold the lock, it waits.
/// All the writes of one [`Host::step`](crate::Host::step) wait for at most 50 ms together, and
/// then fail with [`ErrorKind::Failed`]. The first write to a new workspace's stores also waits
/// for a save that another process makes there. A get may answer with an older value until the
/// next write or claim (ADR 0021).
///
/// A store holds at most `quota` bytes of keys and values; a set that would pass it fails with
/// [`ErrorKind::TooLarge`]. A store file that doesn't read back fails every call on that store
/// with [`ErrorKind::Failed`] and is left as it is, so the user can look at it. If it read back
/// before, the next write replaces it with the store as this process knows it. A file that a newer
/// build wrote in another format isn't damaged: it fails every call and stays.
///
/// The file holds `ACHS`, a format version of 1, then each key and value in key order, each as
/// a little-endian `u32` length and its bytes.
#[derive(Debug)]
pub struct FileStorage {
    quota: usize,
    open: Stores,
    /// The name of the partial file this one writes.
    partial: String,
    patience: Patience,
    /// Folders a copy left some stores in, which the sweep of a save must not delete: another
    /// folder came in place of the one this process used, and it may still hold them.
    spared: BTreeSet<PathBuf>,
}

/// A stores folder, and what this process knows of the stores in it.
#[derive(Debug)]
pub(crate) struct Stores {
    pub(crate) folder: PathBuf,
    /// Keeps a save in another process from deleting `folder`, once this one uses it.
    pub(crate) lock: Option<StoresLock>,
    /// Whether to notice stores that go missing, as for those a save has to keep whole.
    tracks: bool,
    /// The folder, once this process looked at it.
    id: Option<FolderId>,
    /// The stores read so far, by plugin id.
    read: BTreeMap<String, Store>,
    /// Why an earlier [`StorageBackend::clear`] couldn't remove a plugin's store file, kept so
    /// a later read or write fails instead of returning data from before the clear.
    failed_clear: BTreeMap<String, HostError>,
    /// The plugins whose store files have to be there, or `None` before the first look. Where
    /// the folder can't be locked, a save in another process can delete them.
    kept: Option<BTreeSet<String>>,
    /// The plugins whose stores the last copy didn't find anywhere.
    lost: BTreeSet<String>,
    /// What a save has to sync besides `workspace.json`.
    unsynced: Unsynced,
    /// The names this process's nodes claimed.
    claims: Claims<ClaimLock>,
    /// The plugins whose folders this process looked through for partial files that a crash left.
    tidied: BTreeSet<String>,
    /// What the host writes to the log of each plugin at its next step.
    notes: BTreeSet<(String, String)>,
}

impl Stores {
    pub(crate) fn new(folder: PathBuf, lock: Option<StoresLock>) -> Self {
        Self {
            folder,
            lock,
            tracks: true,
            id: None,
            read: BTreeMap::new(),
            failed_clear: BTreeMap::new(),
            kept: None,
            lost: BTreeSet::new(),
            unsynced: Unsynced::Unknown,
            claims: Claims::default(),
            tidied: BTreeSet::new(),
            notes: BTreeSet::new(),
        }
    }

    /// Holds the names that `from` holds, for a copy of its stores in a folder that a save just
    /// made. `workspace.json` doesn't name the folder yet, so no other process holds a name in it.
    ///
    /// The nodes were told that they hold their names, so they go on holding one that can't be
    /// locked, and its plugin's log says so. Where nothing can be locked, no other process gets it
    /// either, since its claims fail.
    pub(crate) fn copy_claims(&mut self, from: &FileStorage) {
        let claims = &from.open.claims;
        self.claims = claims.with_locks(|plugin, name| {
            let lock = self
                .lock
                .as_ref()
                .and_then(|stores| ClaimLock::try_new(stores, plugin, name).ok());
            if lock.is_none() {
                let folder = self.folder.display();
                let note = format!(
                    "a name that one of the plugin's nodes claimed couldn't be locked in {folder}; \
                     until it is, a process that can lock it there gets it too"
                );
                self.notes.insert((plugin.to_owned(), note));
            }
            lock
        });
    }

    /// The plugins whose store files have to be there, after a first look at the folder.
    pub(crate) fn kept(&mut self) -> io::Result<&mut BTreeSet<String>> {
        let seen = match self.kept.take() {
            Some(kept) => kept,
            None if self.tracks => {
                self.id = FolderId::of(&self.folder)?;
                plugins_with_stores(&self.folder)?
            }
            None => BTreeSet::new(),
        };
        Ok(self.kept.insert(seen))
    }

    /// Whether the folder is still the one this process looked at, or was missing then.
    fn is_own(&self) -> io::Result<bool> {
        match &self.id {
            Some(id) => id.is_at(&self.folder),
            None => Ok(true),
        }
    }

    fn has_file(&self, plugin: &str) -> io::Result<bool> {
        self.folder.join(plugin).join(STORE_FILE).try_exists()
    }

    /// Refuses a plugin's call if its store file is gone or the folder is another process's now.
    /// An empty answer would let the plugin write over the real store. The next save settles
    /// which stores there are.
    fn check(&mut self, plugin: &str) -> Result<(), HostError> {
        let kept = self.kept().map(|kept| kept.contains(plugin));
        let there = kept.and_then(|kept| Ok(self.is_own()? && (!kept || self.has_file(plugin)?)));
        let folder = self.folder.join(plugin);
        match there {
            Ok(true) => Ok(()),
            Ok(false) => Err(HostError {
                kind: ErrorKind::Failed,
                message: format!("{} is gone", folder.display()),
            }),
            Err(error) => Err(io_failed("read", &folder, &error)),
        }
    }
}

/// Which plugins' folders may hold a new name that isn't on disk yet. Writing a store waits for
/// its bytes only, since a power cut then leaves the old store or the new one, and a save waits
/// for the names (ADR 0096).
#[derive(Debug, Default)]
enum Unsynced {
    /// Any of them: an earlier run may have changed them.
    #[default]
    Unknown,
    /// Only the folders of these plugins, which changed since the last sync.
    Only(BTreeSet<String>),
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
            quota,
            open: Stores {
                tracks: false,
                ..Stores::new(folder.into(), None)
            },
            partial: format!(
                "{PARTIAL_PREFIX}.{:016x}",
                RandomState::new().hash_one(std::process::id())
            ),
            patience: Patience::default(),
            spared: BTreeSet::new(),
        }
    }

    /// Notices stores that go missing from now on, so a save restores or reports them.
    pub(crate) const fn track(&mut self) {
        self.open.tracks = true;
    }

    /// How many bytes of keys and values each store may hold.
    pub(crate) const fn quota(&self) -> usize {
        self.quota
    }

    /// The folder holding each plugin's store.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.open.folder
    }

    /// Uses `stores` from now on, as when the host opens a workspace, and returns the ones it
    /// used.
    pub(crate) const fn switch_to(&mut self, stores: Stores) -> Stores {
        std::mem::replace(&mut self.open, stores)
    }

    /// Uses `stores`, a copy of the ones in use, from now on. Keeps what was read, which can
    /// replace a file that goes missing, and gives up the stores the copy didn't find.
    pub(crate) fn move_to(&mut self, stores: Stores) {
        let old = self.switch_to(stores);
        self.open.read = old.read;
        self.open.notes.extend(old.notes);
        // A listing of the new folder finds the ones that were copied.
        let _listed = self.open.kept();
        if !old.lost.is_empty()
            && let Ok(folder) = fs::canonicalize(&old.folder)
        {
            self.spared.insert(folder);
        }
        self.open.lost = old.lost;
    }

    /// Whether the folder at `path` may hold stores a copy didn't take.
    pub(crate) fn spares(&self, path: &Path) -> bool {
        fs::canonicalize(path).is_ok_and(|path| self.spared.contains(&path))
    }

    /// The plugins whose stores the last copy didn't find anywhere, since the last call.
    pub(crate) fn take_lost(&mut self) -> Vec<String> {
        std::mem::take(&mut self.open.lost).into_iter().collect()
    }

    /// Whether every store this process counts on is in the folder, and the folder is its own. If
    /// not, a save has to copy the stores to a new one.
    pub(crate) fn is_whole(&mut self) -> io::Result<bool> {
        Ok(self.missing()?.is_empty() && self.open.is_own()?)
    }

    /// The plugins whose store files are gone. One that only can't be looked at isn't.
    fn missing(&mut self) -> io::Result<BTreeSet<String>> {
        let mut missing = self.open.kept()?.clone();
        missing.retain(|plugin| self.open.has_file(plugin).is_ok_and(|there| !there));
        Ok(missing)
    }

    /// Whether a save that couldn't copy the stores can leave them where they are: the folder is
    /// this process's own. Notes the stores that are gone, for the save to report.
    pub(crate) fn can_stay(&mut self) -> io::Result<bool> {
        self.open.lost = self.missing()?;
        self.open.is_own()
    }

    /// The plugins with a store to copy: those with a file, and those whose file is gone.
    pub(crate) fn plugins(&mut self) -> io::Result<BTreeSet<String>> {
        self.open.lost.clear();
        let mut plugins = self.open.kept()?.clone();
        if self.open.is_own()? {
            plugins.extend(plugins_with_stores(&self.open.folder)?);
        }
        Ok(plugins)
    }

    /// The bytes of `plugin`'s store file, or of the store in memory if the file is gone, doesn't
    /// read or is another process's. `None` if the file is gone and the store was never read,
    /// which [`take_lost`](Self::take_lost) then reports.
    pub(crate) fn bytes_of(&mut self, plugin: &str) -> io::Result<Option<Vec<u8>>> {
        let file = if self.open.is_own()? {
            fs::read(self.open.folder.join(plugin).join(STORE_FILE))
        } else {
            Err(io::ErrorKind::NotFound.into())
        };
        let error = match file {
            Ok(bytes) => {
                // Another process that shares the folder may have written it since.
                if let Some(read) = self.open.read.get_mut(plugin)
                    && let Some(now) = decode(&bytes)
                {
                    *read = now;
                }
                return Ok(Some(bytes));
            }
            Err(error) => error,
        };
        if let Some(bytes) = self.open.read.get(plugin).and_then(encode) {
            return Ok(Some(bytes));
        }
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
        self.open.lost.insert(plugin.to_owned());
        Ok(None)
    }

    fn note_changed(&mut self, plugin: &str) {
        if let Unsynced::Only(plugins) = &mut self.open.unsynced {
            plugins.insert(plugin.to_owned());
        }
    }

    /// Waits until every store is on disk under its name, for a save whose `workspace.json` goes
    /// with them. Costs nothing if no store changed since the last call. The caller holds the
    /// workspace's folder for a save.
    pub(crate) fn sync(&mut self, disk: &Disk) -> io::Result<()> {
        if !self.open.folder.is_dir() {
            return Ok(());
        }
        // Lock even if no plugin has read a store yet: the file is about to name this folder. Take
        // the lock again if there is one, in case someone deleted its file.
        if let Ok(lock) = StoresLock::shared(&self.open.folder) {
            self.open.lock = Some(lock);
        }
        let changed: Vec<PathBuf> = match &self.open.unsynced {
            Unsynced::Only(plugins) if plugins.is_empty() => return Ok(()),
            Unsynced::Only(plugins) => plugins.iter().map(|id| self.open.folder.join(id)).collect(),
            Unsynced::Unknown => plugin_folders(&self.open.folder)?,
        };
        for folder in changed.iter().filter(|folder| folder.is_dir()) {
            disk.sync_dir(folder)?;
        }
        disk.sync_dir(&self.open.folder)?;
        self.open.unsynced = Unsynced::Only(BTreeSet::new());
        Ok(())
    }

    /// Whether the folder has the name of a workspace's stores folder, which a save could delete.
    fn is_a_workspaces(&self) -> bool {
        let name = self.open.folder.file_name().and_then(|name| name.to_str());
        name.and_then(StoresFolder::from_name).is_some()
    }

    /// Whether this process still has to mark the folder as in use.
    fn needs_lock(&self) -> bool {
        self.open.lock.is_none() && self.is_a_workspaces()
    }

    /// Marks the folder as in use before a read, if it is there.
    fn lock_for_reading(&mut self) {
        if self.needs_lock() && self.open.folder.is_dir() {
            let _no_save = lock_folder(parent_of(&self.open.folder), Access::Stores).ok();
            self.open.lock = StoresLock::shared(&self.open.folder).ok();
        }
    }

    /// Makes the folder if it's missing and marks it as in use, so that no save deletes what is
    /// written there.
    fn lock_for_writing(&mut self) -> io::Result<()> {
        fs::create_dir_all(&self.open.folder)?;
        if self.needs_lock() {
            let folder = lock_folder(parent_of(&self.open.folder), Access::Stores);
            let _no_save = where_possible(folder)?;
            // A save that held the lock until now may have deleted it.
            fs::create_dir_all(&self.open.folder)?;
            self.open.lock = where_possible(StoresLock::shared(&self.open.folder))?;
        }
        Ok(())
    }

    /// Keeps others from writing `plugin`'s store until the lock is dropped. `None` where nothing
    /// can be locked.
    fn lock_store(&mut self, plugin: &str) -> Result<Option<WriteLock>, HostError> {
        let folder = &self.open.folder;
        where_possible(WriteLock::wait(folder, plugin, &mut self.patience))
            .map_err(|error| io_failed("lock", &folder.join(plugin), &error))
    }

    /// Locks `plugin`'s store for a change and reads what other processes wrote to it before.
    fn start_change(&mut self, plugin: &str) -> Result<Option<WriteLock>, HostError> {
        // Fails before a folder or a lock file is made for a store that can't be used. It also
        // reads the store if this process never did, so `read_again` can tell a file that was
        // damaged since from one that never read back.
        self.store(plugin)?;
        self.open.check(plugin)?;
        self.lock_for_writing()
            .map_err(|error| io_failed("create", &self.open.folder, &error))?;
        let lock = self.lock_store(plugin)?;
        self.read_or_keep(plugin)?;
        Ok(lock)
    }

    /// Reads `plugin`'s store again if it was read before, for what other processes wrote since.
    ///
    /// Keeps the store in memory if the file is gone, which only happens where no save keeps the
    /// stores whole ([`Stores::check`] refuses the call elsewhere).
    fn read_again(&mut self, plugin: &str) -> Result<(), LoadError> {
        let folder = self.plugin_folder(plugin).map_err(LoadError::Other)?;
        if !self.open.read.contains_key(plugin) {
            return Ok(());
        }
        match load(&folder) {
            Ok(Some(now)) => {
                self.open.read.insert(plugin.to_owned(), now);
            }
            Ok(None) => {}
            Err(error) => {
                if matches!(error, LoadError::Newer(_)) {
                    // The store in memory is older, so no later call may use it either.
                    self.open.read.remove(plugin);
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// [`read_again`](Self::read_again), keeping the store in memory if the file is damaged. The
    /// next write then puts that store in its place.
    fn read_or_keep(&mut self, plugin: &str) -> Result<(), HostError> {
        match self.read_again(plugin) {
            Err(LoadError::Damaged(path)) => {
                let note = format!(
                    "{} was damaged since it was last read, so the next write replaces it",
                    path.display()
                );
                self.open.notes.insert((plugin.to_owned(), note));
                Ok(())
            }
            read => read.map_err(HostError::from),
        }
    }

    /// Gives the writes from now on the time to wait that one step has, and returns what the host
    /// writes to the logs: a plugin's id and a line for it.
    pub(crate) fn start_step(&mut self) -> BTreeSet<(String, String)> {
        self.patience = Patience::default();
        std::mem::take(&mut self.open.notes)
    }

    /// Frees the names whose nodes are gone, and answers the claims made since the last call, as
    /// [`Claims::settle`] does.
    pub(crate) fn settle_claims<'a>(
        &mut self,
        nodes: impl IntoIterator<Item = (NodeId, &'a NodeLink)>,
    ) {
        let mut claims = std::mem::take(&mut self.open.claims);
        claims.settle(nodes, |plugin, name, reason| {
            self.lock_claim(plugin, name, reason)
        });
        self.open.claims = claims;
    }

    /// Locks a name for a node here, or gives `None` if another process holds it.
    fn lock_claim(
        &mut self,
        plugin: &str,
        name: &str,
        reason: LockReason,
    ) -> Result<Option<ClaimLock>, HostError> {
        self.plugin_folder(plugin)?;
        self.open.check(plugin)?;
        self.lock_for_writing()
            .map_err(|error| io_failed("create", &self.open.folder, &error))?;
        let folder = self.open.folder.clone();
        let cant_lock = |error| io_failed("lock a name in", &folder, &error);
        // Before the first save an app's stores may be in a folder of any name. No save deletes
        // that one, but the lock on a name asks for this one everywhere.
        let stores = match self.open.lock.take() {
            Some(stores) => Ok(stores),
            None => StoresLock::shared(&folder),
        };
        let lock = stores.and_then(|stores| {
            let stores = self.open.lock.insert(stores);
            ClaimLock::try_new(stores, plugin, name)
        });
        match lock {
            Ok(lock) => {
                match reason {
                    // The last holder wrote before it let go of the lock. If its file is damaged,
                    // the claim fails: the store in memory may be from before that.
                    LockReason::Claimed => self.read_again(plugin)?,
                    LockReason::Missing => self.read_or_keep(plugin)?,
                }
                Ok(Some(lock))
            }
            Err(NoLock::Taken) => {
                if reason == LockReason::Missing {
                    let note = format!(
                        "another process holds a name in {} that one of the plugin's nodes held, \
                         so the node lost it",
                        folder.display()
                    );
                    self.open.notes.insert((plugin.to_owned(), note));
                }
                Ok(None)
            }
            Err(NoLock::Passing(error) | NoLock::Impossible(error)) => Err(cant_lock(error)),
        }
    }

    /// Writes `changed` as `plugin`'s store and keeps it in memory. `lock` is what
    /// [`start_change`](Self::start_change) gave.
    fn replace(
        &mut self,
        plugin: &str,
        changed: Store,
        lock: Option<&WriteLock>,
    ) -> Result<(), HostError> {
        let folder = self.plugin_folder(plugin)?;
        self.note_changed(plugin);
        if lock.is_some() && self.open.tidied.insert(plugin.to_owned()) {
            // Nobody else writes the store now, so these are from processes that ended partway.
            for path in partial_files(&folder).unwrap_or_default() {
                let _stays = fs::remove_file(path);
            }
        }
        save(&folder, &self.partial, &changed)?;
        if self.open.tracks {
            if self.open.id.is_none() {
                self.open.id = FolderId::of(&self.open.folder).ok().flatten();
            }
            if let Some(kept) = &mut self.open.kept {
                kept.insert(plugin.to_owned());
            }
        }
        self.open.read.insert(plugin.to_owned(), changed);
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
        let lock = self.start_change(plugin)?;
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
        self.replace(plugin, changed, lock.as_ref())
    }

    fn delete(&mut self, plugin: &str, key: &str) -> Result<(), HostError> {
        let is_known = self.store(plugin)?.values.contains_key(key);
        // Don't make the folder only to delete nothing from it.
        if !is_known && !self.open.folder.is_dir() {
            return Ok(());
        }
        let lock = self.start_change(plugin)?;
        let store = self.store(plugin)?;
        let Some(old) = store.values.get(key) else {
            return Ok(());
        };
        let mut changed = store.clone();
        changed.bytes -= key.len() + old.len();
        changed.values.remove(key);
        self.replace(plugin, changed, lock.as_ref())
    }

    /// `plugin`'s store, read from its file the first time.
    fn store(&mut self, plugin: &str) -> Result<&mut Store, HostError> {
        if let Some(error) = self.open.failed_clear.get(plugin) {
            return Err(error.clone());
        }
        if !self.open.read.contains_key(plugin) {
            self.lock_for_reading();
            self.open.check(plugin)?;
            let folder = self.plugin_folder(plugin)?;
            let store = load(&folder).map_err(HostError::from)?.unwrap_or_default();
            self.open.read.insert(plugin.to_owned(), store);
        }
        self.open.read.get_mut(plugin).ok_or_else(|| HostError {
            kind: ErrorKind::Failed,
            message: "the store went missing".into(),
        })
    }

    /// Removes `plugin`'s cached store and its files on disk.
    fn remove_store(&mut self, plugin: &str) -> Result<(), HostError> {
        self.open.read.remove(plugin);
        if let Some(kept) = &mut self.open.kept {
            kept.remove(plugin);
        }
        let folder = self.plugin_folder(plugin)?;
        self.lock_for_reading();
        let _no_other_write = self.lock_store(plugin)?;
        self.note_changed(plugin);
        let mut files = partial_files(&folder).unwrap_or_default();
        files.push(folder.join(STORE_FILE));
        for path in files {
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
        Ok(self.open.folder.join(plugin))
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
                self.open.failed_clear.remove(plugin);
                Ok(())
            }
            Err(error) => {
                self.open
                    .failed_clear
                    .insert(plugin.to_owned(), error.clone());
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

/// The plugins under `folder` that have a store. None if `folder` doesn't exist.
///
/// Only a folder named after a plugin id with a store file in it counts, and neither may be a
/// link, so a workspace from elsewhere can't make a save read a file outside it.
fn plugins_with_stores(folder: &Path) -> io::Result<BTreeSet<String>> {
    let folders = match plugin_folders(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        folders => folders?,
    };
    let with_store = folders.into_iter().filter(|folder| {
        // `symlink_metadata` doesn't follow links.
        let store = folder.join(STORE_FILE).symlink_metadata();
        store.is_ok_and(|store| store.is_file())
    });
    Ok(with_store
        .filter_map(|folder| Some(folder.file_name()?.to_str()?.to_owned()))
        .collect())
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

/// Whether the file at `path`, which has the name of a store or of a partial file, is one this
/// module wrote: it starts as a store does, even if a crash cut it short. A link isn't.
pub(crate) fn is_store_file(path: &Path) -> bool {
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let mut start = Vec::new();
    let read = File::open(path)
        .and_then(|file| io::Read::read_to_end(&mut io::Read::take(file, 4), &mut start));
    read.is_ok() && MAGIC.starts_with(&start)
}

/// Whether a file called `name` in a plugin's folder is its store or a partial file of it.
pub(crate) fn names_a_store_file(name: &str) -> bool {
    name == STORE_FILE || name.starts_with(PARTIAL_PREFIX)
}

/// The partial files in a plugin's `folder`, in order of name. None if there is no folder.
pub(crate) fn partial_files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| name.starts_with(PARTIAL_PREFIX))
        {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files)
}

/// Why a store file didn't read.
#[derive(Debug)]
enum LoadError {
    /// The file at this path isn't a store.
    Damaged(PathBuf),
    /// The file at this path is a store in the format of a newer build.
    Newer(PathBuf),
    Other(HostError),
}

impl From<LoadError> for HostError {
    fn from(error: LoadError) -> Self {
        let (path, what) = match error {
            LoadError::Damaged(path) => (path, "is damaged"),
            LoadError::Newer(path) => (path, "is from a newer version of the app"),
            LoadError::Other(error) => return error,
        };
        Self {
            kind: ErrorKind::Failed,
            message: format!("{} {what}", path.display()),
        }
    }
}

/// Reads the store in `folder`, or `None` if it has no store file.
fn load(folder: &Path) -> Result<Option<Store>, LoadError> {
    let path = folder.join(STORE_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(LoadError::Other(io_failed("read", &path, &error))),
    };
    let version = bytes.strip_prefix(MAGIC).and_then(<[u8]>::first);
    if version.is_some_and(|&version| version > FORMAT_VERSION) {
        return Err(LoadError::Newer(path));
    }
    decode(&bytes).map(Some).ok_or(LoadError::Damaged(path))
}

/// Writes `store` into `folder` through the file `partial`, creating the folder if it's missing.
fn save(folder: &Path, partial: &str, store: &Store) -> Result<(), HostError> {
    let bytes = encode(store).ok_or_else(|| HostError {
        kind: ErrorKind::TooLarge,
        message: "a key or value is longer than 4 GiB".into(),
    })?;
    fs::create_dir_all(folder).map_err(|error| io_failed("create", folder, &error))?;
    let partial = folder.join(partial);
    write_synced(&partial, &bytes).map_err(|error| io_failed("write", &partial, &error))?;
    let path = folder.join(STORE_FILE);
    #[cfg(test)]
    tests::before_rename(folder);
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
