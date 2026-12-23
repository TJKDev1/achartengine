//! Heikin Ashi candles.

use crate::number::{finite, max, min};
use crate::{Bar, Indicator};

/// Heikin Ashi candles, which average each bar with the one before (BUILTINS.md §4).
///
/// A running kernel over a bar's four prices. `close` is the mean of the four. `open` is the middle
/// of the previous candle's open and close. The first candle has no previous one, so its `open` is
/// the middle of the bar's own open and close. A bar with a missing price has no candle.
#[derive(Clone, Debug, Default)]
pub struct HeikinAshi {
    /// The middle of the last candle's open and close.
    previous_middle: Option<f64>,
}

/// A Heikin Ashi candle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HeikinAshiOutput {
    /// Where the candle's body starts.
    pub open: Option<f64>,
    /// The largest of the bar's high and the candle's open and close.
    pub high: Option<f64>,
    /// The smallest of the bar's low and the candle's open and close.
    pub low: Option<f64>,
    /// Where the candle's body ends.
    pub close: Option<f64>,
}

impl HeikinAshi {
    /// Candles with no bar before.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The candle of `bar` and the middle of its open and close, or `None` if a price is missing
    /// or a sum of prices is too large for an `f64`.
    fn candle(&self, bar: Bar) -> Option<(HeikinAshiOutput, f64)> {
        let (bar_open, bar_high) = (finite(bar.open)?, finite(bar.high)?);
        let (bar_low, bar_close) = (finite(bar.low)?, finite(bar.close)?);
        let close = finite(Some((bar_open + bar_high + bar_low + bar_close) / 4.0))?;
        let open = match self.previous_middle {
            Some(middle) => middle,
            None => f64::midpoint(bar_open, bar_close),
        };
        let candle = HeikinAshiOutput {
            open: Some(open),
            high: Some(max(max(bar_high, open), close)),
            low: Some(min(min(bar_low, open), close)),
            close: Some(close),
        };
        Some((candle, f64::midpoint(open, close)))
    }
}

impl Indicator for HeikinAshi {
    type Input = Bar;
    type Output = HeikinAshiOutput;

    fn peek(&self, input: Bar) -> HeikinAshiOutput {
        self.candle(input)
            .map(|(candle, _)| candle)
            .unwrap_or_default()
    }

    fn push(&mut self, input: Bar) -> HeikinAshiOutput {
        let Some((candle, middle)) = self.candle(input) else {
            return HeikinAshiOutput::default();
        };
        self.previous_middle = Some(middle);
        candle
    }
}
