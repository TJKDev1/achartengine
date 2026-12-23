//! Moving average convergence and divergence.

use crate::number::finite;
use crate::{Ema, Indicator, LengthError};

/// Moving average convergence and divergence (BUILTINS.md §7): `macd` is a fast EMA less a slow
/// one, `signal` is an EMA of `macd`, and `hist` is `macd - signal`.
///
/// A running kernel.
#[derive(Clone, Debug)]
pub struct Macd {
    fast: Ema,
    slow: Ema,
    signal: Ema,
}

/// What a [`Macd`] gives for a bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MacdOutput {
    /// The fast average less the slow one.
    pub macd: Option<f64>,
    /// The average of `macd`.
    pub signal: Option<f64>,
    /// `macd - signal`.
    pub hist: Option<f64>,
}

impl Macd {
    /// The difference of the averages over `fast` and `slow` values, with its average over
    /// `signal`.
    ///
    /// # Errors
    ///
    /// If a length isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(fast: u32, slow: u32, signal: u32) -> Result<Self, LengthError> {
        Ok(Self {
            fast: Ema::new(fast)?,
            slow: Ema::new(slow)?,
            signal: Ema::new(signal)?,
        })
    }
}

impl Indicator for Macd {
    type Input = Option<f64>;
    type Output = MacdOutput;

    fn peek(&self, input: Option<f64>) -> MacdOutput {
        // The kernel is a few numbers, so it is cheap to push into a copy.
        self.clone().push(input)
    }

    fn push(&mut self, input: Option<f64>) -> MacdOutput {
        let macd = difference(self.fast.push(input), self.slow.push(input));
        let signal = self.signal.push(macd);
        MacdOutput {
            macd,
            signal,
            hist: difference(macd, signal),
        }
    }
}

/// `a - b`, or `None` if either is missing.
fn difference(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    finite(Some(a? - b?))
}
