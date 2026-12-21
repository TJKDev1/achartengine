//! Level of detail: how a series draws more rows than the view has pixel columns (DESIGN §5).
//!
//! Zoomed out on years of minute bars, a chart holds millions of rows and a few thousand pixel
//! columns. [`pixel_columns`] groups the visible rows by the column they fall in, and a series
//! draws a bounded number of marks per group: a line keeps each group's [`Extremes`], and bars
//! merge into one bar per group. The groups depend only on the times and the scale, so the same
//! data in the same view always draws the same marks.

use achart_core::Timestamp;
use core::ops::Range;

use crate::{Sessions, XScale};

/// Groups the rows in `rows` of `times` by the pixel column of `x` they fall in, in row order.
///
/// A column is a run of time as long as one pixel of `x`, rounded up to a whole nanosecond,
/// counted from the Unix epoch. Counting from a fixed time keeps the groups the same while the
/// view pans, so a spike doesn't flicker between columns. A column can hold no rows, one row or
/// many. `times` must be ascending, as a dataset's key always is, and rows past its end are
/// ignored. A scale with no pixel width puts every row from the epoch on in one column.
///
/// On a session-time scale, time is session time: a column is a pixel's worth of open time,
/// counted from session time 0, so closed periods hold no columns. Session times come from the
/// scale's sessions, whose origin keeps them the same however the host cut them (ADR 0065), so
/// a native series and its plugin build group the same rows from the same frame. The groups
/// hold still only while session time does: the host keeps one origin for a chart's life, and
/// when older history loads it extends the sessions with
/// [`Sessions::with_origin`](crate::Sessions::with_origin) rather than starting them again.
#[must_use]
pub fn pixel_columns<'a>(
    times: &'a [Timestamp],
    rows: Range<usize>,
    x: &'a XScale,
) -> PixelColumns<'a> {
    let sessions = match x {
        XScale::Time(_) => None,
        XScale::Session(scale) => Some(scale.sessions()),
    };
    let domain = (counted(sessions, x.end()) - counted(sessions, x.start())).unsigned_abs();
    let (column_nanos, width) = column_size(domain, x.pixels().max() - x.pixels().min());
    PixelColumns {
        rest: times
            .get(rows.start..rows.end.min(times.len()))
            .unwrap_or_default(),
        first_row: rows.start,
        sessions,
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
    // The sessions of a session-time scale, whose session times the columns count.
    sessions: Option<&'a Sessions>,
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
        let first = counted(self.sessions, *self.rest.first()?);
        // Searching for the column's end instead of testing each row keeps the cost per column
        // instead of per row: a million rows in 2,000 columns take 2,000 searches.
        let next_column = next_column_start(first, self.column_nanos);
        let len = match self.sessions {
            None => match i64::try_from(next_column) {
                Ok(limit) => galloping_partition_point(self.rest, |time| time.0 < limit).max(1),
                Err(_) => self.rest.len(),
            },
            Some(sessions) => self
                .rest
                .partition_point(|&time| sessions.session_nanos(time) < next_column)
                .max(1),
        };
        // A column holds at least its first row. Moving on through `rest` by slicing, not by
        // adding to a row number, means the loop always ends.
        self.rest = self.rest.get(len..).unwrap_or_default();
        let start = self.first_row;
        self.first_row = start.saturating_add(len);
        Some(start..self.first_row)
    }
}

/// Start of the pixel column after the one holding `first`, using 64-bit division when both
/// values fit in an `i64`.
fn next_column_start(first: i128, column_nanos: i128) -> i128 {
    if let (Ok(t), Ok(step)) = (i64::try_from(first), i64::try_from(column_nanos)) {
        // The distance is in 1..=step, but the boundary can exceed i64::MAX.
        return first + i128::from(step - t.rem_euclid(step));
    }
    first
        .div_euclid(column_nanos)
        .saturating_add(1)
        .saturating_mul(column_nanos)
}

/// First index in `slice` where `pred` returns `false`, galloping from the front so narrow
/// columns stay in L1 cache instead of jumping across the rest of the dataset.
fn galloping_partition_point<T>(slice: &[T], pred: impl Fn(&T) -> bool) -> usize {
    let mut lo = 0_usize;
    let mut hi = 1_usize;
    while let Some(item) = slice.get(hi)
        && pred(item)
    {
        lo = hi + 1;
        hi = lo.saturating_mul(2);
    }
    let end = hi.min(slice.len());
    lo + slice
        .get(lo..end)
        .map_or(0, |window| window.partition_point(&pred))
}

/// The time columns count for `time`: the time itself, or its session time on a session-time
/// scale's `sessions`.
fn counted(sessions: Option<&Sessions>, time: Timestamp) -> i128 {
    sessions.map_or(i128::from(time.0), |sessions| sessions.session_nanos(time))
}

