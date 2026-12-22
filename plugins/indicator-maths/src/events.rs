//! Events: conditions that are true on the bar where something happens (BUILTINS.md §10).
//!
//! Each gives `false` where a value it compares is missing.

mod cross;
mod pivot;
mod rising;

pub use cross::{Cross, CrossInput, Crossover, Crossunder};
pub use pivot::{PivotHigh, PivotLow};
pub use rising::{Falling, Rising};

#[cfg(test)]
mod tests;
