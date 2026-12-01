//! The viewport: which part of a dataset a chart shows. It is app state that the journal doesn't
//! record (DESIGN §4.1).

use achart_core::Timestamp;
use core::fmt;
use core::ops::Range;

use crate::scale::{ScaleError, Span, TimeScale};

/// The part of a dataset a chart shows: a range of keys, and how the y range is chosen.
///
/// The range is in key units (time), so it can reach past the last row: a chart scrolled past
/// its end shows empty space on the right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    // Invariant: `start` is before `end`, so the range is at least 1 ns wide.
    start: Timestamp,
    end: Timestamp,
    /// Auto-scaled by default.
    pub y: YRange,
}

/// How a [`Viewport`] chooses its y range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum YRange {
    /// Fit the values in the visible rows, from the lowest to the highest.
    Auto,
    /// Show this range whatever the data does, as after the user drags the price axis.
    Fixed(Span),
}

/// Why a viewport couldn't be built or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewportError {
    /// The range's end isn't after its start.
    EmptyRange,
    /// A zoom factor is zero, negative, NaN or infinite.
    InvalidZoomFactor,
}

impl fmt::Display for ViewportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRange => write!(f, "the viewport's end must be after its start"),
            Self::InvalidZoomFactor => {
                write!(f, "a zoom factor must be a finite number above zero")
            }
        }
    }
}

impl core::error::Error for ViewportError {}

impl Viewport {
    /// A viewport showing `start` to `end`, with the y range fitted to the data.
    ///
    /// # Errors
    ///
    /// [`ViewportError::EmptyRange`] if `end` isn't after `start`.
    pub const fn new(start: Timestamp, end: Timestamp) -> Result<Self, ViewportError> {
        if end.0 <= start.0 {
            return Err(ViewportError::EmptyRange);
        }
        Ok(Self {
            start,
            end,
            y: YRange::Auto,
        })
    }

    /// The first visible time.
    #[must_use]
    pub const fn start(&self) -> Timestamp {
        self.start
    }

    /// The last visible time.
    #[must_use]
    pub const fn end(&self) -> Timestamp {
        self.end
    }

    /// Moves the range `by` nanoseconds, later if positive. The width stays the same, so the
    /// move stops at the earliest or latest `Timestamp`.
    pub fn pan(&mut self, by: i64) {
        let (start, end) = (i128::from(self.start.0), i128::from(self.end.0));
        // How far the range can move each way before an end would pass the `Timestamp` limits.
        let (earlier, later) = (i128::from(i64::MIN) - start, i128::from(i64::MAX) - end);
        let by = i128::from(by).clamp(earlier, later);
        self.start = to_timestamp(start + by);
        self.end = to_timestamp(end + by);
    }

    /// Multiplies the range's width by `factor`, keeping `anchor` at the same pixel. A factor
    /// above 1 shows more and below 1 shows less.
    ///
    /// The anchor is usually the time under the cursor. The range stays at least 1 ns wide and
    /// inside the times a `Timestamp` can hold. Zoom works in `f64`, which holds whole
    /// nanoseconds exactly only up to 2⁵³ (about 104 days), so on a wider range an end can land
    /// a few nanoseconds off.
    ///
    /// # Errors
    ///
    /// [`ViewportError::InvalidZoomFactor`] if `factor` isn't finite and above zero. The
    /// viewport is left as it was.
    pub fn zoom(&mut self, factor: f64, anchor: Timestamp) -> Result<(), ViewportError> {
        if !(factor.is_finite() && factor > 0.0) {
            return Err(ViewportError::InvalidZoomFactor);
        }
        let anchor = i128::from(anchor.0);
        let to_start = scaled(anchor - i128::from(self.start.0), factor);
        let to_end = scaled(i128::from(self.end.0) - anchor, factor);
        // `start` stays below the latest time, so `end` has room to be after it.
        let start = anchor
            .saturating_sub(to_start)
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX) - 1);
        let end = anchor
            .saturating_add(to_end)
            .clamp(start + 1, i128::from(i64::MAX));
        self.start = to_timestamp(start);
        self.end = to_timestamp(end);
        Ok(())
    }

    /// The time scale that maps the range onto `pixels`.
    ///
    /// # Errors
    ///
    /// [`ScaleError::NotFinite`] if an end of `pixels` is NaN or infinite.
    pub fn x_scale(&self, pixels: Span) -> Result<TimeScale, ScaleError> {
        TimeScale::new(self.start, self.end, pixels)
    }

    /// The rows of `times` inside the range, ends included. `times` must be ascending, as a
    /// dataset's key always is.
    #[must_use]
    pub fn visible_rows(&self, times: &[Timestamp]) -> Range<usize> {
        rows_between(times, self.start, self.end)
    }

    /// The y range to show: [`YRange::Fixed`] as it is, or for [`YRange::Auto`] the lowest to
    /// the highest finite value of `columns` in the visible rows of `times`.
    ///
    /// Candles pass their highs and lows, a line its one column. Rows past the end of a column
    /// shorter than `times` are skipped, and with no values to fit the answer is `None`. When
    /// every value is the same, the range is widened by 1% of its absolute value each way (or
    /// by 1 around zero), because a scale needs a range with some width.
    #[must_use]
    pub fn y_span(&self, times: &[Timestamp], columns: &[&[f64]]) -> Option<Span> {
        match self.y {
            YRange::Fixed(span) => Some(span),
            YRange::Auto => fit(columns, self.visible_rows(times)),
        }
    }
}

