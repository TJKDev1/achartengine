//! Bands around a price.

use super::{Atr, Stdev};
use crate::number::finite;
use crate::window::{Values, Window};
use crate::{Bar, Ema, Indicator, LengthError, length};

/// An upper and a lower band, and the line between them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BandsOutput {
    /// The upper band.
    pub upper: Option<f64>,
    /// The line between the bands.
    pub mid: Option<f64>,
    /// The lower band.
    pub lower: Option<f64>,
}

impl BandsOutput {
    /// Bands `distance` above and below `mid`.
    fn around(mid: f64, distance: Option<f64>) -> Self {
        Self {
            upper: finite(distance.map(|distance| mid + distance)),
            mid: finite(Some(mid)),
            lower: finite(distance.map(|distance| mid - distance)),
        }
    }
}

/// Bollinger bands: the mean of the last `length` values, and bands `mult` standard deviations
/// away (BUILTINS.md §8).
///
/// A window kernel. Its `mid` has the bits an [`Sma`](crate::Sma) gives. It holds `length` values
/// and reads each twice.
#[derive(Clone, Debug)]
pub struct Bbands {
    deviation: Stdev,
    mult: f64,
}

impl Bbands {
    /// Bands `mult` deviations from the mean of the last `length` values.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32, mult: f64) -> Result<Self, LengthError> {
        let deviation = Stdev::new(length)?;
        Ok(Self { deviation, mult })
    }
}

impl Indicator for Bbands {
    type Input = Option<f64>;
    type Output = BandsOutput;

    fn peek(&self, input: Option<f64>) -> BandsOutput {
        match self.deviation.mean_and_deviation(input) {
            Some((mean, deviation)) => BandsOutput::around(mean, Some(self.mult * deviation)),
            None => BandsOutput::default(),
        }
    }

    fn push(&mut self, input: Option<f64>) -> BandsOutput {
        let bands = self.peek(input);
        self.deviation.push(input);
        bands
    }
}

/// Keltner channels: an EMA of `src`, and bands `mult` average true ranges away (BUILTINS.md §8).
///
/// A running kernel. `mid` starts at the first value. `upper` and `lower` are missing until the
/// average true range has its first value.
#[derive(Clone, Debug)]
pub struct Keltner {
    average: Ema,
    range: Atr,
    mult: f64,
}

/// A bar's inputs to a [`Keltner`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KeltnerInput {
    /// The value to average.
    pub src: Option<f64>,
    /// The bar whose `high`, `low` and `close` give the true range.
    pub bar: Bar,
}

impl Keltner {
    /// An EMA over `length` values, with bands `mult` times the `atr_length`-bar average true range
    /// above and below it.
    ///
    /// # Errors
    ///
    /// If `length` or `atr_length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32, mult: f64, atr_length: u32) -> Result<Self, LengthError> {
        Ok(Self {
            average: Ema::new(length)?,
            range: Atr::new(atr_length)?,
            mult,
        })
    }
}

impl Indicator for Keltner {
    type Input = KeltnerInput;
    type Output = BandsOutput;

    fn peek(&self, input: KeltnerInput) -> BandsOutput {
        // The kernel is a few numbers, so it is cheap to push into a copy.
        self.clone().push(input)
    }

    fn push(&mut self, input: KeltnerInput) -> BandsOutput {
        let range = self.range.push(input.bar);
        match self.average.push(input.src) {
            Some(mid) => BandsOutput::around(mid, range.map(|range| self.mult * range)),
            None => BandsOutput::default(),
        }
    }
}

/// Donchian channels: the highest high and the lowest low of the last `length` bars, and the
/// middle of the two (BUILTINS.md §8).
///
/// A window kernel over a bar's `high` and `low`. It holds `2 * length` values and reads each once.
#[derive(Clone, Debug)]
pub struct Donchian {
    highs: Window,
    lows: Window,
}

impl Donchian {
    /// The channel of the last `length` bars.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            highs: Window::new(length),
            lows: Window::new(length),
        })
    }
}

impl Indicator for Donchian {
    type Input = Bar;
    type Output = BandsOutput;

    fn peek(&self, input: Bar) -> BandsOutput {
        let upper = self.highs.after_push(input.high).map(Values::largest);
        let lower = self.lows.after_push(input.low).map(Values::smallest);
        BandsOutput {
            upper,
            mid: middle(upper, lower),
            lower,
        }
    }

    fn push(&mut self, input: Bar) -> BandsOutput {
        let channel = self.peek(input);
        self.highs.push(input.high);
        self.lows.push(input.low);
        channel
    }
}

/// The middle of `upper` and `lower`, or `None` if either is missing.
fn middle(upper: Option<f64>, lower: Option<f64>) -> Option<f64> {
    Some(f64::midpoint(upper?, lower?))
}
