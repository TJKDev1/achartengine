use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{Probe, tokens, tokens_on, topmost};
use crate::text::{Measure, Metrics, Run};
use crate::theme::{
    ColorToken, DashToken, FontToken, LengthToken, Mode, Theme, Token, WeightToken,
};
use crate::{Color, Command, Dash, Length, Paint, Point, Rect, Stroke, Weight};

/// Measures every character as half the size wide, with an ascent of 80% of the size and a
/// descent of 20%.
struct HalfEm;

impl Measure for HalfEm {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let count = run.content.chars().count();
        #[expect(
            clippy::cast_precision_loss,
            reason = "the test strings are a few characters long"
        )]
        let advance = run.size / 2.0 * count as f32;
        Metrics {
            advance,
            ascent: run.size * 0.8,
            descent: run.size * 0.2,
            boundaries: Vec::new(),
        }
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn fill(token: ColorToken, rects: Vec<Rect>) -> Command {
    Command::FillRects {
        color: Paint::Token(token),
        rects,
    }
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        color: Paint::Token(ColorToken::Line),
        width: Length::Pixels(width),
        dash: Dash::SOLID,
    }
}

/// The index of the top-level command and the command found at `(x, y)` with a tolerance of 0.
fn found(commands: &[Command], x: f32, y: f32) -> Option<(usize, &Command)> {
    found_within(commands, x, y, 0.0)
}

fn found_within(commands: &[Command], x: f32, y: f32, tolerance: f32) -> Option<(usize, &Command)> {
    let theme = Theme::new(Mode::Dark);
    let probe = Probe {
        theme: &theme,
        measure: &HalfEm,
        tolerance,
    };
    topmost(commands, Point::new(x, y), &probe).map(|found| (found.index, found.command))
}

#[test]
fn the_last_command_covering_a_point_is_on_top() {
    let commands = vec![
        fill(ColorToken::Background, vec![rect(0.0, 0.0, 100.0, 100.0)]),
        fill(ColorToken::Up, vec![rect(10.0, 10.0, 10.0, 10.0)]),
    ];
    let cases = [
        (15.0, 15.0, Some(1), "inside the later rectangle"),
        (10.0, 20.0, Some(1), "on the later rectangle's corner"),
        (50.0, 50.0, Some(0), "only the background"),
        (100.0, 100.0, Some(0), "the background's far corner"),
        (101.0, 50.0, None, "outside everything"),
    ];
    for (x, y, expected, case) in cases {
        let index = found(&commands, x, y).map(|(index, _)| index);
        assert_eq!(index, expected, "{case}");
    }
}

#[test]
fn rectangles_reach_left_and_up_with_negative_sizes_and_empty_ones_cover_nothing() {
    let cases = [
        (
            rect(20.0, 20.0, -10.0, -10.0),
            15.0,
            15.0,
            true,
            "negative size",
        ),
        (rect(10.0, 10.0, 0.0, 10.0), 10.0, 15.0, false, "no width"),
        (rect(10.0, 10.0, 10.0, 0.0), 15.0, 10.0, false, "no height"),
        (
            rect(f32::NAN, 10.0, 10.0, 10.0),
            15.0,
            15.0,
            false,
            "not finite",
        ),
        (
            rect(10.0, 10.0, f32::INFINITY, 10.0),
            15.0,
            15.0,
            false,
            "infinite",
        ),
    ];
    for (shape, x, y, expected, case) in cases {
        let commands = [fill(ColorToken::Up, vec![shape])];
        assert_eq!(found(&commands, x, y).is_some(), expected, "{case}");
    }
}

#[test]
fn triangles_cover_their_inside_in_either_winding() {
    let clockwise = [
        Point::new(0.0, 0.0),
        Point::new(10.0, 0.0),
        Point::new(0.0, 10.0),
    ];
    let [a, b, c] = clockwise;
    let cases = [
        ([a, b, c], 2.0, 2.0, true, "inside"),
        ([a, c, b], 2.0, 2.0, true, "other winding"),
        ([a, b, c], 5.0, 5.0, true, "on the long edge"),
        ([a, b, c], 6.0, 6.0, false, "beyond the long edge"),
        ([a, b, c], -1.0, 2.0, false, "left of it"),
        ([a, a, c], 0.0, 5.0, false, "no area"),
    ];
    for (corners, x, y, expected, case) in cases {
        let commands = [Command::FillTriangles {
            color: Paint::Token(ColorToken::Up),
            triangles: vec![corners],
        }];
        assert_eq!(found(&commands, x, y).is_some(), expected, "{case}");
    }
}

