//! Pivots: turning points, confirmed a few bars later.

use crate::window::{Values, Window};
use crate::{Indicator, LengthError, length};

/// Whether the value `right` bars back is higher than each of the `left` values before it and the
/// `right` after it (BUILTINS.md §10). So a pivot is reported `right` bars late. An equal value on
/// either side means no pivot.
///
/// It holds `left + right + 1` values and reads each at most twice.
#[derive(Clone, Debug)]
pub struct PivotHigh {
    window: Window,
    /// How many values are before the one that may be a pivot.
    left: usize,
}

/// Whether the value `right` bars back is lower than each of the `left` values before it and the
/// `right` after it (BUILTINS.md §10). So a pivot is reported `right` bars late. An equal value on
/// either side means no pivot.
///
/// It holds `left + right + 1` values and reads each at most twice.
#[derive(Clone, Debug)]
pub struct PivotLow {
    window: Window,
    /// How many values are before the one that may be a pivot.
    left: usize,
}

impl PivotHigh {
    /// A pivot with `left` lower values before it and `right` after it.
    ///
    /// # Errors
    ///
    /// If `left` or `right` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(left: u32, right: u32) -> Result<Self, LengthError> {
        let (left, right) = (length::check(left)?, length::check(right)?);
        Ok(Self {
            window: Window::new(left + right + 1),
            left: left as usize,
        })
    }
}

impl PivotLow {
    /// A pivot with `left` higher values before it and `right` after it.
    ///
    /// # Errors
    ///
    /// If `left` or `right` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(left: u32, right: u32) -> Result<Self, LengthError> {
        let (left, right) = (length::check(left)?, length::check(right)?);
        Ok(Self {
            window: Window::new(left + right + 1),
            left: left as usize,
        })
    }
}

impl Indicator for PivotHigh {
    type Input = Option<f64>;
    type Output = bool;

    fn peek(&self, input: Option<f64>) -> bool {
        is_pivot(self.window.after_push(input), self.left, f64::gt)
    }

    fn push(&mut self, input: Option<f64>) -> bool {
        let pivot = self.peek(input);
        self.window.push(input);
        pivot
    }
}

impl Indicator for PivotLow {
    type Input = Option<f64>;
    type Output = bool;

    fn peek(&self, input: Option<f64>) -> bool {
        is_pivot(self.window.after_push(input), self.left, f64::lt)
    }

    fn push(&mut self, input: Option<f64>) -> bool {
        let pivot = self.peek(input);
        self.window.push(input);
        pivot
    }
}

/// Whether the value after the first `left` of `values` is `past` each of the others.
fn is_pivot(values: Option<Values<'_>>, left: usize, past: fn(&f64, &f64) -> bool) -> bool {
    let Some(values) = values else {
        return false;
    };
    let Some(pivot) = values.get(left) else {
        return false;
    };
    let mut index = 0;
    values.all(|value| {
        let is_the_pivot = index == left;
        index += 1;
        is_the_pivot || past(&pivot, &value)
    })
}
