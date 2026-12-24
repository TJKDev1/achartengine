use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::{Input, KeyState, Modifiers, NamedKey};
use achart_draw::theme::{ColorToken, LengthToken, WeightToken};
use achart_draw::{Command, Rect, Weight};

use super::{SOURCE, TIMEFRAME, filled, flat, form_panel, outlined, rect, shadow_pieces, strings};
use crate::testing::{Message, Panel, fixed, key, key_with, moved, press, release, wheel};
use crate::widget::{Choices, Handler, List, Scroll};
use crate::{Cursor, Key, Widget};

#[test]
fn a_checkbox_toggles_on_a_click_or_space() {
    let mut panel = form_panel();
    // The checkbox is at y 56, 12 tall.
    assert_eq!(
        panel.inputs(&[press(3.0, 60.0), release(3.0, 60.0)]),
        [Message::Toggled(true)]
    );
    assert_eq!(
        panel.inputs(&[key(NamedKey::Space)]),
        [Message::Toggled(false)]
    );
    assert!(
        panel.inputs(&[key(NamedKey::Enter)]).is_empty(),
        "Enter doesn't toggle"
    );
    let ticked = |panel: &mut Panel<super::Form>| {
        !filled(&panel.view().commands, ColorToken::Accent).is_empty()
    };
    assert!(!ticked(&mut panel), "unticked: an outline");
    panel.state.bands = true;
    assert!(ticked(&mut panel), "ticked: filled with the accent");
}

#[test]
fn a_segmented_control_chooses_on_a_press_or_the_arrows() {
    let mut panel = form_panel();
    // Each option is 12 wide and 8 on each side, at y 76.
    assert_eq!(
        panel.inputs(&[press(30.0, 80.0)]),
        [Message::Chose(1)],
        "the second"
    );
    assert_eq!(panel.ui.focus(), Some(TIMEFRAME));
    assert!(
        panel.inputs(&[press(30.0, 80.0)]).is_empty(),
        "already chosen"
    );
    let keys = [
        key(NamedKey::ArrowRight),
        key(NamedKey::ArrowRight),
        key(NamedKey::Home),
        key(NamedKey::ArrowLeft),
        key(NamedKey::End),
    ];
    assert_eq!(
        panel.inputs(&keys),
        [Message::Chose(2), Message::Chose(0), Message::Chose(2)]
    );
    let frame = panel.view();
    assert_eq!(
        filled(&frame.commands, ColorToken::SelectedOption),
        [rect(56.0, 76.0, 28.0, 20.0)]
    );
    assert_eq!(
        outlined(&frame.commands, ColorToken::SelectedOptionEdge),
        [rect(56.0, 76.0, 28.0, 20.0)]
    );
    assert_eq!(
        filled(&frame.commands, ColorToken::Track),
        [rect(0.0, 76.0, 84.0, 20.0)]
    );
    let selected = flat(&frame.commands).into_iter().find_map(|command| {
        if let Command::Text {
            content,
            weight,
            color,
            ..
        } = command
            && content == "1D"
        {
            Some((*weight, *color))
        } else {
            None
        }
    });
    let ink = (
        Weight::Token(WeightToken::Selected),
        ColorToken::SelectedOptionText.into(),
    );
    assert_eq!(selected, Some(ink), "the chosen option's label");
    panel.input(&moved(30.0, 80.0));
    assert_eq!(
        filled(&panel.view().commands, ColorToken::Hover),
        [rect(28.0, 76.0, 28.0, 20.0)]
    );
}

