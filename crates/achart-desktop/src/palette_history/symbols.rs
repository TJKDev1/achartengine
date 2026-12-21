//! The host batches catalog updates until the picker closes or the app shuts down.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use achart_abi::catalog::Page;
use achart_core::Timestamp;
use achart_palette::{MAX_SYMBOL_INDEX_BYTES, SymbolIndex};

use super::{
    PaletteHistoryError, PaletteHistoryFile, delete, io_error, read_at_most, replace_unique,
};

// Two handles can stage pages before the first file exists. Comparing file bytes alone
// can't tell those handles that a clear or plugin removal invalidated their pending pages.
type Generation = Mutex<u64>;

fn generation(path: &Path) -> Arc<Generation> {
    static LIVE: Mutex<BTreeMap<PathBuf, Weak<Generation>>> = Mutex::new(BTreeMap::new());
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(current) = live.get(path).and_then(Weak::upgrade) {
        return current;
    }
    // Drop old paths on registration. Only handles with a loaded index keep a lock alive.
    live.retain(|_, slot| slot.strong_count() != 0);
    let current = Arc::new(Generation::default());
    live.insert(path.to_owned(), Arc::downgrade(&current));
    current
}

#[derive(Clone)]
pub(super) struct Symbols {
    index: SymbolIndex,
    current: Arc<Generation>,
    loaded: u64,
    // Comparing the original bytes also detects deletion by another handle before a flush.
    saved: Option<Arc<[u8]>>,
    dirty: bool,
}

// Catalog settings may include floating point values. Compare their stored representation.
impl PartialEq for Symbols {
    fn eq(&self, other: &Self) -> bool {
        self.dirty == other.dirty
            && self.saved == other.saved
            && self.index.encode() == other.index.encode()
    }
}

impl Eq for Symbols {}

impl fmt::Debug for Symbols {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Symbols")
            .field("entries", &self.index.entries().len())
            .field("dirty", &self.dirty)
            .finish_non_exhaustive()
    }
}

impl PaletteHistoryFile {
    /// The sibling cache path, with `.symbols` appended to the history filename.
    #[must_use]
    pub fn symbol_index_path(&self) -> PathBuf {
        let mut path = self.path.clone();
        path.add_extension("symbols");
        path
    }

    /// The local index for search, or `None` while history is off or in safe mode.
    /// After another handle clears the cache or removes a plugin, the next access
    /// discards this handle's stale batch and reads the remaining entries from disk.
    ///
    /// # Errors
    ///
    /// The first access reads at most the codec limit plus one byte. An unreadable, oversized
    /// or invalid cache returns a file error until repaired or cleared.
    pub fn symbol_index(&mut self) -> Result<Option<&SymbolIndex>, PaletteHistoryError> {
        if !self.is_enabled() {
            return Ok(None);
        }
        Ok(Some(&self.load_symbols()?.index))
    }

    /// Stages a catalog page the host already accepted from the picker or palette.
    ///
    /// Returns false while history is off or for an empty page. Call
    /// [`flush_symbols`](Self::flush_symbols) after a batch.
    ///
    /// # Errors
    ///
    /// As [`symbol_index`](Self::symbol_index), or invalid input for a bad plugin or page.
    pub fn record_symbol_page(
        &mut self,
        plugin: &str,
        page: &Page,
        returned: Timestamp,
    ) -> Result<bool, PaletteHistoryError> {
        if !self.is_enabled() {
            return Ok(false);
        }
        let symbols = self.load_symbols()?;
        if let Err(error) = symbols.index.record_page(plugin, page, returned) {
            return Err(io_error(
                &self.symbol_index_path(),
                io::Error::new(io::ErrorKind::InvalidInput, error),
            ));
        }
        symbols.dirty |= !page.entries.is_empty();
        Ok(!page.entries.is_empty())
    }

    /// Stages a successful use. Returns false for an unknown entry or when history is off.
    ///
    /// # Errors
    ///
    /// As [`symbol_index`](Self::symbol_index).
    pub fn touch_symbol(
        &mut self,
        plugin: &str,
        id: &str,
        used: Timestamp,
    ) -> Result<bool, PaletteHistoryError> {
        if !self.is_enabled() {
            return Ok(false);
        }
        let symbols = self.load_symbols()?;
        let known = symbols.index.touch(plugin, id, used);
        symbols.dirty |= known;
        Ok(known)
    }

