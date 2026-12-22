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
        match self {
            Self::InvalidBarWidth => write!(f, "a bar width must be a finite number above zero"),
            Self::InvalidRoom => write!(f, "the room must be a finite number, at least zero"),
        }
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

    /// Pixels from one bar to the next.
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
    /// A bar takes the time of [`bar_step`], so bars missing in between leave a gap. With too few
    /// rows to fill the plot, the range starts before the first one. On a plot too narrow for the
    /// room, the newest bar is at the left edge.
    ///
    /// `None` if `times` has no regular step, as with fewer than two rows, or `width` isn't finite
    /// and above zero.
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

    /// The `Latest` that shows what `viewport` does, or `None` if the newest of `times` is outside
    /// it, the rows have no regular step to measure a bar by, or it has a fixed y range, which this can't hold.
    /// The arguments are as for [`viewport`](Self::viewport).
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

/// The nanoseconds from one bar to the next in the newest rows of `times`, in open time if there
/// are `sessions`, or `None` if the rows have no regular step, as trades don't.
///
/// Missing bars make some gaps longer than a bar, and a few odd rows, such as a day of 23 hours
/// when the clocks change, make some shorter. So a bar is the smallest gap that more than a tenth
/// of the last [`RECENT_GAPS`] are exactly as long as. Rows at one time, or in closed time, have no
/// gap between them and don't count.
fn bar_step(times: &[Timestamp], sessions: Option<&Sessions>) -> Option<f64> {
    let mut whole = Vec::new();
    let mut cut = Vec::new();
    for pair in times.windows(2).rev() {
        let &[earlier, later] = pair else { continue };
        let gap = open_nanos(later, sessions).saturating_sub(open_nanos(earlier, sessions));
        if gap <= 0 {
            continue;
        }
        if gap == later.0.saturating_sub(earlier.0) {
            whole.push(gap);
        } else {
            cut.push(gap);
        }
        if whole.len() + cut.len() == RECENT_GAPS {
            break;
        }
    }
    // The last bar of a session is often shorter than the rest, and so is the open time to the
    // next one. Only bars of a session or more have closed time in every gap.
    let gaps = if whole.is_empty() { cut } else { whole };
    // Counting takes at most 2,500 steps and keeps a sort out of the lite `.wasm` (ADR 0068).
    let is_usual = |gap: i64| gaps.iter().filter(|&&other| other == gap).count() > gaps.len() / 10;
    gaps.iter()
        .copied()
        .filter(|&gap| is_usual(gap))
        .min()
        .map(to_f64)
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
