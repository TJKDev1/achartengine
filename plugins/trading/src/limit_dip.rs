//! A strategy that rests limit orders, cancels stale ones, protects what it holds with a
//! stop-loss and reacts to its fills (ADR 0042, ADR 0049).

use achart_core::{
    ColumnSpec, ColumnType, Context, Dataset, NodeError, Recompute, Schema, Timestamp,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{
    F64Column, OptionalColumn, f64_column, optional_i64_column, time_key, timestamp_column,
    wrong_input_count,
};
use crate::order_rows::{NewOrder, OrderRows, SOLE_ID};
use crate::schemas::orders_schema;

/// The settings of a [`LimitDip`]. The fractions are of a price: 0.01 is 1%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimitDipSettings {
    /// How far below the close it bids, above 0 and below 1.
    pub dip: f64,
    /// How far above the price it paid it takes its profit, finite and above 0.
    pub target: f64,
    /// How far below the price it paid its stop-loss sits, above 0 and below 1.
    pub stop_loss: f64,
    /// How many bars a buy may rest before the strategy cancels it, at least 1.
    pub patience: usize,
    /// How much it buys, finite and above 0.
    pub quantity: f64,
}

/// Buys a dip with a resting limit order, protects what it bought with a stop-loss, and takes
/// its profit at a target above the price it paid.
///
/// Input 0 is bars keyed by time with a `close` column. Input 1 is the broker's fills, of
/// [`fills_schema`](crate::fills_schema), which reach it over a feedback edge
/// ([`Graph::connect_feedback`](achart_core::Graph::connect_feedback)). The output is orders of
/// [`orders_schema`]. Every order has id 0, since it has at most one out at a time.
///
/// It has at most one order out at a time, and decides at each bar's close:
///
/// - Holding nothing, it buys `quantity` with a limit of the close less the `dip`, resting
///   until cancelled. Once the broker has said the buy rests, and it has rested `patience`
///   bars, the strategy cancels it.
/// - Holding a position below its target, it sells all of it with a stop at the price it paid
///   less the `stop_loss`, resting until cancelled. When a close reaches the target, it
///   cancels the stop.
/// - Holding a position at a close at or above the target, it sells all of it with a limit at
///   the target, for one bar.
///
/// An order is out until the broker writes a row for it with a `remaining` of 0: it filled,
/// closed or was cancelled. A row with no `remaining` leaves it out, since the order may still
/// rest. A cancel doesn't end the order on its own, since the order may fill before the cancel
/// reaches the broker, and placing the next order before the broker answers could buy or sell
/// twice. While the order is still out and still stale, the strategy sends the cancel again
/// every `patience` bars, in case a disarmed gate dropped it. A partial fill counts for what
/// filled.
///
/// An order the broker never answers, such as one a disarmed gate dropped, keeps the strategy
/// waiting: it places nothing more, which is the cautious end when it can't tell what rests.
///
/// It counts only the fills dated before the bar it decides at, so an order or a cancel it
/// sent never changes when later fills arrive. Given a history in one step, it catches up over
/// the following steps, at least one for each order it places, since it places the next only
/// once the broker has answered the last (ADR 0042).
///
/// It works out every order again on each update. Wrap it in a
/// [`Recomputed`](achart_core::Recomputed) to add it to a graph, which then sends only the new
/// orders.
#[derive(Clone, Debug)]
pub struct LimitDip {
    settings: LimitDipSettings,
}

