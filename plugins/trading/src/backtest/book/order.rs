//! One order and what a broker's answers say about it.

use achart_core::Timestamp;
use core::cmp::Ordering;

use crate::reason;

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
    Place(OrderRequest),
    /// Take `new` in, in the place of the resting one called `old`.
    Replace { old: OrderName, new: OrderRequest },
    /// Cancel the order with this name, if it rests.
    Cancel(OrderName),
    /// Refuse `order`, since a number of it is missing, none or not finite. Its row was to put it
    /// in the place of the one called `replaces`, if it names one.
    Refuse {
        order: Asked,
        replaces: Option<OrderName>,
    },
}

/// An order as a row asks for it, or as the book makes one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OrderRequest {
    pub(crate) name: OrderName,
    /// The size the row asks for, with the order's sign.
    pub(crate) size: f64,
    /// What there is to fill of that, with the same sign: less than `size` once some has filled of
    /// the order that this one replaces, or once it was cut.
    pub(crate) quantity: f64,
    /// Whether it was cut down to what it may close.
    pub(crate) is_cut: bool,
    pub(crate) side: Side,
    pub(crate) limit: Option<f64>,
    pub(crate) stop: Option<f64>,
    pub(crate) lifetime: Lifetime,
    /// Whether it is a closing order, which can only make a position smaller.
    pub(crate) closes: bool,
    pub(crate) exits: Exits,
}

impl OrderRequest {
    /// An order for `size` at the market, or `None` if that is no size.
    pub(crate) fn market(name: OrderName, size: f64) -> Option<Self> {
        Some(Self {
            name,
            size,
            quantity: size,
            is_cut: false,
            side: Side::of(size)?,
            limit: None,
            stop: None,
            lifetime: Lifetime::AtOnce,
            closes: false,
            exits: Exits::default(),
        })
    }

    /// Whether the order trades or ends the first time it can: its row gives it no lifetime, or it
    /// has neither a limit nor a stop to wait for. A lifetime still ends such an order that finds
    /// no price before it is over.
    pub(crate) fn ends_at_once(&self) -> bool {
        self.is_market() || matches!(self.lifetime, Lifetime::AtOnce)
    }

    pub(crate) fn is_market(&self) -> bool {
        self.limit.is_none() && self.stop.is_none()
    }

    /// Whether it is a stop: a closing order with a stop price, whoever placed it.
    pub(crate) fn is_stop(&self) -> bool {
        self.closes && self.stop.is_some()
    }

    /// Whether an order of its kind may have the exits it asks for. What a closing order sells
    /// isn't bought again, so it has no stop loss, and only a stop that rests may have a target
    /// beside it.
    pub(crate) fn may_have_its_exits(&self) -> bool {
        let Exits {
            stop_loss,
            take_profit,
        } = self.exits;
        let may_have_target = self.is_stop() && !self.ends_at_once();
        !self.closes || (stop_loss.is_none() && (may_have_target || take_profit.is_none()))
    }

    /// The price that a stop asks for the target beside it, or `None` for any other order. The
    /// `take_profit` of an opening order is for what that order opens itself.
    pub(crate) fn target_beside(&self) -> Option<f64> {
        self.exits.take_profit.filter(|_| self.is_stop())
    }

    /// What an answer repeats of it, without what it may take over from an order it replaces.
    pub(crate) fn asked(&self) -> Asked {
        Asked {
            name: self.name,
            size: Some(self.size),
            limit: self.limit,
            stop: self.stop,
            closes: self.closes,
            of: None,
        }
    }
}

/// `quantity`, made no larger than `size`, which has no sign.
pub(crate) fn cut_down(quantity: f64, size: f64) -> f64 {
    quantity.abs().min(size).copysign(quantity)
}

/// What resting closing orders share when they would close the same part of a position.
///
/// It is the number of the first order on the claim, so a claim is as old as that order, whatever
/// has replaced it since. The older of two orders goes first, so a later one is cut before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ClaimId(pub(crate) usize);

/// What an order has from those that came before it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Roots {
    /// What a closing order claims while it rests. An opening order has the claim of its stop and
    /// its target.
    pub(crate) claim: ClaimId,
    /// The number of the first order in its row of replacements, which is its own if it replaced
    /// none.
    pub(crate) first: usize,
    /// How old a closing order is: its own number, or that of the first in the row of closing
    /// orders it took the place of. So a stop or a target that came with an order is as old as the
    /// fill that made it.
    pub(crate) since: usize,
    /// The time of the order that a stop or a target came with, which what replaces it keeps.
    pub(crate) of: Option<Timestamp>,
    /// Whether it is the target on its claim, if it has a limit and no stop price.
    pub(crate) is_target: bool,
}

