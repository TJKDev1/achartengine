//! Each widget's exact draw list, written one command a line so a reader can check the
//! geometry: `fill`, `outline`, `line`, `lines`, `text` and `clip`, with each colour and width
//! by its token's name.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[cfg(feature = "decorations")]
use achart_draw::shadow;
#[cfg(feature = "decorations")]
use achart_draw::text::{Measure, Metrics, Run};
#[cfg(feature = "decorations")]
use achart_draw::theme::{FontToken, Lengths};
use achart_draw::{Command, Length, Paint, Point, Rect, Stroke, Weight};

use achart_draw::input::{Input, Modifiers, NamedKey};
use achart_draw::theme::{ColorToken, LengthToken, WeightToken};

use crate::testing::{Message, fixed, key, key_with, moved, press, wheel};
use crate::widget::{
    Button, ButtonKind, CheckLook, Checkbox, Choices, Handler, List, NumberField, Scroll, Swatch,
};
use crate::{Key, Roles, TextStyle, Widget};

fn number(value: f32) -> String {
    let rounded = format!("{value:.2}");
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".into()
    } else {
        trimmed.into()
    }
}

fn point(point: Point) -> String {
    format!("{},{}", number(point.x), number(point.y))
}

fn rect(rect: &Rect) -> String {
    format!(
        "{} {}x{}",
        point(Point::new(rect.x, rect.y)),
        number(rect.width),
        number(rect.height)
    )
}

fn paint(paint: Paint) -> String {
    match paint {
        Paint::Token(token) => format!("{token:?}"),
        Paint::Surface(n) => format!("surface+{n}"),
        Paint::Raised(token, n) => format!("{token:?}+{n}"),
        Paint::Color(color) => format!("{color:?}"),
    }
}

fn length(length: Length) -> String {
    match length {
        Length::Pixels(pixels) => format!("{}px", number(pixels)),
        Length::Token(token) => format!("{token:?}"),
    }
}

fn stroke(stroke: &Stroke) -> String {
    format!("{}/{}", paint(stroke.color), length(stroke.width))
}

fn weight(weight: Weight) -> String {
    match weight {
        Weight::Number(number) => format!("{number}"),
        Weight::Token(token) => format!("{token:?}"),
    }
}

/// `commands`, one a line, a clip's commands indented under it.
pub(super) fn render(commands: &[Command]) -> String {
    let mut out = String::new();
    write(commands, "", &mut out);
    out
}

#[expect(clippy::too_many_lines, reason = "one arm for each command")]
fn write(commands: &[Command], indent: &str, out: &mut String) {
    for command in commands {
        let line = match command {
            Command::FillRects { color, rects } => {
                let rects: Vec<String> = rects.iter().map(rect).collect();
                format!("fill {} {}", paint(*color), rects.join(" | "))
            }
            Command::StrokeRects { stroke: s, rects } => {
                let rects: Vec<String> = rects.iter().map(rect).collect();
                format!("outline {} {}", stroke(s), rects.join(" | "))
            }
            Command::Segments {
                stroke: s,
                segments,
            } => {
                let lines: Vec<String> = segments
                    .iter()
                    .map(|[a, b]| format!("{}-{}", point(*a), point(*b)))
                    .collect();
                format!("lines {} {}", stroke(s), lines.join(" "))
            }
            Command::Polyline { stroke: s, points } => {
                let points: Vec<String> = points.iter().map(|p| point(*p)).collect();
                format!("line {} {}", stroke(s), points.join(" "))
            }
            Command::Text {
                origin,
                content,
                size,
                color,
                weight: w,
                ..
            } => format!(
                "text {content:?} {} {} {}/{}",
                point(*origin),
                length(*size),
                paint(*color),
                weight(*w)
            ),
            Command::FillTriangles { color, triangles } => {
                format!("triangles {} {}", paint(*color), triangles.len())
            }
            Command::Shadow {
                rect: r,
                radius,
                color,
                offset,
                blur,
            } => format!(
                "shadow {} {} {} {}/{}",
                rect(r),
                paint(*color),
                length(*radius),
                length(*offset),
                length(*blur)
            ),
            Command::Clip {
                offset,
                rect: r,
                commands,
            } => {
                let line = format!("clip {} by {}", rect(r), point(*offset));
                out.push_str(indent);
                out.push_str(&line);
                out.push('\n');
                write(commands, &format!("{indent}  "), out);
                continue;
            }
        };
        out.push_str(indent);
        out.push_str(&line);
        out.push('\n');
    }
}

/// The draw list of a panel 300 by 200 holding `build`'s tree, after `events`.
fn looks(build: fn() -> Widget<'static, Message>, events: &[Input]) -> String {
    let mut panel = fixed(build);
    panel.inputs(events);
    render(&panel.view().commands)
}

/// `expected` with each line's indent up to its `|` taken off, so the lists line up in the
/// source.
fn lines(expected: &str) -> String {
    expected
        .lines()
        .filter_map(|line| line.split_once('|').map(|(_, rest)| format!("{rest}\n")))
        .collect()
}

