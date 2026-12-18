//! Stable DESIGN §7 output hashing for node recordings and replays.
//!
//! Uses the exact 64-bit FNV-1a layout of `achart-core`'s `Graph::outputs_hash`, so a recording's
//! combined output hash matches `Graph::outputs_hash` bit for bit on a single-node graph and
//! canonicalizes every `NaN` bit pattern (DESIGN §7).

use achart_core::{
    Change, Column, ColumnMeta, ColumnType, ColumnValues, Dataset, LicenceRule, Precision, Unit,
};

/// Added to a column's type tag when a validity bitmap follows it (ADR 0015).
const WITH_VALIDITY: u8 = 0x80;

/// Added to a column's type tag when non-default metadata follows it (ADR 0016).
const WITH_META: u8 = 0x40;

/// Computes the DESIGN §7 stable FNV-1a hash of a single [`Dataset`].
///
/// The hash covers the row count, column names, types, validity bitmaps, metadata, decoded
/// values (with every `NaN` canonicalized), and key column name. It is identical on every
/// platform and distinguishes `-0.0` from `0.0`.
#[must_use]
pub fn dataset_hash(dataset: &Dataset) -> u64 {
    let mut hasher = StableHasher::new();
    hasher.write_dataset(dataset);
    hasher.finish()
}

/// Computes the combined DESIGN §7 stable FNV-1a hash of a node's output ports.
///
/// For a single-node graph, this matches `Graph::outputs_hash` bit for bit. Empty (`None`) ports
/// contribute a presence byte so `[None]` and `[]` hash differently.
#[must_use]
pub fn outputs_hash(outputs: &[Option<&Dataset>]) -> u64 {
    let mut hasher = StableHasher::new();
    for output in outputs {
        hasher.write_present(output.is_some());
        if let Some(dataset) = output {
            hasher.write_dataset(dataset);
        }
    }
    hasher.finish()
}

/// Stable FNV-1a hash of a slice of [`Change`] values, canonicalizing `NaN` bit patterns.
///
/// Used to compare raw output changes on an unanchored port (a mid-session recording started
/// without initial output snapshots before that port's first reset).
pub(crate) fn changes_hash(changes: &[Change]) -> u64 {
    let mut hasher = StableHasher::new();
    hasher.write_len(changes.len());
    for change in changes {
        match change {
            Change::Reset(dataset) => {
                hasher.write_bytes(&[0]);
                hasher.write_dataset(dataset);
            }
            Change::Append(dataset) => {
                hasher.write_bytes(&[1]);
                hasher.write_dataset(dataset);
            }
            Change::UpdateLast(dataset) => {
                hasher.write_bytes(&[2]);
                hasher.write_dataset(dataset);
            }
            Change::Revise { rows, with } => {
                hasher.write_bytes(&[3]);
                hasher.write_len(rows.start);
                hasher.write_len(rows.end);
                hasher.write_dataset(with);
            }
        }
    }
    hasher.finish()
}

/// 64-bit FNV-1a hasher matching `achart_core::hash::StableHasher`.
#[derive(Clone, Copy, Debug)]
struct StableHasher(u64);

impl StableHasher {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn finish(self) -> u64 {
        self.0
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_present(&mut self, present: bool) {
        self.write_bytes(&[u8::from(present)]);
    }

    fn write_len(&mut self, len: usize) {
        self.write_u64(u64::try_from(len).unwrap_or(u64::MAX));
    }

    fn write_str(&mut self, s: &str) {
        self.write_len(s.len());
        self.write_bytes(s.as_bytes());
    }

    fn write_dataset(&mut self, dataset: &Dataset) {
        self.write_len(dataset.row_count());
        self.write_len(dataset.columns().len());
        for column in dataset.columns() {
            self.write_str(&column.name);
            self.write_column(column);
        }
        self.write_present(dataset.key().is_some());
        if let Some(key) = dataset.key() {
            self.write_str(&key.name);
        }
    }

    fn write_column(&mut self, column: &Column) {
        let mut tag = type_tag(column.values.column_type());
        if column.validity.is_some() {
            tag |= WITH_VALIDITY;
        }
        let has_meta = column.meta != ColumnMeta::default();
        if has_meta {
            tag |= WITH_META;
        }
        self.write_bytes(&[tag]);
        if let Some(validity) = &column.validity {
            self.write_bytes(validity.as_bytes());
        }
        if has_meta {
            self.write_meta(&column.meta);
        }
        self.write_values(&column.values);
    }

    fn write_meta(&mut self, meta: &ColumnMeta) {
        match meta.precision {
            Precision::Auto => self.write_bytes(&[0]),
            Precision::Decimals(decimals) => self.write_bytes(&[1, decimals]),
            Precision::Step(step) => {
                self.write_bytes(&[2]);
                self.write_u64(canonical_bits(step));
            }
        }
        match &meta.unit {
            Unit::None => self.write_bytes(&[0]),
            Unit::Percent => self.write_bytes(&[1]),
            Unit::Label(label) => {
                self.write_bytes(&[2]);
                self.write_str(label);
            }
        }
        self.write_bytes(&[
            rule_byte(meta.licence.export),
            rule_byte(meta.licence.redistribute),
        ]);
    }

    fn write_values(&mut self, values: &ColumnValues) {
        match values {
            ColumnValues::F64(values) => {
                for &value in values {
                    self.write_u64(canonical_bits(value));
                }
            }
            ColumnValues::I64(values) => {
                for &value in values {
                    self.write_bytes(&value.to_le_bytes());
                }
            }
            ColumnValues::Timestamp(values) => {
                for value in values {
                    self.write_bytes(&value.0.to_le_bytes());
                }
            }
            ColumnValues::Str(values) => {
                for row in 0..values.len() {
                    self.write_str(values.get(row).unwrap_or_default());
                }
            }
            ColumnValues::Bool(values) => {
                for &value in values {
                    self.write_bytes(&[u8::from(value)]);
                }
            }
        }
    }
}

const fn rule_byte(rule: LicenceRule) -> u8 {
    match rule {
        LicenceRule::Allowed => 0,
        LicenceRule::Forbidden => 1,
    }
}

const fn type_tag(column_type: ColumnType) -> u8 {
    match column_type {
        ColumnType::F64 => 0,
        ColumnType::I64 => 1,
        ColumnType::Timestamp => 2,
        ColumnType::Str => 3,
        ColumnType::Bool => 4,
    }
}

pub(crate) const fn canonical_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        value.to_bits()
    }
}
