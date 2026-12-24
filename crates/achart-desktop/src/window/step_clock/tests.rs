use std::time::Duration;

use achart_core::Timestamp;

use super::StepClock;
use crate::window::monotonic_now;

const SECOND: i64 = 1_000_000_000;
const HOUR: i64 = 3600 * SECOND;

/// The steps' times, in nanoseconds, for steps each taken so many seconds after the first on the
/// clock that never goes back, with the wall clock at so many nanoseconds.
fn times(steps: &[(u64, i64)]) -> Vec<i64> {
    let start = monotonic_now();
    let mut clock = StepClock::default();
    steps
        .iter()
        .map(|&(seconds, wall)| {
            let Timestamp(time) = clock.step(wall, start + Duration::from_secs(seconds));
            time
        })
        .collect()
}

#[test]
fn steps_have_the_wall_clocks_time_while_it_goes_forward() {
    let steps = [(0, HOUR), (1, HOUR + SECOND), (3, HOUR + 3 * SECOND)];
    assert_eq!(times(&steps), steps.map(|(_, wall)| wall));
    assert_eq!(times(&[(0, -5)]), [-5], "before the epoch");
}

#[test]
fn time_goes_on_after_the_clock_is_set_back() {
    let back = [
        (0, 2 * HOUR),
        (1, HOUR + SECOND),
        (31, HOUR + 31 * SECOND),
        (32, 2 * HOUR + 40 * SECOND),
    ];
    assert_eq!(
        times(&back),
        [
            2 * HOUR,
            2 * HOUR + SECOND,
            2 * HOUR + 31 * SECOND,
            2 * HOUR + 40 * SECOND,
        ],
        "at its own pace, until the wall clock is ahead again"
    );
}

#[test]
fn a_clock_set_forward_and_back_leaves_the_steps_ahead_of_it() {
    let jumped = [
        (0, HOUR),
        (1, 5 * HOUR),
        (2, HOUR + 2 * SECOND),
        (3, HOUR + 3 * SECOND),
    ];
    assert_eq!(
        times(&jumped),
        [HOUR, 5 * HOUR, 5 * HOUR + SECOND, 5 * HOUR + 2 * SECOND]
    );
}

#[test]
fn time_asleep_counts_once_the_wall_clock_is_ahead() {
    // `Instant` stands still while a Mac sleeps, and the wall clock doesn't.
    let slept = [(0, HOUR), (1, HOUR + SECOND), (2, 3 * HOUR)];
    assert_eq!(times(&slept), [HOUR, HOUR + SECOND, 3 * HOUR]);
    let slept_after_a_set_back = [(0, 2 * HOUR), (1, HOUR), (2, 4 * HOUR)];
    assert_eq!(
        times(&slept_after_a_set_back),
        [2 * HOUR, 2 * HOUR + SECOND, 4 * HOUR]
    );
}

#[test]
fn each_step_is_later_than_the_one_before() {
    let still = [(0, HOUR), (0, HOUR), (0, HOUR - 1)];
    assert_eq!(times(&still), [HOUR, HOUR + 1, HOUR + 2]);
    let end = [(0, i64::MAX), (1, 0)];
    assert_eq!(times(&end), [i64::MAX, i64::MAX], "at the end of time");
}
