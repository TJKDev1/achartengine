//! Reading a dataset for a series: its time key, its `f64` columns and the rows in view.

use achart_core::{Column, ColumnValues, Dataset, StrValues, Timestamp};
use achart_view::{TimeScale, pixel_columns};
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use crate::{SeriesError, ValueScale};

/// The time key of `dataset`.
pub(crate) fn time_key(dataset: &Dataset) -> Result<&[Timestamp], SeriesError> {
    match dataset.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => Ok(times),
        Some(
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
        )
        | None => Err(SeriesError::NoTimeKey),
    }
}

/// The `f64` column of `dataset` called `name`.
pub(crate) fn f64_column<'a>(
    dataset: &'a Dataset,
    name: &str,
) -> Result<F64Column<'a>, SeriesError> {
    let column = dataset.column(name);
    match column.map(|column| (column, &column.values)) {
        Some((column, ColumnValues::F64(values))) => Ok(F64Column { column, values }),
        Some((
            _,
            ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
        ))
        | None => Err(SeriesError::MissingColumn(String::from(name))),
    }
}

/// The string column of `dataset` called `name`.
pub(crate) fn str_column<'a>(
    dataset: &'a Dataset,
    name: &str,
) -> Result<StrColumn<'a>, SeriesError> {
    let column = dataset.column(name);
    match column.map(|column| (column, &column.values)) {
        Some((column, ColumnValues::Str(values))) => Ok(StrColumn { column, values }),
        Some((
            _,
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Bool(_),
        ))
        | None => Err(SeriesError::MissingStrColumn(String::from(name))),
    }
}

/// A string column that reads a missing row as no string.
#[derive(Clone, Copy)]
pub(crate) struct StrColumn<'a> {
    column: &'a Column,
    values: &'a StrValues,
}

impl<'a> StrColumn<'a> {
    /// The string in `row`, or `None` if the row has none or is past the last row.
    pub(crate) fn get(self, row: usize) -> Option<&'a str> {
        self.column
            .is_valid(row)
            .then(|| self.values.get(row))
            .flatten()
    }
}

/// An `f64` column that reads a missing row as NaN.
///
/// Every series already skips a NaN value or breaks its line there, so a missing value is
/// drawn as a gap without each series checking the column's validity.
#[derive(Clone, Copy)]
pub(crate) struct F64Column<'a> {
    column: &'a Column,
    values: &'a [f64],
}

impl<'a> F64Column<'a> {
    /// The value of `row`, NaN if the row has none, or `None` past the last row.
    pub(crate) fn get(self, row: usize) -> Option<f64> {
        let value = *self.values.get(row)?;
        Some(if self.column.is_valid(row) {
            value
        } else {
            f64::NAN
        })
    }

    /// The values in row order, NaN where a row has none.
    pub(crate) fn iter(self) -> impl Iterator<Item = f64> + 'a {
        (0..self.values.len()).filter_map(move |row| self.get(row))
    }
}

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

/// The rows in view grouped by pixel column, and how far apart bars drawn for them are.
pub(crate) struct Columns {
    /// The rows of each pixel column that holds any, in order.
    pub(crate) rows: Vec<Range<usize>>,
    /// The smallest gap in pixels between neighbouring columns, as [`spacing`] measures it.
    pub(crate) spacing: f32,
}

impl Columns {
    /// Groups the rows of `times` in view of `x` by [`pixel_columns`].
    pub(crate) fn in_view(times: &[Timestamp], x: &TimeScale) -> Self {
        let columns = pixel_columns(times, visible(times, x), x);
        let width = columns.width();
        let rows: Vec<Range<usize>> = columns.collect();
        let merged = rows.iter().any(|column| holds_several_times(times, column));
        let firsts: Vec<f32> = rows
            .iter()
            .filter_map(|column| times.get(column.start))
            .map(|&time| to_f32(x.pixel_of(time)))
            .collect();
        Self {
            spacing: spacing(&firsts, merged.then_some(width), x),
            rows,
        }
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
        .rows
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

/// Whether the rows of `column` have more than one time, so a bar drawn for them merges bars.
fn holds_several_times(times: &[Timestamp], column: &Range<usize>) -> bool {
    let last = column.end.checked_sub(1).and_then(|row| times.get(row));
    times.get(column.start) != last
}

/// The rows of `times` inside the domain of `x`, plus one row on each side if there is one.
///
/// The extra rows let a line run to the edge of the view instead of stopping at the last row
/// inside it. `times` must be ascending, as a dataset's key always is.
pub(crate) fn visible(times: &[Timestamp], x: &TimeScale) -> Range<usize> {
    let (first, last) = (x.start().min(x.end()), x.start().max(x.end()));
    let start = times.partition_point(|&time| time < first);
    let end = times.partition_point(|&time| time <= last);
    start.saturating_sub(1)..end.saturating_add(1).min(times.len())
}

/// The width of bars `spacing` pixels apart: `fraction` of the spacing, and at least one pixel.
/// A `fraction` outside 0 to 1 is clamped to that range.
pub(crate) fn bar_width(spacing: f32, fraction: f32) -> f32 {
    (spacing * fraction.clamp(0.0, 1.0)).max(1.0)
}

/// The smallest gap in pixels between neighbouring bars at `centers`.
///
/// When a bar merges bars at several times, pass the width of its pixel column as
/// `merged_column`: the gap is at most that, since the bars it merges were closer. One pair of
/// bars much closer than the rest narrows every bar. With no gap to measure, it is the width of
/// the whole time scale.
fn spacing(centers: &[f32], merged_column: Option<f64>, x: &TimeScale) -> f32 {
    centers
        .iter()
        .zip(centers.iter().skip(1))
        .map(|(a, b)| (b - a).abs())
        .chain(merged_column.map(to_f32))
        .reduce(f32::min)
        .unwrap_or_else(|| to_f32(x.pixels().max() - x.pixels().min()))
}

/// Narrows a pixel position from the `f64` of the scales to the `f32` of draw commands.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions are far inside f32's range, and rounding to f32 is the point"
)]
pub(crate) const fn to_f32(position: f64) -> f32 {
    position as f32
}

