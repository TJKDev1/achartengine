#![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent, TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::theme::{Layer, LengthToken, Mode, MotionToken, Theme, Value};
use achart_draw::{Color, Command, Point, Rect};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{AppData, MAX_APP_DATA_BYTES, PanelRequest, PanelResponse};
use super::{
    Cursor, Event, Handled, NAMED_KEYS, Popover, TextArea, ThemeValues, View, Viewed, named_key_tag,
};
use crate::{DecodeError, Request, Response};

pub(crate) fn rect(x: f32) -> Rect {
    Rect {
        x,
        y: 2.0,
        width: 30.0,
        height: 12.5,
    }
}

pub(crate) fn fill(x: f32) -> Command {
    Command::FillRects {
        color: Color::rgb(1, 2, 3).into(),
        rects: vec![rect(x)],
    }
}

pub(crate) fn theme_values() -> ThemeValues {
    ThemeValues {
        lengths: vec![("space.medium".into(), 9.5), ("space.huge".into(), 40.0)],
        durations: vec![("motion.fast".into(), 50)],
        plugin_lengths: vec![("row-gap".into(), 3.0)],
        plugin_durations: vec![("blink".into(), 500)],
    }
}

pub(crate) fn pointer(action: PointerAction) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action,
        point: Point::new(4.0, 5.5),
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::META
        },
    }))
}

fn key(key: Key, state: KeyState) -> Event {
    Event::Input(Input::Key(KeyEvent {
        key: key.clone(),
        unmodified: key,
        state,
        modifiers: Modifiers::CONTROL,
    }))
}

/// One event of each kind, and each shape of their fields.
pub(crate) fn events() -> Vec<Event> {
    let mut events = vec![
        pointer(PointerAction::Moved),
        pointer(PointerAction::Pressed(Button::Primary)),
        pointer(PointerAction::Released(Button::Other(65_535))),
        pointer(PointerAction::Left),
        Event::Input(Input::Wheel(WheelEvent {
            point: Point::new(1.0, 2.0),
            delta: WheelDelta::Lines { x: 0.0, y: -1.0 },
            modifiers: Modifiers::ALT,
        })),
        Event::Input(Input::Wheel(WheelEvent {
            point: Point::new(1.0, 2.0),
            delta: WheelDelta::Pixels { x: 3.5, y: 0.0 },
            modifiers: Modifiers::NONE,
        })),
        key(Key::Named(NamedKey::Tab), KeyState::Pressed),
        key(Key::Character("é".into()), KeyState::Repeated),
        key(Key::Other, KeyState::Released),
        Event::Text(TextEvent::FocusGained),
        Event::Text(TextEvent::FocusLost),
        Event::Text(TextEvent::Preedit {
            text: "にほん".into(),
            cursor: Some((3, 9)),
        }),
        Event::Text(TextEvent::Preedit {
            text: String::new(),
            cursor: None,
        }),
        Event::Text(TextEvent::Commit("日本".into())),
    ];
    let phases = [
        TouchPhase::Started,
        TouchPhase::Moved,
        TouchPhase::Ended,
        TouchPhase::Cancelled,
    ];
    events.extend(phases.into_iter().map(|phase| {
        Event::Input(Input::Touch(TouchEvent {
            phase,
            finger: 7,
            point: Point::new(0.0, 1.0),
        }))
    }));
    let buttons = [
        Button::Secondary,
        Button::Middle,
        Button::Back,
        Button::Forward,
    ];
    events.extend(
        buttons
            .into_iter()
            .map(|button| pointer(PointerAction::Pressed(button))),
    );
    events
}

/// One request of each kind, and each kind of event.
fn requests() -> Vec<PanelRequest> {
    let mut requests = vec![
        PanelRequest::Theme(theme_values()),
        PanelRequest::Theme(ThemeValues::default()),
        PanelRequest::View(View {
            width: 320.0,
            height: 200.5,
            step: 1,
            focused: true,
        }),
    ];
    requests.extend(events().into_iter().map(PanelRequest::Input));
    requests.push(PanelRequest::AppData(app_data(b"rows".to_vec())));
    requests
}

