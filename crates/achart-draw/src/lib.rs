//! Draw commands of AChartEngine (DESIGN §4.2).
//!
//! Series, plugin canvases and the widget library describe what to draw as a list of
//! [`Command`]s, and every frontend draws exactly these. Positions are in pixels from the top
//! left of the surface, with y growing downward.
//!
//! These are the primitives the series need. Circles, general paths, images, clips, transforms
//! and layer groups from DESIGN §4.2 get added when something draws them.
//!
//! Positions are `f32`, which GPUs take directly and which resolves a pixel position to well
//! under a hundredth of a pixel on any screen. The scales work in `f64`, and the series round
//! to `f32` when they emit commands.
//!
//! Colours and line widths in a command can name a token of the [`theme`] instead of a value,
//! as a [`Paint`] or a [`Length`]. The host resolves them against the theme when it draws, so a
//! theme change restyles every series and plugin without running them again (ADR 0039).
//!
//! Frontends send input back in the same pixels, as the events in [`input`].
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002), so the core
//! and plugins can build draw lists anywhere.

#![no_std]

extern crate alloc;

pub mod input;
mod oklch;
pub mod theme;

pub use oklch::{Oklab, Oklch};

use alloc::string::String;
use alloc::vec::Vec;
use theme::{ColorToken, LengthToken};

/// One thing to draw. Commands draw in order, so later ones cover earlier ones.
///
/// The commands that carry a list of shapes draw them all in one colour. That lets a series send
/// a million candles as a few commands, and lets a frontend draw each command with one
/// instanced draw call.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Fills each rectangle with `color`.
    FillRects {
        /// The fill colour.
        color: Paint,
        /// The rectangles to fill.
        rects: Vec<Rect>,
    },
    /// Fills each triangle with `color`. Series build filled areas, such as the space under a
    /// line, out of triangles, and a frontend hands them to the GPU as they are.
    FillTriangles {
        /// The fill colour.
        color: Paint,
        /// The corners of each triangle, in either winding order.
        triangles: Vec<[Point; 3]>,
    },
    /// Strokes each segment, a straight line from its first point to its second.
    Segments {
        /// The colour and width of the lines.
        stroke: Stroke,
        /// The segments to stroke.
        segments: Vec<[Point; 2]>,
    },
    /// Strokes one connected line through `points` in order.
    Polyline {
        /// The colour and width of the line.
        stroke: Stroke,
        /// The points the line passes through. Fewer than two draw nothing.
        points: Vec<Point>,
    },
    /// Draws a line of text. The frontend shapes it and chooses the font, so plugins never ship
    /// fonts.
    Text {
        /// Where the text starts: the left end of its baseline.
        origin: Point,
        /// The text to draw.
        content: String,
        /// The font size, in pixels.
        size: Length,
        /// The text colour.
        color: Paint,
    },
}

/// A point on the surface, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    /// Pixels from the left edge.
    pub x: f32,
    /// Pixels from the top edge.
    pub y: f32,
}

impl Point {
    /// Creates a point at `(x, y)`.
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// A rectangle given by its top-left corner and its size, in pixels. A rectangle with no width
/// or height draws nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    /// Pixels from the left edge to the rectangle's left side.
    pub x: f32,
    /// Pixels from the top edge to the rectangle's top side.
    pub y: f32,
    /// The width.
    pub width: f32,
    /// The height.
    pub height: f32,
}

/// A colour in sRGB with straight (not premultiplied) alpha.
///
/// The engine works out lightness and hue in OKLCH, which [`Color::to_oklch`] and
/// [`Color::from_oklch`] convert to and from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    /// Red, 0 to 255.
    pub r: u8,
    /// Green, 0 to 255.
    pub g: u8,
    /// Blue, 0 to 255.
    pub b: u8,
    /// Opacity, from 0 (invisible) to 255 (opaque).
    pub a: u8,
}

impl Color {
    /// An opaque colour from its red, green and blue parts.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
}

/// A colour, given as a value or as a token the theme resolves when the host draws.
///
/// Series and plugins should use tokens, so the user's theme restyles them (ADR 0039). A
/// [`Color`] is for what the theme shouldn't change, such as a colour the user picked for one
/// line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Paint {
    /// This colour, whatever the theme.
    Color(Color),
    /// The theme's colour for this token.
    Token(ColorToken),
}

impl From<Color> for Paint {
    fn from(color: Color) -> Self {
        Self::Color(color)
    }
}

impl From<ColorToken> for Paint {
    fn from(token: ColorToken) -> Self {
        Self::Token(token)
    }
}

/// A length in pixels, such as a line width or a font size, given as a value or as a token the
/// theme resolves when the host draws.
///
/// As with [`Paint`], series and plugins should use tokens unless the user picked the length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// This many pixels, whatever the theme.
    Pixels(f32),
    /// The theme's length for this token.
    Token(LengthToken),
}

impl From<f32> for Length {
    fn from(pixels: f32) -> Self {
        Self::Pixels(pixels)
    }
}

impl From<LengthToken> for Length {
    fn from(token: LengthToken) -> Self {
        Self::Token(token)
    }
}

/// How to draw a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    /// The line colour.
    pub color: Paint,
    /// The line width.
    pub width: Length,
}