/// The rows of the ascending `times` from `start` to `end`, ends included. The viewport and the
/// crosshair both use it, so they agree on which rows are visible.
pub(crate) fn rows_between(times: &[Timestamp], start: Timestamp, end: Timestamp) -> Range<usize> {
    let first_row = times.partition_point(|&time| time < start);
    // With `start` at or before `end`, this is never below `first_row`.
    let end_row = times.partition_point(|&time| time <= end);
    first_row..end_row
}

/// The lowest to the highest finite value of `columns` in `rows`, widened if they are equal.
fn fit(columns: &[&[f64]], rows: Range<usize>) -> Option<Span> {
    let mut values = columns
        .iter()
        .flat_map(|column| column.iter().take(rows.end).skip(rows.start))
        .copied()
        .filter(|value| value.is_finite());
    let first = values.next()?;
    let (low, high) = values.fold((first, first), |(low, high), value| {
        (low.min(value), high.max(value))
    });
    if low < high {
        return Some(Span::new(low, high));
    }
    let margin = if low == 0.0 { 1.0 } else { low.abs() / 100.0 };
    Some(Span::new(low - margin, high + margin))
}

/// `nanos` times `factor`, rounded to the nearest nanosecond. Huge factors saturate at the
/// `i128` limits, so `zoom` combines the result with saturating arithmetic.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "rounding through f64 is documented on `Viewport::zoom`, and the cast saturates"
)]
fn scaled(nanos: i128, factor: f64) -> i128 {
    libm::round(nanos as f64 * factor) as i128
}

