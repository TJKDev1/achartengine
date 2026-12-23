//! Smooth edges: how much of each pixel the triangles cover, worked out as the GPU does.

use achart_core::{Column, ColumnValues, Dataset, Timestamp};
use achart_draw::theme::Theme;
use achart_draw::{Color, Command, Dash, DashPattern, Length, Point, Rect, Stroke};
use achart_series::AreaStyle;
use achart_view::{LinearScale, Session, SessionScale, Sessions, Span};

use super::stroke::Ends;
use super::{BlendStep, Surface, Triangles, Vertex, triangles};
use crate::text::{MAX_ATLAS_SIZE, Text};

/// The surface's size: 64 pixels a side.
const SIZE: u8 = 64;

fn draw(commands: &[Command]) -> Triangles {
    triangles(
        commands,
        &Theme::default(),
        Surface {
            width: f32::from(SIZE),
            height: f32::from(SIZE),
            scale_factor: 1.0,
        },
        &mut Text::new(MAX_ATLAS_SIZE).unwrap(),
    )
}

fn pen(width: f32) -> Stroke {
    Stroke {
        color: Color::rgb(255, 0, 0).into(),
        width: Length::Pixels(width),
        dash: Dash::SOLID,
    }
}

fn see_through(width: f32) -> Stroke {
    Stroke {
        color: Color {
            r: 255,
            g: 0,
            b: 0,
            a: 128,
        }
        .into(),
        ..pen(width)
    }
}

fn points(points: &[(f32, f32)]) -> Vec<Point> {
    points.iter().map(|&(x, y)| Point::new(x, y)).collect()
}

fn polyline(stroke: Stroke, line: &[(f32, f32)]) -> Command {
    Command::Polyline {
        stroke,
        points: points(line),
    }
}

fn segment(stroke: Stroke, from: (f32, f32), to: (f32, f32)) -> Command {
    Command::Segments {
        stroke,
        segments: vec![[Point::new(from.0, from.1), Point::new(to.0, to.1)]],
    }
}

fn fill(triangles: &[[(f32, f32); 3]]) -> Command {
    Command::FillTriangles {
        color: Color::rgb(255, 0, 0).into(),
        triangles: triangles
            .iter()
            .map(|corners| corners.map(|(x, y)| Point::new(x, y)))
            .collect(),
    }
}

/// `value` kept between 0 and 1.
fn clamp_to_one(value: f32) -> f32 {
    value.max(0.0).min(1.0)
}

/// A vertex's place in pixels.
fn pixel(vertex: &Vertex) -> (f32, f32) {
    let [x, y] = vertex.position;
    let size = f32::from(SIZE);
    (f32::midpoint(x, 1.0) * size, (1.0 - y) / 2.0 * size)
}

/// How much `triangle` covers the pixel point `at`, alpha included, as the shader works it out,
/// or `None` if the point lies outside it.
fn coverage([a, b, c]: &[Vertex; 3], at: (f32, f32)) -> Option<f32> {
    let [pa, pb, pc] = [a, b, c].map(pixel);
    let area = |p: (f32, f32), q: (f32, f32), r: (f32, f32)| {
        (q.0 - p.0) * (r.1 - p.1) - (r.0 - p.0) * (q.1 - p.1)
    };
    let whole = area(pa, pb, pc);
    if whole == 0.0 {
        return None;
    }
    let shares = [area(at, pb, pc), area(pa, at, pc), area(pa, pb, at)].map(|part| part / whole);
    if shares.iter().any(|&share| share < 0.0) {
        return None;
    }
    let mix = |of: fn(&Vertex) -> f32| {
        [a, b, c]
            .into_iter()
            .zip(shares)
            .map(|(vertex, share)| of(vertex) * share)
            .sum::<f32>()
    };
    let half = -a.uv[0];
    let edge = if half > 0.0 {
        clamp_to_one(half + 0.5 - mix(|vertex| vertex.uv[1]).abs())
    } else {
        1.0
    };
    Some(edge * mix(|vertex| f32::from(vertex.color[3]) / 255.0))
}

