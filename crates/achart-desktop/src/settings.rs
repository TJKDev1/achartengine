//! The user's preferences: the app's settings, each plugin's, and their changes to the
//! keybindings, kept in one file (ADR 0056).
//!
//! The app describes its settings with a [`SettingsSchema`], as a plugin does (ADR 0040), and a
//! plugin's schema comes from its module. [`Preferences::pages`] lists the app's form next to
//! each plugin's, which a settings screen draws with its own widgets. A setting no page shows,
//! such as a list of plugin ids, goes in a schema of its own: the app reads and writes it with
//! [`app`](Preferences::app) and [`set_app_value`](Preferences::set_app_value) and never passes
//! that schema to `pages`, so a screen can't show the raw ids. A plugin's preferences are the
//! settings each new node of it starts with: a node keeps its own settings in its description,
//! which a workspace saves.

mod file;

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use achart_abi::{Setting, Settings};
use achart_host::manifest::valid_id;
use achart_host::settings_schema::{InvalidSetting, InvalidSettings, Problem, SettingsSchema};
use achart_host::{Chord, SettingsForm};

use crate::keymap::{KeyOverrides, Owner, chord_from_text, chord_text};

/// The user's preferences, read from a file and written back to it on each change.
///
/// A write goes to a unique file beside it (`<name>.<pid>.<n>.partial`), which is flushed to
/// disk and renamed over the old one, so a crash leaves the old preferences or the new ones
/// and two processes don't share one temporary file. Before a save, the file is read again if
/// it changed on disk since it was opened or last saved, so hand edits outside this handle are
/// kept. The file is text an editor can open; [ADR 0056] describes it.
///
/// [ADR 0056]: https://github.com/TJKDev1/achartengine/blob/main/docs/adr/0056-keymap-and-preferences.md
#[derive(Clone)]
pub struct Preferences {
    path: PathBuf,
    values: Values,
    /// The lines of the file that didn't read when it was opened, until the next save.
    damaged: Vec<DamagedLine>,
    /// The raw bytes last read from or written to `path`, or `None` if no file was there.
    on_disk: Option<Vec<u8>>,
}

impl PartialEq for Preferences {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.values == other.values && self.damaged == other.damaged
    }
}

impl fmt::Debug for Preferences {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Preferences")
            .field("path", &self.path)
            .field("values", &self.values)
            .field("damaged", &self.damaged)
            .finish_non_exhaustive()
    }
}

/// A line of the preferences file that didn't read, which [`Preferences::open`] left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamagedLine {
    /// The line, counting from 1.
    pub line: usize,
    /// What the line should have been.
    pub expected: &'static str,
}

/// The form for the app's settings or a plugin's, from [`Preferences::pages`].
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsPage<'a> {
    /// Whose settings they are.
    pub owner: Owner,
    /// The form, with the saved values and the defaults for the rest.
    pub form: SettingsForm<'a>,
}

/// Why preferences couldn't be read or saved.
#[derive(Debug)]
pub enum PreferencesError {
    /// The file couldn't be read or written.
    Io {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        error: io::Error,
    },
    /// The file's version line names a layout other than this app's, perhaps one a newer app
    /// wrote, so none of it was read.
    Version {
        /// The file.
        path: PathBuf,
        /// The version line.
        line: usize,
    },
    /// The file is larger than [`Preferences::MAX_BYTES`], so it wasn't read.
    TooLarge {
        /// The file.
        path: PathBuf,
    },
    /// The settings don't fit their schema, so they weren't saved.
    Invalid(InvalidSettings),
    /// A chord the file can't hold, such as one of an upper-case letter, so the keys weren't
    /// saved.
    InvalidChord(Chord),
    /// A plugin or command id that isn't an id (ADR 0052), so nothing was saved.
    InvalidId(String),
}

impl Preferences {
    /// The most bytes the file may hold: 1 MiB. Preferences written by hand take a few
    /// kilobytes, and the limit keeps a wrong file, such as a log, from filling memory.
    pub const MAX_BYTES: u64 = 1 << 20;

