//! What a y-axis fits: the columns each series on it declared at Bind, and the values it must
//! include, read from the series' input datasets (ADR 0065).
//!
//! A series says what its axis fits as data, an [`AxisFit`] its Bind returns once, so the host
//! fits every series on an axis before it draws any of them and calls no series per frame to
//! do it.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use achart_core::{BLOCK_SIZE, Column, ColumnValues, Dataset, F64Blocks};

use crate::viewport::Viewport;

/// What a series asks of the axis it is placed on, as its Bind returns it: the columns whose
/// values in view the axis fits, and values the axis includes whatever is in view.
///
/// Candles fit their `high` and `low`, a line its one column, and a histogram its column and a
/// base of 0 in [`include`](Self::include).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisFit {
    /// The columns to fit, each of one of the series' inputs.
    pub columns: Vec<FitColumn>,
    /// Values the axis includes while the series shows anything, such as a histogram's base.
    pub include: Vec<f64>,
}

/// A column a series' axis fits: column `column` of the series' input number `input`, counting
/// from 0 for the main input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FitColumn {
    /// The input, by its position in the series' bound outputs.
    pub input: usize,
    /// The column's name in the input's dataset.
    pub column: String,
}

/// How an axis maps values to pixels, which decides the values it can fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisScale {
    /// A [`LinearScale`](crate::LinearScale): equal differences get equal distances.
    Linear,
    /// A [`LogScale`](crate::LogScale): equal ratios get equal distances. Only values above
    /// zero have a logarithm, so the axis fits no others.
    Log,
}

/// One series on an axis, for fitting the axis: what it declared, and the dataset of each of
/// its inputs.
#[derive(Clone, Copy, Debug)]
pub struct SeriesFit<'a> {
    /// What the series' Bind declared.
    pub fit: &'a AxisFit,
    /// The dataset of each input, in the order of the series' inputs: the graph's
    /// [`output`](achart_core::Graph::output) for each bound output. `None` for an output with
    /// no dataset.
    pub inputs: &'a [Option<&'a Dataset>],
}

impl SeriesFit<'_> {
    /// The lowest and the highest finite value the series asks an axis on `scale` to fit in
    /// `viewport`, or `None` if it has none.
    ///
    /// A series counts once every input has rows and its main input has a row in view, since
    /// otherwise it draws nothing. Each column is read over the rows in view of its own input,
    /// so inputs with different keys can be fitted together; an input not keyed by time, such
    /// as a volume profile keyed by price, is read whole. Missing values, columns that aren't
    /// numbers, and columns or inputs the series doesn't have are skipped. A log axis also skips
    /// values at or below zero, in columns and in [`include`](AxisFit::include) alike, so a
    /// histogram's base of 0 doesn't count there.
    #[must_use]
    pub fn extent(&self, viewport: &Viewport, scale: AxisScale) -> Option<(f64, f64)> {
        let mut main = None;
        for input in self.inputs {
            let dataset = (*input)?;
            if dataset.row_count() == 0 {
                return None;
            }
            if main.is_none() {
                main = Some(dataset);
            }
        }
        if rows_in_view(main?, viewport).is_empty() {
            return None;
        }
        let floor = scale.floor();
        let mut bounds = (f64::INFINITY, f64::NEG_INFINITY);
        for fitted in &self.fit.columns {
            let Some(dataset) = self.inputs.get(fitted.input).copied().flatten() else {
                continue;
            };
            let Some(column) = dataset.column(&fitted.column) else {
                continue;
            };
            let rows = rows_in_view(dataset, viewport);
            extend_column_bounds(
                column,
                dataset.f64_blocks(&fitted.column),
                rows,
                floor,
                &mut bounds,
            );
        }
        extend_f64_slice(&self.fit.include, floor, &mut bounds);
        (bounds.0 <= bounds.1).then_some(bounds)
    }
}

impl AxisScale {
    /// Exclusive lower bound of values the scale can place.
    const fn floor(self) -> f64 {
        match self {
            Self::Linear => f64::NEG_INFINITY,
            Self::Log => 0.0,
        }
    }
}

