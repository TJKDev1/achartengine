//! The standard deviation.

use crate::number::finite;
use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// Population standard deviation of the last `length` values, which divides by `length`
/// (BUILTINS.md §8).
///
/// A window kernel. It is 0 while every value in the window is equal. It holds `length` values and
/// reads each twice.
#[derive(Clone, Debug)]
pub struct Stdev {
    window: Window,
    length: f64,
}

impl Stdev {
    /// The deviation of the last `length` values.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            window: Window::new(length),
            length: f64::from(length),
        })
    }

    /// The mean of the window with `input` pushed, which is what an [`Sma`](crate::Sma) gives, and
    /// the deviation from it.
    pub(super) fn mean_and_deviation(&self, input: Option<f64>) -> Option<(f64, f64)> {
        let values = self.window.after_push(input)?;
        let (mean, centre) = values.mean_and_centre(self.length);
        let squares = values.sum_of(|value| {
            let distance = value - centre;
            distance * distance
        })?;
        let variance = squares / self.length;
        Some((mean, libm::sqrt(variance)))
    }
}

impl Indicator for Stdev {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        let (_, deviation) = self.mean_and_deviation(input)?;
        finite(Some(deviation))
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let deviation = self.peek(input);
        self.window.push(input);
        deviation
    }
}
