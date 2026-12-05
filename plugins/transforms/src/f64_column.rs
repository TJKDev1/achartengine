//! Reading an `f64` input column so that a missing row has no value instead of its placeholder.

use achart_core::{Column, ColumnMeta, ColumnValues, Dataset, NodeError, Validity};
use alloc::format;
use alloc::vec::Vec;

/// An `f64` column of a transform's input.
#[derive(Clone, Copy, Debug)]
pub(crate) struct F64Column<'a> {
    column: &'a Column,
    values: &'a [f64],
}

impl<'a> F64Column<'a> {
    /// The `f64` column called `name` of `input`.
    ///
    /// # Errors
    ///
    /// When `input` lacks it. It doesn't happen in practice, because the graph checks the input
    /// against the transform's input schema when it is connected.
    pub(crate) fn read(input: &'a Dataset, name: &str) -> Result<Self, NodeError> {
        let Some((column, ColumnValues::F64(values))) =
            input.column(name).map(|column| (column, &column.values))
        else {
            return Err(NodeError {
                message: format!("the input has no f64 column `{name}`"),
            });
        };
        Ok(Self { column, values })
    }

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

/// An output column called `name`, missing where a value is `None`, with `meta` as its metadata.
///
/// A missing row stores 0 as its placeholder. NaN would make the output unequal to itself,
/// because `==` on datasets compares placeholders too (ADR 0015) and NaN never equals NaN.
pub(crate) fn output_column(name: &str, values: &[Option<f64>], meta: ColumnMeta) -> Column {
    let placeholders: Vec<f64> = values.iter().map(|value| value.unwrap_or(0.0)).collect();
    let validity = Validity::from_bools(values.iter().map(Option::is_some));
    Column::with_validity(name, ColumnValues::F64(placeholders), validity).with_meta(meta)
}
