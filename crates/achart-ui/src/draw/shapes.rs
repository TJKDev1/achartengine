//! Fills and outlines, square or with rounded corners.
//!
//! Frontends move the edges of plain rectangles onto device pixels, but not those of the triangles
//! a rounded fill is made of. So when the theme rounds corners, every shape here is first moved
//! onto whole layout pixels. Otherwise a soft edge would show between a fill and the ring or the
//! part beside it, even on a screen whose scale is a whole number. At a scale such as 1.25 whole
//! layout pixels aren't device pixels, and parts can lie up to one device pixel apart, since a
//! frontend can't snap triangles and lines as one shape.

use alloc::vec;
use alloc::vec::Vec;

use achart_draw::shadow;
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke};

use crate::layout::Ctx;

/// Which corners of a shape the theme rounds. Where two parts of a control meet, their corners
/// stay square, so no gap shows between them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Corners {
    /// All four: a control of its own.
    All,
    /// The left two: the first part of a control.
    Left,
    /// The right two: the last part of a control.
    Right,
    /// None: a part between two others.
    Square,
}

impl Corners {
    /// The corners of part `index` of the `count` side by side that make up one control.
    pub(super) const fn of_part(index: usize, count: usize) -> Self {
        match (index == 0, index + 1 == count) {
            (true, true) => Self::All,
            (true, false) => Self::Left,
            (false, true) => Self::Right,
            (false, false) => Self::Square,
        }
    }
}

/// `rect` filled with `color`, `corners` rounded by the length `radius`. A radius of 0 gives a
/// plain rectangle.
#[inline(never)]
pub(crate) fn rounded_fill(
    ctx: Ctx<'_>,
    color: impl Into<Paint>,
    rect: Rect,
    (radius, corners): (LengthToken, Corners),
) -> Command {
    let Some(shape) = Rounded::new(ctx, rect, radius, corners) else {
        return fill(color, rect);
    };
    let Rect {
        x,
        y,
        width,
        height,
    } = shape.rect;
    let centre = Point::new(x + width / 2.0, y + height / 2.0);
    Command::FillTriangles {
        color: color.into(),
        triangles: shadow::fan(centre, &shape.points()),
    }
}

/// A line of `width` just inside `rect`'s edge, rounded as [`rounded_fill`] rounds a fill, so the
/// two cover the same shape.
#[inline(never)]
pub(crate) fn rounded_outline(
    ctx: Ctx<'_>,
    (color, width): (ColorToken, LengthToken),
    rect: Rect,
    (radius, corners): (LengthToken, Corners),
) -> Command {
    let line = ctx.length(width);
    // A line as wide as the shape is a filled rectangle, or nothing if the shape has no area,
    // which the plain outline handles.
    match Rounded::new(ctx, rect, radius, corners) {
        Some(shape) if shape.rect.width > line && shape.rect.height > line => {
            shape.outline(stroke(color, width), line)
        }
        Some(_) | None => outline(color, width, rect),
    }
}

/// The focus ring round a control in `rect` whose `corners` are rounded by `radius.small`. The
/// ring's own radius is larger by its width, so its inner edge follows the control's corners.
pub(super) fn focus_ring(ctx: Ctx<'_>, rect: Rect, corners: Corners) -> Command {
    let width = ctx.length(LengthToken::FocusWidth);
    match Rounded::new(ctx, rect, LengthToken::SmallRadius, corners) {
        Some(control) => control
            .inset(-width)
            .outline(stroke(ColorToken::Focus, LengthToken::FocusWidth), width),
        None => square_focus_ring(ctx, rect),
    }
}

/// The focus ring round `rect`, with square corners.
pub(super) fn square_focus_ring(ctx: Ctx<'_>, rect: Rect) -> Command {
    let around = inset(rect, -ctx.length(LengthToken::FocusWidth));
    outline(ColorToken::Focus, LengthToken::FocusWidth, around)
}

/// A shape in a theme that rounds corners, on whole pixels.
struct Rounded {
    rect: Rect,
    /// How far the round ones of `corners` reach, at most half the shape's shorter side.
    radius: f32,
    corners: Corners,
}

impl Rounded {
    /// `rect` with `corners` rounded by the length `radius`, or `None` if that is 0.
    fn new(ctx: Ctx<'_>, rect: Rect, radius: LengthToken, corners: Corners) -> Option<Self> {
        let radius = ctx.length(radius);
        if radius <= 0.0 {
            return None;
        }
        let rect = on_whole_pixels(rect, corners);
        // A part's square corners need no room, so a narrow part takes the same radius as the
        // whole control behind it.
        let room = match corners {
            Corners::All => rect.width / 2.0,
            Corners::Left | Corners::Right | Corners::Square => rect.width,
        };
        Some(Self {
            rect,
            radius: radius.min(room).min(rect.height / 2.0).max(0.0),
            corners,
        })
    }

