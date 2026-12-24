use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::{
    Button, Input, Modifiers, NamedKey, PointerAction, PointerEvent, TextEvent, TouchPhase,
};
use achart_draw::theme::ColorToken;
use achart_draw::{Command, Paint, Point};

use super::{NAME, PERIOD, filled, flat, form_panel, rect, texts};
use crate::testing::{
    Message, Panel, command, commit, fixed, key, key_with, moved, press, release, three_buttons,
    touch,
};
use crate::{Cursor, Key, TextArea, Widget};

/// The form with its name field focused from the keyboard, holding `name` all selected.
fn named(name: &str) -> Panel<super::Form> {
    let mut panel = form_panel();
    panel.state.name = name.into();
    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.ui.focus(), Some(NAME), "the name field");
    panel
}

fn typed(text: &str) -> Message {
    Message::Typed(text.into())
}

fn preedit(text: &str, cursor: Option<(usize, usize)>) -> TextEvent {
    TextEvent::Preedit {
        text: text.into(),
        cursor,
    }
}

#[test]
fn committed_text_replaces_the_selection_and_each_edit_sends_the_whole_text() {
    let mut panel = named("btc");
    let response = panel.text(&commit("eth"));
    assert_eq!(
        response.messages,
        [typed("eth")],
        "Tab selected the old name"
    );
    assert!(response.used && response.redraw, "used");
    panel.text(&commit("é"));
    panel.input(&key(NamedKey::Backspace));
    panel.inputs(&[key(NamedKey::ArrowLeft), key(NamedKey::ArrowLeft)]);
    panel.text(&commit("x"));
    let sent = [typed("eth"), typed("ethé"), typed("eth"), typed("exth")];
    assert_eq!(
        panel.sent, sent,
        "two characters left of the end, x goes in"
    );
    assert_eq!(panel.state.name, "exth");
}

#[test]
fn committed_text_stays_on_one_line() {
    let mut panel = named("old");
    let pasted = "BTC\r\nETH\t€\nA\rB\u{85}C\u{2028}D\u{2029}E\0\u{1b}\u{7f}  F";
    assert_eq!(
        panel.text(&commit(pasted)).messages,
        [typed("BTC ETH € A B C D E  F")]
    );
}

#[test]
fn caret_follows_the_filtered_insert_before_the_suffix() {
    let mut panel = named("ab");
    panel.inputs(&[key(NamedKey::End), key(NamedKey::ArrowLeft)]);
    panel.text(&commit("é\r\n\0"));
    panel.text(&commit("!"));
    assert_eq!(panel.state.name, "aé !b");
}

#[test]
fn enter_submits_a_field_that_asks_for_it() {
    let mut panel = fixed(|| {
        let mut field = Widget::text_field(Key(1), "Symbol", "btc", Message::Typed);
        if let Widget::TextField(field) = &mut field {
            field.on_submit = Some(Message::Submitted);
        }
        field
    });
    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.inputs(&[key(NamedKey::Enter)]), [Message::Submitted]);
    let mut plain = named("btc");
    let response = plain.input(&key(NamedKey::Enter));
    assert!(
        response.messages.is_empty() && response.used,
        "no submit: Enter stays in the field, so the keymap doesn't act on it"
    );
}

#[test]
fn a_click_puts_the_caret_and_a_drag_selects_what_copy_takes() {
    let mut panel = form_panel();
    panel.state.name = "abcdef".into();
    // The text starts 8 pixels in, 6 pixels a character.
    let response = panel.input(&press(8.0 + 12.0 + 2.0, 10.0));
    assert_eq!(
        (panel.ui.focus(), response.cursor),
        (Some(NAME), Cursor::Text)
    );
    let dragged = panel.input(&moved(8.0 + 30.0, 10.0));
    assert_eq!(dragged.cursor, Cursor::Text, "dragging");
    panel.input(&release(8.0 + 30.0, 10.0));
    let copied = panel.input(&command("c"));
    assert_eq!(
        copied.copied.as_deref(),
        Some("cde"),
        "from the click to the drag"
    );
    assert!(copied.messages.is_empty(), "copying edits nothing");
    let highlight = filled(&panel.view().commands, ColorToken::SelectedRow);
    assert_eq!(highlight, [rect(20.0, 4.0, 18.0, 12.0)], "the selection");
    let extended = vec![key_with(NamedKey::End, Modifiers::SHIFT), command("x")];
    assert_eq!(
        panel.inputs(&extended),
        [typed("ab")],
        "a cut from the click to the end"
    );
    let shift = Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Primary),
        point: Point::new(8.0, 10.0),
        modifiers: Modifiers::SHIFT,
    });
    panel.input(&shift);
    assert_eq!(
        panel.input(&command("c")).copied.as_deref(),
        Some("ab"),
        "Shift+click extends"
    );
}

