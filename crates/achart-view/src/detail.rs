//! Level of detail: how a series draws more rows than the view has pixel columns (DESIGN §5).
//!
//! Zoomed out on years of minute bars, a chart holds millions of rows and a few thousand pixel
//! columns. [`pixel_columns`] groups the visible rows by the column they fall in, and a series
//! draws a bounded number of marks per group: a line keeps each group's [`Extremes`], and bars
//! merge into one bar per group. The groups depend only on the times and the scale, so the same
//! data in the same view always draws the same marks.

use achart_core::Timestamp;
use core::ops::Range;

use crate::TimeScale;

/// Groups the rows in `rows` of `times` by the pixel column of `x` they fall in, in row order.
///
/// A column is a run of time as long as one pixel of `x`, rounded up to a whole nanosecond,
/// counted from the Unix epoch. Counting from a fixed time keeps the groups the same while the
/// view pans, so a spike doesn't flicker between columns. A column can hold no rows, one row or
/// many. `times` must be ascending, as a dataset's key always is, and rows past its end are
/// ignored. A scale with no pixel width puts every row from the epoch on in one column.
#[must_use]
pub fn pixel_columns<'a>(
    times: &'a [Timestamp],
    rows: Range<usize>,
    x: &TimeScale,
) -> PixelColumns<'a> {
    let (column_nanos, width) = column_size(x);
    PixelColumns {
        rest: times
            .get(rows.start..rows.end.min(times.len()))
            .unwrap_or_default(),
        first_row: rows.start,
        column_nanos,
        width,
    }
}

/// The groups of rows [`pixel_columns`] makes: one range of rows per pixel column that has any.
#[derive(Clone, Debug)]
pub struct PixelColumns<'a> {
    // The times of the rows not yet grouped.
    rest: &'a [Timestamp],
    // The row number of `rest`'s first time.
    first_row: usize,
    // Invariant: at least 1.
    column_nanos: i128,
    // Invariant: not negative.
    width: f64,
}

impl PixelColumns<'_> {
    /// The width of a column in pixels: one pixel, a little more when a pixel isn't a whole
    /// number of nanoseconds, or a nanosecond's worth when a pixel spans less than one.
    #[must_use]
    pub fn width(&self) -> f64 {
        self.width
    }
}

impl Iterator for PixelColumns<'_> {
    type Item = Range<usize>;

    fn next(&mut self) -> Option<Range<usize>> {
        let first = i128::from(self.rest.first()?.0);
        // Searching for the column's end instead of testing each row keeps the cost per column
        // instead of per row: a million rows in 2,000 columns take 2,000 searches.
        let column = first.div_euclid(self.column_nanos);
        let next_column = column.saturating_add(1).saturating_mul(self.column_nanos);
        // A column holds at least its first row. Moving on through `rest` by slicing, not by
        // adding to a row number, means the loop always ends.
        let len = self
            .rest
            .partition_point(|time| i128::from(time.0) < next_column)
            .max(1);
        self.rest = self.rest.get(len..).unwrap_or_default();
        let start = self.first_row;
        self.first_row = start.saturating_add(len);
        Some(start..self.first_row)
    }
}

/// The nanoseconds one pixel of `x` spans, rounded up and at least 1, and how many pixels
/// that many nanoseconds cover.
#[expect(
    clippy::cast_precision_loss,
    reason = "durations of up to 2^64 ns round to the nearest f64, far finer than a pixel"
)]
fn column_size(x: &TimeScale) -> (i128, f64) {
    let domain = (i128::from(x.end().0) - i128::from(x.start().0)).unsigned_abs() as f64;
    let pixels = x.pixels().max() - x.pixels().min();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the cast saturates, so a scale without width gives one column for every row"
    )]
    let nanos = (libm::ceil(domain / pixels) as i128).max(1);
    (nanos, nanos as f64 / domain * pixels)
}

/// The rows a line keeps from one pixel column so its spikes stay visible: the first and last,
/// and those with the lowest and highest values.
///
/// Drawn in row order, these four points cover the same pixels as every row of the column,
/// because the line between them sweeps from the lowest value to the highest inside the column.
/// A column of a million rows draws as at most four points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extremes {
    first: usize,
    last: usize,
    low: (usize, f64),
    high: (usize, f64),
}

impl Extremes {
    /// Starts with `row`, which holds `value`. `value` must not be NaN.
    #[must_use]
    pub const fn new(row: usize, value: f64) -> Self {
        Self {
            first: row,
            last: row,
            low: (row, value),
            high: (row, value),
        }
    }

    /// Adds `row`, which holds `value` and comes after every row added so far. `value` must not
    /// be NaN. Of rows that tie for the lowest or highest value, the first is kept.
    pub const fn add(&mut self, row: usize, value: f64) {
        self.last = row;
        if value < self.low.1 {
            self.low = (row, value);
        }
        if value > self.high.1 {
            self.high = (row, value);
        }
    }

    /// The rows kept, ascending and each once: between one and four of them.
    pub fn rows(&self) -> impl Iterator<Item = usize> + use<> {
        let mut rows = [self.first, self.low.0, self.high.0, self.last];
        rows.sort_unstable();
        let mut previous = None;
        rows.into_iter()
            .filter(move |&row| previous.replace(row) != Some(row))
    }
}

