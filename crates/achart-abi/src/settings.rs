//! The encoding of a node's or a series' settings (ADR 0008): a MessagePack map.
//!
//! The settings themselves are `achart-core`'s (ADR 0073), and [`SettingsCodec`] encodes and
//! decodes them.

use alloc::vec::Vec;
use rmp::Marker;

pub use achart_core::settings::{Setting, SettingError, Settings};

use crate::data::canonical;
use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// Encodes and decodes [`Settings`] as a MessagePack map from each name to its value.
///
/// Encoding writes the names in byte order, so the same settings always encode to the same
/// bytes, and writes every NaN as the same NaN.
///
/// It is a trait so that `settings.encode()` and `Settings::decode(bytes)` read as they did
/// when they were methods of `Settings`, which `achart-core` now defines (ADR 0073). Only
/// [`Settings`] implements it: the private supertrait seals it.
pub trait SettingsCodec: sealed::Sealed + Sized {
    /// Encodes the settings.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    fn encode(&self) -> Result<Vec<u8>, TooLarge>;

    /// Decodes settings. The names may come in any order, but each only once.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one map of settings.
    fn decode(bytes: &[u8]) -> Result<Self, DecodeError>;
}

impl SettingsCodec for Settings {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        write_settings(&mut writer, self);
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let settings = read_settings(&mut reader)?;
        reader.end()?;
        Ok(settings)
    }
}

mod sealed {
    /// Keeps [`SettingsCodec`](super::SettingsCodec) to the one type it is for.
    pub trait Sealed {}

    impl Sealed for super::Settings {}
}

/// Writes `settings` as one map, inside a larger message such as a catalog's entry.
pub(crate) fn write_settings(writer: &mut Writer, settings: &Settings) {
    writer.map(settings.len());
    for (name, value) in settings.iter() {
        writer.str(name);
        write_setting(writer, value);
    }
}

/// Writes one setting value, with every NaN turned into the same NaN.
pub(crate) fn write_setting(writer: &mut Writer, value: &Setting) {
    match value {
        Setting::Bool(value) => writer.bool(*value),
        Setting::Int(value) => writer.int(*value),
        Setting::F64(value) => writer.f64(canonical(*value)),
        Setting::Str(value) => writer.str(value),
    }
}

/// Reads one map of settings from inside a larger message.
pub(crate) fn read_settings(reader: &mut Reader<'_>) -> Result<Settings, DecodeError> {
    let len = reader.map("settings: a map")?;
    let mut settings = Settings::new();
    for _ in 0..len {
        let at = reader.at();
        let name = reader.str("a setting's name: a str")?;
        if settings.get(name).is_some() {
            return Err(DecodeError::Malformed {
                expected: "a setting's name: a str not used before",
                at,
            });
        }
        settings = settings.with(name, read_setting(reader)?);
    }
    Ok(settings)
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

#[cfg(test)]
mod tests;
