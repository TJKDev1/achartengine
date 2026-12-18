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
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use achart_abi::{Setting, Settings};
use achart_host::manifest::valid_id;
use achart_host::settings_schema::{InvalidSetting, InvalidSettings, Problem, SettingsSchema};
use achart_host::{Chord, SettingsForm};

use crate::keymap::{KeyOverrides, Owner, chord_from_text, chord_text};
use crate::storage::write_synced;

/// The user's preferences, read from a file and written back to it, whole, on each change.
///
/// A write goes to a file beside it, which is flushed to disk and renamed over the old one, as
/// [`FileStorage`](crate::FileStorage) writes a store, so a crash leaves the old preferences or
/// the new ones. The file is text an editor can open; [ADR 0056] describes it.
///
/// [ADR 0056]: https://github.com/TJKDev1/achartengine/blob/main/docs/adr/0056-keymap-and-preferences.md
#[derive(Clone, Debug, PartialEq)]
pub struct Preferences {
    path: PathBuf,
    values: Values,
    /// The lines of the file that didn't read when it was opened, until the next save.
    damaged: Vec<DamagedLine>,
}

/// A line of the preferences file that didn't read, which [`Preferences::open`] left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamagedLine {
    /// The line, counting from 1.
    pub line: usize,
    /// What the line should have been.
    pub expected: &'static str,
}

/// What the file holds.
#[derive(Clone, Debug, Default, PartialEq)]
struct Values {
    app: Settings,
    /// Each plugin's, by id. A plugin with no settings saved isn't listed.
    plugins: BTreeMap<String, Settings>,
    keys: KeyOverrides,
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
    /// the user can look at it; an app that carries on uses [`empty`](Self::empty), whose first
    /// save replaces it.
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

    /// No preferences, kept in the file at `path` from the first change on. The file isn't
    /// read.
    #[must_use]
    pub fn empty(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            values: Values::default(),
            damaged: Vec::new(),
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
    /// [`PreferencesError::Invalid`] if they don't pass `schema`'s check, and
    /// [`PreferencesError::Io`] if the file can't be written. Either way nothing changes.
    pub fn set_app(
        &mut self,
        schema: &SettingsSchema,
        settings: Settings,
    ) -> Result<(), PreferencesError> {
        schema.check(&settings).map_err(PreferencesError::Invalid)?;
        let others = self
            .values
            .app
            .iter()
            .filter(|(name, _)| schema.field(name).is_none());
        let app = others.fold(settings, |app, (name, value)| app.with(name, value.clone()));
        let mut values = self.values.clone();
        values.app = app;
        self.save(values)
    }

    /// Saves `value` as the app's setting `name`, a field of `schema`, and leaves every other
    /// saved setting as it is. A value equal to the field's default is saved too: the user set
    /// it. [`reset_app_value`](Self::reset_app_value) takes it out again. Nothing is written if
    /// the same value is saved already.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::Invalid`] if `schema` has no field `name` or the value doesn't fit
    /// it, and [`PreferencesError::Io`] if the file can't be written. Either way nothing
    /// changes.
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
        if self.values.app.get(name) == Some(&value) {
            return Ok(());
        }
        let app = self.values.app.clone().with(name, value);
        let mut values = self.values.clone();
        values.app = app;
        self.save(values)
    }

    /// Takes the app's setting `name` out of the file, so its field's default applies again.
    /// `name` needn't be a field of any schema, so a setting the app no longer has can go too.
    /// Nothing is written if it wasn't saved.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::Io`] if the file can't be written. Nothing changes then.
    pub fn reset_app_value(&mut self, name: &str) -> Result<(), PreferencesError> {
        self.reset_app_values(&[name])
    }

    /// Takes every app setting in `names` out of the file in one save, writing nothing if none
    /// was saved.
    pub(crate) fn reset_app_values(&mut self, names: &[&str]) -> Result<(), PreferencesError> {
        if names.iter().all(|name| self.values.app.get(name).is_none()) {
            return Ok(());
        }
        let app = self
            .values
            .app
            .iter()
            .filter(|&(saved, _)| !names.contains(&saved))
            .fold(Settings::new(), |kept, (saved, value)| {
                kept.with(saved, value.clone())
            });
        let mut values = self.values.clone();
        values.app = app;
        self.save(values)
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
        let mut values = self.values.clone();
        values.plugins.insert(plugin.into(), settings);
        self.save(values)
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
    /// isn't an id, and [`PreferencesError::Io`] if the file can't be written. Either way
    /// nothing changes.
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
        let mut values = self.values.clone();
        values.keys = keys;
        self.save(values)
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

    /// Writes `values` to the file and keeps them, or keeps the old ones if the write fails.
    fn save(&mut self, values: Values) -> Result<(), PreferencesError> {
        let io_error = |path: &Path| {
            let path = path.to_path_buf();
            move |error| PreferencesError::Io { path, error }
        };
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder).map_err(io_error(folder))?;
        }
        let mut partial = self.path.clone().into_os_string();
        partial.push(".partial");
        let partial = PathBuf::from(partial);
        write_synced(&partial, file::write(&values).as_bytes()).map_err(io_error(&partial))?;
        fs::rename(&partial, &self.path).map_err(io_error(&self.path))?;
        self.values = values;
        self.damaged.clear();
        Ok(())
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