#[test]
fn options_stay_in_place_when_the_choice_is_wider() {
    let mut panel = form_panel();
    // A label's two characters are 6 wide each, or 7 when chosen. An option leaves room for 14
    // and has 8 on each side, so it is 30 wide.
    panel.measure.selected_extra.set(1.0);
    let labels = |panel: &mut Panel<super::Form>| {
        let commands = panel.view().commands;
        let chosen = filled(&commands, ColorToken::SelectedOption);
        let starts: Vec<f32> = flat(&commands)
            .into_iter()
            .filter_map(|command| {
                if let Command::Text {
                    origin, content, ..
                } = command
                    && ["1m", "1h", "1D"].contains(&content.as_str())
                {
                    Some(origin.x)
                } else {
                    None
                }
            })
            .collect();
        (chosen, starts)
    };
    let first = (vec![rect(0.0, 76.0, 30.0, 20.0)], vec![8.0, 39.0, 69.0]);
    assert_eq!(labels(&mut panel), first, "a regular label is centred");
    panel.input(&press(40.0, 80.0));
    let second = (vec![rect(30.0, 76.0, 30.0, 20.0)], vec![9.0, 38.0, 69.0]);
    assert_eq!(
        labels(&mut panel),
        second,
        "the options stay and the labels are centred again"
    );
}

#[test]
fn an_underline_marks_the_chosen_option_when_the_theme_asks() {
    let mut panel = form_panel();
    assert!(filled(&panel.view().commands, ColorToken::SelectedOptionUnderline).is_empty());
    panel
        .lengths
        .set_length(LengthToken::SelectedOptionUnderlineWidth, 2.0);
    // Under the label "1m", from 8 to 20, just below its line.
    let underline = filled(&panel.view().commands, ColorToken::SelectedOptionUnderline);
    assert_eq!(underline, [rect(8.0, 76.0 + 16.0, 12.0, 2.0)]);
}

#[test]
fn a_dropdown_opens_its_options_as_the_popover_and_a_press_picks_one() {
    let mut panel = form_panel();
    panel.area.height = 260.0;
    let opened = panel.input(&press(5.0, 110.0));
    assert!(opened.used && opened.redraw, "opened");
    let popover = panel.view().popover.map(|popover| popover.rect);
    // 6 under the dropdown: four options of 20 with 4 around them. The widest is 30, with 8 on
    // either side of it and a tick's 16 and 8 before it.
    assert_eq!(popover, Some(rect(0.0, 130.0, 78.0, 88.0)));
    panel.input(&moved(5.0, 156.0));
    let frame = panel.view();
    let commands = frame
        .popover
        .map(|popover| popover.commands)
        .unwrap_or_default();
    assert_eq!(
        filled(&commands, ColorToken::Hover),
        [rect(4.0, 154.0, 70.0, 20.0)],
        "highlighted"
    );
    assert_eq!(
        filled(&commands, ColorToken::SelectedRow),
        [rect(4.0, 134.0, 70.0, 20.0)],
        "chosen"
    );
    assert_eq!(
        panel.inputs(&[press(5.0, 176.0)]),
        [Message::Selected(2)],
        "the third"
    );
    assert_eq!(panel.view().popover, None, "closed");
    assert_eq!(panel.ui.focus(), Some(SOURCE), "the dropdown keeps focus");
}

#[test]
fn the_space_around_a_dropdowns_options_is_on_the_list_but_on_no_option() {
    let mut panel = form_panel();
    panel.area.height = 260.0;
    panel.input(&press(5.0, 110.0));
    // The list is 78 by 88 from (0, 130), and the options lie 4 inside it.
    panel.input(&moved(30.0, 176.0));
    let highlighted = |panel: &mut Panel<super::Form>| {
        let popover = panel.view().popover.expect("still open");
        filled(&popover.commands, ColorToken::Hover)
    };
    let third = [rect(4.0, 174.0, 70.0, 20.0)];
    assert_eq!(highlighted(&mut panel), third);
    for (x, y) in [(30.0, 132.0), (30.0, 216.0), (2.0, 176.0), (76.0, 176.0)] {
        let over = panel.input(&moved(x, y));
        assert!(over.used && !over.redraw, "({x}, {y})");
        assert_eq!(over.cursor, Cursor::Arrow, "({x}, {y})");
        let pressed = panel.input(&press(x, y));
        assert!(pressed.used && pressed.messages.is_empty(), "({x}, {y})");
        assert_eq!(highlighted(&mut panel), third, "({x}, {y})");
    }
    assert_eq!(panel.input(&moved(30.0, 135.0)).cursor, Cursor::Hand);
    assert_eq!(
        panel.inputs(&[press(30.0, 213.0)]),
        [Message::Selected(3)],
        "the last pixel row of the last option"
    );
    panel.input(&press(5.0, 110.0));
    panel.input(&press(30.0, 219.0));
    assert_eq!(panel.view().popover, None, "below the list");
}