    /// The preferences in the file at `path`, or none if there's no file yet.
    ///
    /// A line that doesn't read, such as one with a typo, is left out and listed by
    /// [`damaged_lines`](Self::damaged_lines), and the rest of the file is read. An app shows
    /// the list to the user, since the next save writes the file without those lines.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::Io`] if the file exists and can't be read,
    /// [`PreferencesError::TooLarge`] if it's larger than [`MAX_BYTES`](Self::MAX_BYTES), and
    /// [`PreferencesError::Version`] if it's of another layout. The file is left as it is, so
    /// the user can look at it; an app that carries on uses [`empty`](Self::empty).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, PreferencesError> {
        let path = path.into();
        let bytes = match read_at_most(&path, Self::MAX_BYTES) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Err(PreferencesError::TooLarge { path }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::empty(path)),
            Err(error) => return Err(PreferencesError::Io { path, error }),
        };
        match file::parse(&bytes) {
            Ok(parsed) => Ok(Self {
                path,
                values: parsed.values,
                damaged: parsed.damaged,
                on_disk: Some(bytes),
            }),
            Err(damage) => Err(PreferencesError::Version {
                path,
                line: damage.line,
            }),
        }
    }

    /// The lines of the file that didn't read when [`open`](Self::open) read it, until the
    /// next save rewrites the file without them.
    #[must_use]
    pub fn damaged_lines(&self) -> &[DamagedLine] {
        &self.damaged
    }

    /// No preferences in memory yet, tied to `path` without reading it.
    ///
    /// Saving checks `path` first: if a valid `version = 1` file exists there, the edit merges on
    /// top of it; if the file is unreadable, damaged, oversized or another version, the save
    /// fails and leaves the file alone.
    #[must_use]
    pub fn empty(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            values: Values::default(),
            damaged: Vec::new(),
            on_disk: None,
        }
    }

    /// The file the preferences are kept in.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The app's settings for its `schema`: each saved one that still fits its field, and the
    /// default for the rest. The result always passes [`SettingsSchema::check`].
    #[must_use]
    pub fn app(&self, schema: &SettingsSchema) -> Settings {
        resolve(schema, &self.values.app, None)
    }

    /// The settings a new node of `plugin` starts with, for the plugin's `schema`, as
    /// [`app`](Self::app) gives the app's.
    #[must_use]
    pub fn plugin(&self, plugin: &str, schema: &SettingsSchema) -> Settings {
        let saved = self.values.plugins.get(plugin);
        resolve(schema, saved.unwrap_or(&Settings::new()), Some(plugin))
    }

    /// Saves `settings` as the app's settings for `schema`. It writes every field it's given,
    /// defaults included, so the file holds them from then on; a settings screen that saves
    /// each change as the user makes it calls [`set_app_value`](Self::set_app_value) for it
    /// instead. The saved settings of fields outside `schema` stay, such as those of another of
    /// the app's schemas or of a newer version of the app.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::Invalid`] if they don't pass `schema`'s check,
    /// [`PreferencesError::Io`] if the file can't be read or written or changed into one with
    /// damaged lines, and [`PreferencesError::Version`] or [`PreferencesError::TooLarge`] if it
    /// changed on disk into an unreadable layout or size. Nothing changes on error.
    pub fn set_app(
        &mut self,
        schema: &SettingsSchema,
        settings: Settings,
    ) -> Result<(), PreferencesError> {
        schema.check(&settings).map_err(PreferencesError::Invalid)?;
        self.update(|values| {
            let others = values
                .app
                .iter()
                .filter(|(name, _)| schema.field(name).is_none());
            values.app = others.fold(settings, |app, (name, value)| app.with(name, value.clone()));
            true
        })
    }

    /// Saves `value` as the app's setting `name`, a field of `schema`, and leaves every other
    /// saved setting as it is. A value equal to the field's default is saved too: the user set
    /// it. [`reset_app_value`](Self::reset_app_value) takes it out again. Nothing is written if
    /// the same value is saved already.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::Invalid`] if `schema` has no field `name` or the value doesn't fit
    /// it, [`PreferencesError::Io`] if the file can't be read or written or changed into one
    /// with damaged lines, and [`PreferencesError::Version`] or [`PreferencesError::TooLarge`]
    /// if it changed on disk into an unreadable layout or size. Nothing changes on error.
    pub fn set_app_value(
        &mut self,
        schema: &SettingsSchema,
        name: &str,
        value: impl Into<Setting>,
    ) -> Result<(), PreferencesError> {
        let value = value.into();
        schema
            .field(name)
            .ok_or(Problem::Unknown)
            .and_then(|field| field.check(Some(&value)))
            .map_err(|problem| invalid(name, problem))?;
        self.update(|values| {
            if values.app.get(name) == Some(&value) {
                return false;
            }
            values.app = std::mem::take(&mut values.app).with(name, value);
            true
        })
    }

    /// Takes the app's setting `name` out of the file, so its field's default applies again.
    /// `name` needn't be a field of any schema, so a setting the app no longer has can go too.
    /// Nothing is written if it wasn't saved.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::Io`] if the file can't be read or written or changed into one with
    /// damaged lines, and [`PreferencesError::Version`] or [`PreferencesError::TooLarge`] if it
    /// changed on disk into an unreadable layout or size. Nothing changes then.
    pub fn reset_app_value(&mut self, name: &str) -> Result<(), PreferencesError> {
        self.reset_app_values(&[name])
    }

    /// Takes every app setting in `names` out of the file in one save, writing nothing if none
    /// was saved.
    pub(crate) fn reset_app_values(&mut self, names: &[&str]) -> Result<(), PreferencesError> {
        self.update(|values| {
            if names.iter().all(|name| values.app.get(name).is_none()) {
                return false;
            }
            values.app = values
                .app
                .iter()
                .filter(|&(saved, _)| !names.contains(&saved))
                .fold(Settings::new(), |kept, (saved, value)| {
                    kept.with(saved, value.clone())
                });
            true
        })
    }

    /// Saves `settings` as those new nodes of `plugin` start with.
    ///
    /// # Errors
    ///
    /// As [`set_app`](Self::set_app), and [`PreferencesError::InvalidId`] if `plugin` isn't a
    /// plugin id.
    pub fn set_plugin(
        &mut self,
        plugin: &str,
        schema: &SettingsSchema,
        settings: Settings,
    ) -> Result<(), PreferencesError> {
        check_id(plugin)?;
        schema
            .check_for(&settings, Some(plugin))
            .map_err(PreferencesError::Invalid)?;
        self.update(|values| {
            values.plugins.insert(plugin.into(), settings);
            true
        })
    }

    /// Sets each of `fields` in `plugin`'s section, or takes it out with `None`, in one save,
    /// and returns what changed: each field whose value differs, with its value before. Fields
    /// left out stay as they are. Nothing is written if nothing changes.
    ///
    /// # Errors
    ///
    /// As [`set_plugin`](Self::set_plugin), checking each value against its field of `schema`.
    pub(crate) fn set_plugin_fields(
        &mut self,
        plugin: &str,
        schema: &SettingsSchema,
        fields: &[(&str, Option<Setting>)],
    ) -> Result<Vec<FieldChange>, PreferencesError> {
        check_plugin_fields(plugin, schema, fields)?;
        let mut changes = Vec::new();
        self.update(|values| {
            let section = values.plugins.entry(plugin.into()).or_default();
            for (field, after) in fields {
                let before = section.get(field).cloned();
                if before == *after {
                    continue;
                }
                *section = with_field(section, field, after.clone());
                changes.push(FieldChange {
                    plugin: plugin.into(),
                    field: (*field).into(),
                    before,
                    after: after.clone(),
                });
            }
            if section.is_empty() {
                values.plugins.remove(plugin);
            }
            !changes.is_empty()
        })?;
        Ok(changes)
    }

    /// Takes each of `fields`, a plugin and one of its fields, out of the file, in one save
    /// across every plugin, and returns what changed: each field the file held, with its value
    /// before. Nothing is written if the file holds none of them.
    ///
    /// # Errors
    ///
    /// As [`set_plugin`](Self::set_plugin) for the file. Nothing changes then.
    pub(crate) fn remove_plugin_fields(
        &mut self,
        fields: &[(String, String)],
    ) -> Result<Vec<FieldChange>, PreferencesError> {
        let mut changes = Vec::new();
        self.update(|values| {
            for (plugin, field) in fields {
                let Some(section) = values.plugins.get_mut(plugin) else {
                    continue;
                };
                let Some(before) = section.get(field).cloned() else {
                    continue;
                };
                *section = with_field(section, field, None);
                if section.is_empty() {
                    values.plugins.remove(plugin);
                }
                changes.push(FieldChange {
                    plugin: plugin.clone(),
                    field: field.clone(),
                    before: Some(before),
                    after: None,
                });
            }
            !changes.is_empty()
        })?;
        Ok(changes)
    }

    /// Makes each of `changes` whose field still holds its value before, in one save. A field
    /// that holds something else, such as a value set in another window since, is left as it
    /// is. An undo passes each change's [`inverse`](FieldChange::inverse).
    ///
    /// # Errors
    ///
    /// As [`set_plugin`](Self::set_plugin) for the file. Nothing changes then.
    pub(crate) fn make_changes(&mut self, changes: &[FieldChange]) -> Result<(), PreferencesError> {
        self.update(|values| {
            let mut write = false;
            for change in changes {
                let section = values.plugins.entry(change.plugin.clone()).or_default();
                if section.get(&change.field) == change.before.as_ref() {
                    *section = with_field(section, &change.field, change.after.clone());
                    write |= change.before != change.after;
                }
                if section.is_empty() {
                    values.plugins.remove(&change.plugin);
                }
            }
            write
        })
    }

    /// The user's changes to the keybindings, for [`Keymap::new`](crate::Keymap::new).
    #[must_use]
    pub fn keys(&self) -> &KeyOverrides {
        &self.values.keys
    }

    /// Saves `keys` as the user's changes to the keybindings.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::InvalidChord`] if a chord isn't one [`chord_from_text`] reads back,
    /// [`PreferencesError::InvalidId`] if a command names a plugin or command by something that
    /// isn't an id, [`PreferencesError::Io`] if the file can't be read or written or changed
    /// into one with damaged lines, and [`PreferencesError::Version`] or
    /// [`PreferencesError::TooLarge`] if it changed on disk into an unreadable layout or size.
    /// Nothing changes on error.
    pub fn set_keys(&mut self, keys: KeyOverrides) -> Result<(), PreferencesError> {
        for change in keys.iter() {
            if chord_from_text(&chord_text(&change.chord)).as_ref() != Some(&change.chord) {
                return Err(PreferencesError::InvalidChord(change.chord.clone()));
            }
            if let Some(command) = &change.command {
                if let Owner::Plugin(plugin) = &command.owner {
                    check_id(plugin)?;
                }
                check_id(&command.command)?;
            }
        }
        self.update(|values| {
            values.keys = keys;
            true
        })
    }

    /// The forms of a settings screen: the app's, for its `app` schema, then one for each
    /// plugin in `plugins`, by id in byte order. Each shows the values
    /// [`app`](Self::app) and [`plugin`](Self::plugin) give.
    pub fn pages<'a>(
        &self,
        app: &'a SettingsSchema,
        plugins: impl IntoIterator<Item = (&'a str, &'a SettingsSchema)>,
    ) -> Vec<SettingsPage<'a>> {
        let mut plugins: Vec<_> = plugins.into_iter().collect();
        plugins.sort_by_key(|&(plugin, _)| plugin);
        let app_page = SettingsPage {
            owner: Owner::App,
            form: SettingsForm::new(app, &self.app(app), None),
        };
        let plugin_pages = plugins.into_iter().map(|(plugin, schema)| SettingsPage {
            owner: Owner::Plugin(plugin.into()),
            form: SettingsForm::new_for(schema, &self.plugin(plugin, schema), None, Some(plugin)),
        });
        core::iter::once(app_page).chain(plugin_pages).collect()
    }

    /// Checks whether the file on disk changed since the last read or save, applies `edit` to
    /// the current values, and writes the result when `edit` returns `true`.
    fn update(&mut self, edit: impl FnOnce(&mut Values) -> bool) -> Result<(), PreferencesError> {
        match self.check_disk()? {
            DiskState::Unchanged => {
                let mut values = self.values.clone();
                if edit(&mut values) {
                    self.write_values(values)?;
                }
                Ok(())
            }
            DiskState::Changed { mut values, bytes } => {
                if edit(&mut values) {
                    return self.write_values(values);
                }
                self.values = values;
                self.on_disk = bytes;
                self.damaged.clear();
                Ok(())
            }
        }
    }

    /// Re-reads the file if its bytes differ from `self.on_disk`. A file that changed into one
    /// with another version, past [`MAX_BYTES`](Self::MAX_BYTES) or with damaged lines is
    /// refused so a save never wipes out a hand edit the user hasn't finished fixing.
    fn check_disk(&self) -> Result<DiskState, PreferencesError> {
        let bytes = match read_at_most(&self.path, Self::MAX_BYTES) {
            Ok(Some(bytes)) => Some(bytes),
            Ok(None) => {
                return Err(PreferencesError::TooLarge {
                    path: self.path.clone(),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(&self.path, error)),
        };
        if bytes == self.on_disk {
            return Ok(DiskState::Unchanged);
        }
        let values = match &bytes {
            None => Values::default(),
            Some(raw) => parse_clean(&self.path, raw)?,
        };
        Ok(DiskState::Changed { values, bytes })
    }

    /// Writes `values` to the file and keeps them, or keeps the old ones if the write fails.
    fn write_values(&mut self, values: Values) -> Result<(), PreferencesError> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder).map_err(|error| io_error(folder, error))?;
        }
        let bytes = file::write(&values).into_bytes();
        replace_file(&self.path, &bytes)?;
        self.values = values;
        self.on_disk = Some(bytes);
        self.damaged.clear();
        Ok(())
    }
}