impl Roots {
    /// Those of the order with the number `seq`, which came by itself.
    pub(crate) fn none(seq: usize) -> Self {
        Self {
            claim: ClaimId(seq),
            first: seq,
            since: seq,
            of: None,
            is_target: false,
        }
    }
}

/// An order the broker has taken in and that hasn't ended.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WorkingOrder {
    pub(crate) name: OrderName,
    /// The size its row asked for, or that a stop or a target was made for, with its sign.
    pub(crate) size: f64,
    /// What is still open, with the order's sign.
    pub(crate) quantity: f64,
    /// What has filled of it so far, with its sign.
    pub(crate) filled: f64,
    /// All that it was to fill, without a sign: its size when the book took it in, and what a stop
    /// or a target has grown by since.
    pub(crate) whole_size: f64,
    pub(crate) side: Side,
    pub(crate) limit: Option<f64>,
    pub(crate) stop: Option<f64>,
    pub(crate) lifetime: Lifetime,
    /// Whether it is a closing order, which can only make a position smaller.
    pub(crate) closes: bool,
    /// What the book makes for what the order opens. A closing order has none.
    pub(crate) exits: Exits,
    pub(crate) roots: Roots,
    /// Whether the price has reached the stop, which makes a stop-limit order a limit order.
    pub(crate) stop_reached: bool,
    /// Whether the book made it, as the stop or the target of another order. No row asked for it,
    /// so none refuses it.
    pub(crate) is_made: bool,
    pub(crate) told: Told,
}

/// What the broker's rows have said of an order so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Told {
    /// No row is about it yet.
    Nothing,
    /// No row is about it yet, and it was cut down in the meantime, which the first has to say.
    NothingOfTheCut,
    /// The last row about it says what is open.
    All,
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

impl Lifetime {
    /// Whether `time` is after the last at which the order can trade.
    pub(crate) fn is_over(self, time: Timestamp) -> bool {
        matches!(self, Self::Until(until) if until < time)
    }
}

impl WorkingOrder {
    pub(crate) fn new(request: OrderRequest, roots: Roots) -> Self {
        let OrderRequest {
            name,
            size,
            quantity,
            is_cut,
            side,
            limit,
            stop,
            lifetime,
            closes,
            exits,
        } = request;
        Self {
            name,
            size,
            quantity,
            filled: 0.0,
            whole_size: quantity.abs(),
            side,
            limit,
            stop,
            lifetime,
            closes,
            exits: if closes { Exits::default() } else { exits },
            roots,
            stop_reached: false,
            is_made: false,
            told: if is_cut {
                Told::NothingOfTheCut
            } else {
                Told::Nothing
            },
        }
    }

    /// Whether the order trades or ends the first time it can, as
    /// [`OrderRequest::ends_at_once`] says.
    pub(crate) fn ends_at_once(&self) -> bool {
        let is_market = self.limit.is_none() && self.stop.is_none();
        is_market || matches!(self.lifetime, Lifetime::AtOnce)
    }

    /// The last time at which the order can trade, or `None` if its row gives none.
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
        self.lifetime.is_over(time)
    }

    /// Whether it is a stop: a closing order with a stop price, whoever placed it.
    pub(crate) fn is_stop(&self) -> bool {
        self.closes && self.stop.is_some()
    }

    /// Whether it is a target: a closing limit order that the book made for a `take_profit`, or
    /// that took the place of one.
    pub(crate) fn is_target(&self) -> bool {
        self.closes && self.stop.is_none() && self.limit.is_some() && self.roots.is_target
    }

    pub(crate) fn asked(&self) -> Asked {
        Asked {
            name: self.name,
            size: Some(self.size),
            limit: self.limit,
            stop: self.stop,
            closes: self.closes,
            of: self.roots.of,
        }
    }

    /// Whether the broker has written a row about the order yet.
    pub(crate) fn is_answered(&self) -> bool {
        self.told == Told::All
    }

    /// The reason that the next row about the order gives if it was cut down since the last.
    fn untold_cut(&self) -> Option<Reason> {
        (self.told == Told::NothingOfTheCut).then_some(Reason::CutToFree)
    }

    /// Makes the order no larger than `size`.
    pub(crate) fn cut_to(&mut self, size: f64) {
        self.quantity = cut_down(self.quantity, size);
        self.told = Told::NothingOfTheCut;
    }

    /// The order with what is left of it after `quantity` filled, or `None` if that was all of it.
    pub(crate) fn after_fill(mut self, quantity: f64) -> Option<Self> {
        let left = self.quantity - quantity;
        if is_dust(left.abs(), self.whole_size) {
            return None;
        }
        self.quantity = left;
        self.filled += quantity;
        self.told = Told::All;
        Some(self)
    }
}