#[test]
fn lines_cover_half_their_width_plus_the_tolerance() {
    let segment = [Point::new(10.0, 10.0), Point::new(30.0, 10.0)];
    let segments = Command::Segments {
        stroke: stroke(4.0),
        segments: vec![segment],
    };
    let polyline = Command::Polyline {
        stroke: stroke(4.0),
        points: vec![
            Point::new(10.0, 10.0),
            Point::new(30.0, 10.0),
            Point::new(30.0, 30.0),
        ],
    };
    let cases = [
        (20.0, 12.0, 0.0, true, "at half the width"),
        (20.0, 12.5, 0.0, false, "past half the width"),
        (20.0, 13.0, 1.0, true, "within the tolerance"),
        (20.0, 13.5, 1.0, false, "past the tolerance"),
        (8.0, 10.0, 0.0, true, "past the end, round cap reach"),
        (7.0, 10.0, 0.0, false, "beyond the reach of the end"),
        (32.0, 20.0, 0.0, true, "the polyline's second leg"),
    ];
    for (x, y, tolerance, expected, case) in cases {
        let polyline_hit = found_within(core::slice::from_ref(&polyline), x, y, tolerance);
        assert_eq!(polyline_hit.is_some(), expected, "polyline: {case}");
        if x <= 30.0 && y <= 13.5 {
            let segment_hit = found_within(core::slice::from_ref(&segments), x, y, tolerance);
            assert_eq!(segment_hit.is_some(), expected, "segments: {case}");
        }
    }
    let one_point = Command::Polyline {
        stroke: stroke(4.0),
        points: vec![Point::new(10.0, 10.0)],
    };
    assert_eq!(
        found(&[one_point], 10.0, 10.0),
        None,
        "one point draws nothing"
    );
    let dot = Command::Segments {
        stroke: stroke(4.0),
        segments: vec![[Point::new(10.0, 10.0); 2]],
    };
    assert!(
        found(&[dot], 11.0, 11.0).is_some(),
        "a segment of no length"
    );
    let broken = Command::Segments {
        stroke: stroke(4.0),
        segments: vec![[Point::new(f32::NAN, 10.0), Point::new(30.0, 10.0)]],
    };
    assert_eq!(found(&[broken], 30.0, 10.0), None, "not finite");
}

#[test]
fn a_line_of_negative_width_covers_its_middle_and_one_not_finite_nothing() {
    let segment = [Point::new(10.0, 10.0), Point::new(30.0, 10.0)];
    let widths = [
        (-4.0, 10.0, true, "a negative width: the middle itself"),
        (-4.0, 10.5, false, "a negative width reaches no further"),
        (f32::NAN, 10.0, false, "a width that isn't finite"),
    ];
    for (width, y, expected, case) in widths {
        let line = Command::Segments {
            stroke: stroke(width),
            segments: vec![segment],
        };
        let polyline = Command::Polyline {
            stroke: stroke(width),
            points: segment.to_vec(),
        };
        assert_eq!(
            found(&[line], 20.0, y).is_some(),
            expected,
            "segments: {case}"
        );
        assert_eq!(
            found(&[polyline], 20.0, y).is_some(),
            expected,
            "polyline: {case}"
        );
    }
}

#[test]
fn a_token_width_takes_the_themes_pixels() {
    let theme = Theme::new(Mode::Dark);
    let width = theme.length(LengthToken::LineWidth);
    let commands = [Command::Segments {
        stroke: Stroke {
            color: Paint::Token(ColorToken::Line),
            width: Length::Token(LengthToken::LineWidth),
            dash: Dash::Token(DashToken::Series2),
        },
        segments: vec![[Point::new(0.0, 10.0), Point::new(30.0, 10.0)]],
    }];
    let inside = 10.0 + width / 2.0;
    assert!(found(&commands, 5.0, inside).is_some(), "at half the width");
    assert!(found(&commands, 5.0, inside + 0.25).is_none(), "past it");
}

