//! The datasets that pass between strategies and brokers (ADR 0027).

use achart_core::{ColumnSpec, ColumnType, Schema};
use alloc::vec;

/// The tag of a port that carries orders (ADR 0031). A strategy's orders output has it, and a
/// broker's orders input needs it, so an output that only happens to have a `quantity` column
/// can't feed a broker. The host gives it to a plugin's output only with the `orders` grant.
///
/// It's `achart_abi::tags::ORDERS` again, since this crate depends only on `achart-core`, and
/// a test checks that the two agree.
pub const ORDERS_TAG: &str = "orders";

/// What a strategy writes and a broker reads: `time`, `quantity` and `limit`, keyed by `time`.
///
/// `quantity` is signed: above 0 buys, below 0 sells. `time` is the time of the row the
/// strategy decided on, such as the bar whose close crossed a line, so a broker fills the order
/// after that bar, never during it. A missing quantity, or one of 0, is no order.
///
/// `limit` is the worst price the order may fill at: the most a buy pays, the least a sell
/// takes. A missing limit makes a market order (ADR 0042).
#[must_use]
pub fn orders_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("quantity", ColumnType::F64),
            ColumnSpec::new("limit", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: vec![ORDERS_TAG.into()],
    }
}

/// What a broker writes for the orders it answered: `time`, `order`, `quantity`, `price` and
/// `live`, keyed by `time`.
///
/// `time` is when the broker answered, and `order` the time of the order it answers, so a
/// strategy that reads its fills over a feedback edge can tell which order each row is about
/// (ADR 0042). `quantity` is what filled, with the order's sign, and `price` is what each unit
/// cost or brought in. An order the broker refused, such as a limit order the price never
/// reached, has a row with a quantity of 0 and no price. `live` is `true` only when the fill
/// was a real trade, so a fill on paper or in a backtest can never be taken for one
/// (ADR 0020).
#[must_use]
pub fn fills_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("order", ColumnType::Timestamp),
            ColumnSpec::new("quantity", ColumnType::F64),
            ColumnSpec::new("price", ColumnType::F64),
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
