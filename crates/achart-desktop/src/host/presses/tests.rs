use std::cell::Cell;
use std::rc::Rc;

use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};

use super::{Loop, PressMark, Presses, WindowPresses};
use crate::WindowKey;
use crate::host::tests::sources;

const MILLI: u64 = 1_000_000;
const ONE: WindowKey = WindowKey(1);
const TWO: WindowKey = WindowKey(2);
const ORIGIN: Point = Point { x: 0.0, y: 0.0 };

fn pointer(action: PointerAction) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point: ORIGIN,
        modifiers: Modifiers::default(),
    })
}

fn down() -> Input {
    pointer(PointerAction::Pressed(Button::Primary))
}

fn up() -> Input {
    pointer(PointerAction::Released(Button::Primary))
}

fn moved() -> Input {
    pointer(PointerAction::Moved)
}

fn enter(state: KeyState) -> Input {
    let key = Key::Named(NamedKey::Enter);
    Input::Key(KeyEvent {
        unmodified: key.clone(),
        key,
        state,
        modifiers: Modifiers::default(),
    })
}

fn finger(phase: TouchPhase) -> Input {
    Input::Touch(TouchEvent {
        phase,
        finger: 4,
        point: ORIGIN,
    })
}

/// The record with a clock the test moves on.
struct Desk {
    presses: Presses,
    clock: Rc<Cell<u64>>,
}

impl Desk {
    fn new() -> Self {
        let clock = Rc::new(Cell::new(7));
        let reads = Rc::clone(&clock);
        Self {
            presses: Presses::new(Rc::new(move || reads.get())),
            clock,
        }
    }

    /// The record with window [`ONE`] active for a long time.
    fn settled() -> Self {
        let mut desk = Self::new();
        desk.presses.set_active(ONE, true);
        desk.wait(10_000);
        desk
    }

    fn wait(&mut self, milliseconds: u64) {
        self.clock.set(self.clock.get() + milliseconds * MILLI);
    }

    /// Whether `input` in the window `key` belongs to a press that counts for the window.
    fn counts(&mut self, key: WindowKey, input: &Input) -> bool {
        self.presses.begin(key, input);
        let counts = self.presses.is_settled();
        assert_eq!(self.presses.is_settled(), counts, "asking uses nothing up");
        self.presses.end();
        assert!(!self.presses.is_settled(), "nothing between two inputs");
        counts
    }

    /// Whether `input` belongs to a press that also counts for what opened at `since`.
    fn confirms(&mut self, key: WindowKey, input: &Input, since: PressMark) -> bool {
        self.presses.begin(key, input);
        let confirms = self.presses.is_apart(since);
        self.presses.end();
        assert!(!self.presses.is_apart(since));
        confirms
    }
}

#[test]
fn the_press_that_brings_a_window_forward_counts_for_nothing() {
    for is_first in [true, false] {
        // The system may tell of the press before the focus or after it.
        let mut desk = Desk::new();
        if is_first {
            assert!(!desk.counts(ONE, &down()));
            desk.presses.set_active(ONE, true);
        } else {
            desk.presses.set_active(ONE, true);
            assert!(!desk.counts(ONE, &down()));
        }
        desk.wait(5_000);
        assert!(!desk.counts(ONE, &moved()), "a drag that began with it");
        assert!(!desk.counts(ONE, &up()));
        assert!(desk.counts(ONE, &down()), "the next one");
        assert!(desk.counts(ONE, &moved()) && desk.counts(ONE, &up()));
        assert!(!desk.counts(ONE, &moved()), "nothing is held");
    }
}

#[test]
fn a_window_settles_after_three_tenths_of_a_second_each_time() {
    let mut desk = Desk::new();
    for _ in 0..2 {
        desk.presses.set_active(ONE, true);
        desk.wait(299);
        assert!(!desk.counts(ONE, &enter(KeyState::Pressed)));
        desk.wait(1);
        assert!(!desk.counts(ONE, &enter(KeyState::Released)));
        assert!(desk.counts(ONE, &enter(KeyState::Pressed)));
        assert!(desk.counts(ONE, &enter(KeyState::Released)));
        // Said twice, it goes on from the first time.
        desk.presses.set_active(ONE, true);
        assert!(desk.counts(ONE, &down()));
        // Away and back quickly starts anew.
        desk.presses.set_active(ONE, false);
        assert!(!desk.counts(ONE, &finger(TouchPhase::Started)));
        assert!(!desk.counts(ONE, &finger(TouchPhase::Ended)));
    }
}

