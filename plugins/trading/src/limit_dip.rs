//! A strategy that trades with limit orders and reacts to its fills and refusals (ADR 0042).

use achart_core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError, Recompute, Schema,
    Timestamp,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{
    F64Column, f64_column, keyed_by_time, time_key, timestamp_column, wrong_input_count,
};
use crate::schemas::orders_schema;

/// Buys a dip with a limit order below the last close, and sells what it bought with a limit
/// order above the price it paid.
///
/// Input 0 is bars keyed by time with a `close` column. Input 1 is the broker's fills, of
/// [`fills_schema`](crate::fills_schema), which reach it over a feedback edge
/// ([`Graph::connect_feedback`](achart_core::Graph::connect_feedback)). The output is orders of
/// [`orders_schema`], every one with a limit.
///
/// It has at most one order out at a time, and decides at each bar's close:
///
/// - With an order out, it waits for the broker's answer.
/// - Holding nothing, it buys `quantity` with a limit of the close less the `dip` fraction.
/// - Holding a position, it sells all of it with a limit of the price it last paid plus the
///   `target` fraction.
///
/// An answer of quantity 0 is a refusal: the order is no longer out, and the strategy places
/// the next one at the next bar, from that bar's close. A partial fill counts for what filled.
///
/// It counts only the fills dated before the bar it decides at, so an order it sent never
/// changes when later fills arrive. Given a history in one step, it adds one order a step until
/// it has caught up (ADR 0042).
///
/// It works out every order again on each update. Wrap it in a
/// [`Recomputed`](achart_core::Recomputed) to add it to a graph, which then sends only the new
/// orders.
#[derive(Clone, Debug)]
pub struct LimitDip {
    dip: f64,
    target: f64,
    quantity: f64,
}

impl LimitDip {
    /// A strategy that buys `quantity` at `dip` below the close, and sells at `target` above
    /// the price it paid. Both are fractions: 0.01 is 1%.
    ///
    /// `None` unless `dip` is above 0 and below 1, and `target` and `quantity` are finite and
    /// above 0.
    #[must_use]
    pub fn new(dip: f64, target: f64, quantity: f64) -> Option<Self> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        (positive(dip) && dip < 1.0 && positive(target) && positive(quantity)).then_some(Self {
            dip,
            target,
            quantity,
        })
    }

    /// The orders for `bars` and the `fills` so far.
    fn orders(&self, bars: &Bars<'_>, fills: &Fills<'_>) -> PlacedOrders {
        let mut placed = PlacedOrders::default();
        let mut book = Book::default();
        let mut fill_rows = (0..fills.times.len()).peekable();
        for (row, &time) in bars.times.iter().enumerate() {
            let answered_before_bar = |&fill: &usize| {
                fills
                    .times
                    .get(fill)
                    .is_some_and(|&answered| answered < time)
            };
            while let Some(fill) = fill_rows.next_if(answered_before_bar) {
                book.apply_answer(fills, fill);
            }
            if book.order_out.is_some() {
                continue;
            }
            let Some(close) = bars.close.get(row) else {
                continue;
            };
            let (quantity, limit) = self.next_order(&book, close);
            placed.times.push(time);
            placed.quantities.push(quantity);
            placed.limits.push(limit);
            book.order_out = Some(time);
        }
        placed
    }

    /// The quantity and limit of the order to place at a bar that closed at `close`, with no
    /// order out: a sale of all it holds at the target, or a buy of a dip if it holds nothing.
    /// Without a price it paid, which a broker should always report, the target counts from
    /// `close`.
    fn next_order(&self, book: &Book, close: f64) -> (f64, f64) {
        if book.held > 0.0 {
            let paid = book.paid.unwrap_or(close);
            (-book.held, paid * (1.0 + self.target))
        } else {
            (self.quantity, close * (1.0 - self.dip))
        }
    }
}

impl Recompute for LimitDip {
    fn inputs(&self) -> Vec<Schema> {
        let bars = Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        let fills = Schema {
            columns: vec![
                ColumnSpec::new("order", ColumnType::Timestamp),
                ColumnSpec::new("quantity", ColumnType::F64),
                ColumnSpec::new("price", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        vec![bars, fills]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
    }

    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let [bars, fills] = inputs else {
            return Err(wrong_input_count("a limit dip", 2, inputs.len()));
        };
        let bars = Bars::read(bars)?;
        let fills = Fills::read(fills)?;
        let placed = self.orders(&bars, &fills);
        let limit_meta = bars.close.meta().derived();
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(placed.times)),
            Column::new("quantity", ColumnValues::F64(placed.quantities)),
            Column::new("limit", ColumnValues::F64(placed.limits)).with_meta(limit_meta),
        ];
        Ok(vec![keyed_by_time(columns, "orders")?])
    }
}

/// The bars' times and closes.
struct Bars<'a> {
    times: &'a [Timestamp],
    close: F64Column<'a>,
}

impl<'a> Bars<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "bars")?,
            close: f64_column(input, "close", "bars")?,
        })
    }
}

/// The fills' times, the orders they answer, and what filled at what price.
struct Fills<'a> {
    times: &'a [Timestamp],
    orders: &'a [Timestamp],
    quantity: F64Column<'a>,
    price: F64Column<'a>,
}

impl<'a> Fills<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "fills")?,
            orders: timestamp_column(input, "order", "fills")?,
            quantity: f64_column(input, "quantity", "fills")?,
            price: f64_column(input, "price", "fills")?,
        })
    }
}

/// What the strategy knows at a bar: the order it has out, and what it holds.
#[derive(Default)]
struct Book {
    /// The time of the order out, if one is.
    order_out: Option<Timestamp>,
    /// The quantity the fills so far add up to.
    held: f64,
    /// The price of the last buy that filled.
    paid: Option<f64>,
}

impl Book {
    /// Takes in the broker's answer in fill row `row`: a fill or a refusal of the order out. A
    /// row for any other order is ignored.
    fn apply_answer(&mut self, fills: &Fills<'_>, row: usize) {
        if fills.orders.get(row).copied() != self.order_out {
            return;
        }
        self.order_out = None;
        let Some(quantity) = fills.quantity.get(row) else {
            return;
        };
        self.held += quantity;
        if let Some(price) = fills.price.get(row)
            && quantity > 0.0
        {
            self.paid = Some(price);
        }
    }
}

/// The orders placed so far, column by column.
#[derive(Default)]
struct PlacedOrders {
    times: Vec<Timestamp>,
    quantities: Vec<f64>,
    limits: Vec<f64>,
}

#[cfg(test)]
mod tests;
