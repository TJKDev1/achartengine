use achart_chart::testing::leaves;
use achart_draw::input::WheelDelta;
use achart_draw::theme::Theme;
use achart_draw::{Command, Paint, Point};
use achart_view::{ControlId, HitShape, Shape, Target};

use super::{ButtonKind, Panel, Screen, Tone, button_width, chars_that_fit, scroll_by, wrap};
use crate::PhysicalSize;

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

/// Whether every colour and length in `screen` is a theme token, so a theme restyles all of it.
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
                matches!(stroke.color, Paint::Token(_))
                    && matches!(stroke.width, achart_draw::Length::Token(_))
            }
            Command::Text { size, color, .. } => {
                matches!(color, Paint::Token(_)) && matches!(size, achart_draw::Length::Token(_))
            }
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

fn size(width: u32, height: u32) -> PhysicalSize<u32> {
    PhysicalSize::new(width, height)
}

#[test]
fn text_wraps_at_spaces_and_splits_long_words() {
    let cases = [
        ("", 5, vec![""], "nothing"),
        ("one two", 7, vec!["one two"], "fits exactly"),
        ("one two", 6, vec!["one", "two"], "one past"),
        ("one two three", 9, vec!["one two", "three"], "two lines"),
        ("abcdefgh", 3, vec!["abc", "def", "gh"], "a long word"),
        (
            "ab abcdef",
            4,
            vec!["ab", "abcd", "ef"],
            "a long word after a short one",
        ),
        ("é é é", 3, vec!["é é", "é"], "characters, not bytes"),
        ("ab", 0, vec!["a", "b"], "at least one character a line"),
    ];
    for (text, chars, lines, case) in cases {
        assert_eq!(wrap(text, chars), lines, "{case}");
    }
}

#[test]
fn a_control_is_hit_only_inside_it() {
    let rect = achart_draw::Rect {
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

#[test]
fn a_row_that_crosses_the_bottom_is_left_out() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, size(400, 200), 0.0);
    let row = (panel.bottom - panel.top) * 0.4;
    assert_eq!(panel.place(row), Some(panel.top), "the first row");
    assert!(panel.place(row).is_some(), "the second row fits");
    assert_eq!(panel.place(row), None, "the third row crosses the bottom");
}

