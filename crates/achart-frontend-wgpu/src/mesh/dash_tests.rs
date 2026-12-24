//! Dashed lines and dots.

use achart_draw::theme::{DashToken, Layer, Theme, Value};
use achart_draw::{Color, Command, Dash, DashPattern, Length, Point, Stroke};

use super::{DOT, Line, Surface, Vertex, triangles};
use crate::text::{MAX_ATLAS_SIZE, Text};

/// The surface's size: 256 pixels a side, so every position below is exact in f32.
const SIZE: f32 = 256.0;

fn stroke(width: f32, lengths: &[f32]) -> Stroke {
    Stroke {
        color: Color::rgb(255, 0, 0).into(),
        width: Length::Pixels(width),
        dash: DashPattern::new(lengths).unwrap().into(),
    }
}

fn draw_with(theme: &Theme, commands: &[Command]) -> Vec<Vertex> {
    triangles(
        commands,
        theme,
        Surface {
            width: SIZE,
            height: SIZE,
            scale_factor: 1.0,
        },
        &mut Text::new(MAX_ATLAS_SIZE).unwrap(),
    )
    .vertices
}

fn draw(commands: &[Command]) -> Vec<Vertex> {
    draw_with(&Theme::default(), commands)
}

fn segments(stroke: Stroke, segments: &[[(f32, f32); 2]]) -> Command {
    Command::Segments {
        stroke,
        segments: segments
            .iter()
            .map(|ends| ends.map(|(x, y)| Point::new(x, y)))
            .collect(),
    }
}

fn polyline(stroke: Stroke, points: &[(f32, f32)]) -> Command {
    Command::Polyline {
        stroke,
        points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
    }
}

/// A vertex's position in pixels.
fn pixels(vertex: &Vertex) -> (f32, f32) {
    let [x, y] = vertex.position;
    (f32::midpoint(x, 1.0) * SIZE, (1.0 - y) / 2.0 * SIZE)
}

/// The pixels each quad covers along x, from its first and second corners, for lines drawn left
/// to right.
fn spans_x(vertices: &[Vertex]) -> Vec<(f32, f32)> {
    vertices
        .chunks(6)
        .map(|quad| (pixels(&quad[0]).0, pixels(&quad[1]).0))
        .collect()
}

/// The pixels each quad covers along y, for lines drawn top to bottom.
fn spans_y(vertices: &[Vertex]) -> Vec<(f32, f32)> {
    vertices
        .chunks(6)
        .map(|quad| (pixels(&quad[0]).1, pixels(&quad[1]).1))
        .collect()
}

#[test]
fn only_level_lines_whose_dashes_are_apart_take_the_direct_way() {
    let takes_it = |lengths: &[f32], to: (f64, f64)| {
        let line = Line {
            color: Color::rgb(255, 0, 0),
            width: 1.0,
            dash: DashPattern::new(lengths).unwrap(),
        };
        line.has_level_dashes((10.0, 20.0), to)
    };
    assert!(takes_it(&[4.0, 4.0], (90.0, 20.0)), "across");
    assert!(takes_it(&[4.0, 4.0], (10.0, 90.0)), "down");
    assert!(!takes_it(&[4.0, 4.0], (90.0, 90.0)), "sloped");
    assert!(!takes_it(&[0.0, 2.0], (90.0, 20.0)), "dots");
    assert!(
        !takes_it(&[4.0, 0.0, 2.0, 3.0], (90.0, 20.0)),
        "dashes that meet"
    );
}

