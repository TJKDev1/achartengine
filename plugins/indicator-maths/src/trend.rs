//! Trend indicators, and Heikin Ashi candles (BUILTINS.md §4 and §8).

mod adx;
mod heikin_ashi;
mod ichimoku;
mod supertrend;

pub use adx::{Adx, AdxOutput};
pub use heikin_ashi::{HeikinAshi, HeikinAshiOutput};
pub use ichimoku::{Ichimoku, IchimokuOutput};
pub use supertrend::{Side, Supertrend, SupertrendOutput};

#[cfg(test)]
mod tests;
