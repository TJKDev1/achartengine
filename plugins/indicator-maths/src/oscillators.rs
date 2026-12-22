//! Oscillators (BUILTINS.md §7).

mod cci;
mod macd;
mod mfi;
mod roc;
mod rsi;
mod stoch;

pub use cci::Cci;
pub use macd::{Macd, MacdOutput};
pub use mfi::Mfi;
pub use roc::Roc;
pub use rsi::Rsi;
pub use stoch::{Stoch, StochOutput};

#[cfg(test)]
mod tests;
