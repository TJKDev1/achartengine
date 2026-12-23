//! Schemas, datasets and changes on the wire.

use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Dataset, Licence,
    LicenceRule, Precision, Schema, StrValues, Timestamp, Unit, Validity,
};
use alloc::vec::Vec;

use crate::DecodeError;
use crate::read::Reader;
use crate::write::Writer;

pub(crate) fn write_schema(writer: &mut Writer, schema: &Schema) {
    writer.array(3);
    writer.array(schema.columns.len());
    for column in &schema.columns {
        writer.array(2);
        writer.str(&column.name);
        writer.uint(type_tag(column.column_type).into());
    }
    match schema.key {
        Some(key) => writer.uint(type_tag(key).into()),
        None => writer.nil(),
    }
    writer.array(schema.tags.len());
    for tag in &schema.tags {
        writer.str(tag);
    }
}

pub(crate) fn read_schema(reader: &mut Reader<'_>) -> Result<Schema, DecodeError> {
    reader.fields(3, "a schema: an array of 3 fields")?;
    let len = reader.array("a schema's columns: an array")?;
    let mut columns = reader.vec_for(len);
    for _ in 0..len {
        reader.fields(2, "a column spec: an array of 2 fields")?;
        let name = reader.str("a column name: a str")?;
        columns.push(ColumnSpec::new(name, read_type(reader)?));
    }
    let key = if reader.nil() {
        None
    } else {
        Some(read_type(reader)?)
    };
    let len = reader.array("a schema's tags: an array")?;
    let mut tags = reader.vec_for(len);
    for _ in 0..len {
        tags.push(reader.str("a tag: a str")?.into());
    }
    Ok(Schema { columns, key, tags })
}

pub(crate) fn write_dataset(writer: &mut Writer, dataset: &Dataset) {
    writer.array(2);
    writer.array(dataset.columns().len());
    for column in dataset.columns() {
        writer.array(5);
        writer.str(&column.name);
        writer.uint(type_tag(column.values.column_type()).into());
        write_values(writer, &column.values);
        match &column.validity {
            Some(validity) => {
                writer.bin_len(validity.as_bytes().len());
                writer.raw(validity.as_bytes());
            }
            None => writer.nil(),
        }
        write_meta(writer, &column.meta);
    }
    match dataset.key() {
        Some(key) => writer.str(&key.name),
        None => writer.nil(),
    }
}

pub(crate) fn read_dataset(reader: &mut Reader<'_>) -> Result<Dataset, DecodeError> {
    reader.fields(2, "a dataset: an array of 2 fields")?;
    let len = reader.array("a dataset's columns: an array")?;
    let mut columns = reader.vec_for(len);
    for _ in 0..len {
        reader.fields(5, "a column: an array of 5 fields")?;
        let name = reader.str("a column name: a str")?;
        let column_type = read_type(reader)?;
        let values = read_values(reader, column_type)?;
        let mut column = Column::new(name, values);
        column.validity = read_validity(reader, column.values.len())?;
        column.meta = read_meta(reader)?;
        columns.push(column);
    }
    let key = if reader.nil() {
        None
    } else {
        Some(reader.str("a key column name: a str or nil")?)
    };
    Dataset::new(columns, key).map_err(DecodeError::InvalidDataset)
}

/// The tags of [`Change`]'s variants.
const RESET: u64 = 0;
const APPEND: u64 = 1;
const UPDATE_LAST: u64 = 2;
const REVISE: u64 = 3;

pub(crate) fn write_changes(writer: &mut Writer, changes: &[Change]) {
    writer.array(changes.len());
    for change in changes {
        match change {
            Change::Reset(dataset) => write_tagged(writer, RESET, dataset),
            Change::Append(dataset) => write_tagged(writer, APPEND, dataset),
            Change::UpdateLast(dataset) => write_tagged(writer, UPDATE_LAST, dataset),
            Change::Revise { rows, with } => {
                writer.array(4);
                writer.uint(REVISE);
                writer.uint(row_number(rows.start));
                writer.uint(row_number(rows.end));
                write_dataset(writer, with);
            }
        }
    }
}

