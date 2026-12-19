//! A window's chrome built from widgets: icons, icon buttons, dividers between a row's groups,
//! and controls `size.control` tall.

#![expect(
    clippy::float_cmp,
    reason = "the lengths are whole pixels, exact in f32"
)]

use alloc::vec;
use alloc::vec::Vec;

use achart_draw::semantic::{Node, Role};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Length, Paint, Point, Rect};

use super::{flat, rect, strings};
use crate::testing::{Message, Panel, fixed, moved, press, release};
use crate::widget::{ButtonIcon, CheckLook, Checkbox, Handler, MenuItem};
use crate::{Button, ButtonKind, Icon, Key, TextStyle, Widget};

/// The points of every line `commands` draw, with each line's colour and width.
fn strokes(commands: &[Command]) -> Vec<(Paint, Length, Vec<Point>)> {
    flat(commands)
        .into_iter()
        .filter_map(|command| {
            let Command::Polyline { stroke, points } = command else {
                return None;
            };
            Some((stroke.color, stroke.width, points.clone()))
        })
        .collect()
}

/// Where the text `wanted` is drawn from.
fn text_origin(commands: &[Command], wanted: &str) -> Option<Point> {
    flat(commands).into_iter().find_map(|command| {
        let Command::Text {
            origin, content, ..
        } = command
        else {
            return None;
        };
        (content == wanted).then_some(*origin)
    })
}

/// The smallest rectangle around `points`.
fn bounds<'p>(points: impl Iterator<Item = &'p Point>) -> Rect {
    let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for point in points {
        left = left.min(point.x);
        top = top.min(point.y);
        right = right.max(point.x);
        bottom = bottom.max(point.y);
    }
    rect(left, top, right - left, bottom - top)
}

