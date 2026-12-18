use achart_web::Point;
use achart_web::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};

use super::{key, key_of, modifiers, point, pointer, touch, wheel};

const AT: Point = Point { x: 12.5, y: 30.0 };

#[test]
fn each_modifier_has_its_bit() {
    let cases = [
        (0, Modifiers::NONE),
        (1, Modifiers::SHIFT),
        (2, Modifiers::CONTROL),
        (4, Modifiers::ALT),
        (8, Modifiers::META),
        (
            15,
            Modifiers {
                shift: true,
                control: true,
                alt: true,
                meta: true,
            },
        ),
        (16, Modifiers::NONE),
    ];
    for (bits, expected) in cases {
        assert_eq!(modifiers(bits), expected, "{bits}");
    }
}

#[test]
fn a_point_is_css_pixels() {
    assert_eq!(point(12.5, 30.0), AT, "the same point");
}

#[test]
fn pointer_actions_and_dom_buttons() {
    let cases = [
        ("move", 0, PointerAction::Moved),
        ("leave", 0, PointerAction::Left),
        ("down", 0, PointerAction::Pressed(Button::Primary)),
        ("down", 1, PointerAction::Pressed(Button::Middle)),
        ("down", 2, PointerAction::Pressed(Button::Secondary)),
        ("up", 3, PointerAction::Released(Button::Back)),
        ("up", 4, PointerAction::Released(Button::Forward)),
        ("up", 5, PointerAction::Released(Button::Other(5))),
        ("up", -1, PointerAction::Released(Button::Other(u16::MAX))),
    ];
    for (action, button, expected) in cases {
        let input = pointer(action, button, AT, Modifiers::SHIFT);
        let expected = Input::Pointer(PointerEvent {
            action: expected,
            point: AT,
            modifiers: Modifiers::SHIFT,
        });
        assert_eq!(input, Ok(expected), "{action} {button}");
    }
    assert_eq!(
        pointer("click", 0, AT, Modifiers::NONE),
        Err("`click` isn't a pointer action".to_owned()),
        "an action the DOM's pointer events don't have"
    );
}

#[test]
fn touch_phases() {
    let cases = [
        ("start", TouchPhase::Started),
        ("move", TouchPhase::Moved),
        ("end", TouchPhase::Ended),
        ("cancel", TouchPhase::Cancelled),
    ];
    for (phase, expected) in cases {
        let expected = Input::Touch(TouchEvent {
            phase: expected,
            finger: 7,
            point: AT,
        });
        assert_eq!(touch(phase, 7, AT), Ok(expected), "{phase}");
    }
    assert_eq!(
        touch("hold", 7, AT),
        Err("`hold` isn't a touch phase".to_owned()),
        "a phase that doesn't exist"
    );
}

#[test]
fn wheel_deltas_are_negated_and_pages_count_as_three_lines() {
    let cases = [
        (0, WheelDelta::Pixels { x: -2.0, y: 4.5 }),
        (1, WheelDelta::Lines { x: -2.0, y: 4.5 }),
        (2, WheelDelta::Lines { x: -6.0, y: 13.5 }),
    ];
    for (mode, expected) in cases {
        let expected = Input::Wheel(WheelEvent {
            point: AT,
            delta: expected,
            modifiers: Modifiers::CONTROL,
        });
        let input = wheel(mode, (2.0, -4.5), AT, Modifiers::CONTROL);
        assert_eq!(input, Ok(expected), "deltaMode {mode}");
    }
    assert_eq!(
        wheel(3, (0.0, 1.0), AT, Modifiers::NONE),
        Err("3 isn't a wheel delta mode".to_owned()),
        "a mode the DOM doesn't have"
    );
}

#[test]
fn key_states_and_both_keys() {
    let cases = [
        ("down", KeyState::Pressed),
        ("repeat", KeyState::Repeated),
        ("up", KeyState::Released),
    ];
    for (state, expected) in cases {
        let expected = Input::Key(KeyEvent {
            key: Key::Character("!".into()),
            unmodified: Key::Character("1".into()),
            state: expected,
            modifiers: Modifiers::SHIFT,
        });
        assert_eq!(
            key(state, "!", "1", Modifiers::SHIFT),
            Ok(expected),
            "{state}"
        );
    }
    assert_eq!(
        key("press", "a", "a", Modifiers::NONE),
        Err("`press` isn't a key state".to_owned()),
        "a state that doesn't exist"
    );
}

#[test]
fn dom_key_values_name_keys_or_give_text() {
    let named = [
        ("Enter", NamedKey::Enter),
        ("Escape", NamedKey::Escape),
        ("Tab", NamedKey::Tab),
        (" ", NamedKey::Space),
        ("Backspace", NamedKey::Backspace),
        ("Delete", NamedKey::Delete),
        ("ArrowLeft", NamedKey::ArrowLeft),
        ("ArrowRight", NamedKey::ArrowRight),
        ("ArrowUp", NamedKey::ArrowUp),
        ("ArrowDown", NamedKey::ArrowDown),
        ("Home", NamedKey::Home),
        ("End", NamedKey::End),
        ("PageUp", NamedKey::PageUp),
        ("PageDown", NamedKey::PageDown),
        ("Shift", NamedKey::Shift),
        ("Control", NamedKey::Control),
        ("Alt", NamedKey::Alt),
        ("Meta", NamedKey::Meta),
        ("F1", NamedKey::F1),
        ("F2", NamedKey::F2),
        ("F3", NamedKey::F3),
        ("F4", NamedKey::F4),
        ("F5", NamedKey::F5),
        ("F6", NamedKey::F6),
        ("F7", NamedKey::F7),
        ("F8", NamedKey::F8),
        ("F9", NamedKey::F9),
        ("F10", NamedKey::F10),
        ("F11", NamedKey::F11),
        ("F12", NamedKey::F12),
    ];
    for (value, expected) in named {
        assert_eq!(key_of(value), Key::Named(expected), "{value:?}");
    }
    let others = [
        ("a", Key::Character("a".into())),
        ("+", Key::Character("+".into())),
        ("=", Key::Character("=".into())),
        ("-", Key::Character("-".into())),
        ("_", Key::Character("_".into())),
        ("1", Key::Character("1".into())),
        ("é", Key::Character("é".into())),
        ("ß", Key::Character("ß".into())),
        ("F13", Key::Other),
        ("Unidentified", Key::Other),
        ("", Key::Other),
    ];
    for (value, expected) in others {
        assert_eq!(key_of(value), expected, "{value:?}");
    }
}
