//! The fills that draw a [`Command::Shadow`](crate::Command::Shadow), shared by every frontend
//! so a shadow has the same pixels on each (#677).
//!
//! A shadow is a stack of rounded shapes around the surface, from the widest to the narrowest,
//! each a little more opaque where it covers the ones under it. Where `n` bands overlap, the
//! shadow is as strong as a blur's edge is at that distance: the stack approximates a Gaussian
//! blur with the smooth step `3t² - 2t³` across twice the blur, whose slope in the middle is
//! within a tenth of the Gaussian's with σ half the blur. It's a few dozen convex fills, so it
//! costs a frontend about what the surface does, with no blur pass or offscreen image.

use alloc::vec::Vec;

use crate::{Color, Point, Rect};

/// The most bands a shadow is drawn with, however wide its blur. At 32 bands a 32-pixel blur
/// steps by 2 pixels, and each band adds at most about 5 % of the colour's alpha, which no
/// eye resolves as steps on the soft side of a surface.
pub const MAX_BANDS: u16 = 32;

/// One band of a shadow: a rounded shape, as triangles, to fill with `color`.
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    /// The fill, the shadow's colour with the band's share of its alpha.
    pub color: Color,
    /// The shape: a fan of triangles from its centre.
    pub triangles: Vec<[Point; 3]>,
}

/// The bands that draw a shadow of `rect` with corners of `radius`, moved down by `offset`,
/// blurred by `blur`, in `color`, in the order to fill them. All lengths are in pixels.
///
/// Empty for a rectangle with no width or height, a field that isn't finite, or a colour with
/// no alpha. A negative radius or blur counts as 0, and a blur of 0 gives one band, the moved
/// shape in `color`.
#[must_use]
pub fn bands(rect: Rect, radius: f32, offset: f32, blur: f32, color: Color) -> Vec<Band> {
    let fields = [
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        radius,
        offset,
        blur,
    ];
    if !fields.iter().all(|field| field.is_finite())
        || rect.width <= 0.0
        || rect.height <= 0.0
        || color.a == 0
    {
        return Vec::new();
    }
    let shape = Rect {
        y: rect.y + offset,
        ..rect
    };
    let radius = radius.max(0.0);
    let blur = blur.max(0.0);
    let count = band_count(blur);
    let full = f32::from(color.a) / 255.0;
    let mut bands = Vec::with_capacity(usize::from(count));
    let mut covered = 0.0_f32;
    for index in 1..=count {
        let reach = band_reach(blur, index, count);
        let target = full * smooth_step(ratio(index, count));
        // Filling over what the wider bands left, this band's alpha makes the stack reach
        // `target` where it lies: `covered + alpha * (1 - covered)`. `covered` counts the alpha
        // each band was given as a byte, so the next band makes up what rounding lost. Once a
        // band covers fully, this is 0 / 0, which `alpha_byte` turns into no band.
        let alpha = (target - covered) / (1.0 - covered);
        let Some(band) = grow(shape, reach) else {
            continue;
        };
        let band_color = Color {
            a: alpha_byte(alpha),
            ..color
        };
        if band_color.a == 0 {
            continue;
        }
        covered += f32::from(band_color.a) / 255.0 * (1.0 - covered);
        bands.push(Band {
            color: band_color,
            triangles: fan(centre(band), &rounded_outline(band, radius + reach)),
        });
    }
    bands
}

/// How many bands a blur of `blur` pixels is drawn with: one per pixel of blur, at least one and
/// at most [`MAX_BANDS`].
fn band_count(blur: f32) -> u16 {
    // The first count that covers the blur, over a bounded range rather than a loop that
    // counts up, so no slip in the arithmetic can run forever.
    (1..MAX_BANDS)
        .find(|&count| f32::from(count) >= blur)
        .unwrap_or(MAX_BANDS)
}

