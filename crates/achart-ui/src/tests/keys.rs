//! Which keys a focused widget keeps from the host's keymap, how held keys repeat, and how Tab
//! is told from its chords.

use alloc::vec;

use achart_draw::input::{
    Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey, TextEvent,
};

use super::{APPLY, BANDS, NAME, PERIOD, SOURCE, form_panel};
use crate::testing::{Message, commit, key, key_with};

fn character(text: &str, modifiers: Modifiers) -> Input {
    typed(text, text, modifiers)
}

/// The key whose own character is `own` typing `text` with `modifiers`.
fn typed(text: &str, own: &str, modifiers: Modifiers) -> Input {
    Input::Key(KeyEvent {
        key: KeyName::Character(text.into()),
        unmodified: KeyName::Character(own.into()),
        state: KeyState::Pressed,
        modifiers,
    })
}

/// `AltGr`, as it arrives: Control and Alt together (ADR 0056).
const ALT_GR: Modifiers = Modifiers {
    control: true,
    ..Modifiers::ALT
};

fn with_state(input: Input, state: KeyState) -> Input {
    let Input::Key(event) = input else {
        return input;
    };
    Input::Key(KeyEvent { state, ..event })
}

fn repeated(named: NamedKey) -> Input {
    with_state(key(named), KeyState::Repeated)
}

fn released(named: NamedKey) -> Input {
    with_state(key(named), KeyState::Released)
}

const SHIFT_ALT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::ALT
};

const SHIFT_META: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::META
};

/// Character keys in a focused text field: whether the field keeps each, and why.
fn character_keys() -> [(Input, bool, &'static str); 10] {
    [
        (
            character("s", Modifiers::NONE),
            true,
            "a letter the keymap may bind",
        ),
        (character("S", Modifiers::SHIFT), true, "a capital"),
        (
            typed("ø", "o", Modifiers::ALT),
            true,
            "a letter typed with Option",
        ),
        (
            character("f", Modifiers::ALT),
            false,
            "Alt with its own letter",
        ),
        (typed("F", "f", SHIFT_ALT), false, "the same with Shift"),
        (
            typed("Ø", "o", SHIFT_ALT),
            true,
            "a capital typed with Option",
        ),
        (
            character("z", Modifiers::ALT),
            false,
            "Alt+Z, a chord, not undo",
        ),
        (typed("ą", "a", ALT_GR), true, "AltGr+A on a Polish layout"),
        (typed("@", "q", ALT_GR), true, "AltGr+Q on a German layout"),
        (character("s", Modifiers::CONTROL), false, "save, a chord"),
    ]
}

/// Character keys on layouts whose own letters aren't ASCII, compared without Unicode's case
/// tables (#732).
fn non_ascii_keys() -> [(Input, bool, &'static str); 7] {
    [
        (
            typed("Č", "č", SHIFT_ALT),
            false,
            "Alt+Shift with its own letter on a Croatian layout",
        ),
        (
            character("ф", Modifiers::ALT),
            false,
            "Alt with its own letter on a Russian layout",
        ),
        (
            typed("Ф", "ф", SHIFT_ALT),
            false,
            "Alt+Shift with its own letter on a Russian layout",
        ),
        (
            typed("Ü", "ü", SHIFT_ALT),
            false,
            "Alt+Shift with its own letter on a German layout",
        ),
        (
            typed("°", "ü", SHIFT_ALT),
            true,
            "Shift+Option+Ü typing a degree sign on a German Mac",
        ),
        (
            typed("Σ", "σ", SHIFT_ALT),
            false,
            "Alt+Shift with its own letter on a Greek layout",
        ),
        (
            typed("ä", "ü", Modifiers::ALT),
            true,
            "another letter on a key whose own isn't ASCII",
        ),
    ]
}

/// Other keys in a focused text field: whether the field keeps each, and why.
fn other_keys() -> [(Input, bool, &'static str); 8] {
    [
        (key(NamedKey::Space), true, "Space"),
        (key(NamedKey::Enter), true, "Enter without a submit"),
        (
            character("z", Modifiers::CONTROL),
            true,
            "undo, the field's (#463)",
        ),
        (character("z", Modifiers::META), true, "undo on macOS"),
        (typed("Z", "z", SHIFT_META), true, "redo on macOS"),
        (character("y", Modifiers::CONTROL), true, "redo"),
        (key(NamedKey::Escape), false, "Escape"),
        (
            key(NamedKey::ArrowUp),
            false,
            "an arrow the field doesn't use",
        ),
    ]
}

#[test]
fn a_focused_field_keeps_the_keys_that_type_and_lets_chords_go_on() {
    let keys = character_keys()
        .into_iter()
        .chain(non_ascii_keys())
        .chain(other_keys());
    for (event, kept, case) in keys {
        let mut panel = form_panel();
        panel.ui.set_focus(Some(NAME));
        let response = panel.input(&event);
        assert_eq!(response.used, kept, "{case}");
        assert!(response.messages.is_empty(), "{case}: no edit");
    }
}

#[test]
fn every_key_belongs_to_the_input_method_while_it_composes() {
    for field in [NAME, PERIOD] {
        let mut panel = form_panel();
        panel.ui.set_focus(Some(field));
        panel.text(&TextEvent::Preedit {
            text: "ka".into(),
            cursor: None,
        });
        for event in [
            key(NamedKey::Backspace),
            key(NamedKey::ArrowUp),
            key(NamedKey::Enter),
            key(NamedKey::Escape),
            character("s", Modifiers::CONTROL),
        ] {
            let response = panel.input(&event);
            assert!(response.used, "{field:?}: {event:?}");
            assert!(response.messages.is_empty(), "{field:?}: {event:?}");
        }
    }
}

#[test]
fn a_held_key_doesnt_press_a_button_tick_a_box_or_toggle_a_dropdown_again() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(APPLY));
    let held = [
        key(NamedKey::Space),
        repeated(NamedKey::Space),
        repeated(NamedKey::Enter),
    ];
    assert_eq!(panel.inputs(&held), [Message::Pressed(15)], "once");
    assert!(panel.input(&repeated(NamedKey::Space)).used, "but kept");
    panel.ui.set_focus(Some(BANDS));
    let held = [key(NamedKey::Space), repeated(NamedKey::Space)];
    assert_eq!(panel.inputs(&held), [Message::Toggled(true)]);
    panel.ui.set_focus(Some(SOURCE));
    panel.inputs(&[key(NamedKey::Enter), repeated(NamedKey::Enter)]);
    assert!(panel.view().popover.is_some(), "still open");
    let repeated_pick = panel.inputs(&[key(NamedKey::ArrowDown), repeated(NamedKey::Enter)]);
    assert!(repeated_pick.is_empty(), "a held Enter doesn't pick");
}

#[test]
fn a_held_arrow_steps_the_shown_number_and_sends_it_when_it_comes_up() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(PERIOD));
    assert_eq!(
        panel.inputs(&[key(NamedKey::ArrowUp)]),
        [Message::Number(15.0)]
    );
    let held = [repeated(NamedKey::ArrowUp), repeated(NamedKey::ArrowUp)];
    assert!(panel.inputs(&held).is_empty(), "nothing sent while held");
    let shown = super::texts(&panel.view().commands);
    assert!(shown.contains(&"17".into()), "the steps show: {shown:?}");
    assert_eq!(
        panel.inputs(&[released(NamedKey::ArrowUp)]),
        [Message::Number(17.0)]
    );
    assert!(
        panel.inputs(&[released(NamedKey::ArrowDown)]).is_empty(),
        "nothing held"
    );
    let other = panel.input(&released(NamedKey::Enter));
    assert!(!other.used, "another key coming up");
}

