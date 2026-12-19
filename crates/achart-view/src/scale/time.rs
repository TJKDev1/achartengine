//! The time scale, with ticks on calendar boundaries in a display time zone.

use alloc::vec::Vec;

use super::{ScaleError, Span, Tick};
use crate::format::{ClockPrecision, Locale, TimeParts};
use crate::zone::{NANOS_PER_SECOND as SECOND, ZoneOffsets, local_day_and_time, offset_nanos};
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

    /// About `target` ticks inside the domain, on round local times in `zone`.
    ///
    /// The ticks ascend and their labels show local time, written as `locale` writes it. Pass
    /// [`ZoneOffsets::UTC`] for UTC. A tick on `start` or `end` counts. There are never more
    /// than `target + 1`.
    ///
    /// A tick on the first instant of a local day shows the largest calendar unit that changed
    /// since the tick before: the year (`2026`), the month's name (`Mar`), or the month and day
    /// (`Mar 15`). The first tick has none before it, so it shows the year on January 1, the
    /// month on the first of a month and the month and day otherwise. Every tick of a step of a
    /// day or longer starts a day, and the others show the time of day, as precise as the step.
    /// A 12 hour step over three days reads `12:00 PM`, `Dec 18`, `12:00 PM`, `Dec 19`.
    ///
    /// The step is the shortest one at least `1 / target` of the domain long. Below a second
    /// steps are 1, 2 or 5 × 10ⁿ nanoseconds; then come clock steps up to 12 hours, one and two
    /// days, weeks starting on Mondays, months starting on the first, and round years. Days
    /// count as 24 hours, and months and years at their average length.
    ///
    /// Steps under a day fall where the local clock shows a multiple of the step, counted from
    /// midnight. When clocks go back, a repeated hour gets its ticks twice, and both carry the
    /// same label; an hour that clocks skip gets none. A tick less than half a step after the
    /// one before is dropped, so with 3, 6 or 12 hour steps a repeated midnight gets one tick.
    /// Clock steps don't move to where a day starts: with a 6 hour step, a day whose midnight
    /// clocks skip has its first tick at 06:00. Longer steps fall on the first instant of a
    /// local day. A day whose midnight clocks skip starts at the instant they skip it, and
    /// a day that clocks skip whole shares its tick with the next day.
    #[must_use]
    pub fn ticks(
        &self,
        target: usize,
        zone: &ZoneOffsets,
        locale: &Locale,
    ) -> Vec<Tick<Timestamp>> {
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
        let times = step.times(min, max, zone, limit);
        let mut ticks = Vec::with_capacity(times.len());
        let mut previous = None;
        for time in times {
            let date = local_date(time, zone);
            let parts = if starts_local_day(time, zone) {
                day_mark_parts(step, date, previous)
            } else {
                step.clock_parts()
            };
            previous = Some(date);
            ticks.push(Tick {
                value: time,
                label: locale.time(time, zone, parts),
            });
        }
        ticks
    }
}

const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
// 1970-01-05 was the first Monday after the epoch, day 4. Week ticks count from it to fall on
// Mondays.
const FIRST_MONDAY: i64 = 4;
// The Gregorian calendar's average year is 365.2425 days, and its average month a twelfth.
const AVERAGE_YEAR: i128 = 31_556_952_000_000_000;
const AVERAGE_MONTH: i128 = AVERAGE_YEAR / 12;

const SECONDS: TimeParts = TimeParts::Clock(ClockPrecision::Second);
const MINUTES: TimeParts = TimeParts::Clock(ClockPrecision::Minute);

/// Steps from a second to 12 hours, with the parts their labels show.
const CLOCK_STEPS: [(i64, TimeParts); 17] = [
    (SECOND, SECONDS),
    (2 * SECOND, SECONDS),
    (5 * SECOND, SECONDS),
    (10 * SECOND, SECONDS),
    (15 * SECOND, SECONDS),
    (30 * SECOND, SECONDS),
    (MINUTE, MINUTES),
    (2 * MINUTE, MINUTES),
    (5 * MINUTE, MINUTES),
    (10 * MINUTE, MINUTES),
    (15 * MINUTE, MINUTES),
    (30 * MINUTE, MINUTES),
    (HOUR, MINUTES),
    (2 * HOUR, MINUTES),
    (3 * HOUR, MINUTES),
    (6 * HOUR, MINUTES),
    (12 * HOUR, MINUTES),
];

