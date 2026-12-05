//! Reading a dataset of bars, and merging the bars that share a pixel column.

use achart_core::{Dataset, Timestamp};
use achart_series::rows::{Columns, F64Column, f64_column, time_key, to_f32};
use achart_series::{SeriesError, ValueScale};
use achart_view::TimeScale;
use alloc::vec::Vec;
use core::ops::Range;

/// The time key and the `open`, `high`, `low` and `close` columns of a dataset of bars.
pub(crate) struct Ohlc<'a> {
    pub(crate) times: &'a [Timestamp],
    prices: [F64Column<'a>; 4],
}

impl<'a> Ohlc<'a> {
    /// Finds the key and the price columns of `bars`.
    pub(crate) fn read(bars: &'a Dataset) -> Result<Self, SeriesError> {
        let times = time_key(bars)?;
        let [open, high, low, close] =
            ["open", "high", "low", "close"].map(|name| f64_column(bars, name));
        Ok(Self {
            times,
            prices: [open?, high?, low?, close?],
        })
    }

    /// The time of `row` and its open, high, low and close, or `None` past the last row.
    pub(crate) fn at(&self, row: usize) -> Option<(Timestamp, [f64; 4])> {
        let [Some(open), Some(high), Some(low), Some(close)] =
            self.prices.map(|column| column.get(row))
        else {
            return None;
        };
        Some((*self.times.get(row)?, [open, high, low, close]))
    }
}

/// A bar of [`merged_bars`], placed on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlacedBar {
    /// The x of the bar's middle.
    pub(crate) center: f32,
    /// The pixel rows of the open, high, low and close.
    pub(crate) pixels: [f32; 4],
    /// Whether the bar closes at or above its open.
    pub(crate) up: bool,
}

/// One bar for the bars of `prices` in each of `columns`, as resampling would
/// merge them: the first open, the highest high, the lowest low and the last close.
///
/// A column's bar sits halfway between its first and last bar, so a column of one bar keeps
/// that bar's place. Bars with a price, or a pixel a scale gives it, that is NaN or infinite
/// are left out, and a column of only such bars draws nothing.
pub(crate) fn merged_bars(
    prices: &Ohlc<'_>,
    columns: &Columns,
    x: &TimeScale,
    y: &impl ValueScale,
) -> Vec<PlacedBar> {
    columns
        .rows()
        .iter()
        .filter_map(|column| merge_column(prices, column.clone(), x, y))
        .collect()
}

/// The bar [`merged_bars`] draws for the bars of `prices` in `column`, one pixel column.
fn merge_column(
    prices: &Ohlc<'_>,
    column: Range<usize>,
    x: &TimeScale,
    y: &impl ValueScale,
) -> Option<PlacedBar> {
    let mut bars = column.filter_map(|row| {
        let (time, ohlc) = prices.at(row)?;
        let finite = ohlc
            .iter()
            .all(|&price| to_f32(y.pixel_of(price)).is_finite());
        finite.then_some((time, ohlc))
    });
    let (first_time, [open, mut high, mut low, mut close]) = bars.next()?;
    let mut last_time = first_time;
    for (time, [_, bar_high, bar_low, bar_close]) in bars {
        (high, low, close, last_time) = (high.max(bar_high), low.min(bar_low), bar_close, time);
    }
    // Placing only the first and last bar on x, instead of every bar, halves the time a
    // million candles take.
    let center = f32::midpoint(
        to_f32(x.pixel_of(first_time)),
        to_f32(x.pixel_of(last_time)),
    );
    center.is_finite().then(|| PlacedBar {
        center,
        pixels: [open, high, low, close].map(|price| to_f32(y.pixel_of(price))),
        up: close >= open,
    })
}

#[cfg(test)]
mod tests {
    use super::Ohlc;
    use crate::test_support::{closes, without};

    #[test]
    fn a_bar_with_a_missing_price_reads_it_as_nan() {
        let dataset = without(&closes(&[1.0, 2.0, 3.0]), "close", &[1]);
        let prices = Ohlc::read(&dataset).unwrap();
        let at = |row| prices.at(row).map(|(_, ohlc)| ohlc);
        assert_eq!(at(0), Some([1.0; 4]), "a full bar");
        let bar = at(1).unwrap();
        assert_eq!(bar[..3], [2.0; 3], "open, high and low of bar 1");
        assert!(bar[3].is_nan(), "its missing close");
        assert_eq!(at(3), None, "past the last row");
    }
}