#[test]
fn a_number_typed_back_to_its_value_sends_nothing() {
    let mut panel = form_panel();
    panel.inputs(&[key(NamedKey::Tab), key(NamedKey::Tab)]);
    panel.text(&commit("14"));
    let entered = panel.input(&key(NamedKey::Enter));
    assert!(
        entered.used && entered.messages.is_empty(),
        "14 is the value"
    );
    panel.input(&crate::testing::command("a"));
    panel.text(&commit("14.0"));
    assert!(
        panel.inputs(&[key(NamedKey::Tab)]).is_empty(),
        "the same number written another way"
    );
}

#[test]
fn enter_sends_the_number_shown_only_if_asked_to() {
    let panel = |sends_shown| {
        let mut panel = crate::testing::Panel::new(
            sends_shown,
            |&sends_shown: &bool| {
                crate::Widget::NumberField(crate::NumberField {
                    key: PERIOD,
                    value: 14.0,
                    sends_shown,
                    min: 1.0,
                    max: 14.0,
                    step: 1.0,
                    unit: "".into(),
                    label: "Period".into(),
                    on_change: Some(crate::Handler::new(Message::Number)),
                })
            },
            |_, _| {},
        );
        panel.ui.set_focus(Some(PERIOD));
        panel
    };
    let enter = [key(NamedKey::Enter), repeated(NamedKey::Enter)];
    let retype = |panel: &mut crate::testing::Panel<bool>, text: &str| {
        panel.input(&crate::testing::command("a"));
        panel.text(&commit(text));
    };

    let mut asked = panel(true);
    assert_eq!(asked.inputs(&enter), [Message::Number(14.0)], "once");
    retype(&mut asked, "14.0");
    assert_eq!(asked.inputs(&enter[..1]), [Message::Number(14.0)], "typed");
    retype(&mut asked, "9");
    assert_eq!(
        asked.inputs(&enter[..1]),
        [Message::Number(9.0)],
        "a new one"
    );
    retype(&mut asked, "x");
    assert!(asked.inputs(&enter[..1]).is_empty(), "not a number");
    retype(&mut asked, "14");
    let left = [key(NamedKey::Tab), key(NamedKey::ArrowUp)];
    assert!(
        asked.inputs(&left).is_empty(),
        "leaving, or a step at the limit"
    );

    let mut set = panel(false);
    assert!(set.inputs(&enter).is_empty(), "set already");
}