/// One field of a plugin's section of the preferences file, before and after an edit. `None`
/// is a field the section doesn't hold, so new nodes take the plugin's default.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FieldChange {
    /// The plugin whose section it is.
    pub plugin: String,
    /// The field.
    pub field: String,
    /// Its value before the edit.
    pub before: Option<Setting>,
    /// Its value after the edit.
    pub after: Option<Setting>,
}

impl FieldChange {
    /// The change that takes this one back.
    pub(crate) fn inverse(&self) -> Self {
        Self {
            before: self.after.clone(),
            after: self.before.clone(),
            ..self.clone()
        }
    }
}

/// Checks that `plugin` is an id and that each value of `fields` fits its field of `schema`.
pub(crate) fn check_plugin_fields(
    plugin: &str,
    schema: &SettingsSchema,
    fields: &[(&str, Option<Setting>)],
) -> Result<(), PreferencesError> {
    check_id(plugin)?;
    for (name, value) in fields {
        let Some(value) = value else {
            continue;
        };
        schema
            .field(name)
            .ok_or(Problem::Unknown)
            .and_then(|field| field.check_for(Some(value), Some(plugin)))
            .map_err(|problem| invalid(name, problem))?;
    }
    Ok(())
}

/// `settings` with `field` set to `value`, or without it for `None`.
pub(crate) fn with_field(settings: &Settings, field: &str, value: Option<Setting>) -> Settings {
    match value {
        Some(value) => settings.clone().with(field, value),
        None => settings
            .iter()
            .filter(|&(name, _)| name != field)
            .fold(Settings::new(), |kept, (name, value)| {
                kept.with(name, value.clone())
            }),
    }
}