/// One response of each kind, and each cursor.
fn responses() -> Vec<PanelResponse> {
    let mut responses = vec![
        PanelResponse::Done,
        PanelResponse::Error("no rows yet".into()),
        PanelResponse::Viewed(Viewed::default()),
        PanelResponse::Viewed(Viewed {
            commands: vec![fill(0.0), fill(1.0)],
            title: "Watchlist".into(),
            text_area: Some(TextArea {
                field: rect(10.0),
                caret: rect(12.0),
            }),
            popover: Some(Popover {
                rect: rect(20.0),
                commands: vec![fill(20.0)],
            }),
        }),
    ];
    responses.extend(Cursor::ALL.into_iter().map(|cursor| {
        PanelResponse::Handled(Handled {
            used: true,
            redraw: false,
            wake: true,
            cursor,
        })
    }));
    responses
}

#[test]
fn the_layouts_are_fixed() {
    let view = PanelRequest::View(View {
        width: 1.0,
        height: 2.0,
        step: 3,
        focused: true,
    });
    let one = 1.0_f32.to_be_bytes();
    let two = 2.0_f32.to_be_bytes();
    let mut expected = vec![0x94, 10, 0x92, 0xca];
    expected.extend(one);
    expected.push(0xca);
    expected.extend(two);
    expected.extend([3, 0xc3]);
    assert_eq!(view.encode().unwrap(), expected, "view");

    let theme = PanelRequest::Theme(ThemeValues {
        lengths: vec![("a".into(), 1.0)],
        durations: vec![("b".into(), 2)],
        plugin_lengths: Vec::new(),
        plugin_durations: vec![("c".into(), 3)],
    });
    let mut expected = vec![0x95, 9, 0x91, 0x92, 0xa1, b'a', 0xca];
    expected.extend(one);
    expected.extend([0x91, 0x92, 0xa1, b'b', 2, 0x90, 0x91, 0x92, 0xa1, b'c', 3]);
    assert_eq!(theme.encode().unwrap(), expected, "theme");

    let input = PanelRequest::Input(Event::Text(TextEvent::Commit("x".into())));
    assert_eq!(
        input.encode().unwrap(),
        [0x93, 11, 0xc0, 0x92, 7, 0xa1, b'x'],
        "input"
    );
    let focus = PanelRequest::Input(Event::Text(TextEvent::FocusLost));
    assert_eq!(focus.encode().unwrap(), [0x93, 11, 0xc0, 0x91, 5], "focus");

    assert_eq!(PanelResponse::Done.encode().unwrap(), [0x91, 10], "done");
    let handled = PanelResponse::Handled(Handled {
        used: false,
        redraw: true,
        wake: false,
        cursor: Cursor::Text,
    });
    assert_eq!(
        handled.encode().unwrap(),
        [0x95, 12, 0xc2, 0xc3, 0xc2, 2],
        "handled"
    );
    let viewed = PanelResponse::Viewed(Viewed {
        title: "t".into(),
        ..Viewed::default()
    });
    assert_eq!(
        viewed.encode().unwrap(),
        [0x95, 11, 0x90, 0xa1, b't', 0xc0, 0xc0],
        "viewed"
    );
}

/// An event as an Input request encodes it, past the array, the tag and the nil window.
fn encoded(event: Event) -> Vec<u8> {
    let bytes = PanelRequest::Input(event).encode().unwrap();
    bytes.get(3..).unwrap().to_vec()
}

/// Appends the point (0, 0).
fn point(bytes: &mut Vec<u8>) {
    let zero = 0.0_f32.to_be_bytes();
    bytes.extend([0x92, 0xca]);
    bytes.extend(zero);
    bytes.push(0xca);
    bytes.extend(zero);
}

#[test]
fn the_pointer_and_wheel_layouts_are_fixed() {
    let zero = 0.0_f32.to_be_bytes();

    let press = Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Other(9)),
        point: Point::new(0.0, 0.0),
        modifiers: Modifiers {
            shift: true,
            alt: true,
            ..Modifiers::NONE
        },
    }));
    let mut expected = vec![0x94, 0, 0x92, 1, 0x92, 5, 9];
    point(&mut expected);
    expected.push(5);
    assert_eq!(
        encoded(press),
        expected,
        "a press of button 9 with shift and alt"
    );

    let wheel = Event::Input(Input::Wheel(WheelEvent {
        point: Point::new(0.0, 0.0),
        delta: WheelDelta::Pixels { x: 0.0, y: 0.0 },
        modifiers: Modifiers::META,
    }));
    let mut expected = vec![0x94, 1];
    point(&mut expected);
    expected.extend([0x93, 1, 0xca]);
    expected.extend(zero);
    expected.push(0xca);
    expected.extend(zero);
    expected.push(8);
    assert_eq!(encoded(wheel), expected, "a wheel in pixels with meta");
}

