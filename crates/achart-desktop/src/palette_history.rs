//! The command palette's history file beside `preferences.toml`, and its app setting (ADR 0075).
//!
//! The file lives in the app's data folder and is never part of a workspace, since a workspace may
//! be shared. It holds at most [`MAX_HISTORY_ENTRIES`](achart_palette::MAX_HISTORY_ENTRIES) row
//! ids with their use count and last-used timestamp, oldest first out, encoded by
//! [`achart_palette::History`], and stores no query text, no provider rows and no sensitive
//! commands. A separate cache holds catalog entries for local search. Load it on first use
//! so a damaged cache cannot block history or prevent the user from clearing both files.
//!
//! An app puts [`PALETTE_HISTORY`] (or [`palette_history_field`]) in its settings schema so the
//! user can turn history off in [`Preferences`](crate::Preferences), applies the setting with
//! [`PaletteHistoryFile::apply_settings`], clears the file with [`PaletteHistoryFile::clear`], and
//! opens with [`PaletteHistoryFile::safe_mode`] in safe mode so nothing is read or written.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use achart_abi::Settings;
use achart_core::Timestamp;
use achart_host::settings_schema::{StaticField, StaticGroup};
use achart_palette::{
    DecodedHistory, History, HistoryError, HistoryWarning, PaletteAction, PaletteRow, RowId,
    RowKind, Sensitivity,
};

mod symbols;
pub use symbols::PaletteCatalog;
use symbols::Symbols;

use crate::settings::{read_at_most, replace_unique};

/// The name of the palette history file beside the preferences file (ADR 0075).
pub const PALETTE_HISTORY_FILE: &str = "palette-history";

/// The name of the app setting that turns palette history recording and frecency ranking on or
/// off (ADR 0075).
pub const PALETTE_HISTORY_SETTING: &str = "palette.history";

const PALETTE_HISTORY_FIELDS: [StaticField; 1] = [palette_history_field()];

/// The boolean field for [`PALETTE_HISTORY_SETTING`], defaulting to `true`, for an app to include
/// in its own settings group.
#[must_use]
pub const fn palette_history_field() -> StaticField {
    StaticField::bool(PALETTE_HISTORY_SETTING, "Keep palette history", true)
}

/// A settings group holding [`PALETTE_HISTORY_SETTING`], for the app's settings schema (ADR 0075).
///
/// Defaults to `true` (on). An app that groups this field with other palette settings can use
/// [`palette_history_field`] instead.
pub const PALETTE_HISTORY: StaticGroup =
    StaticGroup::inputs("Command palette", &PALETTE_HISTORY_FIELDS);

/// Whether [`PALETTE_HISTORY_SETTING`] is turned on in `settings` (default `true`).
#[must_use]
pub fn palette_history_enabled(settings: &Settings) -> bool {
    settings.bool(PALETTE_HISTORY_SETTING).unwrap_or(true)
}

/// Why the palette history file couldn't be read, written or cleared.
#[derive(Debug)]
pub enum PaletteHistoryError {
    /// Both files failed during a clear or plugin removal.
    Both {
        /// History failure.
        history: Box<Self>,
        /// Symbol cache failure.
        symbols: Box<Self>,
    },
    /// The file couldn't be read, written or removed.
    Io {
        /// The file or folder path that failed.
        path: PathBuf,
        /// What went wrong.
        error: io::Error,
    },
    /// The file is larger than [`PaletteHistoryFile::MAX_BYTES`], so it wasn't read or written.
    TooLarge {
        /// The file.
        path: PathBuf,
    },
    /// The file isn't valid UTF-8, so it wasn't read or overwritten.
    InvalidUtf8 {
        /// The file.
        path: PathBuf,
    },
    /// The file's header is missing, damaged or names an unsupported format version, so it wasn't
    /// read or overwritten.
    Format {
        /// The file.
        path: PathBuf,
        /// What is wrong with the header.
        error: HistoryError,
    },
}