#[test]
fn a_key_that_was_down_already_counts_only_once_it_was_let_go() {
    let mut desk = Desk::new();
    desk.presses.set_active(ONE, true);
    // The translator gives a key that is held over as a repeat.
    for _ in 0..50 {
        assert!(!desk.counts(ONE, &enter(KeyState::Repeated)));
        desk.wait(30);
    }
    assert!(!desk.counts(ONE, &enter(KeyState::Released)));
    assert!(desk.counts(ONE, &enter(KeyState::Pressed)));
    assert!(
        !desk.counts(ONE, &enter(KeyState::Repeated)),
        "a repeat never"
    );
}

#[test]
fn each_window_of_the_app_settles_by_itself() {
    let mut desk = Desk::settled();
    assert!(desk.counts(ONE, &down()) && desk.counts(ONE, &up()));
    desk.presses.set_active(ONE, false);
    desk.presses.set_active(TWO, true);
    assert!(!desk.counts(TWO, &down()), "the app was active all along");
    assert!(!desk.counts(TWO, &up()));
    desk.wait(300);
    assert!(desk.counts(TWO, &down()));
    assert!(!desk.counts(ONE, &down()), "behind the other now");
}

#[test]
fn work_of_the_loop_hardly_counts_as_time() {
    let mut desk = Desk::new();
    desk.presses.turn(Loop::Works);
    desk.presses.set_active(ONE, true);
    // A slow redraw, with the click that brought the window forward waiting behind it.
    desk.wait(4_000);
    assert!(!desk.counts(ONE, &down()));
    desk.presses.turn(Loop::Waits);
    assert!(!desk.counts(ONE, &up()));
    desk.wait(250);
    desk.presses.turn(Loop::Works);
    assert!(
        desk.counts(ONE, &down()),
        "50 ms of work and 250 of waiting"
    );
}

#[test]
fn a_window_that_draws_all_the_time_settles_too() {
    let mut desk = Desk::new();
    desk.presses.set_active(ONE, true);
    for pass in 0..12 {
        desk.presses.turn(Loop::Works);
        assert_eq!(desk.counts(ONE, &down()), pass >= 6, "{pass}");
        desk.wait(80);
        desk.presses.turn(Loop::Waits);
    }
}

#[test]
fn a_press_confirms_only_a_second_after_the_screen_and_the_press_before() {
    let mut desk = Desk::settled();
    let opened = desk.presses.mark();
    desk.wait(999);
    assert!(!desk.confirms(ONE, &down(), opened), "too soon");
    desk.wait(1_000);
    assert!(!desk.confirms(ONE, &up(), opened), "its release neither");
    assert!(desk.confirms(ONE, &down(), opened));
    assert!(desk.confirms(ONE, &moved(), opened) && desk.confirms(ONE, &up(), opened));
    // A press anywhere starts the second again, whether or not it counts itself.
    desk.wait(700);
    assert!(!desk.counts(TWO, &finger(TouchPhase::Started)));
    desk.wait(700);
    assert!(desk.counts(ONE, &down()), "enough for the window");
    assert!(!desk.confirms(ONE, &moved(), opened));
    desk.wait(1_000);
    // Neither a repeat nor what is no press does.
    desk.counts(ONE, &enter(KeyState::Repeated));
    desk.counts(ONE, &moved());
    let wheel = Input::Wheel(WheelEvent {
        point: ORIGIN,
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::default(),
    });
    assert!(!desk.counts(ONE, &wheel));
    assert!(desk.confirms(ONE, &enter(KeyState::Pressed), opened));
}

#[test]
fn a_press_confirms_only_a_second_after_its_window_came_forward() {
    let mut desk = Desk::settled();
    // The dialog opens while the user is in another app.
    desk.presses.set_active(ONE, false);
    let opened = desk.presses.mark();
    desk.wait(60_000);
    desk.presses.set_active(ONE, true);
    desk.wait(999);
    assert!(!desk.confirms(ONE, &enter(KeyState::Pressed), opened));
    desk.wait(1_000);
    assert!(!desk.confirms(ONE, &enter(KeyState::Released), opened));
    assert!(desk.confirms(ONE, &enter(KeyState::Pressed), opened));
    desk.presses.set_active(ONE, false);
    desk.presses.set_active(ONE, true);
    desk.wait(300);
    assert!(desk.counts(ONE, &down()), "enough for the window");
    desk.wait(700);
    assert!(!desk.confirms(ONE, &up(), opened), "it began too soon");
}

