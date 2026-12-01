//! Open periods, such as a market's trading sessions, and the time that counts between them.
//!
//! A [`SessionScale`](crate::SessionScale) hides the closed time between sessions, and the
//! [`Viewport`](crate::Viewport) can pan and zoom by open time. The view knows nothing about
//! markets (DESIGN §2, principle 3): a calendar plugin, or the app, supplies the sessions.

use alloc::vec::Vec;
use core::fmt;

use achart_core::Timestamp;

/// A period that counts on a session-time axis, such as a trading day from 09:30 to 16:00.
///
/// It runs from `open` up to `close`: a time equal to `close` is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    /// The first open instant.
    pub open: Timestamp,
    /// The first closed instant after `open`.
    pub close: Timestamp,
}

/// Open periods in time order, and the session time they give each `Timestamp`.
///
/// Session time is a time with the closed periods between sessions taken out. Before the first
/// session's close it equals the time. Between two sessions it stands still, so every time in
/// the gap, and the next session's open, share one session time. After the last session time
/// counts again, so a chart scrolled past its last session shows ordinary empty time. The
/// caller supplies sessions that cover the range it shows.
///
/// ```
/// use achart_core::Timestamp;
/// use achart_view::{Session, Sessions};
///
/// let hour = 3_600_000_000_000;
/// // Open from 1 to 2 hours, then from 5 to 6 hours: the 3 hours between them don't count.
/// let sessions = Sessions::new(vec![
///     Session { open: Timestamp(hour), close: Timestamp(2 * hour) },
///     Session { open: Timestamp(5 * hour), close: Timestamp(6 * hour) },
/// ])?;
/// assert_eq!(sessions.session_time(Timestamp(5 * hour)), 2 * hour);
/// assert_eq!(sessions.session_time(Timestamp(3 * hour)), 2 * hour, "closed time stands still");
/// assert_eq!(sessions.time_at(2 * hour), Timestamp(5 * hour), "back to the open");
/// # Ok::<(), achart_view::SessionError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sessions {
    // Invariant: each session opens before it closes, and at or after the one before closes.
    entries: Vec<Entry>,
}

/// A session and the session time of its open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    session: Session,
    /// The session time of `session.open`: the first open, plus the open time of every session
    /// before this one. It never goes below the first open, so it fits an `i64`, but sums are
    /// easier to reason about in `i128`.
    session_open: i128,
}

/// Why a [`Sessions`] couldn't be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// A session's close isn't after its open.
    EmptySession,
    /// A session opens before the one before it closes.
    SessionsOutOfOrder,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySession => write!(f, "a session must close after it opens"),
            Self::SessionsOutOfOrder => {
                write!(
                    f,
                    "each session must open at or after the one before closes"
                )
            }
        }
    }
}

impl core::error::Error for SessionError {}

impl Sessions {
    /// Sessions from a list in time order. An empty list hides nothing.
    ///
    /// # Errors
    ///
    /// [`SessionError::EmptySession`] if a session doesn't close after it opens, and
    /// [`SessionError::SessionsOutOfOrder`] if one opens before the one before it closes.
    pub fn new(sessions: Vec<Session>) -> Result<Self, SessionError> {
        if sessions.iter().any(|session| session.close <= session.open) {
            return Err(SessionError::EmptySession);
        }
        if sessions
            .windows(2)
            .any(|pair| matches!(pair, [earlier, later] if later.open < earlier.close))
        {
            return Err(SessionError::SessionsOutOfOrder);
        }
        let mut entries = Vec::with_capacity(sessions.len());
        let mut session_open = sessions.first().map_or(0, |first| i128::from(first.open.0));
        for session in sessions {
            entries.push(Entry {
                session,
                session_open,
            });
            session_open += nanos_between(session.open, session.close);
        }
        Ok(Self { entries })
    }

