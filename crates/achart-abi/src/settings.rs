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
        let mut out = Vec::new();
        pack_map_len(&mut out, self.len())?;
        for (name, value) in self.iter() {
            pack_str(&mut out, name)?;
            match value {
                Setting::Bool(flag) => out.push(if *flag { 0xc3 } else { 0xc2 }),
                Setting::Int(int) => pack_int(&mut out, *int),
                Setting::F64(num) => {
                    out.push(0xcb);
                    out.extend_from_slice(&canonical(*num).to_be_bytes());
                }
                Setting::Str(text) => pack_str(&mut out, text)?,
            }
        }
        Ok(out)
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut cur = SliceReader {
            bytes,
            total: bytes.len(),
        };
        let len = cur.map_len("settings: a map")?;
        let mut settings = Self::new();
        for _ in 0..len {
            let at = cur.at();
            let name = cur.str("a setting's name: a str")?;
            if settings.get(name).is_some() {
                return Err(DecodeError::Malformed {
                    expected: "a setting's name: a str not used before",
                    at,
                });
            }
            settings = settings.with(name, cur.setting()?);
        }
        if !cur.bytes.is_empty() {
            return Err(DecodeError::TrailingBytes { at: cur.at() });
        }
        Ok(settings)
    }
}

/// Self-contained MessagePack reader for [`SettingsCodec::decode`], keeping `rmp` out of the
/// lite `.wasm` (#527).
struct SliceReader<'a> {
    bytes: &'a [u8],
    total: usize,
}

impl<'a> SliceReader<'a> {
    fn at(&self) -> usize {
        self.total - self.bytes.len()
    }

    fn err(expected: &'static str, at: usize) -> DecodeError {
        DecodeError::Malformed { expected, at }
    }

    fn take(
        &mut self,
        len: usize,
        expected: &'static str,
        at: usize,
    ) -> Result<&'a [u8], DecodeError> {
        let (head, tail) = self
            .bytes
            .split_at_checked(len)
            .ok_or_else(|| Self::err(expected, at))?;
        self.bytes = tail;
        Ok(head)
    }

    fn take_u8(&mut self, expected: &'static str, at: usize) -> Result<u8, DecodeError> {
        self.take(1, expected, at)?
            .first()
            .copied()
            .ok_or_else(|| Self::err(expected, at))
    }

    fn take_array<const N: usize>(
        &mut self,
        expected: &'static str,
        at: usize,
    ) -> Result<[u8; N], DecodeError> {
        let bytes = self.take(N, expected, at)?;
        bytes.try_into().map_err(|_len| Self::err(expected, at))
    }

    fn map_len(&mut self, expected: &'static str) -> Result<usize, DecodeError> {
        let at = self.at();
        let len: u32 = match self.take_u8(expected, at)? {
            tag @ 0x80..=0x8f => u32::from(tag & 0x0f),
            0xde => u32::from(u16::from_be_bytes(self.take_array(expected, at)?)),
            0xdf => u32::from_be_bytes(self.take_array(expected, at)?),
            _ => return Err(Self::err(expected, at)),
        };
        usize::try_from(len).map_err(|_overflow| Self::err(expected, at))
    }

    fn str(&mut self, expected: &'static str) -> Result<&'a str, DecodeError> {
        let at = self.at();
        let tag = self.take_u8(expected, at)?;
        self.str_after_tag(tag, expected, at)
    }

    fn str_after_tag(
        &mut self,
        tag: u8,
        expected: &'static str,
        at: usize,
    ) -> Result<&'a str, DecodeError> {
        let len: u32 = match tag {
            0xa0..=0xbf => u32::from(tag & 0x1f),
            0xd9 => u32::from(self.take_u8(expected, at)?),
            0xda => u32::from(u16::from_be_bytes(self.take_array(expected, at)?)),
            0xdb => u32::from_be_bytes(self.take_array(expected, at)?),
            _ => return Err(Self::err(expected, at)),
        };
        let len = usize::try_from(len).map_err(|_overflow| Self::err(expected, at))?;
        let raw = self.take(len, expected, at)?;
        core::str::from_utf8(raw).map_err(|_not_utf8| Self::err(expected, at))
    }

    fn setting(&mut self) -> Result<Setting, DecodeError> {
        const EXPECTED: &str = "a setting's value: a bool, an integer, an f64 or a str";
        let at = self.at();
        let tag = self.take_u8(EXPECTED, at)?;
        match tag {
            0xc2 => Ok(Setting::Bool(false)),
            0xc3 => Ok(Setting::Bool(true)),
            0xcb => Ok(Setting::F64(canonical(f64::from_be_bytes(
                self.take_array(EXPECTED, at)?,
            )))),
            0xa0..=0xbf | 0xd9..=0xdb => {
                Ok(Setting::Str(self.str_after_tag(tag, EXPECTED, at)?.into()))
            }
            _ => self.int_after_tag(tag, EXPECTED, at).map(Setting::Int),
        }
    }

    fn int_after_tag(
        &mut self,
        tag: u8,
        expected: &'static str,
        at: usize,
    ) -> Result<i64, DecodeError> {
        match tag {
            0x00..=0x7f => Ok(i64::from(tag)),
            0xe0..=0xff => Ok(i64::from(tag.cast_signed())),
            0xcc => Ok(i64::from(self.take_u8(expected, at)?)),
            0xcd => Ok(i64::from(u16::from_be_bytes(
                self.take_array(expected, at)?,
            ))),
            0xce => Ok(i64::from(u32::from_be_bytes(
                self.take_array(expected, at)?,
            ))),
            0xcf => i64::try_from(u64::from_be_bytes(self.take_array(expected, at)?))
                .map_err(|_overflow| Self::err(expected, at)),
            0xd0 => Ok(i64::from(self.take_u8(expected, at)?.cast_signed())),
            0xd1 => Ok(i64::from(i16::from_be_bytes(
                self.take_array(expected, at)?,
            ))),
            0xd2 => Ok(i64::from(i32::from_be_bytes(
                self.take_array(expected, at)?,
            ))),
            0xd3 => Ok(i64::from_be_bytes(self.take_array(expected, at)?)),
            _ => Err(Self::err(expected, at)),
        }
    }
}