fn options(options: &[&'static str]) -> Vec<Cow<'static, str>> {
    options
        .iter()
        .map(|&option| Cow::Borrowed(option))
        .collect()
}

#[test]
fn text_takes_its_style_and_a_heading_its_rule() {
    let texts = || {
        Widget::column(vec![
            Widget::text("Body text"),
            Widget::styled("Muted", TextStyle::Muted),
            Widget::styled("Head", TextStyle::Heading),
            Widget::styled("Stop", TextStyle::Warning),
        ])
    };
    let expected = lines(
        r#"
        |text "Body text" 0,9 12px Text/Text
        |text "Muted" 0,29 12px TextMuted/Text
        |text "Head" 0,50.5 14px Text/Strong
        |text "Stop" 0,71 12px DownText/Text
        "#,
    );
    assert_eq!(looks(texts, &[]), expected);
    let wrapped = lines(
        r#"
        |text "one two" 0,9 12px Text/Text
        |text "three" 0,21 12px Text/Text
        "#,
    );
    let mut narrow = fixed(|| Widget::text("one two three"));
    narrow.area.width = 50.0;
    assert_eq!(
        render(&narrow.view().commands),
        wrapped,
        "a line below the other"
    );
    let mut ruled = fixed(|| Widget::styled("Head", TextStyle::Heading));
    ruled.lengths.set_length(LengthToken::HeadingRuleWidth, 2.0);
    let expected = lines(
        r#"
        |text "Head" 0,10.5 14px Text/Strong
        |fill HeadingRule 0,18 300x2
        "#,
    );
    assert_eq!(
        render(&ruled.view().commands),
        expected,
        "a line, a gap and the rule"
    );
}

fn button(key: u64, kind: ButtonKind, enabled: bool) -> Widget<'static, Message> {
    Widget::Button(Button {
        key: Key(key),
        label: "Go".into(),
        icon: crate::ButtonIcon::None,
        kind,
        on_press: enabled.then_some(Message::Pressed(1)),
    })
}

#[cfg(feature = "decorations")]
#[test]
fn narrow_rows_and_grids_keep_tags_clear_of_buttons() {
    let children = || {
        vec![
            Widget::styled("AB", TextStyle::Tag),
            Widget::styled("C", TextStyle::Tag),
            button(1, ButtonKind::Secondary, true),
        ]
    };
    let expected = lines(
        r#"
        |text "AB" 6,13 10px TextMuted/Text
        |outline Border/ThinLineWidth 0,3 22x14
        |text "C" 36,13 10px TextMuted/Text
        |outline Border/ThinLineWidth 30,3 17x14
        |outline Border/ThinLineWidth 55,0 28x20
        |text "Go" 63,13 12px Text/Text
        "#,
    );
    for mut panel in [
        crate::testing::Panel::new((), move |()| Widget::row(children()), |(), _| {}),
        crate::testing::Panel::new((), move |()| Widget::grid(3, children()), |(), _| {}),
    ] {
        panel.lengths.set_length(LengthToken::LargeRadius, 0.0);
        panel.area.width = 52.0;
        assert_eq!(render(&panel.view().commands), expected);
    }
}

#[cfg(feature = "decorations")]
#[test]
fn a_tag_in_a_column_wraps_inside_its_border() {
    let mut panel = fixed(|| Widget::column(vec![Widget::styled("AB", TextStyle::Tag)]));
    panel.lengths.set_length(LengthToken::LargeRadius, 0.0);
    let wrapped = lines(
        r#"
        |text "A" 6,10 10px TextMuted/Text
        |text "B" 6,22 10px TextMuted/Text
        |outline Border/ThinLineWidth 0,0 17x26
        "#,
    );
    // Both widths fit one glyph per line. The border hugs the text, even with room left over.
    for width in [17.0, 21.0] {
        panel.area.width = width;
        assert_eq!(render(&panel.view().commands), wrapped);
    }
    panel.area.width = 16.0;
    assert!(render(&panel.view().commands).starts_with("clip 0,0 16x26 by 0,0\n"));
}

#[cfg(feature = "decorations")]
#[test]
fn a_bullet_wraps_after_the_dot_and_clips_only_if_a_glyph_cannot_fit() {
    let mut panel = fixed(|| {
        Widget::row(vec![
            Widget::styled("AB", TextStyle::Bullet(ColorToken::Danger)),
            button(1, ButtonKind::Secondary, true),
        ])
    });
    panel.lengths.set_length(LengthToken::LargeRadius, 0.0);
    panel.area.width = 55.0;
    let expected = lines(
        r#"
        |fill Danger 0,2.9 5x5
        |text "A" 13,9 12px Text/Text
        |text "B" 13,21 12px Text/Text
        |outline Border/ThinLineWidth 27,2 28x20
        |text "Go" 35,15 12px Text/Text
        "#,
    );
    assert_eq!(render(&panel.view().commands), expected);
    panel.area.width = 38.0;
    let clipped = lines(
        r#"
        |clip 0,0 2x24 by 0,0
        |  fill Danger 0,2.9 5x5
        |  text "A" 13,9 12px Text/Text
        |  text "B" 13,21 12px Text/Text
        |outline Border/ThinLineWidth 10,2 28x20
        |text "Go" 18,15 12px Text/Text
        "#,
    );
    assert_eq!(render(&panel.view().commands), clipped);
}

#[cfg(feature = "decorations")]
#[test]
fn a_tag_and_a_dot_round_their_corners_by_the_themes_large_radius() {
    let mut tag = fixed(|| Widget::row(vec![Widget::styled("AB", TextStyle::Tag)]));
    tag.lengths.set_length(LengthToken::LargeRadius, 4.0);
    // Not 2: half of it would be 1, which hides a wrong inset.
    tag.lengths.set_length(LengthToken::ThinLineWidth, 3.0);
    let commands = tag.view().commands;
    let [_, Command::Polyline { stroke: s, points }] = commands.as_slice() else {
        panic!("the text and its border: {commands:?}");
    };
    assert_eq!(stroke(s), "Border/ThinLineWidth");
    // The tag is 22 by 18. Its line is 3 wide, so its middle runs 1.5 inside with corners of
    // 2.5.
    let middle = Rect {
        x: 1.5,
        y: 1.5,
        width: 19.0,
        height: 15.0,
    };
    let start = Point::new(1.5, 9.0);
    let mut expected = vec![start];
    expected.extend(shadow::rounded_outline(middle, 2.5));
    expected.push(start);
    assert_eq!(*points, expected, "a closed line inside the tag's edge");

    let mut dotted = fixed(|| {
        Widget::row(vec![Widget::styled(
            "AB",
            TextStyle::Bullet(ColorToken::Danger),
        )])
    });
    dotted.lengths.set_length(LengthToken::LargeRadius, 8.0);
    let commands = dotted.view().commands;
    let Some(Command::FillTriangles { color, triangles }) = commands.first() else {
        panic!("the dot first: {commands:?}");
    };
    assert_eq!(paint(*color), "Danger");
    let centre = triangles[0][0];
    assert!(
        (centre.x - 2.5).abs() < 1e-3,
        "the dot is 5 wide: {centre:?}"
    );
    for [middle, a, b] in triangles {
        assert_eq!(*middle, centre);
        for rim in [a, b] {
            let (dx, dy) = (rim.x - centre.x, rim.y - centre.y);
            assert!((dx * dx + dy * dy - 6.25).abs() < 1e-3, "a circle: {rim:?}");
        }
    }
}

#[test]
fn buttons_stand_out_by_their_kind_and_go_faint_when_disabled() {
    let buttons = || {
        Widget::column(vec![
            button(1, ButtonKind::Primary, true),
            button(2, ButtonKind::Secondary, true),
            button(3, ButtonKind::Quiet, true),
            button(4, ButtonKind::Primary, false),
            button(5, ButtonKind::Secondary, false),
            button(6, ButtonKind::Quiet, false),
            button(7, ButtonKind::Destructive, true),
            button(8, ButtonKind::Destructive, false),
        ])
    };
    let expected = lines(
        r#"
        |fill Accent 0,0 28x20
        |text "Go" 8,13 12px OnAccent/Label
        |outline Focus/FocusWidth 0,0 28x20
        |outline Border/ThinLineWidth 0,28 28x20
        |text "Go" 8,41 12px Text/Text
        |fill Hover 0,56 28x20
        |text "Go" 8,69 12px Text/Text
        |outline Divider/ThinLineWidth 0,84 28x20
        |text "Go" 8,97 12px TextFaint/Label
        |outline Divider/ThinLineWidth 0,112 28x20
        |text "Go" 8,125 12px TextFaint/Text
        |text "Go" 8,153 12px TextFaint/Text
        |outline Down/ThinLineWidth 0,168 28x20
        |text "Go" 8,181 12px DownText/Text
        |outline Divider/ThinLineWidth 0,196 28x20
        |text "Go" 8,209 12px TextFaint/Text
        "#,
    );
    assert_eq!(
        looks(buttons, &[moved(5.0, 60.0), key(NamedKey::Tab)]),
        expected
    );
}

#[test]
fn a_destructive_button_fills_under_the_pointer_and_keeps_its_outline() {
    let buttons = || Widget::column(vec![button(1, ButtonKind::Destructive, true)]);
    let expected = lines(
        r#"
        |fill Hover 0,0 28x20
        |outline Down/ThinLineWidth 0,0 28x20
        |text "Go" 8,13 12px DownText/Text
        "#,
    );
    assert_eq!(looks(buttons, &[moved(5.0, 5.0)]), expected);
}

#[test]
fn a_button_that_is_on_looks_like_a_selected_option() {
    let buttons = || {
        Widget::column(vec![
            button(1, ButtonKind::On, true),
            button(2, ButtonKind::On, false),
        ])
    };
    let expected = lines(
        r#"
        |fill SelectedOption 0,0 28x20
        |outline SelectedOptionEdge/ThinLineWidth 0,0 28x20
        |text "Go" 8,13 12px SelectedOptionText/Text
        |outline Divider/ThinLineWidth 0,28 28x20
        |text "Go" 8,41 12px TextFaint/Text
        "#,
    );
    assert_eq!(looks(buttons, &[]), expected);
}

#[test]
fn the_theme_can_underline_only_the_enabled_on_button() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            button(1, ButtonKind::Off, true),
            button(2, ButtonKind::On, true),
            button(3, ButtonKind::On, false),
        ])
    });
    panel
        .lengths
        .set_length(LengthToken::SelectedOptionUnderlineWidth, 2.0);
    let expected = lines(
        r#"
        |text "Go" 8,13 12px Text/Text
        |fill SelectedOptionUnderline 0,46 28x2
        |text "Go" 8,41 12px SelectedOptionText/Text
        |outline Divider/ThinLineWidth 0,56 28x20
        |text "Go" 8,69 12px TextFaint/Text
        "#,
    );
    assert_eq!(render(&panel.view().commands), expected);
}

#[test]
fn the_underline_stays_inside_an_icon_button() {
    let mut panel = fixed(|| {
        Widget::column(vec![Widget::Button(Button {
            key: Key(1),
            label: "Pin".into(),
            icon: crate::ButtonIcon::Only(crate::Icon::PIN),
            kind: ButtonKind::On,
            on_press: Some(Message::Pressed(1)),
        })])
    });
    for (width, top, height) in [(2.0, 18.0, 2.0), (24.0, 0.0, 20.0)] {
        panel
            .lengths
            .set_length(LengthToken::SelectedOptionUnderlineWidth, width);
        assert_eq!(
            super::filled(&panel.view().commands, ColorToken::SelectedOptionUnderline),
            [super::rect(0.0, top, 20.0, height)],
            "underline width {width}"
        );
    }
}

#[test]
fn a_screen_reader_hears_a_toggle_on_or_off_and_a_plain_button_as_neither() {
    let mut panel = crate::testing::Panel::new(
        (),
        |()| {
            Widget::column(vec![
                button(1, ButtonKind::On, true),
                button(2, ButtonKind::Quiet, true),
                button(3, ButtonKind::Secondary, true),
                button(4, ButtonKind::Off, true),
                #[cfg(feature = "decorations")]
                button(5, ButtonKind::Danger, true),
                #[cfg(feature = "decorations")]
                button(6, ButtonKind::Link, true),
                #[cfg(feature = "decorations")]
                button(7, ButtonKind::StrongQuiet, true),
            ])
        },
        |(), _| {},
    );
    let tree = panel.tree();
    let mut checked = Vec::new();
    let mut stack = vec![&tree];
    while let Some(node) = stack.pop() {
        if node.role == achart_draw::semantic::Role::Button {
            checked.push((node.id, node.states.checked));
        }
        stack.extend(node.children.iter());
    }
    checked.sort_unstable();
    assert_eq!(
        checked,
        [
            (1, Some(true)),
            (2, None),
            (3, None),
            (4, Some(false)),
            #[cfg(feature = "decorations")]
            (5, None),
            #[cfg(feature = "decorations")]
            (6, None),
            #[cfg(feature = "decorations")]
            (7, None)
        ]
    );
}

