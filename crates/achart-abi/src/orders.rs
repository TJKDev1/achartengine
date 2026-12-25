//! Orders a user places by hand, as a panel requests them and hears of them (ADR 0105).
//!
//! A panel requests one with [`HostRequest::RequestOrder`](crate::HostRequest::RequestOrder), whose
//! call gets an [`OrderNews`] for each thing that becomes of it. The call names no broker: it goes
//! to the one the user connected the panel to, and
//! [`HostRequest::CanOrder`](crate::HostRequest::CanOrder) says whether there is one.
//!
//! [`asks_for_order`] and [`ends_order`] are for whoever reads the rows between a strategy and its
//! broker: whether one asks for an order, and whether one ends it.

use achart_core::Timestamp;
use achart_draw::Rect;
use alloc::string::String;
use alloc::vec::Vec;

use crate::read::{Reader, malformed};
use crate::shell::read_anchor;
use crate::tool::write_rect;
use crate::write::Writer;
use crate::{CallValue, DecodeError, TooLarge};

/// The words of [`OrderNews::NotSent`] that a host uses. A panel shows a text of its own for each
/// it knows, and says for any other that the order wasn't sent.
pub mod not_sent {
    /// The user has connected the panel to no broker, or disconnected it meanwhile.
    pub const NOT_CONNECTED: &str = "not-connected";
    /// The broker isn't ready: it hasn't run yet or hasn't read its account, or it takes no orders
    /// by hand.
    pub const NOT_READY: &str = "not-ready";
    /// A stop-loss or a target is on the wrong side of the order's price or of each other, or the
    /// order is a closing one that can't have it.
    pub const INVALID: &str = "invalid";
    /// No such order rests at the broker.
    pub const NO_SUCH_ORDER: &str = "no-such-order";
    /// The order is a strategy's, which can be cancelled and not replaced.
    pub const STRATEGY: &str = "strategy";
    /// Nothing is held, so there is nothing to close.
    pub const NOTHING_HELD: &str = "nothing-held";
    /// The host can't be sure how much there is to close: the broker doesn't say what it holds, or
    /// another order waits for its answer.
    pub const UNSURE: &str = "unsure";
    /// Too many orders wait for the broker.
    pub const TOO_MANY: &str = "too-many";
    /// The order couldn't go out in time: the broker wasn't ready, or the app hadn't taken it.
    pub const LATE: &str = "late";
    /// The broker was changed or removed before the order went out.
    pub const BROKER_CHANGED: &str = "broker-changed";
    /// It was taken back while it waited, as by a cancel of the order it was to replace.
    pub const WITHDRAWN: &str = "withdrawn";
    /// The order is a stop, the host asked the user, and the user kept it.
    pub const KEPT: &str = "kept";
    /// The order is a stop, and the question about it closed by itself, as when nobody answered or
    /// the stop changed or ended meanwhile.
    pub const NOT_ANSWERED: &str = "not-answered";
}

/// An order to place: what it asks for, without its name.
///
/// Without a limit and a stop it is a market order, and with both it becomes a limit order once its
/// stop has traded. A broker may refuse an order for what it can't do, such as a `stop_loss` or a
/// `take_profit`.
///
/// A host doesn't know a market's limits, so an order with a price below 0 or a size that can't be
/// traded goes out, and the broker refuses it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewOrder {
    /// How much: above 0 buys and below 0 sells.
    pub quantity: f64,
    /// The worst price it may fill at.
    pub limit: Option<f64>,
    /// The price that has to trade before it counts.
    pub stop: Option<f64>,
    /// The last bar it may fill in, by the time that bar opens. Without it, the order lives for one
    /// bar. During its last bar an order is placed or replaced later than its `until`, so a host
    /// mustn't refuse it for that: only the broker knows its bars, and answers one that comes late.
    /// [`UNTIL_CANCELLED`](Self::UNTIL_CANCELLED) makes it rest until it fills or is cancelled.
    pub until: Option<Timestamp>,
    /// Whether it can only make a position smaller.
    pub closes: bool,
    /// The price at which what it buys or sells is closed again at a loss.
    pub stop_loss: Option<f64>,
    /// The price at which it is closed again at a gain.
    pub take_profit: Option<f64>,
}

