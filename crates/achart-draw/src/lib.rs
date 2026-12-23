//! Draw commands of AChartEngine (DESIGN §4.2).
//!
//! Series, plugin canvases and the widget library describe what to draw as a list of
//! [`Command`]s, and every frontend draws exactly these. Positions are in pixels from the top
//! left of the surface, with y growing downward.
//!
//! These are the primitives the series need, a clip that also moves what it holds, and the
//! shadow under a raised surface ([`shadow`]).
//! Circles, general paths, images, other transforms and layer groups from DESIGN §4.2 get added
//! when something draws them.
//!
//! Positions are `f32`, which GPUs take directly and which resolves a pixel position to well
//! under a hundredth of a pixel on any screen. The scales work in `f64`, and the series round
//! to `f32` when they emit commands.
//!
//! Colours and line widths in a command can name a token of the [`theme`] instead of a value,
//! as a [`Paint`] or a [`Length`]. The host resolves them against the theme when it draws, so a
//! theme change restyles every series and plugin without running them again (ADR 0039).
//!
//! Frontends send input back in the same pixels, as the events in [`input`], and [`inspect`]
//! finds the command drawn on top at a point (ADR 0093).
//!
//! Code that lays out text measures it through [`text::Measure`], and a widget tree describes
//! itself to screen readers in [`semantic`] nodes beside its draw list (ADR 0063).
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002), so the core
//! and plugins can build draw lists anywhere.

#![no_std]

extern crate alloc;

pub mod input;
pub mod inspect;
mod oklch;
mod raise;
pub mod semantic;
pub mod shadow;
pub mod text;
pub mod theme;

pub use oklch::{Oklab, Oklch};
pub use raise::raise;

use alloc::string::String;
use alloc::vec::Vec;
use theme::{ColorToken, DashToken, FontToken, LengthToken, ResolvedFont, WeightToken};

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
    /// line, out of triangles.
    ///
    /// The triangles of one command make up one shape, and frontends smooth its outline.
    /// Triangles side by side have to share whole edges, corner for corner: where one's corner
    /// lies partway along another's edge, a faint seam may show.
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
    /// Strokes the outline of each rectangle inside its edge, so the line covers no pixel outside
    /// the rectangle: a body filled with [`Command::FillRects`] and outlined with this has the
    /// same size whatever the line's width.
    ///
    /// A series can't move the line in itself when its width is a [`Length`] token, which the
    /// host resolves after the series has drawn, so the frontend moves it in by half its width
    /// once it knows the pixels. A line at least half as wide as the rectangle's width or height
    /// fills the rectangle. A dash pattern starts at each rectangle's top-left corner and runs
    /// clockwise around it. A rectangle with no width or height, or with a field that isn't
    /// finite, draws nothing.
    StrokeRects {
        /// The colour, width and dashes of the outlines.
        stroke: Stroke,
        /// The rectangles to outline.
        rects: Vec<Rect>,
    },
    /// Draws a line of text. The frontend shapes it in the families the theme gives `font`, so
    /// plugins never ship fonts.
    Text {
        /// Where the text starts: the left end of its baseline.
        origin: Point,
        /// The text to draw.
        content: String,
        /// The font size, in pixels.
        size: Length,
        /// The text colour.
        color: Paint,
        /// The font.
        font: Font,
        /// How heavy the letters are.
        weight: Weight,
    },
    /// Draws `commands` moved by `offset` and limited to `rect`.
    ///
    /// The commands inside are in their own pixels: a point `(x, y)` among them lands at
    /// `(x + offset.x, y + offset.y)` on the surface. `rect` is in the same pixels as the
    /// commands, so a panel drawn at `offset` clips to `(0, 0)` and its size. A negative width
    /// or height reaches left or up from `x` or `y`.
    ///
    /// Clips nest. An inner clip's offset adds to the outer one's, and it shows only what lies
    /// inside both rectangles, so whatever clips a list holds, a clip around it keeps it inside.
    /// The host wraps each series' list in a clip to its pane (ADR 0065) and each panel's in one
    /// to its area (ADR 0063).
    ///
    /// Frontends round the rectangle's edges to the nearest device pixel. A rectangle with no
    /// area left after that, or an offset or rectangle with a field that isn't finite, shows
    /// nothing.
    Clip {
        /// How far the commands inside move, in pixels.
        offset: Point,
        /// The part of the surface the commands inside may draw on, in their pixels.
        rect: Rect,
        /// The commands to draw.
        commands: Vec<Command>,
    },
    /// Draws the soft shadow a raised surface, such as a popover or the command palette, casts
    /// on what lies under it. Draw it before the surface, which covers its inside.
    ///
    /// The shadow is `rect` with corners of `radius`, moved down by `offset` and blurred by
    /// `blur`: it reaches `blur` pixels past the moved shape's edge, fading out, and is `color`
    /// at full strength `blur` pixels inside it. Every frontend draws it as the same
    /// [`shadow::bands`]: nested rounded shapes, filled from the outside in, so it costs a few
    /// dozen fills and gives the same pixels everywhere.
    ///
    /// A rectangle with no width or height, or a field that isn't finite, draws nothing. A
    /// negative radius or blur counts as 0, and a shadow with no blur is a hard copy of the
    /// shape.
    Shadow {
        /// The surface that casts the shadow.
        rect: Rect,
        /// The surface's corner radius.
        radius: Length,
        /// The shadow colour at full strength, such as the theme's `color.shadow`.
        color: Paint,
        /// How far down the shadow falls, such as the theme's `shadow.offset`.
        offset: Length,
        /// How far the shadow's edge fades, such as the theme's `shadow.blur`.
        blur: Length,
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

    /// Parses a literal colour written as `#rrggbb`, `#rrggbbaa`, or CSS `oklch(...)` (ADR 0061).
    ///
    /// Leading or trailing spaces aren't allowed, so a colour keeps one exact form.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        theme::parse_color(text)
    }

    /// WCAG 2's contrast ratio with `other`, from 1 (the same) to 21 (black on white). It reads
    /// both colours as opaque.
    #[must_use]
    pub fn contrast(self, other: Self) -> f64 {
        theme::contrast(self, other)
    }
}