#[test]
fn rows_outside_the_column_are_left_out_and_a_note_says_so() {
    let theme = Theme::default();
    let draw = |scroll: f32| {
        let mut panel = Panel::new(&theme, size(400, 200), scroll);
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
    assert!(all_tokens(&end), "every colour and size is a token");
}

#[test]
fn a_short_column_doesnt_scroll_and_buttons_sit_left_to_right() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, size(800, 600), 0.0);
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
    assert!(all_tokens(&screen), "every colour and size is a token");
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
    let mut tiny = Panel::new(&theme, size(10, 10), 0.0);
    tiny.text("hidden", Tone::Warning);
    assert!(
        asks_for_a_larger_window(&tiny.finish(&close)),
        "no room for a line"
    );

    // A toggle whose label wraps to more lines than the column holds, at any scroll.
    let label = "word ".repeat(200);
    let mut short = Panel::new(&theme, size(400, 300), 0.0);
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
    let narrow = Panel::new(&theme, size(400, 600), 0.0);
    assert!(
        asks_for_a_larger_window(&narrow.finish(&wide)),
        "buttons wider than the panel"
    );
    let mut narrow = Panel::new(&theme, size(400, 600), 0.0);
    narrow.buttons(&wide);
    assert!(
        asks_for_a_larger_window(&narrow.finish(&close)),
        "a row of buttons wider than the column"
    );
    let roomy = Panel::new(&theme, size(800, 600), 0.0);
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
    let mut exact = Panel::new(&theme, size(600, 400), 0.0);
    let column = exact.bottom - exact.top;
    assert!(exact.place(column).is_some(), "a row as tall as the column");
    assert_eq!(
        exact.finish_unscrolled(&close).controls.len(),
        1,
        "fills the column without passing it"
    );
    // Taller than the column by a pixel, but not as tall as its top and bottom added.
    let mut taller = Panel::new(&theme, size(600, 400), 0.0);
    let _hidden = taller.place(column + 1.0);
    assert!(
        asks_for_a_larger_window(&taller.finish(&close)),
        "a pixel past the column"
    );
    let mut buttons = Panel::new(&theme, size(600, 400), 0.0);
    buttons.width = button_width(&theme, "Close");
    assert_eq!(
        buttons.finish(&close).controls.len(),
        1,
        "a button as wide as the column"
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
    let mut scrolled = Panel::new(&theme, size(600, 300), 0.0);
    fill(&mut scrolled);
    let scrolled = scrolled.finish(&close);
    assert!(scrolled.max_scroll > 0.0, "the list scrolls");
    assert_eq!(scrolled.controls.len(), 1, "and keeps its button");

    let mut unscrolled = Panel::new(&theme, size(600, 300), 0.0);
    fill(&mut unscrolled);
    assert!(
        asks_for_a_larger_window(&unscrolled.finish_unscrolled(&close)),
        "a confirmation can't leave a line out"
    );
    let mut fits = Panel::new(&theme, size(600, 900), 0.0);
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
    let rect = |rect: &achart_draw::Rect| {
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
            Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::StrokeRects { .. }
            | Command::Clip { .. } => "other".into(),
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
    // With the default lengths: 16 px margins and padding, 8 px gaps, 12 px text on 18 px
    // lines, and characters 7.2 px wide. The column starts at (32, 32) and is 336 px wide, and
    // the footer's buttons sit at y = 242.
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, size(400, 300), 0.0);
    panel.toggle(
        ControlId(5),
        true,
        // 36 characters fit beside the state, so "de" goes on a second line.
        "abcdefghij abcdefghij abcdefghij abc de",
        "allowed",
    );
    panel.detail("Under it");
    panel.gap();
    panel.buttons(&[
        (ControlId(6), "Go", ButtonKind::Secondary),
        (ControlId(7), "Re", ButtonKind::Secondary),
    ]);
    panel.text("After", Tone::Normal);
    let screen = panel.finish(&[
        (ControlId(1), "No", ButtonKind::Secondary),
        (ControlId(2), "Yes", ButtonKind::Primary),
    ]);
    let text = |color: &str, x: &str, y: &str, content: &str| {
        format!("text Token({color}) Token(TextMd) {x},{y} {content}")
    };
    let outline = |x0: &str, y0: &str, x1: &str, y1: &str| {
        format!("line Token(Border) {x0},{y0} {x1},{y0} {x1},{y1} {x0},{y1} {x0},{y0}")
    };
    let expected = [
        "fill Token(Surface1) 16.0 16.0 368.0 268.0".to_owned(),
        outline("16.0", "16.0", "384.0", "284.0"),
        // The toggle: a filled box, its label on two lines, and its state at the right.
        "fill Token(Accent) 32.0 35.0 12.0 12.0".to_owned(),
        outline("32.0", "35.0", "44.0", "47.0"),
        text(
            "Text",
            "52.0",
            "44.0",
            "abcdefghij abcdefghij abcdefghij abc",
        ),
        text("Text", "52.0", "62.0", "de"),
        text("TextMuted", "317.6", "44.0", "allowed"),
        // The detail, indented under it.
        text("TextMuted", "52.0", "80.0", "Under it"),
        // A gap, then a row of buttons in the column, and a line under it.
        "fill Token(Surface1) 32.0 102.0 30.4 26.0".to_owned(),
        outline("32.0", "102.0", "62.4", "128.0"),
        text("Text", "40.0", "118.0", "Go"),
        "fill Token(Surface1) 70.4 102.0 30.4 26.0".to_owned(),
        outline("70.4", "102.0", "100.8", "128.0"),
        text("Text", "78.4", "118.0", "Re"),
        text("Text", "32.0", "140.0", "After"),
        // The footer's buttons, right-aligned.
        "fill Token(Surface1) 292.0 242.0 30.4 26.0".to_owned(),
        outline("292.0", "242.0", "322.4", "268.0"),
        text("Text", "300.0", "258.0", "No"),
        "fill Token(Accent) 330.4 242.0 37.6 26.0".to_owned(),
        outline("330.4", "242.0", "368.0", "268.0"),
        text("OnAccent", "338.4", "258.0", "Yes"),
        "control Control(ControlId(5)) 32.0 32.0 336.0 36.0".to_owned(),
        "control Control(ControlId(6)) 32.0 102.0 30.4 26.0".to_owned(),
        "control Control(ControlId(7)) 70.4 102.0 30.4 26.0".to_owned(),
        "control Control(ControlId(1)) 292.0 242.0 30.4 26.0".to_owned(),
        "control Control(ControlId(2)) 330.4 242.0 37.6 26.0".to_owned(),
    ];
    assert_eq!(layout(&screen), expected);
    assert!(screen.max_scroll.abs() < f32::EPSILON, "it fits");
}

#[test]
fn a_toggle_that_is_off_has_an_empty_box() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, size(400, 300), 0.0);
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
fn characters_that_fit_round_down() {
    let cases = [
        (73.0, 12.0, 10, "ten and a bit"),
        (71.0, 12.0, 9, "just under ten"),
        (-5.0, 12.0, 0, "a negative width"),
        (f32::NAN, 12.0, 0, "no width"),
        (100.0, 0.0, 1, "a font of no size"),
    ];
    for (width, size, chars, case) in cases {
        assert_eq!(chars_that_fit(width, size), chars, "{case}");
    }
}
