//! The backtest broker's orders: reading them, and the rules for when and where each fills
//! (ADR 0042, ADR 0049).

use achart_core::{Dataset, NodeError, Timestamp};
use core::cmp::Ordering;

use crate::datasets::{
    F64Column, OptionalColumn, f64_column, optional_i64_column, optional_timestamp_column, time_key,
};

/// The orders input, column by column.
pub(super) struct Orders<'a> {
    pub(super) times: &'a [Timestamp],
    ids: OptionalColumn<'a, i64>,
    pub(super) quantity: F64Column<'a>,
    limit: F64Column<'a>,
    stop: F64Column<'a>,
    until: OptionalColumn<'a, Timestamp>,
    cancels: OptionalColumn<'a, Timestamp>,
}

impl<'a> Orders<'a> {
    pub(super) fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "orders")?,
            ids: optional_i64_column(input, "id", "orders")?,
            quantity: f64_column(input, "quantity", "orders")?,
            limit: f64_column(input, "limit", "orders")?,
            stop: f64_column(input, "stop", "orders")?,
            until: optional_timestamp_column(input, "until", "orders")?,
            cancels: optional_timestamp_column(input, "cancels", "orders")?,
        })
    }

    /// What row `row` asks of the broker, or `None` if it asks nothing: it has no id, or it
    /// places an order with no quantity or a quantity of 0.
    pub(super) fn instruction(&self, row: usize) -> Option<Instruction> {
        let time = *self.times.get(row)?;
        let id = self.ids.get(row)?;
        if let Some(order) = self.cancels.get(row) {
            return Some(Instruction::Cancel(OrderName { time: order, id }));
        }
        let quantity = self.quantity.get(row)?;
        let side = Side::of(quantity)?;
        let name = OrderName { time, id };
        if has_non_finite_value(self.limit, row) || has_non_finite_value(self.stop, row) {
            return Some(Instruction::Refuse(name));
        }
        let lifetime = self
            .until
            .get(row)
            .map_or(Lifetime::OneBar, Lifetime::Until);
        Some(Instruction::Place(WorkingOrder {
            name,
            quantity,
            side,
            limit: self.limit.get(row),
            stop: self.stop.get(row),
            lifetime,
            stop_reached: false,
            answered: false,
        }))
    }
}

/// Whether `column` has a value at `row` that isn't a finite number.
fn has_non_finite_value(column: F64Column<'_>, row: usize) -> bool {
    column.has_value(row) && column.get(row).is_none()
}

/// What one row of the orders asks of the broker.
pub(super) enum Instruction {
    /// Take the order in.
    Place(WorkingOrder),
    /// Cancel the order with this name, if it rests.
    Cancel(OrderName),
    /// Refuse the order with this name, whose limit or stop isn't a number.
    Refuse(OrderName),
}

/// What names an order: the time it was placed, and its id among the orders of that time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct OrderName {
    pub(super) time: Timestamp,
    pub(super) id: i64,
}

/// An order the broker has taken in and not yet filled or closed.
#[derive(Clone, Copy, Debug)]
pub(super) struct WorkingOrder {
    pub(super) name: OrderName,
    pub(super) quantity: f64,
    side: Side,
    limit: Option<f64>,
    stop: Option<f64>,
    lifetime: Lifetime,
    /// Whether the price has reached the stop, which makes a stop-limit order a limit order.
    pub(super) stop_reached: bool,
    /// Whether the broker has written a row about the order yet.
    pub(super) answered: bool,
}

/// How long an order lives.
#[derive(Clone, Copy, Debug)]
enum Lifetime {
    /// The first bar that has the prices the order needs.
    OneBar,
    /// Every bar dated at or before this time.
    Until(Timestamp),
}

/// What became of an order in one bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Outcome {
    /// It filled in full at this price.
    Filled(f64),
    /// It closed unfilled: its one bar is over, or the bar is after its `until`.
    Closed,
    /// It rests, for the next bar.
    Rests,
}

/// The prices one bar traded at, each `None` where the bar is missing it.
#[derive(Clone, Copy)]
pub(super) struct BarPrices {
    pub(super) open: Option<f64>,
    pub(super) high: Option<f64>,
    pub(super) low: Option<f64>,
}

impl WorkingOrder {
    /// What becomes of the order in the bar at `time`, which traded at `bar`.
    ///
    /// A bar dated after the order's `until` closes it before it trades. A bar missing a price
    /// the order needs doesn't count as one of its bars: it rests, even if it lives one bar.
    pub(super) fn trade(&mut self, time: Timestamp, bar: BarPrices) -> Outcome {
        if let Lifetime::Until(until) = self.lifetime
            && time > until
        {
            return Outcome::Closed;
        }
        match self.fill_price(bar) {
            Attempt::Filled(price) => Outcome::Filled(price),
            Attempt::NotFilled => match self.lifetime {
                Lifetime::OneBar => Outcome::Closed,
                Lifetime::Until(_) => Outcome::Rests,
            },
            Attempt::MissingPrices => Outcome::Rests,
        }
    }