/// Sub-second steps are 1, 2 and 5 times each power of ten nanoseconds from 10^0 to 10^8.
const SUB_SECOND_POWERS: u32 = 9;
const SUB_SECOND_MULTIPLES: [i64; 3] = [1, 2, 5];

/// Steps of whole local days: one day, two days, and a week from Monday.
const DAY_STEPS: [DayStep; 3] = [
    DayStep { every: 1, first: 0 },
    DayStep { every: 2, first: 0 },
    DayStep {
        every: 7,
        first: FIRST_MONDAY,
    },
];

/// Steps of whole months.
const MONTH_STEPS: [i64; 3] = [1, 3, 6];
/// Steps of whole years, up to the longest.
const YEAR_STEPS: [i64; 9] = [1, 2, 5, 10, 20, 50, 100, 200, 500];
/// A `Timestamp` spans 584 years, so this step is always long enough.
const LONGEST_YEAR_STEP: i64 = 1000;

/// How far apart time ticks are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimeStep {
    /// A fixed length of local clock time, under a day.
    Clock {
        /// The length in nanoseconds. A day divides by it.
        nanos: i64,
        label: TimeParts,
    },
    /// Whole local days.
    Days(DayStep),
    /// Whole local months, counted from January of year 0.
    Months {
        /// How many months apart the ticks are.
        every: i64,
    },
}

/// A step of whole local days, with the days ticks fall on numbered since 1970-01-01.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DayStep {
    /// How many days apart the ticks are.
    every: i64,
    /// A day a tick falls on. Every `every`th day from it, before or after, gets one too.
    first: i64,
}

impl TimeStep {
    /// How many steps there are, from the step tables above.
    pub(super) const COUNT: usize = SUB_SECOND_POWERS as usize * SUB_SECOND_MULTIPLES.len()
        + CLOCK_STEPS.len()
        + DAY_STEPS.len()
        + MONTH_STEPS.len()
        + YEAR_STEPS.len()
        + 1;

    /// The shortest step that is at least `min_step` nanoseconds long.
    pub(super) fn at_least(min_step: i128) -> Self {
        for exponent in 0..SUB_SECOND_POWERS {
            let power = 10_i64.pow(exponent);
            for nanos in SUB_SECOND_MULTIPLES.map(|multiple| multiple * power) {
                if i128::from(nanos) >= min_step {
                    let label = sub_second_parts(nanos);
                    return Self::Clock { nanos, label };
                }
            }
        }
        for (nanos, label) in CLOCK_STEPS {
            if i128::from(nanos) >= min_step {
                return Self::Clock { nanos, label };
            }
        }
        for days in DAY_STEPS {
            if i128::from(days.every * NANOS_PER_DAY) >= min_step {
                return Self::Days(days);
            }
        }
        Self::months_or_years(min_step)
    }

    /// The shortest step of whole months or years that is at least `min_step` long.
    fn months_or_years(min_step: i128) -> Self {
        for every in MONTH_STEPS {
            if i128::from(every) * AVERAGE_MONTH >= min_step {
                return Self::Months { every };
            }
        }
        let years = YEAR_STEPS
            .into_iter()
            .find(|&years| i128::from(years) * AVERAGE_YEAR >= min_step)
            .unwrap_or(LONGEST_YEAR_STEP);
        Self::Months { every: 12 * years }
    }

    /// The step's length in nanoseconds, with months and years at their average length.
    pub(super) fn nanos(self) -> i128 {
        match self {
            Self::Clock { nanos, .. } => i128::from(nanos),
            Self::Days(days) => i128::from(days.every) * i128::from(NANOS_PER_DAY),
            Self::Months { every } => i128::from(every) * AVERAGE_MONTH,
        }
    }

    /// The times from `min` to `max` this step puts a tick on in `zone`, at most `limit` of
    /// them. `min` must not be after `max`.
    pub(super) fn times(
        self,
        min: Timestamp,
        max: Timestamp,
        zone: &ZoneOffsets,
        limit: usize,
    ) -> Vec<Timestamp> {
        match self {
            Self::Clock { nanos, .. } => clock_ticks(min, max, nanos, zone, limit),
            Self::Days(days) => day_ticks(min, max, zone, days, limit),
            Self::Months { every } => month_ticks(min, max, zone, every, limit),
        }
    }

