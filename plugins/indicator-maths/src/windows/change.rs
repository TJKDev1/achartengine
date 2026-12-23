//! The change over a number of bars.

use crate::number::finite;
use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// `src - src[length]`: how far the value moved over `length` bars (BUILTINS.md §9).
///
/// A window kernel. A missing value anywhere from `src[length]` to `src` gives `None`. It holds
/// `length + 1` values and reads the first and the last.
#[derive(Clone, Debug)]
pub struct Change {
    window: Window,
}

impl Change {
    /// The change over `length` bars.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let window = Window::new(length::check(length)? + 1);
        Ok(Self { window })
    }
}

impl Indicator for Change {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        let (oldest, newest) = self.window.after_push(input)?.oldest_and_newest();
        finite(Some(newest - oldest))
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let change = self.peek(input);
        self.window.push(input);
        change
    }
}
