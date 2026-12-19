//! The session-time scale, which leaves out the closed time between sessions.

use alloc::vec::Vec;

use super::time::{
    TimeStep, day_mark_parts, local_date, local_day, nanos_as_f64, starts_local_day,
};
use super::{ScaleError, Span, Tick};
use crate::format::Locale;
use crate::session::{Sessions, to_timestamp};
use crate::zone::ZoneOffsets;
use achart_core::Timestamp;
use achart_core::calendar::Date;

/// Maps timestamps to pixels in proportion to the open time between them, so the closed
/// periods between [`Sessions`] take no room, as on a stock chart without its nights and
/// weekends.
///
/// Times in a closed period all map to the pixel of the next session's open, and pixels map
/// back to open times only. Before the first session and after the last, time counts in full.
///
/// The scale owns its sessions, so a [`Frame`](crate::Frame) can carry it across the plugin
/// ABI. It needs only those around its domain and the times it maps:
/// [`Sessions::between`] cuts them from a longer list and keeps their session times.
///
/// ```
/// use achart_core::Timestamp;
/// use achart_view::{Session, SessionScale, Sessions, Span};
///
/// let hour = 3_600_000_000_000;
/// let sessions = Sessions::new(vec![
///     Session { open: Timestamp(0), close: Timestamp(hour) },
///     Session { open: Timestamp(10 * hour), close: Timestamp(11 * hour) },
/// ])?;
/// // Two hours of open time across 200 pixels.
/// let x = SessionScale::new(sessions, Timestamp(0), Timestamp(11 * hour), Span::new(0.0, 200.0))?;
/// assert_eq!(x.pixel_of(Timestamp(10 * hour)), 100.0, "the second open follows the first close");
/// assert_eq!(x.pixel_of(Timestamp(5 * hour)), 100.0, "the gap takes no room");
/// assert_eq!(x.time_at(100.0), Timestamp(10 * hour));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct SessionScale {
    sessions: Sessions,
    // Invariant: `start` and `end` have different session times, and the pixel span is finite.
    start: Timestamp,
    end: Timestamp,
    pixels: Span,
    // The session times of `start` and `end`, which every mapping reads.
    session_start: i128,
    session_end: i128,
}

impl SessionScale {
    /// Creates a scale that maps `start` to `pixels.start` and `end` to `pixels.end`, without
    /// the closed time between `sessions`.
    ///
    /// # Errors
    ///
    /// [`ScaleError::EmptyDomain`] if there is no open time between `start` and `end`, as when
    /// both fall in one closed period, and [`ScaleError::NotFinite`] if an end of the pixel
    /// span is NaN or infinite.
    pub fn new(
        sessions: Sessions,
        start: Timestamp,
        end: Timestamp,
        pixels: Span,
    ) -> Result<Self, ScaleError> {
        let session_start = sessions.session_nanos(start);
        let session_end = sessions.session_nanos(end);
        if session_start == session_end {
            return Err(ScaleError::EmptyDomain);
        }
        pixels.check_finite()?;
        Ok(Self {
            sessions,
            start,
            end,
            pixels,
            session_start,
            session_end,
        })
    }

