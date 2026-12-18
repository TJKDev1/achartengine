//! A node's or a series' settings (ADR 0008): named values, and the schema a plugin or a
//! series declares for them (ADR 0040).
//!
//! The types live here, below `achart-abi` and `achart-series`, so a native series can declare
//! its schema and read its settings without the ABI's encoding (ADR 0073). `achart-abi`
//! encodes and decodes both.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

mod schema;

pub use schema::{
    GroupRole, Importance, LineStyle, OutOfRange, Slider, StaticChoice, StaticField,
    StaticFieldKind, StaticGroup, StaticPreset, StaticRename, StaticSettingsSchema, StaticSlider,
    StaticStep, StaticTransform, StaticValue, StaticValuePair, StaticWhen,
};

/// A node's settings, such as `{"column": "close", "period": 20}` for an SMA.
///
/// Each name, a `str`, has a value that is a `bool`, an integer, an `f64` or a `str`. The graph
/// keeps settings as bytes it doesn't read; `achart-abi` encodes them as a MessagePack map with
/// the names in byte order, so the same settings always encode to the same bytes.
///
/// The host sends the encoded settings in Init, and a plugin built with `achart-sdk` gets them
/// decoded. A native series reads them too (ADR 0073). The getters, such as [`Settings::int`],
/// return an error that names the setting, and `?` turns it into the plugin's `String` error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// Kept sorted by name in byte order. A node or series has a handful of settings, so a sorted
    /// list stays O(log n) without a `BTreeMap` instantiation in the lite `.wasm` (#527).
    values: Vec<(String, Setting)>,
}

/// One setting's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    /// A `bool`.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// An `f64`. `achart-abi` writes and reads every NaN as the same NaN, as in columns.
    F64(f64),
    /// A `str`.
    Str(String),
}

impl Settings {
    /// No settings.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// These settings with `name` set to `value`, replacing any value it had.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, value: impl Into<Setting>) -> Self {
        self.set(name.into(), value.into());
        self
    }

    fn set(&mut self, name: String, value: Setting) {
        match self
            .values
            .binary_search_by(|(key, _)| key.as_str().cmp(name.as_str()))
        {
            Ok(index) => {
                if let Some((_, slot)) = self.values.get_mut(index) {
                    *slot = value;
                }
            }
            Err(index) => self.values.insert(index, (name, value)),
        }
    }

    /// How many settings are set.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether no setting is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The value of `name`, if it is set.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Setting> {
        let index = self
            .values
            .binary_search_by(|(key, _)| key.as_str().cmp(name))
            .ok()?;
        self.values.get(index).map(|(_, value)| value)
    }

    /// Every setting, by name in byte order, the order they are encoded in.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Setting)> {
        self.values
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }

    /// The `bool` called `name`.
    ///
    /// # Errors
    ///
    /// If `name` isn't set or isn't a `bool`.
    pub fn bool(&self, name: &str) -> Result<bool, SettingError> {
        match self.get(name) {
            Some(&Setting::Bool(value)) => Ok(value),
            found => Err(SettingError::new(name, found, "a bool")),
        }
    }

    /// The integer called `name`.
    ///
    /// # Errors
    ///
    /// If `name` isn't set or isn't an integer.
    pub fn int(&self, name: &str) -> Result<i64, SettingError> {
        match self.get(name) {
            Some(&Setting::Int(value)) => Ok(value),
            found => Err(SettingError::new(name, found, "an integer")),
        }
    }

    /// The `f64` called `name`.
    ///
    /// # Errors
    ///
    /// If `name` isn't set or isn't an `f64`. An integer isn't one: encode `1.0`, not `1`.
    pub fn f64(&self, name: &str) -> Result<f64, SettingError> {
        match self.get(name) {
            Some(&Setting::F64(value)) => Ok(value),
            found => Err(SettingError::new(name, found, "an f64")),
        }
    }

    /// The `str` called `name`.
    ///
    /// # Errors
    ///
    /// If `name` isn't set or isn't a `str`.
    pub fn str(&self, name: &str) -> Result<&str, SettingError> {
        match self.get(name) {
            Some(Setting::Str(value)) => Ok(value),
            found => Err(SettingError::new(name, found, "a str")),
        }
    }
}

impl From<bool> for Setting {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for Setting {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<f64> for Setting {
    fn from(value: f64) -> Self {
        Self::F64(value)
    }
}

impl From<&str> for Setting {
    fn from(value: &str) -> Self {
        Self::Str(value.into())
    }
}

impl From<String> for Setting {
    fn from(value: String) -> Self {
        Self::Str(value)
    }
}

/// Why a setting couldn't be read: it isn't set, or it has another type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingError {
    message: String,
}

impl SettingError {
    /// The error for reading `name` as `expected`, when its value is `found`.
    fn new(name: &str, found: Option<&Setting>, expected: &str) -> Self {
        let message = match found {
            None => format!("the setting `{name}` is missing"),
            Some(_) => format!("the setting `{name}` must be {expected}"),
        };
        Self { message }
    }

    /// The error for a setting `name` whose value isn't `expected`.
    #[must_use]
    pub fn invalid(name: &str, expected: &str) -> Self {
        Self {
            message: format!("the setting `{name}` must be {expected}"),
        }
    }
}

impl fmt::Display for SettingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl core::error::Error for SettingError {}

/// A plugin builds its node in a function that returns `Result<_, String>`, so this lets `?` on
/// a getter return the getter's error from that function.
impl From<SettingError> for String {
    fn from(error: SettingError) -> Self {
        error.message
    }
}

#[cfg(test)]
mod tests;
