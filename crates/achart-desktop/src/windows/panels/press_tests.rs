//! Which presses a panel can request an order with (ADR 0105), sent through the windows as the
//! event loop sends them. The panel asks in each Input it gets.

use std::cell::Cell;
use std::rc::Rc;

use achart_abi::{Settings, SettingsCodec};
use achart_chart::testing::{key as key_input, pointer, touch};
use achart_core::NodeId;
use achart_draw::input::{Input, Key, KeyState, NamedKey, PointerAction, TouchPhase};
use achart_host::OrderRefusal::{NoPress, WindowNotInFront};
use achart_host::{OrderRefusal, read_manifest};

use super::tests::{AREA, App, moved, press, release};
use super::{PlacedPanel, Placement};
use crate::host::tests::{connect_orders, taken_orders, wasm};
use crate::{WindowKey, WindowPresses};

/// A point on the panel.
pub(super) const ON: (f32, f32) = (AREA.x + 40.0, AREA.y + 40.0);
/// A point on the chart beside it.
const OFF: (f32, f32) = (60.0, 60.0);

/// Windows with tickets, and a clock the test moves on.
pub(super) struct Desk {
    pub(super) app: App,
    clock: Rc<Cell<u64>>,
}

impl Desk {
    pub(super) fn new(test: &str) -> Self {
        let mut app = App::new(test);
        let wasm = wasm("achart-test-plugin-ticket");
        let manifest = read_manifest(&wasm).unwrap();
        app.host.load_plugin(&wasm, &manifest.permissions).unwrap();
        let clock = Rc::new(Cell::new(0));
        let reads = Rc::clone(&clock);
        app.host = app.host.with_press_clock(Rc::new(move || reads.get()));
        Self { app, clock }
    }

    /// A window with a chart and a connected ticket, which asks once in each Input.
    fn ticket(&mut self) -> (WindowKey, NodeId) {
        self.ticket_with(&Settings::new().with("tries", 1))
    }

    fn ticket_with(&mut self, settings: &Settings) -> (WindowKey, NodeId) {
        let ticket = self.ticket_unconnected(settings);
        assert!(connect_orders(&self.app.host, ticket.1, 1));
        ticket
    }

    /// A window with a chart and a ticket that has the keyboard.
    pub(super) fn ticket_unconnected(&mut self, settings: &Settings) -> (WindowKey, NodeId) {
        let key = self.app.chart_window();
        let settings = settings.encode().unwrap();
        let host = &mut self.app.host;
        let node = self
            .app
            .windows
            .open_panel(host, key, "test.ticket", settings)
            .unwrap();
        self.place(key, node);
        let App { host, windows, .. } = &mut self.app;
        windows.focus_panel(host, key, Some(node)).unwrap();
        (key, node)
    }

    /// Shows the ticket `node` in the window `key`, beside its chart.
    pub(super) fn place(&mut self, key: WindowKey, node: NodeId) {
        let chart = super::tests::rect(0.0, 0.0, 190.0, 148.0);
        let panel = PlacedPanel {
            node,
            area: AREA,
            step: 1,
        };
        let placement = Placement {
            charts: Some(chart),
            panels: vec![panel],
        };
        let App { host, windows, .. } = &mut self.app;
        windows.place(host, key, placement).unwrap();
        self.app.draw(key);
    }

    pub(super) fn wait(&self, milliseconds: u64) {
        self.clock.set(self.clock.get() + milliseconds * 1_000_000);
    }

    /// Makes the window `key` the active one, as the loop does.
    fn activate(&mut self, key: WindowKey) {
        for other in self.app.windows.keys() {
            if other != key {
                self.app.host.note_window_active(other, false);
                self.app
                    .windows
                    .set_focused(&mut self.app.host, other, false);
            }
        }
        self.app.host.note_window_active(key, true);
        self.app.windows.set_focused(&mut self.app.host, key, true);
    }

    /// Makes the window `key` the active one, and lets it settle.
    pub(super) fn settle(&mut self, key: WindowKey) {
        self.activate(key);
        self.wait(300);
    }

    /// Sends `input` to the window `key` as the loop does.
    pub(super) fn send(&mut self, key: WindowKey, input: &Input) {
        let App { host, windows, .. } = &mut self.app;
        let size = super::tests::SIZE;
        host.with_input(key, input, |host| windows.input(host, key, input, size))
            .unwrap();
    }

    /// Sends `input`, and says how many orders the panel `node` got and why it didn't get another.
    /// What it asked for before, as when it heard of the focus, doesn't count.
    fn asks(
        &mut self,
        (key, node): (WindowKey, NodeId),
        input: &Input,
    ) -> (usize, Option<OrderRefusal>) {
        taken_orders(&self.app.host, node);
        self.send(key, input);
        taken_orders(&self.app.host, node)
    }
}