    /// The shape with each edge moved in by `by`, or out when it's negative.
    fn inset(self, by: f32) -> Self {
        Self {
            rect: inset(self.rect, by),
            radius: (self.radius - by).max(0.0),
            corners: self.corners,
        }
    }

    /// A line `width` pixels wide just inside the edge.
    fn outline(self, stroke: Stroke, width: f32) -> Command {
        // A polyline is centred on its points.
        let middle = self.inset(width / 2.0);
        // Canvas2D doesn't join a polyline's end to its start, which would show as a notch in a
        // corner, so both lie halfway down the left edge.
        let rect = middle.rect;
        let start = Point::new(rect.x, rect.y + rect.height / 2.0);
        let mut points = vec![start];
        points.extend(middle.points());
        points.push(start);
        Command::Polyline { stroke, points }
    }

    /// The shape's edge, clockwise from its top left corner.
    fn points(&self) -> Vec<Point> {
        let rect = self.rect;
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        let (round_left, round_right) = match self.corners {
            Corners::All => (true, true),
            Corners::Left => (true, false),
            Corners::Right => (false, true),
            Corners::Square => (false, false),
        };
        // Each corner, and whether it is round.
        let turns = [
            (Point::new(rect.x, rect.y), round_left),
            (Point::new(right, rect.y), round_right),
            (Point::new(right, bottom), round_right),
            (Point::new(rect.x, bottom), round_left),
        ];
        let arcs = shadow::rounded_outline(self.arcs_rect(), self.radius);
        let mut points = Vec::with_capacity(arcs.len());
        for ((corner, round), arc) in turns.into_iter().zip(arcs.chunks(arcs.len() / 4)) {
            if round && self.radius > 0.0 {
                points.extend_from_slice(arc);
                continue;
            }
            points.push(corner);
        }
        points
    }

    /// The rectangle whose rounded corners are the shape's round ones. It reaches past a part's
    /// square side, so that `rounded_outline` doesn't limit the radius to half the part's width.
    fn arcs_rect(&self) -> Rect {
        let rect = self.rect;
        match self.corners {
            Corners::All | Corners::Square => rect,
            Corners::Left => Rect {
                width: 2.0 * rect.width,
                ..rect
            },
            Corners::Right => Rect {
                x: rect.x - rect.width,
                width: 2.0 * rect.width,
                ..rect
            },
        }
    }
}

/// `rect`, a control or a part of one, moved onto whole pixels.
///
/// The height rounds on its own, so a control keeps it while it scrolls. The sides round where they
/// lie, so parts side by side still meet, except that a square control, such as a checkbox, stays
/// square.
fn on_whole_pixels(rect: Rect, corners: Corners) -> Rect {
    let (x, height) = (whole(rect.x), whole(rect.height));
    let is_square = corners == Corners::All && rect.width.total_cmp(&rect.height).is_eq();
    let width = if is_square {
        height
    } else {
        whole(rect.x + rect.width) - x
    };
    Rect {
        x,
        y: whole(rect.y),
        width,
        height,
    }
}

/// `value` rounded to a whole number, halves up. `core` has no `f32::round`.
pub(crate) fn whole(value: f32) -> f32 {
    let raised = value + 0.5;
    let part = raised % 1.0;
    let floor = raised - part;
    if part < 0.0 { floor - 1.0 } else { floor }
}

/// The control a panel opened from, which the panel's shadow leaves out. In a shadow it would look
/// disabled.
#[derive(Clone, Copy)]
pub(crate) struct Opener {
    pub(crate) rect: Rect,
    /// The width of the focus ring round it, or 0 while it shows none.
    pub(crate) ring: f32,
    /// What its view shows of it, such as the scroll area it is in.
    pub(crate) clip: Rect,
}

/// What lies under a panel that floats in `rect`, such as a card or a menu: its shadow, its surface
/// and its edge (ADR 0103).
pub(crate) fn raised_ground(ctx: Ctx<'_>, rect: Rect, opener: Option<Opener>) -> Vec<Command> {
    let round = (LengthToken::LargeRadius, Corners::All);
    let edge = (ColorToken::Divider, LengthToken::ThinLineWidth);
    let mut out = match opener {
        Some(opener) => shadow_around(ctx, rect, opener),
        None => vec![raised_shadow(rect)],
    };
    out.push(rounded_fill(ctx, Paint::Surface(0), rect, round));
    out.push(rounded_outline(ctx, edge, rect, round));
    out
}

/// Where [`raised_ground`] paints a panel that floats in `rect`: on whole pixels if the theme rounds
/// its corners.
#[cfg(feature = "decorations")]
pub(crate) fn painted(ctx: Ctx<'_>, rect: Rect) -> Rect {
    Rounded::new(ctx, rect, LengthToken::LargeRadius, Corners::All).map_or(rect, |shape| shape.rect)
}