/// Extends `bounds` with the drawable finite numbers of `column` in `rows`, skipping interior
/// [`F64Blocks`] when their summary lies above `floor` and falling back to a tight slice scan for
/// dense `f64` edges or a shared loop for validity bitmaps and integers.
fn extend_column_bounds(
    column: &Column,
    blocks: Option<F64Blocks<'_>>,
    rows: Range<usize>,
    floor: f64,
    bounds: &mut (f64, f64),
) {
    let Some(blocks) = blocks else {
        extend_column_rows(column, rows, floor, bounds);
        return;
    };
    let first = rows.start.div_ceil(BLOCK_SIZE);
    let end = (rows.end / BLOCK_SIZE).min(blocks.len());
    if first >= end {
        extend_column_rows(column, rows, floor, bounds);
        return;
    }
    extend_column_rows(column, rows.start..first * BLOCK_SIZE, floor, bounds);
    for block_index in first..end {
        let Some(block) = blocks.get(block_index) else {
            continue;
        };
        if block.max > floor {
            if block.min > floor {
                if block.min < bounds.0 {
                    bounds.0 = block.min;
                }
                if block.max > bounds.1 {
                    bounds.1 = block.max;
                }
            } else {
                let start = block_index * BLOCK_SIZE;
                extend_column_rows(column, start..start + BLOCK_SIZE, floor, bounds);
            }
        }
    }
    extend_column_rows(column, end * BLOCK_SIZE..rows.end, floor, bounds);
}

fn extend_column_rows(column: &Column, rows: Range<usize>, floor: f64, bounds: &mut (f64, f64)) {
    if column.validity.is_none()
        && let ColumnValues::F64(numbers) = &column.values
    {
        if let Some(slice) = numbers.get(rows) {
            extend_f64_slice(slice, floor, bounds);
        }
        return;
    }
    extend_column_slow(column, rows, floor, bounds);
}

fn extend_f64_slice(slice: &[f64], floor: f64, bounds: &mut (f64, f64)) {
    let (mut lo, mut hi) = *bounds;
    for &value in slice {
        if value > floor && value < f64::INFINITY {
            if value < lo {
                lo = value;
            }
            if value > hi {
                hi = value;
            }
        }
    }
    *bounds = (lo, hi);
}

#[expect(
    clippy::cast_precision_loss,
    reason = "an axis places an integer as the f64 it draws at"
)]
fn extend_column_slow(column: &Column, rows: Range<usize>, floor: f64, bounds: &mut (f64, f64)) {
    let (mut lo, mut hi) = *bounds;
    for row in rows {
        if !column.is_valid(row) {
            continue;
        }
        let value = match &column.values {
            ColumnValues::F64(numbers) => numbers.get(row).copied(),
            ColumnValues::I64(numbers) => numbers.get(row).map(|&number| number as f64),
            ColumnValues::Timestamp(_) | ColumnValues::Str(_) | ColumnValues::Bool(_) => return,
        };
        if let Some(value) = value
            && value > floor
            && value < f64::INFINITY
        {
            if value < lo {
                lo = value;
            }
            if value > hi {
                hi = value;
            }
        }
    }
    *bounds = (lo, hi);
}

/// The rows of `dataset` the viewport shows: those in its range if the key is a time, and every
/// row otherwise.
fn rows_in_view(dataset: &Dataset, viewport: &Viewport) -> Range<usize> {
    match dataset.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => viewport.visible_rows(times),
        Some(
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
        )
        | None => 0..dataset.row_count(),
    }
}

/// The lowest and the highest finite value of `values`, or `None` if there is none.
pub(crate) fn extent_of(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    let mut bounds: Option<(f64, f64)> = None;
    for value in values {
        if value.is_finite() {
            bounds = Some(match bounds {
                Some((low, high)) => (low.min(value), high.max(value)),
                None => (value, value),
            });
        }
    }
    bounds
}

#[cfg(test)]
mod tests;