impl NewOrder {
    /// The [`until`](Self::until) of an order that rests until it fills or is cancelled.
    pub const UNTIL_CANCELLED: Timestamp = Timestamp(i64::MAX);

    /// An order for `quantity` at the market, to start from: above 0 buys and below 0 sells.
    #[must_use]
    pub const fn market(quantity: f64) -> Self {
        Self {
            quantity,
            limit: None,
            stop: None,
            until: None,
            closes: false,
            stop_loss: None,
            take_profit: None,
        }
    }
}

/// The name of an order at its broker, as `open_orders` lists it.
///
/// It means something only at that broker, and a panel never learns which one that is. So a panel
/// forgets the names it has once it can't order any more, since the user may connect it to another
/// broker next, where the same name can be another order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OrderName {
    /// Whether it came from the strategy's orders, and not from those placed by hand.
    pub strategy: bool,
    /// When it was placed.
    pub time: Timestamp,
    /// Its id, which tells apart the orders of one time.
    pub id: i64,
}

/// The columns by which the host finds a broker's answers among its outputs (ADR 0105). The first
/// output with all of them answers a strategy's orders, and the second those by hand.
pub const ANSWER_COLUMNS: [&str; 3] = ["order", "id", "remaining"];

/// The columns by which the host finds a broker's output `open_orders` (ADR 0105).
pub const OPEN_ORDERS_COLUMNS: [&str; 4] = ["strategy", "id", "remaining", "stop"];

/// Whether a row of an orders input asks its broker for an order, so that the broker has to answer
/// it (ADR 0105). The arguments are the row's columns of these names, `None` where one is missing.
///
/// A row without an `id` asks for nothing, since no answer could name its order. One that sets
/// `cancels` only cancels. A new order needs a size that is a number and not 0. A row that sets
/// `replaces` asks for something without a size too, and is refused then.
#[must_use]
pub fn asks_for_order(
    id: Option<i64>,
    quantity: Option<f64>,
    cancels: Option<Timestamp>,
    replaces: Option<Timestamp>,
) -> bool {
    let has_size = quantity.is_some_and(|size| size.is_finite() && size != 0.0);
    id.is_some() && cancels.is_none() && (has_size || replaces.is_some())
}

/// Whether a row of a broker's `fills` or `hand_fills` with this `remaining` ends its order, so
/// that it is the broker's answer: only exactly 0 does. One that says how much still rests is no
/// answer. The order is answered once `open_orders` lists it, which may be a step later (ADR 0105).
#[must_use]
pub fn ends_order(remaining: Option<f64>) -> bool {
    remaining == Some(0.0)
}

/// What a panel requests in the user's name.
///
/// | Request | Encoding |
/// |-----|----------|
/// | Place | `[0, order]` |
/// | Replace | `[1, name, order]` |
/// | Cancel | `[2, name]` |
/// | Close | `[3]` |
///
/// A name is `[strategy: bool, time, id]`, and an order `[quantity: f64, limit, stop, until,
/// closes: bool, stop_loss, take_profit]`, with nil for what it doesn't have. A size or a price
/// that isn't finite, and a size of 0, don't decode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OrderRequest {
    /// Place a new order.
    Place(NewOrder),
    /// Place an order in place of one that rests.
    Replace {
        /// The resting order, which was placed by hand.
        order: OrderName,
        /// The order that takes its place. Its quantity is what may still fill.
        with: NewOrder,
    },
    /// Cancel a resting order. For a stop the user is asked first.
    Cancel(OrderName),
    /// Close the whole position at the market. The host takes the side and the size from what the
    /// broker holds when the order goes out. It also sells what a stop or a target claims, and ends
    /// every closing order that rests.
    Close,
}

/// An [`OrderRequest`] and where its control is, for
/// [`HostRequest::RequestOrder`](crate::HostRequest::RequestOrder).
///
/// It is encoded when it is made. Every plugin links the code that encodes a host call, and this
/// way only one that requests orders links the code that encodes an order.
#[derive(Clone, Debug, PartialEq)]
pub struct EncodedOrder {
    request: OrderRequest,
    anchor: Option<Rect>,
    /// Both, as the call carries them.
    encoded: Vec<u8>,
}