/// What the file holds.
#[derive(Clone, Debug, Default, PartialEq)]
struct Values {
    app: Settings,
    /// Each plugin's, by id. A plugin with no settings saved isn't listed.
    plugins: BTreeMap<String, Settings>,
    keys: KeyOverrides,
}

/// What is on disk at the start of a save, compared with what this handle last saw.
enum DiskState {
    /// The file on disk still matches what this handle last read or wrote.
    Unchanged,
    /// The file was created, edited or removed outside this handle.
    Changed {
        values: Values,
        bytes: Option<Vec<u8>>,
    },
}

/// Parses `bytes` and refuses any damaged line, so a save never drops an edited file's lines.
fn parse_clean(path: &Path, bytes: &[u8]) -> Result<Values, PreferencesError> {
    let parsed = file::parse(bytes).map_err(|damage| PreferencesError::Version {
        path: path.to_path_buf(),
        line: damage.line,
    })?;
    if let Some(&first) = parsed.damaged.first() {
        return Err(io_error(
            path,
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("line {}: expected {}", first.line, first.expected),
            ),
        ));
    }
    Ok(parsed.values)
}

/// Writes `bytes` to a unique temporary file beside `path`, flushes it to disk and renames it
/// over `path`. Removes the temporary file if writing, flushing or renaming fails.
fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), PreferencesError> {
    replace_unique(path, bytes).map_err(|(path, error)| io_error(&path, error))
}

