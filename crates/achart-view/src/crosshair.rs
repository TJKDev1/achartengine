//! The crosshair: the key under the cursor, and the row whose values legends and tooltips show
//! (DESIGN §4.1).

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::{Range, RangeInclusive};

use achart_core::{ColumnValues, Dataset, Timestamp};

use crate::format::{Locale, NumberFormat};
use crate::scale::TimeScale;
use crate::viewport::rows_between;

/// Where the crosshair is: a time and the visible row nearest to it.
///
/// Legends, tooltips and data windows read the crosshair's dataset with [`values`](Self::values)
/// and other datasets on the chart with [`values_as_of`](Self::values_as_of), so every number
/// comes from the same moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crosshair {
    /// The time the vertical line marks: the row's key with [`Snap::ToRow`], or the time under
    /// the cursor with [`Snap::Free`].
    pub time: Timestamp,
    /// The visible row nearest to the cursor, or `None` if no row is visible.
    ///
    /// It counts rows in the dataset the crosshair was made for. A change to the dataset can
    /// move the rows, as older rows added at the start do (`Graph::load_older`), so build the
    /// crosshair again after such a change. [`at_time`](Self::at_time) keeps it at the same time.
    pub row: Option<usize>,
    /// The key of [`row`](Self::row), which [`values_as_of`](Self::values_as_of) reads other
    /// datasets at. It differs from [`time`](Self::time) only with [`Snap::Free`]. It is `Some`
    /// exactly when `row` is, and a crosshair built by hand must keep the two in step.
    pub row_time: Option<Timestamp>,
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
        Some(Self::near(x, x.time_at(cursor), times, snap))
    }

    /// The crosshair for a cursor at time `cursor` instead of a pixel, as when another chart
    /// shares its cursor or a key moves the crosshair. Rows are chosen as in [`at`](Self::at).
    ///
    /// Returns `None` if `cursor` is outside `x`'s range, ends included.
    #[must_use]
    pub fn at_time(
        x: &TimeScale,
        cursor: Timestamp,
        times: &[Timestamp],
        snap: Snap,
    ) -> Option<Self> {
        if !domain(x).contains(&cursor) {
            return None;
        }
        Some(Self::near(x, cursor, times, snap))
    }

    /// The crosshair a chart shows at `time` when it follows the crosshair of another chart in
    /// its link group (ADR 0051), over this chart's dataset keyed by `times`.
    ///
    /// The row is the last visible one at or before `time`, the as-of rule of
    /// [`values_as_of`](Self::values_as_of), so a daily chart linked to an hourly one stays on
    /// the day that holds the hour instead of jumping to the next day after noon, and never
    /// shows a value from after `time`. With [`Snap::ToRow`] the line sits on that row's key,
    /// and with [`Snap::Free`] or without such a row it sits at `time`.
    ///
    /// Returns `None` if `time` is outside `x`'s range, ends included: this chart doesn't show
    /// that moment, so it draws no crosshair.
    #[must_use]
    pub fn linked(x: &TimeScale, time: Timestamp, times: &[Timestamp], snap: Snap) -> Option<Self> {
        if !domain(x).contains(&time) {
            return None;
        }
        let rows = visible_rows(x, times);
        let visible = times.get(rows.clone())?;
        let row = visible
            .partition_point(|&key| key <= time)
            .checked_sub(1)
            .map(|row| rows.start + row);
        let row_time = row.and_then(|row| times.get(row)).copied();
        let line = match (snap, row_time) {
            (Snap::ToRow, Some(key)) => key,
            (Snap::ToRow | Snap::Free, _) => time,
        };
        Some(Self {
            time: line,
            row,
            row_time,
        })
    }

    /// The value of each of `columns` in `dataset` at the crosshair's row, in the same order.
    ///
    /// `dataset` must be the one whose key the crosshair was built from. A value is `None` when
    /// there is no row, the column doesn't exist or has no number there (a string, bool or
    /// timestamp column), the row has no value, or the number is NaN or infinite, such as an
    /// indicator before it has enough rows. `i64` columns convert to `f64`, exact up to 2⁵³.
    #[must_use]
    pub fn values(&self, dataset: &Dataset, columns: &[&str]) -> Vec<Option<f64>> {
        values_at(dataset, self.row, columns)
    }

    /// The value of each of `columns` in another dataset on the same chart, such as an
    /// indicator on a higher timeframe, read at its last row at or before
    /// [`row_time`](Self::row_time).
    ///
    /// This is the as-of rule of the `Align` transform, so the crosshair never shows another
    /// dataset's value from after `row_time`. Among rows that share a key the last is read. The row may be off screen, since
    /// a daily value still holds at an hourly row later that day. Every value is `None` when the
    /// crosshair has no row, `dataset` has no timestamp key, or all its rows come after
    /// `row_time`. Otherwise a value is `None` for the same reasons as in
    /// [`values`](Self::values); a missing value is not replaced by an earlier row's.
    #[must_use]
    pub fn values_as_of(&self, dataset: &Dataset, columns: &[&str]) -> Vec<Option<f64>> {
        let row = self
            .row_time
            .and_then(|time| last_at_or_before(dataset, time));
        values_at(dataset, row, columns)
    }

    /// The [`values`](Self::values) of `columns` as text, each written in `locale` as its
    /// column's metadata says, with [`NumberFormat::of`]. A `None` value shows the locale's
    /// [`missing`](Locale::missing) text, and so do timestamp, string and bool columns, which
    /// have no number: `["—", "101.50"]` for the columns `["t", "close"]`.
    ///
    /// For the crosshair's time, call [`Locale::unambiguous_time`] with the display zone, so a
    /// time that clocks show twice carries its UTC offset.
    #[must_use]
    pub fn labels(&self, dataset: &Dataset, columns: &[&str], locale: &Locale) -> Vec<String> {
        labels_of(dataset, columns, &self.values(dataset, columns), locale)
    }

    /// The [`values_as_of`](Self::values_as_of) of `columns` in another dataset, written as in
    /// [`labels`](Self::labels).
    #[must_use]
    pub fn labels_as_of(
        &self,
        dataset: &Dataset,
        columns: &[&str],
        locale: &Locale,
    ) -> Vec<String> {
        labels_of(
            dataset,
            columns,
            &self.values_as_of(dataset, columns),
            locale,
        )
    }

    /// The crosshair for a cursor at `cursor_time`, already known to be on the plot.
    fn near(x: &TimeScale, cursor_time: Timestamp, times: &[Timestamp], snap: Snap) -> Self {
        let row = nearest_row(times, visible_rows(x, times), cursor_time);
        let row_time = row.and_then(|row| times.get(row)).copied();
        let time = match (snap, row_time) {
            (Snap::ToRow, Some(key)) => key,
            (Snap::ToRow | Snap::Free, _) => cursor_time,
        };
        Self {
            time,
            row,
            row_time,
        }
    }
}

