//! Reading a dataset of bars, and merging the bars that share a pixel column.

use achart_core::{BLOCK_SIZE, ColumnValues, Dataset, F64Blocks, Timestamp, Validity};
use achart_draw::Rect;
use achart_draw::theme::ColorToken;
use achart_series::rows::{fit, safe_y_range, time_key, time_keyed, to_f32};
use achart_series::{Bound, LegendValue, RowShape, SeriesError, ValueScale};
use achart_view::{Shape, XScale, YScale};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

/// One price column of an [`Ohlc`] dataset with its optional validity bitmap and block summaries.
#[derive(Clone, Copy)]
struct PriceColumn<'a> {
    values: &'a [f64],
    validity: Option<&'a Validity>,
    blocks: F64Blocks<'a>,
}

/// The time key and the `open`, `high`, `low` and `close` columns of a dataset of bars.
pub(crate) struct Ohlc<'a> {
    pub(crate) times: &'a [Timestamp],
    prices: [PriceColumn<'a>; 4],
    all_valid: bool,
}

impl<'a> Ohlc<'a> {
    /// Finds the key and the price columns of `bars`.
    pub(crate) fn read(bars: &'a Dataset) -> Result<Self, SeriesError> {
        let times = time_key(bars)?;
        let open = price_column(bars, "open")?;
        let high = price_column(bars, "high")?;
        let low = price_column(bars, "low")?;
        let close = price_column(bars, "close")?;
        let prices = [open, high, low, close];
        let all_valid = prices.iter().all(|column| column.validity.is_none());
        Ok(Self {
            times,
            prices,
            all_valid,
        })
    }

    /// Whether every price column holds a value at `row`.
    #[cold]
    #[inline(never)]
    fn row_valid(&self, row: usize) -> bool {
        self.prices.iter().all(|column| {
            column
                .validity
                .is_none_or(|bitmap| bitmap.get(row) == Some(true))
        })
    }
}

