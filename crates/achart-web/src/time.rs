//! Times as a page gives them, JS numbers of milliseconds since the Unix epoch, and as the engine
//! keeps them, nanoseconds (ADR 0068).

use achart_core::{ColumnValues, Dataset, Timestamp};

/// 2^63, one past `i64::MAX`: no `Timestamp` counts this many nanoseconds. It is the `f64`
/// nearest to the literal.
const NANOS_LIMIT: f64 = 9_223_372_036_854_776_000.0;

/// `millis`, milliseconds since the Unix epoch, rounded to the nearest nanosecond. `None` if it
/// isn't finite or falls outside the years 1677 to 2262, which an `i64` of nanoseconds can't
/// count.
///
/// A JS time in milliseconds holds 53 bits, so a fraction of a millisecond today keeps about a
/// quarter of a microsecond; the rounding picks the nearest nanosecond to what it holds.
#[must_use]
pub fn from_millis(millis: f64) -> Option<Timestamp> {
    let nanos = (millis * 1e6).round();
    // `contains` is false for NaN.
    if !(-NANOS_LIMIT..NANOS_LIMIT).contains(&nanos) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "`nanos` is a whole number in the range of an i64"
    )]
    Some(Timestamp(nanos as i64))
}

/// `time` in milliseconds since the Unix epoch, as a page reads times.
#[expect(
    clippy::cast_precision_loss,
    reason = "a JS time holds 53 bits, which keep a time today to a quarter of a microsecond"
)]
pub(crate) fn to_millis(time: Timestamp) -> f64 {
    time.0 as f64 / 1e6
}

/// The key times of `dataset`'s rows, or none if its key isn't a time column.
pub(crate) fn key_times(dataset: &Dataset) -> &[Timestamp] {
    match dataset.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => times,
        Some(
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
        )
        | None => &[],
    }
}

/// The time to step at when the page's clock reads `millis`, after a step at `last`: the clock's
/// time, or a nanosecond after `last` if the clock went back, stood still or isn't a time,
/// because a graph's steps mustn't go back (ADR 0053).
pub(crate) fn step_time(millis: f64, last: Option<Timestamp>) -> Timestamp {
    match (from_millis(millis), last) {
        (Some(now), Some(last)) if now > last => now,
        (Some(now), None) => now,
        (Some(_) | None, Some(last)) => Timestamp(last.0.saturating_add(1)),
        (None, None) => Timestamp(0),
    }
}

#[cfg(test)]
mod tests {
    use super::{from_millis, step_time, to_millis};
    use achart_core::Timestamp;

    #[test]
    fn milliseconds_round_to_the_nearest_nanosecond() {
        let cases = [
            (0.0, Some(0), "the epoch"),
            (1.5, Some(1_500_000), "a millisecond and a half"),
            (-2.0, Some(-2_000_000), "before the epoch"),
            (0.000_000_4, Some(0), "under half a nanosecond rounds down"),
            (0.000_000_6, Some(1), "over half a nanosecond rounds up"),
            (
                1_700_000_000_000.0,
                Some(1_700_000_000_000_000_000),
                "November 2023",
            ),
            (
                9_000_000_000_000.0,
                Some(9_000_000_000_000_000_000),
                "the year 2255",
            ),
            (9_223_372_036_855.0, None, "past what an i64 counts"),
            (-9_223_372_036_855.0, None, "before what an i64 counts"),
            (f64::NAN, None, "not a number"),
            (f64::INFINITY, None, "infinity"),
            (f64::NEG_INFINITY, None, "minus infinity"),
        ];
        for (millis, nanos, case) in cases {
            assert_eq!(from_millis(millis), nanos.map(Timestamp), "{case}");
        }
    }

    #[test]
    #[expect(clippy::float_cmp, reason = "the milliseconds are exact")]
    fn nanoseconds_read_back_as_milliseconds() {
        assert_eq!(
            to_millis(Timestamp(1_500_000)),
            1.5,
            "a millisecond and a half"
        );
        assert_eq!(to_millis(Timestamp(-2_000_000)), -2.0, "before the epoch");
    }

    #[test]
    fn steps_never_go_back() {
        let cases = [
            (5.0, None, 5_000_000, "the first step at the clock's time"),
            (5.0, Some(4_000_000), 5_000_000, "the clock moved on"),
            (5.0, Some(5_000_000), 5_000_001, "the clock stood still"),
            (5.0, Some(6_000_000), 6_000_001, "the clock went back"),
            (f64::NAN, Some(6_000_000), 6_000_001, "no time after a step"),
            (f64::NAN, None, 0, "no time and no step"),
            (5.0, Some(i64::MAX), i64::MAX, "the last nanosecond stays"),
        ];
        for (millis, last, nanos, case) in cases {
            assert_eq!(
                step_time(millis, last.map(Timestamp)),
                Timestamp(nanos),
                "{case}"
            );
        }
    }
}