    /// Where the order fills in `bar`, if it does, marking its stop reached if the bar reaches
    /// it.
    ///
    /// A market order needs only the open. Any other needs the open, the high and the low,
    /// since it can't tell otherwise whether a price was reached.
    fn fill_price(&mut self, bar: BarPrices) -> Attempt {
        let Some(open) = bar.open else {
            return Attempt::MissingPrices;
        };
        if self.limit.is_none() && self.stop.is_none() {
            return Attempt::Filled(open);
        }
        let (Some(high), Some(low)) = (bar.high, bar.low) else {
            return Attempt::MissingPrices;
        };
        let full_bar = FullBar { open, high, low };
        match self.stop {
            Some(stop) if !self.stop_reached => self.reach_stop(stop, full_bar),
            Some(_) | None => self.limit.map_or(Attempt::NotFilled, |limit| {
                self.side.limit_fill(limit, full_bar)
            }),
        }
    }

    /// Where the order fills in `bar` if the price reaches its `stop` there.
    ///
    /// A price that opens beyond the stop, as after a gap, reaches it at the open: a stop order
    /// fills there, worse than its stop, and a stop-limit order trades as a limit order over the
    /// whole bar. A price that reaches the stop during the bar fills a stop order at its stop,
    /// and a stop-limit order there too if its limit allows. Otherwise a stop-limit order rests
    /// as a limit order from the next bar, since the bar can't tell whether its price came back
    /// to the limit after the stop.
    ///
    /// Once the price reaches the stop, it marks the stop reached for the bars after.
    fn reach_stop(&mut self, stop: f64, bar: FullBar) -> Attempt {
        let reached_at_open = self.side.beyond_stop(bar.open, stop);
        let reached_in_bar = self.side.beyond_stop(self.side.toward_stop(bar), stop);
        if !reached_at_open && !reached_in_bar {
            return Attempt::NotFilled;
        }
        self.stop_reached = true;
        match (self.limit, reached_at_open) {
            // A stop order past its stop at the open, as after a gap.
            (None, true) => Attempt::Filled(bar.open),
            (None, false) => Attempt::Filled(stop),
            // A stop-limit order trades as a limit order from the open.
            (Some(limit), true) => self.side.limit_fill(limit, bar),
            (Some(limit), false) if self.side.at_or_better(stop, limit) => Attempt::Filled(stop),
            // The bar can't tell whether the price came back to the limit after the stop.
            (Some(_), false) => Attempt::NotFilled,
        }
    }
}

/// The result of trying an order in one bar.
enum Attempt {
    Filled(f64),
    NotFilled,
    /// The bar lacks a price the order needs.
    MissingPrices,
}

/// A bar that has its open, high and low.
#[derive(Clone, Copy)]
struct FullBar {
    open: f64,
    high: f64,
    low: f64,
}

/// Which way an order trades.
#[derive(Clone, Copy, Debug)]
enum Side {
    Buy,
    Sell,
}

impl Side {
    /// The side of an order of `quantity`, or `None` for a quantity of 0, which is no order.
    fn of(quantity: f64) -> Option<Self> {
        match quantity.partial_cmp(&0.0)? {
            Ordering::Greater => Some(Self::Buy),
            Ordering::Less => Some(Self::Sell),
            Ordering::Equal => None,
        }
    }

    /// Where a limit order fills in `bar`: at the open if the open is at its `limit` or
    /// better, else at its limit if the bar's low (for a buy) or high (for a sell) reaches it.
    fn limit_fill(self, limit: f64, bar: FullBar) -> Attempt {
        let toward_limit = match self {
            Self::Buy => bar.low,
            Self::Sell => bar.high,
        };
        if self.at_or_better(bar.open, limit) {
            Attempt::Filled(bar.open)
        } else if self.at_or_better(toward_limit, limit) {
            Attempt::Filled(limit)
        } else {
            Attempt::NotFilled
        }
    }

    /// Whether `price` is `limit` or better: no more for a buy, no less for a sell.
    fn at_or_better(self, price: f64, limit: f64) -> bool {
        match self {
            Self::Buy => price <= limit,
            Self::Sell => price >= limit,
        }
    }

    /// Whether `price` has reached `stop`: at or above it for a buy, at or below for a sell.
    fn beyond_stop(self, price: f64, stop: f64) -> bool {
        match self {
            Self::Buy => price >= stop,
            Self::Sell => price <= stop,
        }
    }

    /// The bar's price furthest toward a stop: its high for a buy, its low for a sell.
    fn toward_stop(self, bar: FullBar) -> f64 {
        match self {
            Self::Buy => bar.high,
            Self::Sell => bar.low,
        }
    }
}
