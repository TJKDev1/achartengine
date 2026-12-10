//! Writes MessagePack values into a buffer.

use alloc::vec::Vec;
use core::convert::Infallible;
use rmp::encode::{self, ByteBuf, RmpWrite, ValueWriteError};

use crate::TooLarge;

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
        Self {
            bytes: ByteBuf::new(),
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
        ignore_infallible_value(&encode::write_array_len(&mut self.bytes, len));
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
        ignore_infallible_value(&encode::write_f32(&mut self.bytes, value));
    }

    pub(crate) fn uint(&mut self, value: u64) {
        ignore_infallible_value(&encode::write_uint(&mut self.bytes, value));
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

    /// Appends bytes as they are, inside a `str` or `bin` whose length is already written.
    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        ignore_infallible(&self.bytes.write_bytes(bytes));
    }

    /// `len` as a MessagePack length, or 0 after recording that the message is too large.
    fn fit_u32(&mut self, len: usize) -> u32 {
        u32::try_from(len).unwrap_or_else(|_| {
            self.too_large = true;
            0
        })
    }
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
