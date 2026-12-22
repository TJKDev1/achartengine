//! Which part of its rows a chart shows: every row, a fixed range, or the newest rows at a fixed
//! bar width. It is app state that the journal doesn't record (DESIGN §4.1, ADR 0066).

use achart_core::Timestamp;
use alloc::vec::Vec;
use core::fmt;

use crate::session::Sessions;
use crate::viewport::{Viewport, YRange};

/// Which rows a [`Chart`](crate::Chart) shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ChartRange {
    /// Every row, from the first of what the chart plots to the last, so rows that come in later
    /// come into view.
    #[default]
    All,
    /// This range of times, whatever rows come in.
    Fixed(Viewport),
    /// The newest rows at a fixed bar width, so a new bar moves the older ones left.
    Latest(Latest),
}

/// The newest rows of a chart at a fixed bar width.
///
/// It holds pixels and bars rather than times, so new rows, older history and a resize change
/// what the chart shows and leave this as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Latest {
    // Invariant: finite and above zero.
    bar_width: f64,
    // Invariant: finite and at least zero.
    room: f64,
}

/// Why a [`Latest`] couldn't be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatestError {
    /// The bar width is zero, negative, NaN or infinite.
    InvalidBarWidth,
    /// The room is negative, NaN or infinite.
    InvalidRoom,
}

impl fmt::Display for LatestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidBarWidth => "a bar width must be a finite number above zero",
            Self::InvalidRoom => "the room must be a finite number, at least zero",
        })
    }
}

impl core::error::Error for LatestError {}

impl Latest {
    /// Bars `bar_width` pixels from one to the next, with `room` bars of empty space between the
    /// newest one and the right edge.
    ///
    /// # Errors
    ///
    /// [`LatestError::InvalidBarWidth`] if `bar_width` isn't finite and above zero, and
    /// [`LatestError::InvalidRoom`] if `room` isn't finite and at least zero. A negative room
    /// would put the newest bar out of view; use [`ChartRange::Fixed`] for that.
    pub fn new(bar_width: f64, room: f64) -> Result<Self, LatestError> {
        if !(bar_width.is_finite() && bar_width > 0.0) {
            return Err(LatestError::InvalidBarWidth);
        }
        if !(room.is_finite() && room >= 0.0) {
            return Err(LatestError::InvalidRoom);
        }
        Ok(Self { bar_width, room })
    }

    /// Pixels from one bar to the next. On trades, which have no bars, it is the pixels of one
    /// unit of their times, such as a millisecond.
    #[must_use]
    pub const fn bar_width(&self) -> f64 {
        self.bar_width
    }

    /// Bars of empty space between the newest bar and the right edge.
    #[must_use]
    pub const fn room(&self) -> f64 {
        self.room
    }

    /// The range that shows the newest of `times` this way on a plot `width` pixels wide, with
    /// closed time left out if the chart has `sessions`. `times` must be ascending, as a
    /// dataset's key always is.
    ///
    /// A bar takes the time between two neighbouring ones, so bars that are missing leave a gap. With too few
    /// rows to fill the plot, the range starts before the first one. On a plot too narrow for the
    /// room, the newest bar is at the left edge.
    ///
    /// `None` if no two of `times` have open time between them, or `width` isn't finite and above
    /// zero.
    #[must_use]
    pub fn viewport(
        &self,
        times: &[Timestamp],
        width: f64,
        sessions: Option<&Sessions>,
    ) -> Option<Viewport> {
        if !(width.is_finite() && width > 0.0) {
            return None;
        }
        let step = bar_step(times, sessions)?;
        let &last = times.last()?;
        let bars = width / self.bar_width;
        let end = open_nanos(last, sessions).saturating_add(rounded(self.room.min(bars) * step));
        // At least 1 ns, for a bar far wider than the plot.
        let start = end.saturating_sub(rounded(bars * step).max(1));
        let (start, end) = match sessions {
            Some(sessions) => (sessions.time_at(start), sessions.end_at(end)),
            None => (Timestamp(start), Timestamp(end)),
        };
        // A session's open has the session time of the close before it, which is where a range
        // that ends at that time stops. The newest bar may be at the open.
        Viewport::new(start, end.max(last)).ok()
    }

    /// The `Latest` that shows what `viewport` does, with the arguments of
    /// [`viewport`](Self::viewport).
    ///
    /// `None` if the newest of `times` is outside it, if no two rows have open time between them to
    /// measure a bar by, or if it has a fixed y range, which this can't hold.
    #[must_use]
    pub fn showing(
        viewport: &Viewport,
        times: &[Timestamp],
        width: f64,
        sessions: Option<&Sessions>,
    ) -> Option<Self> {
        if viewport.y != YRange::Auto {
            return None;
        }
        let step = bar_step(times, sessions)?;
        let newest = open_nanos(*times.last()?, sessions);
        let start = open_nanos(viewport.start(), sessions);
        let end = open_nanos(viewport.end(), sessions);
        if newest < start || end < newest {
            return None;
        }
        Self::new(
            width * step / to_f64(end.saturating_sub(start)),
            to_f64(end.saturating_sub(newest)) / step,
        )
        .ok()
    }
}

