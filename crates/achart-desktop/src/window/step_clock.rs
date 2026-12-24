//! The time of each step the event loop takes.

use std::time::Instant;

use achart_core::Timestamp;

use super::step_time;

/// Gives each step the wall clock's time, or while that is behind the last step's, the last time
/// and what has passed since on a clock that never goes back (ADR 0053).
#[derive(Debug, Default)]
pub(super) struct StepClock {
    /// The latest step's time, and when it was taken.
    last: Option<(Timestamp, Instant)>,
}

impl StepClock {
    /// The time of a step taken at `now`, when the wall clock reads `wall`, nanoseconds since the
    /// Unix epoch. It is later than the time of the step before.
    pub(super) fn step(&mut self, wall: i64, now: Instant) -> Timestamp {
        let time = match self.last {
            Some((last, at)) if wall <= last.0 => {
                let passed = now.saturating_duration_since(at).as_nanos();
                let passed = i64::try_from(passed).unwrap_or(i64::MAX);
                step_time(last.0.saturating_add(passed), Some(last))
            }
            Some(_) | None => Timestamp(wall),
        };
        self.last = Some((time, now));
        time
    }
}

#[cfg(test)]
mod tests;