#[test]
fn outlines_cover_the_band_of_their_width_inside_the_edge() {
    let outline = |width: f32| Command::StrokeRects {
        stroke: stroke(width),
        rects: vec![rect(10.0, 10.0, 20.0, 20.0)],
    };
    let cases = [
        (2.0, 10.0, 20.0, 0.0, true, "on the left edge"),
        (2.0, 12.0, 20.0, 0.0, true, "at the band's inner side"),
        (2.0, 12.5, 20.0, 0.0, false, "inside the band"),
        (2.0, 13.0, 20.0, 1.0, true, "inside, within the tolerance"),
        (2.0, 9.5, 20.0, 0.0, false, "outside the edge"),
        (2.0, 9.5, 20.0, 1.0, true, "outside, within the tolerance"),
        (2.0, 20.0, 29.0, 0.0, true, "on the bottom band"),
        (2.0, 20.0, 11.0, 0.0, true, "on the top band"),
        (2.0, 29.0, 20.0, 0.0, true, "on the right band"),
        (2.0, 27.5, 20.0, 0.0, false, "inside the right band"),
        (2.0, 20.0, 12.5, 0.0, false, "inside the top band"),
        (
            2.0,
            30.5,
            20.0,
            1.0,
            true,
            "right of the edge, within the tolerance",
        ),
        (
            2.0,
            20.0,
            30.5,
            1.0,
            true,
            "below the edge, within the tolerance",
        ),
        (2.0, 31.5, 20.0, 1.0, false, "right of the tolerance"),
        (
            10.0,
            20.0,
            20.0,
            0.0,
            true,
            "a wide line fills the rectangle",
        ),
    ];
    for (width, x, y, tolerance, expected, case) in cases {
        let commands = [outline(width)];
        let hit = found_within(&commands, x, y, tolerance);
        assert_eq!(hit.is_some(), expected, "{case}");
    }
}

#[test]
fn an_outline_of_negative_width_covers_its_edge_and_one_not_finite_nothing() {
    let cases = [
        (
            -4.0,
            10.0,
            20.0,
            0.0,
            true,
            "a negative width: the edge itself",
        ),
        (
            -4.0,
            11.0,
            20.0,
            0.0,
            false,
            "a negative width covers no band",
        ),
        (
            f32::NAN,
            10.0,
            20.0,
            0.0,
            false,
            "a width that isn't finite",
        ),
    ];
    for (width, x, y, tolerance, expected, case) in cases {
        let commands = [Command::StrokeRects {
            stroke: stroke(width),
            rects: vec![rect(10.0, 10.0, 20.0, 20.0)],
        }];
        assert_eq!(
            found_within(&commands, x, y, tolerance).is_some(),
            expected,
            "{case}"
        );
    }
}

#[test]
fn text_covers_its_measured_box() {
    // Size 10: each character 5 wide, ascent 8, descent 2.
    let commands = [Command::Text {
        origin: Point::new(10.0, 20.0),
        content: String::from("abcd"),
        size: Length::Pixels(10.0),
        color: Paint::Token(ColorToken::AxisText),
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    }];
    let cases = [
        (12.0, 15.0, true, "in the first letter"),
        (30.0, 12.0, true, "the box's top right"),
        (30.0, 22.0, true, "the descent's bottom right"),
        (30.5, 15.0, false, "past the advance"),
        (15.0, 11.5, false, "above the ascent"),
        (15.0, 22.5, false, "below the descent"),
        (9.5, 15.0, false, "before the origin"),
    ];
    for (x, y, expected, case) in cases {
        assert_eq!(found(&commands, x, y).is_some(), expected, "{case}");
    }
}

#[test]
fn clips_move_the_point_and_hide_what_lies_outside() {
    let inner = fill(ColorToken::Up, vec![rect(0.0, 0.0, 100.0, 100.0)]);
    let commands = [
        fill(ColorToken::Background, vec![rect(0.0, 0.0, 200.0, 200.0)]),
        Command::Clip {
            offset: Point::new(50.0, 50.0),
            rect: rect(0.0, 0.0, 20.0, 20.0),
            commands: vec![
                fill(ColorToken::Down, vec![rect(0.0, 0.0, 5.0, 5.0)]),
                inner.clone(),
            ],
        },
    ];
    let cases = [
        (60.0, 60.0, Some(ColorToken::Up), "in the clip"),
        (
            40.0,
            40.0,
            Some(ColorToken::Background),
            "left of the clip: the fill inside is hidden",
        ),
        (
            75.0,
            60.0,
            Some(ColorToken::Background),
            "right of the clip's rectangle",
        ),
    ];
    for (x, y, expected, case) in cases {
        let hit = found(&commands, x, y);
        let colour = hit.and_then(|(_, command)| tokens(command).first().copied());
        assert_eq!(colour, expected.map(Token::from), "{case}");
    }
    let (index, command) = found(&commands, 60.0, 60.0).unwrap();
    assert_eq!(
        (index, command),
        (1, &inner),
        "the top-level index is the clip's"
    );
}

