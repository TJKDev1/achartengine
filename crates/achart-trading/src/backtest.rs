//! A broker that fills orders against past bars (DESIGN §10, T8).

use achart_core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError, Recompute, Schema,
    Timestamp,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::columns::{
    F64Column, f64_column, keyed_by_time, optional_f64, times, wrong_input_count,
};
use crate::schemas::{fills_schema, positions_schema};

/// Fills each market order at the open of the first bar after it, and tracks the position and
/// the profit or loss bar by bar.
///
/// Input 0 is bars keyed by time with `open` and `close` columns, and input 1 is orders of
/// [`orders_schema`](crate::orders_schema). Output 0 is fills of [`fills_schema`], every one with `live` false, and
/// output 1 is a row of [`positions_schema`] for each bar.
///
/// An order fills at the first bar whose time is after the order's, so a strategy that decided
/// on a bar's close can't trade at a price from before it. A bar with a missing open fills
/// nothing, and the orders wait for the next. An order with no bar after it yet stays unfilled,
/// and fills when one arrives. There are no fees, no slippage and no limit on the position.
///
/// The profit or loss at a bar is the cash the fills so far brought in or paid, plus the
/// position valued at the bar's close. It is missing where the close is.
///
/// Its fills follow from its inputs alone, so it isn't journaled: a replay runs it again. A
/// broker that trades on paper or for real depends on the outside world, and must be.
///
/// It works out every fill again on each update. Wrap it in a
/// [`Recomputed`](achart_core::Recomputed) to add it to a graph, which then sends only the
/// rows that changed.
#[derive(Clone, Copy, Debug, Default)]
pub struct BacktestBroker;

impl BacktestBroker {
    /// A backtest broker.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl Recompute for BacktestBroker {
    fn inputs(&self) -> Vec<Schema> {
        let bars = Schema {
            columns: vec![
                ColumnSpec::new("open", ColumnType::F64),
                ColumnSpec::new("close", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
        };
        let orders = Schema {
            columns: vec![ColumnSpec::new("quantity", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
        };
        vec![bars, orders]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![fills_schema(), positions_schema()]
    }

    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let [bars, orders] = inputs else {
            return Err(wrong_input_count("a backtest broker", 2, inputs.len()));
        };
        let bars = Bars::read(bars)?;
        let orders = Orders::read(orders)?;
        let mut account = Account::default();
        for row in 0..bars.times.len() {
            account.run_bar(&bars, &orders, row);
        }
        Ok(vec![
            account.fills(&bars, &orders)?,
            account.positions(&bars, &orders)?,
        ])
    }
}

/// The bars' times, opens and closes.
struct Bars<'a> {
    times: &'a [Timestamp],
    open: F64Column<'a>,
    close: F64Column<'a>,
}

impl<'a> Bars<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: times(input, "bars")?,
            open: f64_column(input, "open", "bars")?,
            close: f64_column(input, "close", "bars")?,
        })
    }
}

/// The orders' times and quantities.
struct Orders<'a> {
    times: &'a [Timestamp],
    quantity: F64Column<'a>,
}

impl<'a> Orders<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: times(input, "orders")?,
            quantity: f64_column(input, "quantity", "orders")?,
        })
    }
}

/// What the broker has done so far, bar by bar.
#[derive(Default)]
struct Account {
    /// The first order not yet filled.
    next_order: usize,
    position: f64,
    /// What the fills brought in, less what they paid.
    cash: f64,
    fill_times: Vec<Timestamp>,
    fill_quantities: Vec<f64>,
    fill_prices: Vec<f64>,
    /// The position and the profit or loss after each bar.
    positions: Vec<f64>,
    pnl: Vec<Option<f64>>,
}

impl Account {
    /// Fills the orders from before bar `row` at its open, then values the position at its
    /// close.
    fn run_bar(&mut self, bars: &Bars<'_>, orders: &Orders<'_>, row: usize) {
        let Some(&time) = bars.times.get(row) else {
            return;
        };
        if let Some(open) = bars.open.get(row) {
            while let Some(&order_time) = orders.times.get(self.next_order)
                && order_time < time
            {
                if let Some(quantity) = orders.quantity.get(self.next_order) {
                    self.fill(time, quantity, open);
                }
                self.next_order += 1;
            }
        }
        self.positions.push(self.position);
        let pnl = bars
            .close
            .get(row)
            .map(|close| self.cash + self.position * close);
        self.pnl.push(pnl);
    }

    fn fill(&mut self, time: Timestamp, quantity: f64, price: f64) {
        self.position += quantity;
        self.cash -= quantity * price;
        self.fill_times.push(time);
        self.fill_quantities.push(quantity);
        self.fill_prices.push(price);
    }

    /// The fills, with the orders' quantity metadata and the bars' open price metadata.
    fn fills(&self, bars: &Bars<'_>, orders: &Orders<'_>) -> Result<Dataset, NodeError> {
        let count = self.fill_times.len();
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(self.fill_times.clone())),
            Column::new("quantity", ColumnValues::F64(self.fill_quantities.clone()))
                .with_meta(orders.quantity.meta().clone()),
            Column::new("price", ColumnValues::F64(self.fill_prices.clone()))
                .with_meta(bars.open.meta().clone()),
            Column::new("live", ColumnValues::Bool(vec![false; count])),
        ];
        keyed_by_time(columns, "fills")
    }

    /// The position and profit or loss at each bar.
    fn positions(&self, bars: &Bars<'_>, orders: &Orders<'_>) -> Result<Dataset, NodeError> {
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(bars.times.to_vec())),
            Column::new("position", ColumnValues::F64(self.positions.clone()))
                .with_meta(orders.quantity.meta().clone()),
            optional_f64("pnl", &self.pnl, bars.close.meta().derived()),
        ];
        keyed_by_time(columns, "positions")
    }
}

#[cfg(test)]
mod tests;
