//! Custom theme [`Roles`] on [`Ui`], used by the command palette (ADR 0075).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::{NamedKey, TextEvent};
use achart_draw::semantic::Role;
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Paint, Rect};

use super::{filled, flat, rect, strings, texts};
use crate::testing::{Message, Panel, command, fixed, key, moved, press, release, wheel};
use crate::{Button, ButtonKind, Key, List, NumberField, Roles, Scroll, Swatch, TextStyle, Widget};

fn palette_roles() -> Roles {
    Roles {
        text: ColorToken::PaletteText,
        selected_row: ColorToken::PaletteSelectedRow,
        selected_row_text: ColorToken::PaletteText,
        row_height: Some(LengthToken::PaletteRowHeight),
        ..Roles::default()
    }
}

fn text_colors(commands: &[Command]) -> Vec<(String, Paint)> {
    flat(commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Text { content, color, .. } => Some((content.clone(), *color)),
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

fn segment_colors(commands: &[Command]) -> Vec<Paint> {
    flat(commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Segments { stroke, .. } => Some(stroke.color),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

#[derive(Default)]
struct ListState {
    selected: Option<usize>,
}

fn list_panel() -> Panel<ListState> {
    Panel::new(
        ListState { selected: Some(1) },
        |state| {
            Widget::List(List {
                key: Key(1),
                rows: crate::testing::rows("r", 8),
                selected: state.selected,
                shown: 4,
                label: "Rows".into(),
                on_select: Some(crate::Handler::new(Message::Selected)),
            })
        },
        |state, message| {
            if let Message::Selected(i) = message {
                state.selected = Some(i);
            }
        },
    )
}

#[test]
fn roles_accessor_defaults_and_updates() {
    let mut ui = crate::Ui::new();
    assert_eq!(ui.roles(), Roles::default(), "default roles");
    let custom = palette_roles();
    ui.set_roles(custom);
    assert_eq!(ui.roles(), custom, "updated roles");
}

#[test]
fn list_uses_row_height_token_and_palette_colors() {
    let mut panel = list_panel();
    panel.ui.set_roles(Roles {
        selected_row_text: ColorToken::UpText,
        ..palette_roles()
    });
    panel
        .lengths
        .set_length(LengthToken::PaletteRowHeight, 36.0);
    let frame = panel.view();
    assert_eq!(
        filled(&frame.commands, ColorToken::PaletteSelectedRow),
        [rect(0.0, 36.0, 300.0, 36.0)],
        "row 1 drawn at 36px height with PaletteSelectedRow"
    );
    assert_eq!(
        filled(&frame.commands, ColorToken::SelectedRow),
        [],
        "default SelectedRow unused when overridden"
    );
    let colors = text_colors(&frame.commands);
    assert!(
        colors.contains(&(String::from("r1"), Paint::Token(ColorToken::UpText))),
        "selected list row uses roles.selected_row_text: {colors:?}"
    );
    assert!(
        colors.contains(&(String::from("r0"), Paint::Token(ColorToken::PaletteText))),
        "unselected list row uses roles.text: {colors:?}"
    );
    // Clicking at y = 80 hits row 2 (72..108), whereas default 20px rows would hit row 4.
    assert_eq!(
        panel.inputs(&[press(5.0, 80.0)]),
        [Message::Selected(2)],
        "hit-testing uses the 36px row height"
    );
    // Moving past the 4 shown rows scrolls by 36px rows so row 4 lands at y = 108 (3 * 36).
    assert_eq!(
        panel.inputs(&[key(NamedKey::ArrowDown), key(NamedKey::ArrowDown)]),
        [Message::Selected(3), Message::Selected(4)],
        "keyboard moves down to row 4"
    );
    let scrolled = panel.view();
    assert_eq!(
        filled(&scrolled.commands, ColorToken::PaletteSelectedRow),
        [rect(0.0, 108.0, 300.0, 36.0)],
        "show_row scrolled to reveal row 4 at 36px"
    );
}

#[test]
fn invalid_row_height_token_falls_back_to_control_height() {
    let mut panel = list_panel();
    panel.ui.set_roles(palette_roles());
    for invalid in [0.0, -8.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        panel
            .lengths
            .set_length(LengthToken::PaletteRowHeight, invalid);
        let fallback = panel.view();
        let selected = filled(&fallback.commands, ColorToken::PaletteSelectedRow);
        assert_eq!(
            selected.first().map(|r| r.height),
            Some(20.0),
            "invalid {invalid} falls back to 20px"
        );
    }
    panel.ui.set_roles(Roles {
        row_height: None,
        ..palette_roles()
    });
    let cleared = panel.view();
    assert_eq!(
        filled(&cleared.commands, ColorToken::PaletteSelectedRow)
            .first()
            .map(|r| r.height),
        Some(20.0),
        "None row_height uses 20px"
    );
}

#[test]
fn roles_restyle_text_controls_and_number_field_signs() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::styled("Title", TextStyle::Heading),
            Widget::text("Body"),
            Widget::Button(Button {
                key: Key(1),
                label: "Quiet".into(),
                icon: crate::ButtonIcon::None,
                kind: ButtonKind::Quiet,
                on_press: Some(Message::Pressed(1)),
            }),
            Widget::checkbox(Key(2), "Check", false, Message::Toggled),
            Widget::Swatch(Swatch {
                key: Key(3),
                paint: ColorToken::Accent.into(),
                label: "Color".into(),
                on_press: Some(Message::Pressed(3)),
            }),
            Widget::segmented(Key(4), "Seg", strings(&["A", "B"]), 0, Message::Chose),
            Widget::NumberField(NumberField {
                key: Key(5),
                value: 10.0,
                sends_shown: false,
                min: 0.0,
                max: 20.0,
                step: 1.0,
                unit: "".into(),
                label: "Num".into(),
                on_change: Some(crate::Handler::new(Message::Number)),
            }),
        ])
    });
    panel.ui.set_roles(palette_roles());
    let frame = panel.view();
    let palette_text = Paint::Token(ColorToken::PaletteText);
    for expected in ["Title", "Body", "Quiet", "Check", "Color", "B", "10"] {
        assert!(
            text_colors(&frame.commands)
                .iter()
                .any(|(text, color)| text == expected && *color == palette_text),
            "{expected} uses PaletteText"
        );
    }
    let tree = panel.tree();
    let column = tree.children.first().expect("the column");
    let number = column.children.last().expect("the number field").rect;
    panel.input(&moved(number.x + 2.0, number.y + 2.0));
    assert!(
        segment_colors(&panel.view().commands).contains(&palette_text),
        "a number field's sign under the pointer uses PaletteText"
    );
}