#[test]
fn the_caret_draws_only_in_the_focused_field_of_a_focused_panel() {
    let mut panel = named("ab");
    panel.input(&key(NamedKey::End));
    // 8 pixels of padding and two characters of 6.
    let caret = rect(20.0, 4.0, 1.0, 12.0);
    assert!(
        filled(&panel.view().commands, ColorToken::Text).contains(&caret),
        "the caret"
    );
    let area = panel.view().text_area;
    assert_eq!(
        area,
        Some(TextArea {
            field: rect(0.0, 0.0, 300.0, 20.0),
            caret
        })
    );
    panel.area.focused = false;
    let frame = panel.view();
    assert!(
        !filled(&frame.commands, ColorToken::Text).contains(&caret),
        "no caret"
    );
    assert_eq!(frame.text_area, None, "no text area");
    panel.area.focused = true;
    panel.input(&key(NamedKey::Home));
    panel.input(&key_with(NamedKey::End, Modifiers::SHIFT));
    panel.input(&key(NamedKey::Tab));
    // The period, which Tab selected, has its selection drawn; the name, at y 4, not.
    let highlight = filled(&panel.view().commands, ColorToken::SelectedRow);
    assert_eq!(
        highlight,
        [rect(39.0, 32.0, 12.0, 12.0)],
        "only the focused field's"
    );
    assert!(
        !filled(&panel.view().commands, ColorToken::Text).contains(&caret),
        "moved on"
    );
}

#[test]
fn composed_text_draws_underlined_at_the_caret_until_it_is_committed() {
    let mut panel = named("ab");
    panel.input(&key(NamedKey::End));
    let started = panel.text(&preedit("ka", Some((1, 1))));
    assert!(
        started.messages.is_empty() && started.redraw,
        "composing sends nothing"
    );
    let frame = panel.view();
    assert!(
        texts(&frame.commands).contains(&String::from("abka")),
        "shown at the caret"
    );
    let underline = flat(&frame.commands).into_iter().find_map(|command| {
        if let Command::Segments { segments, stroke } = command
            && stroke.color == ColorToken::Text.into()
        {
            segments.first().copied()
        } else {
            None
        }
    });
    assert_eq!(
        underline,
        Some([Point::new(20.0, 16.0), Point::new(32.0, 16.0)]),
        "under ka"
    );
    let caret = frame.text_area.map(|area| area.caret.x);
    assert_eq!(
        caret,
        Some(26.0),
        "after the k, where the input method's cursor is"
    );
    let edit = panel.input(&key(NamedKey::Backspace));
    assert!(
        edit.used && edit.messages.is_empty(),
        "keys are the input method's: kept, and no edit"
    );
    panel.text(&commit("か"));
    assert_eq!(panel.state.name, "abか", "committed");
    assert!(
        !texts(&panel.view().commands).contains(&String::from("abかka")),
        "no preedit"
    );
    panel.text(&preedit("x", None));
    let ended = panel.text(&preedit("", None));
    assert!(
        ended.messages.is_empty(),
        "an empty preedit inserts nothing"
    );
    assert!(
        texts(&panel.view().commands).contains(&String::from("abか")),
        "nothing composed"
    );
}

#[test]
fn a_selection_in_right_to_left_text_is_highlighted_from_its_left_end() {
    let mut panel = form_panel();
    panel.state.name = "איבגדה".into();
    // The text starts 8 pixels in, 6 pixels a character, and its first letter is the last of
    // the six from the left.
    panel.input(&press(8.0 + 30.0, 10.0));
    panel.input(&moved(8.0 + 12.0, 10.0));
    panel.input(&release(8.0 + 12.0, 10.0));
    let copied = panel.input(&command("c")).copied;
    assert_eq!(copied.as_deref(), Some("יבג"), "leftwards is onwards");
    let highlight = filled(&panel.view().commands, ColorToken::SelectedRow);
    assert_eq!(highlight, [rect(20.0, 4.0, 18.0, 12.0)]);

    // From the start, the selected part runs on to the field's right edge, and to the end to
    // its left one.
    let shown = |panel: &mut Panel<_>, color: ColorToken| -> Vec<(f32, f32)> {
        let mut shown = Vec::new();
        for command in panel.view().commands {
            let Command::Clip { commands, .. } = command else {
                continue;
            };
            for part in commands {
                let Command::Clip { rect, commands, .. } = part else {
                    continue;
                };
                if let [Command::Text { color: ink, .. }] = commands.as_slice()
                    && *ink == color.into()
                {
                    shown.push((rect.x, rect.x + rect.width));
                }
            }
        }
        shown
    };
    let extend = |named| key_with(named, Modifiers::SHIFT);
    let selected = ColorToken::SelectedRowText;
    panel.inputs(&[key(NamedKey::Home), extend(NamedKey::ArrowRight)]);
    let [(from, to)] = shown(&mut panel, selected)[..] else {
        panic!("one selected part");
    };
    assert!((from - 38.0).abs() < 1e-4 && to > 44.0, "{from} {to}");
    panel.inputs(&[key(NamedKey::End), extend(NamedKey::ArrowLeft)]);
    let [(from, to)] = shown(&mut panel, selected)[..] else {
        panic!("one selected part");
    };
    assert!(from < 8.0 && (to - 14.0).abs() < 1e-4, "{from} {to}");
}