pub(super) fn enter(state: KeyState) -> Input {
    key_input(Key::Named(NamedKey::Enter), state)
}

fn finger(phase: TouchPhase) -> Input {
    touch(phase, 6, ON.0)
}

const TAKEN: (usize, Option<OrderRefusal>) = (1, None);
const REFUSED: (usize, Option<OrderRefusal>) = (0, Some(NoPress));
const TOO_SOON: (usize, Option<OrderRefusal>) = (0, Some(WindowNotInFront));

#[test]
fn the_press_that_brings_a_window_forward_orders_nothing() {
    let mut desk = Desk::new("press-forward");
    let ticket = desk.ticket();
    let key = ticket.0;
    desk.activate(key);
    assert_eq!(desk.asks(ticket, &press(ON.0, ON.1)), TOO_SOON);
    desk.wait(10_000);
    assert_eq!(desk.asks(ticket, &moved(ON.0, ON.1)), REFUSED, "its drag");
    assert_eq!(desk.asks(ticket, &release(ON.0, ON.1)), REFUSED);
    assert_eq!(desk.asks(ticket, &press(ON.0, ON.1)), TAKEN, "the next");
    assert_eq!(desk.asks(ticket, &release(ON.0, ON.1)), REFUSED, "used");
    // Away and back, with the panel still focused: a key right after orders nothing.
    let other = desk.app.chart_window();
    desk.settle(other);
    desk.activate(key);
    desk.wait(299);
    assert_eq!(desk.asks(ticket, &enter(KeyState::Pressed)), TOO_SOON);
    desk.wait(1);
    assert_eq!(desk.asks(ticket, &enter(KeyState::Repeated)), REFUSED);
    assert_eq!(desk.asks(ticket, &enter(KeyState::Released)), REFUSED);
    assert_eq!(desk.asks(ticket, &enter(KeyState::Pressed)), TAKEN);
    // A finger alike.
    desk.settle(other);
    desk.activate(key);
    assert_eq!(desk.asks(ticket, &finger(TouchPhase::Started)), TOO_SOON);
    desk.wait(300);
    assert_eq!(desk.asks(ticket, &finger(TouchPhase::Ended)), REFUSED);
    assert_eq!(desk.asks(ticket, &finger(TouchPhase::Started)), TAKEN);
}

#[test]
fn a_window_the_system_never_calls_active_orders_nothing() {
    let mut desk = Desk::new("press-never-active");
    let ticket = desk.ticket();
    assert_eq!(desk.app.host.presses_in(ticket.0), WindowPresses::NotKnown);
    for _ in 0..3 {
        desk.wait(5_000);
        assert_eq!(desk.asks(ticket, &press(ON.0, ON.1)), TOO_SOON);
        desk.send(ticket.0, &release(ON.0, ON.1));
    }
    assert_eq!(
        desk.app.host.presses_in(ticket.0),
        WindowPresses::NeverCount
    );
    // One that is active says nothing about its neighbour.
    let other = desk.ticket();
    desk.settle(other.0);
    assert_eq!(desk.asks(ticket, &press(ON.0, ON.1)), TOO_SOON);
    assert_eq!(desk.asks(other, &press(ON.0, ON.1)), TAKEN);
    assert_eq!(desk.app.host.presses_in(other.0), WindowPresses::Count);
}

#[test]
fn only_an_input_of_the_users_orders() {
    let mut desk = Desk::new("press-not-the-users");
    let ticket = desk.ticket();
    desk.settle(ticket.0);
    // Sent past the loop, as by a command.
    desk.app.input(ticket.0, &press(ON.0, ON.1));
    assert_eq!(taken_orders(&desk.app.host, ticket.1), TOO_SOON);
    assert_eq!(desk.asks(ticket, &press(ON.0, ON.1)), TAKEN);
}

#[test]
fn a_long_drag_that_ends_beside_the_panel_orders_once() {
    let mut desk = Desk::new("press-drag");
    let settings = Settings::new().with("on", "release");
    let ticket = desk.ticket_with(&settings);
    desk.settle(ticket.0);
    assert_eq!(desk.asks(ticket, &press(ON.0, ON.1)), (0, None));
    for _ in 0..5 {
        desk.wait(3_000);
        assert_eq!(desk.asks(ticket, &moved(OFF.0, OFF.1)), (0, None));
    }
    let twice = (1, Some(NoPress));
    assert_eq!(desk.asks(ticket, &release(OFF.0, OFF.1)), twice);
    assert_eq!(desk.asks(ticket, &release(ON.0, ON.1)), (0, Some(NoPress)));

    // One that asks on the way has used it up at the end.
    let ticket = desk.ticket();
    desk.settle(ticket.0);
    assert_eq!(desk.asks(ticket, &press(ON.0, ON.1)), TAKEN);
    assert_eq!(desk.asks(ticket, &moved(OFF.0, OFF.1)), REFUSED);
    assert_eq!(desk.asks(ticket, &release(OFF.0, OFF.1)), REFUSED);
}