    /// The sessions, in time order.
    pub fn iter(&self) -> impl Iterator<Item = Session> + '_ {
        self.entries.iter().map(|entry| entry.session)
    }

    /// The session time of `time`, in nanoseconds: `time` less the closed time between
    /// sessions before it. A time in a closed period gets the session time of the next open.
    #[must_use]
    pub fn session_time(&self, time: Timestamp) -> i64 {
        // The session time is between the first open and `time`, so it fits; see `Entry`.
        to_timestamp(self.session_nanos(time)).0
    }

    /// The time with session time `session_time`. It is never in a closed period: the session
    /// time a gap shares with the next open gives that open. Session times past the latest
    /// `Timestamp` give the latest one.
    #[must_use]
    pub fn time_at(&self, session_time: i64) -> Timestamp {
        to_timestamp(self.time_at_nanos(i128::from(session_time)))
    }

    /// [`Sessions::session_time`] as an `i128`, for arithmetic that mustn't overflow.
    pub(crate) fn session_nanos(&self, time: Timestamp) -> i128 {
        let opened = self
            .entries
            .partition_point(|entry| entry.session.open <= time);
        let Some(entry) = opened
            .checked_sub(1)
            .and_then(|last| self.entries.get(last))
        else {
            return i128::from(time.0);
        };
        // Time after the last session counts, so only an earlier session stops at its close.
        let counted = if opened < self.entries.len() {
            time.min(entry.session.close)
        } else {
            time
        };
        entry.session_open + nanos_between(entry.session.open, counted)
    }

    /// [`Sessions::time_at`] for an `i128` session time, without narrowing the answer.
    pub(crate) fn time_at_nanos(&self, session_time: i128) -> i128 {
        let opened = self
            .entries
            .partition_point(|entry| entry.session_open <= session_time);
        self.time_in(opened.checked_sub(1), session_time)
    }

    /// The earliest time with session time `session_time`, without narrowing the answer.
    ///
    /// It differs from [`Sessions::time_at_nanos`] only on the session time a gap shares with
    /// the next open: this gives the close before the gap. An end of a range belongs there,
    /// because the next open's bar is outside the range.
    pub(crate) fn end_at_nanos(&self, session_time: i128) -> i128 {
        let opened = self
            .entries
            .partition_point(|entry| entry.session_open < session_time);
        self.time_in(opened.checked_sub(1), session_time)
    }

    /// The time with session time `session_time`, counted from the open of the session at
    /// `index`, or `session_time` itself before the first session.
    fn time_in(&self, index: Option<usize>, session_time: i128) -> i128 {
        index
            .and_then(|index| self.entries.get(index))
            .map_or(session_time, |entry| {
                // `session_time` can be near the `i128` limits, and `session_open` below zero.
                let since_open = session_time.saturating_sub(entry.session_open);
                i128::from(entry.session.open.0).saturating_add(since_open)
            })
    }

    /// The position of the first session that closes after `time`, or the number of sessions
    /// if none does.
    pub(crate) fn first_closing_after(&self, time: Timestamp) -> usize {
        self.entries
            .partition_point(|entry| entry.session.close <= time)
    }

    /// The session at `index`, if there is one.
    pub(crate) fn get(&self, index: usize) -> Option<Session> {
        self.entries.get(index).map(|entry| entry.session)
    }

    /// How many sessions there are.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Nanoseconds from `from` to `to`. The difference of two `i64`s can overflow an `i64`.
fn nanos_between(from: Timestamp, to: Timestamp) -> i128 {
    i128::from(to.0) - i128::from(from.0)
}

/// Narrows `nanos` to a `Timestamp`, saturating at the earliest and latest ones.
pub(crate) fn to_timestamp(nanos: i128) -> Timestamp {
    let saturated = if nanos.is_negative() {
        i64::MIN
    } else {
        i64::MAX
    };
    Timestamp(i64::try_from(nanos).unwrap_or(saturated))
}

#[cfg(test)]
mod tests;