#[test]
fn a_button_is_as_wide_as_its_label_in_the_weight_it_draws_in() {
    let mut primary = fixed(|| Widget::row(vec![button(1, ButtonKind::Primary, true)]));
    primary.measure.label_extra.set(1.0);
    assert_eq!(
        number(drawn_width(&mut primary)),
        "30",
        "two characters of 7 in `weight.label`"
    );

    let mut plain = fixed(|| Widget::row(vec![button(1, ButtonKind::Secondary, true)]));
    plain.measure.label_extra.set(1.0);
    assert_eq!(
        number(drawn_width(&mut plain)),
        "28",
        "of 6 in `weight.text`"
    );
    plain.ui.set_roles(label_buttons());
    assert_eq!(
        number(drawn_width(&mut plain)),
        "30",
        "in the roles' weight"
    );

    let menu = |label_extra: f32| {
        let mut panel = fixed(|| Widget::row(vec![Widget::menu_button(Key(1), "Go", Vec::new())]));
        panel.measure.label_extra.set(label_extra);
        panel.ui.set_roles(label_buttons());
        drawn_width(&mut panel)
    };
    assert_eq!(number(menu(1.0) - menu(0.0)), "2", "a menu's button");
}

/// Roles for a page whose plain buttons are in `weight.label`.
fn label_buttons() -> Roles {
    Roles {
        button_weight: WeightToken::Label,
        ..Roles::default()
    }
}

/// The width of the fill or outline that the button in `panel` draws.
fn drawn_width(panel: &mut crate::testing::Panel<()>) -> f32 {
    let commands = panel.view().commands;
    commands
        .iter()
        .find_map(|command| match command {
            Command::StrokeRects { rects, .. } | Command::FillRects { rects, .. } => {
                rects.first().map(|rect| rect.width)
            }
            Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .unwrap()
}

#[cfg(feature = "row-parts")]
#[test]
fn a_group_label_is_muted_in_the_label_weight() {
    let shown = looks(
        || Widget::column(vec![Widget::styled("Recent", TextStyle::GroupLabel)]),
        &[],
    );
    assert_eq!(shown, "text \"Recent\" 0,9 12px TextMuted/Label\n");
}

#[test]
fn a_wide_button_centres_its_label() {
    let mut panel = fixed(|| Widget::column(vec![button(1, ButtonKind::Secondary, true)]));
    panel.area.width = 10.0;
    // Narrower than its label, the label starts at the left edge rather than before it.
    let expected = lines(
        r#"
        |outline Border/ThinLineWidth 0,0 10x20
        |text "Go" 0,13 12px Text/Text
        "#,
    );
    assert_eq!(render(&panel.view().commands), expected);
}

fn checkbox(key: u64, look: CheckLook, checked: bool, enabled: bool) -> Widget<'static, Message> {
    Widget::Checkbox(Checkbox {
        key: Key(key),
        label: "On".into(),
        checked,
        look,
        on_toggle: enabled.then(|| Handler::new(Message::Toggled)),
    })
}

#[test]
fn checkboxes_and_switches_show_their_state() {
    let checks = || {
        Widget::column(vec![
            checkbox(1, CheckLook::Box, false, true),
            checkbox(2, CheckLook::Box, true, true),
            checkbox(3, CheckLook::Box, true, false),
            checkbox(4, CheckLook::Switch, true, true),
            checkbox(5, CheckLook::Switch, false, true),
            checkbox(6, CheckLook::Switch, true, false),
            checkbox(7, CheckLook::Box, false, false),
        ])
    };
    let expected = lines(
        r#"
        |fill Hover 0,0 12x12
        |outline Border/ThinLineWidth 0,0 12x12
        |text "On" 16,9 12px Text/Text
        |fill Accent 0,20 12x12
        |line OnAccent/LineWidth 3,26 5.04,28.16 9,23.84
        |text "On" 16,29 12px Text/Text
        |fill TextFaint 0,40 12x12
        |line OnAccent/LineWidth 3,46 5.04,48.16 9,43.84
        |text "On" 16,49 12px TextFaint/Text
        |fill Accent 0,60 24x12
        |fill OnAccent 14,62 8x8
        |text "On" 28,69 12px Text/Text
        |fill Track 0,80 24x12
        |outline Border/ThinLineWidth 0,80 24x12
        |fill TextMuted 2,82 8x8
        |text "On" 28,89 12px Text/Text
        |fill Track 0,100 24x12
        |fill TextFaint 14,102 8x8
        |text "On" 28,109 12px TextFaint/Text
        |outline Divider/ThinLineWidth 0,120 12x12
        |text "On" 16,129 12px TextFaint/Text
        "#,
    );
    assert_eq!(looks(checks, &[moved(5.0, 5.0)]), expected);
}

#[test]
fn a_checkbox_label_wraps_beside_its_mark() {
    let mut panel = fixed(|| {
        Widget::Checkbox(Checkbox {
            key: Key(1),
            label: "send live orders".into(),
            checked: true,
            look: CheckLook::Box,
            on_toggle: Some(Handler::new(Message::Toggled)),
        })
    });
    // The mark and its gap take 16 pixels, leaving 11 characters of 6 a line.
    panel.area.width = 16.0 + 66.0;
    let expected = lines(
        r#"
        |fill Accent 0,0 12x12
        |line OnAccent/LineWidth 3,6 5.04,8.16 9,3.84
        |text "send live" 16,9 12px Text/Text
        |text "orders" 16,21 12px Text/Text
        "#,
    );
    assert_eq!(render(&panel.view().commands), expected);
    let tree = panel.tree();
    let height = tree.children.first().map(|node| node.rect.height);
    assert_eq!(height, Some(24.0), "two lines tall");
    let mut exact = fixed(|| Widget::checkbox(Key(1), "abcdef ghijk", true, Message::Toggled));
    // 12 characters, one more than fit beside the mark and its gap.
    exact.area.width = 16.0 + 66.0;
    let tree = exact.tree();
    let height = tree.children.first().map(|node| node.rect.height);
    assert_eq!(
        height,
        Some(24.0),
        "the mark's width and gap leave 11 characters"
    );
}

#[test]
fn a_swatch_fills_its_square_with_its_colour() {
    let swatches = || {
        let swatch = |key, enabled: bool| {
            Widget::Swatch(Swatch {
                key: Key(key),
                paint: ColorToken::Series2.into(),
                label: "Series 2".into(),
                on_press: enabled.then_some(Message::Pressed(1)),
            })
        };
        Widget::column(vec![swatch(1, true), swatch(2, false)])
    };
    let expected = lines(
        r#"
        |fill Hover 0,0 64x12
        |fill Series2 0,0 12x12
        |outline Border/ThinLineWidth 0,0 12x12
        |text "Series 2" 16,9 12px Text/Text
        |outline Focus/FocusWidth 0,0 64x12
        |fill Series2 0,20 12x12
        |outline Divider/ThinLineWidth 0,20 12x12
        |text "Series 2" 16,29 12px TextFaint/Text
        "#,
    );
    assert_eq!(
        looks(swatches, &[moved(5.0, 5.0), key(NamedKey::Tab)]),
        expected
    );
    let disabled = looks(swatches, &[moved(5.0, 25.0)]);
    assert!(
        !disabled.contains("Hover"),
        "no hover on a disabled swatch:\n{disabled}"
    );
}

#[cfg(feature = "decorations")]
#[test]
fn a_title_a_lead_and_a_label_stand_out_and_small_strong_text_is_muted() {
    let texts = || {
        Widget::column(vec![
            Widget::styled("Width", TextStyle::Label),
            Widget::styled("Length", TextStyle::Lead),
            Widget::styled("Average", TextStyle::Title),
            Widget::styled("Inputs", TextStyle::SmallStrong),
        ])
    };
    let shown = looks(texts, &[]);
    assert!(shown.contains("12px Text/Label\n"), "{shown}");
    assert!(shown.contains("14px Text/Label\n"), "{shown}");
    assert!(shown.contains("16px Text/Strong\n"), "{shown}");
    assert!(shown.contains("11px TextMuted/Strong\n"), "{shown}");
}

#[cfg(feature = "decorations")]
#[test]
fn a_tags_style_picks_its_text_and_its_outline() {
    fn tag(style: TextStyle) -> Widget<'static, Message> {
        Widget::row(vec![Widget::styled("Tag", style)])
    }
    let shown = looks(|| tag(TextStyle::Tag), &[]);
    assert!(
        shown.contains("TextMuted/Text") && shown.contains("line Border/"),
        "{shown}"
    );
    let shown = looks(|| tag(TextStyle::StrongTag), &[]);
    assert!(
        shown.contains(" Text/Text") && shown.contains("line TextMuted/"),
        "{shown}"
    );
    let shown = looks(|| tag(TextStyle::DangerTag), &[]);
    assert!(
        shown.contains("DownText/Text") && shown.contains("line Danger/"),
        "{shown}"
    );
}