#[test]
fn clips_nest_and_one_that_is_not_finite_hides_what_it_holds() {
    let inner = fill(ColorToken::Up, vec![rect(0.0, 0.0, 100.0, 100.0)]);
    let nested = [Command::Clip {
        offset: Point::new(10.0, 0.0),
        rect: rect(0.0, 0.0, 50.0, 50.0),
        commands: vec![Command::Clip {
            offset: Point::new(10.0, 0.0),
            rect: rect(0.0, 0.0, 50.0, 50.0),
            commands: vec![inner.clone()],
        }],
    }];
    assert!(found(&nested, 25.0, 5.0).is_some(), "offsets add up");
    assert!(
        found(&nested, 15.0, 5.0).is_none(),
        "left of the inner clip"
    );
    let broken = [Command::Clip {
        offset: Point::new(f32::NAN, 0.0),
        rect: rect(0.0, 0.0, 50.0, 50.0),
        commands: vec![inner],
    }];
    assert!(found(&broken, 5.0, 5.0).is_none(), "offset not finite");
    let clipped = |clip: Rect| {
        [Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: clip,
            commands: vec![fill(ColorToken::Up, vec![rect(0.0, 0.0, 100.0, 100.0)])],
        }]
    };
    assert!(
        found(&clipped(rect(20.0, 20.0, -10.0, -10.0)), 15.0, 15.0).is_some(),
        "a clip reaching left and up"
    );
    assert!(
        found(&clipped(rect(10.0, 10.0, 0.0, 10.0)), 10.0, 15.0).is_none(),
        "a clip with no width"
    );
}

/// A grid line with a token width and dashes.
fn grid_line() -> Command {
    Command::Segments {
        stroke: Stroke {
            color: Paint::Token(ColorToken::Grid),
            width: Length::Token(LengthToken::ThinLineWidth),
            dash: Dash::Token(DashToken::Crosshair),
        },
        segments: Vec::new(),
    }
}

/// Axis text in tokens, raised a step.
fn token_text() -> Command {
    Command::Text {
        origin: Point::new(0.0, 0.0),
        content: String::new(),
        size: Length::Token(LengthToken::TextXs),
        color: Paint::Raised(ColorToken::AxisText, 1),
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    }
}

/// Text with a font token and literal values for the other fields.
fn literal_text() -> Command {
    Command::Text {
        origin: Point::new(0.0, 0.0),
        content: String::new(),
        size: Length::Pixels(10.0),
        color: Paint::Color(Color::rgb(1, 2, 3)),
        font: FontToken::Ui.into(),
        weight: Weight::Number(700),
    }
}

#[test]
fn a_shadows_tokens_are_its_colour_offset_blur_and_radius() {
    let cases: [(Command, Vec<Token>, &str); 2] = [
        (
            Command::Shadow {
                rect: rect(0.0, 0.0, 1.0, 1.0),
                radius: LengthToken::LargeRadius.into(),
                color: ColorToken::Shadow.into(),
                offset: LengthToken::ShadowOffset.into(),
                blur: LengthToken::ShadowBlur.into(),
            },
            vec![
                ColorToken::Shadow.into(),
                LengthToken::ShadowOffset.into(),
                LengthToken::ShadowBlur.into(),
                LengthToken::LargeRadius.into(),
            ],
            "shadow: colour, offset, blur, radius",
        ),
        (
            Command::Shadow {
                rect: rect(0.0, 0.0, 1.0, 1.0),
                radius: Length::Pixels(4.0),
                color: Paint::Color(Color::rgb(0, 0, 0)),
                offset: LengthToken::ShadowOffset.into(),
                blur: Length::Pixels(8.0),
            },
            vec![LengthToken::ShadowOffset.into()],
            "shadow in pixels but its offset",
        ),
    ];
    for (command, expected, case) in cases {
        assert_eq!(tokens(&command), expected, "{case}");
    }
}