/// The nanoseconds one pixel spans, when `domain` nanoseconds span `pixels`, rounded up and at
/// least 1, and how many pixels that many nanoseconds cover.
#[expect(
    clippy::cast_precision_loss,
    reason = "durations of up to 2^64 ns round to the nearest f64, far finer than a pixel"
)]
fn column_size(domain: u128, pixels: f64) -> (i128, f64) {
    let domain = domain as f64;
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
        let rows = [
            self.first,
            self.low.0.min(self.high.0),
            self.low.0.max(self.high.0),
            self.last,
        ];
        let mut previous = None;
        rows.into_iter()
            .filter(move |&row| previous.replace(row) != Some(row))
    }
}

#[cfg(test)]
mod tests {
    use super::{Extremes, pixel_columns};
    use crate::{Session, SessionScale, Sessions, Span, TimeScale, XScale};
    use achart_core::Timestamp;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::ops::Range;

    fn scale(start: i64, end: i64, left: f64, right: f64) -> XScale {
        XScale::Time(
            TimeScale::new(Timestamp(start), Timestamp(end), Span::new(left, right)).unwrap(),
        )
    }

    /// The first and last-plus-one row of each group.
    fn groups(times: &[i64], rows: Range<usize>, x: &XScale) -> Vec<(usize, usize)> {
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

    /// A session-time scale over 100 ns of open time and 10 pixels, so 10 ns of open time per
    /// pixel: open 0 to 50 and 1,000 to 1,050, cut from a list whose closed time before them
    /// was 100 ns, so session time is 100 ns behind time in the first session.
    fn session_scale() -> XScale {
        let sessions = Sessions::with_origin(
            vec![
                Session {
                    open: Timestamp(0),
                    close: Timestamp(50),
                },
                Session {
                    open: Timestamp(1_000),
                    close: Timestamp(1_050),
                },
            ],
            -100,
        )
        .unwrap();
        let x = SessionScale::new(
            sessions,
            Timestamp(0),
            Timestamp(1_050),
            Span::new(0.0, 10.0),
        );
        XScale::Session(x.unwrap())
    }

    #[test]
    fn a_session_time_scale_counts_columns_in_session_time() {
        // Session times -100, -95, -91, -90, -55, -50 (the second open), -45 and -40.
        let times = [0, 5, 9, 10, 45, 1_000, 1_005, 1_010];
        assert_eq!(
            groups(&times, 0..8, &session_scale()),
            [(0, 3), (3, 4), (4, 5), (5, 7), (7, 8)],
            "10 ns of open time per column, and the closed time between sessions takes none"
        );
        let width = pixel_columns(&[], 0..0, &session_scale()).width();
        assert!((width - 1.0).abs() < 1e-12, "a column is a pixel: {width}");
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

    #[test]
    fn galloping_partition_point_matches_slice_and_stays_logarithmic() {
        use core::cell::Cell;

        let small: Vec<usize> = (0..20).collect();
        for split in 0..=20 {
            assert_eq!(
                super::galloping_partition_point(&small, |&x| x < split),
                split,
                "split at {split}"
            );
        }
        assert_eq!(
            super::galloping_partition_point::<usize>(&[], |_| true),
            0,
            "empty slice"
        );
        let large: Vec<usize> = (0..10_000).collect();
        for (split, max_calls) in [(4_usize, 4_usize), (50, 13)] {
            let calls = Cell::new(0_usize);
            let found = super::galloping_partition_point(&large, |&x| {
                calls.set(calls.get() + 1);
                x < split
            });
            assert_eq!(found, split, "found exact split {split} in 10,000 elements");
            assert!(
                calls.get() <= max_calls,
                "split {split}: expected at most {max_calls} calls, made {}",
                calls.get()
            );
        }
    }

    #[test]
    fn next_boundary_is_strictly_after_the_row() {
        let max = i128::from(i64::MAX);
        for (first, step, expected) in [
            (-11, 10, -10),
            (-10, 10, 0),
            (-1, 10, 0),
            (-max - 1, max, -max),
            (max, max, 2 * max),
            (max + 1, 10, max + 3),
            (-1, max + 1, 0),
        ] {
            assert_eq!(
                super::next_column_start(first, step),
                expected,
                "{first}, {step}"
            );
        }
    }

    #[test]
    fn pixel_columns_handles_wide_i128_spans_and_near_i64_max() {
        // Domain wider than i64::MAX gives column_nanos > i64::MAX on a 1-pixel scale.
        let wide = scale(i64::MIN, i64::MAX, 0.0, 1.0);
        assert_eq!(
            groups(&[i64::MIN, -1, 0, i64::MAX], 0..4, &wide),
            [(0, 2), (2, 4)],
            "column_nanos > i64::MAX splits at epoch and puts all positive times in one column"
        );
        // Near i64::MAX, the next column boundary overflows i64::MAX so remaining rows stay together.
        let near_max = scale(i64::MAX - 100, i64::MAX, 0.0, 10.0);
        assert_eq!(
            groups(&[i64::MAX - 5, i64::MAX], 0..2, &near_max),
            [(0, 2)],
            "next column past i64::MAX collects the remaining rows"
        );
    }
}
