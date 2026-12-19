use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::slice;

use achart_draw::theme::{ColorToken, FontToken, Layer, LengthToken, Theme, Value, WeightToken};
use achart_draw::{Color, Command, Dash, Length, Paint, Point, Rect, Stroke};

use crate::Call::{
    BeginPath, Clip, ClosePath, Fill, FillRect, FillText, LineTo, MoveTo, Restore, Save,
    SetFillStyle, SetFont, SetLineCap, SetLineDash, SetLineWidth, SetStrokeStyle, SetTransform,
    Stroke as StrokePath, Translate,
};
use crate::{Call, LineCap, Recorder, Surface, draw};

pub(crate) const RED: Paint = Paint::Color(Color::rgb(255, 0, 0));
const BLUE: Paint = Paint::Color(Color::rgb(0, 0, 255));
const FONT: &str = "400 12px \"Inter\", system-ui, sans-serif";

/// The calls that draw `commands` in the default theme on a 100 by 100 surface at `ratio`.
fn calls(commands: &[Command], ratio: f64) -> Vec<Call> {
    calls_in(&Theme::default(), commands, ratio)
}

fn calls_in(theme: &Theme, commands: &[Command], ratio: f64) -> Vec<Call> {
    let surface = Surface {
        width: 100.0,
        height: 100.0,
        ratio,
    };
    let mut recorder = Recorder::default();
    draw(commands, theme, surface, &mut recorder);
    recorder.calls
}

/// The calls after the frame's transform and background fill.
fn shape_calls(commands: &[Command], ratio: f64) -> Vec<Call> {
    calls(commands, ratio).split_off(3)
}

fn fill_style(color: &str) -> Call {
    SetFillStyle(String::from(color))
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        color: RED,
        width: Length::Pixels(width),
        dash: Dash::SOLID,
    }
}

fn segment(from: (f32, f32), to: (f32, f32)) -> [Point; 2] {
    [Point::new(from.0, from.1), Point::new(to.0, to.1)]
}

fn text(size: f32) -> Command {
    Command::Text {
        origin: Point::new(3.5, 20.25),
        content: String::from("1.25"),
        size: Length::Pixels(size),
        color: RED,
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    }
}

#[test]
fn a_frame_scales_to_the_ratio_and_fills_the_background() {
    let background = Color {
        r: 1,
        g: 0xab,
        b: 255,
        a: 0,
    };
    let mut layer = Layer::new("background");
    layer.set(ColorToken::Background, background);
    let theme = Theme::default().with(layer);
    let surface = Surface {
        width: 300.0,
        height: 200.0,
        ratio: 1.5,
    };
    let mut recorder = Recorder::default();
    draw(&[], &theme, surface, &mut recorder);
    assert_eq!(
        recorder.calls,
        [
            SetTransform {
                scale: 1.5,
                x: 0.0,
                y: 0.0
            },
            SetFillStyle(String::from("#01abff00")),
            FillRect(0.0, 0.0, 300.0, 200.0),
        ],
        "the background token's colour as #rrggbbaa over the whole surface"
    );
}

#[test]
fn a_surface_with_no_area_or_ratio_draws_nothing() {
    let cases = [
        (0.0, 100.0, 1.0, "no width"),
        (100.0, 0.0, 1.0, "no height"),
        (100.0, 100.0, 0.0, "a ratio of 0"),
        (100.0, 100.0, -1.0, "a negative ratio"),
        (100.0, 100.0, f64::NAN, "a ratio that isn't a number"),
        (100.0, 100.0, f64::INFINITY, "an infinite ratio"),
        (f64::INFINITY, 100.0, 1.0, "an infinite width"),
        (100.0, f64::INFINITY, 1.0, "an infinite height"),
    ];
    for (width, height, ratio, case) in cases {
        let surface = Surface {
            width,
            height,
            ratio,
        };
        let mut recorder = Recorder::default();
        draw(&[text(12.0)], &Theme::default(), surface, &mut recorder);
        assert_eq!(recorder.calls, [], "{case}");
    }
}

