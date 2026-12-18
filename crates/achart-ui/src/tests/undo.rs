//! Undo and redo in text and number fields (#463).

use alloc::format;
use alloc::string::String;
use alloc::vec;

use achart_draw::input::{
    Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey, TextEvent,
};

use super::{APPLY, NAME, PERIOD, form_panel, texts};
use crate::history::MAX_STEPS;
use crate::testing::{Message, Panel, command, commit, key, key_with, press};
use crate::{Area, Key, Widget};

const SHIFT_CONTROL: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::CONTROL
};

const SHIFT_META: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::META
};

const ALT_META: Modifiers = Modifiers {
    alt: true,
    ..Modifiers::META
};

const ALT_GR: Modifiers = Modifiers {
    control: true,
    ..Modifiers::ALT
};

fn chord(text: &str, own: &str, modifiers: Modifiers) -> Input {
    Input::Key(KeyEvent {
        key: KeyName::Character(text.into()),
        unmodified: KeyName::Character(own.into()),
        state: KeyState::Pressed,
        modifiers,
    })
}

fn repeated(input: Input) -> Input {
    let Input::Key(event) = input else {
        return input;
    };
    Input::Key(KeyEvent {
        state: KeyState::Repeated,
        ..event
    })
}

fn preedit(text: &str) -> TextEvent {
    TextEvent::Preedit {
        text: text.into(),
        cursor: None,
    }
}

fn typed(text: &str) -> Message {
    Message::Typed(text.into())
}

fn type_chars<S: 'static>(panel: &mut Panel<S>, chars: &str) {
    for ch in chars.chars() {
        let mut buf = [0_u8; 4];
        panel.text(&commit(ch.encode_utf8(&mut buf)));
    }
}

fn focused_name(initial: &str) -> Panel<super::Form> {
    let mut panel = form_panel();
    panel.state.name = initial.into();
    panel.input(&key(NamedKey::Tab));
    panel.input(&key(NamedKey::End));
    panel
}

#[test]
fn typing_a_contiguous_run_coalesces_and_movement_or_deletion_starts_a_new_step() {
    let mut panel = focused_name("");
    type_chars(&mut panel, "abc");
    panel.input(&key(NamedKey::ArrowLeft));
    type_chars(&mut panel, "xy");
    assert_eq!(panel.state.name, "abxyc");

    let first = panel.input(&command("z"));
    assert_eq!(first.messages, [typed("abc")], "undoes the second run");
    assert!(first.used && first.redraw);
    assert_eq!(panel.state.name, "abc");
    // Caret returned to offset 2, where "xy" was inserted.
    panel.text(&commit("!"));
    assert_eq!(panel.state.name, "ab!c", "caret restored before typing");

    assert_eq!(panel.input(&command("z")).messages, [typed("abc")]);
    assert_eq!(
        panel.input(&command("z")).messages,
        [typed("")],
        "undoes the first typing run as one step"
    );

    // Deleting breaks a typing run and forms its own step; Backspace and Delete stay separate.
    type_chars(&mut panel, "hello");
    panel.input(&key(NamedKey::ArrowLeft));
    panel.input(&key(NamedKey::Backspace));
    panel.input(&key(NamedKey::Backspace));
    panel.input(&key(NamedKey::Delete));
    assert_eq!(panel.state.name, "he");
    assert_eq!(panel.input(&command("z")).messages, [typed("heo")]);
    assert_eq!(
        panel.input(&command("z")).messages,
        [typed("hello")],
        "backspace run undone together"
    );
    assert_eq!(panel.input(&command("z")).messages, [typed("")]);
}