/// The command palette's history file beside `preferences.toml`, written atomically as
/// [`FileStorage`](crate::FileStorage) writes a store (ADR 0075).
///
/// Each write goes to a unique temporary file beside the target (`<name>.<pid>.<n>.partial`),
/// flushes it to disk and renames it over the old file, so a crash leaves either the old history
/// or the new one. Missing files start empty and aren't created until the first recorded pick.
///
/// In safe mode ([`safe_mode`](Self::safe_mode)), nothing is read from disk, recording stays off
/// even if [`set_enabled`](Self::set_enabled) or [`apply_settings`](Self::apply_settings) is
/// called, and no method writes to or removes the file on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteHistoryFile {
    path: PathBuf,
    history: History,
    symbols: Option<Symbols>,
    warnings: Vec<HistoryWarning>,
    safe_mode: bool,
}

impl PaletteHistoryFile {
    /// The most bytes the file may hold: 1 MiB. Two hundred row ids fit in a few kilobytes, and
    /// the cap keeps a wrong or damaged file from filling memory.
    pub const MAX_BYTES: u64 = 1 << 20;

    /// The path of [`PALETTE_HISTORY_FILE`] in the same folder as the preferences file at
    /// `preferences`.
    #[must_use]
    pub fn beside(preferences: &Path) -> PathBuf {
        let folder = preferences.parent().unwrap_or_else(|| Path::new(""));
        folder.join(PALETTE_HISTORY_FILE)
    }

