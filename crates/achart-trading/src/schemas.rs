//! The datasets that pass between strategies and brokers (ADR 0027).

use achart_core::{ColumnSpec, ColumnType, Schema};
use alloc::vec;

/// What a strategy writes and a broker reads: `time` and `quantity`, keyed by `time`.
///
/// Each row is a market order. `quantity` is signed: above 0 buys, below 0 sells. `time` is the
/// time of the row the strategy decided on, such as the bar whose close crossed a line, so a
/// broker fills the order after that bar, never during it. A missing quantity is no order.
#[must_use]
pub fn orders_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("quantity", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
    }
}

/// What a broker writes for the orders it filled: `time`, `quantity`, `price` and `live`, keyed
/// by `time`.
///
/// `quantity` has the order's sign, and `price` is what each unit cost or brought in. `live` is
/// `true` only when the fill was a real trade, so a fill on paper or in a backtest can never be
/// taken for one (ADR 0020).
#[must_use]
pub fn fills_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("quantity", ColumnType::F64),
            ColumnSpec::new("price", ColumnType::F64),
            ColumnSpec::new("live", ColumnType::Bool),
        ],
        key: Some(ColumnType::Timestamp),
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
    }
}