#[test]
fn undo_and_redo_shortcuts_work_across_platforms_and_new_edits_clear_redo() {
    let mut panel = focused_name("");
    type_chars(&mut panel, "one");
    panel.input(&key(NamedKey::End));
    type_chars(&mut panel, " two");
    assert_eq!(panel.state.name, "one two");

    // Ctrl+Z undoes, Ctrl+Y redoes.
    assert_eq!(panel.input(&command("z")).messages, [typed("one")]);
    assert_eq!(panel.input(&command("y")).messages, [typed("one two")]);

    // Meta+Z undoes, Meta+Shift+Z redoes.
    let meta_z = chord("z", "z", Modifiers::META);
    let meta_shift_z = chord("Z", "z", SHIFT_META);
    assert_eq!(panel.input(&meta_z).messages, [typed("one")]);
    assert_eq!(panel.input(&meta_shift_z).messages, [typed("one two")]);

    // Ctrl+Shift+Z and Meta+Y redo as well; held Ctrl+Z repeats step by step.
    let ctrl_shift_z = chord("Z", "z", SHIFT_CONTROL);
    let meta_y = chord("y", "y", Modifiers::META);
    assert_eq!(
        panel.inputs(&[command("z"), repeated(command("z"))]),
        [typed("one"), typed("")],
        "held Ctrl+Z repeats"
    );
    assert_eq!(panel.input(&ctrl_shift_z).messages, [typed("one")]);
    assert_eq!(panel.input(&meta_y).messages, [typed("one two")]);

    // A new edit after undo clears the redo stack.
    assert_eq!(panel.input(&command("z")).messages, [typed("one")]);
    type_chars(&mut panel, "!");
    assert_eq!(panel.state.name, "one!");
    let no_redo = panel.input(&command("y"));
    assert!(no_redo.used && !no_redo.redraw && no_redo.messages.is_empty());
    assert_eq!(panel.state.name, "one!");
}

#[test]
fn empty_stacks_consume_undo_and_redo_while_non_history_chords_pass_through() {
    let mut panel = focused_name("btc");
    for shortcut in [
        command("z"),
        command("y"),
        chord("z", "z", Modifiers::META),
        chord("Z", "z", SHIFT_CONTROL),
        chord("Z", "z", SHIFT_META),
        chord("y", "y", Modifiers::META),
    ] {
        let response = panel.input(&shortcut);
        assert!(response.used, "{shortcut:?} must not reach the host keymap");
        assert!(!response.redraw, "{shortcut:?} changed nothing");
        assert!(response.messages.is_empty(), "{shortcut:?} sent nothing");
    }

    // Chords that are not undo/redo pass through to the host keymap.
    for passthrough in [
        chord("z", "z", Modifiers::ALT),
        chord("z", "z", ALT_META),
        chord("Y", "y", SHIFT_CONTROL),
        key_with(NamedKey::Space, Modifiers::CONTROL),
        key_with(NamedKey::Space, Modifiers::META),
    ] {
        let response = panel.input(&passthrough);
        assert!(!response.used, "{passthrough:?} goes to the host keymap");
    }

    // AltGr+Z types a character rather than triggering undo.
    type_chars(&mut panel, "x");
    let alt_gr_z = chord("ż", "z", ALT_GR);
    let response = panel.input(&alt_gr_z);
    assert!(response.used && response.messages.is_empty());
    assert_eq!(panel.state.name, "btcx", "AltGr+Z did not undo");
}

#[test]
fn delete_cut_paste_and_selection_replacement_undo_and_redo() {
    let mut panel = focused_name("abcdef");
    // Forward Delete run at offset 1.
    panel.inputs(&[key(NamedKey::Home), key(NamedKey::ArrowRight)]);
    panel.inputs(&[key(NamedKey::Delete), key(NamedKey::Delete)]);
    assert_eq!(panel.state.name, "adef");
    assert_eq!(panel.input(&command("z")).messages, [typed("abcdef")]);
    assert_eq!(panel.input(&command("y")).messages, [typed("adef")]);

    // Select "de" (1..3) and cut with Ctrl+X.
    panel.inputs(&[
        key_with(NamedKey::ArrowRight, Modifiers::SHIFT),
        key_with(NamedKey::ArrowRight, Modifiers::SHIFT),
    ]);
    let cut = panel.input(&command("x"));
    assert_eq!(cut.copied.as_deref(), Some("de"));
    assert_eq!(panel.state.name, "af");
    assert_eq!(panel.input(&command("z")).messages, [typed("adef")]);
    // Selection "de" was restored, so Ctrl+C copies it back.
    assert_eq!(panel.input(&command("c")).copied.as_deref(), Some("de"));

    // Paste (multi-char commit) replaces the selection as one step and does not merge with typing.
    panel.text(&commit("XY"));
    assert_eq!(panel.state.name, "aXYf");
    type_chars(&mut panel, "!");
    assert_eq!(panel.state.name, "aXY!f");
    assert_eq!(panel.input(&command("z")).messages, [typed("aXYf")]);
    assert_eq!(panel.input(&command("z")).messages, [typed("adef")]);

    // Backspace over a selection is its own step, separate from subsequent Backspace presses.
    panel.input(&key(NamedKey::Backspace));
    assert_eq!(panel.state.name, "af");
    panel.input(&key(NamedKey::Backspace));
    assert_eq!(panel.state.name, "f");
    assert_eq!(panel.input(&command("z")).messages, [typed("af")]);
    assert_eq!(panel.input(&command("z")).messages, [typed("adef")]);

    // Typing over a selection (as after Tab) coalesces the replacement typing into one step.
    panel.input(&command("a"));
    type_chars(&mut panel, "é");
    type_chars(&mut panel, "x");
    assert_eq!(panel.state.name, "éx");
    assert_eq!(panel.input(&command("z")).messages, [typed("adef")]);
}

