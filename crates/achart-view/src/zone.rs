//! The display time zone, as the UTC offsets it uses and the times they change.
//!
//! Timestamps are UTC (DESIGN §5), and a zone only changes how they are shown: where time ticks
//! fall and what their labels say. The engine bundles no zone rules. The app builds a
//! [`ZoneOffsets`] from the OS or a time zone library for the range it shows.

use alloc::vec::Vec;
use core::fmt;

use achart_core::Timestamp;
use achart_core::calendar::NANOS_PER_DAY;

/// The UTC offsets of a display time zone over time.
///
/// It is an offset that holds from the earliest `Timestamp`, and a list of changes to it. UTC
/// is [`ZoneOffsets::UTC`], and a zone without daylight saving is [`ZoneOffsets::fixed`].
///
/// ```
/// use achart_core::Timestamp;
/// use achart_view::{OffsetChange, ZoneOffsets};
///
/// // New York in 2026: UTC-5, then UTC-4 from 2026-03-08 07:00 UTC.
/// let new_york = ZoneOffsets::new(
///     -5 * 3600,
///     vec![OffsetChange { at: Timestamp(1_772_953_200_000_000_000), offset_seconds: -4 * 3600 }],
/// )?;
/// assert_eq!(new_york.offset_seconds_at(Timestamp(1_772_953_200_000_000_000)), -4 * 3600);
/// # Ok::<(), achart_view::ZoneError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneOffsets {
    // Invariant: every offset is less than a day away from zero, in either direction.
    initial_offset_seconds: i32,
    // Invariant: in strictly ascending order of `at`.
    changes: Vec<OffsetChange>,
}

/// The time a zone's UTC offset changes, and the offset from then on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OffsetChange {
    /// The first instant with the new offset.
    pub at: Timestamp,
    /// Seconds to add to UTC to get local time: `-18000` for UTC-5, `20700` for UTC+05:45.
    pub offset_seconds: i32,
}

/// Why a [`ZoneOffsets`] couldn't be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneError {
    /// An offset is a day or more away from UTC. Real zones have stayed within 16 hours.
    OffsetOutOfRange,
    /// Two changes are out of order or at the same instant.
    ChangesOutOfOrder,
}

impl fmt::Display for ZoneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OffsetOutOfRange => write!(f, "a UTC offset must be less than a day"),
            Self::ChangesOutOfOrder => {
                write!(f, "offset changes must be in ascending order of time")
            }
        }
    }
}

impl core::error::Error for ZoneError {}

const SECONDS_PER_DAY: i32 = 86_400;
/// The length of a second in nanoseconds, the unit of a `Timestamp`.
pub(crate) const NANOS_PER_SECOND: i64 = 1_000_000_000;

impl ZoneOffsets {
    /// Coordinated Universal Time: offset zero, which never changes.
    pub const UTC: Self = Self {
        initial_offset_seconds: 0,
        changes: Vec::new(),
    };

    /// A zone with `initial_offset_seconds` until the first change, then the offset of each
    /// change in turn.
    ///
    /// # Errors
    ///
    /// [`ZoneError::OffsetOutOfRange`] if an offset is a day or more from zero, and
    /// [`ZoneError::ChangesOutOfOrder`] unless each change is later than the one before.
    pub fn new(initial_offset_seconds: i32, changes: Vec<OffsetChange>) -> Result<Self, ZoneError> {
        let offsets = changes.iter().map(|change| change.offset_seconds);
        if core::iter::once(initial_offset_seconds)
            .chain(offsets)
            .any(|offset| offset.unsigned_abs() >= SECONDS_PER_DAY.unsigned_abs())
        {
            return Err(ZoneError::OffsetOutOfRange);
        }
        let later_changes = changes.iter().skip(1);
        if changes
            .iter()
            .zip(later_changes)
            .any(|(earlier, later)| earlier.at >= later.at)
        {
            return Err(ZoneError::ChangesOutOfOrder);
        }
        Ok(Self {
            initial_offset_seconds,
            changes,
        })
    }

    /// A zone whose offset never changes.
    ///
    /// # Errors
    ///
    /// [`ZoneError::OffsetOutOfRange`] if the offset is a day or more from zero.
    pub fn fixed(offset_seconds: i32) -> Result<Self, ZoneError> {
        Self::new(offset_seconds, Vec::new())
    }

    /// The offset before the first change.
    #[must_use]
    pub const fn initial_offset_seconds(&self) -> i32 {
        self.initial_offset_seconds
    }

    /// The changes, in ascending order of time.
    #[must_use]
    pub fn changes(&self) -> &[OffsetChange] {
        &self.changes
    }

    /// The offset in seconds that applies at `time`. A change applies from its own instant.
    #[must_use]
    pub fn offset_seconds_at(&self, time: Timestamp) -> i32 {
        let applied = self.changes.partition_point(|change| change.at <= time);
        applied
            .checked_sub(1)
            .and_then(|last| self.changes.get(last))
            .map_or(self.initial_offset_seconds, |change| change.offset_seconds)
    }

