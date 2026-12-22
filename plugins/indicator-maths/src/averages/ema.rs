//! The exponential moving average.

use crate::number::finite;
use crate::{Indicator, LengthError, length};

/// Exponential moving average (BUILTINS.md §6).
///
/// A running kernel. It starts at the first value, and each one after gives
/// `alpha * value + (1 - alpha) * previous`, with `alpha = 2 / (length + 1)`.
///
/// To resume from an earlier bar, push that bar's average into a new kernel of the same length. It
/// becomes the new kernel's first value, so later outputs match the original's.
#[derive(Clone, Debug)]
pub struct Ema {
    alpha: f64,
    /// The average at the last bar that had one.
    average: Option<f64>,
}

impl Ema {
    /// The average with `alpha = 2 / (length + 1)`.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            alpha: 2.0 / (f64::from(length) + 1.0),
            average: None,
        })
    }
}

impl Indicator for Ema {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        let value = finite(input)?;
        let average = match self.average {
            Some(previous) => self.alpha * value + (1.0 - self.alpha) * previous,
            None => value,
        };
        finite(Some(average))
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let average = self.peek(input);
        self.average = average.or(self.average);
        average
    }
}
