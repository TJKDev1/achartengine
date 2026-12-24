use std::sync::LazyLock;

use achart_chart::testing::leaves;
use achart_draw::input::WheelDelta;
use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Mode, Theme};
use achart_draw::{Color, Command, Length, Paint, Point, Rect};
use achart_frontend_wgpu::TextMeasurer;
use achart_view::{ControlId, HitShape, Shape, Target};

use super::super::mark::TrustMark;
use super::{ButtonKind, Laid, MORE_BELOW, Panel, Row, Screen, Tone, button_row, scroll_by};
use crate::LogicalSize;

/// The renderer's measurer, which shapes with the font the window draws with.
static MEASURER: LazyLock<TextMeasurer> =
    LazyLock::new(|| TextMeasurer::new().expect("the built-in font loads"));

/// Measures text as the window draws it, for the screens' tests.
pub(crate) fn measure() -> &'static TextMeasurer {
    &MEASURER
}

/// Measures every character as half its size wide, a line as tall as its size, with the
/// ascent three quarters of it, so a test can work out a layout by hand.
pub(crate) struct Halves;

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
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

/// `token` as a finished screen draws it, on the step of its panel.
pub(crate) const fn on_panel(token: ColorToken) -> Paint {
    Paint::Raised(token, Theme::RAISED_STEP)
}

