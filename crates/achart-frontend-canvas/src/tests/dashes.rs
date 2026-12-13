//! Dashed lines: the patterns of ADR 0061 and the wgpu frontend's maths around them.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::theme::{DashToken, Kind, Layer, Theme, Value};
use achart_draw::{Command, Dash, DashPattern, Length, Point, Stroke};

use super::{RED, calls_in, clip, rect, segment, shape_calls};
use crate::Call::{
    BeginPath, Clip, LineTo, MoveTo, Restore, Save, SetLineCap, SetLineDash, SetLineDashOffset,
    SetLineWidth, SetStrokeStyle, Stroke as StrokePath, Translate,
};
use crate::{Call, LineCap};

fn dashed(width: f32, lengths: &[f32]) -> Stroke {
    Stroke {
        color: RED,
        width: Length::Pixels(width),
        dash: Dash::Pattern(DashPattern::new(lengths).unwrap()),
    }
}

/// A horizontal line from x 0 to 40 at y 50.5, the centre of a pixel row at ratio 1.
fn across(stroke: Stroke) -> Command {
    Command::Segments {
        stroke,
        segments: vec![segment((0.0, 50.5), (40.0, 50.5))],
    }
}

fn line_style(width: f64, pattern: &[f64]) -> Vec<Call> {
    vec![
        SetStrokeStyle(String::from("#ff0000ff")),
        SetLineWidth(width),
        SetLineCap(LineCap::Butt),
        SetLineDash(pattern.to_vec()),
        SetLineDashOffset(0.0),
    ]
}

/// The calls after the line's style, for a line drawn without cuts.
const ACROSS: [Call; 4] = [BeginPath, MoveTo(0.0, 50.5), LineTo(40.0, 50.5), StrokePath];

