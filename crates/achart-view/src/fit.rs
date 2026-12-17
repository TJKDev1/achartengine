//! What a y-axis fits: the columns each series on it declared at Bind, and the values it must
//! include, read from the series' input datasets (ADR 0065).
//!
//! A series says what its axis fits as data, an [`AxisFit`] its Bind returns once, so the host
//! fits every series on an axis before it draws any of them and calls no series per frame to
//! do it.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use achart_core::{ColumnValues, Dataset};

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
        let mut bounds: Option<(f64, f64)> = None;
        let mut include = |value: f64| {
            if value.is_finite() && scale.places(value) {
                bounds = Some(match bounds {
                    Some((low, high)) => (low.min(value), high.max(value)),
                    None => (value, value),
                });
            }
        };
        for fitted in &self.fit.columns {
            let Some(dataset) = self.inputs.get(fitted.input).copied().flatten() else {
                continue;
            };
            let Some(column) = dataset.column(&fitted.column) else {
                continue;
            };
            for row in rows_in_view(dataset, viewport) {
                if column.is_valid(row)
                    && let Some(value) = number(&column.values, row)
                {
                    include(value);
                }
            }
        }
        for &value in &self.fit.include {
            include(value);
        }
        bounds
    }
}

impl AxisScale {
    /// Whether the scale has a place for `value`. NaN and the infinities pass on a linear
    /// scale, for [`extent_of`] to skip.
    fn places(self, value: f64) -> bool {
        match self {
            Self::Linear => true,
            Self::Log => value > 0.0,
        }
    }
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

/// The number in `row` of `values`, or `None` if it holds no number there.
#[expect(
    clippy::cast_precision_loss,
    reason = "an axis places an integer as the f64 it draws at"
)]
fn number(values: &ColumnValues, row: usize) -> Option<f64> {
    match values {
        ColumnValues::F64(numbers) => numbers.get(row).copied(),
        ColumnValues::I64(numbers) => numbers.get(row).map(|&number| number as f64),
        ColumnValues::Timestamp(_) | ColumnValues::Str(_) | ColumnValues::Bool(_) => None,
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
