use super::{InputTranslator, Pressing};
use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{self, KeyCode, ModifiersState, NativeKey, PhysicalKey, SmolStr};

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
        (Winit::ContextMenu, Engine::ContextMenu),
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
            translator.key(&winit, &winit, KeyState::Pressed),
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
    let Input::Key(event) = translator().key(&bang, &one, KeyState::Pressed) else {
        panic!("a key event");
    };
    assert_eq!(event.key, Key::Character("!".into()));
    assert_eq!(event.unmodified, Key::Character("1".into()));
}

/// The states a translator gives for the events `(state, is_repeat, is_synthetic)` of `key`.
fn states(
    translator: &mut InputTranslator,
    key: KeyCode,
    events: &[(ElementState, bool, bool)],
) -> Vec<KeyState> {
    let each = |&(state, is_repeat, is_synthetic): &(ElementState, bool, bool)| {
        let pressing = Pressing {
            key: PhysicalKey::Code(key),
            state,
            is_repeat,
            is_synthetic,
        };
        translator.key_state(pressing, false)
    };
    events.iter().map(each).collect()
}

#[test]
fn held_keys_repeat() {
    use ElementState::{Pressed, Released};
    let events = [
        (Pressed, false, false),
        (Pressed, true, false),
        (Released, false, false),
        (Released, true, false),
        (Pressed, false, false),
    ];
    assert_eq!(
        states(&mut translator(), KeyCode::Escape, &events),
        [
            KeyState::Pressed,
            KeyState::Repeated,
            KeyState::Released,
            KeyState::Released,
            KeyState::Pressed,
        ]
    );
    let escape = keyboard::Key::Named(keyboard::NamedKey::Escape);
    assert_eq!(
        translator().key(&escape, &escape, KeyState::Repeated),
        Input::Key(KeyEvent {
            key: Key::Named(NamedKey::Escape),
            unmodified: Key::Named(NamedKey::Escape),
            state: KeyState::Repeated,
            modifiers: SHIFT_AND_CONTROL,
        })
    );
}

#[test]
fn a_key_held_while_the_window_gets_the_focus_is_no_press_until_it_comes_up() {
    use ElementState::{Pressed, Released};
    let mut translator = translator();
    let events = [
        (Pressed, false, true),
        // X11 goes on without the mark, and Windows with repeats.
        (Pressed, false, false),
        (Pressed, true, false),
        (Released, false, false),
        (Pressed, false, false),
    ];
    assert_eq!(
        states(&mut translator, KeyCode::Enter, &events),
        [
            KeyState::Repeated,
            KeyState::Repeated,
            KeyState::Repeated,
            KeyState::Released,
            KeyState::Pressed,
        ]
    );
    // Another key is pressed all the same while one is held over.
    let held = [(Pressed, false, true)];
    states(&mut translator, KeyCode::Enter, &held);
    let press = [(Pressed, false, false)];
    assert_eq!(
        states(&mut translator, KeyCode::Space, &press),
        [KeyState::Pressed]
    );
    // The window loses the focus, for which winit makes a release up, and gets it again.
    let again = [(Released, false, true), (Pressed, false, true)];
    assert_eq!(
        states(&mut translator, KeyCode::Enter, &again),
        [KeyState::Released, KeyState::Repeated]
    );
}

#[test]
fn where_repeats_are_marked_a_press_without_the_mark_is_a_new_one() {
    let mut translator = translator();
    let mut press = |is_repeat, is_synthetic| {
        let pressing = Pressing {
            key: PhysicalKey::Code(KeyCode::Enter),
            state: ElementState::Pressed,
            is_repeat,
            is_synthetic,
        };
        translator.key_state(pressing, true)
    };
    assert_eq!(press(false, true), KeyState::Repeated, "held over");
    assert_eq!(press(true, false), KeyState::Repeated);
    assert_eq!(press(false, false), KeyState::Pressed);
    assert_eq!(press(true, false), KeyState::Repeated, "of the new press");
}

