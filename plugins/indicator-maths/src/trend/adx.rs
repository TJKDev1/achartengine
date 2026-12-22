//! The average directional index.

use crate::number::finite;
use crate::volatility::true_range;
use crate::{Bar, Indicator, LengthError, Rma};

/// Average directional index: how strongly prices move one way, and which way (BUILTINS.md §8).
///
/// A running kernel over a bar's `high`, `low` and `close`. A bar after a gap moves from the last
/// bar that had all three, and its true range counts from that bar's close too.
///
/// The average range starts on the first bar and the average moves on the second. So when a jump
/// follows a quiet first bar, `plus` or `minus` is above 100 for a while.
#[derive(Clone, Debug)]
pub struct Adx {
    /// The last bar that had every price.
    previous: Option<Prices>,
    /// The average of the moves up.
    up: Rma,
    /// The average of the moves down.
    down: Rma,
    range: Rma,
    /// The average of how far apart `plus` and `minus` are.
    strength: Rma,
}

#[derive(Clone, Copy, Debug)]
struct Prices {
    high: f64,
    low: f64,
    close: f64,
}

/// What an [`Adx`] gives for a bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AdxOutput {
    /// How strong the trend is, whichever way it goes, from 0 to 100.
    pub adx: Option<f64>,
    /// The average movement up, in percent of the average true range.
    pub plus: Option<f64>,
    /// The average movement down, in percent of the average true range.
    pub minus: Option<f64>,
}

impl Adx {
    /// The index with movement and range averaged over `length` bars, and strength over
    /// `smoothing`.
    ///
    /// # Errors
    ///
    /// If `length` or `smoothing` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32, smoothing: u32) -> Result<Self, LengthError> {
        Ok(Self {
            previous: None,
            up: Rma::new(length)?,
            down: Rma::new(length)?,
            range: Rma::new(length)?,
            strength: Rma::new(smoothing)?,
        })
    }
}

impl Prices {
    fn of(bar: Bar) -> Option<Self> {
        Some(Self {
            high: finite(bar.high)?,
            low: finite(bar.low)?,
            close: finite(bar.close)?,
        })
    }

    /// How far the price moved up and down since `previous`. Only the larger move counts, and only
    /// if it is above 0. The other is 0, and equal moves are both 0.
    fn moves_since(self, previous: Self) -> (f64, f64) {
        let up = self.high - previous.high;
        let down = previous.low - self.low;
        if up > down && up > 0.0 {
            (up, 0.0)
        } else if down > up && down > 0.0 {
            (0.0, down)
        } else {
            (0.0, 0.0)
        }
    }
}

impl Indicator for Adx {
    type Input = Bar;
    type Output = AdxOutput;

    fn peek(&self, input: Bar) -> AdxOutput {
        // The kernel is a few numbers, so it is cheap to push into a copy.
        self.clone().push(input)
    }

    fn push(&mut self, input: Bar) -> AdxOutput {
        let Some(prices) = Prices::of(input) else {
            return AdxOutput::default();
        };
        let previous = self.previous.replace(prices);
        let previous_close = previous.map(|previous| previous.close);
        let range = self
            .range
            .push(true_range(input.high, input.low, previous_close));
        // The first bar has a range but no move.
        let Some(previous) = previous else {
            return AdxOutput::default();
        };
        let (up, down) = prices.moves_since(previous);
        let plus = percent(self.up.push(Some(up)), range);
        let minus = percent(self.down.push(Some(down)), range);
        let strength = self.strength.push(distance_apart(plus, minus));
        AdxOutput {
            adx: strength.map(|strength| 100.0 * strength),
            plus,
            minus,
        }
    }
}

/// How far apart `plus` and `minus` are, from 0 to 1.
fn distance_apart(plus: Option<f64>, minus: Option<f64>) -> Option<f64> {
    let (plus, minus) = (plus?, minus?);
    let sum = plus + minus;
    Some(if sum == 0.0 {
        0.0
    } else {
        (plus - minus).abs() / sum
    })
}

/// `100 * part / whole`.
fn percent(part: Option<f64>, whole: Option<f64>) -> Option<f64> {
    finite(Some(100.0 * part? / whole?))
}