    /// Whether another instant has the same local time as `time` in this zone.
    ///
    /// That happens in the hour after clocks go back. The check is exact to the nanosecond:
    /// when clocks go back an hour at 03:00, 02:00 and 02:59:59.999999999 repeat but 03:00
    /// doesn't. A time in an hour that clocks skip repeats nothing.
    #[must_use]
    pub fn local_time_repeats(&self, time: Timestamp) -> bool {
        let instant = i128::from(time.0);
        let local = instant + offset_nanos(self.offset_seconds_at(time));
        // Offsets are less than a day from zero, so an instant with the same local time is
        // less than two days from `time`.
        let two_days = 2 * NANOS_PER_DAY;
        let min = Timestamp(time.0.saturating_sub(two_days));
        let max = Timestamp(time.0.saturating_add(two_days));
        self.stretches(min, max).iter().any(|stretch| {
            let same_local = local - offset_nanos(stretch.offset_seconds);
            let in_stretch = i128::from(stretch.first.0)..=i128::from(stretch.last.0);
            same_local != instant && in_stretch.contains(&same_local)
        })
    }

    /// The parts of `min..=max` that each have one offset, in order. `min` must not be after
    /// `max`.
    pub(crate) fn stretches(&self, min: Timestamp, max: Timestamp) -> Vec<Stretch> {
        let mut stretches = Vec::new();
        let mut first = min;
        let mut offset_seconds = self.offset_seconds_at(min);
        let applied = self.changes.partition_point(|change| change.at <= min);
        let later = self.changes.get(applied..).unwrap_or_default();
        for change in later.iter().take_while(|change| change.at <= max) {
            // `change.at` is after `min`, so it is above `i64::MIN`.
            let last = Timestamp(change.at.0 - 1);
            stretches.push(Stretch {
                first,
                last,
                offset_seconds,
            });
            first = change.at;
            offset_seconds = change.offset_seconds;
        }
        stretches.push(Stretch {
            first,
            last: max,
            offset_seconds,
        });
        stretches
    }

    /// The earliest UTC time whose local time is `local_nanos` or later, both in nanoseconds
    /// since the epoch.
    ///
    /// When clocks skip `local_nanos`, that is the instant they skip past it. When they show it
    /// twice, it is the first time. Near the ends of the `Timestamp` range the answer can be
    /// outside it, so it's an `i128`.
    pub(crate) fn first_reaching(&self, local_nanos: i128) -> i128 {
        // Local time is less than a day ahead of UTC, so a stretch that ends a day or more
        // before `local_nanos` never reaches it. Skip those.
        let too_early = local_nanos - i128::from(NANOS_PER_DAY);
        let skipped = self
            .changes
            .partition_point(|change| i128::from(change.at.0) <= too_early);
        let previous = skipped
            .checked_sub(1)
            .and_then(|last| self.changes.get(last));
        let mut start = previous.map_or(i128::MIN, |change| i128::from(change.at.0));
        let mut offset_seconds =
            previous.map_or(self.initial_offset_seconds, |change| change.offset_seconds);
        let later = self.changes.get(skipped..).unwrap_or_default();
        // Within one offset, local time grows with UTC time, so each stretch either reaches
        // `local_nanos` at `local_nanos - offset` or, if it starts later, at its own start.
        for change in later {
            let reached = start.max(local_nanos - offset_nanos(offset_seconds));
            let end = i128::from(change.at.0);
            if reached < end {
                return reached;
            }
            start = end;
            offset_seconds = change.offset_seconds;
        }
        start.max(local_nanos - offset_nanos(offset_seconds))
    }
}

/// Part of a time range in which a zone's offset doesn't change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stretch {
    pub(crate) first: Timestamp,
    pub(crate) last: Timestamp,
    pub(crate) offset_seconds: i32,
}

/// The day number since 1970-01-01 and the nanoseconds since midnight of `time` in local time.
///
/// The offset is less than a day, so neither part can overflow, even at the ends of the
/// `Timestamp` range.
pub(crate) fn local_day_and_time(time: Timestamp, offset_seconds: i32) -> (i64, i64) {
    let time_of_day =
        time.0.rem_euclid(NANOS_PER_DAY) + i64::from(offset_seconds) * NANOS_PER_SECOND;
    (
        time.0.div_euclid(NANOS_PER_DAY) + time_of_day.div_euclid(NANOS_PER_DAY),
        time_of_day.rem_euclid(NANOS_PER_DAY),
    )
}

/// An offset in nanoseconds.
pub(crate) fn offset_nanos(offset_seconds: i32) -> i128 {
    i128::from(offset_seconds) * i128::from(NANOS_PER_SECOND)
}

#[cfg(test)]
mod tests;
