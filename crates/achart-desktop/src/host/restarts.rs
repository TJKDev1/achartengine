//! When the host updates and starts again the sources that it runs outside the workspace (ADR 0102,
//! ADR 0107).

use achart_core::Timestamp;

pub(super) const SECOND: i64 = 1_000_000_000;

/// How long an instance goes without an update when nothing waits for it, so it can time its
/// own reconnect.
pub(super) const UPDATE_EVERY: i64 = SECOND;

/// The longest wait before a failed instance starts again, and how long one has to have run for its
/// failure to count as the first.
pub(super) const LONGEST_WAIT: i64 = 60 * SECOND;

/// The failures in a row of a source that the host starts again.
///
/// An instance that ran for less than [`LONGEST_WAIT`] before it failed adds one to the failures
/// before it, however well it ran until then. So a source that fails right after each start waits
/// longer and longer. One that ran for longer starts the count again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Failures(u32);

impl Failures {
    /// Counts the failure at `now` of an instance that started at `started_at`, and returns how
    /// long to wait: 1 second after the first, then twice as long each time, up to
    /// [`LONGEST_WAIT`].
    pub(super) fn count(&mut self, started_at: Timestamp, now: Timestamp) -> Wait {
        let ran_long = now.0.saturating_sub(started_at.0) >= LONGEST_WAIT;
        let before = if ran_long { 0 } else { self.0 };
        self.0 = before.saturating_add(1);
        let nanos = 2_i64
            .checked_pow(before)
            .and_then(|factor| factor.checked_mul(SECOND))
            .map_or(LONGEST_WAIT, |wait| wait.min(LONGEST_WAIT));
        Wait {
            retry_at: Timestamp(now.0.saturating_add(nanos)),
            seconds: nanos / SECOND,
        }
    }
}

/// The wait after a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Wait {
    /// The instance starts again in the first step at or after this.
    pub(super) retry_at: Timestamp,
    /// How long that is from the failure, for a line in the log.
    pub(super) seconds: i64,
}

#[cfg(test)]
mod tests {
    use super::{Failures, SECOND, Wait};
    use achart_core::Timestamp;

    fn at(seconds: i64) -> Timestamp {
        Timestamp(seconds * SECOND)
    }

    #[test]
    fn the_waits_double_up_to_a_minute() {
        let mut failures = Failures::default();
        let mut now = 100;
        let mut waits = Vec::new();
        for _ in 0..40 {
            let Wait { retry_at, seconds } = failures.count(at(now), at(now));
            assert_eq!(retry_at, at(now + seconds));
            waits.push(seconds);
            now += seconds;
        }
        assert_eq!(waits[..8], [1, 2, 4, 8, 16, 32, 60, 60]);
        assert!(waits[8..].iter().all(|&wait| wait == 60));
        let mut failures = Failures(u32::MAX);
        assert_eq!(failures.count(at(0), at(0)).seconds, 60);
        assert_eq!(failures, Failures(u32::MAX));
    }

    #[test]
    fn only_a_minute_without_a_failure_starts_the_count_again() {
        let mut failures = Failures::default();
        for expected in [1, 2, 4] {
            // It ran well for almost a minute each time.
            assert_eq!(failures.count(at(0), at(59)).seconds, expected);
        }
        assert_eq!(failures.count(at(0), at(60)).seconds, 1);
        assert_eq!(failures.count(at(0), at(0)).seconds, 2);
    }
}
