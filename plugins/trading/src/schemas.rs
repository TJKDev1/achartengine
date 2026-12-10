//! The datasets that pass between strategies and brokers (ADR 0027).

use achart_core::{ColumnSpec, ColumnType, Schema, Timestamp};
use alloc::vec;

/// The tag of a port that carries orders (ADR 0031). A strategy's orders output has it, and a
/// broker's orders input needs it, so an output that only happens to have a `quantity` column
/// can't feed a broker. The host gives it to a plugin's output only with the `orders` grant.
///
/// It's `achart_abi::tags::ORDERS` again, since this crate depends only on `achart-core`, and
/// a test checks that the two agree.
pub const ORDERS_TAG: &str = "orders";

/// The `until` of an order that rests until it fills or is cancelled: the latest time a
/// timestamp can hold, in the year 2262, which no bar reaches (ADR 0049).
pub const UNTIL_CANCELLED: Timestamp = Timestamp(i64::MAX);

/// What a strategy writes and a broker reads: `time`, `id`, `quantity`, `limit`, `stop`,
/// `until` and `cancels`, keyed by `time`.
///
/// Each row either places an order or cancels one (ADR 0049). An order is named by its `time`
/// and its `id`, which tells apart the orders a strategy places at one time. `time` is the time
/// of the row the strategy decided on, such as the bar whose close crossed a line, so a broker
/// acts on the row after that bar, never during it. A row with no `id` is no order.
///
/// `quantity` is signed: above 0 buys, below 0 sells. A missing quantity, or one of 0, is no
/// order. `limit` is the worst price the order may fill at: the most a buy pays, the least a
/// sell takes. `stop` holds the order back until the price trades at it or beyond: up to it
/// for a buy, down to it for a sell. An order with neither is a market order, and one with both
/// is a stop-limit order, which becomes a limit order at its stop.
///
/// `until` is how long the order lives. A missing `until` makes an order for one bar, the first
/// after it that has the prices it needs, where it fills or closes unfilled. An order with an
/// `until` rests in every bar dated at or before it, and closes unfilled at the first bar dated
/// after it. [`UNTIL_CANCELLED`] makes an order that rests until it fills or is cancelled.
///
/// A row with a value in `cancels` places nothing: it cancels the order placed at that time
/// with the row's `id`, and its other columns are ignored. A strategy leaves its quantity
/// missing, so a broker that doesn't know cancels reads it as no order.
#[must_use]
pub fn orders_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("id", ColumnType::I64),
            ColumnSpec::new("quantity", ColumnType::F64),
            ColumnSpec::new("limit", ColumnType::F64),
            ColumnSpec::new("stop", ColumnType::F64),
            ColumnSpec::new("until", ColumnType::Timestamp),
            ColumnSpec::new("cancels", ColumnType::Timestamp),
        ],
        key: Some(ColumnType::Timestamp),
        tags: vec![ORDERS_TAG.into()],
    }
}

/// What a broker writes about the orders it took in: `time`, `order`, `id`, `quantity`,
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
