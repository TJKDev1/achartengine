//! The datasets that pass between strategies and brokers (ADR 0027).

use achart_core::{ColumnSpec, ColumnType, Schema, Timestamp};
use alloc::vec;
use alloc::vec::Vec;

/// The tag of a port that carries orders (ADR 0031). A strategy's orders output has it, and a
/// broker's orders input needs it, so an output that only happens to have a `quantity` column
/// can't feed a broker. The host gives it to a plugin's output only with the `orders` grant.
///
/// It's `achart_abi::tags::ORDERS` again, since this crate depends only on `achart-core`, and
/// a test checks that the two agree.
pub const ORDERS_TAG: &str = "orders";

/// The tag of a port that carries orders placed by hand (ADR 0105). A broker's input for them needs
/// it, and only the host's own node may have it, so no plugin can place an order in the user's
/// name.
///
/// It's `achart_abi::tags::ORDERS_BY_HAND` again, for the reason [`ORDERS_TAG`] is. The host drops
/// it from every plugin's output.
pub const HAND_ORDERS_TAG: &str = "orders-by-hand";

/// The `until` of an order that rests until it fills or is cancelled: the latest time a
/// timestamp can hold, in the year 2262, which no bar reaches (ADR 0049).
pub const UNTIL_CANCELLED: Timestamp = Timestamp(i64::MAX);

/// What a strategy writes and a broker reads: `time`, `id`, `quantity`, `limit`, `stop`,
/// `until`, `cancels`, `closes`, `replaces`, `stop_loss` and `take_profit`, keyed by `time`.
///
/// Each row places an order, replaces one or cancels one (ADR 0049, ADR 0105). An order is named by
/// its `time` and its `id`, which tells apart the orders a strategy places at one time. `time` is
/// the time of the row the strategy decided on, such as the bar whose close crossed a line, so a
/// broker acts on the row after that bar, never during it. A row with no `id` is no order.
///
/// `quantity` is signed: above 0 buys, below 0 sells. A missing quantity, or one of 0, is no
/// order. `limit` is the worst price the order may fill at: the most a buy pays, the least a
/// sell takes. `stop` holds the order back until the price trades at it or beyond: up to it
/// for a buy, down to it for a sell. An order with neither is a market order, and one with both
/// is a stop-limit order, which becomes a limit order at its stop.
///
/// `until` is how long the order lives. A missing `until` makes an order for one bar, the first
/// after it that has the prices it needs, where it fills or ends unfilled. An order with an
/// `until` rests in every bar dated at or before it, and ends unfilled at the first bar dated
/// after it. [`UNTIL_CANCELLED`] makes an order that rests until it fills or is cancelled. A market
/// order never rests, whatever its `until`: it fills at the first open it gets, if that isn't after
/// its `until`.
///
/// A row with a value in `cancels` places nothing: it cancels the order placed at that time
/// with the row's `id`, and its other columns are ignored. A strategy leaves its quantity
/// missing, so a broker that doesn't know cancels reads it as no order.
///
/// The other columns are ADR 0105's, and a broker reads them only if they are there, so a strategy
/// can leave them out of its output's schema:
///
/// - `closes` marks a closing order, which can only make a position smaller. The broker cuts it
///   down to what is held, and refuses it if nothing is.
/// - `replaces` names an order as `cancels` does. The row's order takes the place of that one, and
///   its `quantity` is what may still fill at the row's time. Without an `until`, a limit or stop
///   order that replaces a stop or a target lives as long as that one. What replaces a closing
///   order is one too, whatever `closes` says.
/// - `stop_loss` and `take_profit` are the prices at which what the order buys or sells is closed
///   again, at a loss and at a gain. The orders the broker makes for them have ids that follow from
///   the lower 32 bits of this order's id. So a strategy with several open orders has to give them
///   different ids if it wants to move their stops and targets: two rows of one time that move
///   stops with the same id would have one name, and a broker skips the second.
#[must_use]
pub fn orders_schema() -> Schema {
    Schema {
        columns: order_columns(),
        key: Some(ColumnType::Timestamp),
        tags: vec![ORDERS_TAG.into()],
    }
}

