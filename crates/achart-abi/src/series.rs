//! The series role's values: what a series binds, and what it draws (ADR 0065).
//!
//! A series plugin answers Bind with a [`Bound`] and Draw series with a [`Drawn`] of
//! `achart-series`. The requests and responses that carry them are in the `message` module;
//! this module writes and reads what they hold. Commands, paints and shapes are encoded as the
//! tool role encodes them (ADR 0048), and schemas as the compute role's Ports encode them.

use achart_core::ColumnType;
use achart_series::{Bound, Drawn, LegendValue, RowShape};
use achart_view::{AxisFit, FitColumn, Shape};

use crate::DecodeError;
use crate::data::{read_schema, write_schema};
use crate::read::{Reader, malformed};
use crate::tool::{
    RECT_TAG, command_bytes, read_commands, read_list, read_list_min_bytes, read_paint, read_rect,
    read_shape, shape_bytes, write_command, write_paint, write_shape,
};
use crate::write::{FIXARRAY_2, Writer, array_len_bytes, uint_bytes};

/// Minimum wire bytes of a `[row, shape]` pair: fixarray(2) (1) + fixint (1) + Disc (2 + 11 + 5).
const ROW_SHAPE_MIN_BYTES: usize = 20;

/// Writes `inputs: [schema, ...], fit: [[input, column], ...], include: [f64, ...],
/// legend: [[input, column, label, paint], ...]` into the caller's array.
pub(crate) fn write_bound(writer: &mut Writer, bound: &Bound) {
    writer.array(bound.inputs.len());
    for schema in &bound.inputs {
        write_schema(writer, schema);
    }
    writer.array(bound.fit.columns.len());
    for column in &bound.fit.columns {
        writer.array(2);
        writer.uint(index(column.input));
        writer.str(&column.column);
    }
    writer.array(bound.fit.include.len());
    for &value in &bound.fit.include {
        writer.f64(value);
    }
    writer.array(bound.legend.len());
    for value in &bound.legend {
        writer.array(4);
        writer.uint(index(value.input));
        writer.str(&value.column);
        writer.str(&value.label);
        write_paint(writer, value.paint);
    }
}

/// Reads what [`write_bound`] wrote. A series reads at least one input, the main one, keyed by
/// time, and its fit and legend name only inputs it reads.
pub(crate) fn read_bound(reader: &mut Reader<'_>) -> Result<Bound, DecodeError> {
    const EXPECTED_INPUTS: &str = "a series' inputs: at least one schema, the first keyed by time";
    let at = reader.at();
    let inputs = read_list(reader, EXPECTED_INPUTS, read_schema)?;
    let main_key = inputs.first().and_then(|main| main.key);
    if main_key != Some(ColumnType::Timestamp) {
        return Err(malformed(EXPECTED_INPUTS, at));
    }
    let count = inputs.len();
    let columns = read_list(reader, "the columns an axis fits: an array", |reader| {
        reader.fields(2, "a column an axis fits: [input, column]")?;
        Ok(FitColumn {
            input: read_input(reader, count)?,
            column: reader.str("a column's name: a str")?.into(),
        })
    })?;
    let include = read_list(reader, "values an axis includes: an array", |reader| {
        reader.f64("a value an axis includes: an f64")
    })?;
    let legend = read_list(reader, "a legend: an array", |reader| {
        reader.fields(4, "a legend value: [input, column, label, paint]")?;
        Ok(LegendValue {
            input: read_input(reader, count)?,
            column: reader.str("a column's name: a str")?.into(),
            label: reader.str("a legend label: a str")?.into(),
            paint: read_paint(reader)?,
        })
    })?;
    Ok(Bound {
        inputs,
        fit: AxisFit { columns, include },
        legend,
    })
}

/// Reads the position of one of a series' `count` inputs.
fn read_input(reader: &mut Reader<'_>, count: usize) -> Result<usize, DecodeError> {
    const EXPECTED: &str = "an input: the position of one of the series' inputs";
    let at = reader.at();
    let input = reader.uint(EXPECTED)?;
    usize::try_from(input)
        .ok()
        .filter(|&input| input < count)
        .ok_or(malformed(EXPECTED, at))
}

/// Exact encoded byte length of `Response::SeriesDrawn(drawn)`.
pub(crate) fn series_drawn_bytes(drawn: &Drawn) -> usize {
    let commands = drawn
        .commands
        .iter()
        .map(command_bytes)
        .fold(0_usize, usize::saturating_add);
    let shapes = drawn
        .shapes
        .iter()
        .map(|shape| {
            1_usize
                .saturating_add(uint_bytes(index(shape.row)))
                .saturating_add(shape_bytes(shape.shape))
        })
        .fold(0_usize, usize::saturating_add);
    2_usize
        .saturating_add(array_len_bytes(drawn.commands.len()))
        .saturating_add(commands)
        .saturating_add(array_len_bytes(drawn.shapes.len()))
        .saturating_add(shapes)
}

/// Writes `commands: [command, ...], shapes: [[row, shape], ...]` into the caller's array.
pub(crate) fn write_series_drawn(writer: &mut Writer, drawn: &Drawn) {
    writer.array(drawn.commands.len());
    for command in &drawn.commands {
        write_command(writer, command);
    }
    writer.array(drawn.shapes.len());
    for shape in &drawn.shapes {
        writer.raw(&[FIXARRAY_2]);
        writer.uint(index(shape.row));
        write_shape(writer, shape.shape);
    }
}

/// Reads what [`write_series_drawn`] wrote.
pub(crate) fn read_series_drawn(reader: &mut Reader<'_>) -> Result<Drawn, DecodeError> {
    Ok(Drawn {
        commands: read_commands(reader)?,
        shapes: read_list_min_bytes(
            reader,
            "a series' shapes: an array",
            ROW_SHAPE_MIN_BYTES,
            read_row_shape,
        )?,
    })
}

#[inline]
fn read_row_shape(reader: &mut Reader<'_>) -> Result<RowShape, DecodeError> {
    if let Some(row) = reader.row_rect_header(RECT_TAG) {
        return Ok(RowShape {
            row,
            shape: Shape::Rect(read_rect(reader)?),
        });
    }
    read_other_row_shape(reader)
}

#[inline(never)]
fn read_other_row_shape(reader: &mut Reader<'_>) -> Result<RowShape, DecodeError> {
    const EXPECTED: &str = "a row's shape: [row, shape]";
    reader.fields(2, EXPECTED)?;
    let at = reader.at();
    let row =
        usize::try_from(reader.uint(EXPECTED)?).map_err(|_overflow| malformed(EXPECTED, at))?;
    Ok(RowShape {
        row,
        shape: read_shape(reader)?,
    })
}

/// An input's or a row's position as the wire holds it. Positions fit in a `u64` on every
/// target Rust supports.
fn index(position: usize) -> u64 {
    u64::try_from(position).unwrap_or(u64::MAX)
}

#[cfg(test)]
pub(crate) mod tests;
