use std::sync::LazyLock;

use achart_chart::testing::leaves;
use achart_draw::input::WheelDelta;
use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::{FontToken, LengthToken, Theme};
use achart_draw::{Command, Length, Paint, Point, Rect};
use achart_frontend_wgpu::TextMeasurer;
use achart_view::{ControlId, HitShape, Shape, Target};

use super::{ButtonKind, Laid, Panel, Row, Screen, Tone, scroll_by};
use crate::PhysicalSize;

/// The renderer's measurer, which shapes with the font the window draws with.
static MEASURER: LazyLock<TextMeasurer> =
    LazyLock::new(|| TextMeasurer::new().expect("the built-in font loads"));

/// Measures text as the window draws it, for the screens' tests.
pub(crate) fn measure() -> &'static TextMeasurer {
    &MEASURER
}

/// Measures every character as half its size wide, a line as tall as its size, with the
/// ascent three quarters of it, so a test can work out a layout by hand.
struct Halves;

impl Measure for Halves {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let width = run.size / 2.0;
        let mut boundaries = vec![Boundary { offset: 0, x: 0.0 }];
        let mut x = 0.0;
        for (offset, c) in run.content.char_indices() {
            x += width;
            boundaries.push(Boundary {
                offset: offset + c.len_utf8(),
                x,
            });
        }
        Metrics {
            advance: x,
            ascent: 0.75 * run.size,
            descent: 0.25 * run.size,
            boundaries,
        }
    }
}

