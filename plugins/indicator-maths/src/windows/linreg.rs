//! Linear regression.

use crate::number::finite;
use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// The least-squares line through the last `length` values, read `offset` bars back from the
/// newest (BUILTINS.md §9).
///
/// A window kernel. A single point has no slope, so a `length` of 1 always gives `None`. It holds
/// `length` values and reads each once.
#[derive(Clone, Debug)]
pub struct Linreg {
    window: Window,
    length: f64,
    /// How far the oldest bar is from the middle of the window, in bars.
    half_width: f64,
    /// The sum of every bar's squared distance from the middle.
    squared_distances: f64,
    /// Where the line is read, in bars after the middle.
    read_at: f64,
}

impl Linreg {
    /// The line through the last `length` values, read `offset` bars back.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH), or `offset` from 0 to it.
    pub fn new(length: u32, offset: u32) -> Result<Self, LengthError> {
        let window = Window::new(length::check(length)?);
        let offset = length::check_from(0, offset)?;
        let length = f64::from(length);
        let half_width = (length - 1.0) / 2.0;
        Ok(Self {
            window,
            length,
            half_width,
            // The closed form of that sum for evenly spaced bars.
            squared_distances: length * (length * length - 1.0) / 12.0,
            read_at: half_width - f64::from(offset),
        })
    }
}

impl Indicator for Linreg {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        // Measure each bar's distance from the middle of the window. The line's height there is the
        // mean of the values, so only the slope needs working out.
        let mut distance = -self.half_width;
        let mut sum = 0.0;
        let mut sum_by_distance = 0.0;
        self.window.after_push(input)?.for_each(|value| {
            sum += value;
            sum_by_distance += distance * value;
            distance += 1.0;
        });
        let slope = sum_by_distance / self.squared_distances;
        finite(Some(sum / self.length + slope * self.read_at))
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let height = self.peek(input);
        self.window.push(input);
        height
    }
}