/// How opaque the middle of the pixel at column `x` and row `y` is once every batch is drawn.
fn opacity(drawn: &Triangles, (x, y): (u8, u8)) -> f32 {
    // A GPU gives a point on an edge that two triangles share to one of them. A point just beside
    // it does the same here.
    let at = (f32::from(x) + 0.500_13, f32::from(y) + 0.500_07);
    let (mut red, mut target_alpha) = (0.0_f32, 1.0_f32);
    for batch in &drawn.batches {
        for triangle in drawn.vertices[batch.vertices.clone()].as_chunks::<3>().0 {
            let Some(covered) = coverage(triangle, at) else {
                continue;
            };
            match batch.step {
                BlendStep::Direct => red += covered * (1.0 - red),
                BlendStep::Erase => target_alpha = covered,
                BlendStep::Cover => target_alpha = target_alpha.max(covered),
                BlendStep::Reveal => {
                    red += target_alpha * (1.0 - red);
                    target_alpha = covered;
                }
            }
        }
    }
    assert!(
        (target_alpha - 1.0).abs() < 1e-6,
        "the surface is opaque again"
    );
    red
}

/// The opacity of the darkest pixel.
fn highest(drawn: &Triangles) -> f32 {
    pixels()
        .map(|pixel| opacity(drawn, pixel))
        .fold(0.0, f32::max)
}

/// Every pixel's place on the surface.
fn pixels() -> impl Iterator<Item = (u8, u8)> {
    (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y)))
}

/// The opacities of all pixels added up: the area the shapes cover.
fn covered_area(commands: &[Command]) -> f32 {
    let drawn = draw(commands);
    pixels().map(|pixel| opacity(&drawn, pixel)).sum()
}

fn assert_close(actual: f32, expected: f32, tolerance: f32, case: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{case}: {actual}, not {expected}"
    );
}

#[test]
fn a_sloped_line_covers_each_pixel_by_its_distance() {
    // Down 1 pixel for every 2 across, through (8, 20). 1.118 is the length of (1, 0.5).
    let line = |x: f32| 20.0 + (x - 8.0) / 2.0;
    for width in [1.0_f32, 2.0, 3.0] {
        let ends = [(8.0, line(8.0)), (56.0, line(56.0))];
        let shapes = [
            ("a segment", segment(pen(width), ends[0], ends[1])),
            ("a polyline", polyline(pen(width), &ends)),
        ];
        for (shape, command) in shapes {
            let drawn = draw(&[command]);
            for (x, y) in pixels().filter(|(x, _)| (12..52).contains(x)) {
                let (at, middle) = (f32::from(y) + 0.5, line(f32::from(x) + 0.5));
                let distance = (at - middle).abs() / 1.118_034;
                let expected = clamp_to_one(width / 2.0 + 0.5 - distance);
                let case = format!("{shape} {width} wide at {x}, {y}");
                assert_close(opacity(&drawn, (x, y)), expected, 1e-3, &case);
            }
        }
    }
}

#[test]
fn a_line_covers_as_much_as_its_area() {
    let cases = [
        ("long", (10.0, 12.0), (50.0, 42.0), 50.0),
        ("short", (30.0, 30.0), (33.0, 34.0), 5.0),
    ];
    for (case, from, to, length) in cases {
        let area = covered_area(&[segment(pen(2.0), from, to)]);
        assert_close(area, 2.0 * length, 0.03 * 2.0 * length + 0.1, case);
    }
    // Shorter than a pixel, a line covers part of one.
    let dot = covered_area(&[segment(pen(3.0), (30.0, 30.0), (30.3, 30.4))]);
    assert_close(dot, 1.5, 0.3, "half a pixel long");
}

