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
    /// The newest rows, each bar as wide as it was, so a new bar moves the older ones left.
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
    /// would put the newest bar out of view, which a fixed range shows.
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
    /// `None` if `times` has no two rows to take a step from, or `width` isn't finite and above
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
        let newest = nanos(*times.last()?, sessions);
        let bars = width / self.bar_width;
        let end = newest.saturating_add(rounded(self.room.min(bars) * step));
        let start = end.saturating_sub(rounded(bars * step));
        Some(Viewport::from_nanos((start, end), sessions))
    }

    /// The `Latest` that shows what `viewport` does, or `None` if the newest of `times` is outside
    /// it, there is no step to measure a bar by, or it has a fixed y range, which this can't hold.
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
        let newest = nanos(*times.last()?, sessions);
        let (start, end) = (
            nanos(viewport.start(), sessions),
            nanos(viewport.end(), sessions),
        );
        if newest < start || end < newest {
            return None;
        }
        Self::new(
            width * step / to_f64(end - start),
            to_f64(end - newest) / step,
        )
        .ok()
    }
}

/// How many of the newest gaps between rows [`bar_step`] looks at.
const RECENT_GAPS: usize = 50;

/// The nanoseconds from one bar to the next in the newest rows of `times`, in open time if there
/// are `sessions`.
///
/// It is the smallest gap that isn't among the shortest tenth of the last [`RECENT_GAPS`]. Longer
/// gaps are bars that are missing, and a tenth may be shorter without changing the chart's scale,
/// such as a day of 23 hours when the clocks change. Rows at one time have no gap between them.
fn bar_step(times: &[Timestamp], sessions: Option<&Sessions>) -> Option<f64> {
    let recent = times.len().saturating_sub(RECENT_GAPS + 1);
    let gaps: Vec<i128> = times
        .get(recent..)?
        .windows(2)
        .filter_map(|pair| {
            let &[earlier, later] = pair else { return None };
            Some(nanos(later, sessions) - nanos(earlier, sessions))
        })
        .filter(|&gap| gap > 0)
        .collect();
    // Counting takes at most 2,500 steps and keeps a sort out of the lite `.wasm` (ADR 0068).
    let is_long_enough =
        |gap: i128| gaps.iter().filter(|&&other| other <= gap).count() > gaps.len() / 10;
    gaps.iter()
        .copied()
        .filter(|&gap| is_long_enough(gap))
        .min()
        .map(to_f64)
}

/// `time` in nanoseconds, or its session time if there are `sessions`.
fn nanos(time: Timestamp, sessions: Option<&Sessions>) -> i128 {
    match sessions {
        Some(sessions) => sessions.session_nanos(time),
        None => i128::from(time.0),
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "past 2^53 ns, 104 days, an end lands a few nanoseconds off, far below a pixel"
)]
const fn to_f64(nanos: i128) -> f64 {
    nanos as f64
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the cast saturates, and the range is then cut to the times a `Timestamp` holds"
)]
fn rounded(nanos: f64) -> i128 {
    libm::round(nanos) as i128
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests;
