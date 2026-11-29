//! What both series need from a dataset: its time key, its `f64` columns, the rows in view, and
//! pixel positions as `f32`.

use ace_core::{ColumnValues, Dataset, TimeScale, Timestamp};
use alloc::string::String;
use core::ops::Range;

use crate::SeriesError;

/// The time key of `dataset`.
pub(crate) fn times(dataset: &Dataset) -> Result<&[Timestamp], SeriesError> {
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
pub(crate) fn f64_column<'a>(dataset: &'a Dataset, name: &str) -> Result<&'a [f64], SeriesError> {
    match dataset.column(name).map(|column| &column.values) {
        Some(ColumnValues::F64(values)) => Ok(values),
        Some(
            ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
        )
        | None => Err(SeriesError::MissingColumn(String::from(name))),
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

/// A pixel position as the `f32` that draw commands take.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions are far inside f32's range, and rounding to f32 is the point"
)]
pub(crate) const fn pixel(position: f64) -> f32 {
    position as f32
}

#[cfg(test)]
mod tests {
    use super::{f64_column, times, visible};
    use crate::SeriesError;
    use crate::test_support::{bars, time_scale};
    use ace_core::{Column, ColumnValues, Dataset, Timestamp};
    use alloc::string::String;
    use alloc::vec;

    #[test]
    fn visible_rows_reach_one_past_each_edge() {
        let times: vec::Vec<Timestamp> = [10, 20, 30, 40, 50].map(Timestamp).to_vec();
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
    fn columns_are_found_by_type() {
        let bars = bars(&[(1, [1.0, 2.0, 0.5, 1.5])]);
        assert_eq!(times(&bars), Ok(&[Timestamp(1)][..]), "the time key");
        assert_eq!(f64_column(&bars, "close"), Ok(&[1.5][..]), "an f64 column");
        assert_eq!(
            f64_column(&bars, "time"),
            Err(SeriesError::MissingColumn(String::from("time"))),
            "a column of another type"
        );
        assert_eq!(
            f64_column(&bars, "volume"),
            Err(SeriesError::MissingColumn(String::from("volume"))),
            "a column that isn't there"
        );
        let unkeyed = Dataset::new(
            vec![Column::new("close", ColumnValues::F64(vec![1.0]))],
            None,
        )
        .unwrap();
        assert_eq!(times(&unkeyed), Err(SeriesError::NoTimeKey), "no key");
        let counted = Dataset::new(
            vec![Column::new("n", ColumnValues::I64(vec![1]))],
            Some("n"),
        )
        .unwrap();
        assert_eq!(times(&counted), Err(SeriesError::NoTimeKey), "an i64 key");
    }
}