/// How many of the newest gaps between rows [`bar_step`] looks at.
const RECENT_GAPS: usize = 50;
/// With fewer gaps than this, [`usual_step`] takes the most common one.
const ENOUGH_GAPS: usize = 10;

/// The nanoseconds from one bar to the next in the newest rows of `times`, in open time if there
/// are `sessions`, or `None` if no two rows have open time between them.
///
/// It must stay the same as rows come in, or the chart would change its scale. [`usual_step`]
/// works it out from the last [`RECENT_GAPS`] gaps.
fn bar_step(times: &[Timestamp], sessions: Option<&Sessions>) -> Option<f64> {
    // Gaps with closed time in them count only if there are no others: the last bar of a session
    // is often short, and so is the open time from it to the next one. Bars of a session or more
    // have closed time in every gap.
    let mut open_gaps = Vec::new();
    let mut gaps_with_closed_time = Vec::new();
    for pair in times.windows(2).rev() {
        let &[earlier, later] = pair else { continue };
        let gap = open_nanos(later, sessions).saturating_sub(open_nanos(earlier, sessions));
        if gap <= 0 {
            continue;
        }
        if gap == later.0.saturating_sub(earlier.0) {
            open_gaps.push(gap);
        } else {
            gaps_with_closed_time.push(gap);
        }
        if open_gaps.len() + gaps_with_closed_time.len() == RECENT_GAPS {
            break;
        }
    }
    let gaps = if open_gaps.is_empty() {
        gaps_with_closed_time
    } else {
        open_gaps
    };
    usual_step(&gaps).map(to_f64)
}

/// The step that `gaps`, all above 0, are made of.
///
/// - If the longest gap is at most half as long again as the shortest, as with months or days
///   around a clock change, each gap is one step. The most common length wins, and the shortest of
///   a tie. Fewer than [`ENOUGH_GAPS`] gaps are treated the same way, since they say too little for
///   the rules below.
/// - Otherwise, call a length common if more than a fifth of the gaps have it. If at least three
///   fifths of the gaps have a common length, the step is the shortest common one. The longer ones
///   are nights and weekends, and the rest are odd rows.
/// - Otherwise bars are missing by chance, as in a market that seldom trades. The gaps are
///   multiples of the step, so it is their greatest common divisor. For trades that is the unit of
///   their times.
fn usual_step(gaps: &[i64]) -> Option<i64> {
    if gaps.is_empty() {
        return None;
    }
    let (mut shortest, mut longest) = (i64::MAX, 0);
    let (mut most_common, mut most_common_count) = (0, 0);
    let (mut shortest_common, mut gaps_of_common_length) = (i64::MAX, 0);
    let mut divisor = 0;
    // One pass, and counting instead of a sort, keep this small in the lite `.wasm` (ADR 0068).
    // Counting each gap against the others takes at most `RECENT_GAPS`², or 2,500, comparisons.
    for &gap in gaps {
        let count = gaps.iter().filter(|&&other| other == gap).count();
        shortest = shortest.min(gap);
        longest = longest.max(gap);
        divisor = common_divisor(divisor, gap);
        if count > most_common_count || (count == most_common_count && gap < most_common) {
            (most_common, most_common_count) = (gap, count);
        }
        if count * 5 > gaps.len() {
            gaps_of_common_length += 1;
            shortest_common = shortest_common.min(gap);
        }
    }
    let about_one_length = longest - shortest <= shortest / 2;
    if about_one_length || gaps.len() < ENOUGH_GAPS {
        Some(most_common)
    } else if gaps_of_common_length * 5 >= gaps.len() * 3 {
        Some(shortest_common)
    } else {
        Some(divisor)
    }
}

/// The greatest common divisor of `a` and `b`, neither below 0.
fn common_divisor(a: i64, b: i64) -> i64 {
    let (mut a, mut b) = (a, b);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// `time` in nanoseconds, or its session time if there are `sessions`.
fn open_nanos(time: Timestamp, sessions: Option<&Sessions>) -> i64 {
    sessions.map_or(time.0, |sessions| sessions.session_time(time))
}

#[expect(
    clippy::cast_precision_loss,
    reason = "past 2^53 ns, 104 days, an end lands a few nanoseconds off, far below a pixel"
)]
const fn to_f64(nanos: i64) -> f64 {
    nanos as f64
}

/// `nanos` as a whole number, or the nearest an `i64` holds.
#[expect(clippy::cast_possible_truncation, reason = "the cast saturates")]
fn rounded(nanos: f64) -> i64 {
    libm::round(nanos) as i64
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests;
