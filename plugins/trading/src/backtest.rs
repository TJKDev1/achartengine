//! A broker that fills orders against past bars (DESIGN §10, T8).

use achart_core::{
    Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError,
    Recompute, Schema, Timestamp,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{
    F64Column, f64_column, keyed_by_time, optional_f64, time_key, wrong_input_count,
};
use crate::schemas::{ORDERS_TAG, fills_schema, positions_schema};

/// Fills each market order at the open of the first bar after it, and tracks the position and
/// the profit or loss bar by bar.
///
/// Input 0 is bars keyed by time with `open` and `close` columns, and input 1 is orders of
/// [`orders_schema`](crate::orders_schema), which only an output tagged
/// [`ORDERS_TAG`](crate::ORDERS_TAG) can feed. Output 0 is fills of [`fills_schema`], every one with `live` false, and
/// output 1 is a row of [`positions_schema`] for each bar.
///
/// An order fills at the first bar whose time is after the order's, so a strategy that decided
/// on a bar's close can't trade at a price from before it. A bar with no open fills nothing,
/// and the orders wait for the next bar that has one, however far off it is. An order with no
/// bar after it yet stays unfilled, and fills when one arrives. There are no fees, no slippage
/// and no limit on the position.
///
/// The profit or loss at a bar is the cash the fills so far brought in or paid, plus the
/// position valued at the bar's close. It is missing where the close is. Its licence allows
/// only what the licences of the opens, the closes and the quantities all allow, since it
/// is worked out from all three.
///
/// It isn't journaled, because its fills follow from its inputs, so a replay runs it again
/// (ADR 0027).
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
            tags: Vec::new(),
        };
        let orders = Schema {
            columns: vec![ColumnSpec::new("quantity", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: vec![ORDERS_TAG.into()],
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
        for (row, &time) in bars.times.iter().enumerate() {
            if let Some(open) = bars.open.get(row) {
                account.fill_orders_before(time, open, &orders);
            }
            account.close_bar(bars.close.get(row));
        }
        Ok(vec![
            account.fills_dataset(&bars, &orders)?,
            account.positions_dataset(&bars, &orders)?,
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
            times: time_key(input, "bars")?,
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
            times: time_key(input, "orders")?,
            quantity: f64_column(input, "quantity", "orders")?,
        })
    }
}

/// An order the broker filled.
struct Fill {
    time: Timestamp,
    quantity: f64,
    price: f64,
}

/// What the broker has done so far, bar by bar.
#[derive(Default)]
struct Account {
    /// The first order not yet filled.
    next_order: usize,
    position: f64,
    /// What the fills brought in, less what they paid.
    cash: f64,
    fills: Vec<Fill>,
    /// The position after each bar's fills.
    position_after_bar: Vec<f64>,
    /// The profit or loss at each bar's close.
    pnl_at_close: Vec<Option<f64>>,
}

impl Account {
    /// Fills every order from before `time` at `open`, the open of the bar at `time`. An order
    /// with no quantity is skipped.
    fn fill_orders_before(&mut self, time: Timestamp, open: f64, orders: &Orders<'_>) {
        let unfilled = orders.times.get(self.next_order..).unwrap_or_default();
        let due = unfilled
            .iter()
            .take_while(|&&order_time| order_time < time)
            .count();
        for order in self.next_order..self.next_order + due {
            if let Some(quantity) = orders.quantity.get(order) {
                self.position += quantity;
                self.cash -= quantity * open;
                self.fills.push(Fill {
                    time,
                    quantity,
                    price: open,
                });
            }
        }
        self.next_order += due;
    }

    /// Records the position after a bar, and the profit or loss at its `close`.
    fn close_bar(&mut self, close: Option<f64>) {
        self.position_after_bar.push(self.position);
        let pnl = close.map(|close| self.cash + self.position * close);
        self.pnl_at_close.push(pnl);
    }

    /// The fills, with the orders' quantity metadata and the bars' open price metadata.
    fn fills_dataset(&self, bars: &Bars<'_>, orders: &Orders<'_>) -> Result<Dataset, NodeError> {
        let times = self.fills.iter().map(|fill| fill.time).collect();
        let quantities = self.fills.iter().map(|fill| fill.quantity).collect();
        let prices = self.fills.iter().map(|fill| fill.price).collect();
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("quantity", ColumnValues::F64(quantities))
                .with_meta(orders.quantity.meta().clone()),
            Column::new("price", ColumnValues::F64(prices)).with_meta(bars.open.meta().clone()),
            Column::new("live", ColumnValues::Bool(vec![false; self.fills.len()])),
        ];
        keyed_by_time(columns, "fills")
    }

    /// The position and the profit or loss at each bar.
    fn positions_dataset(
        &self,
        bars: &Bars<'_>,
        orders: &Orders<'_>,
    ) -> Result<Dataset, NodeError> {
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(bars.times.to_vec())),
            Column::new(
                "position",
                ColumnValues::F64(self.position_after_bar.clone()),
            )
            .with_meta(orders.quantity.meta().clone()),
            optional_f64("pnl", &self.pnl_at_close, pnl_meta(bars, orders)),
        ];
        keyed_by_time(columns, "positions")
    }
}

/// The profit's metadata: the close's unit and decimals, and a licence that allows only what
/// the opens, the closes and the quantities all allow.
fn pnl_meta(bars: &Bars<'_>, orders: &Orders<'_>) -> ColumnMeta {
    let mut meta = bars.close.meta().derived();
    meta.licence = meta
        .licence
        .and(bars.open.meta().licence)
        .and(orders.quantity.meta().licence);
    meta
}

#[cfg(test)]
mod tests;