/// The orders a user places by hand, which the host writes for a broker (ADR 0105): the columns of
/// [`orders_schema`], and `strategy`, keyed by `time`.
///
/// `strategy` is `true` in a row that cancels an order of a strategy's, so `cancels` names one from
/// the broker's other input. The broker answers it with the strategy's fills. A strategy's order
/// can't be replaced by hand.
#[must_use]
pub fn hand_orders_schema() -> Schema {
    let mut columns = order_columns();
    columns.push(ColumnSpec::new("strategy", ColumnType::Bool));
    Schema {
        columns,
        key: Some(ColumnType::Timestamp),
        tags: vec![HAND_ORDERS_TAG.into()],
    }
}

/// The columns that a strategy's orders and those placed by hand share.
fn order_columns() -> Vec<ColumnSpec> {
    vec![
        ColumnSpec::new("time", ColumnType::Timestamp),
        ColumnSpec::new("id", ColumnType::I64),
        ColumnSpec::new("quantity", ColumnType::F64),
        ColumnSpec::new("limit", ColumnType::F64),
        ColumnSpec::new("stop", ColumnType::F64),
        ColumnSpec::new("until", ColumnType::Timestamp),
        ColumnSpec::new("cancels", ColumnType::Timestamp),
        ColumnSpec::new("closes", ColumnType::Bool),
        ColumnSpec::new("replaces", ColumnType::Timestamp),
        ColumnSpec::new("stop_loss", ColumnType::F64),
        ColumnSpec::new("take_profit", ColumnType::F64),
    ]
}

/// What a broker writes about the orders of one of its inputs: `time`, `order`, `id`, `quantity`,
/// `price`, `remaining`, `live`, `asked`, `fee`, `limit`, `stop`, `closes`, `of`, `reason` and
/// `message`, keyed by `time`.
///
/// Each row is news about one order: `time` is when the broker had it, and `order` and `id`
/// name the order, so a strategy that reads its fills over a feedback edge can tell which order
/// each row is about (ADR 0042). `quantity` is what filled, with the order's sign, and `price`
/// is what each unit cost or brought in. A row that fills nothing has a quantity of 0 and no
/// price.
///
/// `remaining` is the quantity still open after the row, with the order's sign. An order rests
/// while its last row has a `remaining` other than 0, and is done once it has a row with 0:
/// filled, cancelled, expired or refused (ADR 0049). A broker writes a row for each order in the
/// first bar after it, so an order that doesn't fill there gets a row that says it rests.
///
/// `live` is `true` only when the fill was a real trade, so a fill on paper or in a backtest
/// can never be taken for one (ADR 0020).
///
/// The rest says more to whoever reads a row, and is missing where the broker doesn't know it (ADR
/// 0105):
///
/// - `asked` is the size the order's row asked for, with its sign, before the broker cut it. Every
///   row has it, so a refused order still shows its side and its size. What the old order or its
///   partner filled since a replacement's row comes off without a reason, so an `asked` of 3 with a
///   `remaining` of 1 can appear. For a stop or a target that the broker makes, it is the size it
///   was made for, and it grows as more of its order fills. It is missing if the order's row had no
///   valid size.
/// - `fee` is what the fill cost in fees, in the quote currency, below 0 if the exchange paid. It
///   is missing in a row that fills nothing.
/// - `limit` and `stop` are the order's own. A missing one means that the order has none, or that
///   its row gave a price that is no number.
/// - `closes` says whether it is a closing order. What replaces one is one too, also if its row
///   doesn't say so or is refused. If the broker doesn't know the order that a refused row names,
///   it is what the row said.
/// - `of` is the time of the order that a stop or a target came with, as in
///   [`open_orders_schema`]: what replaces one of them keeps it, a stop placed on its own gives its
///   own time, and any other order has none. A refused replacement has that of the order it names,
///   and none if the broker doesn't know it. So the broker made an order itself if its `id` is 2^32
///   or more and its `of` is the same as its `order`. A replacement of such an order has its id,
///   and an earlier `of`.
/// - `reason` says why the order was refused, ended or cut down, with a word of
///   [`reason`](mod@crate::reason), which also explains how to read such a row. The first row about
///   a stop or a target that the broker makes can say that it ended, since such an order is never
///   refused. An ordinary fill has none.
/// - `message` is what the exchange said, in its own words. It comes from outside, so show it as
///   plain text only.
///
/// A broker that takes orders by hand has two outputs with these columns. The first answers the
/// strategy's orders and the second those placed by hand, and a reader tells them apart by that
/// order (ADR 0105).
#[must_use]
pub fn fills_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("order", ColumnType::Timestamp),
            ColumnSpec::new("id", ColumnType::I64),
            ColumnSpec::new("quantity", ColumnType::F64),
            ColumnSpec::new("price", ColumnType::F64),
            ColumnSpec::new("remaining", ColumnType::F64),
            ColumnSpec::new("live", ColumnType::Bool),
            ColumnSpec::new("asked", ColumnType::F64),
            ColumnSpec::new("fee", ColumnType::F64),
            ColumnSpec::new("limit", ColumnType::F64),
            ColumnSpec::new("stop", ColumnType::F64),
            ColumnSpec::new("closes", ColumnType::Bool),
            ColumnSpec::new("of", ColumnType::Timestamp),
            ColumnSpec::new("reason", ColumnType::Str),
            ColumnSpec::new("message", ColumnType::Str),
        ],
        key: Some(ColumnType::Timestamp),
        tags: vec![],
    }
}