/// The value of each of `columns` in `dataset` at `row`, as described on [`Crosshair::values`].
fn values_at(dataset: &Dataset, row: Option<usize>, columns: &[&str]) -> Vec<Option<f64>> {
    let mut out = Vec::with_capacity(columns.len());
    for &name in columns {
        let value = row.and_then(|row| {
            let column = dataset.column(name)?;
            column
                .is_valid(row)
                .then(|| number_at(&column.values, row))?
        });
        out.push(value);
    }
    out
}

/// `values` of `columns` in `dataset` as text, as described on [`Crosshair::labels`].
fn labels_of(
    dataset: &Dataset,
    columns: &[&str],
    values: &[Option<f64>],
    locale: &Locale,
) -> Vec<String> {
    let mut out = Vec::with_capacity(columns.len());
    for (&name, &value) in columns.iter().zip(values) {
        let format = dataset
            .column(name)
            .map_or_else(NumberFormat::default, |column| {
                NumberFormat::of(&column.meta)
            });
        out.push(locale.number(value, &format));
    }
    out
}

/// The last row of `dataset` whose timestamp key is at or before `time`, the rule `Align`'s
/// `last_at_or_before` also uses.
fn last_at_or_before(dataset: &Dataset, time: Timestamp) -> Option<usize> {
    let times = match &dataset.key()?.values {
        ColumnValues::Timestamp(times) => times,
        ColumnValues::F64(_)
        | ColumnValues::I64(_)
        | ColumnValues::Str(_)
        | ColumnValues::Bool(_) => return None,
    };
    times.partition_point(|&key| key <= time).checked_sub(1)
}

