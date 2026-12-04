//! A strategy that trades the crossings of a fast and a slow moving average (DESIGN §10, T8).

use achart_core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError, Recompute, Schema,
    Timestamp,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::columns::{F64Column, f64_column, keyed_by_time, times, wrong_input_count};
use crate::schemas::orders_schema;

/// Buys when a fast average crosses above a slow one, and sells what it bought when it crosses
/// back below.
///
/// Input 0 is the fast average and input 1 the slow one, each keyed by time, with the `f64`
/// column the strategy was created with for it. Two SMA nodes of the same bars fit. The output
/// is an orders dataset of [`orders_schema`].
///
/// The strategy is long or flat. It compares the averages at each time both have a value, and
/// a crossing is a change of `fast > slow` between two such times. A crossing above buys
/// `quantity` at that time, and a crossing below sells it if the strategy holds it. The first
/// comparison is no crossing, so the strategy waits for one instead of buying into a trend
/// that is already under way.
///
/// It doesn't see its fills (ADR 0027): it assumes each order fills, which a backtest broker's
/// market orders do once a later bar comes.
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

    /// The orders for the averages, as times and signed quantities.
    fn orders(&self, fast: Line<'_>, slow: Line<'_>) -> (Vec<Timestamp>, Vec<f64>) {
        let mut orders = (Vec::new(), Vec::new());
        let mut was_above = None;
        let mut long = false;
        for (row, &time) in slow.times.iter().enumerate() {
            let (Some(slow_value), Some(fast_value)) = (slow.values.get(row), fast.at(time)) else {
                continue;
            };
            let above = fast_value > slow_value;
            let quantity = match (was_above, above, long) {
                (Some(false), true, false) => Some(self.quantity),
                (Some(true), false, true) => Some(-self.quantity),
                _ => None,
            };
            if let Some(quantity) = quantity {
                orders.0.push(time);
                orders.1.push(quantity);
                // A buy happens above and a sell below.
                long = above;
            }
            was_above = Some(above);
        }
        orders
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
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("quantity", ColumnValues::F64(quantities)),
        ];
        Ok(vec![keyed_by_time(columns, "orders")?])
    }
}

/// What the strategy needs of an average: the `f64` column `name` and a time key of any name.
fn line_schema(name: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(name, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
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
            times: times(input, what)?,
            values: f64_column(input, column, what)?,
        })
    }

    /// The value at `time`, or `None` if there is no row at `time` or it is missing. Of rows
    /// that share a time, the first counts.
    fn at(self, time: Timestamp) -> Option<f64> {
        let row = self.times.partition_point(|&t| t < time);
        (self.times.get(row) == Some(&time))
            .then(|| self.values.get(row))
            .flatten()
    }
}

#[cfg(test)]
mod tests;