#[test]
fn a_level_segment_draws_what_a_polyline_through_its_ends_does() {
    // A polyline of two points takes the way of lines that slope or turn.
    for lengths in [
        &[4.0, 4.0][..],
        // The shortest dash that is drawn, and one that is shorter.
        &[0.0625, 4.0],
        &[2.0, 3.0],
        &[8.0, 3.0, 2.0, 3.0],
        &[0.03, 4.0],
    ] {
        for width in [1.0, 3.0] {
            for ends in [
                [(10.0, 20.0), (201.0, 20.0)],
                [(201.0, 20.0), (10.0, 20.0)],
                [(30.5, 5.0), (30.5, 250.25)],
                [(30.5, 250.25), (30.5, 5.0)],
                // Off the surface on both sides.
                [(-1000.0, 40.0), (1000.0, 40.0)],
                [(40.0, 600.0), (40.0, -600.0)],
                // Shorter than a dash, no length, and out of sight.
                [(10.0, 20.0), (11.5, 20.0)],
                [(10.0, 20.0), (10.0, 20.0)],
                [(10.0, 400.0), (200.0, 400.0)],
            ] {
                let line = stroke(width, lengths);
                let fast = draw(&[segments(line, &[ends])]);
                let general = draw(&[polyline(line, &ends)]);
                assert_eq!(fast, general, "{lengths:?} {width} wide at {ends:?}");
            }
        }
    }
    let line = stroke(1.0, &[4.0, 4.0]);
    let drawn = draw(&[segments(line, &[[(10.0, 20.0), (201.0, 20.0)]])]);
    assert_eq!(drawn.len(), 24 * 6, "a quad for each of 24 dashes");
}

#[test]
fn a_dashed_segment_draws_a_quad_for_each_dash() {
    // Drawn 8 pixels, skipped 6, from x 0 to 40.
    let dashed = segments(stroke(2.0, &[4.0, 3.0]), &[[(0.0, 64.0), (40.0, 64.0)]]);
    assert_eq!(
        spans_x(&draw(&[dashed])),
        [(0.0, 8.0), (14.0, 22.0), (28.0, 36.0)],
        "dashes in multiples of the width, square-cut"
    );
    let cut = segments(stroke(2.0, &[4.0, 3.0]), &[[(0.0, 64.0), (32.0, 64.0)]]);
    assert_eq!(
        spans_x(&draw(&[cut])),
        [(0.0, 8.0), (14.0, 22.0), (28.0, 32.0)],
        "the last dash stops at the end"
    );
    let ends_on_a_dash = segments(stroke(2.0, &[4.0, 3.0]), &[[(0.0, 64.0), (42.0, 64.0)]]);
    assert_eq!(
        spans_x(&draw(&[ends_on_a_dash])),
        [(0.0, 8.0), (14.0, 22.0), (28.0, 36.0)],
        "a dash that would start at the end isn't drawn"
    );
    let odd = segments(stroke(1.0, &[2.0]), &[[(0.0, 64.0), (10.0, 64.0)]]);
    assert_eq!(
        spans_x(&draw(&[odd])),
        [(0.0, 2.0), (4.0, 6.0), (8.0, 10.0)],
        "an odd list repeats"
    );
}

#[test]
fn each_segment_starts_the_pattern_again_and_a_polyline_runs_on() {
    let dashes = stroke(2.0, &[4.0, 3.0]);
    let apart = segments(
        dashes,
        &[[(0.0, 64.0), (10.0, 64.0)], [(10.0, 64.0), (40.0, 64.0)]],
    );
    assert_eq!(
        spans_x(&draw(&[apart])),
        [(0.0, 8.0), (10.0, 18.0), (24.0, 32.0), (38.0, 40.0)],
        "segments each start with a dash"
    );
    let joined = polyline(dashes, &[(0.0, 64.0), (10.0, 64.0), (10.0, 94.0)]);
    let vertices = draw(&[joined]);
    assert_eq!(spans_x(&vertices[..6]), [(0.0, 8.0)], "the first segment");
    assert_eq!(
        spans_y(&vertices[6..]),
        [(68.0, 76.0), (82.0, 90.0)],
        "the second runs on 10 pixels into the pattern"
    );
}