    /// The parts a tick that doesn't start a day shows: the time of day, down to the finest
    /// unit a clock step changes. Every tick of a longer step starts a day and takes its parts
    /// from [`day_mark_parts`], so for those steps this is only a fallback: the full date.
    pub(super) const fn clock_parts(self) -> TimeParts {
        match self {
            Self::Clock { label, .. } => label,
            Self::Days(_) | Self::Months { .. } => TimeParts::Date,
        }
    }
}

/// The parts of the label of a tick on `step` that marks a new day, on local `date`: the
/// largest calendar unit that changed since the tick before, on `previous`.
///
/// Without a tick before, the year shows on January 1, the month on the first of a month and
/// the month and day otherwise. A month step's first tick always shows at least the month,
/// because on a [`SessionScale`](super::SessionScale) a month's tick can move to a later open.
pub(super) fn day_mark_parts(step: TimeStep, date: Date, previous: Option<Date>) -> TimeParts {
    let (new_year, new_month) = match (previous, step) {
        (Some(before), _) => (
            before.year != date.year,
            (before.year, before.month) != (date.year, date.month),
        ),
        (None, TimeStep::Months { .. }) => (date.month == 1, true),
        (None, TimeStep::Clock { .. } | TimeStep::Days(_)) => {
            (date.month == 1 && date.day == 1, date.day == 1)
        }
    };
    if new_year {
        TimeParts::Year
    } else if new_month {
        TimeParts::MonthName
    } else {
        TimeParts::MonthAndDay
    }
}

/// Whether `time` is the first instant of its local day in `zone`.
pub(super) fn starts_local_day(time: Timestamp, zone: &ZoneOffsets) -> bool {
    let day = local_day(time, zone);
    zone.first_reaching(i128::from(day) * i128::from(NANOS_PER_DAY)) == i128::from(time.0)
}

/// The local date of `time` in `zone`.
pub(super) fn local_date(time: Timestamp, zone: &ZoneOffsets) -> Date {
    date_from_days(local_day(time, zone))
}

/// The parts of a time the label of a tick `step` nanoseconds apart shows, for a step under a
/// second.
const fn sub_second_parts(step: i64) -> TimeParts {
    let precision = if step < 1_000 {
        ClockPrecision::Nanosecond
    } else if step < 1_000_000 {
        ClockPrecision::Microsecond
    } else {
        ClockPrecision::Millisecond
    };
    TimeParts::Clock(precision)
}

/// Times from `min` to `max` at which the local clock in `zone` shows a whole number of
/// `step`s since midnight, at most `limit` of them.
///
/// Where the offset changes by something other than a whole number of steps, the first tick
/// after the change can land less than a step after the last one before it. A tick less than
/// half a step after the one before is dropped, because its label would crowd that one's.
/// Clocks going back an hour on an hourly or finer step keep both ticks, a full step apart.
fn clock_ticks(
    min: Timestamp,
    max: Timestamp,
    step: i64,
    zone: &ZoneOffsets,
    limit: usize,
) -> Vec<Timestamp> {
    let mut times: Vec<Timestamp> = Vec::new();
    for stretch in zone.stretches(min, max) {
        let room = limit.saturating_sub(times.len());
        if room == 0 {
            break;
        }
        // Ticks go where local time is a whole number of steps past midnight. Within a stretch
        // local time is UTC plus one offset, so in UTC the ticks are a whole number of steps
        // from `-offset`, the UTC time of local midnight on 1970-01-01.
        let anchor = -offset_nanos(stretch.offset_seconds);
        // One more than there is room for, in case the first is dropped.
        let ticks = fixed_ticks(
            stretch.first,
            stretch.last,
            step,
            anchor,
            room.saturating_add(1),
        );
        for time in ticks {
            let crowded = times
                .last()
                .is_some_and(|&before| 2 * nanos_between(before, time) < i128::from(step));
            if !crowded && times.len() < limit {
                times.push(time);
            }
        }
    }
    times
}