/// The times `x` shows, ends included. An axis can run right to left, so the ends are put in
/// order first.
fn domain(x: &TimeScale) -> RangeInclusive<Timestamp> {
    x.start().min(x.end())..=x.start().max(x.end())
}

/// The rows of `times` inside `x`'s range, ends included.
fn visible_rows(x: &TimeScale, times: &[Timestamp]) -> Range<usize> {
    let domain = domain(x);
    rows_between(times, *domain.start(), *domain.end())
}

/// The row in `rows` whose key is nearest `time`. Halfway between two keys it picks the earlier
/// key, and among rows that share the chosen key the last.
fn nearest_row(times: &[Timestamp], rows: Range<usize>, time: Timestamp) -> Option<usize> {
    let visible = times.get(rows.clone())?;
    // The first row after `time`; the row before it is the last one at or before `time`.
    let after = visible.partition_point(|&key| key <= time);
    let before_key = after.checked_sub(1).and_then(|row| visible.get(row));
    let after_key = visible.get(after);
    let dist = |key: &Timestamp| (i128::from(key.0) - i128::from(time.0)).abs();
    let nearest_key = match (before_key, after_key) {
        (Some(before), Some(next)) if dist(next) < dist(before) => next,
        (Some(before), _) => before,
        (None, Some(next)) => next,
        (None, None) => return None,
    };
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
    use crate::format::Locale;
    use crate::format::testing::german;
    use crate::scale::{Span, TimeScale};
    use achart_core::{
        Column, ColumnMeta, ColumnValues, Dataset, Precision, StrValues, Timestamp, Unit, Validity,
    };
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

    fn linked(keys: &[i64], time: i64, snap: Snap) -> Option<(i64, Option<usize>, Option<i64>)> {
        Crosshair::linked(&axis(), Timestamp(time), &times(keys), snap)
            .map(|hair| (hair.time.0, hair.row, hair.row_time.map(|key| key.0)))
    }

    #[test]
    fn a_linked_crosshair_takes_the_last_row_at_or_before_the_time() {
        // Daily rows at 0, 24, 48 and 72 hours, followed from an hourly chart.
        let keys = [-24, 0, 24, 48, 48, 72, 120];
        // (time, expected time, row and row time, case)
        let cases = [
            (36, (24, Some(2), Some(24)), "after noon stays on the day"),
            (24, (24, Some(2), Some(24)), "on a row"),
            (47, (24, Some(2), Some(24)), "just before the next row"),
            (
                48,
                (48, Some(4), Some(48)),
                "the last of two rows with one key",
            ),
            (100, (72, Some(5), Some(72)), "past the last visible row"),
            (
                0,
                (0, Some(1), Some(0)),
                "the first visible row, at the edge",
            ),
        ];
        for (time, expected, case) in cases {
            assert_eq!(linked(&keys, time, Snap::ToRow), Some(expected), "{case}");
        }
    }

    #[test]
    fn a_linked_crosshair_without_a_row_sits_at_the_time() {
        let cases = [
            (&[][..], 40, "no rows"),
            (&[50, 60][..], 40, "only rows after the time"),
            (&[-5, 105][..], 40, "rows only off screen"),
        ];
        for (keys, time, case) in cases {
            assert_eq!(
                linked(keys, time, Snap::ToRow),
                Some((time, None, None)),
                "{case}"
            );
        }
    }

    #[test]
    fn a_free_linked_crosshair_keeps_the_time() {
        assert_eq!(
            linked(&[10, 20], 17, Snap::Free),
            Some((17, Some(0), Some(10))),
            "the row is still as of the time"
        );
    }

    #[test]
    fn a_linked_crosshair_outside_the_range_is_none() {
        for (time, case) in [(-1, "before"), (101, "after")] {
            assert_eq!(linked(&[10], time, Snap::ToRow), None, "{case}");
        }
        assert_eq!(
            linked(&[100], 100, Snap::ToRow),
            Some((100, Some(0), Some(100))),
            "the end is inside"
        );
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
                row_time: Some(Timestamp(10)),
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

    fn values_on_row(row: Option<usize>, columns: &[&str]) -> Vec<Option<f64>> {
        let hair = Crosshair {
            time: Timestamp(0),
            row,
            row_time: None,
        };
        hair.values(&dataset(), columns)
    }

    #[test]
    fn values_are_read_at_the_row() {
        assert_eq!(
            values_on_row(Some(0), &["volume", "close", "volume"]),
            vec![Some(7.0), Some(1.5), Some(7.0)],
            "in the order asked, repeats allowed"
        );
        assert_eq!(
            values_on_row(Some(2), &["volume"]),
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
            assert_eq!(values_on_row(row, &[column]), vec![None], "{case}");
        }
        assert!(values_on_row(Some(0), &[]).is_empty(), "no columns asked");
    }

    #[test]
    fn row_time_is_the_rows_key() {
        let keys = times(&[10, 20]);
        for (snap, cursor, expected, case) in [
            (Snap::ToRow, 13.0, Some(10), "snapped"),
            (Snap::Free, 17.0, Some(20), "free, nearer 20"),
        ] {
            let hair = Crosshair::at(&axis(), cursor, &keys, snap).unwrap();
            assert_eq!(hair.row_time.map(|time| time.0), expected, "{case}");
        }
        let empty = Crosshair::at(&axis(), 40.0, &[], Snap::Free).unwrap();
        assert_eq!(empty.row_time, None, "no row");
    }

    #[test]
    fn a_cursor_time_picks_rows_like_a_pixel() {
        let keys = times(&[-10, 10, 20, 30, 30, 50, 110]);
        for cursor in [0_i32, 12, 15, 18, 27, 30, 100] {
            for snap in [Snap::ToRow, Snap::Free] {
                assert_eq!(
                    Crosshair::at_time(&axis(), Timestamp(i64::from(cursor)), &keys, snap),
                    Crosshair::at(&axis(), f64::from(cursor), &keys, snap),
                    "cursor {cursor}, {snap:?}"
                );
            }
        }
        let free = Crosshair::at_time(&axis(), Timestamp(13), &keys, Snap::Free).unwrap();
        assert_eq!(free.time, Timestamp(13), "free follows the cursor time");
    }

    #[test]
    fn no_crosshair_at_a_time_off_the_axis() {
        let keys = times(&[10, 20]);
        let reversed = TimeScale::new(Timestamp(100), Timestamp(0), Span::new(0.0, 100.0)).unwrap();
        for x in [axis(), reversed] {
            for (cursor, on_axis) in [(-1, false), (0, true), (100, true), (101, false)] {
                assert_eq!(
                    Crosshair::at_time(&x, Timestamp(cursor), &keys, Snap::ToRow).is_some(),
                    on_axis,
                    "cursor {cursor} on {x:?}"
                );
            }
        }
    }

    /// Another dataset on the chart, keyed by 5, 15, 15 and 40, with `close` missing at 40.
    fn other() -> Dataset {
        Dataset::new(
            vec![
                Column::new("t", ColumnValues::Timestamp(times(&[5, 15, 15, 40]))),
                Column::with_validity(
                    "close",
                    ColumnValues::F64(vec![1.0, 2.0, 3.0, 4.0]),
                    Validity::from_bools([true, true, true, false]),
                ),
            ],
            Some("t"),
        )
        .unwrap()
    }

    fn as_of(row_time: Option<i64>, dataset: &Dataset) -> Vec<Option<f64>> {
        let hair = Crosshair {
            // A time that differs from the row's, as with `Snap::Free`, to show it is unused.
            time: Timestamp(1_000),
            row: Some(0),
            row_time: row_time.map(Timestamp),
        };
        hair.values_as_of(dataset, &["close", "nothing"])
    }

    #[test]
    fn other_datasets_are_read_at_their_last_row_at_or_before() {
        // (row time, close, case)
        let cases = [
            (Some(4), None, "before every row"),
            (Some(5), Some(1.0), "on a row"),
            (Some(14), Some(1.0), "between rows takes the earlier"),
            (Some(15), Some(3.0), "the last of two rows with one key"),
            (Some(39), Some(3.0), "just before the next row"),
            (Some(40), None, "a missing value stays missing"),
            (Some(500), None, "after the last row, which is missing"),
            (None, None, "no row"),
        ];
        for (row_time, close, case) in cases {
            assert_eq!(as_of(row_time, &other()), vec![close, None], "{case}");
        }
    }

    #[test]
    fn other_datasets_need_a_time_key() {
        let close = || Column::new("close", ColumnValues::F64(vec![1.0]));
        let unkeyed = Dataset::new(vec![close()], None).unwrap();
        let by_number = Dataset::new(
            vec![Column::new("t", ColumnValues::F64(vec![5.0])), close()],
            Some("t"),
        )
        .unwrap();
        for (dataset, case) in [(unkeyed, "no key"), (by_number, "an f64 key")] {
            assert_eq!(as_of(Some(10), &dataset), vec![None, None], "{case}");
        }
    }

    #[test]
    fn labels_follow_each_columns_metadata() {
        let price = ColumnMeta {
            precision: Precision::Step(0.25),
            ..ColumnMeta::default()
        };
        let rsi = ColumnMeta {
            precision: Precision::Decimals(1),
            unit: Unit::Percent,
            ..ColumnMeta::default()
        };
        let dataset = Dataset::new(
            vec![
                Column::new("t", ColumnValues::Timestamp(times(&[10, 20]))),
                Column::new("close", ColumnValues::F64(vec![1234.5, 2.0])).with_meta(price),
                Column::with_validity(
                    "rsi",
                    ColumnValues::F64(vec![55.55, 60.0]),
                    Validity::from_bools([true, false]),
                )
                .with_meta(rsi),
                Column::new("volume", ColumnValues::I64(vec![1_500_000, 7])),
            ],
            Some("t"),
        )
        .unwrap();
        let hair = Crosshair {
            time: Timestamp(10),
            row: Some(0),
            row_time: Some(Timestamp(10)),
        };
        let columns = ["t", "close", "rsi", "volume", "nothing"];
        assert_eq!(
            hair.labels(&dataset, &columns, &Locale::default()),
            ["—", "1,234.50", "55.5%", "1,500,000", "—"],
            "US English"
        );
        assert_eq!(
            hair.labels(&dataset, &columns, &german()),
            ["k. A.", "1.234,50", "55,5\u{a0}%", "1.500.000", "k. A."],
            "German"
        );
        let later = Crosshair {
            row: Some(1),
            row_time: Some(Timestamp(25)),
            ..hair
        };
        assert_eq!(
            later.labels(&dataset, &["close", "rsi"], &Locale::default()),
            ["2.00", "—"],
            "a missing value"
        );
        assert_eq!(
            later.labels_as_of(&other(), &["close", "nothing"], &german()),
            ["3", "k. A."],
            "another dataset, read as of row 20"
        );
    }
}
