#![expect(
    clippy::float_cmp,
    clippy::cast_precision_loss,
    reason = "a point no band covers has an alpha of exactly 0, and the steps are small integers"
)]

use alloc::vec;

use super::*;

const BLACK: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 255,
};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Whether `point` lies in the triangle, edges included.
fn in_triangle([a, b, c]: [Point; 3], point: Point) -> bool {
    let side = |p: Point, q: Point| (q.x - p.x) * (point.y - p.y) - (q.y - p.y) * (point.x - p.x);
    let (ab, bc, ca) = (side(a, b), side(b, c), side(c, a));
    (ab >= 0.0 && bc >= 0.0 && ca >= 0.0) || (ab <= 0.0 && bc <= 0.0 && ca <= 0.0)
}

/// The alpha, from 0 to 1, that `bands` filled over each other leave at `point`.
fn alpha_at(bands: &[Band], point: Point) -> f32 {
    bands
        .iter()
        .filter(|band| band.triangles.iter().any(|t| in_triangle(*t, point)))
        .fold(0.0, |covered, band| {
            let alpha = f32::from(band.color.a) / 255.0;
            covered + alpha * (1.0 - covered)
        })
}

#[test]
fn nothing_for_an_empty_or_broken_rectangle_or_a_clear_colour() {
    let clear = Color { a: 0, ..BLACK };
    assert!(bands(rect(0.0, 0.0, 0.0, 10.0), 4.0, 2.0, 8.0, BLACK).is_empty());
    assert!(bands(rect(0.0, 0.0, 10.0, -1.0), 4.0, 2.0, 8.0, BLACK).is_empty());
    assert!(bands(rect(f32::NAN, 0.0, 10.0, 10.0), 4.0, 2.0, 8.0, BLACK).is_empty());
    assert!(bands(rect(0.0, 0.0, 10.0, 10.0), f32::INFINITY, 2.0, 8.0, BLACK).is_empty());
    assert!(bands(rect(0.0, 0.0, 10.0, 10.0), 4.0, f32::NAN, 8.0, BLACK).is_empty());
    assert!(bands(rect(0.0, 0.0, 10.0, 10.0), 4.0, 2.0, f32::NAN, BLACK).is_empty());
    assert!(bands(rect(0.0, 0.0, 10.0, 10.0), 4.0, 2.0, 8.0, clear).is_empty());
}

#[test]
fn no_blur_is_one_hard_band_moved_down() {
    let colour = Color { a: 100, ..BLACK };
    let drawn = bands(rect(10.0, 10.0, 20.0, 20.0), 0.0, 5.0, 0.0, colour);
    assert_eq!(drawn.len(), 1, "one band");
    let band = drawn.first().map(|band| band.color);
    assert_eq!(band, Some(colour), "the colour as it is");
    assert!(
        alpha_at(&drawn, Point::new(10.5, 15.5)) > 0.0,
        "the moved top-left"
    );
    assert!(
        alpha_at(&drawn, Point::new(29.5, 34.5)) > 0.0,
        "the moved bottom-right"
    );
    assert_eq!(
        alpha_at(&drawn, Point::new(20.0, 12.0)),
        0.0,
        "above the moved top"
    );
    assert_eq!(
        alpha_at(&drawn, Point::new(20.0, 36.0)),
        0.0,
        "below the moved bottom"
    );
    // A negative blur counts as none.
    assert_eq!(
        bands(rect(10.0, 10.0, 20.0, 20.0), 0.0, 5.0, -3.0, colour),
        drawn
    );
}

#[test]
fn a_band_for_each_pixel_of_blur_up_to_the_most() {
    let count = |blur| bands(rect(0.0, 0.0, 200.0, 200.0), 0.0, 0.0, blur, BLACK).len();
    assert_eq!(count(1.0), 1);
    assert_eq!(count(4.0), 4);
    assert_eq!(count(4.5), 5, "a part pixel takes a band");
    assert_eq!(count(32.0), 32);
    assert_eq!(count(100.0), usize::from(MAX_BANDS), "capped");
}