    /// Opens the palette history file at `path`, or starts empty if no file exists yet.
    ///
    /// Malformed, non-storable or duplicate lines under a valid header are skipped, entries beyond
    /// [`MAX_HISTORY_ENTRIES`](achart_palette::MAX_HISTORY_ENTRIES) are evicted oldest first, and
    /// each problem is listed by [`warnings`](Self::warnings); the remaining valid entries are
    /// kept until the next save rewrites the file cleanly.
    ///
    /// # Errors
    ///
    /// [`PaletteHistoryError::Io`] if the file exists and can't be read,
    /// [`PaletteHistoryError::TooLarge`] if it is larger than [`MAX_BYTES`](Self::MAX_BYTES),
    /// [`PaletteHistoryError::InvalidUtf8`] if it isn't valid UTF-8, and
    /// [`PaletteHistoryError::Format`] if its header is missing, damaged or names an unsupported
    /// version. The file on disk is left untouched on error. An app that carries on can use
    /// [`empty`](Self::empty) (whose saves still refuse to overwrite an unreadable, oversized,
    /// invalid-UTF-8, corrupt-header or unsupported-version file until [`clear`](Self::clear)
    /// removes it) or [`safe_mode`](Self::safe_mode).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, PaletteHistoryError> {
        let path = path.into();
        let Some(decoded) = read_history(&path)? else {
            return Ok(Self::empty(path));
        };
        Ok(Self {
            path,
            history: decoded.history,
            warnings: decoded.warnings,
            symbols: None,
            safe_mode: false,
        })
    }

    /// An empty history with recording enabled, tied to `path` without reading it.
    ///
    /// Saves that change the history write to `path` when no file exists there or the existing
    /// file has a valid version 1 header, and refuse to overwrite an unreadable, oversized,
    /// invalid-UTF-8, corrupt-header or unsupported-version file. [`clear`](Self::clear) removes
    /// any file at `path` so later saves can write cleanly.
    #[must_use]
    pub fn empty(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            history: History::new(),
            warnings: Vec::new(),
            symbols: None,
            safe_mode: false,
        }
    }

    /// An empty, disabled history for safe mode (ADR 0075).
    ///
    /// Reads nothing from `path` (even if a file exists or is damaged), keeps recording and
    /// frecency ranking off regardless of settings, and never writes to or removes `path`.
    #[must_use]
    pub fn safe_mode(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            history: History::disabled(),
            warnings: Vec::new(),
            symbols: None,
            safe_mode: true,
        }
    }

    /// The file the palette history is kept in.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The in-memory [`History`], for ranking and Recent rows in `achart-palette`.
    /// This snapshot can lag behind other handles. Each write applies its change to the
    /// latest history on disk and refreshes the snapshot.
    #[must_use]
    pub fn history(&self) -> &History {
        &self.history
    }

    /// Problems from the latest successful read, until the next save or clear.
    /// An edit can refresh these warnings even when it changes no rows.
    ///
    /// Includes skipped body lines (`line > 0`) and overflow eviction when the file held more
    /// than [`MAX_HISTORY_ENTRIES`](achart_palette::MAX_HISTORY_ENTRIES) entries (`line == 0`).
    #[must_use]
    pub fn warnings(&self) -> &[HistoryWarning] {
        &self.warnings
    }

    /// Whether history recording, frecency ranking and local symbol search and collection are on.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.history.is_enabled()
    }

    /// Whether this handle was opened in safe mode.
    #[must_use]
    pub const fn is_safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// Turns recording, frecency ranking and local symbol search on or off.
    ///
    /// Disabling preserves existing entries and pauses symbol flushes until enabled again.
    ///
    /// In safe mode this does nothing; recording stays off.
    pub fn set_enabled(&mut self, enabled: bool) {
        if !self.safe_mode {
            self.history.set_enabled(enabled);
        }
    }

    /// Applies [`PALETTE_HISTORY_SETTING`] from the app's `settings` via
    /// [`set_enabled`](Self::set_enabled).
    pub fn apply_settings(&mut self, settings: &Settings) {
        self.set_enabled(palette_history_enabled(settings));
    }

    /// Records a pick of `id` at `now` and saves the history atomically, returning whether the
    /// history changed. A pick on a symbol's level records the catalog entry.
    ///
    /// After saving a symbol pick, stages its use for the next [flush](Self::flush_symbols)
    /// if the local index contains it. An unreadable index skips that update. The pick
    /// still counts in Recent.
    ///
    /// Returns `Ok(false)` without touching disk when recording is off (including safe mode), when
    /// `sensitivity` is [`Sensitivity::Sensitive`], or when the resulting id is not storable
    /// (such as provider, trust, Ask, intent or plan rows).
    ///
    /// # Errors
    ///
    /// Refuses to overwrite an existing file at [`path`](Self::path) that can't be read
    /// ([`PaletteHistoryError::Io`]), exceeds [`MAX_BYTES`](Self::MAX_BYTES)
    /// ([`PaletteHistoryError::TooLarge`]), isn't valid UTF-8
    /// ([`PaletteHistoryError::InvalidUtf8`]), or has a missing, damaged or unsupported header
    /// ([`PaletteHistoryError::Format`]). Also returns [`PaletteHistoryError::TooLarge`] if the
    /// encoded history would exceed [`MAX_BYTES`](Self::MAX_BYTES), or
    /// [`PaletteHistoryError::Io`] if creating the parent folder, writing, syncing or renaming
    /// fails. Both disk and memory stay unchanged on error.
    pub fn record(
        &mut self,
        id: &RowId,
        sensitivity: Sensitivity,
        now: Timestamp,
    ) -> Result<bool, PaletteHistoryError> {
        // Let History check the pick (including symbol levels) before any disk access.
        if !self.is_enabled() || !History::new().record(id, sensitivity, now) {
            return Ok(false);
        }
        let recorded = self.update_history(|history| history.record(id, sensitivity, now))?;
        if recorded && let Some((plugin, entry)) = id.catalog_key() {
            // Retrying a saved pick after a cache error would count it twice in Recent.
            let _ignored = self.touch_symbol(plugin, entry, now);
        }
        Ok(recorded)
    }

    /// Records a pick of `row` at `now` and saves atomically, returning whether the history
    /// changed.
    ///
    /// An intent that opens a catalog entry counts as a pick of that entry, whose own row it
    /// replaces in the list. Skips sensitive rows and non-storable row kinds (other intents,
    /// `palette.search` provider rows, Ask rows and trust rows) without touching disk.
    ///
    /// # Errors
    ///
    /// As [`record`](Self::record). Both disk and memory stay unchanged on error.
    pub fn record_row(
        &mut self,
        row: &PaletteRow,
        now: Timestamp,
    ) -> Result<bool, PaletteHistoryError> {
        let id = if let PaletteAction::OpenCatalogEntry {
            plugin, entry_id, ..
        } = &row.action
            && row.kind == RowKind::Intent
        {
            &RowId::catalog_entry(plugin, entry_id)
        } else if row_kind_storable(row.kind) {
            &row.id
        } else {
            return Ok(false);
        };
        let sensitivity = if row.sensitive {
            Sensitivity::Sensitive
        } else {
            Sensitivity::Normal
        };
        self.record(id, sensitivity, now)
    }

    /// Removes one entry by `id` and saves atomically, returning whether it was present.
    ///
    /// Skips disk access in safe mode or when this handle's snapshot lacks `id`,
    /// even if another handle has since added it.
    ///
    /// # Errors
    ///
    /// As [`record`](Self::record). Both disk and memory stay unchanged on error.
    pub fn remove(&mut self, id: &RowId) -> Result<bool, PaletteHistoryError> {
        if self.history.get(id).is_none() {
            return Ok(false);
        }
        self.update_history(|history| history.remove(id))
    }

    /// Removes a plugin from both files, even when history is disabled. Safe mode skips both.
    ///
    /// Returns whether either file had entries for the plugin.
    ///
    /// # Errors
    ///
    /// Reads the current history even if this handle has no rows. A damaged history file
    /// can therefore cause an error until repaired or cleared.
    /// Attempts both saves. Each successful change stands. The in-memory index forgets the
    /// plugin even if the cache cannot be updated. Retry this call after fixing the reported file error.
    pub fn remove_plugin(&mut self, plugin: &str) -> Result<bool, PaletteHistoryError> {
        if self.safe_mode {
            return Ok(false);
        }
        let history = self.update_history(|history| {
            let before = history.len();
            history.remove_plugin(plugin);
            history.len() != before
        });
        let symbols = self.remove_plugin_symbols(plugin);
        combine(history, symbols)
    }

    /// Clears history and indexed symbols, including pending changes and damaged files.
    ///
    /// Missing files count as cleared. Safe mode skips both files.
    ///
    /// # Errors
    ///
    /// Attempts both deletions. Each successful deletion clears the corresponding memory.
    /// Retry after fixing any reported errors.
    pub fn clear(&mut self) -> Result<(), PaletteHistoryError> {
        if self.safe_mode {
            return Ok(());
        }
        let history = {
            let current = generation(&self.path);
            let _guard = current.lock().unwrap_or_else(PoisonError::into_inner);
            delete(&self.path)
        };
        if history.is_ok() {
            self.history.clear();
            self.warnings.clear();
        }
        let symbols = self.clear_symbols();
        combine(history, symbols).map(|_| ())
    }

    // Recent picks save immediately. Hold the path lock from read through replacement
    // so a concurrent clear or removal can't land between them.
    fn update_history(
        &mut self,
        edit: impl FnOnce(&mut History) -> bool,
    ) -> Result<bool, PaletteHistoryError> {
        let current = generation(&self.path);
        let _guard = current.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = read_history(&self.path)?.unwrap_or_default();
        next.history.set_enabled(self.is_enabled());
        let changed = edit(&mut next.history);
        if changed {
            self.save_history(&next.history)?;
            next.warnings.clear();
        }
        self.history = next.history;
        self.warnings = next.warnings;
        Ok(changed)
    }

    fn save_history(&self, history: &History) -> Result<(), PaletteHistoryError> {
        let encoded = history.encode();
        if !u64::try_from(encoded.len()).is_ok_and(|length| length <= Self::MAX_BYTES) {
            return Err(PaletteHistoryError::TooLarge {
                path: self.path.clone(),
            });
        }
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder).map_err(|error| io_error(folder, error))?;
        }
        replace_unique(&self.path, encoded.as_bytes())
            .map_err(|(path, error)| PaletteHistoryError::Io { path, error })
    }
}

