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
/// session's close it is the time less the first open's lead on the origin, which
/// [`Sessions::new`] doesn't give it. Between two sessions it stands still, so every time in
/// the gap, and the next session's open, share one session time. After the last session time
/// counts again, so a chart scrolled past its last session shows ordinary empty time. The
/// caller supplies sessions that cover the range it shows.
///
/// A frame carries only the sessions it needs, and starts their session time where the full list
/// has it, its *origin*, so every time maps as it does in the full list
/// ([`Sessions::between`], [`Sessions::with_origin`]). Before the first open, session time runs
/// up to the origin.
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
    /// The session time of `session.open`: the origin, plus the open time of every session
    /// before this one. The origin is an `i64` at or before the first open, so this stays
    /// between the origin and the open and fits an `i64`, but sums are easier to reason about
    /// in `i128`.
    session_open: i128,
}

/// Why a [`Sessions`] couldn't be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// A session's close isn't after its open.
    EmptySession,
    /// A session opens before the one before it closes.
    SessionsOutOfOrder,
    /// The origin is after the first session's open: session time can't run ahead of time.
    OriginAfterOpen,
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
            Self::OriginAfterOpen => {
                write!(f, "the origin must not be after the first session's open")
            }
        }
    }
}

impl core::error::Error for SessionError {}

impl Sessions {
    /// Sessions from a list in time order. An empty list hides nothing.
    ///
    /// The first open is the origin, which leaves no room to add older sessions in front, so a
    /// chart's long-lived list uses [`Sessions::with_origin`] with an early origin instead (0 for
    /// data after 1970).
    ///
    /// # Errors
    ///
    /// [`SessionError::EmptySession`] if a session doesn't close after it opens, and
    /// [`SessionError::SessionsOutOfOrder`] if one opens before the one before it closes.
    pub fn new(sessions: Vec<Session>) -> Result<Self, SessionError> {
        let origin = sessions.first().map_or(0, |first| first.open.0);
        Self::with_origin(sessions, origin)
    }

    /// Sessions from a list in time order, the first of which opens at session time `origin`.
    ///
    /// They are a part of a longer list cut out by [`Sessions::between`], and `origin` is the
    /// session time the longer list gives the first one's open, its
    /// [`origin`](Sessions::origin). A list that starts at the first session has its first open
    /// as its origin, as [`Sessions::new`] gives it. An empty list hides nothing and ignores
    /// `origin`.
    ///
    /// # Errors
    ///
    /// As [`Sessions::new`], and [`SessionError::OriginAfterOpen`] if `origin` is after the first
    /// session's open.
    pub fn with_origin(sessions: Vec<Session>, origin: i64) -> Result<Self, SessionError> {
        if sessions.iter().any(|session| session.close <= session.open) {
            return Err(SessionError::EmptySession);
        }
        if sessions
            .windows(2)
            .any(|pair| matches!(pair, [earlier, later] if later.open < earlier.close))
        {
            return Err(SessionError::SessionsOutOfOrder);
        }
        if sessions.first().is_some_and(|first| origin > first.open.0) {
            return Err(SessionError::OriginAfterOpen);
        }
        let mut entries = Vec::with_capacity(sessions.len());
        let mut session_open = i128::from(origin);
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

    /// The session `time` is in, the last that opens at or before it, with the session before
    /// that one if there is one, or `None` before the first open. A time in the closed gap
    /// after a session, or after the last session, is in the session before it.
    #[must_use]
    pub fn opened_by(&self, time: Timestamp) -> Option<(Session, Option<Session>)> {
        let opened = self
            .entries
            .partition_point(|entry| entry.session.open <= time);
        let current = self.entries.get(opened.checked_sub(1)?)?.session;
        let previous = opened
            .checked_sub(2)
            .and_then(|index| self.entries.get(index))
            .map(|entry| entry.session);
        Some((current, previous))
    }

    /// The last session, or `None` if there are none.
    #[must_use]
    pub fn last(&self) -> Option<Session> {
        self.entries.last().map(|entry| entry.session)
    }

    /// The session time of the first session's open, or `None` if there are no sessions.
    #[must_use]
    pub fn origin(&self) -> Option<i64> {
        // The first entry's session time is the origin it was built with, an `i64`.
        self.entries
            .first()
            .map(|first| to_timestamp(first.session_open).0)
    }

    /// The sessions needed to map every time from `from` to `to` as these do: the last session
    /// that opens at or before `from`, those that open after it up to `to`, and the first that
    /// opens after `to`, with the session time these give the first one's open as the origin.
    /// `from` and `to` may come in either order.
    ///
    /// Session times, and so a [`SessionScale`](crate::SessionScale)'s pixels, are the same in
    /// both for every time in the range. A frame carries these instead of every session the host
    /// has (ADR 0065).
    #[must_use]
    pub fn between(&self, from: Timestamp, to: Timestamp) -> Self {
        let (from, to) = (from.min(to), from.max(to));
        let first = self
            .entries
            .partition_point(|entry| entry.session.open <= from)
            .saturating_sub(1);
        let after = self
            .entries
            .partition_point(|entry| entry.session.open <= to);
        let end = after.saturating_add(1).min(self.entries.len());
        Self {
            entries: self.entries.get(first..end).unwrap_or_default().to_vec(),
        }
    }

    /// The session time of `time`, in nanoseconds: `time` less the closed time between
    /// sessions before it, and less the first open's lead on the origin. A time in a closed
    /// period gets the session time of the next open. Session times before the earliest
    /// `Timestamp` give the earliest one.
    #[must_use]
    pub fn session_time(&self, time: Timestamp) -> i64 {
        to_timestamp(self.session_nanos(time)).0
    }

    /// The time with session time `session_time`. It is never in a closed period: the session
    /// time a gap shares with the next open gives that open. Session times past the latest
    /// `Timestamp` give the latest one.
    #[must_use]
    pub fn time_at(&self, session_time: i64) -> Timestamp {
        to_timestamp(self.time_at_nanos(i128::from(session_time)))
    }

    /// The earliest time with session time `session_time`, which for one a gap shares with the
    /// next open is the close before the gap.
    pub(crate) fn end_at(&self, session_time: i64) -> Timestamp {
        to_timestamp(self.end_at_nanos(i128::from(session_time)))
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
            // Before the first open, time counts up to the origin.
            return self.entries.first().map_or(i128::from(time.0), |first| {
                first.session_open - nanos_between(time, first.session.open)
            });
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
    /// `index`, or back from the first open before the first session.
    fn time_in(&self, index: Option<usize>, session_time: i128) -> i128 {
        index
            .and_then(|index| self.entries.get(index))
            .or_else(|| self.entries.first())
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