#[test]
fn the_key_touch_and_text_layouts_are_fixed() {
    let enter = Event::Input(Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Meta),
        unmodified: Key::Character("a".into()),
        state: KeyState::Released,
        modifiers: Modifiers::CONTROL,
    }));
    assert_eq!(
        encoded(enter),
        [0x95, 2, 0x92, 0, 17, 0x92, 1, 0xa1, b'a', 2, 2],
        "a key"
    );

    let touch = Event::Input(Input::Touch(TouchEvent {
        phase: TouchPhase::Cancelled,
        finger: 300,
        point: Point::new(0.0, 0.0),
    }));
    let mut expected = vec![0x94, 3, 3, 0xcd, 1, 44];
    point(&mut expected);
    assert_eq!(encoded(touch), expected, "a touch");

    let preedit = Event::Text(TextEvent::Preedit {
        text: "ab".into(),
        cursor: Some((1, 2)),
    });
    assert_eq!(
        encoded(preedit),
        [0x93, 6, 0xa2, b'a', b'b', 0x92, 1, 2],
        "a preedit"
    );
    assert_eq!(
        encoded(Event::Text(TextEvent::FocusGained)),
        [0x91, 4],
        "focus gained"
    );
}

#[test]
fn each_named_key_has_the_tag_of_its_place() {
    for (place, named) in NAMED_KEYS.into_iter().enumerate() {
        assert_eq!(
            named_key_tag(named),
            u64::try_from(place).unwrap(),
            "{named:?}"
        );
        let event = key(Key::Named(named), KeyState::Pressed);
        let request = PanelRequest::Input(event);
        assert_eq!(
            PanelRequest::decode(&request.encode().unwrap()).unwrap(),
            request
        );
    }
}

#[test]
fn each_modifier_has_its_own_bit() {
    let bits = |modifiers: Modifiers| {
        let event = Event::Input(Input::Pointer(PointerEvent {
            action: PointerAction::Left,
            point: Point::new(0.0, 0.0),
            modifiers,
        }));
        let bytes = PanelRequest::Input(event).encode().unwrap();
        *bytes.last().unwrap()
    };
    assert_eq!(bits(Modifiers::NONE), 0);
    assert_eq!(bits(Modifiers::SHIFT), 1);
    assert_eq!(bits(Modifiers::CONTROL), 2);
    assert_eq!(bits(Modifiers::ALT), 4);
    assert_eq!(bits(Modifiers::META), 8);
    for bits in 0..16 {
        let mut bytes = vec![
            0x93, 11, 0xc0, 0x94, 0, 0x91, 3, 0x92, 0xca, 0, 0, 0, 0, 0xca, 0, 0, 0, 0,
        ];
        bytes.push(bits);
        let PanelRequest::Input(Event::Input(Input::Pointer(pointer))) =
            PanelRequest::decode(&bytes).unwrap()
        else {
            panic!("a pointer event");
        };
        let held = pointer.modifiers;
        assert_eq!(
            [held.shift, held.control, held.alt, held.meta],
            [bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0],
            "bits {bits}"
        );
    }
}

/// Asserts that `bytes`, a whole request, is malformed with `expected` at `at`.
fn assert_refused(bytes: &[u8], expected: &'static str, at: usize) {
    assert_eq!(
        PanelRequest::decode(bytes),
        Err(DecodeError::Malformed { expected, at }),
        "{bytes:x?}"
    );
}

