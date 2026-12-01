//! First-party indicators of AChartEngine (DESIGN §10, T3).
//!
//! The two indicators are written in the two styles a plugin can use. [`Sma`] works out every
//! average from scratch on each update and leaves the update protocol to
//! [`Recomputed`](achart_core::Recomputed). [`Ema`] is a [`Node`](achart_core::Node) that reads the
//! changes on its input and recomputes only the rows they touch. Either can feed the other, so
//! an EMA of an SMA is two nodes in a row.
//!
//! They are native nodes. The crates under `plugins/` build each one as a plugin with `achart-sdk`.
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod ema;
mod line;
mod sma;

pub use ema::Ema;
pub use sma::Sma;

#[cfg(test)]
mod chain_tests;
#[cfg(test)]
mod test_support;
