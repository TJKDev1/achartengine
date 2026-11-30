//! Resampling bars to a longer period, written as a [`Node`] that updates incrementally.

use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, Timestamp, first_changed_row,
};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Bars of a longer period made from shorter ones, such as 5-minute bars from 1-minute bars.
///
/// Each output bar covers one bucket of `period` nanoseconds, counted from the Unix epoch in
/// UTC, and its `time` is when the bucket starts. Its open is the first open in the bucket, its
/// high and low the highest high and lowest low, its close the last close and its volume the sum
/// of the volumes. Buckets with no input bars have no output bar.
///
/// Buckets are fixed lengths of time, so a period of a day gives UTC days. Days, weeks and
/// months in a display time zone need its rules (#78).
///
/// The input needs a time key and `f64` columns `open`, `high`, `low`, `close` and `volume`.
/// The output has the same columns, with the key called `time`.
///
/// Each update rebuilds the output from the first bucket the input's changes touched, so a new
/// or forming input bar costs one output bar. A new input bar in the last bucket updates its
/// output bar in place, and one that starts a bucket appends a bar.
///
/// `f64::max` and `f64::min` skip NaN, so a NaN high or low only shows when the whole bucket
/// has one. A NaN open, close or volume carries through.
#[derive(Clone, Debug)]
pub struct Resample {
    /// Length of a bucket in nanoseconds. Positive.
    period: i64,
    /// The first input row of each output bar sent so far, in order.
    starts: Vec<usize>,
    /// How many rows the input had after the last update.
    input_rows: usize,
}

impl Resample {
    /// A resample to bars of `period` nanoseconds, so 5 minutes is `5 * 60 * 1_000_000_000`.
    ///
    /// `None` if `period` isn't positive.
    #[must_use]
    pub fn new(period: i64) -> Option<Self> {
        (period > 0).then(|| Self {
            period,
            starts: Vec::new(),
            input_rows: 0,
        })
    }

    /// The first output bar to rebuild, given that the input rows before `first` didn't change.
    ///
    /// Row `first - 1` ends its bar unless row `first` joined that bar, either before the
    /// changes (`old_row_shared`) or after them (`new_row_shared`). If it did, the bar's rows
    /// changed, so the rebuild starts from it. Otherwise it starts from the next bar.
    fn first_changed_bar(&self, first: usize, bars: &InputBars<'_>) -> Result<usize, NodeError> {
        let Some(previous_row) = first.checked_sub(1) else {
            return Ok(0);
        };
        let Some(previous_bar) = self
            .starts
            .partition_point(|&start| start <= previous_row)
            .checked_sub(1)
        else {
            return Ok(0);
        };
        let old_row_shared =
            first < self.input_rows && self.starts.get(previous_bar + 1) != Some(&first);
        let new_row_shared = match (bars.time.get(previous_row), bars.time.get(first)) {
            (Some(&previous), Some(&next)) => self.bucket(previous)? == self.bucket(next)?,
            _ => false,
        };
        Ok(if old_row_shared || new_row_shared {
            previous_bar
        } else {
            previous_bar + 1
        })
    }

    /// Works out the output bars from bar `first_bar` on, which start at input row `first_row`,
    /// keeping the bars before it.
    fn rebuild_from(
        &mut self,
        first_bar: usize,
        first_row: usize,
        bars: &InputBars<'_>,
    ) -> Result<Dataset, NodeError> {
        self.starts.truncate(first_bar);
        let mut output = OutputBars::default();
        for row in first_row..bars.time.len() {
            let Some(bar) = bars.bar(row) else { break };
            let bucket = self.bucket(bar.time)?;
            if output.time.last() == Some(&bucket) {
                output.merge_into_last(bar);
            } else {
                self.starts.push(row);
                output.push(bucket, bar);
            }
        }
        output.into_dataset()
    }

    /// When the bucket holding `time` starts.
    fn bucket(&self, time: Timestamp) -> Result<Timestamp, NodeError> {
        time.0
            .checked_sub(time.0.rem_euclid(self.period))
            .map(Timestamp)
            .ok_or_else(|| NodeError {
                message: format!("the bucket of the bar at {} ns starts before 1677", time.0),
            })
    }
}

impl Node for Resample {
    fn inputs(&self) -> Vec<Schema> {
        let columns = BAR_COLUMNS
            .iter()
            .map(|&name| ColumnSpec::new(name, ColumnType::F64))
            .collect();
        vec![Schema {
            columns,
            key: Some(ColumnType::Timestamp),
        }]
    }