#[test]
fn a_dash_of_length_0_is_a_dot_as_wide_as_the_line() {
    let dots = segments(stroke(4.0, &[0.0, 2.0]), &[[(16.0, 64.0), (40.0, 64.0)]]);
    let vertices = draw(&[dots]);
    let per_dot = 3 * DOT.len();
    assert_eq!(
        vertices.len(),
        3 * per_dot,
        "dots at 16, 24 and 32, none at the end"
    );
    let centres: Vec<(f32, f32)> = vertices
        .chunks(per_dot)
        .map(|dot| pixels(&dot[0]))
        .collect();
    assert_eq!(centres, [(16.0, 64.0), (24.0, 64.0), (32.0, 64.0)]);
    let first = &vertices[..per_dot];
    let xs = first.iter().map(|vertex| pixels(vertex).0);
    let ys = first.iter().map(|vertex| pixels(vertex).1);
    let (left, right) = (
        xs.clone().fold(f32::MAX, f32::min),
        xs.fold(f32::MIN, f32::max),
    );
    let (top, bottom) = (
        ys.clone().fold(f32::MAX, f32::min),
        ys.fold(f32::MIN, f32::max),
    );
    assert_eq!(
        (left, right, top, bottom),
        (13.5, 18.5, 61.5, 66.5),
        "4 pixels across, and half a pixel of fading around them"
    );
    assert!(
        vertices
            .iter()
            .all(|vertex| vertex.color == [255, 0, 0, 255]),
        "the line's colour"
    );

    let dash_dot = segments(
        stroke(1.0, &[6.0, 2.0, 0.0, 2.0]),
        &[[(0.0, 64.0), (20.0, 64.0)]],
    );
    let vertices = draw(&[dash_dot]);
    assert_eq!(spans_x(&vertices[..6]), [(0.0, 6.0)], "the dash");
    // A 1-pixel horizontal line snaps onto pixel row 64..65, centred at y 64.5.
    assert_eq!(pixels(&vertices[6]), (8.0, 64.5), "then the dot");
    assert_eq!(
        spans_x(&vertices[6 + per_dot..12 + per_dot]),
        [(10.0, 16.0)],
        "then the dash again"
    );
    assert_eq!(pixels(&vertices[12 + per_dot]), (18.0, 64.5), "and the dot");
}

#[test]
fn dashes_finer_than_2_pixels_draw_solid() {
    let fine = segments(stroke(1.0, &[1.0, 0.5]), &[[(0.0, 64.0), (40.0, 64.0)]]);
    assert_eq!(
        spans_x(&draw(&[fine])),
        [(0.0, 40.0)],
        "a 1.5 pixel pattern"
    );
    let just = segments(stroke(1.0, &[1.0, 1.0]), &[[(0.0, 64.0), (40.0, 64.0)]]);
    assert_eq!(draw(&[just]).len(), 6 * 20, "a 2 pixel pattern is dashed");
}

#[test]
fn only_dashes_near_the_surface_are_drawn() {
    // 4 pixels wide, so dashes within 4 pixels of the surface are drawn.
    let dashes = stroke(4.0, &[1.0, 1.0]);
    // Dashes from x -6 to -2, 2 to 6, and so on.
    let far = 1_000_006.0;
    let long = segments(dashes, &[[(-far, 64.0), (far, 64.0)]]);
    let spans = spans_x(&draw(&[long]));
    assert_eq!(spans.len(), 34, "the dashes from -4 to 260, every 8 pixels");
    assert_eq!(
        spans.first(),
        Some(&(-6.0, -2.0)),
        "the first, which reaches the margin"
    );
    assert_eq!(spans.get(1), Some(&(2.0, 6.0)), "the second");
    assert_eq!(spans.last(), Some(&(258.0, 262.0)), "the last");

    let down = segments(dashes, &[[(64.0, -far), (64.0, far)]]);
    assert_eq!(
        spans_y(&draw(&[down])).first(),
        Some(&(-6.0, -2.0)),
        "the same down the surface"
    );

    let back = segments(dashes, &[[(far, 64.0), (-far, 64.0)]]);
    assert_eq!(draw(&[back]).len(), 34 * 6, "and from right to left");

    for y in [-3.0, 259.0] {
        let near = segments(dashes, &[[(0.0, y), (16.0, y)]]);
        assert_eq!(draw(&[near]).len(), 2 * 6, "{y}: within the margin");
    }
    for y in [-5.0, 261.0] {
        let away = segments(dashes, &[[(0.0, y), (16.0, y)]]);
        assert!(draw(&[away]).is_empty(), "{y}: beyond it");
    }
    let past = segments(dashes, &[[(-100.0, -100.0), (-50.0, 64.0)]]);
    assert!(draw(&[past]).is_empty(), "a slanted line off the surface");
}

