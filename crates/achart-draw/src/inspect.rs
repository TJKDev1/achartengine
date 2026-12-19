//! Finding the command that drew a point of a draw list, for Inspect (ADR 0093).
//!
//! [`topmost`] walks a list from its last command to its first, so the first command that
//! covers the point is the one drawn on top. [`tokens`] lists the theme tokens that command
//! carries, which an inspector traces to the layers that set them with
//! [`Theme::source`](crate::theme::Theme::source).

use alloc::vec::Vec;
use core::fmt;

use crate::text::{Measure, Run};
use crate::theme::{ColorToken, Theme, Token};
use crate::{Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};

/// What [`topmost`] needs besides the list: the theme the list was drawn with, to give token
/// widths and font sizes their pixels, a measurer for the boxes of text, and how far from a
/// line a point may be and still be on it.
#[derive(Clone, Copy)]
pub struct Probe<'a> {
    /// The theme the list was drawn with.
    pub theme: &'a Theme,
    /// Measures text as the frontend draws it.
    pub measure: &'a dyn Measure,
    /// How many pixels beyond a line's edge still count as the line, so a line one pixel wide
    /// can be pointed at. Fills and text take no tolerance.
    pub tolerance: f32,
}

impl fmt::Debug for Probe<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Probe")
            .field("tolerance", &self.tolerance)
            .finish_non_exhaustive()
    }
}

/// The command drawn on top at a point, from [`topmost`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found<'a> {
    /// The index in the list of the top-level command that holds it: the command itself, or
    /// the clip it is in.
    pub index: usize,
    /// The command that covers the point, inside any clips.
    pub command: &'a Command,
}

/// The command of `commands` drawn on top at `point`, or `None` if no command covers it.
///
/// A clip holds the point only inside its rectangle, and the commands in it see the point moved
/// back by its offset. A filled rectangle or triangle covers its inside, edges included. A
/// segment or polyline covers the points within half its width plus the tolerance, its dashes'
/// gaps included, since a user pointing at a dashed line means it. A rectangle's outline covers
/// the band of its width inside the edge, grown by the tolerance. Text covers the box of its
/// measured advance, ascent and descent from its origin. A shadow covers nothing, and neither
/// does a shape with a field that isn't finite.
#[must_use]
pub fn topmost<'a>(commands: &'a [Command], point: Point, probe: &Probe<'_>) -> Option<Found<'a>> {
    commands
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, command)| {
            covering(command, point, probe).map(|command| Found { index, command })
        })
}

/// The tokens `command` draws with: its colour first, then its line width and dashes, or its
/// font size, font and weight, or a shadow's offset, blur and radius. A [`Paint::Surface`] gives
/// the surface it names on step 0 of the ladder, where charts draw. A clip carries none.
#[must_use]
pub fn tokens(command: &Command) -> Vec<Token> {
    tokens_on(command, 0)
}

/// As [`tokens`], for a command drawn on `step` of the ladder of surfaces, as a panel's list is
/// (ADR 0061): a [`Paint::Surface`] gives the surface it names that many steps above `step`,
/// as [`Theme::paint`] resolves it.
#[must_use]
pub fn tokens_on(command: &Command, step: u8) -> Vec<Token> {
    let on_step = |paint| paint_token(paint, step);
    let mut tokens = Vec::new();
    match command {
        Command::FillRects { color, .. } | Command::FillTriangles { color, .. } => {
            tokens.extend(on_step(*color));
        }
        Command::Segments { stroke, .. }
        | Command::Polyline { stroke, .. }
        | Command::StrokeRects { stroke, .. } => {
            tokens.extend(on_step(stroke.color));
            tokens.extend(length_token(stroke.width));
            if let Dash::Token(dash) = stroke.dash {
                tokens.push(dash.into());
            }
        }
        Command::Text {
            color,
            size,
            font,
            weight,
            ..
        } => {
            tokens.extend(on_step(*color));
            tokens.extend(length_token(*size));
            let Font::Token(font) = font;
            tokens.push((*font).into());
            if let Weight::Token(weight) = weight {
                tokens.push((*weight).into());
            }
        }
        Command::Shadow {
            radius,
            color,
            offset,
            blur,
            ..
        } => {
            tokens.extend(on_step(*color));
            for length in [*offset, *blur, *radius] {
                tokens.extend(length_token(length));
            }
        }
        Command::Clip { .. } => {}
    }
    tokens
}