    /// Saves staged entries atomically. Call at the end of a batch and before shutdown.
    ///
    /// Returns false without touching disk while history is off or nothing is pending.
    ///
    /// # Errors
    ///
    /// Keeps changes pending on failure. A clear or plugin removal on the same path in
    /// this process invalidates older batches. Read [`Self::symbol_index`] to discard
    /// an invalidated batch. For other changes on disk, reopen history.
    pub fn flush_symbols(&mut self) -> Result<bool, PaletteHistoryError> {
        if !self.is_enabled() {
            return Ok(false);
        }
        let path = self.symbol_index_path();
        let Some(symbols) = &mut self.symbols else {
            return Ok(false);
        };
        if !symbols.dirty {
            return Ok(false);
        }
        let current = Arc::clone(&symbols.current);
        let generation = current.lock().unwrap_or_else(PoisonError::into_inner);
        if *generation != symbols.loaded {
            return Err(io_error(
                &path,
                io::Error::other("symbol index invalidated; reload before staging more pages"),
            ));
        }
        symbols.save(&path)?;
        Ok(true)
    }

    fn load_symbols(&mut self) -> Result<&mut Symbols, PaletteHistoryError> {
        if self
            .symbols
            .as_ref()
            .is_some_and(|symbols| !symbols.is_current())
        {
            self.symbols = None;
        }
        if let Some(ref mut symbols) = self.symbols {
            return Ok(symbols);
        }
        let path = self.symbol_index_path();
        let current = generation(&path);
        let loaded = current.lock().unwrap_or_else(PoisonError::into_inner);
        let symbols = Symbols::open(&path, &current, *loaded)?;
        Ok(self.symbols.insert(symbols))
    }

    pub(super) fn clear_symbols(&mut self) -> Result<bool, PaletteHistoryError> {
        let path = self.symbol_index_path();
        let current = generation(&path);
        let mut loaded = current.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = delete(&path)?;
        *loaded = loaded.wrapping_add(1);
        self.symbols = None;
        Ok(removed)
    }

    pub(super) fn remove_plugin_symbols(
        &mut self,
        plugin: &str,
    ) -> Result<bool, PaletteHistoryError> {
        let path = self.symbol_index_path();
        let current = generation(&path);
        let mut loaded = current.lock().unwrap_or_else(PoisonError::into_inner);
        // A staged page may already have evicted a plugin that is still on disk.
        // Purge each copy separately so removal never publishes other staged changes.
        let removed = self
            .symbols
            .as_mut()
            .is_some_and(|symbols| symbols.remove_plugin(plugin));
        let mut disk = Symbols::open(&path, &current, *loaded)?;
        let previous = disk.saved.clone();
        let on_disk = disk.remove_plugin(plugin);
        if on_disk {
            disk.save(&path)?;
        }
        let next = loaded.wrapping_add(1);
        if let Some(symbols) = &mut self.symbols
            && symbols.loaded == *loaded
            && symbols.saved == previous
        {
            symbols.saved = disk.saved;
            symbols.loaded = next;
        }
        *loaded = next;
        Ok(removed || on_disk)
    }
}

impl Symbols {
    fn is_current(&self) -> bool {
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) == self.loaded
    }

    fn remove_plugin(&mut self, plugin: &str) -> bool {
        let before = self.index.entries().len();
        self.index.remove_plugin(plugin);
        self.index.entries().len() != before
    }

    fn open(
        path: &Path,
        current: &Arc<Generation>,
        loaded: u64,
    ) -> Result<Self, PaletteHistoryError> {
        let bytes = read_cache(path)?;
        let index = match &bytes {
            None => SymbolIndex::default(),
            Some(bytes) => SymbolIndex::decode(bytes).ok_or_else(|| {
                io_error(
                    path,
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid or unsupported symbol index",
                    ),
                )
            })?,
        };
        Ok(Self {
            index,
            saved: bytes.map(Arc::from),
            dirty: false,
            current: Arc::clone(current),
            loaded,
        })
    }

    fn save(&mut self, path: &Path) -> Result<(), PaletteHistoryError> {
        if read_cache(path)?.as_deref() != self.saved.as_deref() {
            return Err(io_error(
                path,
                io::Error::other("symbol index changed on disk; reopen history"),
            ));
        }
        let bytes = self
            .index
            .encode()
            .map_err(|error| io_error(path, io::Error::new(io::ErrorKind::InvalidData, error)))?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|error| io_error(folder, error))?;
        }
        replace_unique(path, &bytes)
            .map_err(|(path, error)| PaletteHistoryError::Io { path, error })?;
        self.saved = Some(Arc::from(bytes));
        self.dirty = false;
        Ok(())
    }
}

fn read_cache(path: &Path) -> Result<Option<Vec<u8>>, PaletteHistoryError> {
    match read_at_most(path, MAX_SYMBOL_INDEX_BYTES as u64) {
        Ok(Some(bytes)) => Ok(Some(bytes)),
        Ok(None) => Err(io_error(
            path,
            io::Error::new(
                io::ErrorKind::InvalidData,
                "symbol index exceeds size limit",
            ),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(path, error)),
    }
}