/// What winit says of a key, in the table of
/// [`each_system_tells_a_new_press_from_a_held_key`].
#[derive(Clone, Copy, Debug)]
enum Says {
    /// The key is down as the window gets the focus.
    HeldOver,
    /// A press that isn't marked as a repeat.
    Press,
    Repeat,
    Release,
    /// The window loses the focus, for which winit makes a release up.
    Leave,
}

/// Whether a press without the mark may come of a key held over: on X11 it is one of its repeats,
/// and on Windows a new press.
#[derive(Clone, Copy, Debug, PartialEq)]
enum System {
    Windows,
    /// And macOS, which reports no key as held over.
    X11,
}

fn state_on(
    system: System,
    translator: &mut InputTranslator,
    (key, says): (KeyCode, Says),
) -> KeyState {
    let (state, is_repeat, is_synthetic) = match says {
        Says::HeldOver => (ElementState::Pressed, false, true),
        Says::Press => (ElementState::Pressed, false, false),
        Says::Repeat => (ElementState::Pressed, true, false),
        Says::Release => (ElementState::Released, false, false),
        Says::Leave => (ElementState::Released, false, true),
    };
    let pressing = Pressing {
        key: PhysicalKey::Code(key),
        state,
        is_repeat,
        is_synthetic,
    };
    let state = translator.key_state(pressing, system == System::Windows);
    if matches!(says, Says::Leave) {
        assert_eq!(translator.translate(&WindowEvent::Focused(false)), None);
    }
    state
}

/// A key, what winit says of it, and what that gives on Windows, and on X11 and macOS.
type Told = (KeyCode, Says, KeyState, KeyState);

const SEQUENCES: [(&str, &[Told]); 7] = {
    use KeyCode::{Enter, Space};
    use KeyState::{Pressed as New, Released as Up, Repeated as Held};
    use Says::{HeldOver, Leave, Press, Release, Repeat};
    [
        (
            "a fresh press at once",
            &[
                (Enter, HeldOver, Held, Held),
                (Enter, Press, New, Held),
                (Enter, Repeat, Held, Held),
                (Enter, Release, Up, Up),
                (Enter, Press, New, New),
            ],
        ),
        (
            "a fresh press after repeats",
            &[
                (Enter, HeldOver, Held, Held),
                (Enter, Repeat, Held, Held),
                (Enter, Repeat, Held, Held),
                (Enter, Press, New, Held),
            ],
        ),
        (
            "a release before the next press",
            &[
                (Enter, HeldOver, Held, Held),
                (Enter, Repeat, Held, Held),
                (Enter, Repeat, Held, Held),
                (Enter, Release, Up, Up),
                (Enter, Press, New, New),
            ],
        ),
        (
            "held while the window is left and entered twice",
            &[
                (Enter, HeldOver, Held, Held),
                (Enter, Repeat, Held, Held),
                (Enter, Leave, Up, Up),
                (Enter, HeldOver, Held, Held),
                (Enter, Repeat, Held, Held),
                (Enter, Leave, Up, Up),
                (Enter, HeldOver, Held, Held),
                (Enter, Repeat, Held, Held),
                (Enter, Release, Up, Up),
                (Enter, Press, New, New),
            ],
        ),
        (
            "the same, with a fresh press at the end",
            &[
                (Enter, HeldOver, Held, Held),
                (Enter, Leave, Up, Up),
                (Enter, HeldOver, Held, Held),
                (Enter, Press, New, Held),
            ],
        ),
        (
            "a second key while the first is held over",
            &[
                (Enter, HeldOver, Held, Held),
                (Space, Press, New, New),
                (Enter, Repeat, Held, Held),
                (Space, Release, Up, Up),
                (Enter, Press, New, Held),
            ],
        ),
        (
            "macOS, where nothing is held over",
            &[
                (Enter, Press, New, New),
                (Enter, Repeat, Held, Held),
                (Enter, Release, Up, Up),
                (Enter, Press, New, New),
            ],
        ),
    ]
};

