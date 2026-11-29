//! The time scale, with ticks on calendar boundaries in UTC.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ScaleError, Span, Tick};
use crate::calendar::{Date, NANOS_PER_DAY, date_from_days, days_from_date};
use crate::column::Timestamp;

/// Maps timestamps to pixels in proportion, as on the x axis of a bar chart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeScale {
    // Invariant: `start` and `end` differ and the pixel span is finite.
    start: Timestamp,
    end: Timestamp,
    pixels: Span,
}

impl TimeScale {
    /// Creates a scale that maps `start` to `pixels.start` and `end` to `pixels.end`.
    ///
    /// # Errors
    ///
    /// [`ScaleError::EmptyDomain`] if `start` equals `end`, and [`ScaleError::NotFinite`] if
    /// an end of the pixel span is NaN or infinite.
    pub fn new(start: Timestamp, end: Timestamp, pixels: Span) -> Result<Self, ScaleError> {
        if start == end {
            return Err(ScaleError::EmptyDomain);
        }
        pixels.check_finite()?;
        Ok(Self { start, end, pixels })
    }

    /// The time the scale starts at.
    #[must_use]
    pub const fn start(&self) -> Timestamp {
        self.start
    }

    /// The time the scale ends at.
    #[must_use]
    pub const fn end(&self) -> Timestamp {
        self.end
    }

    /// The pixels the domain maps onto.
    #[must_use]
    pub const fn pixels(&self) -> Span {
        self.pixels
    }

    /// The pixel position of `time`. Times outside the domain map outside the pixel span.
    #[must_use]
    pub fn pixel_of(&self, time: Timestamp) -> f64 {
        let fraction = nanos_as_f64(nanos_between(self.start, time))
            / nanos_as_f64(nanos_between(self.start, self.end));
        self.pixels.at_fraction(fraction)
    }

    /// The time at pixel position `pixel`, rounded to the nearest nanosecond. Pixels far
    /// outside the span give the earliest or latest `Timestamp`, and NaN gives the start.
    #[must_use]
    pub fn time_at(&self, pixel: f64) -> Timestamp {
        let span = nanos_as_f64(nanos_between(self.start, self.end));
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the cast saturates, and the sum is clamped to the range of a Timestamp"
        )]
        let offset = libm::round(self.pixels.fraction_of(pixel) * span) as i128;
        let time = (i128::from(self.start.0) + offset).clamp(i64::MIN.into(), i64::MAX.into());
        Timestamp(i64::try_from(time).unwrap_or(i64::MAX))
    }

    /// About `target` ticks inside the domain, in ascending order.
    ///
    /// The ticks fall on round times in UTC: 1, 2 or 5 × 10ⁿ nanoseconds below a second; 1,
    /// 2, 5, 10, 15 or 30 seconds or minutes; 1, 2, 3, 6 or 12 hours; 1 or 2 days; Mondays;
    /// the first of every 1, 3 or 6 months; or years divisible by 1, 2 or 5 × 10ⁿ. The step is
    /// the shortest one at least `1 / target` of the domain long. Months and years count at
    /// their average length, so a domain of shorter ones can get a tick or two more.
    #[must_use]
    pub fn ticks(&self, target: usize) -> Vec<Tick<Timestamp>> {
        let (min, max) = (self.start.min(self.end), self.start.max(self.end));
        let Ok(parts) = i128::try_from(target) else {
            return Vec::new();
        };
        if parts == 0 {
            return Vec::new();
        }
        // Rounds up. Both are positive (`min_step` is at least 1 ns).
        let min_step = (nanos_between(min, max) + parts - 1) / parts;
        let step = TimeStep::at_least(min_step);
        let times = match step {
            TimeStep::Fixed { nanos, anchor, .. } => fixed_ticks(min, max, nanos, anchor),
            TimeStep::Months { every, .. } => month_ticks(min, max, every),
        };
        times
            .into_iter()
            .map(|time| Tick {
                value: time,
                label: step.label().format(time),
            })
            .collect()
    }
}