/// The raw `f64` values, optional validity bitmap and block summaries of `name` in `bars`.
fn price_column<'a>(bars: &'a Dataset, name: &str) -> Result<PriceColumn<'a>, SeriesError> {
    match (
        bars.column(name)
            .map(|column| (&column.values, column.validity.as_ref())),
        bars.f64_blocks(name),
    ) {
        (Some((ColumnValues::F64(values), validity)), Some(blocks)) => Ok(PriceColumn {
            values,
            validity,
            blocks,
        }),
        (
            Some((
                ColumnValues::F64(_)
                | ColumnValues::I64(_)
                | ColumnValues::Timestamp(_)
                | ColumnValues::Str(_)
                | ColumnValues::Bool(_),
                _,
            ))
            | None,
            _,
        ) => Err(SeriesError::MissingColumn(String::from(name))),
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

    const fn safe_range(&self) -> Option<&Range<f64>> {
        self.safe.as_ref()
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
            safe: safe_y_range(scale),
        }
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

/// Merges the bars of `ohlc` in `column`, one pixel column, into one bar, as resampling would:
/// the first open, the highest high, the lowest low and the last close.
///
/// The merged bar sits halfway between the column's first and last bar, so a column of one bar
/// keeps that bar's place. A bar is left out if a price, or the pixel a scale gives it, is NaN
/// or infinite. A column with no bar left draws nothing.
pub(crate) fn merge_column<S: ValueScale>(
    ohlc: &Ohlc<'_>,
    column: Range<usize>,
    x: &XScale,
    y: &DrawableScale<'_, S>,
) -> Option<PlacedBar> {
    let start = column.start;
    let end = column.end.min(ohlc.times.len());
    let [open_col, high_col, low_col, close_col] = ohlc.prices;
    let (first_row, last_row, prices) = if let Some(safe) = y.safe_range()
        && let Some(prices) = fast_merge_prices(ohlc, start, end, safe)
    {
        (start, end - 1, prices)
    } else {
        let mut merged: Option<(usize, usize, [f64; 4])> = None;
        for row in start..end {
            let (Some(&open), Some(&high), Some(&low), Some(&close)) = (
                open_col.values.get(row),
                high_col.values.get(row),
                low_col.values.get(row),
                close_col.values.get(row),
            ) else {
                break;
            };
            if (!ohlc.all_valid && !ohlc.row_valid(row))
                || !y.all_drawable([open, high, low, close])
            {
                continue;
            }
            match &mut merged {
                None => merged = Some((row, row, [open, high, low, close])),
                Some((_, last_row, [_, max_high, min_low, last_close])) => {
                    if high > *max_high {
                        *max_high = high;
                    }
                    if low < *min_low {
                        *min_low = low;
                    }
                    *last_close = close;
                    *last_row = row;
                }
            }
        }
        merged?
    };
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

fn fast_merge_prices(
    ohlc: &Ohlc<'_>,
    start: usize,
    end: usize,
    safe: &Range<f64>,
) -> Option<[f64; 4]> {
    if start >= end {
        return None;
    }
    let rows = start..end;
    if !ohlc
        .prices
        .iter()
        .all(|column| column.blocks.all_in_range(rows.clone(), safe))
    {
        return None;
    }
    let [open_col, high_col, low_col, close_col] = ohlc.prices;
    let open = *open_col.values.get(start)?;
    let close = *close_col.values.get(end - 1)?;
    let mut bounds = (f64::NEG_INFINITY, f64::INFINITY);
    let first_full = start.div_ceil(BLOCK_SIZE);
    let end_full = end / BLOCK_SIZE;
    let head_end = if first_full >= end_full {
        end
    } else {
        first_full * BLOCK_SIZE
    };
    scan_high_low(ohlc, start..head_end, &mut bounds)?;
    if head_end < end {
        for block_index in first_full..end_full {
            let high_max = high_col.blocks.get(block_index)?.max;
            let low_min = low_col.blocks.get(block_index)?.min;
            if high_max > bounds.0 {
                bounds.0 = high_max;
            }
            if low_min < bounds.1 {
                bounds.1 = low_min;
            }
        }
        scan_high_low(ohlc, end_full * BLOCK_SIZE..end, &mut bounds)?;
    }
    Some([open, bounds.0, bounds.1, close])
}

fn scan_high_low(ohlc: &Ohlc<'_>, rows: Range<usize>, bounds: &mut (f64, f64)) -> Option<()> {
    let [_, high_col, low_col, _] = ohlc.prices;
    let high_slice = high_col.values.get(rows.clone())?;
    let low_slice = low_col.values.get(rows)?;
    let (mut best_high, mut best_low) = *bounds;
    let mut include = |high: f64, low: f64| {
        if high > best_high {
            best_high = high;
        }
        if low < best_low {
            best_low = low;
        }
    };
    // Groups of eight let the compiler unroll the loop for Wasm. Scan in order so the first
    // of two equal prices keeps its sign when both are zero.
    let (highs, high_tail) = high_slice.as_chunks::<8>();
    let (lows, low_tail) = low_slice.as_chunks::<8>();
    for (highs, lows) in highs.iter().zip(lows) {
        for (&high, &low) in highs.iter().zip(lows) {
            include(high, low);
        }
    }
    for (&high, &low) in high_tail.iter().zip(low_tail) {
        include(high, low);
    }
    *bounds = (best_high, best_low);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{DrawableScale, Ohlc, PlacedBar, merge_column};
    use crate::test_support::{bars, closes, time_scale, without};
    use achart_core::{Column, ColumnValues, Dataset, Timestamp};
    use achart_series::SeriesError;
    use achart_series::rows::{Columns, safe_y_range};
    use achart_view::{LinearScale, LogScale, Span, XScale, YScale};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    fn merged_bars(
        ohlc: &Ohlc<'_>,
        columns: &Columns,
        x: &XScale,
        y: &DrawableScale<'_, YScale>,
    ) -> Vec<PlacedBar> {
        columns
            .rows()
            .iter()
            .filter_map(|column| merge_column(ohlc, column.clone(), x, y))
            .collect()
    }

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
            .into_iter()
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
            .into_iter()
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
        let lin_range = safe_y_range(&lin).expect("normal linear scale has safe range");
        assert!(
            lin_range.contains(&50.0) && lin_range.contains(&-50.0),
            "positive and negative values are in linear safe range"
        );
        assert!(!lin_range.contains(&f64::NAN), "NaN is outside safe range");

        let log = YScale::Log(LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap());
        let log_range = safe_y_range(&log).expect("normal log scale has safe range");
        assert!(
            log_range.contains(&10.0),
            "positive value is in log safe range"
        );
        assert!(!log_range.contains(&0.0), "zero is outside log safe range");

        let huge_log =
            YScale::Log(LogScale::new(Span::new(1.0, 1.0 + 1e-10), Span::new(0.0, 1e38)).unwrap());
        assert_eq!(
            safe_y_range(&huge_log),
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
            assert_eq!(safe_y_range(&scale), None, "{msg}");
        }
    }

    #[test]
    fn drawable_scale_handles_every_price_slot_and_values_beyond_safe_range() {
        let y =
            YScale::Linear(LinearScale::new(Span::new(0.0, 100.0), Span::new(0.0, 100.0)).unwrap());
        let drawable = DrawableScale::for_y(&y);
        assert_eq!(
            drawable.safe_range(),
            safe_y_range(&y).as_ref(),
            "for_y exposes the scale's safe range"
        );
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
            merged_bars(&ohlc, &columns, &x, &drawable).len(),
            1,
            "bar outside safe range with finite f32 pixel still merges"
        );
    }

    #[test]
    fn fast_merge_prices_requires_open_and_close_blocks_in_range() {
        use super::fast_merge_prices;
        use achart_core::BLOCK_SIZE;

        let make = |rows: &[[f64; 4]]| {
            let entries: Vec<(i64, [f64; 4])> = rows
                .iter()
                .enumerate()
                .map(|(i, &p)| (i64::try_from(i + 1).unwrap(), p))
                .collect();
            bars(&entries)
        };
        let safe = -1000.0..1000.0;
        let mut clean_rows = vec![[10.0, 20.0, 5.0, 15.0]; BLOCK_SIZE];
        clean_rows[0][0] = 11.0;
        clean_rows[10][1] = 40.0;
        clean_rows[20][2] = 2.0;
        clean_rows[BLOCK_SIZE - 1][3] = 18.0;
        let clean = make(&clean_rows);
        assert_eq!(
            fast_merge_prices(&Ohlc::read(&clean).unwrap(), 0, BLOCK_SIZE, &safe),
            Some([11.0, 40.0, 2.0, 18.0]),
            "clean block merges in fast path"
        );

        let mut open_bad = clean_rows.clone();
        open_bad[5][0] = f64::NAN;
        assert_eq!(
            fast_merge_prices(&Ohlc::read(&make(&open_bad)).unwrap(), 0, BLOCK_SIZE, &safe),
            None,
            "NaN open alone bails out of fast path"
        );

        let mut close_bad = clean_rows.clone();
        close_bad[5][3] = f64::NAN;
        assert_eq!(
            fast_merge_prices(
                &Ohlc::read(&make(&close_bad)).unwrap(),
                0,
                BLOCK_SIZE,
                &safe
            ),
            None,
            "NaN close alone bails out of fast path"
        );

        let clean_ohlc = Ohlc::read(&clean).unwrap();
        assert_eq!(
            fast_merge_prices(&clean_ohlc, 0, 0, &safe),
            None,
            "empty range at 0 returns None"
        );
        assert_eq!(
            fast_merge_prices(&clean_ohlc, 5, 5, &safe),
            None,
            "empty non-zero range returns None"
        );
        assert_eq!(
            fast_merge_prices(&clean_ohlc, 10, 40, &safe),
            Some([10.0, 40.0, 2.0, 15.0]),
            "sub-block span merges directly via scan_high_low"
        );
    }

    fn rows_dataset(rows: &[[f64; 4]]) -> Dataset {
        let entries: Vec<(i64, [f64; 4])> = rows
            .iter()
            .enumerate()
            .map(|(i, &p)| (i64::try_from(i + 1).unwrap(), p))
            .collect();
        bars(&entries)
    }

    #[test]
    fn fast_merge_prices_reads_interior_block_summaries() {
        use super::{PriceColumn, fast_merge_prices};
        use achart_core::BLOCK_SIZE;

        let safe = -1000.0..1000.0;
        // Sentinel underlying values vs distinct block summaries prove the interior loop reads
        // block summaries rather than scanning interior rows. Row `BLOCK_SIZE` holds an extreme in
        // raw_rows so overshooting `first_full * BLOCK_SIZE` into block 1 fails immediately.
        let mut raw_rows = vec![[10.0, 20.0, 5.0, 15.0]; BLOCK_SIZE * 3];
        raw_rows[2][1] = 25.0; // head high
        raw_rows[BLOCK_SIZE][1] = 500.0; // interior row 0: must not be scanned
        raw_rows[BLOCK_SIZE][2] = -500.0; // interior row 0: must not be scanned
        raw_rows[BLOCK_SIZE * 2 + 3][2] = 4.0; // tail low
        let raw_ds = rows_dataset(&raw_rows);
        let mut summary_rows = vec![[10.0, 12.0, 8.0, 15.0]; BLOCK_SIZE * 3];
        summary_rows[BLOCK_SIZE + 5][1] = 99.0; // interior block 1 high
        summary_rows[BLOCK_SIZE + 6][2] = -7.0; // interior block 1 low
        let summary_ds = rows_dataset(&summary_rows);
        let raw_ohlc = Ohlc::read(&raw_ds).unwrap();
        let summary_ohlc = Ohlc::read(&summary_ds).unwrap();
        let sentinel = Ohlc {
            times: raw_ohlc.times,
            prices: [
                raw_ohlc.prices[0],
                PriceColumn {
                    values: raw_ohlc.prices[1].values,
                    validity: None,
                    blocks: summary_ohlc.prices[1].blocks,
                },
                PriceColumn {
                    values: raw_ohlc.prices[2].values,
                    validity: None,
                    blocks: summary_ohlc.prices[2].blocks,
                },
                raw_ohlc.prices[3],
            ],
            all_valid: true,
        };
        assert_eq!(
            fast_merge_prices(&sentinel, 2, BLOCK_SIZE * 2 + 5, &safe),
            Some([10.0, 99.0, -7.0, 15.0]),
            "interior block summary overrides sentinel interior rows"
        );
        assert_eq!(
            fast_merge_prices(&sentinel, 0, BLOCK_SIZE * 2 + 5, &safe),
            Some([10.0, 99.0, -7.0, 15.0]),
            "block-aligned start still skips interior blocks"
        );
    }

    #[test]
    fn scan_includes_every_row_across_chunk_boundaries() {
        for len in [0, 1, 7, 8, 9, 15, 16, 17] {
            for index in 0..=len {
                let mut rows = vec![[0.0; 4]; len + 2];
                rows[index] = [0.0, 2.0, -2.0, 0.0];
                rows[len + 1] = [0.0, 3.0, -3.0, 0.0];
                let dataset = rows_dataset(&rows);
                let mut bounds = (1.0, -1.0);
                super::scan_high_low(&Ohlc::read(&dataset).unwrap(), 1..len + 1, &mut bounds)
                    .unwrap();
                let expected = if index == 0 { (1.0, -1.0) } else { (2.0, -2.0) };
                assert_eq!(bounds, expected, "length {len}, extreme at row {index}");
            }
        }
    }

    #[test]
    fn fast_merge_prices_preserves_signed_zeros() {
        use super::fast_merge_prices;
        use achart_core::BLOCK_SIZE;

        let safe = -1000.0..1000.0;
        // Leading -0.0 followed by +0.0 preserves -0.0 in both sub-block and multi-block spans.
        let mut zeros = vec![[0.0, 0.0, 0.0, 0.0]; BLOCK_SIZE * 3];
        zeros[0] = [-0.0, -0.0, -0.0, -0.0];
        zeros[BLOCK_SIZE] = [-0.0, -0.0, -0.0, -0.0];
        let zero_ds = rows_dataset(&zeros);
        let zero_ohlc = Ohlc::read(&zero_ds).unwrap();
        for (start, end, label) in [
            (0, 10, "sub-block neg zero"),
            (0, BLOCK_SIZE * 3, "multi-block neg zero"),
            (1, 10, "sub-block pos zero"),
            (1, BLOCK_SIZE * 3, "multi-block pos zero"),
        ] {
            let expected_sign = if start == 0 { -0.0_f64 } else { 0.0_f64 };
            let got = fast_merge_prices(&zero_ohlc, start, end, &safe).unwrap();
            assert_eq!(
                got[1].to_bits(),
                expected_sign.to_bits(),
                "{label}: high sign"
            );
            assert_eq!(
                got[2].to_bits(),
                expected_sign.to_bits(),
                "{label}: low sign"
            );
        }
    }
}
