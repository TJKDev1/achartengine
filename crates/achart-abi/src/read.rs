//! Reads MessagePack values from bytes the other side of the ABI wrote.

use alloc::vec::Vec;
use rmp::Marker;
use rmp::decode::{self, Bytes};

use crate::DecodeError;
use crate::write::{F32_MARKER, FIXARRAY_2, FIXARRAY_4};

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
        self.vec_for_min_bytes(len, size_of::<T>())
    }

    /// An empty `Vec` with room for `len` values whose wire form takes at least `min_bytes` bytes
    /// each, capping the reservation at what the remaining bytes could hold.
    pub(crate) fn vec_for_min_bytes<T>(&self, len: usize, min_bytes: usize) -> Vec<T> {
        // `max(1)`: a zero-sized type takes no bytes, and dividing by zero would panic.
        Vec::with_capacity(len.min(self.bytes.len() / min_bytes.max(1)))
    }

    /// An array's length.
    pub(crate) fn array(&mut self, expected: &'static str) -> Result<usize, DecodeError> {
        let at = self.at();
        let Some((&tag, rest)) = self.bytes.split_first() else {
            return Err(malformed(expected, at));
        };
        let len = match tag {
            0x90..=0x9f => {
                self.bytes = rest;
                u32::from(tag & 0x0f)
            }
            0xdc => {
                let bytes = self.take_be_after::<2>(rest, expected, at)?;
                u32::from(u16::from_be_bytes(bytes))
            }
            0xdd => {
                let bytes = self.take_be_after::<4>(rest, expected, at)?;
                u32::from_be_bytes(bytes)
            }
            _ => return Err(malformed(expected, at)),
        };
        usize::try_from(len).map_err(|_overflow| malformed(expected, at))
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
    #[inline]
    pub(crate) fn fields(&mut self, len: usize, expected: &'static str) -> Result<(), DecodeError> {
        let at = self.at();
        if self.array(expected)? == len {
            Ok(())
        } else {
            Err(DecodeError::Malformed { expected, at })
        }
    }

    /// Reads the prefix of a candle's `[row, [tag, rect]]` in one pass. Leave other
    /// encodings and incomplete headers to the field readers so errors keep their offsets.
    #[inline]
    pub(crate) fn row_rect_header(&mut self, tag: u8) -> Option<usize> {
        let (row, rest) = match self.bytes {
            [FIXARRAY_2, 0xcd, a, b, FIXARRAY_2, actual, rest @ ..] if *actual == tag => {
                (usize::from(u16::from_be_bytes([*a, *b])), rest)
            }
            [FIXARRAY_2, 0xce, a, b, c, d, FIXARRAY_2, actual, rest @ ..] if *actual == tag => {
                let row = u32::from_be_bytes([*a, *b, *c, *d]);
                (usize::try_from(row).ok()?, rest)
            }
            [FIXARRAY_2, row @ 0..=127, FIXARRAY_2, actual, rest @ ..]
            | [FIXARRAY_2, 0xcc, row, FIXARRAY_2, actual, rest @ ..]
                if *actual == tag =>
            {
                (usize::from(*row), rest)
            }
            _ => return None,
        };
        self.bytes = rest;
        Some(row)
    }

    pub(crate) fn uint(&mut self, expected: &'static str) -> Result<u64, DecodeError> {
        let at = self.at();
        let Some((&tag, rest)) = self.bytes.split_first() else {
            return Err(malformed(expected, at));
        };
        match tag {
            0x00..=0x7f => {
                self.bytes = rest;
                Ok(u64::from(tag))
            }
            0xcc => self
                .take_be_after::<1>(rest, expected, at)
                .map(|[byte]| u64::from(byte)),
            0xcd => self
                .take_be_after::<2>(rest, expected, at)
                .map(|bytes| u64::from(u16::from_be_bytes(bytes))),
            0xce => self
                .take_be_after::<4>(rest, expected, at)
                .map(|bytes| u64::from(u32::from_be_bytes(bytes))),
            0xcf => self
                .take_be_after::<8>(rest, expected, at)
                .map(u64::from_be_bytes),
            0xd0..=0xd3 => self.rmp(expected, decode::read_int),
            _ => Err(malformed(expected, at)),
        }
    }

    pub(crate) fn int(&mut self, expected: &'static str) -> Result<i64, DecodeError> {
        self.rmp(expected, decode::read_int)
    }

    pub(crate) fn f64(&mut self, expected: &'static str) -> Result<f64, DecodeError> {
        self.rmp(expected, decode::read_f64)
    }

    /// An `f32`, with every NaN turned into the same NaN, as the crate does for `f64`s.
    #[inline]
    pub(crate) fn f32(&mut self, expected: &'static str) -> Result<f32, DecodeError> {
        let Some((&[F32_MARKER, b0, b1, b2, b3], rest)) = self.bytes.split_first_chunk::<5>()
        else {
            return Err(self.malformed(expected));
        };
        self.bytes = rest;
        Ok(canonical_f32([b0, b1, b2, b3]))
    }

    /// Two `f32`s in `[x, y]`, matching the canonical fixarray layout in one slice check.
    #[inline]
    pub(crate) fn point_f32s(&mut self, expected: &'static str) -> Result<[f32; 2], DecodeError> {
        if let Some((
            &[
                FIXARRAY_2,
                F32_MARKER,
                x0,
                x1,
                x2,
                x3,
                F32_MARKER,
                y0,
                y1,
                y2,
                y3,
            ],
            rest,
        )) = self.bytes.split_first_chunk::<11>()
        {
            self.bytes = rest;
            return Ok([
                canonical_f32([x0, x1, x2, x3]),
                canonical_f32([y0, y1, y2, y3]),
            ]);
        }
        self.fields(2, expected)?;
        Ok([self.f32(expected)?, self.f32(expected)?])
    }

    /// Four `f32`s in `[x, y, width, height]`, matching the canonical fixarray layout in one
    /// slice check.
    #[inline]
    pub(crate) fn rect_f32s(&mut self, expected: &'static str) -> Result<[f32; 4], DecodeError> {
        if let Some((
            &[
                FIXARRAY_4,
                F32_MARKER,
                x0,
                x1,
                x2,
                x3,
                F32_MARKER,
                y0,
                y1,
                y2,
                y3,
                F32_MARKER,
                w0,
                w1,
                w2,
                w3,
                F32_MARKER,
                h0,
                h1,
                h2,
                h3,
            ],
            rest,
        )) = self.bytes.split_first_chunk::<21>()
        {
            self.bytes = rest;
            return Ok([
                canonical_f32([x0, x1, x2, x3]),
                canonical_f32([y0, y1, y2, y3]),
                canonical_f32([w0, w1, w2, w3]),
                canonical_f32([h0, h1, h2, h3]),
            ]);
        }
        self.fields(4, expected)?;
        Ok([
            self.f32(expected)?,
            self.f32(expected)?,
            self.f32(expected)?,
            self.f32(expected)?,
        ])
    }

    /// Two points in `[[ax, ay], [bx, by]]`, matching the canonical fixarray layout in one slice
    /// check.
    #[inline]
    pub(crate) fn segment_f32s(&mut self) -> Result<[[f32; 2]; 2], DecodeError> {
        if let Some((
            &[
                FIXARRAY_2,
                FIXARRAY_2,
                F32_MARKER,
                ax0,
                ax1,
                ax2,
                ax3,
                F32_MARKER,
                ay0,
                ay1,
                ay2,
                ay3,
                FIXARRAY_2,
                F32_MARKER,
                bx0,
                bx1,
                bx2,
                bx3,
                F32_MARKER,
                by0,
                by1,
                by2,
                by3,
            ],
            rest,
        )) = self.bytes.split_first_chunk::<23>()
        {
            self.bytes = rest;
            return Ok([
                [
                    canonical_f32([ax0, ax1, ax2, ax3]),
                    canonical_f32([ay0, ay1, ay2, ay3]),
                ],
                [
                    canonical_f32([bx0, bx1, bx2, bx3]),
                    canonical_f32([by0, by1, by2, by3]),
                ],
            ]);
        }
        self.fields(2, "points: an array of 2 for a segment, 3 for a triangle")?;
        let point = "a point: an array of 2 f32s";
        Ok([self.point_f32s(point)?, self.point_f32s(point)?])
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

    /// Takes `N` payload bytes from `rest` (the slice after a marker at `at`) and advances
    /// `self.bytes` past them.
    fn take_be_after<const N: usize>(
        &mut self,
        rest: &'a [u8],
        expected: &'static str,
        at: usize,
    ) -> Result<[u8; N], DecodeError> {
        let Some((&bytes, tail)) = rest.split_first_chunk::<N>() else {
            return Err(malformed(expected, at));
        };
        self.bytes = tail;
        Ok(bytes)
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

/// Big-endian `f32` bytes with every NaN turned into the same canonical NaN.
#[inline]
fn canonical_f32(bytes: [u8; 4]) -> f32 {
    let value = f32::from_be_bytes(bytes);
    if value.is_nan() { f32::NAN } else { value }
}

#[cfg(test)]
mod tests;