impl EncodedOrder {
    /// `request` for a control at `anchor`, in the panel's own pixels.
    #[must_use]
    pub fn new(request: OrderRequest, anchor: Option<Rect>) -> Self {
        let mut writer = Writer::new();
        request.write(&mut writer);
        match anchor {
            Some(anchor) => write_rect(&mut writer, anchor),
            None => writer.nil(),
        }
        Self {
            request,
            anchor,
            // It has no text or list that could be too long.
            encoded: writer.finish().unwrap_or_default(),
        }
    }

    /// What the user wants.
    #[must_use]
    pub const fn request(&self) -> OrderRequest {
        self.request
    }

    /// Where the control is that the user pressed, for a question the app draws beside it. It
    /// decides nothing else.
    #[must_use]
    pub const fn anchor(&self) -> Option<Rect> {
        self.anchor
    }

    pub(crate) fn encoded(&self) -> &[u8] {
        &self.encoded
    }

    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let request = OrderRequest::read(reader)?;
        let anchor = if reader.nil() {
            None
        } else {
            Some(read_anchor(reader)?)
        };
        Ok(Self::new(request, anchor))
    }
}

/// What became of what a panel requested, from the call's results.
///
/// | News | Encoding |
/// |------|----------|
/// | Asking | `[0]` |
/// | Sent | `[1, name]` |
/// | Answered | `[2, name]` |
/// | Unknown | `[3, name]` |
/// | Not sent | `[4, why: str]` |
/// | Already ended | `[5]` |
///
/// A panel hears the names of its own orders only. The words of [`not_sent`] can tell it a little
/// of the account besides, such as that nothing is held. It reads the rest from the broker's
/// outputs, if it is wired to them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderNews {
    /// The order it wants to cancel or replace is a stop, and the user is being asked.
    Asking,
    /// It went out under this name, and the broker hasn't answered yet. For a cancel, the name is
    /// that of the order to cancel.
    Sent(OrderName),
    /// The broker lists it in `open_orders`, or says in its `hand_fills` that nothing is left of
    /// it, as for a refusal. A cancel is answered once nothing rests that it was about. The last
    /// news.
    Answered(OrderName),
    /// It went out, and the broker started over before it answered. Nobody knows whether the broker
    /// took it, so don't say that it was cancelled or refused. It may still be answered.
    Unknown(OrderName),
    /// It didn't go out and never will, for the reason this word gives, one of [`not_sent`]. The
    /// last news.
    NotSent(String),
    /// A cancel that wasn't needed any more, since its order ended before. The last news.
    AlreadyEnded,
}

impl OrderNews {
    /// Whether nothing comes after it, so the call has ended.
    #[must_use]
    pub fn is_last(&self) -> bool {
        match self {
            Self::Answered(_) | Self::NotSent(_) | Self::AlreadyEnded => true,
            Self::Asking | Self::Sent(_) | Self::Unknown(_) => false,
        }
    }
}

// The kinds of `OrderRequest`.
const PLACE: u64 = 0;
const REPLACE: u64 = 1;
const CANCEL: u64 = 2;
const CLOSE: u64 = 3;

impl OrderRequest {
    fn write(&self, writer: &mut Writer) {
        match self {
            Self::Place(order) => {
                writer.array(2);
                writer.uint(PLACE);
                write_order(writer, order);
            }
            Self::Replace { order, with } => {
                writer.array(3);
                writer.uint(REPLACE);
                write_name(writer, order);
                write_order(writer, with);
            }
            Self::Cancel(order) => {
                writer.array(2);
                writer.uint(CANCEL);
                write_name(writer, order);
            }
            Self::Close => {
                writer.array(1);
                writer.uint(CLOSE);
            }
        }
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "what to order: [0, order], [1, name, order], [2, name] or [3]";
        let at = reader.at();
        let fields = reader.array(EXPECTED)?;
        let kind = reader.uint(EXPECTED)?;
        match (kind, fields) {
            (PLACE, 2) => Ok(Self::Place(read_order(reader)?)),
            (REPLACE, 3) => Ok(Self::Replace {
                order: read_name(reader)?,
                with: read_order(reader)?,
            }),
            (CANCEL, 2) => Ok(Self::Cancel(read_name(reader)?)),
            (CLOSE, 1) => Ok(Self::Close),
            _ => Err(malformed(EXPECTED, at)),
        }
    }
}