/// Whether every colour and line width in `screen` is a theme token, so a theme restyles all
/// of it. Text sizes are pixels, which the layout read from the theme's lengths when it
/// measured the text.
pub(crate) fn all_tokens(screen: &Screen) -> bool {
    leaves(&screen.commands)
        .into_iter()
        .all(|command| match command {
            Command::FillRects { color, .. }
            | Command::FillTriangles { color, .. }
            | Command::Text { color, .. }
            | Command::Shadow { color, .. } => {
                matches!(color, Paint::Raised(..) | Paint::Surface(_))
            }
            Command::Segments { stroke, .. }
            | Command::Polyline { stroke, .. }
            | Command::StrokeRects { stroke, .. } => {
                matches!(stroke.color, Paint::Raised(..))
                    && matches!(stroke.width, Length::Token(_))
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

/// Each line of text on `screen` that reaches outside its panel's column, measured with
/// `measure` as the window draws it, with its left and right edges.
pub(crate) fn outside_the_column(
    screen: &Screen,
    theme: &Theme,
    measure: &dyn Measure,
) -> Vec<(String, f32, f32)> {
    let large = theme.length(LengthToken::LargeSpace);
    let medium = theme.length(LengthToken::MediumSpace);
    let Some(Command::Shadow { rect: frame, .. }) = screen.commands.first() else {
        return vec![("no panel".into(), 0.0, 0.0)];
    };
    // A card parts its title and footer with lines, and has less space around its column.
    let is_card = screen.commands.iter().any(|command| {
        matches!(
            command,
            Command::FillRects {
                color: Paint::Raised(ColorToken::Divider, _),
                ..
            }
        )
    });
    let (left, right) = if is_card {
        (medium + theme.length(LengthToken::SmallSpace), medium)
    } else {
        (large, large)
    };
    // The panel whose padding gives this column.
    let around = Rect {
        x: frame.x + left - large,
        width: frame.width - left - right + 2.0 * large,
        ..*frame
    };
    outside_the_column_of(&screen.commands, around, theme, measure)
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
            | Command::StrokeRects { .. }
            | Command::Shadow { .. } => {}
        }
    }
}

/// Adds a row of `buttons` to the column, from its left edge.
fn add_buttons(panel: &mut Panel<'_>, buttons: &[super::ButtonSpec<'_>]) {
    let (tree, ids) = button_row(buttons, panel.enabled);
    panel.custom_row(&tree, &ids);
}

fn size(width: u32, height: u32) -> LogicalSize<u32> {
    LogicalSize::new(width, height)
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
pub(crate) fn block(panel: &mut Panel<'_>, height: f32) {
    let commands = vec![Command::FillRects {
        color: Paint::Token(ColorToken::Text),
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
        left: 0.0,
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
    let bottom = panel.edges(&footer).bottom;
    bottom - panel.top
}

/// How many of the blocks `screen` draws: the commands past the panel's fill and outline that
/// fill with `color.text`.
pub(crate) fn blocks(screen: &Screen) -> usize {
    screen
        .commands
        .iter()
        .filter(|command| {
            matches!(command, Command::FillRects { color, .. }
                if *color == on_panel(ColorToken::Text))
        })
        .count()
}

/// The smallest rectangle around `points`.
pub(crate) fn bounds(points: impl Iterator<Item = Point>) -> Rect {
    let (mut low, mut high) = (Point::new(f32::MAX, f32::MAX), Point::new(0.0, 0.0));
    for point in points {
        low = Point::new(low.x.min(point.x), low.y.min(point.y));
        high = Point::new(high.x.max(point.x), high.y.max(point.y));
    }
    Rect {
        x: low.x,
        y: low.y,
        width: high.x - low.x,
        height: high.y - low.y,
    }
}

/// The badge fill rectangle matching `color` in `commands`, if any.
fn find_badge_rect(commands: &[&Command], color: Color) -> Option<Rect> {
    commands.iter().find_map(|command| match command {
        Command::FillRects {
            color: paint,
            rects,
        } if *paint == Paint::Color(color) => rects.first().copied(),
        // A card's badge has rounded corners.
        Command::FillTriangles {
            color: paint,
            triangles,
        } if *paint == Paint::Color(color) => Some(bounds(triangles.iter().flatten().copied())),
        Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Text { .. }
        | Command::Shadow { .. }
        | Command::Clip { .. } => None,
    })
}

/// The symbol text's origin and ink colour in `commands`, if any.
fn find_symbol_text(commands: &[&Command], symbol: &str) -> Option<(Point, Color)> {
    commands.iter().find_map(|command| match command {
        Command::Text {
            origin,
            content,
            color: Paint::Color(color),
            ..
        } if content == symbol => Some((*origin, *color)),
        Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Text { .. }
        | Command::Shadow { .. }
        | Command::Clip { .. } => None,
    })
}

/// Checks that `screen` draws `mark`'s badge with its fill colour, border stroke, and symbol
/// text in an ink that meets WCAG AA (4.5:1) against the badge fill, while `color.border`
/// meets WCAG 3:1 against the panel in `theme`.
pub(crate) fn assert_draws_trust_mark(
    screen: &Screen,
    mark: &TrustMark,
    theme: &Theme,
    case: &str,
) {
    let leaves = leaves(&screen.commands);
    let badge_rect = find_badge_rect(&leaves, mark.color())
        .unwrap_or_else(|| panic!("{case}: missing trust mark fill in {:?}", mark.color()));
    assert!(
        badge_rect.width > 0.0 && badge_rect.height > 0.0,
        "{case}: badge has non-empty area: {badge_rect:?}"
    );
    let border = Paint::Raised(ColorToken::Border, Theme::RAISED_STEP);
    let has_border = leaves.iter().any(|command| {
        matches!(
            command,
            Command::StrokeRects { stroke, rects }
                if stroke.color == border
                    && stroke.width == Length::Token(LengthToken::ThinLineWidth)
                    && rects.contains(&badge_rect)
        ) || matches!(
            command,
            Command::Polyline { stroke, points }
                if stroke.color == border
                    && bounds(points.iter().copied()) == badge_rect
        )
    });
    assert!(has_border, "{case}: missing border outline around badge");
    let (origin, ink) = find_symbol_text(&leaves, mark.symbol())
        .unwrap_or_else(|| panic!("{case}: missing symbol `{}` text command", mark.symbol()));
    assert!(
        origin.x >= badge_rect.x - 0.01
            && origin.x <= badge_rect.x + badge_rect.width + 0.01
            && origin.y >= badge_rect.y - 0.01
            && origin.y <= badge_rect.y + badge_rect.height + 0.01,
        "{case}: symbol origin {origin:?} lies inside {badge_rect:?}"
    );
    assert_eq!(ink, mark.ink(theme), "{case}: ink matches TrustMark::ink");
    let text_contrast = ink.contrast(mark.color());
    assert!(
        text_contrast >= 4.5,
        "{case}: symbol contrast {text_contrast} < 4.5"
    );
    let border_contrast = theme
        .paint(border, Theme::BACKGROUND_STEP)
        .contrast(theme.color(ColorToken::surface(Theme::RAISED_STEP)));
    assert!(
        border_contrast >= 3.0,
        "{case}: badge border contrast against the panel {border_contrast} < 3.0"
    );
}

#[test]
fn a_row_that_crosses_the_bottom_is_left_out() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    let mut panel = Panel::new(&theme, measure(), size(400, 200), 0.0, None);
    let row = column_of(&mut panel, &close) * 0.4;
    for _ in 0..3 {
        block(&mut panel, row);
    }
    let screen = panel.finish(&close);
    assert_eq!(blocks(&screen), 2, "the third row crosses the bottom");
    let mut scrolled = Panel::new(&theme, measure(), size(400, 200), 1.0, None);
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
        let mut panel = Panel::new(&theme, measure(), size(400, 200), scroll, None);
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
    let mut panel = Panel::new(&theme, measure(), size(800, 600), 0.0, None);
    panel.heading("Title");
    panel.toggle(ControlId(5), true, "A choice", "allowed");
    panel.detail("Under it");
    panel.gap();
    add_buttons(
        &mut panel,
        &[(ControlId(6), "In the list", ButtonKind::Secondary)],
    );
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
    let mut tiny = Panel::new(&theme, measure(), size(10, 10), 0.0, None);
    tiny.text("hidden", Tone::Warning);
    assert!(
        asks_for_a_larger_window(&tiny.finish(&close)),
        "no room for a line"
    );

    // A toggle whose label wraps to more lines than the column holds, at any scroll.
    let label = "word ".repeat(200);
    let mut short = Panel::new(&theme, measure(), size(400, 300), 0.0, None);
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
    let narrow = Panel::new(&theme, measure(), size(300, 600), 0.0, None);
    assert!(
        asks_for_a_larger_window(&narrow.finish(&wide)),
        "buttons wider than the panel"
    );
    let mut narrow = Panel::new(&theme, measure(), size(300, 600), 0.0, None);
    add_buttons(&mut narrow, &wide);
    assert!(
        asks_for_a_larger_window(&narrow.finish(&close)),
        "a row of buttons wider than the column"
    );
    let roomy = Panel::new(&theme, measure(), size(800, 600), 0.0, None);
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
    let mut exact = Panel::new(&theme, measure(), size(600, 400), 0.0, None);
    let column = column_of(&mut exact, &close);
    block(&mut exact, column);
    let exact = exact.finish_unscrolled(&close);
    assert_eq!(
        (exact.controls.len(), blocks(&exact)),
        (1, 1),
        "a row as tall as the column fills it without passing it"
    );
    let mut scrolled = Panel::new(&theme, measure(), size(600, 400), 0.0, None);
    block(&mut scrolled, column);
    assert_eq!(
        blocks(&scrolled.finish(&close)),
        1,
        "a row as tall as the column of a list"
    );
    let mut taller = Panel::new(&theme, measure(), size(600, 400), 0.0, None);
    block(&mut taller, column + 1.0);
    assert!(
        asks_for_a_larger_window(&taller.finish(&close)),
        "a pixel past the column"
    );

    // A window whose column is as wide as the Close button.
    let mut probe = Panel::new(&theme, measure(), size(600, 400), 0.0, None);
    let button = probe.lay(&button_row(&close, true).0, 600.0, &[ControlId(1)]);
    let width = button.controls.first().map_or(0.0, |(_, rect)| rect.width);
    let margins = 4.0 * theme.length(LengthToken::LargeSpace);
    let fitting = |extra: f32| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a window width of a few hundred pixels"
        )]
        let window = (width + margins + extra).ceil() as u32;
        Panel::new(&theme, measure(), size(window, 400), 0.0, None)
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
    let tree = button_row(&close, true).0;
    let mut panel = Panel::new(&theme, &Halves, size(600, 400), 0.0, None);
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
    let mut scrolled = Panel::new(&theme, measure(), size(600, 300), 0.0, None);
    fill(&mut scrolled);
    let scrolled = scrolled.finish(&close);
    assert!(scrolled.max_scroll > 0.0, "the list scrolls");
    assert_eq!(scrolled.controls.len(), 1, "and keeps its button");

    let mut unscrolled = Panel::new(&theme, measure(), size(600, 300), 0.0, None);
    fill(&mut unscrolled);
    assert!(
        asks_for_a_larger_window(&unscrolled.finish_unscrolled(&close)),
        "a confirmation can't leave a line out"
    );
    let mut fits = Panel::new(&theme, measure(), size(600, 900), 0.0, None);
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
            Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Shadow { .. }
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
    // With the default lengths and text half its size wide per character: 16 px margins and
    // padding, 8 px gaps, 12 px text on 12 px lines, so 6 px a character, and controls 20 px
    // tall with their label's baseline 13 px down. The column starts at (32, 32) and is 336
    // px wide, and the footer's buttons sit at y = 248. A wider focus ring, which the screens
    // don't draw, moves nothing. Square corners make each control one plain rectangle.
    for ring in ["2", "5"] {
        let mut layer = achart_draw::theme::Layer::new("ring");
        let value = achart_draw::theme::Value::parse(ring).expect("a length");
        layer.set(LengthToken::FocusWidth, value);
        let square = achart_draw::theme::Value::parse("0").expect("a length");
        layer.set(LengthToken::SmallRadius, square.clone());
        layer.set(LengthToken::LargeRadius, square);
        lays_out_by_the_lengths(&Theme::default().with(layer));
    }
}

fn lays_out_by_the_lengths(theme: &Theme) {
    let mut panel = Panel::new(theme, &Halves, size(400, 300), 0.0, None);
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
    add_buttons(
        &mut panel,
        &[
            (ControlId(6), "Go", ButtonKind::Secondary),
            (ControlId(7), "Re", ButtonKind::Secondary),
        ],
    );
    panel.text("After", Tone::Warning);
    let screen = panel.finish(&[
        (ControlId(1), "No", ButtonKind::Secondary),
        (ControlId(2), "Yes", ButtonKind::Primary),
    ]);
    let text = |color: &str, x: &str, y: &str, content: &str| {
        format!("text Raised({color}, 2) Pixels(12.0) {x},{y} {content}")
    };
    let expected = [
        // The panel's shadow, its surface and its edge.
        "other".to_owned(),
        "fill Surface(2) 16.0 16.0 368.0 268.0".to_owned(),
        "stroke Raised(Divider, 2) 16.0 16.0 368.0 268.0".to_owned(),
        // The toggle: a ticked box, its label on two lines, and its state at the right.
        "fill Raised(Accent, 2) 32.0 32.0 12.0 12.0".to_owned(),
        "line Raised(OnAccent, 2) 35.0,38.0 37.0,40.2 41.0,35.8".to_owned(),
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
        "stroke Raised(Border, 2) 32.0 76.0 28.0 28.0".to_owned(),
        text("Text", "40.0", "93.0", "Go"),
        "stroke Raised(Border, 2) 68.0 76.0 28.0 28.0".to_owned(),
        text("Text", "76.0", "93.0", "Re"),
        text("DownText", "32.0", "113.0", "After"),
        // The footer's buttons, right-aligned.
        "stroke Raised(Border, 2) 298.0 240.0 28.0 28.0".to_owned(),
        text("Text", "306.0", "257.0", "No"),
        "fill Raised(Accent, 2) 334.0 240.0 34.0 28.0".to_owned(),
        text("OnAccent", "342.0", "257.0", "Yes"),
        "control Control(ControlId(5)) 32.0 32.0 278.0 24.0".to_owned(),
        "control Control(ControlId(6)) 32.0 76.0 28.0 28.0".to_owned(),
        "control Control(ControlId(7)) 68.0 76.0 28.0 28.0".to_owned(),
        "control Control(ControlId(1)) 298.0 240.0 28.0 28.0".to_owned(),
        "control Control(ControlId(2)) 334.0 240.0 34.0 28.0".to_owned(),
    ];
    assert_eq!(layout(&screen), expected);
    assert!(screen.max_scroll.abs() < f32::EPSILON, "it fits");
}

#[test]
fn an_item_just_past_the_columns_bottom_has_no_place() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, &Halves, size(400, 300), 0.0, None);
    block(&mut panel, 30.0);
    let start = panel.row_count();
    block(&mut panel, 30.0);
    panel.item(start, ControlId(1));

    let places = panel.item_places(0.0, 200.0, 0.0);
    let [(ControlId(1), place)] = places.as_slice() else {
        panic!("the item has one place: {places:?}");
    };
    assert_eq!(panel.item_places(0.0, place.y, 0.0), [], "it starts there");
    let cut = panel.item_places(0.0, place.y + 1.0, 0.0);
    assert_eq!(cut.len(), 1, "a pixel of it is in view");
}