#[test]
fn roles_restyle_text_field_selection_caret_and_preedit() {
    let mut panel = Panel::new(
        String::from("hello"),
        |text| Widget::text_field(Key(1), "Query", text.as_str(), Message::Typed),
        |state, message| {
            if let Message::Typed(next) = message {
                *state = next;
            }
        },
    );
    panel.ui.set_roles(palette_roles());
    panel.ui.set_focus(Some(Key(1)));
    drop(panel.view());
    drop(panel.input(&command("a")));
    let selected = panel.view();
    assert_eq!(
        filled(&selected.commands, ColorToken::PaletteSelectedRow).len(),
        1,
        "text field selection highlight uses PaletteSelectedRow"
    );
    assert_eq!(
        filled(&selected.commands, ColorToken::PaletteText).len(),
        1,
        "text field caret uses PaletteText"
    );
    drop(panel.text(&TextEvent::Preedit {
        text: String::from("x"),
        cursor: Some((1, 1)),
    }));
    let composing = panel.view();
    assert!(
        segment_colors(&composing.commands).contains(&Paint::Token(ColorToken::PaletteText)),
        "preedit underline uses PaletteText"
    );
}

#[test]
fn roles_restyle_dropdown_label_and_popover() {
    let mut panel = fixed(|| {
        Widget::dropdown(
            Key(1),
            "Pick",
            strings(&["First", "Second"]),
            0,
            Message::Selected,
        )
    });
    panel.ui.set_roles(Roles {
        text: ColorToken::PaletteText,
        selected_row: ColorToken::PaletteSelectedRow,
        selected_row_text: ColorToken::UpText,
        ..Roles::default()
    });
    drop(panel.view());
    drop(panel.input(&press(10.0, 10.0)));
    let frame = panel.view();
    assert!(
        text_colors(&frame.commands)
            .contains(&(String::from("First"), Paint::Token(ColorToken::PaletteText))),
        "closed dropdown label uses roles.text"
    );
    let popover = frame.popover.expect("dropdown popover open");
    assert_eq!(
        filled(&popover.commands, ColorToken::PaletteSelectedRow).len(),
        1,
        "popover selected row uses roles.selected_row"
    );
    let pop_texts = text_colors(&popover.commands);
    assert!(
        pop_texts.contains(&(String::from("First"), Paint::Token(ColorToken::UpText))),
        "popover selected option uses roles.selected_row_text"
    );
    assert!(
        pop_texts.contains(&(
            String::from("Second"),
            Paint::Token(ColorToken::PaletteText)
        )),
        "popover unselected option uses roles.text"
    );
}