#[test]
fn composing_over_a_selection_draws_no_highlight() {
    let mut panel = named("btc");
    panel.input(&command("a"));
    panel.text(&preedit("e", None));
    let commands = panel.view().commands;
    assert_eq!(filled(&commands, ColorToken::SelectedRow), []);
    let colors: Vec<Paint> = flat(&commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Text { content, color, .. } if content == "e" => Some(*color),
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert_eq!(colors, [ColorToken::Text.into()]);
}

#[test]
fn the_first_preedit_replaces_the_selection() {
    let mut panel = named("btc");
    assert_eq!(
        panel.text(&preedit("e", None)).messages,
        [typed("")],
        "the selection goes"
    );
    assert!(
        panel.text(&preedit("et", None)).messages.is_empty(),
        "only the first"
    );
    panel.text(&commit("eth"));
    assert_eq!(panel.state.name, "eth");
}

#[test]
fn losing_focus_ends_composing() {
    let mut panel = named("");
    panel.text(&preedit("ka", None));
    let lost = panel.text(&TextEvent::FocusLost);
    assert!(lost.used && lost.redraw, "used");
    assert!(
        texts(&panel.view().commands)
            .iter()
            .all(|text| !text.contains("ka")),
        "ended"
    );
    let gained = panel.text(&TextEvent::FocusGained);
    assert!(gained.used && gained.redraw, "redraws the ring");
}

#[test]
fn text_events_without_a_focused_field_are_not_used() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(super::APPLY));
    assert!(!panel.text(&commit("x")).used, "a button");
    assert!(!panel.text(&preedit("x", None)).used, "a button");
    panel.ui.set_focus(None);
    assert!(!panel.text(&commit("x")).used, "nothing focused");
}

#[test]
fn a_long_text_scrolls_to_keep_the_caret_in_the_field() {
    let mut panel = named(&"x".repeat(20));
    panel.area.width = 60.0;
    panel.input(&key(NamedKey::End));
    // 120 pixels of text in 44 pixels of room scroll 76 to show the end.
    let origin = |panel: &mut Panel<super::Form>| {
        flat(&panel.view().commands)
            .into_iter()
            .find_map(|command| {
                if let Command::Text {
                    origin, content, ..
                } = command
                    && content.starts_with('x')
                {
                    Some(origin.x)
                } else {
                    None
                }
            })
    };
    assert_eq!(origin(&mut panel), Some(8.0 - 76.0), "scrolled to the end");
    panel.input(&key(NamedKey::Home));
    assert_eq!(origin(&mut panel), Some(8.0), "back at the start");
    panel.input(&key_with(NamedKey::ArrowRight, Modifiers::NONE));
    assert_eq!(origin(&mut panel), Some(8.0), "the caret still shows");
}

#[test]
fn a_number_field_steps_with_the_arrows_and_its_buttons_within_its_limits() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(PERIOD));
    let keys = [
        key(NamedKey::ArrowUp),
        key(NamedKey::ArrowUp),
        key(NamedKey::ArrowDown),
    ];
    assert_eq!(
        panel.inputs(&keys),
        [
            Message::Number(15.0),
            Message::Number(16.0),
            Message::Number(15.0)
        ]
    );
    // Its buttons are at x 0 to 16 and 85 to 101, y 28 to 48.
    assert_eq!(
        panel.inputs(&[press(90.0, 38.0)]),
        [Message::Number(16.0)],
        "up"
    );
    assert_eq!(
        panel.inputs(&[press(8.0, 38.0)]),
        [Message::Number(15.0)],
        "down"
    );
    assert!(panel.inputs(&[press(70.0, 38.0)]).is_empty(), "the unit");
    panel.state.period = 500.0;
    assert_eq!(
        panel.inputs(&[key(NamedKey::ArrowUp)]),
        [],
        "the top: the same value isn't sent again"
    );
    panel.state.period = 1.0;
    assert_eq!(panel.inputs(&[press(8.0, 38.0)]), [], "the bottom");
    assert!(
        texts(&panel.view().commands).contains(&String::from("bars")),
        "the unit"
    );
}