/// A dash pattern of ADR 0061 and the calls that stroke a line in it.
struct Form {
    case: &'static str,
    lengths: &'static [f32],
    width: f32,
    /// The width drawn, rounded to device pixels.
    drawn: f64,
    /// The line's y, snapped for the width drawn.
    y: f64,
    /// The pattern set, in pixels.
    pattern: &'static [f64],
    /// The dots' pattern and dash offset, if the pattern has dots.
    dots: Option<(&'static [f64], f64)>,
}

/// The forms of ADR 0061, each on a line 40 pixels long.
fn dash_forms() -> [Form; 5] {
    let form = |case, lengths, width, pattern| Form {
        case,
        lengths,
        width,
        drawn: f64::from(width),
        y: 50.5,
        pattern,
        dots: None,
    };
    [
        form("dashes", &[4.0, 3.0], 1.0, &[4.0, 3.0]),
        Form {
            y: 51.0,
            ..form("an odd list repeats", &[2.0], 2.0, &[4.0, 4.0])
        },
        Form {
            dots: Some((&[0.0, 10.0], 2.0)),
            ..form(
                "dash and dot",
                &[6.0, 2.0, 0.0, 2.0],
                1.0,
                &[6.0, 2.0, 0.0, 2.0],
            )
        },
        Form {
            drawn: 2.0,
            y: 51.0,
            dots: Some((&[0.0, 4.0], 0.0)),
            ..form(
                "dots only, in multiples of the width drawn",
                &[0.0, 2.0],
                1.5,
                &[0.0, 4.0],
            )
        },
        Form {
            dots: Some((&[0.0, 6.0], 0.0)),
            ..form(
                "a dot first",
                &[0.0, 1.0, 3.0, 2.0],
                1.0,
                &[0.0, 1.0, 3.0, 2.0],
            )
        },
    ]
}

#[test]
fn each_dash_form_sets_its_pattern_times_the_width() {
    for form in dash_forms() {
        let y = form.y;
        let mut expected = line_style(form.drawn, form.pattern);
        expected.extend([BeginPath, MoveTo(0.0, y), LineTo(40.0, y), StrokePath]);
        if let Some((dots, offset)) = form.dots {
            // A style already set isn't set again.
            expected.push(SetLineCap(LineCap::Round));
            if dots != form.pattern {
                expected.push(SetLineDash(dots.to_vec()));
            }
            if offset != 0.0 {
                expected.push(SetLineDashOffset(offset));
            }
            expected.push(StrokePath);
        }
        let line = Command::Segments {
            stroke: dashed(form.width, form.lengths),
            segments: vec![segment((0.0, 50.5), (40.0, 50.5))],
        };
        assert_eq!(shape_calls(&[line], 1.0), expected, "{}", form.case);
    }
}

#[test]
fn dashes_too_fine_to_see_draw_solid() {
    let mut expected = vec![
        SetStrokeStyle(String::from("#ff0000ff")),
        SetLineWidth(1.0),
        SetLineCap(LineCap::Butt),
        SetLineDash(Vec::new()),
    ];
    expected.extend(ACROSS);
    assert_eq!(
        shape_calls(&[across(dashed(1.0, &[1.0, 0.5]))], 1.0),
        expected,
        "a 1.5 pixel repeat"
    );
    let mut expected = line_style(1.0, &[1.0, 1.0]);
    expected.extend(ACROSS);
    assert_eq!(
        shape_calls(&[across(dashed(1.0, &[1.0, 1.0]))], 1.0),
        expected,
        "a 2 pixel repeat"
    );
}

#[test]
fn dash_tokens_take_the_themes_patterns() {
    let mut print = Layer::new("print");
    print.set(
        DashToken::Grid,
        Value::parse_for(Kind::Dash, "4 3").unwrap(),
    );
    let theme = Theme::default().with(print);
    let grid = Stroke {
        dash: Dash::Token(DashToken::Grid),
        ..dashed(1.0, &[])
    };
    let mut expected = line_style(1.0, &[4.0, 3.0]);
    expected.extend(ACROSS);
    // After the frame's transform and background fill.
    assert_eq!(
        calls_in(&theme, &[across(grid)], 1.0).split_off(3),
        expected
    );
}

#[test]
fn a_solid_line_after_a_dashed_one_clears_the_pattern() {
    let solid = Stroke {
        dash: Dash::SOLID,
        ..dashed(1.0, &[])
    };
    let calls = shape_calls(&[across(dashed(1.0, &[0.0, 4.0])), across(solid)], 1.0);
    let styles: Vec<Call> = calls
        .into_iter()
        .filter(|call| matches!(call, SetLineCap(_) | SetLineDash(_)))
        .collect();
    assert_eq!(
        styles,
        [
            SetLineCap(LineCap::Butt),
            SetLineDash(vec![0.0, 4.0]),
            SetLineCap(LineCap::Round),
            SetLineCap(LineCap::Butt),
            SetLineDash(Vec::new()),
        ],
        "the dots' pattern is the same as the line's, so only the cap changes"
    );
}

#[test]
fn only_the_part_of_a_line_near_the_surface_is_drawn() {
    // 4 pixels wide, so the margin is 4 pixels, and a repeat is 8.
    let far = 1_000_006.0;
    let line = Command::Segments {
        stroke: dashed(4.0, &[1.0, 1.0]),
        segments: vec![
            segment((-far, 50.0), (far, 50.0)),
            segment((far, 60.0), (-far, 60.0)),
        ],
    };
    let mut expected = line_style(4.0, &[4.0, 4.0]);
    expected.extend([
        BeginPath,
        MoveTo(-6.0, 50.0),
        LineTo(104.0, 50.0),
        MoveTo(110.0, 60.0),
        LineTo(-4.0, 60.0),
        StrokePath,
    ]);
    assert_eq!(
        shape_calls(&[line], 1.0),
        expected,
        "each starts at the repeat it enters the margin in, x -4 and 104, and stops there"
    );
    let away = Command::Segments {
        stroke: dashed(4.0, &[1.0, 1.0]),
        segments: vec![segment((0.0, -5.0), (16.0, -5.0))],
    };
    let mut expected = line_style(4.0, &[4.0, 4.0]);
    expected.extend([BeginPath, StrokePath]);
    assert_eq!(shape_calls(&[away], 1.0), expected, "beyond the margin");
}

#[test]
fn a_polyline_keeps_its_phase_off_the_surface() {
    // 2 pixels wide with a 14 pixel repeat. The first piece is beyond the margin; the second
    // enters it at x -2, 8 pixels along and 18 into the pattern, so it starts at the repeat
    // before, 4 pixels along.
    let line = Command::Polyline {
        stroke: dashed(2.0, &[4.0, 3.0]),
        points: [(-20.0, 50.0), (-10.0, 50.0), (0.0, 50.0), (30.0, 50.0)]
            .map(|(x, y)| Point::new(x, y))
            .to_vec(),
    };
    let mut expected = line_style(2.0, &[8.0, 6.0]);
    expected.extend([
        BeginPath,
        MoveTo(-6.0, 50.0),
        LineTo(0.0, 50.0),
        LineTo(30.0, 50.0),
        StrokePath,
    ]);
    assert_eq!(shape_calls(&[line], 1.0), expected);
}

#[test]
fn a_polyline_runs_its_pattern_on_across_a_break() {
    let line = Command::Polyline {
        stroke: dashed(2.0, &[4.0, 3.0]),
        points: vec![
            Point::new(0.0, 50.0),
            Point::new(5.0, 50.0),
            Point::new(5.0, 50.0),
            Point::new(f32::NAN, 0.0),
            Point::new(20.0, 50.0),
            Point::new(30.0, 50.0),
            Point::new(34.0, 50.0),
            Point::new(f32::NAN, 0.0),
            Point::new(60.0, 50.0),
            Point::new(69.0, 50.0),
        ],
    };
    let mut expected = line_style(2.0, &[8.0, 6.0]);
    expected.extend([
        BeginPath,
        MoveTo(0.0, 50.0),
        LineTo(5.0, 50.0),
        StrokePath,
        BeginPath,
        SetLineDashOffset(5.0),
        MoveTo(20.0, 50.0),
        LineTo(30.0, 50.0),
        LineTo(34.0, 50.0),
        MoveTo(60.0, 50.0),
        LineTo(69.0, 50.0),
        StrokePath,
    ]);
    assert_eq!(
        shape_calls(&[line], 1.0),
        expected,
        "the piece after the first break starts 5 pixels in, a new path with its own offset; \
         the one after the second 19 pixels in, a whole repeat on, so it shares the path"
    );
}

#[test]
fn a_new_path_starts_at_the_piece_after_the_break() {
    // At ratio 1.25 a line 1.6 pixels wide covers 2 device pixels, and a repeat is 11.2 pixels.
    // The piece after the break starts √1157 pixels into the pattern, 0.4147… into a repeat. Its
    // distance from the start of that repeat, worked out from the rounded offset, wraps to a
    // hair under 11.2, which would start the piece a repeat early, before its first point.
    let line = Command::Polyline {
        stroke: dashed(1.6, &[4.0, 3.0]),
        points: vec![
            Point::new(10.0, 10.0),
            Point::new(11.0, 44.0),
            Point::new(f32::NAN, 0.0),
            Point::new(20.0, 20.0),
            Point::new(30.0, 30.0),
        ],
    };
    let mut expected = line_style(1.6, &[4.0 * 1.6, 3.0 * 1.6]);
    expected.extend([
        BeginPath,
        MoveTo(10.0, 10.0),
        LineTo(11.0, 44.0),
        StrokePath,
        BeginPath,
        SetLineDashOffset(0.414_702_703_389_897_56),
        MoveTo(20.0, 20.0),
        LineTo(30.0, 30.0),
        StrokePath,
    ]);
    assert_eq!(shape_calls(&[line], 1.25), expected);
}

#[test]
fn a_new_path_strokes_the_dots_before_it() {
    let line = Command::Polyline {
        stroke: dashed(1.0, &[3.0, 1.0, 0.0, 2.0]),
        points: vec![
            Point::new(0.0, 50.5),
            Point::new(4.0, 50.5),
            Point::new(f32::NAN, 0.0),
            Point::new(10.0, 50.5),
            Point::new(11.0, 50.5),
        ],
    };
    let mut expected = line_style(1.0, &[3.0, 1.0, 0.0, 2.0]);
    expected.extend([
        BeginPath,
        MoveTo(0.0, 50.5),
        LineTo(4.0, 50.5),
        StrokePath,
        SetLineCap(LineCap::Round),
        SetLineDash(vec![0.0, 6.0]),
        SetLineDashOffset(2.0),
        StrokePath,
        BeginPath,
        SetLineCap(LineCap::Butt),
        SetLineDash(vec![3.0, 1.0, 0.0, 2.0]),
        SetLineDashOffset(4.0),
        MoveTo(10.0, 50.5),
        LineTo(11.0, 50.5),
        StrokePath,
        SetLineCap(LineCap::Round),
        SetLineDash(vec![0.0, 6.0]),
        SetLineDashOffset(0.0),
        StrokePath,
    ]);
    assert_eq!(
        shape_calls(&[line], 1.0),
        expected,
        "the dot 4 pixels into the pattern is where the second path starts"
    );
}

#[test]
fn clips_move_and_limit_dashes() {
    // The inner clip covers x 10 to 40 on the surface, the sum of the offsets plus its own
    // rectangle. The line enters the 2 pixel margin at x 8, 99 pixels along and 1 pixel into a
    // repeat, so it starts 98 along, at -3 in the clip's pixels, and stops at 42, which is 32.
    let line = Command::Segments {
        stroke: dashed(2.0, &[4.0, 3.0]),
        segments: vec![segment((-101.0, 50.0), (100.0, 50.0))],
    };
    let inner = clip((6.0, 0.0), rect(0.0, 0.0, 30.0, 100.0), vec![line]);
    let outer = clip((4.0, 0.0), rect(-4.0, 0.0, 200.0, 100.0), vec![inner]);
    let after = Command::Segments {
        stroke: dashed(2.0, &[4.0, 3.0]),
        segments: vec![segment((0.0, 50.0), (90.0, 50.0))],
    };
    let mut expected = vec![
        Save,
        Translate(4.0, 0.0),
        BeginPath,
        Call::Rect(-4.0, 0.0, 200.0, 100.0),
        Clip,
        Save,
        Translate(6.0, 0.0),
        BeginPath,
        Call::Rect(0.0, 0.0, 30.0, 100.0),
        Clip,
    ];
    expected.extend(line_style(2.0, &[8.0, 6.0]));
    expected.extend([
        BeginPath,
        MoveTo(-3.0, 50.0),
        LineTo(32.0, 50.0),
        StrokePath,
        Restore,
        Restore,
    ]);
    expected.extend(line_style(2.0, &[8.0, 6.0]));
    expected.extend([BeginPath, MoveTo(0.0, 50.0), LineTo(90.0, 50.0), StrokePath]);
    assert_eq!(
        shape_calls(&[outer, after], 1.0),
        expected,
        "the line after the clips is cut by the surface alone"
    );
}

#[test]
fn a_line_with_no_length_draws_no_dashes() {
    let here = (5.0, 50.0);
    let line = Command::Segments {
        stroke: dashed(2.0, &[4.0, 3.0]),
        segments: vec![segment(here, here)],
    };
    let mut expected = line_style(2.0, &[8.0, 6.0]);
    expected.extend([BeginPath, StrokePath]);
    assert_eq!(shape_calls(&[line], 1.0), expected);
}

#[test]
fn a_clip_limits_dashes_along_both_axes() {
    // The clip covers x 15 to 45 and y 26 to 66 on the surface. The vertical line enters the
    // 2 pixel margin at y 24, 204 pixels along and 8 into a repeat, so it starts at 196, -4 in
    // the clip's pixels, and stops at 68, 48 in them. The horizontal one enters at x 13, 203
    // along and 7 into a repeat, and stops at 47.
    let lines = Command::Segments {
        stroke: dashed(2.0, &[4.0, 3.0]),
        segments: vec![
            segment((10.0, -200.0), (10.0, 200.0)),
            segment((-200.0, 30.0), (200.0, 30.0)),
        ],
    };
    let inside = clip((10.0, 20.0), rect(5.0, 6.0, 30.0, 40.0), vec![lines]);
    let mut expected = vec![
        Save,
        Translate(10.0, 20.0),
        BeginPath,
        Call::Rect(5.0, 6.0, 30.0, 40.0),
        Clip,
    ];
    expected.extend(line_style(2.0, &[8.0, 6.0]));
    expected.extend([
        BeginPath,
        MoveTo(10.0, -4.0),
        LineTo(10.0, 48.0),
        MoveTo(-4.0, 30.0),
        LineTo(37.0, 30.0),
        StrokePath,
        Restore,
    ]);
    assert_eq!(shape_calls(&[inside], 1.0), expected);
}

#[test]
fn a_dashed_rect_outline_starts_at_each_top_left_corner() {
    // Inside the edges of 10 to 30 and 50 to 70 across, 10 to 20 down, 2 pixels wide.
    let outlines = Command::StrokeRects {
        stroke: dashed(2.0, &[4.0, 3.0]),
        rects: vec![rect(10.0, 10.0, 20.0, 10.0), rect(50.0, 10.0, 20.0, 10.0)],
    };
    let mut expected = line_style(2.0, &[8.0, 6.0]);
    expected.push(BeginPath);
    for (left, right) in [(11.0, 29.0), (51.0, 69.0)] {
        expected.extend([
            MoveTo(left, 11.0),
            LineTo(right, 11.0),
            LineTo(right, 19.0),
            LineTo(left, 19.0),
            LineTo(left, 11.0),
        ]);
    }
    expected.push(StrokePath);
    assert_eq!(
        shape_calls(&[outlines], 1.0),
        expected,
        "clockwise from the top left"
    );
}
