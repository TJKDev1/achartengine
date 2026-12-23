//! The largest and the smallest value of a window.

use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// The largest of the last `length` values (BUILTINS.md §9).
///
/// A window kernel. It holds `length` values and reads each once.
#[derive(Clone, Debug)]
pub struct Highest {
    window: Window,
}

/// The smallest of the last `length` values (BUILTINS.md §9).
///
/// A window kernel. It holds `length` values and reads each once.
#[derive(Clone, Debug)]
pub struct Lowest {
    window: Window,
}

impl Highest {
    /// The largest of the last `length` values.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let window = Window::new(length::check(length)?);
        Ok(Self { window })
    }
}

impl Lowest {
    /// The smallest of the last `length` values.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let window = Window::new(length::check(length)?);
        Ok(Self { window })
    }
}

impl Indicator for Highest {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        Some(self.window.after_push(input)?.largest())
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let highest = self.peek(input);
        self.window.push(input);
        highest
    }
}

impl Indicator for Lowest {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        Some(self.window.after_push(input)?.smallest())
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let lowest = self.peek(input);
        self.window.push(input);
        lowest
    }
}
