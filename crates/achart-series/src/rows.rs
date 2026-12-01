//! Reading a dataset for a series: its time key, its `f64` columns and the rows in view.

use achart_core::{Column, ColumnValues, Dataset, StrValues, Timestamp};
use achart_view::TimeScale;
use alloc::string::String;
use core::ops::Range;

use crate::SeriesError;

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

/// The width of a bar drawn at each row of `rows`: `fraction` of the smallest gap between
/// neighbouring rows, and at least one pixel. A `fraction` outside 0 to 1 is clamped to that
/// range.
///
/// One pair of rows much closer than the rest narrows every bar. With fewer than two distinct
/// times in `rows`, the gap is the width of the whole time scale.
pub(crate) fn bar_width(
    times: &[Timestamp],
    rows: Range<usize>,
    x: &TimeScale,
    fraction: f32,
) -> f32 {
    let in_rows = times.iter().take(rows.end).skip(rows.start);
    (spacing(in_rows, x) * fraction.clamp(0.0, 1.0)).max(1.0)
}

/// The smallest distance in pixels between neighbouring bars in `times`, ignoring bars that
/// share a time. With fewer than two distinct times it is the width of the whole scale.
fn spacing<'a>(times: impl Iterator<Item = &'a Timestamp> + Clone, x: &TimeScale) -> f32 {
    times
        .clone()
        .zip(times.skip(1))
        .filter(|(a, b)| a != b)
        .map(|(&a, &b)| to_f32((x.pixel_of(b) - x.pixel_of(a)).abs()))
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