#[test]
fn the_gap_between_a_control_and_its_list_is_on_neither() {
    let mut panel = form_panel();
    panel.area.height = 260.0;
    panel.input(&press(5.0, 110.0));
    // The dropdown ends at 124 and its list starts at 130.
    for y in [125.0, 127.0, 129.0] {
        panel.input(&moved(5.0, y));
        assert!(panel.view().popover.is_some(), "crossed at {y}");
    }
    assert_eq!(panel.input(&moved(5.0, 156.0)).cursor, Cursor::Hand);
    let pressed = panel.input(&press(5.0, 127.0));
    assert!(pressed.messages.is_empty(), "it picks nothing");
    assert_eq!(panel.view().popover, None, "a press there closes the list");
}

#[test]
fn a_list_wider_than_its_field_stays_in_the_room() {
    let mut panel = fixed(|| {
        Widget::row(vec![
            Widget::Fill,
            Widget::dropdown(Key(1), "Source", strings(&["close"]), 0, Message::Chose),
        ])
    });
    // The field is 58 wide and its list 78, so the list goes from the field's right edge.
    panel.area.width = 200.0;
    panel.input(&press(190.0, 5.0));
    let list = |panel: &mut Panel<()>| panel.view().popover.map(|popover| popover.rect);
    assert_eq!(list(&mut panel), Some(rect(122.0, 26.0, 78.0, 28.0)));
    panel.area.width = 70.0;
    assert_eq!(list(&mut panel), Some(rect(0.0, 26.0, 70.0, 28.0)));

    // With text of 14 after it, the field is from 128 to 186, and so is the list's right edge.
    let mut panel = fixed(|| {
        Widget::row(vec![
            Widget::Fill,
            Widget::dropdown(Key(1), "Source", strings(&["close"]), 0, Message::Chose),
            Widget::text("x"),
        ])
    });
    panel.area.width = 200.0;
    panel.input(&press(150.0, 5.0));
    assert_eq!(list(&mut panel), Some(rect(108.0, 26.0, 78.0, 28.0)));
}

/// Asserts that the pieces of the shadow of a list at `far` cover each pixel around it once, but
/// those of `left_out` not at all.
fn assert_shadow_around(pieces: &[Rect], far: Rect, left_out: &[Rect]) {
    let inside =
        |r: &Rect, x: f32, y: f32| x > r.x && x < r.x + r.width && y > r.y && y < r.y + r.height;
    for x in -60_i16..160 {
        for y in -100_i16..160 {
            let (x, y) = (f32::from(x) + 0.5, f32::from(y) + 0.5);
            let drawn = pieces.iter().filter(|piece| inside(piece, x, y)).count();
            let is_out = left_out.iter().any(|out| inside(out, x, y));
            let wanted = usize::from(inside(&far, x, y) && !is_out);
            assert_eq!(drawn, wanted, "({x}, {y}): {pieces:?}");
        }
    }
}