/// The shadow of a panel that floats in `rect`.
#[inline(never)]
fn raised_shadow(rect: Rect) -> Command {
    Command::Shadow {
        rect,
        radius: Length::Token(LengthToken::LargeRadius),
        color: ColorToken::Shadow.into(),
        offset: Length::Token(LengthToken::ShadowOffset),
        blur: Length::Token(LengthToken::ShadowBlur),
    }
}

/// The shadow of a panel that floats in `rect`, but not on what shows of its `opener`.
///
/// Clips are rectangles, so the shadow is drawn once in each of up to six pieces around the control.
/// The two corners beside the panel, where the shadow is strongest, have a notch that follows the
/// control's round ones to within about a pixel.
fn shadow_around(ctx: Ctx<'_>, rect: Rect, opener: Opener) -> Vec<Command> {
    let hole = inset(on_whole_pixels(opener.rect, Corners::All), -opener.ring);
    let hole = intersection(hole, opener.clip);
    if hole.width <= 0.0 || hole.height <= 0.0 {
        return vec![raised_shadow(rect)];
    }
    let notch = if ctx.length(LengthToken::SmallRadius) > 0.0 {
        1.0 + whole(opener.ring / 2.0)
    } else {
        0.0
    };
    let (right, bottom) = (hole.x + hole.width, hole.y + hole.height);
    // Outwards onto whole pixels, so that the edges two pieces share are the same number and round
    // alike at every scale.
    let offset = ctx.length(LengthToken::ShadowOffset);
    let reach = 1.0 + ctx.length(LengthToken::ShadowBlur);
    let (far_left, far_right) = (whole(rect.x - reach), whole(rect.x + rect.width + reach));
    let far_bottom = whole(rect.y + rect.height + offset + reach);
    let mut top = whole(rect.y + offset - reach);
    // Only the end of the control that the panel lies past has the notch.
    let upper = notch.min((hole.y - rect.y).max(0.0));
    let lower = notch.min((rect.y - hole.y).max(0.0));
    let nothing = (far_right, far_right);
    let mut out = Vec::new();
    // Each row's bottom, and the left and right ends of what it leaves out.
    for (row_bottom, (from, to)) in [
        (hole.y, nothing),
        (hole.y + upper, (hole.x + upper, right - upper)),
        (bottom - lower, (hole.x, right)),
        (bottom, (hole.x + lower, right - lower)),
        (far_bottom, nothing),
    ] {
        let height = row_bottom.min(far_bottom) - top;
        if height <= 0.0 {
            continue;
        }
        for (x, end) in [(far_left, from), (to, far_right)] {
            if end <= x {
                continue;
            }
            out.push(Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect: Rect {
                    x,
                    y: top,
                    width: end - x,
                    height,
                },
                commands: vec![raised_shadow(rect)],
            });
        }
        top = row_bottom;
    }
    out
}

/// Where `a` and `b` overlap. Its width or height is 0 or less where they don't.
pub(crate) fn intersection(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    Rect {
        x,
        y,
        width: (a.x + a.width).min(b.x + b.width) - x,
        height: (a.y + a.height).min(b.y + b.height) - y,
    }
}

/// `rect` with each edge moved in by `by`, or out when it's negative.
pub(crate) fn inset(rect: Rect, by: f32) -> Rect {
    Rect {
        x: rect.x + by,
        y: rect.y + by,
        width: rect.width - 2.0 * by,
        height: rect.height - 2.0 * by,
    }
}

#[inline(never)]
pub(super) fn fill(color: impl Into<Paint>, rect: Rect) -> Command {
    Command::FillRects {
        color: color.into(),
        rects: vec![rect],
    }
}

pub(super) fn outline(color: ColorToken, width: LengthToken, rect: Rect) -> Command {
    Command::StrokeRects {
        stroke: stroke(color, width),
        rects: vec![rect],
    }
}

