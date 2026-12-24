use achart_abi::panel::Event;
use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent, TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};

use alloc::vec;
use alloc::vec::Vec;

use super::Presses;

const ORIGIN: Point = Point { x: 0.0, y: 0.0 };

fn pointer(action: PointerAction) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action,
        point: ORIGIN,
        modifiers: Modifiers::default(),
    }))
}

fn down() -> Event {
    pointer(PointerAction::Pressed(Button::Primary))
}

fn up() -> Event {
    pointer(PointerAction::Released(Button::Primary))
}

fn moved() -> Event {
    pointer(PointerAction::Moved)
}

fn key(key: Key, state: KeyState) -> Event {
    Event::Input(Input::Key(KeyEvent {
        unmodified: key.clone(),
        key,
        state,
        modifiers: Modifiers::default(),
    }))
}

fn space(state: KeyState) -> Event {
    key(Key::Named(NamedKey::Space), state)
}

fn letter(letter: &str, state: KeyState) -> Event {
    key(Key::Character(letter.into()), state)
}

fn finger(finger: u64, phase: TouchPhase) -> Event {
    Event::Input(Input::Touch(TouchEvent {
        phase,
        finger,
        point: ORIGIN,
    }))
}

/// How many requests a panel gets that asks three times in each of `events`.
fn granted(events: &[Event]) -> Vec<usize> {
    let mut presses = Presses::default();
    let each = |event: &Event| {
        presses.begin(event);
        let granted = (0..3).filter(|_| presses.spend()).count();
        presses.end();
        assert!(!presses.spend(), "nothing between two events");
        granted
    };
    events.iter().map(each).collect()
}

/// Asks only in the last of `events`, and returns whether the panel gets its request.
fn granted_at_last(events: &[Event]) -> bool {
    let mut presses = Presses::default();
    let (last, before) = events.split_last().unwrap();
    for event in before {
        presses.begin(event);
        presses.end();
    }
    presses.begin(last);
    presses.spend()
}

#[test]
fn a_press_and_its_release_share_one_request() {
    assert_eq!(granted(&[down(), up()]), [1, 0]);
    assert!(granted_at_last(&[down(), up()]), "a button acts on release");
    assert_eq!(granted(&[down(), up(), down(), up()]), [1, 0, 1, 0]);
    assert_eq!(
        granted(&[up()]),
        [0],
        "a release alone, of a press elsewhere"
    );
}

#[test]
fn a_drag_gives_its_request_once_wherever_it_ends() {
    assert_eq!(granted(&[down(), moved(), moved(), up()]), [1, 0, 0, 0]);
    let mut drag = vec![down()];
    drag.extend((0..1000).map(|_| moved()));
    drag.push(up());
    assert!(granted_at_last(&drag));
    assert!(granted_at_last(&[down(), moved()]), "while it moves");
    assert_eq!(granted(&[moved()]), [0], "a pointer that passes by");
    assert_eq!(granted(&[down(), up(), moved()]), [1, 0, 0]);
}

#[test]
fn a_held_key_gives_one_request() {
    let events = [
        space(KeyState::Pressed),
        space(KeyState::Repeated),
        space(KeyState::Repeated),
        space(KeyState::Released),
    ];
    assert_eq!(granted(&events), [1, 0, 0, 0]);
    assert!(granted_at_last(&events), "Space acts when it comes up");
    assert!(
        !granted_at_last(&events[..3]),
        "a repeat is no press of its own"
    );
    assert_eq!(granted(&events[3..]), [0]);
}