#[test]
fn a_typed_number_is_read_on_enter_or_when_focus_leaves() {
    let mut panel = form_panel();
    panel.inputs(&[key(NamedKey::Tab), key(NamedKey::Tab)]);
    assert_eq!(panel.ui.focus(), Some(PERIOD));
    assert!(
        panel.text(&commit("21")).messages.is_empty(),
        "kept while typing"
    );
    assert!(
        texts(&panel.view().commands).contains(&String::from("21")),
        "shown"
    );
    assert_eq!(
        panel.inputs(&[key(NamedKey::Enter)]),
        [Message::Number(21.0)],
        "Enter"
    );
    panel.text(&commit("9"));
    assert_eq!(
        panel.inputs(&[key(NamedKey::Tab)]),
        [Message::Number(219.0)],
        "Tab away"
    );
    panel.input(&key_with(NamedKey::Tab, Modifiers::SHIFT));
    panel.text(&commit("9000"));
    assert_eq!(
        panel.inputs(&[press(5.0, 140.0)]),
        [Message::Number(500.0)],
        "a press elsewhere"
    );
    panel.input(&press(20.0, 38.0));
    panel.text(&commit("abc"));
    let dropped = panel.text(&TextEvent::FocusLost);
    assert!(dropped.messages.is_empty(), "not a number");
    assert!(
        texts(&panel.view().commands).contains(&String::from("500")),
        "back to the value"
    );
    panel.text(&TextEvent::FocusGained);
    panel.text(&commit("7"));
    let escape = panel.input(&key(NamedKey::Escape));
    assert!(
        escape.used && escape.messages.is_empty(),
        "Escape drops what was typed"
    );
    assert_eq!(
        panel.inputs(&[key(NamedKey::Enter)]),
        [],
        "nothing left to read"
    );
    let up = panel.inputs(&[key(NamedKey::Backspace), key(NamedKey::ArrowUp)]);
    assert_eq!(up, [Message::Number(51.0)], "a step reads what is typed");
}

#[test]
fn the_caret_reads_where_it_stands_and_nothing_over_a_selection() {
    let panel = form_panel();
    assert_eq!(panel.ui.caret(NAME), Some(0), "an untouched field");
    let mut panel = named("btc");
    assert_eq!(panel.ui.caret(NAME), None, "Tab selected the name");
    panel.input(&key(NamedKey::End));
    assert_eq!(panel.ui.caret(NAME), Some(3), "at the end");
    panel.input(&key(NamedKey::ArrowLeft));
    assert_eq!(panel.ui.caret(NAME), Some(2), "one back");
    panel.text(&commit("é"));
    assert_eq!(
        panel.ui.caret(NAME),
        Some(4),
        "a byte offset, past the two bytes of é"
    );
    panel.input(&key_with(NamedKey::ArrowLeft, Modifiers::SHIFT));
    assert_eq!(panel.ui.caret(NAME), None, "a selection again");
}

#[test]
fn a_set_caret_takes_the_next_key_and_stays_within_the_text() {
    let mut panel = named("bé");
    panel.ui.set_caret(NAME, 1);
    assert_eq!(
        panel.ui.caret(NAME),
        Some(1),
        "between b and é, nothing selected"
    );
    let sent = panel.text(&commit("x"));
    assert_eq!(sent.messages, [typed("bxé")], "typing goes in at the caret");
    // "bxé" is four bytes: 4 is its end, and 3 falls inside é, which starts at 2.
    for (asked, kept) in [(99, 4), (3, 2)] {
        panel.ui.set_caret(NAME, asked);
        drop(panel.view());
        assert_eq!(panel.ui.caret(NAME), Some(kept), "{asked} draws at {kept}");
    }
}

#[test]
fn a_field_composes_until_the_text_is_committed() {
    let mut panel = named("ab");
    assert!(!panel.ui.is_composing());
    panel.text(&preedit("n", None));
    assert!(panel.ui.is_composing());
    panel.text(&commit("ñ"));
    assert!(!panel.ui.is_composing());
}

#[test]
fn a_cancelled_press_or_touch_waits_for_no_release() {
    let mut panel = fixed(three_buttons);
    panel.input(&press(5.0, 5.0));
    panel.ui.cancel_press();
    assert_eq!(panel.inputs(&[release(5.0, 5.0)]), []);

    panel.input(&touch(TouchPhase::Started, 1, 5.0, 5.0));
    panel.ui.cancel_press();
    let other = [
        touch(TouchPhase::Started, 2, 5.0, 60.0),
        touch(TouchPhase::Ended, 2, 5.0, 60.0),
    ];
    assert_eq!(
        panel.inputs(&other),
        [Message::Pressed(3)],
        "another finger"
    );
}
