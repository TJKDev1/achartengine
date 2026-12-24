//! Whether and where an order fills in one bar: the table of ADR 0049.

use achart_core::Timestamp;

use super::book::{Lifetime, Side, WorkingOrder};

/// What became of an order in one bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Outcome {
    /// It filled in full at this price.
    Filled(f64),
    /// It ended unfilled: its one bar is over, or the bar is after its `until`.
    Ended,
    /// It rests, for the next bar, and the price has reached its stop by now if `stop_reached`.
    Rests { stop_reached: bool },
}

/// The prices one bar traded at, each `None` where the bar is missing it.
#[derive(Clone, Copy)]
pub(super) struct BarPrices {
    pub(super) open: Option<f64>,
    pub(super) high: Option<f64>,
    pub(super) low: Option<f64>,
}

/// An order that ends at once lives one bar here: the first that has the prices it needs.
impl WorkingOrder {
    /// What becomes of the order in the bar at `time`, which traded at `bar`.
    ///
    /// A bar dated after the order's `until` ends it before it trades. A bar missing a price
    /// the order needs doesn't count as one of its bars: it rests, even if it lives one bar.
    pub(super) fn trade(&self, time: Timestamp, bar: BarPrices) -> Outcome {
        if let Lifetime::Until(until) = self.lifetime
            && time > until
        {
            return Outcome::Ended;
        }
        match self.fill_price(bar) {
            Attempt::Filled(price) => Outcome::Filled(price),
            Attempt::NotFilled { stop_reached } => match self.lifetime {
                Lifetime::AtOnce => Outcome::Ended,
                Lifetime::Until(_) => Outcome::Rests { stop_reached },
            },
            Attempt::MissingPrices => Outcome::Rests {
                stop_reached: self.stop_reached,
            },
        }
    }

    /// Where the order fills in `bar`, if it does, and whether the bar reaches its stop.
    ///
    /// A market order needs only the open. Any other needs the open, the high and the low,
    /// since it can't tell otherwise whether a price was reached.
    fn fill_price(&self, bar: BarPrices) -> Attempt {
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
            Some(_) | None => {
                let limit = self.limit;
                let price = limit.and_then(|limit| self.side.limit_fill(limit, full_bar));
                Attempt::at(price, self.stop_reached)
            }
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
    /// Once the price reaches the stop, it counts as reached for the bars after.
    fn reach_stop(&self, stop: f64, bar: FullBar) -> Attempt {
        let reached_at_open = self.side.beyond_stop(bar.open, stop);
        let reached_in_bar = self.side.beyond_stop(self.side.toward_stop(bar), stop);
        if !reached_at_open && !reached_in_bar {
            return Attempt::at(None, false);
        }
        let price = match (self.limit, reached_at_open) {
            // A stop order past its stop at the open, as after a gap.
            (None, true) => Some(bar.open),
            (None, false) => Some(stop),
            // A stop-limit order trades as a limit order from the open.
            (Some(limit), true) => self.side.limit_fill(limit, bar),
            (Some(limit), false) if self.side.at_or_better(stop, limit) => Some(stop),
            // The bar can't tell whether the price came back to the limit after the stop.
            (Some(_), false) => None,
        };
        Attempt::at(price, true)
    }
}

/// The result of trying an order in one bar.
enum Attempt {
    Filled(f64),
    /// The price has reached the order's stop by now if `stop_reached`.
    NotFilled {
        stop_reached: bool,
    },
    /// The bar lacks a price the order needs.
    MissingPrices,
}

impl Attempt {
    fn at(price: Option<f64>, stop_reached: bool) -> Self {
        price.map_or(Self::NotFilled { stop_reached }, Self::Filled)
    }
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
    fn limit_fill(self, limit: f64, bar: FullBar) -> Option<f64> {
        let toward_limit = match self {
            Self::Buy => bar.low,
            Self::Sell => bar.high,
        };
        if self.at_or_better(bar.open, limit) {
            Some(bar.open)
        } else if self.at_or_better(toward_limit, limit) {
            Some(limit)
        } else {
            None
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
