//! The session-time scale, which leaves out the closed time between sessions.

use alloc::vec::Vec;

use super::time::{TimeLabel, TimeStep, nanos_as_f64};
use super::{ScaleError, Span, Tick};
use crate::session::{Sessions, to_timestamp};
use crate::zone::ZoneOffsets;
use achart_core::Timestamp;

/// Maps timestamps to pixels in proportion to the open time between them, so the closed
/// periods between [`Sessions`] take no room, as on a stock chart without its nights and
/// weekends.
///
/// Times in a closed period all map to the pixel of the next session's open, and pixels map
/// back to open times only. Before the first session and after the last, time counts in full.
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
/// let x = SessionScale::new(&sessions, Timestamp(0), Timestamp(11 * hour), Span::new(0.0, 200.0))?;
/// assert_eq!(x.pixel_of(Timestamp(10 * hour)), 100.0, "the second open follows the first close");
/// assert_eq!(x.pixel_of(Timestamp(5 * hour)), 100.0, "the gap takes no room");
/// assert_eq!(x.time_at(100.0), Timestamp(10 * hour));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SessionScale<'a> {
    sessions: &'a Sessions,
    // Invariant: `start` and `end` have different session times, and the pixel span is finite.
    start: Timestamp,
    end: Timestamp,
    pixels: Span,
}

impl<'a> SessionScale<'a> {
    /// Creates a scale that maps `start` to `pixels.start` and `end` to `pixels.end`, without
    /// the closed time between `sessions`.
    ///
    /// # Errors
    ///
    /// [`ScaleError::EmptyDomain`] if there is no open time between `start` and `end`, as when
    /// both fall in one closed period, and [`ScaleError::NotFinite`] if an end of the pixel
    /// span is NaN or infinite.
    pub fn new(
        sessions: &'a Sessions,
        start: Timestamp,
        end: Timestamp,
        pixels: Span,
    ) -> Result<Self, ScaleError> {
        if sessions.session_nanos(start) == sessions.session_nanos(end) {
            return Err(ScaleError::EmptyDomain);
        }
        pixels.check_finite()?;
        Ok(Self {
            sessions,
            start,
            end,
            pixels,
        })
    }

    /// The sessions the scale leaves the closed time out between.
    #[must_use]
    pub const fn sessions(&self) -> &'a Sessions {
        self.sessions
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
        let start = self.sessions.session_nanos(self.start);
        let fraction = nanos_as_f64(self.sessions.session_nanos(time) - start)
            / nanos_as_f64(self.sessions.session_nanos(self.end) - start);
        self.pixels.at_fraction(fraction)
    }

    /// The time at pixel position `pixel`, rounded to the nearest nanosecond of open time. It
    /// is never in a closed period: the pixel a gap shares with the next open gives that open.
    /// Pixels far outside the span give the earliest or latest `Timestamp`, and NaN gives the
    /// start.
    #[must_use]
    pub fn time_at(&self, pixel: f64) -> Timestamp {
        let start = self.sessions.session_nanos(self.start);
        let span = nanos_as_f64(self.sessions.session_nanos(self.end) - start);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the cast saturates, and so does the sum below"
        )]
        let offset = libm::round(self.pixels.fraction_of(pixel) * span) as i128;
        let session_time = start.saturating_add(offset);
        to_timestamp(self.sessions.time_at_nanos(session_time))
    }

    /// About `target` ticks inside the domain, on round local times in `zone`, preferring
    /// session opens.
    ///
    /// The ticks ascend and their labels show local time, as with
    /// [`TimeScale::ticks`](crate::TimeScale::ticks). There are never more than `target + 1`.
    ///
    /// The step is the shortest of the time scale's steps that is at least `1 / target` of the
    /// domain's open time long and gives at most `target + 1` distinct ticks. Ticks fall on the step's
    /// round local times in open periods. A round time in a closed period moves to the next
    /// open, so a weekend's day ticks become one tick on Monday's open. Steps under a day also
    /// put a tick on every session open, labelled with its date, because the clock time alone
    /// wouldn't show that a day was skipped.
    ///
    /// Once the step is chosen, a tick less than half of `1 / target` of the open time after
    /// the one before is dropped, unless it is a session open and the one before isn't; then
    /// that one is dropped instead.
    #[must_use]
    pub fn ticks(&self, target: usize, zone: &ZoneOffsets) -> Vec<Tick<Timestamp>> {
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
            sessions: self.sessions,
            min,
            max,
            zone,
        };
        // Steps are measured in calendar time and the domain in open time, so a step's tick
        // count can't be known before making them: try longer steps until they fit. The
        // longest step makes at most one tick, so the search ends. There are far fewer than 64
        // steps; the bound keeps a mistake in `TimeStep::nanos` from looping forever.
        let steps = core::iter::successors(Some(TimeStep::at_least(min_step)), |&step| {
            let longer = TimeStep::at_least(step.nanos() + 1);
            (longer != step).then_some(longer)
        })
        .take(64);
        steps
            .map(|step| (step, plan.candidates(step, limit)))
            .find(|(_, candidates)| candidates.len() <= limit)
            .map(|(step, candidates)| plan.label(step, &plan.thin(candidates, min_step)))
            .unwrap_or_default()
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
            if self.marks_open(step, stretch) {
                self.push(&mut candidates, stretch.first, true, 1);
            }
            let times = step.times(
                stretch.first,
                stretch.last,
                self.zone,
                limit.saturating_add(1),
            );
            for time in times {
                self.push(&mut candidates, time, false, 1);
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
    fn thin(&self, candidates: Vec<Candidate>, min_step: i128) -> Vec<Candidate> {
        let mut kept = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            self.push(&mut kept, candidate.time, candidate.opening, min_step);
        }
        kept
    }

    /// Adds a tick at `time` after `ticks`, unless twice the open time from the last one is
    /// below `crowded_below`. Then a session open replaces a tick that isn't one, and anything
    /// else is left out.
    fn push(
        &self,
        ticks: &mut Vec<Candidate>,
        time: Timestamp,
        opening: bool,
        crowded_below: i128,
    ) {
        let candidate = Candidate { time, opening };
        let Some(before) = ticks.last_mut() else {
            ticks.push(candidate);
            return;
        };
        let gap = self.sessions.session_nanos(time) - self.sessions.session_nanos(before.time);
        if 2 * gap >= crowded_below {
            ticks.push(candidate);
        } else if opening && !before.opening {
            *before = candidate;
        }
    }

    /// The ticks at `candidates`, with labels for `step`. Opens on steps under a day show
    /// their date.
    fn label(&self, step: TimeStep, candidates: &[Candidate]) -> Vec<Tick<Timestamp>> {
        candidates
            .iter()
            .map(|tick| {
                let label = if tick.opening && matches!(step, TimeStep::Clock { .. }) {
                    TimeLabel::Date
                } else {
                    step.label()
                };
                Tick {
                    value: tick.time,
                    label: label.at(tick.time, self.zone),
                }
            })
            .collect()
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