#[test]
fn each_system_tells_a_new_press_from_a_held_key() {
    for (what, steps) in SEQUENCES {
        for system in [System::Windows, System::X11] {
            let mut translator = translator();
            for (at, &(key, says, windows, x11)) in steps.iter().enumerate() {
                let expected = match system {
                    System::Windows => windows,
                    System::X11 => x11,
                };
                assert_eq!(
                    state_on(system, &mut translator, (key, says)),
                    expected,
                    "{what}, on {system:?}, event {at}"
                );
            }
        }
    }
}

#[test]
fn a_window_that_loses_the_focus_forgets_what_was_held_over() {
    let mut translator = translator();
    let held = [(ElementState::Pressed, false, true)];
    states(&mut translator, KeyCode::Enter, &held);
    assert_eq!(translator.translate(&WindowEvent::Focused(true)), None);
    let press = [(ElementState::Pressed, false, false)];
    assert_eq!(
        states(&mut translator, KeyCode::Enter, &press),
        [KeyState::Repeated]
    );
    assert_eq!(translator.translate(&WindowEvent::Focused(false)), None);
    assert_eq!(
        states(&mut translator, KeyCode::Enter, &press),
        [KeyState::Pressed]
    );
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
        InputTranslator::new().touched(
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

#[test]
fn cursor_and_touch_positions_divide_by_scale_factor() {
    for (scale, expected_cursor, expected_touch) in [
        (1.0, Point::new(150.0, 90.0), Point::new(30.0, 45.0)),
        (1.5, Point::new(100.0, 60.0), Point::new(20.0, 30.0)),
        (2.0, Point::new(75.0, 45.0), Point::new(15.0, 22.5)),
    ] {
        let mut translator = InputTranslator::with_scale_factor(scale);
        assert_eq!(
            translator.scale_factor().to_bits(),
            scale.to_bits(),
            "scale {scale}"
        );
        assert_eq!(
            translator.cursor_moved(PhysicalPosition::new(150.0, 90.0)),
            Input::Pointer(PointerEvent {
                action: PointerAction::Moved,
                point: expected_cursor,
                modifiers: Modifiers::default(),
            }),
            "cursor at scale {scale}"
        );
        assert_eq!(
            translator.mouse_button(ElementState::Pressed, MouseButton::Left),
            Input::Pointer(PointerEvent {
                action: PointerAction::Pressed(Button::Primary),
                point: expected_cursor,
                modifiers: Modifiers::default(),
            }),
            "button keeps logical cursor at scale {scale}"
        );
        assert_eq!(
            translator.touched(
                winit::event::TouchPhase::Started,
                7,
                PhysicalPosition::new(30.0, 45.0),
            ),
            Input::Touch(TouchEvent {
                phase: TouchPhase::Started,
                finger: 7,
                point: expected_touch,
            }),
            "touch at scale {scale}"
        );
    }
}

#[test]
fn pixel_wheel_deltas_divide_by_scale_factor_and_line_deltas_stay_unchanged() {
    for (scale, expected_cursor, expected_pixel_delta) in [
        (
            1.0,
            Point::new(150.0, 90.0),
            WheelDelta::Pixels { x: -12.0, y: 18.0 },
        ),
        (
            1.5,
            Point::new(100.0, 60.0),
            WheelDelta::Pixels { x: -8.0, y: 12.0 },
        ),
        (
            2.0,
            Point::new(75.0, 45.0),
            WheelDelta::Pixels { x: -6.0, y: 9.0 },
        ),
    ] {
        let mut translator = InputTranslator::with_scale_factor(scale);
        let _moved = translator.cursor_moved(PhysicalPosition::new(150.0, 90.0));
        assert_eq!(
            translator.wheel(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
                -12.0, 18.0
            ))),
            Input::Wheel(WheelEvent {
                point: expected_cursor,
                delta: expected_pixel_delta,
                modifiers: Modifiers::default(),
            }),
            "pixel wheel delta at scale {scale}"
        );
        // Line deltas are in lines, not physical pixels, so scale_factor leaves them alone.
        assert_eq!(
            translator.wheel(MouseScrollDelta::LineDelta(1.5, -2.5)),
            Input::Wheel(WheelEvent {
                point: expected_cursor,
                delta: WheelDelta::Lines { x: 1.5, y: -2.5 },
                modifiers: Modifiers::default(),
            }),
            "line wheel delta unaffected at scale {scale}"
        );
    }
}