/// Narrows `nanos` to a `Timestamp`. Callers clamp it into range first, and the saturating
/// fallback only keeps this free of panics.
fn to_timestamp(nanos: i128) -> Timestamp {
    let saturated = if nanos.is_negative() {
        i64::MIN
    } else {
        i64::MAX
    };
    Timestamp(i64::try_from(nanos).unwrap_or(saturated))
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests {
    use super::{Viewport, ViewportError, YRange};
    use crate::scale::{ScaleError, Span};
    use achart_core::Timestamp;
    use alloc::string::ToString;

    fn viewport(start: i64, end: i64) -> Viewport {
        Viewport::new(Timestamp(start), Timestamp(end)).unwrap()
    }

    fn range(view: &Viewport) -> (i64, i64) {
        (view.start().0, view.end().0)
    }

    #[test]
    fn a_range_must_have_width() {
        assert_eq!(range(&viewport(10, 11)), (10, 11), "1 ns is enough");
        for (start, end) in [(10, 10), (11, 10)] {
            assert_eq!(
                Viewport::new(Timestamp(start), Timestamp(end)),
                Err(ViewportError::EmptyRange),
                "{start}..{end}"
            );
        }
        assert_eq!(viewport(0, 1).y, YRange::Auto, "auto-scaled by default");
    }

    #[test]
    fn pan_moves_the_range_and_stops_at_the_limits() {
        let cases = [
            ((100, 200), 50, (150, 250), "later"),
            ((100, 200), -150, (-50, 50), "earlier"),
            (
                (i64::MAX - 20, i64::MAX - 10),
                100,
                (i64::MAX - 10, i64::MAX),
                "stops at the latest time",
            ),
            (
                (i64::MIN + 10, i64::MIN + 20),
                -100,
                (i64::MIN, i64::MIN + 10),
                "stops at the earliest time",
            ),
            (
                (i64::MIN, i64::MAX),
                i64::MAX,
                (i64::MIN, i64::MAX),
                "a range of every time can't move",
            ),
        ];
        for ((start, end), by, expected, case) in cases {
            let mut panned = viewport(start, end);
            panned.pan(by);
            assert_eq!(range(&panned), expected, "{case}");
        }
    }

    #[test]
    fn zoom_keeps_the_anchor_in_place() {
        // (range, factor, anchor, the range after, case)
        let cases = [
            ((100, 200), 2.0, 150, (50, 250), "out around the middle"),
            ((100, 200), 0.5, 100, (100, 150), "in at the start"),
            ((100, 200), 0.5, 180, (140, 190), "in near the end"),
            (
                (100, 200),
                2.0,
                300,
                (-100, 100),
                "out around a time past the end",
            ),
            (
                (100, 200),
                1.0,
                137,
                (100, 200),
                "a factor of 1 changes nothing",
            ),
            (
                (100, 103),
                0.5,
                101,
                (100, 102),
                "ends round to the nearest nanosecond",
            ),
            ((100, 101), 0.1, 100, (100, 101), "never narrower than 1 ns"),
            (
                (-10, 10),
                1e30,
                0,
                (i64::MIN, i64::MAX),
                "never wider than every time",
            ),
            (
                (0, 10),
                f64::MAX,
                5,
                (i64::MIN, i64::MAX),
                "a factor past i128's range still gives every time",
            ),
            (
                (i64::MAX - 10, i64::MAX),
                0.01,
                i64::MAX,
                (i64::MAX - 1, i64::MAX),
                "1 ns wide at the latest time",
            ),
        ];
        for ((start, end), factor, anchor, expected, case) in cases {
            let mut zoomed = viewport(start, end);
            assert_eq!(zoomed.zoom(factor, Timestamp(anchor)), Ok(()), "{case}");
            assert_eq!(range(&zoomed), expected, "{case}");
        }
    }

    #[test]
    fn zoom_rejects_bad_factors() {
        for factor in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let mut zoomed = viewport(100, 200);
            assert_eq!(
                zoomed.zoom(factor, Timestamp(150)),
                Err(ViewportError::InvalidZoomFactor),
                "factor {factor}"
            );
            assert_eq!(
                range(&zoomed),
                (100, 200),
                "factor {factor} changes nothing"
            );
        }
    }

    #[test]
    fn the_x_scale_spans_the_range() {
        let x = viewport(100, 200).x_scale(Span::new(0.0, 50.0)).unwrap();
        assert_eq!(
            [x.pixel_of(Timestamp(100)), x.pixel_of(Timestamp(200))],
            [0.0, 50.0],
            "the ends map to the pixel span's ends"
        );
        assert_eq!(
            viewport(100, 200).x_scale(Span::new(0.0, f64::NAN)),
            Err(ScaleError::NotFinite),
            "a NaN pixel span"
        );
    }

    #[test]
    fn visible_rows_are_inside_the_range() {
        let times = [10, 20, 30, 40, 50].map(Timestamp);
        let cases = [
            ((20, 40), 1..4, "rows on the edges count"),
            ((21, 39), 2..3, "one row inside"),
            ((31, 39), 3..3, "between two rows"),
            ((0, 100), 0..5, "everything"),
            ((60, 70), 5..5, "past the last row"),
            ((0, 5), 0..0, "before the first row"),
        ];
        for ((start, end), expected, case) in cases {
            assert_eq!(
                viewport(start, end).visible_rows(&times),
                expected,
                "{case}"
            );
        }
    }

    #[test]
    fn auto_y_fits_the_visible_values() {
        let times = [10, 20, 30, 40].map(Timestamp);
        let highs = [100.0, 7.0, 9.0, 100.0];
        let lows = [-100.0, 5.0, f64::NAN, -100.0];
        let view = viewport(20, 30);
        assert_eq!(
            view.y_span(&times, &[&highs, &lows]),
            Some(Span::new(5.0, 9.0)),
            "rows 20 and 30 only, skipping NaN"
        );
        assert_eq!(
            view.y_span(&times, &[&[1.0, 2.0]]),
            Some(Span::new(2.0 - 0.02, 2.0 + 0.02)),
            "a short column fits the rows it has"
        );
        assert_eq!(
            view.y_span(
                &times,
                &[&[f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0]]
            ),
            None,
            "no finite value in view"
        );
        assert_eq!(
            viewport(50, 60).y_span(&times, &[&highs]),
            None,
            "no rows in view"
        );
    }

    #[test]
    fn auto_y_widens_a_flat_range() {
        let times = [Timestamp(1), Timestamp(2)];
        let cases = [
            (200.0, Span::new(198.0, 202.0)),
            (-50.0, Span::new(-50.5, -49.5)),
            (0.0, Span::new(-1.0, 1.0)),
        ];
        for (value, expected) in cases {
            assert_eq!(
                viewport(0, 10).y_span(&times, &[&[value, value]]),
                Some(expected),
                "flat at {value}"
            );
        }
    }

    #[test]
    fn a_fixed_y_ignores_the_data() {
        let mut view = viewport(0, 10);
        view.y = YRange::Fixed(Span::new(3.0, 4.0));
        assert_eq!(
            view.y_span(&[Timestamp(1)], &[&[100.0]]),
            Some(Span::new(3.0, 4.0)),
            "the fixed range"
        );
    }

    #[test]
    fn errors_explain_themselves() {
        let cases = [
            (
                ViewportError::EmptyRange,
                "the viewport's end must be after its start",
            ),
            (
                ViewportError::InvalidZoomFactor,
                "a zoom factor must be a finite number above zero",
            ),
        ];
        for (error, message) in cases {
            assert_eq!(error.to_string(), message, "message for {error:?}");
        }
    }
}
