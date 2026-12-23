//! Volatility, and the bands drawn from it (BUILTINS.md §8).

mod atr;
mod bands;
mod stdev;

pub use atr::{Atr, true_range};
pub use bands::{BandsOutput, Bbands, Donchian, Keltner, KeltnerInput};
pub use stdev::Stdev;

#[cfg(test)]
mod tests;