#[test]
fn only_a_band_of_its_own_rows_keeps_the_fill_off_a_hovered_item() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, &Halves, size(400, 300), 0.0, None);
    for id in 1..=3 {
        let start = panel.row_count();
        block(&mut panel, 30.0);
        panel.item(start, ControlId(id));
        if id == 2 {
            panel.band(start, None, ColorToken::Border);
        }
    }
    let places = panel.item_places(0.0, 200.0, 0.0);
    let filled = [1, 2, 3].map(|id| {
        panel.hover_item(Some(ControlId(id)));
        panel.hover_fill(&places).is_some()
    });
    assert_eq!(filled, [true, false, true]);
}

#[test]
fn the_column_ends_a_padding_above_the_footer() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    // In a window 300 px tall the panel runs from 16 to 284, its column from 32, and its
    // buttons, 28 px tall, from 240, a padding of 16 above the bottom.
    let mut panel = Panel::new(&theme, &Halves, size(400, 300), 0.0, None);
    assert!((column_of(&mut panel, &close) - 192.0).abs() < 1e-4);
    // Buttons that start where the column would leave it no room, and a window a pixel
    // shorter, whose buttons start above it.
    let only_buttons = |height| {
        Panel::new(&theme, &Halves, size(400, height), 0.0, None)
            .finish(&close)
            .controls
            .len()
    };
    assert_eq!(only_buttons(92), 1, "the buttons at the column's top");
    assert_eq!(only_buttons(91), 0, "the buttons above it");
}