/// Writes `bytes` to a unique temporary file beside `path`, flushes it to disk and renames it
/// over `path`. Removes the temporary file if writing, flushing or renaming fails, returning the
/// path that failed and the I/O error.
pub(crate) fn replace_unique(path: &Path, bytes: &[u8]) -> Result<(), (PathBuf, io::Error)> {
    let (partial, file) = create_partial_io(path, std::process::id(), || {
        NEXT_PARTIAL.fetch_add(1, Ordering::Relaxed)
    })?;
    let written = write_and_sync(file, bytes)
        .map_err(|error| (partial.clone(), error))
        .and_then(|()| fs::rename(&partial, path).map_err(|error| (path.to_path_buf(), error)));
    if written.is_err() {
        // The write or rename already failed; that error says more than cleaning up.
        let _ignored = fs::remove_file(&partial);
    }
    written
}

/// Writes `bytes` to `file`, waits until they're on disk, and closes it so Windows can rename
/// or remove the file.
fn write_and_sync(mut file: File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

/// Gives each save a temporary file name of its own within this process.
static NEXT_PARTIAL: AtomicU64 = AtomicU64::new(0);

/// How many sequence numbers a save tries if stale temporary files are already on disk.
const MAX_PARTIAL_ATTEMPTS: usize = 64;

/// Creates a brand-new temporary file beside `path` using this process's id and a fresh
/// sequence number.
#[cfg(test)]
fn create_partial(path: &Path) -> Result<(PathBuf, File), PreferencesError> {
    create_partial_with(path, std::process::id(), || {
        NEXT_PARTIAL.fetch_add(1, Ordering::Relaxed)
    })
}

/// Creates `<path>.<pid>.<n>.partial` with `create_new`, advancing `next_seq` if a stale file
/// with that name is already on disk.
#[cfg(test)]
fn create_partial_with(
    path: &Path,
    pid: u32,
    next_seq: impl FnMut() -> u64,
) -> Result<(PathBuf, File), PreferencesError> {
    create_partial_io(path, pid, next_seq).map_err(|(path, error)| io_error(&path, error))
}

/// Creates `<path>.<pid>.<n>.partial` with `create_new`, advancing `next_seq` if a stale file
/// with that name is already on disk.
fn create_partial_io(
    path: &Path,
    pid: u32,
    mut next_seq: impl FnMut() -> u64,
) -> Result<(PathBuf, File), (PathBuf, io::Error)> {
    for _ in 0..MAX_PARTIAL_ATTEMPTS {
        let partial = partial_path(path, pid, next_seq());
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)
        {
            Ok(file) => return Ok((partial, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err((partial, error)),
        }
    }
    Err((
        path.to_path_buf(),
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "couldn't pick an unused temporary file name",
        ),
    ))
}

/// `<path>.<pid>.<seq>.partial`.
fn partial_path(path: &Path, pid: u32, seq: u64) -> PathBuf {
    let mut partial = path.as_os_str().to_owned();
    partial.push(format!(".{pid}.{seq}.partial"));
    PathBuf::from(partial)
}

fn io_error(path: &Path, error: io::Error) -> PreferencesError {
    PreferencesError::Io {
        path: path.to_path_buf(),
        error,
    }
}

/// The bytes of the file at `path`, or `None` if it holds more than `limit`.
pub(crate) fn read_at_most(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let within = u64::try_from(bytes.len()).is_ok_and(|length| length <= limit);
    Ok(within.then_some(bytes))
}

/// `Ok` if `id` is a plugin or command id, which the file's `[keys]` and headers can hold.
fn check_id(id: &str) -> Result<(), PreferencesError> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(PreferencesError::InvalidId(id.into()))
    }
}

