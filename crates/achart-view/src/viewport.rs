//! The viewport: which part of a dataset a chart shows. It is app state that the journal doesn't
//! record (DESIGN §4.1).

use achart_core::Timestamp;
use core::fmt;
use core::ops::Range;

use crate::fit::extent_of;
use crate::scale::{ScaleError, SessionScale, Span, TimeScale};
use crate::session::{Sessions, to_timestamp};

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
        let range = (i128::from(self.start.0), i128::from(self.end.0));
        let (start, end) = panned(range, i128::from(by), TIMESTAMP_LIMITS);
        self.start = to_timestamp(start);
        self.end = to_timestamp(end);
    }

    /// Moves the range `by` nanoseconds of open time between `sessions`, later if positive,
    /// as a chart on a [`SessionScale`] scrolls. The open time it shows stays the same, so the
    /// move stops at the earliest or latest `Timestamp`.
    ///
    /// An end in a closed period moves from the next open. Afterwards a start in a closed
    /// period moves to the next open and an end to the close before it, so a pan of 0 leaves a
    /// range that starts and ends in open time as it was. A range inside one closed period
    /// shows no open time; it widens to 1 ns of open time first.
    pub fn pan_sessions(&mut self, by: i64, sessions: &Sessions) {
        let range = at_least_one_nanosecond(self.session_range(sessions));
        let (start, end) = panned(range, i128::from(by), session_limits(sessions));
        self.set_session_range((start, end), sessions);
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
        let range = (i128::from(self.start.0), i128::from(self.end.0));
        let (start, end) = zoomed(range, factor, i128::from(anchor.0), TIMESTAMP_LIMITS);
        self.start = to_timestamp(start);
        self.end = to_timestamp(end);
        Ok(())
    }

    /// Multiplies the open time between `sessions` that the range shows by `factor`, keeping
    /// `anchor` at the same pixel of a [`SessionScale`]. A factor above 1 shows more and below
    /// 1 shows less.
    ///
    /// It works as [`Viewport::zoom`] does, in open time: the range shows at least 1 ns of it,
    /// and its ends move out of closed periods as with [`Viewport::pan_sessions`].
    ///
    /// # Errors
    ///
    /// [`ViewportError::InvalidZoomFactor`] if `factor` isn't finite and above zero. The
    /// viewport is left as it was.
    pub fn zoom_sessions(
        &mut self,
        factor: f64,
        anchor: Timestamp,
        sessions: &Sessions,
    ) -> Result<(), ViewportError> {
        if !(factor.is_finite() && factor > 0.0) {
            return Err(ViewportError::InvalidZoomFactor);
        }
        let anchor = sessions.session_nanos(anchor);
        let range = self.session_range(sessions);
        let zoomed = zoomed(range, factor, anchor, session_limits(sessions));
        self.set_session_range(zoomed, sessions);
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

    /// The session-time scale that maps the range onto `pixels`, leaving out the closed time
    /// between `sessions`.
    ///
    /// The scale holds `sessions` as they are, and maps a time the way they do, so pass every
    /// session from the earliest time it will map to the latest, cut with
    /// [`Sessions::between`]: for a series, from its main input's last row before the range to
    /// its first row after it, and for a tool, the rows the chart has loaded (ADR 0065). A list
    /// cut to the range alone would count the closed time before a row just outside it in full.
    ///
    /// # Errors
    ///
    /// [`ScaleError::EmptyDomain`] if the range shows no open time, and
    /// [`ScaleError::NotFinite`] if an end of `pixels` is NaN or infinite.
    pub fn session_scale(
        &self,
        sessions: Sessions,
        pixels: Span,
    ) -> Result<SessionScale, ScaleError> {
        SessionScale::new(sessions, self.start, self.end, pixels)
    }

    /// The rows of `times` inside the range, ends included. `times` must be ascending, as a
    /// dataset's key always is.
    #[must_use]
    pub fn visible_rows(&self, times: &[Timestamp]) -> Range<usize> {
        rows_between(times, self.start, self.end)
    }

    /// The time to ask the source of `times` for older rows from, with
    /// [`Graph::load_older`](achart_core::Graph::load_older).
    ///
    /// It is the range's start, if that is before the first row, and `None` otherwise. It is
    /// also `None` when `times` is empty, since a source with no rows hasn't sent its first ones
    /// yet. `asked_at` is the time of the first row when the app last asked, or `None` if it
    /// hasn't: while the first row is still that one, the source has either not answered yet or
    /// has nothing older, so asking again on every frame would only add journaled requests.
    ///
    /// The range is in keys, so it stays where it is when the older rows arrive: the rows it
    /// shows keep their times, and only their numbers move up by the rows added before them.
    #[must_use]
    pub fn older_rows_wanted(
        &self,
        times: &[Timestamp],
        asked_at: Option<Timestamp>,
    ) -> Option<Timestamp> {
        let &first = times.first()?;
        (self.start < first && asked_at != Some(first)).then_some(self.start)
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

    /// The range from `start` to `end`, in nanoseconds, or in session time if there are
    /// `sessions`, cut to the times a `Timestamp` holds and at least 1 ns wide. `start` must not
    /// be after `end`.
    pub(crate) fn from_nanos((start, end): (i128, i128), sessions: Option<&Sessions>) -> Self {
        let (earliest, latest) = sessions.map_or(TIMESTAMP_LIMITS, session_limits);
        let start = start.max(earliest).min(latest - 1);
        let end = end.max(start + 1).min(latest);
        let mut range = Self {
            start: to_timestamp(start),
            end: to_timestamp(end),
            y: YRange::Auto,
        };
        if let Some(sessions) = sessions {
            range.set_session_range((start, end), sessions);
        }
        range
    }

    /// The session times of the range's ends.
    fn session_range(&self, sessions: &Sessions) -> (i128, i128) {
        (
            sessions.session_nanos(self.start),
            sessions.session_nanos(self.end),
        )
    }

    /// Sets the range to the times with session times `start` to `end`. `start` must be
    /// before `end`, and both inside [`session_limits`], so the times are too.
    ///
    /// A gap shares its session time with the next open. The start takes the open and the end
    /// takes the close before the gap, so neither end adds a bar from the far side of it.
    fn set_session_range(&mut self, (start, end): (i128, i128), sessions: &Sessions) {
        self.start = to_timestamp(sessions.time_at_nanos(start));
        self.end = to_timestamp(sessions.end_at_nanos(end));
    }
}

/// The earliest and latest `Timestamp`, as nanoseconds.
const TIMESTAMP_LIMITS: (i128, i128) = (i64::MIN as i128, i64::MAX as i128);

/// The session times of the earliest and latest `Timestamp`. They are at least 1 ns apart,
/// because time counts before the first session and after the last.
fn session_limits(sessions: &Sessions) -> (i128, i128) {
    (
        sessions.session_nanos(Timestamp(i64::MIN)),
        sessions.session_nanos(Timestamp(i64::MAX)),
    )
}

/// `range` moved `by`, as far as it can go without an end passing `limits`. The range must be
/// inside `limits`.
fn panned((start, end): (i128, i128), by: i128, (earliest, latest): (i128, i128)) -> (i128, i128) {
    // `max`/`min` instead of `i128::clamp` avoids keeping `i128::Debug` (`u128::_fmt_inner`) in
    // the lite `.wasm` for `clamp`'s panic message (#527).
    let by = by.max(earliest - start).min(latest - end);
    (start + by, end + by)
}

/// `range` with its width multiplied by `factor` around `anchor`, kept inside `limits` and at
/// least 1 ns wide. `limits` must be at least 1 ns apart.
fn zoomed(
    (start, end): (i128, i128),
    factor: f64,
    anchor: i128,
    (earliest, latest): (i128, i128),
) -> (i128, i128) {
    let to_start = scaled(anchor - start, factor);
    let to_end = scaled(end - anchor, factor);
    // `start` stays below the latest time, so `end` has room to be after it.
    let start = anchor
        .saturating_sub(to_start)
        .max(earliest)
        .min(latest - 1);
    let end = anchor.saturating_add(to_end).max(start + 1).min(latest);
    (start, end)
}

/// A viewport's range in session time, widened at its end to be at least 1 ns wide.
///
/// The end stays inside [`session_limits`]: the start is before the latest `Timestamp`, and
/// time counts after the last session, so the start's session time is below the latest one.
fn at_least_one_nanosecond((start, end): (i128, i128)) -> (i128, i128) {
    (start, end.max(start + 1))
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
    let (low, high) = extent(columns, rows)?;
    Some(widened(low, high))
}

/// The lowest and the highest finite value of `columns` in `rows`, or `None` if there is none.
fn extent(columns: &[&[f64]], rows: Range<usize>) -> Option<(f64, f64)> {
    let values = columns
        .iter()
        .flat_map(|column| column.iter().take(rows.end).skip(rows.start))
        .copied();
    extent_of(values)
}

/// The span from `low` to `high`, widened by 1% of their absolute value each way (or by 1 around
/// zero) if they are equal, because a scale needs a range with some width.
pub(crate) fn widened(low: f64, high: f64) -> Span {
    if low < high {
        return Span::new(low, high);
    }
    let margin = if low == 0.0 { 1.0 } else { low.abs() / 100.0 };
    Span::new(low - margin, high + margin)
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

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests {
    use super::{Viewport, ViewportError, YRange};
    use crate::scale::{ScaleError, Span};
    use crate::session::{Session, Sessions};
    use achart_core::Timestamp;
    use alloc::string::ToString;
    use alloc::vec;

    const MINUTE: i64 = 60_000_000_000;

    /// Open 1 to 2 hours after the epoch, 5 to 6, 6 to 8 (straight after) and 10 to 11.
    fn sessions() -> Sessions {
        let session = |open: i64, close: i64| Session {
            open: Timestamp(open * 60 * MINUTE),
            close: Timestamp(close * 60 * MINUTE),
        };
        Sessions::new(vec![
            session(1, 2),
            session(5, 6),
            session(6, 8),
            session(10, 11),
        ])
        .unwrap()
    }

    /// The range of `view` in minutes, rounded down.
    fn minutes(view: &Viewport) -> (i64, i64) {
        (
            view.start().0.div_euclid(MINUTE),
            view.end().0.div_euclid(MINUTE),
        )
    }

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
    fn older_rows_are_wanted_when_the_range_starts_before_the_first_row() {
        let times = [10, 20, 30].map(Timestamp);
        let cases = [
            (
                (5, 25),
                &times[..],
                None,
                Some(Timestamp(5)),
                "starts before the first row",
            ),
            ((10, 25), &times[..], None, None, "starts on the first row"),
            (
                (15, 25),
                &times[..],
                None,
                None,
                "starts after the first row",
            ),
            ((5, 25), &[][..], None, None, "no rows yet"),
            (
                (5, 25),
                &times[..],
                Some(Timestamp(10)),
                None,
                "already asked at this first row",
            ),
            (
                (5, 25),
                &times[..],
                Some(Timestamp(20)),
                Some(Timestamp(5)),
                "asked at a later first row, and older rows came",
            ),
        ];
        for ((start, end), times, asked_at, expected, case) in cases {
            assert_eq!(
                viewport(start, end).older_rows_wanted(times, asked_at),
                expected,
                "{case}"
            );
        }
    }

    #[test]
    fn older_rows_keep_the_view_on_the_same_times() {
        let view = viewport(5, 25);
        let before = [10, 20, 30].map(Timestamp);
        let after = [-10, 0, 10, 20, 30].map(Timestamp);
        let rows_before = view.visible_rows(&before);
        let rows_after = view.visible_rows(&after);
        assert_eq!(rows_before, 0..2);
        assert_eq!(rows_after, 2..4, "the rows move up by the two added");
        assert_eq!(
            before.get(rows_before),
            after.get(rows_after),
            "the same times show"
        );
        assert_eq!(
            view.older_rows_wanted(&after, Some(Timestamp(10))),
            None,
            "nothing more to ask for"
        );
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
    fn pan_sessions_moves_by_open_time() {
        // (range in minutes, minutes to move, the range after, case)
        let cases = [
            ((60, 330), 60, (300, 390), "across the first gap"),
            ((300, 390), -120, (0, 90), "back before the first session"),
            (
                (180, 330),
                0,
                (300, 330),
                "a start in a gap moves to the next open",
            ),
            (
                (60, 120),
                240,
                (600, 660),
                "into the last session, past two gaps",
            ),
            (
                (180, 240),
                60,
                (360, 360),
                "a range in a gap widens to 1 ns first",
            ),
        ];
        let sessions = sessions();
        for ((start, end), by, expected, case) in cases {
            let mut panned = viewport(start * MINUTE, end * MINUTE);
            panned.pan_sessions(by * MINUTE, &sessions);
            assert_eq!(minutes(&panned), expected, "{case}");
        }
        let mut in_a_gap = viewport(180 * MINUTE, 240 * MINUTE);
        in_a_gap.pan_sessions(60 * MINUTE, &sessions);
        assert_eq!(
            range(&in_a_gap),
            (360 * MINUTE, 360 * MINUTE + 1),
            "1 ns of open time"
        );
    }

    #[test]
    fn pan_sessions_stops_at_the_limits() {
        let sessions = sessions();
        let cases = [
            (
                (i64::MAX - 20, i64::MAX - 10),
                100,
                (i64::MAX - 10, i64::MAX),
                "the latest time",
            ),
            (
                (i64::MIN + 10, i64::MIN + 20),
                -100,
                (i64::MIN, i64::MIN + 10),
                "the earliest time",
            ),
            (
                (i64::MAX - 1, i64::MAX),
                0,
                (i64::MAX - 1, i64::MAX),
                "1 ns at the latest time",
            ),
        ];
        for ((start, end), by, expected, case) in cases {
            let mut panned = viewport(start, end);
            panned.pan_sessions(by, &sessions);
            assert_eq!(range(&panned), expected, "{case}");
        }
        let at_the_end = Sessions::new(vec![Session {
            open: Timestamp(i64::MAX - 5),
            close: Timestamp(i64::MAX),
        }])
        .unwrap();
        let mut in_the_last_gap = viewport(0, 10);
        in_the_last_gap.pan_sessions(i64::MAX, &at_the_end);
        assert_eq!(
            range(&in_the_last_gap),
            (i64::MAX - 10, i64::MAX),
            "a session that closes at the latest time"
        );
    }

    #[test]
    fn an_unchanged_session_range_stays_put() {
        let sessions = sessions();
        // (range in minutes, case)
        let cases = [
            ((60, 120), "ending at a close"),
            ((90, 330), "across a gap"),
            ((300, 360), "ending where two sessions meet"),
            ((600, 720), "ending after the last session"),
        ];
        for ((start, end), case) in cases {
            let mut panned = viewport(start * MINUTE, end * MINUTE);
            panned.pan_sessions(0, &sessions);
            assert_eq!(minutes(&panned), (start, end), "a pan of 0, {case}");
            let mut zoomed = viewport(start * MINUTE, end * MINUTE);
            let anchor = Timestamp(start * MINUTE);
            assert_eq!(
                zoomed.zoom_sessions(1.0, anchor, &sessions),
                Ok(()),
                "{case}"
            );
            assert_eq!(minutes(&zoomed), (start, end), "a zoom of 1, {case}");
        }
        let mut in_a_gap = viewport(60 * MINUTE, 180 * MINUTE);
        in_a_gap.pan_sessions(0, &sessions);
        assert_eq!(
            minutes(&in_a_gap),
            (60, 120),
            "an end in a gap moves to the close"
        );
    }

    #[test]
    fn zoom_sessions_keeps_the_anchor_in_place() {
        // (range in minutes, factor, anchor in minutes, the range after, case)
        let cases = [
            (
                (60, 720),
                0.5,
                330,
                (105, 465),
                "in around a time 90 minutes into the open time",
            ),
            (
                (300, 390),
                2.0,
                300,
                (300, 480),
                "out at the start, to the close before a gap",
            ),
            (
                (300, 390),
                2.0,
                180,
                (300, 480),
                "an anchor in a gap is the next open",
            ),
            (
                (600, 660),
                1.0,
                630,
                (600, 660),
                "a factor of 1 changes nothing",
            ),
            (
                (180, 240),
                4.0,
                180,
                (300, 300),
                "a range in a gap stays 1 ns wide",
            ),
        ];
        let sessions = sessions();
        for ((start, end), factor, anchor, expected, case) in cases {
            let mut zoomed = viewport(start * MINUTE, end * MINUTE);
            let anchor = Timestamp(anchor * MINUTE);
            assert_eq!(
                zoomed.zoom_sessions(factor, anchor, &sessions),
                Ok(()),
                "{case}"
            );
            assert_eq!(minutes(&zoomed), expected, "{case}");
        }
        let mut wide = viewport(-10, 10);
        assert_eq!(
            wide.zoom_sessions(1e30, Timestamp(0), &sessions),
            Ok(()),
            "a huge factor"
        );
        assert_eq!(
            range(&wide),
            (i64::MIN, i64::MAX),
            "never wider than every time"
        );
    }

    #[test]
    fn zoom_sessions_rejects_bad_factors() {
        let sessions = sessions();
        for factor in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let mut zoomed = viewport(100, 200);
            assert_eq!(
                zoomed.zoom_sessions(factor, Timestamp(150), &sessions),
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
    fn the_session_scale_spans_the_range() {
        let sessions = sessions();
        let x = viewport(0, 720 * MINUTE)
            .session_scale(sessions.clone(), Span::new(0.0, 420.0))
            .unwrap();
        assert_eq!(
            [
                x.pixel_of(Timestamp(0)),
                x.pixel_of(Timestamp(300 * MINUTE)),
                x.pixel_of(Timestamp(720 * MINUTE))
            ],
            [0.0, 120.0, 420.0],
            "a pixel a minute of open time"
        );
        assert_eq!(
            viewport(180 * MINUTE, 240 * MINUTE).session_scale(sessions, Span::new(0.0, 1.0)),
            Err(ScaleError::EmptyDomain),
            "a range with no open time"
        );
    }

    #[test]
    fn a_session_scale_maps_a_time_outside_the_range_by_the_sessions_it_is_given() {
        // The range shows 05:30 to 07:00; the last row before it is at 01:30, in the first
        // session, so a series' frame covers from there.
        let view = viewport(330 * MINUTE, 420 * MINUTE);
        let pixels = Span::new(0.0, 90.0);
        let all = sessions();
        let full = view.session_scale(all.clone(), pixels).unwrap();
        let cut = all.between(Timestamp(90 * MINUTE), view.end());
        let covered = view.session_scale(cut, pixels).unwrap();
        let row_before = Timestamp(90 * MINUTE);
        assert_eq!(
            covered.pixel_of(row_before),
            full.pixel_of(row_before),
            "sessions cut to cover the row map it as the full list does"
        );
        assert_eq!(
            full.pixel_of(row_before),
            -60.0,
            "30 minutes of the first session and 30 of the second before the range"
        );
        let range_only = view
            .session_scale(all.between(view.start(), view.end()), pixels)
            .unwrap();
        assert_eq!(
            range_only.pixel_of(row_before),
            -240.0,
            "sessions cut to the range alone count the gap before 05:00 in full"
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