#[test]
fn the_note_sits_beside_the_buttons_or_above_them() {
    let theme = Theme::default();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    // The note is 23 characters, 138 px, and the button 46 px with 8 px before it. The note
    // stays beside the button while its lines are no taller than the button's 28 px: on two
    // lines, "More below:" and "scroll down", 66 px each.
    let footer = |column: u32| {
        let mut panel = Panel::new(&theme, &Halves, size(column + 64, 400), 0.0, None);
        panel.footer(&close).height
    };
    assert!((footer(192) - 28.0).abs() < 1e-4, "beside, on one line");
    assert!((footer(120) - 28.0).abs() < 1e-4, "beside, on two lines");
    assert!(
        (footer(119) - (24.0 + 4.0 + 28.0)).abs() < 1e-4,
        "a pixel narrower, two lines above"
    );
}

#[test]
fn a_panel_that_is_no_card_keeps_its_text_size_and_its_notes_place() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, &Halves, size(400, 300), 0.0, None);
    panel.text("Secondary", Tone::Muted);
    for _ in 0..9 {
        block(&mut panel, 40.0);
    }
    // The margin, the padding and the button.
    let footer_top = 300.0 - 16.0 - 16.0 - 28.0;
    let screen = panel.finish(&[(ControlId(1), "Close", ButtonKind::Primary)]);
    let found = |word: &str| {
        screen.commands.iter().find_map(|command| match command {
            Command::Text {
                content,
                origin,
                size: Length::Pixels(size),
                ..
            } if content == word => Some((*size, origin.y)),
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
    };
    let (size, _) = found("Secondary").expect("the paragraph");
    assert!((size - 12.0).abs() < 1e-4, "at body size, not {size}");
    let (_, baseline) = found(MORE_BELOW).expect("the note");
    assert!(
        (baseline - footer_top - 9.0).abs() < 1e-4,
        "at the footer's top, not {baseline}"
    );
}

#[test]
fn a_toggle_that_is_off_has_an_empty_box() {
    let theme = Theme::default();
    let mut panel = Panel::new(&theme, measure(), size(400, 300), 0.0, None);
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
    let mut panel = Panel::new(&theme, measure(), size(500, 900), 0.0, None);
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
    let hebrew = "\u{5d0}".repeat(70);
    panel.heading(&hebrew);
    panel.text(&hebrew, Tone::Normal);
    panel.toggle(ControlId(7), true, &hebrew, "allowed");
    let screen = panel.finish(&[
        (ControlId(1), "Don't install", ButtonKind::Secondary),
        (ControlId(2), "Install", ButtonKind::Primary),
    ]);
    assert_eq!(
        screen.controls.len(),
        5,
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
    let mut panel = Panel::new(&theme, &estimate, size(400, 600), 0.0, None);
    panel.detail(&"abcdefghij".repeat(20));
    let screen = panel.finish(&[(ControlId(1), "Close", ButtonKind::Primary)]);
    assert_eq!(outside_the_column(&screen, &theme, &estimate), []);
    assert!(texts(&screen).len() > 3, "{:?}", texts(&screen));
}

#[test]
fn trust_mark_stands_at_the_start_of_the_heading_and_aligns_baselines() {
    let theme = Theme::new(Mode::Light);
    let mark = TrustMark::new("◆", Color::rgb(0x0d, 0x94, 0x88)).unwrap();
    // With Halves and base lengths: TextLg = 14 (7 px/char, ascent 10.5, height 14),
    // SmallSpace = 4 (pad_x = 4, pad_y = 2), MediumSpace = 8, LargeSpace = 16.
    // Badge is 18 x 18 at (32, 32), symbol centred at x = 32 + (18 - 7)/2 = 37.5,
    // baseline y = 32 + 2 + 10.5 = 44.5. Heading starts at x = 32 + 18 + 8 = 58.0,
    // with the exact same baseline y = 44.5.
    let mut panel = Panel::new(&theme, &Halves, size(400, 300), 0.0, Some(&mark));
    panel.heading("Confirm");
    panel.text("Body", Tone::Normal);
    let screen = panel.finish(&[(ControlId(1), "OK", ButtonKind::Primary)]);
    assert_draws_trust_mark(&screen, &mark, &theme, "square badge");
    let lines = layout(&screen);
    assert!(
        lines.contains(&format!(
            "fill Color({:?}) 32.0 32.0 18.0 18.0",
            mark.color()
        )),
        "badge fill rect: {lines:?}"
    );
    assert!(
        lines.contains(&"stroke Raised(Border, 2) 32.0 32.0 18.0 18.0".to_owned()),
        "badge border rect: {lines:?}"
    );
    assert!(
        lines.contains(&format!(
            "text Color({:?}) Pixels(14.0) 37.5,44.5 ◆",
            mark.ink(&theme)
        )),
        "badge symbol centred with matching baseline: {lines:?}"
    );
    assert!(
        lines.contains(&"text Raised(Text, 2) Pixels(14.0) 58.0,44.5 Confirm".to_owned()),
        "heading shifted right with matching baseline: {lines:?}"
    );
    // Body sits `SmallSpace` (4 px) below the 18 px badge: top = 32 + 18 + 4 = 54,
    // TextMd = 12 (ascent 9) -> baseline = 63.0.
    assert!(
        lines.contains(&"text Raised(Text, 2) Pixels(12.0) 32.0,63.0 Body".to_owned()),
        "body starts below header plus small space: {lines:?}"
    );

    // Without a mark, the heading sits flush at x = 32.0 with no empty gap.
    let mut plain = Panel::new(&theme, &Halves, size(400, 300), 0.0, None);
    plain.heading("Confirm");
    let plain_lines = layout(&plain.finish(&[(ControlId(1), "OK", ButtonKind::Primary)]));
    assert!(
        plain_lines.contains(&"text Raised(Text, 2) Pixels(14.0) 32.0,42.5 Confirm".to_owned()),
        "no gap when trust mark is None: {plain_lines:?}"
    );

    // A wider symbol ("ACE" = 21 px advance + 8 px padding = 29 px > 18 px) widens the badge.
    let wide_mark = TrustMark::new("ACE", Color::rgb(0xff, 0xd0, 0x00)).unwrap();
    let mut wide = Panel::new(&theme, &Halves, size(400, 300), 0.0, Some(&wide_mark));
    wide.heading("Title");
    let wide_lines = layout(&wide.finish(&[(ControlId(1), "OK", ButtonKind::Primary)]));
    assert!(
        wide_lines.contains(&format!(
            "fill Color({:?}) 32.0 32.0 29.0 18.0",
            wide_mark.color()
        )),
        "wide badge stretches horizontally: {wide_lines:?}"
    );
    assert!(
        wide_lines.contains(&"text Raised(Text, 2) Pixels(14.0) 69.0,44.5 Title".to_owned()),
        "heading shifts past wide badge + gap: {wide_lines:?}"
    );
}

#[test]
fn trust_mark_stays_pinned_when_the_column_scrolls_and_only_appears_once() {
    let theme = Theme::new(Mode::Dark);
    let mark = TrustMark::new("★", Color::rgb(0xe8, 0x9b, 0x2d)).unwrap();
    let build = |scroll: f32| {
        let mut panel = Panel::new(&theme, measure(), size(400, 220), scroll, Some(&mark));
        panel.heading("Top heading");
        panel.heading("Subheading");
        for line in 0..20 {
            panel.text(&format!("row {line}"), Tone::Normal);
        }
        panel.finish(&[(ControlId(1), "Close", ButtonKind::Primary)])
    };
    let top = build(0.0);
    assert!(top.max_scroll > 0.0, "the body scrolls");
    assert_draws_trust_mark(&top, &mark, &theme, "at top");
    assert_eq!(
        texts(&top).iter().filter(|&&t| t == "★").count(),
        1,
        "second heading doesn't repeat the trust mark"
    );

    let bottom = build(top.max_scroll);
    assert_draws_trust_mark(&bottom, &mark, &theme, "scrolled to bottom");
    let shown = texts(&bottom);
    assert_eq!(
        shown.first(),
        Some(&"★"),
        "mark stays at the top: {shown:?}"
    );
    assert_eq!(
        shown.get(1),
        Some(&"Top heading"),
        "heading stays pinned: {shown:?}"
    );
    assert!(shown.contains(&"row 19"), "last row reached: {shown:?}");
    assert!(
        !shown.contains(&"row 0"),
        "first row scrolled past: {shown:?}"
    );
    assert_eq!(
        outside_the_column(&bottom, &theme, measure()),
        [],
        "nothing leaves the column"
    );
}

#[test]
fn trust_mark_handles_standalone_panel_and_narrow_or_short_windows() {
    let theme = Theme::new(Mode::Light);
    let mark = TrustMark::new("◆", Color::rgb(0x20, 0x60, 0xc0)).unwrap();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];

    // Even a panel with no `heading()` still draws its trust mark.
    let mut standalone = Panel::new(&theme, measure(), size(400, 300), 0.0, Some(&mark));
    standalone.text("Only body", Tone::Normal);
    let screen = standalone.finish(&close);
    assert_draws_trust_mark(&screen, &mark, &theme, "standalone mark");
    assert_eq!(
        texts(&screen),
        ["◆", "Only body", "Close"],
        "mark drawn before body"
    );

    // Narrow window where the badge + gap leaves no room for the heading.
    let wide_mark = TrustMark::new("1234567890123456", Color::rgb(0x20, 0x60, 0xc0)).unwrap();
    let mut narrow = Panel::new(&theme, &Halves, size(150, 300), 0.0, Some(&wide_mark));
    narrow.heading("Heading");
    assert!(
        asks_for_a_larger_window(&narrow.finish(&close)),
        "badge wider than column asks for a larger window"
    );

    // Short window where the pinned header fits with exact padding above the footer, and one
    // pixel shorter where it doesn't.
    // With Halves: margins 32 + padding 32 + badge 18 + footer gap 16 + button 28 = 126 px.
    let mut exact_header = Panel::new(&theme, &Halves, size(400, 126), 0.0, Some(&mark));
    exact_header.heading("Heading");
    assert_eq!(
        exact_header.finish(&close).controls.len(),
        1,
        "header fitting exactly above footer keeps its button"
    );
    let mut short = Panel::new(&theme, &Halves, size(400, 125), 0.0, Some(&mark));
    short.heading("Heading");
    assert!(
        asks_for_a_larger_window(&short.finish(&close)),
        "header a pixel past space above footer asks for a larger window"
    );

    // Short window where header fits alone, but header + small space leaves no room for a row.
    let mut no_body_room = Panel::new(&theme, &Halves, size(400, 125), 0.0, Some(&mark));
    no_body_room.heading("Heading");
    no_body_room.text("Body", Tone::Normal);
    assert!(
        asks_for_a_larger_window(&no_body_room.finish(&close)),
        "no room for header + gap + body asks for a larger window"
    );

    // Standalone mark too wide for a narrow window also asks for a larger window.
    let narrow_standalone = Panel::new(&theme, &Halves, size(150, 300), 0.0, Some(&wide_mark));
    assert!(
        asks_for_a_larger_window(&narrow_standalone.finish(&close)),
        "standalone badge wider than column asks for a larger window"
    );
}

#[test]
fn standalone_mark_badge_overflows_only_past_slack() {
    let theme = Theme::new(Mode::Light);
    let wide_mark = TrustMark::new("1234567890123456", Color::rgb(0x20, 0x60, 0xc0)).unwrap();
    let mut panel = Panel::new(&theme, &Halves, size(400, 300), 0.0, Some(&wide_mark));
    let badge_width = panel.mark_badge(&wide_mark).width;
    let mut edge = badge_width - super::SLACK;
    while edge + super::SLACK > badge_width {
        edge = edge.next_down();
    }
    while edge + super::SLACK < badge_width {
        edge = edge.next_up();
    }
    panel.width = edge;
    assert!(
        !panel.mark_badge(&wide_mark).laid.overflows,
        "badge exactly SLACK past column fits"
    );
    panel.width = edge.next_down();
    assert!(
        panel.mark_badge(&wide_mark).laid.overflows,
        "badge one ulp past SLACK overflows"
    );
}

#[test]
fn heading_glyph_wider_than_remaining_slot_asks_for_a_larger_window() {
    let theme = Theme::new(Mode::Light);
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    // With Halves, a 16-byte mark's badge is 120 px + 8 px gap = 128 px, and margins + padding
    // are 64 px. Width 194 leaves 2 px and width 198 leaves 6 px (< 7 px TextLg glyph width)
    // while Close (46 px) still fits.
    let wide_mark = TrustMark::new("1234567890123456", Color::rgb(0x20, 0x60, 0xc0)).unwrap();
    for (width, case) in [
        (194, "2 px heading slot"),
        (198, "6 px heading slot, one pixel under a glyph"),
    ] {
        let mut sliver = Panel::new(&theme, &Halves, size(width, 400), 0.0, Some(&wide_mark));
        sliver.heading("Heading");
        assert!(
            asks_for_a_larger_window(&sliver.finish(&close)),
            "{case} falls back to too-small screen"
        );
    }
    // Width 199 leaves exactly 7 px (one TextLg glyph), so the heading wraps cleanly inside the
    // column instead of overflowing.
    let mut exact_glyph = Panel::new(&theme, &Halves, size(199, 400), 0.0, Some(&wide_mark));
    exact_glyph.heading("Heading");
    // Exactly `SLACK` past the slot still fits; one ulp narrower overflows.
    let single_glyph = [Command::Text {
        origin: Point::new(0.0, 10.5),
        content: "H".into(),
        size: Length::Pixels(14.0),
        color: Paint::Token(ColorToken::Text),
        font: FontToken::Ui.into(),
        weight: achart_draw::theme::WeightToken::Strong.into(),
    }];
    let advance = 7.0_f32;
    let mut edge = advance - super::SLACK;
    while edge + super::SLACK > advance {
        edge = edge.next_down();
    }
    while edge + super::SLACK < advance {
        edge = edge.next_up();
    }
    assert!(
        !exact_glyph.text_overflows(&single_glyph, edge),
        "glyph exactly SLACK past the slot fits"
    );
    assert!(
        exact_glyph.text_overflows(&single_glyph, edge.next_down()),
        "glyph one ulp past SLACK overflows"
    );
    let screen = exact_glyph.finish(&close);
    assert_eq!(screen.controls.len(), 1, "7 px heading slot fits a glyph");
    assert_eq!(
        outside_the_column(&screen, &theme, &Halves),
        [],
        "exact-glyph heading stays inside the column"
    );
}

#[test]
fn wrapped_heading_with_trust_mark_keeps_body_below_all_heading_lines() {
    let theme = Theme::new(Mode::Light);
    let mark = TrustMark::new("◆", Color::rgb(0x20, 0x60, 0xc0)).unwrap();
    let close = [(ControlId(1), "Close", ButtonKind::Primary)];
    let mut wrapped = Panel::new(&theme, &Halves, size(260, 400), 0.0, Some(&mark));
    wrapped.heading("A long heading that wraps across two lines");
    wrapped.text("Below", Tone::Normal);
    let screen = wrapped.finish(&close);
    assert_draws_trust_mark(&screen, &mark, &theme, "wrapped heading");
    assert_eq!(
        outside_the_column(&screen, &theme, &Halves),
        [],
        "wrapped heading stays inside column"
    );
    let y_of = |pred: &dyn Fn(&str) -> bool| {
        screen
            .commands
            .iter()
            .filter_map(|command| match command {
                Command::Text {
                    origin, content, ..
                } if pred(content) => Some(origin.y),
                Command::FillRects { .. }
                | Command::FillTriangles { .. }
                | Command::Segments { .. }
                | Command::Polyline { .. }
                | Command::StrokeRects { .. }
                | Command::Text { .. }
                | Command::Shadow { .. }
                | Command::Clip { .. } => None,
            })
            .fold(0.0_f32, f32::max)
    };
    let heading_y_max = y_of(&|s| s != "◆" && s != "Below" && s != "Close");
    let below_y = y_of(&|s| s == "Below");
    // Heading bottom is baseline + descent (0.25 * 14 = 3.5), followed by SmallSpace (4.0), then
    // Below's ascent (0.75 * 12 = 9.0).
    let expected_below_y = heading_y_max + 3.5 + theme.length(LengthToken::SmallSpace) + 9.0;
    assert!(
        (below_y - expected_below_y).abs() < 1e-4,
        "body ({below_y}) sits SmallSpace below the wrapped heading ({expected_below_y})"
    );
}

#[test]
fn a_panel_in_a_window_of_odd_width_starts_on_a_whole_pixel() {
    let theme = Theme::default();
    for (width, x) in [(800, 80.0), (801, 80.0), (802, 81.0)] {
        let panel = super::panel_rect(&theme, LogicalSize::new(width, 600));
        assert!((panel.x - x).abs() < 0.01, "{width}: {panel:?}");
    }
}