#[test]
fn a_lists_shadow_leaves_out_its_control_and_the_ring_round_it() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::text("Source"),
            Widget::dropdown(Key(1), "Source", strings(&["a", "b"]), 0, Message::Chose),
        ])
    });
    panel.lengths.set_length(LengthToken::FocusWidth, 2.0);
    panel.lengths.set_length(LengthToken::SmallRadius, 4.0);
    // The dropdown is 34 by 20 at (2, 22), inside the room for the ring.
    panel.input(&press(5.0, 30.0));
    let cases = [
        // Below: the shadow ends 32 left and right of the list, 20 above it and 44 below it, and a
        // pixel further. The ring's lower corners have a notch.
        (
            rect(0.0, 0.0, 300.0, 200.0),
            48.0,
            rect(-31.0, 27.0, 120.0, 114.0),
            [rect(0.0, 20.0, 38.0, 22.0), rect(2.0, 20.0, 34.0, 24.0)],
            5,
        ),
        // Above, where the ring's upper corners have one.
        (
            rect(0.0, -100.0, 300.0, 150.0),
            -32.0,
            rect(-31.0, -53.0, 120.0, 114.0),
            [rect(0.0, 22.0, 38.0, 22.0), rect(2.0, 20.0, 34.0, 24.0)],
            6,
        ),
    ];
    for (room, y, far, left_out, count) in cases {
        panel.ui.set_popover_bounds(Some(room));
        let popover = panel.view().popover.expect("open");
        assert_eq!(popover.rect, rect(2.0, y, 54.0, 48.0));
        let pieces = shadow_pieces(&popover.commands);
        assert_eq!(pieces.len(), count, "at y {y}");
        assert_shadow_around(&pieces, far, &left_out);
    }
    panel.lengths.set_length(LengthToken::SmallRadius, 0.0);
    let popover = panel.view().popover.expect("open");
    let square = shadow_pieces(&popover.commands);
    assert_eq!(square.len(), 4, "no notch: {square:?}");
    let control = rect(0.0, 20.0, 38.0, 24.0);
    assert_shadow_around(&square, rect(-31.0, -53.0, 120.0, 114.0), &[control]);
}

#[test]
fn the_pieces_of_a_lists_shadow_share_whole_pixels() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::text("Source"),
            Widget::dropdown(Key(1), "Source", strings(&["a", "b"]), 0, Message::Chose),
        ])
    });
    panel.lengths.set_length(LengthToken::SmallRadius, 4.0);
    for small in [3.7, 4.1, 4.25, 4.6] {
        panel.lengths.set_length(LengthToken::SmallSpace, small);
        let tree = panel.view();
        assert!(tree.popover.is_none());
        panel.input(&press(5.0, 30.0));
        let popover = panel.view().popover.expect("open");
        for piece in shadow_pieces(&popover.commands) {
            for edge in [piece.x, piece.y, piece.width, piece.height] {
                assert!(edge % 1.0 == 0.0, "{small}: {piece:?}");
            }
        }
        panel.input(&key(NamedKey::Escape));
    }
}

#[test]
fn a_lists_shadow_leaves_out_only_what_a_scroll_area_shows_of_its_control() {
    let mut panel = fixed(|| {
        let column = Widget::column(vec![
            Widget::dropdown(Key(1), "Source", strings(&["a", "b"]), 0, Message::Chose),
            Widget::text("one"),
            Widget::text("two"),
            Widget::text("three"),
        ]);
        Widget::scroll(Key(9), 40.0, column)
    });
    panel.input(&press(5.0, 5.0));
    // The dropdown is 34 by 20 in the area's corner.
    for (scroll, left_out) in [
        (0.0, Some(rect(0.0, 0.0, 34.0, 20.0))),
        (12.0, Some(rect(0.0, 0.0, 34.0, 8.0))),
        (24.0, None),
    ] {
        panel.ui.state.set_scroll(Key(9), scroll);
        let popover = panel.view().popover.expect("open");
        let list = popover.rect;
        assert_eq!(list, rect(0.0, 26.0 - scroll, 54.0, 48.0));
        let pieces = shadow_pieces(&popover.commands);
        match left_out {
            Some(control) => {
                let far = rect(-33.0, list.y - 21.0, 120.0, 114.0);
                assert_shadow_around(&pieces, far, &[control]);
            }
            None => assert!(matches!(popover.commands[0], Command::Shadow { .. })),
        }
    }
}

#[test]
fn a_dropdowns_options_are_cut_at_the_padding_of_their_rows() {
    let mut panel = fixed(|| {
        let options = strings(&["a long option", "b"]);
        Widget::dropdown(Key(1), "Pick", options, 0, Message::Selected)
    });
    // Narrower than the longest option, which is 78 wide.
    panel.area.width = 60.0;
    panel.input(&press(5.0, 5.0));
    let popover = panel.view().popover.expect("open");
    assert_eq!(popover.rect, rect(0.0, 26.0, 60.0, 48.0));
    let clips: Vec<_> = popover
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::Clip { rect, commands, .. }
                if matches!(commands[..], [Command::Text { .. }]) =>
            {
                Some(*rect)
            }
            Command::Clip { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Text { .. } => None,
        })
        .collect();
    assert_eq!(
        clips,
        [rect(36.0, 30.0, 12.0, 20.0), rect(36.0, 50.0, 12.0, 20.0)]
    );
}

