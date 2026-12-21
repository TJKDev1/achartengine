//! The host batches catalog updates until the picker closes or the app shuts down.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use achart_abi::catalog::Page;
use achart_core::Timestamp;
use achart_palette::{MAX_SYMBOL_INDEX_BYTES, SymbolIndex};

use super::{PaletteHistoryError, PaletteHistoryFile, io_error, read_at_most, replace_unique};

#[derive(Clone, Default)]
pub(super) struct Symbols {
    index: SymbolIndex,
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
    /// Keeps changes pending on failure. If another handle changed or cleared the file,
    /// reopen history to use the current cache.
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
        symbols.save(&path)?;
        Ok(true)
    }

    fn load_symbols(&mut self) -> Result<&mut Symbols, PaletteHistoryError> {
        if let Some(ref mut symbols) = self.symbols {
            return Ok(symbols);
        }
        let symbols = Symbols::open(&self.symbol_index_path())?;
        Ok(self.symbols.insert(symbols))
    }

    pub(super) fn remove_plugin_symbols(
        &mut self,
        plugin: &str,
    ) -> Result<bool, PaletteHistoryError> {
        let path = self.symbol_index_path();
        // A staged page may already have evicted a plugin that is still on disk.
        // Purge each copy separately so removal never publishes other staged changes.
        let removed = self
            .symbols
            .as_mut()
            .is_some_and(|symbols| symbols.remove_plugin(plugin));
        let mut disk = Symbols::open(&path)?;
        if !disk.remove_plugin(plugin) {
            return Ok(removed);
        }
        let previous = disk.saved.clone();
        disk.save(&path)?;
        if let Some(symbols) = &mut self.symbols
            && symbols.saved == previous
        {
            symbols.saved = disk.saved;
        }
        Ok(true)
    }
}

impl Symbols {
    fn remove_plugin(&mut self, plugin: &str) -> bool {
        let before = self.index.entries().len();
        self.index.remove_plugin(plugin);
        self.index.entries().len() != before
    }

    fn open(path: &Path) -> Result<Self, PaletteHistoryError> {
        let Some(bytes) = read_cache(path)? else {
            return Ok(Self::default());
        };
        let index = SymbolIndex::decode(&bytes).ok_or_else(|| {
            io_error(
                path,
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid or unsupported symbol index",
                ),
            )
        })?;
        Ok(Self {
            index,
            saved: Some(Arc::from(bytes)),
            ..Self::default()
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