const SECOND: i64 = 1_000_000_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = NANOS_PER_DAY;
const WEEK: i64 = 7 * DAY;
// 1970-01-05 was the first Monday after the epoch. Week ticks count from it to fall on Mondays.
const FIRST_MONDAY: i64 = 4 * DAY;
// The Gregorian calendar's average year is 365.2425 days, and its average month a twelfth.
const AVERAGE_YEAR: i128 = 31_556_952_000_000_000;
const AVERAGE_MONTH: i128 = AVERAGE_YEAR / 12;

/// Steps from a second to two days, with the labels they get.
const CLOCK_STEPS: [(i64, TimeLabel); 19] = [
    (SECOND, TimeLabel::Second),
    (2 * SECOND, TimeLabel::Second),
    (5 * SECOND, TimeLabel::Second),
    (10 * SECOND, TimeLabel::Second),
    (15 * SECOND, TimeLabel::Second),
    (30 * SECOND, TimeLabel::Second),
    (MINUTE, TimeLabel::Minute),
    (2 * MINUTE, TimeLabel::Minute),
    (5 * MINUTE, TimeLabel::Minute),
    (10 * MINUTE, TimeLabel::Minute),
    (15 * MINUTE, TimeLabel::Minute),
    (30 * MINUTE, TimeLabel::Minute),
    (HOUR, TimeLabel::Minute),
    (2 * HOUR, TimeLabel::Minute),
    (3 * HOUR, TimeLabel::Minute),
    (6 * HOUR, TimeLabel::Minute),
    (12 * HOUR, TimeLabel::Minute),
    (DAY, TimeLabel::Date),
    (2 * DAY, TimeLabel::Date),
];

/// How far apart time ticks are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeStep {
    /// A fixed number of nanoseconds, counted from the `anchor` time.
    Fixed {
        nanos: i64,
        anchor: i64,
        label: TimeLabel,
    },
    /// A number of calendar months, counted from January of year 0.
    Months { every: i64, label: TimeLabel },
}

impl TimeStep {
    /// The shortest step that is at least `min_step` nanoseconds long.
    fn at_least(min_step: i128) -> Self {
        let fixed = |nanos, label| Self::Fixed {
            nanos,
            anchor: 0,
            label,
        };
        let mut power = 1;
        while power < SECOND {
            for nanos in [power, 2 * power, 5 * power] {
                if i128::from(nanos) >= min_step {
                    return fixed(nanos, TimeLabel::for_sub_second(nanos));
                }
            }
            power *= 10;
        }
        for (nanos, label) in CLOCK_STEPS {
            if i128::from(nanos) >= min_step {
                return fixed(nanos, label);
            }
        }
        if i128::from(WEEK) >= min_step {
            return Self::Fixed {
                nanos: WEEK,
                anchor: FIRST_MONDAY,
                label: TimeLabel::Date,
            };
        }
        Self::calendar(min_step)
    }

    /// The shortest step of whole months or years that is at least `min_step` long.
    fn calendar(min_step: i128) -> Self {
        for every in [1, 3, 6] {
            if i128::from(every) * AVERAGE_MONTH >= min_step {
                return Self::Months {
                    every,
                    label: TimeLabel::Month,
                };
            }
        }
        // A Timestamp spans 584 years, so 1000 years is always enough.
        let years = [1, 2, 5, 10, 20, 50, 100, 200, 500]
            .into_iter()
            .find(|&years| i128::from(years) * AVERAGE_YEAR >= min_step)
            .unwrap_or(1000);
        Self::Months {
            every: 12 * years,
            label: TimeLabel::Year,
        }
    }

    const fn label(self) -> TimeLabel {
        match self {
            Self::Fixed { label, .. } | Self::Months { label, .. } => label,
        }
    }
}

/// The parts of a time a tick label shows, chosen by the step: a label shows everything that
/// can differ between neighbouring ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeLabel {
    /// `2026`
    Year,
    /// `2026-03`
    Month,
    /// `2026-03-15`
    Date,
    /// `14:30`
    Minute,
    /// `14:30:15`
    Second,
    /// `14:30:15.250`
    Millisecond,
    /// `14:30:15.250125`
    Microsecond,
    /// `14:30:15.250125375`
    Nanosecond,
}

