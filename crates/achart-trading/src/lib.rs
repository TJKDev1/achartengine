//! Orders, fills and positions for AChartEngine (DESIGN §10, T8, ADR 0027).
//!
//! A strategy is a node that writes an orders dataset of [`orders_schema`], and a broker is a
//! node that reads bars and orders and writes fills and positions. [`MaCross`] trades the
//! crossings of two moving averages, and [`BacktestBroker`] fills orders at the next bar's open.
//! Both are deterministic, so a backtest is an ordinary graph run: running it twice gives the
//! same [`outputs_hash`](achart_core::Graph::outputs_hash), and a replay of its journal does
//! too.
//!
//! Orders flow one way, so a strategy doesn't see its fills: the graph has no cycles. The crate
//! is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002). Markets stay out of
//! the core (DESIGN §1, principle 3), so these schemas live here.

#![no_std]

extern crate alloc;

mod backtest;
mod columns;
mod ma_cross;
mod schemas;

pub use backtest::BacktestBroker;
pub use ma_cross::MaCross;
pub use schemas::{fills_schema, orders_schema, positions_schema};

#[cfg(test)]
mod t8_tests;
#[cfg(test)]
mod test_support;