#[test]
fn the_keyboard_opens_moves_through_and_picks_from_a_dropdown() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(SOURCE));
    panel.state.source = 1;
    let keys = [
        key(NamedKey::Enter),
        key(NamedKey::ArrowDown),
        key(NamedKey::ArrowDown),
        key(NamedKey::ArrowDown),
    ];
    assert!(panel.inputs(&keys).is_empty(), "moving sends nothing");
    assert_eq!(
        panel.inputs(&[key(NamedKey::Enter)]),
        [Message::Selected(3)],
        "the last"
    );
    let keys = [
        key(NamedKey::Space),
        key(NamedKey::Home),
        key(NamedKey::ArrowUp),
        key(NamedKey::Space),
    ];
    assert_eq!(
        panel.inputs(&keys),
        [Message::Selected(0)],
        "Home, and up stops at the top"
    );
    let keys = [
        key(NamedKey::ArrowDown),
        key(NamedKey::End),
        key(NamedKey::Escape),
    ];
    assert!(
        panel.inputs(&keys).is_empty(),
        "Escape closes without choosing"
    );
    assert_eq!(panel.view().popover, None);
    panel.inputs(&[key(NamedKey::ArrowUp), key(NamedKey::Tab)]);
    assert_eq!(panel.view().popover, None, "Tab closes it");
    assert_eq!(panel.ui.focus(), Some(super::APPLY), "and moves on");
}

#[test]
fn a_dropdown_with_no_room_above_or_below_opens_below() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::text("Source"),
            Widget::dropdown(Key(1), "Source", strings(&["a", "b"]), 0, Message::Chose),
        ])
    });
    panel.area.height = 50.0;
    panel.input(&press(5.0, 25.0));
    // The dropdown is at 20 to 40 and its options 40 tall, so they fit neither above nor
    // below in 50 pixels.
    let popover = panel.view().popover.map(|popover| popover.rect);
    assert_eq!(
        popover.map(|r| r.y),
        Some(46.0),
        "below, past the panel's bottom"
    );
}

#[test]
fn a_press_outside_an_open_dropdown_closes_it_and_lands() {
    let mut panel = form_panel();
    panel.area.height = 260.0;
    panel.input(&press(5.0, 110.0));
    let pressed = panel.inputs(&[press(250.0, 140.0), release(250.0, 140.0)]);
    assert!(pressed.is_empty(), "nothing there");
    assert_eq!(panel.view().popover, None, "closed");
    panel.input(&press(5.0, 110.0));
    assert_eq!(
        panel.inputs(&[press(5.0, 60.0), release(5.0, 60.0)]),
        [Message::Toggled(true)]
    );
    panel.input(&press(5.0, 110.0));
    panel.input(&press(5.0, 110.0));
    assert_eq!(panel.view().popover, None, "a second press on it closes it");
}

#[test]
fn the_popover_shows_only_while_the_panel_has_focus_and_flips_above_near_the_bottom() {
    let mut panel = form_panel();
    panel.input(&press(5.0, 110.0));
    panel.area.focused = false;
    assert_eq!(panel.view().popover, None, "hidden without focus");
    panel.area.focused = true;
    panel.area.height = 150.0;
    // 130 + 88 is past 150, and 98 - 88 is still inside the panel.
    assert_eq!(
        panel.view().popover.map(|popover| popover.rect),
        Some(rect(0.0, 10.0, 78.0, 88.0))
    );
    for (top, y) in [(10.0, 10.0), (11.0, 130.0)] {
        let room = rect(0.0, top, 300.0, 150.0 - top);
        panel.ui.set_popover_bounds(Some(room));
        let list = panel.view().popover.map(|popover| popover.rect);
        assert_eq!(list, Some(rect(0.0, y, 78.0, 88.0)), "a room from {top}");
    }
    panel.ui.set_popover_bounds(None);
    let picked = panel.inputs(&[press(5.0, 50.0)]);
    assert_eq!(picked, [Message::Selected(1)], "picked from above");
    panel.input(&press(5.0, 110.0));
    panel.area.height = 218.0;
    let rect_at = |panel: &mut Panel<super::Form>| panel.view().popover.map(|popover| popover.rect);
    assert_eq!(
        rect_at(&mut panel),
        Some(rect(0.0, 130.0, 78.0, 88.0)),
        "fits exactly below"
    );
    panel.area.height = 217.0;
    assert_eq!(
        rect_at(&mut panel).map(|r| r.y),
        Some(10.0),
        "a pixel short: above"
    );
}