/// The text of each Text command in `screen`, in order.
pub(crate) fn texts(screen: &Screen) -> Vec<&str> {
    leaves(&screen.commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Text { content, .. } => Some(content.as_str()),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

/// Whether every colour and line width in `screen` is a theme token, so a theme restyles all
/// of it. Text sizes are pixels, which the layout read from the theme's lengths when it
/// measured the text.
pub(crate) fn all_tokens(screen: &Screen) -> bool {
    leaves(&screen.commands)
        .into_iter()
        .all(|command| match command {
            Command::FillRects { color, .. } | Command::FillTriangles { color, .. } => {
                matches!(color, Paint::Token(_))
            }
            Command::Segments { stroke, .. }
            | Command::Polyline { stroke, .. }
            | Command::StrokeRects { stroke, .. } => {
                matches!(stroke.color, Paint::Token(_)) && matches!(stroke.width, Length::Token(_))
            }
            Command::Text { color, .. } => matches!(color, Paint::Token(_)),
            Command::Clip { .. } => true,
        })
}

/// The centre of control `id` on `screen`.
pub(crate) fn center_of(screen: &Screen, id: ControlId) -> Point {
    let shape = screen
        .controls
        .iter()
        .find(|shape| shape.target == Target::Control(id))
        .unwrap_or_else(|| panic!("no control {id:?}"));
    let Shape::Rect(rect) = shape.shape else {
        panic!("control {id:?} isn't a rectangle");
    };
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

/// Each line of text on `screen` that reaches outside its panel's column, measured with
/// `measure` as the window draws it, with its left and right edges.
pub(crate) fn outside_the_column(
    screen: &Screen,
    theme: &Theme,
    measure: &dyn Measure,
) -> Vec<(String, f32, f32)> {
    let Some(Command::FillRects { rects, .. }) = screen.commands.first() else {
        return vec![("no panel".into(), 0.0, 0.0)];
    };
    let Some(&frame) = rects.first() else {
        return vec![("no panel".into(), 0.0, 0.0)];
    };
    outside_the_column_of(&screen.commands, frame, theme, measure)
}

/// Each line of text in `commands`, wherever clips move it, that reaches outside the column
/// of a panel at `frame`.
pub(crate) fn outside_the_column_of(
    commands: &[Command],
    frame: Rect,
    theme: &Theme,
    measure: &dyn Measure,
) -> Vec<(String, f32, f32)> {
    let padding = theme.length(LengthToken::LargeSpace);
    let (left, right) = (frame.x + padding, frame.x + frame.width - padding);
    let mut outside = Vec::new();
    lines_of(commands, 0.0, &mut |content, x, size, weight| {
        let advance = measure
            .measure(&Run {
                content,
                size,
                font: FontToken::Ui.into(),
                weight,
            })
            .advance;
        if x < left - 0.01 || x + advance > right + 0.01 {
            outside.push((content.to_owned(), x, x + advance));
        }
    });
    outside
}

/// Calls `each` with each line of text in `commands`, its left edge where clips moved it by
/// `dx`, its size in pixels and its weight.
fn lines_of(
    commands: &[Command],
    dx: f32,
    each: &mut impl FnMut(&str, f32, f32, achart_draw::Weight),
) {
    for command in commands {
        match command {
            Command::Text {
                origin,
                content,
                size,
                weight,
                ..
            } => {
                let pixels = match size {
                    Length::Pixels(pixels) => *pixels,
                    Length::Token(token) => Theme::default().length(*token),
                };
                each(content, origin.x + dx, pixels, *weight);
            }
            Command::Clip {
                offset, commands, ..
            } => lines_of(commands, dx + offset.x, each),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. } => {}
        }
    }
}

fn size(width: u32, height: u32) -> PhysicalSize<u32> {
    PhysicalSize::new(width, height)
}

#[test]
fn a_control_is_hit_only_inside_it() {
    let rect = Rect {
        x: 10.0,
        y: 10.0,
        width: 20.0,
        height: 10.0,
    };
    let screen = Screen {
        controls: vec![HitShape {
            target: Target::Control(ControlId(7)),
            shape: Shape::Rect(rect),
        }],
        ..Screen::default()
    };
    let cases = [
        (Point::new(15.0, 15.0), Some(ControlId(7)), "inside"),
        (Point::new(10.0, 10.0), Some(ControlId(7)), "on the corner"),
        (Point::new(9.5, 15.0), None, "half a pixel left of it"),
        (Point::new(15.0, 20.5), None, "half a pixel below it"),
    ];
    for (point, hit, case) in cases {
        assert_eq!(screen.control_at(point), hit, "{case}");
    }
    let chart = Screen {
        controls: vec![HitShape {
            target: Target::Drawing(achart_core::DrawingId(1)),
            shape: Shape::Rect(rect),
        }],
        ..Screen::default()
    };
    assert_eq!(
        chart.control_at(Point::new(15.0, 15.0)),
        None,
        "a shape that isn't a control"
    );
}

#[test]
fn scrolling_stays_between_the_top_and_the_end() {
    let cases = [
        (
            0.0,
            WheelDelta::Lines { x: 0.0, y: -1.0 },
            100.0,
            40.0,
            true,
            "a notch down",
        ),
        (
            0.0,
            WheelDelta::Lines { x: 0.0, y: 1.0 },
            100.0,
            0.0,
            false,
            "up at the top",
        ),
        (
            90.0,
            WheelDelta::Pixels { x: 0.0, y: -30.0 },
            100.0,
            100.0,
            true,
            "past the end",
        ),
        (
            50.0,
            WheelDelta::Pixels { x: 0.0, y: 20.0 },
            100.0,
            30.0,
            true,
            "pixels up",
        ),
        (
            50.0,
            WheelDelta::Pixels { x: 9.0, y: 0.0 },
            100.0,
            50.0,
            false,
            "sideways",
        ),
        (
            0.0,
            WheelDelta::Lines { x: 0.0, y: -1.0 },
            -5.0,
            0.0,
            false,
            "nothing to scroll",
        ),
    ];
    for (start, delta, max, end, moved, case) in cases {
        let mut scroll = start;
        assert_eq!(scroll_by(&mut scroll, delta, max), moved, "{case} moved");
        assert!((scroll - end).abs() < 1e-6, "{case}: {scroll}");
    }
}

/// A row of `height` pixels that draws one rectangle, so a test sees whether it was drawn.
fn block(panel: &mut Panel<'_>, height: f32) {
    let commands = vec![Command::FillRects {
        color: Paint::Token(achart_draw::theme::ColorToken::Text),
        rects: vec![Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height,
        }],
    }];
    let top = panel.next;
    panel.next += height;
    panel.rows.push(Row {
        laid: Laid {
            commands,
            controls: Vec::new(),
            height,
            overflows: false,
        },
        top,
    });
}

/// How tall the column of `panel` is above a footer of `buttons`.
fn column_of(panel: &mut Panel<'_>, buttons: &[super::ButtonSpec<'_>]) -> f32 {
    let footer = panel.footer(buttons);
    let (_, bottom) = panel.edges(&footer);
    bottom - panel.top
}