#[test]
fn level_and_upright_polylines_keep_sharp_sides() {
    let corner = [(10.0, 20.0), (40.0, 20.0), (40.0, 50.0)];
    let drawn = draw(&[polyline(pen(1.0), &corner)]);
    for (x, y) in pixels() {
        let on_line = (y == 20 && (10..=40).contains(&x)) || (x == 40 && (20..50).contains(&y));
        let expected = if on_line { 1.0 } else { 0.0 };
        assert_close(
            opacity(&drawn, (x, y)),
            expected,
            1e-3,
            &format!("{x}, {y}"),
        );
    }
}

#[test]
fn corners_are_pointed_and_whole() {
    // An L 4 pixels wide: a square corner outside, and no notch or overlap.
    let bend = [(20.0, 20.0), (44.0, 20.0), (44.0, 44.0)];
    for (case, line, alpha) in [
        ("solid", pen(4.0), 1.0),
        ("translucent", see_through(4.0), 128.0 / 255.0),
    ] {
        let drawn = draw(&[polyline(line, &bend)]);
        for (x, y) in pixels() {
            let on_line = ((18..22).contains(&y) && (20..46).contains(&x))
                || ((42..46).contains(&x) && (18..44).contains(&y));
            let expected = if on_line { alpha } else { 0.0 };
            let place = format!("{case} at {x}, {y}");
            assert_close(opacity(&drawn, (x, y)), expected, 1e-3, &place);
        }
    }
}

#[test]
fn a_closed_line_joins_where_it_starts() {
    let square = [
        (20.0, 20.0),
        (40.0, 20.0),
        (40.0, 40.0),
        (20.0, 40.0),
        (20.0, 20.0),
    ];
    let drawn = draw(&[polyline(pen(4.0), &square)]);
    for (x, y) in pixels() {
        let inside = |low, high| (low..high).contains(&x) && (low..high).contains(&y);
        let expected = if inside(18, 42) && !inside(22, 38) {
            1.0
        } else {
            0.0
        };
        assert_close(
            opacity(&drawn, (x, y)),
            expected,
            1e-3,
            &format!("{x}, {y}"),
        );
    }
    // Two ends that only touch would leave a faint gap in a sloped side.
    let diamond = [
        (20.0, 32.0),
        (32.0, 20.0),
        (44.0, 32.0),
        (32.0, 44.0),
        (20.0, 32.0),
    ];
    let drawn = draw(&[polyline(pen(4.0), &diamond)]);
    assert_close(opacity(&drawn, (19, 32)), 1.0, 1e-3, "the diamond's corner");
    let area = covered_area(&[polyline(pen(4.0), &diamond)]);
    let side = 288.0_f32.sqrt();
    assert_close(area, 4.0 * 4.0 * side, 6.0, "four sides, corners included");
}

