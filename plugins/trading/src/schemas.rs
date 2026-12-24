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
/// The host doesn't know the tag before #1018, which adds it to `achart_abi::tags` together with
/// the rule that drops it from any plugin's output. Until then no output has it, and the host fails
/// a broker plugin that declares it.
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
/// `price`, `remaining` and `live`, keyed by `time`.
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
/// is still open, with the order's sign. `limit`, `stop`, `until`, `closes`, `stop_loss` and
/// `take_profit` are the order's own.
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

/// What a broker writes for each bar: `time`, `position` and `pnl`, keyed by `time`.
///
/// `position` is the quantity held after the bar's fills. `pnl` is the profit or loss so far at
/// the bar's close, counting what is held at that close.
#[must_use]
pub fn positions_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("position", ColumnType::F64),
            ColumnSpec::new("pnl", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: vec![],
    }
}