#[test]
fn rect_edges_land_on_device_pixels() {
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let command = Command::FillRects {
        color: RED,
        rects: vec![
            rect(10.25, 5.0, 3.0, 0.125),
            rect(20.0, 0.0, -4.0, 2.0),
            rect(1.0, 1.0, 0.0, 2.0),
            rect(1.0, 1.0, 2.0, 0.0),
            rect(f32::NAN, 1.0, 2.0, 2.0),
            rect(1.0, 1.0, 2.0, f32::INFINITY),
        ],
    };
    // Device pixels divided by the ratio. The thin rectangle keeps one device pixel of height,
    // the negative width spans to the left, and the rest have no area or aren't finite.
    let cases = [
        (1.0, [(10.0, 5.0, 3.0, 1.0), (16.0, 0.0, 4.0, 2.0)]),
        (
            1.5,
            [
                (15.0 / 1.5, 8.0 / 1.5, 5.0 / 1.5, 1.0 / 1.5),
                (16.0, 0.0, 4.0, 2.0),
            ],
        ),
        (2.0, [(10.5, 5.0, 3.0, 0.5), (16.0, 0.0, 4.0, 2.0)]),
    ];
    for (ratio, rects) in cases {
        let mut expected = vec![fill_style("#ff0000ff"), BeginPath];
        expected.extend(rects.map(|(x, y, w, h)| Call::Rect(x, y, w, h)));
        expected.push(Fill);
        assert_eq!(
            shape_calls(slice::from_ref(&command), ratio),
            expected,
            "ratio {ratio}"
        );
    }
}

#[test]
fn triangles_fill_as_one_path_where_they_are() {
    let corners = |points: [(f32, f32); 3]| points.map(|(x, y)| Point::new(x, y));
    let command = Command::FillTriangles {
        color: RED,
        triangles: vec![
            corners([(0.25, 0.5), (10.0, 0.5), (5.0, 8.75)]),
            corners([(0.0, 0.0), (1.0, f32::NAN), (2.0, 2.0)]),
            corners([(10.0, 0.5), (5.0, 8.75), (15.0, 8.75)]),
        ],
    };
    for ratio in [1.0, 1.5, 2.0] {
        assert_eq!(
            shape_calls(slice::from_ref(&command), ratio),
            [
                fill_style("#ff0000ff"),
                BeginPath,
                MoveTo(0.25, 0.5),
                LineTo(10.0, 0.5),
                LineTo(5.0, 8.75),
                ClosePath,
                MoveTo(10.0, 0.5),
                LineTo(5.0, 8.75),
                LineTo(15.0, 8.75),
                ClosePath,
                Fill,
            ],
            "ratio {ratio}: the triangle with a corner that isn't a number is left out"
        );
    }
}

#[test]
fn horizontal_and_vertical_segments_cover_whole_device_pixels() {
    let command = Command::Segments {
        stroke: stroke(1.0),
        segments: vec![
            segment((0.25, 10.25), (50.0, 10.25)),
            segment((7.0, 0.0), (7.0, 30.0)),
            segment((1.25, 2.5), (3.0, 4.0)),
            segment((f32::NAN, 1.0), (2.0, 2.0)),
            segment((1.0, 1.0), (2.0, f32::INFINITY)),
        ],
    };
    // (ratio, line width, y of the horizontal line, x of the vertical one). One CSS pixel is
    // one device pixel at ratio 1, so the lines sit on pixel centres; at 1.5 and 2 it rounds
    // to two, so they sit on pixel edges.
    let cases = [
        (1.0, 1.0, 10.5, 7.5),
        (1.5, 2.0 / 1.5, 15.0 / 1.5, 11.0 / 1.5),
        (2.0, 1.0, 21.0 / 2.0, 7.0),
    ];
    for (ratio, width, y, x) in cases {
        assert_eq!(
            shape_calls(slice::from_ref(&command), ratio),
            [
                SetStrokeStyle(String::from("#ff0000ff")),
                SetLineWidth(width),
                SetLineCap(LineCap::Butt),
                SetLineDash(Vec::new()),
                BeginPath,
                MoveTo(0.25, y),
                LineTo(50.0, y),
                MoveTo(x, 0.0),
                LineTo(x, 30.0),
                MoveTo(1.25, 2.5),
                LineTo(3.0, 4.0),
                StrokePath,
            ],
            "ratio {ratio}: the diagonal keeps its ends, and segments with an end that isn't \
             finite are left out"
        );
    }
}