    /// The sessions the scale leaves the closed time out between.
    #[must_use]
    pub const fn sessions(&self) -> &Sessions {
        &self.sessions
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

    /// The pixel position of `time`. A time in a closed period gets the pixel of the next
    /// open, and times outside the domain map outside the pixel span.
    #[must_use]
    pub fn pixel_of(&self, time: Timestamp) -> f64 {
        let fraction = nanos_as_f64(self.sessions.session_nanos(time) - self.session_start)
            / nanos_as_f64(self.session_end - self.session_start);
        self.pixels.at_fraction(fraction)
    }

    /// The time at pixel position `pixel`, rounded to the nearest nanosecond of open time. It
    /// is never in a closed period: the pixel a gap shares with the next open gives that open.
    /// Pixels far outside the span give the earliest or latest `Timestamp`, and NaN gives the
    /// start.
    #[must_use]
    pub fn time_at(&self, pixel: f64) -> Timestamp {
        let span = nanos_as_f64(self.session_end - self.session_start);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the cast saturates, and so does the sum below"
        )]
        let offset = libm::round(self.pixels.fraction_of(pixel) * span) as i128;
        let session_time = self.session_start.saturating_add(offset);
        to_timestamp(self.sessions.time_at_nanos(session_time))
    }

    /// About `target` ticks inside the domain, on round local times in `zone`, preferring
    /// session opens.
    ///
    /// The ticks ascend and their labels show local time in `locale`, as with
    /// [`TimeScale::ticks`](crate::TimeScale::ticks). There are never more than `target + 1`.
    ///
    /// The step is the shortest of the time scale's steps that is at least `1 / target` of the
    /// domain's open time long and gives at most `target + 1` ticks. Ticks fall on the step's
    /// round local times in open periods. A round time in a closed period moves to the next
    /// open, so a weekend's day ticks become one tick on Monday's open. Steps under a day also
    /// put a tick on every session open. The first open of a day shows its date, because the
    /// clock time alone wouldn't show that a day was skipped.
    ///
    /// Ticks closer together than half the step's share of open time crowd each other, and the
    /// later one is dropped. A session open instead replaces a tick before it that isn't one.
    /// On steps under a day, of two crowded opens the one that starts a new local day stays,
    /// or the later one if neither or both do.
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
        let open_nanos = self.sessions.session_nanos(max) - self.sessions.session_nanos(min);
        // Rounded up, as in `TimeScale::ticks`. The domain has open time, so this is at least 1.
        let min_step = (open_nanos + parts - 1) / parts;
        let limit = target.saturating_add(1);
        let plan = TickPlan {
            sessions: &self.sessions,
            min,
            max,
            zone,
        };
        // Steps are measured in calendar time and the domain in open time, so a step's tick
        // count can't be known before making them: try longer steps until they fit. The
        // longest step makes at most one tick, so the search ends. Taking at most every step
        // once keeps a mistake in `TimeStep::nanos` from looping forever.
        let mut step = TimeStep::at_least(min_step);
        for _ in 0..TimeStep::COUNT {
            let candidates = plan.candidates(step, limit);
            if candidates.len() <= limit {
                return plan.label(step, &plan.thin(candidates, min_step, step), locale);
            }
            let longer = TimeStep::at_least(step.nanos() + 1);
            if longer == step {
                break;
            }
            step = longer;
        }
        Vec::new()
    }
}

/// What the ticks of one scale need, apart from the step.
struct TickPlan<'a> {
    sessions: &'a Sessions,
    min: Timestamp,
    max: Timestamp,
    zone: &'a ZoneOffsets,
}

/// A tick, before it has a label.
#[derive(Clone, Copy)]
struct Candidate {
    time: Timestamp,
    /// Whether it marks a session open.
    opening: bool,
}

