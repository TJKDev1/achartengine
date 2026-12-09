//! A strategy that trades the crossings of a fast and a slow moving average (DESIGN §10, T8).

use achart_core::{
    Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError,
    Recompute, Schema, Timestamp,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::datasets::{
    F64Column, f64_column, keyed_by_time, optional_f64, time_key, wrong_input_count,
};
use crate::schemas::orders_schema;

/// Buys when a fast average crosses above a slow one, and sells what it bought when it crosses
/// back below.
///
/// Input 0 is the fast average and input 1 the slow one. Each is keyed by time and has the
/// `f64` column named in [`new`](Self::new), so two SMAs of the same bars fit. The output is an
/// orders dataset of [`orders_schema`].
///
/// The strategy is long or flat. It compares the averages at each time both have a value. A
/// crossing above buys `quantity` at that time, and a crossing below sells it if the strategy
/// holds it. Averages that touch and part again haven't crossed: a time where they are equal is
/// skipped. The first comparison is no crossing, so the strategy waits for one instead of
/// buying into a trend that is already under way.
///
/// It places market orders and doesn't read its fills. It assumes each order fills, as a
/// backtest broker's market orders do. [`LimitDip`](crate::LimitDip) reads its fills over a
/// feedback edge (ADR 0042).
///
/// It works out every order again on each update. Wrap it in a
/// [`Recomputed`](achart_core::Recomputed) to add it to a graph, which then sends only the new
/// orders.
#[derive(Clone, Debug)]
pub struct MaCross {
    fast: String,
    slow: String,
    quantity: f64,
}

impl MaCross {
    /// A strategy that reads the column `fast` of input 0 and `slow` of input 1, and trades
    /// `quantity` at a time.
    ///
    /// `None` unless `quantity` is finite and above 0.
    #[must_use]
    pub fn new(fast: impl Into<String>, slow: impl Into<String>, quantity: f64) -> Option<Self> {
        (quantity.is_finite() && quantity > 0.0).then(|| Self {
            fast: fast.into(),
            slow: slow.into(),
            quantity,
        })
    }

    /// The orders for the averages: their times, and their signed quantities.
    fn orders(&self, fast: Line<'_>, slow: Line<'_>) -> (Vec<Timestamp>, Vec<f64>) {
        let mut times = Vec::new();
        let mut quantities = Vec::new();
        let mut was_above = None;
        let mut long = false;
        // A longer average starts later, so walk the slow one's rows and look the fast one up.
        for (row, &time) in slow.times.iter().enumerate() {
            let (Some(slow_value), Some(fast_value)) = (slow.values.get(row), fast.at(time)) else {
                continue;
            };
            let above = match fast_value.partial_cmp(&slow_value) {
                Some(Ordering::Greater) => true,
                Some(Ordering::Less) => false,
                Some(Ordering::Equal) | None => continue,
            };
            let crossed_up = was_above == Some(false) && above;
            let crossed_down = was_above == Some(true) && !above;
            if crossed_up && !long {
                times.push(time);
                quantities.push(self.quantity);
                long = true;
            } else if crossed_down && long {
                times.push(time);
                quantities.push(-self.quantity);
                long = false;
            }
            was_above = Some(above);
        }
        (times, quantities)
    }
}

impl Recompute for MaCross {
    fn inputs(&self) -> Vec<Schema> {
        vec![line_schema(&self.fast), line_schema(&self.slow)]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
    }

    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let [fast, slow] = inputs else {
            return Err(wrong_input_count("an MA cross", 2, inputs.len()));
        };
        let fast = Line::read(fast, &self.fast, "fast average")?;
        let slow = Line::read(slow, &self.slow, "slow average")?;
        let (times, quantities) = self.orders(fast, slow);
        let no_limits = vec![None; times.len()];
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("quantity", ColumnValues::F64(quantities)),
            optional_f64("limit", &no_limits, ColumnMeta::default()),
        ];
        Ok(vec![keyed_by_time(columns, "orders")?])
    }
}

/// What the strategy needs of an average: the `f64` column `name` and a time key of any name.
fn line_schema(name: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(name, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// One of the two averages: its times and values.
#[derive(Clone, Copy, Debug)]
struct Line<'a> {
    times: &'a [Timestamp],
    values: F64Column<'a>,
}

impl<'a> Line<'a> {
    fn read(input: &'a Dataset, column: &str, what: &str) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, what)?,
            values: f64_column(input, column, what)?,
        })
    }

    /// The value at `time`, or `None` if there is no row at `time` or it has no value. Of rows
    /// that share a time, the first counts.
    fn at(self, time: Timestamp) -> Option<f64> {
        let row = self.times.partition_point(|&t| t < time);
        if self.times.get(row) != Some(&time) {
            return None;
        }
        self.values.get(row)
    }
}

#[cfg(test)]
mod tests;