#[test]
fn line_widths_round_to_whole_device_pixels() {
    // (width, ratio, the width drawn, y of a horizontal line at 10). An odd number of device
    // pixels centres the line on a pixel, an even number on an edge.
    let cases = [
        (0.25, 1.0, 1.0, 10.5),
        (0.25, 1.5, 1.0 / 1.5, 15.5 / 1.5),
        (0.25, 2.0, 0.5, 20.5 / 2.0),
        (1.5, 1.0, 2.0, 10.0),
        (1.5, 1.5, 2.0 / 1.5, 15.0 / 1.5),
        (1.5, 2.0, 1.5, 20.5 / 2.0),
    ];
    for (width, ratio, drawn, y) in cases {
        let command = Command::Segments {
            stroke: stroke(width),
            segments: vec![segment((0.0, 10.0), (5.0, 10.0))],
        };
        assert_eq!(
            shape_calls(&[command], ratio),
            [
                SetStrokeStyle(String::from("#ff0000ff")),
                SetLineWidth(drawn),
                SetLineCap(LineCap::Butt),
                SetLineDash(Vec::new()),
                BeginPath,
                MoveTo(0.0, y),
                LineTo(5.0, y),
                StrokePath,
            ],
            "width {width} at ratio {ratio}"
        );
    }
}

#[test]
fn a_line_with_no_width_draws_nothing() {
    for width in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        let segments = Command::Segments {
            stroke: stroke(width),
            segments: vec![segment((0.0, 10.0), (5.0, 10.0))],
        };
        let polyline = Command::Polyline {
            stroke: stroke(width),
            points: vec![Point::new(0.0, 10.0), Point::new(5.0, 10.0)],
        };
        let outlines = Command::StrokeRects {
            stroke: stroke(width),
            rects: vec![rect(0.0, 10.0, 5.0, 5.0)],
        };
        for ratio in [1.0, 1.5, 2.0] {
            assert_eq!(
                shape_calls(
                    &[segments.clone(), polyline.clone(), outlines.clone()],
                    ratio
                ),
                [],
                "width {width} at ratio {ratio}"
            );
        }
    }
}

#[test]
fn polylines_snap_their_axis_aligned_pieces() {
    let command = Command::Polyline {
        stroke: stroke(1.0),
        points: vec![
            Point::new(0.25, 10.25),
            Point::new(20.0, 10.25),
            Point::new(20.0, 30.5),
            Point::new(40.125, 50.75),
            Point::new(f32::NAN, 0.0),
            Point::new(60.5, 1.5),
            Point::new(61.5, 2.5),
        ],
    };
    // (ratio, line width, y of the horizontal piece, x of the vertical one).
    let cases = [
        (1.0, 1.0, 10.5, 20.5),
        (1.5, 2.0 / 1.5, 15.0 / 1.5, 30.0 / 1.5),
        (2.0, 1.0, 21.0 / 2.0, 20.0),
    ];
    for (ratio, width, y, x) in cases {
        assert_eq!(
            shape_calls(slice::from_ref(&command), ratio),
            [
                SetStrokeStyle(String::from("#ff0000ff")),
                SetLineWidth(width),
                SetLineCap(LineCap::Butt),
                SetLineDash(Vec::new()),
                BeginPath,
                MoveTo(0.25, y),
                LineTo(x, y),
                LineTo(x, 30.5),
                LineTo(40.125, 50.75),
                MoveTo(60.5, 1.5),
                LineTo(61.5, 2.5),
                StrokePath,
            ],
            "ratio {ratio}: the diagonal ends keep their positions, and the point that isn't \
             a number breaks the line"
        );
    }
}