/// What rests with a broker now (ADR 0105): a row for each order that can still fill, keyed by its
/// `time`. It is a list and no log: a row goes away when its order ends.
///
/// The rows are sorted by `time`, then by `id`, and then a strategy's order comes before one placed
/// by hand. `strategy`, `time` and `id` are the order's name: whether it came from the strategy's
/// orders, and not from those placed by hand, when it was placed, and its id. `remaining` is what
/// is still open, with the order's sign, and `filled` what has filled of it so far. The two
/// together are its whole size, which may be less than it asked for if the broker cut it down.
/// `limit`, `stop`, `until`, `closes`, `stop_loss` and `take_profit` are the order's own.
///
/// `of` is the time of the order that a stop or a target came with, so the two can be shown as a
/// pair. What replaces one of them keeps it, a limit order in the place of a stop too. A stop
/// placed on its own gives its own time, and any other order has none. `kept` says of a stop or a
/// target whether the broker holds it itself, so that it does nothing while the app isn't running.
/// A [`BacktestBroker`](crate::BacktestBroker) says `false`, since no app has to run for it.
#[must_use]
pub fn open_orders_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("strategy", ColumnType::Bool),
            ColumnSpec::new("id", ColumnType::I64),
            ColumnSpec::new("remaining", ColumnType::F64),
            ColumnSpec::new("filled", ColumnType::F64),
            ColumnSpec::new("limit", ColumnType::F64),
            ColumnSpec::new("stop", ColumnType::F64),
            ColumnSpec::new("until", ColumnType::Timestamp),
            ColumnSpec::new("closes", ColumnType::Bool),
            ColumnSpec::new("stop_loss", ColumnType::F64),
            ColumnSpec::new("take_profit", ColumnType::F64),
            ColumnSpec::new("of", ColumnType::Timestamp),
            ColumnSpec::new("kept", ColumnType::Bool),
        ],
        key: Some(ColumnType::Timestamp),
        tags: vec![],
    }
}

/// What a broker writes for each bar: `time`, `position`, `pnl`, `average`, `free`, `cash` and
/// `free_cash`, keyed by `time`.
///
/// `position` is the quantity held after the bar's fills. `pnl` is the profit or loss so far at
/// the bar's close, counting what is held at that close, and after fees where there are any. It is
/// that of the whole account since its start: one position's follows from `average` and the price.
///
/// The rest is missing where the broker doesn't know it (ADR 0105):
///
/// - `average` is the average cost of what is held: the mean price of the units bought, or of those
///   sold for a short position, so it is above 0 for both. A trade that makes the position smaller
///   doesn't change it, and one that changes its side starts it again at that trade's price. What
///   the position gains at a price is `position * (price - average)`, before fees. It is missing
///   when nothing is held, or when the broker doesn't know what was paid, as for coins bought
///   elsewhere.
/// - `free` is the part of `position` that no closing order in the open orders is there for, with
///   its sign, and never past 0. A stop and its target are there for the same part, which counts
///   once. So a ticket can offer it without taking what a stop protects.
/// - `cash` is the money in the account, in the market's quote currency, and `free_cash` the part
///   of it that no resting order claims.
#[must_use]
pub fn positions_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("position", ColumnType::F64),
            ColumnSpec::new("pnl", ColumnType::F64),
            ColumnSpec::new("average", ColumnType::F64),
            ColumnSpec::new("free", ColumnType::F64),
            ColumnSpec::new("cash", ColumnType::F64),
            ColumnSpec::new("free_cash", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: vec![],
    }
}