// Each path has one lock in this process. Only the symbol cache uses the counter:
// a clear or plugin removal invalidates pending pages even before the first file exists.
type Generation = Mutex<u64>;

fn generation(path: &Path) -> Arc<Generation> {
    static LIVE: Mutex<BTreeMap<PathBuf, Weak<Generation>>> = Mutex::new(BTreeMap::new());
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(current) = live.get(path).and_then(Weak::upgrade) {
        return current;
    }
    // Drop old paths on registration. Loaded indexes and active writes keep their locks alive.
    live.retain(|_, slot| slot.strong_count() != 0);
    let current = Arc::new(Generation::default());
    live.insert(path.to_owned(), Arc::downgrade(&current));
    current
}

fn delete(path: &Path) -> Result<bool, PaletteHistoryError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(path, error)),
    }
}

fn combine(
    history: Result<bool, PaletteHistoryError>,
    symbols: Result<bool, PaletteHistoryError>,
) -> Result<bool, PaletteHistoryError> {
    match (history, symbols) {
        (Ok(a), Ok(b)) => Ok(a || b),
        (Err(error), Ok(_)) | (Ok(_), Err(error)) => Err(error),
        (Err(history), Err(symbols)) => Err(PaletteHistoryError::Both {
            history: Box::new(history),
            symbols: Box::new(symbols),
        }),
    }
}