#[cfg(feature = "decorations")]
#[test]
fn code_is_small_muted_text_in_the_monospace_font_on_the_baseline_of_body_text() {
    let mut panel = fixed(|| {
        Widget::row(vec![
            Widget::styled("A", TextStyle::Body),
            Widget::styled("B", TextStyle::Small),
            Widget::styled("C", TextStyle::Code),
        ])
    });
    let commands = panel.view().commands;
    let text = |wanted: &str| {
        commands
            .iter()
            .find(|command| matches!(command, Command::Text { content, .. } if content == wanted))
            .cloned()
            .expect("drawn")
    };
    let (Command::Text { origin: body, .. }, Command::Text { font: small, .. }) =
        (text("A"), text("B"))
    else {
        panic!("not text");
    };
    assert_eq!(small, FontToken::Ui.into());
    let Command::Text {
        origin,
        size,
        color,
        font,
        weight,
        ..
    } = text("C")
    else {
        panic!("not text");
    };
    assert_eq!(font, FontToken::Mono.into());
    assert_eq!(
        (size, weight),
        (Length::Pixels(11.0), WeightToken::Text.into())
    );
    assert_eq!(color, ColorToken::TextMuted.into());
    assert_eq!(origin.y.to_bits(), body.y.to_bits());
}

#[cfg(feature = "decorations")]
#[test]
fn a_swatch_field_shows_its_colour_its_name_and_an_arrow() {
    let fields = || {
        let field = |key, name: &'static str, enabled: bool| {
            Widget::SwatchField(crate::SwatchField {
                key: Key(key),
                paint: ColorToken::Series2.into(),
                name: name.into(),
                label: "Line colour".into(),
                on_press: enabled.then_some(Message::Pressed(1)),
            })
        };
        Widget::column(vec![field(1, "Up", true), field(2, "Selected row", false)])
    };
    // 7.4 text sizes of 12 pixels are 89 wide. The long name needs 16 for the square, 72 for
    // itself, 8 for the arrow and 8 after each.
    let expected = lines(
        r#"
        |fill Hover 0,0 89x20
        |outline Border/ThinLineWidth 0,0 89x20
        |fill Series2 4,4 12x12
        |outline Hover/ThinLineWidth 4,4 12x12
        |text "Up" 24,13 12px Text/Text
        |line TextMuted/ThinLineWidth 73,8 77,12 81,8
        |outline Focus/FocusWidth 0,0 89x20
        |outline Divider/ThinLineWidth 0,28 120x20
        |fill Series2 4,32 12x12
        |outline Hover/ThinLineWidth 4,32 12x12
        |text "Selected row" 24,41 12px TextFaint/Text
        |line TextMuted/ThinLineWidth 104,36 108,40 112,36
        "#,
    );
    assert_eq!(
        looks(fields, &[moved(5.0, 5.0), key(NamedKey::Tab)]),
        expected
    );
    let disabled = looks(fields, &[moved(5.0, 33.0)]);
    assert!(
        !disabled.contains("fill Hover"),
        "no hover on a disabled field:\n{disabled}"
    );
}

/// A dot, one that is faint and one that is disabled, 16 square and 8 apart.
#[cfg(feature = "decorations")]
fn dots() -> Widget<'static, Message> {
    let dot = |key, faint, enabled: bool| {
        Widget::Dot(crate::Dot {
            key: Key(key),
            label: "Length, changed".into(),
            faint,
            on_press: enabled.then_some(Message::Pressed(1)),
        })
    };
    Widget::column(vec![
        dot(1, false, true),
        dot(2, true, true),
        dot(3, false, false),
    ])
}

#[cfg(feature = "decorations")]
#[test]
fn a_dot_grows_under_the_pointer_and_with_focus() {
    // Drawn square, which the list can show: a radius of 0.
    let shown = |events: &[Input]| {
        let mut panel = fixed(dots);
        panel.lengths.set_length(LengthToken::LargeRadius, 0.0);
        panel.inputs(events);
        render(&panel.view().commands)
    };
    let rest = lines(
        "
        |fill TextMuted 5,5 6x6
        |fill TextFaint 5,29 6x6
        |fill TextFaint 5,53 6x6
        ",
    );
    assert_eq!(shown(&[]), rest);
    let hovered = lines(
        "
        |fill Hover 0,0 16x16
        |fill Text 4,4 8x8
        |fill TextFaint 5,29 6x6
        |fill TextFaint 5,53 6x6
        ",
    );
    assert_eq!(shown(&[moved(1.0, 1.0)]), hovered);
    let focused = lines(
        "
        |fill Text 4,4 8x8
        |outline Focus/FocusWidth 0,0 16x16
        |fill TextFaint 5,29 6x6
        |fill TextFaint 5,53 6x6
        ",
    );
    assert_eq!(shown(&[key(NamedKey::Tab)]), focused);
    assert_eq!(shown(&[moved(1.0, 49.0)]), rest, "a disabled one stays");
}

#[cfg(feature = "decorations")]
#[test]
fn a_faint_dot_takes_a_press_and_a_disabled_one_does_not() {
    let mut panel = fixed(dots);
    let click = |y| [press(1.0, y), crate::testing::release(1.0, y)];
    assert_eq!(panel.inputs(&click(25.0)), [Message::Pressed(1)], "faint");
    assert_eq!(panel.inputs(&click(49.0)), [], "disabled");
    let tree = panel.tree();
    let states: Vec<_> = tree
        .children
        .iter()
        .flat_map(|column| &column.children)
        .map(|node| (node.role, node.name.as_str(), node.states.disabled))
        .collect();
    let button = achart_draw::semantic::Role::Button;
    let name = "Length, changed";
    assert_eq!(
        states,
        [
            (button, name, false),
            (button, name, false),
            (button, name, true)
        ]
    );
}

#[test]
fn a_widget_is_found_where_it_is_drawn() {
    let tree = Widget::column(vec![
        Widget::button(Key(1), "a", Message::Pressed(1)),
        Widget::button(Key(2), "b", Message::Pressed(2)),
    ]);
    let mut panel = fixed(|| Widget::text(""));
    panel.view();
    let mut place = |key| panel.ui.rect_of(&tree, key, &panel.lengths, &panel.measure);
    let second = Rect {
        x: 0.0,
        y: 28.0,
        width: 22.0,
        height: 20.0,
    };
    assert_eq!(place(Key(2)), Some(second));
    assert_eq!(place(Key(3)), None);
}

/// A tile in use and one that isn't, 16 square and 8 apart, and one that shows its name.
#[cfg(feature = "decorations")]
fn tiles() -> Widget<'static, Message> {
    let tile = |key, shows_name, tick: Option<ColorToken>| {
        Widget::SwatchTile(crate::SwatchTile {
            key: Key(key),
            paint: ColorToken::Series2.into(),
            name: "Series 2".into(),
            shows_name,
            tick: tick.map(Into::into),
            on_press: Message::Pressed(1),
        })
    };
    Widget::column(vec![
        tile(1, false, Some(ColorToken::OnAccent)),
        tile(2, false, None),
        tile(3, true, None),
    ])
}

#[cfg(feature = "decorations")]
#[test]
fn a_swatch_tile_shows_its_colour_a_tick_and_its_name() {
    let expected = lines(
        r#"
        |fill Series2 0,0 16x16
        |outline Text/ThinLineWidth 0,0 16x16
        |line OnAccent/LineWidth 4.8,8.32 7.04,10.56 11.2,5.76
        |outline Focus/FocusWidth 0,0 16x16
        |fill Series2 0,24 16x16
        |outline Hover/ThinLineWidth 0,24 16x16
        |fill Series2 0,48 16x16
        |outline Hover/ThinLineWidth 0,48 16x16
        |text "Series 2" 24,59 12px Text/Text
        "#,
    );
    assert_eq!(
        looks(tiles, &[key(NamedKey::Tab), moved(5.0, 5.0)]),
        expected
    );
    let named = looks(tiles, &[moved(40.0, 50.0)]);
    // The square, its name and 8 on each side of that.
    assert!(named.contains("fill Hover 0,48 80x16\n"), "{named}");
    assert!(!named.contains("outline Text"), "{named}");
}