/// A colour, given as a value or as a token the theme resolves when the host draws.
///
/// Series and plugins should use tokens, so the user's theme restyles them (ADR 0039). A
/// [`Color`] is for what the theme shouldn't change, such as a colour the user picked for one
/// line.
///
/// A draw list is drawn on a step of the theme's ladder of surfaces (ADR 0061), and a token
/// whose value depends on the surface under it, such as `color.selected-row`, resolves on that
/// step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Paint {
    /// This colour, whatever the theme.
    Color(Color),
    /// The theme's colour for this token, on the list's step.
    Token(ColorToken),
    /// The theme's colour for this token `n` steps above the list's, for a part of the list that
    /// is itself raised, such as a menu a panel draws over its own content or a control on a
    /// selected row. It stops at step 4, the surface of a selected row on step 3.
    Raised(ColorToken, u8),
    /// The surface `n` steps above the list's, which is how a panel fills a menu it draws. It
    /// stops at step 3, so a menu a panel draws in a dialog shares the dialog's surface.
    Surface(u8),
}

impl Paint {
    /// Turns a colour setting value into a [`Paint`]: `#rrggbb`, `#rrggbbaa`, CSS `oklch(...)`,
    /// or an engine colour token such as `"{color.series-2}"` (ADR 0062).
    ///
    /// Returns `None` for host-only tokens (`{color.live}`, `{color.paper}`), unknown or
    /// non-colour tokens, malformed colours, and `{plugin/...}` tokens (which [`Paint`] doesn't
    /// carry yet).
    #[must_use]
    pub fn from_setting(value: &str) -> Option<Self> {
        if let Some(name) = value.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            let token = ColorToken::from_name(name)?;
            return (!token.is_host_only()).then_some(Self::Token(token));
        }
        Color::parse(value).map(Self::Color)
    }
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
    /// Where the line is drawn and where it's skipped, [`Dash::SOLID`] for a solid line.
    pub dash: Dash,
}

/// A line's dashes, given as a pattern or as a token the theme resolves (ADR 0061).
///
/// Series and plugins should use tokens, such as `dash.series-2` for a second line, so a theme
/// can tell lines apart by dashes. A [`DashPattern`] is for a line style the user picked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dash {
    /// This pattern, whatever the theme.
    Pattern(DashPattern),
    /// The theme's pattern for this token.
    Token(DashToken),
}

impl Dash {
    /// A solid line, whatever the theme.
    pub const SOLID: Self = Self::Pattern(DashPattern::SOLID);
    /// A dashed line (`4 2`), matching the `"dashed"` line style.
    pub const DASHED: Self = Self::Pattern(DashPattern::DASHED);
    /// A dotted line (`0 2`), matching the `"dotted"` line style.
    pub const DOTTED: Self = Self::Pattern(DashPattern::DOTTED);

