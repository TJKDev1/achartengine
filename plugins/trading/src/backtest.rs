//! A broker that fills orders against past bars (DESIGN §10, T8).

use achart_core::{
    Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError,
    Recompute, Schema, Timestamp,
};
use alloc::collections::BTreeSet;
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{
    F64Column, f64_column, keyed_by_time, optional_f64, time_key, wrong_input_count,
};
use crate::schemas::{ORDERS_TAG, fills_schema, positions_schema};
use working_order::{BarPrices, Instruction, OrderName, Orders, Outcome, WorkingOrder};

mod working_order;

/// Takes in each order at the first bar after it, fills it there or in a later bar while it
/// rests, and tracks the position and the profit or loss bar by bar (ADR 0049).
///
/// Input 0 is bars keyed by time with `open`, `high`, `low` and `close` columns, and input 1 is
/// orders of [`orders_schema`](crate::orders_schema), which only an output tagged
/// [`ORDERS_TAG`](crate::ORDERS_TAG) can feed. Output 0 is fills of [`fills_schema`], every
/// one with `live` false, and output 1 is a row of [`positions_schema`] for each bar.
///
/// At each bar the broker first takes in the order rows dated before it, in row order, so a
/// strategy that decided on a bar's close can't trade at a price from before it. A cancel
/// closes the order it names if it rests, and does nothing if the order filled, closed, or was
/// never placed. A second order of the same time and id as one taken in before is skipped.
/// Then each order it holds trades in the bar, in the order they came. An order that fills
/// fills in full: there are no partial fills, fees, slippage or limit on the position.
///
/// A market order fills at the open. A limit order fills at the open if the open is at its
/// limit or better, else at its limit if the bar's low (for a buy) or high (for a sell) reaches
/// it. A stop order fills at the open if the bar opens at or beyond its stop, as after a gap,
/// else at its stop if the bar's high (for a buy) or low (for a sell) reaches it. A stop-limit
/// order that reaches its stop at the open trades as a limit order over the whole bar. One that
/// reaches it during the bar fills at its stop if its limit allows, and otherwise rests as a
/// limit order from the next bar, since the bar can't tell whether the price came back to the
/// limit after the stop. A limit or stop that isn't a finite number refuses the order.
///
/// A market order needs the bar's open, and any other order the open, high and low. A bar that
/// lacks a price an order needs doesn't count for that order: an order for one bar waits for
/// the next bar that has the prices. Every order gets a row in the first bar after it: a fill, a close, or a
/// row of quantity 0 whose `remaining` says it rests. A later row reports its fill, its cancel,
/// or its close at the first bar after its `until`.
///
/// The profit or loss at a bar is the cash the fills so far brought in or paid, plus the
/// position valued at the bar's close. It is missing where the close is. Its licence allows
/// only what the licences of the opens, the closes and the quantities all allow, since it
/// is worked out from all three.
///
/// The broker isn't journaled, because its fills follow from its inputs, so a replay runs it again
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
                ColumnSpec::new("id", ColumnType::I64),
                ColumnSpec::new("quantity", ColumnType::F64),
                ColumnSpec::new("limit", ColumnType::F64),
                ColumnSpec::new("stop", ColumnType::F64),
                ColumnSpec::new("until", ColumnType::Timestamp),
                ColumnSpec::new("cancels", ColumnType::Timestamp),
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
            account.take_in_orders_before(time, &orders);
            account.trade_bar(time, bars.prices(row));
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

    /// The open, high and low of bar `row`.
    fn prices(&self, row: usize) -> BarPrices {
        BarPrices {
            open: self.open.get(row),
            high: self.high.get(row),
            low: self.low.get(row),
        }
    }
}

/// A row of the fills, about one order.
struct Fill {
    time: Timestamp,
    /// The order the row is about.
    name: OrderName,
    quantity: f64,
    price: Option<f64>,
    /// The quantity still open after this row.
    remaining: f64,
}

impl Fill {
    /// The row at `time` that closes the order called `name` unfilled.
    fn closed(time: Timestamp, name: OrderName) -> Self {
        Self {
            time,
            name,
            quantity: 0.0,
            price: None,
            remaining: 0.0,
        }
    }

