//! Reading a node's input datasets and building its output datasets.

use achart_core::{
    Column, ColumnMeta, ColumnValues, Dataset, DatasetError, NodeError, StrValues, Timestamp,
    Validity,
};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

/// The time key of `input`, which the error calls `what`.
///
/// # Errors
///
/// When `input` has no time key, which the graph's schema check rules out.
pub(crate) fn time_key<'a>(input: &'a Dataset, what: &str) -> Result<&'a [Timestamp], NodeError> {
    let Some(ColumnValues::Timestamp(times)) = input.key().map(|key| &key.values) else {
        return Err(NodeError {
            message: format!("the {what} have no time key"),
        });
    };
    Ok(times)
}

/// The timestamp column called `name` of `input`, which the error calls `what`.
///
/// # Errors
///
/// When `input` lacks it, which the graph's schema check rules out.
pub(crate) fn timestamp_column<'a>(
    input: &'a Dataset,
    name: &str,
    what: &str,
) -> Result<&'a [Timestamp], NodeError> {
    let Some(ColumnValues::Timestamp(times)) = input.column(name).map(|column| &column.values)
    else {
        return Err(NodeError {
            message: format!("the {what} have no timestamp column `{name}`"),
        });
    };
    Ok(times)
}

/// The `f64` column called `name` of `input`, which the error calls `what`.
///
/// # Errors
///
/// When `input` lacks it, which the graph's schema check rules out.
pub(crate) fn f64_column<'a>(
    input: &'a Dataset,
    name: &str,
    what: &str,
) -> Result<F64Column<'a>, NodeError> {
    let Some((column, ColumnValues::F64(values))) =
        input.column(name).map(|column| (column, &column.values))
    else {
        return Err(NodeError {
            message: format!("the {what} have no f64 column `{name}`"),
        });
    };
    Ok(F64Column { column, values })
}

/// The timestamp column called `name` of `input`, read with its missing rows, which the error
/// calls `what`.
///
/// # Errors
///
/// When `input` lacks it, which the graph's schema check rules out.
pub(crate) fn optional_timestamp_column<'a>(
    input: &'a Dataset,
    name: &str,
    what: &str,
) -> Result<OptionalColumn<'a, Timestamp>, NodeError> {
    let Some((column, ColumnValues::Timestamp(values))) =
        input.column(name).map(|column| (column, &column.values))
    else {
        return Err(NodeError {
            message: format!("the {what} have no timestamp column `{name}`"),
        });
    };
    Ok(OptionalColumn { column, values })
}

/// The `bool` column called `name` of `input`, read with its missing rows, which the error calls
/// `what`.
///
/// # Errors
///
/// When `input` lacks it or it holds something else.
pub(crate) fn optional_bool_column<'a>(
    input: &'a Dataset,
    name: &str,
    what: &str,
) -> Result<OptionalColumn<'a, bool>, NodeError> {
    let Some((column, ColumnValues::Bool(values))) =
        input.column(name).map(|column| (column, &column.values))
    else {
        return Err(NodeError {
            message: format!("the {what} have no bool column `{name}`"),
        });
    };
    Ok(OptionalColumn { column, values })
}

/// The `i64` column called `name` of `input`, read with its missing rows, which the error calls
/// `what`.
///
/// # Errors
///
/// When `input` lacks it, which the graph's schema check rules out.
pub(crate) fn optional_i64_column<'a>(
    input: &'a Dataset,
    name: &str,
    what: &str,
) -> Result<OptionalColumn<'a, i64>, NodeError> {
    let Some((column, ColumnValues::I64(values))) =
        input.column(name).map(|column| (column, &column.values))
    else {
        return Err(NodeError {
            message: format!("the {what} have no i64 column `{name}`"),
        });
    };
    Ok(OptionalColumn { column, values })
}

/// A column of timestamps, integers or bools that gives no value for a missing row.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OptionalColumn<'a, T> {
    column: &'a Column,
    values: &'a [T],
}

impl<T: Copy> OptionalColumn<'_, T> {
    /// The value of `row`, or `None` if the row is missing or past the last row.
    pub(crate) fn get(self, row: usize) -> Option<T> {
        let value = *self.values.get(row)?;
        self.column.is_valid(row).then_some(value)
    }
}

