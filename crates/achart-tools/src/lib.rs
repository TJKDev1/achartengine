//! Drawing tools of AChartEngine (DESIGN §6.1, T6; ADR 0038).
//!
//! A drawing, such as a trendline, lives in the [`Graph`](achart_core::Graph) as the kind of
//! the tool that made it and the state the tool saved, MessagePack bytes the graph doesn't
//! read. Edits to drawings are host edits, so one undo history covers drawings and nodes.
//!
//! A [`Tool`] is one kind of drawing. Given a drawing's state, it can make a new state at a
//! pointer position, move a part of it, and draw it. Drawing returns commands and the shapes a
//! hit-test searches, each tagged with the [`Part`] it stands for. A tool keeps nothing between
//! calls, so the same calls cross the plugin ABI: `achart-host`'s `PluginTool` runs a tool
//! plugin as a `Tool` (ADR 0048).
//!
//! The [`Editor`] turns input events into those calls. It hit-tests a press against the
//! drawings, selects the one hit, keeps a draft of the drawing being created or dragged, and
//! makes one graph edit when the gesture ends: an add, a new state or a remove. An undo takes
//! back the whole gesture.
//!
//! [`Trendline`] is the one tool so far: a segment between two points, with a handle at each.
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

use achart_core::Timestamp;
use achart_draw::{Command, Point};
use achart_view::{LinearScale, LogScale, Shape, TimeScale};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

mod editor;
mod trendline;

pub use editor::{Editor, Layer, Response};
pub use trendline::{Trendline, TrendlineState};

/// A kind of drawing: what its state means, how it is made and dragged, and how it looks.
///
/// A tool keeps no state of its own. Every call gets the drawing's state and returns a new one,
/// so the host can keep drafts, save the state and undo edits without asking the tool.
pub trait Tool {
    /// The tool's kind, which the graph stores with each drawing it makes, such as
    /// `trendline`.
    fn kind(&self) -> &str;

    /// Makes a drawing where the user pressed, at pixel `at`, and says which part the pointer
    /// drags while the user places the rest.
    ///
    /// # Errors
    ///
    /// If the tool can't make a drawing there.
    fn create(&self, at: Point, frame: &Frame) -> Result<Created, ToolError>;

    /// Returns `state` with `drag.part` moved by the pointer's move.
    ///
    /// # Errors
    ///
    /// If `state` isn't this tool's, or the drawing has no such part.
    fn drag(&self, state: &[u8], drag: Drag, frame: &Frame) -> Result<Vec<u8>, ToolError>;

    /// Returns the commands that draw `state`, and the shapes a hit-test searches.
    ///
    /// # Errors
    ///
    /// If `state` isn't this tool's.
    fn draw(&self, state: &[u8], frame: &Frame, look: Look) -> Result<Drawn, ToolError>;
}

/// What [`Tool::create`] made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    /// The new drawing's state.
    pub state: Vec<u8>,
    /// The part the pointer drags until the user lets go, such as a trendline's second end.
    pub dragging: Part,
}

/// A part of a drawing dragged by the pointer, for [`Tool::drag`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    /// The part grabbed.
    pub part: Part,
    /// Where the pointer grabbed it, in pixels.
    pub from: Point,
    /// Where the pointer is now.
    pub to: Point,
}

/// What [`Tool::draw`] drew.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawn {
    /// The commands, in draw order.
    pub commands: Vec<Command>,
    /// The shapes a press may hit, each with the part it stands for.
    pub parts: Vec<PartShape>,
}

/// A shape on screen and the part of the drawing it stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartShape {
    /// The part a hit on the shape grabs.
    pub part: Part,
    /// Where it is, in pixels.
    pub shape: Shape,
}

/// A part of a drawing that the user can grab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The whole drawing, such as a trendline's line, which moves all of it.
    Body,
    /// A handle, numbered by the tool. Dragging it moves one point.
    Handle(usize),
}

/// How to draw a drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// As it is.
    Plain,
    /// Selected, with its handles showing.
    Selected,
}

/// A point on a chart in the data's terms: a time on the x-axis and a value on the y-axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartPoint {
    /// The time.
    pub time: Timestamp,
    /// The value, such as a price.
    pub value: f64,
}

/// The scales of the plot a drawing is on, which map chart points to pixels and back.
///
/// Drawings are placed by time and value, so they stay on their bars when the view pans or
/// zooms. They are keyed by time because the view's [`Viewport`](achart_view::Viewport) is;
/// charts keyed by something else need a viewport first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// The x scale.
    pub time: TimeScale,
    /// The y scale of the axis the drawing is on.
    pub value: YScale,
}

/// A y scale a drawing can be on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum YScale {
    /// A linear scale.
    Linear(LinearScale),
    /// A log scale.
    Log(LogScale),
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
            time: self.time.time_at(f64::from(at.x)),
            value: self.value.value_at(f64::from(at.y)),
        }
    }

    /// `point` shifted on screen by the pixels from `from` to `to`.
    ///
    /// Shifting in pixels keeps a drawing's shape on a log scale.
    #[must_use]
    pub fn moved(&self, point: ChartPoint, from: Point, to: Point) -> ChartPoint {
        let (x, y) = self.pixels_of(point);
        ChartPoint {
            time: self.time.time_at(x + f64::from(to.x) - f64::from(from.x)),
            value: self.value.value_at(y + f64::from(to.y) - f64::from(from.y)),
        }
    }

    /// Where `point` is on screen, in `f64` pixels.
    fn pixels_of(&self, point: ChartPoint) -> (f64, f64) {
        (
            self.time.pixel_of(point.time),
            self.value.pixel_of(point.value),
        )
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
}

/// Why a tool or the editor couldn't do what it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolError {
    /// A drawing's state isn't what its tool reads: the bytes at offset `at` aren't `expected`.
    Malformed {
        /// What the tool expected there.
        expected: &'static str,
        /// The offset in the state.
        at: usize,
    },
    /// The drawing has no such part, such as a third handle on a trendline.
    NoSuchPart(Part),
    /// No tool of this kind was given to the editor.
    UnknownTool(String),
    /// A tool plugin couldn't answer: the plugin's own error, such as a state it can't read,
    /// or why the call failed, such as a trap or running out of fuel (ADR 0048).
    Plugin(String),
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { expected, at } => {
                write!(f, "expected {expected} at byte {at} of the drawing's state")
            }
            Self::NoSuchPart(Part::Body) => write!(f, "the drawing has no body"),
            Self::NoSuchPart(Part::Handle(handle)) => {
                write!(f, "the drawing has no handle {handle}")
            }
            Self::UnknownTool(kind) => write!(f, "there is no {kind} tool"),
            Self::Plugin(message) => write!(f, "the tool plugin failed: {message}"),
        }
    }
}

impl core::error::Error for ToolError {}

/// A point from `f64` pixels, which draw commands hold as `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn pixel(x: f64, y: f64) -> Point {
    Point::new(x as f32, y as f32)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod workspace_tests;