#[test]
fn the_shadow_fades_from_full_inside_to_nothing_past_the_blur() {
    let colour = Color { a: 180, ..BLACK };
    let (blur, offset) = (16.0, 6.0);
    let surface = rect(100.0, 100.0, 200.0, 100.0);
    let drawn = bands(surface, 8.0, offset, blur, colour);
    let full = 180.0 / 255.0;
    // Along a line down from the middle of the moved bottom edge at y = 206.
    let at = |down: f32| alpha_at(&drawn, Point::new(200.0, 206.0 + down));
    assert!((at(-blur - 1.0) - full).abs() < 0.01, "full inside");
    assert!(
        (at(0.0) - full / 2.0).abs() < 0.05,
        "half at the edge: {}",
        at(0.0)
    );
    assert_eq!(at(blur + 1.0), 0.0, "nothing past the blur");
    let samples: Vec<f32> = (-20..=20).map(|step| at(step as f32)).collect();
    assert!(
        samples.windows(2).all(|pair| pair[0] >= pair[1]),
        "fades out without a step back: {samples:?}"
    );
    // Above the surface the shadow reaches less far, since it falls down.
    let above = alpha_at(&drawn, Point::new(200.0, 100.0 + offset - blur + 2.0));
    let below = alpha_at(&drawn, Point::new(200.0, 200.0 + offset + blur - 2.0));
    assert!(
        above > 0.0 && (above - below).abs() < 0.01,
        "even around the moved shape"
    );
    assert_eq!(alpha_at(&drawn, Point::new(200.0, 100.0 - blur + 2.0)), 0.0);
}

#[test]
fn bands_go_from_the_widest_to_the_narrowest() {
    let drawn = bands(rect(0.0, 0.0, 100.0, 100.0), 4.0, 0.0, 8.0, BLACK);
    let left = |band: &Band| {
        band.triangles
            .iter()
            .flatten()
            .map(|point| point.x)
            .fold(f32::INFINITY, f32::min)
    };
    let edges: Vec<f32> = drawn.iter().map(left).collect();
    assert!(
        edges.windows(2).all(|pair| pair[0] < pair[1]),
        "each band starts right of the one before: {edges:?}"
    );
    // The widest band stands for the middle of the outermost pixel of the blur.
    assert!(edges.first().is_some_and(|x| (x + 7.0).abs() < 0.01));
}

#[test]
fn rounded_outline_has_five_points_a_corner_and_clamps_its_radius() {
    let outline = rounded_outline(rect(0.0, 0.0, 20.0, 10.0), 4.0);
    assert_eq!(outline.len(), 20);
    assert_eq!(outline.first(), Some(&Point::new(0.0, 4.0)), "left edge");
    assert_eq!(outline.get(4), Some(&Point::new(4.0, 0.0)), "top edge");
    assert_eq!(outline.get(9), Some(&Point::new(20.0, 4.0)), "right edge");
    assert_eq!(
        outline.get(14),
        Some(&Point::new(16.0, 10.0)),
        "bottom edge"
    );
    let middle = outline.get(2).copied().unwrap_or(Point::new(0.0, 0.0));
    assert!((middle.x - 1.171_573).abs() < 1e-4 && (middle.y - 1.171_573).abs() < 1e-4);
    // A radius past half the height is cut to it, and none gives square corners.
    let round = rounded_outline(rect(0.0, 0.0, 20.0, 10.0), 50.0);
    assert_eq!(round.get(4), Some(&Point::new(5.0, 0.0)));
    let square = rounded_outline(rect(0.0, 0.0, 20.0, 10.0), -1.0);
    assert!(square.iter().take(5).all(|p| *p == Point::new(0.0, 0.0)));
}

#[test]
fn fan_closes_the_outline() {
    let outline = vec![
        Point::new(0.0, 0.0),
        Point::new(2.0, 0.0),
        Point::new(2.0, 2.0),
        Point::new(0.0, 2.0),
    ];
    let centre = Point::new(1.0, 1.0);
    assert_eq!(
        fan(centre, &outline),
        vec![
            [centre, Point::new(0.0, 0.0), Point::new(2.0, 0.0)],
            [centre, Point::new(2.0, 0.0), Point::new(2.0, 2.0)],
            [centre, Point::new(2.0, 2.0), Point::new(0.0, 2.0)],
            [centre, Point::new(0.0, 2.0), Point::new(0.0, 0.0)],
        ]
    );
    assert!(fan(centre, outline.get(..2).unwrap_or_default()).is_empty());
}