/// How far band `index` of `count` reaches past the shape's edge: from almost `blur` for the
/// first, widest band to almost `-blur` for the last. Each band stands for the middle of its
/// share of the span.
fn band_reach(blur: f32, index: u16, count: u16) -> f32 {
    let middle = (2.0 * f32::from(index) - 1.0) / f32::from(count);
    blur * (1.0 - middle)
}

/// `index / count` as a fraction from 0 to 1.
fn ratio(index: u16, count: u16) -> f32 {
    f32::from(index) / f32::from(count)
}

/// The smooth step `3t² - 2t³` for `t` from 0 to 1.
fn smooth_step(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// An alpha from 0 to 1 as a byte, rounded to the nearest, and NaN as 0, as `as` casts it.
fn alpha_byte(alpha: f32) -> u8 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is from 0.5 to 255.5, so it truncates to 0 to 255"
    )]
    let byte = (alpha.max(0.0).min(1.0) * 255.0 + 0.5) as u8;
    byte
}

/// The middle of `rect`.
fn centre(rect: Rect) -> Point {
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

/// `rect` grown by `by` on every side, or `None` once it has no width or height left.
fn grow(rect: Rect, by: f32) -> Option<Rect> {
    let grown = Rect {
        x: rect.x - by,
        y: rect.y - by,
        width: rect.width + 2.0 * by,
        height: rect.height + 2.0 * by,
    };
    (grown.width > 0.0 && grown.height > 0.0).then_some(grown)
}

/// Unit-circle `(cos, sin)` samples across a 90-degree corner in four 22.5-degree steps.
const QUARTER_ARC: [(f32, f32); 5] = [
    (1.0, 0.0),
    (0.923_879_5, 0.382_683_43),
    (0.707_106_77, 0.707_106_77),
    (0.382_683_43, 0.923_879_5),
    (0.0, 1.0),
];

/// The outline of `rect` with corners of `radius`, clockwise from the top of its left edge: five
/// points on each corner's arc. A radius past half the shorter side is cut to it, and a radius
/// of 0 or less gives the four corners, each repeated.
#[must_use]
pub fn rounded_outline(rect: Rect, radius: f32) -> Vec<Point> {
    // Not `clamp`: its panic message formats floats, which costs the lite web build 25 KB.
    let radius = radius.min(rect.width.min(rect.height) / 2.0).max(0.0);
    let (left, top) = (rect.x, rect.y);
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    // Each corner: its arc's centre, then the arm towards the edge it leaves and the one
    // towards the edge it joins.
    let corners = [
        (
            (left + radius, top + radius),
            (-radius, 0.0),
            (0.0, -radius),
        ),
        (
            (right - radius, top + radius),
            (0.0, -radius),
            (radius, 0.0),
        ),
        (
            (right - radius, bottom - radius),
            (radius, 0.0),
            (0.0, radius),
        ),
        (
            (left + radius, bottom - radius),
            (0.0, radius),
            (-radius, 0.0),
        ),
    ];
    let mut points = Vec::with_capacity(corners.len() * QUARTER_ARC.len());
    for (centre, start, end) in corners {
        for (cos, sin) in QUARTER_ARC {
            points.push(Point::new(
                centre.0 + start.0 * cos + end.0 * sin,
                centre.1 + start.1 * cos + end.1 * sin,
            ));
        }
    }
    points
}

/// Triangles from `centre`, a point inside the convex `outline`, to each of the outline's
/// edges, closing it. Fewer than three points give none.
#[must_use]
pub fn fan(centre: Point, outline: &[Point]) -> Vec<[Point; 3]> {
    if outline.len() < 3 {
        return Vec::new();
    }
    let mut triangles = Vec::with_capacity(outline.len());
    for pair in outline.windows(2) {
        if let [a, b] = pair {
            triangles.push([centre, *a, *b]);
        }
    }
    if let (Some(&last), Some(&first)) = (outline.last(), outline.first()) {
        triangles.push([centre, last, first]);
    }
    triangles
}

#[cfg(test)]
mod tests;