#[cfg(test)]
mod tests {
    use super::{Ohlc, f64_column, time_key, visible};
    use crate::SeriesError;
    use crate::test_support::{bars, closes, time_scale, without};
    use achart_core::{Column, ColumnValues, Dataset, Timestamp};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn visible_rows_reach_one_past_each_edge() {
        let times: Vec<Timestamp> = [10, 20, 30, 40, 50].map(Timestamp).to_vec();
        let cases = [
            ((25, 35), 1..4, "one row inside, a neighbour each side"),
            ((20, 40), 0..5, "rows on the edges count as inside"),
            ((0, 100), 0..5, "everything"),
            ((35, 25), 1..4, "a reversed scale"),
            (
                (60, 70),
                4..5,
                "after the last row, which still shows its edge",
            ),
            ((0, 5), 0..1, "before the first row"),
            ((31, 39), 2..4, "between two rows"),
        ];
        for ((start, end), expected, case) in cases {
            let x = time_scale(start, end, 0.0, 100.0);
            assert_eq!(visible(&times, &x), expected, "{case}");
        }
        assert_eq!(
            visible(&[], &time_scale(0, 1, 0.0, 1.0)),
            0..0,
            "no rows at all"
        );
    }

    #[test]
    fn a_missing_value_reads_as_nan() {
        let dataset = without(&closes(&[1.0, 2.0, 3.0]), "close", &[1]);
        let close = f64_column(&dataset, "close").unwrap();
        let read: Vec<f64> = close.iter().collect();
        assert_eq!(read.len(), 3, "a value for every row");
        assert_eq!((read[0], read[2]), (1.0, 3.0), "rows with a value");
        assert!(read[1].is_nan(), "the missing row");
        assert_eq!(close.get(0), Some(1.0), "row 0");
        assert!(close.get(1).is_some_and(f64::is_nan), "row 1");
        assert_eq!(close.get(3), None, "past the last row");
        let prices = Ohlc::read(&dataset).unwrap();
        let at = |row| prices.at(row).map(|(_, ohlc)| ohlc);
        assert_eq!(at(0), Some([1.0; 4]), "a full bar");
        let bar = at(1).unwrap();
        assert_eq!(bar[..3], [2.0; 3], "open, high and low of bar 1");
        assert!(bar[3].is_nan(), "its missing close");
    }

    #[test]
    fn columns_are_found_by_type() {
        let bars = bars(&[(1, [1.0, 2.0, 0.5, 1.5])]);
        assert_eq!(time_key(&bars), Ok(&[Timestamp(1)][..]), "the time key");
        let values = |name| f64_column(&bars, name).map(|column| column.iter().collect::<Vec<_>>());
        assert_eq!(values("close"), Ok(vec![1.5]), "an f64 column");
        assert_eq!(
            values("time"),
            Err(SeriesError::MissingColumn(String::from("time"))),
            "a column of another type"
        );
        assert_eq!(
            values("volume"),
            Err(SeriesError::MissingColumn(String::from("volume"))),
            "a column that isn't there"
        );
        let unkeyed = Dataset::new(
            vec![Column::new("close", ColumnValues::F64(vec![1.0]))],
            None,
        )
        .unwrap();
        assert_eq!(time_key(&unkeyed), Err(SeriesError::NoTimeKey), "no key");
        let counted = Dataset::new(
            vec![Column::new("n", ColumnValues::I64(vec![1]))],
            Some("n"),
        )
        .unwrap();
        assert_eq!(
            time_key(&counted),
            Err(SeriesError::NoTimeKey),
            "an i64 key"
        );
    }
}