#[test]
fn set_scale_factor_updates_immediately_and_sanitizes_invalid_values() {
    let mut translator = InputTranslator::new();
    translator.set_scale_factor(2.0);
    assert_eq!(translator.scale_factor().to_bits(), 2.0_f64.to_bits());
    assert_eq!(
        translator.cursor_moved(PhysicalPosition::new(40.0, 20.0)),
        Input::Pointer(PointerEvent {
            action: PointerAction::Moved,
            point: Point::new(20.0, 10.0),
            modifiers: Modifiers::default(),
        }),
        "updated to scale 2"
    );
    for invalid in [
        0.0,
        -0.0,
        -1.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from_bits(1),
    ] {
        let from_ctor = InputTranslator::with_scale_factor(invalid);
        assert_eq!(
            from_ctor.scale_factor().to_bits(),
            1.0_f64.to_bits(),
            "ctor fallback for {invalid}"
        );
        translator.set_scale_factor(2.0);
        translator.set_scale_factor(invalid);
        assert_eq!(
            translator.scale_factor().to_bits(),
            1.0_f64.to_bits(),
            "setter fallback for {invalid}"
        );
        assert_eq!(
            translator.cursor_moved(PhysicalPosition::new(40.0, 20.0)),
            Input::Pointer(PointerEvent {
                action: PointerAction::Moved,
                point: Point::new(40.0, 20.0),
                modifiers: Modifiers::default(),
            }),
            "1:1 coordinates after fallback for {invalid}"
        );
    }
}

#[test]
fn pointer_input_lands_on_drawn_logical_rect_at_scale_1_and_2() {
    use crate::Tessellator;
    use achart_draw::theme::{ColorToken, Mode, Theme};
    use achart_draw::{Command, Paint, Rect};

    let target = Rect {
        x: 40.0,
        y: 20.0,
        width: 60.0,
        height: 30.0,
    };
    let cmd = Command::FillRects {
        color: Paint::Token(ColorToken::Line),
        rects: vec![target],
    };
    let theme = Theme::new(Mode::Dark);
    let mut tessellator = Tessellator::new().unwrap();

    for (scale, width, height) in [(1.0, 200_u32, 100_u32), (2.0, 400_u32, 200_u32)] {
        tessellator.set_scale_factor(scale);
        let bytes = tessellator.vertex_bytes(&theme, core::slice::from_ref(&cmd), width, height);
        let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
        for vertex in bytes.chunks(20) {
            let nx = f64::from(f32::from_le_bytes(vertex[0..4].try_into().unwrap()));
            let ny = f64::from(f32::from_le_bytes(vertex[4..8].try_into().unwrap()));
            let px = f64::midpoint(nx, 1.0) * f64::from(width);
            let py = (1.0 - ny) / 2.0 * f64::from(height);
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_y = min_y.min(py);
            max_y = max_y.max(py);
        }
        let center_physical =
            PhysicalPosition::new(f64::midpoint(min_x, max_x), f64::midpoint(min_y, max_y));
        let mut translator = InputTranslator::with_scale_factor(scale);
        let Input::Pointer(PointerEvent { point, .. }) = translator.cursor_moved(center_physical)
        else {
            panic!("pointer event");
        };
        assert!(
            (point.x - 70.0).abs() < 1e-4 && (point.y - 35.0).abs() < 1e-4,
            "scale {scale}: pointer {point:?} lands at centre of logical rect"
        );
    }
}
