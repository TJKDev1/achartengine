//! Reads MessagePack values from bytes the other side of the ABI wrote.

use alloc::vec::Vec;
use rmp::Marker;
use rmp::decode::{self, Bytes};

use crate::DecodeError;

/// The MessagePack marker of `nil`.
const NIL: u8 = 0xc0;

/// The error for a value at byte `at` that isn't `expected`.
pub(crate) fn malformed(expected: &'static str, at: usize) -> DecodeError {
    DecodeError::Malformed { expected, at }
}

/// A message being read, from the front.
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    /// The message's full length, to give errors an offset.
    total: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            total: bytes.len(),
        }
    }

    /// Succeeds if every byte has been read.
    pub(crate) fn end(self) -> Result<(), DecodeError> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::TrailingBytes { at: self.at() })
        }
    }

    /// An error saying the value here isn't `expected`.
    pub(crate) fn malformed(&self, expected: &'static str) -> DecodeError {
        DecodeError::Malformed {
            expected,
            at: self.at(),
        }
    }

    /// The offset of the next byte from the start of the message. Taken before reading a value,
    /// it lets an error found later point at the value's start.
    pub(crate) fn at(&self) -> usize {
        self.total - self.bytes.len()
    }

    /// An empty `Vec` with room for `len` values, capped at what the bytes left could hold, so a
    /// message can't claim a huge length to force a huge allocation.
    pub(crate) fn vec_for<T>(&self, len: usize) -> Vec<T> {
        // `max(1)`: a zero-sized type takes no bytes, and dividing by zero would panic.
        Vec::with_capacity(len.min(self.bytes.len() / size_of::<T>().max(1)))
    }

    /// An array's length.
    pub(crate) fn array(&mut self, expected: &'static str) -> Result<usize, DecodeError> {
        let at = self.at();
        let len = self.rmp(expected, decode::read_array_len)?;
        usize::try_from(len).map_err(|_overflow| DecodeError::Malformed { expected, at })
    }

    /// A map's length, in key-value pairs.
    pub(crate) fn map(&mut self, expected: &'static str) -> Result<usize, DecodeError> {
        let at = self.at();
        let len = self.rmp(expected, decode::read_map_len)?;
        usize::try_from(len).map_err(|_overflow| DecodeError::Malformed { expected, at })
    }

    /// The marker of the next value, without reading it, or `None` at the end.
    pub(crate) fn peek(&self) -> Option<Marker> {
        self.bytes.first().map(|&byte| Marker::from_u8(byte))
    }

    /// An array of exactly `len` fields.
    pub(crate) fn fields(&mut self, len: usize, expected: &'static str) -> Result<(), DecodeError> {
        let at = self.at();
        if self.array(expected)? == len {
            Ok(())
        } else {
            Err(DecodeError::Malformed { expected, at })
        }
    }

    pub(crate) fn uint(&mut self, expected: &'static str) -> Result<u64, DecodeError> {
        self.rmp(expected, decode::read_int)
    }

    pub(crate) fn int(&mut self, expected: &'static str) -> Result<i64, DecodeError> {
        self.rmp(expected, decode::read_int)
    }

    pub(crate) fn f64(&mut self, expected: &'static str) -> Result<f64, DecodeError> {
        self.rmp(expected, decode::read_f64)
    }

    /// An `f32`, with every NaN turned into the same NaN, as the crate does for `f64`s.
    pub(crate) fn f32(&mut self, expected: &'static str) -> Result<f32, DecodeError> {
        let value = self.rmp(expected, decode::read_f32)?;
        Ok(if value.is_nan() { f32::NAN } else { value })
    }

    pub(crate) fn bool(&mut self, expected: &'static str) -> Result<bool, DecodeError> {
        self.rmp(expected, decode::read_bool)
    }

    /// Reads a `nil` if one is next, and says whether it did.
    pub(crate) fn nil(&mut self) -> bool {
        match self.bytes.split_first() {
            Some((&NIL, rest)) => {
                self.bytes = rest;
                true
            }
            Some(_) | None => false,
        }
    }

    pub(crate) fn str(&mut self, expected: &'static str) -> Result<&'a str, DecodeError> {
        let at = self.at();
        let len = self.rmp(expected, decode::read_str_len)?;
        let bytes = self.take(len, expected, at)?;
        core::str::from_utf8(bytes).map_err(|_not_utf8| DecodeError::Malformed { expected, at })
    }

    pub(crate) fn bin(&mut self, expected: &'static str) -> Result<&'a [u8], DecodeError> {
        let at = self.at();
        let len = self.rmp(expected, decode::read_bin_len)?;
        self.take(len, expected, at)
    }

    /// Takes the `len` bytes of the `str` or `bin` that starts at `at`.
    fn take(
        &mut self,
        len: u32,
        expected: &'static str,
        at: usize,
    ) -> Result<&'a [u8], DecodeError> {
        let malformed = DecodeError::Malformed { expected, at };
        let len = usize::try_from(len).map_err(|_overflow| malformed.clone())?;
        let (taken, rest) = self.bytes.split_at_checked(len).ok_or(malformed)?;
        self.bytes = rest;
        Ok(taken)
    }

    /// Runs an `rmp` read on the bytes left, and moves past what it read if it succeeds.
    fn rmp<T, E>(
        &mut self,
        expected: &'static str,
        read: impl FnOnce(&mut Bytes<'a>) -> Result<T, E>,
    ) -> Result<T, DecodeError> {
        let mut bytes = Bytes::new(self.bytes);
        let value = read(&mut bytes).map_err(|_wrong_value| self.malformed(expected))?;
        self.bytes = bytes.remaining_slice();
        Ok(value)
    }
}

#[cfg(test)]
mod tests;
