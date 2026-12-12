//! A node's settings (ADR 0008): named values, encoded as a MessagePack map.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use rmp::Marker;

use crate::data::canonical;
use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// A node's settings, such as `{"column": "close", "period": 20}` for an SMA.
///
/// They are encoded as a MessagePack map from each name, a `str`, to its value, which is a
/// `bool`, an integer, an `f64` or a `str`. Encoding writes the names in byte order, so the same
/// settings always encode to the same bytes.
///
/// The host sends the encoded settings in Init, and a plugin built with `achart-sdk` gets them
/// decoded. The getters, such as [`Settings::int`], return an error that names the setting, and
/// `?` turns it into the plugin's `String` error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    values: BTreeMap<String, Setting>,
}

/// One setting's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    /// A MessagePack `bool`.
    Bool(bool),
    /// A MessagePack integer that fits in an `i64`.
    Int(i64),
    /// A MessagePack `f64`. Every NaN is written and read as the same NaN, as in columns.
    F64(f64),
    /// A MessagePack `str`.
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
        self.values.insert(name.into(), value.into());
        self
    }

    /// The value of `name`, if it is set.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Setting> {
        self.values.get(name)
    }

    /// Every setting, by name in byte order, which is the order [`encode`](Self::encode)
    /// writes them in.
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

    /// Encodes the settings.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        self.write(&mut writer);
        writer.finish()
    }

    /// Writes the settings as one map, inside a larger message such as a catalog's entry.
    pub(crate) fn write(&self, writer: &mut Writer) {
        writer.map(self.values.len());
        for (name, value) in &self.values {
            writer.str(name);
            match value {
                Setting::Bool(value) => writer.bool(*value),
                Setting::Int(value) => writer.int(*value),
                Setting::F64(value) => writer.f64(canonical(*value)),
                Setting::Str(value) => writer.str(value),
            }
        }
    }

    /// Decodes settings. The names may come in any order, but each only once.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one map of settings.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let settings = Self::read(&mut reader)?;
        reader.end()?;
        Ok(settings)
    }

    /// Reads one map of settings from inside a larger message.
    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let len = reader.map("settings: a map")?;
        let mut values = BTreeMap::new();
        for _ in 0..len {
            let at = reader.at();
            let name = reader.str("a setting's name: a str")?;
            let value = read_setting(reader)?;
            if values.insert(String::from(name), value).is_some() {
                return Err(DecodeError::Malformed {
                    expected: "a setting's name: a str not used before",
                    at,
                });
            }
        }
        Ok(Self { values })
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

/// Reads a setting's value, whose type its marker gives.
pub(crate) fn read_setting(reader: &mut Reader<'_>) -> Result<Setting, DecodeError> {
    const EXPECTED: &str = "a setting's value: a bool, an integer, an f64 or a str";
    let Some(marker) = reader.peek() else {
        return Err(reader.malformed(EXPECTED));
    };
    let setting = match marker {
        Marker::True | Marker::False => Setting::Bool(reader.bool(EXPECTED)?),
        Marker::FixPos(_)
        | Marker::FixNeg(_)
        | Marker::U8
        | Marker::U16
        | Marker::U32
        | Marker::U64
        | Marker::I8
        | Marker::I16
        | Marker::I32
        | Marker::I64 => Setting::Int(reader.int(EXPECTED)?),
        Marker::F64 => Setting::F64(canonical(reader.f64(EXPECTED)?)),
        Marker::FixStr(_) | Marker::Str8 | Marker::Str16 | Marker::Str32 => {
            Setting::Str(reader.str(EXPECTED)?.into())
        }
        // The rest are listed, not matched with `_`, so a marker added to `rmp` breaks the build.
        Marker::FixMap(_)
        | Marker::FixArray(_)
        | Marker::Null
        | Marker::Reserved
        | Marker::Bin8
        | Marker::Bin16
        | Marker::Bin32
        | Marker::Ext8
        | Marker::Ext16
        | Marker::Ext32
        | Marker::F32
        | Marker::FixExt1
        | Marker::FixExt2
        | Marker::FixExt4
        | Marker::FixExt8
        | Marker::FixExt16
        | Marker::Array16
        | Marker::Array32
        | Marker::Map16
        | Marker::Map32 => return Err(reader.malformed(EXPECTED)),
    };
    Ok(setting)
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
