//! The bar that kernels over prices read.

/// A bar's prices and volume. A kernel's docs say which of them it reads.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bar {
    /// The first price.
    pub open: Option<f64>,
    /// The highest price.
    pub high: Option<f64>,
    /// The lowest price.
    pub low: Option<f64>,
    /// The last price.
    pub close: Option<f64>,
    /// The volume traded.
    pub volume: Option<f64>,
}
