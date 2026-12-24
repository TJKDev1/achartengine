//! Orders, fills and positions for AChartEngine (ADR 0027).
//!
//! DESIGN §10 lists the smallest test of each extension point. T8, the strategy and broker
//! test, runs a strategy that places orders through a broker, and checks that two runs agree.
//!
//! A strategy is a node that writes an orders dataset of [`orders_schema`], and a broker is a
//! node that reads bars and orders and writes fills and positions. [`MaCross`] trades the
//! crossings of two moving averages with market orders, and [`BacktestBroker`] answers orders
//! at the next bar. [`LimitDip`] trades with limit orders and reads its fills, which reach it
//! over a feedback edge one step after the broker made them (ADR 0042). All three are
//! deterministic, so a backtest is an ordinary graph run: running it twice gives the
//! same [`outputs_hash`](achart_core::Graph::outputs_hash), and so does a replay of its journal.
//!
//! With the feature `testing`, `exit_cases` is a table of what must come of stops and targets,
//! which another broker's tests can run.
//!
//! Markets stay out of the core (DESIGN §1, principle 3), so these schemas live here.
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod backtest;
mod datasets;
#[cfg(any(test, feature = "testing"))]
pub mod exit_cases;
mod limit_dip;
mod ma_cross;
mod order_rows;
pub mod reason;
mod schemas;

pub use backtest::BacktestBroker;
pub use limit_dip::LimitDip;
pub use limit_dip::LimitDipSettings;
pub use ma_cross::MaCross;
pub use schemas::{
    HAND_ORDERS_TAG, ORDERS_TAG, UNTIL_CANCELLED, fills_schema, hand_orders_schema, market_schema,
    open_orders_schema, orders_schema, positions_schema, terms_schema,
};

#[cfg(test)]
mod backtest_graph_tests;
#[cfg(test)]
mod bar_replay_graph_tests;
#[cfg(test)]
mod forming_bar_graph_tests;
#[cfg(test)]
mod limit_dip_graph_tests;
#[cfg(test)]
mod test_support;
