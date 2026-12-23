//! The schemas and datasets both indicators share. Each reads one `f64` column of a time-keyed
//! input and writes one value per time.
//!
//! Both indicators read a missing input row as having no value, and leave an output row missing
//! when they have no value for it (ADR 0015).

use achart_core::settings::{
    OutOfRange, StaticField, StaticGroup, StaticSettingsSchema, StaticStep, StaticTransform,
};
use achart_core::{
    Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Dataset, NodeError, Schema, Settings,
    Timestamp, Validity,
};
use achart_indicator_maths::MAX_LENGTH;
use alloc::format;
use alloc::string::String;
use alloc::vec;

/// The settings of both indicators (ADR 0040, ADR 0062): the `f64` column to average and the
/// primary period in bars.
///
/// Version 1 took periods up to `u32::MAX`. The step to version 2 brings a longer one down to
/// [`MAX_LENGTH`] (ADR 0094).
pub(crate) const SETTINGS: StaticSettingsSchema =
    StaticSettingsSchema::new(&[StaticGroup::inputs(
        "Inputs",
        &[
            StaticField::column("column", "Source", "close", &[ColumnType::F64]),
            StaticField::int("period", "Period", 20, 1..=MAX_LENGTH as i64, 1)
                .primary()
                .with_unit("bars"),
        ],
    )])
    .with_version(2)
    .with_steps(&[
        // Times 1 plus 0 keeps the period. Only the clamp to the field's new range matters.
        StaticStep::to(2).with_transforms(&[StaticTransform::linear_map(
            "period",
            1.0,
            0.0,
            OutOfRange::Clamp,
        )]),
    ]);

/// The indicator `new` builds from `settings`, which [`SETTINGS`] describes.
///
/// # Errors
///
/// The message of the setting that is missing or of another type, or of a period outside 1
/// to [`MAX_LENGTH`].
pub(crate) fn from_settings<T>(
    settings: &Settings,
    new: fn(String, u32) -> Option<T>,
) -> Result<T, String> {
    let column = settings.str("column")?;
    // `new` refuses 0, so a period outside `u32` becomes 0 and gets the same error.
    let period = u32::try_from(settings.int("period")?).unwrap_or(0);
    new(column.into(), period).ok_or_else(|| format!("the period must be from 1 to {MAX_LENGTH}"))
}

/// What an indicator of `column` needs: that `f64` column and a time key of any name.
pub(crate) fn input_schema(column: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(column, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: vec![],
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
        tags: vec![],
    }
}

/// The time key and the `f64` column called `name` of `input`.
///
/// # Errors
///
/// When `input` lacks either. It doesn't happen in practice, because the graph checks the input
/// against [`input_schema`] when it is connected.
pub(crate) fn time_and_values<'a>(
    input: &'a Dataset,
    name: &str,
) -> Result<(&'a [Timestamp], F64Column<'a>), NodeError> {
    let Some(ColumnValues::Timestamp(times)) = input.key().map(|key| &key.values) else {
        return Err(NodeError {
            message: String::from("the input has no time key"),
        });
    };
    let Some((column, ColumnValues::F64(values))) = input.column(name).map(|c| (c, &c.values))
    else {
        return Err(NodeError {
            message: format!("the input has no f64 column `{name}`"),
        });
    };
    Ok((times, F64Column { column, values }))
}

/// The `f64` column an indicator reads, which gives no value for a missing row instead of its
/// placeholder.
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

    /// Number of rows.
    pub(crate) fn len(self) -> usize {
        self.values.len()
    }

    /// The value of `row`, or `None` if the row is missing or past the last row.
    pub(crate) fn get(self, row: usize) -> Option<f64> {
        let value = *self.values.get(row)?;
        self.column.is_valid(row).then_some(value)
    }
}

/// A dataset of [`output_schema`] with the values in a column called `name`, missing where a
/// value is `None`, and with `meta` as that column's metadata.
///
/// A missing row stores 0 as its placeholder. NaN would make the output unequal to itself,
/// because `==` on datasets compares placeholders too (ADR 0015) and NaN never equals NaN.
///
/// # Errors
///
/// When `times` and `values` differ in length or `times` is out of order, neither of which
/// happens for times taken in order from an input's key.
pub(crate) fn output(
    name: &str,
    times: &[Timestamp],
    values: &[Option<f64>],
    meta: ColumnMeta,
) -> Result<Dataset, NodeError> {
    let placeholders = values.iter().map(|value| value.unwrap_or(0.0));
    let validity = Validity::from_bools(values.iter().map(Option::is_some));
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times.to_vec())),
            Column::with_validity(name, ColumnValues::F64(placeholders.collect()), validity)
                .with_meta(meta),
        ],
        Some("time"),
    )
    .map_err(|error| NodeError {
        message: format!("couldn't build the {name} output: {error}"),
    })
}
