//! One order and what a broker's answers say about it.

use achart_core::Timestamp;
use core::cmp::Ordering;

/// The largest part of an order or a position that sums of binary fractions may leave of it, such
/// as what is left of 0.1 and 0.2 once 0.3 is sold.
const DUST: f64 = 1e-12;

/// Whether `size` is so small a part of `whole` that it is nothing but rounding. A `size` below 0,
/// as of an excess that isn't there, is nothing too. `whole` has no sign.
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
    /// Refuse the order with this name: a number of it is missing or none, or it asks for what this
    /// broker can't do.
    Refuse(OrderName),
}

/// An order the broker has taken in and that hasn't ended.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WorkingOrder {
    pub(crate) name: OrderName,
    /// What is still open, with the order's sign.
    pub(crate) quantity: f64,
    /// How much its row asked for, without a sign.
    pub(crate) first_size: f64,
    pub(crate) side: Side,
    pub(crate) limit: Option<f64>,
    pub(crate) stop: Option<f64>,
    pub(crate) lifetime: Lifetime,
    /// Whether it is a closing order, which can only make a position smaller.
    pub(crate) closes: bool,
    /// The prices at which what it opens is closed again. A row that places or replaces a stop may
    /// give one for its target, which the book then makes, so a closing order never keeps any.
    pub(crate) exits: Exits,
    /// What a closing order claims, shared with the others that would close the same. An opening
    /// order has the claim of its stop and its target. The book fills it in.
    pub(crate) claim: Option<usize>,
    /// The time of the order that a stop or a target came with. The book fills it in.
    pub(crate) of: Option<Timestamp>,
    /// Whether the price has reached the stop, which makes a stop-limit order a limit order.
    pub(crate) stop_reached: bool,
    /// Whether the broker has written a row about the order yet.
    pub(crate) answered: bool,
}

/// The prices at which what an order opens is closed again: at a loss and at a gain.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Exits {
    pub(crate) stop_loss: Option<f64>,
    pub(crate) take_profit: Option<f64>,
}

/// How long an order lives.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Lifetime {
    /// It fills the first time it can trade, or ends there.
    AtOnce,
    /// It rests, and can trade up to this time and at it.
    Until(Timestamp),
}

/// Why an order can't take the place of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Misfit {
    /// It trades the other way, or came on the other input.
    Unlike,
    /// The old order has filled all that the new one asks for.
    NothingLeft,
}

impl WorkingOrder {
    pub(crate) fn ends_at_once(&self) -> bool {
        matches!(self.lifetime, Lifetime::AtOnce)
    }

    /// The last time at which the order can trade, or `None` for one that ends at once.
    pub(crate) fn until(&self) -> Option<Timestamp> {
        match self.lifetime {
            Lifetime::AtOnce => None,
            Lifetime::Until(until) => Some(until),
        }
    }

    /// Whether the order claims a part of the position at `time`: it is a closing order that rests,
    /// and its time isn't over. One whose time is over can't fill, though it may not have ended
    /// yet.
    pub(crate) fn claims_position(&self, time: Timestamp) -> bool {
        self.closes && !self.ends_at_once() && !self.is_over(time)
    }

    /// Whether `time` is after the last at which the order can trade.
    pub(crate) fn is_over(&self, time: Timestamp) -> bool {
        self.until().is_some_and(|until| until < time)
    }

    /// Whether it is a stop: a closing order with a stop price, whoever placed it.
    pub(crate) fn is_stop(&self) -> bool {
        self.closes && self.stop.is_some()
    }

    /// Whether it is a target: a closing limit order that came with another order.
    pub(crate) fn is_target(&self) -> bool {
        self.closes && self.stop.is_none() && self.of.is_some()
    }

    /// Makes the order no larger than `size`.
    pub(crate) fn cut_to(&mut self, size: f64) {
        self.quantity = self.quantity.abs().min(size).copysign(self.quantity);
    }

    /// The order with what is left of it after `quantity` filled, or `None` if that was all of it.
    pub(crate) fn after_fill(mut self, quantity: f64) -> Option<Self> {
        let left = self.quantity - quantity;
        if is_dust(left.abs(), self.first_size) {
            return None;
        }
        self.quantity = left;
        self.answered = true;
        Some(self)
    }

    /// The order as it takes the place of `old`, of which `filled` has filled since this one's
    /// time. Both must trade the same way and come on the same input.
    pub(crate) fn in_place_of(mut self, old: &Self, filled: f64) -> Result<Self, Misfit> {
        if old.side != self.side || old.name.source != self.name.source {
            return Err(Misfit::Unlike);
        }
        let left = self.quantity - filled;
        if Side::of(left) != Some(self.side) || is_dust(left.abs(), self.first_size) {
            return Err(Misfit::NothingLeft);
        }
        self.quantity = left;
        Ok(self)
    }
}

/// Why an order ended without filling whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// The broker never took it in.
    Refused,
    /// A row cancelled it.
    Cancelled,
    /// Another order took its place.
    Replaced,
    /// Its time was over.
    Expired,
    /// The stop it was the target of sold what both claimed, or the other way round.
    PartnerFilled,
    /// Another order sold what it would have closed.
    NothingLeft,
}

/// Which way an order trades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Buy,
    Sell,
}

impl Side {
    /// Whether `price` is `limit` or better: no more for a buy, no less for a sell.
    pub(crate) fn at_or_better(self, price: f64, limit: f64) -> bool {
        match self {
            Self::Buy => price <= limit,
            Self::Sell => price >= limit,
        }
    }
    /// The side of an order of `quantity`, or `None` for a quantity of 0, which is no order.
    pub(crate) fn of(quantity: f64) -> Option<Self> {
        match quantity.partial_cmp(&0.0)? {
            Ordering::Greater => Some(Self::Buy),
            Ordering::Less => Some(Self::Sell),
            Ordering::Equal => None,
        }
    }
}

/// A trade that fills an order or a part of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Trade {
    /// With the order's sign.
    pub(crate) quantity: f64,
    pub(crate) price: f64,
}

/// What a row of the fills says about one order, aside from the row's time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FillBody {
    /// The order the row is about.
    pub(crate) name: OrderName,
    pub(crate) quantity: f64,
    pub(crate) price: Option<f64>,
    /// The quantity still open after this row.
    pub(crate) remaining: f64,
    /// Why the order ended, if it did without filling whole.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the fills have no column for it before #1018")
    )]
    pub(crate) end: Option<End>,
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
    /// The row at `time` that fills `trade` of the order called `name`, with `remaining` still
    /// open.
    pub(crate) fn filled(time: Timestamp, name: OrderName, trade: Trade, remaining: f64) -> Self {
        Self {
            time,
            body: FillBody {
                name,
                quantity: trade.quantity,
                price: Some(trade.price),
                remaining,
                end: None,
            },
        }
    }

    /// The row at `time` that ends the order called `name` for the reason `end`, with what was open
    /// of it unfilled.
    pub(crate) fn ended(time: Timestamp, name: OrderName, end: End) -> Self {
        Self {
            time,
            body: FillBody {
                name,
                quantity: 0.0,
                price: None,
                remaining: 0.0,
                end: Some(end),
            },
        }
    }

    /// The row at `time` that says `order` rests, with all of it open.
    pub(crate) fn resting(time: Timestamp, order: &WorkingOrder) -> Self {
        Self {
            time,
            body: FillBody {
                name: order.name,
                quantity: 0.0,
                price: None,
                remaining: order.quantity,
                end: None,
            },
        }
    }
}