#[test]
fn a_chord_is_one_press() {
    let mut desk = Desk::settled();
    let opened = desk.presses.mark();
    desk.wait(1_000);
    let meta = |state| {
        let key = Key::Named(NamedKey::Meta);
        Input::Key(KeyEvent {
            unmodified: key.clone(),
            key,
            state,
            modifiers: Modifiers::default(),
        })
    };
    assert!(!desk.confirms(ONE, &meta(KeyState::Pressed), opened));
    desk.wait(100);
    assert!(desk.confirms(ONE, &enter(KeyState::Pressed), opened));
    assert!(!desk.confirms(ONE, &meta(KeyState::Released), opened));
    assert!(desk.confirms(ONE, &enter(KeyState::Released), opened));
}

#[test]
fn what_opened_a_dialog_is_no_press_for_it() {
    let mut desk = Desk::settled();
    desk.presses.begin(ONE, &enter(KeyState::Pressed));
    assert!(desk.presses.is_settled());
    let opened = desk.presses.mark();
    assert!(!desk.presses.is_apart(opened));
    desk.presses.end();
    for _ in 0..100 {
        desk.wait(30);
        assert!(!desk.confirms(ONE, &enter(KeyState::Repeated), opened));
    }
    assert!(!desk.confirms(ONE, &enter(KeyState::Released), opened));
    assert!(desk.confirms(ONE, &enter(KeyState::Pressed), opened));
}

#[test]
fn a_press_whose_release_may_be_lost_is_over() {
    let mut desk = Desk::settled();
    assert!(desk.counts(ONE, &down()));
    assert!(!desk.counts(ONE, &pointer(PointerAction::Left)));
    assert!(!desk.counts(ONE, &moved()) && !desk.counts(ONE, &up()));
    assert!(desk.counts(ONE, &finger(TouchPhase::Started)));
    assert!(desk.counts(ONE, &finger(TouchPhase::Moved)));
    assert!(!desk.counts(ONE, &finger(TouchPhase::Cancelled)));
    assert!(!desk.counts(ONE, &finger(TouchPhase::Moved)));
    // It may be let go in another window.
    assert!(desk.counts(ONE, &down()));
    desk.presses.set_active(ONE, false);
    desk.presses.set_active(ONE, true);
    desk.wait(300);
    assert!(!desk.counts(ONE, &moved()) && !desk.counts(ONE, &up()));
    assert!(desk.counts(ONE, &enter(KeyState::Pressed)));
    desk.presses.set_active(ONE, false);
    assert!(!desk.counts(ONE, &enter(KeyState::Released)));
    assert!(!desk.counts(ONE, &down()), "not active now");
}

#[test]
fn a_window_says_whether_its_presses_can_count() {
    let mut desk = Desk::new();
    assert_eq!(desk.presses.in_window(ONE), WindowPresses::NotKnown);
    desk.counts(ONE, &moved());
    desk.wait(5_000);
    assert_eq!(desk.presses.in_window(ONE), WindowPresses::NotKnown);
    desk.counts(ONE, &down());
    desk.wait(299);
    desk.counts(ONE, &down());
    assert_eq!(desk.presses.in_window(ONE), WindowPresses::NotKnown);
    desk.wait(1);
    assert_eq!(desk.presses.in_window(ONE), WindowPresses::NeverCount);
    assert_eq!(desk.presses.in_window(TWO), WindowPresses::NotKnown);
    desk.presses.set_active(ONE, true);
    assert_eq!(desk.presses.in_window(ONE), WindowPresses::Count);
    desk.presses.set_active(ONE, false);
    desk.counts(ONE, &down());
    desk.wait(300);
    assert_eq!(
        desk.presses.in_window(ONE),
        WindowPresses::Count,
        "for good"
    );
    desk.presses.forget(ONE);
    assert_eq!(desk.presses.in_window(ONE), WindowPresses::NotKnown);
}

/// What the user does is noted by the event loop alone. A command, a plan and the developer channel
/// are no presses, and can't make one.
#[test]
fn only_the_event_loop_notes_an_input() {
    let found = sources();
    for call in ["with_input(", "note_window_active(", "with_press_clock("] {
        let callers = found.iter().filter(|(_, text)| text.contains(call));
        for (path, _) in callers {
            let may = ["/src/window.rs", "/src/host/presses", "tests.rs"];
            assert!(may.iter().any(|part| path.contains(part)), "{call} {path}");
        }
        let in_the_loop = |(path, text): &(String, String)| {
            path.ends_with("/src/window.rs") && text.contains(call)
        };
        let is_test_only = call == "with_press_clock(";
        assert_eq!(found.iter().any(in_the_loop), !is_test_only, "{call}");
    }
}