pub(crate) fn read_changes(reader: &mut Reader<'_>) -> Result<Vec<Change>, DecodeError> {
    let len = reader.array("a list of changes: an array")?;
    let mut changes = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let fields = reader.array("a change: an array")?;
        let tag = reader.uint("a change's tag: 0 to 3")?;
        changes.push(match (tag, fields) {
            (RESET, 2) => Change::Reset(read_dataset(reader)?),
            (APPEND, 2) => Change::Append(read_dataset(reader)?),
            (UPDATE_LAST, 2) => Change::UpdateLast(read_dataset(reader)?),
            (REVISE, 4) => read_revise(reader)?,
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a change: tag 0 to 3, with its fields",
                    at,
                });
            }
        });
    }
    Ok(changes)
}

/// Writes the changes on each port: `[changes, ...]`.
pub(crate) fn write_port_changes<C: AsRef<[Change]>>(writer: &mut Writer, ports: &[C]) {
    writer.array(ports.len());
    for changes in ports {
        write_changes(writer, changes.as_ref());
    }
}

pub(crate) fn read_port_changes(reader: &mut Reader<'_>) -> Result<Vec<Vec<Change>>, DecodeError> {
    let len = reader.array("the changes on each port: an array")?;
    let mut ports = reader.vec_for(len);
    for _ in 0..len {
        ports.push(read_changes(reader)?);
    }
    Ok(ports)
}

/// Reads a revise's fields after its tag: `start, end, dataset`.
fn read_revise(reader: &mut Reader<'_>) -> Result<Change, DecodeError> {
    let start = read_row(reader)?;
    let end_at = reader.at();
    let end = read_row(reader)?;
    if start > end {
        return Err(DecodeError::Malformed {
            expected: "a revise's end: at least its start",
            at: end_at,
        });
    }
    Ok(Change::Revise {
        rows: start..end,
        with: read_dataset(reader)?,
    })
}

/// Writes `[tag, dataset]`.
fn write_tagged(writer: &mut Writer, tag: u64, dataset: &Dataset) {
    writer.array(2);
    writer.uint(tag);
    write_dataset(writer, dataset);
}

/// Row numbers fit in a `u64` on every target Rust supports.
fn row_number(row: usize) -> u64 {
    u64::try_from(row).unwrap_or(u64::MAX)
}

fn read_row(reader: &mut Reader<'_>) -> Result<usize, DecodeError> {
    let at = reader.at();
    let row = reader.uint("a row number")?;
    usize::try_from(row).map_err(|_overflow| DecodeError::Malformed {
        expected: "a row number that fits in usize",
        at,
    })
}

/// The layout table's type tags. [`read_type`] reads them back, so change both together.
pub(crate) const fn type_tag(column_type: ColumnType) -> u8 {
    match column_type {
        ColumnType::F64 => 0,
        ColumnType::I64 => 1,
        ColumnType::Timestamp => 2,
        ColumnType::Str => 3,
        ColumnType::Bool => 4,
    }
}

pub(crate) fn read_type(reader: &mut Reader<'_>) -> Result<ColumnType, DecodeError> {
    const EXPECTED: &str = "a column type: 0 to 4";
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        0 => Ok(ColumnType::F64),
        1 => Ok(ColumnType::I64),
        2 => Ok(ColumnType::Timestamp),
        3 => Ok(ColumnType::Str),
        4 => Ok(ColumnType::Bool),
        _ => Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        }),
    }
}

fn write_values(writer: &mut Writer, values: &ColumnValues) {
    match values {
        ColumnValues::F64(values) => write_words(writer, values.iter().map(|v| v.to_le_bytes())),
        ColumnValues::I64(values) => write_words(writer, values.iter().map(|v| v.to_le_bytes())),
        ColumnValues::Timestamp(values) => {
            write_words(writer, values.iter().map(|v| v.0.to_le_bytes()));
        }
        ColumnValues::Bool(values) => {
            writer.bin_len(values.len());
            for &value in values {
                writer.raw(&[u8::from(value)]);
            }
        }
        ColumnValues::Str(values) => {
            writer.array(2);
            writer.array(values.dictionary().len());
            for entry in values.dictionary() {
                writer.str(entry);
            }
            writer.bin_len(values.codes().len().saturating_mul(4));
            for code in values.codes() {
                writer.raw(&code.to_le_bytes());
            }
        }
    }
}

