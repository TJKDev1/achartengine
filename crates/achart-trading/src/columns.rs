//! Reading the columns of an input, and building output datasets.

use achart_core::{
    Column, ColumnMeta, ColumnValues, Dataset, DatasetError, NodeError, Timestamp, Validity,
};
use alloc::format;
use alloc::vec::Vec;

/// The time key of `input`.
///
/// # Errors
///
/// When `input` has no time key, which the graph's schema check rules out.
pub(crate) fn times<'a>(input: &'a Dataset, what: &str) -> Result<&'a [Timestamp], NodeError> {
    match input.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => Ok(times),
        _ => Err(NodeError {
            message: format!("the {what} have no time key"),
        }),
    }
}

/// The `f64` column called `name` of `input`.
///
/// # Errors
///
/// When `input` lacks it, which the graph's schema check rules out.
pub(crate) fn f64_column<'a>(
    input: &'a Dataset,
    name: &str,
    what: &str,
) -> Result<F64Column<'a>, NodeError> {
    match input.column(name).map(|column| (column, &column.values)) {
        Some((column, ColumnValues::F64(values))) => Ok(F64Column { column, values }),
        _ => Err(NodeError {
            message: format!("the {what} have no f64 column `{name}`"),
        }),
    }
}

/// An `f64` column that gives no value for a missing row instead of its placeholder.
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

    /// The value of `row`, or `None` if the row is missing or past the last row.
    pub(crate) fn get(self, row: usize) -> Option<f64> {
        let value = *self.values.get(row)?;
        self.column.is_valid(row).then_some(value)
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

/// A dataset of `columns` keyed by `time`, the first of them.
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

/// A [`NodeError`] saying a node got the wrong number of inputs.
pub(crate) fn wrong_input_count(node: &str, expected: usize, got: usize) -> NodeError {
    NodeError {
        message: format!("{node} has {expected} inputs, got {got}"),
    }
}