/// How many of the blocks `screen` draws: the commands past the panel's fill and outline that
/// fill with `color.text`.
fn blocks(screen: &Screen) -> usize {
    screen
        .commands
        .iter()
        .filter(|command| {
            matches!(command, Command::FillRects { color, .. }
                if *color == Paint::Token(achart_draw::theme::ColorToken::Text))
        })
        .count()
}

#[test]
fn a_row_that_crosses_the_bottom_is_left_out() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    let mut panel = Panel::new(&theme, measure(), size(400, 200), 0.0);
    let row = column_of(&mut panel, &close) * 0.4;
    for _ in 0..3 {
        block(&mut panel, row);
    }
    let screen = panel.finish(&close);
    assert_eq!(blocks(&screen), 2, "the third row crosses the bottom");
    let mut scrolled = Panel::new(&theme, measure(), size(400, 200), 1.0);
    for _ in 0..3 {
        block(&mut scrolled, row);
    }
    assert_eq!(
        blocks(&scrolled.finish(&close)),
        1,
        "a pixel down, the first crosses the top"
    );
}

#[test]
fn rows_outside_the_column_are_left_out_and_a_note_says_so() {
    let theme = Theme::default();
    let draw = |scroll: f32| {
        let mut panel = Panel::new(&theme, measure(), size(400, 200), scroll);
        for line in 0..20 {
            panel.text(&format!("line {line}"), Tone::Normal);
        }
        panel.finish(&[(ControlId(1), "Close", ButtonKind::Primary)])
    };
    let top = draw(0.0);
    let shown = texts(&top);
    assert_eq!(shown.first(), Some(&"line 0"), "the first line");
    assert!(
        !shown.contains(&"line 19"),
        "the last line is below: {shown:?}"
    );
    assert!(shown.contains(&"More below: scroll down"), "the note");
    assert!(top.max_scroll > 0.0, "it can scroll");

    let end = draw(top.max_scroll);
    let shown = texts(&end);
    assert!(shown.contains(&"line 19"), "the last line: {shown:?}");
    assert!(!shown.contains(&"line 0"), "the first line is above");
    assert!(
        !shown.contains(&"More below: scroll down"),
        "no note at the end"
    );
    assert!(all_tokens(&end), "every colour is a token");
    assert_eq!(
        draw(top.max_scroll + 500.0),
        end,
        "a scroll past the end, after the window grew, shows the end"
    );
}

#[test]
fn a_short_column_doesnt_scroll_and_buttons_sit_left_to_right() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, measure(), size(800, 600), 0.0);
    panel.heading("Title");
    panel.toggle(ControlId(5), true, "A choice", "allowed");
    panel.detail("Under it");
    panel.gap();
    panel.buttons(&[(ControlId(6), "In the list", ButtonKind::Secondary)]);
    let screen = panel.finish(&[
        (ControlId(1), "First", ButtonKind::Secondary),
        (ControlId(2), "Second", ButtonKind::Primary),
    ]);
    assert!(screen.max_scroll.abs() < f32::EPSILON, "it fits");
    assert_eq!(
        texts(&screen),
        [
            "Title",
            "A choice",
            "allowed",
            "Under it",
            "In the list",
            "First",
            "Second"
        ],
        "every text"
    );
    let first = center_of(&screen, ControlId(1));
    let second = center_of(&screen, ControlId(2));
    assert!(first.x < second.x, "the last button is rightmost");
    assert!(
        (first.y - second.y).abs() < f32::EPSILON,
        "buttons share a row"
    );
    let toggle = center_of(&screen, ControlId(5));
    let in_list = center_of(&screen, ControlId(6));
    assert!(
        toggle.y < in_list.y && in_list.y < first.y,
        "rows go down in order"
    );
    assert_eq!(
        screen.control_at(toggle),
        Some(ControlId(5)),
        "the toggle is hit"
    );
    assert!(all_tokens(&screen), "every colour is a token");
}

