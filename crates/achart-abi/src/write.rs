//! Writes MessagePack values into a buffer.

use alloc::vec::Vec;
use core::convert::Infallible;
use rmp::encode::{self, ByteBuf, ValueWriteError};

use crate::TooLarge;

/// MessagePack header markers shared by fast-path geometry codecs.
pub(crate) const FIXARRAY_2: u8 = 0x92;
pub(crate) const FIXARRAY_4: u8 = 0x94;
pub(crate) const F32_MARKER: u8 = 0xca;

/// A message being written.
///
/// MessagePack lengths are `u32`. A longer one is written as 0 and remembered, and
/// [`Writer::finish`] reports it, so the code that writes values doesn't check each length.
pub(crate) struct Writer {
    bytes: ByteBuf,
    too_large: bool,
}

impl Writer {
    pub(crate) fn new() -> Self {
        Self::with_capacity(0)
    }

    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: ByteBuf::with_capacity(capacity),
            too_large: false,
        }
    }

    /// The message, or [`TooLarge`] if a length didn't fit.
    pub(crate) fn finish(self) -> Result<Vec<u8>, TooLarge> {
        if self.too_large {
            Err(TooLarge)
        } else {
            Ok(self.bytes.into_vec())
        }
    }

    pub(crate) fn array(&mut self, len: usize) {
        let len = self.fit_u32(len);
        let out = self.bytes.as_mut_vec();
        if let Ok(small) = u8::try_from(len)
            && small <= 15
        {
            out.push(0x90 + small);
        } else if let Ok(mid) = u16::try_from(len) {
            let [b0, b1] = mid.to_be_bytes();
            out.extend_from_slice(&[0xdc, b0, b1]);
        } else {
            let [b0, b1, b2, b3] = len.to_be_bytes();
            out.extend_from_slice(&[0xdd, b0, b1, b2, b3]);
        }
    }

    /// Starts a map of `len` key-value pairs, which the caller then writes, key first.
    pub(crate) fn map(&mut self, len: usize) {
        let len = self.fit_u32(len);
        ignore_infallible_value(&encode::write_map_len(&mut self.bytes, len));
    }

    pub(crate) fn f64(&mut self, value: f64) {
        ignore_infallible_value(&encode::write_f64(&mut self.bytes, value));
    }

    pub(crate) fn f32(&mut self, value: f32) {
        let [b0, b1, b2, b3] = value.to_be_bytes();
        self.bytes
            .as_mut_vec()
            .extend_from_slice(&[F32_MARKER, b0, b1, b2, b3]);
    }

    #[inline]
    pub(crate) fn uint(&mut self, value: u64) {
        let out = self.bytes.as_mut_vec();
        if let Ok(byte) = u8::try_from(value) {
            if byte < 128 {
                out.push(byte);
            } else {
                out.extend_from_slice(&[0xcc, byte]);
            }
        } else if let Ok(short) = u16::try_from(value) {
            let [b0, b1] = short.to_be_bytes();
            out.extend_from_slice(&[0xcd, b0, b1]);
        } else if let Ok(word) = u32::try_from(value) {
            let [b0, b1, b2, b3] = word.to_be_bytes();
            out.extend_from_slice(&[0xce, b0, b1, b2, b3]);
        } else {
            let [b0, b1, b2, b3, b4, b5, b6, b7] = value.to_be_bytes();
            out.extend_from_slice(&[0xcf, b0, b1, b2, b3, b4, b5, b6, b7]);
        }
    }

    pub(crate) fn int(&mut self, value: i64) {
        ignore_infallible_value(&encode::write_sint(&mut self.bytes, value));
    }

    pub(crate) fn bool(&mut self, value: bool) {
        ignore_infallible(&encode::write_bool(&mut self.bytes, value));
    }

    pub(crate) fn nil(&mut self) {
        ignore_infallible(&encode::write_nil(&mut self.bytes));
    }

    pub(crate) fn str(&mut self, value: &str) {
        let len = self.fit_u32(value.len());
        ignore_infallible_value(&encode::write_str_len(&mut self.bytes, len));
        self.raw(value.as_bytes());
    }

    /// Starts a `bin` of `len` bytes, which the caller then writes with [`Writer::raw`].
    pub(crate) fn bin_len(&mut self, len: usize) {
        let len = self.fit_u32(len);
        ignore_infallible_value(&encode::write_bin_len(&mut self.bytes, len));
    }

    /// Appends bytes as they are, inside a `str` or `bin` whose length is already written, or
    /// as pre-formatted MessagePack bytes.
    #[inline]
    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        self.bytes.as_mut_vec().extend_from_slice(bytes);
    }

    /// `len` as a MessagePack length, or 0 after recording that the message is too large.
    fn fit_u32(&mut self, len: usize) -> u32 {
        u32::try_from(len).unwrap_or_else(|_| {
            self.too_large = true;
            0
        })
    }
}

/// Exact encoded byte length of an array header for `len` items.
pub(crate) const fn array_len_bytes(len: usize) -> usize {
    if len <= 15 {
        1
    } else if len <= u16::MAX as usize {
        3
    } else {
        5
    }
}

/// Exact encoded byte length of a `u64` written with [`Writer::uint`].
pub(crate) const fn uint_bytes(value: u64) -> usize {
    if value < 128 {
        1
    } else if value <= u8::MAX as u64 {
        2
    } else if value <= u16::MAX as u64 {
        3
    } else if value <= u32::MAX as u64 {
        5
    } else {
        9
    }
}

/// Exact encoded byte length of `text` written with [`Writer::str`].
pub(crate) const fn str_bytes(text: &str) -> usize {
    let len = text.len();
    let header = if len <= 31 {
        1
    } else if len <= u8::MAX as usize {
        2
    } else if len <= u16::MAX as usize {
        3
    } else {
        5
    };
    header + len
}

/// Discards the result of a write to a `ByteBuf`, which can't fail: its error type is
/// `Infallible`, so the error arm is empty.
fn ignore_infallible<T>(result: &Result<T, Infallible>) {
    match result {
        Ok(_) => {}
        Err(never) => match *never {},
    }
}

/// [`ignore_infallible`] for the `rmp` functions that wrap the error in a `ValueWriteError`.
fn ignore_infallible_value<T>(result: &Result<T, ValueWriteError<Infallible>>) {
    match result {
        Ok(_) => {}
        Err(
            ValueWriteError::InvalidMarkerWrite(never) | ValueWriteError::InvalidDataWrite(never),
        ) => match *never {},
    }
}