impl TimeLabel {
    const fn for_sub_second(step: i64) -> Self {
        if step < 1_000 {
            Self::Nanosecond
        } else if step < 1_000_000 {
            Self::Microsecond
        } else {
            Self::Millisecond
        }
    }

    fn format(self, time: Timestamp) -> String {
        let Date { year, month, day } = date_from_days(time.0.div_euclid(DAY));
        let time_of_day = time.0.rem_euclid(DAY);
        let hour = time_of_day / HOUR;
        let minute = time_of_day / MINUTE % 60;
        let second = time_of_day / SECOND % 60;
        let nanos = time_of_day % SECOND;
        match self {
            Self::Year => format!("{year:04}"),
            Self::Month => format!("{year:04}-{month:02}"),
            Self::Date => format!("{year:04}-{month:02}-{day:02}"),
            Self::Minute => format!("{hour:02}:{minute:02}"),
            Self::Second => format!("{hour:02}:{minute:02}:{second:02}"),
            Self::Millisecond => {
                let millis = nanos / 1_000_000;
                format!("{hour:02}:{minute:02}:{second:02}.{millis:03}")
            }
            Self::Microsecond => {
                let micros = nanos / 1_000;
                format!("{hour:02}:{minute:02}:{second:02}.{micros:06}")
            }
            Self::Nanosecond => format!("{hour:02}:{minute:02}:{second:02}.{nanos:09}"),
        }
    }
}

/// Times from `min` to `max` that are a whole number of `step`s after `anchor`.
fn fixed_ticks(min: Timestamp, max: Timestamp, step: i64, anchor: i64) -> Vec<Timestamp> {
    let (step, anchor) = (i128::from(step), i128::from(anchor));
    let min_from_anchor = i128::from(min.0) - anchor;
    // The first whole step at or after `min`: `div_euclid` rounds down, so negate to round up.
    let first = anchor - (-min_from_anchor).div_euclid(step) * step;
    let mut times = Vec::new();
    let mut time = first;
    while let Ok(nanos) = i64::try_from(time) {
        if nanos > max.0 {
            break;
        }
        times.push(Timestamp(nanos));
        time += step;
    }
    times
}

/// Starts of months from `min` to `max` whose number since January of year 0 divides by
/// `every`.
fn month_ticks(min: Timestamp, max: Timestamp, every: i64) -> Vec<Timestamp> {
    let date = date_from_days(min.0.div_euclid(DAY));
    let month_of_min = date.year * 12 + date.month - 1;
    let mut month = month_of_min + (every - month_of_min.rem_euclid(every)) % every;
    // If `month_of_min` was already a multiple of `every`, `month` is the month `min` falls
    // in, which can start before it.
    if month_start(month) < i128::from(min.0) {
        month += every;
    }
    let mut times = Vec::new();
    // Every start from here on is at or after `min`, so it fits in a Timestamp until it
    // passes `max`.
    while let Ok(start) = i64::try_from(month_start(month)) {
        if start > max.0 {
            break;
        }
        times.push(Timestamp(start));
        month += every;
    }
    times
}

/// The time the `month`th month since January of year 0 starts. It can be later than the last
/// `Timestamp`, so it's an `i128`.
fn month_start(month: i64) -> i128 {
    let date = Date {
        year: month.div_euclid(12),
        month: month.rem_euclid(12) + 1,
        day: 1,
    };
    i128::from(days_from_date(date)) * i128::from(DAY)
}

/// Nanoseconds from `from` to `to`. The difference of two `i64`s can overflow an `i64`.
fn nanos_between(from: Timestamp, to: Timestamp) -> i128 {
    i128::from(to.0) - i128::from(from.0)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a time only needs to map to within a fraction of a pixel"
)]
const fn nanos_as_f64(nanos: i128) -> f64 {
    nanos as f64
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests;