#[test]
fn a_shadow_covers_nothing_so_the_surface_over_it_is_found() {
    let shadow = Command::Shadow {
        rect: rect(10.0, 10.0, 20.0, 20.0),
        radius: Length::Pixels(0.0),
        color: ColorToken::Shadow.into(),
        offset: Length::Pixels(4.0),
        blur: Length::Pixels(8.0),
    };
    assert_eq!(found(core::slice::from_ref(&shadow), 20.0, 20.0), None);
    let under = fill(ColorToken::Background, vec![rect(0.0, 0.0, 100.0, 100.0)]);
    let commands = [under, shadow];
    assert_eq!(
        found(&commands, 20.0, 36.0).map(|(index, _)| index),
        Some(0)
    );
}

#[test]
fn tokens_list_colour_first_then_width_dash_and_text_tokens() {
    let cases: [(Command, Vec<Token>, &str); 6] = [
        (
            fill(ColorToken::Up, Vec::new()),
            vec![ColorToken::Up.into()],
            "fill",
        ),
        (
            Command::FillTriangles {
                color: Paint::Surface(9),
                triangles: Vec::new(),
            },
            vec![ColorToken::surface(Theme::TOP_STEP).into()],
            "surface, capped at the top step",
        ),
        (
            grid_line(),
            vec![
                ColorToken::Grid.into(),
                LengthToken::ThinLineWidth.into(),
                DashToken::Crosshair.into(),
            ],
            "stroke",
        ),
        (
            token_text(),
            vec![
                ColorToken::AxisText.into(),
                LengthToken::TextXs.into(),
                FontToken::Ui.into(),
                WeightToken::Text.into(),
            ],
            "text",
        ),
        (literal_text(), vec![FontToken::Ui.into()], "literal values"),
        (
            Command::StrokeRects {
                stroke: stroke(1.0),
                rects: Vec::new(),
            },
            vec![ColorToken::Line.into()],
            "pixel width and solid pattern",
        ),
    ];
    for (command, expected, case) in cases {
        assert_eq!(tokens(&command), expected, "{case}");
    }
    let clip = Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect: rect(0.0, 0.0, 1.0, 1.0),
        commands: vec![fill(ColorToken::Up, Vec::new())],
    };
    assert!(tokens(&clip).is_empty(), "a clip carries none");
}

#[test]
fn tokens_on_a_step_name_the_surface_that_many_steps_up() {
    let surface = |raise| Command::FillRects {
        color: Paint::Surface(raise),
        rects: Vec::new(),
    };
    let cases: [(u8, u8, ColorToken, &str); 4] = [
        (0, 0, ColorToken::Background, "step 0 is the background"),
        (1, 0, ColorToken::Surface1, "a panel on step 1"),
        (2, 1, ColorToken::Surface3, "raised one above step 2"),
        (
            3,
            9,
            ColorToken::surface(Theme::TOP_STEP),
            "capped at the top step",
        ),
    ];
    for (step, raise, expected, case) in cases {
        assert_eq!(
            tokens_on(&surface(raise), step),
            vec![Token::from(expected)],
            "{case}"
        );
    }
    assert_eq!(
        tokens_on(&grid_line(), 2),
        tokens(&grid_line()),
        "a token that isn't a surface is the same on every step"
    );
    assert_eq!(
        tokens_on(&surface(u8::MAX), u8::MAX),
        vec![Token::from(ColorToken::surface(Theme::TOP_STEP))],
        "a step and raise past u8 saturate"
    );
}

#[test]
fn rectangles_hold_their_edges_exactly() {
    let shapes = [
        (rect(10.0, 10.0, 20.0, 20.0), "positive size"),
        (rect(30.0, 30.0, -20.0, -20.0), "negative size"),
    ];
    let cases = [
        (10.0, 20.0, true, "on the left edge"),
        (30.0, 20.0, true, "on the right edge"),
        (20.0, 10.0, true, "on the top edge"),
        (20.0, 30.0, true, "on the bottom edge"),
        (9.99, 20.0, false, "just left"),
        (30.01, 20.0, false, "just right"),
        (20.0, 9.99, false, "just above"),
        (20.0, 30.01, false, "just below"),
        (-100.0, 20.0, false, "far left"),
        (20.0, -100.0, false, "far above"),
    ];
    for (shape, shape_case) in shapes {
        let commands = [fill(ColorToken::Up, vec![shape])];
        for (x, y, expected, case) in cases {
            let hit = found(&commands, x, y).is_some();
            assert_eq!(hit, expected, "{shape_case}: {case}");
        }
    }
}

