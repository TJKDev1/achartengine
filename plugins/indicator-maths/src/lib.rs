//! The maths of AChartEngine's indicators, one bar at a time (ADR 0094).
//!
//! Each indicator is a **kernel**: a value that takes a bar's inputs and gives that bar's output.
//! A node runs kernels over a dataset, and ChartScript's VM runs the same ones over the values a
//! script computes, so `sma` in a script and the SMA plugin agree to the bit when
//! they are built against the same version of this crate.
//!
//! ```
//! use achart_indicator_maths::{Indicator, Sma};
//!
//! let mut sma = Sma::new(3)?;
//! sma.push(Some(1.0));
//! sma.push(Some(2.0));
//! // The third bar is still open: `peek` gives its average on each tick and keeps nothing.
//! assert_eq!(sma.peek(Some(9.0)), Some(4.0));
//! assert_eq!(sma.push(Some(3.0)), Some(2.0));
//! # Ok::<(), achart_indicator_maths::LengthError>(())
//! ```
//!
//! ChartScript's [BUILTINS.md] specifies the values, and each kernel names its section there.
//!
//! # Missing values
//!
//! A number is an `Option<f64>`, and `None` is a missing value. A NaN or infinite input counts as
//! missing, and a result that isn't finite is `None`, so no kernel returns NaN or infinity. A
//! **window** kernel gives `None` until its window is full and while the window holds a missing
//! value. A **running** kernel gives `None` on a bar with a missing input and keeps its state, so
//! the next bar carries on from the last one that had a value.
//!
//! # Memory and work
//!
//! A kernel reserves its memory in `new`. Its docs say how many values its windows hold, at 8
//! bytes each, and how many of them one `peek` or `push` reads. If they say neither, the kernel
//! holds a few numbers and does a few operations, whatever its lengths.
//!
//! [BUILTINS.md]: https://github.com/TJKDev1/chartscript/blob/main/docs/BUILTINS.md

#![no_std]

extern crate alloc;

use core::fmt;

mod averages;
mod bar;
mod events;
mod length;
mod number;
mod oscillators;
mod trend;
mod volatility;
mod window;
mod windows;

pub use averages::{Ema, Hma, Rma, Sma, Vwap, VwapInput, Vwma, VwmaInput, Wma};
pub use bar::Bar;
pub use events::{Cross, CrossInput, Crossover, Crossunder, Falling, PivotHigh, PivotLow, Rising};
pub use length::{LengthError, MAX_LENGTH};
pub use oscillators::{Cci, Macd, MacdOutput, Mfi, Roc, Rsi, Stoch, StochOutput};
pub use trend::{
    Adx, AdxOutput, HeikinAshi, HeikinAshiOutput, Ichimoku, IchimokuOutput, Side, Supertrend,
    SupertrendOutput,
};
pub use volatility::{
    Atr, BandsOutput, Bbands, Donchian, Keltner, KeltnerInput, Stdev, true_range,
};
pub use windows::{BarsSince, Change, Highest, Linreg, Lowest, Sum};

#[cfg(test)]
mod test_support;

/// One indicator, fed one bar at a time.
///
/// `Clone` lets a caller keep a kernel as it was at an earlier bar and carry on from there after
/// a revise.
pub trait Indicator: Clone + fmt::Debug {
    /// A bar's inputs: `Option<f64>` for one series, or a struct for several.
    type Input;
    /// A bar's output: `Option<f64>`, `bool`, or a struct of them.
    type Output;

    /// The output for the next bar if it had these inputs, without changing the kernel.
    fn peek(&self, input: Self::Input) -> Self::Output;

    /// Takes a closed bar's inputs and returns its output, the one [`peek`](Self::peek) gives.
    fn push(&mut self, input: Self::Input) -> Self::Output;
}
