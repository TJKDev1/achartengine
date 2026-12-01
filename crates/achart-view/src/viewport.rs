//! The viewport: which part of a dataset a chart shows.
//!
//! A viewport is plain state that the app owns and saves with its workspace. It changes no graph
//! output, so the journal doesn't record it (DESIGN §4.1). Anything it makes the app do to the
//! graph, such as waking a source to load older rows, is a host edit and is journaled already.

use achart_core::Timestamp;
use core::fmt;
use core::ops::Range;

use crate::scale::{ScaleError, Span, TimeScale};

/// The visible range of keys, which pan and zoom change, and how the y range is chosen.
///
/// The range is in key units (time), so it can reach past the last row: a chart scrolled past
/// its end shows empty space on the right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    // Invariant: `start` is before `end`, so the range is at least 1 ns wide.
    start: Timestamp,
    end: Timestamp,
    /// How the y range is chosen.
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
    BadZoomFactor,
}

impl fmt::Display for ViewportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRange => write!(f, "the viewport's end must be after its start"),
            Self::BadZoomFactor => write!(f, "a zoom factor must be a finite number above zero"),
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
        let by = i128::from(by).clamp(i128::from(i64::MIN) - start, i128::from(i64::MAX) - end);
        self.start = to_timestamp(start + by);
        self.end = to_timestamp(end + by);
    }

    /// Multiplies the range's width by `factor`, keeping `anchor` where it is on screen. A
    /// factor above 1 shows more and below 1 shows less.
    ///
    /// The anchor is usually the time under the cursor. The range stays at least 1 ns wide
    /// and inside the times a `Timestamp` can hold. Ends are rounded to the nanosecond through
    /// `f64`, so a range over about 104 days (2⁵³ ns) can move by a few nanoseconds.
    ///
    /// # Errors
    ///
    /// [`ViewportError::BadZoomFactor`] if `factor` isn't finite and above zero. The viewport
    /// is left as it was.
    pub fn zoom(&mut self, factor: f64, anchor: Timestamp) -> Result<(), ViewportError> {
        if !(factor.is_finite() && factor > 0.0) {
            return Err(ViewportError::BadZoomFactor);
        }
        let anchor_nanos = i128::from(anchor.0);
        let before = scaled(anchor_nanos - i128::from(self.start.0), factor);
        let after = scaled(i128::from(self.end.0) - anchor_nanos, factor);
        let start = anchor_nanos
            .saturating_sub(before)
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX) - 1);
        let end = anchor_nanos
            .saturating_add(after)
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
        let start = times.partition_point(|&time| time < self.start);
        let end = times.partition_point(|&time| time <= self.end);
        // `start` is before `end`, so `end` is never below `start`.
        start..end
    }

    /// The y range to show: the fixed one, or for [`YRange::Auto`] the lowest to the highest
    /// value of `columns` in the visible rows of `times`.
    ///
    /// Candles pass their highs and lows, a line its one column. NaN and infinite values are
    /// skipped, and so are rows past the end of a column shorter than `times`. With no values
    /// to fit, the answer is `None`. When every value is the same, the range is widened by 1%
    /// of it each way (or by 1 around zero), because a scale needs a range with some width.
    #[must_use]
    pub fn y_range(&self, times: &[Timestamp], columns: &[&[f64]]) -> Option<Span> {
        match self.y {
            YRange::Fixed(span) => Some(span),
            YRange::Auto => fit(columns, self.visible_rows(times)),
        }
    }
}

/// The lowest to the highest finite value of `columns` in `rows`, widened if they are equal.
fn fit(columns: &[&[f64]], rows: Range<usize>) -> Option<Span> {
    let values = columns
        .iter()
        .flat_map(|column| column.iter().take(rows.end).skip(rows.start))
        .copied()
        .filter(|value| value.is_finite());
    let (low, high) = values.fold(None, |range: Option<(f64, f64)>, value| {
        Some(range.map_or((value, value), |(low, high)| {
            (low.min(value), high.max(value))
        }))
    })?;
    if low < high {
        return Some(Span::new(low, high));
    }
    let margin = if low == 0.0 { 1.0 } else { low.abs() / 100.0 };
    Some(Span::new(low - margin, high + margin))
}

/// `nanos` times `factor`, rounded to the nearest nanosecond. The cast saturates at the `i128`
/// limits, so callers add the result with saturating arithmetic before clamping it.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "rounding through f64 is documented on `Viewport::zoom`, and the cast saturates"
)]
fn scaled(nanos: i128, factor: f64) -> i128 {
    libm::round(nanos as f64 * factor) as i128
}

/// `nanos` as a `Timestamp`, saturating. Callers have already clamped it into range.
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

    fn range(viewport: &Viewport) -> (i64, i64) {
        (viewport.start().0, viewport.end().0)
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
                Err(ViewportError::BadZoomFactor),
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
            view.y_range(&times, &[&highs, &lows]),
            Some(Span::new(5.0, 9.0)),
            "rows 20 and 30 only, skipping NaN"
        );
        assert_eq!(
            view.y_range(&times, &[&[1.0, 2.0]]),
            Some(Span::new(2.0 - 0.02, 2.0 + 0.02)),
            "a short column fits the rows it has"
        );
        assert_eq!(
            view.y_range(
                &times,
                &[&[f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0]]
            ),
            None,
            "no finite value in view"
        );
        assert_eq!(
            viewport(50, 60).y_range(&times, &[&highs]),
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
                viewport(0, 10).y_range(&times, &[&[value, value]]),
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
            view.y_range(&[Timestamp(1)], &[&[100.0]]),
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
                ViewportError::BadZoomFactor,
                "a zoom factor must be a finite number above zero",
            ),
        ];
        for (error, message) in cases {
            assert_eq!(error.to_string(), message, "message for {error:?}");
        }
    }
}