const MESSAGE: &str = "Make the window larger to see this";

/// Whether `screen` is only the note that asks for a larger window, with nothing to click.
fn asks_for_a_larger_window(screen: &Screen) -> bool {
    texts(screen) == [MESSAGE] && screen.controls.is_empty() && screen.max_scroll == 0.0
}

#[test]
fn a_window_too_small_for_a_row_or_the_buttons_has_nothing_to_click() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    let mut tiny = Panel::new(&theme, measure(), size(10, 10), 0.0);
    tiny.text("hidden", Tone::Warning);
    assert!(
        asks_for_a_larger_window(&tiny.finish(&close)),
        "no room for a line"
    );

    // A toggle whose label wraps to more lines than the column holds, at any scroll.
    let label = "word ".repeat(200);
    let mut short = Panel::new(&theme, measure(), size(400, 300), 0.0);
    short.toggle(ControlId(2), true, &label, "allowed");
    assert!(
        asks_for_a_larger_window(&short.finish(&close)),
        "a toggle taller than the column"
    );

    let wide = [
        (ControlId(1), "Allow live orders", ButtonKind::Secondary),
        (ControlId(2), "Back", ButtonKind::Secondary),
        (ControlId(3), "Paper orders only", ButtonKind::Primary),
    ];
    let narrow = Panel::new(&theme, measure(), size(300, 600), 0.0);
    assert!(
        asks_for_a_larger_window(&narrow.finish(&wide)),
        "buttons wider than the panel"
    );
    let mut narrow = Panel::new(&theme, measure(), size(300, 600), 0.0);
    narrow.buttons(&wide);
    assert!(
        asks_for_a_larger_window(&narrow.finish(&close)),
        "a row of buttons wider than the column"
    );
    let roomy = Panel::new(&theme, measure(), size(800, 600), 0.0);
    assert_eq!(
        roomy.finish(&wide).controls.len(),
        3,
        "the same buttons fit"
    );
}

#[test]
fn a_row_or_buttons_exactly_as_large_as_the_column_fit() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    let mut exact = Panel::new(&theme, measure(), size(600, 400), 0.0);
    let column = column_of(&mut exact, &close);
    block(&mut exact, column);
    let exact = exact.finish_unscrolled(&close);
    assert_eq!(
        (exact.controls.len(), blocks(&exact)),
        (1, 1),
        "a row as tall as the column fills it without passing it"
    );
    let mut scrolled = Panel::new(&theme, measure(), size(600, 400), 0.0);
    block(&mut scrolled, column);
    assert_eq!(
        blocks(&scrolled.finish(&close)),
        1,
        "a row as tall as the column of a list"
    );
    let mut taller = Panel::new(&theme, measure(), size(600, 400), 0.0);
    block(&mut taller, column + 1.0);
    assert!(
        asks_for_a_larger_window(&taller.finish(&close)),
        "a pixel past the column"
    );

    // A window whose column is as wide as the Close button.
    let mut probe = Panel::new(&theme, measure(), size(600, 400), 0.0);
    let button = probe.lay(&super::button_row(&close).0, 600.0, &[ControlId(1)]);
    let width = button.controls.first().map_or(0.0, |(_, rect)| rect.width);
    let margins = 4.0 * theme.length(LengthToken::LargeSpace);
    let fitting = |extra: f32| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a window width of a few hundred pixels"
        )]
        let window = (width + margins + extra).ceil() as u32;
        Panel::new(&theme, measure(), size(window, 400), 0.0)
            .finish(&close)
            .controls
            .len()
    };
    assert_eq!(
        fitting(0.0),
        1,
        "a button as wide as the column, rounded up"
    );
    assert_eq!(fitting(-1.0), 0, "a pixel narrower");
}