/// Zigzags whose pieces are too short, or turn too sharply, for their quads to share corners.
fn tight_lines() -> [(&'static str, Vec<(f32, f32)>); 3] {
    let dense = (0..24_u8).map(|i| {
        let y = if i % 2 == 0 { 20.0 } else { 44.0 };
        (20.0 + f32::from(i), y)
    });
    [
        ("dense", dense.collect()),
        ("hairpin", vec![(12.0, 20.0), (50.0, 22.0), (12.0, 24.0)]),
        (
            "doubled back",
            vec![(12.0, 30.0), (50.0, 34.0), (31.0, 32.0)],
        ),
    ]
}

#[test]
fn a_translucent_line_is_no_darker_where_it_overlaps() {
    for (case, line) in tight_lines() {
        let drawn = draw(&[polyline(see_through(4.0), &line)]);
        let steps: Vec<BlendStep> = drawn.batches.iter().map(|batch| batch.step).collect();
        assert_eq!(
            steps,
            [BlendStep::Erase, BlendStep::Cover, BlendStep::Reveal],
            "{case} overlaps"
        );
        assert_close(highest(&drawn), 128.0 / 255.0, 1e-3, case);
    }
}

#[test]
fn a_translucent_line_is_no_darker_where_it_crosses_itself() {
    let loop_back = [(10.0, 10.0), (50.0, 50.0), (50.0, 10.0), (10.0, 50.0)];
    let drawn = draw(&[polyline(see_through(4.0), &loop_back)]);
    let crossing = opacity(&drawn, (30, 30));
    assert_close(crossing, 128.0 / 255.0, 1e-3, "at the crossing");
    let straight = draw(&[polyline(see_through(4.0), &loop_back[..2])]);
    assert_eq!(straight.batches.len(), 1, "one piece can't overlap");
}

#[test]
fn translucent_dashes_draw_together_and_no_darker() {
    let dashes = Stroke {
        dash: DashPattern::new(&[4.0, 2.0]).unwrap().into(),
        ..see_through(2.0)
    };
    for (case, line) in tight_lines() {
        let drawn = draw(&[polyline(dashes, &line)]);
        assert_eq!(drawn.batches.len(), 3, "{case}: one set of steps");
        assert_close(highest(&drawn), 128.0 / 255.0, 1e-3, case);
    }
}

#[test]
fn an_opaque_line_that_overlaps_blends_directly() {
    for (case, line) in tight_lines() {
        let drawn = draw(&[polyline(pen(4.0), &line)]);
        let steps: Vec<BlendStep> = drawn.batches.iter().map(|batch| batch.step).collect();
        assert_eq!(steps, [BlendStep::Direct], "{case}");
    }
}

#[test]
fn the_steps_of_a_translucent_line_stay_in_its_clip() {
    let [(_, line), ..] = tight_lines();
    let clipped = |rect| Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect,
        commands: vec![polyline(see_through(4.0), &line)],
    };
    let part = Rect {
        x: 30.0,
        y: 0.0,
        width: 10.0,
        height: 64.0,
    };
    let drawn = draw(&[clipped(part)]);
    let erased = drawn.batches.first().unwrap();
    assert_eq!(erased.step, BlendStep::Erase);
    for vertex in &drawn.vertices[erased.vertices.clone()] {
        let (x, y) = pixel(vertex);
        assert!((30.0..=40.0).contains(&x), "{x} is in the clip");
        assert!((-20.0..=84.0).contains(&y), "{y} is near the line");
        assert_eq!(vertex.color[3], 0, "it erases");
    }
    let elsewhere = Rect { x: 60.0, ..part };
    assert_eq!(
        draw(&[clipped(elsewhere)]),
        Triangles::default(),
        "a line outside its clip"
    );
}

#[test]
fn a_sharp_turn_between_short_pieces_keeps_its_point() {
    // The turn at (32, 16) is 90 degrees. The first piece is too short to share corners.
    let line = [(30.0, 18.0), (32.0, 16.0), (48.0, 32.0)];
    let drawn = draw(&[polyline(pen(6.0), &line)]);
    // A miter reaches 3√2 = 4.24 pixels above the turn, to y 11.76.
    let above = |y: u8| f32::midpoint(opacity(&drawn, (31, y)), opacity(&drawn, (32, y)));
    assert_close(above(13), 1.0, 0.05, "inside the point");
    assert!((0.1..0.9).contains(&above(12)), "its tip: {}", above(12));
    assert_close(above(10), 0.0, 1e-3, "above it");
    // The other way round, the point is below.
    let mirrored = line.map(|(x, y)| (x, 64.0 - y));
    let drawn = draw(&[polyline(pen(6.0), &mirrored)]);
    assert_close(opacity(&drawn, (32, 50)), 1.0, 0.05, "the mirrored point");
}

#[test]
fn a_line_that_doubles_back_ends_just_past_the_turn() {
    let line = [(10.0, 20.0), (40.0, 20.0), (20.0, 20.0)];
    let drawn = draw(&[polyline(pen(2.0), &line)]);
    assert_close(opacity(&drawn, (39, 20)), 1.0, 1e-3, "up to the turn");
    assert_close(opacity(&drawn, (40, 20)), 0.0, 1e-3, "no point past it");
    let line = [(10.0, 20.0), (40.5, 20.0), (20.0, 20.0)];
    let drawn = draw(&[polyline(pen(2.0), &line)]);
    let end = opacity(&drawn, (40, 20));
    assert!((0.3..0.8).contains(&end), "half a pixel past it: {end}");
}

