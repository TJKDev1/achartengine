use super::InputTranslator;
use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{self, ModifiersState, NativeKey, SmolStr};

const SHIFT_AND_CONTROL: Modifiers = Modifiers {
    shift: true,
    control: true,
    alt: false,
    meta: false,
};

/// A translator whose cursor has moved to (12.5, 40) with Shift and Control held.
fn translator() -> InputTranslator {
    let mut translator = InputTranslator::new();
    let held = ModifiersState::SHIFT | ModifiersState::CONTROL;
    assert_eq!(
        translator.translate(&WindowEvent::ModifiersChanged(held.into())),
        None,
        "a modifier change is no event of its own"
    );
    translator.cursor_moved(PhysicalPosition::new(12.5, 40.0));
    translator
}

fn pointer(action: PointerAction) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point: Point::new(12.5, 40.0),
        modifiers: SHIFT_AND_CONTROL,
    })
}

#[test]
fn pointer_events_carry_the_last_position_and_modifiers() {
    let mut translator = translator();
    assert_eq!(
        translator.cursor_moved(PhysicalPosition::new(12.5, 40.0)),
        pointer(PointerAction::Moved),
        "a move"
    );
    assert_eq!(
        translator.pointer(PointerAction::Left),
        pointer(PointerAction::Left),
        "leaving keeps the last position"
    );
    assert_eq!(
        InputTranslator::new().pointer(PointerAction::Left),
        Input::Pointer(PointerEvent {
            action: PointerAction::Left,
            point: Point::new(0.0, 0.0),
            modifiers: Modifiers::default(),
        }),
        "a new translator starts at the origin with nothing held"
    );
}

#[test]
fn buttons_map_to_the_engines_names() {
    let translator = translator();
    let cases = [
        (MouseButton::Left, Button::Primary),
        (MouseButton::Right, Button::Secondary),
        (MouseButton::Middle, Button::Middle),
        (MouseButton::Back, Button::Back),
        (MouseButton::Forward, Button::Forward),
        (MouseButton::Other(9), Button::Other(9)),
    ];
    for (winit, button) in cases {
        assert_eq!(
            translator.mouse_button(ElementState::Pressed, winit),
            pointer(PointerAction::Pressed(button)),
            "{winit:?} down"
        );
        assert_eq!(
            translator.mouse_button(ElementState::Released, winit),
            pointer(PointerAction::Released(button)),
            "{winit:?} up"
        );
    }
}

#[test]
fn wheels_report_lines_or_pixels_at_the_cursor() {
    let translator = translator();
    let cases = [
        (
            MouseScrollDelta::LineDelta(1.0, -2.0),
            WheelDelta::Lines { x: 1.0, y: -2.0 },
        ),
        (
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(-3.5, 8.0)),
            WheelDelta::Pixels { x: -3.5, y: 8.0 },
        ),
    ];
    for (winit, delta) in cases {
        assert_eq!(
            translator.wheel(winit),
            Input::Wheel(WheelEvent {
                point: Point::new(12.5, 40.0),
                delta,
                modifiers: SHIFT_AND_CONTROL,
            }),
            "{winit:?}"
        );
    }
}

#[test]
fn named_keys_map_to_the_engines_names() {
    use NamedKey as Engine;
    use keyboard::NamedKey as Winit;
    let cases = [
        (Winit::Enter, Engine::Enter),
        (Winit::Escape, Engine::Escape),
        (Winit::Tab, Engine::Tab),
        (Winit::Space, Engine::Space),
        (Winit::Backspace, Engine::Backspace),
        (Winit::Delete, Engine::Delete),
        (Winit::ArrowLeft, Engine::ArrowLeft),
        (Winit::ArrowRight, Engine::ArrowRight),
        (Winit::ArrowUp, Engine::ArrowUp),
        (Winit::ArrowDown, Engine::ArrowDown),
        (Winit::Home, Engine::Home),
        (Winit::End, Engine::End),
        (Winit::PageUp, Engine::PageUp),
        (Winit::PageDown, Engine::PageDown),
        (Winit::Shift, Engine::Shift),
        (Winit::Control, Engine::Control),
        (Winit::Alt, Engine::Alt),
        (Winit::Super, Engine::Meta),
        (Winit::Meta, Engine::Meta),
        (Winit::F1, Engine::F1),
        (Winit::F2, Engine::F2),
        (Winit::F3, Engine::F3),
        (Winit::F4, Engine::F4),
        (Winit::F5, Engine::F5),
        (Winit::F6, Engine::F6),
        (Winit::F7, Engine::F7),
        (Winit::F8, Engine::F8),
        (Winit::F9, Engine::F9),
        (Winit::F10, Engine::F10),
        (Winit::F11, Engine::F11),
        (Winit::F12, Engine::F12),
    ];
    for (winit, engine) in cases {
        assert_eq!(super::named_key_of(winit), Some(engine), "{winit:?}");
    }
    assert_eq!(
        super::named_key_of(Winit::F13),
        None,
        "a key with no engine name"
    );
}