struct Symbols {
    selected: Option<usize>,
}

const LIST: Key = Key(40);

fn symbols(state: &Symbols) -> Widget<'_, Message> {
    Widget::List(List {
        key: LIST,
        rows: crate::testing::rows("sym ", 20),
        selected: state.selected,
        shown: 4,
        label: "Symbols".into(),
        on_select: Some(Handler::new(Message::Selected)),
    })
}

fn list_panel() -> Panel<Symbols> {
    Panel::new(Symbols { selected: None }, symbols, |state, message| {
        if let Message::Selected(row) = message {
            state.selected = Some(row);
        }
    })
}

fn row_texts(panel: &mut Panel<Symbols>) -> Vec<String> {
    super::texts(&panel.view().commands)
}

#[test]
fn a_list_selects_on_a_press_and_moves_with_the_keys_scrolling_to_show_the_row() {
    let mut panel = list_panel();
    assert_eq!(
        panel.inputs(&[press(5.0, 45.0)]),
        [Message::Selected(2)],
        "rows of 20"
    );
    let keys = [key(NamedKey::ArrowDown), key(NamedKey::ArrowDown)];
    assert_eq!(
        panel.inputs(&keys),
        [Message::Selected(3), Message::Selected(4)]
    );
    let shown = row_texts(&mut panel);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("sym 1"),
        "scrolled one row"
    );
    assert_eq!(panel.inputs(&[key(NamedKey::End)]), [Message::Selected(19)]);
    assert_eq!(
        row_texts(&mut panel).first().map(String::as_str),
        Some("sym 16")
    );
    let keys = [
        key(NamedKey::PageUp),
        key(NamedKey::Home),
        key(NamedKey::ArrowUp),
        key(NamedKey::PageDown),
    ];
    assert_eq!(
        panel.inputs(&keys),
        [
            Message::Selected(15),
            Message::Selected(0),
            Message::Selected(4)
        ]
    );
    let frame = panel.view();
    let selected = filled(&frame.commands, ColorToken::SelectedRow);
    assert_eq!(
        selected,
        [rect(0.0, 60.0, 300.0, 20.0)],
        "row 4, under the three above it"
    );
    assert_eq!(
        filled(&frame.commands, ColorToken::SelectedRowMark),
        [rect(0.0, 60.0, 2.0, 20.0)]
    );
}

#[test]
fn the_wheel_scrolls_a_list_within_its_rows() {
    let mut panel = list_panel();
    let scrolled = panel.input(&wheel(5.0, 5.0, -2.0));
    assert!(scrolled.used && scrolled.redraw, "scrolled two rows");
    assert_eq!(
        row_texts(&mut panel).first().map(String::as_str),
        Some("sym 2")
    );
    panel.input(&wheel(5.0, 5.0, -100.0));
    assert_eq!(
        row_texts(&mut panel).first().map(String::as_str),
        Some("sym 16"),
        "the bottom"
    );
    let stuck = panel.input(&wheel(5.0, 5.0, -1.0));
    assert!(!stuck.used, "nothing further to scroll");
    let outside = panel.input(&wheel(5.0, 150.0, 1.0));
    assert!(!outside.used, "below the list");
    assert_eq!(
        panel.inputs(&[press(5.0, 5.0)]),
        [Message::Selected(16)],
        "the top row shown"
    );
}

