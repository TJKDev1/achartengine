//! The simple moving average, written as a [`Node`] that updates incrementally.

use achart_core::settings::StaticSettingsSchema;
use achart_core::{
    Change, Context, Dataset, Input, Node, NodeError, Schema, SentEnd, Settings, Timestamp,
    changes_from_row, first_changed_row,
};
use achart_indicator_maths::Indicator as _;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use crate::line::{
    F64Column, SETTINGS, from_settings, input_schema, output, output_schema, time_and_values,
};

/// Simple moving average of one column: the mean of its last `period` values.
///
/// The input needs a time key and the `f64` column the average was created with. The output
/// has `time` and `sma`, keyed by `time`, where `time` is the time of the window's last row.
/// The first value is for the `period`-th input row, so the output has `period - 1` fewer rows
/// than the input, and is empty while the input has fewer than `period` rows. The `sma` column
/// has the metadata of the input column's [`derived`](achart_core::ColumnMeta::derived) values.
///
/// The maths is [`achart_indicator_maths::Sma`], so a ChartScript `sma` gives the same bits.
///
/// A window with a missing row has no average, so its output row is missing. A NaN or infinite
/// value counts as missing. The `period` rows from a missing row on are missing, and the average
/// starts again once a window is whole.
/// Averaging the rows that have values instead would give a mean of fewer than `period` rows
/// under the same name.
///
/// Each update works out only the windows that hold a changed input row and sends those, so a
/// forming bar costs one sum of `period` values and a new bar two. A revise recomputes the windows
/// from the first row it changed, and a reset all of them.
///
/// ```
/// use achart_core::{Graph, NodeDescription};
/// use achart_indicators::Sma;
///
/// let mut graph = Graph::new();
/// let sma = Sma::new("close", 20).unwrap();
/// // A host describes its nodes, so a replay or an undo can build them again.
/// let description = NodeDescription {
///     kind: "sma".to_owned(),
///     settings: Vec::new(),
///     settings_version: 2,
/// };
/// graph.add_node(Box::new(sma), description);
/// ```
#[derive(Clone)]
pub struct Sma {
    column: String,
    period: usize,
    /// A kernel that has taken no rows, which an update clones to start again.
    empty_kernel: achart_indicator_maths::Sma,
    /// The kernel after every input row but the last, which may still be forming.
    kernel: achart_indicator_maths::Sma,
    /// How many rows the input had after the last update, 0 before the first.
    input_rows: usize,
    /// Where the output rows sent end, `None` while none were.
    sent_end: Option<SentEnd>,
}

// `Node: Debug` keeps this method in the `dyn Node` vtable; formatting `column`, the kernels
// and `sent_end` with `Debug` would pull `str`, `f64` and `i128` `Debug` code into the lite
// `.wasm` (#527).
impl fmt::Debug for Sma {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sma({}, {})", self.column, self.period)
    }
}

impl Sma {
    /// The settings an SMA takes (ADR 0040): `column`, the `f64` column to average,
    /// `close` by default, and `period`, an integer from 1 to 10,000, 20 by default. The
    /// SMA plugin declares them and the lite web build checks a page's settings against them.
    pub const SETTINGS: StaticSettingsSchema = SETTINGS;

    /// The SMA that `settings` describe, as [`SETTINGS`](Self::SETTINGS) gives them.
    ///
    /// # Errors
    ///
    /// The message of the setting that is missing or of another type, or of a period outside 1
    /// to [`MAX_LENGTH`](achart_indicator_maths::MAX_LENGTH).
    pub fn from_settings(settings: &Settings) -> Result<Self, String> {
        from_settings(settings, Self::new)
    }

    /// The average of the last `period` values of `column`.
    ///
    /// `None` if `period` isn't from 1 to [`MAX_LENGTH`](achart_indicator_maths::MAX_LENGTH).
    #[must_use]
    pub fn new(column: impl Into<String>, period: u32) -> Option<Self> {
        let empty_kernel = achart_indicator_maths::Sma::new(period).ok()?;
        Some(Self {
            column: column.into(),
            period: usize::try_from(period).ok()?,
            kernel: empty_kernel.clone(),
            empty_kernel,
            input_rows: 0,
            sent_end: None,
        })
    }

