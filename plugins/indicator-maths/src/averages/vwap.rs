//! The volume-weighted average price.

use crate::Indicator;
use crate::number::finite;

/// Volume-weighted mean of `src` since the current anchor period began (BUILTINS.md §6).
///
/// A running kernel. It is missing while the period's volume so far is 0. A bar that starts a
/// period drops the totals even if its `src` or `volume` is missing.
#[derive(Clone, Debug, Default)]
pub struct Vwap {
    totals: Totals,
}

/// A bar's inputs to a [`Vwap`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VwapInput {
    /// The price to average.
    pub src: Option<f64>,
    /// The bar's volume, which weights it.
    pub volume: Option<f64>,
    /// Whether the bar is the first of an anchor period, such as a trading day. The caller knows
    /// the market's calendar.
    pub starts_period: bool,
}

/// What the period's bars add up to.
#[derive(Clone, Copy, Debug, Default)]
struct Totals {
    /// The sum of `src * volume`.
    weighted: f64,
    volume: f64,
}

impl Totals {
    /// These totals with a bar added, or `None` if `src` or `volume` is missing or a total gets
    /// too large for an `f64`.
    fn with(self, src: Option<f64>, volume: Option<f64>) -> Option<Self> {
        let (src, volume) = (finite(src)?, finite(volume)?);
        Some(Self {
            weighted: finite(Some(self.weighted + src * volume))?,
            volume: finite(Some(self.volume + volume))?,
        })
    }

    fn mean(self) -> Option<f64> {
        finite(Some(self.weighted / self.volume))
    }
}

impl Vwap {
    /// A mean with no bars yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The totals so far of the period that `input`'s bar is in, without that bar.
    fn totals_before(&self, input: VwapInput) -> Totals {
        if input.starts_period {
            Totals::default()
        } else {
            self.totals
        }
    }
}

impl Indicator for Vwap {
    type Input = VwapInput;
    type Output = Option<f64>;

    fn peek(&self, input: VwapInput) -> Option<f64> {
        self.totals_before(input)
            .with(input.src, input.volume)?
            .mean()
    }

    fn push(&mut self, input: VwapInput) -> Option<f64> {
        // Store the reset first. A bar with a missing input returns at the `?`, and still starts the
        // period.
        self.totals = self.totals_before(input);
        self.totals = self.totals.with(input.src, input.volume)?;
        self.totals.mean()
    }
}