#[test]
fn a_list_without_a_handler_is_drawn_faint_and_takes_nothing() {
    let mut panel = fixed(|| {
        Widget::List(List {
            key: LIST,
            rows: crate::testing::rows("", 3),
            selected: Some(1),
            shown: 3,
            label: "Read only".into(),
            on_select: None,
        })
    });
    assert!(
        panel
            .inputs(&[press(5.0, 5.0), key(NamedKey::ArrowDown)])
            .is_empty()
    );
    assert_eq!(panel.ui.focus(), None);
}

fn buttons_in_a_scroll_area() -> Widget<'static, Message> {
    Widget::Scroll(Scroll {
        key: Key(50),
        height: 40.0,
        child: Box::new(Widget::column(
            (1..=5)
                .map(|n| Widget::button(Key(n), "b", Message::Pressed(1)))
                .collect(),
        )),
    })
}

#[test]
fn focus_scrolls_a_scroll_area_to_show_the_focused_widget() {
    let mut panel = fixed(buttons_in_a_scroll_area);
    panel.inputs(&[key(NamedKey::Tab), key(NamedKey::Tab), key(NamedKey::Tab)]);
    // The third button is at 56 to 76; the area shows 40, so it scrolls 36.
    let ring = outlined(&panel.view().commands, ColorToken::Focus);
    assert_eq!(
        ring,
        [rect(0.0, 20.0, 22.0, 20.0)],
        "the third button at the bottom"
    );
    let back = key_with(NamedKey::Tab, Modifiers::SHIFT);
    panel.inputs(&[back.clone(), back]);
    let ring = outlined(&panel.view().commands, ColorToken::Focus);
    assert_eq!(
        ring,
        [rect(0.0, 0.0, 22.0, 20.0)],
        "back to the first, at the top"
    );
    let thumb = filled(&panel.view().commands, ColorToken::Border);
    assert_eq!(thumb.len(), 1, "a scroll bar: {thumb:?}");
}

#[test]
fn a_scroll_area_keeps_room_for_the_focus_ring() {
    let mut panel = fixed(buttons_in_a_scroll_area);
    panel.lengths.set_length(LengthToken::FocusWidth, 2.0);
    let first = outlined(&panel.view().commands, ColorToken::Border)
        .first()
        .copied();
    // The panel and the area each keep 2 pixels round their content.
    assert_eq!(first, Some(rect(4.0, 4.0, 22.0, 20.0)), "the first button");
    panel.inputs(&[key(NamedKey::Tab), key(NamedKey::Tab), key(NamedKey::Tab)]);
    // The third button is at 60 to 80 and its ring 58 to 82; the area runs from 2 to 42, so
    // it scrolls 40 and the ring ends at its bottom.
    let ring = outlined(&panel.view().commands, ColorToken::Focus);
    assert_eq!(ring, [rect(2.0, 18.0, 26.0, 24.0)], "the whole ring shows");
}

#[test]
fn the_wheel_scrolls_the_innermost_area_that_can_scroll() {
    let mut panel = fixed(buttons_in_a_scroll_area);
    assert!(
        panel.input(&wheel(5.0, 5.0, -1.0)).used,
        "down one line of 20"
    );
    assert_eq!(
        panel.inputs(&[press(5.0, 15.0), release(5.0, 15.0)]),
        [Message::Pressed(1)]
    );
    let ring = outlined(&panel.view().commands, ColorToken::Focus);
    assert_eq!(
        ring,
        [rect(0.0, 8.0, 22.0, 20.0)],
        "the second button, pressed where it shows"
    );
    assert!(!panel.input(&wheel(5.0, 45.0, -1.0)).used, "below the area");
}

#[test]
fn the_arrows_on_a_segmented_control_with_none_chosen_start_at_its_ends() {
    // Three options and `selected` one past the end: none chosen (#694).
    let mut panel = fixed(|| {
        Widget::segmented(
            TIMEFRAME,
            "Side",
            strings(&["a", "b", "c"]),
            3,
            Message::Chose,
        )
    });
    panel.view();
    panel.ui.set_focus(Some(TIMEFRAME));
    assert_eq!(
        panel.inputs(&[key(NamedKey::ArrowRight)]),
        [Message::Chose(0)],
        "Right starts at the first"
    );
    assert_eq!(
        panel.inputs(&[key(NamedKey::ArrowLeft)]),
        [Message::Chose(2)],
        "Left starts at the last"
    );
}