    /// How many input rows come before the last row of the first full window.
    fn lag(&self) -> usize {
        self.period.saturating_sub(1)
    }

    /// How many windows an input of `rows` rows holds, which is how many output rows it gives.
    ///
    /// It is also the first output row whose window holds input row `rows`, since that window
    /// is the one that ends there, or the first window if that one would start before row 0.
    fn window_count(&self, rows: usize) -> usize {
        rows.saturating_sub(self.lag())
    }

    /// The times of output `rows`: each the time of its window's last input row.
    fn window_ends<'a>(&self, rows: Range<usize>, times: &'a [Timestamp]) -> &'a [Timestamp] {
        let lag = self.lag();
        times
            .get(rows.start.saturating_add(lag)..rows.end.saturating_add(lag))
            .unwrap_or_default()
    }

    /// The output rows from output row `first` to the end, for the input `times` and `column`,
    /// whose rows are the same as in the last update up to `first_changed`.
    ///
    /// If only the last row changed, or rows came after it, the kept kernel carries on. Otherwise a
    /// new kernel starts at the oldest row of the first window it needs. Both give the bits of a
    /// kernel fed from row 0, since an average depends on its window alone.
    fn output_from(
        &mut self,
        first: usize,
        first_changed: usize,
        times: &[Timestamp],
        column: F64Column<'_>,
    ) -> Result<Dataset, NodeError> {
        let first_full = first.saturating_add(self.lag());
        let last = column.len().saturating_sub(1);
        // The first row the kept kernel hasn't taken.
        let mut next = self.input_rows.saturating_sub(1);
        if !carries_on(next, first_changed, last) {
            self.kernel.clone_from(&self.empty_kernel);
            // The next update needs the rows of the last window too, which starts before `first` if
            // the changes only removed rows from the end.
            next = first.min(last.saturating_sub(self.lag()));
        }
        let mut averages = Vec::with_capacity(column.len().saturating_sub(first_full));
        for row in next..last {
            let average = self.kernel.push(column.get(row));
            if row >= first_full {
                averages.push(average);
            }
        }
        if first_full < column.len() {
            averages.push(self.kernel.peek(column.get(last)));
        }
        let times = self.window_ends(first..self.window_count(column.len()), times);
        output("sma", times, &averages, column.meta().derived())
    }
}

/// Whether a kernel that took the first `taken` rows can take the rest: none of those rows changed,
/// and none of them is the `last` row, which the kernel doesn't take yet.
fn carries_on(taken: usize, first_changed: usize, last: usize) -> bool {
    taken <= first_changed && taken <= last
}

impl Node for Sma {
    fn inputs(&self) -> Vec<Schema> {
        vec![input_schema(&self.column)]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![output_schema("sma")]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            return Err(NodeError {
                message: format!("an SMA has one input, got {}", inputs.len()),
            });
        };
        let (times, column) = time_and_values(input.dataset, &self.column)?;
        let changed = if context.starting_over() {
            None
        } else {
            first_changed_row(self.input_rows, input.changes)
        };
        let sent_end = self.sent_end;
        let sent_rows = self.window_count(self.input_rows);
        let output_rows = self.window_count(column.len());
        self.sent_end = SentEnd::of_times(self.window_ends(0..output_rows, times));
        let Some(first_input_row) = changed else {
            let rows = self.output_from(0, 0, times, column);
            self.input_rows = column.len();
            return Ok(vec![vec![Change::Reset(rows?)]]);
        };
        // The first window that holds the changed row. The changes leave the input at least
        // `first_input_row` rows long, so it is at most `output_rows`.
        let first = self.window_count(first_input_row);
        let rows = self.output_from(first, first_input_row, times, column);
        self.input_rows = column.len();
        Ok(vec![changes_from_row(first, sent_rows, rows?, sent_end)])
    }
}

#[cfg(test)]
mod tests;
