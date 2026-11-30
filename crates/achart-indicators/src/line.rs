//! The schemas and datasets both indicators share. Each reads one `f64` column of a time-keyed
//! input and writes one value per time.

use achart_core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Dataset, NodeError, Schema, Timestamp,
};
use alloc::format;
use alloc::string::String;
use alloc::vec;

/// What an indicator of `column` needs: that `f64` column and a time key of any name.
pub(crate) fn input_schema(column: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(column, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
    }
}

/// What an indicator writes: `time` and its values in a column called `name`, keyed by `time`.
pub(crate) fn output_schema(name: &str) -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new(name, ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
    }
}

/// The time key and the `f64` column called `column` of `input`.
///
/// # Errors
///
/// When `input` lacks either. It doesn't happen in practice, because the graph checks the input
/// against [`input_schema`] when it is connected.
pub(crate) fn time_and_values<'a>(
    input: &'a Dataset,
    column: &str,
) -> Result<(&'a [Timestamp], &'a [f64]), NodeError> {
    let Some(ColumnValues::Timestamp(times)) = input.key().map(|key| &key.values) else {
        return Err(NodeError {
            message: String::from("the input has no time key"),
        });
    };
    let Some(ColumnValues::F64(values)) = input.column(column).map(|c| &c.values) else {
        return Err(NodeError {
            message: format!("the input has no f64 column `{column}`"),
        });
    };
    Ok((times, values))
}

/// A dataset of [`output_schema`] with the values in a column called `name`.
///
/// # Errors
///
/// When `times` and `values` differ in length or `times` is out of order, neither of which
/// happens for times taken in order from an input's key.
pub(crate) fn output(
    name: &str,
    times: &[Timestamp],
    values: &[f64],
) -> Result<Dataset, NodeError> {
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times.to_vec())),
            Column::new(name, ColumnValues::F64(values.to_vec())),
        ],
        Some("time"),
    )
    .map_err(|error| NodeError {
        message: format!("couldn't build the {name} output: {error}"),
    })
}
