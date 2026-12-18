//! Reading a dataset of bars, and merging the bars that share a pixel column.

use achart_core::{ColumnValues, Dataset, Timestamp, Validity};
use achart_draw::Rect;
use achart_draw::theme::ColorToken;
use achart_series::rows::{Columns, fit, time_key, time_keyed, to_f32};
use achart_series::{Bound, LegendValue, RowShape, SeriesError, ValueScale};
use achart_view::{Shape, XScale, YScale};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

/// The time key and the `open`, `high`, `low` and `close` columns of a dataset of bars.
pub(crate) struct Ohlc<'a> {
    pub(crate) times: &'a [Timestamp],
    columns: [(&'a [f64], Option<&'a Validity>); 4],
    all_valid: bool,
}

impl<'a> Ohlc<'a> {
    /// Finds the key and the price columns of `bars`.
    pub(crate) fn read(bars: &'a Dataset) -> Result<Self, SeriesError> {
        let times = time_key(bars)?;
        let mut columns: [(&'a [f64], Option<&'a Validity>); 4] = [(&[], None); 4];
        for (slot, name) in columns.iter_mut().zip(["open", "high", "low", "close"]) {
            *slot = f64_slice(bars, name)?;
        }
        let all_valid = columns.iter().all(|(_, validity)| validity.is_none());
        Ok(Self {
            times,
            columns,
            all_valid,
        })
    }

    /// Whether every price column holds a value at `row`.
    #[cold]
    #[inline(never)]
    fn row_valid(&self, row: usize) -> bool {
        self.columns
            .iter()
            .all(|(_, validity)| validity.is_none_or(|bitmap| bitmap.get(row) == Some(true)))
    }
}

/// The raw `f64` values and optional validity bitmap of `name` in `bars`.
fn f64_slice<'a>(
    bars: &'a Dataset,
    name: &str,
) -> Result<(&'a [f64], Option<&'a Validity>), SeriesError> {
    let column = bars.column(name);
    match column.map(|column| (&column.values, column.validity.as_ref())) {
        Some((ColumnValues::F64(values), validity)) => Ok((values, validity)),
        Some((
            ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
            _,
        ))
        | None => Err(SeriesError::MissingColumn(String::from(name))),
    }
}

/// A value scale paired with an optional conservative range whose values are guaranteed to map to
/// finite `f32` pixels, letting hot loops skip `pixel_of` on normal prices.
pub(crate) struct DrawableScale<'a, S> {
    scale: &'a S,
    safe: Option<Range<f64>>,
}

impl<'a, S: ValueScale> DrawableScale<'a, S> {
    pub(crate) const fn new(scale: &'a S) -> Self {
        Self { scale, safe: None }
    }

    fn pixel_of(&self, value: f64) -> f64 {
        self.scale.pixel_of(value)
    }

    #[inline]
    fn all_drawable(&self, prices: [f64; 4]) -> bool {
        if let Some(range) = &self.safe
            && prices.iter().all(|v| range.contains(v))
        {
            return true;
        }
        self.all_drawable_slow(prices)
    }

    #[cold]
    #[inline(never)]
    fn all_drawable_slow(&self, prices: [f64; 4]) -> bool {
        prices
            .iter()
            .all(|&price| to_f32(self.scale.pixel_of(price)).is_finite())
    }
}

impl<'a> DrawableScale<'a, YScale> {
    pub(crate) fn for_y(scale: &'a YScale) -> Self {
        Self {
            scale,
            safe: safe_value_range(scale),
        }
    }
}

/// Conservative half-open value range whose pixels on `y` are finite `f32`s.
fn safe_value_range(y: &YScale) -> Option<Range<f64>> {
    let (lo, hi) = match y {
        YScale::Linear(_) => (-1e15, 1e15),
        YScale::Log(_) => (f64::MIN_POSITIVE, f64::MAX),
    };
    [lo, hi]
        .iter()
        .all(|&v| to_f32(y.pixel_of(v)).is_finite())
        .then_some(lo..hi)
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
pub(crate) fn merged_bars<'a, S: ValueScale>(
    ohlc: &'a Ohlc<'a>,
    columns: &'a Columns,
    x: &'a XScale,
    y: &'a DrawableScale<'a, S>,
) -> impl Iterator<Item = PlacedBar> + 'a {
    columns
        .rows()
        .iter()
        .filter_map(move |column| merge_column(ohlc, column.clone(), x, y))
}