#[test]
fn key_events_carry_the_key_and_modifiers() {
    let translator = translator();
    let cases = [
        (
            keyboard::Key::Named(keyboard::NamedKey::Escape),
            Key::Named(NamedKey::Escape),
        ),
        (keyboard::Key::Named(keyboard::NamedKey::F13), Key::Other),
        (
            keyboard::Key::Character(SmolStr::new("A")),
            Key::Character("A".into()),
        ),
        (keyboard::Key::Dead(Some('`')), Key::Other),
        (
            keyboard::Key::Unidentified(NativeKey::Unidentified),
            Key::Other,
        ),
    ];
    for (winit, key) in cases {
        assert_eq!(
            translator.key(&winit, &winit, ElementState::Pressed, false),
            Input::Key(KeyEvent {
                key: key.clone(),
                unmodified: key,
                state: KeyState::Pressed,
                modifiers: SHIFT_AND_CONTROL,
            }),
            "{winit:?}"
        );
    }
}

#[test]
fn key_events_carry_the_key_without_modifiers() {
    // Shift+1 on a US layout.
    let bang = keyboard::Key::Character(SmolStr::new("!"));
    let one = keyboard::Key::Character(SmolStr::new("1"));
    let Input::Key(event) = translator().key(&bang, &one, ElementState::Pressed, false) else {
        panic!("a key event");
    };
    assert_eq!(event.key, Key::Character("!".into()));
    assert_eq!(event.unmodified, Key::Character("1".into()));
}

#[test]
fn held_keys_repeat() {
    let translator = translator();
    let escape = keyboard::Key::Named(keyboard::NamedKey::Escape);
    let cases = [
        (ElementState::Pressed, false, KeyState::Pressed),
        (ElementState::Pressed, true, KeyState::Repeated),
        (ElementState::Released, false, KeyState::Released),
        (ElementState::Released, true, KeyState::Released),
    ];
    for (winit, repeat, state) in cases {
        assert_eq!(
            translator.key(&escape, &escape, winit, repeat),
            Input::Key(KeyEvent {
                key: Key::Named(NamedKey::Escape),
                unmodified: Key::Named(NamedKey::Escape),
                state,
                modifiers: SHIFT_AND_CONTROL,
            }),
            "{winit:?}, repeat {repeat}"
        );
    }
}

#[test]
fn every_modifier_is_read() {
    let cases = [
        (
            ModifiersState::SHIFT,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        ),
        (
            ModifiersState::CONTROL,
            Modifiers {
                control: true,
                ..Modifiers::default()
            },
        ),
        (
            ModifiersState::ALT,
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
        ),
        (
            ModifiersState::SUPER,
            Modifiers {
                meta: true,
                ..Modifiers::default()
            },
        ),
    ];
    for (state, modifiers) in cases {
        assert_eq!(super::modifiers_of(state), modifiers, "{state:?}");
    }
}

#[test]
fn touch_phases_map_one_to_one() {
    use winit::event::TouchPhase as Winit;
    let cases = [
        (Winit::Started, TouchPhase::Started),
        (Winit::Moved, TouchPhase::Moved),
        (Winit::Ended, TouchPhase::Ended),
        (Winit::Cancelled, TouchPhase::Cancelled),
    ];
    for (winit, phase) in cases {
        assert_eq!(super::touch_phase_of(winit), phase, "{winit:?}");
    }
}

#[test]
fn touches_carry_their_finger_and_place() {
    assert_eq!(
        super::touched(
            winit::event::TouchPhase::Moved,
            3,
            PhysicalPosition::new(7.5, 9.0)
        ),
        Input::Touch(TouchEvent {
            phase: TouchPhase::Moved,
            finger: 3,
            point: Point::new(7.5, 9.0),
        }),
    );
}