#[test]
fn ime_commits_and_preedit_selection_replacement_undo_cleanly() {
    let mut panel = focused_name("");
    type_chars(&mut panel, "ab");
    panel.text(&preedit("ka"));
    panel.text(&commit("か"));
    type_chars(&mut panel, "c");
    assert_eq!(panel.state.name, "abかc");

    assert_eq!(panel.input(&command("z")).messages, [typed("abか")]);
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);
    assert_eq!(panel.input(&command("z")).messages, [typed("")]);
    assert_eq!(panel.input(&command("y")).messages, [typed("ab")]);
    assert_eq!(panel.input(&command("y")).messages, [typed("abか")]);

    // Preedit over a selection deletes it, then the matching commit finishes that one step.
    panel.input(&command("a"));
    panel.text(&preedit("e"));
    assert_eq!(panel.state.name, "");
    panel.text(&preedit("et"));
    panel.text(&commit("eth"));
    assert_eq!(panel.state.name, "eth");
    assert_eq!(
        panel.input(&command("z")).messages,
        [typed("abか")],
        "selection deletion and IME commit undo together"
    );
    assert_eq!(panel.input(&command("y")).messages, [typed("eth")]);

    // Cancelling preedit after it cleared a selection still lets undo restore the selection.
    panel.input(&command("a"));
    panel.text(&preedit("k"));
    assert_eq!(panel.state.name, "");
    panel.text(&preedit(""));
    assert_eq!(panel.input(&command("z")).messages, [typed("eth")]);
}

fn plain_key(ch: &str) -> Input {
    chord(ch, ch, Modifiers::NONE)
}

fn decimal_panel() -> Panel<f64> {
    let mut panel = Panel::new(
        1.0,
        |&value| {
            Widget::column(vec![
                Widget::number_field(PERIOD, "Step", value, (0.0, 10.0, 0.05), Message::Number),
                Widget::button(APPLY, "Apply", Message::Pressed(1)),
            ])
        },
        |state, message| {
            if let Message::Number(value) = message {
                *state = value;
            }
        },
    );
    panel.input(&key(NamedKey::Tab));
    panel
}

#[test]
fn desktop_ime_empty_preedit_before_commit_keeps_ime_classification_and_isolation() {
    let mut panel = focused_name("");
    type_chars(&mut panel, "ab");
    // Desktop backends (macOS, Windows, Wayland, X11) send Preedit("") immediately before Commit.
    panel.text(&preedit("ka"));
    panel.text(&preedit(""));
    panel.text(&commit("か"));
    panel.input(&plain_key("c"));
    panel.text(&commit("c"));
    assert_eq!(panel.state.name, "abかc");
    assert_eq!(panel.input(&command("z")).messages, [typed("abか")]);
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);

    // Selection replacement + Preedit("") + Commit stays one undo step.
    panel.input(&command("a"));
    panel.text(&preedit("e"));
    panel.text(&preedit("et"));
    panel.text(&preedit(""));
    panel.text(&commit("eth"));
    assert_eq!(panel.state.name, "eth");
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);
    assert_eq!(panel.input(&command("y")).messages, [typed("eth")]);

    // Cancelled composition followed by a plain key does not merge with the cleared selection.
    panel.input(&command("a"));
    panel.text(&preedit("k"));
    panel.text(&preedit(""));
    panel.input(&plain_key("a"));
    panel.text(&commit("a"));
    assert_eq!(panel.input(&command("z")).messages, [typed("")]);
    assert_eq!(panel.input(&command("z")).messages, [typed("eth")]);

    // FocusLost after Preedit("") also clears the pending IME commit marker.
    panel.input(&command("a"));
    panel.text(&preedit("k"));
    panel.text(&preedit(""));
    panel.text(&TextEvent::FocusLost);
    panel.text(&TextEvent::FocusGained);
    panel.text(&commit("a"));
    assert_eq!(panel.input(&command("z")).messages, [typed("")]);
    assert_eq!(panel.input(&command("z")).messages, [typed("eth")]);

    // A stray Preedit("") with no active preedit does not classify the next commits as IME.
    panel.text(&preedit(""));
    type_chars(&mut panel, "xy");
    assert_eq!(panel.input(&command("z")).messages, [typed("eth")]);
}

