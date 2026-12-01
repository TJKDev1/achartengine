//! The crosshair: the key under the cursor, and the row whose values legends and tooltips show
//! (DESIGN §4.1).

use alloc::vec::Vec;
use core::ops::Range;

use achart_core::{ColumnValues, Dataset, Timestamp};

use crate::scale::TimeScale;
use crate::viewport::rows_between;

/// Where the crosshair is: a time and the visible row nearest to it.
///
/// Every legend, tooltip and data window reads its numbers from [`values`](Self::values), so
/// they all show the same row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crosshair {
    /// The time the vertical line marks: the row's key with [`Snap::ToRow`], or the time under
    /// the cursor with [`Snap::Free`].
    pub time: Timestamp,
    /// The visible row nearest to the cursor, or `None` if no row is visible.
    pub row: Option<usize>,
}

/// Whether the crosshair's line jumps to the nearest row or follows the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snap {
    /// The line sits on the nearest row's key, as on most bar charts.
    ToRow,
    /// The line follows the cursor. The values still come from the nearest row.
    Free,
}

impl Crosshair {
    /// The crosshair for a cursor at pixel `cursor` on the x axis `x`, over a dataset keyed by
    /// `times`, which must be ascending as a dataset's key always is.
    ///
    /// The nearest row is chosen among the rows inside `x`'s range, so the crosshair never
    /// points at a row off screen. Halfway between two rows it picks the earlier one, and among
    /// rows that share a key the last, which is the latest value at that time. With no visible
    /// rows the line follows the cursor even with [`Snap::ToRow`]. The cursor's time is rounded
    /// to a whole nanosecond before distances are compared, so a tie is decided after rounding.
    ///
    /// The y position isn't here: the y scale's `value_at` gives it.
    ///
    /// Returns `None` if `cursor` is NaN or outside `x`'s pixel span, as when the cursor is
    /// over an axis.
    #[must_use]
    pub fn at(x: &TimeScale, cursor: f64, times: &[Timestamp], snap: Snap) -> Option<Self> {
        let pixels = x.pixels();
        // `contains` is false for NaN.
        if !(pixels.min()..=pixels.max()).contains(&cursor) {
            return None;
        }
        let cursor_time = x.time_at(cursor);
        let row = nearest_row(times, visible_rows(x, times), cursor_time);
        let time = match (snap, row.and_then(|row| times.get(row))) {
            (Snap::ToRow, Some(&key)) => key,
            (Snap::ToRow | Snap::Free, _) => cursor_time,
        };
        Some(Self { time, row })
    }

    /// The value of each of `columns` in `dataset` at the crosshair's row, in the same order.
    ///
    /// `dataset` must be the one whose key the crosshair was built from. A value is `None` when
    /// there is no row, the column doesn't exist or has no number there (a string, bool or
    /// timestamp column), the row has no value, or the number is NaN or infinite, such as an
    /// indicator before it has enough rows. `i64` columns convert to `f64`, exact up to 2⁵³.
    #[must_use]
    pub fn values(&self, dataset: &Dataset, columns: &[&str]) -> Vec<Option<f64>> {
        columns
            .iter()
            .map(|&name| {
                let column = dataset.column(name)?;
                let row = self.row?;
                if !column.is_valid(row) {
                    return None;
                }
                number_at(&column.values, row)
            })
            .collect()
    }
}

/// The rows of `times` inside `x`'s range, ends included. An axis can run right to left, so
/// the range's ends are put in order first.
fn visible_rows(x: &TimeScale, times: &[Timestamp]) -> Range<usize> {
    rows_between(times, x.start().min(x.end()), x.start().max(x.end()))
}

/// The row in `rows` whose key is nearest `time`. Halfway between two keys it picks the earlier
/// key, and among rows that share the chosen key the last.
fn nearest_row(times: &[Timestamp], rows: Range<usize>, time: Timestamp) -> Option<usize> {
    let visible = times.get(rows.clone())?;
    // The first row after `time`; the row before it is the last one at or before `time`.
    let after = visible.partition_point(|&key| key <= time);
    // `min_by_key` keeps the first of equal distances, so a tie goes to the earlier key.
    let nearest_key = [after.checked_sub(1), Some(after)]
        .into_iter()
        .flatten()
        .filter_map(|row| visible.get(row))
        .min_by_key(|key| (i128::from(key.0) - i128::from(time.0)).abs())?;
    let last_with_key = visible
        .partition_point(|key| key <= nearest_key)
        .checked_sub(1)?;
    Some(rows.start + last_with_key)
}

/// The value at `row` as a finite `f64`, if the column holds numbers.
#[expect(
    clippy::cast_precision_loss,
    reason = "documented on `Crosshair::values`: exact up to 2^53"
)]
fn number_at(values: &ColumnValues, row: usize) -> Option<f64> {
    let number = match values {
        ColumnValues::F64(values) => *values.get(row)?,
        ColumnValues::I64(values) => *values.get(row)? as f64,
        ColumnValues::Timestamp(_) | ColumnValues::Str(_) | ColumnValues::Bool(_) => return None,
    };
    number.is_finite().then_some(number)
}

#[cfg(test)]
mod tests {
    use super::{Crosshair, Snap};
    use crate::scale::{Span, TimeScale};
    use achart_core::{Column, ColumnValues, Dataset, StrValues, Timestamp, Validity};
    use alloc::vec;
    use alloc::vec::Vec;

    /// Times 0 to 100 on pixels 0 to 100, so a pixel is a nanosecond.
    fn axis() -> TimeScale {
        TimeScale::new(Timestamp(0), Timestamp(100), Span::new(0.0, 100.0)).unwrap()
    }