/// Why an order was refused, cut down or ended without filling whole: those of the words in
/// [`reason`] that the book uses. Each means what the word's constant says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// [`reason::LATE`]
    Late,
    /// [`reason::INVALID`]
    Invalid,
    /// [`reason::NOTHING_FREE`]
    NothingFree,
    /// [`reason::GONE`]
    Gone,
    /// [`reason::ALREADY_FILLED`]
    AlreadyFilled,
    /// [`reason::CUT_TO_FREE`]
    CutToFree,
    /// [`reason::CANCELLED`]
    Cancelled,
    /// [`reason::REPLACED`]
    Replaced,
    /// [`reason::EXPIRED`]
    Expired,
    /// [`reason::PARTNER_FILLED`]
    PartnerFilled,
    /// [`reason::FLAT`]
    Flat,
}

impl Reason {
    /// What the `reason` column of the fills says.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Late => reason::LATE,
            Self::Invalid => reason::INVALID,
            Self::NothingFree => reason::NOTHING_FREE,
            Self::Gone => reason::GONE,
            Self::AlreadyFilled => reason::ALREADY_FILLED,
            Self::CutToFree => reason::CUT_TO_FREE,
            Self::Cancelled => reason::CANCELLED,
            Self::Replaced => reason::REPLACED,
            Self::Expired => reason::EXPIRED,
            Self::PartnerFilled => reason::PARTNER_FILLED,
            Self::Flat => reason::FLAT,
        }
    }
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

/// What a row of the fills repeats of the order it is about.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Asked {
    pub(crate) name: OrderName,
    /// The size its row asked for, with its sign, before any cut, or `None` if that is no size. For
    /// a stop or a target that the book made, the size it was made for.
    pub(crate) size: Option<f64>,
    pub(crate) limit: Option<f64>,
    pub(crate) stop: Option<f64>,
    pub(crate) closes: bool,
    /// The time of the order that a stop or a target came with, as [`Roots::of`].
    pub(crate) of: Option<Timestamp>,
}

impl Asked {
    /// Whether both are the same, with the same IEEE-754 float bits.
    fn same_bits(self, other: Self) -> bool {
        let Self {
            name,
            size,
            limit,
            stop,
            closes,
            of,
        } = self;

        name == other.name
            && same_bits(size, other.size)
            && same_bits(limit, other.limit)
            && same_bits(stop, other.stop)
            && closes == other.closes
            && of == other.of
    }
}

/// Whether both are missing or have the same IEEE-754 bits (including `-0.0`).
pub(crate) fn same_bits(one: Option<f64>, other: Option<f64>) -> bool {
    one.map(f64::to_bits) == other.map(f64::to_bits)
}

/// What a row of the fills says about one order, aside from the row's time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FillBody {
    /// The order the row is about.
    pub(crate) order: Asked,
    pub(crate) quantity: f64,
    pub(crate) price: Option<f64>,
    /// The quantity still open after this row.
    pub(crate) remaining: f64,
    /// Why the order ended without filling whole, or that it was cut down.
    pub(crate) reason: Option<Reason>,
}

impl FillBody {
    /// Whether both rows say the same, with the same IEEE-754 float bits.
    pub(crate) fn same_bits(self, other: Self) -> bool {
        let Self {
            order,
            quantity,
            price,
            remaining,
            reason,
        } = self;

        order.same_bits(other.order)
            && quantity.to_bits() == other.quantity.to_bits()
            && same_bits(price, other.price)
            && remaining.to_bits() == other.remaining.to_bits()
            && reason == other.reason
    }
}

/// A row of the fills, about one order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fill {
    pub(crate) time: Timestamp,
    pub(crate) body: FillBody,
}

impl Fill {
    /// The row at `time` that fills `trade` of `order`, with `remaining` still open.
    pub(crate) fn filled(
        time: Timestamp,
        order: &WorkingOrder,
        trade: Trade,
        remaining: f64,
    ) -> Self {
        Self {
            time,
            body: FillBody {
                order: order.asked(),
                quantity: trade.quantity,
                price: Some(trade.price),
                remaining,
                reason: order.untold_cut(),
            },
        }
    }

    /// The row at `time` that ends `order` for this `reason`, with what was open of it unfilled.
    pub(crate) fn ended(time: Timestamp, order: Asked, reason: Reason) -> Self {
        Self {
            time,
            body: FillBody {
                order,
                quantity: 0.0,
                price: None,
                remaining: 0.0,
                reason: Some(reason),
            },
        }
    }

    /// The row at `time` that says how much of `order` rests.
    pub(crate) fn resting(time: Timestamp, order: &WorkingOrder) -> Self {
        Self {
            time,
            body: FillBody {
                order: order.asked(),
                quantity: 0.0,
                price: None,
                remaining: order.quantity,
                reason: order.untold_cut(),
            },
        }
    }
}
