//! A broker that fills orders against past bars (DESIGN §10, T8).

use achart_core::{
    Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError,
    Recompute, Schema, Timestamp,
};
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::datasets::{
    F64Column, f64_column, keyed_by_time, optional_f64, time_key, wrong_input_count,
};
use crate::schemas::{ORDERS_TAG, fills_schema, positions_schema};

/// Fills each order at the open of the first bar after it, and tracks the position and the
/// profit or loss bar by bar.
///
/// Input 0 is bars keyed by time with `open`, `high`, `low` and `close` columns, and input 1 is
/// orders of [`orders_schema`](crate::orders_schema), which only an output tagged
/// [`ORDERS_TAG`](crate::ORDERS_TAG) can feed. Output 0 is fills of [`fills_schema`], every
/// one with `live` false, and output 1 is a row of [`positions_schema`] for each bar.
///
/// An order is answered at the first bar whose time is after the order's, so a strategy that
/// decided on a bar's close can't trade at a price from before it. A bar missing its open, low
/// or high answers nothing, since it can't tell whether a limit was reached, and the orders
/// wait for the next bar that has all three, however far off it is. An order
/// with no bar after it yet stays unanswered, and is answered when one arrives. There are no
/// fees, no slippage and no limit on the position.
///
/// A market order fills at that bar's open. A limit order lives for that one bar. A buy fills
/// at the open if the open is at or below its limit, else at its limit if the bar's low reaches
/// it. A sell fills at the open if the open is at or above its limit, else at its limit if the
/// bar's high reaches it. Otherwise the order is refused, with a row of quantity 0 and no price
/// (ADR 0042). A limit that isn't a finite number refuses the order.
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
                ColumnSpec::new("high", ColumnType::F64),
                ColumnSpec::new("low", ColumnType::F64),
                ColumnSpec::new("close", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        let orders = Schema {
            columns: vec![
                ColumnSpec::new("quantity", ColumnType::F64),
                ColumnSpec::new("limit", ColumnType::F64),
            ],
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
            if let Some(range) = bars.range(row) {
                account.answer_orders_before(time, range, &orders);
            }
            account.close_bar(bars.close.get(row));
        }
        Ok(vec![
            account.fills_dataset(&bars, &orders)?,
            account.positions_dataset(&bars, &orders)?,
        ])
    }
}

/// The bars' times and prices.
struct Bars<'a> {
    times: &'a [Timestamp],
    open: F64Column<'a>,
    high: F64Column<'a>,
    low: F64Column<'a>,
    close: F64Column<'a>,
}

impl<'a> Bars<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "bars")?,
            open: f64_column(input, "open", "bars")?,
            high: f64_column(input, "high", "bars")?,
            low: f64_column(input, "low", "bars")?,
            close: f64_column(input, "close", "bars")?,
        })
    }

    /// The open, low and high of bar `row`, or `None` if any of them is missing.
    fn range(&self, row: usize) -> Option<Range> {
        Some(Range {
            open: self.open.get(row)?,
            low: self.low.get(row)?,
            high: self.high.get(row)?,
        })
    }
}

/// The prices a bar traded at: its open, and its low and high.
#[derive(Clone, Copy)]
struct Range {
    open: f64,
    low: f64,
    high: f64,
}

/// The orders' times, quantities and limits.
struct Orders<'a> {
    times: &'a [Timestamp],
    quantity: F64Column<'a>,
    limit: F64Column<'a>,
}

impl<'a> Orders<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "orders")?,
            quantity: f64_column(input, "quantity", "orders")?,
            limit: f64_column(input, "limit", "orders")?,
        })
    }

    /// The price order `row`, of `quantity`, fills at in a bar that traded over `range`, or
    /// `None` if it doesn't fill: the open for a market order, and for a limit order the open
    /// if it is at the limit or better, else the limit if the range reaches it.
    fn fill_price(&self, row: usize, side: Side, range: Range) -> Option<f64> {
        if !self.limit.has_value(row) {
            return Some(range.open);
        }
        // A limit that is NaN or infinite has a value but no number, and refuses the order.
        let limit = self.limit.get(row)?;
        let (at_open, reached) = match side {
            Side::Buy => (range.open <= limit, range.low <= limit),
            Side::Sell => (range.open >= limit, range.high >= limit),
        };
        if at_open {
            Some(range.open)
        } else {
            reached.then_some(limit)
        }
    }
}

/// Which way an order trades.
#[derive(Clone, Copy)]
enum Side {
    Buy,
    Sell,
}

impl Side {
    /// `quantity` with its side, or `None` for a quantity of 0, which is no order.
    fn of(quantity: f64) -> Option<(f64, Self)> {
        match quantity.partial_cmp(&0.0)? {
            Ordering::Greater => Some((quantity, Self::Buy)),
            Ordering::Less => Some((quantity, Self::Sell)),
            Ordering::Equal => None,
        }
    }
}

/// The broker's answer to an order: a fill, or a refusal with a quantity of 0 and no price.
struct Fill {
    time: Timestamp,
    /// The time of the order it answers.
    order: Timestamp,
    quantity: f64,
    price: Option<f64>,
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
    /// Answers every order from before `time` in the bar at `time`, which traded over `range`:
    /// fills it, or refuses it if its limit isn't reached. An order with no quantity, or a
    /// quantity of 0, is skipped.
    fn answer_orders_before(&mut self, time: Timestamp, range: Range, orders: &Orders<'_>) {
        let unanswered = orders.times.get(self.next_order..).unwrap_or_default();
        let due = unanswered
            .iter()
            .take_while(|&&order_time| order_time < time)
            .count();
        for (row, &order) in (self.next_order..).zip(unanswered.iter().take(due)) {
            let Some((quantity, side)) = orders.quantity.get(row).and_then(Side::of) else {
                continue;
            };
            let Some(price) = orders.fill_price(row, side, range) else {
                self.fills.push(Fill {
                    time,
                    order,
                    quantity: 0.0,
                    price: None,
                });
                continue;
            };
            self.position += quantity;
            self.cash -= quantity * price;
            self.fills.push(Fill {
                time,
                order,
                quantity,
                price: Some(price),
            });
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
        let order_times = self.fills.iter().map(|fill| fill.order).collect();
        let quantities = self.fills.iter().map(|fill| fill.quantity).collect();
        let prices: Vec<Option<f64>> = self.fills.iter().map(|fill| fill.price).collect();
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("order", ColumnValues::Timestamp(order_times)),
            Column::new("quantity", ColumnValues::F64(quantities))
                .with_meta(orders.quantity.meta().clone()),
            optional_f64("price", &prices, bars.open.meta().clone()),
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