fn list_row_rects(panel: &mut Panel<ListState>) -> Vec<(String, Rect)> {
    let tree = panel.tree();
    let list = tree
        .children
        .first()
        .expect("list node present in semantic tree");
    assert_eq!(list.role, Role::List);
    list.children
        .iter()
        .map(|row| (row.name.clone(), row.rect))
        .collect()
}

#[test]
fn list_wheel_hover_and_semantic_rects_use_custom_row_height() {
    let mut panel = list_panel();
    panel.ui.set_roles(palette_roles());
    panel
        .lengths
        .set_length(LengthToken::PaletteRowHeight, 36.0);

    // Hover at y = 80 hits row 2 (72..108) at 36px row height.
    let hovered = panel.input(&moved(5.0, 80.0));
    assert!(hovered.used && hovered.redraw, "hover enters row 2");
    assert_eq!(
        filled(&panel.view().commands, ColorToken::Hover),
        [rect(0.0, 72.0, 300.0, 36.0)],
        "hover fill uses 36px row height"
    );
    assert_eq!(
        list_row_rects(&mut panel),
        vec![
            (String::from("r0"), rect(0.0, 0.0, 300.0, 36.0)),
            (String::from("r1"), rect(0.0, 36.0, 300.0, 36.0)),
            (String::from("r2"), rect(0.0, 72.0, 300.0, 36.0)),
            (String::from("r3"), rect(0.0, 108.0, 300.0, 36.0)),
            (String::from("r4"), rect(0.0, 144.0, 300.0, 36.0)),
        ],
        "semantic row rects use 36px row height"
    );

    // Scrolling -2.0 lines advances exactly 2 rows (72px), bringing r2 to y = 0.
    let scrolled = panel.input(&wheel(5.0, 10.0, -2.0));
    assert!(
        scrolled.used && scrolled.redraw,
        "wheel scrolls custom-height list"
    );
    assert_eq!(
        texts(&panel.view().commands).first().map(String::as_str),
        Some("r2"),
        "2 wheel lines at 36px scroll exactly 2 rows"
    );
    assert_eq!(
        list_row_rects(&mut panel)[..2],
        [
            (String::from("r2"), rect(0.0, 0.0, 300.0, 36.0)),
            (String::from("r3"), rect(0.0, 36.0, 300.0, 36.0)),
        ],
        "scrolled semantic row rects align to 36px rows"
    );
    assert_eq!(
        panel.inputs(&[press(5.0, 10.0)]),
        [Message::Selected(2)],
        "clicking top row after -2.0 lines hits r2"
    );
}

#[test]
fn scroll_wheel_lines_keep_control_height_with_custom_row_height() {
    let mut scroll_panel = fixed(|| {
        Widget::Scroll(Scroll {
            key: Key(10),
            height: 40.0,
            child: Box::new(Widget::column(
                (1_u32..=5)
                    .map(|n| Widget::button(Key(u64::from(n)), "b", Message::Pressed(n)))
                    .collect(),
            )),
        })
    });
    scroll_panel.ui.set_roles(palette_roles());
    scroll_panel
        .lengths
        .set_length(LengthToken::PaletteRowHeight, 36.0);
    assert!(
        scroll_panel.input(&wheel(5.0, 5.0, -1.0)).used,
        "Scroll consumes wheel lines"
    );
    let tree = scroll_panel.tree();
    let second_button = &tree.children[0].children[0].children[1];
    assert_eq!(
        second_button.rect,
        rect(0.0, 8.0, 22.0, 20.0),
        "Scroll wheel line uses control_height (20px): 28 - 20 = 8, not 28 - 36"
    );
}

