//! Averages (BUILTINS.md §6).

mod ema;
mod sma;

pub use ema::Ema;
pub use sma::Sma;

#[cfg(test)]
mod tests;