#[test]
fn decimal_and_clamped_number_commits_keep_history_while_noop_reformat_clears() {
    let mut panel = decimal_panel();
    // Typing "1.5" + Enter reformats to "1.50" while preserving undo to "1.00".
    type_chars(&mut panel, "1.5");
    assert_eq!(
        panel.input(&key(NamedKey::Enter)).messages,
        [Message::Number(1.5)]
    );
    assert!(texts(&panel.view().commands).contains(&String::from("1.50")));
    assert!(panel.input(&command("z")).redraw);
    assert!(texts(&panel.view().commands).contains(&String::from("1.00")));
    assert!(panel.input(&command("y")).redraw);
    assert!(texts(&panel.view().commands).contains(&String::from("1.50")));

    // Clamping "99" to 10.00 on Enter keeps undo back to "1.50".
    panel.input(&command("a"));
    type_chars(&mut panel, "99");
    assert_eq!(
        panel.input(&key(NamedKey::Enter)).messages,
        [Message::Number(10.0)]
    );
    assert!(texts(&panel.view().commands).contains(&String::from("10.00")));
    assert!(panel.input(&command("z")).redraw);
    assert!(texts(&panel.view().commands).contains(&String::from("1.50")));
    assert!(panel.input(&command("y")).redraw);

    // Committing a different spelling of the already-held value clears history instead of
    // leaving a no-op undo step.
    panel.input(&command("a"));
    type_chars(&mut panel, "10");
    assert!(panel.input(&key(NamedKey::Enter)).messages.is_empty());
    assert!(texts(&panel.view().commands).contains(&String::from("10.00")));
    assert!(!panel.input(&command("z")).redraw);

    // Committing by focus loss (Tab) keeps history; invalid text clears it.
    panel.input(&command("a"));
    type_chars(&mut panel, "2.5");
    assert_eq!(
        panel.input(&key(NamedKey::Tab)).messages,
        [Message::Number(2.5)]
    );
    panel.ui.set_focus(Some(PERIOD));
    assert!(panel.input(&command("z")).redraw);
    assert!(texts(&panel.view().commands).contains(&String::from("10.00")));
    panel.input(&command("a"));
    type_chars(&mut panel, "abc");
    panel.input(&key(NamedKey::Enter));
    assert!(!panel.input(&command("z")).redraw);
}

#[test]
fn uppercase_unmodified_redo_and_horizontal_scroll_restore_on_undo() {
    let mut panel = focused_name("");
    panel.area = Area {
        width: 80.0,
        height: 100.0,
        focused: true,
    };
    let start_x = panel.view().text_area.map(|area| area.caret.x);

    type_chars(&mut panel, "0123456789abcdefghij");
    let scrolled = panel.view().text_area;
    assert!(scrolled.is_some(), "focused field reports a text area");
    if let Some(area) = scrolled {
        assert!(
            area.caret.x <= area.field.x + area.field.width,
            "scrolled caret stays inside the narrow field"
        );
    }

    assert_eq!(panel.input(&command("z")).messages, [typed("")]);
    let after_undo_x = panel.view().text_area.map(|area| area.caret.x);
    assert_eq!(
        after_undo_x, start_x,
        "horizontal scroll and caret return to the start on undo"
    );

    // Uppercase unmodified "Z" (as web / fallback backends may send with Shift) still redoes.
    let upper_shift_z = chord("Z", "Z", SHIFT_CONTROL);
    assert_eq!(
        panel.input(&upper_shift_z).messages,
        [typed("0123456789abcdefghij")]
    );
}