    /// The row at `time` that says `order` rests, with all of it open.
    fn resting(time: Timestamp, order: &WorkingOrder) -> Self {
        Self {
            remaining: order.quantity,
            ..Self::closed(time, order.name)
        }
    }
}

/// What the broker has done so far, bar by bar.
#[derive(Default)]
struct Account {
    /// The first order row not yet taken in.
    next_row: usize,
    /// The names of every order taken in, so a second order with one of them is skipped.
    names_seen: BTreeSet<OrderName>,
    /// The orders taken in that haven't filled or closed, in the order they came.
    working: Vec<WorkingOrder>,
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
    /// Takes in the order rows dated before the bar at `time`, in row order: places, cancels
    /// and refuses orders.
    fn take_in_orders_before(&mut self, time: Timestamp, orders: &Orders<'_>) {
        let unread = orders.times.get(self.next_row..).unwrap_or_default();
        let due = unread
            .iter()
            .take_while(|&&order_time| order_time < time)
            .count();
        let end = self.next_row + due;
        for row in self.next_row..end {
            match orders.instruction(row) {
                Some(Instruction::Place(order)) => self.place(order),
                Some(Instruction::Cancel(name)) => self.cancel(time, name),
                Some(Instruction::Refuse(name)) => self.refuse(time, name),
                None => {}
            }
        }
        self.next_row = end;
    }

    /// Takes `order` in, unless an order of its name came before.
    fn place(&mut self, order: WorkingOrder) {
        if self.names_seen.insert(order.name) {
            self.working.push(order);
        }
    }

    /// Refuses the order called `name` at `time`, unless an order of its name came before.
    fn refuse(&mut self, time: Timestamp, name: OrderName) {
        if self.names_seen.insert(name) {
            self.fills.push(Fill::closed(time, name));
        }
    }

    /// Closes the order called `name` at `time` if it is working.
    fn cancel(&mut self, time: Timestamp, name: OrderName) {
        let Some(index) = self.working.iter().position(|order| order.name == name) else {
            return;
        };
        self.working.remove(index);
        self.fills.push(Fill::closed(time, name));
    }

    /// Trades each working order in the bar at `time`, which traded at `bar`, and writes a row
    /// for each order that fills, closes, or rests with no row about it yet.
    fn trade_bar(&mut self, time: Timestamp, bar: BarPrices) {
        let mut resting = Vec::with_capacity(self.working.len());
        for mut order in core::mem::take(&mut self.working) {
            match order.trade(time, bar) {
                Outcome::Filled(price) => self.fill(time, &order, price),
                Outcome::Closed => self.fills.push(Fill::closed(time, order.name)),
                Outcome::Rests => {
                    if !order.answered {
                        self.fills.push(Fill::resting(time, &order));
                        order.answered = true;
                    }
                    resting.push(order);
                }
            }
        }
        self.working = resting;
    }

    /// Fills all of `order` at `price` in the bar at `time`.
    fn fill(&mut self, time: Timestamp, order: &WorkingOrder, price: f64) {
        self.position += order.quantity;
        self.cash -= order.quantity * price;
        self.fills.push(Fill {
            time,
            name: order.name,
            quantity: order.quantity,
            price: Some(price),
            remaining: 0.0,
        });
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
        let order_times = self.fills.iter().map(|fill| fill.name.time).collect();
        let ids = self.fills.iter().map(|fill| fill.name.id).collect();
        let quantities = self.fills.iter().map(|fill| fill.quantity).collect();
        let prices: Vec<Option<f64>> = self.fills.iter().map(|fill| fill.price).collect();
        let remaining = self.fills.iter().map(|fill| fill.remaining).collect();
        let quantity_meta = orders.quantity.meta();
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("order", ColumnValues::Timestamp(order_times)),
            Column::new("id", ColumnValues::I64(ids)),
            Column::new("quantity", ColumnValues::F64(quantities)).with_meta(quantity_meta.clone()),
            optional_f64("price", &prices, bars.open.meta().clone()),
            Column::new("remaining", ColumnValues::F64(remaining)).with_meta(quantity_meta.clone()),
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
mod resting_tests;
#[cfg(test)]
mod tests;