/// Writes 8-byte values as one `bin`.
fn write_words(writer: &mut Writer, words: impl ExactSizeIterator<Item = [u8; 8]>) {
    writer.bin_len(words.len().saturating_mul(8));
    for word in words {
        writer.raw(&word);
    }
}

fn read_values(
    reader: &mut Reader<'_>,
    column_type: ColumnType,
) -> Result<ColumnValues, DecodeError> {
    Ok(match column_type {
        ColumnType::F64 => ColumnValues::F64(
            read_words(reader)?
                .iter()
                .map(|&word| canonical(f64::from_le_bytes(word)))
                .collect(),
        ),
        ColumnType::I64 => ColumnValues::I64(
            read_words(reader)?
                .iter()
                .map(|&word| i64::from_le_bytes(word))
                .collect(),
        ),
        ColumnType::Timestamp => ColumnValues::Timestamp(
            read_words(reader)?
                .iter()
                .map(|&word| Timestamp(i64::from_le_bytes(word)))
                .collect(),
        ),
        ColumnType::Bool => {
            const EXPECTED: &str = "a bool column: a bin of bytes 0 or 1";
            let at = reader.at();
            let bytes = reader.bin(EXPECTED)?;
            let values = bytes.iter().map(|&byte| match byte {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            });
            ColumnValues::Bool(
                values
                    .collect::<Option<_>>()
                    .ok_or(DecodeError::Malformed {
                        expected: EXPECTED,
                        at,
                    })?,
            )
        }
        ColumnType::Str => ColumnValues::Str(read_strs(reader)?),
    })
}

/// A column's validity bitmap for `rows` rows: a `bin` of one bit a row, or nil when every row
/// has a value.
fn read_validity(reader: &mut Reader<'_>, rows: usize) -> Result<Option<Validity>, DecodeError> {
    const EXPECTED: &str = "a validity bitmap: a bin of one bit a row, or nil";
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    let bytes = reader.bin(EXPECTED)?;
    Validity::from_bytes(bytes, rows)
        .map(Some)
        .ok_or(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        })
}

/// Writes a column's metadata: nil for the default, or `[precision, unit, licence]`.
fn write_meta(writer: &mut Writer, meta: &ColumnMeta) {
    if *meta == ColumnMeta::default() {
        writer.nil();
        return;
    }
    writer.array(3);
    match meta.precision {
        Precision::Auto => {
            writer.array(1);
            writer.uint(0);
        }
        Precision::Decimals(decimals) => {
            writer.array(2);
            writer.uint(1);
            writer.uint(decimals.into());
        }
        Precision::Step(step) => {
            writer.array(2);
            writer.uint(2);
            writer.f64(step);
        }
    }
    match &meta.unit {
        Unit::None => {
            writer.array(1);
            writer.uint(0);
        }
        Unit::Percent => {
            writer.array(1);
            writer.uint(1);
        }
        Unit::Label(label) => {
            writer.array(2);
            writer.uint(2);
            writer.str(label);
        }
    }
    write_licence(writer, meta.licence);
}

pub(crate) fn write_licence(writer: &mut Writer, licence: Licence) {
    writer.array(2);
    write_rule(writer, licence.export);
    write_rule(writer, licence.redistribute);
}

fn write_rule(writer: &mut Writer, rule: LicenceRule) {
    writer.uint(match rule {
        LicenceRule::Allowed => 0,
        LicenceRule::Forbidden => 1,
    });
}

fn read_meta(reader: &mut Reader<'_>) -> Result<ColumnMeta, DecodeError> {
    if reader.nil() {
        return Ok(ColumnMeta::default());
    }
    reader.fields(3, "a column's metadata: an array of 3 fields, or nil")?;
    Ok(ColumnMeta {
        precision: read_precision(reader)?,
        unit: read_unit(reader)?,
        licence: read_licence(reader)?,
    })
}