#[test]
fn click_enter_focus_change_and_noop_commit_break_the_active_run() {
    // Clicking at the caret's current position breaks the typing run.
    let mut panel = focused_name("");
    type_chars(&mut panel, "ab");
    // Padding 8 + two chars of 6 = x 20.
    panel.input(&press(20.0, 10.0));
    type_chars(&mut panel, "c");
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);

    // Enter breaks the typing run.
    let mut panel = focused_name("");
    type_chars(&mut panel, "ab");
    panel.input(&key(NamedKey::Enter));
    type_chars(&mut panel, "c");
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);

    // FocusLost breaks the typing run.
    let mut panel = focused_name("");
    type_chars(&mut panel, "ab");
    panel.text(&TextEvent::FocusLost);
    panel.text(&TextEvent::FocusGained);
    type_chars(&mut panel, "c");
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);

    // set_focus away and back breaks the typing run.
    let mut panel = focused_name("");
    type_chars(&mut panel, "ab");
    panel.ui.set_focus(Some(APPLY));
    panel.ui.set_focus(Some(NAME));
    type_chars(&mut panel, "c");
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);

    // Clicking empty background (move_focus) breaks the typing run.
    let mut panel = focused_name("");
    type_chars(&mut panel, "ab");
    panel.input(&press(200.0, 190.0));
    panel.ui.set_focus(Some(NAME));
    type_chars(&mut panel, "c");
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);

    // An empty commit with no selection breaks the run without pushing a duplicate step.
    let mut panel = focused_name("");
    type_chars(&mut panel, "ab");
    panel.text(&commit(""));
    type_chars(&mut panel, "c");
    assert_eq!(panel.input(&command("z")).messages, [typed("ab")]);
    assert_eq!(panel.input(&command("z")).messages, [typed("")]);
}

#[test]
fn number_field_drafts_undo_redo_and_clear_on_escape_step_or_set_focus() {
    let mut panel = form_panel();
    panel.inputs(&[key(NamedKey::Tab), key(NamedKey::Tab)]);
    assert_eq!(panel.ui.focus(), Some(PERIOD));

    // Type "21" over selected "14", then Backspace to "2".
    type_chars(&mut panel, "21");
    panel.input(&key(NamedKey::Backspace));
    assert!(texts(&panel.view().commands).contains(&String::from("2")));

    // Undo restores draft "21", then "14", without sending Number messages.
    let u1 = panel.input(&command("z"));
    assert!(u1.used && u1.redraw && u1.messages.is_empty());
    assert!(texts(&panel.view().commands).contains(&String::from("21")));
    let u2 = panel.input(&command("z"));
    assert!(u2.used && u2.redraw && u2.messages.is_empty());
    assert!(texts(&panel.view().commands).contains(&String::from("14")));

    // Empty stack still consumes Ctrl+Z on a number field.
    let u3 = panel.input(&command("z"));
    assert!(u3.used && !u3.redraw && u3.messages.is_empty());

    // Redo restores "21", and Enter commits 21 and breaks the run.
    let r1 = panel.input(&command("y"));
    assert!(r1.used && r1.redraw && r1.messages.is_empty());
    assert!(texts(&panel.view().commands).contains(&String::from("21")));
    assert_eq!(
        panel.inputs(&[key(NamedKey::Enter)]),
        [Message::Number(21.0)]
    );

    // Typing after Enter starts a new step; undo returns to 21, then 14.
    type_chars(&mut panel, "3");
    assert!(texts(&panel.view().commands).contains(&String::from("213")));
    panel.input(&command("z"));
    assert!(texts(&panel.view().commands).contains(&String::from("21")));
    panel.input(&command("z"));
    assert!(texts(&panel.view().commands).contains(&String::from("14")));

    // Escape drops the draft and clears the redo stack.
    let esc = panel.input(&key(NamedKey::Escape));
    assert!(esc.used && esc.redraw);
    let no_redo = panel.input(&command("y"));
    assert!(no_redo.used && !no_redo.redraw);
    assert!(texts(&panel.view().commands).contains(&String::from("21")));

    // set_focus dropping a draft clears redo even when the draft matched the formatted value.
    panel.input(&command("a"));
    type_chars(&mut panel, "99");
    panel.input(&command("z"));
    panel.ui.set_focus(Some(NAME));
    panel.ui.set_focus(Some(PERIOD));
    assert!(!panel.input(&command("y")).redraw, "redo cleared");

    // Stepping with ArrowUp clears history.
    panel.input(&command("a"));
    type_chars(&mut panel, "30");
    assert_eq!(
        panel.inputs(&[key(NamedKey::ArrowUp)]),
        [Message::Number(31.0)]
    );
    assert!(!panel.input(&command("z")).redraw, "step cleared history");
}