#[test]
#[expect(clippy::float_cmp, reason = "the test needs the edge to the bit")]
fn a_control_overflows_only_past_the_slack() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    let tree = super::button_row(&close).0;
    let mut panel = Panel::new(&theme, &Halves, size(600, 400), 0.0);
    // The fake measurer gives whole pixels, so the button's right edge is exact.
    let wide = panel.lay(&tree, 600.0, &[ControlId(1)]);
    let button = wide
        .controls
        .first()
        .map_or(0.0, |(_, rect)| rect.x + rect.width);
    assert!(!wide.overflows, "a wide column");
    // The column `SLACK` narrower than the button, to the bit.
    let mut width = button - super::SLACK;
    while width + super::SLACK > button {
        width = width.next_down();
    }
    while width + super::SLACK < button {
        width = width.next_up();
    }
    assert_eq!(width + super::SLACK, button, "{width}");
    let at = |width: f32, panel: &mut Panel<'_>| {
        let laid = panel.lay(&tree, width, &[ControlId(1)]);
        let right = laid
            .controls
            .first()
            .map_or(0.0, |(_, rect)| rect.x + rect.width);
        assert_eq!(right, button, "the button keeps its width at {width}");
        laid.overflows
    };
    assert!(!at(width, &mut panel), "exactly the slack past the column");
    assert!(
        at(width.next_down(), &mut panel),
        "a bit more than the slack"
    );
}

#[test]
fn a_screen_that_doesnt_scroll_must_fit_whole() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    let fill = |panel: &mut Panel<'_>| {
        for _ in 0..20 {
            panel.text("a line", Tone::Normal);
        }
    };
    let mut scrolled = Panel::new(&theme, measure(), size(600, 300), 0.0);
    fill(&mut scrolled);
    let scrolled = scrolled.finish(&close);
    assert!(scrolled.max_scroll > 0.0, "the list scrolls");
    assert_eq!(scrolled.controls.len(), 1, "and keeps its button");

    let mut unscrolled = Panel::new(&theme, measure(), size(600, 300), 0.0);
    fill(&mut unscrolled);
    assert!(
        asks_for_a_larger_window(&unscrolled.finish_unscrolled(&close)),
        "a confirmation can't leave a line out"
    );
    let mut fits = Panel::new(&theme, measure(), size(600, 900), 0.0);
    fill(&mut fits);
    assert_eq!(
        fits.finish_unscrolled(&close).controls.len(),
        1,
        "one that fits"
    );
}

/// Each command of `screen` as a line of text: its kind, its token and its numbers to a tenth
/// of a pixel, so a test can list a whole layout.
fn layout(screen: &Screen) -> Vec<String> {
    let rect = |rect: &Rect| {
        format!(
            "{:.1} {:.1} {:.1} {:.1}",
            rect.x, rect.y, rect.width, rect.height
        )
    };
    let mut lines: Vec<String> = screen
        .commands
        .iter()
        .map(|command| match command {
            Command::FillRects { color, rects } => {
                let rects: Vec<String> = rects.iter().map(rect).collect();
                format!("fill {color:?} {}", rects.join(", "))
            }
            Command::Polyline { stroke, points } => {
                let points: Vec<String> = points
                    .iter()
                    .map(|point| format!("{:.1},{:.1}", point.x, point.y))
                    .collect();
                format!("line {:?} {}", stroke.color, points.join(" "))
            }
            Command::Text {
                origin,
                content,
                size,
                color,
                ..
            } => format!(
                "text {color:?} {size:?} {:.1},{:.1} {content}",
                origin.x, origin.y
            ),
            Command::StrokeRects { stroke, rects } => {
                let rects: Vec<String> = rects.iter().map(rect).collect();
                format!("stroke {:?} {}", stroke.color, rects.join(", "))
            }
            Command::FillTriangles { .. } | Command::Segments { .. } | Command::Clip { .. } => {
                "other".into()
            }
        })
        .collect();
    lines.extend(screen.controls.iter().map(|shape| match shape.shape {
        Shape::Rect(bounds) => format!("control {:?} {}", shape.target, rect(&bounds)),
        Shape::Disc { .. } | Shape::Segment(_) => "control of another shape".into(),
    }));
    lines
}

