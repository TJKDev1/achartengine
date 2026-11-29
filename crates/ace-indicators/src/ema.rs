//! The exponential moving average, written as a [`Node`] that updates incrementally.

use ace_core::{Change, Context, Input, Node, NodeError, Schema};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::line::{input_schema, line, output_schema, read};

/// Exponential moving average of one column, updated from the changes on its input.
///
/// The first value is the column's first value, and each one after is
/// `alpha * value + (1 - alpha) * previous`, with `alpha = 2 / (period + 1)`. A NaN in the
/// column makes every value from then on NaN.
///
/// The input needs a time key and the `f64` column the average was created with. The output
/// has `time` and `ema`, keyed by `time`, with one row per input row.
///
/// Each update recomputes from the first input row that changed and sends the rows from there
/// on, so a new bar or a forming bar costs one value. Every value depends on all the ones
/// before it, so a revise recomputes all the rows after the revised ones.
#[derive(Clone, Debug)]
pub struct Ema {
    column: String,
    alpha: f64,
    /// The values sent so far, one per input row.
    values: Vec<f64>,
}

impl Ema {
    /// The average of `column` over about `period` values.
    ///
    /// `None` if `period` is 0.
    #[must_use]
    pub fn new(column: impl Into<String>, period: u32) -> Option<Self> {
        (period > 0).then(|| Self {
            column: column.into(),
            alpha: 2.0 / (f64::from(period) + 1.0),
            values: Vec::new(),
        })
    }

    /// Works out the values from row `first` to the end of `column`, keeping those before it.
    fn recompute_from(&mut self, first: usize, column: &[f64]) {
        self.values.truncate(first);
        let mut previous = self.values.last().copied();
        for &value in column.get(first..).unwrap_or_default() {
            let ema = match previous {
                Some(previous) => self.alpha * value + (1.0 - self.alpha) * previous,
                None => value,
            };
            self.values.push(ema);
            previous = Some(ema);
        }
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
        let (times, column) = read(input.dataset, &self.column)?;
        let sent = self.values.len();
        let first = if context.starting_over() {
            None
        } else {
            first_changed_row(sent, input.changes)
        };
        let from = first.unwrap_or(0).min(column.len());
        self.recompute_from(from, column);
        let rows = line(
            "ema",
            times.get(from..).unwrap_or_default(),
            self.values.get(from..).unwrap_or_default(),
        )?;
        let change = if first.is_none() {
            Change::Reset(rows)
        } else if from == sent {
            Change::Append(rows)
        } else if from + 1 == sent && self.values.len() == sent {
            Change::UpdateLast(rows)
        } else {
            Change::Revise {
                rows: from..sent,
                with: rows,
            }
        };
        Ok(vec![vec![change]])
    }
}

/// The first row that `changes` touched, for an input that had `len` rows before them, or
/// `None` if one of them is a reset.
///
/// Each change leaves the rows before its own first row alone, so the earliest first row of any
/// change is where the input starts to differ.
fn first_changed_row(len: usize, changes: &[Change]) -> Option<usize> {
    // `len` follows the input's length through the changes, and `first == len` means no row
    // was touched yet.
    let mut len = len;
    let mut first = len;
    for change in changes {
        match change {
            Change::Reset(_) => return None,
            Change::Append(rows) => {
                first = first.min(len);
                len += rows.row_count();
            }
            Change::UpdateLast(_) => first = first.min(len.saturating_sub(1)),
            Change::Revise { rows, with } => {
                first = first.min(rows.start);
                len = len.saturating_sub(rows.len()) + with.row_count();
            }
        }
    }
    Some(first)
}

#[cfg(test)]
mod tests;