#[test]
fn values_outside_their_lists_are_refused_where_they_are() {
    // An input request's event starts at byte 3.
    let modifiers = "modifiers: an integer of bits 1 shift, 2 control, 4 alt, 8 meta";
    assert_refused(
        &[
            0x93, 11, 0xc0, 0x94, 0, 0x91, 3, 0x92, 0xca, 0, 0, 0, 0, 0xca, 0, 0, 0, 0, 16,
        ],
        modifiers,
        18,
    );
    let action = "a pointer's action: [0] moved, [1, button], [2, button] or [3] left";
    assert_refused(
        &[0x93, 11, 0xc0, 0x94, 0, 0x91, 4, 0x92, 0, 0, 0],
        action,
        5,
    );
    assert_refused(
        &[0x93, 11, 0xc0, 0x94, 0, 0x92, 0, 0, 0x92, 0, 0, 0],
        action,
        5,
    );
    let button = "a button: [0] to [4], or [5, a number up to 65535]";
    assert_refused(
        &[0x93, 11, 0xc0, 0x94, 0, 0x92, 1, 0x91, 6, 0x92, 0, 0, 0],
        button,
        7,
    );
    assert_refused(
        &[
            0x93, 11, 0xc0, 0x94, 0, 0x92, 1, 0x92, 5, 0xce, 0, 1, 0, 0, 0x92, 0, 0, 0,
        ],
        button,
        7,
    );
    let named = "a key: [0, a named key 0 to 30], [1, text: str] or [2]";
    assert_refused(
        &[0x93, 11, 0xc0, 0x95, 2, 0x92, 0, 31, 0x91, 2, 0, 0],
        named,
        5,
    );
    assert_refused(&[0x93, 11, 0xc0, 0x95, 2, 0x91, 3, 0x91, 2, 0, 0], named, 5);
    let state = "a key's state: 0 pressed, 1 repeated or 2 released";
    assert_refused(&[0x93, 11, 0xc0, 0x95, 2, 0x91, 2, 0x91, 2, 3, 0], state, 9);
    let phase = "a touch's phase: 0 started, 1 moved, 2 ended or 3 cancelled";
    assert_refused(&[0x93, 11, 0xc0, 0x94, 3, 4, 0, 0x92, 0, 0], phase, 5);
    let delta = "a wheel's delta: [0, x, y] in lines or [1, x, y] in pixels";
    assert_refused(
        &[
            0x93, 11, 0xc0, 0x94, 1, 0x92, 0xca, 0, 0, 0, 0, 0xca, 0, 0, 0, 0, 0x93, 2, 0xca, 0, 0,
            0, 0, 0xca, 0, 0, 0, 0, 0,
        ],
        delta,
        16,
    );
    let event = "an event: tag 0 to 7, with its fields";
    assert_refused(&[0x93, 11, 0xc0, 0x91, 8], event, 3);
    assert_refused(&[0x93, 11, 0xc0, 0x92, 4, 0], event, 3);
}

#[test]
fn a_preedit_cursor_must_be_in_order_and_on_character_boundaries() {
    let expected =
        "a preedit's cursor: nil or [start, end], in order and on the text's character boundaries";
    // "é" is two bytes, so offset 1 is inside it.
    let preedit = |start: u8, end: u8| {
        vec![
            0x93, 11, 0xc0, 0x93, 6, 0xa3, 0xc3, 0xa9, b'x', 0x92, start, end,
        ]
    };
    for (start, end) in [(0, 0), (0, 2), (2, 3), (0, 3), (3, 3)] {
        assert!(
            PanelRequest::decode(&preedit(start, end)).is_ok(),
            "{start}..{end}"
        );
    }
    for (start, end) in [(2, 0), (1, 2), (0, 1), (0, 4), (4, 4)] {
        assert_refused(&preedit(start, end), expected, 9);
    }
}

#[test]
fn an_input_for_a_window_isnt_a_panels() {
    let bytes = [0x93, 11, 1, 0x91, 4];
    assert_refused(&bytes, "a panel's window: nil", 2);
}

#[test]
fn a_step_past_the_top_of_the_ladder_is_refused() {
    let view = |step: u8| {
        vec![
            0x94, 10, 0x92, 0xca, 0, 0, 0, 0, 0xca, 0, 0, 0, 0, step, 0xc2,
        ]
    };
    assert!(PanelRequest::decode(&view(3)).is_ok(), "the top step");
    assert_refused(&view(4), "a surface step: 0 to 3", 13);
    let huge = [
        0x94, 10, 0x92, 0xca, 0, 0, 0, 0, 0xca, 0, 0, 0, 0, 0xcd, 1, 3, 0xc2,
    ];
    assert_refused(&huge, "a surface step: 0 to 3", 13);
}

