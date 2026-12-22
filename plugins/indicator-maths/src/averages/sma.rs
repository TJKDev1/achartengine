//! The simple moving average.

use crate::window::{Window, sum};
use crate::{Indicator, LengthError, length};

/// Simple moving average: the mean of the last `length` values (BUILTINS.md §6).
///
/// A window kernel. It holds `length` values and reads each once. A sum too large for an `f64`
/// gives `None`.
#[derive(Clone, Debug)]
pub struct Sma {
    window: Window,
    /// The length, to divide each window's sum by.
    divisor: f64,
}

impl Sma {
    /// The average of the last `length` values.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            window: Window::new(length),
            divisor: f64::from(length),
        })
    }
}

impl Indicator for Sma {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        Some(sum(self.window.after_push(input))? / self.divisor)
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let average = self.peek(input);
        self.window.push(input);
        average
    }
}