fn inside(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

/// The nodes of the semantic tree under the root, depth first.
fn nodes(root: &Node) -> Vec<&Node> {
    let mut out = Vec::new();
    for child in &root.children {
        out.push(child);
        out.extend(nodes(child));
    }
    out
}

#[test]
fn an_icon_is_drawn_size_icon_square_in_its_styles_colour() {
    for side in [16.0, 24.0] {
        let mut panel = fixed(|| Widget::row(vec![Widget::icon(Icon::SUN, TextStyle::Muted)]));
        panel.lengths.set_length(LengthToken::IconSize, side);
        let drawn = strokes(&panel.view().commands);
        assert!(!drawn.is_empty(), "the sun draws at {side}");
        for (color, width, _) in &drawn {
            assert_eq!(*color, Paint::Token(ColorToken::TextMuted), "muted");
            assert_eq!(
                *width,
                Length::Token(LengthToken::IconLineWidth),
                "width.icon"
            );
        }
        let all = bounds(drawn.iter().flat_map(|(_, _, points)| points));
        assert!(inside(rect(0.0, 0.0, side, side), all), "{all:?} in {side}");
        // The sun's rays reach a sixteenth of the side from each edge.
        assert!(all.width >= side * 0.85, "{all:?} fills {side}");
    }
}

#[test]
fn a_warning_icon_is_drawn_in_the_warning_colour() {
    let mut panel = fixed(|| Widget::icon(Icon::WARNING, TextStyle::Warning));
    let drawn = strokes(&panel.view().commands);
    assert!(
        drawn
            .iter()
            .all(|(color, _, _)| *color == Paint::Token(ColorToken::DownText)),
        "{drawn:?}"
    );
}

/// Two icon buttons, `Settings` and `Theme`, in a row of 28-pixel controls: at x 0 and 36.
fn icon_buttons() -> Panel<()> {
    let mut panel = fixed(|| {
        Widget::row(vec![
            Widget::icon_button(Key(1), Icon::SETTING, "Settings", Message::Pressed(1)),
            Widget::icon_button(Key(2), Icon::SUN, "Theme", Message::Pressed(2)),
        ])
    });
    panel.lengths.set_length(LengthToken::ControlHeight, 28.0);
    panel
}

#[test]
fn an_icon_button_is_a_square_control_named_by_its_label() {
    let mut panel = icon_buttons();
    let tree = panel.tree();
    let buttons: Vec<(&str, Rect)> = nodes(&tree)
        .into_iter()
        .filter(|node| node.role == Role::Button)
        .map(|node| (node.name.as_str(), node.rect))
        .collect();
    assert_eq!(
        buttons,
        [
            ("Settings", rect(0.0, 0.0, 28.0, 28.0)),
            ("Theme", rect(36.0, 0.0, 28.0, 28.0)),
        ]
    );
    let drawn = strokes(&panel.view().commands);
    let theme = bounds(
        drawn
            .iter()
            .flat_map(|(_, _, points)| points)
            // The Theme button starts at x 36.
            .filter(|point| point.x > 30.0),
    );
    // The 16-pixel square sits in the middle of the 28-pixel button.
    assert!(inside(rect(42.0, 6.0, 16.0, 16.0), theme), "{theme:?}");
}

#[test]
fn an_icon_button_sends_its_message_and_the_gap_between_two_sends_none() {
    let mut panel = icon_buttons();
    panel.view();
    let click = |panel: &mut Panel<()>, x: f32, y: f32| panel.inputs(&[press(x, y), release(x, y)]);
    assert_eq!(click(&mut panel, 40.0, 10.0), [Message::Pressed(2)]);
    assert_eq!(click(&mut panel, 5.0, 27.0), [Message::Pressed(1)]);
    assert_eq!(click(&mut panel, 31.0, 10.0), [], "the gap");
    assert_eq!(click(&mut panel, 40.0, 29.0), [], "below the buttons");
}

#[test]
fn a_quiet_icon_button_is_muted_until_the_pointer_is_over_it() {
    let mut panel = icon_buttons();
    let colors = |panel: &mut Panel<()>| -> Vec<Paint> {
        strokes(&panel.view().commands)
            .into_iter()
            .map(|(color, _, _)| color)
            .collect()
    };
    let before = colors(&mut panel);
    assert!(
        before
            .iter()
            .all(|color| *color == Paint::Token(ColorToken::TextMuted)),
        "{before:?}"
    );
    panel.inputs(&[moved(40.0, 10.0)]);
    let after = colors(&mut panel);
    let text = after
        .iter()
        .filter(|color| **color == Paint::Token(ColorToken::Text))
        .count();
    let sun_lines = Icon::SUN
        .commands(rect(0.0, 0.0, 1.0, 1.0), ColorToken::Text)
        .len();
    assert_eq!(
        text, sun_lines,
        "only the hovered sun turns to text: {after:?}"
    );
}

#[test]
fn an_icon_before_a_label_comes_first_and_both_centre_in_the_button() {
    let mut panel = fixed(|| {
        Widget::Button(Button {
            key: Key(1),
            label: "Add".into(),
            icon: ButtonIcon::Before(Icon::PLUS),
            kind: ButtonKind::Primary,
            on_press: Some(Message::Pressed(1)),
        })
    });
    let frame = panel.view();
    // 8 padding, the 16-pixel icon, a 4-pixel gap, "Add" 18 wide and 8 padding.
    let tree = panel.tree();
    assert_eq!(
        nodes(&tree).first().map(|node| node.rect),
        Some(rect(0.0, 0.0, 54.0, 20.0))
    );
    let drawn = strokes(&frame.commands);
    for (color, _, _) in &drawn {
        assert_eq!(
            *color,
            Paint::Token(ColorToken::OnAccent),
            "the label's colour"
        );
    }
    let plus = bounds(drawn.iter().flat_map(|(_, _, points)| points));
    assert!(inside(rect(8.0, 2.0, 16.0, 16.0), plus), "{plus:?}");
    let label = text_origin(&frame.commands, "Add").map(|origin| origin.x);
    assert_eq!(label, Some(28.0), "after the icon and the gap");
}

#[test]
fn a_divider_in_a_row_stands_upright_inside_the_rows_padding() {
    let mut panel = fixed(|| {
        Widget::row(vec![
            Widget::button(Key(1), "A", Message::Pressed(1)),
            Widget::Divider,
            Widget::button(Key(2), "B", Message::Pressed(2)),
        ])
    });
    panel.lengths.set_length(LengthToken::ControlHeight, 28.0);
    let frame = panel.view();
    let dividers: Vec<[Point; 2]> = flat(&frame.commands)
        .into_iter()
        .filter_map(|command| {
            let Command::Segments { stroke, segments } = command else {
                return None;
            };
            (stroke.color == Paint::Token(ColorToken::Divider)).then(|| segments.clone())
        })
        .flatten()
        .collect();
    // "A" is 22 wide; then a gap of 8, the 1-pixel line and another gap. The row is 28 tall,
    // and the line keeps `space.small` clear above and below.
    assert_eq!(
        dividers,
        [[Point::new(30.5, 4.0), Point::new(30.5, 24.0)]],
        "one upright line"
    );
    let tree = panel.tree();
    let b = nodes(&tree).into_iter().find(|node| node.name == "B");
    assert_eq!(
        b.map(|node| node.rect.x),
        Some(39.0),
        "the line takes a pixel"
    );
}

#[test]
fn a_divider_in_a_column_still_runs_across_it() {
    let mut panel = fixed(|| Widget::column(vec![Widget::text("A"), Widget::Divider]));
    let frame = panel.view();
    let across = flat(&frame.commands).into_iter().any(|command| {
        matches!(command, Command::Segments { segments, .. }
            if segments == &[[Point::new(0.0, 20.5), Point::new(300.0, 20.5)]])
    });
    assert!(across, "{:?}", frame.commands);
}

/// One of each control that `size.control` sets the height of, in a column.
fn controls() -> Widget<'static, Message> {
    Widget::column(vec![
        Widget::button(Key(1), "Go", Message::Pressed(1)),
        Widget::icon_button(Key(2), Icon::CLOSE, "Close", Message::Pressed(2)),
        Widget::text_field(Key(3), "Name", "", Message::Typed),
        Widget::number_field(Key(4), "Period", 14.0, (1.0, 100.0, 1.0), Message::Number),
        Widget::segmented(Key(5), "Side", strings(&["Buy", "Sell"]), 0, Message::Chose),
        Widget::dropdown(
            Key(6),
            "Source",
            strings(&["close", "open"]),
            0,
            Message::Chose,
        ),
        Widget::Checkbox(Checkbox {
            key: Key(7),
            label: "Bands".into(),
            checked: true,
            look: CheckLook::Switch,
            on_toggle: Some(Handler::new(Message::Toggled)),
        }),
        Widget::menu_button(
            Key(8),
            "More",
            vec![MenuItem::action("Reset", Message::Pressed(8))],
        ),
    ])
}