#[test]
fn rect_outlines_lie_inside_the_edges() {
    // At ratio 1.5 a line 1 pixel wide covers 2 device pixels, 4/3 of a pixel. The rectangle's
    // edges land on device pixels 15, 45, 30 and 60, pixels 10, 30, 20 and 40.
    let command = Command::StrokeRects {
        stroke: stroke(1.0),
        rects: vec![rect(10.1, 20.1, 20.0, 19.8)],
    };
    for (ratio, width) in [(1.0, 1.0), (1.5, 2.0 / 1.5), (2.0, 1.0)] {
        let half = width / 2.0;
        assert_eq!(
            shape_calls(slice::from_ref(&command), ratio),
            [
                SetStrokeStyle(String::from("#ff0000ff")),
                SetLineWidth(width),
                SetLineCap(LineCap::Butt),
                SetLineDash(Vec::new()),
                BeginPath,
                Call::Rect(10.0 + half, 20.0 + half, 20.0 - width, 20.0 - width),
                StrokePath,
            ],
            "the line's outer side on the rectangle's edge at ratio {ratio}"
        );
    }
}

#[test]
fn a_rect_too_small_for_its_outline_is_filled() {
    // A line 2 pixels wide: 4 pixels across or down leaves no inside.
    let command = Command::StrokeRects {
        stroke: stroke(2.0),
        rects: vec![
            rect(10.0, 10.0, 4.0, 20.0),
            rect(20.0, 10.0, 20.0, 4.0),
            rect(50.0, 10.0, 5.0, 5.0),
            rect(60.0, 10.0, 0.0, 5.0),
            rect(70.0, 10.0, 5.0, f32::NAN),
        ],
    };
    assert_eq!(
        shape_calls(&[command], 1.0),
        [
            SetStrokeStyle(String::from("#ff0000ff")),
            SetLineWidth(2.0),
            SetLineCap(LineCap::Butt),
            SetLineDash(Vec::new()),
            BeginPath,
            Call::Rect(51.0, 11.0, 3.0, 3.0),
            StrokePath,
            fill_style("#ff0000ff"),
            BeginPath,
            Call::Rect(10.0, 10.0, 4.0, 20.0),
            Call::Rect(20.0, 10.0, 20.0, 4.0),
            Fill,
        ],
        "the narrow and the short rectangle filled, the one with no width or a NaN left out"
    );
}

#[test]
fn a_rect_is_filled_up_to_twice_its_outlines_width() {
    // A line 3 pixels wide: 6 pixels across leaves no inside, 7 leaves one.
    let command = Command::StrokeRects {
        stroke: stroke(3.0),
        rects: vec![rect(10.0, 10.0, 6.0, 20.0), rect(20.0, 10.0, 7.0, 20.0)],
    };
    assert_eq!(
        shape_calls(&[command], 1.0),
        [
            SetStrokeStyle(String::from("#ff0000ff")),
            SetLineWidth(3.0),
            SetLineCap(LineCap::Butt),
            SetLineDash(Vec::new()),
            BeginPath,
            Call::Rect(21.5, 11.5, 4.0, 17.0),
            StrokePath,
            fill_style("#ff0000ff"),
            BeginPath,
            Call::Rect(10.0, 10.0, 6.0, 20.0),
            Fill,
        ]
    );
}

#[test]
fn the_fill_threshold_is_in_css_pixels_at_any_ratio() {
    // At ratio 2 a line 1 CSS pixel wide is 2 device pixels, so a rectangle 3 CSS pixels
    // across still has an inside and gets an outline.
    let command = Command::StrokeRects {
        stroke: stroke(1.0),
        rects: vec![rect(10.0, 10.0, 3.0, 20.0)],
    };
    let calls = shape_calls(&[command], 2.0);
    assert!(calls.contains(&StrokePath), "outlined: {calls:?}");
    assert!(!calls.contains(&Fill), "not filled: {calls:?}");
}