#[test]
fn a_duration_past_u32_is_refused() {
    let bytes = [
        0x95, 9, 0x90, 0x91, 0x92, 0xa1, b'b', 0xcf, 0, 0, 0, 1, 0, 0, 0, 0, 0x90, 0x90,
    ];
    assert_refused(&bytes, "a duration: milliseconds that fit in u32", 7);
    let largest = [
        0x95, 9, 0x90, 0x91, 0x92, 0xa1, b'b', 0xce, 0xff, 0xff, 0xff, 0xff, 0x90, 0x90,
    ];
    let Ok(PanelRequest::Theme(theme)) = PanelRequest::decode(&largest) else {
        panic!("u32::MAX milliseconds decode");
    };
    assert_eq!(theme.durations, [("b".into(), u32::MAX)]);
}

#[test]
fn an_unknown_cursor_is_refused() {
    assert_eq!(
        PanelResponse::decode(&[0x95, 12, 0xc3, 0xc3, 0xc3, 5]),
        Err(DecodeError::Malformed {
            expected: "a cursor: 0 to 4",
            at: 5
        })
    );
}

#[test]
fn a_text_area_and_a_popover_need_both_their_fields() {
    let viewed = |tail: &[u8]| {
        let mut bytes = vec![0x95, 11, 0x90, 0xa0];
        bytes.extend(tail);
        PanelResponse::decode(&bytes)
    };
    assert!(
        matches!(viewed(&[0x91, 0x90, 0xc0]), Err(DecodeError::Malformed { expected, at: 4 }) if expected.starts_with("a text area")),
        "a text area of one rect"
    );
    assert!(
        matches!(viewed(&[0xc0, 0x91, 0x90]), Err(DecodeError::Malformed { expected, at: 5 }) if expected.starts_with("a popover")),
        "a popover of one field"
    );
}

#[test]
fn a_theme_lays_its_values_over_the_base_and_skips_unknown_names() {
    let lengths = theme_values().lengths();
    assert_eq!(lengths.length(LengthToken::MediumSpace), 9.5, "sent");
    assert_eq!(
        lengths.length(LengthToken::SmallSpace),
        achart_draw::theme::Lengths::base().length(LengthToken::SmallSpace),
        "not sent, so the base"
    );
    assert_eq!(lengths.duration(MotionToken::Fast), 50);
    assert_eq!(lengths.duration(MotionToken::Slow), 300, "the base");
    assert_eq!(lengths.plugin_length("row-gap"), Some(3.0));
    assert_eq!(lengths.plugin_duration("blink"), Some(500));
    assert_eq!(
        lengths.plugin_length("space.huge"),
        None,
        "an unknown engine name isn't a plugin's"
    );
    assert_eq!(
        lengths.plugin_length("space.medium"),
        None,
        "an engine name isn't a plugin's"
    );
}

#[test]
fn the_values_of_a_theme_name_every_length_and_duration() {
    let mut layer = Layer::new("changed");
    layer.set(LengthToken::LargeRadius, Value::parse("12").unwrap());
    layer.set(MotionToken::Normal, Value::parse("150").unwrap());
    let theme = Theme::new(Mode::Light).with(layer);
    let values = ThemeValues::of(&theme);
    assert_eq!(values.lengths.len(), LengthToken::ALL.len());
    assert_eq!(values.durations.len(), MotionToken::ALL.len());
    assert!(values.plugin_lengths.is_empty() && values.plugin_durations.is_empty());
    assert!(
        values
            .lengths
            .contains(&(LengthToken::LargeRadius.name().into(), 12.0))
    );
    assert!(
        values
            .durations
            .contains(&(MotionToken::Normal.name().into(), 150))
    );
    assert_eq!(
        values.lengths(),
        achart_draw::theme::Lengths::from_theme(&theme),
        "the table they make is the theme's"
    );
}

#[test]
fn requests_and_responses_round_trip() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        assert_eq!(
            PanelRequest::decode(&bytes),
            Ok(request.clone()),
            "{request:?}"
        );
        assert!(PanelRequest::is_panel_request(&bytes), "{request:?}");
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        assert_eq!(
            PanelResponse::decode(&bytes),
            Ok(response.clone()),
            "{response:?}"
        );
    }
}

#[test]
fn every_truncated_message_and_every_extra_byte_is_an_error() {
    let requests = requests()
        .into_iter()
        .map(|request| request.encode().unwrap());
    for bytes in requests {
        for len in 0..bytes.len() {
            assert!(
                PanelRequest::decode(bytes.get(..len).unwrap()).is_err(),
                "{bytes:x?} at {len}"
            );
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(
            PanelRequest::decode(&longer),
            Err(DecodeError::TrailingBytes { at: bytes.len() })
        );
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                PanelResponse::decode(bytes.get(..len).unwrap()).is_err(),
                "{bytes:x?} at {len}"
            );
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(
            PanelResponse::decode(&longer),
            Err(DecodeError::TrailingBytes { at: bytes.len() })
        );
    }
}