impl TickPlan<'_> {
    /// The distinct times `step` puts a tick on, in order, or more than `limit` of them if it
    /// gives too many. Of two at one session time, a session open wins.
    fn candidates(&self, step: TimeStep, limit: usize) -> Vec<Candidate> {
        let mut candidates: Vec<Candidate> = Vec::new();
        for stretch in open_stretches(self.sessions, self.min, self.max) {
            // A gap of 1 ns leaves out only ticks at the session time of the one before.
            if self.marks_open(step, stretch) {
                let open = Candidate {
                    time: stretch.first,
                    opening: true,
                };
                self.push(&mut candidates, open, 1, step);
            }
            let times = step.times(
                stretch.first,
                stretch.last,
                self.zone,
                limit.saturating_add(1),
            );
            for time in times {
                let round_time = Candidate {
                    time,
                    opening: false,
                };
                self.push(&mut candidates, round_time, 1, step);
            }
            if candidates.len() > limit {
                break;
            }
        }
        candidates
    }

    /// Whether `stretch` starts with a session open that gets a tick: always for steps under a
    /// day, and for longer steps when one of their times falls in the closed time before it.
    fn marks_open(&self, step: TimeStep, stretch: OpenStretch) -> bool {
        if !stretch.opens {
            return false;
        }
        match step {
            TimeStep::Clock { .. } => true,
            TimeStep::Days(_) | TimeStep::Months { .. } => {
                // A time on the open itself counts too: the open gets that tick either way.
                stretch
                    .closed_from
                    .is_some_and(|from| !step.times(from, stretch.first, self.zone, 1).is_empty())
            }
        }
    }

    /// `candidates` without those less than half of `min_step` nanoseconds of open time after
    /// the tick before, because their labels would crowd it.
    fn thin(&self, candidates: Vec<Candidate>, min_step: i128, step: TimeStep) -> Vec<Candidate> {
        let min_gap = min_step / 2;
        let mut kept = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            self.push(&mut kept, candidate, min_gap, step);
        }
        kept
    }

    /// Adds `candidate` after `ticks` if it is at least `min_gap` nanoseconds of open time after
    /// the last one. If it is closer, it either replaces the last one or is left out; see
    /// [`TickPlan::replaces`].
    fn push(
        &self,
        ticks: &mut Vec<Candidate>,
        candidate: Candidate,
        min_gap: i128,
        step: TimeStep,
    ) {
        let Some((&before, earlier)) = ticks.split_last() else {
            ticks.push(candidate);
            return;
        };
        let gap =
            self.sessions.session_nanos(candidate.time) - self.sessions.session_nanos(before.time);
        if gap >= min_gap {
            ticks.push(candidate);
        } else if self.replaces(earlier.last(), before, candidate, step) {
            ticks.pop();
            ticks.push(candidate);
        }
    }

    /// Whether `candidate` replaces `before`, the tick it crowds on `step`. `previous` is the
    /// tick before `before`, if there is one.
    ///
    /// A session open replaces a tick that isn't one. Of two opens the earlier one stays,
    /// except on steps under a day, where an open is the only tick that shows its date. There
    /// the later one wins unless the earlier one starts a new local day and the later one is
    /// on the same day, so that no day loses the only tick with its date.
    fn replaces(
        &self,
        previous: Option<&Candidate>,
        before: Candidate,
        candidate: Candidate,
        step: TimeStep,
    ) -> bool {
        match (before.opening, candidate.opening) {
            (_, false) => false,
            (false, true) => true,
            (true, true) => {
                let day = local_day(before.time, self.zone);
                let starts_day = previous.is_none_or(|tick| local_day(tick.time, self.zone) != day);
                let later_day = local_day(candidate.time, self.zone) != day;
                matches!(step, TimeStep::Clock { .. }) && (!starts_day || later_day)
            }
        }
    }

    /// The ticks at `candidates`, with labels for `step`.
    ///
    /// A tick marks a new day if it starts a local day, or if it is a session open on a later
    /// day than the tick before. It shows its date as on a [`TimeScale`](super::TimeScale),
    /// and other ticks show the time of day. An afternoon session after a lunch break opens on
    /// the same day, so its open shows the time, unless it is the first tick: with no tick
    /// before, an open always shows its date.
    fn label(
        &self,
        step: TimeStep,
        candidates: &[Candidate],
        locale: &Locale,
    ) -> Vec<Tick<Timestamp>> {
        let mut ticks = Vec::with_capacity(candidates.len());
        let mut previous: Option<Date> = None;
        for tick in candidates {
            let date = local_date(tick.time, self.zone);
            let new_day = tick.opening && previous != Some(date);
            let parts = if new_day || starts_local_day(tick.time, self.zone) {
                day_mark_parts(step, date)
            } else {
                step.clock_parts()
            };
            previous = Some(date);
            ticks.push(Tick {
                value: tick.time,
                label: locale.time(tick.time, self.zone, parts),
            });
        }
        ticks
    }
}

/// Part of a scale's domain in which time counts, inside one session or outside them all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpenStretch {
    first: Timestamp,
    last: Timestamp,
    /// Whether `first` is a session's open.
    opens: bool,
    /// Where the closed time before `first` starts, if the domain has some.
    closed_from: Option<Timestamp>,
}

/// The parts of `min..=max` in which time counts, in order. `min` must not be after `max`.
///
/// A session's stretch ends before its close, which shares its session time with the next open.
/// The last session's stretch runs on to `max`, because time counts after it.
fn open_stretches(sessions: &Sessions, min: Timestamp, max: Timestamp) -> Vec<OpenStretch> {
    let mut stretches = Vec::new();
    let Some(first) = sessions.get(0) else {
        stretches.push(OpenStretch {
            first: min,
            last: max,
            opens: false,
            closed_from: None,
        });
        return stretches;
    };
    if min < first.open {
        stretches.push(OpenStretch {
            first: min,
            // `first.open` is after `min`, so it is above the earliest `Timestamp`.
            last: max.min(Timestamp(first.open.0 - 1)),
            opens: false,
            closed_from: None,
        });
    }
    let last_index = sessions.len() - 1;
    // The last session is open from its open on, so it counts even if it closed before `min`.
    let first_index = sessions.first_closing_after(min).min(last_index);
    for index in first_index..=last_index {
        let Some(session) = sessions.get(index) else {
            break;
        };
        if session.open > max {
            break;
        }
        let previous_close = index
            .checked_sub(1)
            .and_then(|previous| sessions.get(previous))
            .map(|previous| previous.close);
        stretches.push(OpenStretch {
            first: session.open.max(min),
            last: if index == last_index {
                max
            } else {
                // The close is after the open, so it is above the earliest `Timestamp`.
                max.min(Timestamp(session.close.0 - 1))
            },
            opens: session.open >= min,
            closed_from: previous_close
                .map(|close| close.max(min))
                .filter(|&from| from < session.open),
        });
    }
    stretches
}

// The tests sit in their own file because they outgrow the code.
#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests;