fn read_precision(reader: &mut Reader<'_>) -> Result<Precision, DecodeError> {
    const EXPECTED: &str = "a precision: [0], [1, decimals] or [2, step]";
    const DECIMALS: &str = "a precision's decimals: 0 to 255";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    if fields == 0 {
        return Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        });
    }
    let tag = reader.uint(EXPECTED)?;
    match (tag, fields) {
        (0, 1) => Ok(Precision::Auto),
        (1, 2) => {
            let decimals_at = reader.at();
            let decimals = reader.uint(DECIMALS)?;
            u8::try_from(decimals)
                .map(Precision::Decimals)
                .map_err(|_overflow| DecodeError::Malformed {
                    expected: DECIMALS,
                    at: decimals_at,
                })
        }
        (2, 2) => Ok(Precision::Step(canonical(
            reader.f64("a precision's step: an f64")?,
        ))),
        _ => Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        }),
    }
}

fn read_unit(reader: &mut Reader<'_>) -> Result<Unit, DecodeError> {
    const EXPECTED: &str = "a unit: [0], [1] or [2, label]";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    if fields == 0 {
        return Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        });
    }
    let tag = reader.uint(EXPECTED)?;
    match (tag, fields) {
        (0, 1) => Ok(Unit::None),
        (1, 1) => Ok(Unit::Percent),
        (2, 2) => Ok(Unit::Label(reader.str("a unit's label: a str")?.into())),
        _ => Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        }),
    }
}

pub(crate) fn read_licence(reader: &mut Reader<'_>) -> Result<Licence, DecodeError> {
    reader.fields(2, "a licence: [export, redistribute]")?;
    Ok(Licence {
        export: read_rule(reader)?,
        redistribute: read_rule(reader)?,
    })
}

/// Reads a licence rule: 0 allowed or 1 forbidden.
fn read_rule(reader: &mut Reader<'_>) -> Result<LicenceRule, DecodeError> {
    const EXPECTED: &str = "a licence rule: 0 allowed or 1 forbidden";
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        0 => Ok(LicenceRule::Allowed),
        1 => Ok(LicenceRule::Forbidden),
        _ => Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        }),
    }
}

/// A `bin` of 8-byte little-endian values.
fn read_words<'a>(reader: &mut Reader<'a>) -> Result<&'a [[u8; 8]], DecodeError> {
    const EXPECTED: &str = "a column: a bin of 8 bytes a row";
    let at = reader.at();
    let bytes = reader.bin(EXPECTED)?;
    let (words, rest) = bytes.as_chunks::<8>();
    if rest.is_empty() {
        Ok(words)
    } else {
        Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        })
    }
}

fn read_strs(reader: &mut Reader<'_>) -> Result<StrValues, DecodeError> {
    reader.fields(2, "a str column: an array of 2 fields")?;
    let len = reader.array("a str column's dictionary: an array")?;
    let mut dictionary: Vec<&str> = reader.vec_for(len);
    for _ in 0..len {
        dictionary.push(reader.str("a dictionary entry: a str")?);
    }
    let at = reader.at();
    let strs = read_codes(reader, &dictionary)?;
    // Re-encoding drops dictionary entries no row uses. It can't fail, since there are no more
    // distinct strings than u32 codes can tell apart; the error only fills the `None` arm.
    StrValues::from_strs(strs).ok_or(DecodeError::Malformed {
        expected: BAD_CODE,
        at,
    })
}

const BAD_CODE: &str = "a str column's codes: each below the dictionary's length";

/// Reads a str column's codes and looks each one up in `dictionary`.
fn read_codes<'a>(
    reader: &mut Reader<'_>,
    dictionary: &[&'a str],
) -> Result<Vec<&'a str>, DecodeError> {
    const BAD_LEN: &str = "a str column's codes: a bin of 4 bytes a row";
    let at = reader.at();
    let (codes, rest) = reader.bin(BAD_LEN)?.as_chunks::<4>();
    if !rest.is_empty() {
        return Err(DecodeError::Malformed {
            expected: BAD_LEN,
            at,
        });
    }
    codes
        .iter()
        .map(|&code| {
            let index = usize::try_from(u32::from_le_bytes(code)).ok()?;
            dictionary.get(index).copied()
        })
        .collect::<Option<Vec<&str>>>()
        .ok_or(DecodeError::Malformed {
            expected: BAD_CODE,
            at,
        })
}

/// Every NaN as the same NaN (ADR 0005).
pub(crate) const fn canonical(value: f64) -> f64 {
    if value.is_nan() { f64::NAN } else { value }
}

#[cfg(test)]
mod tests;