#[test]
fn a_panel_lays_out_rows_and_buttons_by_the_themes_lengths() {
    // With the default lengths and text half its size wide per character: 16 px margins and
    // padding, 8 px gaps, 12 px text on 12 px lines, so 6 px a character, and controls 20 px
    // tall with their label's baseline 13 px down. The column starts at (32, 32) and is 336
    // px wide, and the footer's buttons sit at y = 248. A wider focus ring, which the screens
    // don't draw, moves nothing.
    for ring in ["2", "5"] {
        let mut layer = achart_draw::theme::Layer::new("ring");
        let value = achart_draw::theme::Value::parse(ring).expect("a length");
        layer.set(LengthToken::FocusWidth, value);
        lays_out_by_the_lengths(&Theme::default().with(layer));
    }
}

fn lays_out_by_the_lengths(theme: &Theme) {
    let mut panel = Panel::new(theme, &Halves, size(400, 300), 0.0);
    panel.toggle(
        ControlId(5),
        true,
        // The box and its gap take 16 px, the state 42 and the gap before it 8, leaving 270
        // px, 45 characters, for the label: "de" goes on a second line.
        "abcdefghij abcdefghij abcdefghij abcdefghij de",
        "allowed",
    );
    panel.detail("Under it");
    panel.gap();
    panel.buttons(&[
        (ControlId(6), "Go", ButtonKind::Secondary),
        (ControlId(7), "Re", ButtonKind::Secondary),
    ]);
    panel.text("After", Tone::Warning);
    let screen = panel.finish(&[
        (ControlId(1), "No", ButtonKind::Secondary),
        (ControlId(2), "Yes", ButtonKind::Primary),
    ]);
    let text = |color: &str, x: &str, y: &str, content: &str| {
        format!("text Token({color}) Pixels(12.0) {x},{y} {content}")
    };
    let outline = |x0: &str, y0: &str, x1: &str, y1: &str| {
        format!("line Token(Border) {x0},{y0} {x1},{y0} {x1},{y1} {x0},{y1} {x0},{y0}")
    };
    let expected = [
        "fill Token(Surface1) 16.0 16.0 368.0 268.0".to_owned(),
        outline("16.0", "16.0", "384.0", "284.0"),
        // The toggle: a ticked box, its label on two lines, and its state at the right.
        "fill Token(Accent) 32.0 32.0 12.0 12.0".to_owned(),
        "line Token(OnAccent) 35.0,38.0 37.0,40.2 41.0,35.8".to_owned(),
        text(
            "Text",
            "48.0",
            "41.0",
            "abcdefghij abcdefghij abcdefghij abcdefghij",
        ),
        text("Text", "48.0", "53.0", "de"),
        text("TextMuted", "326.0", "47.0", "allowed"),
        // The detail, in line with the label.
        text("TextMuted", "48.0", "65.0", "Under it"),
        // A gap, then a row of buttons in the column.
        "stroke Token(Border) 32.0 76.0 28.0 20.0".to_owned(),
        text("Text", "40.0", "89.0", "Go"),
        "stroke Token(Border) 68.0 76.0 28.0 20.0".to_owned(),
        text("Text", "76.0", "89.0", "Re"),
        text("DownText", "32.0", "105.0", "After"),
        // The footer's buttons, right-aligned.
        "stroke Token(Border) 298.0 248.0 28.0 20.0".to_owned(),
        text("Text", "306.0", "261.0", "No"),
        "fill Token(Accent) 334.0 248.0 34.0 20.0".to_owned(),
        text("OnAccent", "342.0", "261.0", "Yes"),
        "control Control(ControlId(5)) 32.0 32.0 278.0 24.0".to_owned(),
        "control Control(ControlId(6)) 32.0 76.0 28.0 20.0".to_owned(),
        "control Control(ControlId(7)) 68.0 76.0 28.0 20.0".to_owned(),
        "control Control(ControlId(1)) 298.0 248.0 28.0 20.0".to_owned(),
        "control Control(ControlId(2)) 334.0 248.0 34.0 20.0".to_owned(),
    ];
    assert_eq!(layout(&screen), expected);
    assert!(screen.max_scroll.abs() < f32::EPSILON, "it fits");
}