    fn times(keys: &[i64]) -> Vec<Timestamp> {
        keys.iter().copied().map(Timestamp).collect()
    }

    fn at(keys: &[i64], cursor: f64, snap: Snap) -> Option<(i64, Option<usize>)> {
        Crosshair::at(&axis(), cursor, &times(keys), snap).map(|hair| (hair.time.0, hair.row))
    }

    #[test]
    fn snaps_to_the_nearest_visible_row() {
        let keys = [-10, 10, 20, 30, 30, 50, 110];
        // (cursor, expected time and row, case)
        let cases = [
            (12.0, (10, Some(1)), "nearer the row before"),
            (18.0, (20, Some(2)), "nearer the row after"),
            (15.0, (10, Some(1)), "halfway picks the earlier row"),
            (14.6, (10, Some(1)), "the cursor time rounds to 15 first"),
            (20.0, (20, Some(2)), "on a row"),
            (27.0, (30, Some(4)), "just before shared keys"),
            (30.0, (30, Some(4)), "the last of two rows with one key"),
            (31.0, (30, Some(4)), "just after shared keys"),
            (0.0, (10, Some(1)), "before the first visible row"),
            (100.0, (50, Some(5)), "after the last visible row"),
        ];
        for (cursor, expected, case) in cases {
            assert_eq!(at(&keys, cursor, Snap::ToRow), Some(expected), "{case}");
        }
    }

    #[test]
    fn free_follows_the_cursor_but_keeps_the_row() {
        let keys = [10, 20];
        assert_eq!(
            at(&keys, 13.0, Snap::Free),
            Some((13, Some(0))),
            "nearer 10"
        );
        assert_eq!(
            at(&keys, 17.0, Snap::Free),
            Some((17, Some(1))),
            "nearer 20"
        );
    }

    #[test]
    fn without_visible_rows_the_line_follows_the_cursor() {
        for (keys, case) in [
            (&[][..], "no rows"),
            (&[-5, 105][..], "rows only off screen"),
        ] {
            assert_eq!(at(keys, 40.0, Snap::ToRow), Some((40, None)), "{case}");
        }
    }

    #[test]
    fn rows_on_the_edges_are_visible() {
        assert_eq!(at(&[0], 60.0, Snap::ToRow), Some((0, Some(0))), "start");
        assert_eq!(at(&[100], 40.0, Snap::ToRow), Some((100, Some(0))), "end");
    }

    #[test]
    fn a_reversed_axis_works_the_same() {
        let x = TimeScale::new(Timestamp(100), Timestamp(0), Span::new(100.0, 0.0)).unwrap();
        let hair = Crosshair::at(&x, 12.0, &times(&[-10, 10, 20, 110]), Snap::ToRow);
        assert_eq!(
            hair,
            Some(Crosshair {
                time: Timestamp(10),
                row: Some(1),
            }),
            "a domain from late to early"
        );
    }

    #[test]
    fn no_crosshair_off_the_plot() {
        let keys = [10, 20];
        for cursor in [-0.5, 100.5, f64::NAN, f64::INFINITY] {
            assert_eq!(at(&keys, cursor, Snap::ToRow), None, "cursor {cursor}");
        }
        let flipped = TimeScale::new(Timestamp(0), Timestamp(100), Span::new(100.0, 0.0)).unwrap();
        assert!(
            Crosshair::at(&flipped, 0.0, &times(&keys), Snap::ToRow).is_some(),
            "a pixel span that runs downward still contains its ends"
        );
    }

    fn dataset() -> Dataset {
        Dataset::new(
            vec![
                Column::new("t", ColumnValues::Timestamp(times(&[10, 20, 30]))),
                Column::new(
                    "close",
                    ColumnValues::F64(vec![1.5, f64::NAN, f64::INFINITY]),
                ),
                Column::with_validity(
                    "volume",
                    ColumnValues::I64(vec![7, 8, 9]),
                    Validity::from_bools([true, false, true]),
                ),
                Column::new("up", ColumnValues::Bool(vec![true, false, true])),
                Column::new(
                    "side",
                    ColumnValues::Str(StrValues::from_strs(["a", "b", "c"]).unwrap()),
                ),
            ],
            Some("t"),
        )
        .unwrap()
    }

    fn values_at(row: Option<usize>, columns: &[&str]) -> Vec<Option<f64>> {
        let hair = Crosshair {
            time: Timestamp(0),
            row,
        };
        hair.values(&dataset(), columns)
    }

    #[test]
    fn values_are_read_at_the_row() {
        assert_eq!(
            values_at(Some(0), &["volume", "close", "volume"]),
            vec![Some(7.0), Some(1.5), Some(7.0)],
            "in the order asked, repeats allowed"
        );
        assert_eq!(
            values_at(Some(2), &["volume"]),
            vec![Some(9.0)],
            "another row"
        );
    }

    #[test]
    fn values_that_are_not_numbers_are_none() {
        let cases = [
            (Some(1), "close", "NaN"),
            (Some(2), "close", "infinite"),
            (Some(0), "t", "a timestamp column"),
            (Some(0), "up", "a bool column"),
            (Some(0), "side", "a string column"),
            (Some(0), "missing", "no such column"),
            (Some(1), "volume", "a missing value, whose placeholder is 8"),
            (Some(3), "volume", "past the last row"),
            (None, "volume", "no row"),
        ];
        for (row, column, case) in cases {
            assert_eq!(values_at(row, &[column]), vec![None], "{case}");
        }
        assert!(values_at(Some(0), &[]).is_empty(), "no columns asked");
    }
}