/// What an order costs on a broker's market and what it may be (ADR 0105): `time`, `taker_fee`,
/// `maker_fee`, `slippage`, `min_size`, `min_value`, `size_step`, `price_step` and `exits`, keyed
/// by `time`.
///
/// A broker that knows these has an output for them with one row, which it replaces when something
/// changes. `time` is when it last learned them. A ticket shows the fee and the cost from it before
/// the order goes. It decides nothing: the broker, and for a live order the host, check each order
/// themselves.
///
/// `taker_fee` and `maker_fee` are shares of an order's value, so 0.0026 is 0.26 %. A `maker_fee`
/// below 0 is a rebate. `slippage` is the share of the price that the broker adds when it checks
/// whether the cash pays for a buy without a limit, at the market or with a stop, and missing or 0
/// if it adds none. So the most that such a buy can be is
/// `free_cash / (price * (1 + slippage) * (1 + taker_fee))`, rounded down to `size_step`. The
/// broker may round the price with its slippage up to the next `price_step`, and the fee up. So a
/// ticket rounds the same way and checks the cost again, or offers one `size_step` less.
///
/// `min_size` and `min_value` are the smallest order, in units and in the quote currency.
/// `size_step` and `price_step` are the steps of sizes and prices. `exits` is how many of a stop
/// and a target an order may carry: 0, 1 for either of them but not both, or 2. What the broker
/// doesn't know is missing.
#[must_use]
pub fn terms_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("taker_fee", ColumnType::F64),
            ColumnSpec::new("maker_fee", ColumnType::F64),
            ColumnSpec::new("slippage", ColumnType::F64),
            ColumnSpec::new("min_size", ColumnType::F64),
            ColumnSpec::new("min_value", ColumnType::F64),
            ColumnSpec::new("size_step", ColumnType::F64),
            ColumnSpec::new("price_step", ColumnType::F64),
            ColumnSpec::new("exits", ColumnType::I64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: vec![],
    }
}

/// What a source says of the market whose bars it has (ADR 0107): `time`, `market`, `base`,
/// `quote`, `size_step`, `price_step`, `min_size`, `min_value`, `exits` and `complete_to`, keyed by
/// `time`.
///
/// A source has this as its output `market`, beside its bars. It has one row, which the source
/// replaces when something changes. `time` is when the source last learned these values. An account
/// trades the market only once `market`, `base` and `quote` are there. Until then it can only be
/// charted.
///
/// `market` is the market's id at the source. Two sources can both call one `BTC/USD`, so a market is
/// named by its source and this id. `base` and `quote` are the codes of its two currencies: what is
/// traded, and what it is paid in. Nobody reads them out of a name such as `BTC/USD`, so say them
/// here. What an account holds is counted by them, so a source must not change them for a market.
///
/// Of the rest, these may be missing:
///
/// - `size_step`, `price_step`, `min_size` and `min_value` are as in [`terms_schema`]: the steps of
///   sizes and prices, and the smallest order, in units and in the quote currency. They are missing
///   until the source knows them. A broker repeats them in its terms.
/// - `exits` is how many of a stop and a target an order may carry, as there: 0, 1 for either of
///   them but not both, or 2. A missing one counts as 2.
///
/// `complete_to` tells of a gap in the bars, as after a lost connection: every bar up to this time
/// is there, and later ones may be missing. Set it as soon as there is a gap, and leave it missing
/// again once the gap is filled. Until then, no price after it fills an order. A missing one
/// promises that there is no gap, so a source that can't tell of its gaps must not have this
/// output.
#[must_use]
pub fn market_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("market", ColumnType::Str),
            ColumnSpec::new("base", ColumnType::Str),
            ColumnSpec::new("quote", ColumnType::Str),
            ColumnSpec::new("size_step", ColumnType::F64),
            ColumnSpec::new("price_step", ColumnType::F64),
            ColumnSpec::new("min_size", ColumnType::F64),
            ColumnSpec::new("min_value", ColumnType::F64),
            ColumnSpec::new("exits", ColumnType::I64),
            ColumnSpec::new("complete_to", ColumnType::Timestamp),
        ],
        key: Some(ColumnType::Timestamp),
        tags: vec![],
    }
}
