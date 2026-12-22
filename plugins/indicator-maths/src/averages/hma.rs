//! The Hull moving average.

use crate::{Indicator, LengthError, Wma, length};

/// Hull moving average: `wma(2 * wma(src, length / 2) - wma(src, length), sqrt(length))`, each
/// length rounded down (BUILTINS.md §6).
///
/// A window kernel. It holds `length / 2 + length + sqrt(length)` values and reads each once.
#[derive(Clone, Debug)]
pub struct Hma {
    half: Wma,
    full: Wma,
    smoothing: Wma,
}

impl Hma {
    /// The Hull average over `length` values.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 2 to [`MAX_LENGTH`](crate::MAX_LENGTH). Half of 1 rounds down to 0,
    /// which no average takes.
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check_from(2, length)?;
        Ok(Self {
            half: Wma::new(length / 2)?,
            full: Wma::new(length)?,
            smoothing: Wma::new(length.isqrt())?,
        })
    }
}

impl Indicator for Hma {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        let difference = difference(self.half.peek(input), self.full.peek(input));
        self.smoothing.peek(difference)
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let difference = difference(self.half.push(input), self.full.push(input));
        self.smoothing.push(difference)
    }
}

/// `2 * half - full`, which the last average smooths.
fn difference(half: Option<f64>, full: Option<f64>) -> Option<f64> {
    Some(2.0 * half? - full?)
}