#[cfg(test)]
mod tests {
    use super::{Extremes, pixel_columns};
    use crate::{Span, TimeScale};
    use achart_core::Timestamp;
    use alloc::vec::Vec;
    use core::ops::Range;

    fn scale(start: i64, end: i64, left: f64, right: f64) -> TimeScale {
        TimeScale::new(Timestamp(start), Timestamp(end), Span::new(left, right)).unwrap()
    }

    /// The first and last-plus-one row of each group.
    fn groups(times: &[i64], rows: Range<usize>, x: &TimeScale) -> Vec<(usize, usize)> {
        let times: Vec<Timestamp> = times.iter().copied().map(Timestamp).collect();
        pixel_columns(&times, rows, x)
            .map(|group| (group.start, group.end))
            .collect()
    }

    #[test]
    fn rows_group_by_pixel_column() {
        // 10 ns per pixel in every case, so columns hold times 0 to 9, 10 to 19 and so on.
        let times = [0, 3, 9, 10, 25, 29, 30, 31, 32, 60];
        let cases = [
            (scale(0, 100, 0.0, 10.0), "left to right"),
            (scale(0, 100, 10.0, 0.0), "a reversed pixel span"),
            (scale(1_005, 1_105, 3.0, 13.0), "panned by half a pixel"),
            (scale(0, 95, 0.0, 10.0), "9.5 ns per pixel rounds up to 10"),
        ];
        for (x, case) in cases {
            assert_eq!(
                groups(&times, 0..10, &x),
                [(0, 3), (3, 4), (4, 6), (6, 9), (9, 10)],
                "{case}"
            );
        }
    }

    #[test]
    fn only_the_given_rows_are_grouped() {
        let x = scale(0, 100, 0.0, 10.0);
        let times = [0, 1, 2, 15, 16];
        assert_eq!(groups(&times, 1..4, &x), [(1, 3), (3, 4)], "rows 1 to 3");
        assert_eq!(groups(&times, 3..9, &x), [(3, 5)], "rows past the end");
        assert_eq!(groups(&times, 2..2, &x), [], "no rows");
        assert_eq!(groups(&times, 7..9, &x), [], "only rows past the end");
        assert_eq!(groups(&[], 0..1, &x), [], "no times");
    }

    #[test]
    fn columns_count_from_the_epoch() {
        let x = scale(0, 100, 0.0, 10.0);
        assert_eq!(
            groups(&[-11, -10, -1, 0, 9], 0..5, &x),
            [(0, 1), (1, 3), (3, 5)],
            "times before the epoch round down to their column too"
        );
    }

    #[test]
    fn a_scale_without_width_makes_one_column() {
        let flat = scale(0, 100, 5.0, 5.0);
        assert_eq!(
            groups(&[0, 50, 100, 1_000_000], 0..4, &flat),
            [(0, 4)],
            "every row from the epoch on"
        );
        let wide = scale(0, 1, 0.0, 1_000.0);
        assert_eq!(
            groups(&[0, 1, 2], 0..3, &wide),
            [(0, 1), (1, 2), (2, 3)],
            "a nanosecond is the shortest column"
        );
    }

    #[test]
    fn a_column_is_about_a_pixel_wide() {
        let cases = [
            (scale(0, 100, 0.0, 10.0), 1.0, "10 ns per pixel"),
            (scale(0, 100, 10.0, 0.0), 1.0, "a reversed pixel span"),
            (scale(0, 80, 0.0, 10.0), 1.0, "8 ns per pixel"),
            (
                scale(0, 3, 0.0, 2.0),
                4.0 / 3.0,
                "1.5 ns per pixel rounds up to 2",
            ),
            (
                scale(0, 1, 0.0, 1_000.0),
                1_000.0,
                "a nanosecond spans 1,000 pixels",
            ),
            (scale(0, 100, 5.0, 5.0), 0.0, "no pixels"),
        ];
        for (x, expected, case) in cases {
            let width = pixel_columns(&[], 0..0, &x).width();
            assert!((width - expected).abs() < 1e-12, "{case}: {width}");
        }
    }

    #[test]
    fn extremes_keep_first_last_low_and_high_in_order() {
        let cases: [(&[f64], &[usize], &str); 6] = [
            (&[5.0], &[0], "one row"),
            (&[5.0, 6.0], &[0, 1], "two rows"),
            (
                &[5.0, 9.0, 1.0, 7.0, 6.0],
                &[0, 1, 2, 4],
                "a spike each way",
            ),
            (&[5.0, 1.0, 9.0, 6.0], &[0, 1, 2, 3], "low before high"),
            (&[5.0, 5.0, 5.0], &[0, 2], "a flat column"),
            (
                &[1.0, 3.0, 9.0, 9.0, 1.0, 2.0],
                &[0, 2, 5],
                "ties keep the first",
            ),
        ];
        for (values, expected, case) in cases {
            let mut values = values.iter().copied().enumerate();
            let (row, value) = values.next().unwrap();
            let mut extremes = Extremes::new(row, value);
            for (row, value) in values {
                extremes.add(row, value);
            }
            assert_eq!(extremes.rows().collect::<Vec<_>>(), expected, "{case}");
        }
    }
}