#[test]
fn pointer_press_on_clipped_button_does_not_autoscroll() {
    let mut clipped = fixed(|| {
        Widget::Scroll(Scroll {
            key: Key(20),
            height: 34.0,
            child: Box::new(Widget::column(vec![
                Widget::button(Key(1), "Top", Message::Pressed(1)),
                Widget::button(Key(2), "Clipped", Message::Pressed(2)),
            ])),
        })
    });
    let before = clipped.tree().children[0].children[0].children[1].rect;
    assert_eq!(
        before,
        rect(0.0, 28.0, 58.0, 20.0),
        "second button starts at y=28, clipped at 34"
    );
    drop(clipped.input(&press(5.0, 31.0)));
    let after_press = clipped.tree().children[0].children[0].children[1].rect;
    assert_eq!(
        after_press, before,
        "pointer press does not auto-scroll the container before mouse-up"
    );
    assert_eq!(
        clipped.inputs(&[release(5.0, 31.0)]),
        [Message::Pressed(2)],
        "releasing at the same point activates the clipped button"
    );
}

#[test]
fn tall_list_in_scroll_keeps_offset_on_press_and_aligns_top_on_tab() {
    let mut tall = Panel::new(
        ListState { selected: Some(0) },
        |state| {
            Widget::column(vec![
                Widget::text("Header"),
                Widget::Scroll(Scroll {
                    key: Key(30),
                    height: 60.0,
                    child: Box::new(Widget::column(vec![
                        Widget::text("Group"),
                        Widget::List(List {
                            key: Key(31),
                            rows: crate::testing::rows("r", 6),
                            selected: state.selected,
                            shown: 6,
                            label: "Tall".into(),
                            on_select: Some(crate::Handler::new(Message::Selected)),
                        }),
                    ])),
                }),
            ])
        },
        |state, message| {
            if let Message::Selected(i) = message {
                state.selected = Some(i);
            }
        },
    );
    let scroll_and_row0 = |panel: &mut Panel<ListState>| -> (Rect, Rect) {
        let tree = panel.tree();
        let scroll = &tree.children[0].children[1];
        let list = &scroll.children[0].children[1];
        (scroll.rect, list.children[0].rect)
    };
    let (scroll_rect, initial_row0) = scroll_and_row0(&mut tall);
    assert_eq!(scroll_rect, rect(0.0, 20.0, 300.0, 60.0));
    assert_eq!(initial_row0, rect(0.0, 40.0, 300.0, 20.0));

    // Pressing row 0 must not scroll the tall List away.
    assert_eq!(tall.inputs(&[press(5.0, 45.0)]), [Message::Selected(0)]);
    assert_eq!(
        scroll_and_row0(&mut tall).1,
        initial_row0,
        "pointer press on tall List keeps scroll offset unchanged"
    );

    // Tabbing to the tall List aligns its top with scroll.y instead of pushing row 0 off the top.
    tall.ui.set_focus(None);
    drop(tall.input(&key(NamedKey::Tab)));
    assert_eq!(tall.ui.focus(), Some(Key(31)), "Tab focuses the tall List");
    assert_eq!(
        scroll_and_row0(&mut tall).1,
        rect(0.0, 20.0, 300.0, 20.0),
        "Tab aligns tall List top with scroll top so row 0 stays visible"
    );

    // Wheel-scrolling down then Tabbing back from None re-aligns row 0 to scroll top.
    assert!(tall.input(&wheel(5.0, 30.0, -3.0)).used);
    assert!(scroll_and_row0(&mut tall).1.y < scroll_rect.y);
    tall.ui.set_focus(None);
    drop(tall.input(&key(NamedKey::Tab)));
    assert_eq!(
        scroll_and_row0(&mut tall).1,
        rect(0.0, 20.0, 300.0, 20.0),
        "Tab back to tall List pulls row 0 back to scroll top"
    );
}