#[cfg(feature = "decorations")]
#[test]
fn a_swatch_tile_is_a_button_that_says_whether_it_is_in_use() {
    let mut panel = fixed(tiles);
    let tree = panel.tree();
    let nodes: Vec<_> = tree
        .children
        .iter()
        .flat_map(|column| &column.children)
        .map(|node| (node.role, node.name.as_str(), node.states.selected))
        .collect();
    let button = achart_draw::semantic::Role::Button;
    assert_eq!(
        nodes,
        [
            (button, "Series 2", true),
            (button, "Series 2", false),
            (button, "Series 2", false)
        ]
    );
    let click = [press(5.0, 30.0), crate::testing::release(5.0, 30.0)];
    assert_eq!(panel.inputs(&click), [Message::Pressed(1)]);
}

#[cfg(feature = "decorations")]
#[test]
fn a_swatch_field_opens_its_picker_and_says_its_colour() {
    fn field(enabled: bool) -> Widget<'static, Message> {
        Widget::SwatchField(crate::SwatchField {
            key: Key(1),
            paint: ColorToken::Series2.into(),
            name: "Series 2".into(),
            label: "Line colour".into(),
            on_press: enabled.then_some(Message::Pressed(1)),
        })
    }
    let click = [press(5.0, 5.0), crate::testing::release(5.0, 5.0)];
    let mut panel = fixed(|| field(true));
    let tree = panel.tree();
    let [node] = tree.children.as_slice() else {
        panic!("the field alone: {tree:?}");
    };
    assert_eq!(
        (node.role, node.name.as_str(), node.value.as_str()),
        (
            achart_draw::semantic::Role::Button,
            "Line colour",
            "Series 2"
        )
    );
    assert!(!node.states.disabled);
    assert_eq!(panel.inputs(&click), [Message::Pressed(1)]);
    let mut disabled = fixed(|| field(false));
    let tree = disabled.tree();
    let [node] = tree.children.as_slice() else {
        panic!("the field alone: {tree:?}");
    };
    assert!(node.states.disabled);
    assert_eq!(disabled.inputs(&click), []);
}

fn dropdown(key: u64, enabled: bool) -> Widget<'static, Message> {
    Widget::Dropdown(Choices {
        key: Key(key),
        options: options(&["close", "open"]),
        selected: 1,
        sends_shown: false,
        label: "Source".into(),
        on_select: enabled.then(|| Handler::new(Message::Chose)),
    })
}

/// The commands of an open list after the pieces of its shadow.
fn after_shadow(commands: &[Command]) -> &[Command] {
    let is_shadow = |command: &Command| {
        matches!(command, Command::Clip { commands, .. }
            if matches!(commands[..], [Command::Shadow { .. }]))
    };
    let pieces = commands
        .iter()
        .take_while(|command| is_shadow(command))
        .count();
    assert!(pieces > 0, "a shadow first: {commands:?}");
    &commands[pieces..]
}

#[test]
fn a_dropdown_shows_its_choice_and_an_arrow() {
    let dropdowns = || Widget::column(vec![dropdown(1, true), dropdown(2, false)]);
    let expected = lines(
        r#"
        |fill Hover 0,0 58x20
        |outline Border/ThinLineWidth 0,0 58x20
        |text "open" 8,13 12px Text/Text
        |line TextMuted/ThinLineWidth 42,8 46,12 50,8
        |outline Divider/ThinLineWidth 0,28 58x20
        |text "open" 8,41 12px TextFaint/Text
        |line TextMuted/ThinLineWidth 42,36 46,40 50,36
        "#,
    );
    assert_eq!(looks(dropdowns, &[moved(5.0, 5.0)]), expected);
    let mut open = fixed(|| dropdown(1, true));
    open.inputs(&[press(5.0, 5.0), moved(5.0, 30.0)]);
    // Square corners, to compare the places.
    open.lengths.set_length(LengthToken::LargeRadius, 0.0);
    let popover = open
        .view()
        .popover
        .map(|popover| popover.commands)
        .unwrap_or_default();
    let expected = lines(
        r#"
        |fill surface+0 0,26 78x48
        |outline Divider/ThinLineWidth 0,26 78x48
        |fill Hover 4,30 70x20
        |clip 36,30 30x20 by 0,0
        |  text "close" 36,43 12px Text/Text
        |fill SelectedRow 4,50 70x20
        |line SelectedRowText/IconLineWidth 15,60 18,63 24,56
        |clip 36,50 30x20 by 0,0
        |  text "open" 36,63 12px SelectedRowText/Selected
        "#,
    );
    assert_eq!(
        render(after_shadow(&popover)),
        expected,
        "on its own surface, the choice selected"
    );
}

#[test]
fn an_open_lists_corners_and_its_rows_corners_are_round() {
    let mut open = fixed(|| dropdown(1, true));
    open.lengths.set_length(LengthToken::SmallRadius, 4.0);
    open.inputs(&[press(5.0, 5.0), moved(5.0, 30.0)]);
    let popover = open.view().popover.expect("open");
    let shapes: Vec<String> = render(after_shadow(&popover.commands))
        .lines()
        .map(|line| line.split(' ').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        shapes,
        [
            "triangles surface+0",
            "line Divider/ThinLineWidth",
            "triangles Hover",
            "clip 36,30",
            " ",
            "triangles SelectedRow",
            "line SelectedRowText/IconLineWidth",
            "clip 36,50",
            " ",
        ]
    );
}

#[test]
fn the_fills_of_two_rows_meet_when_a_row_is_no_whole_number_of_pixels_high() {
    for radius in [0.0, 4.0] {
        let mut open = fixed(|| dropdown(1, true));
        open.lengths.set_length(LengthToken::SmallRadius, radius);
        // Rows 20.5 high, from 31.125 and 51.625.
        open.lengths.set_length(LengthToken::SmallSpace, 4.25);
        open.inputs(&[press(5.0, 5.0), moved(5.0, 40.0)]);
        let popover = open.view().popover.expect("open");
        let ends = |token: ColorToken| -> (f32, f32) {
            let ys: Vec<f32> = popover
                .commands
                .iter()
                .flat_map(|command| match command {
                    Command::FillTriangles { color, triangles } if *color == token.into() => {
                        triangles.iter().flatten().map(|p| p.y).collect()
                    }
                    Command::FillRects { color, rects } if *color == token.into() => {
                        rects.iter().flat_map(|r| [r.y, r.y + r.height]).collect()
                    }
                    Command::FillRects { .. }
                    | Command::FillTriangles { .. }
                    | Command::Segments { .. }
                    | Command::Polyline { .. }
                    | Command::StrokeRects { .. }
                    | Command::Text { .. }
                    | Command::Clip { .. }
                    | Command::Shadow { .. } => Vec::new(),
                })
                .collect();
            (
                ys.iter().copied().fold(f32::INFINITY, f32::min),
                ys.iter().copied().fold(f32::NEG_INFINITY, f32::max),
            )
        };
        let rows = [ends(ColorToken::Hover), ends(ColorToken::SelectedRow)];
        assert_eq!(rows, [(31.0, 52.0), (52.0, 72.0)], "{radius}");
    }
}

#[test]
fn a_disabled_segmented_control_draws_its_options_faint() {
    let segmented = || {
        Widget::Segmented(Choices {
            key: Key(1),
            options: options(&["a", "b"]),
            selected: 0,
            sends_shown: false,
            label: "S".into(),
            on_select: None,
        })
    };
    let expected = lines(
        r#"
        |fill Track 0,0 44x20
        |fill SelectedOption 0,0 22x20
        |outline Divider/ThinLineWidth 0,0 22x20
        |text "a" 8,13 12px TextFaint/Selected
        |text "b" 30,13 12px TextFaint/Text
        "#,
    );
    assert_eq!(
        looks(segmented, &[moved(30.0, 5.0)]),
        expected,
        "no hover either"
    );
}

#[test]
fn a_text_field_clips_its_text_and_draws_the_selection_and_caret_while_focused() {
    let fields = || {
        let mut off = Widget::text_field(Key(2), "B", "off", Message::Typed);
        if let Widget::TextField(field) = &mut off {
            field.on_change = None;
        }
        Widget::column(vec![
            Widget::text_field(Key(1), "A", "abc", Message::Typed),
            off,
        ])
    };
    let expected = lines(
        r#"
        |fill Hover 0,0 300x20
        |outline Border/ThinLineWidth 0,0 300x20
        |clip 4,0 292x20 by 0,0
        |  fill SelectedRow 8,4 18x12
        |  clip 0,0 300x20 by 0,0
        |    text "abc" 8,13 12px SelectedRowText/Text
        |  fill Text 26,4 1x12
        |outline Focus/FocusWidth 0,0 300x20
        |outline Divider/ThinLineWidth 0,28 300x20
        |clip 4,28 292x20 by 0,0
        |  text "off" 8,41 12px TextFaint/Text
        "#,
    );
    assert_eq!(
        looks(fields, &[key(NamedKey::Tab), moved(5.0, 5.0)]),
        expected
    );
}