#[test]
fn a_polyline_keeps_its_phase_off_the_surface() {
    // 10 pixels off the surface, then onto it: the dashes on it start 10 pixels into the
    // pattern, as if the whole line were drawn.
    let line = polyline(
        stroke(2.0, &[4.0, 3.0]),
        &[(-20.0, 64.0), (-10.0, 64.0), (0.0, 64.0), (30.0, 64.0)],
    );
    let spans = spans_x(&draw(&[line]));
    assert_eq!(
        spans,
        [(-6.0, 0.0), (0.0, 2.0), (8.0, 16.0), (22.0, 30.0)],
        "one dash runs over a point, with sharp ends"
    );
}

#[test]
fn segments_with_no_length_draw_no_dashes() {
    let here = (5.0, 5.0);
    let commands = [
        segments(
            stroke(2.0, &[4.0, 3.0]),
            &[[here, here], [here, (f32::NAN, 5.0)]],
        ),
        polyline(stroke(2.0, &[4.0, 3.0]), &[here, here, (5.0, 13.0)]),
    ];
    let vertices = draw(&commands);
    assert_eq!(
        spans_y(&vertices),
        [(5.0, 13.0)],
        "only the polyline's real segment"
    );
}

#[test]
fn dash_tokens_take_the_themes_patterns() {
    let mut print = Layer::new("print");
    print.set(
        DashToken::Grid,
        Value::parse_for(achart_draw::theme::Kind::Dash, "4 3").unwrap(),
    );
    let theme = Theme::default().with(print);
    let grid = Stroke {
        dash: Dash::Token(DashToken::Grid),
        ..stroke(2.0, &[])
    };
    let line = segments(grid, &[[(0.0, 64.0), (20.0, 64.0)]]);
    assert_eq!(
        spans_x(&draw_with(&theme, core::slice::from_ref(&line))),
        [(0.0, 8.0), (14.0, 20.0)]
    );
    assert_eq!(spans_x(&draw(&[line])), [(0.0, 20.0)], "solid in the base");
}

#[test]
fn a_line_that_only_touches_the_margin_draws_nothing() {
    // The line x + y = -4 touches the corner of the surface widened by the 2 pixel margin.
    let touching = segments(stroke(2.0, &[0.0, 2.0]), &[[(-10.0, 6.0), (6.0, -10.0)]]);
    assert!(draw(&[touching]).is_empty());
}

#[test]
fn a_long_polyline_keeps_its_phase_exact() {
    // 100,000,000 pixels is 2 more than a whole number of 14 pixel repeats.
    let line = polyline(
        stroke(2.0, &[4.0, 3.0]),
        &[(-1.0e8, 64.0), (0.0, 64.0), (0.0, 104.0)],
    );
    let vertices = draw(&[line]);
    let down = vertices.len() - 3 * 6;
    assert_eq!(
        spans_y(&vertices[down..]),
        [(64.0, 70.0), (76.0, 84.0), (90.0, 98.0)],
        "the second segment starts 2 pixels into a dash"
    );
}

#[test]
fn a_dot_is_a_round_polygon_around_its_centre() {
    let dot = segments(stroke(4.0, &[0.0, 8.0]), &[[(16.0, 64.0), (20.0, 64.0)]]);
    let vertices = draw(&[dot]);
    assert_eq!(vertices.len(), 3 * DOT.len(), "one dot");
    // The shoelace formula over the fan: a regular 12-gon of radius r has an area of 3r².
    let area: f32 = vertices
        .chunks(3)
        .map(|triangle| {
            let [a, b, c] = [0, 1, 2].map(|corner| pixels(&triangle[corner]));
            ((b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1)) / 2.0
        })
        .sum();
    // 2 pixels, and half a pixel more to fade over.
    assert!((area - 3.0 * 2.5 * 2.5).abs() < 1e-3, "{area}");
}

