//! Reads MessagePack values from bytes the other side of the ABI wrote.

use rmp::decode::{self, Bytes};

use crate::DecodeError;

/// The MessagePack marker of `nil`.
const NIL: u8 = 0xc0;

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

    /// The capacity to reserve for `len` values: never more than the bytes left, since each
    /// value takes at least one. A message can't make the reader allocate more than it holds.
    pub(crate) fn capacity(&self, len: usize) -> usize {
        len.min(self.bytes.len())
    }

    /// An array's length.
    pub(crate) fn array(&mut self, expected: &'static str) -> Result<usize, DecodeError> {
        let len = self.rmp(expected, decode::read_array_len)?;
        usize::try_from(len).map_err(|_overflow| self.malformed(expected))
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
        let bytes = self.take(len, expected)?;
        core::str::from_utf8(bytes).map_err(|_not_utf8| DecodeError::Malformed { expected, at })
    }

    pub(crate) fn bin(&mut self, expected: &'static str) -> Result<&'a [u8], DecodeError> {
        let len = self.rmp(expected, decode::read_bin_len)?;
        self.take(len, expected)
    }

    /// The offset of the next byte from the start of the message.
    fn at(&self) -> usize {
        self.total - self.bytes.len()
    }

    fn take(&mut self, len: u32, expected: &'static str) -> Result<&'a [u8], DecodeError> {
        let len = usize::try_from(len).map_err(|_overflow| self.malformed(expected))?;
        let (taken, rest) = self
            .bytes
            .split_at_checked(len)
            .ok_or_else(|| self.malformed(expected))?;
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
