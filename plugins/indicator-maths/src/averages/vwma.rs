//! The volume-weighted moving average.

use crate::number::finite;
use crate::window::Window;
use crate::{Indicator, LengthError, length};

/// Volume-weighted moving average: `sum(src * volume) / sum(volume)` over the last `length` bars
/// (BUILTINS.md §6).
///
/// A window kernel. It is missing while the window's volume is 0. It holds `2 * length` values and
/// reads each once.
#[derive(Clone, Debug)]
pub struct Vwma {
    /// Each bar's `src * volume`.
    weighted: Window,
    volumes: Window,
}

/// A bar's inputs to a [`Vwma`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VwmaInput {
    /// The value to average.
    pub src: Option<f64>,
    /// The bar's volume, which weights it.
    pub volume: Option<f64>,
}

impl VwmaInput {
    /// `src * volume`, or `None` if either is missing.
    fn weighted(self) -> Option<f64> {
        Some(self.src? * self.volume?)
    }
}

impl Vwma {
    /// The average over the last `length` bars.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            weighted: Window::new(length),
            volumes: Window::new(length),
        })
    }
}

impl Indicator for Vwma {
    type Input = VwmaInput;
    type Output = Option<f64>;

    fn peek(&self, input: VwmaInput) -> Option<f64> {
        let weighted = self.weighted.after_push(input.weighted())?.sum()?;
        let volume = self.volumes.after_push(input.volume)?.sum()?;
        finite(Some(weighted / volume))
    }

    fn push(&mut self, input: VwmaInput) -> Option<f64> {
        let average = self.peek(input);
        self.weighted.push(input.weighted());
        self.volumes.push(input.volume);
        average
    }
}