#[test]
fn points_in_one_place_change_nothing() {
    let line = [(10.0, 12.0), (30.0, 40.0), (50.0, 20.0)];
    let doubled = [line[0], line[0], line[1], line[1], line[2], line[2]];
    let corners = |points: &[(f64, f64)]| {
        let mut corners = Vec::new();
        super::stroke::stroke(points, 3.0, Ends::Faded, &mut corners);
        corners
    };
    assert_eq!(corners(&line), corners(&doubled));
    assert!(corners(&[line[0]; 3]).is_empty(), "a line with no length");
}

#[test]
fn a_dash_bends_with_its_line() {
    // Dashes of 16 pixels and gaps of 8, so the first runs 4 pixels past the corner.
    let dashes = Stroke {
        dash: DashPattern::new(&[4.0, 2.0]).unwrap().into(),
        ..see_through(4.0)
    };
    let drawn = draw(&[polyline(
        dashes,
        &[(20.0, 20.0), (32.0, 20.0), (32.0, 60.0)],
    )]);
    for (x, y) in pixels().filter(|(x, y)| *x < 36 && *y < 24) {
        let on_line = y >= 18 && (20..34).contains(&x);
        let expected = if on_line && (y < 22 || x >= 30) {
            128.0 / 255.0
        } else {
            0.0
        };
        assert_close(
            opacity(&drawn, (x, y)),
            expected,
            1e-3,
            &format!("{x}, {y}"),
        );
    }
}

#[test]
fn a_translucent_dashed_outline_is_no_darker_at_its_corners() {
    let outline = Command::StrokeRects {
        stroke: Stroke {
            dash: DashPattern::new(&[4.0, 2.0]).unwrap().into(),
            ..see_through(4.0)
        },
        rects: vec![Rect {
            x: 10.0,
            y: 10.0,
            width: 31.0,
            height: 28.0,
        }],
    };
    let drawn = draw(&[outline]);
    assert_close(highest(&drawn), 128.0 / 255.0, 1e-3, "the darkest pixel");
}

#[test]
fn a_dash_around_a_level_corner_keeps_sharp_ends() {
    // Dashes of 4 pixels and gaps of 2, from x 10.5: ends lie in the middle of pixels.
    let dashes = Stroke {
        dash: DashPattern::new(&[4.0, 2.0]).unwrap().into(),
        ..pen(1.0)
    };
    let outline = Command::StrokeRects {
        stroke: dashes,
        rects: vec![Rect {
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 30.0,
        }],
    };
    let drawn = draw(&[outline]);
    for (x, y) in pixels() {
        let covered = opacity(&drawn, (x, y));
        let nearest = covered.round();
        assert_close(covered, nearest, 1e-3, &format!("{x}, {y} is sharp"));
    }
}

#[test]
fn a_tiny_first_piece_leaves_the_end_smooth() {
    let line = [(20.0, 20.0), (44.0, 44.0)];
    let started = [line[0], (20.01, 20.01), line[1]];
    let [plain, tiny] = [&line[..], &started].map(|line| draw(&[polyline(pen(4.0), line)]));
    for pixel in pixels() {
        let case = format!("{pixel:?}");
        assert_close(opacity(&tiny, pixel), opacity(&plain, pixel), 0.02, &case);
    }
}

#[test]
fn a_dot_covers_its_area() {
    let dashes = Stroke {
        dash: DashPattern::new(&[0.0, 8.0]).unwrap().into(),
        ..pen(8.0)
    };
    let area = covered_area(&[segment(dashes, (30.3, 30.6), (34.0, 33.0))]);
    assert_close(area, 48.0, 0.6, "a 12-sided polygon of radius 4");
}