#[test]
fn a_press_in_a_popover_orders_like_one_in_the_panel() {
    let mut desk = Desk::new("press-popover");
    let settings = Settings::new().with("popover", true);
    let ticket = desk.ticket_with(&settings);
    let key = ticket.0;
    desk.settle(key);
    let twice = (1, Some(NoPress));
    assert_eq!(desk.asks(ticket, &press(ON.0, ON.1)), twice);
    desk.send(key, &release(ON.0, ON.1));
    desk.app.draw(key);
    let below = AREA.y + AREA.height + 5.0;
    assert_eq!(desk.asks(ticket, &press(ON.0, below)), twice);
    let refused = (0, Some(NoPress));
    assert_eq!(desk.asks(ticket, &release(ON.0, below)), refused);
    // Forward again, the popover counts for the same window.
    desk.app.host.note_window_active(key, false);
    desk.app.host.note_window_active(key, true);
    assert_eq!(desk.asks(ticket, &press(ON.0, below)), refused);
}

/// What the user may hold down in a panel, and what comes of it after.
fn holds() -> [(Input, Vec<Input>); 3] {
    [
        (
            press(ON.0, ON.1),
            vec![moved(ON.0, ON.1), release(ON.0, ON.1)],
        ),
        (
            finger(TouchPhase::Started),
            vec![finger(TouchPhase::Moved), finger(TouchPhase::Ended)],
        ),
        (
            enter(KeyState::Pressed),
            vec![enter(KeyState::Repeated), enter(KeyState::Released)],
        ),
    ]
}

/// A desk with a chart's window and one with a ticket, both settled in turn, in which the user
/// just pressed `input` and the ticket hasn't asked.
fn held(test: &str, input: &Input) -> (Desk, WindowKey, (WindowKey, NodeId)) {
    let mut desk = Desk::new(test);
    let settings = Settings::new().with("on", "release").with("tries", 1);
    let ticket = desk.ticket_with(&settings);
    let other = desk.app.chart_window();
    let App { host, windows, .. } = &mut desk.app;
    windows.focus_panel(host, ticket.0, Some(ticket.1)).unwrap();
    desk.settle(ticket.0);
    assert_eq!(desk.asks(ticket, input), (0, None));
    (desk, other, ticket)
}

/// Sends `rest` to the ticket's window, which settles first, and checks that the panel gets no
/// order for it, whether it `hears_the_end` and asks then or not. Then a new press gives one.
fn gives_nothing(
    desk: &mut Desk,
    ticket: (WindowKey, NodeId),
    rest: &[Input],
    hears_the_end: bool,
) {
    desk.settle(ticket.0);
    let App { host, windows, .. } = &mut desk.app;
    windows.focus_panel(host, ticket.0, Some(ticket.1)).unwrap();
    let (last, before) = rest.split_last().unwrap();
    for input in before {
        assert_eq!(desk.asks(ticket, input), (0, None), "{input:?}");
    }
    // It asks at the end, and holds no press any more. The window's record alone would say
    // `TOO_SOON`.
    let expected = if hears_the_end { REFUSED } else { (0, None) };
    assert_eq!(desk.asks(ticket, last), expected, "{last:?}");
    desk.asks(ticket, &press(ON.0, ON.1));
    assert_eq!(desk.asks(ticket, &release(ON.0, ON.1)), TAKEN, "a new one");
}

#[test]
fn what_is_held_in_a_panel_ends_when_an_undo_or_a_command_moves_it() {
    for (index, (input, rest)) in holds().into_iter().enumerate() {
        // A window passes on nothing of a finger that didn't land in it. So for a finger this only
        // shows that the panel hears nothing:
        // `what_is_held_in_a_panel_ends_when_it_loses_the_keyboard` shows that the host refuses it.
        let hears_the_end = !matches!(input, Input::Touch(_));
        // Moved by a command while it is held.
        let (mut desk, other, (_, node)) = held(&format!("press-moved-{index}"), &input);
        let App { host, windows, .. } = &mut desk.app;
        windows.move_panel(host, node, other).unwrap();
        desk.place(other, node);
        gives_nothing(&mut desk, (other, node), &rest, hears_the_end);

        // Back by an undo while it is held.
        let (key, input) = (other, &input);
        let App { host, windows, .. } = &mut desk.app;
        windows.focus_panel(host, key, Some(node)).unwrap();
        assert_eq!(desk.asks((key, node), input), (0, None));
        desk.app.undo();
        let home = desk.app.windows.panel_window(node).unwrap();
        assert_ne!(home, key);
        desk.place(home, node);
        gives_nothing(&mut desk, (home, node), &rest, hears_the_end);
    }
}

