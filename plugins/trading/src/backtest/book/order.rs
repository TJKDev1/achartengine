//! One order and what a broker's answers say about it.

use achart_core::Timestamp;
use core::cmp::Ordering;

/// The largest part of an order or a position that sums of binary fractions may leave of it, such as
/// what is left of 0.1 and 0.2 once 0.3 is sold.
const DUST: f64 = 1e-12;

/// Whether `size` is so small a part of `whole` that it is nothing but rounding. Both have no sign.
pub(crate) fn is_dust(size: f64, whole: f64) -> bool {
    size <= DUST * whole
}

/// Which of the broker's two inputs an order came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Source {
    /// The strategy's orders.
    Strategy,
    /// The orders placed by hand.
    Hand,
}

/// What names an order: the time it was placed, its id among the orders of that time, and the input
/// it came from. The open orders are sorted by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OrderName {
    pub(crate) time: Timestamp,
    pub(crate) id: i64,
    pub(crate) source: Source,
}

/// What one row of the orders asks of the broker.
pub(crate) enum Instruction {
    /// Take the order in.
    Place(WorkingOrder),
    /// Take `order` in, in the place of the resting one called `old`.
    Replace { old: OrderName, order: WorkingOrder },
    /// Cancel the order with this name, if it rests.
    Cancel(OrderName),
    /// Refuse the order with this name: a price of it isn't a number, or it asks for what this
    /// broker can't do.
    Refuse(OrderName),
}

/// An order the broker has taken in and not yet filled or closed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WorkingOrder {
    pub(crate) name: OrderName,
    /// What is still open, with the order's sign.
    pub(crate) quantity: f64,
    pub(crate) side: Side,
    pub(crate) limit: Option<f64>,
    pub(crate) stop: Option<f64>,
    pub(crate) lifetime: Lifetime,
    /// Whether it is a closing order, which can only make a position smaller.
    pub(crate) closes: bool,
    /// Whether the price has reached the stop, which makes a stop-limit order a limit order.
    pub(crate) stop_reached: bool,
    /// Whether the broker has written a row about the order yet.
    pub(crate) answered: bool,
    /// What filled of it in the last step or bar in which any did, and the time of that.
    pub(crate) filled: Option<(Timestamp, f64)>,
}

/// How long an order lives.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Lifetime {
    /// The first bar that has the prices the order needs.
    OneBar,
    /// Every bar dated at or before this time.
    Until(Timestamp),
}

impl WorkingOrder {
    /// Whether the open orders show both alike, to the bit.
    pub(crate) fn shows_same(&self, other: &Self) -> bool {
        let bits = |price: Option<f64>| price.map(f64::to_bits);
        self.name == other.name
            && self.quantity.to_bits() == other.quantity.to_bits()
            && bits(self.limit) == bits(other.limit)
            && bits(self.stop) == bits(other.stop)
            && self.until() == other.until()
            && self.closes == other.closes
    }

    pub(crate) fn is_for_one_bar(&self) -> bool {
        matches!(self.lifetime, Lifetime::OneBar)
    }

    /// The last time a bar may have for the order to trade there, or `None` for an order for one bar.
    pub(crate) fn until(&self) -> Option<Timestamp> {
        match self.lifetime {
            Lifetime::OneBar => None,
            Lifetime::Until(until) => Some(until),
        }
    }

    /// Whether it is a closing order that rests, and so claims what it is to close.
    pub(crate) fn rests_to_close(&self) -> bool {
        self.closes && !self.is_for_one_bar()
    }

    /// Makes the order no larger than `size`.
    pub(crate) fn cut_to(&mut self, size: f64) {
        self.quantity = self.quantity.abs().min(size).copysign(self.quantity);
    }

    /// The order with what is left of it after `quantity` filled at `time`, or `None` if
    /// that was all of it.
    pub(crate) fn after_fill(mut self, quantity: f64, time: Timestamp) -> Option<Self> {
        let left = self.quantity - quantity;
        if is_dust(left.abs(), self.quantity.abs()) {
            return None;
        }
        self.quantity = left;
        self.answered = true;
        let at_this_time = self.filled.filter(|&(at, _)| at == time);
        self.filled = Some((time, at_this_time.map_or(0.0, |(_, sum)| sum) + quantity));
        Some(self)
    }

    /// The order as it takes the place of `old`: without what `old` filled at or after this one's
    /// time. `None` if nothing is left, or the two trade different ways.
    pub(crate) fn in_place_of(mut self, old: &Self) -> Option<Self> {
        // A broker takes a row in before anything dated after it, so of the times at which the old
        // order filled, only the last can be at or after the row's.
        let since = old.filled.filter(|&(at, _)| at >= self.name.time);
        let left = self.quantity - since.map_or(0.0, |(_, filled)| filled);
        let turned = Side::of(left) != Some(self.side);
        if old.side != self.side || turned || is_dust(left.abs(), self.quantity.abs()) {
            return None;
        }
        self.quantity = left;
        Some(self)
    }
}

/// Which way an order trades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Buy,
    Sell,
}

impl Side {
    /// The side of an order of `quantity`, or `None` for a quantity of 0, which is no order.
    pub(crate) fn of(quantity: f64) -> Option<Self> {
        match quantity.partial_cmp(&0.0)? {
            Ordering::Greater => Some(Self::Buy),
            Ordering::Less => Some(Self::Sell),
            Ordering::Equal => None,
        }
    }
}

/// What a row of the fills says about one order, aside from the bar's time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FillBody {
    /// The order the row is about.
    pub(crate) name: OrderName,
    pub(crate) quantity: f64,
    pub(crate) price: Option<f64>,
    /// The quantity still open after this row.
    pub(crate) remaining: f64,
}

impl FillBody {
    /// Whether both rows have the same order name and IEEE-754 float bits (including `-0.0`).
    pub(crate) fn same_bits(self, other: Self) -> bool {
        self.name == other.name
            && self.quantity.to_bits() == other.quantity.to_bits()
            && self.price.map(f64::to_bits) == other.price.map(f64::to_bits)
            && self.remaining.to_bits() == other.remaining.to_bits()
    }
}

/// A row of the fills, about one order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fill {
    pub(crate) time: Timestamp,
    pub(crate) body: FillBody,
}

impl Fill {
    /// The row at `time` that fills `quantity` of the order called `name` at `price`, with
    /// `remaining` still open.
    pub(crate) fn filled(
        time: Timestamp,
        name: OrderName,
        (quantity, price): (f64, f64),
        remaining: f64,
    ) -> Self {
        Self {
            time,
            body: FillBody {
                name,
                quantity,
                price: Some(price),
                remaining,
            },
        }
    }

    /// The row at `time` that closes the order called `name` unfilled.
    pub(crate) fn closed(time: Timestamp, name: OrderName) -> Self {
        Self {
            time,
            body: FillBody {
                name,
                quantity: 0.0,
                price: None,
                remaining: 0.0,
            },
        }
    }

    /// The row at `time` that says `order` rests, with all of it open.
    pub(crate) fn resting(time: Timestamp, order: &WorkingOrder) -> Self {
        Self {
            time,
            body: FillBody {
                remaining: order.quantity,
                ..Self::closed(time, order.name).body
            },
        }
    }
}