impl LimitDip {
    /// A strategy with `settings`, or `None` if one of them is out of the range its field
    /// gives.
    #[must_use]
    pub fn new(settings: LimitDipSettings) -> Option<Self> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        let fraction = |value: f64| positive(value) && value < 1.0;
        let valid = fraction(settings.dip)
            && positive(settings.target)
            && fraction(settings.stop_loss)
            && settings.patience >= 1
            && positive(settings.quantity);
        valid.then_some(Self { settings })
    }

    /// The orders for `bars` and the `fills` so far.
    fn orders(&self, bars: &Bars<'_>, fills: &Fills<'_>) -> OrderRows {
        let mut placed = OrderRows::default();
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
            let Some(close) = bars.close.get(row) else {
                continue;
            };
            let bar = BarAt { row, time, close };
            match book.order_out {
                Some(out) => self.cancel_if_due(&mut book, out, bar, &mut placed),
                None => self.place_next(&mut book, bar, &mut placed),
            }
        }
        placed
    }

    /// Cancels the order `out` at `bar` if it has gone stale: a buy that has rested `patience`
    /// bars, or a stop-loss on a position whose target the close reached. A cancel already sent
    /// is sent again only `patience` bars after the last.
    fn cancel_if_due(&self, book: &mut Book, out: OrderOut, bar: BarAt, placed: &mut OrderRows) {
        let resend_due = out
            .cancelled_at
            .is_none_or(|row| bar.row.saturating_sub(row) >= self.settings.patience);
        if !resend_due {
            return;
        }
        let stale = match out.purpose {
            Purpose::Entry => {
                out.rests && bar.row.saturating_sub(out.row) >= self.settings.patience
            }
            Purpose::StopLoss => bar.close >= self.target_price(book, bar.close),
            Purpose::TakeProfit => false,
        };
        if stale {
            placed.cancel(bar.time, out.time);
            book.order_out = Some(OrderOut {
                cancelled_at: Some(bar.row),
                ..out
            });
        }
    }

    /// Places the order for `bar` when none is out: a buy of the dip if it holds nothing, and
    /// otherwise a take-profit at the target or a stop-loss below it.
    fn place_next(&self, book: &mut Book, bar: BarAt, placed: &mut OrderRows) {
        let settings = self.settings;
        let (order, purpose) = if book.held <= 0.0 {
            let limit = bar.close * (1.0 - settings.dip);
            let buy = NewOrder::resting_limit(bar.time, settings.quantity, limit);
            (buy, Purpose::Entry)
        } else if bar.close >= self.target_price(book, bar.close) {
            let target = self.target_price(book, bar.close);
            let sale = NewOrder::limit_for_one_bar(bar.time, -book.held, target);
            (sale, Purpose::TakeProfit)
        } else {
            let stop = book.paid.unwrap_or(bar.close) * (1.0 - settings.stop_loss);
            let sale = NewOrder::resting_stop(bar.time, -book.held, stop);
            (sale, Purpose::StopLoss)
        };
        placed.place(order);
        book.order_out = Some(OrderOut {
            time: bar.time,
            row: bar.row,
            purpose,
            rests: false,
            cancelled_at: None,
        });
    }

    /// The price it takes its profit at: the price it last paid plus the target. Without a
    /// price paid, which a broker should always report, it counts from `close`.
    fn target_price(&self, book: &Book, close: f64) -> f64 {
        book.paid.unwrap_or(close) * (1.0 + self.settings.target)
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
                ColumnSpec::new("id", ColumnType::I64),
                ColumnSpec::new("quantity", ColumnType::F64),
                ColumnSpec::new("price", ColumnType::F64),
                ColumnSpec::new("remaining", ColumnType::F64),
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
        let price_meta = bars.close.meta().derived();
        Ok(vec![self.orders(&bars, &fills).dataset(&price_meta)?])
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

/// The bar the strategy decides at: its row, its time and its close.
#[derive(Clone, Copy)]
struct BarAt {
    row: usize,
    time: Timestamp,
    close: f64,
}

/// The fills' times, the orders they are about, what filled at what price, and what remains.
struct Fills<'a> {
    times: &'a [Timestamp],
    order_times: &'a [Timestamp],
    ids: OptionalColumn<'a, i64>,
    quantity: F64Column<'a>,
    price: F64Column<'a>,
    remaining: F64Column<'a>,
}

impl<'a> Fills<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "fills")?,
            order_times: timestamp_column(input, "order", "fills")?,
            ids: optional_i64_column(input, "id", "fills")?,
            quantity: f64_column(input, "quantity", "fills")?,
            price: f64_column(input, "price", "fills")?,
            remaining: f64_column(input, "remaining", "fills")?,
        })
    }
}

/// What the strategy knows at a bar: the order it has out, and what it holds.
#[derive(Default)]
struct Book {
    order_out: Option<OrderOut>,
    /// The quantity the fills so far add up to.
    held: f64,
    /// The price of the last buy that filled.
    paid: Option<f64>,
}

/// The order the strategy has out.
#[derive(Clone, Copy)]
struct OrderOut {
    time: Timestamp,
    /// The bar row it was placed at.
    row: usize,
    purpose: Purpose,
    /// Whether the broker has said it rests.
    rests: bool,
    /// The bar row of the last cancel the strategy sent for it, if it sent one.
    cancelled_at: Option<usize>,
}

/// What an order is for.
#[derive(Clone, Copy)]
enum Purpose {
    Entry,
    StopLoss,
    TakeProfit,
}

impl Book {
    /// Takes in fill row `row` if it is about the order out: what filled, and whether the
    /// order is done. A row about any other order is ignored.
    fn apply_answer(&mut self, fills: &Fills<'_>, row: usize) {
        let Some(out) = self.order_out.as_mut() else {
            return;
        };
        let names_out =
            fills.order_times.get(row) == Some(&out.time) && fills.ids.get(row) == Some(SOLE_ID);
        if !names_out {
            return;
        }
        // Only a row that says nothing remains ends the order: one with no `remaining` may be
        // about an order that still rests, and placing the next could sell what it holds twice.
        match fills.remaining.get(row) {
            Some(0.0) => self.order_out = None,
            Some(_) => out.rests = true,
            None => {}
        }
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

#[cfg(test)]
mod tests;