#[test]
fn a_filled_shape_has_smooth_edges_and_no_seams() {
    // A slanted strip in four triangles, wound both ways, with its middle on y 32.
    let top = |x: f32| 20.0 + x / 8.0;
    let bottom = |x: f32| 44.0 - x / 8.0;
    let strip: Vec<[(f32, f32); 3]> = [(8.0, 24.0), (24.0, 56.0)]
        .into_iter()
        .flat_map(|(x, end)| {
            [
                [(x, top(x)), (end, top(end)), (end, bottom(end))],
                [(x, top(x)), (x, bottom(x)), (end, bottom(end))],
            ]
        })
        .collect();
    let drawn = draw(&[fill(&strip)]);
    // The sides rise 1 in 8, so a pixel's distance from them is a little less than along y.
    let slant = (1.0_f32 + 1.0 / 64.0).sqrt();
    for (x, y) in pixels() {
        let (at_x, at_y) = (f32::from(x) + 0.5, f32::from(y) + 0.5);
        let inside = [
            at_x - 8.0,
            56.0 - at_x,
            (at_y - top(at_x)) / slant,
            (bottom(at_x) - at_y) / slant,
        ];
        let nearest = inside.into_iter().fold(f32::MAX, f32::min);
        let expected = clamp_to_one(nearest + 0.5);
        let case = format!("{x}, {y}");
        assert_close(opacity(&drawn, (x, y)), expected, 0.02, &case);
    }
}

#[test]
fn an_inward_corner_stays_filled() {
    // An L in two rectangles, on whole pixels.
    let rect = |left: f32, top: f32, right: f32, bottom: f32| {
        [
            [(left, top), (right, top), (right, bottom)],
            [(left, top), (right, bottom), (left, bottom)],
        ]
    };
    let shape = [
        rect(10.0, 10.0, 20.0, 20.0),
        rect(10.0, 20.0, 20.0, 40.0),
        rect(20.0, 20.0, 40.0, 40.0),
    ]
    .concat();
    let drawn = draw(&[fill(&shape)]);
    for (x, y) in pixels() {
        let on_shape = (10..40).contains(&y) && (10..40).contains(&x) && (x < 20 || y >= 20);
        let expected = if on_shape { 1.0 } else { 0.0 };
        let case = format!("{x}, {y}");
        assert_close(opacity(&drawn, (x, y)), expected, 1e-3, &case);
    }
}

#[test]
fn a_thin_fill_still_shows() {
    // Half a pixel high and 40 long, on a slant.
    let sliver = [
        [(10.0, 20.0), (50.0, 25.0), (50.0, 25.5)],
        [(10.0, 20.0), (50.0, 25.5), (10.0, 20.5)],
    ];
    let drawn = draw(&[fill(&sliver)]);
    let column = |x: u8| (0..SIZE).map(|y| opacity(&drawn, (x, y))).sum::<f32>();
    for x in 12..48 {
        let covered = column(x);
        assert!((0.4..1.4).contains(&covered), "column {x}: {covered}");
    }
}

#[test]
fn a_translucent_area_of_thin_spikes_is_no_darker() {
    // Two points to a pixel, 16 pixels up and down.
    let top: Vec<(f32, f32)> = (0..80_u8)
        .map(|i| {
            (
                10.0 + f32::from(i) / 2.0,
                if i % 2 == 0 { 20.0 } else { 36.0 },
            )
        })
        .collect();
    let strip: Vec<[Point; 3]> = top
        .windows(2)
        .flat_map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            [[a, b, (b.0, 50.0)], [a, (b.0, 50.0), (a.0, 50.0)]]
        })
        .map(|corners| corners.map(|(x, y)| Point::new(x, y)))
        .collect();
    let area = |alpha| Command::FillTriangles {
        color: Color {
            r: 255,
            g: 0,
            b: 0,
            a: alpha,
        }
        .into(),
        triangles: strip.clone(),
    };
    let drawn = draw(&[area(64)]);
    assert_eq!(drawn.batches.len(), 3, "drawn in steps");
    assert_close(highest(&drawn), 64.0 / 255.0, 1e-3, "the darkest pixel");
    assert_eq!(draw(&[area(255)]).batches.len(), 1, "opaque, it needs none");
}