    /// Turns a line-style setting value into a [`Dash`]: `"solid"`, `"dashed"`, `"dotted"`, or
    /// an engine dash token such as `"{dash.series-2}"` (ADR 0062).
    ///
    /// Returns `None` for unknown or non-dash tokens, malformed values, and `{plugin/...}` tokens
    /// (which [`Dash`] doesn't carry yet).
    #[must_use]
    pub const fn from_setting(value: &str) -> Option<Self> {
        match value.as_bytes() {
            b"solid" => Some(Self::SOLID),
            b"dashed" => Some(Self::DASHED),
            b"dotted" => Some(Self::DOTTED),
            [b'{', inner @ .., b'}'] => {
                let Ok(name) = core::str::from_utf8(inner) else {
                    return None;
                };
                match DashToken::from_name(name) {
                    Some(token) => Some(Self::Token(token)),
                    None => None,
                }
            }
            _ => None,
        }
    }
}

impl From<DashPattern> for Dash {
    fn from(pattern: DashPattern) -> Self {
        Self::Pattern(pattern)
    }
}

impl From<DashToken> for Dash {
    fn from(token: DashToken) -> Self {
        Self::Token(token)
    }
}

/// The lengths a line alternately draws and skips, in multiples of the line's width, so the
/// dashes keep their shape when the theme thickens the line (ADR 0061).
///
/// The pattern starts at the first point of a [`Command::Polyline`] and runs on through its
/// corners, starts again at the first point of each segment of [`Command::Segments`], and
/// starts at each rectangle's top-left corner in [`Command::StrokeRects`]. A
/// dash's ends are square-cut, and a drawn length of 0 is a round dot as wide as the line.
///
/// It holds at most [`DashPattern::MAX_LENGTHS`] lengths, so a [`Stroke`] stays `Copy`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashPattern {
    /// The lengths, drawn first, then skipped, and so on. Only the first `count` are used, and
    /// the rest are 0. `count` is even, and 0 for a solid line.
    lengths: [f32; DashPattern::MAX_LENGTHS],
    count: u8,
}

impl DashPattern {
    /// The most lengths a pattern holds, after an odd list repeats.
    pub const MAX_LENGTHS: usize = 8;

    /// A solid line.
    pub const SOLID: Self = Self {
        lengths: [0.0; Self::MAX_LENGTHS],
        count: 0,
    };

    /// A dashed line: draws 4 widths, skips 2.
    pub const DASHED: Self = Self {
        lengths: [4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        count: 2,
    };

    /// A dotted line: round dots spaced 2 widths apart.
    pub const DOTTED: Self = Self {
        lengths: [0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        count: 2,
    };

    /// The pattern that draws and skips `lengths` in turn, or [`DashPattern::SOLID`] if
    /// `lengths` is empty. An odd number of lengths repeats once to become even, as in SVG, so
    /// `[2.0]` draws 2 and skips 2.
    ///
    /// `None` if a length is negative or not finite, if the lengths add up to 0, or if there are
    /// more than [`DashPattern::MAX_LENGTHS`] once repeated.
    #[must_use]
    pub fn new(lengths: &[f32]) -> Option<Self> {
        if lengths.is_empty() {
            return Some(Self::SOLID);
        }
        let valid = lengths
            .iter()
            .all(|length| length.is_finite() && *length >= 0.0);
        if !valid || lengths.iter().sum::<f32>() <= 0.0 {
            return None;
        }
        let repeats = if lengths.len() % 2 == 1 { 2 } else { 1 };
        let count = lengths.len().checked_mul(repeats)?;
        if count > Self::MAX_LENGTHS {
            return None;
        }
        let mut pattern = Self::SOLID;
        for (slot, length) in pattern
            .lengths
            .iter_mut()
            .zip(lengths.iter().cycle())
            .take(count)
        {
            *slot = *length;
        }
        pattern.count = u8::try_from(count).ok()?;
        Some(pattern)
    }

    /// The lengths, drawn first, then skipped, and so on. Empty for a solid line.
    #[must_use]
    pub fn lengths(&self) -> &[f32] {
        self.lengths
            .get(..usize::from(self.count))
            .unwrap_or_default()
    }

    /// Whether the line is solid.
    #[must_use]
    pub const fn is_solid(&self) -> bool {
        self.count == 0
    }
}

/// A font token or the families a theme chose for it (ADR 0061).
///
/// A plugin can't name a family, so its text never depends on a font being installed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    /// The theme's font for this token.
    Token(FontToken),
    /// The host has chosen the families for this text.
    Resolved(ResolvedFont),
}

impl Font {
    /// The original token, which is all a plugin can send across the ABI.
    #[must_use]
    pub const fn token(&self) -> FontToken {
        match self {
            Self::Token(token) => *token,
            Self::Resolved(font) => font.token(),
        }
    }
}

impl From<FontToken> for Font {
    fn from(token: FontToken) -> Self {
        Self::Token(token)
    }
}

/// How heavy text is drawn, from 100 (thin) to 900 (black), given as a number or as a token the
/// theme resolves (ADR 0061).
///
/// This is the weight of letters. The thickness of lines is a [`Length`], which the theme's
/// `knob.weight` scales.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    /// This weight, whatever the theme. 400 is regular and 700 bold.
    Number(u16),
    /// The theme's weight for this token.
    Token(WeightToken),
}

