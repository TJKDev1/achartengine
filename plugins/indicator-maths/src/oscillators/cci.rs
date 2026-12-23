//! The commodity channel index.

use crate::number::finite;
use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// Commodity channel index: `(src - mean) / (0.015 * mean_distance)`, where `mean` is that of the
/// last `length` values and `mean_distance` their average distance from it (BUILTINS.md §7).
///
/// A window kernel. It is missing while every value in the window is equal. It holds `length`
/// values and reads each twice.
#[derive(Clone, Debug)]
pub struct Cci {
    window: Window,
    length: f64,
}

impl Cci {
    /// The index over the last `length` values.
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
}

impl Indicator for Cci {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        let values = self.window.after_push(input)?;
        let (mean, centre) = values.mean_and_centre(self.length);
        let mean_distance = values.sum_of(|value| (value - centre).abs())? / self.length;
        // `mean` rather than `centre`, because BUILTINS.md measures the value from its `sma`.
        finite(Some((input? - mean) / (0.015 * mean_distance)))
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let index = self.peek(input);
        self.window.push(input);
        index
    }
}