/// What a focused field 300 wide that holds `abcd` draws inside its box, after `inputs`. Its text
/// starts at 8, and a character is 6 wide.
fn field_text(inputs: &[Input]) -> String {
    let field = || {
        Widget::column(vec![Widget::text_field(
            Key(1),
            "A",
            "abcd",
            Message::Typed,
        )])
    };
    let drawn = looks(field, inputs);
    let mut inside = String::new();
    for line in drawn.lines().filter_map(|line| line.strip_prefix("  ")) {
        inside.push_str(line);
        inside.push('\n');
    }
    inside
}

#[test]
fn only_the_selected_part_of_a_fields_text_takes_the_selected_rows_colour() {
    let left = || key(NamedKey::ArrowLeft);
    let extend = |named| key_with(named, Modifiers::SHIFT);
    let home = || key(NamedKey::Home);
    // From after `a` to before `d`. Every part is the whole text at the same place.
    let middle = field_text(&[
        key(NamedKey::Tab),
        home(),
        key(NamedKey::ArrowRight),
        extend(NamedKey::ArrowRight),
        extend(NamedKey::ArrowRight),
    ]);
    assert_eq!(
        middle,
        lines(
            r#"
            |fill SelectedRow 14,4 12x12
            |clip 0,0 14x20 by 0,0
            |  text "abcd" 8,13 12px Text/Text
            |clip 14,0 12x20 by 0,0
            |  text "abcd" 8,13 12px SelectedRowText/Text
            |clip 26,0 274x20 by 0,0
            |  text "abcd" 8,13 12px Text/Text
            |fill Text 26,4 1x12
            "#
        )
    );
    // Backwards from the end, so the caret is at the start, on the highlight.
    let backwards = field_text(&[
        key(NamedKey::Tab),
        key(NamedKey::End),
        extend(NamedKey::ArrowLeft),
        extend(NamedKey::ArrowLeft),
    ]);
    assert_eq!(
        backwards,
        lines(
            r#"
            |fill SelectedRow 20,4 12x12
            |clip 0,0 20x20 by 0,0
            |  text "abcd" 8,13 12px Text/Text
            |clip 20,0 280x20 by 0,0
            |  text "abcd" 8,13 12px SelectedRowText/Text
            |fill SelectedRowText 20,4 1x12
            "#
        )
    );
    // The arrow leaves the caret at the start, with nothing selected.
    let nothing = field_text(&[key(NamedKey::Tab), left()]);
    assert_eq!(
        nothing,
        lines(
            r#"
            |text "abcd" 8,13 12px Text/Text
            |fill Text 8,4 1x12
            "#
        )
    );
}

#[test]
fn a_selected_number_leaves_its_unit_alone() {
    let mut panel = fixed(|| Widget::column(vec![number_field(1, true, "%")]));
    panel.input(&key(NamedKey::Tab));
    let drawn = render(&panel.view().commands);
    let ink = |text: &str| {
        let line = drawn.lines().find(|line| line.contains(text));
        line.and_then(|line| line.rsplit(' ').next())
    };
    assert_eq!(ink("text \"2.5\""), Some("SelectedRowText/Text"), "{drawn}");
    assert_eq!(ink("text \"%\""), Some("TextMuted/Text"), "{drawn}");
}

fn number_field(key: u64, enabled: bool, unit: &'static str) -> Widget<'static, Message> {
    Widget::NumberField(NumberField {
        key: Key(key),
        value: 2.5,
        sends_shown: false,
        min: 0.0,
        max: 10.0,
        step: 0.5,
        unit: unit.into(),
        label: "N".into(),
        on_change: enabled.then(|| Handler::new(Message::Number)),
    })
}

#[test]
fn a_number_field_is_one_outline_round_its_buttons_number_and_unit() {
    let numbers = || Widget::column(vec![number_field(1, true, "%"), number_field(2, false, "")]);
    // A button of 16, a box of 3.25 text sizes, 39, the unit and 8 after it, 14, and a button.
    // The number ends 4 before the box does.
    let expected = lines(
        r#"
        |fill Hover 0,0 85x20
        |fill Hover 0,0 16x20
        |lines Text/ThinLineWidth 3.5,10-12.5,10
        |lines TextMuted/ThinLineWidth 72.5,10-81.5,10 77,5.5-77,14.5
        |lines Divider/ThinLineWidth 16,0-16,20 69,0-69,20
        |outline Border/ThinLineWidth 0,0 85x20
        |clip 29,0 24x20 by 0,0
        |  text "2.5" 33,13 12px Text/Text
        |text "%" 55,12.75 11px TextMuted/Text
        |lines TextFaint/ThinLineWidth 3.5,38-12.5,38
        |lines TextFaint/ThinLineWidth 58.5,38-67.5,38 63,33.5-63,42.5
        |lines Divider/ThinLineWidth 16,28-16,48 55,28-55,48
        |outline Divider/ThinLineWidth 0,28 71x20
        |clip 29,28 24x20 by 0,0
        |  text "2.5" 33,41 12px TextFaint/Text
        "#,
    );
    assert_eq!(looks(numbers, &[moved(5.0, 5.0)]), expected);
}

#[test]
fn a_number_field_drops_its_unit_before_its_number() {
    let unit_in = |width| {
        let mut panel = fixed(|| number_field(1, true, "%"));
        panel.area.width = width;
        render(&panel.view().commands).contains("\"%\"")
    };
    // The number's 39, two buttons of 16 and the unit's 14.
    assert!(unit_in(85.0));
    assert!(!unit_in(84.0));
}

#[test]
fn a_list_draws_the_rows_it_shows_with_the_selected_rows_mark_and_the_rules() {
    let list = || {
        Widget::List(List {
            key: Key(1),
            rows: crate::testing::rows("r", 5),
            selected: Some(1),
            shown: 3,
            label: "L".into(),
            on_select: Some(Handler::new(Message::Selected)),
        })
    };
    // Scrolled half a row: row 0 shows in part, and row 3 too.
    let expected = lines(
        r#"
        |clip 0,0 300x60 by 0,0
        |  text "r0" 8,3 12px Text/Text
        |  fill SelectedRow 0,10 300x20
        |  fill SelectedRowMark 0,10 2x20
        |  text "r1" 8,23 12px SelectedRowText/Selected
        |  fill Hover 0,30 300x20
        |  text "r2" 8,43 12px Text/Text
        |  text "r3" 8,63 12px Text/Text
        |  lines ListRule/ThinLineWidth 0,10-300,10 0,30-300,30 0,50-300,50 0,70-300,70
        "#,
    );
    assert_eq!(
        looks(list, &[moved(5.0, 45.0), wheel(5.0, 5.0, -0.5)]),
        expected
    );
}

#[test]
fn a_scroll_area_its_content_fits_draws_no_thumb() {
    let fits = || {
        Widget::Scroll(Scroll {
            key: Key(9),
            height: 12.0,
            child: Box::new(Widget::text("a")),
        })
    };
    let expected = lines(
        r#"
        |clip 0,0 300x12 by 0,0
        |  text "a" 0,9 12px Text/Text
        "#,
    );
    assert_eq!(looks(fits, &[]), expected);
}

#[test]
fn a_list_without_a_mark_and_a_thicker_focus_ring() {
    let mut panel = fixed(|| {
        Widget::List(List {
            key: Key(1),
            rows: crate::testing::rows("r", 1),
            selected: Some(0),
            shown: 1,
            label: "L".into(),
            on_select: Some(Handler::new(Message::Selected)),
        })
    });
    panel
        .lengths
        .set_length(LengthToken::SelectedRowMarkWidth, 0.0);
    panel.lengths.set_length(LengthToken::FocusWidth, 3.0);
    panel.inputs(&[key(NamedKey::Tab)]);
    let expected = lines(
        r#"
        |clip 3,3 294x20 by 0,0
        |  fill SelectedRow 3,3 294x20
        |  text "r0" 11,16 12px SelectedRowText/Selected
        |  lines ListRule/ThinLineWidth 3,23-297,23
        |outline Focus/FocusWidth 0,0 300x26
        "#,
    );
    assert_eq!(
        render(&panel.view().commands),
        expected,
        "no mark, and the tree 3 in so its ring of 3 fits the panel"
    );
}

#[test]
fn a_scroll_area_clips_its_content_and_draws_a_thumb_for_where_it_is() {
    let scroll = || {
        Widget::Scroll(Scroll {
            key: Key(9),
            height: 30.0,
            child: Box::new(Widget::column(vec![
                Widget::text("a"),
                Widget::Divider,
                Widget::text("b"),
                Widget::text("c"),
            ])),
        })
    };
    // 61 pixels of content scrolled 10 in an area of 30: the thumb is 30 * 30 / 61 tall, and
    // 30 * 10 / 61 down.
    let expected = lines(
        r#"
        |clip 0,0 300x30 by 0,0
        |  text "a" 0,-1 12px Text/Text
        |  lines Divider/ThinLineWidth 0,10.5-300,10.5
        |  text "b" 0,28 12px Text/Text
        |  text "c" 0,48 12px Text/Text
        |fill Border 296,4.92 4x14.75
        "#,
    );
    assert_eq!(looks(scroll, &[wheel(5.0, 5.0, -0.5)]), expected);
}

#[test]
fn a_toggle_that_is_off_looks_like_a_quiet_button_hovered_or_not() {
    /// A text button and an icon-only one of `kind`, each enabled, then a disabled text one.
    fn set(kind: ButtonKind) -> Widget<'static, Message> {
        let icon_only = Widget::Button(Button {
            key: Key(3),
            label: "Pin".into(),
            icon: crate::ButtonIcon::Only(crate::Icon::PIN),
            kind,
            on_press: Some(Message::Pressed(3)),
        });
        Widget::column(vec![
            button(1, kind, true),
            icon_only,
            button(2, kind, false),
        ])
    }
    let hover_text = [moved(4.0, 4.0)];
    let hover_icon = [moved(4.0, 32.0)];
    for (events, case) in [
        (&[][..], "not hovered"),
        (&hover_text[..], "the text button hovered"),
        (&hover_icon[..], "the icon hovered"),
    ] {
        assert_eq!(
            looks(|| set(ButtonKind::Off), events),
            looks(|| set(ButtonKind::Quiet), events),
            "{case}"
        );
    }
}

