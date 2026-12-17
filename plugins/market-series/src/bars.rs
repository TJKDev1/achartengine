//! Reading a dataset of bars, and merging the bars that share a pixel column.

use achart_core::{Dataset, Timestamp};
use achart_draw::Rect;
use achart_draw::theme::ColorToken;
use achart_series::rows::{Columns, F64Column, f64_column, fit, time_key, time_keyed, to_f32};
use achart_series::{Bound, LegendValue, RowShape, SeriesError, ValueScale};
use achart_view::{Shape, XScale};
use alloc::vec;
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

/// What candles and OHLC bars read: the prices of their one input, which the axis fits by the
/// high and low and the legend shows as `O`, `H`, `L` and `C`.
pub(crate) fn bind_bars() -> Bound {
    let prices = ["open", "high", "low", "close"];
    let mut legend = Vec::with_capacity(4);
    for (column, label) in [("open", "O"), ("high", "H"), ("low", "L"), ("close", "C")] {
        legend.push(LegendValue {
            input: 0,
            column: column.into(),
            label: label.into(),
            paint: ColorToken::Neutral.into(),
        });
    }
    Bound {
        inputs: vec![time_keyed(&prices)],
        fit: fit(0, &["high", "low"], &[]),
        legend,
    }
}

/// The hit shape of `bar`: `width` pixels wide around its centre, from its high to its low,
/// naming the last row it merges.
pub(crate) fn bar_shape(bar: &PlacedBar, width: f32) -> RowShape {
    let [_, high, low, _] = bar.pixels;
    RowShape {
        row: bar.last_row,
        shape: Shape::Rect(Rect {
            x: bar.center - width / 2.0,
            y: high.min(low),
            width,
            height: (low - high).abs(),
        }),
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
    /// The last row the bar merges, which its hit shape names (ADR 0065).
    pub(crate) last_row: usize,
}

/// Merges the bars of `ohlc` in each pixel column of `columns` into one, as resampling would:
/// the first open, the highest high, the lowest low and the last close.
///
/// The merged bar sits halfway between the column's first and last bar, so a column of one bar
/// keeps that bar's place. A bar is left out if a price, or the pixel a scale gives it, is NaN
/// or infinite. A column with no bar left draws nothing.
pub(crate) fn merged_bars(
    ohlc: &Ohlc<'_>,
    columns: &Columns,
    x: &XScale,
    y: &impl ValueScale,
) -> Vec<PlacedBar> {
    let mut bars = Vec::with_capacity(columns.rows().len());
    for column in columns.rows() {
        if let Some(bar) = merge_column(ohlc, column.clone(), x, y) {
            bars.push(bar);
        }
    }
    bars
}

/// The bar [`merged_bars`] draws for the bars of `ohlc` in `column`, one pixel column.
fn merge_column(
    ohlc: &Ohlc<'_>,
    column: Range<usize>,
    x: &XScale,
    y: &impl ValueScale,
) -> Option<PlacedBar> {
    let mut bars = column.filter_map(|row| {
        let (time, prices) = ohlc.at(row)?;
        let finite = prices
            .iter()
            .all(|&price| to_f32(y.pixel_of(price)).is_finite());
        finite.then_some((row, time, prices))
    });
    let (mut last_row, first_time, [open, mut high, mut low, mut close]) = bars.next()?;
    let mut last_time = first_time;
    for (row, time, [_, bar_high, bar_low, bar_close]) in bars {
        high = high.max(bar_high);
        low = low.min(bar_low);
        close = bar_close;
        last_time = time;
        last_row = row;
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
        last_row,
    })
}

#[cfg(test)]
mod tests {
    use super::Ohlc;
    use crate::test_support::{closes, without};

    #[test]
    fn a_bar_with_a_missing_price_reads_it_as_nan() {
        let dataset = without(&closes(&[1.0, 2.0, 3.0]), "close", &[1]);
        let ohlc = Ohlc::read(&dataset).unwrap();
        let at = |row| ohlc.at(row).map(|(_, prices)| prices);
        assert_eq!(at(0), Some([1.0; 4]), "a full bar");
        let bar = at(1).unwrap();
        assert_eq!(bar[..3], [2.0; 3], "open, high and low of bar 1");
        assert!(bar[3].is_nan(), "its missing close");
        assert_eq!(at(3), None, "past the last row");
    }
}
