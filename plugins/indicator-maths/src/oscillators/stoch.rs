//! The stochastic oscillator.

use crate::number::finite;
use crate::window::Window;
use crate::{Bar, Indicator, LengthError, Sma, length};

/// Stochastic oscillator: where the close is in the range of the last `length` bars, from 0 to
/// 100, averaged over `k` bars and again over `d` (BUILTINS.md §7).
///
/// A window kernel over a bar's `high`, `low` and `close`. A bar whose range is 0 counts as
/// missing. It holds `2 * length + k + d` values and reads each once.
#[derive(Clone, Debug)]
pub struct Stoch {
    highs: Window,
    lows: Window,
    k: Sma,
    d: Sma,
}

/// What a [`Stoch`] gives for a bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StochOutput {
    /// The average over `k` bars of where the close is in the range.
    pub k: Option<f64>,
    /// The average of `k` over `d` bars.
    pub d: Option<f64>,
}

impl Stoch {
    /// The oscillator over a range of `length` bars, smoothed over `k` bars and then `d`.
    ///
    /// # Errors
    ///
    /// If `length`, `k` or `d` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32, k: u32, d: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            highs: Window::new(length),
            lows: Window::new(length),
            k: Sma::new(k)?,
            d: Sma::new(d)?,
        })
    }

    /// Where `bar`'s close is in the range, from 0 at the bottom to 100 at the top.
    fn place_in_range(&self, bar: Bar) -> Option<f64> {
        let highest = self.highs.after_push(bar.high)?.largest();
        let lowest = self.lows.after_push(bar.low)?.smallest();
        let range = finite(Some(highest - lowest))?;
        // Divide first, so a close at the high gives exactly 100.
        finite(Some(100.0 * ((bar.close? - lowest) / range)))
    }
}

impl Indicator for Stoch {
    type Input = Bar;
    type Output = StochOutput;

    fn peek(&self, input: Bar) -> StochOutput {
        let k = self.k.peek(self.place_in_range(input));
        let d = self.d.peek(k);
        StochOutput { k, d }
    }

    fn push(&mut self, input: Bar) -> StochOutput {
        let k = self.k.push(self.place_in_range(input));
        let d = self.d.push(k);
        self.highs.push(input.high);
        self.lows.push(input.low);
        StochOutput { k, d }
    }
}