#[test]
fn the_column_ends_a_padding_above_the_footer() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    // In a window 300 px tall the panel runs from 16 to 284, its column from 32, and its
    // buttons, 20 px tall, from 248, a padding of 16 above the bottom.
    let mut panel = Panel::new(&theme, &Halves, size(400, 300), 0.0);
    assert!((column_of(&mut panel, &close) - 200.0).abs() < 1e-4);
    // Buttons that start where the column would leave it no room, and a window a pixel
    // shorter, whose buttons start above it.
    let only_buttons = |height| {
        Panel::new(&theme, &Halves, size(400, height), 0.0)
            .finish(&close)
            .controls
            .len()
    };
    assert_eq!(only_buttons(84), 1, "the buttons at the column's top");
    assert_eq!(only_buttons(83), 0, "the buttons above it");
}

#[test]
fn the_note_sits_beside_the_buttons_or_above_them() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    // The note is 23 characters, 138 px, and the button 46 px with 8 px before it.
    let footer = |column: u32| {
        let mut panel = Panel::new(&theme, &Halves, size(column + 64, 400), 0.0);
        panel.footer(&close).height
    };
    assert!((footer(192) - 20.0).abs() < 1e-4, "beside, on one line");
    assert!(
        (footer(191) - (12.0 + 4.0 + 20.0)).abs() < 1e-4,
        "a pixel narrower, a line above"
    );
}

#[test]
fn a_toggle_that_is_off_has_an_empty_box() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, measure(), size(400, 300), 0.0);
    panel.toggle(ControlId(5), false, "Off", "refused");
    let lines = layout(&panel.finish(&[]));
    assert!(
        !lines
            .iter()
            .any(|line| line.starts_with("fill Token(Accent)")),
        "{lines:?}"
    );
}

#[test]
fn long_words_and_other_scripts_stay_inside_the_column() {
    let theme = Theme::default();
    let host = format!("{}.example.com:8443", "feed-".repeat(40));
    let id = "com.example.a-plugin-with-a-name-as-long-as-any-id-may-be-xyz";
    let mut panel = Panel::new(&theme, measure(), size(500, 900), 0.0);
    panel.heading(&format!("Install {id} 10.20.30-rc.1+build.5?"));
    panel.toggle(
        ControlId(5),
        true,
        &format!("Send and receive data with {host}"),
        "allowed",
    );
    panel.detail(&host);
    panel.toggle(
        ControlId(6),
        true,
        "Получать котировки и отправлять бумажные ордера через брокера",
        "allowed",
    );
    panel.detail("Λαμβάνει τιμές από τον διακομιστή του χρηματιστηρίου κάθε δευτερόλεπτο");
    panel.text(
        "東京証券取引所の相場を受け取り、注文を紙の取引として送ります。",
        Tone::Warning,
    );
    let screen = panel.finish(&[
        (ControlId(1), "Don't install", ButtonKind::Secondary),
        (ControlId(2), "Install", ButtonKind::Primary),
    ]);
    assert_eq!(
        screen.controls.len(),
        4,
        "everything fits: {:?}",
        texts(&screen)
    );
    assert_eq!(
        outside_the_column(&screen, &theme, measure()),
        [],
        "no line reaches past the column"
    );
    let shown = texts(&screen).concat();
    for word in ["feed-feed", "котировки", "χρηματιστηρίου", "東京"] {
        assert!(shown.contains(word), "{word} is shown");
    }
}

#[test]
fn the_estimate_wraps_too_when_the_font_doesnt_load() {
    let theme = Theme::default();
    let estimate = crate::host::Estimate;
    let mut panel = Panel::new(&theme, &estimate, size(400, 600), 0.0);
    panel.detail(&"abcdefghij".repeat(20));
    let screen = panel.finish(&[(ControlId(1), "Close", ButtonKind::Primary)]);
    assert_eq!(outside_the_column(&screen, &theme, &estimate), []);
    assert!(texts(&screen).len() > 3, "{:?}", texts(&screen));
}