#[test]
fn rects_with_no_outline_set_no_stroke_style() {
    let command = Command::StrokeRects {
        stroke: stroke(2.0),
        rects: vec![rect(10.0, 10.0, 4.0, 20.0), rect(20.0, 10.0, 0.0, 20.0)],
    };
    assert_eq!(
        shape_calls(&[command], 1.0),
        [
            fill_style("#ff0000ff"),
            BeginPath,
            Call::Rect(10.0, 10.0, 4.0, 20.0),
            Fill,
        ],
        "only the fill of the narrow rectangle"
    );
    let empty = Command::StrokeRects {
        stroke: stroke(2.0),
        rects: vec![rect(10.0, 10.0, f32::INFINITY, 20.0)],
    };
    assert_eq!(shape_calls(&[empty], 1.0), [], "nothing at all");
}

#[test]
fn text_draws_at_its_baseline_in_the_ui_font() {
    let cases = [
        (12.0, FONT),
        (12.5, "400 12.5px \"Inter\", system-ui, sans-serif"),
    ];
    for ratio in [1.0, 1.5, 2.0] {
        for (size, font) in cases {
            assert_eq!(
                shape_calls(&[text(size)], ratio),
                [
                    fill_style("#ff0000ff"),
                    SetFont(String::from(font)),
                    FillText(String::from("1.25"), 3.5, 20.25),
                ],
                "size {size} at ratio {ratio}"
            );
        }
    }
}

#[test]
fn text_with_no_size_draws_nothing() {
    for size in [0.0, -12.0, f32::NAN, f32::INFINITY] {
        assert_eq!(shape_calls(&[text(size)], 1.0), [], "size {size}");
    }
}

#[test]
fn text_at_an_origin_that_isnt_finite_draws_nothing() {
    for origin in [Point::new(f32::NAN, 1.0), Point::new(1.0, f32::INFINITY)] {
        let command = Command::Text {
            origin,
            content: String::from("1.25"),
            size: Length::Pixels(12.0),
            color: RED,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        };
        assert_eq!(shape_calls(&[command], 1.0), [], "origin {origin:?}");
    }
}

#[test]
fn tokens_resolve_against_the_theme() {
    let mut layer = Layer::new("tokens");
    layer.set(ColorToken::Up, Color::rgb(0x12, 0x34, 0x56));
    layer.set(LengthToken::LineWidth, Value::try_from(2.0).unwrap());
    let theme = Theme::default().with(layer);
    let commands = [
        Command::Segments {
            stroke: Stroke {
                color: Paint::Token(ColorToken::Up),
                width: Length::Token(LengthToken::LineWidth),
                dash: Dash::SOLID,
            },
            segments: vec![segment((1.25, 2.5), (3.0, 4.0))],
        },
        Command::Text {
            origin: Point::new(3.5, 20.25),
            content: String::from("1.25"),
            size: Length::Token(LengthToken::LineWidth),
            color: Paint::Token(ColorToken::Up),
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        },
    ];
    let calls = calls_in(&theme, &commands, 1.0).split_off(3);
    assert_eq!(
        calls,
        [
            SetStrokeStyle(String::from("#123456ff")),
            SetLineWidth(2.0),
            SetLineCap(LineCap::Butt),
            SetLineDash(Vec::new()),
            BeginPath,
            MoveTo(1.25, 2.5),
            LineTo(3.0, 4.0),
            StrokePath,
            fill_style("#123456ff"),
            SetFont(String::from("400 2px \"Inter\", system-ui, sans-serif")),
            FillText(String::from("1.25"), 3.5, 20.25),
        ],
        "the stroke, width, text colour and size come from the layer"
    );
}

