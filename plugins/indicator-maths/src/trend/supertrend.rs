//! Supertrend.

use crate::number::finite;
use crate::{Atr, Bar, Indicator, LengthError};

/// Supertrend: a line that trails the price by a multiple of the average true range, and changes
/// side when the close crosses it (BUILTINS.md §8).
///
/// A running kernel over a bar's `high`, `low` and `close`. It starts short, on the first bar whose
/// average true range has a value. The average is what an [`Atr`] gives, so it also takes the range
/// of a bar that has a high and a low but no close. The line and the side stay as they were then.
#[derive(Clone, Debug)]
pub struct Supertrend {
    factor: f64,
    range: Atr,
    /// The trend at the last bar that had one.
    trend: Option<Trend>,
}

/// Which way a trend goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    /// No trend yet, or a bar with missing prices.
    #[default]
    Flat,
    /// Up.
    Long,
    /// Down.
    Short,
}

/// What a [`Supertrend`] gives for a bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SupertrendOutput {
    /// The lower band while long and the upper band while short.
    pub line: Option<f64>,
    /// Which way the trend goes.
    pub side: Side,
}

#[derive(Clone, Copy, Debug)]
struct Trend {
    upper: f64,
    lower: f64,
    close: f64,
    is_long: bool,
}

impl Supertrend {
    /// A line that starts `factor` times the `atr_length`-bar average true range away from the
    /// middle of the bar.
    ///
    /// # Errors
    ///
    /// If `atr_length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(factor: f64, atr_length: u32) -> Result<Self, LengthError> {
        Ok(Self {
            factor,
            range: Atr::new(atr_length)?,
            trend: None,
        })
    }

    /// The trend at `bar`, whose average true range is `range`, or `None` if either has a missing
    /// number.
    fn trend_at(&self, bar: Bar, range: Option<f64>) -> Option<Trend> {
        let middle = f64::midpoint(finite(bar.high)?, finite(bar.low)?);
        let distance = self.factor * range?;
        let unadjusted = Trend {
            upper: finite(Some(middle + distance))?,
            lower: finite(Some(middle - distance))?,
            close: finite(bar.close)?,
            // A first trend starts short. `following` replaces this for the others.
            is_long: false,
        };
        Some(match self.trend {
            Some(previous) => unadjusted.following(previous),
            None => unadjusted,
        })
    }
}

impl Trend {
    /// This bar's trend, given the one before. A band only moves towards the price, unless the
    /// close before was already past it.
    fn following(self, previous: Self) -> Self {
        let upper = if self.upper < previous.upper || previous.close > previous.upper {
            self.upper
        } else {
            previous.upper
        };
        let lower = if self.lower > previous.lower || previous.close < previous.lower {
            self.lower
        } else {
            previous.lower
        };
        // A close on the line stays on its side.
        let is_long = if previous.is_long {
            self.close >= lower
        } else {
            self.close > upper
        };
        Self {
            upper,
            lower,
            close: self.close,
            is_long,
        }
    }

    fn output(self) -> SupertrendOutput {
        let (line, side) = if self.is_long {
            (self.lower, Side::Long)
        } else {
            (self.upper, Side::Short)
        };
        SupertrendOutput {
            line: Some(line),
            side,
        }
    }
}

impl Indicator for Supertrend {
    type Input = Bar;
    type Output = SupertrendOutput;

    fn peek(&self, input: Bar) -> SupertrendOutput {
        // The kernel is a few numbers, so it is cheap to push into a copy.
        self.clone().push(input)
    }

    fn push(&mut self, input: Bar) -> SupertrendOutput {
        let range = self.range.push(input);
        let trend = self.trend_at(input, range);
        self.trend = trend.or(self.trend);
        trend.map(Trend::output).unwrap_or_default()
    }
}
