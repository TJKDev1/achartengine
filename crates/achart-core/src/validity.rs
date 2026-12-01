//! Which rows of a column hold a value (ADR 0015).

use alloc::vec::Vec;
use core::ops::Range;

/// One bit per row saying whether the row holds a value, in Arrow's layout.
///
/// Row `n` is bit `n % 8` of byte `n / 8`, counting from the least significant bit, and a set
/// bit means the value is there. A column without a bitmap has a value in every row. The value
/// stored under a missing row is a placeholder that readers skip.
///
/// A bit per row costs 125 KB for a 1M-row column. ADR 0015 weighs it against NaN and
/// `Option` per row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Validity {
    // Invariants: `bytes.len() == len.div_ceil(8)`, and the bits past `len` in the last byte
    // are 0, so two bitmaps of the same rows are equal and hash the same.
    bytes: Vec<u8>,
    len: usize,
}

impl Validity {
    /// A bitmap of `len` rows that all hold a value.
    #[must_use]
    pub fn all_valid(len: usize) -> Self {
        Self::from_bools(core::iter::repeat_n(true, len))
    }

    /// A bitmap with a row for each of `rows`, `true` where the row holds a value.
    #[must_use]
    pub fn from_bools(rows: impl IntoIterator<Item = bool>) -> Self {
        let mut validity = Self::default();
        for valid in rows {
            validity.push(valid);
        }
        validity
    }

    /// A bitmap of `len` rows from bytes in Arrow's layout, such as from the plugin ABI.
    ///
    /// Bits past `len` in the last byte are cleared, since Arrow leaves them unspecified.
    /// Returns `None` unless there are exactly `len.div_ceil(8)` bytes.
    #[must_use]
    pub fn from_bytes(bytes: &[u8], len: usize) -> Option<Self> {
        if bytes.len() != len.div_ceil(8) {
            return None;
        }
        let mut validity = Self {
            bytes: bytes.to_vec(),
            len,
        };
        validity.clear_padding();
        Some(validity)
    }

    /// Number of rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if there are no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether `row` holds a value, or `None` if `row` is out of range.
    #[must_use]
    pub fn get(&self, row: usize) -> Option<bool> {
        if row >= self.len {
            return None;
        }
        let byte = self.bytes.get(row / 8)?;
        Some(byte >> (row % 8) & 1 == 1)
    }

    /// The bitmap's bytes, `len().div_ceil(8)` of them, with the bits past the last row 0.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The first row without a value, if there is one.
    #[must_use]
    pub fn first_missing(&self) -> Option<usize> {
        // A byte at a time: a dataset calls this after every edit, and a 1M-row column has
        // 125,000 bytes to check against 1M bits.
        let (index, byte) = self
            .bytes
            .iter()
            .enumerate()
            .find(|&(_, &byte)| byte != u8::MAX)?;
        let bit = usize::try_from((!byte).trailing_zeros()).ok()?;
        // In the last byte, the first clear bit can be padding past the last row.
        Some(index * 8 + bit).filter(|&row| row < self.len)
    }

    /// A copy of the bits of `rows`, or `None` if `rows` is out of range.
    pub(crate) fn copy_rows(&self, rows: Range<usize>) -> Option<Self> {
        if rows.start > rows.end || rows.end > self.len {
            return None;
        }
        Some(Self::from_bools(
            rows.map(|row| self.get(row) == Some(true)),
        ))
    }

    /// Replaces `rows` with `new`. Does nothing if `rows` is out of range.
    ///
    /// Only the rows from `rows.start` on are rewritten, so appending or updating the last row
    /// costs as much as the rows it adds.
    pub(crate) fn splice(&mut self, rows: Range<usize>, new: impl IntoIterator<Item = bool>) {
        if rows.start > rows.end {
            return;
        }
        let Some(tail) = self.copy_rows(rows.end..self.len) else {
            return;
        };
        self.truncate(rows.start);
        for valid in new
            .into_iter()
            .chain((0..tail.len).map(|row| tail.get(row) == Some(true)))
        {
            self.push(valid);
        }
    }

    fn push(&mut self, valid: bool) {
        let bit = self.len % 8;
        if bit == 0 {
            self.bytes.push(0);
        }
        if let Some(byte) = self.bytes.last_mut() {
            *byte |= u8::from(valid) << bit;
        }
        self.len += 1;
    }

    fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        self.len = len;
        self.bytes.truncate(len.div_ceil(8));
        self.clear_padding();
    }

    /// Clears the bits past the last row.
    fn clear_padding(&mut self) {
        let used = self.len % 8;
        if used == 0 {
            return;
        }
        if let Some(byte) = self.bytes.last_mut() {
            *byte &= (1 << used) - 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Validity;
    use alloc::vec::Vec;

    fn bools(validity: &Validity) -> Vec<bool> {
        (0..validity.len())
            .map(|row| validity.get(row).unwrap())
            .collect()
    }

    #[test]
    fn rows_are_bits_from_the_least_significant() {
        let validity = Validity::from_bools([
            true, false, true, true, false, false, false, false, // byte 0
            false, true, // byte 1
        ]);
        assert_eq!(validity.as_bytes(), [0b0000_1101, 0b10], "bytes");
        assert_eq!(validity.len(), 10, "rows");
        assert!(!validity.is_empty(), "ten rows");
        assert_eq!(validity.get(0), Some(true), "row 0");
        assert_eq!(validity.get(1), Some(false), "row 1");
        assert_eq!(validity.get(9), Some(true), "row 9, in the second byte");
        assert_eq!(validity.get(10), None, "past the last row");
        assert_eq!(validity.first_missing(), Some(1), "first missing row");
    }

    #[test]
    fn first_missing_looks_past_full_bytes() {
        let cases: [(&[bool], Option<usize>); 5] = [
            (&[true; 9], None),
            (&[true; 8], None),
            (&[false], Some(0)),
            (
                &[
                    true, true, true, true, true, true, true, true, true, true, false,
                ],
                Some(10),
            ),
            (
                &[true, true, true, true, true, true, true, false, false],
                Some(7),
            ),
        ];
        for (rows, missing) in cases {
            let validity = Validity::from_bools(rows.iter().copied());
            assert_eq!(validity.first_missing(), missing, "{rows:?}");
        }
    }

    #[test]
    fn all_valid_has_every_bit_set() {
        let validity = Validity::all_valid(9);
        assert_eq!(validity.as_bytes(), [0xff, 0b1], "bytes");
        assert_eq!(validity.first_missing(), None, "no missing row");
        assert!(Validity::all_valid(0).is_empty(), "no rows");
        assert_eq!(Validity::all_valid(0).as_bytes(), [0_u8; 0], "no bytes");
    }

    #[test]
    fn from_bytes_needs_one_bit_a_row() {
        let cases = [
            (&[][..], 0, true),
            (&[0xff][..], 1, true),
            (&[0xff][..], 8, true),
            (&[0xff][..], 9, false),
            (&[0xff, 0xff][..], 8, false),
            (&[][..], 1, false),
        ];
        for (bytes, len, ok) in cases {
            assert_eq!(
                Validity::from_bytes(bytes, len).is_some(),
                ok,
                "{} bytes for {len} rows",
                bytes.len()
            );
        }
    }

    #[test]
    fn from_bytes_clears_the_bits_past_the_last_row() {
        let validity = Validity::from_bytes(&[0b1111_0101], 3).unwrap();
        assert_eq!(validity.as_bytes(), [0b101], "padding cleared");
        assert_eq!(
            validity,
            Validity::from_bools([true, false, true]),
            "equal to the same rows built from bools"
        );
        let whole = Validity::from_bytes(&[0b1111_0101], 8).unwrap();
        assert_eq!(
            whole.as_bytes(),
            [0b1111_0101],
            "a full byte has no padding"
        );
    }

    #[test]
    fn copy_rows_takes_a_range() {
        let validity = Validity::from_bools([true, false, true, false]);
        assert_eq!(
            validity.copy_rows(1..3),
            Some(Validity::from_bools([false, true])),
            "rows 1..3"
        );
        assert_eq!(validity.copy_rows(3..5), None, "past the end");
        assert_eq!(validity.copy_rows(4..4), Some(Validity::default()), "none");
    }

    #[test]
    fn splice_replaces_inserts_and_deletes() {
        let start = [true, false, true, true, false, true, true, true, false];
        let cases: [(core::ops::Range<usize>, &[bool], &[bool]); 5] = [
            (
                9..9,
                &[false, true],
                &[
                    true, false, true, true, false, true, true, true, false, false, true,
                ],
            ),
            (
                8..9,
                &[true],
                &[true, false, true, true, false, true, true, true, true],
            ),
            (1..3, &[], &[true, true, false, true, true, true, false]),
            (
                0..0,
                &[false],
                &[
                    false, true, false, true, true, false, true, true, true, false,
                ],
            ),
            (
                2..7,
                &[false, false],
                &[true, false, false, false, true, false],
            ),
        ];
        for (rows, new, expected) in cases {
            let mut validity = Validity::from_bools(start);
            validity.splice(rows.clone(), new.iter().copied());
            assert_eq!(bools(&validity), expected, "rows {rows:?}");
            assert_eq!(
                validity,
                Validity::from_bools(expected.iter().copied()),
                "rows {rows:?}: bytes and padding"
            );
        }
    }

    #[test]
    fn splice_out_of_range_does_nothing() {
        let start = Validity::from_bools([true, false]);
        #[expect(
            clippy::reversed_empty_ranges,
            reason = "a range that ends before it starts is the case under test"
        )]
        for rows in [1..3, 2..1] {
            let mut validity = start.clone();
            validity.splice(rows.clone(), [false]);
            assert_eq!(validity, start, "rows {rows:?}");
        }
    }
}