#[test]
fn a_style_already_set_is_not_set_again() {
    let rects = |color| Command::FillRects {
        color,
        rects: Vec::new(),
    };
    let line = |width| Command::Segments {
        stroke: stroke(width),
        segments: Vec::new(),
    };
    let commands = [
        rects(Paint::Token(ColorToken::Background)),
        rects(RED),
        rects(RED),
        text(12.0),
        text(12.0),
        rects(BLUE),
        text(14.0),
        line(1.0),
        Command::Polyline {
            stroke: stroke(1.0),
            points: Vec::new(),
        },
        line(2.0),
    ];
    let font_14 = "400 14px \"Inter\", system-ui, sans-serif";
    let set_calls: Vec<Call> = shape_calls(&commands, 1.0)
        .into_iter()
        .filter(|call| {
            matches!(
                call,
                SetFillStyle(_)
                    | SetStrokeStyle(_)
                    | SetLineWidth(_)
                    | SetLineCap(_)
                    | SetLineDash(_)
                    | SetFont(_)
            )
        })
        .collect();
    assert_eq!(
        set_calls,
        [
            fill_style("#ff0000ff"),
            SetFont(String::from(FONT)),
            SetFillStyle(String::from("#0000ffff")),
            fill_style("#ff0000ff"),
            SetFont(String::from(font_14)),
            SetStrokeStyle(String::from("#ff0000ff")),
            SetLineWidth(1.0),
            SetLineCap(LineCap::Butt),
            SetLineDash(Vec::new()),
            SetLineWidth(2.0),
        ],
        "the background fill carries over from the frame's clear, and each repeat is skipped"
    );
}