#[test]
fn only_the_panel_tags_are_panel_requests() {
    let tagged = |tag: u8| [0x91, tag];
    assert!(!PanelRequest::is_panel_request(&tagged(8)), "draw series");
    for tag in 9..=11 {
        assert!(PanelRequest::is_panel_request(&tagged(tag)), "tag {tag}");
    }
    assert!(
        !PanelRequest::is_panel_request(&tagged(12)),
        "the shell's start"
    );
    assert!(!PanelRequest::is_panel_request(&[0xc0]), "not an array");
    assert!(
        !PanelRequest::is_panel_request(&[0x91, 0xa1, b'x']),
        "a tag that isn't an integer"
    );
    let init = crate::encode_init(&[], None).unwrap();
    assert!(!PanelRequest::is_panel_request(&init), "an Init");
}

#[test]
fn messages_of_the_wrong_shape_are_refused() {
    let request = "a panel request: tag 9 to 11 or 20, with its fields";
    for bytes in [
        &[0x92, 9, 0x90][..], // a theme of 2 fields
        &[0x93, 10, 0x90, 0], // a view of 3 fields
        &[0x92, 11, 0x91],    // an input of 2 fields
        &[0x91, 8],           // a draw series
        &[0x91, 12],          // the shell's start
    ] {
        assert_eq!(
            PanelRequest::decode(bytes),
            Err(DecodeError::Malformed {
                expected: request,
                at: 0
            }),
            "{bytes:x?}"
        );
    }
    let response = "a panel response: tag 2 or 10 to 12, with its fields";
    for bytes in [
        &[0x92, 10, 0x90][..], // done of 2 fields
        &[0x92, 11, 0x90],     // viewed of 2 fields
        &[0x92, 12, 0xc3],     // handled of 2 fields
        &[0x93, 2, 0xa0, 0],   // an error of 3 fields
        &[0x91, 8],            // fed
        &[0x91, 13],           // the shell's viewed
    ] {
        assert_eq!(
            PanelResponse::decode(bytes),
            Err(DecodeError::Malformed {
                expected: response,
                at: 0
            }),
            "{bytes:x?}"
        );
    }
}

#[test]
fn neither_compute_decoder_reads_a_panel_message() {
    for request in requests() {
        assert!(
            Request::decode(&request.encode().unwrap()).is_err(),
            "{request:?}"
        );
    }
    let bytes = PanelResponse::Done.encode().unwrap();
    assert!(Response::decode(&bytes).is_err());
    let error = PanelResponse::Error("no".into()).encode().unwrap();
    assert_eq!(
        Response::decode(&error),
        Ok(Response::Error("no".into())),
        "an error is the same on both"
    );
}

fn app_data(data: Vec<u8>) -> AppData {
    AppData {
        name: "a.1".into(),
        data,
    }
}

#[test]
fn the_app_data_layout_is_fixed() {
    let request = PanelRequest::AppData(app_data(vec![7]));
    let bytes = [0x93, 20, 0xa3, b'a', b'.', b'1', 0xc4, 1, 7];
    assert_eq!(request.encode().unwrap(), bytes);
    assert_eq!(PanelRequest::decode(&bytes), Ok(request));
    let bad_name = [0x93, 20, 0xa1, b'A', 0xc4, 0];
    assert_eq!(
        PanelRequest::decode(&bad_name),
        Err(DecodeError::Malformed {
            expected: "a name of app data: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            at: 2,
        })
    );
}

#[test]
fn app_data_holds_up_to_256_kib() {
    assert_eq!(MAX_APP_DATA_BYTES, 262_144);
    let full = PanelRequest::AppData(app_data(vec![0; MAX_APP_DATA_BYTES]));
    assert_eq!(PanelRequest::decode(&full.encode().unwrap()), Ok(full));
    let over = PanelRequest::AppData(app_data(vec![0; MAX_APP_DATA_BYTES + 1]));
    assert_eq!(
        PanelRequest::decode(&over.encode().unwrap()),
        Err(DecodeError::Malformed {
            expected: "app data: a bin of at most 256 KiB",
            at: 6,
        })
    );
}