#[test]
fn everything_held_at_once_gives_one_request_each() {
    let events = [
        down(),
        finger(1, TouchPhase::Started),
        finger(2, TouchPhase::Started),
        letter("a", KeyState::Pressed),
        pointer(PointerAction::Pressed(Button::Secondary)),
        moved(),
        finger(1, TouchPhase::Moved),
        pointer(PointerAction::Released(Button::Secondary)),
        finger(2, TouchPhase::Ended),
        letter("a", KeyState::Released),
        finger(1, TouchPhase::Ended),
        up(),
    ];
    assert_eq!(granted(&events), [1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    // Another press in between leaves the first its own.
    assert!(granted_at_last(&[
        down(),
        letter("a", KeyState::Pressed),
        letter("a", KeyState::Released),
        pointer(PointerAction::Pressed(Button::Secondary)),
        up(),
    ]));
    assert!(!granted_at_last(&[down(), letter("a", KeyState::Released)]));
}

#[test]
fn only_the_primary_button_asks() {
    for button in [
        Button::Secondary,
        Button::Middle,
        Button::Back,
        Button::Forward,
        Button::Other(9),
    ] {
        let events = [
            pointer(PointerAction::Pressed(button)),
            moved(),
            pointer(PointerAction::Released(button)),
        ];
        assert_eq!(granted(&events), [0, 0, 0], "{button:?}");
    }
}

#[test]
fn what_is_no_press_gives_nothing_and_a_lost_focus_takes_the_request_back() {
    let wheel = Event::Input(Input::Wheel(WheelEvent {
        point: ORIGIN,
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::default(),
    }));
    let commit = Event::Text(TextEvent::Commit("1".into()));
    let gained = Event::Text(TextEvent::FocusGained);
    let lost = Event::Text(TextEvent::FocusLost);
    for event in [wheel, commit.clone(), gained.clone(), lost.clone()] {
        assert_eq!(granted(core::slice::from_ref(&event)), [0], "{event:?}");
        assert!(!granted_at_last(&[down(), event.clone()]), "{event:?}");
    }
    assert!(
        granted_at_last(&[down(), gained, commit, up()]),
        "the press goes on"
    );
    assert!(!granted_at_last(&[down(), lost, up()]));
}

#[test]
fn a_finger_the_platform_takes_away_loses_its_request() {
    let started = finger(1, TouchPhase::Started);
    assert!(granted_at_last(&[
        started.clone(),
        finger(1, TouchPhase::Ended)
    ]));
    let cancelled = finger(1, TouchPhase::Cancelled);
    assert_eq!(granted(&[started.clone(), cancelled.clone()]), [1, 0]);
    assert!(!granted_at_last(&[started, cancelled]));
}

#[test]
fn a_press_whose_release_was_lost_is_replaced_by_the_next() {
    assert_eq!(granted(&[down(), down(), up()]), [1, 1, 0]);
    let mut presses = Presses::default();
    for _ in 0..100 {
        presses.begin(&down());
        presses.end();
    }
    assert_eq!(presses.held.len(), 1);
}

#[test]
fn a_pointer_that_leaves_ends_its_press_for_good() {
    let left = || pointer(PointerAction::Left);
    assert!(
        !granted_at_last(&[down(), left(), moved()]),
        "a later hover"
    );
    assert!(!granted_at_last(&[down(), left(), up()]));
    // The panel hears of the other button's release and not of this one's.
    let secondary = |action: fn(Button) -> PointerAction| pointer(action(Button::Secondary));
    assert!(!granted_at_last(&[
        down(),
        secondary(PointerAction::Pressed),
        secondary(PointerAction::Released),
        left(),
        moved(),
    ]));
    assert!(granted_at_last(&[down(), left(), down()]), "a new press");
    let key = letter("a", KeyState::Pressed);
    assert!(
        granted_at_last(&[key, left(), letter("a", KeyState::Released)]),
        "a key goes on"
    );
}

#[test]
fn a_chord_is_one_press() {
    let modifiers = [
        Key::Named(NamedKey::Shift),
        Key::Named(NamedKey::Control),
        Key::Named(NamedKey::Alt),
        Key::Named(NamedKey::Meta),
        Key::Other,
    ];
    for modifier in modifiers {
        let enter = Key::Named(NamedKey::Enter);
        let events = [
            key(modifier.clone(), KeyState::Pressed),
            key(enter.clone(), KeyState::Pressed),
            key(enter, KeyState::Released),
            key(modifier.clone(), KeyState::Released),
        ];
        assert_eq!(granted(&events), [0, 1, 0, 0], "{modifier:?}");
    }
}

#[test]
fn clearing_ends_what_is_held() {
    let mut presses = Presses::default();
    presses.begin(&down());
    presses.end();
    presses.clear();
    presses.begin(&up());
    assert!(!presses.spend());
}