/// Times from `min` to `max` that are a whole number of `step`s after `anchor`, at most
/// `limit` of them.
fn fixed_ticks(
    min: Timestamp,
    max: Timestamp,
    step: i64,
    anchor: i128,
    limit: usize,
) -> Vec<Timestamp> {
    let step = i128::from(step);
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

/// Starts of the local days from `min` to `max` that `days` puts a tick on, at most `limit` of
/// them.
fn day_ticks(
    min: Timestamp,
    max: Timestamp,
    zone: &ZoneOffsets,
    days: DayStep,
    limit: usize,
) -> Vec<Timestamp> {
    let first_day = aligned_down(local_day(min, zone), days.every, days.first);
    let last_day = last_day_starting_by(max);
    let day_numbers = core::iter::successors(Some(first_day), |day| day.checked_add(days.every))
        .take_while(|&day| day <= last_day);
    local_day_starts(min, max, zone, day_numbers, limit)
}

/// Starts of local months from `min` to `max` whose number since January of year 0 divides by
/// `every`, at most `limit` of them.
fn month_ticks(
    min: Timestamp,
    max: Timestamp,
    zone: &ZoneOffsets,
    every: i64,
    limit: usize,
) -> Vec<Timestamp> {
    let month_of_min = month_of(date_from_days(local_day(min, zone)));
    // That month starts at or before `min`, and `local_day_starts` skips it if before.
    let first_month = aligned_down(month_of_min, every, 0);
    let last_month = month_of(date_from_days(last_day_starting_by(max)));
    let months = core::iter::successors(Some(first_month), |month| month.checked_add(every))
        .take_while(|&month| month <= last_month);
    local_day_starts(min, max, zone, months.map(month_start), limit)
}

/// The first instants of the local `days` from `min` to `max`, at most `limit` of them.
///
/// `days` must ascend and end, and its first day must start at or before `min`. Clocks can
/// skip a whole day, as Samoa's did on 2011-12-30. That day then starts at the same
/// instant as the next, and the two share one tick.
fn local_day_starts(
    min: Timestamp,
    max: Timestamp,
    zone: &ZoneOffsets,
    days: impl Iterator<Item = i64>,
    limit: usize,
) -> Vec<Timestamp> {
    let mut times: Vec<Timestamp> = Vec::new();
    for day in days {
        let start = zone.first_reaching(i128::from(day) * i128::from(NANOS_PER_DAY));
        if start < i128::from(min.0) {
            continue;
        }
        // The start is at or after `min`, so it fits in a Timestamp until it passes `max`.
        let Ok(start) = i64::try_from(start) else {
            break;
        };
        if start > max.0 || times.len() >= limit {
            break;
        }
        if times.last() != Some(&Timestamp(start)) {
            times.push(Timestamp(start));
        }
    }
    times
}

/// The last local day, as days since 1970-01-01, that can start by `max` in any zone.
///
/// A local day starts less than a day before the same date's midnight in UTC, because offsets
/// are under a day. Stopping there keeps the tick loops finite even when every day starts
/// before `min`.
const fn last_day_starting_by(max: Timestamp) -> i64 {
    max.0.div_euclid(NANOS_PER_DAY) + 1
}

/// The local day number of `time` in `zone`, since 1970-01-01.
pub(super) fn local_day(time: Timestamp, zone: &ZoneOffsets) -> i64 {
    local_day_and_time(time, zone.offset_seconds_at(time)).0
}

/// The last number at or before `number` that is a whole number of `every`s from `anchor`.
const fn aligned_down(number: i64, every: i64, anchor: i64) -> i64 {
    number - (number - anchor).rem_euclid(every)
}

/// The number of `date`'s month since January of year 0.
const fn month_of(date: Date) -> i64 {
    date.year * 12 + date.month - 1
}

/// The day number since 1970-01-01 on which the `month`th month since January of year 0 starts.
fn month_start(month: i64) -> i64 {
    days_from_date(Date {
        year: month.div_euclid(12),
        month: month.rem_euclid(12) + 1,
        day: 1,
    })
}

/// Nanoseconds from `from` to `to`. The difference of two `i64`s can overflow an `i64`.
fn nanos_between(from: Timestamp, to: Timestamp) -> i128 {
    i128::from(to.0) - i128::from(from.0)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a time only needs to map to within a fraction of a pixel"
)]
pub(super) const fn nanos_as_f64(nanos: i128) -> f64 {
    nanos as f64
}

// The tests sit in their own file because they outgrow the code.
#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests;