pub(super) fn stroke(color: ColorToken, width: LengthToken) -> Stroke {
    Stroke {
        color: color.into(),
        width: Length::Token(width),
        dash: Dash::SOLID,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measures::Measures;
    use crate::testing::HalfEm;
    use achart_draw::theme::Lengths;

    fn rect(x: f32, width: f32) -> Rect {
        Rect {
            x,
            y: 0.0,
            width,
            height: 36.0,
        }
    }

    #[test]
    fn a_part_rounds_the_corners_the_whole_control_has_there() {
        let shape = |x, width, corners| Rounded {
            rect: rect(x, width),
            radius: 18.0,
            corners,
        };
        let whole = shape(0.0, 100.0, Corners::All).points();
        // Parts narrower than the corners' height, so each takes the same arcs as the whole.
        let first = shape(0.0, 30.0, Corners::Left).points();
        let last = shape(70.0, 30.0, Corners::Right).points();
        let arcs = |points: &[Point], left: bool| -> Vec<Point> {
            let round = |p: &&Point| if left { p.x <= 18.0 } else { p.x >= 82.0 };
            points.iter().filter(round).copied().collect()
        };
        assert_eq!(arcs(&first, true), arcs(&whole, true), "the left arcs");
        let right = arcs(&last, false);
        let corners = [Point::new(70.0, 0.0), Point::new(70.0, 36.0)];
        assert_eq!(right, arcs(&whole, false), "the right arcs");
        assert!(corners.iter().all(|corner| last.contains(corner)));
        assert_eq!(last.len(), right.len() + 2, "and two square corners");
    }

    #[test]
    fn a_shape_no_larger_than_its_line_is_a_plain_outline() {
        let lengths = Lengths::base();
        let (measure, measures) = (HalfEm::default(), Measures::default());
        let ctx = Ctx::new(&lengths, &measure, &measures);
        let line = (ColorToken::Border, LengthToken::ThinLineWidth);
        let rounding = (LengthToken::SmallRadius, Corners::All);
        for (width, plain) in [(0.0, true), (1.0, true), (2.0, false)] {
            let drawn = rounded_outline(ctx, line, rect(0.0, width), rounding);
            let is_plain = matches!(drawn, Command::StrokeRects { .. });
            assert_eq!(is_plain, plain, "{width} wide: {drawn:?}");
        }
        let flat = Rect {
            height: 1.0,
            ..rect(0.0, 20.0)
        };
        let drawn = rounded_outline(ctx, line, flat, rounding);
        assert!(matches!(drawn, Command::StrokeRects { .. }), "{drawn:?}");
    }

    #[test]
    fn a_shadow_lies_in_pieces_around_the_control_below_or_above_its_panel() {
        let at = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        // The panel starts 7 right of the control, so neither has a side on the other's.
        let opener = Opener {
            rect: at(40.0, 100.0, 30.0, 20.0),
            ring: 2.0,
            clip: at(0.0, 0.0, 300.0, 300.0),
        };
        let pieces = |panel: Rect, offset: f32| -> Vec<Rect> {
            let mut lengths = Lengths::base();
            lengths.set_length(LengthToken::ShadowOffset, offset);
            lengths.set_length(LengthToken::ShadowBlur, 9.0);
            let (measure, measures) = (HalfEm::default(), Measures::default());
            let ctx = Ctx::new(&lengths, &measure, &measures);
            shadow_around(ctx, panel, opener)
                .iter()
                .map(|command| {
                    let Command::Clip { rect, .. } = command else {
                        panic!("in a clip: {command:?}");
                    };
                    *rect
                })
                .collect()
        };
        // With its ring the control goes from (38, 98) to (72, 122). The shadow reaches 10 past the
        // panel on every side, and is moved down by the offset.
        assert_eq!(
            pieces(at(47.0, 50.0, 60.0, 42.0), 25.0),
            [
                at(37.0, 65.0, 80.0, 33.0),
                at(37.0, 98.0, 3.0, 2.0),
                at(70.0, 98.0, 47.0, 2.0),
                at(37.0, 100.0, 1.0, 22.0),
                at(72.0, 100.0, 45.0, 22.0),
                at(37.0, 122.0, 80.0, 5.0),
            ],
            "above the control, whose upper corners have a notch"
        );
        assert_eq!(
            pieces(at(47.0, 128.0, 60.0, 42.0), 3.0),
            [
                at(37.0, 121.0, 3.0, 1.0),
                at(70.0, 121.0, 47.0, 1.0),
                at(37.0, 122.0, 80.0, 61.0),
            ],
            "below it, whose lower corners have one"
        );
    }

    #[test]
    fn an_intersection_is_what_both_cover() {
        let (a, b) = (
            Rect {
                x: 10.0,
                y: 20.0,
                width: 50.0,
                height: 60.0,
            },
            Rect {
                x: 30.0,
                y: 50.0,
                width: 90.0,
                height: 10.0,
            },
        );
        let both = Rect {
            x: 30.0,
            y: 50.0,
            width: 30.0,
            height: 10.0,
        };
        assert_eq!((intersection(a, b), intersection(b, a)), (both, both));
    }

    #[test]
    fn whole_rounds_to_the_nearest_with_halves_up() {
        for (value, expected) in [
            (0.0, 0.0),
            (2.4, 2.0),
            (2.5, 3.0),
            (2.6, 3.0),
            (-0.4, 0.0),
            (-0.5, 0.0),
            (-2.4, -2.0),
            (-2.6, -3.0),
        ] {
            assert!((whole(value) - expected).abs() < 1e-6, "{value}");
        }
    }
}