/// The height of each control [`controls`] holds, with `size.control` at `height`.
fn heights(height: f32) -> Vec<(Role, f32)> {
    let mut panel = fixed(controls);
    panel.lengths.set_length(LengthToken::ControlHeight, height);
    let tree = panel.tree();
    tree.children
        .first()
        .map(|column| {
            column
                .children
                .iter()
                .map(|node| (node.role, node.rect.height))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn every_control_is_size_control_tall() {
    for height in [28.0, 40.0] {
        let got = heights(height);
        assert_eq!(got.len(), 8, "eight controls: {got:?}");
        for (role, got) in got {
            assert_eq!(got, height, "{role:?} at size.control {height}");
        }
    }
}

#[test]
fn a_control_never_gets_shorter_than_its_text() {
    // A line is 12 and a box's padding 4 above and below it; a switch has no padding.
    let short = heights(10.0);
    for (role, height) in short {
        let least = if role == Role::Checkbox { 12.0 } else { 20.0 };
        assert_eq!(height, least, "{role:?}");
    }
}

#[test]
fn a_ticked_box_stays_as_tall_as_its_label() {
    let mut panel = fixed(|| Widget::checkbox(Key(1), "On", true, Message::Toggled));
    panel.lengths.set_length(LengthToken::ControlHeight, 28.0);
    let tree = panel.tree();
    assert_eq!(
        nodes(&tree).first().map(|node| node.rect.height),
        Some(12.0)
    );
}

#[test]
fn a_switch_centres_its_mark_and_label_in_the_control_height() {
    let mut panel = fixed(|| {
        Widget::Checkbox(Checkbox {
            key: Key(1),
            label: "On".into(),
            checked: true,
            look: CheckLook::Switch,
            on_toggle: Some(Handler::new(Message::Toggled)),
        })
    });
    panel.lengths.set_length(LengthToken::ControlHeight, 28.0);
    let frame = panel.view();
    let track = flat(&frame.commands).into_iter().find_map(|command| {
        let Command::FillRects { color, rects } = command else {
            return None;
        };
        (*color == Paint::Token(ColorToken::Accent))
            .then(|| rects.first().copied())
            .flatten()
    });
    assert_eq!(track, Some(rect(0.0, 8.0, 24.0, 12.0)), "8 above and below");
    let label = text_origin(&frame.commands, "On");
    assert_eq!(
        label,
        Some(Point::new(28.0, 17.0)),
        "the baseline in the middle line"
    );
}

#[test]
fn an_icon_side_that_is_not_finite_or_not_positive_falls_back_to_a_line() {
    let width_with_icon_side = |side: f32| {
        let mut panel = fixed(|| {
            Widget::Button(Button {
                key: Key(1),
                label: "Add".into(),
                icon: ButtonIcon::Before(Icon::PLUS),
                kind: ButtonKind::Secondary,
                on_press: Some(Message::Pressed(1)),
            })
        });
        panel.lengths.set_length(LengthToken::IconSize, side);
        let tree = panel.tree();
        nodes(&tree).first().map(|node| node.rect.width)
    };
    // 8 padding, the icon, a 4-pixel gap, "Add" 18 wide and 8 padding: 38 and the icon.
    assert_eq!(width_with_icon_side(1.0), Some(39.0), "just over 0 is used");
    assert_eq!(width_with_icon_side(0.0), Some(50.0), "0 gives a line, 12");
    assert_eq!(
        width_with_icon_side(f32::INFINITY),
        Some(50.0),
        "positive but not finite gives a line"
    );
}
