//! The sum of a window.

use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// The sum of the last `length` values (BUILTINS.md §9).
///
/// A window kernel. It holds `length` values and reads each once.
#[derive(Clone, Debug)]
pub struct Sum {
    window: Window,
}

impl Sum {
    /// The sum of the last `length` values.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let window = Window::new(length::check(length)?);
        Ok(Self { window })
    }
}

impl Indicator for Sum {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        self.window.after_push(input)?.sum()
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let total = self.peek(input);
        self.window.push(input);
        total
    }
}
