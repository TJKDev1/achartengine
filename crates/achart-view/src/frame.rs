//! The frame: the scales a drawing tool or a series draws with (ADR 0048, ADR 0065).
//!
//! Tools take a [`Frame`], and series will too (#286). Native and plugin builds take the same
//! frame, so a plugin build of a native tool places every point on the same pixel, to the bit.

use achart_core::Timestamp;
use achart_draw::Point;

use alloc::vec::Vec;

use crate::{LinearScale, Locale, LogScale, NumberFormat, SessionScale, Span, Tick, TimeScale};

/// The scales of the plot a tool or a series draws on, which map chart points to pixels and
/// back.
///
/// The x scale maps times, because the [`Viewport`](crate::Viewport) is a range of times. Its
/// pixel span is the plot's width, so a series drawn at the plot's edge, such as a volume
/// profile, knows where the edge is.
///
/// A frame on a session-time scale carries the sessions from the earliest time the call may map
/// to the latest, cut with [`Sessions::between`](crate::Sessions::between). For a series that is
/// from its main input's last row before the visible range to its first row after it; for a
/// tool, the rows the chart has loaded, since the host can't read a drawing's state to find its
/// points (ADR 0065).
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// The x scale.
    pub x: XScale,
    /// The y scale of the axis the tool or series is on.
    pub y: YScale,
}

/// An x scale a frame can have.
#[derive(Clone, Debug, PartialEq)]
pub enum XScale {
    /// A time scale, on which time counts in full.
    Time(TimeScale),
    /// A session-time scale, which leaves out the closed time between sessions.
    Session(SessionScale),
}

/// A y scale a frame can have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum YScale {
    /// A linear scale.
    Linear(LinearScale),
    /// A log scale.
    Log(LogScale),
}

/// A point on a chart in the data's terms: a time on the x-axis and a value on the y-axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartPoint {
    /// The time.
    pub time: Timestamp,
    /// The value, such as a price.
    pub value: f64,
}

impl Frame {
    /// Where `point` is on screen.
    #[must_use]
    pub fn pixel_of(&self, point: ChartPoint) -> Point {
        let (x, y) = self.pixels_of(point);
        pixel(x, y)
    }

    /// The chart point at pixel `at`.
    #[must_use]
    pub fn point_at(&self, at: Point) -> ChartPoint {
        ChartPoint {
            time: self.x.time_at(f64::from(at.x)),
            value: self.y.value_at(f64::from(at.y)),
        }
    }

    /// `point` shifted on screen by the pixels from `from` to `to`.
    ///
    /// Shifting in pixels keeps a drawing's shape on a log scale, and on a session-time scale
    /// it moves by open time, so a point dragged across a weekend lands on a session.
    #[must_use]
    pub fn moved(&self, point: ChartPoint, from: Point, to: Point) -> ChartPoint {
        let (x, y) = self.pixels_of(point);
        ChartPoint {
            time: self.x.time_at(x + f64::from(to.x) - f64::from(from.x)),
            value: self.y.value_at(y + f64::from(to.y) - f64::from(from.y)),
        }
    }

    /// Where `point` is on screen, in `f64` pixels.
    fn pixels_of(&self, point: ChartPoint) -> (f64, f64) {
        (self.x.pixel_of(point.time), self.y.pixel_of(point.value))
    }
}

impl XScale {
    /// The pixel position of `time`.
    #[must_use]
    pub fn pixel_of(&self, time: Timestamp) -> f64 {
        match self {
            Self::Time(scale) => scale.pixel_of(time),
            Self::Session(scale) => scale.pixel_of(time),
        }
    }

    /// The time at pixel position `pixel`.
    #[must_use]
    pub fn time_at(&self, pixel: f64) -> Timestamp {
        match self {
            Self::Time(scale) => scale.time_at(pixel),
            Self::Session(scale) => scale.time_at(pixel),
        }
    }

    /// The time the scale starts at.
    #[must_use]
    pub const fn start(&self) -> Timestamp {
        match self {
            Self::Time(scale) => scale.start(),
            Self::Session(scale) => scale.start(),
        }
    }

    /// The time the scale ends at.
    #[must_use]
    pub const fn end(&self) -> Timestamp {
        match self {
            Self::Time(scale) => scale.end(),
            Self::Session(scale) => scale.end(),
        }
    }

    /// The pixels the domain maps onto.
    #[must_use]
    pub const fn pixels(&self) -> Span {
        match self {
            Self::Time(scale) => scale.pixels(),
            Self::Session(scale) => scale.pixels(),
        }
    }
}

impl From<TimeScale> for XScale {
    fn from(scale: TimeScale) -> Self {
        Self::Time(scale)
    }
}

impl From<SessionScale> for XScale {
    fn from(scale: SessionScale) -> Self {
        Self::Session(scale)
    }
}

impl YScale {
    /// The pixel position of `value`.
    #[must_use]
    pub fn pixel_of(&self, value: f64) -> f64 {
        match self {
            Self::Linear(scale) => scale.pixel_of(value),
            Self::Log(scale) => scale.pixel_of(value),
        }
    }

    /// The value at pixel position `pixel`.
    #[must_use]
    pub fn value_at(&self, pixel: f64) -> f64 {
        match self {
            Self::Linear(scale) => scale.value_at(pixel),
            Self::Log(scale) => scale.value_at(pixel),
        }
    }

    /// The values the scale maps from.
    #[must_use]
    pub const fn domain(&self) -> Span {
        match self {
            Self::Linear(scale) => scale.domain(),
            Self::Log(scale) => scale.domain(),
        }
    }

    /// The pixels the domain maps onto.
    #[must_use]
    pub const fn pixels(&self) -> Span {
        match self {
            Self::Linear(scale) => scale.pixels(),
            Self::Log(scale) => scale.pixels(),
        }
    }

    /// About `target` ticks inside the domain, in ascending order, labelled in `locale` as
    /// `format` says: [`LinearScale::ticks`] or [`LogScale::ticks`], whichever the scale is.
    #[must_use]
    pub fn ticks(&self, target: usize, locale: &Locale, format: &NumberFormat) -> Vec<Tick<f64>> {
        match self {
            Self::Linear(scale) => scale.ticks(target, locale, format),
            Self::Log(scale) => scale.ticks(target, locale, format),
        }
    }

    /// The decimals of the labels [`ticks`](Self::ticks) gives:
    /// [`LinearScale::tick_decimals`] or [`LogScale::tick_decimals`], whichever the scale is.
    #[must_use]
    pub fn tick_decimals(&self, target: usize, format: &NumberFormat) -> u8 {
        match self {
            Self::Linear(scale) => scale.tick_decimals(target, format),
            Self::Log(scale) => scale.tick_decimals(target, format),
        }
    }
}

impl From<LinearScale> for YScale {
    fn from(scale: LinearScale) -> Self {
        Self::Linear(scale)
    }
}

impl From<LogScale> for YScale {
    fn from(scale: LogScale) -> Self {
        Self::Log(scale)
    }
}

/// A point from `f64` pixels, which draw commands hold as `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn pixel(x: f64, y: f64) -> Point {
    Point::new(x as f32, y as f32)
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests;