#[test]
fn each_frame_sets_its_styles_again() {
    let command = text(12.0);
    let first = calls(slice::from_ref(&command), 1.0);
    let mut recorder = Recorder::default();
    let surface = Surface {
        width: 100.0,
        height: 100.0,
        ratio: 1.0,
    };
    draw(
        slice::from_ref(&command),
        &Theme::default(),
        surface,
        &mut recorder,
    );
    draw(&[command], &Theme::default(), surface, &mut recorder);
    let mut twice = first.clone();
    twice.extend(first);
    assert_eq!(
        recorder.calls, twice,
        "a frame doesn't trust the canvas to keep styles from the one before"
    );
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn clip(offset: (f32, f32), area: Rect, commands: Vec<Command>) -> Command {
    Command::Clip {
        offset: Point::new(offset.0, offset.1),
        rect: area,
        commands,
    }
}

#[test]
fn clips_nest_and_snap_to_the_device_pixels_they_land_on() {
    let red_rect = Command::FillRects {
        color: RED,
        rects: vec![rect(0.0, 0.0, 3.0, 2.0)],
    };
    let inner = clip(
        (0.5, 0.25),
        rect(0.0, 0.0, 5.0, 5.0),
        vec![Command::Segments {
            stroke: stroke(1.0),
            segments: vec![segment((0.0, 1.0), (4.0, 1.0))],
        }],
    );
    let outer = clip(
        (10.25, 0.0),
        rect(0.1, 0.0, 20.0, 10.0),
        vec![red_rect.clone(), inner],
    );
    // At ratio 2 the outer clip's left edge lands at 10.35 CSS pixels, 20.7 device pixels, and
    // rounds to 21, which is 0.25 in the clip's pixels. The rectangle inside it lands at 20.5
    // device pixels and rounds to 21 too. The inner clip adds its offset: its top lands at 0.5
    // device pixels and rounds to 1, and its line, 2 device pixels wide, goes on the edge at
    // 2.5, which is 1.25 in its pixels.
    assert_eq!(
        shape_calls(&[outer, red_rect], 2.0),
        [
            Save,
            Translate(10.25, 0.0),
            BeginPath,
            Call::Rect(0.25, 0.0, 20.0, 10.0),
            Clip,
            fill_style("#ff0000ff"),
            BeginPath,
            Call::Rect(0.25, 0.0, 3.0, 2.0),
            Fill,
            Save,
            Translate(0.5, 0.25),
            BeginPath,
            Call::Rect(0.25, 0.25, 5.0, 5.0),
            Clip,
            SetStrokeStyle(String::from("#ff0000ff")),
            SetLineWidth(1.0),
            SetLineCap(LineCap::Butt),
            SetLineDash(Vec::new()),
            BeginPath,
            MoveTo(0.0, 1.25),
            LineTo(4.0, 1.25),
            StrokePath,
            Restore,
            Restore,
            fill_style("#ff0000ff"),
            BeginPath,
            Call::Rect(0.0, 0.0, 3.0, 2.0),
            Fill,
        ],
        "the fill set inside the clip is set again after its restore"
    );
}

#[test]
fn a_clip_with_no_area_or_no_place_draws_nothing() {
    let inside = vec![text(12.0)];
    let cases = [
        (
            (0.0, 0.0),
            rect(10.0, 10.0, 0.2, 10.0),
            "narrower than half a pixel",
        ),
        (
            (0.0, 0.0),
            rect(10.0, 10.0, 10.0, 0.2),
            "lower than half a pixel",
        ),
        ((0.0, 0.0), rect(f32::NAN, 0.0, 10.0, 10.0), "a NaN side"),
        (
            (0.0, 0.0),
            rect(0.0, 0.0, 10.0, f32::INFINITY),
            "infinitely high",
        ),
        (
            (f32::INFINITY, 0.0),
            rect(0.0, 0.0, 10.0, 10.0),
            "an infinite offset",
        ),
        ((0.0, f32::NAN), rect(0.0, 0.0, 10.0, 10.0), "a NaN offset"),
    ];
    for (offset, area, case) in cases {
        assert_eq!(
            shape_calls(&[clip(offset, area, inside.clone())], 1.0),
            [],
            "{case}"
        );
    }
    assert_eq!(
        shape_calls(
            &[clip((0.0, 0.0), rect(30.0, 40.0, -20.0, -10.5), Vec::new())],
            1.0
        ),
        [
            Save,
            Translate(0.0, 0.0),
            BeginPath,
            Call::Rect(10.0, 30.0, 20.0, 10.0),
            Clip,
            Restore,
        ],
        "a clip reaching left and up from its corner"
    );
}

mod dashes;
mod fonts;

#[test]
fn a_shadow_fills_its_bands_from_the_outside_in_with_the_themes_values() {
    let theme = Theme::default();
    let area = rect(10.0, 10.0, 40.0, 20.0);
    let command = Command::Shadow {
        rect: area,
        radius: LengthToken::SmallRadius.into(),
        color: ColorToken::Shadow.into(),
        offset: Length::Pixels(3.0),
        blur: Length::Pixels(2.0),
    };
    let bands = achart_draw::shadow::bands(
        area,
        theme.length(LengthToken::SmallRadius),
        3.0,
        2.0,
        theme.color(ColorToken::Shadow),
    );
    assert_eq!(bands.len(), 2, "a band for each pixel of blur");
    let mut expected = Vec::new();
    for band in &bands {
        let Color { r, g, b, a } = band.color;
        expected.push(fill_style(&alloc::format!("#{r:02x}{g:02x}{b:02x}{a:02x}")));
        expected.push(BeginPath);
        for [p, q, s] in &band.triangles {
            expected.push(MoveTo(f64::from(p.x), f64::from(p.y)));
            expected.push(LineTo(f64::from(q.x), f64::from(q.y)));
            expected.push(LineTo(f64::from(s.x), f64::from(s.y)));
            expected.push(ClosePath);
        }
        expected.push(Fill);
    }
    assert_eq!(shape_calls(slice::from_ref(&command), 1.0), expected);
    let empty = Command::Shadow {
        rect: rect(0.0, 0.0, 0.0, 10.0),
        radius: Length::Pixels(0.0),
        color: ColorToken::Shadow.into(),
        offset: Length::Pixels(3.0),
        blur: Length::Pixels(2.0),
    };
    assert!(shape_calls(&[empty], 1.0).is_empty(), "no area, no calls");
}
