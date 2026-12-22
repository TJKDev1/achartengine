//! First-party indicators of AChartEngine (DESIGN §10, T3).
//!
//! Both indicators are [`Node`](achart_core::Node)s that read the changes on their input and
//! recompute only the rows they touch, so a new bar costs one value however long the series.
//! [`Sma`] sums the `period` rows of each window it recomputes, and [`Ema`] carries on from its
//! last value. Either can feed the other, so an EMA of an SMA is two nodes in a row.
//!
//! They are native nodes. `plugins/sma` and `plugins/ema` build them as plugins with `achart-sdk`.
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
mod pinned_bits_tests;
#[cfg(test)]
mod test_support;