#[test]
fn a_translucent_shape_with_room_for_its_bands_draws_directly() {
    let color = Color {
        r: 255,
        g: 0,
        b: 0,
        a: 64,
    };
    let area = Rect {
        x: 10.0,
        y: 10.0,
        width: 40.0,
        height: 30.0,
    };
    let outline = achart_draw::shadow::rounded_outline(area, 8.0);
    let rounded = Command::FillTriangles {
        color: color.into(),
        triangles: achart_draw::shadow::fan(Point::new(30.0, 25.0), &outline),
    };
    assert_eq!(draw(&[rounded]).batches.len(), 1);
    // The notch in an arrow's tail points inwards, and has room too.
    let arrow = Command::FillTriangles {
        color: color.into(),
        triangles: [
            [(32.0, 10.0), (52.0, 50.0), (32.0, 40.0)],
            [(32.0, 10.0), (32.0, 40.0), (12.0, 50.0)],
        ]
        .map(|corners| corners.map(|(x, y)| Point::new(x, y)))
        .to_vec(),
    };
    assert_eq!(draw(&[arrow]).batches.len(), 1);
}

/// The strip between `top` and `base`, as an area is built: two triangles for each pair of points.
fn strip(top: &[(f32, f32)], base: f32) -> Vec<[(f32, f32); 3]> {
    top.windows(2)
        .flat_map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            [[a, b, (b.0, base)], [a, (b.0, base), (a.0, base)]]
        })
        .collect()
}

/// Checks that the pixels in column `x` are whole from `top` down to `bottom`.
fn assert_whole(drawn: &Triangles, x: u8, (top, bottom): (u8, u8), case: &str) {
    for y in top..bottom {
        let covered = opacity(drawn, (x, y));
        assert_close(covered, 1.0, 1e-3, &format!("{case} at {x}, {y}"));
    }
}

#[test]
fn points_of_an_area_that_share_an_x_leave_no_seam() {
    let cases = [
        (
            "a step down",
            vec![(10.0, 10.0), (30.5, 12.0), (30.5, 20.0), (50.0, 22.0)],
        ),
        (
            "a step up",
            vec![(10.0, 22.0), (30.5, 20.0), (30.5, 12.0), (50.0, 10.0)],
        ),
        (
            "four points",
            vec![
                (10.0, 10.0),
                (30.5, 12.0),
                (30.5, 14.0),
                (30.5, 17.0),
                (30.5, 20.0),
                (50.0, 22.0),
            ],
        ),
        (
            "one point twice, then a step",
            vec![
                (10.0, 10.0),
                (30.5, 12.0),
                (30.5, 12.0),
                (30.5, 20.0),
                (30.5, 20.0),
                (50.0, 22.0),
            ],
        ),
        (
            "up and down again",
            vec![
                (10.0, 20.0),
                (30.5, 20.0),
                (30.5, 12.0),
                (30.5, 20.0),
                (50.0, 20.0),
            ],
        ),
    ];
    for (case, top) in cases {
        let across: Vec<(f32, f32)> = top.iter().rev().copied().collect();
        for (order, shape) in [
            ("left to right", strip(&top, 50.0)),
            ("right to left", strip(&across, 50.0)),
        ] {
            let drawn = draw(&[fill(&shape)]);
            assert_whole(&drawn, 30, (23, 49), &format!("{case} {order}"));
        }
    }
}

#[test]
fn the_side_of_a_step_in_an_area_is_smooth() {
    let top = [(10.0, 10.0), (30.5, 10.0), (30.5, 30.0), (50.0, 30.0)];
    let drawn = draw(&[fill(&strip(&top, 50.0))]);
    for y in 12..28 {
        assert_close(opacity(&drawn, (29, y)), 1.0, 1e-3, "left of the step");
        assert_close(opacity(&drawn, (30, y)), 0.5, 1e-3, "on it");
        assert_close(opacity(&drawn, (31, y)), 0.0, 1e-3, "right of it");
    }
}

