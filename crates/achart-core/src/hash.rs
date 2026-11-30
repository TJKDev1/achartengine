//! A stable hash of datasets, for checking that two runs produced the same data (DESIGN §7).

use crate::column::ColumnValues;
use crate::dataset::Dataset;

/// 64-bit FNV-1a, over bytes in a fixed little-endian layout.
///
/// `core::hash::Hasher` implementations may differ between platforms and Rust versions, so they
/// can't compare a native run with a wasm32 one. FNV-1a is a few lines, and collisions only
/// need to be unlikely by accident: nobody gains from forging one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StableHasher(u64);

impl StableHasher {
    pub(crate) fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    pub(crate) fn finish(self) -> u64 {
        self.0
    }

    pub(crate) fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub(crate) fn write_u64(&mut self, value: u64) {
        self.write_bytes(&value.to_le_bytes());
    }

    /// Writes whether an optional value is there, before the value itself.
    pub(crate) fn write_present(&mut self, present: bool) {
        self.write_bytes(&[u8::from(present)]);
    }

    /// Writes a length, so that `["ab", "c"]` and `["a", "bc"]` hash differently.
    pub(crate) fn write_len(&mut self, len: usize) {
        // usize is at most 64 bits on every target Rust supports.
        self.write_u64(u64::try_from(len).unwrap_or(u64::MAX));
    }

    pub(crate) fn write_str(&mut self, s: &str) {
        self.write_len(s.len());
        self.write_bytes(s.as_bytes());
    }

    pub(crate) fn write_dataset(&mut self, dataset: &Dataset) {
        self.write_len(dataset.row_count());
        self.write_len(dataset.columns().len());
        for column in dataset.columns() {
            self.write_str(&column.name);
            self.write_values(&column.values);
        }
        self.write_present(dataset.key().is_some());
        if let Some(key) = dataset.key() {
            self.write_str(&key.name);
        }
    }

    fn write_values(&mut self, values: &ColumnValues) {
        // A tag per type, so an i64 column and a timestamp column of the same numbers differ:
        // F64 0, I64 1, Timestamp 2, Str 3, Bool 4.
        match values {
            ColumnValues::F64(values) => {
                self.write_bytes(&[0]);
                for &value in values {
                    self.write_u64(canonical_bits(value));
                }
            }
            ColumnValues::I64(values) => {
                self.write_bytes(&[1]);
                for &value in values {
                    self.write_bytes(&value.to_le_bytes());
                }
            }
            ColumnValues::Timestamp(values) => {
                self.write_bytes(&[2]);
                for value in values {
                    self.write_bytes(&value.0.to_le_bytes());
                }
            }
            ColumnValues::Str(values) => {
                self.write_bytes(&[3]);
                // The decoded strings, so the hash doesn't depend on how the dictionary grew.
                for row in 0..values.len() {
                    self.write_str(values.get(row).unwrap_or_default());
                }
            }
            ColumnValues::Bool(values) => {
                self.write_bytes(&[4]);
                for &value in values {
                    self.write_bytes(&[u8::from(value)]);
                }
            }
        }
    }
}

/// `value`'s bits, with every NaN replaced by one canonical NaN.
///
/// WASM leaves NaN bit patterns unspecified (DESIGN §7), so two runs can disagree on them.
fn canonical_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

#[cfg(test)]
mod tests {
    use super::StableHasher;
    use crate::column::{Column, ColumnValues, StrValues, Timestamp};
    use crate::dataset::Dataset;
    use alloc::vec;
    use alloc::vec::Vec;

    fn hash(dataset: &Dataset) -> u64 {
        let mut hasher = StableHasher::new();
        hasher.write_dataset(dataset);
        hasher.finish()
    }

    fn one_column(values: ColumnValues, key: Option<&str>) -> Dataset {
        Dataset::new(vec![Column::new("a", values)], key).unwrap()
    }

    #[test]
    fn fnv1a_matches_the_published_test_vectors() {
        // From the FNV reference test suite (isthe.com/chongo/tech/comp/fnv).
        for (input, expected) in [
            ("", 0xcbf2_9ce4_8422_2325),
            ("a", 0xaf63_dc4c_8601_ec8c),
            ("foobar", 0x8594_4171_f739_67e8),
        ] {
            let mut hasher = StableHasher::new();
            hasher.write_bytes(input.as_bytes());
            assert_eq!(hasher.finish(), expected, "{input:?}");
        }
    }

    #[test]
    fn a_dataset_hashes_to_a_fixed_value() {
        // Worked out with a short Python script that follows the layout in `write_dataset`.
        // Pinned, so a change to the layout shows up here before it breaks saved hashes.
        let bars = Dataset::new(
            vec![
                Column::new("t", ColumnValues::Timestamp(vec![Timestamp(1)])),
                Column::new("close", ColumnValues::F64(vec![2.5])),
            ],
            Some("t"),
        )
        .unwrap();
        assert_eq!(hash(&bars), 0x05b3_62fc_d5d7_8103, "bars");
    }

    #[test]
    fn different_datasets_hash_differently() {
        let datasets = [
            one_column(ColumnValues::F64(vec![1.0]), None),
            one_column(ColumnValues::F64(vec![1.0]), Some("a")),
            one_column(ColumnValues::F64(vec![2.0]), None),
            one_column(ColumnValues::F64(vec![1.0, 1.0]), None),
            one_column(ColumnValues::I64(vec![1]), None),
            one_column(ColumnValues::Timestamp(vec![Timestamp(1)]), None),
            one_column(ColumnValues::Bool(vec![true]), None),
            one_column(ColumnValues::Bool(vec![false]), None),
            one_column(
                ColumnValues::Str(StrValues::from_strs(["ab", "c"]).unwrap()),
                None,
            ),
            one_column(
                ColumnValues::Str(StrValues::from_strs(["a", "bc"]).unwrap()),
                None,
            ),
            Dataset::new(vec![Column::new("b", ColumnValues::F64(vec![1.0]))], None).unwrap(),
        ];
        let hashes: Vec<u64> = datasets.iter().map(hash).collect();
        for (i, a) in hashes.iter().enumerate() {
            for (j, b) in hashes.iter().enumerate().skip(i + 1) {
                assert_ne!(a, b, "datasets {i} and {j}: {:?}", datasets.get(i));
            }
        }
    }

    #[test]
    fn every_nan_hashes_the_same() {
        let other_nan = f64::from_bits(f64::NAN.to_bits() ^ 1);
        assert!(other_nan.is_nan(), "still a NaN");
        assert_eq!(
            hash(&one_column(ColumnValues::F64(vec![other_nan]), None)),
            hash(&one_column(ColumnValues::F64(vec![f64::NAN]), None)),
            "NaN payloads"
        );
    }
}