#[test]
fn what_is_held_in_a_panel_ends_when_its_window_goes() {
    // The panel's new window has nothing else in it, so an undo closes it.
    for (index, (input, rest)) in holds().into_iter().enumerate() {
        // As above, a finger only shows that the panel hears nothing.
        let hears_the_end = !matches!(input, Input::Touch(_));
        let (mut desk, other, (home, node)) = held(&format!("press-window-{index}"), &input);
        let App { host, windows, .. } = &mut desk.app;
        windows.move_panel(host, node, other).unwrap();
        desk.place(other, node);
        desk.settle(other);
        let App { host, windows, .. } = &mut desk.app;
        windows.focus_panel(host, other, Some(node)).unwrap();
        assert_eq!(desk.asks((other, node), &input), (0, None));
        let saved = desk.app.windows.saved();
        let App { host, windows, .. } = &mut desk.app;
        let restored = windows.restore(host, &saved, |_, _, _| achart_chart::ChartView::new());
        restored.unwrap();
        assert!(desk.app.windows.window(home).is_some());
        desk.place(other, node);
        gives_nothing(&mut desk, (other, node), &rest, hears_the_end);
    }
}

#[test]
fn what_is_held_in_a_panel_ends_when_it_loses_the_keyboard() {
    for (index, (input, rest)) in holds().into_iter().enumerate() {
        let (mut desk, _, ticket) = held(&format!("press-focus-{index}"), &input);
        let App { host, windows, .. } = &mut desk.app;
        windows.focus_panel(host, ticket.0, None).unwrap();
        gives_nothing(&mut desk, ticket, &rest, true);
    }
}

#[test]
fn switching_away_while_a_key_is_held_isnt_letting_go() {
    let input = enter(KeyState::Pressed);
    let (mut desk, _, ticket) = held("press-switch-away", &input);
    desk.wait(5_000);
    // winit makes the release up, and the loop notes the window first.
    desk.app.host.note_window_active(ticket.0, false);
    let release = enter(KeyState::Released);
    let host = &mut desk.app.host;
    assert!(!host.with_input(ticket.0, &release, |host| host.press_counts_at_once()));
    assert_eq!(desk.asks(ticket, &release), TOO_SOON);
    // Let go by the user, the same release orders.
    let (mut desk, _, ticket) = held("press-let-go", &input);
    assert_eq!(desk.asks(ticket, &release), TAKEN);
}

#[test]
fn a_dialog_ends_what_is_held() {
    for (index, (input, rest)) in holds().into_iter().enumerate() {
        let (mut desk, _, ticket) = held(&format!("press-dialog-{index}"), &input);
        let mark = desk.app.host.press_mark();
        desk.app.host.end_presses();
        desk.wait(5_000);
        for (at, input) in rest.iter().enumerate() {
            // It asks when it is let go.
            let expected = [(0, None), REFUSED][at];
            assert_eq!(desk.asks(ticket, input), expected, "{input:?}");
            let host = &mut desk.app.host;
            let counts =
                |host: &mut crate::Host| host.press_counts(mark) || host.press_counts_at_once();
            assert!(!host.with_input(ticket.0, input, counts), "{input:?}");
        }
    }
}

#[test]
fn the_app_asks_by_the_same_record() {
    let mut desk = Desk::new("press-app");
    let (key, _) = desk.ticket();
    desk.settle(key);
    let mark = desk.app.host.press_mark();
    let host = &mut desk.app.host;
    let input = pointer(
        PointerAction::Pressed(achart_draw::input::Button::Primary),
        1.0,
        1.0,
    );
    let both = |host: &mut crate::Host| (host.press_counts(mark), host.press_counts_at_once());
    assert_eq!(
        host.with_input(key, &input, both),
        (false, true),
        "too soon"
    );
    assert_eq!(both(host), (false, false), "no input");
    desk.clock.set(desk.clock.get() + 1_000_000_000);
    let host = &mut desk.app.host;
    assert_eq!(host.with_input(key, &input, both), (true, true));
    assert_eq!(both(host), (false, false));
}
