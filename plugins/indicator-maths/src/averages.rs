//! Averages (BUILTINS.md §6).

mod ema;
mod hma;
mod rma;
mod sma;
mod vwap;
mod vwma;
mod wma;

pub use ema::Ema;
pub use hma::Hma;
pub use rma::Rma;
pub use sma::Sma;
pub use vwap::{Vwap, VwapInput};
pub use vwma::{Vwma, VwmaInput};
pub use wma::Wma;

#[cfg(test)]
mod tests;