fn pack_map_len(out: &mut Vec<u8>, len: usize) -> Result<(), TooLarge> {
    let len = u32::try_from(len).map_err(|_overflow| TooLarge)?;
    if let Ok(small) = u8::try_from(len)
        && small <= 15
    {
        out.push(0x80 | small);
    } else if let Ok(mid) = u16::try_from(len) {
        out.push(0xde);
        out.extend_from_slice(&mid.to_be_bytes());
    } else {
        out.push(0xdf);
        out.extend_from_slice(&len.to_be_bytes());
    }
    Ok(())
}

fn pack_str(out: &mut Vec<u8>, text: &str) -> Result<(), TooLarge> {
    let len = u32::try_from(text.len()).map_err(|_overflow| TooLarge)?;
    if let Ok(small) = u8::try_from(len) {
        if small <= 31 {
            out.push(0xa0 | small);
        } else {
            out.push(0xd9);
            out.push(small);
        }
    } else if let Ok(mid) = u16::try_from(len) {
        out.push(0xda);
        out.extend_from_slice(&mid.to_be_bytes());
    } else {
        out.push(0xdb);
        out.extend_from_slice(&len.to_be_bytes());
    }
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

fn pack_int(out: &mut Vec<u8>, value: i64) {
    if (-32..0).contains(&value) {
        out.push(i8::try_from(value).unwrap_or(-1).cast_unsigned());
    } else if let Ok(byte) = i8::try_from(value)
        && byte < 0
    {
        out.extend_from_slice(&[0xd0, byte.cast_unsigned()]);
    } else if let Ok(short) = i16::try_from(value)
        && short < 0
    {
        out.push(0xd1);
        out.extend_from_slice(&short.to_be_bytes());
    } else if let Ok(word) = i32::try_from(value)
        && word < 0
    {
        out.push(0xd2);
        out.extend_from_slice(&word.to_be_bytes());
    } else if value < 0 {
        out.push(0xd3);
        out.extend_from_slice(&value.to_be_bytes());
    } else if let Ok(byte) = u8::try_from(value) {
        if byte < 128 {
            out.push(byte);
        } else {
            out.extend_from_slice(&[0xcc, byte]);
        }
    } else if let Ok(short) = u16::try_from(value) {
        out.push(0xcd);
        out.extend_from_slice(&short.to_be_bytes());
    } else if let Ok(word) = u32::try_from(value) {
        out.push(0xce);
        out.extend_from_slice(&word.to_be_bytes());
    } else {
        out.push(0xcf);
        out.extend_from_slice(&value.cast_unsigned().to_be_bytes());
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