#[test]
fn dashes_far_from_the_start_of_a_line_keep_their_lengths() {
    // 100,000,000 pixels is 2 more than a whole number of 14 pixel repeats, so x 0 is 2 pixels
    // into the pattern. An f32 is 8 pixels apart out there, too coarse to lay dashes in.
    let line = segments(stroke(2.0, &[4.0, 3.0]), &[[(-1.0e8, 64.0), (40.0, 64.0)]]);
    assert_eq!(
        spans_x(&draw(&[line])),
        [(-2.0, 6.0), (12.0, 20.0), (26.0, 34.0)],
        "8 pixel dashes 6 apart"
    );
}

#[test]
fn a_clip_moves_dashes_and_limits_them() {
    let dashes = stroke(2.0, &[4.0, 3.0]);
    let rect = |x: f32, y: f32, width: f32| achart_draw::Rect {
        x,
        y,
        width,
        height: SIZE,
    };
    let moved = Command::Clip {
        offset: Point::new(1000.0, 1000.0),
        rect: rect(-1000.0, -1000.0, SIZE),
        commands: vec![segments(dashes, &[[(-1000.0, -936.0), (-960.0, -936.0)]])],
    };
    assert_eq!(
        spans_x(&draw(&[moved])),
        [(0.0, 8.0), (14.0, 22.0), (28.0, 36.0)],
        "off the surface in its own pixels, on it once moved"
    );

    let narrow = Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect: rect(0.0, 0.0, 32.0),
        commands: vec![segments(dashes, &[[(0.0, 64.0), (SIZE, 64.0)]])],
    };
    assert_eq!(
        spans_x(&draw(&[narrow])),
        [(0.0, 8.0), (14.0, 22.0), (28.0, 36.0), (42.0, 50.0)],
        "the dashes within 2 pixels of the clip, and one repeat past them"
    );
}

#[test]
fn dashes_and_dots_scale_with_scale_factor() {
    let draw_at_2x = |commands: &[Command]| {
        triangles(
            commands,
            &Theme::default(),
            Surface {
                width: SIZE,
                height: SIZE,
                scale_factor: 2.0,
            },
            &mut Text::new(MAX_ATLAS_SIZE).unwrap(),
        )
        .vertices
    };
    // 2 logical px -> 4 device px: dashes of 4*4=16 and gaps of 3*4=12 along 80 device px.
    let dashed = segments(stroke(2.0, &[4.0, 3.0]), &[[(0.0, 32.0), (40.0, 32.0)]]);
    assert_eq!(
        spans_x(&draw_at_2x(&[dashed])),
        [(0.0, 16.0), (28.0, 44.0), (56.0, 72.0)],
        "dashes are twice as many device pixels at scale 2"
    );
    // 4 logical px dots -> 8 device px wide at scale 2.
    let dot = segments(stroke(4.0, &[0.0, 8.0]), &[[(16.0, 32.0), (20.0, 32.0)]]);
    let verts = draw_at_2x(&[dot]);
    let xs = verts.iter().map(|vertex| pixels(vertex).0);
    let left = xs.clone().fold(f32::MAX, f32::min);
    let right = xs.fold(f32::MIN, f32::max);
    assert_eq!(
        (left, right),
        (27.5, 36.5),
        "8 device px dot centred at 32, and the pixel it fades over"
    );
    // MIN_PERIOD is checked in logical pixels, matching Canvas2D at scale 2.
    let fine = segments(stroke(1.0, &[1.0, 0.5]), &[[(0.0, 32.0), (40.0, 32.0)]]);
    assert_eq!(
        spans_x(&draw_at_2x(&[fine])),
        [(0.0, 80.0)],
        "1.5 logical px repeat draws solid at scale 2"
    );
    let just = segments(stroke(1.0, &[1.0, 1.0]), &[[(0.0, 32.0), (40.0, 32.0)]]);
    assert_eq!(
        draw_at_2x(&[just]).len(),
        6 * 20,
        "2 logical px repeat stays dashed at scale 2"
    );
}