#[test]
fn a_triangle_with_no_area_that_joins_nothing_draws_nothing() {
    let alone = [(10.5, 10.0), (10.5, 20.0), (10.5, 50.0)];
    let drawn = draw(&[fill(&[alone])]);
    assert_eq!(drawn, Triangles::default(), "alone");
    // At either end of an area, one meets a single triangle.
    let level = [(20.0, 30.0), (40.0, 30.0)];
    let spiked = [
        (20.0, 10.0),
        (20.0, 20.0),
        (20.0, 30.0),
        (40.0, 30.0),
        (40.0, 20.0),
        (40.0, 10.0),
    ];
    let [level, spiked] = [&level[..], &spiked].map(|top| draw(&[fill(&strip(top, 50.0))]));
    for pixel in pixels() {
        let (expected, covered) = (opacity(&level, pixel), opacity(&spiked, pixel));
        assert_close(covered, expected, 1e-3, &format!("{pixel:?}"));
    }
}

#[test]
fn a_translucent_area_with_points_that_share_an_x_is_no_darker() {
    let top = [(10.0, 10.0), (30.7, 12.0), (30.7, 40.0), (50.0, 42.0)];
    let mut area = fill(&strip(&top, 50.0));
    if let Command::FillTriangles { color, .. } = &mut area {
        *color = see_through(1.0).color;
    }
    let drawn = draw(&[area]);
    assert_eq!(drawn.batches.len(), 3, "drawn in steps");
    assert_close(highest(&drawn), 128.0 / 255.0, 1e-3, "the darkest pixel");
}

#[test]
fn an_area_has_no_seam_where_a_session_closes() {
    let session = |open, close| Session {
        open: Timestamp(open),
        close: Timestamp(close),
    };
    let sessions = Sessions::new(vec![session(0, 205), session(600, 795)]).unwrap();
    // Open time 0 to 400 is x 0 to 40, so the first session closes at x 20.5. The rows at its
    // close and at the next open share that x.
    let x = SessionScale::new(sessions, Timestamp(0), Timestamp(795), Span::new(0.0, 40.0));
    let y = LinearScale::new(Span::new(0.0, 100.0), Span::new(60.0, 0.0)).unwrap();
    let times = [5, 105, 205, 600, 700, 790].map(Timestamp).to_vec();
    let closes = vec![50.0, 60.0, 70.0, 40.0, 50.0, 60.0];
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)),
        Column::new("close", ColumnValues::F64(closes)),
    ];
    let rows = Dataset::new(columns, Some("time")).unwrap();
    let style = AreaStyle {
        line: Stroke {
            color: Color::rgb(0, 0, 0).into(),
            ..pen(1.0)
        },
        fill: Color::rgb(255, 0, 0).into(),
        base: 0.0,
    };
    let commands = achart_series::area(&rows, "close", &x.unwrap().into(), &y, style).unwrap();
    let drawn = draw(&commands[..1]);
    for x in 1..39 {
        assert_whole(&drawn, x, (40, 59), "below both sessions");
    }
}

#[test]
fn a_sharp_point_fades_close_to_it() {
    // The tip at (50, 32) is about 6 degrees wide.
    let spike = [(10.0, 30.0), (50.0, 32.0), (10.0, 34.0)];
    let drawn = draw(&[fill(&[spike])]);
    let beyond: f32 = (52..SIZE).map(|x| opacity(&drawn, (x, 31))).sum();
    assert_close(beyond, 0.0, 1e-3, "a pixel past the tip");
    let area = covered_area(&[fill(&[spike])]);
    assert_close(area, 80.0, 4.0, "half of 40 by 4");
}

#[test]
fn a_smooth_shape_keeps_its_colour() {
    let drawn = draw(&[
        polyline(pen(2.0), &[(5.0, 5.0), (50.0, 30.0)]),
        fill(&[[(5.0, 40.0), (50.0, 40.0), (30.0, 60.0)]]),
    ]);
    assert!(!drawn.vertices.is_empty());
    assert!(
        drawn
            .vertices
            .iter()
            .all(|vertex| vertex.color[..3] == [255, 0, 0]),
        "fading changes the alpha alone"
    );
}