/// An `f64` column that gives no value for a missing row, nor for NaN or an infinity.
///
/// Series draw NaN as a gap, as they do a missing row (ADR 0015). A NaN price added to the
/// broker's cash would make every later profit NaN, and a NaN average compares as neither above
/// nor below the other, so both nodes read such a value as missing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct F64Column<'a> {
    column: &'a Column,
    values: &'a [f64],
}

impl<'a> F64Column<'a> {
    /// The column's metadata.
    pub(crate) fn meta(self) -> &'a ColumnMeta {
        &self.column.meta
    }

    /// Whether `row` exists and isn't missing. Its value may still be NaN or an infinity, which
    /// [`get`](Self::get) reads as no value.
    pub(crate) fn has_value(self, row: usize) -> bool {
        self.column.is_valid(row)
    }

    /// The value of `row`, or `None` if the row is missing, isn't finite or is past the last
    /// row.
    pub(crate) fn get(self, row: usize) -> Option<f64> {
        let value = *self.values.get(row)?;
        (self.column.is_valid(row) && value.is_finite()).then_some(value)
    }
}

/// An `f64` column called `name`, missing where a value is `None`.
///
/// A missing row stores 0 as its placeholder, as the indicators' outputs do: NaN would make the
/// dataset unequal to itself (ADR 0015).
pub(crate) fn optional_f64(name: &str, values: &[Option<f64>], meta: ColumnMeta) -> Column {
    let placeholders = values.iter().map(|value| value.unwrap_or(0.0)).collect();
    let validity = Validity::from_bools(values.iter().map(Option::is_some));
    Column::with_validity(name, ColumnValues::F64(placeholders), validity).with_meta(meta)
}

/// An `f64` column called `name` that is missing in all of its `len` rows.
///
/// It makes the bits of the validity at once, as all zero, which is faster than row by row. They
/// always have the length that `from_bytes` asks for, so the default is never used.
pub(crate) fn missing_f64(name: &str, len: usize) -> Column {
    let validity = Validity::from_bytes(&vec![0; len.div_ceil(8)], len).unwrap_or_default();
    Column::with_validity(name, ColumnValues::F64(vec![0.0; len]), validity)
}

/// A timestamp column called `name`, missing where a value is `None`.
pub(crate) fn optional_timestamp(name: &str, values: &[Option<Timestamp>]) -> Column {
    let placeholders = values
        .iter()
        .map(|value| value.unwrap_or(Timestamp(0)))
        .collect();
    let validity = Validity::from_bools(values.iter().map(Option::is_some));
    Column::with_validity(name, ColumnValues::Timestamp(placeholders), validity)
}

/// A `bool` column called `name`, missing where a value is `None`.
pub(crate) fn optional_bool(name: &str, values: &[Option<bool>]) -> Column {
    let placeholders = values.iter().map(|value| value.unwrap_or(false)).collect();
    let validity = Validity::from_bools(values.iter().map(Option::is_some));
    Column::with_validity(name, ColumnValues::Bool(placeholders), validity)
}

/// A string column called `name`, missing where a value is `None`.
///
/// # Errors
///
/// When there are more distinct strings than a column can hold.
pub(crate) fn optional_str<'a>(
    name: &str,
    values: impl Iterator<Item = Option<&'a str>> + Clone,
) -> Result<Column, NodeError> {
    let validity = Validity::from_bools(values.clone().map(|value| value.is_some()));
    let strings = StrValues::from_strs(values.map(Option::unwrap_or_default));
    let strings = strings.ok_or_else(|| NodeError {
        message: format!("the column `{name}` has too many different strings"),
    })?;
    Ok(Column::with_validity(
        name,
        ColumnValues::Str(strings),
        validity,
    ))
}

/// A dataset of `columns` keyed by `time`, the first of them, which the error calls `what`.
///
/// # Errors
///
/// When the columns differ in length or the times are out of order. Neither happens for times
/// taken in order from an input's key.
pub(crate) fn keyed_by_time(columns: Vec<Column>, what: &str) -> Result<Dataset, NodeError> {
    Dataset::new(columns, Some("time")).map_err(|error: DatasetError| NodeError {
        message: format!("couldn't build the {what}: {error}"),
    })
}

/// The error for a node that got `got` inputs instead of `expected`.
pub(crate) fn wrong_input_count(node: &str, expected: usize, got: usize) -> NodeError {
    NodeError {
        message: format!("{node} has {expected} inputs, got {got}"),
    }
}