fn write_name(writer: &mut Writer, name: &OrderName) {
    writer.array(3);
    writer.bool(name.strategy);
    writer.int(name.time.0);
    writer.int(name.id);
}

fn read_name(reader: &mut Reader<'_>) -> Result<OrderName, DecodeError> {
    reader.fields(3, "an order's name: [strategy, time, id]")?;
    Ok(OrderName {
        strategy: reader.bool("whether an order is a strategy's: a bool")?,
        time: Timestamp(reader.int("an order's time: an integer")?),
        id: reader.int("an order's id: an integer")?,
    })
}

fn write_order(writer: &mut Writer, order: &NewOrder) {
    let NewOrder {
        quantity,
        limit,
        stop,
        until,
        closes,
        stop_loss,
        take_profit,
    } = *order;
    let price = |writer: &mut Writer, price: Option<f64>| match price {
        Some(price) => writer.f64(price),
        None => writer.nil(),
    };
    writer.array(7);
    writer.f64(quantity);
    price(writer, limit);
    price(writer, stop);
    match until {
        Some(until) => writer.int(until.0),
        None => writer.nil(),
    }
    writer.bool(closes);
    price(writer, stop_loss);
    price(writer, take_profit);
}

fn read_order(reader: &mut Reader<'_>) -> Result<NewOrder, DecodeError> {
    const SIZE: &str = "an order's size: a finite f64 other than 0";
    reader.fields(7, "an order: an array of 7")?;
    let at = reader.at();
    let quantity = reader.f64(SIZE)?;
    if !quantity.is_finite() || quantity == 0.0 {
        return Err(malformed(SIZE, at));
    }
    Ok(NewOrder {
        quantity,
        limit: read_price(reader)?,
        stop: read_price(reader)?,
        until: if reader.nil() {
            None
        } else {
            Some(Timestamp(
                reader.int("an order's until: an integer or nil")?,
            ))
        },
        closes: reader.bool("whether an order closes: a bool")?,
        stop_loss: read_price(reader)?,
        take_profit: read_price(reader)?,
    })
}

fn read_price(reader: &mut Reader<'_>) -> Result<Option<f64>, DecodeError> {
    const PRICE: &str = "an order's price: a finite f64 or nil";
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    let price = reader.f64(PRICE)?;
    if price.is_finite() {
        Ok(Some(price))
    } else {
        Err(malformed(PRICE, at))
    }
}

// The kinds of `OrderNews`.
const ASKING: u64 = 0;
const SENT: u64 = 1;
const ANSWERED: u64 = 2;
const UNKNOWN: u64 = 3;
const NOT_SENT: u64 = 4;
const ALREADY_ENDED: u64 = 5;

impl CallValue for OrderNews {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        let named = |writer: &mut Writer, tag, name| {
            writer.array(2);
            writer.uint(tag);
            write_name(writer, name);
        };
        let bare = |writer: &mut Writer, tag| {
            writer.array(1);
            writer.uint(tag);
        };
        match self {
            Self::Asking => bare(&mut writer, ASKING),
            Self::Sent(name) => named(&mut writer, SENT, name),
            Self::Answered(name) => named(&mut writer, ANSWERED, name),
            Self::Unknown(name) => named(&mut writer, UNKNOWN, name),
            Self::NotSent(why) => {
                writer.array(2);
                writer.uint(NOT_SENT);
                writer.str(why);
            }
            Self::AlreadyEnded => bare(&mut writer, ALREADY_ENDED),
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "news of an order: [0], [1, name], [2, name], [3, name], \
                                [4, why: str] or [5]";
        let mut reader = Reader::new(bytes);
        let fields = reader.array(EXPECTED)?;
        let news = match (reader.uint(EXPECTED)?, fields) {
            (ASKING, 1) => Self::Asking,
            (SENT, 2) => Self::Sent(read_name(&mut reader)?),
            (ANSWERED, 2) => Self::Answered(read_name(&mut reader)?),
            (UNKNOWN, 2) => Self::Unknown(read_name(&mut reader)?),
            (NOT_SENT, 2) => Self::NotSent(reader.str("why an order wasn't sent: a str")?.into()),
            (ALREADY_ENDED, 1) => Self::AlreadyEnded,
            _ => return Err(malformed(EXPECTED, 0)),
        };
        reader.end()?;
        Ok(news)
    }
}

#[cfg(test)]
mod tests;