#[cfg(feature = "button-shortcuts")]
mod shortcuts {
    use super::*;
    use crate::{ButtonIcon, Icon, testing::release};

    fn remove(
        icon: ButtonIcon,
        shortcut: &'static str,
        on_press: Option<Message>,
    ) -> Widget<'static, Message> {
        Widget::ButtonWithShortcut(
            Button {
                key: Key(7),
                label: "Remove".into(),
                icon,
                kind: ButtonKind::Destructive,
                on_press,
            },
            shortcut.into(),
        )
    }

    #[test]
    fn shortcut_shares_the_button_hit_area_and_accessible_node() {
        let mut panel = fixed(|| remove(ButtonIcon::None, "⌘⌫", Some(Message::Pressed(7))));
        let expected = lines(
            r#"
            |outline Down/ThinLineWidth 0,0 68x20
            |text "Remove" 8,13 12px DownText/Text
            |text "⌘⌫" 48,13 12px TextMuted/Text
        "#,
        );
        assert_eq!(render(&panel.view().commands), expected);
        let tree = panel.tree();
        let [node] = tree.children.as_slice() else {
            panic!("one button")
        };
        assert_eq!(node.role, achart_draw::semantic::Role::Button);
        assert_eq!(node.id, 7);
        assert_eq!(node.name, "Remove");
        assert_eq!(node.value, "⌘⌫");
        assert!(!node.states.disabled);
        assert_eq!(
            panel.inputs(&[
                key(NamedKey::Tab),
                key(NamedKey::Enter),
                key(NamedKey::Space),
                press(55.0, 5.0),
                release(55.0, 5.0)
            ]),
            [
                Message::Pressed(7),
                Message::Pressed(7),
                Message::Pressed(7)
            ]
        );
    }

    fn hint(id: u32, kind: ButtonKind) -> Widget<'static, Message> {
        Widget::ButtonWithShortcut(
            Button {
                key: Key(u64::from(id)),
                label: "Go".into(),
                icon: ButtonIcon::None,
                kind,
                on_press: Some(Message::Pressed(id)),
            },
            "G".into(),
        )
    }

    #[test]
    fn shortcuts_on_filled_buttons_use_the_labels_contrast_colour() {
        let mut panel =
            fixed(|| Widget::column(vec![hint(1, ButtonKind::Primary), hint(2, ButtonKind::On)]));
        let expected = lines(
            r#"
            |fill Accent 0,0 38x20
            |text "Go" 8,13 12px OnAccent/Label
            |text "G" 24,13 12px OnAccent/Text
            |fill SelectedOption 0,28 38x20
            |outline SelectedOptionEdge/ThinLineWidth 0,28 38x20
            |text "Go" 8,41 12px SelectedOptionText/Text
            |text "G" 24,41 12px SelectedOptionText/Text
            "#,
        );
        assert_eq!(render(&panel.view().commands), expected);

        panel.input(&moved(5.0, 5.0));
        panel
            .lengths
            .set_length(LengthToken::SelectedOptionUnderlineWidth, 2.0);
        let drawn = render(&panel.view().commands);
        assert!(drawn.contains("fill AccentHover"), "{drawn}");
        assert!(
            drawn.contains(r#"text "G" 24,13 12px OnAccent/Text"#),
            "{drawn}"
        );
        assert!(
            drawn.contains(r#"text "G" 24,41 12px TextMuted/Text"#),
            "{drawn}"
        );
    }

    #[cfg(feature = "decorations")]
    #[test]
    fn only_the_label_is_underlined_or_bold_and_danger_keeps_its_contrast() {
        let mut panel = fixed(|| {
            Widget::column(vec![
                hint(1, ButtonKind::Danger),
                hint(2, ButtonKind::Link),
                hint(3, ButtonKind::StrongQuiet),
            ])
        });
        panel.input(&key(NamedKey::Tab));
        let expected = lines(
            r#"
            |fill Danger 0,0 38x20
            |text "Go" 8,13 12px OnAccent/Strong
            |outline Focus/FocusWidth 0,0 38x20
            |text "G" 24,13 12px OnAccent/Text
            |text "Go" 8,41 12px Text/Text
            |lines Text/ThinLineWidth 8,42.8-20,42.8
            |text "G" 24,41 12px TextMuted/Text
            |text "Go" 8,69 12px Text/Strong
            |text "G" 24,69 12px TextMuted/Text
            "#,
        );
        assert_eq!(render(&panel.view().commands), expected);
    }

    #[test]
    fn shortcut_keeps_the_toggle_state() {
        let mut panel = fixed(|| {
            Widget::ButtonWithShortcut(
                Button {
                    key: Key(1),
                    label: "Snap".into(),
                    icon: ButtonIcon::None,
                    kind: ButtonKind::On,
                    on_press: Some(Message::Pressed(1)),
                },
                "Ctrl+S".into(),
            )
        });
        panel.input(&key(NamedKey::Tab));
        let tree = panel.tree();
        let node = tree.children.first().expect("toggle");
        assert_eq!(node.states.checked, Some(true));
        assert_eq!(node.value, "Ctrl+S");
        assert!(node.states.focused);
        assert!(!panel.input(&crate::testing::command("s")).used);
    }

    #[test]
    fn shortcut_yields_to_the_label_when_space_runs_out() {
        let mut panel = fixed(|| remove(ButtonIcon::Before(Icon::PLUS), "⌘⌫", None));
        let full = render(&panel.view().commands);
        assert!(
            full.contains("outline Divider/ThinLineWidth 0,0 88x20"),
            "{full}"
        );
        assert!(full.contains(r#"text "Remove" 28,13 12px TextFaint/Text"#));
        assert!(full.contains(r#"text "⌘⌫" 68,13 12px TextFaint/Text"#));
        panel.area.width = 87.0;
        let narrow = render(&panel.view().commands);
        assert!(!narrow.contains("⌘⌫"));
        assert!(narrow.contains(r#"text "Remove" 35.5,13"#), "{narrow}");
        let tree = panel.tree();
        let node = tree.children.first().expect("button");
        assert_eq!(node.value, "⌘⌫");
        assert!(node.states.disabled);
    }

    #[test]
    fn empty_hints_and_icon_only_buttons_take_no_extra_space() {
        let mut empty = fixed(|| remove(ButtonIcon::None, "", None));
        let expected = lines(
            r#"
            |outline Divider/ThinLineWidth 0,0 52x20
            |text "Remove" 8,13 12px TextFaint/Text
        "#,
        );
        assert_eq!(render(&empty.view().commands), expected);
        let mut icon = fixed(|| remove(ButtonIcon::Only(Icon::PLUS), "⌘⌫", None));
        let drawn = render(&icon.view().commands);
        assert!(
            drawn.contains("outline Divider/ThinLineWidth 0,0 20x20"),
            "{drawn}"
        );
        assert!(!drawn.contains("text "));
        assert_eq!(icon.tree().children.first().expect("button").value, "⌘⌫");
    }
}

#[cfg(feature = "decorations")]
#[test]
fn small_text_tags_and_compact_labels_share_the_baseline_of_body_text() {
    let mut panel = fixed(|| {
        Widget::row(vec![
            Widget::styled("A", TextStyle::Body),
            Widget::styled("B", TextStyle::Small),
            Widget::styled("C", TextStyle::SmallStrong),
            Widget::styled("G", TextStyle::SmallBody),
            Widget::styled("D", TextStyle::StrongTag),
            button(1, ButtonKind::Quiet, true),
            button(2, ButtonKind::Name, true),
        ])
    });
    panel.ui.set_compact(true);
    let commands = panel.view().commands;
    let texts: Vec<(&str, f32, String)> = commands
        .iter()
        .filter_map(|command| match command {
            Command::Text {
                content,
                origin,
                size,
                color,
                weight,
                ..
            } => Some((
                content.as_str(),
                origin.y,
                format!("{size:?} {color:?} {weight:?}"),
            )),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    let baseline = texts[0].1;
    assert_eq!(texts.len(), 7);
    for (word, y, _) in &texts {
        assert_eq!(y.to_bits(), baseline.to_bits(), "{word}: {texts:?}");
    }
    let looks: Vec<&str> = texts.iter().map(|(_, _, look)| look.as_str()).collect();
    assert_eq!(
        looks,
        [
            "Pixels(12.0) Token(Text) Token(Text)",
            "Pixels(11.0) Token(TextMuted) Token(Text)",
            "Pixels(11.0) Token(TextMuted) Token(Strong)",
            "Pixels(11.0) Token(Text) Token(Text)",
            "Pixels(10.0) Token(Text) Token(Text)",
            "Pixels(11.0) Token(TextMuted) Token(Text)",
            "Pixels(12.0) Token(Text) Token(Label)",
        ]
    );
}

/// Every kind of button, a field and an icon in a row, some of them hovered or disabled.
#[cfg(feature = "decorations")]
fn compact_controls(compact: bool, hover: Option<Key>) -> String {
    let mut panel = fixed(|| {
        let mut close = button(9, ButtonKind::Quiet, true);
        if let Widget::Button(button) = &mut close {
            button.icon = crate::ButtonIcon::Only(crate::Icon::PLUS);
        }
        Widget::row(vec![
            button(1, ButtonKind::Secondary, true),
            button(2, ButtonKind::Quiet, true),
            button(3, ButtonKind::Link, true),
            button(4, ButtonKind::Name, true),
            button(5, ButtonKind::DimName, true),
            button(6, ButtonKind::StrongQuiet, true),
            button(7, ButtonKind::Danger, false),
            Widget::TextField(crate::TextField {
                key: Key(8),
                text: "abc".into(),
                label: "Name".into(),
                placeholder: "".into(),
                look: crate::FieldLook::Box,
                on_change: Some(Handler::new(Message::Typed)),
                on_submit: None,
            }),
            close,
        ])
    });
    // Lengths no two of which a wrong sum, difference, product or quotient makes equal.
    for (token, pixels) in [
        (LengthToken::SmallSpace, 6.0),
        (LengthToken::MediumSpace, 10.0),
        (LengthToken::ControlHeight, 33.0),
        (LengthToken::TextSm, 9.0),
        (LengthToken::ThinLineWidth, 2.0),
        (LengthToken::LargeRadius, 0.0),
        (LengthToken::SmallRadius, 0.0),
    ] {
        panel.lengths.set_length(token, pixels);
    }
    panel.area.width = 640.0;
    panel.ui.set_compact(compact);
    panel.ui.set_hover(hover);
    render(&panel.view().commands)
}

#[cfg(feature = "decorations")]
#[test]
fn compact_controls_are_lower_with_small_labels() {
    let compact = lines(
        r#"
        |outline Border/ThinLineWidth 0,1.5 29x27
        |text "Go" 10,18 9px Text/Text
        |text "Go" 49,18 9px TextMuted/Text
        |text "Go" 78,18 9px Text/Text
        |lines Text/ThinLineWidth 78,19.35-87,19.35
        |text "Go" 97,18 12px Text/Label
        |text "Go" 119,18 12px TextMuted/Text
        |text "Go" 151,18 9px Text/Strong
        |fill DownFill 180,1.5 29x27
        |fill DownFill 180,1.5 29x27
        |text "Go" 190,18 9px TextMuted/Strong
        |fill Background 219,0 384x30
        |outline Border/ThinLineWidth 219,0 384x30
        |clip 224,0 374x30 by 0,0
        |  text "abc" 229,18 12px Text/Text
        |line TextMuted/IconLineWidth 626.5,9 626.5,20
        |line TextMuted/IconLineWidth 621,14.5 632,14.5
        "#,
    );
    assert_eq!(compact_controls(true, None), compact);
    let usual = lines(
        r#"
        |outline Border/ThinLineWidth 0,0 32x33
        |text "Go" 10,19.5 12px Text/Text
        |text "Go" 52,19.5 12px Text/Text
        |text "Go" 94,19.5 12px Text/Text
        |lines Text/ThinLineWidth 94,21.3-106,21.3
        |text "Go" 126,19.5 12px Text/Label
        |text "Go" 148,19.5 12px TextMuted/Text
        |text "Go" 180,19.5 12px Text/Strong
        |fill DownFill 212,0 32x33
        |fill DownFill 212,0 32x33
        |text "Go" 222,19.5 12px TextMuted/Strong
        |outline Border/ThinLineWidth 254,0 343x33
        |clip 259,0 333x33 by 0,0
        |  text "abc" 264,19.5 12px Text/Text
        |line TextMuted/IconLineWidth 623.5,11 623.5,22
        |line TextMuted/IconLineWidth 618,16.5 629,16.5
        "#,
    );
    assert_eq!(compact_controls(false, None), usual);
}

#[cfg(feature = "decorations")]
#[test]
fn a_hovered_compact_button_shows_it_by_its_kind() {
    let plain = compact_controls(true, None);
    // The button's key, and the lines it draws in place of its plain ones.
    for (key, was, now) in [
        (
            2,
            "text \"Go\" 49,18 9px TextMuted/Text",
            "fill Hover 39,1.5 29x27\ntext \"Go\" 49,18 9px Text/Text",
        ),
        (
            3,
            "text \"Go\" 78,18 9px Text/Text\nlines Text/ThinLineWidth 78,19.35-87,19.35",
            "text \"Go\" 78,18 9px TextMuted/Text\nlines TextMuted/ThinLineWidth 78,19.35-87,19.35",
        ),
        (
            4,
            "text \"Go\" 97,18 12px Text/Label",
            "text \"Go\" 97,18 12px Text/Label\nlines Text/ThinLineWidth 97,19.8-109,19.8",
        ),
        (
            5,
            "text \"Go\" 119,18 12px TextMuted/Text",
            "text \"Go\" 119,18 12px TextMuted/Text\nlines TextMuted/ThinLineWidth 119,19.8-131,19.8",
        ),
        (
            6,
            "text \"Go\" 119,18 12px TextMuted/Text",
            "text \"Go\" 119,18 12px TextMuted/Text\nfill Hover 141,1.5 29x27",
        ),
    ] {
        assert_eq!(plain.matches(was).count(), 1, "{key}: {was}");
        let expected = plain.replace(was, now);
        assert_eq!(compact_controls(true, Some(Key(key))), expected, "{key}");
    }
    let usual = compact_controls(false, Some(Key(3)));
    assert!(
        usual.contains("fill Hover 84,0 32x33\ntext \"Go\" 94,19.5 12px Text/Text"),
        "{usual}"
    );
}

/// Measures as [`HalfEm`](crate::testing::HalfEm), but with a label standing 4 pixels higher than
/// an empty line does, as one in a fallback font may.
#[cfg(feature = "decorations")]
struct TallLabels;

#[cfg(feature = "decorations")]
impl Measure for TallLabels {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let mut metrics = crate::testing::HalfEm::default().measure(run);
        if !run.content.is_empty() {
            metrics.ascent += 4.0;
        }
        metrics
    }
}

#[cfg(feature = "decorations")]
#[test]
fn only_compact_labels_and_names_take_the_baseline_of_body_text() {
    let tree = Widget::row(vec![
        button(1, ButtonKind::Secondary, true),
        button(2, ButtonKind::Name, true),
    ]);
    let baselines = |compact| -> Vec<f32> {
        let mut ui = crate::Ui::new();
        ui.set_compact(compact);
        let area = crate::Area {
            width: 200.0,
            ..crate::Area::default()
        };
        let frame = ui.view(&tree, area, &Lengths::base(), &TallLabels);
        let origins = frame.commands.iter().filter_map(|command| match command {
            Command::Text { origin, .. } => Some(origin.y),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        });
        origins.collect()
    };
    let [button, name] = baselines(true)[..] else {
        panic!("two labels");
    };
    assert!((button - name).abs() < 1e-4, "compact: {button}, {name}");
    let [button, name] = baselines(false)[..] else {
        panic!("two labels");
    };
    assert!(
        (button - name - 2.0).abs() < 1e-4,
        "a usual button centres its own label: {button}, {name}"
    );
}