#[test]
fn tab_with_control_alt_or_command_is_the_hosts() {
    for modifiers in [Modifiers::CONTROL, Modifiers::ALT, Modifiers::META] {
        let mut panel = form_panel();
        let response = panel.input(&key_with(NamedKey::Tab, modifiers));
        assert!(!response.used, "{modifiers:?}");
        assert_eq!(panel.ui.focus(), None, "{modifiers:?}");
    }
    let mut panel = form_panel();
    panel.input(&key_with(NamedKey::Tab, Modifiers::SHIFT));
    assert_eq!(panel.ui.focus(), Some(APPLY), "Shift is Tab's own");
}

#[test]
fn alt_gr_types_where_control_would_give_a_command() {
    let mut panel = form_panel();
    panel.state.name = "abc".into();
    panel.ui.set_focus(Some(NAME));
    panel.input(&key(NamedKey::End));
    for (text, own) in [("ą", "a"), ("@", "q"), ("ç", "c"), ("€", "x")] {
        let response = panel.input(&typed(text, own, ALT_GR));
        assert!(response.used, "{text}: kept for the commit that follows");
        assert!(response.copied.is_none(), "{text}: not a copy or a cut");
        assert!(response.messages.is_empty(), "{text}: no edit from the key");
    }
    let shown = super::texts(&panel.view().commands);
    assert!(
        super::filled(
            &panel.view().commands,
            achart_draw::theme::ColorToken::SelectedRow
        )
        .is_empty(),
        "AltGr+A selected nothing: {shown:?}"
    );
    assert_eq!(panel.state.name, "abc", "the text stays");
    panel.text(&commit("ą"));
    assert_eq!(panel.state.name, "abcą", "the commit types it");
}

#[test]
fn a_held_enter_submits_once() {
    let mut panel = crate::testing::fixed(|| {
        let mut field = crate::Widget::text_field(crate::Key(1), "Symbol", "btc", Message::Typed);
        if let crate::Widget::TextField(field) = &mut field {
            field.on_submit = Some(Message::Submitted);
        }
        field
    });
    panel.input(&key(NamedKey::Tab));
    let held = [
        key(NamedKey::Enter),
        repeated(NamedKey::Enter),
        repeated(NamedKey::Enter),
    ];
    assert_eq!(panel.inputs(&held), [Message::Submitted]);
    assert!(
        panel.input(&repeated(NamedKey::Enter)).used,
        "the repeats stay the field's"
    );
}

#[test]
fn tab_while_composing_stays_with_the_input_method() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(NAME));
    panel.text(&TextEvent::Preedit {
        text: "ka".into(),
        cursor: None,
    });
    for tab in [
        key(NamedKey::Tab),
        key_with(NamedKey::Tab, Modifiers::SHIFT),
    ] {
        let response = panel.input(&tab);
        assert!(response.used, "kept");
        assert_eq!(panel.ui.focus(), Some(NAME), "focus stays");
    }
    let shown = super::texts(&panel.view().commands);
    assert!(
        shown.iter().any(|text| text.contains("ka")),
        "still composing: {shown:?}"
    );
}

#[test]
fn a_list_keeps_its_moving_keys_at_either_end() {
    let mut panel = crate::testing::fixed(|| {
        crate::Widget::List(crate::List {
            key: crate::Key(1),
            rows: crate::testing::rows("r", 2),
            selected: Some(1),
            shown: 2,
            label: "L".into(),
            on_select: Some(crate::Handler::new(Message::Selected)),
        })
    });
    panel.input(&key(NamedKey::Tab));
    for named in [NamedKey::ArrowDown, NamedKey::PageDown, NamedKey::End] {
        let at_end = panel.input(&key(named));
        assert!(
            at_end.used && at_end.messages.is_empty(),
            "{named:?} at the last row"
        );
    }
    let other = panel.input(&key(NamedKey::Escape));
    assert!(!other.used, "a key a list doesn't use goes on");
    assert_eq!(
        panel.inputs(&[key(NamedKey::ArrowUp)]),
        vec![Message::Selected(0)]
    );
    let mut top = crate::testing::fixed(|| {
        crate::Widget::List(crate::List {
            key: crate::Key(1),
            rows: crate::testing::rows("r", 2),
            selected: Some(0),
            shown: 2,
            label: "L".into(),
            on_select: Some(crate::Handler::new(Message::Selected)),
        })
    });
    top.input(&key(NamedKey::Tab));
    for named in [NamedKey::ArrowUp, NamedKey::PageUp, NamedKey::Home] {
        let at_top = top.input(&key(named));
        assert!(
            at_top.used && at_top.messages.is_empty(),
            "{named:?} at the first row"
        );
    }
}
