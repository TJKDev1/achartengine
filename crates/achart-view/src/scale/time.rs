//! The time scale, with ticks on calendar boundaries in UTC.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ScaleError, Span, Tick};
use achart_core::Timestamp;
use achart_core::calendar::{Date, NANOS_PER_DAY, date_from_days, days_from_date};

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
            reason = "the cast saturates, and so does the sum below"
        )]
        let offset = libm::round(self.pixels.fraction_of(pixel) * span) as i128;
        let time = i128::from(self.start.0).saturating_add(offset);
        let past_the_range = if time.is_negative() {
            i64::MIN
        } else {
            i64::MAX
        };
        Timestamp(i64::try_from(time).unwrap_or(past_the_range))
    }

    /// About `target` ticks inside the domain, in ascending order, on round times in UTC. A
    /// tick on `start` or `end` counts. There are never more than `target + 1`.
    ///
    /// The step is the shortest one at least `1 / target` of the domain long. Below a second
    /// steps are 1, 2 or 5 × 10ⁿ nanoseconds; then come clock steps up to two days, weeks
    /// starting on Mondays, months starting on the first, and round years. Months and years
    /// count at their average length.
    #[must_use]
    pub fn ticks(&self, target: usize) -> Vec<Tick<Timestamp>> {
        let (min, max) = (self.start.min(self.end), self.start.max(self.end));
        let Ok(parts) = i128::try_from(target) else {
            return Vec::new();
        };
        if parts == 0 {
            return Vec::new();
        }
        // Divide rounding up, so the step is never shorter than the domain over `target`. The
        // domain is at least 1 ns long, so `min_step` is at least 1.
        let min_step = (nanos_between(min, max) + parts - 1) / parts;
        let step = TimeStep::at_least(min_step);
        let limit = target.saturating_add(1);
        let times = match step {
            TimeStep::Fixed { nanos, anchor, .. } => fixed_ticks(min, max, nanos, anchor, limit),
            TimeStep::Months { every, .. } => month_ticks(min, max, every, limit),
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
const WEEK: i64 = 7 * NANOS_PER_DAY;
// 1970-01-05 was the first Monday after the epoch. Week ticks count from it to fall on Mondays.
const FIRST_MONDAY: i64 = 4 * NANOS_PER_DAY;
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
    (NANOS_PER_DAY, TimeLabel::Date),
    (2 * NANOS_PER_DAY, TimeLabel::Date),
];

/// How far apart time ticks are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeStep {
    /// A fixed length of time.
    Fixed {
        /// The length in nanoseconds.
        nanos: i64,
        /// A time a tick falls on, as nanoseconds since the epoch.
        anchor: i64,
        label: TimeLabel,
    },
    /// Whole calendar months, counted from January of year 0.
    Months {
        /// How many months apart the ticks are.
        every: i64,
        label: TimeLabel,
    },
}

impl TimeStep {
    /// The shortest step that is at least `min_step` nanoseconds long.
    fn at_least(min_step: i128) -> Self {
        let fixed = |nanos, label| Self::Fixed {
            nanos,
            anchor: 0,
            label,
        };
        // 10^0 to 10^8 ns: every power of ten below a second.
        for exponent in 0..9 {
            let power = 10_i64.pow(exponent);
            for nanos in [power, 2 * power, 5 * power] {
                if i128::from(nanos) >= min_step {
                    return fixed(nanos, TimeLabel::for_sub_second(nanos));
                }
            }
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
        Self::months_or_years(min_step)
    }

    /// The shortest step of whole months or years that is at least `min_step` long.
    fn months_or_years(min_step: i128) -> Self {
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

/// The parts of a time a tick label shows, chosen by the step: down to the finest unit the
/// step changes. Steps under a day show only the time of day, so a tick after midnight looks
/// like one at the same time the day before.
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
        let Date { year, month, day } = date_from_days(time.0.div_euclid(NANOS_PER_DAY));
        let time_of_day = time.0.rem_euclid(NANOS_PER_DAY);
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

/// Times from `min` to `max` that are a whole number of `step`s after `anchor`, at most
/// `limit` of them.
fn fixed_ticks(
    min: Timestamp,
    max: Timestamp,
    step: i64,
    anchor: i64,
    limit: usize,
) -> Vec<Timestamp> {
    let (step, anchor) = (i128::from(step), i128::from(anchor));
    let past_a_step = (i128::from(min.0) - anchor).rem_euclid(step);
    let to_next_step = if past_a_step == 0 {
        0
    } else {
        step - past_a_step
    };
    let mut times = Vec::new();
    let mut time = i128::from(min.0) + to_next_step;
    while let Ok(nanos) = i64::try_from(time) {
        if nanos > max.0 || times.len() >= limit {
            break;
        }
        times.push(Timestamp(nanos));
        time += step;
    }
    times
}

/// Starts of months from `min` to `max` whose number since January of year 0 divides by
/// `every`, at most `limit` of them.
fn month_ticks(min: Timestamp, max: Timestamp, every: i64, limit: usize) -> Vec<Timestamp> {
    let date = date_from_days(min.0.div_euclid(NANOS_PER_DAY));
    let month_of_min = date.year * 12 + date.month - 1;
    let mut month = month_of_min - month_of_min.rem_euclid(every);
    // That month starts at or before `min`. Unless it starts on `min`, the next one is the
    // first inside the domain.
    if month_start(month) < i128::from(min.0) {
        month += every;
    }
    let mut times = Vec::new();
    // Every start from here on is at or after `min`, so it fits in a Timestamp until it
    // passes `max`.
    while let Ok(start) = i64::try_from(month_start(month)) {
        if start > max.0 || times.len() >= limit {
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
    i128::from(days_from_date(date)) * i128::from(NANOS_PER_DAY)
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

// The tests sit in their own file because they outgrow the code.
#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests;