impl Weight {
    /// The weight text is drawn at for `number`: rounded to the nearest 100 and clamped to 100
    /// to 900, as ADR 0061 asks of every weight, literal or derived. A number that isn't one
    /// draws at 400.
    ///
    /// Whatever resolves a weight, from a [`Weight::Number`] or a theme value, passes it
    /// through this.
    #[must_use]
    pub fn resolved(number: f32) -> u16 {
        if number.is_nan() {
            return 400;
        }
        let hundreds = libm::roundf(number / 100.0).max(1.0).min(9.0);
        // Between 1 and 9 after clamping, so the cast is exact.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is a whole number from 1 to 9"
        )]
        let hundreds = hundreds as u16;
        hundreds * 100
    }
}

impl From<WeightToken> for Weight {
    fn from(token: WeightToken) -> Self {
        Self::Token(token)
    }
}

#[cfg(test)]
mod tests {
    use super::{Color, Dash, DashPattern, Oklch, Paint, Weight};
    use crate::theme::{ColorToken, DashToken};

    /// Lengths, the pattern's lengths they make if they make one, and the case's name.
    type DashCase = (&'static [f32], Option<&'static [f32]>, &'static str);

    #[test]
    fn color_parse_reads_hex_and_oklch_and_refuses_bad_forms() {
        let oklch = Color::from_oklch(Oklch {
            lightness: 0.62,
            chroma: 0.15,
            hue: 160.0,
            alpha: 0.5,
        });
        let cases = [
            ("#3366ff", Some(Color::rgb(0x33, 0x66, 0xff)), "six hex"),
            (
                "#3366FF80",
                Some(Color {
                    r: 0x33,
                    g: 0x66,
                    b: 0xff,
                    a: 0x80,
                }),
                "eight uppercase hex",
            ),
            (
                "oklch(0.62 0.15 160 / 0.5)",
                Some(oklch),
                "oklch with alpha",
            ),
            (
                "OKLCH(62% 37.5% 160deg / 50%)",
                Some(oklch),
                "oklch with percentages and deg",
            ),
            ("oklch(none none none)", Some(Color::rgb(0, 0, 0)), "none"),
            (" #3366ff", None, "leading space"),
            ("#3366ff ", None, "trailing space"),
            (" oklch(0.62 0.15 160)", None, "leading space before oklch"),
            ("#36f", None, "short hex"),
            ("oklch(0.62 0.15)", None, "too few oklch parts"),
            ("oklch(0.62 0.15 160 / )", None, "empty alpha"),
            ("{color.line}", None, "token is not a literal colour"),
            ("red", None, "named colour"),
        ];
        for (text, expected, case) in cases {
            assert_eq!(Color::parse(text), expected, "{case}");
        }
    }

    #[test]
    fn paint_from_setting_reads_literals_and_non_host_only_tokens() {
        let cases = [
            (
                "#112233",
                Some(Paint::Color(Color::rgb(0x11, 0x22, 0x33))),
                "hex",
            ),
            (
                "oklch(0 0 0)",
                Some(Paint::Color(Color::rgb(0, 0, 0))),
                "oklch",
            ),
            (
                "{color.series-2}",
                Some(Paint::Token(ColorToken::Series2)),
                "series token",
            ),
            (
                "{color.line}",
                Some(Paint::Token(ColorToken::Line)),
                "line token",
            ),
            ("{color.live}", None, "host-only live"),
            ("{color.paper}", None, "host-only paper"),
            ("{color.surface}", None, "old renamed token"),
            ("{color.unknown}", None, "unknown colour token"),
            ("{dash.series-1}", None, "dash token in colour"),
            (
                "{plugin/acme/accent}",
                None,
                "plugin token not in Paint yet",
            ),
            ("color.line", None, "unbraced token"),
            ("{color.line", None, "unclosed brace"),
        ];
        for (text, expected, case) in cases {
            assert_eq!(Paint::from_setting(text), expected, "{case}");
        }
        for token in ColorToken::ALL {
            let text = alloc::format!("{{{}}}", token.name());
            let expected = (!token.is_host_only()).then_some(Paint::Token(token));
            assert_eq!(Paint::from_setting(&text), expected, "{text}");
        }
    }

    #[test]
    fn dash_from_setting_reads_line_styles_and_dash_tokens() {
        assert_eq!(DashPattern::DASHED.lengths(), &[4.0, 2.0], "dashed pattern");
        assert_eq!(DashPattern::DOTTED.lengths(), &[0.0, 2.0], "dotted pattern");
        assert_eq!(Dash::DASHED, Dash::Pattern(DashPattern::DASHED), "dashed");
        assert_eq!(Dash::DOTTED, Dash::Pattern(DashPattern::DOTTED), "dotted");
        let cases = [
            ("solid", Some(Dash::SOLID), "solid"),
            ("dashed", Some(Dash::DASHED), "dashed"),
            ("dotted", Some(Dash::DOTTED), "dotted"),
            (
                "{dash.series-2}",
                Some(Dash::Token(DashToken::Series2)),
                "dash token",
            ),
            ("SOLID", None, "uppercase style"),
            ("{dash.series-9}", None, "unknown dash token"),
            ("{color.line}", None, "colour token in dash"),
            ("{plugin/acme/dash}", None, "plugin token not in Dash yet"),
            ("dash.series-1", None, "unbraced dash token"),
        ];
        for (text, expected, case) in cases {
            assert_eq!(Dash::from_setting(text), expected, "{case}");
        }
        for token in DashToken::ALL {
            let text = alloc::format!("{{{}}}", token.name());
            assert_eq!(
                Dash::from_setting(&text),
                Some(Dash::Token(token)),
                "{text}"
            );
        }
    }

    #[test]
    fn dash_patterns_repeat_odd_lists_and_refuse_bad_ones() {
        let cases: [DashCase; 10] = [
            (&[], Some(&[]), "solid"),
            (&[4.0, 3.0], Some(&[4.0, 3.0]), "even"),
            (&[2.0], Some(&[2.0, 2.0]), "one length repeats"),
            (&[0.0, 2.0], Some(&[0.0, 2.0]), "dots"),
            (&[1.0, 2.0, 3.0, 4.0], Some(&[1.0, 2.0, 3.0, 4.0]), "four"),
            (&[1.0; 8], Some(&[1.0; 8]), "eight"),
            (&[1.0; 5], None, "ten once repeated"),
            (&[0.0, 0.0], None, "nothing drawn or skipped"),
            (&[-1.0, 2.0], None, "negative"),
            (&[f32::INFINITY, 1.0], None, "infinite"),
        ];
        for (lengths, expected, case) in cases {
            let pattern = DashPattern::new(lengths);
            assert_eq!(
                pattern.as_ref().map(DashPattern::lengths),
                expected,
                "{case}"
            );
        }
        assert_eq!(DashPattern::new(&[f32::NAN]), None, "not a number");
        assert_eq!(DashPattern::new(&[1.0; 9]), None, "nine");
        assert_eq!(DashPattern::new(&[]), Some(DashPattern::SOLID), "solid");
        assert!(DashPattern::SOLID.is_solid(), "solid");
        assert!(!DashPattern::new(&[1.0]).unwrap().is_solid(), "dashed");
        assert_eq!(Dash::SOLID, Dash::Pattern(DashPattern::SOLID));
        assert_eq!(Dash::from(DashToken::Grid), Dash::Token(DashToken::Grid));
        let pattern = DashPattern::new(&[3.0]).unwrap();
        assert_eq!(Dash::from(pattern), Dash::Pattern(pattern));
    }

    #[test]
    fn weights_round_to_hundreds_from_100_to_900() {
        let cases = [
            (400.0, 400, "a hundred already"),
            (449.0, 400, "rounded down"),
            (450.0, 500, "halfway rounds up"),
            (651.5, 700, "a derived weight"),
            (40.0, 100, "below the range"),
            (-300.0, 100, "negative"),
            (1200.0, 900, "above the range"),
            (f32::INFINITY, 900, "infinite"),
            (f32::NEG_INFINITY, 100, "negative infinity"),
            (f32::NAN, 400, "not a number"),
        ];
        for (number, expected, case) in cases {
            assert_eq!(Weight::resolved(number), expected, "{case}");
        }
    }
}
