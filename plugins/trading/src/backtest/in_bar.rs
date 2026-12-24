//! Whether and where an order fills in one bar: the table of ADR 0049.

use achart_core::Timestamp;

use super::book::{Lifetime, Side, WorkingOrder};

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

impl Side {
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
