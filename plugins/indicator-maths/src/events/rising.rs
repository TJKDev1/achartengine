//! A value above or below all of the last few.

use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// Whether the value is higher than each of the `length` before it (BUILTINS.md §10).
///
/// It holds `length + 1` values and reads each once.
#[derive(Clone, Debug)]
pub struct Rising {
    window: Window,
}

/// Whether the value is lower than each of the `length` before it (BUILTINS.md §10).
///
/// It holds `length + 1` values and reads each once.
#[derive(Clone, Debug)]
pub struct Falling {
    window: Window,
}

impl Rising {
    /// A comparison with the `length` values before.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let window = Window::new(length::check(length)? + 1);
        Ok(Self { window })
    }
}

impl Falling {
    /// A comparison with the `length` values before.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let window = Window::new(length::check(length)? + 1);
        Ok(Self { window })
    }
}

impl Indicator for Rising {
    type Input = Option<f64>;
    type Output = bool;

    fn peek(&self, input: Option<f64>) -> bool {
        let values = self.window.after_push(input);
        input
            .zip(values)
            .is_some_and(|(newest, values)| values.all_before_newest(|value| newest > value))
    }

    fn push(&mut self, input: Option<f64>) -> bool {
        let rising = self.peek(input);
        self.window.push(input);
        rising
    }
}

impl Indicator for Falling {
    type Input = Option<f64>;
    type Output = bool;

    fn peek(&self, input: Option<f64>) -> bool {
        let values = self.window.after_push(input);
        input
            .zip(values)
            .is_some_and(|(newest, values)| values.all_before_newest(|value| newest < value))
    }

    fn push(&mut self, input: Option<f64>) -> bool {
        let falling = self.peek(input);
        self.window.push(input);
        falling
    }
}
