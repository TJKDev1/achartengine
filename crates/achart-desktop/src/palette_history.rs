//! The command palette's history file beside `preferences.toml`, and its app setting (ADR 0075).
//!
//! The file lives in the app's data folder and is never part of a workspace, since a workspace may
//! be shared. It holds at most [`MAX_HISTORY_ENTRIES`](achart_palette::MAX_HISTORY_ENTRIES) row
//! ids with their use count and last-used timestamp, oldest first out, encoded by
//! [`achart_palette::History`], and stores no query text, no provider rows and no sensitive
//! commands.
//!
//! An app puts [`PALETTE_HISTORY`] (or [`palette_history_field`]) in its settings schema so the
//! user can turn history off in [`Preferences`](crate::Preferences), applies the setting with
//! [`PaletteHistoryFile::apply_settings`], clears the file with [`PaletteHistoryFile::clear`], and
//! opens with [`PaletteHistoryFile::safe_mode`] in safe mode so nothing is read or written.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use achart_abi::Settings;
use achart_core::Timestamp;
use achart_host::settings_schema::{StaticField, StaticGroup};
use achart_palette::{
    DecodedHistory, History, HistoryError, HistoryWarning, PaletteRow, RowId, RowKind, Sensitivity,
};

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
            safe_mode: true,
        }
    }

    /// The file the palette history is kept in.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The in-memory [`History`], for ranking and Recent rows in `achart-palette`.
    #[must_use]
    pub fn history(&self) -> &History {
        &self.history
    }

    /// Problems reported when [`open`](Self::open) read the file, until the next save or clear.
    ///
    /// Includes skipped body lines (`line > 0`) and overflow eviction when the file held more
    /// than [`MAX_HISTORY_ENTRIES`](achart_palette::MAX_HISTORY_ENTRIES) entries (`line == 0`).
    #[must_use]
    pub fn warnings(&self) -> &[HistoryWarning] {
        &self.warnings
    }

    /// Whether history recording and frecency ranking are currently on.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.history.is_enabled()
    }

    /// Whether this handle was opened in safe mode.
    #[must_use]
    pub const fn is_safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// Turns history recording and frecency ranking on or off without removing existing entries.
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
        let mut next = self.history.clone();
        if !next.record(id, sensitivity, now) {
            return Ok(false);
        }
        self.save_history(&next)?;
        self.history = next;
        self.warnings.clear();
        Ok(true)
    }

    /// Records a pick of `row` at `now` and saves atomically, returning whether the history
    /// changed.
    ///
    /// Skips sensitive rows and non-storable row kinds (intents, `palette.search` provider rows,
    /// Ask rows and trust rows) without touching disk.
    ///
    /// # Errors
    ///
    /// As [`record`](Self::record). Both disk and memory stay unchanged on error.
    pub fn record_row(
        &mut self,
        row: &PaletteRow,
        now: Timestamp,
    ) -> Result<bool, PaletteHistoryError> {
        if !row_kind_storable(row.kind) {
            return Ok(false);
        }
        let sensitivity = if row.sensitive {
            Sensitivity::Sensitive
        } else {
            Sensitivity::Normal
        };
        self.record(&row.id, sensitivity, now)
    }

    /// Removes one entry by `id` and saves atomically, returning whether it was present.
    ///
    /// Does not touch disk when `id` isn't present or in safe mode.
    ///
    /// # Errors
    ///
    /// As [`record`](Self::record). Both disk and memory stay unchanged on error.
    pub fn remove(&mut self, id: &RowId) -> Result<bool, PaletteHistoryError> {
        let mut next = self.history.clone();
        if !next.remove(id) {
            return Ok(false);
        }
        self.save_history(&next)?;
        self.history = next;
        self.warnings.clear();
        Ok(true)
    }

    /// Removes all entries belonging to `plugin` and saves atomically, returning whether any entry
    /// was removed.
    ///
    /// Does not touch disk when no entries belong to `plugin` or in safe mode.
    ///
    /// # Errors
    ///
    /// As [`record`](Self::record). Both disk and memory stay unchanged on error.
    pub fn remove_plugin(&mut self, plugin: &str) -> Result<bool, PaletteHistoryError> {
        let mut next = self.history.clone();
        next.remove_plugin(plugin);
        if next.len() == self.history.len() {
            return Ok(false);
        }
        self.save_history(&next)?;
        self.history = next;
        self.warnings.clear();
        Ok(true)
    }

    /// Clears all entries in memory and removes the history file from disk.
    ///
    /// Succeeds when no file exists on disk, and removes unreadable, corrupt or
    /// unsupported-version files so a user can reset history explicitly. In safe mode this does
    /// nothing and leaves any file on disk untouched.
    ///
    /// # Errors
    ///
    /// [`PaletteHistoryError::Io`] if the file exists and can't be removed. Nothing in memory
    /// changes on error.
    pub fn clear(&mut self) -> Result<(), PaletteHistoryError> {
        if self.safe_mode {
            return Ok(());
        }
        match fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(&self.path, error)),
        }
        self.history.clear();
        self.warnings.clear();
        Ok(())
    }

    fn save_history(&self, history: &History) -> Result<(), PaletteHistoryError> {
        let encoded = history.encode();
        if !u64::try_from(encoded.len()).is_ok_and(|length| length <= Self::MAX_BYTES) {
            return Err(PaletteHistoryError::TooLarge {
                path: self.path.clone(),
            });
        }
        // Refuse to overwrite an unreadable, oversized, non-UTF-8, corrupt-header or newer file.
        let _existing = read_history(&self.path)?;
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder).map_err(|error| io_error(folder, error))?;
        }
        replace_unique(&self.path, encoded.as_bytes())
            .map_err(|(path, error)| PaletteHistoryError::Io { path, error })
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
            Self::Io { error, .. } => Some(error),
            Self::Format { error, .. } => Some(error),
            Self::TooLarge { .. } | Self::InvalidUtf8 { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests;
