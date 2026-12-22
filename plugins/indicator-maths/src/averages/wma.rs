//! The weighted moving average.

use crate::number::finite;
use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// Weighted moving average: the newest of the last `length` values has weight `length`, and the
/// oldest weight 1 (BUILTINS.md §6).
///
/// A window kernel. It holds `length` values and reads each once.
#[derive(Clone, Debug)]
pub struct Wma {
    window: Window,
    /// The sum of the weights.
    divisor: f64,
}

impl Wma {
    /// The weighted average of the last `length` values.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            window: Window::new(length),
            divisor: f64::from(length) * (f64::from(length) + 1.0) / 2.0,
        })
    }
}

impl Indicator for Wma {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        let mut weight = 0.0;
        let mut weighted = 0.0;
        self.window.after_push(input)?.for_each(|value| {
            weight += 1.0;
            weighted += weight * value;
        });
        finite(Some(weighted / self.divisor))
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let average = self.peek(input);
        self.window.push(input);
        average
    }
}