/// `command`, or the command inside it, that covers `point`.
fn covering<'a>(command: &'a Command, point: Point, probe: &Probe<'_>) -> Option<&'a Command> {
    let covers = match command {
        Command::FillRects { rects, .. } => rects.iter().any(|rect| in_rect(*rect, point, 0.0)),
        Command::FillTriangles { triangles, .. } => {
            triangles.iter().any(|corners| in_triangle(*corners, point))
        }
        Command::Segments { stroke, segments } => reach(*stroke, probe).is_some_and(|reach| {
            segments
                .iter()
                .any(|[a, b]| near_segment(*a, *b, point, reach))
        }),
        Command::Polyline { stroke, points } => reach(*stroke, probe).is_some_and(|reach| {
            points
                .windows(2)
                .any(|pair| matches!(pair, [a, b] if near_segment(*a, *b, point, reach)))
        }),
        Command::StrokeRects { stroke, rects } => {
            let width = probe.theme.pixels(stroke.width);
            rects
                .iter()
                .any(|rect| on_outline(*rect, width, point, probe.tolerance))
        }
        Command::Text {
            origin,
            content,
            size,
            font,
            weight,
            ..
        } => {
            let run = Run {
                content,
                size: probe.theme.pixels(*size),
                font: *font,
                weight: *weight,
            };
            in_text(*origin, &run, point, probe.measure)
        }
        // A shadow is the look of the surface above it, which is what a user pointing there
        // means.
        Command::Shadow { .. } => false,
        Command::Clip {
            offset,
            rect,
            commands,
        } => return in_clip((*offset, *rect, commands), point, probe),
    };
    covers.then_some(command)
}

/// The command of a clip's `commands`, moved by `offset` and limited to `rect`, that covers
/// `point`.
fn in_clip<'a>(
    (offset, rect, commands): (Point, Rect, &'a [Command]),
    point: Point,
    probe: &Probe<'_>,
) -> Option<&'a Command> {
    // An offset that isn't finite makes `inner` infinite or NaN, which no finite rectangle holds.
    let inner = Point::new(point.x - offset.x, point.y - offset.y);
    if !in_rect(rect, inner, 0.0) {
        return None;
    }
    commands
        .iter()
        .rev()
        .find_map(|command| covering(command, inner, probe))
}

/// Whether `point` lies in the box of `run` drawn with its baseline starting at `origin`.
fn in_text(origin: Point, run: &Run<'_>, point: Point, measure: &dyn Measure) -> bool {
    let metrics = measure.measure(run);
    let bounds = Rect {
        x: origin.x,
        y: origin.y - metrics.ascent,
        width: metrics.advance,
        height: metrics.ascent + metrics.descent,
    };
    in_rect(bounds, point, 0.0)
}

/// The colour token `paint` names on `step`, if it names one.
fn paint_token(paint: Paint, step: u8) -> Option<Token> {
    match paint {
        Paint::Color(_) => None,
        Paint::Token(token) | Paint::Raised(token, _) => Some(token.into()),
        Paint::Surface(raise) => {
            let step = step.saturating_add(raise).min(Theme::TOP_STEP);
            Some(ColorToken::surface(step).into())
        }
    }
}

/// The length token `length` names, if it names one.
fn length_token(length: Length) -> Option<Token> {
    match length {
        Length::Pixels(_) => None,
        Length::Token(token) => Some(token.into()),
    }
}

