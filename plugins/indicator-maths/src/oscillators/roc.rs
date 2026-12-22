//! The rate of change.

use crate::number::finite;
use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// Rate of change: how far the value moved over `length` bars, in percent of where it was
/// (BUILTINS.md §7).
///
/// A window kernel. A missing value anywhere from `src[length]` to `src` gives `None`. It holds
/// `length + 1` values and reads the first and the last.
#[derive(Clone, Debug)]
pub struct Roc {
    window: Window,
}

impl Roc {
    /// The change over `length` bars, in percent.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let window = Window::new(length::check(length)? + 1);
        Ok(Self { window })
    }
}

impl Indicator for Roc {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        let (oldest, newest) = self.window.after_push(input)?.oldest_and_newest();
        finite(Some(100.0 * (newest - oldest) / oldest))
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        let rate = self.peek(input);
        self.window.push(input);
        rate
    }
}