#[test]
fn a_faint_shadow_still_reaches_its_full_strength_inside() {
    // 41 is the light theme's shadow: each of 32 bands gets about 1 of it, and rounding each
    // band alone would lose or gain a few in all.
    for alpha in [41, 3, 255] {
        let colour = Color { a: alpha, ..BLACK };
        let drawn = bands(rect(0.0, 0.0, 200.0, 200.0), 0.0, 0.0, 32.0, colour);
        let inside = alpha_at(&drawn, Point::new(100.0, 100.0));
        let full = f32::from(alpha) / 255.0;
        assert!(
            (inside - full).abs() <= 0.5 / 255.0 + 1e-4,
            "alpha {alpha}: {inside} inside, not {full}"
        );
    }
}

/// The smallest rectangle holding every corner of `band`'s triangles.
fn bounds(band: &Band) -> (f32, f32, f32, f32) {
    let points = band.triangles.iter().flatten();
    points.fold(
        (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ),
        |(left, top, right, bottom), p| {
            (left.min(p.x), top.min(p.y), right.max(p.x), bottom.max(p.y))
        },
    )
}

#[test]
fn each_band_is_the_moved_shape_grown_by_its_reach_with_rounder_corners_fanned_from_its_middle() {
    // A blur of 4: four bands reaching 3, 1, -1 and -3 past the moved shape (10, 15, 40, 20).
    let drawn = bands(rect(10.0, 10.0, 40.0, 20.0), 2.0, 5.0, 4.0, BLACK);
    let reaches = [3.0, 1.0, -1.0, -3.0];
    assert_eq!(drawn.len(), reaches.len());
    for (band, reach) in drawn.iter().zip(reaches) {
        let (left, top, right, bottom) = bounds(band);
        let expected = (10.0 - reach, 15.0 - reach, 50.0 + reach, 35.0 + reach);
        assert!(
            (left - expected.0).abs() < 1e-4
                && (top - expected.1).abs() < 1e-4
                && (right - expected.2).abs() < 1e-4
                && (bottom - expected.3).abs() < 1e-4,
            "reach {reach}: {:?} is not {expected:?}",
            (left, top, right, bottom)
        );
        let middle = Point::new(30.0, 25.0);
        assert!(
            band.triangles.iter().all(|triangle| triangle[0] == middle),
            "fanned from the middle"
        );
        // The first outline point is the top of the left edge, where the corner's arc starts.
        let first = band.triangles.first().map(|triangle| triangle[1]);
        let corner = (2.0_f32 + reach).max(0.0);
        assert_eq!(first, Some(Point::new(10.0 - reach, 15.0 - reach + corner)));
    }
}

#[test]
fn a_band_with_no_width_left_is_left_out() {
    // Two wide: of the reaches 3, 1, -1 and -3, the last two leave no width.
    let drawn = bands(rect(0.0, 0.0, 2.0, 100.0), 0.0, 0.0, 4.0, BLACK);
    assert_eq!(drawn.len(), 2);
    let tall = bands(rect(0.0, 0.0, 100.0, 2.0), 0.0, 0.0, 4.0, BLACK);
    assert_eq!(tall.len(), 2, "nor height");
}

#[test]
fn rounded_outline_ends_its_last_corner_on_the_left_edge() {
    let outline = rounded_outline(rect(0.0, 0.0, 20.0, 10.0), 4.0);
    assert_eq!(outline.get(19), Some(&Point::new(0.0, 6.0)));
}

#[test]
fn a_triangle_outline_fans_into_three() {
    let centre = Point::new(1.0, 1.0);
    let outline = [
        Point::new(0.0, 0.0),
        Point::new(2.0, 0.0),
        Point::new(1.0, 2.0),
    ];
    assert_eq!(fan(centre, &outline).len(), 3);
}