/// How far from a line's middle a point may be and still be on it: half its width plus the
/// tolerance. `None` for a width that isn't finite, which draws nothing; a negative width counts
/// as 0.
fn reach(stroke: Stroke, probe: &Probe<'_>) -> Option<f32> {
    let width = probe.theme.pixels(stroke.width);
    width
        .is_finite()
        .then(|| width.max(0.0) / 2.0 + probe.tolerance)
}

/// Whether `point` lies in `rect` grown by `grow` on every side. A rectangle with no width or
/// height, or with a field that isn't finite, holds nothing; a negative width or height reaches
/// left or up.
fn in_rect(rect: Rect, point: Point, grow: f32) -> bool {
    let Some((left, top, right, bottom)) = edges(rect) else {
        return false;
    };
    point.x >= left - grow
        && point.x <= right + grow
        && point.y >= top - grow
        && point.y <= bottom + grow
}

/// The left, top, right and bottom of `rect`, or `None` if it has no area or a field isn't
/// finite.
fn edges(rect: Rect) -> Option<(f32, f32, f32, f32)> {
    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    let finite = [x, y, width, height].iter().all(|value| value.is_finite());
    if !finite || width == 0.0 || height == 0.0 {
        return None;
    }
    Some((
        x.min(x + width),
        y.min(y + height),
        x.max(x + width),
        y.max(y + height),
    ))
}

/// Whether `point` lies on the outline of `rect` drawn `width` wide inside its edge, grown by
/// `tolerance` both ways. A line at least half as wide as the rectangle fills it, as frontends
/// draw it. A width that isn't finite draws nothing, and a negative one counts as 0.
fn on_outline(rect: Rect, width: f32, point: Point, tolerance: f32) -> bool {
    let Some((left, top, right, bottom)) = edges(rect) else {
        return false;
    };
    if !width.is_finite() {
        return false;
    }
    if !in_rect(rect, point, tolerance) {
        return false;
    }
    let band = width.max(0.0) + tolerance;
    let inside = point.x > left + band
        && point.x < right - band
        && point.y > top + band
        && point.y < bottom - band;
    !inside
}

/// Whether `point` lies in the triangle `corners`, edges included, in either winding order.
/// A triangle with no area holds nothing.
fn in_triangle([a, b, c]: [Point; 3], point: Point) -> bool {
    let area = cross(a, b, c);
    if area == 0.0 || !area.is_finite() {
        return false;
    }
    let sides = [cross(a, b, point), cross(b, c, point), cross(c, a, point)];
    // Signs are compared instead of multiplied, since the product of two tiny values can
    // underflow to zero and put an outside point inside.
    let on_inner_side = |side: &f32| {
        if area.is_sign_positive() {
            *side >= 0.0
        } else {
            *side <= 0.0
        }
    };
    sides.iter().all(on_inner_side)
}

/// Twice the signed area of the triangle `a`, `b`, `p`: which side of the line `a` to `b`
/// the point `p` is on.
fn cross(a: Point, b: Point, p: Point) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

/// Whether `point` is within `reach` of the segment from `a` to `b`.
///
/// An end that isn't finite makes the squared length infinite or NaN, so the nearest point isn't
/// finite and the final comparison is false: such a segment covers nothing.
fn near_segment(a: Point, b: Point, point: Point, reach: f32) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length_squared = dx * dx + dy * dy;
    // A segment with both ends in one place divides 0 by 0, and `max` turns that NaN into 0,
    // the end `a`.
    let along = (((point.x - a.x) * dx + (point.y - a.y) * dy) / length_squared)
        .max(0.0)
        .min(1.0);
    let (nearest_x, nearest_y) = (a.x + along * dx, a.y + along * dy);
    let (off_x, off_y) = (point.x - nearest_x, point.y - nearest_y);
    off_x * off_x + off_y * off_y <= reach * reach
}

#[cfg(test)]
mod tests;
