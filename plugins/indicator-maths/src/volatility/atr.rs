//! True range and its average.

use crate::number::{finite, max};
use crate::{Bar, Indicator, LengthError, Rma};

/// The true range of a bar: the largest of `high - low` and the distances from the previous bar's
/// close to `high` and to `low` (BUILTINS.md §8).
///
/// Without a `previous_close`, as on the first bar, it is `high - low`.
#[must_use]
pub fn true_range(high: Option<f64>, low: Option<f64>, previous_close: Option<f64>) -> Option<f64> {
    let (high, low) = (finite(high)?, finite(low)?);
    let range = high - low;
    let range = match finite(previous_close) {
        Some(close) => max(max(range, (high - close).abs()), (low - close).abs()),
        None => range,
    };
    finite(Some(range))
}

/// Average true range: Wilder's average of [`true_range`] (BUILTINS.md §8).
///
/// A running kernel over a bar's `high`, `low` and `close`. A bar after one whose close is missing
/// has the range `high - low`.
#[derive(Clone, Debug)]
pub struct Atr {
    /// The close of the bar just before.
    previous_close: Option<f64>,
    average: Rma,
}

impl Atr {
    /// The average over `length` bars.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        Ok(Self {
            previous_close: None,
            average: Rma::new(length)?,
        })
    }
}

impl Indicator for Atr {
    type Input = Bar;
    type Output = Option<f64>;

    fn peek(&self, input: Bar) -> Option<f64> {
        self.average
            .peek(true_range(input.high, input.low, self.previous_close))
    }

    fn push(&mut self, input: Bar) -> Option<f64> {
        let range = true_range(input.high, input.low, self.previous_close);
        self.previous_close = input.close;
        self.average.push(range)
    }
}