#[test]
fn history_is_kept_per_field_and_cleared_when_replaced_externally() {
    // Two fields keep independent histories.
    let mut panel = form_panel();
    panel.ui.set_focus(Some(NAME));
    type_chars(&mut panel, "eth");
    panel.ui.set_focus(Some(PERIOD));
    panel.input(&command("a"));
    type_chars(&mut panel, "42");
    panel.input(&command("z"));
    assert!(texts(&panel.view().commands).contains(&String::from("14")));
    assert_eq!(panel.state.name, "eth", "other field untouched");
    panel.ui.set_focus(Some(NAME));
    assert_eq!(panel.input(&command("z")).messages, [typed("")]);

    // External replacement on a TextField clears both undo and redo (both non-empty), even
    // without an intervening view().
    type_chars(&mut panel, "sol");
    panel.input(&key(NamedKey::End));
    type_chars(&mut panel, "x");
    assert_eq!(panel.input(&command("z")).messages, [typed("sol")]);
    panel.state.name = "ada".into();
    let undo = panel.input(&command("z"));
    assert!(undo.used && !undo.redraw && undo.messages.is_empty());
    let redo = panel.input(&command("y"));
    assert!(redo.used && !redo.redraw && redo.messages.is_empty());
    assert_eq!(panel.state.name, "ada");

    // External replacement on a NumberField clears history once no draft is open.
    panel.ui.set_focus(Some(PERIOD));
    panel.input(&command("a"));
    type_chars(&mut panel, "55");
    assert_eq!(
        panel.input(&key(NamedKey::Enter)).messages,
        [Message::Number(55.0)]
    );
    panel.state.period = 88.0;
    panel.view();
    assert!(!panel.input(&command("z")).redraw, "external value reset");
    assert!(texts(&panel.view().commands).contains(&String::from("88")));
}

#[test]
fn history_is_dropped_when_a_field_leaves_the_tree() {
    let mut toggling = Panel::new(
        (true, String::from("abc")),
        |(shown, name)| {
            let mut children = vec![Widget::button(Key(2), "Toggle", Message::Pressed(2))];
            if *shown {
                children.push(Widget::text_field(
                    NAME,
                    "Name",
                    name.as_str(),
                    Message::Typed,
                ));
            }
            Widget::column(children)
        },
        |(shown, name), message| match message {
            Message::Pressed(_) => *shown = !*shown,
            Message::Typed(text) => *name = text,
            Message::Toggled(_)
            | Message::Submitted
            | Message::Number(_)
            | Message::Chose(_)
            | Message::Selected(_)
            | Message::Sorted(_)
            | Message::Resized(..) => {}
        },
    );
    toggling.ui.set_focus(Some(NAME));
    toggling.input(&key(NamedKey::End));
    toggling.text(&commit("d"));
    assert_eq!(toggling.state.1, "abcd");
    // Hide the field, settle via view, then show it again.
    toggling.ui.set_focus(Some(Key(2)));
    toggling.input(&key(NamedKey::Space));
    toggling.view();
    toggling.input(&key(NamedKey::Space));
    toggling.ui.set_focus(Some(NAME));
    let after_return = toggling.input(&command("z"));
    assert!(after_return.used && !after_return.redraw && after_return.messages.is_empty());
    assert_eq!(toggling.state.1, "abcd", "history went when the field left");
}

#[test]
fn undo_history_evicts_oldest_steps_past_the_cap() {
    let mut panel = focused_name("");
    let total = MAX_STEPS + 10;
    for step in 1..=total {
        panel.input(&command("a"));
        panel.text(&commit(&format!("v{step}")));
    }
    let mut undone = 0;
    while !panel.input(&command("z")).messages.is_empty() {
        undone += 1;
    }
    assert_eq!(undone, MAX_STEPS, "capped at MAX_STEPS");
    assert_eq!(panel.state.name, "v10", "oldest ten steps were evicted");
}