#[test]
fn outlines_hold_the_inner_side_of_each_band_and_the_tolerance_on_each_side() {
    // A 20 by 20 rectangle from (10, 10), outlined 2 wide: the bands end at 12 and 28.
    let commands = [Command::StrokeRects {
        stroke: stroke(2.0),
        rects: vec![rect(10.0, 10.0, 20.0, 20.0)],
    }];
    let cases = [
        (28.0, 20.0, 0.0, true, "the right band's inner side"),
        (20.0, 12.0, 0.0, true, "the top band's inner side"),
        (20.0, 28.0, 0.0, true, "the bottom band's inner side"),
        (27.99, 20.0, 0.0, false, "just inside the right band"),
        (20.0, 12.01, 0.0, false, "just inside the top band"),
        (20.0, 27.99, 0.0, false, "just inside the bottom band"),
        (20.0, 9.5, 1.0, true, "above the edge, within the tolerance"),
        (20.0, 8.5, 1.0, false, "above the tolerance"),
        (8.5, 20.0, 1.0, false, "left of the tolerance"),
        (20.0, 31.5, 1.0, false, "below the tolerance"),
    ];
    for (x, y, tolerance, expected, case) in cases {
        let hit = found_within(&commands, x, y, tolerance).is_some();
        assert_eq!(hit, expected, "{case}");
    }
}

#[test]
fn triangles_hold_their_edges_whatever_their_size() {
    for scale in [1.0e-20_f32, 1.0, 3.0, 1.0e6] {
        let corner = |x: f32, y: f32| Point::new(x * scale, y * scale);
        let corners = [corner(0.0, 0.0), corner(4.0, 0.0), corner(0.0, 4.0)];
        let cases = [
            (2.0, 2.0, true, "on the long edge"),
            (2.0, 0.0, true, "on the bottom edge"),
            (1.0, 1.0, true, "inside"),
            (2.5, 2.5, false, "beyond the long edge"),
            (2.0, -0.5, false, "below the bottom edge"),
            (-0.5, 1.0, false, "left of the left edge"),
        ];
        for winding in [corners, [corners[0], corners[2], corners[1]]] {
            let commands = [Command::FillTriangles {
                color: Paint::Token(ColorToken::Up),
                triangles: vec![winding],
            }];
            for (x, y, expected, case) in cases {
                let hit = found(&commands, x * scale, y * scale).is_some();
                assert_eq!(hit, expected, "scale {scale}: {case}");
            }
        }
    }
}

#[test]
fn segments_with_an_end_that_is_not_finite_cover_nothing() {
    let ends = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    let points = [(10.0, 10.0), (30.0, 10.0), (20.0, 10.0), (20.0, 15.0)];
    for bad in ends {
        let cases = [
            [Point::new(bad, 10.0), Point::new(30.0, 10.0)],
            [Point::new(10.0, bad), Point::new(30.0, 10.0)],
            [Point::new(10.0, 10.0), Point::new(bad, 10.0)],
            [Point::new(10.0, 10.0), Point::new(30.0, bad)],
            [Point::new(bad, bad), Point::new(bad, bad)],
        ];
        for segment in cases {
            let commands = [Command::Segments {
                stroke: stroke(4.0),
                segments: vec![segment],
            }];
            for (x, y) in points {
                let hit = found(&commands, x, y);
                assert_eq!(hit, None, "{segment:?} at ({x}, {y})");
            }
        }
    }
}

#[test]
fn a_clip_whose_offset_is_not_finite_hides_what_it_holds() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for offset in [Point::new(bad, 0.0), Point::new(0.0, bad)] {
            let commands = [Command::Clip {
                offset,
                rect: rect(-1.0e30, -1.0e30, 2.0e30, 2.0e30),
                commands: vec![fill(
                    ColorToken::Up,
                    vec![rect(-1.0e30, -1.0e30, 2.0e30, 2.0e30)],
                )],
            }];
            assert_eq!(found(&commands, 5.0, 5.0), None, "{offset:?}");
        }
    }
}

#[test]
fn a_probe_shows_its_tolerance() {
    let theme = Theme::new(Mode::Dark);
    let probe = Probe {
        theme: &theme,
        measure: &HalfEm,
        tolerance: 2.5,
    };
    assert_eq!(format!("{probe:?}"), "Probe { tolerance: 2.5, .. }");
}
