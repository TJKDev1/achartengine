//! The relative strength index.

use crate::number::{finite, max};
use crate::{Indicator, LengthError, Rma};

/// Relative strength index, from 0 to 100: Wilder's averages of the gains and the losses
/// against each other (BUILTINS.md §7).
///
/// A running kernel. It is 100 when the average loss is 0, even in a market that hasn't moved. The
/// first change is on the second value, so the first index is on value `length + 1`. After a gap,
/// the change is measured from the last value before it.
#[derive(Clone, Debug)]
pub struct Rsi {
    /// The last value that wasn't missing.
    previous: Option<f64>,
    gains: Rma,
    losses: Rma,
}

impl Rsi {
    /// The index over `length` changes.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        Ok(Self {
            previous: None,
            gains: Rma::new(length)?,
            losses: Rma::new(length)?,
        })
    }
}

impl Indicator for Rsi {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        // The kernel is a few numbers, so it is cheap to push into a copy.
        self.clone().push(input)
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let value = finite(input)?;
        let previous = self.previous.replace(value);
        let change = value - previous?;
        let gain = self.gains.push(Some(max(change, 0.0)));
        let loss = self.losses.push(Some(max(-change, 0.0)));
        let (gain, loss) = (gain?, loss?);
        if loss == 0.0 {
            return Some(100.0);
        }
        finite(Some(100.0 - 100.0 / (1.0 + gain / loss)))
    }
}