    fn outputs(&self) -> Vec<Schema> {
        let mut columns = vec![ColumnSpec::new("time", ColumnType::Timestamp)];
        columns.extend(
            BAR_COLUMNS
                .iter()
                .map(|&name| ColumnSpec::new(name, ColumnType::F64)),
        );
        vec![Schema {
            columns,
            key: Some(ColumnType::Timestamp),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            return Err(NodeError {
                message: format!("a resample has one input, got {}", inputs.len()),
            });
        };
        let bars = InputBars::read(input.dataset)?;
        let changed = if context.starting_over() {
            None
        } else {
            first_changed_row(self.input_rows, input.changes)
        };
        let Some(first_row) = changed else {
            self.input_rows = bars.time.len();
            return Ok(vec![vec![Change::Reset(self.rebuild_from(0, 0, &bars)?)]]);
        };
        let sent = self.starts.len();
        let first_bar = self.first_changed_bar(first_row, &bars)?;
        let rebuild_row = self.starts.get(first_bar).copied().unwrap_or(first_row);
        self.input_rows = bars.time.len();
        let rows = self.rebuild_from(first_bar, rebuild_row, &bars)?;
        Ok(vec![vec![change_for(
            first_bar,
            sent,
            self.starts.len(),
            rows,
        )]])
    }
}

/// The change that replaces the output bars from `first_bar` on with `rows`, when `sent` bars
/// were sent before and there are `now` bars after.
///
/// An append if the rebuild starts after the last bar sent, an update of the last row if it
/// replaces only that bar with one bar, and otherwise a revise of the bars from `first_bar` on.
fn change_for(first_bar: usize, sent: usize, now: usize, rows: Dataset) -> Change {
    if first_bar == sent {
        Change::Append(rows)
    } else if first_bar + 1 == sent && now == sent {
        Change::UpdateLast(rows)
    } else {
        Change::Revise {
            rows: first_bar..sent,
            with: rows,
        }
    }
}

/// The columns of a bar besides its time, in output order.
const BAR_COLUMNS: [&str; 5] = ["open", "high", "low", "close", "volume"];

/// One input bar.
#[derive(Clone, Copy, Debug)]
struct Bar {
    time: Timestamp,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
}

/// The time key and bar columns of the input.
struct InputBars<'a> {
    time: &'a [Timestamp],
    open: &'a [f64],
    high: &'a [f64],
    low: &'a [f64],
    close: &'a [f64],
    volume: &'a [f64],
}

impl<'a> InputBars<'a> {
    /// # Errors
    ///
    /// When `input` lacks a column. It doesn't happen in practice, because the graph checks the
    /// input against [`Resample::inputs`] when it is connected.
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        let Some(ColumnValues::Timestamp(time)) = input.key().map(|key| &key.values) else {
            return Err(NodeError {
                message: String::from("the input has no time key"),
            });
        };
        Ok(Self {
            time,
            open: f64_column(input, "open")?,
            high: f64_column(input, "high")?,
            low: f64_column(input, "low")?,
            close: f64_column(input, "close")?,
            volume: f64_column(input, "volume")?,
        })
    }

    /// The bar at `row`, or `None` past the last row.
    fn bar(&self, row: usize) -> Option<Bar> {
        Some(Bar {
            time: *self.time.get(row)?,
            open: *self.open.get(row)?,
            high: *self.high.get(row)?,
            low: *self.low.get(row)?,
            close: *self.close.get(row)?,
            volume: *self.volume.get(row)?,
        })
    }
}

/// The `f64` column called `name` of `input`.
fn f64_column<'a>(input: &'a Dataset, name: &str) -> Result<&'a [f64], NodeError> {
    match input.column(name).map(|column| &column.values) {
        Some(ColumnValues::F64(values)) => Ok(values),
        _ => Err(NodeError {
            message: format!("the input has no f64 column `{name}`"),
        }),
    }
}

/// Output bars stored as columns.
#[derive(Default)]
struct OutputBars {
    time: Vec<Timestamp>,
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    volume: Vec<f64>,
}

impl OutputBars {
    /// Starts a bar for the bucket starting at `bucket`, from its first input bar.
    fn push(&mut self, bucket: Timestamp, bar: Bar) {
        self.time.push(bucket);
        self.open.push(bar.open);
        self.high.push(bar.high);
        self.low.push(bar.low);
        self.close.push(bar.close);
        self.volume.push(bar.volume);
    }

    /// Adds a later input bar of the same bucket to the last bar.
    fn merge_into_last(&mut self, bar: Bar) {
        if let Some(high) = self.high.last_mut() {
            *high = high.max(bar.high);
        }
        if let Some(low) = self.low.last_mut() {
            *low = low.min(bar.low);
        }
        if let Some(close) = self.close.last_mut() {
            *close = bar.close;
        }
        if let Some(volume) = self.volume.last_mut() {
            *volume += bar.volume;
        }
    }

    /// # Errors
    ///
    /// Never in practice: bucket starts are in order because the input's times are.
    fn into_dataset(self) -> Result<Dataset, NodeError> {
        Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(self.time)),
                Column::new("open", ColumnValues::F64(self.open)),
                Column::new("high", ColumnValues::F64(self.high)),
                Column::new("low", ColumnValues::F64(self.low)),
                Column::new("close", ColumnValues::F64(self.close)),
                Column::new("volume", ColumnValues::F64(self.volume)),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: format!("couldn't build the resampled bars: {error}"),
        })
    }
}

#[cfg(test)]
mod tests;
