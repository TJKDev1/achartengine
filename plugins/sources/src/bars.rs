//! The bar schema both sources produce, and a builder for its columns.

use achart_core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Dataset, DatasetError, Schema, Timestamp,
};
use alloc::vec;
use alloc::vec::Vec;

/// What both sources produce: `time`, `open`, `high`, `low`, `close` and `volume`, keyed by
/// `time`.
///
/// `time` is when the bar opens. The other columns are `f64`.
#[must_use]
pub fn bars_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("open", ColumnType::F64),
            ColumnSpec::new("high", ColumnType::F64),
            ColumnSpec::new("low", ColumnType::F64),
            ColumnSpec::new("close", ColumnType::F64),
            ColumnSpec::new("volume", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// One bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bar {
    pub(crate) time: Timestamp,
    pub(crate) open: f64,
    pub(crate) high: f64,
    pub(crate) low: f64,
    pub(crate) close: f64,
    pub(crate) volume: f64,
}

/// Bars stored as columns, ready to become a dataset of [`bars_schema`].
#[derive(Clone, Debug, Default)]
pub(crate) struct Bars {
    time: Vec<Timestamp>,
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    volume: Vec<f64>,
}

impl Bars {
    pub(crate) fn push(&mut self, bar: Bar) {
        self.time.push(bar.time);
        self.open.push(bar.open);
        self.high.push(bar.high);
        self.low.push(bar.low);
        self.close.push(bar.close);
        self.volume.push(bar.volume);
    }

    /// The time of the last bar, or `None` if there are no bars.
    pub(crate) fn last_time(&self) -> Option<Timestamp> {
        self.time.last().copied()
    }

    /// The bars as a dataset of [`bars_schema`].
    ///
    /// # Errors
    ///
    /// When the times aren't in order, as [`Dataset::new`] requires of a key.
    pub(crate) fn into_dataset(self) -> Result<Dataset, DatasetError> {
        // The names must match `bars_schema`.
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
    }
}