#[test]
fn the_arrows_on_a_segmented_control_without_options_send_nothing() {
    let mut panel = fixed(|| Widget::segmented(TIMEFRAME, "Side", Vec::new(), 0, Message::Chose));
    panel.view();
    panel.ui.set_focus(Some(TIMEFRAME));
    let sent = panel.inputs(&[key(NamedKey::ArrowRight), key(NamedKey::ArrowLeft)]);
    assert!(sent.is_empty(), "no option to choose: {sent:?}");
}

#[test]
fn right_on_a_segmented_control_with_its_last_option_chosen_stays_there() {
    // The last option chosen is one short of none chosen, which starts again at the first.
    let mut panel = fixed(|| {
        Widget::segmented(
            TIMEFRAME,
            "Side",
            strings(&["a", "b", "c"]),
            2,
            Message::Chose,
        )
    });
    panel.view();
    panel.ui.set_focus(Some(TIMEFRAME));
    let sent = panel.inputs(&[key(NamedKey::ArrowRight)]);
    assert!(sent.is_empty(), "already the last: {sent:?}");
}

/// What a panel of one segmented control or dropdown shows: the chosen option of three, and whether
/// picking it sends it.
#[derive(Clone, Copy)]
struct Shown {
    selected: usize,
    sends_shown: bool,
}

fn three(shown: &Shown) -> Choices<'static, Message> {
    Choices {
        key: SOURCE,
        options: vec!["a".into(), "b".into(), "c".into()],
        selected: shown.selected,
        sends_shown: shown.sends_shown,
        label: "Source".into(),
        on_select: Some(Handler::new(Message::Chose)),
    }
}

fn segmented_showing(selected: usize, sends_shown: bool) -> Panel<Shown> {
    let shown = Shown {
        selected,
        sends_shown,
    };
    let mut panel = Panel::new(shown, |shown| Widget::Segmented(three(shown)), |_, _| {});
    panel.ui.set_focus(Some(SOURCE));
    panel
}

#[test]
fn picking_the_option_shown_sends_it_only_if_asked_to() {
    for (sends_shown, sent) in [(true, vec![Message::Chose(1)]), (false, vec![])] {
        let mut segmented = segmented_showing(1, sends_shown);
        // Each option is 12 wide and 8 on each side.
        let pressed = segmented.inputs(&[press(30.0, 5.0)]);
        assert_eq!(pressed, sent, "{sends_shown}: a press");
        for named in [NamedKey::Enter, NamedKey::Space] {
            let entered = segmented.inputs(&[key(named)]);
            assert_eq!(entered, sent, "{sends_shown}: {named:?}");
        }
        let shown = Shown {
            selected: 1,
            sends_shown,
        };
        let mut dropdown = Panel::new(shown, |shown| Widget::Dropdown(three(shown)), |_, _| {});
        dropdown.ui.set_focus(Some(SOURCE));
        let picked = dropdown.inputs(&[key(NamedKey::Enter), key(NamedKey::Enter)]);
        assert_eq!(picked, sent, "{sends_shown}: the list's row");
    }
}

#[test]
fn an_arrow_at_the_last_option_sends_nothing() {
    let mut last = segmented_showing(2, true);
    assert!(last.inputs(&[key(NamedKey::ArrowRight)]).is_empty());
}

#[test]
fn enter_with_no_option_chosen_is_not_used() {
    let mut none = segmented_showing(3, true);
    let entered = none.input(&key(NamedKey::Enter));
    assert!(!entered.used && entered.messages.is_empty());
}

#[test]
fn a_held_enter_sends_the_option_shown_once() {
    let mut segmented = segmented_showing(1, true);
    let mut held = key(NamedKey::Enter);
    if let Input::Key(event) = &mut held {
        event.state = KeyState::Repeated;
    }
    let sent = segmented.inputs(&[key(NamedKey::Enter), held.clone()]);
    assert_eq!(sent, [Message::Chose(1)]);
    assert!(segmented.input(&held).used, "but the host doesn't get it");
}