/// The error for the app's setting `name`, which has `problem`.
fn invalid(name: &str, problem: Problem) -> PreferencesError {
    PreferencesError::Invalid(InvalidSettings {
        invalid: vec![InvalidSetting {
            name: name.into(),
            problem,
        }],
    })
}

/// `saved` for `schema`: each setting that fits its field, and the field's default where the
/// setting is missing or doesn't fit, as when a newer plugin narrowed a range. Settings the
/// schema has no field for are dropped.
fn resolve(schema: &SettingsSchema, saved: &Settings, plugin: Option<&str>) -> Settings {
    schema.fields().fold(Settings::new(), |settings, field| {
        let value = saved
            .get(&field.name)
            .filter(|value| field.check_for(Some(value), plugin).is_ok())
            .cloned()
            .unwrap_or_else(|| field.default_value());
        settings.with(field.name.as_str(), value)
    })
}

impl fmt::Display for PreferencesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Version { path, line } => write!(
                f,
                "{} line {line}: expected `version = 1`, so another version of the app wrote it",
                path.display()
            ),
            Self::TooLarge { path } => write!(
                f,
                "{} is larger than preferences can be ({} bytes)",
                path.display(),
                Preferences::MAX_BYTES
            ),
            Self::Invalid(invalid) => write!(f, "{invalid}"),
            Self::InvalidChord(chord) => {
                write!(f, "the preferences can't hold the chord {chord:?}")
            }
            Self::InvalidId(id) => write!(f, "{id:?} isn't a plugin or command id"),
        }
    }
}

impl std::error::Error for PreferencesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Invalid(invalid) => Some(invalid),
            Self::Version { .. }
            | Self::TooLarge { .. }
            | Self::InvalidChord(_)
            | Self::InvalidId(_) => None,
        }
    }
}

#[cfg(test)]
mod tests;
