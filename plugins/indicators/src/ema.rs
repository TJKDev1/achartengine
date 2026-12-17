//! The exponential moving average, written as a [`Node`] that updates incrementally.

use achart_core::settings::StaticSettingsSchema;
use achart_core::{
    Change, ColumnMeta, Context, Dataset, Input, Node, NodeError, Schema, SentEnd, Settings,
    Timestamp, changes_from_row, first_changed_row,
};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::line::{
    F64Column, SETTINGS, from_settings, input_schema, output, output_schema, time_and_values,
};

/// Exponential moving average of one column, updated from the changes on its input.
///
/// The first value is the column's first value, and each one after is
/// `alpha * value + (1 - alpha) * previous`, with `alpha = 2 / (period + 1)`. A NaN in the
/// column makes every value from then on NaN.
///
/// A missing row is skipped: its output row is missing, and the next row with a value carries on
/// from the last value before the gap, as if the missing row weren't there. The output rows
/// before the first value are missing too. Restarting the average after each gap would throw
/// away its history over a single dropped bar.
///
/// The input needs a time key and the `f64` column the average was created with. The output
/// has `time` and `ema`, keyed by `time`, with one row per input row. The `ema` column has the
/// metadata of the input column's [`derived`](achart_core::ColumnMeta::derived) values.
///
/// Each update recomputes from the first input row that changed and sends the rows from there
/// on, so a new bar or a forming bar costs one value. Every value depends on all the ones
/// before it, so a revise recomputes all the rows after the revised ones.
#[derive(Clone)]
pub struct Ema {
    column: String,
    alpha: f64,
    /// The values sent so far, one per input row, `None` where the output row is missing.
    values: Vec<Option<f64>>,
    /// Where the output rows sent end, `None` while none were.
    sent_end: Option<SentEnd>,
}

// `Node: Debug` keeps this method in the `dyn Node` vtable; formatting `column`, `alpha`,
// `values` and `sent_end` with `Debug` would pull `str`, `f64` and `i128` `Debug` code into the
// lite `.wasm` (#527).
impl fmt::Debug for Ema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ema({})", self.column)
    }
}

impl Ema {
    /// The settings an EMA takes (ADR 0040): `column`, the `f64` column to average,
    /// `close` by default, and `period`, an integer from 1 to `u32::MAX`, 20 by default. The
    /// EMA plugin declares them and the lite web build checks a page's settings against them.
    pub const SETTINGS: StaticSettingsSchema = SETTINGS;

    /// The EMA that `settings` describe, as [`SETTINGS`](Self::SETTINGS) gives them.
    ///
    /// # Errors
    ///
    /// The message of the setting that is missing or of another type, or of a period outside 1
    /// to `u32::MAX`.
    pub fn from_settings(settings: &Settings) -> Result<Self, String> {
        from_settings(settings, Self::new)
    }

    /// The average of `column` with `alpha = 2 / (period + 1)`.
    ///
    /// `None` if `period` is 0.
    #[must_use]
    pub fn new(column: impl Into<String>, period: u32) -> Option<Self> {
        (period > 0).then(|| Self {
            column: column.into(),
            alpha: 2.0 / (f64::from(period) + 1.0),
            values: Vec::new(),
            sent_end: None,
        })
    }

    /// Works out the values from row `first` to the end of `column`, keeping those before it.
    fn recompute_from(&mut self, first: usize, column: F64Column<'_>) {
        self.values.truncate(first);
        let mut previous = self.values.iter().rev().find_map(|&ema| ema);
        for row in first..column.len() {
            let ema = column.get(row).map(|value| match previous {
                Some(previous) => self.alpha * value + (1.0 - self.alpha) * previous,
                None => value,
            });
            previous = ema.or(previous);
            self.values.push(ema);
        }
    }

    /// The output rows from row `first` on, at `times`. The values get the metadata derived
    /// from `meta`, the input column's.
    fn output_from(
        &self,
        first: usize,
        times: &[Timestamp],
        meta: &ColumnMeta,
    ) -> Result<Dataset, NodeError> {
        output(
            "ema",
            times.get(first..).unwrap_or_default(),
            self.values.get(first..).unwrap_or_default(),
            meta.derived(),
        )
    }
}

impl Node for Ema {
    fn inputs(&self) -> Vec<Schema> {
        vec![input_schema(&self.column)]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![output_schema("ema")]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            return Err(NodeError {
                message: format!("an EMA has one input, got {}", inputs.len()),
            });
        };
        let (times, column) = time_and_values(input.dataset, &self.column)?;
        let sent = self.values.len();
        let changed = if context.starting_over() {
            None
        } else {
            first_changed_row(sent, input.changes)
        };
        let Some(first) = changed else {
            self.recompute_from(0, column);
            self.sent_end = SentEnd::of_times(times);
            return Ok(vec![vec![Change::Reset(self.output_from(
                0,
                times,
                column.meta(),
            )?)]]);
        };
        let first = first.min(column.len());
        self.recompute_from(first, column);
        let rows = self.output_from(first, times, column.meta())?;
        let sent_end = self.sent_end;
        self.sent_end = SentEnd::of_times(times);
        Ok(vec![changes_from_row(first, sent, rows, sent_end)])
    }
}

#[cfg(test)]
mod tests;