/// The bar [`merged_bars`] draws for the bars of `ohlc` in `column`, one pixel column.
fn merge_column<S: ValueScale>(
    ohlc: &Ohlc<'_>,
    column: Range<usize>,
    x: &XScale,
    y: &DrawableScale<'_, S>,
) -> Option<PlacedBar> {
    let start = column.start;
    let end = column.end.min(ohlc.times.len());
    let [(opens, _), (highs, _), (lows, _), (closes, _)] = ohlc.columns;
    let mut merged: Option<(usize, usize, [f64; 4])> = None;
    for row in start..end {
        let (Some(&open), Some(&high), Some(&low), Some(&close)) = (
            opens.get(row),
            highs.get(row),
            lows.get(row),
            closes.get(row),
        ) else {
            break;
        };
        if (!ohlc.all_valid && !ohlc.row_valid(row)) || !y.all_drawable([open, high, low, close]) {
            continue;
        }
        match &mut merged {
            None => merged = Some((row, row, [open, high, low, close])),
            Some((_, last_row, [_, max_high, min_low, last_close])) => {
                *max_high = max_high.max(high);
                *min_low = min_low.min(low);
                *last_close = close;
                *last_row = row;
            }
        }
    }
    let (first_row, last_row, prices) = merged?;
    let first_time = *ohlc.times.get(first_row)?;
    let last_time = *ohlc.times.get(last_row)?;
    // Placing only the first and last bar on x, instead of every bar, halves the time a
    // million candles take.
    let center = f32::midpoint(
        to_f32(x.pixel_of(first_time)),
        to_f32(x.pixel_of(last_time)),
    );
    center.is_finite().then(|| {
        let mut pixels = [0.0_f32; 4];
        for (dst, &price) in pixels.iter_mut().zip(&prices) {
            *dst = to_f32(y.pixel_of(price));
        }
        let [open, _, _, close] = prices;
        PlacedBar {
            center,
            pixels,
            up: close >= open,
            last_row,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{DrawableScale, Ohlc, merged_bars, safe_value_range};
    use crate::test_support::{bars, closes, time_scale, without};
    use achart_core::{Column, ColumnValues, Dataset, Timestamp};
    use achart_series::SeriesError;
    use achart_series::rows::Columns;
    use achart_view::{LinearScale, LogScale, Span, YScale};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn missing_price_rows_are_skipped_in_merged_bars() {
        // 4 ns per pixel: rows 0..3 share column 0, rows 3..6 share column 1 (start = 3).
        // Row 4 (offset 1 inside column 1) has a missing close; row 2 is valid, so offsetting
        // backwards (`start - offset`) would keep row 4.
        let dataset = without(&closes(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), "close", &[1, 4]);
        let ohlc = Ohlc::read(&dataset).unwrap();
        let x = time_scale(0, 40, 0.0, 10.0);
        let y =
            YScale::Linear(LinearScale::new(Span::new(0.0, 10.0), Span::new(100.0, 0.0)).unwrap());
        let drawable = DrawableScale::for_y(&y);
        let columns = Columns::in_view(ohlc.times, &x);
        let bars: Vec<(usize, f32)> = merged_bars(&ohlc, &columns, &x, &drawable)
            .map(|bar| (bar.last_row, bar.pixels[3]))
            .collect();
        assert_eq!(
            bars,
            [(2, 70.0), (5, 40.0)],
            "rows 1 and 4 are skipped inside their merged columns"
        );
        // Only row 4 (offset 1) in column 1 has a valid row 3 before it, and row 5 is also missing.
        let end_missing = without(&closes(&[1.0, 2.0, 3.0, 4.0, 5.0]), "close", &[4]);
        let ohlc = Ohlc::read(&end_missing).unwrap();
        let columns = Columns::in_view(ohlc.times, &x);
        let last_rows: Vec<usize> = merged_bars(&ohlc, &columns, &x, &drawable)
            .map(|bar| bar.last_row)
            .collect();
        assert_eq!(
            last_rows,
            [2, 3],
            "missing last row in column 1 leaves row 3 as the merged bar's last row"
        );
    }

    #[test]
    fn non_f64_price_column_is_rejected() {
        let dataset = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![Timestamp(1)])),
                Column::new("open", ColumnValues::I64(vec![1])),
                Column::new("high", ColumnValues::F64(vec![1.0])),
                Column::new("low", ColumnValues::F64(vec![1.0])),
                Column::new("close", ColumnValues::F64(vec![1.0])),
            ],
            Some("time"),
        )
        .unwrap();
        assert_eq!(
            Ohlc::read(&dataset).err(),
            Some(SeriesError::MissingColumn(String::from("open"))),
            "integer open column is refused"
        );
    }

    #[test]
    fn safe_value_range_covers_normal_scales_and_bails_on_degenerate_ones() {
        let lin =
            YScale::Linear(LinearScale::new(Span::new(0.0, 100.0), Span::new(100.0, 0.0)).unwrap());
        let lin_range = safe_value_range(&lin).expect("normal linear scale has safe range");
        assert!(
            lin_range.contains(&50.0) && lin_range.contains(&-50.0),
            "positive and negative values are in linear safe range"
        );
        assert!(!lin_range.contains(&f64::NAN), "NaN is outside safe range");

        let log = YScale::Log(LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap());
        let log_range = safe_value_range(&log).expect("normal log scale has safe range");
        assert!(
            log_range.contains(&10.0),
            "positive value is in log safe range"
        );
        assert!(!log_range.contains(&0.0), "zero is outside log safe range");

        let huge_log =
            YScale::Log(LogScale::new(Span::new(1.0, 1.0 + 1e-10), Span::new(0.0, 1e38)).unwrap());
        assert_eq!(
            safe_value_range(&huge_log),
            None,
            "log endpoint f32 pixel overflow returns None"
        );
    }

    #[test]
    fn safe_value_range_rejects_non_finite_endpoint_pixels() {
        for (domain, msg) in [
            (
                Span::new(1e15, 1e15 + 1.0),
                "non-finite pixel_of(lo) with finite pixel_of(hi) returns None",
            ),
            (
                Span::new(-1e15, -1e15 - 1.0),
                "non-finite pixel_of(hi) with finite pixel_of(lo) returns None",
            ),
        ] {
            let scale = YScale::Linear(LinearScale::new(domain, Span::new(0.0, 1e24)).unwrap());
            assert_eq!(safe_value_range(&scale), None, "{msg}");
        }
    }

    #[test]
    fn drawable_scale_handles_every_price_slot_and_values_beyond_safe_range() {
        let y =
            YScale::Linear(LinearScale::new(Span::new(0.0, 100.0), Span::new(0.0, 100.0)).unwrap());
        let drawable = DrawableScale::for_y(&y);
        assert!(drawable.all_drawable([10.0; 4]), "normal bar is drawable");
        assert!(
            drawable.all_drawable([1e35; 4]),
            "beyond safe range but finite f32 pixel is drawable"
        );
        for slot in 0..4 {
            let mut normal = [10.0; 4];
            normal[slot] = f64::NAN;
            assert!(
                !drawable.all_drawable(normal),
                "NaN in normal slot {slot} is not drawable"
            );
            let mut large = [1e35; 4];
            large[slot] = f64::NAN;
            assert!(
                !drawable.all_drawable(large),
                "NaN in fallback slot {slot} is not drawable"
            );
        }
        let wide = bars(&[(1, [1e35; 4])]);
        let ohlc = Ohlc::read(&wide).unwrap();
        let x = time_scale(0, 10, 0.0, 100.0);
        let columns = Columns::in_view(ohlc.times, &x);
        assert_eq!(
            merged_bars(&ohlc, &columns, &x, &drawable).count(),
            1,
            "bar outside safe range with finite f32 pixel still merges"
        );
    }
}