/// Reads and decodes any existing file at `path`, returning `Ok(None)` if no file exists.
fn read_history(path: &Path) -> Result<Option<DecodedHistory>, PaletteHistoryError> {
    let bytes = match read_at_most(path, PaletteHistoryFile::MAX_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return Err(PaletteHistoryError::TooLarge {
                path: path.to_path_buf(),
            });
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(path, error)),
    };
    let text = String::from_utf8(bytes).map_err(|_not_utf8| PaletteHistoryError::InvalidUtf8 {
        path: path.to_path_buf(),
    })?;
    let decoded = History::decode(&text).map_err(|error| PaletteHistoryError::Format {
        path: path.to_path_buf(),
        error,
    })?;
    Ok(Some(decoded))
}

const fn row_kind_storable(kind: RowKind) -> bool {
    match kind {
        RowKind::Command
        | RowKind::Symbol
        | RowKind::Add
        | RowKind::Setting
        | RowKind::Workspace => true,
        RowKind::Intent
        | RowKind::AllSources
        | RowKind::Provider
        | RowKind::ProviderSearch
        | RowKind::ProviderProblem
        | RowKind::Ask
        | RowKind::Trust
        | RowKind::Scope => false,
    }
}

fn io_error(path: &Path, error: io::Error) -> PaletteHistoryError {
    PaletteHistoryError::Io {
        path: path.to_path_buf(),
        error,
    }
}

impl fmt::Display for PaletteHistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Both { history, symbols } => write!(f, "{history}; {symbols}"),
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::TooLarge { path } => write!(
                f,
                "{} is larger than palette history can be ({} bytes)",
                path.display(),
                PaletteHistoryFile::MAX_BYTES
            ),
            Self::InvalidUtf8 { path } => write!(f, "{} isn't UTF-8", path.display()),
            Self::Format { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for PaletteHistoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Both { history, .. } => Some(history),
            Self::Io { error, .. } => Some(error),
            Self::Format { error, .. } => Some(error),
            Self::TooLarge { .. } | Self::InvalidUtf8 { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests;
